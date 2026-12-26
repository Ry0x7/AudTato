//! Zero-allocation microphone Voice Enhancer:
//! 1. Dynamic Plosive/Pop Reducer (`< 160 Hz` sub-bass pop bursts trimmed cleanly).
//! 2. Breath Control (unvoiced quiet `2.5–8 kHz` inhale transients softened naturally).
//! 3. Analog-style Warmth (`~190 Hz` low-shelf + gentle odd-harmonic saturation blend).
//! 4. Presence & Air (`~3.8 kHz` forward intelligibility peak + gentle `10 kHz` air sheen).

use crate::domain::models::{db_to_linear, VoiceEnhancerConfig};

use super::biquad::{fast_db_to_linear, fast_tanh, sanitize_sample, Biquad, BiquadCoefficients};

fn exp_coeff_ms(ms: f32, sr: f32) -> f32 {
    let samples = (ms.max(0.5) / 1000.0 * sr.max(1.0)).max(1.0);
    (-1.0_f32 / samples).exp()
}

/// Per-channel real-time voice clarity and polish processor.
#[derive(Debug, Clone)]
pub struct VoiceEnhancerProcessor {
    enabled: bool,
    plosive_reduction: f32,
    breath_control: f32,
    warmth: f32,
    presence: f32,
    // Plosive split-band (<160 Hz dynamic cut)
    sub_lp: [Biquad; 2],
    sub_env: f32,
    mid_env: f32,
    plosive_gain: f32,
    // Breath detector (4.2 kHz band-pass vs broadband envelope)
    breath_bp: [Biquad; 2],
    breath_env: f32,
    broad_env: f32,
    breath_gain: f32,
    breath_cut_gain: f32,
    // Tone shaping
    warmth_shelf: [Biquad; 2],
    presence_peak: [Biquad; 2],
    air_shelf: [Biquad; 2],
    // Envelopes
    fast_att: f32,
    fast_rel: f32,
    breath_att: f32,
    breath_rel: f32,
    last_config: Option<(VoiceEnhancerConfig, u32)>,
}

impl Default for VoiceEnhancerProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl VoiceEnhancerProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let mut p = Self {
            enabled: false,
            plosive_reduction: 0.0,
            breath_control: 0.0,
            warmth: 0.0,
            presence: 0.0,
            sub_lp: [Biquad::new(); 2],
            sub_env: 0.0,
            mid_env: 0.0,
            plosive_gain: 1.0,
            breath_bp: [Biquad::new(); 2],
            breath_env: 0.0,
            broad_env: 0.0,
            breath_gain: 1.0,
            breath_cut_gain: 1.0,
            warmth_shelf: [Biquad::new(); 2],
            presence_peak: [Biquad::new(); 2],
            air_shelf: [Biquad::new(); 2],
            fast_att: 0.9,
            fast_rel: 0.99,
            breath_att: 0.95,
            breath_rel: 0.995,
            last_config: None,
        };
        p.set_config(&VoiceEnhancerConfig::default(), sample_rate);
        p
    }

    pub fn set_config(&mut self, cfg: &VoiceEnhancerConfig, sample_rate: u32) {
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
        self.plosive_reduction = clamp01(cfg.plosive_reduction);
        self.breath_control = clamp01(cfg.breath_control);
        self.warmth = clamp01(cfg.warmth);
        self.presence = clamp01(cfg.presence);
        self.breath_cut_gain = db_to_linear(-12.0 * self.breath_control).clamp(0.2, 1.0);

        let sub = BiquadCoefficients::low_pass(160.0, 0.707, sr);
        let bp = BiquadCoefficients::band_pass(4_200.0, 0.9, sr);
        let warm_c = BiquadCoefficients::low_shelf(190.0, self.warmth * 4.5, 0.707, sr);
        let pres_c = BiquadCoefficients::peaking(3_800.0, self.presence * 5.0, 1.0, sr);
        let air_c = BiquadCoefficients::high_shelf(10_500.0, self.presence * 3.0, 0.707, sr);
        for i in 0..2 {
            self.sub_lp[i].set_coefficients(sub);
            self.breath_bp[i].set_coefficients(bp);
            self.warmth_shelf[i].set_coefficients(warm_c);
            self.presence_peak[i].set_coefficients(pres_c);
            self.air_shelf[i].set_coefficients(air_c);
        }
        self.fast_att = exp_coeff_ms(2.0, sr);
        self.fast_rel = exp_coeff_ms(65.0, sr);
        self.breath_att = exp_coeff_ms(8.0, sr);
        self.breath_rel = exp_coeff_ms(90.0, sr);
        if !self.enabled {
            self.reset();
            return;
        }
        if self.plosive_reduction <= 0.005 {
            self.sub_env = 0.0;
            self.mid_env = 0.0;
            self.plosive_gain = 1.0;
            for b in &mut self.sub_lp {
                b.reset();
            }
        }
        if self.breath_control <= 0.005 {
            self.breath_env = 0.0;
            self.broad_env = 0.0;
            self.breath_gain = 1.0;
            for b in &mut self.breath_bp {
                b.reset();
            }
        }
        if self.warmth <= 0.005 {
            for b in &mut self.warmth_shelf {
                b.reset();
            }
        }
        if self.presence <= 0.005 {
            for i in 0..2 {
                self.presence_peak[i].reset();
                self.air_shelf[i].reset();
            }
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// True only when enabled with at least one enhancement knob above neutral.
    pub fn is_active(&self) -> bool {
        self.enabled
            && (self.plosive_reduction > 0.005
                || self.breath_control > 0.005
                || self.warmth > 0.005
                || self.presence > 0.005)
    }

    pub fn reset(&mut self) {
        self.sub_env = 0.0;
        self.mid_env = 0.0;
        self.plosive_gain = 1.0;
        self.breath_env = 0.0;
        self.broad_env = 0.0;
        self.breath_gain = 1.0;
        for i in 0..2 {
            self.sub_lp[i].reset();
            self.breath_bp[i].reset();
            self.warmth_shelf[i].reset();
            self.presence_peak[i].reset();
            self.air_shelf[i].reset();
        }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut l = sanitize_sample(l);
        let mut r = sanitize_sample(r);
        if !self.is_active() {
            return (l, r);
        }

        // 1. Dynamic Plosive / P-Pop Reducer: attenuates sub-160 Hz bursts when low-band exceeds speech mid energy.
        if self.plosive_reduction > 0.005 {
            let sub_l = self.sub_lp[0].process(l);
            let sub_r = self.sub_lp[1].process(r);
            let sub_abs = sub_l.abs().max(sub_r.abs());
            let mid_abs = (l - sub_l).abs().max((r - sub_r).abs());

            let c_sub = if sub_abs > self.sub_env {
                self.fast_att
            } else {
                self.fast_rel
            };
            self.sub_env = sanitize_sample(c_sub * self.sub_env + (1.0 - c_sub) * sub_abs);
            let c_mid = if mid_abs > self.mid_env {
                self.fast_att
            } else {
                self.fast_rel
            };
            self.mid_env = sanitize_sample(c_mid * self.mid_env + (1.0 - c_mid) * mid_abs);

            let onset = ((self.sub_env - 0.02) / 0.025).clamp(0.0, 1.0);
            let pop_ratio = if onset > 0.0 {
                onset
                    * ((self.sub_env - self.mid_env * 1.15) / self.sub_env.max(1e-6))
                        .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let target_pop_gain = if pop_ratio <= 0.0 {
                1.0
            } else {
                fast_db_to_linear(-16.0 * self.plosive_reduction * pop_ratio).clamp(0.1, 1.0)
            };
            let c_pg = if target_pop_gain < self.plosive_gain {
                self.fast_att
            } else {
                self.fast_rel
            };
            self.plosive_gain =
                sanitize_sample(c_pg * self.plosive_gain + (1.0 - c_pg) * target_pop_gain)
                    .clamp(0.1, 1.0);

            l = (l - sub_l) + sub_l * self.plosive_gain;
            r = (r - sub_r) + sub_r * self.plosive_gain;
        }

        // 2. Breath Control: smooth proportional attenuation on quiet HF unvoiced inhales.
        if self.breath_control > 0.005 {
            let bp = self.breath_bp[0]
                .process(l)
                .abs()
                .max(self.breath_bp[1].process(r).abs());
            let br = l.abs().max(r.abs());
            let cb = if bp > self.breath_env {
                self.breath_att
            } else {
                self.breath_rel
            };
            self.breath_env = sanitize_sample(cb * self.breath_env + (1.0 - cb) * bp);
            let c_broad = if br > self.broad_env {
                self.breath_att
            } else {
                self.breath_rel
            };
            self.broad_env = sanitize_sample(c_broad * self.broad_env + (1.0 - c_broad) * br);

            let lo = ((self.broad_env - 0.002) / 0.003).clamp(0.0, 1.0);
            let hi = ((0.10 - self.broad_env) / 0.04).clamp(0.0, 1.0);
            let ratio = self.breath_env / self.broad_env.max(1e-6);
            let hf = ((ratio - 0.24) / 0.16).clamp(0.0, 1.0);
            let breath_amt = lo * hi * hf;
            let target_bg = 1.0 - breath_amt * (1.0 - self.breath_cut_gain);

            let cg = if target_bg < self.breath_gain {
                self.breath_att
            } else {
                self.breath_rel
            };
            self.breath_gain =
                sanitize_sample(cg * self.breath_gain + (1.0 - cg) * target_bg).clamp(0.2, 1.0);
            l *= self.breath_gain;
            r *= self.breath_gain;
        }

        // 3. Warmth (low-shelf + subtle harmonic richness) & Presence/Air.
        if self.warmth > 0.005 {
            l = self.warmth_shelf[0].process(l);
            r = self.warmth_shelf[1].process(r);
            let sat_mix = self.warmth * 0.25;
            l = l * (1.0 - sat_mix) + fast_tanh(l * 1.4) * sat_mix;
            r = r * (1.0 - sat_mix) + fast_tanh(r * 1.4) * sat_mix;
        }
        if self.presence > 0.005 {
            l = self.air_shelf[0].process(self.presence_peak[0].process(l));
            r = self.air_shelf[1].process(self.presence_peak[1].process(r));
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
    use std::f32::consts::TAU;

    fn rms(xs: &[f32]) -> f32 {
        (xs.iter().map(|x| x * x).sum::<f32>() / xs.len().max(1) as f32).sqrt()
    }

    #[test]
    fn plosive_reducer_attenuates_sub_bass_thump_while_preserving_speech_midrange() {
        let sr = 48_000u32;
        let mut ve = VoiceEnhancerProcessor::new(sr);
        ve.set_config(
            &VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 1.0,
                breath_control: 0.0,
                warmth: 0.0,
                presence: 0.0,
            },
            sr,
        );

        let mut pop_l: Vec<f32> = (0..4_800)
            .map(|i| 0.55 * (TAU * 55.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut pop_r = pop_l.clone();
        ve.process_block(&mut pop_l, &mut pop_r);
        assert!(
            rms(&pop_l[2_400..]) < 0.25,
            "plosive 55 Hz burst should be suppressed, rms={}",
            rms(&pop_l[2_400..])
        );

        ve.reset();
        let mut voice_l: Vec<f32> = (0..4_800)
            .map(|i| 0.35 * (TAU * 900.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut voice_r = voice_l.clone();
        ve.process_block(&mut voice_l, &mut voice_r);
        assert!(
            rms(&voice_l[2_400..]) > 0.22,
            "midrange speech must stay transparent, rms={}",
            rms(&voice_l[2_400..])
        );
    }

    #[test]
    fn breath_control_and_tone_shaping_stay_finite() {
        let sr = 48_000u32;
        let mut ve = VoiceEnhancerProcessor::new(sr);
        ve.set_config(
            &VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.5,
                breath_control: 1.0,
                warmth: 0.8,
                presence: 0.8,
            },
            sr,
        );

        let mut breath_l: Vec<f32> = (0..4_800)
            .map(|i| 0.02 * (TAU * 4_200.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut breath_r = breath_l.clone();
        let in_rms = rms(&breath_l);
        ve.process_block(&mut breath_l, &mut breath_r);
        assert!(breath_l.iter().all(|s| s.is_finite()));
        assert!(rms(&breath_l[2_400..]) < in_rms * 0.85);
    }

    #[test]
    fn smooth_breath_quiet_mic_plosive_and_inactive_reset() {
        let sr = 48_000u32;

        // 1. Smooth breath ramp: below 0.002 untouched, mid-ramp partially cut, full band cut deeply.
        let breath_cfg = VoiceEnhancerConfig {
            enabled: true,
            plosive_reduction: 0.0,
            breath_control: 1.0,
            warmth: 0.0,
            presence: 0.0,
        };
        let measure_breath_ratio = |amp: f32| -> f32 {
            let mut ve = VoiceEnhancerProcessor::new(sr);
            ve.set_config(&breath_cfg, sr);
            let mut l: Vec<f32> = (0..24_000)
                .map(|i| amp * (TAU * 4_200.0 * i as f32 / sr as f32).sin())
                .collect();
            let mut r = l.clone();
            let in_rms = rms(&l[16_000..]);
            ve.process_block(&mut l, &mut r);
            rms(&l[16_000..]) / in_rms
        };
        let r_below = measure_breath_ratio(0.0015);
        let r_mid = measure_breath_ratio(0.004);
        let r_full = measure_breath_ratio(0.025);
        assert!(r_below > 0.98, "below breath band: {r_below}");
        assert!(
            r_mid > 0.40 && r_mid < 0.85,
            "mid-ramp breath should be smoothly intermediate, got {r_mid}"
        );
        assert!(r_full < 0.35, "full breath band should attenuate: {r_full}");

        // 2. Quiet-mic plosive (sub_env < 0.04, above 0.02) still gets suppressed smoothly.
        let mut quiet_pop = VoiceEnhancerProcessor::new(sr);
        quiet_pop.set_config(
            &VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 1.0,
                breath_control: 0.0,
                warmth: 0.0,
                presence: 0.0,
            },
            sr,
        );
        let mut ql: Vec<f32> = (0..9_600)
            .map(|i| 0.042 * (TAU * 55.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut qr = ql.clone();
        let q_in = rms(&ql[4_800..]);
        quiet_pop.process_block(&mut ql, &mut qr);
        assert!(
            rms(&ql[4_800..]) < q_in * 0.80,
            "quiet-mic 55 Hz plosive should be attenuated: out={} vs in={}",
            rms(&ql[4_800..]),
            q_in
        );

        // 3. Enabled with all 0 knobs is inactive; disabling resets filter state cleanly.
        let mut ve = VoiceEnhancerProcessor::new(sr);
        ve.set_config(
            &VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.0,
                breath_control: 0.0,
                warmth: 0.0,
                presence: 0.0,
            },
            sr,
        );
        assert!(!ve.is_active());

        let active_cfg = VoiceEnhancerConfig {
            enabled: true,
            plosive_reduction: 0.6,
            breath_control: 0.5,
            warmth: 0.7,
            presence: 0.6,
        };
        ve.set_config(&active_cfg, sr);
        assert!(ve.is_active());
        let mut l = vec![0.4f32; 512];
        let mut r = vec![-0.4f32; 512];
        ve.process_block(&mut l, &mut r);

        ve.set_config(&VoiceEnhancerConfig::default(), sr);
        assert!(!ve.is_active());
        ve.set_config(&active_cfg, sr);
        assert_eq!(ve.process_sample(0.0, 0.0), (0.0, 0.0));
    }
}
