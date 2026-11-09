use purloom_dsp::{
    apply_gain, Adsr, Allpass, Biquad, BiquadCoefficients, Comb, Compressor, DelayLine,
    GainComputer, Lfo, OnePole, Oscillator, PeakFollower, PeakingEq, Svf, WetDry,
};

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 2e-5,
        "actual={actual}, expected={expected}"
    );
}

#[test]
fn follower_matches_exponential_attack_and_release() {
    let mut follower = PeakFollower::new();
    follower.set(0.01, 0.02, 48_000.0);
    for n in 1..=480 {
        near(
            follower.process(-1.0),
            (1.0 - 0.001_f64.powf(n as f64 / 480.0)) as f32,
        );
    }
    let start = follower.level();
    for n in 1..=960 {
        near(
            follower.process(0.0),
            start * 0.001_f64.powf(n as f64 / 960.0) as f32,
        );
    }
    follower.reset();
    near(follower.level(), 0.0);
}

#[test]
fn gain_computer_matches_hard_knee_db_curve_and_makeup() {
    let mut gain = GainComputer::new();
    gain.set(-12.0, 4.0, 6.0);
    for input_db in [-60.0_f32, -12.0, -6.0, 0.0] {
        let expected_db = if input_db <= -12.0 {
            input_db
        } else {
            -12.0 + (input_db + 12.0) / 4.0
        } + 6.0;
        let input = 10f32.powf(input_db / 20.0);
        near(
            apply_gain(input, gain.process(input)),
            10f32.powf(expected_db / 20.0),
        );
    }
}

#[test]
fn biquad_matches_hand_computed_recurrence() {
    let coefficients = BiquadCoefficients::new([0.5, 0.25, 0.125], [-0.5, 0.25]).unwrap();
    let mut filter = Biquad::new();
    filter.set_coefficients(coefficients);
    for (n, expected) in [0.5, 0.5, 0.25, 0.0, -0.0625, -0.03125]
        .into_iter()
        .enumerate()
    {
        near(filter.process(if n == 0 { 1.0 } else { 0.0 }), expected);
    }
    filter.reset();
    near(filter.process(0.0), 0.0);
    assert!(BiquadCoefficients::new([1.0, 0.0, 0.0], [-2.0, 0.0]).is_none());
}

#[test]
fn peaking_coefficients_match_analytic_centre_gain() {
    let coefficients = BiquadCoefficients::peaking(3_000.0, 1.0, 12.0, 48_000.0);
    let mut filter = Biquad::new();
    filter.set_coefficients(coefficients);
    let mut energy = 0.0_f64;
    for n in 0..9_600 {
        let input = (std::f32::consts::TAU * n as f32 / 16.0).sin();
        let output = filter.process(input);
        if n >= 4_800 {
            energy += f64::from(output).powi(2);
        }
    }
    let rms = (energy / 4_800.0).sqrt();
    assert!((rms - 10f64.powf(12.0 / 20.0) / 2f64.sqrt()).abs() < 0.001);
}

#[test]
fn comb_impulse_has_explicit_sample_delay_and_feedback() {
    let mut comb = Comb::new(8);
    comb.set(2.0, 0.5, 0.0);
    for (n, expected) in [0.0, 0.0, 1.0, 0.0, 0.5, 0.0, 0.25].into_iter().enumerate() {
        near(comb.process(if n == 0 { 1.0 } else { 0.0 }), expected);
    }
    comb.reset();
    near(comb.process(0.0), 0.0);
}

#[test]
fn allpass_impulse_matches_schroeder_transfer() {
    let mut filter = Allpass::new(8);
    filter.set(2, 0.5);
    for (n, expected) in [-0.5, 0.0, 0.75, 0.0, 0.375, 0.0, 0.1875]
        .into_iter()
        .enumerate()
    {
        near(filter.process(if n == 0 { 1.0 } else { 0.0 }), expected);
    }
    filter.reset();
    near(filter.process(0.0), 0.0);
}

#[test]
fn wet_dry_is_independent_linear_mix_not_equal_power() {
    let mut mix = WetDry::new();
    for (dry, wet, expected) in [
        (1.0, 0.0, 2.0),
        (0.0, 1.0, -4.0),
        (0.25, 0.75, -2.5),
        (0.0, 0.0, 0.0),
    ] {
        mix.set(wet, dry);
        near(mix.process(2.0, -4.0), expected);
    }
}

#[test]
fn cloned_voice_state_is_independent() {
    let mut a = Comb::new(8);
    a.set(2.0, 0.5, 0.2);
    a.process(1.0);
    let mut b = a.clone();
    let mut expected = a.clone();
    for _ in 0..17 {
        a.process(0.8);
    }
    for _ in 0..32 {
        assert_eq!(b.process(0.0), expected.process(0.0));
    }
    let mut a = PeakFollower::new();
    a.set(0.01, 0.1, 48_000.0);
    a.process(1.0);
    let mut b = a;
    a.process(1.0);
    assert_ne!(a.level(), b.process(0.0));
}

#[test]
fn stateful_kernels_can_be_copied_and_reset_per_voice() {
    let mut biquad = Biquad::new();
    biquad.set_coefficients(BiquadCoefficients::new([0.5, 0.0, 0.0], [-0.5, 0.0]).unwrap());
    biquad.process(1.0);
    let mut other = biquad;
    near(other.process(0.0), 0.25);
    biquad.reset();
    near(biquad.process(0.0), 0.0);
    near(other.process(0.0), 0.125);

    let mut allpass = Allpass::new(8);
    allpass.set(1, 0.5);
    allpass.process(1.0);
    let mut other = allpass.clone();
    allpass.reset();
    near(allpass.process(0.0), 0.0);
    near(other.process(0.0), 0.75);
}

#[test]
fn comb_damping_matches_one_pole_in_feedback_loop() {
    let mut comb = Comb::new(8);
    comb.set(1.0, 0.5, 0.5);
    for (n, expected) in [0.0, 1.0, 0.25, 0.1875, 0.140625].into_iter().enumerate() {
        near(comb.process(if n == 0 { 1.0 } else { 0.0 }), expected);
    }
}

#[test]
fn allpass_impulse_energy_is_unity() {
    let mut filter = Allpass::new(8);
    filter.set(3, 0.7);
    let energy: f64 = (0..300)
        .map(|n| f64::from(filter.process(if n == 0 { 1.0 } else { 0.0 })).powi(2))
        .sum();
    let feedback = f64::from(0.7_f32);
    let captured_echoes = (300 - 1) / 3;
    let omitted_energy = (1.0 - feedback * feedback) * feedback.powi(2 * captured_echoes);
    assert!(omitted_energy < 1e-30);
    assert!(
        (energy - (1.0 - omitted_energy)).abs() < 1e-6,
        "energy={energy}, omitted_energy={omitted_energy}"
    );
}

#[test]
fn invalid_kernel_controls_have_finite_fallbacks() {
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut follower = PeakFollower::new();
        follower.set(invalid, invalid, invalid);
        near(follower.process(invalid), 0.0);
        let mut gain = GainComputer::new();
        gain.set(invalid, invalid, invalid);
        near(gain.process(invalid), 1.0);
        let mut mix = WetDry::new();
        mix.set(invalid, invalid);
        near(mix.process(invalid, invalid), 0.0);
        let mut biquad = Biquad::new();
        biquad.set_coefficients(BiquadCoefficients::peaking(
            invalid, invalid, invalid, invalid,
        ));
        near(biquad.process(invalid), 0.0);
        assert!(BiquadCoefficients::new([f64::from(invalid), 0.0, 0.0], [0.0, 0.0]).is_none());
        let mut comb = Comb::new(0);
        comb.set(invalid, invalid, invalid);
        let mut allpass = Allpass::new(0);
        allpass.set(0, invalid);
        for _ in 0..8 {
            assert!(comb.process(invalid).is_finite());
            assert!(allpass.process(invalid).is_finite());
        }
    }
}

#[test]
fn allpass_frequency_magnitude_and_phase_match_analytic_transfer() {
    let samples = 12_000;
    for delay in [1, 3, 7] {
        for feedback in [-0.7_f32, 0.7, 0.99] {
            let mut filter = Allpass::new(8);
            filter.set(delay, feedback);
            let impulse: Vec<f64> = (0..samples)
                .map(|n| f64::from(filter.process(if n == 0 { 1.0 } else { 0.0 })))
                .collect();
            let g = f64::from(feedback);
            let echoes = (samples - 1) / delay;
            let omitted_energy = (1.0 - g * g) * g.powi(2 * echoes as i32);
            assert!(omitted_energy < 1e-15);
            for frequency in [0.0, 0.03125, 0.125, 0.333, 0.49] {
                let omega = std::f64::consts::TAU * frequency;
                let (sine, cosine) = (-omega * delay as f64).sin_cos();
                let denominator_re = 1.0 - g * cosine;
                let denominator_im = -g * sine;
                let norm = denominator_re.powi(2) + denominator_im.powi(2);
                let expected_re = ((cosine - g) * denominator_re + sine * denominator_im) / norm;
                let expected_im = (sine * denominator_re - (cosine - g) * denominator_im) / norm;
                let (actual_re, actual_im) =
                    impulse
                        .iter()
                        .enumerate()
                        .fold((0.0, 0.0), |(re, im), (n, value)| {
                            let (sin, cos) = (-omega * n as f64).sin_cos();
                            (re + value * cos, im + value * sin)
                        });
                let magnitude = actual_re.hypot(actual_im);
                let phase_error = (actual_im * expected_re - actual_re * expected_im)
                    .atan2(actual_re * expected_re + actual_im * expected_im);
                assert!(
                    (magnitude - 1.0).abs() < 2e-5,
                    "D={delay} g={feedback} f={frequency} magnitude={magnitude}"
                );
                assert!(
                    phase_error.abs() < 2e-5,
                    "D={delay} g={feedback} f={frequency} phase_error={phase_error}"
                );
            }
        }
    }
}

#[test]
fn follower_invalid_rates_use_48khz_attack_and_release() {
    for rate in [
        0.0,
        -0.0,
        -1.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut follower = PeakFollower::new();
        follower.set(0.01, 0.1, rate);
        let attack = follower.process(1.0);
        let expected_attack = 1.0 - 0.001_f64.powf(1.0 / (f64::from(0.01_f32) * 48_000.0));
        assert!(
            (f64::from(attack) - expected_attack).abs() < 6e-8,
            "rate={rate} attack={attack} expected={expected_attack}"
        );
        let release = follower.process(0.0);
        let expected_release =
            f64::from(attack) * 0.001_f64.powf(1.0 / (f64::from(0.1_f32) * 48_000.0));
        assert!(
            (f64::from(release) - expected_release).abs() < 2e-9,
            "rate={rate} release={release} expected={expected_release}"
        );
    }
}

#[test]
fn follower_positive_rates_preserve_hz_without_clamping() {
    for rate in [0.5_f32, 1.0, 32.0, 44_100.0, 48_000.0, 96_000.0] {
        let mut follower = PeakFollower::new();
        follower.set(10.0, 20.0, rate);
        let expected = 1.0 - 0.001_f64.powf(1.0 / (10.0 * f64::from(rate)));
        let actual = follower.process(1.0);
        assert!(
            (f64::from(actual) - expected).abs() < 6e-8,
            "rate={rate} actual={actual} expected={expected}"
        );
    }
}

#[test]
fn feedback_kernels_nonfinite_samples_match_zero_without_poisoning_history() {
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut comb = Comb::new(8);
        comb.set(3.0, 0.7, 0.3);
        let mut allpass = Allpass::new(8);
        allpass.set(3, 0.7);
        for sample in [1.0, -0.5, 0.25, 0.0] {
            comb.process(sample);
            allpass.process(sample);
        }
        let mut zero_comb = comb.clone();
        let mut zero_allpass = allpass.clone();
        assert_eq!(comb.process(invalid), zero_comb.process(0.0));
        assert_eq!(allpass.process(invalid), zero_allpass.process(0.0));
        for _ in 0..128 {
            assert_eq!(comb.process(0.0), zero_comb.process(0.0));
            assert_eq!(allpass.process(0.0), zero_allpass.process(0.0));
        }
    }
}

#[test]
fn delay_line_sanitizes_nonfinite_writes_before_and_after_clear() {
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for clear in [false, true] {
            let mut line = DelayLine::new(8);
            for sample in [1.0, -0.5, 0.25, 0.0] {
                line.push(sample);
            }
            if clear {
                line.clear();
            }
            let mut zero = line.clone();
            line.push(invalid);
            zero.push(0.0);
            for _ in 0..32 {
                for delay in [0.0, 0.5, 1.0, 2.5, 8.0] {
                    let actual = line.read(delay);
                    assert!(
                        actual.is_finite(),
                        "invalid={invalid}, clear={clear}, delay={delay}"
                    );
                    assert_eq!(actual, zero.read(delay));
                }
                line.push(0.0);
                zero.push(0.0);
            }
        }
    }
}

#[test]
fn feedback_kernels_sanitize_nonfinite_samples_after_reset() {
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut comb = Comb::new(8);
        comb.set(3.0, 0.7, 0.3);
        let mut allpass = Allpass::new(8);
        allpass.set(3, 0.7);
        for reset in [false, true] {
            comb.process(1.0);
            allpass.process(1.0);
            if reset {
                comb.reset();
                allpass.reset();
            }
            for n in 0..128 {
                let sample = if n == 0 { invalid } else { 0.0 };
                assert!(
                    comb.process(sample).is_finite(),
                    "comb invalid={invalid} reset={reset} n={n}"
                );
                assert!(
                    allpass.process(sample).is_finite(),
                    "allpass invalid={invalid} reset={reset} n={n}"
                );
            }
        }
    }
}

#[test]
fn all_rate_consumers_default_invalid_rates_to_48khz() {
    for rate in [
        0.0,
        -0.0,
        -1.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut oscillator = Oscillator::default();
        let mut oscillator_ref = oscillator;
        oscillator.set_frequency(440.0, rate);
        oscillator_ref.set_frequency(440.0, 48_000.0);
        assert_eq!(oscillator, oscillator_ref, "oscillator rate={rate}");
        let mut lfo = Lfo::new(42);
        let mut lfo_ref = lfo;
        lfo.set_rate(2.0, rate);
        lfo_ref.set_rate(2.0, 48_000.0);
        assert_eq!(lfo, lfo_ref, "lfo rate={rate}");
        let mut adsr = Adsr::default();
        let mut adsr_ref = adsr;
        adsr.set(0.01, 0.1, 0.7, 0.2, rate);
        adsr_ref.set(0.01, 0.1, 0.7, 0.2, 48_000.0);
        assert_eq!(adsr, adsr_ref, "adsr rate={rate}");
        assert_eq!(
            OnePole::new(0.01, rate, 0.0),
            OnePole::new(0.01, 48_000.0, 0.0),
            "onepole rate={rate}"
        );
        let mut svf = Svf::default();
        let mut svf_ref = svf;
        svf.set(1000.0, 0.7, rate);
        svf_ref.set(1000.0, 0.7, 48_000.0);
        assert_eq!(svf, svf_ref, "svf rate={rate}");
        assert_eq!(
            BiquadCoefficients::peaking(3000.0, 1.0, 12.0, rate),
            BiquadCoefficients::peaking(3000.0, 1.0, 12.0, 48_000.0),
            "biquad rate={rate}"
        );
        let mut follower = PeakFollower::new();
        let mut follower_ref = follower;
        follower.set(0.01, 0.1, rate);
        follower_ref.set(0.01, 0.1, 48_000.0);
        assert_eq!(follower, follower_ref, "follower rate={rate}");
        let mut compressor = Compressor::new();
        let mut compressor_ref = compressor;
        compressor.set(-12.0, 4.0, 0.01, 0.1, 6.0, rate);
        compressor_ref.set(-12.0, 4.0, 0.01, 0.1, 6.0, 48_000.0);
        let mut eq = PeakingEq::new();
        let mut eq_ref = eq;
        eq.set(3000.0, 1.0, 12.0, rate);
        eq_ref.set(3000.0, 1.0, 12.0, 48_000.0);
        for _ in 0..128 {
            assert_eq!(compressor.process(0.75), compressor_ref.process(0.75));
            assert_eq!(eq.process(0.75), eq_ref.process(0.75));
        }
    }
}

#[test]
fn filter_frequency_bounds_remain_valid_at_positive_low_sample_rates() {
    for rate in [0.5_f32, 1.0, 16.0, 32.0] {
        let mut svf = Svf::default();
        svf.set(1000.0, 0.7, rate);
        let mut biquad = Biquad::new();
        biquad.set_coefficients(BiquadCoefficients::peaking(1000.0, 0.7, 6.0, rate));
        for n in 0..128 {
            let input = if n == 0 { 1.0 } else { 0.0 };
            let output = svf.process(input);
            assert!(output.low.is_finite() && output.band.is_finite() && output.high.is_finite());
            assert!(biquad.process(input).is_finite());
        }
    }
}

#[test]
fn comb_damping_state_recovers_from_nonfinite_arithmetic_before_and_after_reset() {
    let mut comb = Comb::new(8);
    comb.set(1.0, 0.5, 0.5);
    for reset in [false, true] {
        if reset {
            comb.reset();
        }
        for input in [f32::MAX, -f32::MAX * 0.25, -f32::MAX * 0.9, 0.0] {
            assert!(comb.process(input).is_finite());
        }
        assert_eq!(comb.process(1.0), 0.0);
        assert_eq!(comb.process(0.0), 1.0);
    }
}
