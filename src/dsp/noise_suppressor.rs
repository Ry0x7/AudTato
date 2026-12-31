//! RNNoise (nnnoiseless) neural noise suppression with a fixed 480-sample frame ring.
//!
//! Adds 20 ms of latency while active, one frame of buffering plus RNNoise's own
//! overlap-add frame. The dry path is delayed by the same amount. The 96 kHz filters
//! add frequency-dependent phase shift. Heavy RNNoise state (~180 KB per channel)
//! is lazily allocated at control rate in `set_config` when active and freed on bypass;
//! `process_block` performs zero heap allocations.

use nnnoiseless::DenoiseState;

use crate::domain::models::NoiseSuppressionConfig;

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

pub const FRAME_SIZE: usize = DenoiseState::FRAME_SIZE;
const PCM_SCALE: f32 = 32_768.0;
/// Difference threshold (`2e-3` linear ~= -54 dBFS in `PCM_SCALE`) so 2-ch USB mic ADC
/// noise-floor mismatch stays mono while genuine stereo engages dual-channel RNNoise.
const STEREO_DIFF_THRESH: f32 = 2e-3 * PCM_SCALE;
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
    mix: f32,
    speech_gain: f32,
    /// 96 kHz 2:1 anti-aliasing / anti-imaging biquads and interpolator state.
    lp_in: [Biquad; 2],
    lp_out: [Biquad; 2],
    prev_in_lp: [f32; 2],
    half_phase: bool,
    /// True while processing independent L/R channels; clears after `MONO_RECOVER_FRAMES` mono frames.
    stereo_seen: bool,
    mono_streak: u16,
    silent_frame_streak: u8,
    st_r_ran: bool,
    st_r_needs_prime: bool,
}

impl NoiseSuppressorBuffers {
    fn new_primed(strength: f32) -> Box<Self> {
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
            mix: strength,
            speech_gain: 1.0,
            lp_in,
            lp_out,
            prev_in_lp: [0.0; 2],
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
        self.speech_gain = 1.0;
        for b in self.lp_in.iter_mut().chain(self.lp_out.iter_mut()) {
            b.reset();
        }
        self.prev_in_lp = [0.0; 2];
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

    #[inline]
    fn wet_pair(&self) -> (f32, f32) {
        let sample = |x| sanitize_sample(x / PCM_SCALE).clamp(-2.0, 2.0);
        (sample(self.wet[0][self.pos]), sample(self.wet[1][self.pos]))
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

        let mut speech = st_l.process_frame(wet_l, in_l);
        if self.stereo_seen {
            if !was_stereo && self.st_r_needs_prime {
                // Zero-allocation flush of stale right-channel overlap-add state before stereo resumes.
                let mut scratch = [0.0; FRAME_SIZE];
                let silence = [0.0; FRAME_SIZE];
                st_r.process_frame(&mut scratch, &silence);
                st_r.process_frame(&mut scratch, &silence);
                self.st_r_needs_prime = false;
            }
            speech = speech.max(st_r.process_frame(wet_r, in_r));
            // The first output still belongs to the preceding mono frame. The right
            // state was asleep then and cannot synthesize that frame's overlap.
            if !was_stereo {
                wet_r.copy_from_slice(wet_l);
            }
            self.st_r_ran = true;
        } else {
            if self.st_r_ran {
                self.st_r_needs_prime = true;
            }
            wet_r.copy_from_slice(wet_l);
        }

        if self.recover_if_wet_corrupt(self.stereo_seen) {
            return;
        }

        // RNNoise can leave stationary hiss in the wet signal. Ease down by at
        // most 0.075 per 10 ms frame, but restore speech within one overlap.
        // Link the channels and leave the user's dry contribution untouched.
        let target = (0.25 + 1.25 * sanitize_sample(speech)).clamp(0.25, 1.0);
        let end = target.max(self.speech_gain - 0.075);
        if end != 1.0 || self.speech_gain != 1.0 {
            let step = (end - self.speech_gain) / FRAME_SIZE as f32;
            let [wet_l, wet_r] = &mut self.wet;
            for (i, (l, r)) in wet_l.iter_mut().zip(wet_r).enumerate() {
                let gain = self.speech_gain + step * (i + 1) as f32;
                *l *= gain;
                *r *= gain;
            }
            self.speech_gain = end;
        }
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
        self.reset();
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
        if self.is_active() {
            if self.buffers.is_none() {
                self.reset();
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
        if self.is_active() {
            self.buffers = Some(NoiseSuppressorBuffers::new_primed(self.strength));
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
        // Slew a full-scale strength change over 10 ms, independent of block size.
        let step = if self.ratio_2x { 0.5 } else { 1.0 } / FRAME_SIZE as f32;
        let n = left.len().min(right.len());
        if !self.ratio_2x {
            let dry_len = 2 * FRAME_SIZE;
            for i in 0..n {
                buf.mix += (self.strength - buf.mix).clamp(-step, step);
                let s = buf.mix;
                let (l, r) = (sanitize_sample(left[i]), sanitize_sample(right[i]));
                buf.input[0][buf.pos] = (l * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
                buf.input[1][buf.pos] = (r * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);

                let dl = buf.dry[0][buf.dry_pos];
                let dr = buf.dry[1][buf.dry_pos];
                buf.dry[0][buf.dry_pos] = l;
                buf.dry[1][buf.dry_pos] = r;
                let (wl, wr) = buf.wet_pair();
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
            buf.mix += (self.strength - buf.mix).clamp(-step, step);
            let s = buf.mix;
            let (l, r) = (sanitize_sample(left[i]), sanitize_sample(right[i]));
            let fl = sanitize_sample(buf.lp_in[0].process(l));
            let fr = sanitize_sample(buf.lp_in[1].process(r));

            let dl = buf.dry[0][buf.dry_pos];
            let dr = buf.dry[1][buf.dry_pos];
            buf.dry[0][buf.dry_pos] = l;
            buf.dry[1][buf.dry_pos] = r;
            buf.dry_pos = (buf.dry_pos + 1) % dry_len;

            let (cur_wet_l, cur_wet_r) = buf.wet_pair();

            // Interpolate forward on the odd sample. Even at a frame boundary the
            // next wet sample is ready as soon as we submit the new input pair.
            let (wl_raw, wr_raw) = if !buf.half_phase {
                buf.prev_in_lp = [fl, fr];
                buf.half_phase = true;
                (cur_wet_l, cur_wet_r)
            } else {
                let avg_l = 0.5 * (buf.prev_in_lp[0] + fl);
                let avg_r = 0.5 * (buf.prev_in_lp[1] + fr);
                buf.input[0][buf.pos] = (avg_l * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
                buf.input[1][buf.pos] = (avg_r * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
                buf.half_phase = false;
                buf.pos += 1;
                if buf.pos == FRAME_SIZE {
                    buf.pos = 0;
                    buf.run_frame();
                }
                let (next_l, next_r) = buf.wet_pair();
                (0.5 * (cur_wet_l + next_l), 0.5 * (cur_wet_r + next_r))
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

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn suppresses_residual_hiss_without_ducking_voiced_harmonics() {
        use std::f32::consts::TAU;

        for sr in [48_000, 96_000] {
            let ms = sr as usize / 1000;
            let mut seed = 12_345_678u32;
            let mut phase = 0.0f32;
            // Hiss alone, then the same hiss under a moving fundamental and harmonics.
            let input: Vec<f32> = (0..1400 * ms)
                .map(|i| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let hiss = 0.02 * ((seed >> 9) as f32 / 4194304.0 - 1.0);
                    let t = i as f32 / sr as f32;
                    phase += TAU * (145.0 + 25.0 * (TAU * 3.0 * t).sin()) / sr as f32;
                    if i < 700 * ms {
                        return hiss;
                    }
                    hiss + 0.08
                        * (phase.sin()
                            + 0.9 * (phase * 3.0).sin()
                            + 0.6 * (phase * 5.0).sin()
                            + 0.4 * (phase * 11.0).sin()
                            + 0.3 * (phase * 19.0).sin())
                })
                .collect();
            let mut ns = NoiseSuppressor::new(sr);
            ns.set_config(&NoiseSuppressionConfig {
                enabled: true,
                strength: 0.85,
            });
            let mut left = input.clone();
            let mut right = input.clone();
            for (l, r) in left.chunks_mut(257).zip(right.chunks_mut(257)) {
                ns.process_block(l, r);
            }
            assert_eq!(left, right);
            assert_eq!(ns.latency_samples(), 20 * ms);
            let hiss = rms(&left[400 * ms..700 * ms]) / rms(&input[380 * ms..680 * ms]);
            let voiced = &left[800 * ms..];
            let dry = &input[780 * ms..1380 * ms];
            let level = rms(voiced) / rms(dry);
            let correlation = voiced.iter().zip(dry).map(|(a, b)| a * b).sum::<f32>()
                / voiced.len() as f32
                / rms(voiced)
                / rms(dry);
            assert!(hiss < 0.5, "{sr} Hz hiss ratio {hiss}");
            assert!(
                (0.90..1.05).contains(&level),
                "{sr} Hz voiced ratio {level}"
            );
            assert!(correlation > 0.95, "{sr} Hz correlation {correlation}");
        }
    }

    #[test]
    fn live_strength_slews_and_zero_strength_discards_delayed_audio() {
        for sr in [48_000, 96_000] {
            let ms = sr as usize / 1000;
            let mut ns = NoiseSuppressor::new(sr);
            let config = |strength| NoiseSuppressionConfig {
                enabled: true,
                strength,
            };
            ns.set_config(&config(0.1));
            // RNNoise removes DC, so the delayed dry component exposes mix discontinuities.
            let mut left = vec![0.15; 300 * ms];
            let mut right = left.clone();
            ns.process_block(&mut left, &mut right);
            let mut previous = *left.last().unwrap();
            ns.set_config(&config(0.9));
            left.fill(0.15);
            right.fill(0.15);
            ns.process_block(&mut left[..11 * ms], &mut right[..11 * ms]);
            for &sample in &left[..11 * ms] {
                assert!((sample - previous).abs() < 0.0005);
                previous = sample;
            }
            assert!((previous - 0.015).abs() < 0.001);
            ns.set_config(&config(0.0));
            assert_eq!(ns.latency_samples(), 0);
            ns.set_config(&config(0.1));
            left.fill(0.0);
            right.fill(0.0);
            ns.process_block(&mut left[..20 * ms], &mut right[..20 * ms]);
            assert!(left[..20 * ms]
                .iter()
                .chain(&right[..20 * ms])
                .all(|&x| x == 0.0));
        }
    }

    #[test]
    fn wet_interpolation_centers_impulses_on_even_96khz_samples() {
        let mut ns = NoiseSuppressor::new(96_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });
        let buf = ns.buffers.as_mut().unwrap();
        // Isolate the interpolator from the network and anti-imaging filter.
        buf.lp_out = [Biquad::new(); 2];
        buf.wet[0][1] = PCM_SCALE;
        buf.wet[1][1] = -PCM_SCALE;
        let mut l = [0.0; 5];
        let mut r = l;
        ns.process_block(&mut l[..3], &mut r[..3]);
        ns.process_block(&mut l[3..], &mut r[3..]);
        assert_eq!(l, [0.0, 0.5, 1.0, 0.5, 0.0]);
        assert_eq!(r, [0.0, -0.5, -1.0, -0.5, 0.0]);
    }

    #[test]
    fn switching_to_stereo_keeps_the_last_mono_overlap_in_both_ears() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });
        let mut left: Vec<_> = (0..12 * FRAME_SIZE)
            .map(|i| 0.2 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let mut right = left.clone();
        right[10 * FRAME_SIZE..].fill(0.0);
        ns.process_block(&mut left, &mut right);
        let last_mono = &left[11 * FRAME_SIZE..];
        assert!(rms(last_mono) > 0.01);
        assert_eq!(last_mono, &right[11 * FRAME_SIZE..]);
    }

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
        let in_rms = rms(&l[96_000..]);
        for chunk_idx in (0..l.len()).step_by(512) {
            let end = (chunk_idx + 512).min(l.len());
            ns.process_block(&mut l[chunk_idx..end], &mut r[chunk_idx..end]);
        }
        assert!(l.iter().all(|s| s.is_finite()));
        let out_rms = rms(&l[96_000..]);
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

    #[test]
    fn usb_mic_adc_noise_mismatch_stays_mono_and_true_stereo_transitions_cleanly() {
        let mut ns = NoiseSuppressor::new(48_000);
        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 1.0,
        });
        let buf_ptr = std::ptr::from_ref(ns.buffers.as_deref().unwrap());

        let mut seed = 0xCAFE_1234u32;
        let mut next_noise = |amp: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0) * amp
        };

        // 2-ch USB mic with ~1e-4 (-80 dBFS) uncorrelated L/R ADC noise mismatch stays single-channel mono.
        for frame in 0..20 {
            let mut l = vec![0.0f32; FRAME_SIZE];
            let mut r = vec![0.0f32; FRAME_SIZE];
            for i in 0..FRAME_SIZE {
                let sample_idx = frame * FRAME_SIZE + i;
                let voice =
                    0.2 * (std::f32::consts::TAU * 440.0 * sample_idx as f32 / 48_000.0).sin();
                l[i] = voice + next_noise(1e-4);
                r[i] = voice + next_noise(1e-4);
            }
            ns.process_block(&mut l, &mut r);
            assert_eq!(
                l, r,
                "mono RNNoise pass must output identical L/R wet audio"
            );
        }
        let buf = ns.buffers.as_ref().unwrap();
        assert!(
            !buf.stereo_seen && !buf.st_r_ran,
            "~1e-4 (-80 dBFS) USB mic ADC mismatch must not trigger second RNNoise neural net"
        );

        // True stereo signal (> 2e-3 divergence) engages dual-channel RNNoise cleanly,
        // keeping the preceding mono overlap in both ears on the transition frame.
        let mut stereo_l: Vec<f32> = (0..2 * FRAME_SIZE)
            .map(|i| 0.25 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let mut stereo_r = vec![0.0f32; 2 * FRAME_SIZE];
        ns.process_block(&mut stereo_l, &mut stereo_r);
        assert!(ns.buffers.as_ref().unwrap().stereo_seen);
        assert!(ns.buffers.as_ref().unwrap().st_r_ran);
        assert_eq!(
            &stereo_l[FRAME_SIZE..],
            &stereo_r[FRAME_SIZE..],
            "last mono overlap frame must stay intact in both ears on mono->stereo transition"
        );

        // Returning to 2-ch USB mic (~1e-4 ADC mismatch) relaxes cleanly back to mono after MONO_RECOVER_FRAMES.
        for frame in 0..MONO_RECOVER_FRAMES {
            let mut l = vec![0.0f32; FRAME_SIZE];
            let mut r = vec![0.0f32; FRAME_SIZE];
            for i in 0..FRAME_SIZE {
                let voice = 0.2 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin();
                l[i] = voice + next_noise(1e-4);
                r[i] = voice + next_noise(1e-4);
            }
            ns.process_block(&mut l, &mut r);
            assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() <= 2.0));
            if frame + 1 < MONO_RECOVER_FRAMES {
                assert!(ns.buffers.as_ref().unwrap().stereo_seen);
            } else {
                assert!(!ns.buffers.as_ref().unwrap().stereo_seen);
            }
        }
        assert_eq!(
            std::ptr::from_ref(ns.buffers.as_deref().unwrap()),
            buf_ptr,
            "warmed-up process_block must never reallocate RNNoise buffers"
        );
    }
}
