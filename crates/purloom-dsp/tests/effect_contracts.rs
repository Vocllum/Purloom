use purloom_dsp::{
    apply_gain, Allpass, Biquad, BiquadCoefficients, Comb, Compressor, DelayLine, GainComputer,
    PeakFollower, PeakingEq, Reverb, WetDry,
};

const RATE: f32 = 48_000.0;
const INVALID: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

fn signal(count: usize) -> Vec<f32> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    (0..count)
        .map(|n| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let value = (state >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0;
            if n % 211 == 0 {
                value * 4.0
            } else {
                value
            }
        })
        .collect()
}

fn impulse(count: usize) -> Vec<f32> {
    (0..count).map(|n| if n == 0 { 1.0 } else { 0.0 }).collect()
}

fn run(mut process: impl FnMut(f32) -> f32, input: &[f32]) -> Vec<f32> {
    input.iter().map(|&sample| process(sample)).collect()
}

fn peaking(frequency: f32, q: f32, gain_db: f32) -> BiquadCoefficients {
    BiquadCoefficients::peaking(frequency, q, gain_db, RATE)
}

#[test]
fn peaking_q_is_limited_to_0_1_through_40_and_nonfinite_q_means_0_707() {
    let lowest = peaking(1_000.0, 0.1, 6.0);
    let highest = peaking(1_000.0, 40.0, 6.0);
    for below in [0.099, 0.01, 0.0, -3.0] {
        assert_eq!(peaking(1_000.0, below, 6.0), lowest, "Q {below}");
    }
    for above in [40.01, 100.0, 1.0e6] {
        assert_eq!(peaking(1_000.0, above, 6.0), highest, "Q {above}");
    }
    assert_ne!(peaking(1_000.0, 0.11, 6.0), lowest);
    assert_ne!(peaking(1_000.0, 39.0, 6.0), highest);
    assert_ne!(lowest, BiquadCoefficients::default());
    assert_ne!(highest, BiquadCoefficients::default());
    for invalid in INVALID {
        assert_eq!(peaking(1_000.0, invalid, 6.0), peaking(1_000.0, 0.707, 6.0));
    }
}

#[test]
fn peaking_gain_is_limited_to_120_db_and_nonfinite_gain_means_flat() {
    for (limit, beyond, inside) in [
        (120.0f32, [120.5f32, 240.0, 1.0e9], 119.0f32),
        (-120.0, [-120.5, -240.0, -1.0e9], -119.0),
    ] {
        let edge = peaking(1_000.0, 1.0, limit);
        assert_ne!(edge, BiquadCoefficients::default());
        for gain in beyond {
            assert_eq!(peaking(1_000.0, 1.0, gain), edge, "{gain} dB");
        }
        assert_ne!(peaking(1_000.0, 1.0, inside), edge);
    }
    for invalid in INVALID {
        assert_eq!(peaking(1_000.0, 1.0, invalid), peaking(1_000.0, 1.0, 0.0));
    }
}

#[test]
fn peaking_frequency_stays_between_10_hz_and_0_49_of_the_rate() {
    let floor = peaking(10.0, 1.0, 6.0);
    for below in [9.9, 1.0, 0.0, -50.0] {
        assert_eq!(peaking(below, 1.0, 6.0), floor, "{below} Hz");
    }
    assert_ne!(peaking(11.0, 1.0, 6.0), floor);
    let ceiling = peaking(30_000.0, 1.0, 6.0);
    for above in [24_000.0, 1.0e9, f32::MAX] {
        assert_eq!(peaking(above, 1.0, 6.0), ceiling, "{above} Hz");
    }
    assert_ne!(peaking(23_000.0, 1.0, 6.0), ceiling);
    for invalid in INVALID {
        assert_eq!(peaking(invalid, 1.0, 6.0), peaking(1_000.0, 1.0, 6.0));
    }
    for rate in [4.0f32, 16.0] {
        let low = BiquadCoefficients::peaking(1_000.0, 1.0, 6.0, rate);
        assert_eq!(low, BiquadCoefficients::peaking(100.0, 1.0, 6.0, rate));
        assert_ne!(low, BiquadCoefficients::default());
    }
}

#[test]
fn unstable_marginal_and_nonfinite_sections_are_rejected_at_each_boundary() {
    let numerator = [1.0, 0.0, 0.0];
    for denominator in [
        [-2.0, 1.0],
        [0.0, 1.0],
        [0.0, -1.0],
        [-1.0, 0.0],
        [1.0, 0.0],
        [-2.0, 0.0],
        [2.0, 0.0],
        [0.0, 1.5],
        [-2.0, 1.1],
    ] {
        assert!(
            BiquadCoefficients::new(numerator, denominator).is_none(),
            "{denominator:?}"
        );
    }
    for denominator in [
        [0.0, 0.0],
        [-1.99, 0.995],
        [1.99, 0.995],
        [-1.0, 0.5],
        [1.0, 0.5],
        [0.0, 0.999],
        [0.0, -0.999],
    ] {
        assert!(
            BiquadCoefficients::new(numerator, denominator).is_some(),
            "{denominator:?}"
        );
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for position in 0..3 {
            let mut numerator = [1.0, 0.5, 0.25];
            numerator[position] = bad;
            assert!(BiquadCoefficients::new(numerator, [0.0, 0.0]).is_none());
        }
        for position in 0..2 {
            let mut denominator = [-0.5, 0.25];
            denominator[position] = bad;
            assert!(BiquadCoefficients::new(numerator, denominator).is_none());
        }
    }
}

#[test]
fn a_default_biquad_passes_audio_through_unchanged() {
    let mut biquad = Biquad::new();
    for sample in signal(64) {
        assert_eq!(biquad.process(sample), sample);
    }
}

#[test]
fn biquad_nonfinite_input_matches_zero_and_an_overflowing_output_is_silenced() {
    let coefficients = BiquadCoefficients::new([0.3, -0.2, 0.1], [-0.9, 0.5]).unwrap();
    for invalid in INVALID {
        let mut with_invalid = Biquad::new();
        with_invalid.set_coefficients(coefficients);
        let mut with_zero = with_invalid;
        for sample in signal(50) {
            with_invalid.process(sample);
            with_zero.process(sample);
        }
        assert_ne!(
            with_zero.process(0.0),
            0.0,
            "the history must be non-trivial"
        );
        with_zero = with_invalid;
        assert_eq!(with_invalid.process(invalid), with_zero.process(0.0));
        for _ in 0..64 {
            assert_eq!(with_invalid.process(0.0), with_zero.process(0.0));
        }
    }
    let loud = BiquadCoefficients::new([1.0e30, 0.0, 0.0], [-0.5, 0.0]).unwrap();
    let mut filter = Biquad::new();
    filter.set_coefficients(loud);
    assert_eq!(filter.process(1.0e30), 0.0);
    assert_eq!(filter.process(0.0), 0.0);
    assert_eq!(filter.process(1.0), 1.0e30);
}

fn assert_reset_and_clone<K: Clone>(
    make: impl Fn() -> K,
    process: impl Fn(&mut K, f32) -> f32,
    reset: impl Fn(&mut K),
    warmup: &[f32],
    probe: &[f32],
) {
    let mut fresh = make();
    let expected = run(|sample| process(&mut fresh, sample), probe);
    assert!(
        expected.iter().any(|&sample| sample != 0.0),
        "the probe must excite the kernel"
    );

    let mut used = make();
    run(|sample| process(&mut used, sample), warmup);
    let mut carried = used.clone();
    let mut witness = used.clone();
    let continued = run(|sample| process(&mut used, sample), probe);
    assert_ne!(continued, expected, "the warm-up must leave state behind");
    assert_eq!(
        run(|sample| process(&mut carried, sample), probe),
        continued,
        "a clone carries the state of its source"
    );

    reset(&mut witness);
    assert_eq!(
        run(|sample| process(&mut witness, sample), probe),
        expected,
        "reset clears the state and keeps the configuration"
    );
    reset(&mut used);
    assert_eq!(run(|sample| process(&mut used, sample), probe), expected);
}

#[test]
fn every_stateful_kernel_resets_to_a_fresh_configured_instance_and_clones_carry_state() {
    let warmup = signal(4_000);
    let probe = signal(3_000);
    assert_reset_and_clone(
        || {
            let mut biquad = Biquad::new();
            biquad.set_coefficients(peaking(2_000.0, 2.0, 9.0));
            biquad
        },
        |kernel, sample| kernel.process(sample),
        Biquad::reset,
        &warmup,
        &probe,
    );
    assert_reset_and_clone(
        || {
            let mut eq = PeakingEq::new();
            eq.set(2_000.0, 2.0, 9.0, RATE);
            eq
        },
        |kernel, sample| kernel.process(sample),
        PeakingEq::reset,
        &warmup,
        &probe,
    );
    assert_reset_and_clone(
        || {
            let mut comb = Comb::new(64);
            comb.set(7.5, 0.8, 0.3);
            comb
        },
        |kernel, sample| kernel.process(sample),
        Comb::reset,
        &warmup,
        &probe,
    );
    assert_reset_and_clone(
        || {
            let mut allpass = Allpass::new(64);
            allpass.set(5, 0.6);
            allpass
        },
        |kernel, sample| kernel.process(sample),
        Allpass::reset,
        &warmup,
        &probe,
    );
    assert_reset_and_clone(
        || {
            let mut reverb = Reverb::new(2_000);
            reverb.set(0.5, 0.7, 0.4, 0.5);
            reverb
        },
        |kernel, sample| kernel.process(sample),
        Reverb::reset,
        &warmup,
        &probe,
    );
    assert_reset_and_clone(
        || {
            let mut follower = PeakFollower::new();
            follower.set(0.002, 0.05, RATE);
            follower
        },
        |kernel, sample| kernel.process(sample),
        PeakFollower::reset,
        &warmup,
        &probe,
    );
    assert_reset_and_clone(
        || {
            let mut compressor = Compressor::new();
            compressor.set(-18.0, 4.0, 0.002, 0.05, 3.0, RATE);
            compressor
        },
        |kernel, sample| kernel.process(sample),
        Compressor::reset,
        &warmup,
        &probe,
    );
}

#[test]
fn comb_feedback_and_damping_are_limited_below_unity() {
    let first_echoes = |feedback: f32| {
        let mut comb = Comb::new(8);
        comb.set(2.0, feedback, 0.0);
        run(|sample| comb.process(sample), &impulse(9))
    };
    let positive = [1.0f32, 0.999, 0.998_001, 0.997_003];
    let negative = [1.0f32, -0.999, 0.998_001, -0.997_003];
    for beyond in [1.5, 3.0, 1.0e9] {
        let rising = first_echoes(beyond);
        let alternating = first_echoes(-beyond);
        for (step, index) in [2usize, 4, 6, 8].into_iter().enumerate() {
            assert!((rising[index] - positive[step]).abs() < 1e-5, "{rising:?}");
            assert!(
                (alternating[index] - negative[step]).abs() < 1e-5,
                "{alternating:?}"
            );
        }
    }
    assert_eq!(first_echoes(0.999), first_echoes(1.5));
    assert_eq!(first_echoes(-0.999), first_echoes(-1.5));
    assert_ne!(first_echoes(0.99), first_echoes(0.999));
    assert_ne!(first_echoes(-0.99), first_echoes(-0.999));

    let smoothed = |damping: f32| {
        let mut comb = Comb::new(8);
        comb.set(2.0, 0.5, damping);
        run(|sample| comb.process(sample), &signal(400))
    };
    assert_eq!(smoothed(1.5), smoothed(0.999));
    assert_eq!(smoothed(-1.0), smoothed(0.0));
    assert_ne!(smoothed(0.99), smoothed(0.999));
    assert_ne!(smoothed(0.01), smoothed(0.0));
}

#[test]
fn comb_delay_is_limited_to_one_sample_and_the_line_capacity() {
    let echo_index = |delay: f32| {
        let mut comb = Comb::new(8);
        comb.set(delay, 0.0, 0.0);
        run(|sample| comb.process(sample), &impulse(24))
            .iter()
            .position(|&sample| sample == 1.0)
            .unwrap()
    };
    for short in [1.0, 0.5, 0.0, -4.0] {
        assert_eq!(echo_index(short), 1, "{short}");
    }
    for long in [8.0, 9.0, 100.0, 1.0e9] {
        assert_eq!(echo_index(long), 8, "{long}");
    }
    assert_eq!(echo_index(5.0), 5);
    for invalid in INVALID {
        let mut fallback = Comb::new(8);
        fallback.set(invalid, invalid, invalid);
        let mut plain = Comb::new(8);
        plain.set(1.0, 0.0, 0.0);
        let input = signal(100);
        assert_eq!(
            run(|sample| fallback.process(sample), &input),
            run(|sample| plain.process(sample), &input)
        );
    }
}

#[test]
fn comb_silences_an_interpolation_that_overflows_instead_of_returning_nan() {
    let mut comb = Comb::new(8);
    comb.set(1.0, 0.0, 0.0);
    let outputs = run(
        |sample| comb.process(sample),
        &[0.0, f32::MAX, -f32::MAX, 0.0, 0.0],
    );
    assert_eq!(outputs, [0.0, 0.0, f32::MAX, 0.0, 0.0]);
    for delay in [1.0, 1.5, 2.0, 2.5, 3.0] {
        for (first, second) in [(f32::MAX, -f32::MAX), (-3.0e38, 3.0e38)] {
            let mut comb = Comb::new(8);
            comb.set(delay, 0.5, 0.2);
            for sample in [0.0, first, second, 0.0, 0.0, 0.0, 0.0, 0.0] {
                assert!(
                    comb.process(sample).is_finite(),
                    "delay {delay} after {first} then {second}"
                );
            }
        }
    }
}

#[test]
fn allpass_feedback_is_limited_below_unity_and_delay_to_the_line_capacity() {
    let echoes = |feedback: f32| {
        let mut allpass = Allpass::new(8);
        allpass.set(2, feedback);
        run(|sample| allpass.process(sample), &impulse(9))
    };
    for beyond in [1.5, 3.0, 1.0e9] {
        assert_eq!(echoes(beyond), echoes(0.999));
        assert_eq!(echoes(-beyond), echoes(-0.999));
    }
    assert_ne!(echoes(0.99), echoes(0.999));
    assert_ne!(echoes(-0.99), echoes(-0.999));
    let first = echoes(0.999);
    assert!((first[0] + 0.999).abs() < 1e-6, "{first:?}");
    assert!((first[2] - (1.0 - 0.999 * 0.999)).abs() < 1e-6, "{first:?}");

    let echo_index = |delay: usize| {
        let mut allpass = Allpass::new(8);
        allpass.set(delay, 0.5);
        run(|sample| allpass.process(sample), &impulse(24))
            .iter()
            .skip(1)
            .position(|&sample| sample != 0.0)
            .unwrap()
            + 1
    };
    assert_eq!(echo_index(1), 1);
    assert_eq!(echo_index(5), 5);
    for long in [8, 9, 100, usize::MAX] {
        assert_eq!(echo_index(long), 8, "{long}");
    }
    assert_eq!(echo_index(0), 1);
    for invalid in INVALID {
        let mut fallback = Allpass::new(8);
        fallback.set(3, invalid);
        let mut plain = Allpass::new(8);
        plain.set(3, 0.0);
        let input = signal(100);
        assert_eq!(
            run(|sample| fallback.process(sample), &input),
            run(|sample| plain.process(sample), &input)
        );
    }
}

#[test]
fn allpass_output_and_input_are_sanitized() {
    let mut allpass = Allpass::new(8);
    allpass.set(1, 0.5);
    assert_eq!(allpass.process(f32::MAX), -f32::MAX * 0.5);
    assert_eq!(allpass.process(-f32::MAX), 0.0);
    for _ in 0..8 {
        assert!(allpass.process(0.0).is_finite());
    }
    for invalid in INVALID {
        let mut fresh = Allpass::new(8);
        fresh.set(1, 0.5);
        let mut poisoned = fresh.clone();
        assert_eq!(poisoned.process(invalid), fresh.process(0.0));
    }
}

#[test]
fn wet_dry_limits_each_gain_to_zero_through_one_and_nonfinite_gains_mute() {
    let mut mix = WetDry::new();
    for beyond in [1.5, 2.0, 1.0e9] {
        mix.set(beyond, beyond);
        assert_eq!(mix.process(0.5, 0.25), 0.75);
    }
    for below in [-0.5, -1.0, -1.0e9] {
        mix.set(below, below);
        assert_eq!(mix.process(0.5, 0.25), 0.0);
    }
    for invalid in INVALID {
        mix.set(invalid, 1.0);
        assert_eq!(mix.process(0.5, 0.25), 0.5);
        mix.set(1.0, invalid);
        assert_eq!(mix.process(0.5, 0.25), 0.25);
    }
    mix.set(0.5, 0.25);
    assert_eq!(mix.process(2.0, 4.0), 2.5);
}

#[test]
fn a_new_wet_dry_passes_the_dry_signal_through() {
    let mix = WetDry::new();
    assert_eq!(mix.process(0.5, 100.0), 0.5);
    assert_eq!(mix.process(-2.0, 0.0), -2.0);
}

#[test]
fn apply_gain_multiplies_and_silences_invalid_or_overflowing_results() {
    assert_eq!(apply_gain(2.0, 0.5), 1.0);
    assert_eq!(apply_gain(-3.0, 2.0), -6.0);
    for invalid in INVALID {
        assert_eq!(apply_gain(invalid, 1.0), 0.0);
        assert_eq!(apply_gain(1.0, invalid), 0.0);
    }
    assert_eq!(apply_gain(f32::MAX, 2.0), 0.0);
}

#[test]
fn gain_computer_limits_its_controls_and_defaults_to_unity() {
    let sweep = [0.0, 1.0e-6, 0.01, 0.1, 0.5, 1.0, 4.0, 20.0, 1.0e6];
    let curve = |threshold: f32, ratio: f32, makeup: f32| {
        let mut gain = GainComputer::new();
        gain.set(threshold, ratio, makeup);
        sweep.map(|level| gain.process(level))
    };
    assert_eq!(curve(500.0, 4.0, 0.0), curve(24.0, 4.0, 0.0));
    assert_ne!(curve(23.0, 4.0, 0.0), curve(24.0, 4.0, 0.0));
    assert_eq!(curve(-500.0, 4.0, 0.0), curve(-120.0, 4.0, 0.0));
    assert_ne!(curve(-119.0, 4.0, 0.0), curve(-120.0, 4.0, 0.0));
    assert_eq!(curve(-6.0, 0.5, 0.0), curve(-6.0, 1.0, 0.0));
    assert_eq!(curve(-6.0, -4.0, 0.0), curve(-6.0, 1.0, 0.0));
    assert_ne!(curve(-6.0, 1.01, 0.0), curve(-6.0, 1.0, 0.0));
    assert_eq!(curve(-6.0, 4.0, 500.0), curve(-6.0, 4.0, 24.0));
    assert_ne!(curve(-6.0, 4.0, 23.0), curve(-6.0, 4.0, 24.0));
    assert_eq!(curve(-6.0, 4.0, -500.0), curve(-6.0, 4.0, -120.0));
    assert_ne!(curve(-6.0, 4.0, -119.0), curve(-6.0, 4.0, -120.0));
    for invalid in INVALID {
        assert_eq!(curve(invalid, 4.0, 0.0), curve(0.0, 4.0, 0.0));
        assert_eq!(curve(-6.0, invalid, 0.0), curve(-6.0, 1.0, 0.0));
        assert_eq!(curve(-6.0, 4.0, invalid), curve(-6.0, 4.0, 0.0));
    }
    let fresh = GainComputer::new();
    for level in sweep {
        assert_eq!(fresh.process(level), 1.0, "{level}");
    }
    let mut gain = GainComputer::new();
    gain.set(-12.0, 4.0, 0.0);
    assert!((gain.process(1.0) - 10f32.powf(-9.0 / 20.0)).abs() < 1e-6);
    assert!((gain.process(-1.0) - gain.process(1.0)).abs() < 1e-9);
    assert_eq!(gain.process(0.0), 1.0);
    assert_eq!(gain.process(10f32.powf(-24.0 / 20.0)), 1.0);
    for invalid in INVALID {
        assert_eq!(gain.process(invalid), 1.0);
    }
}

#[test]
fn peak_follower_one_sample_time_constant_is_not_instant_and_input_is_rectified() {
    let mut follower = PeakFollower::new();
    follower.set(1.0, 1.0, 1.0);
    assert!((follower.process(1.0) - 0.999).abs() < 1e-6);
    let mut rectified = PeakFollower::new();
    rectified.set(0.01, 0.01, RATE);
    let mut positive = PeakFollower::new();
    positive.set(0.01, 0.01, RATE);
    for sample in signal(200) {
        assert_eq!(rectified.process(-sample), positive.process(sample.abs()));
    }
    let mut instant = PeakFollower::new();
    instant.set(0.0, 0.0, RATE);
    assert_eq!(instant.process(0.75), 0.75);
    assert_eq!(instant.process(0.25), 0.25);
    instant.set(-1.0, -1.0, RATE);
    assert_eq!(instant.process(0.5), 0.5);
    assert_eq!(instant.level(), 0.5);
    let mut slow = PeakFollower::new();
    slow.set(0.1, 0.5, RATE);
    let attack_step = 1.0 - 0.001f64.powf(1.0 / (0.1f64 * 48_000.0));
    assert!((f64::from(slow.process(1.0)) - attack_step).abs() < 1e-7);
    for _ in 0..4_000 {
        slow.process(1.0);
    }
    let peak = slow.level();
    let release_coefficient = 0.001f64.powf(1.0 / (0.5f64 * 48_000.0));
    assert!((f64::from(slow.process(0.0)) - f64::from(peak) * release_coefficient).abs() < 1e-6);
}

#[test]
fn a_new_compressor_is_transparent_and_matches_its_documented_defaults() {
    let mut fresh = Compressor::new();
    let mut explicit = Compressor::new();
    explicit.set(0.0, 1.0, 0.01, 0.1, 0.0, 48_000.0);
    let input: Vec<f32> = signal(4_000).iter().map(|sample| sample * 3.0).collect();
    assert_eq!(
        run(|sample| fresh.process(sample), &input),
        run(|sample| explicit.process(sample), &input)
    );
    let mut unity = Compressor::new();
    for sample in &input {
        assert_eq!(unity.process(*sample), *sample);
    }
}

#[test]
fn delay_line_reads_are_clamped_and_nonfinite_delays_read_the_newest_sample() {
    let mut line = DelayLine::new(8);
    for sample in 1..=12 {
        line.push(sample as f32);
    }
    assert_eq!(line.read(0.0), 12.0);
    assert_eq!(line.read(3.0), 9.0);
    assert_eq!(line.read(8.0), 4.0);
    for beyond in [8.5, 9.0, 100.0, 1.0e9, f32::INFINITY] {
        assert_eq!(line.read(beyond), 4.0, "{beyond}");
    }
    for below in [-0.5, -3.0, f32::NEG_INFINITY, f32::NAN] {
        assert_eq!(line.read(below), 12.0, "{below}");
    }
    assert_eq!(line.read(2.5), 9.5);
    line.clear();
    for delay in [0.0, 1.0, 5.5, 8.0] {
        assert_eq!(line.read(delay), 0.0);
    }
}

fn reference_reverb(input: &[f32], wet: f64, room: f64, damp: f64, dry: f64) -> Vec<f64> {
    let comb_delays = [1116usize, 1188, 1277, 1356];
    let allpass_delays = [225usize, 556];
    let feedback = (0.28 + 0.7 * room.clamp(0.0, 1.0)).clamp(-0.999, 0.999);
    let damping = damp.clamp(0.0, 1.0).clamp(0.0, 0.999);
    let mut comb_pushed: Vec<Vec<f64>> = vec![Vec::new(); 4];
    let mut comb_filtered = [0.0f64; 4];
    let mut allpass_pushed: Vec<Vec<f64>> = vec![Vec::new(); 2];
    let mut output = Vec::new();
    for (n, &sample) in input.iter().enumerate() {
        let x = f64::from(sample);
        let mut sum = 0.0;
        for index in 0..4 {
            let delayed = if n >= comb_delays[index] {
                comb_pushed[index][n - comb_delays[index]]
            } else {
                0.0
            };
            comb_filtered[index] = delayed + (comb_filtered[index] - delayed) * damping;
            comb_pushed[index].push(x + comb_filtered[index] * feedback);
            sum += delayed;
        }
        let mut mono = sum * 0.25;
        for index in 0..2 {
            let delayed = if n >= allpass_delays[index] {
                allpass_pushed[index][n - allpass_delays[index]]
            } else {
                0.0
            };
            let result = delayed - 0.5 * mono;
            allpass_pushed[index].push(mono + 0.5 * result);
            mono = result;
        }
        output.push(dry * x + wet * mono);
    }
    output
}

#[test]
fn reverb_matches_an_independent_reference_model_sample_for_sample() {
    let burst = signal(7_000);
    let single = impulse(7_000);
    for (wet, room, damp, dry) in [
        (0.33, 0.8, 0.2, 0.67),
        (1.0, 0.5, 0.5, 0.0),
        (0.5, 0.0, 0.0, 0.5),
        (0.7, 1.0, 1.0, 0.3),
        (0.25, 0.3, 0.9, 1.0),
    ] {
        for input in [&burst, &single] {
            let mut reverb = Reverb::new(4_000);
            reverb.set(wet as f32, room as f32, damp as f32, dry as f32);
            let actual = run(|sample| reverb.process(sample), input);
            let expected = reference_reverb(
                input,
                f64::from(wet as f32),
                f64::from(room as f32),
                f64::from(damp as f32),
                f64::from(dry as f32),
            );
            let worst = actual
                .iter()
                .zip(&expected)
                .map(|(a, e)| (f64::from(*a) - e).abs())
                .fold(0.0, f64::max);
            let peak = expected.iter().fold(0.0f64, |m, e| m.max(e.abs()));
            assert!(peak > 0.01);
            assert!(
                worst < 2e-5 * peak.max(1.0),
                "wet {wet} room {room} damp {damp} dry {dry}: worst {worst}, peak {peak}"
            );
        }
    }
}

#[test]
fn reverb_first_reflection_arrives_at_the_shortest_comb_delay_with_an_analytic_amplitude() {
    for (room, damp) in [(0.0f32, 0.0f32), (0.8, 0.2), (1.0, 1.0)] {
        let mut reverb = Reverb::new(4_000);
        reverb.set(1.0, room, damp, 0.0);
        let output = run(|sample| reverb.process(sample), &impulse(1_200));
        assert!(output[..1_116].iter().all(|&sample| sample == 0.0));
        assert_eq!(output[1_116], 0.0625);
    }
}

#[test]
fn reverb_mix_controls_are_linear_dry_and_wet_gains() {
    let input = signal(3_000);
    let render = |wet: f32, dry: f32| {
        let mut reverb = Reverb::new(4_000);
        reverb.set(wet, 0.6, 0.4, dry);
        run(|sample| reverb.process(sample), &input)
    };
    assert_eq!(render(0.0, 1.0), input);
    let full = render(1.0, 0.0);
    let half = render(0.5, 0.0);
    for (full, half) in full.iter().zip(&half) {
        assert!((half - 0.5 * full).abs() <= 1e-6 * full.abs().max(1.0));
    }
    let mixed = render(0.5, 0.25);
    for ((mixed, wet), dry) in mixed.iter().zip(&half).zip(&input) {
        assert!((mixed - (wet + 0.25 * dry)).abs() <= 1e-6 * mixed.abs().max(1.0));
    }
    assert_eq!(render(2.0, 2.0), render(1.0, 1.0));
    assert_eq!(render(-1.0, 1.0), render(0.0, 1.0));
}

#[test]
fn reverb_room_size_damping_and_fallbacks_are_bounded() {
    let input = signal(5_000);
    let render = |room: f32, damp: f32| {
        let mut reverb = Reverb::new(4_000);
        reverb.set(1.0, room, damp, 0.0);
        run(|sample| reverb.process(sample), &input)
    };
    assert_eq!(render(2.0, 0.3), render(1.0, 0.3));
    assert_eq!(render(1.0e9, 0.3), render(1.0, 0.3));
    assert_eq!(render(-1.0, 0.3), render(0.0, 0.3));
    assert_ne!(render(0.99, 0.3), render(1.0, 0.3));
    assert_ne!(render(0.01, 0.3), render(0.0, 0.3));
    assert_eq!(render(0.5, 3.0), render(0.5, 1.0));
    assert_eq!(render(0.5, -1.0), render(0.5, 0.0));
    assert_ne!(render(0.5, 0.99), render(0.5, 1.0));
    for invalid in INVALID {
        assert_eq!(render(invalid, 0.3), render(0.5, 0.3));
        assert_eq!(render(0.5, invalid), render(0.5, 0.5));
    }
}

#[test]
fn a_new_reverb_uses_the_documented_defaults_and_any_requested_capacity() {
    let input = signal(6_000);
    let render = |mut reverb: Reverb| run(|sample| reverb.process(sample), &input);
    let mut explicit = Reverb::new(4_000);
    explicit.set(0.33, 0.8, 0.2, 0.67);
    let defaults = render(Reverb::new(4_000));
    assert_eq!(defaults, render(explicit));
    assert_eq!(defaults, render(Reverb::new(0)));
    assert_eq!(defaults, render(Reverb::new(48_000)));
}

#[test]
fn reverb_output_stays_finite_for_extreme_finite_input() {
    let mut reverb = Reverb::new(4_000);
    reverb.set(1.0, 1.0, 0.0, 1.0);
    for n in 0..8_000 {
        let sample = if n % 3 == 0 { f32::MAX } else { -f32::MAX };
        assert!(reverb.process(sample).is_finite(), "sample {n}");
    }
}

#[test]
fn feedback_tails_reach_exact_silence_instead_of_sticking_at_the_smallest_subnormal() {
    let mut comb = Comb::new(8);
    comb.set(2.0, 0.9, 0.5);
    let mut allpass = Allpass::new(8);
    allpass.set(1, 0.99);
    let mut follower = PeakFollower::new();
    follower.set(0.01, 0.1, RATE);
    follower.process(1.0);
    let mut reverb = Reverb::new(2_000);
    reverb.set(1.0, 0.5, 0.2, 0.0);
    let (mut comb_tail, mut allpass_tail, mut follower_tail, mut reverb_tail) = (0, 0, 0, 0);
    for n in 0..400_000usize {
        let excitation = if n == 0 { 1.0 } else { 0.0 };
        if n < 200_000 {
            let from_comb = comb.process(excitation);
            let from_allpass = allpass.process(excitation);
            let level = follower.process(0.0);
            if n >= 190_000 {
                comb_tail += usize::from(from_comb != 0.0);
                allpass_tail += usize::from(from_allpass != 0.0);
                follower_tail += usize::from(level != 0.0);
            }
        }
        let from_reverb = reverb.process(excitation);
        if n >= 350_000 {
            reverb_tail += usize::from(from_reverb != 0.0);
        }
    }
    assert_eq!(
        (comb_tail, allpass_tail, follower_tail, reverb_tail),
        (0, 0, 0, 0)
    );
    assert_eq!(follower.level(), 0.0);
}

#[test]
fn a_decayed_comb_is_exactly_a_cleared_comb_and_never_emits_subnormal_samples() {
    let mut comb = Comb::new(8);
    comb.set(2.0, 0.9, 0.9);
    for n in 0..20_000 {
        comb.process(if n == 0 { 1.0 } else { 0.0 });
    }
    let mut cleared = comb.clone();
    cleared.reset();
    assert_eq!(comb, cleared);

    let mut weak = Comb::new(8);
    weak.set(2.0, 1.0e-14, 0.0);
    let outputs = run(
        |sample| weak.process(sample),
        &[1.0e-25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    );
    assert_eq!(outputs[2], 1.0e-25);
    assert!(
        outputs[3..].iter().all(|&sample| sample == 0.0),
        "{outputs:?}"
    );
}
