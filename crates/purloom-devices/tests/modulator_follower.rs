mod common;

use purloom_devices::modulator::{FollowerSource, Polarity};

const SAMPLE_RATE: f32 = 48_000.0;

fn follower() -> FollowerSource {
    FollowerSource::new(SAMPLE_RATE)
}

fn exact_coefficient(seconds: f32, sample_rate: f32) -> f64 {
    if seconds == 0.0 {
        1.0
    } else {
        1.0 - (-1.0 / (f64::from(seconds) * f64::from(sample_rate))).exp()
    }
}

fn coefficient(seconds: f32, sample_rate: f32) -> f32 {
    exact_coefficient(seconds, sample_rate) as f32
}

fn instant() -> FollowerSource {
    let mut source = follower();
    source.set_attack(0.0);
    source.set_release(0.0);
    source
}

fn signal(length: usize) -> Vec<f32> {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    (0..length)
        .map(|index| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = ((state >> 40) as f32 / 8_388_608.0) - 1.0;
            let swell = ((index as f32) * 0.0007).sin().abs();
            let burst = if (index / 3_000) % 2 == 0 { 1.0 } else { 0.02 };
            noise * swell * burst
        })
        .collect()
}

fn reference(signal: &[f32], attack: f32, release: f32, gain: f32) -> Vec<f32> {
    let attack = exact_coefficient(attack, SAMPLE_RATE);
    let release = exact_coefficient(release, SAMPLE_RATE);
    let mut envelope = 0.0f64;
    signal
        .iter()
        .map(|&sample| {
            let level = (f64::from(sample) * f64::from(gain)).abs();
            let coefficient = if level > envelope { attack } else { release };
            envelope += coefficient * (level - envelope);
            if envelope < 1e-12 {
                envelope = 0.0;
            }
            (envelope as f32).clamp(0.0, 1.0)
        })
        .collect()
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    let input = signal(4_000);
    for rate in [
        0.0,
        -0.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut source = FollowerSource::new(rate);
        let mut expected = follower();
        assert_eq!(source, expected, "{rate}");
        assert_eq!(source.process(&input), expected.process(&input), "{rate}");
        assert_eq!(source, expected, "{rate}");
    }
}

#[test]
fn usable_sample_rates_set_the_time_constants() {
    for rate in [8_000.0, 44_100.0, 96_000.0] {
        let mut source = FollowerSource::new(rate);
        assert_eq!(source.process(&[1.0]), coefficient(0.01, rate), "{rate}");
    }
    for rate in [f32::MIN_POSITIVE, f32::MAX] {
        let level = FollowerSource::new(rate).process(&signal(2_000));
        assert!(level.is_finite() && (0.0..=1.0).contains(&level), "{rate}");
    }
}

#[test]
fn defaults_and_initial_output() {
    let source = follower();
    assert_eq!(source.attack(), 0.01);
    assert_eq!(source.release(), 0.1);
    assert_eq!(source.gain(), 1.0);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Unipolar);
}

#[test]
fn first_sample_of_a_unit_step_equals_the_attack_coefficient() {
    let mut source = follower();
    let level = source.process(&[1.0]);
    assert_eq!(level, coefficient(0.01, 48_000.0));
    assert_eq!(source.output(), level);

    let mut source = FollowerSource::new(44_100.0);
    source.set_attack(0.25);
    assert_eq!(source.process(&[1.0]), coefficient(0.25, 44_100.0));
}

#[test]
fn unit_step_reaches_one_minus_one_over_e_after_the_attack_time() {
    let target = 1.0 - (-1.0f64).exp();
    let mut source = follower();
    let block = vec![1.0; 480];
    let level = source.process(&block);
    assert!((f64::from(level) - target).abs() < 2e-4, "{level}");

    let mut source = FollowerSource::new(44_100.0);
    source.set_attack(0.5);
    let block = vec![1.0; 22_050];
    let level = source.process(&block);
    assert!((f64::from(level) - target).abs() < 5e-4, "{level}");
}

#[test]
fn step_response_follows_the_closed_form_curve() {
    let mut source = follower();
    for count in 1..=2_000usize {
        let level = source.process(&[1.0]);
        let expected = 1.0 - (-(count as f64) / 480.0).exp();
        assert!(
            (f64::from(level) - expected).abs() < 2e-4,
            "{count}: {level}"
        );
    }
}

#[test]
fn release_decays_to_one_over_e_after_the_release_time() {
    let mut source = follower();
    source.set_attack(0.0);
    assert_eq!(source.process(&[1.0]), 1.0);
    let level = source.process(&vec![0.0; 4_800]);
    assert!((f64::from(level) - (-1.0f64).exp()).abs() < 2e-4, "{level}");
}

#[test]
fn first_release_sample_equals_one_minus_the_release_coefficient() {
    let mut source = follower();
    source.set_attack(0.0);
    source.process(&[1.0]);
    assert_eq!(source.process(&[0.0]), 1.0 - coefficient(0.1, 48_000.0));
}

#[test]
fn attack_and_release_are_independent() {
    let mut fast_attack = follower();
    fast_attack.set_attack(0.001);
    fast_attack.set_release(0.5);
    let risen = fast_attack.process(&vec![1.0; 240]);
    assert!(risen > 0.99, "{risen}");
    let held = fast_attack.process(&vec![0.0; 240]);
    assert!(held > 0.975 && held < risen, "{held}");

    let mut slow_attack = follower();
    slow_attack.set_attack(0.5);
    slow_attack.set_release(0.001);
    let risen = slow_attack.process(&vec![1.0; 240]);
    assert!(risen < 0.01, "{risen}");
    slow_attack.set_attack(0.0);
    slow_attack.process(&[1.0]);
    let fallen = slow_attack.process(&vec![0.0; 240]);
    assert!(fallen < 0.01, "{fallen}");
}

#[test]
fn zero_times_follow_instantly() {
    let mut source = instant();
    assert_eq!(source.process(&[0.75]), 0.75);
    assert_eq!(source.process(&[0.25]), 0.25);
    assert_eq!(source.process(&[0.0]), 0.0);
    assert_eq!(source.process(&[-0.5, 0.125, -0.0625]), 0.0625);

    let mut source = follower();
    source.set_attack(0.0);
    assert_eq!(source.process(&[0.5]), 0.5);
    assert_eq!(
        source.process(&[0.0]),
        0.5 - coefficient(0.1, 48_000.0) * 0.5
    );

    let mut source = follower();
    source.set_release(0.0);
    assert_eq!(source.process(&[1.0]), coefficient(0.01, 48_000.0));
    source.process(&vec![1.0; 4_800]);
    assert_eq!(source.process(&[0.0]), 0.0);
}

#[test]
fn negative_zero_time_counts_as_zero() {
    let mut source = follower();
    source.set_attack(-0.0);
    assert_eq!(source.process(&[0.5]), 0.5);
}

#[test]
fn the_envelope_tracks_the_absolute_value() {
    let mut source = instant();
    assert_eq!(source.process(&[-0.5]), 0.5);
    assert_eq!(source.process(&[0.5, -0.25]), 0.25);
}

#[test]
fn gain_scales_the_input_before_rectification() {
    let mut source = instant();
    source.set_gain(4.0);
    assert_eq!(source.process(&[0.125]), 0.5);
    assert_eq!(source.process(&[-0.0625]), 0.25);
    source.set_gain(0.5);
    assert_eq!(source.process(&[0.5]), 0.25);
    source.set_gain(0.0);
    assert_eq!(source.process(&[1.0]), 0.0);
}

#[test]
fn output_clamps_at_one_while_the_internal_envelope_continues() {
    let mut source = instant();
    source.set_gain(4.0);
    assert_eq!(source.process(&[1.0]), 1.0);
    assert_eq!(source.output(), 1.0);

    source.set_release(0.1);
    let release = coefficient(0.1, 48_000.0);
    let count = (4.0f64.ln() / -(1.0 - f64::from(release)).ln()) as usize;
    let level = source.process(&vec![0.0; count - 100]);
    assert_eq!(level, 1.0);
    let level = source.process(&vec![0.0; 300]);
    assert!(level < 1.0 && level > 0.9, "{level}");
}

#[test]
fn a_hot_signal_never_leaves_the_unit_range() {
    let mut source = instant();
    source.set_gain(16.0);
    for sample in [1.0, 1.0e6, f32::MAX, -f32::MAX, 3.0e37] {
        let level = source.process(&[sample]);
        assert!((0.0..=1.0).contains(&level), "{sample}: {level}");
        assert_eq!(source.output(), level);
    }
}

#[test]
fn non_finite_samples_count_as_silence() {
    let mut source = instant();
    source.process(&[0.5]);
    assert_eq!(source.process(&[f32::NAN]), 0.0);
    source.process(&[0.5]);
    assert_eq!(source.process(&[f32::INFINITY]), 0.0);
    source.process(&[0.5]);
    assert_eq!(source.process(&[f32::NEG_INFINITY]), 0.0);
    assert_eq!(source.process(&[0.5, f32::NAN, 0.25]), 0.25);

    let mut source = follower();
    source.set_attack(0.0);
    source.process(&[1.0]);
    assert_eq!(
        source.process(&[f32::NAN]),
        1.0 - coefficient(0.1, 48_000.0)
    );
}

#[test]
fn a_large_product_is_not_lost_to_overflow_while_non_finite_samples_count_as_silence() {
    let mut source = instant();
    source.set_gain(16.0);
    source.process(&[0.03125]);
    assert_eq!(source.process(&[f32::MAX]), 1.0);
    assert_eq!(source.process(&[-f32::MAX]), 1.0);

    let mut source = instant();
    source.set_gain(0.0);
    assert_eq!(source.process(&[f32::INFINITY]), 0.0);
    assert_eq!(source.process(&[f32::NAN]), 0.0);
}

#[test]
fn a_decaying_envelope_is_flushed_to_exact_zero() {
    let mut source = follower();
    source.set_attack(0.0);
    source.set_release(0.001);
    source.process(&[1.0]);
    let before = source.process(&vec![0.0; 1_300]);
    assert!(before > 1e-12 && before < 1e-11, "{before}");
    let after = source.process(&[0.0; 50]);
    assert_eq!(after, 0.0);
    assert_eq!(source.process(&[0.0; 10]), 0.0);
}

#[test]
fn tiny_levels_are_flushed_to_zero() {
    let mut source = instant();
    assert_eq!(source.process(&[1.0e-13]), 0.0);
    assert_eq!(source.process(&[9.0e-13]), 0.0);
    assert_eq!(source.process(&[f32::MIN_POSITIVE]), 0.0);
    assert_eq!(source.process(&[1.0e-40]), 0.0);
    assert_eq!(source.process(&[2.0e-12]), 2.0e-12);
}

#[test]
fn an_empty_block_changes_nothing() {
    let mut source = follower();
    assert_eq!(source.process(&[]), 0.0);
    source.process(&[1.0, 0.5, 0.25]);
    let before = source;
    assert_eq!(source.process(&[]), before.output());
    assert_eq!(source, before);
}

#[test]
fn process_returns_the_output() {
    let mut source = follower();
    for block in signal(4_096).chunks(37) {
        let level = source.process(block);
        assert_eq!(level.to_bits(), source.output().to_bits());
    }
}

#[test]
fn setters_clamp_and_ignore_nan() {
    let mut source = follower();
    source.set_attack(-1.0);
    assert_eq!(source.attack(), 0.0);
    source.set_attack(100.0);
    assert_eq!(source.attack(), 10.0);
    source.set_attack(f32::NEG_INFINITY);
    assert_eq!(source.attack(), 0.0);
    source.set_attack(f32::INFINITY);
    assert_eq!(source.attack(), 10.0);
    source.set_attack(0.3);
    source.set_attack(f32::NAN);
    assert_eq!(source.attack(), 0.3);

    source.set_release(-1.0);
    assert_eq!(source.release(), 0.0);
    source.set_release(100.0);
    assert_eq!(source.release(), 10.0);
    source.set_release(f32::NEG_INFINITY);
    assert_eq!(source.release(), 0.0);
    source.set_release(f32::INFINITY);
    assert_eq!(source.release(), 10.0);
    source.set_release(0.7);
    source.set_release(f32::NAN);
    assert_eq!(source.release(), 0.7);

    source.set_gain(-1.0);
    assert_eq!(source.gain(), 0.0);
    source.set_gain(100.0);
    assert_eq!(source.gain(), 16.0);
    source.set_gain(f32::NEG_INFINITY);
    assert_eq!(source.gain(), 0.0);
    source.set_gain(f32::INFINITY);
    assert_eq!(source.gain(), 16.0);
    source.set_gain(2.5);
    source.set_gain(f32::NAN);
    assert_eq!(source.gain(), 2.5);
}

#[test]
fn a_nan_setter_leaves_the_whole_state_untouched() {
    let mut source = follower();
    source.process(&[1.0, 0.5]);
    let before = source;
    source.set_attack(f32::NAN);
    source.set_release(f32::NAN);
    source.set_gain(f32::NAN);
    assert_eq!(source, before);
}

#[test]
fn attack_and_release_setters_change_the_response() {
    let mut source = follower();
    source.set_attack(0.02);
    assert_eq!(source.process(&[1.0]), coefficient(0.02, 48_000.0));

    let mut source = follower();
    source.set_attack(0.0);
    source.set_release(0.25);
    source.process(&[1.0]);
    assert_eq!(source.process(&[0.0]), 1.0 - coefficient(0.25, 48_000.0));

    let mut source = follower();
    source.set_attack(10.0);
    assert_eq!(source.process(&[1.0]), coefficient(10.0, 48_000.0));
}

#[test]
fn the_longest_time_on_the_highest_rate_is_still_a_valid_coefficient() {
    let mut source = FollowerSource::new(f32::MAX);
    source.set_attack(10.0);
    let level = source.process(&[1.0]);
    assert!((0.0..=1.0).contains(&level));

    let mut source = FollowerSource::new(f32::MIN_POSITIVE);
    source.set_attack(1.0e-30);
    assert_eq!(
        source.process(&[1.0]),
        coefficient(1.0e-30, f32::MIN_POSITIVE)
    );
}

#[test]
fn reset_zeroes_the_envelope_and_keeps_every_setting() {
    let mut source = follower();
    source.set_attack(0.02);
    source.set_release(0.3);
    source.set_gain(3.0);
    source.process(&signal(2_000));
    assert!(source.output() > 0.0);

    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.attack(), 0.02);
    assert_eq!(source.release(), 0.3);
    assert_eq!(source.gain(), 3.0);

    let mut fresh = follower();
    fresh.set_attack(0.02);
    fresh.set_release(0.3);
    fresh.set_gain(3.0);
    assert_eq!(source, fresh);
    assert_eq!(source.process(&[0.5]), coefficient(0.02, 48_000.0) * 1.5);
}

#[test]
fn matches_the_sample_by_sample_specification() {
    let input = signal(30_000);
    for (attack, release, gain) in [
        (0.01, 0.1, 1.0),
        (0.0, 0.0, 1.0),
        (0.002, 0.25, 7.5),
        (0.5, 0.001, 16.0),
        (0.0, 0.05, 0.3),
    ] {
        let mut source = follower();
        source.set_attack(attack);
        source.set_release(release);
        source.set_gain(gain);
        let expected = reference(&input, attack, release, gain);
        for (index, &sample) in input.iter().enumerate() {
            let level = source.process(&[sample]);
            assert_eq!(
                level.to_bits(),
                expected[index].to_bits(),
                "{attack} {release} {gain} at {index}"
            );
        }
    }
}

#[test]
fn results_are_bit_identical_for_every_block_partition() {
    let input = signal(50_000);
    let mut whole = follower();
    whole.set_gain(2.0);
    let expected = whole.process(&input);
    assert!(expected > 0.0);

    for size in [1usize, 2, 3, 7, 32, 64, 100, 333, 1_024, 4_096, 49_999] {
        let mut source = follower();
        source.set_gain(2.0);
        let mut last = 0.0;
        for block in input.chunks(size) {
            last = source.process(block);
        }
        assert_eq!(last.to_bits(), expected.to_bits(), "{size}");
        assert_eq!(source, whole, "{size}");
    }

    let mut source = follower();
    source.set_gain(2.0);
    let mut rest = &input[..];
    let mut width = 1;
    while !rest.is_empty() {
        let take = width.min(rest.len());
        source.process(&rest[..take]);
        source.process(&[]);
        rest = &rest[take..];
        width = width * 3 % 211 + 1;
    }
    assert_eq!(source, whole);
}

#[test]
fn identical_runs_are_deterministic() {
    let input = signal(20_000);
    let run = || {
        let mut source = follower();
        source.set_attack(0.003);
        source.set_release(0.07);
        input
            .chunks(256)
            .map(|block| source.process(block).to_bits())
            .collect::<Vec<_>>()
    };
    assert_eq!(run(), run());
}

#[test]
fn output_stays_in_range_for_every_sample_of_a_hostile_signal() {
    let mut source = follower();
    source.set_gain(16.0);
    let hostile = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        -f32::MAX,
        f32::MIN_POSITIVE,
        1.0e-40,
        1.0e30,
    ];
    for round in 0..64 {
        for &sample in &hostile {
            let level = source.process(&[sample]);
            assert!(
                level.is_finite() && (0.0..=1.0).contains(&level),
                "{round} {sample}"
            );
        }
    }
}

#[test]
fn a_ten_million_sample_block_finishes() {
    let block = vec![0.5f32; 10_000_000];
    let mut source = follower();
    let level = source.process(&block);
    assert!((level - 0.5).abs() < 1e-4, "{level}");

    let silence = vec![0.0f32; 10_000_000];
    assert_eq!(source.process(&silence), 0.0);
}

#[test]
fn processing_and_setters_never_touch_the_heap() {
    let input = signal(10_000_000);
    let mut source = follower();
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for round in 0..2_000u32 {
            source.set_attack(round as f32 * 0.001);
            source.set_release(f32::NAN);
            source.set_release(round as f32 * 0.002);
            source.set_gain(f32::INFINITY);
            source.set_gain(round as f32 * 0.01);
            sum += source.process(&input[..(round as usize % 97)]);
        }
        sum += source.process(&input);
        source.reset();
        sum += source.output();
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}

#[test]
fn slow_time_constants_follow_the_closed_form_for_minutes() {
    for attack in [10.0f32, 1.0, 0.1] {
        let mut source = follower();
        source.set_attack(attack);
        let block = [1.0; 48_000];
        let mut level = 0.0;
        for _ in 0..120 {
            level = source.process(&block);
        }
        let expected = 1.0 - (-120.0 / f64::from(attack)).exp();
        assert!(
            (f64::from(level) - expected).abs() < 1e-6,
            "attack {attack}: {level}"
        );
    }
    let mut source = follower();
    source.set_attack(0.0);
    source.set_release(10.0);
    source.process(&[1.0; 10]);
    let block = [0.5; 48_000];
    let mut level = 1.0;
    for _ in 0..120 {
        level = source.process(&block);
    }
    let expected = 0.5 + 0.5 * (-12.0f64).exp();
    assert!(
        (f64::from(level) - expected).abs() < 1e-6,
        "release toward 0.5: {level}"
    );
}
