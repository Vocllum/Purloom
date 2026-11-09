use purloom_dsp::{Biquad, BiquadCoefficients, PeakingEq};

const RATES: [f32; 4] = [48_000.0, 96_000.0, 192_000.0, 384_000.0];

fn cookbook(frequency: f64, q: f64, gain_db: f64, rate: f64) -> ([f64; 3], [f64; 2]) {
    let amplitude = 10f64.powf(gain_db / 40.0);
    let (sin, cos) = (std::f64::consts::TAU * frequency / rate).sin_cos();
    let alpha = sin / (2.0 * q);
    let a0 = 1.0 + alpha / amplitude;
    (
        [
            (1.0 + alpha * amplitude) / a0,
            -2.0 * cos / a0,
            (1.0 - alpha * amplitude) / a0,
        ],
        [-2.0 * cos / a0, (1.0 - alpha / amplitude) / a0],
    )
}

fn analytic_gain_db(coefficients: ([f64; 3], [f64; 2]), frequency: f64, rate: f64) -> f64 {
    let (b, a) = coefficients;
    let omega = std::f64::consts::TAU * frequency / rate;
    let (s1, c1) = omega.sin_cos();
    let (s2, c2) = (2.0 * omega).sin_cos();
    let numerator = (b[0] + b[1] * c1 + b[2] * c2, -(b[1] * s1 + b[2] * s2));
    let denominator = (1.0 + a[0] * c1 + a[1] * c2, -(a[0] * s1 + a[1] * s2));
    10.0 * ((numerator.0.powi(2) + numerator.1.powi(2))
        / (denominator.0.powi(2) + denominator.1.powi(2)))
    .log10()
}

fn settle_samples(coefficients: ([f64; 3], [f64; 2])) -> usize {
    let [a1, a2] = coefficients.1;
    let discriminant = a1 * a1 - 4.0 * a2;
    let radius = if discriminant < 0.0 {
        a2.sqrt()
    } else {
        let root = discriminant.sqrt();
        ((-a1 + root) / 2.0).abs().max(((-a1 - root) / 2.0).abs())
    };
    (14.0 / (1.0 - radius)).ceil() as usize
}

fn filter(frequency: f32, q: f32, gain_db: f32, rate: f32) -> Biquad {
    let mut biquad = Biquad::new();
    biquad.set_coefficients(BiquadCoefficients::peaking(frequency, q, gain_db, rate));
    biquad
}

fn tone_gain_db(mut biquad: Biquad, frequency: f64, rate: f64, settle: usize) -> f64 {
    let window = (5.0 * rate / frequency).round() as usize;
    let (mut in_phase, mut quadrature) = (0.0, 0.0);
    for n in 0..settle + window {
        let phase = std::f64::consts::TAU * frequency * n as f64 / rate;
        let output = f64::from(biquad.process(phase.sin() as f32));
        if n >= settle {
            in_phase += output * phase.sin();
            quadrature += output * phase.cos();
        }
    }
    20.0 * (2.0 * in_phase.hypot(quadrature) / window as f64).log10()
}

fn dc_gain_db(mut biquad: Biquad, settle: usize) -> f64 {
    let mut last = 0.0;
    for _ in 0..settle {
        last = biquad.process(1.0);
    }
    20.0 * f64::from(last).abs().log10()
}

#[test]
fn ten_hz_peaking_gain_matches_the_cookbook_at_every_audio_rate() {
    for rate in RATES {
        for gain_db in [12.0f32, -12.0] {
            let reference = cookbook(10.0, 4.0, f64::from(gain_db), f64::from(rate));
            let settle = settle_samples(reference);
            let rate = f64::from(rate);
            let label = format!("{rate} Hz {gain_db} dB");
            let centre = tone_gain_db(filter(10.0, 4.0, gain_db, rate as f32), 10.0, rate, settle);
            assert!(
                (centre - f64::from(gain_db)).abs() < 0.005,
                "{label}: centre {centre} dB"
            );
            let dc = dc_gain_db(filter(10.0, 4.0, gain_db, rate as f32), settle);
            assert!(dc.abs() < 0.005, "{label}: DC {dc} dB");
            let off_centre =
                tone_gain_db(filter(10.0, 4.0, gain_db, rate as f32), 40.0, rate, settle);
            let expected = analytic_gain_db(reference, 40.0, rate);
            assert!(
                (off_centre - expected).abs() < 0.005,
                "{label}: 40 Hz {off_centre} dB, expected {expected} dB"
            );
        }
    }
}

#[test]
fn ten_hz_peaking_filters_are_stable_and_ring_out_at_every_audio_rate() {
    for rate in RATES {
        for gain_db in [12.0f32, -12.0] {
            let reference = cookbook(10.0, 4.0, f64::from(gain_db), f64::from(rate));
            let mut biquad = filter(10.0, 4.0, gain_db, rate);
            let ring = 2 * settle_samples(reference);
            let mut early_peak = 0.0f32;
            let mut late_peak = 0.0f32;
            for n in 0..ring {
                let output = biquad.process(if n == 0 { 1.0 } else { 0.0 });
                assert!(output.is_finite(), "{rate} Hz {gain_db} dB at {n}");
                if n < ring / 100 {
                    early_peak = early_peak.max(output.abs());
                }
                if n >= ring / 2 {
                    late_peak = late_peak.max(output.abs());
                }
            }
            assert!(
                early_peak > 1e-3,
                "{rate} Hz {gain_db} dB never rang: {early_peak}"
            );
            assert!(
                late_peak < 1e-6,
                "{rate} Hz {gain_db} dB still rings: {late_peak}"
            );
        }
    }
}

#[test]
fn the_normal_range_never_silently_falls_back_to_a_unity_section() {
    let unity = BiquadCoefficients::default();
    for rate in [
        8_000.0f32,
        22_050.0,
        44_100.0,
        48_000.0,
        96_000.0,
        176_400.0,
        192_000.0,
        384_000.0,
        768_000.0,
        1_536_000.0,
    ] {
        for frequency in [10.0f32, 20.0, 100.0, 1_000.0, 3_000.0] {
            for q in [0.1f32, 0.707, 4.0, 40.0] {
                for gain_db in [-24.0f32, -12.0, -0.5, 0.5, 12.0, 24.0] {
                    assert_ne!(
                        BiquadCoefficients::peaking(frequency, q, gain_db, rate),
                        unity,
                        "{frequency} Hz Q{q} {gain_db} dB at {rate} Hz"
                    );
                }
            }
        }
    }
}

#[test]
fn centre_gain_is_the_requested_boost_or_cut_across_q_and_depth() {
    let rate = 48_000.0f32;
    for q in [0.1f32, 0.707, 4.0, 40.0] {
        for gain_db in [-40.0f32, -12.0, -3.0, 3.0, 12.0, 40.0] {
            let reference = cookbook(1_000.0, f64::from(q), f64::from(gain_db), f64::from(rate));
            let settle = settle_samples(reference);
            let measured = tone_gain_db(
                filter(1_000.0, q, gain_db, rate),
                1_000.0,
                f64::from(rate),
                settle,
            );
            assert!(
                (measured - f64::from(gain_db)).abs() < 0.005,
                "Q{q} {gain_db} dB: {measured} dB"
            );
        }
    }
}

#[test]
fn the_peaking_eq_is_the_cookbook_section_and_nothing_else() {
    for (frequency, q, gain_db, rate) in [
        (10.0f32, 4.0f32, 12.0f32, 192_000.0f32),
        (1_000.0, 0.707, -9.0, 48_000.0),
        (8_000.0, 2.5, 6.0, 96_000.0),
    ] {
        let mut eq = PeakingEq::new();
        eq.set(frequency, q, gain_db, rate);
        let mut section = filter(frequency, q, gain_db, rate);
        for n in 0..4_000 {
            let input = (n as f32 * 0.37).sin() + if n % 97 == 0 { 0.5 } else { 0.0 };
            assert_eq!(eq.process(input), section.process(input));
        }
    }
}
