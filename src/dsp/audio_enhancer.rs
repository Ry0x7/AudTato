//! Zero-allocation general playback & gaming Audio Enhancer:
//! 1. Bass Boost (`~90 Hz` low-shelf + gentle sub-harmonic saturation weight).
//! 2. Clarity & Sparkle (`~6.5 kHz` high-shelf + clean high-frequency exciter).
//! 3. FPS Footsteps (`2.2 kHz` & `4.8 kHz` transient cue focus + subtle `80 Hz` boom trim).
//! 4. Stereo Widener with `< 140 Hz` Bass Mono anchor (`M/S` width `0.0..=2.0` on highs only).
//! 5. Loudness / Night Mode (gentle upward dialogue levelling + soft peak control).

use crate::domain::models::AudioEnhancerConfig;

use super::biquad::{
    fast_db_to_linear, fast_exp2, fast_log2, fast_soft_clip, fast_tanh, sanitize_sample, Biquad,
    BiquadCoefficients,
};

/// Minimum gain floor (-14 dB) for Night Mode explosion peak control.
const NIGHT_MIN_GAIN: f32 = 0.199_526_2;

fn exp_coeff_ms(ms: f32, sr: f32) -> f32 {
    let samples = (ms.max(0.5) / 1000.0 * sr.max(1.0)).max(1.0);
    (-1.0_f32 / samples).exp()
}

/// Real-time enhancement processor for music, cinema, and competitive gaming channels.
#[derive(Debug, Clone)]
pub struct AudioEnhancerProcessor {
    enabled: bool,
    bass_boost: f32,
    clarity: f32,
    stereo_width: f32,
    loudness_mode: f32,
    footsteps_boost: f32,
    // Frequency shaping
    bass_shelf: [Biquad; 2],
    clarity_shelf: [Biquad; 2],
    clarity_hp: [Biquad; 2],
    sub_trim_shelf: [Biquad; 2],
    foot_mid_peak: [Biquad; 2],
    foot_high_peak: [Biquad; 2],
    bass_split_lp: [Biquad; 2],
    side_bass_lp: [Biquad; 2],
    side_bass_hp: [Biquad; 2],
    // Night / Loudness dynamics follower
    night_env: f32,
    night_gain: f32,
    night_target_gain: f32,
    night_ctrl_ctr: u8,
    night_att: f32,
    night_rel: f32,
    last_config: Option<(AudioEnhancerConfig, u32)>,
}

impl Default for AudioEnhancerProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl AudioEnhancerProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let mut p = Self {
            enabled: false,
            bass_boost: 0.0,
            clarity: 0.0,
            stereo_width: 1.0,
            loudness_mode: 0.0,
            footsteps_boost: 0.0,
            bass_shelf: [Biquad::new(); 2],
            clarity_shelf: [Biquad::new(); 2],
            clarity_hp: [Biquad::new(); 2],
            sub_trim_shelf: [Biquad::new(); 2],
            foot_mid_peak: [Biquad::new(); 2],
            foot_high_peak: [Biquad::new(); 2],
            bass_split_lp: [Biquad::new(); 2],
            side_bass_lp: [Biquad::new(); 2],
            side_bass_hp: [Biquad::new(); 2],
            night_env: 0.0,
            night_gain: 1.0,
            night_target_gain: 1.0,
            night_ctrl_ctr: 0,
            night_att: 0.9,
            night_rel: 0.999,
            last_config: None,
        };
        p.set_config(&AudioEnhancerConfig::default(), sample_rate);
        p
    }

    pub fn set_config(&mut self, cfg: &AudioEnhancerConfig, sample_rate: u32) {
        if self.last_config == Some((*cfg, sample_rate)) {
            return;
        }
        self.last_config = Some((*cfg, sample_rate));

        let sr = sample_rate.max(1) as f32;
        let clamp01 = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.enabled = cfg.enabled;
        self.bass_boost = clamp01(cfg.bass_boost);
        self.clarity = clamp01(cfg.clarity);
        self.stereo_width = if cfg.stereo_width.is_finite() {
            cfg.stereo_width.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.loudness_mode = clamp01(cfg.loudness_mode);
        self.footsteps_boost = clamp01(cfg.footsteps_boost);

        let bass_c = BiquadCoefficients::low_shelf(90.0, self.bass_boost * 6.5, 0.707, sr);
        let clarity_c = BiquadCoefficients::high_shelf(6_500.0, self.clarity * 5.5, 0.707, sr);
        let clarity_hp_c = BiquadCoefficients::high_pass(5_500.0, 0.707, sr);
        let sub_trim_c =
            BiquadCoefficients::low_shelf(80.0, -self.footsteps_boost * 4.5, 0.707, sr);
        let foot_mid_c = BiquadCoefficients::peaking(2_200.0, self.footsteps_boost * 5.0, 1.1, sr);
        let foot_hi_c = BiquadCoefficients::peaking(4_800.0, self.footsteps_boost * 4.5, 1.2, sr);
        let lp_c = BiquadCoefficients::low_pass(120.0, 0.707, sr);
        let side_lp_c = BiquadCoefficients::low_pass(140.0, 0.707, sr);
        let side_hp_c = BiquadCoefficients::high_pass(140.0, 0.707, sr);

        for i in 0..2 {
            self.bass_shelf[i].set_coefficients(bass_c);
            self.clarity_shelf[i].set_coefficients(clarity_c);
            self.clarity_hp[i].set_coefficients(clarity_hp_c);
            self.sub_trim_shelf[i].set_coefficients(sub_trim_c);
            self.foot_mid_peak[i].set_coefficients(foot_mid_c);
            self.foot_high_peak[i].set_coefficients(foot_hi_c);
            self.bass_split_lp[i].set_coefficients(lp_c);
            self.side_bass_lp[i].set_coefficients(side_lp_c);
            self.side_bass_hp[i].set_coefficients(side_hp_c);
        }
        self.night_att = exp_coeff_ms(8.0, sr);
        self.night_rel = exp_coeff_ms(180.0, sr);
        if !self.enabled {
            self.reset();
            return;
        }
        if self.bass_boost <= 0.005 {
            for i in 0..2 {
                self.bass_shelf[i].reset();
                self.bass_split_lp[i].reset();
            }
        }
        if self.clarity <= 0.005 {
            for i in 0..2 {
                self.clarity_shelf[i].reset();
                self.clarity_hp[i].reset();
            }
        }
        if self.footsteps_boost <= 0.005 {
            for i in 0..2 {
                self.sub_trim_shelf[i].reset();
                self.foot_mid_peak[i].reset();
                self.foot_high_peak[i].reset();
            }
        }
        if (self.stereo_width - 1.0).abs() <= 0.01 {
            for i in 0..2 {
                self.side_bass_lp[i].reset();
                self.side_bass_hp[i].reset();
            }
        }
        if self.loudness_mode <= 0.005 {
            self.night_env = 0.0;
            self.night_gain = 1.0;
            self.night_target_gain = 1.0;
            self.night_ctrl_ctr = 0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// True only when enabled with at least one enhancement knob away from neutral.
    pub fn is_active(&self) -> bool {
        self.enabled
            && (self.bass_boost > 0.005
                || self.clarity > 0.005
                || self.footsteps_boost > 0.005
                || (self.stereo_width - 1.0).abs() > 0.01
                || self.loudness_mode > 0.005)
    }

    pub fn reset(&mut self) {
        self.night_env = 0.0;
        self.night_gain = 1.0;
        self.night_target_gain = 1.0;
        self.night_ctrl_ctr = 0;
        for i in 0..2 {
            self.bass_shelf[i].reset();
            self.clarity_shelf[i].reset();
            self.clarity_hp[i].reset();
            self.sub_trim_shelf[i].reset();
            self.foot_mid_peak[i].reset();
            self.foot_high_peak[i].reset();
            self.bass_split_lp[i].reset();
            self.side_bass_lp[i].reset();
            self.side_bass_hp[i].reset();
        }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut l = sanitize_sample(l);
        let mut r = sanitize_sample(r);
        if !self.is_active() {
            return (l, r);
        }

        // 1. Bass Boost (+ subtle warm odd-harmonic saturation weight).
        if self.bass_boost > 0.005 {
            l = self.bass_shelf[0].process(l);
            r = self.bass_shelf[1].process(r);
            let sub_l = self.bass_split_lp[0].process(l);
            let sub_r = self.bass_split_lp[1].process(r);
            let sat = self.bass_boost * 0.14;
            l += fast_tanh(sub_l * 1.8) * sat;
            r += fast_tanh(sub_r * 1.8) * sat;
        }

        // 2. FPS Footsteps cue boost + explosion rumble control.
        if self.footsteps_boost > 0.005 {
            l = self.foot_high_peak[0]
                .process(self.foot_mid_peak[0].process(self.sub_trim_shelf[0].process(l)));
            r = self.foot_high_peak[1]
                .process(self.foot_mid_peak[1].process(self.sub_trim_shelf[1].process(r)));
        }

        // 3. Clarity & Air high-shelf + dedicated high-pass exciter (zero midrange phase leak).
        if self.clarity > 0.005 {
            let sl = self.clarity_shelf[0].process(l);
            let sr = self.clarity_shelf[1].process(r);
            let hi_l = self.clarity_hp[0].process(l);
            let hi_r = self.clarity_hp[1].process(r);
            let sheen = self.clarity * 0.12;
            l = sl + fast_tanh(hi_l * 2.0) * sheen;
            r = sr + fast_tanh(hi_r * 2.0) * sheen;
        }

        // 4. Stereo Widener with smoothly blended 4th-order (< 140 Hz) M/S bass mono anchor.
        if (self.stereo_width - 1.0).abs() > 0.01 {
            let mid = 0.5 * (l + r);
            let raw_side = 0.5 * (l - r);
            let lo1 = self.side_bass_lp[0].process(raw_side);
            let lo_side = self.side_bass_lp[1].process(lo1);
            let hi1 = self.side_bass_hp[0].process(raw_side);
            let hi_side = self.side_bass_hp[1].process(hi1);
            let anchor_mix = ((self.stereo_width - 1.0).abs() / 0.10).clamp(0.0, 1.0);
            let side = lo_side * (1.0 - anchor_mix) + hi_side * self.stereo_width;
            l = mid + side;
            r = mid - side;
        }

        // 5. Night / Loudness Mode: gentle upward lift on quiet dialogue + soft peak control.
        if self.loudness_mode > 0.005 {
            let inst = l.abs().max(r.abs());
            let c = if inst > self.night_env {
                self.night_att
            } else {
                self.night_rel
            };
            self.night_env = sanitize_sample(c * self.night_env + (1.0 - c) * inst);

            if self.night_ctrl_ctr == 0 {
                self.night_target_gain = if self.night_env <= 0.001 {
                    1.0
                } else if self.night_env < 0.14 {
                    // Smooth onset over 0.001..0.008 prevents pumping/jumps at -60 dBFS noise floor.
                    let fade = ((self.night_env - 0.001) / 0.007).clamp(0.0, 1.0);
                    let lift_ratio = ((0.14 - self.night_env) / 0.14).clamp(0.0, 1.0);
                    let boost_db = 6.5 * self.loudness_mode * lift_ratio * fade;
                    fast_db_to_linear(boost_db)
                } else if self.night_env > 0.35 {
                    let log_ratio = fast_log2(0.35 / self.night_env);
                    fast_exp2(0.55 * self.loudness_mode * log_ratio).clamp(NIGHT_MIN_GAIN, 1.0)
                } else {
                    1.0
                };
            }
            self.night_ctrl_ctr = (self.night_ctrl_ctr + 1) & 15;

            let gc = if self.night_target_gain < self.night_gain {
                self.night_att
            } else {
                self.night_rel
            };
            self.night_gain =
                sanitize_sample(gc * self.night_gain + (1.0 - gc) * self.night_target_gain)
                    .clamp(0.2, 2.2);
            l = fast_soft_clip(l * self.night_gain, 0.88, 0.985);
            r = fast_soft_clip(r * self.night_gain, 0.88, 0.985);
        }

        (
            sanitize_sample(l.clamp(-8.0, 8.0)),
            sanitize_sample(r.clamp(-8.0, 8.0)),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.is_active() {
            return;
        }
        for i in 0..left.len().min(right.len()) {
            let (l, r) = self.process_sample(left[i], right[i]);
            left[i] = l;
            right[i] = r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::AudioEnhancerPreset;
    use std::f32::consts::TAU;

    fn rms(xs: &[f32]) -> f32 {
        (xs.iter().map(|x| x * x).sum::<f32>() / xs.len().max(1) as f32).sqrt()
    }

    #[test]
    fn bass_boost_clarity_and_footsteps_boost_intended_bands() {
        let sr = 48_000u32;
        let mut bass = AudioEnhancerProcessor::new(sr);
        bass.set_config(&AudioEnhancerPreset::WarmBass.to_config(), sr);
        let mut l: Vec<f32> = (0..4_800)
            .map(|i| 0.25 * (TAU * 75.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut r = l.clone();
        let in_rms = rms(&l);
        bass.process_block(&mut l, &mut r);
        assert!(rms(&l[1_200..]) > in_rms * 1.25);

        let mut fps = AudioEnhancerProcessor::new(sr);
        fps.set_config(&AudioEnhancerPreset::FpsFootsteps.to_config(), sr);
        let mut fl: Vec<f32> = (0..4_800)
            .map(|i| 0.2 * (TAU * 2_400.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut fr = fl.clone();
        let fps_in = rms(&fl);
        fps.process_block(&mut fl, &mut fr);
        assert!(rms(&fl[1_200..]) > fps_in * 1.25);
    }

    #[test]
    fn bass_mono_keeps_low_frequencies_centered_under_wide_stereo_and_night_mode_tames_spikes() {
        let sr = 48_000u32;
        let mut widener = AudioEnhancerProcessor::new(sr);
        widener.set_config(
            &AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::Custom,
                bass_boost: 0.0,
                clarity: 0.0,
                stereo_width: 1.8,
                loudness_mode: 0.0,
                footsteps_boost: 0.0,
            },
            sr,
        );

        // Out-of-phase 60 Hz stereo L/R gets anchored toward mono (L ~= R in bass).
        let mut l: Vec<f32> = (0..4_800)
            .map(|i| 0.3 * (TAU * 60.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut r: Vec<f32> = l.iter().map(|x| -*x).collect();
        widener.process_block(&mut l, &mut r);
        let side_rms = rms(&l[2_400..]
            .iter()
            .zip(&r[2_400..])
            .map(|(a, b)| 0.5 * (a - b))
            .collect::<Vec<_>>());
        assert!(
            side_rms < 0.06,
            "60 Hz sub-bass should be mostly mono even with width=1.8, got side_rms={side_rms}"
        );

        // Out-of-phase 140 Hz crossover signal with subtle width must not cancel into a null.
        let mut xover = AudioEnhancerProcessor::new(sr);
        xover.set_config(
            &AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::Custom,
                bass_boost: 0.0,
                clarity: 0.0,
                stereo_width: 1.067,
                loudness_mode: 0.0,
                footsteps_boost: 0.0,
            },
            sr,
        );
        let mut xl: Vec<f32> = (0..4_800)
            .map(|i| 0.4 * (TAU * 140.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut xr: Vec<f32> = xl.iter().map(|x| -*x).collect();
        xover.process_block(&mut xl, &mut xr);
        let xover_side_rms = rms(&xl[2_400..]
            .iter()
            .zip(&xr[2_400..])
            .map(|(a, b)| 0.5 * (a - b))
            .collect::<Vec<_>>());
        assert!(
            xover_side_rms > 0.15,
            "140 Hz LR4 crossover must retain side energy with width=1.067, got side_rms={xover_side_rms}"
        );

        let mut night = AudioEnhancerProcessor::new(sr);
        night.set_config(&AudioEnhancerPreset::NightMode.to_config(), sr);
        let mut quiet = vec![0.04f32; 8_000];
        let mut quiet_r = quiet.clone();
        night.process_block(&mut quiet, &mut quiet_r);
        assert!(
            quiet[7_500] > 0.055,
            "night mode should lift quiet dialogue"
        );

        let mut blast = vec![0.95f32; 4_000];
        let mut blast_r = blast.clone();
        night.process_block(&mut blast, &mut blast_r);
        assert!(
            blast[3_500] < 0.85 && blast.iter().all(|x| x.is_finite()),
            "night mode should tame sudden blasts: got {}",
            blast[3_500]
        );
    }

    #[test]
    fn night_mode_smooth_noise_floor_transition_and_soft_clip_transient() {
        let sr = 48_000u32;
        let cfg = AudioEnhancerConfig {
            enabled: true,
            preset: AudioEnhancerPreset::Custom,
            bass_boost: 0.0,
            clarity: 0.0,
            stereo_width: 1.0,
            loudness_mode: 1.0,
            footsteps_boost: 0.0,
        };

        // Measure steady-state gain ratio across -60 dBFS onset (0.001..0.008): no sudden jump!
        let mut gains = Vec::new();
        for level in [0.0009f32, 0.0015, 0.004, 0.008] {
            let mut p = AudioEnhancerProcessor::new(sr);
            p.set_config(&cfg, sr);
            let mut l = vec![level; 24_000];
            let mut r = l.clone();
            p.process_block(&mut l, &mut r);
            gains.push(l[23_999] / level);
        }
        assert!((gains[0] - 1.0).abs() < 0.02, "below floor: {}", gains[0]);
        assert!(
            gains[1] > 1.01 && gains[1] < 1.15,
            "just above -60 dBFS must ramp gently without +6.5 dB jump, got {}x",
            gains[1]
        );
        assert!(gains[2] > gains[1] && gains[3] > gains[2]);

        // Sudden loud transient while lifted must soft-clip smoothly below 0.985 (no 1.0 flat-top).
        let mut p = AudioEnhancerProcessor::new(sr);
        p.set_config(&cfg, sr);
        let mut quiet = vec![0.03f32; 24_000];
        let mut quiet_r = quiet.clone();
        p.process_block(&mut quiet, &mut quiet_r);
        let (peak_l, peak_r) = p.process_sample(0.85, -0.85);
        assert!(
            peak_l > 0.88 && peak_l < 0.985 && peak_r < -0.88 && peak_r > -0.985,
            "transient must soft-clip below 0.985: L={peak_l}, R={peak_r}"
        );
    }

    #[test]
    fn clarity_exciter_does_not_distort_pure_400hz_midrange_sine() {
        let sr = 48_000u32;
        let mut p = AudioEnhancerProcessor::new(sr);
        p.set_config(
            &AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::Custom,
                bass_boost: 0.0,
                clarity: 1.0,
                stereo_width: 1.0,
                loudness_mode: 0.0,
                footsteps_boost: 0.0,
            },
            sr,
        );
        let mut l: Vec<f32> = (0..9_600)
            .map(|i| 0.4 * (TAU * 400.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut r = l.clone();
        p.process_block(&mut l, &mut r);

        let dft_mag = |xs: &[f32], freq: f32| -> f32 {
            let mut re = 0.0f32;
            let mut im = 0.0f32;
            for (i, &x) in xs.iter().enumerate() {
                let a = TAU * freq * i as f32 / sr as f32;
                re += x * a.cos();
                im -= x * a.sin();
            }
            (re * re + im * im).sqrt() * 2.0 / xs.len() as f32
        };
        let tail = &l[4_800..];
        let f1 = dft_mag(tail, 400.0);
        let f3 = dft_mag(tail, 1_200.0);
        assert!(
            f3 / f1.max(1e-6) < 1e-4,
            "clarity exciter leaked midrange distortion into 400 Hz tone: f1={f1}, f3={f3}"
        );
    }

    #[test]
    fn off_preset_is_inactive_and_disable_resets_filter_state() {
        let sr = 48_000u32;
        let mut p = AudioEnhancerProcessor::new(sr);
        assert!(!p.is_active());

        // Enabled with all neutral knobs stays inactive.
        p.set_config(
            &AudioEnhancerConfig {
                enabled: true,
                ..AudioEnhancerPreset::Off.to_config()
            },
            sr,
        );
        assert!(!p.is_active());

        // Drive filter state, disable, re-enable -> silence must produce exact zero (no ringing).
        let warm = AudioEnhancerPreset::WarmBass.to_config();
        p.set_config(&warm, sr);
        assert!(p.is_active());
        let mut l = vec![0.5f32; 512];
        let mut r = vec![-0.5f32; 512];
        p.process_block(&mut l, &mut r);

        p.set_config(&AudioEnhancerPreset::Off.to_config(), sr);
        assert!(!p.is_active());
        p.set_config(&warm, sr);
        let (sl, sr_out) = p.process_sample(0.0, 0.0);
        assert_eq!((sl, sr_out), (0.0, 0.0));
    }
}
