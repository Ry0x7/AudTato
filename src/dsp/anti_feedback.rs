//! Zero-allocation live speaker anti-feedback and karaoke shield:
//!
//! 1. **85 Hz Rumble HPF**: kills desk/sub-bass speaker boom loops.
//! 2. **1-Frame-Causal PBFDAF Acoustic Echo Canceller** (block `B = 128`, FFT `N = 256`,
//!    `P = 32` partitions = ~85 ms echo tail at 48 kHz, **0.0 ms added mic latency**):
//!    subtracts non-mic speaker playback (karaoke backing tracks, games, system audio)
//!    bleeding back into the mic, with double-talk protection so live vocals stay intact.
//! 3. **Adaptive 8-Notch Feedback Destroyer**: 1024-pt Hann FFT spectral prominence +
//!    persistence detector driving 8 razor-sharp (`Q = 26`) RBJ peaking-cut notches
//!    with sub-bin parabolic frequency tracking and automatic hold/release.
//! 4. **Zero-Latency Hilbert SSB Frequency Shifter** (Olli Niemitalo 12th-order IIR
//!    allpass phase-differencing network + quadrature oscillator, default `+4.0 Hz`):
//!    continuously rotates acoustic loop phase so Mic -> Speakers -> Mic cannot phase-lock
//!    and howl during live karaoke monitoring.
//!
//! Heavy PBFDAF echo canceller and notch FFT bank are lazily `Box`-allocated at control rate
//! when enabled and dropped when disabled; `process_block` performs zero heap allocations and
//! sanitizes non-finite input.

use std::f32::consts::{PI, TAU};

use crate::domain::models::{
    AntiFeedbackConfig, MAX_ANTI_FEEDBACK_SHIFT_HZ, MIN_ANTI_FEEDBACK_SHIFT_HZ,
};

use super::biquad::{fast_linear_to_db, sanitize_sample, Biquad, BiquadCoefficients};

// ---- PBFDAF Acoustic Echo Canceller constants ----
const AEC_BLOCK: usize = 128;
const AEC_FFT: usize = AEC_BLOCK * 2; // 256
const AEC_BINS: usize = AEC_FFT / 2 + 1; // 129
const AEC_PARTITIONS: usize = 32; // 32 * 128 = 4096 samples (~85.3 ms at 48 kHz)
const AEC_MU_BASE: f32 = 0.35;
const AEC_LEAKAGE: f32 = 1.0 - 1e-4;
const AEC_REG_EPS: f32 = 1e-4;
const AEC_CONSTRAIN_PER_FRAME: usize = 2;
const AEC_FAR_SILENT_ENERGY: f32 = 1e-8;
/// Consecutive silent reference blocks needed to drain `ref_prev` + all `P` partitions.
const AEC_SILENT_CLEAR_BLOCKS: u16 = (AEC_PARTITIONS + 1) as u16;
/// Stereo divergence threshold (`2e-3` ~= -54 dBFS) so 2-ch USB mic ADC noise stays mono.
const AEC_STEREO_DIFF_THRESH: f32 = 2e-3;
/// Consecutive mono-like 128-sample blocks (~0.5 s at 48 kHz) before relaxing stereo AEC to mono.
const AEC_MONO_RECOVER_BLOCKS: u16 = 188;

// ---- Adaptive Notch Detector constants ----
const DET_FFT: usize = 1024;
const DET_HALF: usize = DET_FFT / 2;
const DET_HOP: usize = 256;
pub const MAX_FEEDBACK_NOTCHES: usize = 8;
const NOTCH_Q: f32 = 26.0;
const NOTCH_MIN_HZ: f32 = 120.0;
const NOTCH_MAX_HZ: f32 = 10_000.0;

// ---- Olli Niemitalo 12th-order IIR Hilbert phase-differencing coefficients (c = a^2) ----
// Branch A has a 1-sample delay (z^-1) and lags Branch B by 90 deg (<0.7 deg error 38 Hz..24 kHz).
const HILBERT_A: [f32; 4] = [
    0.479_400_87, // 0.6923878^2
    0.876_218_5,  // 0.9360654322959^2
    0.976_597_6,  // 0.9882295226860^2
    0.997_499_2,  // 0.9987488452737^2
];
const HILBERT_B: [f32; 4] = [
    0.161_758_5,  // 0.4021921162426^2
    0.733_028_95, // 0.8561710882420^2
    0.945_349_7,  // 0.9722909545651^2
    0.990_599_16, // 0.9952884791278^2
];

/// Second-order allpass section `H(z) = (c - z^-2) / (1 - c z^-2)` (DF-II transposed)
/// used in the Hilbert network.
#[derive(Debug, Clone, Copy, Default)]
struct HilbertAllpass {
    z1: f32,
    z2: f32,
}

impl HilbertAllpass {
    #[inline]
    fn process(&mut self, x: f32, c: f32) -> f32 {
        let y = sanitize_sample(c * x + self.z1);
        self.z1 = self.z2;
        self.z2 = sanitize_sample(c * y - x);
        y
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Zero-latency single-sideband frequency shifter for one channel.
#[derive(Debug, Clone, Copy, Default)]
struct MonoFreqShifter {
    branch_a: [HilbertAllpass; 4],
    branch_b: [HilbertAllpass; 4],
    delay_a: f32,
}

impl MonoFreqShifter {
    #[inline]
    fn process(&mut self, x: f32, cos_p: f32, sin_p: f32) -> f32 {
        let mut a = x;
        for (stage, &c) in self.branch_a.iter_mut().zip(&HILBERT_A) {
            a = stage.process(a, c);
        }
        let q = self.delay_a;
        self.delay_a = a;

        let mut b = x;
        for (stage, &c) in self.branch_b.iter_mut().zip(&HILBERT_B) {
            b = stage.process(b, c);
        }
        // Branch A (with 1-sample delay) lags Branch B by 90 deg -> I = b, Q = q.
        // y = I*cos(wt) - Q*sin(wt) shifts every positive frequency UP by +df Hz.
        sanitize_sample(b * cos_p - q * sin_p)
    }

    fn reset(&mut self) {
        for s in &mut self.branch_a {
            s.reset();
        }
        for s in &mut self.branch_b {
            s.reset();
        }
        self.delay_a = 0.0;
    }
}

/// In-place radix-2 Cooley-Tukey FFT (`size` must be a power of two, `cos/sin` length `size/2`).
fn fft_radix2(re: &mut [f32], im: &mut [f32], cos_tw: &[f32], sin_tw: &[f32]) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let step = n / len;
        let mut start = 0usize;
        while start < n {
            for k in 0..half {
                let tw = k * step;
                let wr = cos_tw[tw];
                let wi = -sin_tw[tw];
                let i1 = start + k;
                let i2 = i1 + half;
                let tr = re[i2] * wr - im[i2] * wi;
                let ti = re[i2] * wi + im[i2] * wr;
                re[i2] = re[i1] - tr;
                im[i2] = im[i1] - ti;
                re[i1] += tr;
                im[i1] += ti;
            }
            start += len;
        }
        len <<= 1;
    }
}

fn ifft_radix2(re: &mut [f32], im: &mut [f32], cos_tw: &[f32], sin_tw: &[f32]) {
    for v in im.iter_mut() {
        *v = -*v;
    }
    fft_radix2(re, im, cos_tw, sin_tw);
    let inv_n = 1.0 / re.len() as f32;
    for (r, i) in re.iter_mut().zip(im.iter_mut()) {
        *r = sanitize_sample(*r * inv_n);
        *i = sanitize_sample(-*i * inv_n);
    }
}

fn build_twiddles<const HALF: usize>(fft_size: usize) -> ([f32; HALF], [f32; HALF]) {
    let mut cos_tw = [0.0f32; HALF];
    let mut sin_tw = [0.0f32; HALF];
    for k in 0..HALF {
        let angle = TAU * k as f32 / fft_size as f32;
        cos_tw[k] = angle.cos();
        sin_tw[k] = angle.sin();
    }
    (cos_tw, sin_tw)
}

/// Zero-latency 1-frame-causal Partitioned Block Frequency-Domain Adaptive Filter (PBFDAF).
///
/// Cancels acoustic echo from non-mic speaker playback (`ref`) across delays from
/// `128` samples (~2.7 ms) up to `(P + 1) * 128 - 1` (~88 ms at 48 kHz) without adding
/// any buffering delay to the live mic signal.
#[derive(Debug, Clone)]
struct EchoCancellerState {
    cos_tw: [f32; AEC_FFT / 2],
    sin_tw: [f32; AEC_FFT / 2],
    /// Previous completed 128-sample reference frame (first half of next 256-pt overlap-save block).
    ref_prev: [f32; AEC_BLOCK],
    /// Currently accumulating 128-sample reference frame.
    ref_cur: [f32; AEC_BLOCK],
    /// Predicted echo for the current 128-sample frame (precomputed strictly from past `ref`).
    echo_est_l: [f32; AEC_BLOCK],
    echo_est_r: [f32; AEC_BLOCK],
    /// Collected post-subtraction error and raw mic for the current 128-sample frame.
    err_l: [f32; AEC_BLOCK],
    err_r: [f32; AEC_BLOCK],
    mic_l: [f32; AEC_BLOCK],
    mic_r: [f32; AEC_BLOCK],
    block_stereo_diff: bool,
    stereo_active: bool,
    mono_blocks: u16,
    far_silent_blocks: u16,
    frame_pos: usize,
    /// Circular ring of the `AEC_PARTITIONS` most recent reference spectra (bins `0..AEC_BINS`).
    x_hist_re: [[f32; AEC_BINS]; AEC_PARTITIONS],
    x_hist_im: [[f32; AEC_BINS]; AEC_PARTITIONS],
    x_head: usize,
    /// Adaptive filter weights per partition (L and R share `x_hist`; R adapts only on true stereo).
    w_l_re: [[f32; AEC_BINS]; AEC_PARTITIONS],
    w_l_im: [[f32; AEC_BINS]; AEC_PARTITIONS],
    w_r_re: [[f32; AEC_BINS]; AEC_PARTITIONS],
    w_r_im: [[f32; AEC_BINS]; AEC_PARTITIONS],
    /// Smoothed total far-end spectral power across all `P` partitions.
    total_power: [f32; AEC_BINS],
    far_energy_avg: f32,
    constrain_cursor: usize,
    constrain_cursor_r: usize,
    diverge_streak: u8,
    /// Reusable FFT scratch buffers.
    fft_re: [f32; AEC_FFT],
    fft_im: [f32; AEC_FFT],
    err_re: [f32; AEC_BINS],
    err_im: [f32; AEC_BINS],
}

impl EchoCancellerState {
    fn new() -> Self {
        let (cos_tw, sin_tw) = build_twiddles::<{ AEC_FFT / 2 }>(AEC_FFT);
        Self {
            cos_tw,
            sin_tw,
            ref_prev: [0.0; AEC_BLOCK],
            ref_cur: [0.0; AEC_BLOCK],
            echo_est_l: [0.0; AEC_BLOCK],
            echo_est_r: [0.0; AEC_BLOCK],
            err_l: [0.0; AEC_BLOCK],
            err_r: [0.0; AEC_BLOCK],
            mic_l: [0.0; AEC_BLOCK],
            mic_r: [0.0; AEC_BLOCK],
            block_stereo_diff: false,
            stereo_active: false,
            mono_blocks: 0,
            far_silent_blocks: AEC_SILENT_CLEAR_BLOCKS,
            frame_pos: 0,
            x_hist_re: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            x_hist_im: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            x_head: 0,
            w_l_re: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            w_l_im: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            w_r_re: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            w_r_im: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            total_power: [0.0; AEC_BINS],
            far_energy_avg: 0.0,
            constrain_cursor: 0,
            constrain_cursor_r: 0,
            diverge_streak: 0,
            fft_re: [0.0; AEC_FFT],
            fft_im: [0.0; AEC_FFT],
            err_re: [0.0; AEC_BINS],
            err_im: [0.0; AEC_BINS],
        }
    }

    fn reset(&mut self) {
        self.ref_prev.fill(0.0);
        self.ref_cur.fill(0.0);
        self.echo_est_l.fill(0.0);
        self.echo_est_r.fill(0.0);
        self.err_l.fill(0.0);
        self.err_r.fill(0.0);
        self.mic_l.fill(0.0);
        self.mic_r.fill(0.0);
        self.block_stereo_diff = false;
        self.stereo_active = false;
        self.mono_blocks = 0;
        self.far_silent_blocks = AEC_SILENT_CLEAR_BLOCKS;
        self.frame_pos = 0;
        for p in 0..AEC_PARTITIONS {
            self.x_hist_re[p].fill(0.0);
            self.x_hist_im[p].fill(0.0);
            self.w_l_re[p].fill(0.0);
            self.w_l_im[p].fill(0.0);
            self.w_r_re[p].fill(0.0);
            self.w_r_im[p].fill(0.0);
        }
        self.x_head = 0;
        self.total_power.fill(0.0);
        self.far_energy_avg = 0.0;
        self.constrain_cursor = 0;
        self.constrain_cursor_r = 0;
        self.diverge_streak = 0;
    }

    /// Processes one stereo mic sample against one mono speaker-reference sample (0-sample latency).
    #[inline]
    fn process_sample(&mut self, l: f32, r: f32, ref_s: f32, strength: f32) -> (f32, f32) {
        let l = sanitize_sample(l).clamp(-4.0, 4.0);
        let r = sanitize_sample(r).clamp(-4.0, 4.0);
        let ref_s = sanitize_sample(ref_s).clamp(-4.0, 4.0);
        let pos = self.frame_pos;
        if (l - r).abs() > AEC_STEREO_DIFF_THRESH {
            self.block_stereo_diff = true;
        }
        self.ref_cur[pos] = ref_s;
        self.mic_l[pos] = l;
        self.mic_r[pos] = r;

        let el = sanitize_sample(l - self.echo_est_l[pos]);
        let er = sanitize_sample(
            r - if self.stereo_active {
                self.echo_est_r[pos]
            } else {
                self.echo_est_l[pos]
            },
        );
        self.err_l[pos] = el;
        self.err_r[pos] = er;

        self.frame_pos = pos + 1;
        if self.frame_pos >= AEC_BLOCK {
            self.finish_frame(strength);
            self.frame_pos = 0;
            self.block_stereo_diff = false;
        }
        (el, er)
    }

    /// Runs frequency-domain NLMS weight update for the frame that just finished,
    /// pushes the new `ref` spectrum into `x_hist`, and precomputes `echo_est` for the next frame.
    fn finish_frame(&mut self, strength: f32) {
        if strength <= 0.01 {
            self.echo_est_l.fill(0.0);
            self.echo_est_r.fill(0.0);
            self.ref_prev.copy_from_slice(&self.ref_cur);
            self.far_silent_blocks = 0;
            return;
        }

        // Engage dual-channel AEC only on real stereo divergence and relax back to mono after ~0.5 s.
        let stereo_just_engaged = if self.block_stereo_diff {
            self.mono_blocks = 0;
            let engaged = !self.stereo_active;
            self.stereo_active = true;
            engaged
        } else if self.stereo_active {
            self.mono_blocks = self.mono_blocks.saturating_add(1);
            if self.mono_blocks >= AEC_MONO_RECOVER_BLOCKS {
                self.stereo_active = false;
                self.mono_blocks = 0;
            }
            false
        } else {
            false
        };
        if stereo_just_engaged {
            for p in 0..AEC_PARTITIONS {
                self.w_r_re[p] = self.w_l_re[p];
                self.w_r_im[p] = self.w_l_im[p];
            }
            self.constrain_cursor_r = self.constrain_cursor;
        }

        let ref_e: f32 = self.ref_cur.iter().map(|&v| v * v).sum();
        let ref_silent = ref_e.is_finite() && ref_e <= AEC_FAR_SILENT_ENERGY;
        let was_far_silent = self.far_silent_blocks >= AEC_SILENT_CLEAR_BLOCKS;
        if ref_silent {
            self.far_silent_blocks = self.far_silent_blocks.saturating_add(1);
            // Once ref_prev and all P partitions are silent, bypass far-end FFT, power sums, and IFFT.
            if self.far_silent_blocks > AEC_SILENT_CLEAR_BLOCKS
                && self.far_energy_avg <= AEC_FAR_SILENT_ENERGY
            {
                self.diverge_streak = 0;
                return;
            }
        } else {
            self.far_silent_blocks = 0;
        }

        let mic_l_e: f32 = self.mic_l.iter().map(|&v| v * v).sum();
        let err_l_e: f32 = self.err_l.iter().map(|&v| v * v).sum();
        let (err_e, diverged, severe_diverge) = if self.stereo_active {
            let mic_r_e: f32 = self.mic_r.iter().map(|&v| v * v).sum();
            let err_r_e: f32 = self.err_r.iter().map(|&v| v * v).sum();
            let non_finite = !mic_l_e.is_finite()
                || !err_l_e.is_finite()
                || !mic_r_e.is_finite()
                || !err_r_e.is_finite();
            let severe =
                non_finite || err_l_e > 16.0 * mic_l_e + 1e-4 || err_r_e > 16.0 * mic_r_e + 1e-4;
            let div = severe || err_l_e > 4.0 * mic_l_e + 1e-5 || err_r_e > 4.0 * mic_r_e + 1e-5;
            (err_l_e.max(err_r_e), div, severe)
        } else {
            let non_finite = !mic_l_e.is_finite() || !err_l_e.is_finite();
            let severe = non_finite || err_l_e > 16.0 * mic_l_e + 1e-4;
            let div = severe || err_l_e > 4.0 * mic_l_e + 1e-5;
            (err_l_e, div, severe)
        };

        // Update smoothed far-end energy across recent frames (tracks room tail).
        self.far_energy_avg = 0.85 * self.far_energy_avg + 0.15 * ref_e;
        if !self.far_energy_avg.is_finite() {
            self.far_energy_avg = 0.0;
        }

        // Stability guard: freeze adaptation on diverged frames; damp on streak >= 2;
        // zero all weights and echo estimates on streak >= 4 or severe divergence.
        let mut hard_reset = false;
        if diverged {
            self.diverge_streak = self.diverge_streak.saturating_add(1);
            if self.diverge_streak >= 4 || severe_diverge {
                for p in 0..AEC_PARTITIONS {
                    self.w_l_re[p].fill(0.0);
                    self.w_l_im[p].fill(0.0);
                    self.w_r_re[p].fill(0.0);
                    self.w_r_im[p].fill(0.0);
                }
                self.echo_est_l.fill(0.0);
                self.echo_est_r.fill(0.0);
                self.diverge_streak = 0;
                hard_reset = true;
            } else if self.diverge_streak >= 2 {
                for p in 0..AEC_PARTITIONS {
                    for f in 0..AEC_BINS {
                        self.w_l_re[p][f] *= 0.25;
                        self.w_l_im[p][f] *= 0.25;
                        self.w_r_re[p][f] *= 0.25;
                        self.w_r_im[p][f] *= 0.25;
                    }
                }
            }
        } else {
            self.diverge_streak = 0;
        }

        // 1. Adapt weights against the past reference spectra `x_hist` that generated `echo_est`.
        if !diverged && !was_far_silent && self.far_energy_avg > AEC_FAR_SILENT_ENERGY {
            // Double-talk detector: attenuate adaptation when near-end vocal dominates error.
            let dtd = (self.far_energy_avg / (self.far_energy_avg + 2.0 * err_e)).clamp(0.04, 1.0);
            let mu = AEC_MU_BASE * (0.4 + 0.6 * strength) * dtd;

            self.adapt_channel_l(mu);
            if self.stereo_active {
                self.adapt_channel_r(mu);
            }
        }

        // Final drain block: clear circular history & predicted echo once before bypassing FFTs.
        if ref_silent && self.far_silent_blocks >= AEC_SILENT_CLEAR_BLOCKS {
            self.ref_prev.fill(0.0);
            for p in 0..AEC_PARTITIONS {
                self.x_hist_re[p].fill(0.0);
                self.x_hist_im[p].fill(0.0);
            }
            self.total_power.fill(0.0);
            self.echo_est_l.fill(0.0);
            self.echo_est_r.fill(0.0);
            self.far_energy_avg = 0.0;
            return;
        }

        // 2. Push the just-completed overlap-save reference block `[ref_prev, ref_cur]` into `x_hist`.
        self.fft_re[..AEC_BLOCK].copy_from_slice(&self.ref_prev);
        self.fft_re[AEC_BLOCK..].copy_from_slice(&self.ref_cur);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.ref_prev.copy_from_slice(&self.ref_cur);

        self.x_head = (self.x_head + AEC_PARTITIONS - 1) % AEC_PARTITIONS;
        for f in 0..AEC_BINS {
            self.x_hist_re[self.x_head][f] = sanitize_sample(self.fft_re[f]);
            self.x_hist_im[self.x_head][f] = sanitize_sample(self.fft_im[f]);
            let mut sum_p = 0.0f32;
            for p in 0..AEC_PARTITIONS {
                let xr = self.x_hist_re[p][f];
                let xi = self.x_hist_im[p][f];
                sum_p += xr * xr + xi * xi;
            }
            self.total_power[f] = if !self.total_power[f].is_finite() || !sum_p.is_finite() {
                if sum_p.is_finite() {
                    sum_p
                } else {
                    0.0
                }
            } else {
                0.7 * self.total_power[f] + 0.3 * sum_p
            };
        }

        // 3. Precompute `echo_est` for the NEXT 128-sample frame (strictly causal, 0 added latency).
        if !hard_reset {
            self.predict_echo_l();
            if self.stereo_active {
                self.predict_echo_r();
            }
        }
    }

    fn adapt_channel_l(&mut self, mu: f32) {
        self.fft_re[..AEC_BLOCK].fill(0.0);
        self.fft_re[AEC_BLOCK..].copy_from_slice(&self.err_l);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.err_re.copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.err_im.copy_from_slice(&self.fft_im[..AEC_BINS]);

        let mut norm_step = [0.0f32; AEC_BINS];
        for (dst, &power) in norm_step.iter_mut().zip(&self.total_power) {
            *dst = mu / (power + AEC_REG_EPS);
        }

        for p in 0..AEC_PARTITIONS {
            let h = (self.x_head + p) % AEC_PARTITIONS;
            for f in 0..AEC_BINS {
                let step = norm_step[f];
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                let er = self.err_re[f];
                let ei = self.err_im[f];
                // conj(X) * E = (xr - j xi)(er + j ei) = (xr*er + xi*ei) + j(xr*ei - xi*er)
                let gr = (xr * er + xi * ei) * step;
                let gi = (xr * ei - xi * er) * step;
                self.w_l_re[p][f] =
                    sanitize_sample(self.w_l_re[p][f] * AEC_LEAKAGE + gr).clamp(-4.0, 4.0);
                self.w_l_im[p][f] =
                    sanitize_sample(self.w_l_im[p][f] * AEC_LEAKAGE + gi).clamp(-4.0, 4.0);
            }
        }

        // Round-robin causal overlap-save constraint projection (zero upper half in time domain).
        for _ in 0..AEC_CONSTRAIN_PER_FRAME {
            let p = self.constrain_cursor % AEC_PARTITIONS;
            self.constrain_cursor = (self.constrain_cursor + 1) % AEC_PARTITIONS;
            self.constrain_partition_l(p);
        }
    }

    fn adapt_channel_r(&mut self, mu: f32) {
        self.fft_re[..AEC_BLOCK].fill(0.0);
        self.fft_re[AEC_BLOCK..].copy_from_slice(&self.err_r);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.err_re.copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.err_im.copy_from_slice(&self.fft_im[..AEC_BINS]);

        let mut norm_step = [0.0f32; AEC_BINS];
        for (dst, &power) in norm_step.iter_mut().zip(&self.total_power) {
            *dst = mu / (power + AEC_REG_EPS);
        }

        for p in 0..AEC_PARTITIONS {
            let h = (self.x_head + p) % AEC_PARTITIONS;
            for f in 0..AEC_BINS {
                let step = norm_step[f];
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                let er = self.err_re[f];
                let ei = self.err_im[f];
                let gr = (xr * er + xi * ei) * step;
                let gi = (xr * ei - xi * er) * step;
                self.w_r_re[p][f] =
                    sanitize_sample(self.w_r_re[p][f] * AEC_LEAKAGE + gr).clamp(-4.0, 4.0);
                self.w_r_im[p][f] =
                    sanitize_sample(self.w_r_im[p][f] * AEC_LEAKAGE + gi).clamp(-4.0, 4.0);
            }
        }
        for _ in 0..AEC_CONSTRAIN_PER_FRAME {
            let p = self.constrain_cursor_r % AEC_PARTITIONS;
            self.constrain_cursor_r = (self.constrain_cursor_r + 1) % AEC_PARTITIONS;
            self.constrain_partition_r(p);
        }
    }

    fn constrain_partition_l(&mut self, p: usize) {
        self.fft_re[..AEC_BINS].copy_from_slice(&self.w_l_re[p]);
        self.fft_im[..AEC_BINS].copy_from_slice(&self.w_l_im[p]);
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.w_l_re[p][f];
            self.fft_im[AEC_FFT - f] = -self.w_l_im[p][f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.fft_re[AEC_BLOCK..].fill(0.0);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        for f in 0..AEC_BINS {
            self.w_l_re[p][f] = sanitize_sample(self.fft_re[f]).clamp(-4.0, 4.0);
            self.w_l_im[p][f] = sanitize_sample(self.fft_im[f]).clamp(-4.0, 4.0);
        }
    }

    fn constrain_partition_r(&mut self, p: usize) {
        self.fft_re[..AEC_BINS].copy_from_slice(&self.w_r_re[p]);
        self.fft_im[..AEC_BINS].copy_from_slice(&self.w_r_im[p]);
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.w_r_re[p][f];
            self.fft_im[AEC_FFT - f] = -self.w_r_im[p][f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.fft_re[AEC_BLOCK..].fill(0.0);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        for f in 0..AEC_BINS {
            self.w_r_re[p][f] = sanitize_sample(self.fft_re[f]).clamp(-4.0, 4.0);
            self.w_r_im[p][f] = sanitize_sample(self.fft_im[f]).clamp(-4.0, 4.0);
        }
    }

    fn predict_echo_l(&mut self) {
        for f in 0..AEC_BINS {
            let mut yr = 0.0f32;
            let mut yi = 0.0f32;
            for p in 0..AEC_PARTITIONS {
                let h = (self.x_head + p) % AEC_PARTITIONS;
                let wr = self.w_l_re[p][f];
                let wi = self.w_l_im[p][f];
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                yr += wr * xr - wi * xi;
                yi += wr * xi + wi * xr;
            }
            self.fft_re[f] = yr;
            self.fft_im[f] = yi;
        }
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.fft_re[f];
            self.fft_im[AEC_FFT - f] = -self.fft_im[f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        for (dst, &src) in self.echo_est_l.iter_mut().zip(&self.fft_re[AEC_BLOCK..]) {
            *dst = sanitize_sample(src).clamp(-1.5, 1.5);
        }
    }

    fn predict_echo_r(&mut self) {
        for f in 0..AEC_BINS {
            let mut yr = 0.0f32;
            let mut yi = 0.0f32;
            for p in 0..AEC_PARTITIONS {
                let h = (self.x_head + p) % AEC_PARTITIONS;
                let wr = self.w_r_re[p][f];
                let wi = self.w_r_im[p][f];
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                yr += wr * xr - wi * xi;
                yi += wr * xi + wi * xr;
            }
            self.fft_re[f] = yr;
            self.fft_im[f] = yi;
        }
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.fft_re[f];
            self.fft_im[AEC_FFT - f] = -self.fft_im[f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        for (dst, &src) in self.echo_est_r.iter_mut().zip(&self.fft_re[AEC_BLOCK..]) {
            *dst = sanitize_sample(src).clamp(-1.5, 1.5);
        }
    }
}

/// One adaptive high-Q notch slot inside the feedback destroyer.
#[derive(Debug, Clone, Copy)]
struct NotchSlot {
    active: bool,
    freq_hz: f32,
    depth_db: f32,
    hold_hops: u32,
    left: Biquad,
    right: Biquad,
}

impl Default for NotchSlot {
    fn default() -> Self {
        Self {
            active: false,
            freq_hz: 1_000.0,
            depth_db: 0.0,
            hold_hops: 0,
            left: Biquad::new(),
            right: Biquad::new(),
        }
    }
}

impl NotchSlot {
    fn clear(&mut self) {
        self.active = false;
        self.depth_db = 0.0;
        self.hold_hops = 0;
        self.left.set_coefficients(BiquadCoefficients::IDENTITY);
        self.right.set_coefficients(BiquadCoefficients::IDENTITY);
        self.left.reset();
        self.right.reset();
    }

    fn update_filter(&mut self, sr: f32) {
        if self.active && self.depth_db > 0.25 {
            let c = BiquadCoefficients::peaking(self.freq_hz, -self.depth_db, NOTCH_Q, sr);
            self.left.set_coefficients(c);
            self.right.set_coefficients(c);
        } else {
            self.left.set_coefficients(BiquadCoefficients::IDENTITY);
            self.right.set_coefficients(BiquadCoefficients::IDENTITY);
        }
    }
}

/// Adaptive 8-notch howling suppressor using a 1024-pt Hann FFT prominence & persistence tracker.
#[derive(Debug, Clone)]
struct NotchBankState {
    ring: [f32; DET_FFT],
    write_pos: usize,
    hop_count: usize,
    window: [f32; DET_FFT],
    cos_tw: [f32; DET_HALF],
    sin_tw: [f32; DET_HALF],
    fft_re: [f32; DET_FFT],
    fft_im: [f32; DET_FFT],
    bin_db: [f32; DET_HALF],
    bin_persist: [u8; DET_HALF],
    notches: [NotchSlot; MAX_FEEDBACK_NOTCHES],
}

impl NotchBankState {
    fn new() -> Self {
        let mut window = [0.0f32; DET_FFT];
        let denom = (DET_FFT - 1) as f32;
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * i as f32 / denom).cos());
        }
        let (cos_tw, sin_tw) = build_twiddles::<DET_HALF>(DET_FFT);
        Self {
            ring: [0.0; DET_FFT],
            write_pos: 0,
            hop_count: 0,
            window,
            cos_tw,
            sin_tw,
            fft_re: [0.0; DET_FFT],
            fft_im: [0.0; DET_FFT],
            bin_db: [-120.0; DET_HALF],
            bin_persist: [0; DET_HALF],
            notches: [NotchSlot::default(); MAX_FEEDBACK_NOTCHES],
        }
    }

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.hop_count = 0;
        self.bin_db.fill(-120.0);
        self.bin_persist.fill(0);
        for slot in &mut self.notches {
            slot.clear();
        }
    }

    fn retune_all(&mut self, sr: f32) {
        for slot in &mut self.notches {
            if slot.active {
                slot.update_filter(sr);
            }
        }
    }

    fn active_count(&self) -> usize {
        self.notches
            .iter()
            .filter(|s| s.active && s.depth_db > 0.25)
            .count()
    }

    #[inline]
    fn process_sample(&mut self, l: f32, r: f32, sr: f32, strength: f32) -> (f32, f32) {
        let mut ol = l;
        let mut or = r;
        for slot in &mut self.notches {
            if slot.active && slot.depth_db > 0.25 {
                ol = slot.left.process(ol);
                or = slot.right.process(or);
            }
        }
        // Feed the post-notch mono signal into the howling detector so sustained peaks that
        // survive existing notches deepen cleanly until they stop ringing.
        let mono = 0.5 * (ol + or);
        self.ring[self.write_pos] = mono;
        self.write_pos = (self.write_pos + 1) & (DET_FFT - 1);
        self.hop_count += 1;
        if self.hop_count >= DET_HOP {
            self.hop_count = 0;
            self.analyze_hop(sr, strength);
        }
        (ol, or)
    }

    fn analyze_hop(&mut self, sr: f32, strength: f32) {
        if strength <= 0.01 {
            self.bin_persist.fill(0);
            for slot in &mut self.notches {
                if !slot.active {
                    continue;
                }
                slot.hold_hops = 0;
                slot.depth_db = (slot.depth_db - 0.5).max(0.0);
                if slot.depth_db <= 0.25 {
                    slot.clear();
                } else {
                    slot.update_filter(sr);
                }
            }
            return;
        }
        let start = self.write_pos;
        for i in 0..DET_FFT {
            let s = self.ring[(start + i) & (DET_FFT - 1)];
            self.fft_re[i] = sanitize_sample(s * self.window[i]);
            self.fft_im[i] = 0.0;
        }
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );

        let scale = 4.0 / DET_FFT as f32;
        let df = sr / DET_FFT as f32;
        let min_bin = ((NOTCH_MIN_HZ / df).ceil() as usize).clamp(10, DET_HALF - 12);
        let max_bin = ((NOTCH_MAX_HZ / df).floor() as usize).clamp(min_bin, DET_HALF - 12);

        for bin in (min_bin - 9)..=(max_bin + 9) {
            let re = self.fft_re[bin];
            let im = self.fft_im[bin];
            let mag2 = re * re + im * im;
            let mag = if mag2.is_finite() {
                mag2.sqrt() * scale
            } else {
                0.0
            };
            self.bin_db[bin] = if mag.is_finite() && mag > 1e-6 {
                fast_linear_to_db(mag)
            } else {
                -120.0
            };
        }

        // Sharp tonal prominence threshold (narrowband howl stands far above local neighbors).
        let prominence_db = 16.5 - 5.0 * strength; // ~12.75 dB at default 0.75
        let trigger_hops: u8 = (6.0 - 3.0 * strength).round().clamp(3.0, 6.0) as u8;
        let max_depth_db = 12.0 + 12.0 * strength; // up to 24 dB cut at 100% strength
        let hold_target: u32 = ((15.0 * sr) / DET_HOP as f32).round().max(100.0) as u32;

        let mut best_bin: Option<usize> = None;
        let mut best_prom: f32 = 0.0;

        for bin in min_bin..=max_bin {
            let p = self.bin_db[bin];
            if p < -52.0 {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_sub(1);
                continue;
            }
            // Local maximum check.
            if p < self.bin_db[bin - 1] || p < self.bin_db[bin + 1] {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_sub(1);
                continue;
            }
            // Neighborhood average outside the Hann main lobe (±4..±8 bins).
            let mut sum = 0.0f32;
            for offset in 4..=8 {
                sum += self.bin_db[bin - offset] + self.bin_db[bin + offset];
            }
            let local_avg = sum / 10.0;
            let prom = p - local_avg;
            if prom >= prominence_db {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_add(1).min(32);
                if self.bin_persist[bin] >= trigger_hops && prom > best_prom {
                    best_prom = prom;
                    best_bin = Some(bin);
                }
            } else {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_sub(1);
            }
        }

        // Tick hold & gentle release on existing notches.
        for slot in &mut self.notches {
            if !slot.active {
                continue;
            }
            if slot.hold_hops > 0 {
                slot.hold_hops -= 1;
            } else {
                slot.depth_db = (slot.depth_db - 0.15).max(0.0);
                if slot.depth_db <= 0.25 {
                    slot.clear();
                } else {
                    slot.update_filter(sr);
                }
            }
        }

        // Lock or deepen a notch on the strongest confirmed howling peak this hop.
        if let Some(bin) = best_bin {
            let p_prev = self.bin_db[bin - 1];
            let p_cur = self.bin_db[bin];
            let p_next = self.bin_db[bin + 1];
            let denom = p_prev - 2.0 * p_cur + p_next;
            let delta = if denom.abs() > 1e-4 {
                (0.5 * (p_prev - p_next) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let freq_hz = ((bin as f32 + delta) * df).clamp(NOTCH_MIN_HZ, NOTCH_MAX_HZ);

            // Reuse existing notch within ±3.5% frequency, otherwise claim free/shallowest slot.
            if let Some(slot) = self
                .notches
                .iter_mut()
                .find(|s| s.active && ((s.freq_hz - freq_hz).abs() / freq_hz) < 0.035)
            {
                slot.freq_hz = 0.7 * slot.freq_hz + 0.3 * freq_hz;
                slot.depth_db = (slot.depth_db + 3.5).min(max_depth_db);
                slot.hold_hops = hold_target;
                slot.update_filter(sr);
            } else {
                let idx = self
                    .notches
                    .iter()
                    .position(|s| !s.active)
                    .unwrap_or_else(|| {
                        self.notches
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, s)| s.hold_hops)
                            .map_or(0, |(i, _)| i)
                    });
                let slot = &mut self.notches[idx];
                slot.active = true;
                slot.freq_hz = freq_hz;
                slot.depth_db = 8.0f32.min(max_depth_db);
                slot.hold_hops = hold_target;
                slot.left.reset();
                slot.right.reset();
                slot.update_filter(sr);
            }
        }
    }
}

/// Complete live speaker anti-feedback and karaoke shield processor for one channel.
#[derive(Debug, Clone)]
pub struct AntiFeedbackProcessor {
    sample_rate: f32,
    config: AntiFeedbackConfig,
    hpf_l: Biquad,
    hpf_r: Biquad,
    aec: Option<Box<EchoCancellerState>>,
    notches: Option<Box<NotchBankState>>,
    shift_l: MonoFreqShifter,
    shift_r: MonoFreqShifter,
    osc_cos: f64,
    osc_sin: f64,
    osc_step_cos: f64,
    osc_step_sin: f64,
}

impl Default for AntiFeedbackProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl AntiFeedbackProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(1) as f32;
        let hpf = BiquadCoefficients::high_pass(85.0, 0.707, sr);
        let default_cfg = AntiFeedbackConfig::default();
        let phase_inc =
            std::f64::consts::TAU * f64::from(default_cfg.freq_shift_hz) / f64::from(sr);
        Self {
            sample_rate: sr,
            config: default_cfg,
            hpf_l: Biquad::with_coefficients(hpf),
            hpf_r: Biquad::with_coefficients(hpf),
            aec: None,
            notches: None,
            shift_l: MonoFreqShifter::default(),
            shift_r: MonoFreqShifter::default(),
            osc_cos: 1.0,
            osc_sin: 0.0,
            osc_step_cos: phase_inc.cos(),
            osc_step_sin: phase_inc.sin(),
        }
    }

    pub fn set_config(&mut self, config: &AntiFeedbackConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        let sr_changed = (sr - self.sample_rate).abs() > 0.5;
        let was_enabled = self.config.enabled;

        self.sample_rate = sr;
        self.config = AntiFeedbackConfig {
            enabled: config.enabled,
            strength: if config.strength.is_finite() {
                config.strength.clamp(0.0, 1.0)
            } else {
                0.75
            },
            freq_shift_hz: if config.freq_shift_hz.is_finite() {
                config
                    .freq_shift_hz
                    .clamp(MIN_ANTI_FEEDBACK_SHIFT_HZ, MAX_ANTI_FEEDBACK_SHIFT_HZ)
            } else {
                4.0
            },
            echo_cancel: config.echo_cancel,
            low_latency_mic: config.low_latency_mic,
        };
        let phase_inc =
            std::f64::consts::TAU * f64::from(self.config.freq_shift_hz) / f64::from(sr);
        self.osc_step_cos = phase_inc.cos();
        self.osc_step_sin = phase_inc.sin();

        if sr_changed {
            let hpf = BiquadCoefficients::high_pass(85.0, 0.707, sr);
            self.hpf_l.set_coefficients(hpf);
            self.hpf_r.set_coefficients(hpf);
            if let Some(notches) = self.notches.as_mut() {
                notches.retune_all(sr);
            }
        }
        if self.config.enabled {
            if self.notches.is_none() {
                self.notches = Some(Box::new(NotchBankState::new()));
            }
            if self.config.echo_cancel {
                match self.aec.as_mut() {
                    None => self.aec = Some(Box::new(EchoCancellerState::new())),
                    Some(aec) if self.config.strength <= 0.01 => {
                        aec.echo_est_l.fill(0.0);
                        aec.echo_est_r.fill(0.0);
                    }
                    Some(_) => {}
                }
            } else {
                self.aec = None;
            }
        } else {
            self.notches = None;
            self.aec = None;
            if was_enabled {
                self.reset();
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.config.enabled
    }

    pub fn active_notches(&self) -> usize {
        if self.config.enabled {
            self.notches.as_ref().map_or(0, |n| n.active_count())
        } else {
            0
        }
    }

    pub fn reset(&mut self) {
        self.hpf_l.reset();
        self.hpf_r.reset();
        if let Some(aec) = self.aec.as_mut() {
            aec.reset();
        }
        if let Some(notches) = self.notches.as_mut() {
            notches.reset();
        }
        self.shift_l.reset();
        self.shift_r.reset();
        self.osc_cos = 1.0;
        self.osc_sin = 0.0;
    }

    /// Processes a stereo mic block in place with optional mono non-mic speaker reference.
    /// Zero heap allocations; sanitizes non-finite input.
    pub fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        speaker_ref: Option<&[f32]>,
    ) {
        if !self.config.enabled {
            return;
        }
        let n = left.len().min(right.len());
        let sr = self.sample_rate;
        let strength = self.config.strength;
        let do_shift = self.config.freq_shift_hz > 0.05;
        let do_aec = self.config.echo_cancel
            && speaker_ref.is_some()
            && self.aec.is_some()
            && strength > 0.01;
        let mut cos_p = self.osc_cos;
        let mut sin_p = self.osc_sin;
        let d_cos = self.osc_step_cos;
        let d_sin = self.osc_step_sin;

        for i in 0..n {
            let mut l = sanitize_sample(left[i]).clamp(-4.0, 4.0);
            let mut r = sanitize_sample(right[i]).clamp(-4.0, 4.0);

            // 1. 85 Hz sub-bass / desk rumble guard.
            l = self.hpf_l.process(l);
            r = self.hpf_r.process(r);

            // 2. Zero-latency non-mic speaker echo cancellation (PBFDAF).
            if do_aec {
                if let Some(aec) = self.aec.as_mut() {
                    let ref_s = speaker_ref
                        .and_then(|buf| buf.get(i).copied())
                        .map_or(0.0, |v| sanitize_sample(v).clamp(-4.0, 4.0));
                    let (el, er) = aec.process_sample(l, r, ref_s, strength);
                    l = el;
                    r = er;
                }
            }

            // 3. Adaptive 8-notch howling suppressor.
            if let Some(notches) = self.notches.as_mut() {
                let (nl, nr) = notches.process_sample(l, r, sr, strength);
                l = nl;
                r = nr;
            }

            // 4. Subtle SSB frequency shift via coupled quadrature phasor (zero per-sample trig).
            if do_shift {
                l = self.shift_l.process(l, cos_p as f32, sin_p as f32);
                r = self.shift_r.process(r, cos_p as f32, sin_p as f32);
                let next_cos = cos_p * d_cos - sin_p * d_sin;
                let next_sin = sin_p * d_cos + cos_p * d_sin;
                cos_p = next_cos;
                sin_p = next_sin;
            }

            left[i] = sanitize_sample(l);
            right[i] = sanitize_sample(r);
        }

        if do_shift {
            let mag2 = cos_p * cos_p + sin_p * sin_p;
            if mag2.is_finite() && mag2 > 1e-6 {
                let inv = 1.0 / mag2.sqrt();
                self.osc_cos = cos_p * inv;
                self.osc_sin = sin_p * inv;
            } else {
                self.osc_cos = 1.0;
                self.osc_sin = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: &[f32]) -> f32 {
        let sum: f32 = samples.iter().map(|&x| x * x).sum();
        (sum / samples.len().max(1) as f32).sqrt()
    }

    fn dft_mag(samples: &[f32], freq_hz: f32, sr: f32) -> f32 {
        let n = samples.len() as f32;
        let mut re = 0.0f32;
        let mut im = 0.0f32;
        for (i, &x) in samples.iter().enumerate() {
            let angle = TAU * freq_hz * i as f32 / sr;
            re += x * angle.cos();
            im -= x * angle.sin();
        }
        (re * re + im * im).sqrt() * 2.0 / n
    }

    #[test]
    fn disabled_is_exact_passthrough() {
        let mut af = AntiFeedbackProcessor::new(48_000);
        let mut l = vec![0.123, -0.456, 0.789, 0.0];
        let mut r = vec![-0.321, 0.654, -0.987, 0.1];
        let orig_l = l.clone();
        let orig_r = r.clone();
        let spk = vec![0.5; 4];
        af.process_block(&mut l, &mut r, Some(&spk));
        assert_eq!(l, orig_l);
        assert_eq!(r, orig_r);
        assert_eq!(af.active_notches(), 0);
    }

    #[test]
    fn ssb_frequency_shifter_shifts_upward_with_clean_sideband_rejection() {
        let sr = 48_000.0f32;
        let mut af = AntiFeedbackProcessor::new(sr as u32);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.0, // disable adaptive notch so we measure pure frequency shifter
                freq_shift_hz: 5.0,
                echo_cancel: false,
                low_latency_mic: true,
            },
            sr as u32,
        );
        // 1.25 s of 1000 Hz sine; evaluate exact 1.000 s (48,000-sample) steady-state window
        // so 995 / 1000 / 1005 Hz land on exact integer cycles (zero rectangular-window leakage).
        let total = 60_000usize;
        let mut l: Vec<f32> = (0..total)
            .map(|i| (TAU * 1_000.0 * i as f32 / sr).sin() * 0.5)
            .collect();
        let mut r = l.clone();
        for chunk_start in (0..total).step_by(256) {
            let end = (chunk_start + 256).min(total);
            af.process_block(&mut l[chunk_start..end], &mut r[chunk_start..end], None);
        }
        let tail = &l[12_000..];
        let mag_up = dft_mag(tail, 1_005.0, sr);
        let mag_down = dft_mag(tail, 995.0, sr);
        let mag_orig = dft_mag(tail, 1_000.0, sr);
        assert!(mag_up > 0.45, "expected strong +5 Hz tone, got {mag_up}");
        let rejection_db = 20.0 * (mag_up / mag_down.max(1e-7)).log10();
        assert!(
            rejection_db > 40.0,
            "expected > 40 dB lower-sideband image rejection, got {rejection_db:.1} dB (up={mag_up}, down={mag_down}, orig={mag_orig})"
        );
    }

    #[test]
    fn adaptive_notch_suppresses_sustained_howling_tone() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.85,
                freq_shift_hz: 0.0, // isolate notch destroyer
                echo_cancel: false,
                low_latency_mic: true,
            },
            sr,
        );
        let total = 24_000usize; // 0.5 s
        let mut l: Vec<f32> = (0..total)
            .map(|i| (TAU * 2_450.0 * i as f32 / sr as f32).sin() * 0.4)
            .collect();
        let mut r = l.clone();
        let in_rms = rms(&l[total - 4096..]);
        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(&mut l[start..end], &mut r[start..end], None);
        }
        let out_rms = rms(&l[total - 4096..]);
        let cut_db = 20.0 * (in_rms / out_rms.max(1e-7)).log10();
        assert!(
            af.active_notches() >= 1,
            "expected at least 1 active feedback notch"
        );
        assert!(
            cut_db > 12.0,
            "expected > 12 dB howling attenuation, got {cut_db:.1} dB (in={in_rms}, out={out_rms})"
        );
    }

    #[test]
    fn aec_cancels_multi_tap_room_speaker_echo_by_over_15_db() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.8,
                freq_shift_hz: 0.0, // isolate PBFDAF AEC
                echo_cancel: true,
                low_latency_mic: true,
            },
            sr,
        );

        // Deterministic broadband pseudo-music speaker reference (LCG white/pink mix).
        let total = 96_000usize; // 2.0 seconds
        let mut seed = 0x1234_5678u32;
        let mut speaker_ref = vec![0.0f32; total];
        let mut lp = 0.0f32;
        for s in &mut speaker_ref {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = ((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0;
            lp = 0.7 * lp + 0.3 * white;
            *s = (0.4 * white + 0.6 * lp) * 0.5;
        }

        // Simulated room acoustic path: 280-sample direct + 640-sample early reflection.
        let mut mic_l = vec![0.0f32; total];
        for i in 0..total {
            let d1 = if i >= 280 { speaker_ref[i - 280] } else { 0.0 };
            let d2 = if i >= 640 { speaker_ref[i - 640] } else { 0.0 };
            mic_l[i] = 0.55 * d1 - 0.22 * d2;
        }
        let mut mic_r = mic_l.clone();
        let tail_start = total - 16_000;
        let echo_in_rms = rms(&mic_l[tail_start..]);

        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(
                &mut mic_l[start..end],
                &mut mic_r[start..end],
                Some(&speaker_ref[start..end]),
            );
        }
        let residual_rms = rms(&mic_l[tail_start..]);
        let erle_db = 20.0 * (echo_in_rms / residual_rms.max(1e-7)).log10();
        assert!(
            erle_db > 15.0,
            "expected > 15 dB ERLE speaker echo cancellation, got {erle_db:.1} dB (in={echo_in_rms}, out={residual_rms})"
        );
    }

    #[test]
    fn aec_preserves_near_end_singing_during_double_talk() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.8,
                freq_shift_hz: 0.0,
                echo_cancel: true,
                low_latency_mic: true,
            },
            sr,
        );

        let total = 96_000usize;
        let mut seed = 0xCAFE_BABEu32;
        let mut speaker_ref = vec![0.0f32; total];
        for s in &mut speaker_ref {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *s = (((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0) * 0.35;
        }
        // First 1.2s: echo only so room path converges; last 0.8s: singer enters at 440 Hz.
        let vocal_start = 57_600usize;
        let mut mic_l = vec![0.0f32; total];
        for i in 0..total {
            let echo = if i >= 300 {
                0.5 * speaker_ref[i - 300]
            } else {
                0.0
            };
            let vocal = if i >= vocal_start {
                (TAU * 440.0 * i as f32 / sr as f32).sin() * 0.35
            } else {
                0.0
            };
            mic_l[i] = echo + vocal;
        }
        let mut mic_r = mic_l.clone();
        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(
                &mut mic_l[start..end],
                &mut mic_r[start..end],
                Some(&speaker_ref[start..end]),
            );
        }
        // Singer's 440 Hz fundamental must survive cleanly during double-talk.
        let vocal_tail = &mic_l[vocal_start + 8_000..];
        let vocal_mag = dft_mag(vocal_tail, 440.0, sr as f32);
        assert!(
            vocal_mag > 0.25,
            "near-end singing must survive double-talk AEC cleanly, got {vocal_mag}"
        );
    }

    #[test]
    fn closed_loop_speaker_feedback_stays_stabilized_and_never_blows_up() {
        // Real acoustic speaker-room feedback loop: broadband room coupling (0.55x) plus
        // a resonant speaker/room mode at 1800 Hz (+7.5 dB, Q=8 -> open-loop peak ~1.3x > 1.0).
        let run_room_loop = |anti_feedback_on: bool| -> f32 {
            let sr = 48_000u32;
            let delay = 320usize;
            let mut af = AntiFeedbackProcessor::new(sr);
            af.set_config(
                &AntiFeedbackConfig {
                    enabled: anti_feedback_on,
                    strength: 0.9,
                    freq_shift_hz: 4.5,
                    echo_cancel: false,
                    low_latency_mic: true,
                },
                sr,
            );
            let mut room_resonance = Biquad::with_coefficients(BiquadCoefficients::peaking(
                1_800.0, 7.5, 8.0, sr as f32,
            ));
            let mut room_buf = vec![0.0f32; delay];
            let mut room_pos = 0usize;
            let mut l = [0.0f32; 256];
            let mut r = [0.0f32; 256];
            let mut tail_peak = 0.0f32;

            for block in 0..240 {
                for j in 0..256 {
                    let global = block * 256 + j;
                    let excite = if global < 120 {
                        (TAU * 1_800.0 * global as f32 / sr as f32).sin() * 0.12
                    } else {
                        0.0
                    };
                    let fb = room_resonance.process(room_buf[room_pos] * 0.55);
                    let mic = (excite + fb).clamp(-2.0, 2.0);
                    l[j] = mic;
                    r[j] = mic;
                    room_pos = (room_pos + 1) % delay;
                }
                af.process_block(&mut l, &mut r, None);
                let write_start = (room_pos + delay - (256 % delay)) % delay;
                for (j, &sample) in l.iter().enumerate() {
                    let idx = (write_start + j) % delay;
                    room_buf[idx] = sample;
                    if block >= 200 {
                        tail_peak = tail_peak.max(sample.abs());
                    }
                }
            }
            tail_peak
        };

        let unprotected_peak = run_room_loop(false);
        let protected_peak = run_room_loop(true);
        assert!(
            unprotected_peak > 1.5,
            "baseline room loop must actually howl without anti-feedback, got {unprotected_peak}"
        );
        assert!(
            protected_peak.is_finite() && protected_peak < 0.05,
            "anti-feedback must stabilize resonant speaker howling (baseline={unprotected_peak}, protected={protected_peak})"
        );
    }

    #[test]
    fn lazy_buffers_allocate_on_enable_and_free_on_disable() {
        let mut af = AntiFeedbackProcessor::new(48_000);
        assert!(af.aec.is_none() && af.notches.is_none());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                echo_cancel: false,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_some() && af.aec.is_none());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                echo_cancel: true,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_some() && af.aec.is_some());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                echo_cancel: false,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_some() && af.aec.is_none());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: false,
                echo_cancel: true,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_none() && af.aec.is_none());
        af.reset();
        assert!(af.notches.is_none() && af.aec.is_none());
    }

    #[test]
    fn non_finite_and_extreme_inputs_stay_finite() {
        let mut af = AntiFeedbackProcessor::new(48_000);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 1.0,
                freq_shift_hz: 5.0,
                echo_cancel: true,
                low_latency_mic: true,
            },
            48_000,
        );
        let mut l = vec![f32::NAN, f32::INFINITY, -f32::INFINITY, 1e12, -1e12, 1e-30];
        let mut r = vec![f32::INFINITY, f32::NAN, 1e-30, -1e12, 1e12, 0.25];
        let spk = vec![f32::NAN, 1e9, f32::INFINITY, -0.5, 0.5, 0.0];
        for _ in 0..40 {
            af.process_block(&mut l, &mut r, Some(&spk));
            assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        }
    }

    #[test]
    fn aec_right_channel_constrains_odd_partitions() {
        let mut aec = EchoCancellerState::new();
        // Inject a non-causal time-domain impulse (upper half of block) into odd partition 1 of w_r.
        aec.fft_re.fill(0.0);
        aec.fft_im.fill(0.0);
        aec.fft_re[10] = 0.5; // causal lower half (must survive)
        aec.fft_re[AEC_BLOCK + 10] = 1.0; // non-causal upper half (must be zeroed by constraint)
        fft_radix2(&mut aec.fft_re, &mut aec.fft_im, &aec.cos_tw, &aec.sin_tw);
        aec.w_r_re[1].copy_from_slice(&aec.fft_re[..AEC_BINS]);
        aec.w_r_im[1].copy_from_slice(&aec.fft_im[..AEC_BINS]);

        // One adapt_channel_r call with mu = 0 constrains partitions 0 and 1 via constrain_cursor_r.
        aec.adapt_channel_r(0.0);
        assert_eq!(aec.constrain_cursor_r, AEC_CONSTRAIN_PER_FRAME);

        // Transform w_r[1] back to time domain and verify upper half is zeroed while lower half survives.
        aec.fft_re[..AEC_BINS].copy_from_slice(&aec.w_r_re[1]);
        aec.fft_im[..AEC_BINS].copy_from_slice(&aec.w_r_im[1]);
        for f in 1..(AEC_BINS - 1) {
            aec.fft_re[AEC_FFT - f] = aec.w_r_re[1][f];
            aec.fft_im[AEC_FFT - f] = -aec.w_r_im[1][f];
        }
        ifft_radix2(&mut aec.fft_re, &mut aec.fft_im, &aec.cos_tw, &aec.sin_tw);
        let upper_peak = aec.fft_re[AEC_BLOCK..]
            .iter()
            .map(|x| x.abs())
            .fold(0.0f32, f32::max);
        assert!(
            upper_peak < 1e-5,
            "right-channel odd partition upper half must be constrained to 0, got {upper_peak}"
        );
        assert!(
            (aec.fft_re[10] - 0.5).abs() < 1e-4,
            "causal lower half tap must be preserved, got {}",
            aec.fft_re[10]
        );
    }

    #[test]
    fn notch_q_26_is_preserved_and_active_notches_decay_at_zero_strength() {
        // Verify cookbook Q clamp allows NOTCH_Q = 26.0 (narrower than Q = 20.0).
        let c26 = BiquadCoefficients::peaking(1_000.0, -24.0, NOTCH_Q, 48_000.0);
        let c20 = BiquadCoefficients::peaking(1_000.0, -24.0, 20.0, 48_000.0);
        assert_ne!(c26, c20, "NOTCH_Q=26.0 must not be clamped to 20.0");
        assert!(
            c26.magnitude_db(1_040.0, 48_000.0) > c20.magnitude_db(1_040.0, 48_000.0),
            "Q=26 notch must be narrower off-center than Q=20"
        );

        // Lock a notch at 2450 Hz, then turn strength to 0.0 -> notch must decay cleanly to 0.
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.85,
                freq_shift_hz: 0.0,
                echo_cancel: false,
                low_latency_mic: true,
            },
            sr,
        );
        let total = 24_000usize;
        let mut l: Vec<f32> = (0..total)
            .map(|i| (TAU * 2_450.0 * i as f32 / sr as f32).sin() * 0.4)
            .collect();
        let mut r = l.clone();
        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(&mut l[start..end], &mut r[start..end], None);
        }
        assert!(af.active_notches() >= 1);

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.0,
                freq_shift_hz: 0.0,
                echo_cancel: false,
                low_latency_mic: true,
            },
            sr,
        );
        let mut zl = vec![0.0f32; 256];
        let mut zr = vec![0.0f32; 256];
        for _ in 0..100 {
            zl.fill(0.0);
            zr.fill(0.0);
            af.process_block(&mut zl, &mut zr, None);
        }
        assert_eq!(
            af.active_notches(),
            0,
            "active notches must decay cleanly when strength is lowered to 0.0"
        );
    }

    #[test]
    fn aec_impulse_spike_and_silence_stays_bounded_without_static() {
        let mut aec = EchoCancellerState::new();
        let mut seed = 0x55AA_1234u32;

        // Block 0: extreme 1e20 spikes on mic and speaker_ref.
        for i in 0..AEC_BLOCK {
            let spike = if i & 1 == 0 { 1e20 } else { -1e20 };
            let (el, er) = aec.process_sample(spike, -spike, spike, 1.0);
            assert!(el.is_finite() && el.abs() <= 4.0);
            assert!(er.is_finite() && er.abs() <= 4.0);
        }
        assert!(aec.far_energy_avg.is_finite());

        // Blocks 1..17: loud broadband speaker transient while mic is silent.
        for _ in 0..16 {
            for _ in 0..AEC_BLOCK {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let ref_s = ((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0;
                let (el, er) = aec.process_sample(0.0, 0.0, ref_s, 1.0);
                assert!(el.is_finite() && el.abs() <= 1.5);
                assert!(er.is_finite() && er.abs() <= 1.5);
            }
        }

        // Blocks 17..52: pure silence must drain cleanly with zero static.
        let mut tail_peak = 0.0f32;
        for blk in 0..35 {
            for _ in 0..AEC_BLOCK {
                let (el, er) = aec.process_sample(0.0, 0.0, 0.0, 1.0);
                assert!(el.is_finite() && el.abs() <= 1.5);
                assert!(er.is_finite() && er.abs() <= 1.5);
                if blk == 34 {
                    tail_peak = tail_peak.max(el.abs()).max(er.abs());
                }
            }
        }
        assert!(
            tail_peak < 1e-6,
            "expected silent tail after spike+transient, got {tail_peak}"
        );
        assert!(aec.far_energy_avg.is_finite());
        assert!(aec.total_power.iter().all(|&p| p.is_finite() && p >= 0.0));
        for p in 0..AEC_PARTITIONS {
            assert!(aec.w_l_re[p]
                .iter()
                .chain(&aec.w_l_im[p])
                .chain(&aec.w_r_re[p])
                .chain(&aec.w_r_im[p])
                .all(|&w| w.is_finite() && w.abs() <= 4.0));
        }
    }

    #[test]
    fn aec_forced_divergence_freezes_adaptation_and_zeros_weights() {
        let mut aec = EchoCancellerState::new();
        aec.far_energy_avg = f32::INFINITY;
        aec.x_hist_re[0].fill(1.0);
        aec.total_power.fill(1.0);
        aec.w_l_re[0].fill(2.0);
        aec.w_r_re[0].fill(2.0);
        aec.echo_est_l.fill(1.0);
        aec.echo_est_r.fill(1.0);

        // Severe divergence (err_e = 128 >> 16 * 0 + 1e-4) must immediately zero weights & echo_est.
        for _ in 0..AEC_BLOCK {
            let (el, er) = aec.process_sample(0.0, 0.0, 0.5, 1.0);
            assert!(el.is_finite() && er.is_finite());
        }
        assert!(aec.far_energy_avg.is_finite());
        assert_eq!(aec.diverge_streak, 0);
        assert!(aec
            .echo_est_l
            .iter()
            .chain(&aec.echo_est_r)
            .all(|&v| v == 0.0));
        for p in 0..AEC_PARTITIONS {
            assert!(aec.w_l_re[p]
                .iter()
                .chain(&aec.w_l_im[p])
                .chain(&aec.w_r_re[p])
                .chain(&aec.w_r_im[p])
                .all(|&w| w == 0.0));
        }

        // Moderate divergence (4*mic_e < err_e <= 16*mic_e): freeze on 1, damp 0.25 on 2-3, zero on 4.
        aec.far_energy_avg = 1.0;
        aec.x_hist_re[0].fill(1.0);
        aec.total_power.fill(1.0);
        aec.w_l_re[0].fill(1.0);
        aec.w_r_re[0].fill(1.0);
        let expected = [(1u8, 1.0f32), (2, 0.25), (3, 0.0625), (0, 0.0)];
        for (exp_streak, exp_w) in expected {
            aec.echo_est_l.fill(-0.2);
            aec.echo_est_r.fill(-0.2);
            for _ in 0..AEC_BLOCK {
                let _ = aec.process_sample(0.1, 0.1, 0.0, 1.0);
            }
            assert_eq!(aec.diverge_streak, exp_streak);
            assert_eq!(aec.w_l_re[0][0], exp_w);
        }
        assert!(aec
            .echo_est_l
            .iter()
            .chain(&aec.echo_est_r)
            .all(|&v| v == 0.0));
    }

    #[test]
    fn aec_silent_far_end_bypass_skips_work_and_resumes_echo_cancellation() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.8,
                freq_shift_hz: 0.0,
                echo_cancel: true,
                low_latency_mic: true,
            },
            sr,
        );
        let aec_ptr = std::ptr::from_ref(af.aec.as_deref().unwrap());
        let notch_ptr = std::ptr::from_ref(af.notches.as_deref().unwrap());

        // Starts already bypassed on silent speaker from frame 0.
        let head_initial = af.aec.as_ref().unwrap().x_head;
        let mut sl = vec![0.1f32; 512];
        let mut sr_buf = sl.clone();
        let zero_ref = vec![0.0f32; 512];
        af.process_block(&mut sl, &mut sr_buf, Some(&zero_ref));
        assert_eq!(
            af.aec.as_ref().unwrap().x_head,
            head_initial,
            "silent far-end must skip AEC FFT/x_hist updates from frame 0"
        );

        // Phase 1: converge AEC on broadband speaker playback + 280-sample room echo.
        let converge = 72_000usize; // 1.5 s
        let mut seed = 0x1357_9BDFu32;
        let mut next_ref = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0) * 0.45
        };
        let spk1: Vec<f32> = (0..converge).map(|_| next_ref()).collect();
        let mut mic_l1: Vec<f32> = (0..converge)
            .map(|i| if i >= 280 { 0.55 * spk1[i - 280] } else { 0.0 })
            .collect();
        let mut mic_r1 = mic_l1.clone();
        let in_rms1 = rms(&mic_l1[converge - 12_000..]);
        for start in (0..converge).step_by(256) {
            let end = (start + 256).min(converge);
            af.process_block(
                &mut mic_l1[start..end],
                &mut mic_r1[start..end],
                Some(&spk1[start..end]),
            );
        }
        let erle1 = 20.0 * (in_rms1 / rms(&mic_l1[converge - 12_000..]).max(1e-7)).log10();
        assert!(
            erle1 > 15.0,
            "initial ERLE must exceed 15 dB, got {erle1:.1} dB"
        );
        assert_eq!(af.aec.as_ref().unwrap().far_silent_blocks, 0);

        // Phase 2: speaker goes silent for > P+1 blocks while user sings 440 Hz; AEC must enter
        // silent bypass (x_head stops moving) and keep near-end vocal clean without clicks.
        let silent_drain = (AEC_SILENT_CLEAR_BLOCKS as usize + 4) * AEC_BLOCK;
        let mut vocal_l: Vec<f32> = (0..silent_drain)
            .map(|i| (TAU * 440.0 * i as f32 / sr as f32).sin() * 0.3)
            .collect();
        let mut vocal_r = vocal_l.clone();
        let silent_ref = vec![0.0f32; silent_drain];
        for start in (0..silent_drain).step_by(256) {
            let end = (start + 256).min(silent_drain);
            af.process_block(
                &mut vocal_l[start..end],
                &mut vocal_r[start..end],
                Some(&silent_ref[start..end]),
            );
        }
        let head_bypassed = af.aec.as_ref().unwrap().x_head;
        assert!(
            af.aec.as_ref().unwrap().far_silent_blocks > AEC_SILENT_CLEAR_BLOCKS,
            "expected AEC to enter silent far-end bypass"
        );
        let bypass_probe = 20 * AEC_BLOCK;
        let mut probe_l: Vec<f32> = (0..bypass_probe)
            .map(|i| (TAU * 440.0 * (silent_drain + i) as f32 / sr as f32).sin() * 0.3)
            .collect();
        let mut probe_r = probe_l.clone();
        let probe_ref = vec![0.0f32; bypass_probe];
        for start in (0..bypass_probe).step_by(256) {
            let end = (start + 256).min(bypass_probe);
            af.process_block(
                &mut probe_l[start..end],
                &mut probe_r[start..end],
                Some(&probe_ref[start..end]),
            );
        }
        assert_eq!(
            af.aec.as_ref().unwrap().x_head,
            head_bypassed,
            "x_head must not advance while far-end silent bypass is active"
        );
        assert!(
            dft_mag(&probe_l, 440.0, sr as f32) > 0.25,
            "near-end vocal must pass cleanly during silent far-end bypass"
        );

        // Phase 3: speaker resumes -> learned weights immediately cancel echo by > 15 dB.
        let resume = 24_000usize; // 0.5 s
        let spk2: Vec<f32> = (0..resume).map(|_| next_ref()).collect();
        let mut mic_l2: Vec<f32> = (0..resume)
            .map(|i| if i >= 280 { 0.55 * spk2[i - 280] } else { 0.0 })
            .collect();
        let mut mic_r2 = mic_l2.clone();
        let in_rms2 = rms(&mic_l2[2_000..]);
        for start in (0..resume).step_by(256) {
            let end = (start + 256).min(resume);
            af.process_block(
                &mut mic_l2[start..end],
                &mut mic_r2[start..end],
                Some(&spk2[start..end]),
            );
        }
        let erle2 = 20.0 * (in_rms2 / rms(&mic_l2[2_000..]).max(1e-7)).log10();
        assert_eq!(af.aec.as_ref().unwrap().far_silent_blocks, 0);
        assert_ne!(af.aec.as_ref().unwrap().x_head, head_bypassed);
        assert!(
            erle2 > 15.0,
            "resumed echo cancellation must stay > 15 dB immediately, got {erle2:.1} dB"
        );
        assert_eq!(std::ptr::from_ref(af.aec.as_deref().unwrap()), aec_ptr);
        assert_eq!(
            std::ptr::from_ref(af.notches.as_deref().unwrap()),
            notch_ptr
        );
    }

    #[test]
    fn aec_stereo_hysteresis_ignores_usb_mic_adc_mismatch_and_recovers_to_mono() {
        let mut aec = EchoCancellerState::new();
        let mut seed = 0x9E37_79B9u32;
        let mut next_noise = |amp: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0) * amp
        };

        // 2-ch USB mic with ~1e-4 (-80 dBFS) uncorrelated L/R ADC noise must stay mono.
        for _ in 0..(16 * AEC_BLOCK) {
            let spk = next_noise(0.3);
            let voice = next_noise(0.15);
            let l = voice + next_noise(1e-4);
            let r = voice + next_noise(1e-4);
            let (el, er) = aec.process_sample(l, r, spk, 0.8);
            assert!(el.is_finite() && er.is_finite());
        }
        assert!(
            !aec.stereo_active,
            "~1e-4 (-80 dBFS) USB mic ADC mismatch must not engage dual-channel stereo AEC"
        );

        // True stereo signal (> 2e-3 divergence) engages stereo AEC cleanly.
        for _ in 0..(2 * AEC_BLOCK) {
            let spk = next_noise(0.3);
            let (el, er) = aec.process_sample(0.25, -0.25, spk, 0.8);
            assert!(el.is_finite() && er.is_finite() && el.abs() <= 4.0 && er.abs() <= 4.0);
        }
        assert!(aec.stereo_active);

        // Returning to mono-with-ADC-mismatch stays stereo for AEC_MONO_RECOVER_BLOCKS - 1 blocks,
        // then cleanly relaxes back to single-channel mono AEC on block AEC_MONO_RECOVER_BLOCKS.
        for blk in 0..AEC_MONO_RECOVER_BLOCKS {
            for _ in 0..AEC_BLOCK {
                let spk = next_noise(0.3);
                let voice = next_noise(0.15);
                let l = voice + next_noise(1e-4);
                let r = voice + next_noise(1e-4);
                let (el, er) = aec.process_sample(l, r, spk, 0.8);
                assert!(el.is_finite() && er.is_finite());
            }
            if blk + 1 < AEC_MONO_RECOVER_BLOCKS {
                assert!(aec.stereo_active);
            } else {
                assert!(!aec.stereo_active);
            }
        }
    }

    #[test]
    fn notch_bank_fast_linear_to_db_matches_exact_log10_and_tracks_howl() {
        let sr = 48_000.0f32;
        let mut bank = NotchBankState::new();
        let mut seed = 0x2468_ACE1u32;
        let total = DET_FFT * 4;
        for i in 0..total {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let floor = (((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0) * 0.005;
            let howl = (TAU * 2_450.0 * i as f32 / sr).sin() * 0.35;
            let _ = bank.process_sample(howl + floor, howl + floor, sr, 0.85);
        }

        // Verify bin_db matches exact 20*log10(mag) within 0.005 dB across all analyzed bins.
        let scale = 4.0 / DET_FFT as f32;
        let df = sr / DET_FFT as f32;
        let min_bin = ((NOTCH_MIN_HZ / df).ceil() as usize).clamp(10, DET_HALF - 12);
        let max_bin = ((NOTCH_MAX_HZ / df).floor() as usize).clamp(min_bin, DET_HALF - 12);
        let mut max_err_db = 0.0f32;
        for bin in (min_bin - 9)..=(max_bin + 9) {
            let mag = (bank.fft_re[bin].hypot(bank.fft_im[bin])) * scale;
            let exact = if mag > 1e-6 {
                20.0 * mag.log10()
            } else {
                -120.0
            };
            max_err_db = max_err_db.max((bank.bin_db[bin] - exact).abs());
        }
        assert!(
            max_err_db < 0.005,
            "fast_linear_to_db notch bin error {max_err_db} dB >= 0.005 dB"
        );
        let locked = bank
            .notches
            .iter()
            .find(|s| s.active && (s.freq_hz - 2_450.0).abs() < 15.0);
        assert!(
            locked.is_some(),
            "expected adaptive notch locked near 2450 Hz"
        );
    }
}
