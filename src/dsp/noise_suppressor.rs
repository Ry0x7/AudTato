//! RNNoise (nnnoiseless) neural noise suppression with a fixed 480-sample frame ring.
//!
//! Adds `2 * FRAME_SIZE` samples (20 ms at 48 kHz) of latency while enabled: one frame of
//! buffering plus RNNoise's own overlap-add frame. The dry path is delayed by the same
//! amount so the wet/dry blend stays phase-aligned. Heavy RNNoise state (~180 KB per channel)
//! is lazily allocated at control rate in `set_config` when enabled and freed when disabled;
//! `process_block` performs zero heap allocations.

use nnnoiseless::DenoiseState;

use crate::domain::models::NoiseSuppressionConfig;

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

pub const FRAME_SIZE: usize = DenoiseState::FRAME_SIZE;
const PCM_SCALE: f32 = 32_768.0;
/// Difference threshold (> ~ -96 dBFS in `PCM_SCALE`) so 1-LSB dual-mono mic jitter stays mono.
const STEREO_DIFF_THRESH: f32 = 0.5;
/// Consecutive mono frames (~160 ms at 48 kHz) before releasing the right-channel RNNoise pass.
const MONO_RECOVER_FRAMES: u16 = 16;
/// Peak threshold (< ~ -110 dBFS in `PCM_SCALE`) for deep-silence RNNoise skip.
const SILENCE_PEAK_THRESH: f32 = 0.1;
/// Consecutive deep-silence frames required so overlap-add tail drains before skipping RNNoise.
const SILENCE_SKIP_STREAK: u8 = 3;

#[derive(Clone)]
struct NoiseSuppressorBuffers {
    states: [Box<DenoiseState<'static>>; 2],
    input: [[f32; FRAME_SIZE]; 2],
    wet: [[f32; FRAME_SIZE]; 2],
    /// 4 * FRAME_SIZE capacity holds 20 ms at both 48 kHz (2 * FRAME_SIZE) and 96 kHz (4 * FRAME_SIZE).
    dry: [[f32; 4 * FRAME_SIZE]; 2],
    pos: usize,
    dry_pos: usize,
    /// 96 kHz 2:1 anti-aliasing / anti-imaging biquads and interpolator state.
    lp_in: [Biquad; 2],
    lp_out: [Biquad; 2],
    prev_in_lp: [f32; 2],
    prev_wet: [f32; 2],
    half_phase: bool,
    /// True while processing independent L/R channels; clears after `MONO_RECOVER_FRAMES` mono frames.
    stereo_seen: bool,
    mono_streak: u16,
    silent_frame_streak: u8,
    st_r_ran: bool,
    st_r_needs_prime: bool,
}

impl NoiseSuppressorBuffers {
    fn new_primed() -> Box<Self> {
        let lp = BiquadCoefficients::low_pass(19_500.0, 0.707, 96_000.0);
        let mut lp_in = [Biquad::new(); 2];
        let mut lp_out = [Biquad::new(); 2];
        for i in 0..2 {
            lp_in[i].set_coefficients(lp);
            lp_out[i].set_coefficients(lp);
        }
        let mut buf = Box::new(Self {
            states: [DenoiseState::new(), DenoiseState::new()],
            input: [[0.0; FRAME_SIZE]; 2],
            wet: [[0.0; FRAME_SIZE]; 2],
            dry: [[0.0; 4 * FRAME_SIZE]; 2],
            pos: 0,
            dry_pos: 0,
            lp_in,
            lp_out,
            prev_in_lp: [0.0; 2],
            prev_wet: [0.0; 2],
            half_phase: false,
            stereo_seen: false,
            mono_streak: 0,
            silent_frame_streak: 0,
            st_r_ran: false,
            st_r_needs_prime: false,
        });
        buf.prime();
        buf
    }

    fn clear_realtime(&mut self) {
        for ch in &mut self.input {
            ch.fill(0.0);
        }
        for ch in &mut self.wet {
            ch.fill(0.0);
        }
        for ch in &mut self.dry {
            ch.fill(0.0);
        }
        self.pos = 0;
        self.dry_pos = 0;
        for b in self.lp_in.iter_mut().chain(self.lp_out.iter_mut()) {
            b.reset();
        }
        self.prev_in_lp = [0.0; 2];
        self.prev_wet = [0.0; 2];
        self.half_phase = false;
        self.stereo_seen = false;
        self.mono_streak = 0;
        self.silent_frame_streak = 0;
        self.st_r_ran = false;
        self.st_r_needs_prime = false;
        self.prime();
    }

    fn prime(&mut self) {
        let mut out = [0.0; FRAME_SIZE];
        let silence = [0.0; FRAME_SIZE];
        for state in &mut self.states {
            state.process_frame(&mut out, &silence);
        }
    }

    fn recover_if_wet_corrupt(&mut self, check_stereo: bool) -> bool {
        let wet_limit = 4.0 * PCM_SCALE;
        let bad_l = self.wet[0]
            .iter()
            .any(|&v| !v.is_finite() || v.abs() > wet_limit);
        let bad_r = check_stereo
            && self.wet[1]
                .iter()
                .any(|&v| !v.is_finite() || v.abs() > wet_limit);
        if bad_l || bad_r {
            self.clear_realtime();
            return true;
        }
        false
    }

    fn run_frame(&mut self) {
        let [in_l, in_r] = &mut self.input;
        let [wet_l, wet_r] = &mut self.wet;
        let [st_l, st_r] = &mut self.states;

        let mut peak = 0.0f32;
        let mut stereo_diff = false;
        // Sanitize and clamp before nnnoiseless/easyfft, whose unwrap_unchecked() is UB on NaN.
        for (l, r) in in_l.iter_mut().zip(in_r.iter_mut()) {
            *l = sanitize_sample(*l).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
            *r = sanitize_sample(*r).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
            peak = peak.max(l.abs().max(r.abs()));
            if (*l - *r).abs() > STEREO_DIFF_THRESH {
                stereo_diff = true;
            }
        }

        if peak < SILENCE_PEAK_THRESH {
            self.silent_frame_streak = self.silent_frame_streak.saturating_add(1);
            if self.silent_frame_streak >= SILENCE_SKIP_STREAK {
                wet_l.fill(0.0);
                wet_r.fill(0.0);
                if self.st_r_ran {
                    self.st_r_needs_prime = true;
                }
                if !stereo_diff {
                    self.mono_streak = self.mono_streak.saturating_add(1);
                    if self.mono_streak >= MONO_RECOVER_FRAMES {
                        self.stereo_seen = false;
                    }
                }
                return;
            }
        } else {
            self.silent_frame_streak = 0;
        }

        let was_stereo = self.stereo_seen;
        if stereo_diff {
            self.mono_streak = 0;
            self.stereo_seen = true;
        } else {
            self.mono_streak = self.mono_streak.saturating_add(1);
            if self.mono_streak >= MONO_RECOVER_FRAMES {
                self.stereo_seen = false;
            }
        }

        st_l.process_frame(wet_l, in_l);
        if self.stereo_seen {
            if !was_stereo && self.st_r_needs_prime {
                // Zero-allocation flush of stale right-channel overlap-add state before stereo resumes.
                let mut scratch = [0.0; FRAME_SIZE];
                let silence = [0.0; FRAME_SIZE];
                st_r.process_frame(&mut scratch, &silence);
                st_r.process_frame(&mut scratch, &silence);
                self.st_r_needs_prime = false;
            }
            st_r.process_frame(wet_r, in_r);
            self.st_r_ran = true;
        } else {
            if self.st_r_ran {
                self.st_r_needs_prime = true;
            }
            wet_r.copy_from_slice(wet_l);
        }

        let is_stereo = self.stereo_seen;
        self.recover_if_wet_corrupt(is_stereo);
    }
}

#[derive(Clone)]
pub struct NoiseSuppressor {
    enabled: bool,
    strength: f32,
    sample_rate_ok: bool,
    ratio_2x: bool,
    buffers: Option<Box<NoiseSuppressorBuffers>>,
}

impl std::fmt::Debug for NoiseSuppressor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseSuppressor")
            .field("enabled", &self.enabled)
            .field("strength", &self.strength)
            .field("sample_rate_ok", &self.sample_rate_ok)
            .field("ratio_2x", &self.ratio_2x)
            .field("allocated", &self.buffers.is_some())
            .finish_non_exhaustive()
    }
}

impl NoiseSuppressor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            enabled: false,
            strength: NoiseSuppressionConfig::default().strength,
            sample_rate_ok: matches!(sample_rate, 48_000 | 96_000),
            ratio_2x: sample_rate == 96_000,
            buffers: None,
        }
    }

    /// Runs one silent frame so nnnoiseless' thread-local FFT scratch is allocated on the
    /// current thread. Call once from the audio thread before real-time processing.
    pub fn prime(&mut self) {
        if let Some(buf) = self.buffers.as_mut() {
            buf.prime();
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let new_ok = matches!(sample_rate, 48_000 | 96_000);
        let new_2x = sample_rate == 96_000;
        if new_ok == self.sample_rate_ok && new_2x == self.ratio_2x {
            return;
        }
        self.sample_rate_ok = new_ok;
        self.ratio_2x = new_2x;
        if !self.sample_rate_ok {
            self.buffers = None;
        } else if self.enabled {
            self.buffers = Some(NoiseSuppressorBuffers::new_primed());
        }
    }

    /// Active at 48 kHz (native RNNoise rate) and 96 kHz (via anti-aliased 2:1 resampler)
    /// whenever enabled with non-zero strength.
    pub fn is_active(&self) -> bool {
        self.enabled && self.sample_rate_ok && self.strength > 1e-4
    }

    /// Latency in samples while active.
    pub fn latency_samples(&self) -> usize {
        if !self.is_active() {
            0
        } else if self.ratio_2x {
            4 * FRAME_SIZE
        } else {
            2 * FRAME_SIZE
        }
    }

    pub fn set_config(&mut self, config: &NoiseSuppressionConfig) {
        self.enabled = config.enabled;
        self.strength = if config.strength.is_finite() {
            config.strength.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if config.enabled && self.sample_rate_ok {
            if self.buffers.is_none() {
                self.buffers = Some(NoiseSuppressorBuffers::new_primed());
            }
        } else {
            self.buffers = None;
        }
    }

    /// Zero-allocation state clear for real-time idle transitions (preserves allocated buffers).
    pub fn clear_realtime(&mut self) {
        if let Some(buf) = self.buffers.as_mut() {
            buf.clear_realtime();
        }
    }

    pub fn reset(&mut self) {
        if self.enabled && self.sample_rate_ok {
            self.buffers = Some(NoiseSuppressorBuffers::new_primed());
        } else {
            self.buffers = None;
        }
    }

    /// Processes a stereo block in place. Identical L/R frames are denoised once (mono mic).
    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.is_active() {
            return;
        }
        let Some(buf) = self.buffers.as_mut() else {
            return;
        };
        let s = self.strength;
        let n = left.len().min(right.len());
        if !self.ratio_2x {
            let dry_len = 2 * FRAME_SIZE;
            for i in 0..n {
                let (l, r) = (sanitize_sample(left[i]), sanitize_sample(right[i]));
                buf.input[0][buf.pos] = (l * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
                buf.input[1][buf.pos] = (r * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);

                let dl = buf.dry[0][buf.dry_pos];
                let dr = buf.dry[1][buf.dry_pos];
                buf.dry[0][buf.dry_pos] = l;
                buf.dry[1][buf.dry_pos] = r;
                let wl = sanitize_sample(buf.wet[0][buf.pos] / PCM_SCALE).clamp(-2.0, 2.0);
                let wr = sanitize_sample(buf.wet[1][buf.pos] / PCM_SCALE).clamp(-2.0, 2.0);
                left[i] = sanitize_sample(dl * (1.0 - s) + wl * s);
                right[i] = sanitize_sample(dr * (1.0 - s) + wr * s);

                buf.dry_pos = (buf.dry_pos + 1) % dry_len;
                buf.pos += 1;
                if buf.pos == FRAME_SIZE {
                    buf.pos = 0;
                    buf.run_frame();
                }
            }
            return;
        }

        // 96 kHz anti-aliased 2:1 downsample -> 48 kHz RNNoise -> 2x interpolated upsample.
        let dry_len = 4 * FRAME_SIZE;
        for i in 0..n {
            let (l, r) = (sanitize_sample(left[i]), sanitize_sample(right[i]));
            let fl = sanitize_sample(buf.lp_in[0].process(l));
            let fr = sanitize_sample(buf.lp_in[1].process(r));

            let dl = buf.dry[0][buf.dry_pos];
            let dr = buf.dry[1][buf.dry_pos];
            buf.dry[0][buf.dry_pos] = l;
            buf.dry[1][buf.dry_pos] = r;
            buf.dry_pos = (buf.dry_pos + 1) % dry_len;

            let cur_wet_l = sanitize_sample(buf.wet[0][buf.pos] / PCM_SCALE).clamp(-2.0, 2.0);
            let cur_wet_r = sanitize_sample(buf.wet[1][buf.pos] / PCM_SCALE).clamp(-2.0, 2.0);

            let (wl_raw, wr_raw) = if !buf.half_phase {
                buf.prev_in_lp = [fl, fr];
                buf.half_phase = true;
                (
                    0.5 * (buf.prev_wet[0] + cur_wet_l),
                    0.5 * (buf.prev_wet[1] + cur_wet_r),
                )
            } else {
                let avg_l = 0.5 * (buf.prev_in_lp[0] + fl);
                let avg_r = 0.5 * (buf.prev_in_lp[1] + fr);
                buf.input[0][buf.pos] = (avg_l * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
                buf.input[1][buf.pos] = (avg_r * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
                buf.prev_wet = [cur_wet_l, cur_wet_r];
                buf.half_phase = false;
                buf.pos += 1;
                if buf.pos == FRAME_SIZE {
                    buf.pos = 0;
                    buf.run_frame();
                }
                (cur_wet_l, cur_wet_r)
            };

            let wl = sanitize_sample(buf.lp_out[0].process(wl_raw));
            let wr = sanitize_sample(buf.lp_out[1].process(wr_raw));
            left[i] = sanitize_sample(dl * (1.0 - s) + wl * s);
            right[i] = sanitize_sample(dr * (1.0 - s) + wr * s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_buffers_allocate_on_enable_and_free_on_disable() {
        let mut ns = NoiseSuppressor::new(48_000);
        assert!(
            ns.buffers.is_none(),
            "disabled NoiseSuppressor must not allocate RNNoise state"
        );

        let mut l = vec![0.25f32; FRAME_SIZE];
        let mut r = vec![-0.25f32; FRAME_SIZE];
        let orig_l = l.clone();
        let orig_r = r.clone();
        ns.process_block(&mut l, &mut r);
        assert_eq!(l, orig_l);
        assert_eq!(r, orig_r);

        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 0.8,
        });
        assert!(ns.buffers.is_some());

        let mut ref_ns = NoiseSuppressor::new(48_000);
        ref_ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 0.8,
        });
        let mut ref_l = orig_l.clone();
        let mut ref_r = orig_r.clone();
        ns.process_block(&mut l, &mut r);
        ref_ns.process_block(&mut ref_l, &mut ref_r);
        assert_eq!(l, ref_l);
        assert_eq!(r, ref_r);

        // Reset while enabled stays allocated and clears rings to exact silence.
        ns.reset();
        assert!(ns.buffers.is_some());
        let mut sil_l = vec![0.0f32; FRAME_SIZE];
        let mut sil_r = vec![0.0f32; FRAME_SIZE];
        ns.process_block(&mut sil_l, &mut sil_r);
        assert!(sil_l.iter().chain(&sil_r).all(|&x| x == 0.0));

        // Disabling immediately frees heavy buffers; reset while disabled keeps None.
        ns.set_config(&NoiseSuppressionConfig {
            enabled: false,
            strength: 0.8,
        });
        assert!(ns.buffers.is_none());
        ns.reset();
        assert!(ns.buffers.is_none());
    }

    #[test]
    fn supports_96khz_anti_aliased_denoising_with_finite_attenuation() {
        let mut ns = NoiseSuppressor::new(96_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });
        assert!(ns.is_active());
        assert_eq!(ns.latency_samples(), 4 * FRAME_SIZE);

        let mut seed = 0x1234_5678u32;
        let mut next_noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 9) as f32 / (1u32 << 23) as f32) * 2.0 - 1.0
        };
        let mut l: Vec<f32> = (0..192_000).map(|_| 0.05 * next_noise()).collect();
        let mut r = l.clone();
        let in_rms = (l[96_000..].iter().map(|x| x * x).sum::<f32>() / 96_000.0).sqrt();
        for chunk_idx in (0..l.len()).step_by(512) {
            let end = (chunk_idx + 512).min(l.len());
            ns.process_block(&mut l[chunk_idx..end], &mut r[chunk_idx..end]);
        }
        assert!(l.iter().all(|s| s.is_finite()));
        let out_rms = (l[96_000..].iter().map(|x| x * x).sum::<f32>() / 96_000.0).sqrt();
        let atten_db = 20.0 * (out_rms / in_rms).log10();
        assert!(
            atten_db < -8.0,
            "expected 96kHz white noise attenuation, got {atten_db:.1} dB"
        );
    }

    #[test]
    fn zero_strength_is_inactive_and_bit_exact_passthrough() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 0.0,
        });
        assert!(!ns.is_active());
        assert_eq!(ns.latency_samples(), 0);
        let mut l = vec![0.25f32; FRAME_SIZE];
        let mut r = vec![-0.15f32; FRAME_SIZE];
        let orig_l = l.clone();
        let orig_r = r.clone();
        ns.process_block(&mut l, &mut r);
        assert_eq!(l, orig_l);
        assert_eq!(r, orig_r);
    }

    #[test]
    fn stereo_latch_ignores_lsb_jitter_and_recovers_to_mono_after_16_frames() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });

        // Sub -96 dBFS dual-mono jitter (1e-5 ~= 0.33 in PCM_SCALE < 0.5) must NOT trigger stereo.
        let mut l = vec![0.2f32; FRAME_SIZE];
        let mut r = vec![0.2f32 + 1e-5; FRAME_SIZE];
        ns.process_block(&mut l, &mut r);
        assert!(!ns.buffers.as_ref().unwrap().stereo_seen);

        // True stereo latches stereo_seen = true.
        let mut sl = vec![0.3f32; FRAME_SIZE];
        let mut sr = vec![-0.3f32; FRAME_SIZE];
        ns.process_block(&mut sl, &mut sr);
        assert!(ns.buffers.as_ref().unwrap().stereo_seen);

        // 15 mono frames keep stereo_seen = true; the 16th clears it back to mono.
        for frame in 0..16 {
            let mut ml = vec![0.2f32; FRAME_SIZE];
            let mut mr = ml.clone();
            ns.process_block(&mut ml, &mut mr);
            if frame < 15 {
                assert!(ns.buffers.as_ref().unwrap().stereo_seen);
            } else {
                assert!(!ns.buffers.as_ref().unwrap().stereo_seen);
            }
        }

        // Resuming true stereo later stays finite and re-engages right channel cleanly.
        let mut rl = vec![0.25f32; FRAME_SIZE];
        let mut rr = vec![-0.25f32; FRAME_SIZE];
        ns.process_block(&mut rl, &mut rr);
        assert!(ns.buffers.as_ref().unwrap().stereo_seen);
        assert!(rl.iter().chain(&rr).all(|x| x.is_finite()));
    }

    #[test]
    fn deep_silence_skips_rnnoise_after_tail_and_resets_on_signal() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });

        // Feed 4 frames of near-zero noise (< 0.1 in PCM_SCALE = ~3e-6 linear).
        for _ in 0..4 {
            let mut l = vec![1e-6f32; FRAME_SIZE];
            let mut r = vec![1e-6f32; FRAME_SIZE];
            ns.process_block(&mut l, &mut r);
        }
        let buf = ns.buffers.as_ref().unwrap();
        assert!(buf.silent_frame_streak >= SILENCE_SKIP_STREAK);
        assert!(buf.wet[0].iter().chain(&buf.wet[1]).all(|&x| x == 0.0));

        // Non-silent frame resets streak immediately.
        let mut l = vec![0.2f32; FRAME_SIZE];
        let mut r = vec![0.2f32; FRAME_SIZE];
        ns.process_block(&mut l, &mut r);
        assert_eq!(ns.buffers.as_ref().unwrap().silent_frame_streak, 0);
    }

    #[test]
    fn sample_rate_switches_reset_or_free_buffers_cleanly() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 0.85,
        });
        let mut l = vec![0.2f32; 100];
        let mut r = vec![-0.2f32; 100];
        ns.process_block(&mut l, &mut r);
        assert_eq!(ns.buffers.as_ref().unwrap().pos, 100);

        // Same rate is a no-op (preserves ring pos).
        ns.set_sample_rate(48_000);
        assert_eq!(ns.buffers.as_ref().unwrap().pos, 100);

        // 48 -> 96 kHz resets buffers cleanly (no stale ring/biquad state).
        ns.set_sample_rate(96_000);
        assert!(ns.is_active());
        assert_eq!(ns.buffers.as_ref().unwrap().pos, 0);
        assert_eq!(ns.buffers.as_ref().unwrap().dry_pos, 0);

        // Unsupported 44.1 kHz frees buffers.
        ns.set_sample_rate(44_100);
        assert!(!ns.is_active());
        assert!(ns.buffers.is_none());

        // Switching back to 48 kHz while enabled reallocates primed buffers.
        ns.set_sample_rate(48_000);
        assert!(ns.is_active());
        assert!(ns.buffers.is_some());
    }

    #[test]
    fn corrupted_wet_is_sanitized_at_48khz_and_run_frame_self_recovers() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });
        {
            let buf = ns.buffers.as_mut().unwrap();
            for ch in &mut buf.wet {
                ch[0] = f32::NAN;
                ch[1] = f32::INFINITY;
                ch[2] = f32::NEG_INFINITY;
                ch[3] = 1e9 * PCM_SCALE;
                ch[4] = -1e9 * PCM_SCALE;
            }
        }
        let mut l = vec![0.2f32; FRAME_SIZE];
        let mut r = vec![-0.2f32; FRAME_SIZE];
        ns.process_block(&mut l, &mut r);
        assert_eq!(l[..5], [0.0, 0.0, 0.0, 2.0, -2.0]);
        assert_eq!(r[..5], [0.0, 0.0, 0.0, 2.0, -2.0]);
        assert!(l.iter().chain(&r).all(|&x| x.is_finite() && x.abs() <= 2.0));

        // Subsequent normal 48 kHz blocks stay clean and bounded.
        for _ in 0..3 {
            l.fill(0.15);
            r.fill(0.15);
            ns.process_block(&mut l, &mut r);
            assert!(l.iter().chain(&r).all(|&x| x.is_finite() && x.abs() <= 2.0));
        }

        // (b) NaN input to run_frame is sanitized before nnnoiseless/easyfft (no crash/UB)
        // and yields finite, bounded output.
        let mut stereo_ns = NoiseSuppressor::new(48_000);
        stereo_ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });
        {
            let buf = stereo_ns.buffers.as_mut().unwrap();
            buf.dry[0][0] = 0.5;
            buf.pos = 42;
            buf.input[0].fill(0.2 * PCM_SCALE);
            buf.input[1].fill(0.2 * PCM_SCALE);
            buf.input[1][0] = -0.2 * PCM_SCALE;
            buf.input[1][1] = f32::NAN;
            buf.run_frame();
            assert!(buf.stereo_seen);
            assert!(buf.wet[0]
                .iter()
                .chain(&buf.wet[1])
                .all(|&v| v.is_finite() && v.abs() <= 4.0 * PCM_SCALE));

            // (c) Corrupt wet output triggers clear_realtime() via recover_if_wet_corrupt().
            buf.wet[1][0] = f32::NAN;
            assert!(buf.recover_if_wet_corrupt(true));
            assert!(buf.wet[0].iter().chain(&buf.wet[1]).all(|&v| v == 0.0));
            assert_eq!(buf.dry[0][0], 0.0);
            assert_eq!(buf.pos, 0);
            assert!(!buf.stereo_seen);
        }
        let mut post_l = vec![0.1f32; FRAME_SIZE];
        let mut post_r = vec![0.1f32; FRAME_SIZE];
        stereo_ns.process_block(&mut post_l, &mut post_r);
        assert!(post_l
            .iter()
            .chain(&post_r)
            .all(|&x| x.is_finite() && x.abs() <= 2.0));
    }
}
