//! RBJ Audio EQ Cookbook biquads (Direct Form II Transposed), denormal/non-finite hardened.

/// Flush subnormals to zero and map non-finite samples to silence.
#[inline]
pub fn sanitize_sample(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < 1e-20 {
        0.0
    } else {
        x
    }
}

/// C1-smooth Padé rational approximation of `tanh(x)`, clamped to `[-1.0, 1.0]` for `|x| >= 3.0`.
/// Maps non-finite inputs to `0.0`.
#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x >= 3.0 {
        return 1.0;
    }
    if x <= -3.0 {
        return -1.0;
    }
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

/// Strictly linear soft clipper for `|x| <= knee` with C1 rational rolloff approaching `ceiling`.
/// Maps non-finite inputs to `0.0`.
#[inline]
pub fn fast_soft_clip(x: f32, knee: f32, ceiling: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let k = if knee.is_finite() { knee.max(0.0) } else { 0.0 };
    let c = if ceiling.is_finite() {
        ceiling.max(k)
    } else {
        k
    };
    let ax = x.abs();
    if ax <= k {
        return x;
    }
    let headroom = c - k;
    let y = if headroom <= 1e-6 {
        c
    } else {
        let d = ax - k;
        let denom = headroom + d;
        if denom.is_finite() {
            k + headroom * (d / denom)
        } else {
            c
        }
    };
    y.copysign(x)
}

/// Fast IEEE-754 base-2 logarithm using `[sqrt(0.5), sqrt(2))` range reduction and a degree-3
/// minimax polynomial (< 0.004 dB error across the full dynamic range).
#[inline]
pub fn fast_log2(x: f32) -> f32 {
    if x.is_nan() || x <= f32::MIN_POSITIVE {
        return -126.0;
    }
    if !x.is_finite() {
        return 128.0;
    }
    // Offset by 0x3f35_04f3 (sqrt(0.5)) so mantissa `m` lands in [sqrt(0.5), sqrt(2)).
    let bits = x.to_bits() as i32;
    let diff = bits.wrapping_sub(0x3f35_04f3);
    let e = (diff >> 23) as f32;
    let m = f32::from_bits(((diff & 0x007f_ffff).wrapping_add(0x3f35_04f3)) as u32);
    let u = m - 1.0;
    let poly = 0.000_583_266 + u * (1.445_644 + u * (-0.760_965_3 + u * 0.447_594_9));
    e + poly
}

/// Fast IEEE-754 base-2 exponential using floor decomposition and a C0-exact degree-3 minimax
/// polynomial on `[0, 1]` (< 0.001 dB error; exact at integer powers of two).
#[inline]
pub fn fast_exp2(x: f32) -> f32 {
    if x.is_nan() || x <= -126.0 {
        return 0.0;
    }
    if x >= 126.0 {
        return f32::from_bits(253 << 23);
    }
    let xi = x.floor();
    let f = x - xi;
    let scale = f32::from_bits(((xi as i32 + 127) as u32) << 23);
    let poly = 1.0 + f * (0.695_424_3 + f * (0.226_307_7 + f * 0.078_268));
    scale * poly
}

/// Fast decibels-to-linear gain conversion (`10^(db / 20)`), accurate to `< 0.001 dB`.
#[inline]
pub fn fast_db_to_linear(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    fast_exp2(db * (std::f32::consts::LOG2_10 / 20.0))
}

/// Fast positive linear-amplitude-to-decibels conversion (`20 * log10(x)`), accurate to `< 0.004 dB`.
#[inline]
pub fn fast_linear_to_db(x: f32) -> f32 {
    fast_log2(x) * (20.0 / std::f32::consts::LOG2_10)
}

fn sanitize_param(x: f32, fallback: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        fallback
    }
}

/// Normalized biquad coefficients (`a0 == 1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoefficients {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
}

impl BiquadCoefficients {
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn from_raw(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        let a0 = if a0.is_finite() && a0.abs() > 1e-12 {
            a0
        } else {
            1.0
        };
        let inv = 1.0 / a0;
        Self {
            b0: sanitize_param(b0 * inv, 0.0),
            b1: sanitize_param(b1 * inv, 0.0),
            b2: sanitize_param(b2 * inv, 0.0),
            a1: sanitize_param(a1 * inv, 0.0),
            a2: sanitize_param(a2 * inv, 0.0),
        }
    }

    pub fn high_pass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        Self::from_raw(
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    pub fn low_pass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let (w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let _ = w0;
        Self::from_raw(
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// Constant 0 dB peak-gain band-pass (RBJ), used as a sidechain detector.
    pub fn band_pass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        Self::from_raw(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
    }

    /// Exact magnitude response `|H(e^jw)|` in dB at `freq_hz` (control rate, f64 math).
    pub fn magnitude_db(&self, freq_hz: f32, sample_rate: f32) -> f32 {
        let w = 2.0 * std::f64::consts::PI * f64::from(freq_hz) / f64::from(sample_rate);
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let (b0, b1, b2) = (f64::from(self.b0), f64::from(self.b1), f64::from(self.b2));
        let (a1, a2) = (f64::from(self.a1), f64::from(self.a2));
        let num_re = b0 + b1 * c1 + b2 * c2;
        let num_im = -(b1 * s1 + b2 * s2);
        let den_re = 1.0 + a1 * c1 + a2 * c2;
        let den_im = -(a1 * s1 + a2 * s2);
        let num = num_re * num_re + num_im * num_im;
        let den = (den_re * den_re + den_im * den_im).max(1e-300);
        (10.0 * (num / den).max(1e-30).log10()) as f32
    }

    pub fn peaking(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let gain_db = sanitize_param(gain_db, 0.0).clamp(-48.0, 48.0);
        let a = 10.0_f32.powf(gain_db / 40.0);
        Self::from_raw(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        )
    }

    pub fn low_shelf(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let gain_db = sanitize_param(gain_db, 0.0).clamp(-48.0, 48.0);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let sq = 2.0 * a.sqrt() * alpha;
        Self::from_raw(
            a * ((a + 1.0) - (a - 1.0) * cos + sq),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
            a * ((a + 1.0) - (a - 1.0) * cos - sq),
            (a + 1.0) + (a - 1.0) * cos + sq,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos),
            (a + 1.0) + (a - 1.0) * cos - sq,
        )
    }

    pub fn high_shelf(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let gain_db = sanitize_param(gain_db, 0.0).clamp(-48.0, 48.0);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let sq = 2.0 * a.sqrt() * alpha;
        Self::from_raw(
            a * ((a + 1.0) + (a - 1.0) * cos + sq),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
            a * ((a + 1.0) + (a - 1.0) * cos - sq),
            (a + 1.0) - (a - 1.0) * cos + sq,
            2.0 * ((a - 1.0) - (a + 1.0) * cos),
            (a + 1.0) - (a - 1.0) * cos - sq,
        )
    }
}

fn cookbook(freq_hz: f32, q: f32, sample_rate: f32) -> (f32, f32, f32) {
    let sr = if sample_rate.is_finite() && sample_rate > 0.0 {
        sample_rate.max(100.0)
    } else {
        48_000.0
    };
    let f = sanitize_param(freq_hz, 1000.0).clamp(10.0, sr * 0.45);
    let q = sanitize_param(q, 0.707).clamp(0.05, 40.0);
    let w0 = 2.0 * std::f32::consts::PI * f / sr;
    (w0, w0.sin() / (2.0 * q), w0.cos())
}

/// One DF-II transposed biquad voice. State is preserved across coefficient updates.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    coeff: BiquadCoefficients,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new()
    }
}

impl Biquad {
    pub const fn new() -> Self {
        Self {
            coeff: BiquadCoefficients::IDENTITY,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn with_coefficients(coeff: BiquadCoefficients) -> Self {
        Self {
            coeff,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn set_coefficients(&mut self, coeff: BiquadCoefficients) {
        self.coeff = coeff;
    }

    pub fn coefficients(&self) -> BiquadCoefficients {
        self.coeff
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = sanitize_sample(x);
        let c = self.coeff;
        let y = sanitize_sample(c.b0 * x + self.z1);
        self.z1 = sanitize_sample(c.b1 * x - c.a1 * y + self.z2);
        self.z2 = sanitize_sample(c.b2 * x - c.a2 * y);
        y
    }

    #[inline]
    pub fn process_block(&mut self, block: &mut [f32]) {
        let c = self.coeff;
        let mut z1 = self.z1;
        let mut z2 = self.z2;
        for s in block.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            let y = c.b0 * x + z1;
            z1 = c.b1 * x - c.a1 * y + z2;
            z2 = c.b2 * x - c.a2 * y;
            *s = y;
        }
        let overflowed = !z1.is_finite() || !z2.is_finite();
        self.z1 = sanitize_sample(z1);
        self.z2 = sanitize_sample(z2);
        if overflowed {
            for s in block.iter_mut() {
                *s = sanitize_sample(*s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms_mag(samples: &[f32]) -> f32 {
        (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
    }

    fn sine(freq: f32, sr: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin() * 0.5)
            .collect()
    }

    #[test]
    fn hpf_attenuates_dc_and_low_freq() {
        let sr = 48_000.0;
        let mut hp = Biquad::with_coefficients(BiquadCoefficients::high_pass(80.0, 0.707, sr));
        let dc: Vec<f32> = std::iter::repeat_n(0.5f32, 4800)
            .map(|x| hp.process(x))
            .collect();
        assert!(
            dc[4000..].iter().all(|x| x.abs() < 0.01),
            "DC must settle to ~0"
        );

        let mut hp2 = Biquad::with_coefficients(BiquadCoefficients::high_pass(80.0, 0.707, sr));
        let low: Vec<f32> = sine(20.0, sr, 4800)
            .iter()
            .map(|x| hp2.process(*x))
            .collect();
        let mut hp3 = Biquad::with_coefficients(BiquadCoefficients::high_pass(80.0, 0.707, sr));
        let high: Vec<f32> = sine(1000.0, sr, 4800)
            .iter()
            .map(|x| hp3.process(*x))
            .collect();
        assert!(rms_mag(&low[2400..]) < rms_mag(&high[2400..]) * 0.25);
    }

    #[test]
    fn peaking_boosts_and_cuts_at_center() {
        let sr = 48_000.0;
        let mut boost =
            Biquad::with_coefficients(BiquadCoefficients::peaking(1000.0, 12.0, 1.0, sr));
        let out: Vec<f32> = sine(1000.0, sr, 4800)
            .iter()
            .map(|x| boost.process(*x))
            .collect();
        // +12 dB => ~3.98x amplitude at center; input RMS is 0.5/sqrt(2), so
        // steady-state output RMS is ~1.41.
        assert!(rms_mag(&out[4000..]) > 1.0, "rms={}", rms_mag(&out[4000..]));

        let mut cut =
            Biquad::with_coefficients(BiquadCoefficients::peaking(1000.0, -12.0, 1.0, sr));
        let out: Vec<f32> = sine(1000.0, sr, 4800)
            .iter()
            .map(|x| cut.process(*x))
            .collect();
        assert!(
            rms_mag(&out[4000..]) < 0.15,
            "rms={}",
            rms_mag(&out[4000..])
        );
    }

    #[test]
    fn shelf_and_lowpass_shapes() {
        let sr = 48_000.0;
        let mut shelf =
            Biquad::with_coefficients(BiquadCoefficients::low_shelf(100.0, 6.0, 0.707, sr));
        let out: Vec<f32> = sine(50.0, sr, 9600)
            .iter()
            .map(|x| shelf.process(*x))
            .collect();
        // Input RMS is ~0.354; +6 dB low shelf below 100 Hz must clearly exceed it.
        assert!(
            rms_mag(&out[8000..]) > 0.55,
            "rms={}",
            rms_mag(&out[8000..])
        );

        let mut lp = Biquad::with_coefficients(BiquadCoefficients::low_pass(200.0, 0.707, sr));
        let out: Vec<f32> = sine(4000.0, sr, 4800)
            .iter()
            .map(|x| lp.process(*x))
            .collect();
        assert!(rms_mag(&out[4000..]) < 0.02);
    }

    #[test]
    fn sanitizes_non_finite_and_subnormal() {
        let mut b =
            Biquad::with_coefficients(BiquadCoefficients::peaking(1000.0, 24.0, 20.0, 48_000.0));
        for x in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e-30,
            -1e-30,
            0.5,
        ] {
            let y = b.process(x);
            assert!(y.is_finite());
        }
        assert_eq!(sanitize_sample(f32::NAN), 0.0);
        assert_eq!(sanitize_sample(1e-25), 0.0);
    }

    #[test]
    fn fast_math_accuracy_and_non_finite_safety() {
        // fast_tanh: odd, bounded in [-1, 1], matches libm tanh within ~0.025, safe on non-finite.
        assert_eq!(fast_tanh(f32::NAN), 0.0);
        assert_eq!(fast_tanh(f32::INFINITY), 0.0);
        assert_eq!(fast_tanh(f32::NEG_INFINITY), 0.0);
        assert_eq!(fast_tanh(0.0), 0.0);
        assert_eq!(fast_tanh(3.0), 1.0);
        assert_eq!(fast_tanh(-3.0), -1.0);
        assert_eq!(fast_tanh(100.0), 1.0);
        assert_eq!(fast_tanh(-100.0), -1.0);
        for i in -300..=300 {
            let x = i as f32 * 0.01;
            let got = fast_tanh(x);
            let exact = x.tanh();
            assert!(
                (got - exact).abs() < 0.025,
                "fast_tanh({x})={got} vs {exact}"
            );
            assert!((got + fast_tanh(-x)).abs() < 1e-6);
        }

        // fast_soft_clip: strictly linear below knee, strictly below ceiling above knee, safe on non-finite.
        assert_eq!(fast_soft_clip(f32::NAN, 0.88, 0.985), 0.0);
        assert_eq!(fast_soft_clip(f32::INFINITY, 0.88, 0.985), 0.0);
        assert_eq!(fast_soft_clip(0.5, 0.88, 0.985), 0.5);
        assert_eq!(fast_soft_clip(-0.88, 0.88, 0.985), -0.88);
        let soft = fast_soft_clip(1.5, 0.88, 0.985);
        assert!(soft > 0.88 && soft < 0.985, "soft={soft}");
        assert_eq!(fast_soft_clip(-1.5, 0.88, 0.985), -soft);
        let extreme = fast_soft_clip(f32::MAX, 0.88, 0.985);
        assert!(extreme.is_finite() && extreme <= 0.985);

        // fast_log2 / fast_exp2 / dB conversions: < 0.005 dB across [-96, +24] dB + non-finite safety.
        assert_eq!(fast_db_to_linear(0.0), 1.0);
        assert_eq!(fast_db_to_linear(f32::NAN), 0.0);
        assert_eq!(fast_db_to_linear(f32::INFINITY), 0.0);
        assert_eq!(fast_db_to_linear(f32::NEG_INFINITY), 0.0);
        assert!(fast_log2(0.0).is_finite());
        assert!(fast_log2(-1.0).is_finite());
        assert!(fast_log2(f32::NAN).is_finite());
        assert!(fast_log2(f32::INFINITY).is_finite());
        assert!(fast_exp2(f32::NAN).is_finite());
        assert!(fast_exp2(f32::INFINITY).is_finite());
        assert!(fast_exp2(f32::NEG_INFINITY).is_finite());
        assert_eq!(fast_exp2(-200.0), 0.0);
        assert!(fast_exp2(200.0).is_finite());

        let mut max_log_db_err = 0.0f32;
        let mut max_exp_db_err = 0.0f32;
        for step in -960..=240 {
            let db = step as f32 * 0.1;
            let exact_lin = 10.0_f32.powf(db / 20.0);
            let got_db = fast_linear_to_db(exact_lin);
            max_log_db_err = max_log_db_err.max((got_db - db).abs());
            let got_lin = fast_db_to_linear(db);
            let exp_err_db = (20.0 * (got_lin / exact_lin).log10()).abs();
            max_exp_db_err = max_exp_db_err.max(exp_err_db);
        }
        assert!(
            max_log_db_err < 0.005,
            "fast_linear_to_db error {max_log_db_err} dB >= 0.005 dB"
        );
        assert!(
            max_exp_db_err < 0.005,
            "fast_db_to_linear error {max_exp_db_err} dB >= 0.005 dB"
        );
    }

    #[test]
    fn cookbook_low_sample_rate_and_extreme_gain_produce_finite_stable_coefficients() {
        for sr in [10.0f32, 1.0, 0.0, -48_000.0, f32::NAN, f32::INFINITY] {
            for c in [
                BiquadCoefficients::high_pass(100.0, 0.707, sr),
                BiquadCoefficients::low_pass(100.0, 0.707, sr),
                BiquadCoefficients::band_pass(100.0, 1.0, sr),
                BiquadCoefficients::peaking(100.0, 6.0, 1.0, sr),
            ] {
                assert!(
                    c.b0.is_finite()
                        && c.b1.is_finite()
                        && c.b2.is_finite()
                        && c.a1.is_finite()
                        && c.a2.is_finite(),
                    "non-finite coefficients for sr={sr}: {c:?}"
                );
            }
        }

        for gain_db in [
            1000.0f32,
            -1000.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            for c in [
                BiquadCoefficients::peaking(1000.0, gain_db, 1.0, 48_000.0),
                BiquadCoefficients::low_shelf(500.0, gain_db, 0.707, 48_000.0),
                BiquadCoefficients::high_shelf(4000.0, gain_db, 0.707, 48_000.0),
            ] {
                assert!(
                    c.b0.is_finite()
                        && c.b1.is_finite()
                        && c.b2.is_finite()
                        && c.a1.is_finite()
                        && c.a2.is_finite(),
                    "non-finite coefficients for gain_db={gain_db}: {c:?}"
                );
                assert!(
                    c.a2.abs() < 1.0 && c.a1.abs() < 1.0 + c.a2,
                    "unstable poles for gain_db={gain_db}: {c:?}"
                );
            }
        }
    }
}
