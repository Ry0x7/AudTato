//! Stereo-linked envelope noise gate with hysteresis, sidechain HPF, and configurable range.

use crate::domain::models::{db_to_linear, NoiseGateConfig, MIN_GAIN_DB};

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    let samples = (ms / 1000.0 * sample_rate).max(1.0);
    (-1.0f32 / samples).exp()
}

/// Feed-forward stereo-linked noise gate with sidechain HPF, Schmitt hysteresis, hold, and range.
#[derive(Debug, Clone)]
pub struct NoiseGate {
    enabled: bool,
    threshold_linear: f32,
    close_threshold_linear: f32,
    floor_gain: f32,
    sidechain_hpf: bool,
    hpf: [Biquad; 2],
    detector_attack: f32,
    detector_release: f32,
    attack_coeff: f32,
    release_coeff: f32,
    hold_samples: usize,
    envelope: f32,
    gain: f32,
    hold_remaining: usize,
    gate_triggered: bool,
}

impl Default for NoiseGate {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl NoiseGate {
    pub fn new(sample_rate: u32) -> Self {
        let mut g = Self {
            enabled: false,
            threshold_linear: 0.0,
            close_threshold_linear: 0.0,
            floor_gain: 0.0,
            sidechain_hpf: true,
            hpf: [Biquad::new(); 2],
            detector_attack: 0.0,
            detector_release: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            hold_samples: 0,
            envelope: 0.0,
            gain: 1.0,
            hold_remaining: 0,
            gate_triggered: false,
        };
        g.set_config(&NoiseGateConfig::default(), sample_rate);
        g
    }

    pub fn set_config(&mut self, cfg: &NoiseGateConfig, sample_rate: u32) {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        } as f32;
        let newly_enabled = cfg.enabled && !self.enabled;
        self.enabled = cfg.enabled;
        let thr_db = if cfg.threshold_db.is_finite() {
            cfg.threshold_db.clamp(MIN_GAIN_DB, 0.0)
        } else {
            -45.0
        };
        let hyst_db = if cfg.hysteresis_db.is_finite() {
            cfg.hysteresis_db.clamp(0.0, 18.0)
        } else {
            4.0
        };
        let range_db = if cfg.range_db.is_finite() {
            cfg.range_db.clamp(-80.0, 0.0)
        } else {
            -60.0
        };
        // The minimum fader gain maps to mute, but -96 dB is a valid detector threshold.
        self.threshold_linear = 10.0_f32.powf(thr_db / 20.0);
        self.close_threshold_linear = 10.0_f32.powf((thr_db - hyst_db) / 20.0);
        self.floor_gain = if range_db <= -78.0 {
            0.0
        } else {
            db_to_linear(range_db)
        };
        self.sidechain_hpf = cfg.sidechain_hpf;
        let hpf_coeff = BiquadCoefficients::high_pass(120.0, 0.707, sr);
        for b in &mut self.hpf {
            b.set_coefficients(hpf_coeff);
        }
        self.attack_coeff = time_coeff(cfg.attack_ms, sr);
        self.release_coeff = time_coeff(cfg.release_ms, sr);
        // Follow syllables independently of the gain ramp. Bound peak memory so a loud
        // word cannot hold the gate open for several times the configured release.
        self.detector_attack = self.attack_coeff.min(time_coeff(0.5, sr));
        self.detector_release = self.release_coeff.min(time_coeff(30.0, sr));
        let hold_ms = if cfg.hold_ms.is_finite() {
            cfg.hold_ms.clamp(0.0, 2_000.0)
        } else {
            0.0
        };
        self.hold_samples = ((hold_ms / 1000.0 * sr).round()) as usize;
        if !self.enabled {
            self.reset();
        } else if newly_enabled {
            // Newly enabled gate starts at floor so quiet room noise does not leak through.
            self.gain = self.floor_gain;
            self.hold_remaining = 0;
            self.gate_triggered = false;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// True while the gate envelope is passing signal and the stage is enabled.
    pub fn is_open(&self) -> bool {
        let mid = 0.5 * (1.0 + self.floor_gain);
        self.enabled && self.gain > mid
    }

    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    pub fn floor_gain(&self) -> f32 {
        self.floor_gain
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = if self.enabled { self.floor_gain } else { 1.0 };
        self.hold_remaining = 0;
        self.gate_triggered = false;
        for b in &mut self.hpf {
            b.reset();
        }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = sanitize_sample(l);
        let r = sanitize_sample(r);
        if !self.enabled {
            self.gain = 1.0;
            return (l, r);
        }
        let input_peak = l.abs().max(r.abs());
        let peak = if self.sidechain_hpf {
            let dl = self.hpf[0].process(l).abs();
            let dr = self.hpf[1].process(r).abs();
            dl.max(dr)
        } else {
            input_peak
        };
        // A single click or its HPF ringing should not open the gate. Allow
        // headroom for the filter's phase shift on sustained signals.
        let peak = if self.gate_triggered {
            peak
        } else {
            peak.min(4.0 * self.threshold_linear).min(2.0 * input_peak)
        };
        let detector = if peak > self.envelope {
            self.detector_attack
        } else {
            self.detector_release
        };
        self.envelope = sanitize_sample(self.envelope + (1.0 - detector) * (peak - self.envelope));

        if !self.gate_triggered {
            if self.envelope >= self.threshold_linear {
                self.gate_triggered = true;
                self.hold_remaining = self.hold_samples;
            }
        } else if self.envelope >= self.close_threshold_linear {
            self.hold_remaining = self.hold_samples;
        } else if self.hold_remaining > 0 {
            self.hold_remaining -= 1;
        } else {
            self.gate_triggered = false;
        }
        let target = if self.gate_triggered {
            1.0
        } else {
            self.floor_gain
        };
        // Smooth gain trajectory (attack toward open, release toward floor).
        let coeff = if target > self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain = (coeff * self.gain + (1.0 - coeff) * target).clamp(self.floor_gain, 1.0);
        (
            sanitize_sample(l * self.gain),
            sanitize_sample(r * self.gain),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.enabled {
            self.gain = 1.0;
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

    fn cfg() -> NoiseGateConfig {
        NoiseGateConfig {
            enabled: true,
            threshold_db: -40.0,
            attack_ms: 1.0,
            hold_ms: 20.0,
            release_ms: 50.0,
            hysteresis_db: 4.0,
            range_db: -60.0,
            sidechain_hpf: true,
        }
    }

    #[test]
    fn soft_onset_opens_promptly_and_a_loud_word_does_not_extend_release() {
        for sr in [48_000, 96_000] {
            let mut gate = NoiseGate::new(sr);
            gate.set_config(
                &NoiseGateConfig {
                    enabled: true,
                    ..Default::default()
                },
                sr,
            );
            let ms = sr / 1000;
            // A right-only onset 4 dB above threshold must open both channels.
            for i in 0..5 * ms {
                let voice = 0.009 * (std::f32::consts::TAU * 650.0 * i as f32 / sr as f32).sin();
                gate.process_sample(0.0, voice);
            }
            assert!(gate.is_open(), "gain at 5 ms: {}", gate.current_gain());
            for i in 0..100 * ms {
                let voice = 0.1 * (std::f32::consts::TAU * 650.0 * i as f32 / sr as f32).sin();
                gate.process_sample(voice, voice);
            }
            for _ in 0..50 * ms {
                gate.process_sample(0.0, 0.0);
            }
            assert!(gate.current_gain() > 0.99, "hold must protect the tail");
            for _ in 0..210 * ms {
                gate.process_sample(0.0, 0.0);
            }
            assert!(!gate.is_open(), "gain at 260 ms: {}", gate.current_gain());
        }
    }

    #[test]
    fn isolated_click_and_its_sidechain_ringing_stay_closed() {
        for sidechain_hpf in [false, true] {
            let mut gate = NoiseGate::default();
            gate.set_config(
                &NoiseGateConfig {
                    sidechain_hpf,
                    ..cfg()
                },
                48_000,
            );
            gate.process_sample(1.0, 0.0);
            for _ in 0..480 {
                gate.process_sample(0.0, 0.0);
            }
            assert_eq!(gate.current_gain(), gate.floor_gain());
        }
    }

    #[test]
    fn minimum_threshold_keeps_hysteresis() {
        let mut gate = NoiseGate::default();
        gate.set_config(
            &NoiseGateConfig {
                threshold_db: MIN_GAIN_DB,
                sidechain_hpf: false,
                ..cfg()
            },
            48_000,
        );
        for _ in 0..480 {
            gate.process_sample(0.00002, 0.0);
        }
        assert!(gate.is_open());
        for _ in 0..9_600 {
            gate.process_sample(0.000012, 0.0);
            assert!(gate.is_open());
        }
    }

    #[test]
    fn attenuates_below_threshold_and_opens_above() {
        let sr = 48_000u32;
        let mut gate = NoiseGate::new(sr);
        gate.set_config(&cfg(), sr);
        gate.reset();
        let mut quiet_l = vec![0.001f32; 4800]; // -60 dB, below -40 dB threshold
        let mut quiet_r = vec![0.001f32; 4800];
        gate.process_block(&mut quiet_l, &mut quiet_r);
        assert!(
            quiet_l.iter().all(|x| x.abs() < 0.0005),
            "quiet must be gated shut"
        );
        assert!(!gate.is_open());

        let mut loud_l = vec![0.5f32; 4800];
        let mut loud_r = vec![0.5f32; 4800];
        gate.process_block(&mut loud_l, &mut loud_r);
        assert!(
            loud_l[4000..].iter().all(|x| x.abs() > 0.45),
            "loud must pass"
        );
        assert!(gate.is_open());
    }

    #[test]
    fn disabled_gate_passes_signal() {
        let mut gate = NoiseGate::default();
        let mut l = vec![0.001f32; 100];
        let mut r = l.clone();
        gate.process_block(&mut l, &mut r);
        assert_eq!(l[0], 0.001);
        assert!(!gate.is_open());
    }

    #[test]
    fn sidechain_hpf_rejects_desk_rumble_and_hysteresis_holds_above_close_threshold() {
        use std::f32::consts::TAU;

        let sr = 48_000u32;
        let mut gate = NoiseGate::new(sr);
        gate.set_config(
            &NoiseGateConfig {
                enabled: true,
                threshold_db: -26.0,
                hysteresis_db: 6.0,
                range_db: -18.0,
                sidechain_hpf: true,
                attack_ms: 1.0,
                hold_ms: 5.0,
                release_ms: 25.0,
            },
            sr,
        );

        // Strong 35 Hz AC/desk rumble (~ -22 dB, above -26 dB!) stays attenuated because sidechain HPF cuts <120 Hz.
        let mut rumble_l: Vec<f32> = (0..4_800)
            .map(|i| 0.08 * (TAU * 35.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut rumble_r = rumble_l.clone();
        gate.process_block(&mut rumble_l, &mut rumble_r);
        assert!(!gate.is_open(), "sidechain HPF should ignore 35 Hz rumble");

        // Speech opens gate cleanly; dropping halfway into hysteresis band keeps it open!
        let mut voice_l: Vec<f32> = (0..2_400)
            .map(|i| 0.1 * (TAU * 600.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut voice_r = voice_l.clone();
        gate.process_block(&mut voice_l, &mut voice_r);
        assert!(gate.is_open());

        // -29 dB lies between threshold (-26 dB) and close threshold (-32 dB): gate stays open!
        let mut mid_tail_l: Vec<f32> = (0..2_400)
            .map(|i| 0.036 * (TAU * 600.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut mid_tail_r = mid_tail_l.clone();
        gate.process_block(&mut mid_tail_l, &mut mid_tail_r);
        assert!(gate.is_open(), "hysteresis band should prevent chatter");
    }
}
