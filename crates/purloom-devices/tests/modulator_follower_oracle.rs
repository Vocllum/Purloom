mod common;

use purloom_devices::modulator::{FollowerSource, Polarity};

const SR: f32 = 48_000.0;

fn follower(sample_rate: f32) -> FollowerSource {
    FollowerSource::new(sample_rate)
}

fn run(source: &mut FollowerSource, value: f32, count: usize) -> f32 {
    let block = vec![value; count];
    source.process(&block)
}

fn instant(sample_rate: f32) -> FollowerSource {
    let mut source = follower(sample_rate);
    source.set_attack(0.0);
    source.set_release(0.0);
    source
}

fn model_coefficient(seconds: f32, sample_rate: f32) -> f64 {
    if seconds == 0.0 {
        return 1.0;
    }
    let tau = f64::from(seconds) * f64::from(sample_rate);
    1.0 - (-1.0 / tau).exp()
}

#[derive(Clone, Copy)]
struct Model {
    sample_rate: f32,
    attack: f32,
    release: f32,
    gain: f32,
    envelope: f64,
}

impl Model {
    fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            attack: 0.01,
            release: 0.1,
            gain: 1.0,
            envelope: 0.0,
        }
    }

    fn step(&mut self, x: f32) {
        let product = f64::from(x) * f64::from(self.gain);
        let level = if product.is_finite() {
            product.abs()
        } else {
            0.0
        };
        let seconds = if level > self.envelope {
            self.attack
        } else {
            self.release
        };
        let coefficient = model_coefficient(seconds, self.sample_rate);
        self.envelope += coefficient * (level - self.envelope);
        if self.envelope < 1.0e-12 {
            self.envelope = 0.0;
        }
    }

    fn output(&self) -> f32 {
        (self.envelope as f32).clamp(0.0, 1.0)
    }
}

fn generated_signal(len: usize, seed: u32) -> Vec<f32> {
    let mut state = seed;
    (0..len)
        .map(|index| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let unit = (state >> 8) as f32 / 8_388_608.0 - 1.0;
            let amplitude = ((index / 3000) % 4) as f32 * 0.3;
            match index % 997 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => f32::NEG_INFINITY,
                3 => 1.0e-30,
                _ => unit * amplitude,
            }
        })
        .collect()
}

fn assert_close(actual: f32, expected: f64, tolerance: f64, label: &str) {
    let error = (f64::from(actual) - expected).abs();
    assert!(
        error <= tolerance,
        "{label}: got {actual}, expected {expected}, error {error}"
    );
}

#[test]
fn a_new_follower_is_silent_unipolar_and_copyable() {
    fn traits<T: Clone + Copy + std::fmt::Debug + PartialEq>() {}
    traits::<FollowerSource>();
    let source = follower(SR);
    assert_eq!(source.output().to_bits(), 0.0f32.to_bits());
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source, follower(SR));
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    let input = generated_signal(4_000, 5);
    for rate in [
        0.0,
        -0.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MIN,
    ] {
        let mut source = follower(rate);
        let mut model = Model::new(SR);
        assert_eq!(source, follower(SR), "{rate}");
        for block in input.chunks(97) {
            let out = source.process(block);
            for &sample in block {
                model.step(sample);
            }
            assert_eq!(out.to_bits(), model.output().to_bits(), "{rate}");
        }
    }
}

#[test]
fn extreme_usable_sample_rates_are_accepted() {
    for rate in [1.0e-45, f32::MIN_POSITIVE, 1.0, 8_000.0, f32::MAX] {
        let mut source = follower(rate);
        let out = source.process(&generated_signal(2_000, 5));
        assert!(out.is_finite() && (0.0..=1.0).contains(&out), "{rate}");
    }
}

#[test]
fn defaults_are_ten_millisecond_attack_hundred_millisecond_release_and_unity_gain() {
    let mut source = follower(SR);
    assert_close(
        run(&mut source, 1.0, 480),
        1.0 - (-1.0f64).exp(),
        2.0e-4,
        "default attack",
    );
    let mut source = follower(SR);
    source.set_attack(0.0);
    assert_eq!(run(&mut source, 0.375, 1), 0.375);
    assert_close(
        run(&mut source, 0.0, 4_800),
        0.375 * (-1.0f64).exp(),
        2.0e-4,
        "default release",
    );
}

#[test]
fn a_unit_step_reaches_one_minus_inverse_e_after_one_attack_time() {
    for sample_rate in [8_000.0f32, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        for attack in [0.001f32, 0.01, 0.05, 0.25] {
            let tau = f64::from(attack) * f64::from(sample_rate);
            let count = tau.round() as usize;
            let mut source = follower(sample_rate);
            source.set_attack(attack);
            let out = run(&mut source, 1.0, count);
            let label = format!("sr {sample_rate} attack {attack}");
            assert_close(out, 1.0 - (-(count as f64) / tau).exp(), 2.0e-4, &label);
            assert_close(out, 0.632_120_558_8, 1.0e-3, &label);
        }
    }
}

#[test]
fn the_step_response_follows_one_minus_exp_at_several_time_constants() {
    let mut source = follower(SR);
    source.set_attack(0.01);
    let mut done = 0usize;
    for periods in [1usize, 2, 3, 5] {
        let target = periods * 480;
        let out = run(&mut source, 1.0, target - done);
        done = target;
        assert_close(out, 1.0 - (-(periods as f64)).exp(), 2.0e-4, "step");
    }
}

#[test]
fn each_sample_moves_the_envelope_by_the_exponential_coefficient() {
    let mut source = follower(SR);
    source.set_attack(0.01);
    let coefficient = 1.0 - (-1.0f64 / 480.0).exp();
    let mut expected = 0.0f64;
    for _ in 0..50 {
        expected += coefficient * (1.0 - expected);
        let out = source.process(&[1.0]);
        assert_close(out, expected, 1.0e-6, "single sample");
    }
}

#[test]
fn release_decays_by_exp_towards_silence() {
    for release in [0.01f32, 0.1, 1.0] {
        let tau = f64::from(release) * f64::from(SR);
        let mut source = follower(SR);
        source.set_attack(0.0);
        source.set_release(release);
        assert_eq!(run(&mut source, 1.0, 1), 1.0);
        let mut done = 0usize;
        for periods in [1usize, 2, 3] {
            let target = (tau * periods as f64).round() as usize;
            let out = run(&mut source, 0.0, target - done);
            done = target;
            assert_close(out, (-(periods as f64)).exp(), 2.0e-4, "release");
        }
    }
}

#[test]
fn release_converges_to_the_lower_input_level_rather_than_to_zero() {
    let mut source = follower(SR);
    source.set_attack(0.0);
    source.set_release(0.01);
    assert_eq!(run(&mut source, 0.75, 1), 0.75);
    assert_close(
        run(&mut source, 0.25, 480),
        0.25 + 0.5 * (-1.0f64).exp(),
        2.0e-4,
        "release to level",
    );
}

#[test]
fn attack_and_release_use_their_own_time_constants() {
    let mut source = follower(SR);
    source.set_attack(0.001);
    source.set_release(0.1);
    let risen = run(&mut source, 1.0, 48);
    assert_close(risen, 1.0 - (-1.0f64).exp(), 2.0e-4, "fast attack");
    let fallen = run(&mut source, 0.0, 48);
    assert_close(
        fallen,
        f64::from(risen) * (-48.0f64 / 4_800.0).exp(),
        2.0e-4,
        "slow release",
    );

    let mut source = follower(SR);
    source.set_attack(0.1);
    source.set_release(0.001);
    let risen = run(&mut source, 1.0, 48);
    assert_close(
        risen,
        1.0 - (-48.0f64 / 4_800.0).exp(),
        2.0e-4,
        "slow attack",
    );
    let fallen = run(&mut source, 0.0, 48);
    assert_close(
        fallen,
        f64::from(risen) * (-1.0f64).exp(),
        2.0e-4,
        "fast release",
    );
}

#[test]
fn a_rising_level_uses_attack_and_a_falling_level_uses_release_within_one_signal() {
    let mut source = follower(SR);
    source.set_attack(0.0);
    source.set_release(10.0);
    assert_eq!(source.process(&[0.5]), 0.5);
    let release = 1.0 - (-1.0f64 / 480_000.0).exp();
    assert_close(
        source.process(&[0.25]),
        0.5 - release * 0.25,
        1.0e-7,
        "falling",
    );
    assert_eq!(source.process(&[0.75]), 0.75);
}

#[test]
fn zero_times_give_exact_instant_tracking() {
    let mut source = instant(SR);
    for x in [0.5f32, 0.75, 0.25, 0.0, 0.875, -0.5, -0.125, 1.0, 0.0] {
        assert_eq!(source.process(&[x]), x.abs());
    }

    let mut source = instant(SR);
    assert_eq!(source.process(&[0.5, 0.75, 0.25, 0.125]), 0.125);
}

#[test]
fn zero_attack_with_slow_release_and_the_reverse_each_apply_only_to_their_direction() {
    let mut source = follower(SR);
    source.set_attack(0.0);
    source.set_release(1.0);
    assert_eq!(source.process(&[0.5]), 0.5);
    let out = source.process(&[0.0]);
    assert_close(
        out,
        0.5 * (-1.0f64 / 48_000.0).exp(),
        1.0e-7,
        "slow release",
    );
    assert!(out < 0.5);

    let mut source = follower(SR);
    source.set_attack(0.01);
    source.set_release(0.0);
    let out = source.process(&[1.0]);
    assert_close(out, 1.0 - (-1.0f64 / 480.0).exp(), 1.0e-7, "slow attack");
    assert_eq!(source.process(&[0.0]), 0.0);
}

#[test]
fn vanishingly_small_times_behave_as_instant() {
    for time in [1.0e-30f32, 1.0e-45, f32::MIN_POSITIVE] {
        let mut source = follower(SR);
        source.set_attack(time);
        source.set_release(time);
        assert_eq!(source.process(&[0.625]), 0.625, "{time}");
        assert_eq!(source.process(&[0.125]), 0.125, "{time}");
    }
    let mut source = follower(SR);
    source.set_attack(-0.0);
    source.set_release(-0.0);
    assert_eq!(source.process(&[0.625]), 0.625);
    assert_eq!(source.process(&[0.125]), 0.125);
}

#[test]
fn very_short_times_at_high_sample_rates_still_follow_the_exponential() {
    for (sample_rate, time) in [
        (192_000.0f32, 1.0e-6f32),
        (384_000.0, 1.0e-6),
        (1_000_000.0, 5.0e-7),
        (96_000.0, 1.0e-5),
        (48_000.0, 4.0e-5),
    ] {
        let coefficient = 1.0 - (-1.0 / (f64::from(time) * f64::from(sample_rate))).exp();
        let mut source = follower(sample_rate);
        source.set_attack(time);
        assert_close(source.process(&[1.0]), coefficient, 1.0e-6, "attack");

        let mut source = follower(sample_rate);
        source.set_attack(0.0);
        source.set_release(time);
        assert_eq!(source.process(&[1.0]), 1.0);
        assert_close(source.process(&[0.0]), 1.0 - coefficient, 1.0e-6, "release");
    }
}

#[test]
fn gain_scales_the_rectified_input() {
    let mut source = instant(SR);
    assert_eq!(source.process(&[0.375]), 0.375);
    source.set_gain(2.0);
    assert_eq!(source.process(&[0.125]), 0.25);
    assert_eq!(source.process(&[-0.125]), 0.25);
    source.set_gain(0.5);
    assert_eq!(source.process(&[0.5]), 0.25);
    source.set_gain(0.0);
    assert_eq!(source.process(&[1.0]), 0.0);
    source.set_gain(16.0);
    assert_eq!(source.process(&[0.03125]), 0.5);
}

#[test]
fn gain_is_applied_per_sample_at_process_time() {
    let mut source = instant(SR);
    source.set_gain(0.5);
    assert_eq!(source.process(&[0.5]), 0.25);
    source.set_gain(1.0);
    assert_eq!(source.process(&[0.5]), 0.5);
    assert_eq!(source.process(&[0.5, 0.25]), 0.25);
}

#[test]
fn gain_clamps_to_zero_through_sixteen_and_ignores_nan() {
    let mut source = instant(SR);
    for gain in [100.0f32, f32::INFINITY, f32::MAX, 16.0] {
        source.set_gain(gain);
        assert_eq!(source.process(&[0.03125]), 0.5, "{gain}");
    }
    for gain in [-1.0f32, -5.0, f32::NEG_INFINITY, f32::MIN, 0.0, -0.0] {
        source.set_gain(gain);
        assert_eq!(source.process(&[0.75]), 0.0, "{gain}");
    }
    source.set_gain(0.5);
    source.set_gain(f32::NAN);
    assert_eq!(source.process(&[0.5]), 0.25);
    source.set_gain(15.0);
    assert_eq!(source.process(&[0.0625]), 0.9375);
}

#[test]
fn output_clamps_above_one_while_the_internal_envelope_keeps_decaying_from_its_true_value() {
    let mut source = follower(SR);
    source.set_attack(0.0);
    source.set_gain(4.0);
    assert_eq!(source.process(&[0.5]), 1.0);
    assert_eq!(run(&mut source, 0.0, 1_000), 1.0);
    assert_eq!(run(&mut source, 0.0, 2_000), 1.0);
    let out = run(&mut source, 0.0, 400);
    assert_close(
        out,
        2.0 * (-3_400.0f64 / 4_800.0).exp(),
        2.0e-4,
        "true decay",
    );
    assert!(out < 1.0);
}

#[test]
fn output_never_leaves_zero_to_one_even_for_huge_levels() {
    let mut source = instant(SR);
    source.set_gain(16.0);
    for x in [1.0e30f32, 2.0e37, f32::MAX / 16.0, 0.5, 1.0e-3] {
        let out = source.process(&[x]);
        assert!((0.0..=1.0).contains(&out), "{x}");
    }

    let mut source = instant(SR);
    assert_eq!(source.process(&[f32::MAX]), 1.0);
    assert_eq!(source.process(&[-f32::MAX]), 1.0);
    assert_eq!(source.process(&[0.0]), 0.0);
    assert_eq!(source.process(&[f32::MAX]), 1.0);
    assert_eq!(source.process(&[f32::MAX]), 1.0);
}

#[test]
fn non_finite_samples_count_as_silence() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -f32::NAN] {
        let mut source = follower(1_000.0);
        source.set_attack(0.0);
        source.set_release(1.0);
        assert_eq!(source.process(&[0.5]), 0.5);
        let out = source.process(&[bad]);
        assert_close(out, 0.5 * (-0.001f64).exp(), 1.0e-6, "bad sample");
        let out = source.process(&[bad, bad, bad]);
        assert_close(out, 0.5 * (-0.004f64).exp(), 1.0e-6, "bad run");
    }

    let mut source = instant(SR);
    assert_eq!(source.process(&[0.5, f32::NAN]), 0.0);
    assert_eq!(source.process(&[0.5, f32::INFINITY]), 0.0);
    assert_eq!(source.process(&[0.5, f32::NEG_INFINITY]), 0.0);
}

#[test]
fn large_finite_products_are_never_lost_to_overflow() {
    let mut source = instant(SR);
    source.set_gain(2.0);
    assert_eq!(source.process(&[0.25]), 0.5);
    assert_eq!(source.process(&[f32::MAX]), 1.0);
    assert_eq!(source.process(&[0.25, -f32::MAX]), 1.0);
    source.set_gain(0.0);
    assert_eq!(source.process(&[0.25, f32::INFINITY]), 0.0);
    source.set_gain(1.0);
    assert_eq!(source.process(&[f32::MAX]), 1.0);
}

#[test]
fn levels_below_the_flush_threshold_never_register() {
    let mut source = instant(SR);
    assert_eq!(source.process(&[5.0e-13]), 0.0);
    assert_eq!(source.process(&[1.0e-40]), 0.0);

    let mut source = follower(SR);
    assert_eq!(run(&mut source, 1.0e-13, 5_000), 0.0);

    let mut source = instant(SR);
    let out = source.process(&[2.0e-12]);
    assert_close(out, 2.0e-12, 1.0e-15, "just above the threshold");
    let out = source.process(&[1.0e-9]);
    assert_close(out, 1.0e-9, 1.0e-12, "well above the threshold");
    let out = source.process(&[1.0e-6]);
    assert_close(out, 1.0e-6, 1.0e-9, "audible");
}

#[test]
fn the_flush_threshold_sits_within_one_ulp_of_one_picounit() {
    let threshold = 1.0e-12f32;
    let below = f32::from_bits(threshold.to_bits() - 1);
    let above = f32::from_bits(threshold.to_bits() + 1);
    let mut source = instant(SR);
    assert_eq!(source.process(&[below]), 0.0);
    assert_eq!(source.process(&[above]), above);
    assert_eq!(source.process(&[above, below]), 0.0);
    assert_eq!(source.process(&[1.0e-11]), 1.0e-11);
    assert_eq!(source.process(&[1.0e-13]), 0.0);
}

#[test]
fn a_decaying_envelope_jumps_to_exact_zero_at_the_flush_threshold() {
    let mut source = follower(SR);
    source.set_attack(0.0);
    source.set_release(0.001);
    assert_eq!(source.process(&[1.0]), 1.0);
    let mut first_zero = None;
    let mut previous = 1.0f32;
    for index in 0..5_000usize {
        let out = source.process(&[0.0]);
        assert!(out == 0.0 || out >= 1.0e-12, "{index}: {out}");
        assert!(out <= previous);
        if out == 0.0 && first_zero.is_none() {
            first_zero = Some(index + 1);
        }
        if first_zero.is_some() {
            assert_eq!(out.to_bits(), 0.0f32.to_bits());
        }
        previous = out;
    }
    let first_zero = first_zero.expect("the envelope should reach zero") as f64;
    let expected = 48.0 * 1.0e12f64.ln();
    assert!(
        (first_zero - expected).abs() <= 3.0,
        "{first_zero} {expected}"
    );
}

#[test]
fn a_long_release_ends_at_exact_zero_instead_of_a_denormal_tail() {
    let mut source = follower(SR);
    source.set_attack(0.0);
    assert_eq!(source.process(&[1.0]), 1.0);
    let out = run(&mut source, 0.0, 300_000);
    assert_eq!(out.to_bits(), 0.0f32.to_bits());
    assert_eq!(run(&mut source, 0.0, 10).to_bits(), 0.0f32.to_bits());
}

#[test]
fn an_empty_block_changes_nothing() {
    let mut source = follower(SR);
    assert_eq!(source.process(&[]), 0.0);
    assert_eq!(source, follower(SR));

    source.set_attack(0.0);
    source.set_gain(4.0);
    assert_eq!(source.process(&[0.5]), 1.0);
    let before = source;
    assert_eq!(source.process(&[]), 1.0);
    assert_eq!(source, before);
    assert_close(
        run(&mut source, 0.0, 3_400),
        2.0 * (-3_400.0f64 / 4_800.0).exp(),
        2.0e-4,
        "empty block leaves true envelope",
    );
}

#[test]
fn reset_zeroes_the_true_envelope_and_keeps_every_setting() {
    let mut source = follower(SR);
    source.set_attack(0.001);
    source.set_release(0.5);
    source.set_gain(4.0);
    run(&mut source, 0.5, 5_000);
    assert_eq!(source.output(), 1.0);
    source.reset();
    assert_eq!(source.output().to_bits(), 0.0f32.to_bits());
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(run(&mut source, 0.0, 100), 0.0);

    source.reset();
    let out = run(&mut source, 0.125, 48);
    assert_close(out, 0.5 * (1.0 - (-1.0f64).exp()), 2.0e-4, "settings kept");
    source.reset();
    assert_eq!(source.process(&[0.0]), 0.0);
}

#[test]
fn reset_on_a_fresh_follower_is_a_no_op() {
    let mut source = follower(SR);
    source.reset();
    assert_eq!(source, follower(SR));
}

#[test]
fn time_setters_clamp_to_zero_through_ten_seconds_and_ignore_nan() {
    let ten = 1.0 - (-1.0f64 / 480_000.0).exp();
    for time in [10.0f32, 11.0, 100.0, 1.0e9, f32::MAX, f32::INFINITY] {
        let mut source = follower(SR);
        source.set_attack(time);
        assert_close(
            source.process(&[1.0]),
            ten,
            ten * 1.0e-3,
            &format!("{time}"),
        );

        let mut source = follower(SR);
        source.set_attack(0.0);
        source.set_release(time);
        source.process(&[1.0]);
        let out = source.process(&[0.0]);
        assert_close(out, 1.0 - ten, 1.0e-7, &format!("release {time}"));
    }
    for time in [0.0f32, -1.0, -100.0, f32::MIN, f32::NEG_INFINITY, -0.0] {
        let mut source = follower(SR);
        source.set_attack(time);
        source.set_release(time);
        assert_eq!(source.process(&[0.75]), 0.75, "{time}");
        assert_eq!(source.process(&[0.25]), 0.25, "{time}");
    }
    let mut source = follower(SR);
    source.set_attack(0.5);
    source.set_attack(f32::NAN);
    assert_close(
        source.process(&[1.0]),
        1.0 - (-1.0f64 / 24_000.0).exp(),
        1.0e-7,
        "NaN attack ignored",
    );
    let mut source = follower(SR);
    source.set_attack(0.0);
    source.set_release(0.5);
    source.set_release(f32::NAN);
    source.process(&[1.0]);
    assert_close(
        source.process(&[0.0]),
        (-1.0f64 / 24_000.0).exp(),
        1.0e-7,
        "NaN release ignored",
    );
    let mut source = instant(SR);
    source.set_attack(f32::NAN);
    source.set_release(f32::NAN);
    assert_eq!(source.process(&[0.75]), 0.75);
    assert_eq!(source.process(&[0.25]), 0.25);
}

#[test]
fn a_time_just_inside_the_limit_differs_from_the_limit_itself() {
    let mut inside = follower(SR);
    inside.set_attack(9.0);
    let mut limit = follower(SR);
    limit.set_attack(10.0);
    let a = inside.process(&[1.0]);
    let b = limit.process(&[1.0]);
    assert_close(a, 1.0 - (-1.0f64 / 432_000.0).exp(), 1.0e-9, "9 s");
    assert!(a > b * 1.05);
}

#[test]
fn changing_times_and_gain_between_blocks_follows_the_spec_recursion() {
    let signal = generated_signal(12_000, 99);
    let mut source = follower(SR);
    let mut model = Model::new(SR);
    source.set_gain(0.8);
    model.gain = 0.8;
    for (index, chunk) in signal.chunks(1_500).enumerate() {
        match index % 4 {
            0 => {
                source.set_attack(0.002);
                model.attack = 0.002;
            }
            1 => {
                source.set_release(0.03);
                model.release = 0.03;
            }
            2 => {
                source.set_attack(0.0);
                model.attack = 0.0;
                source.set_gain(0.5);
                model.gain = 0.5;
            }
            _ => {
                source.set_release(0.0);
                model.release = 0.0;
                source.set_attack(0.05);
                model.attack = 0.05;
                source.set_gain(0.9);
                model.gain = 0.9;
            }
        }
        for &x in chunk {
            model.step(x);
        }
        assert_eq!(
            source.process(chunk).to_bits(),
            model.output().to_bits(),
            "chunk {index}"
        );
    }
}

#[test]
fn per_sample_output_matches_the_reference_recursion_bit_for_bit() {
    let signal = generated_signal(30_000, 12345);
    for (attack, release, gain) in [
        (0.01f32, 0.1f32, 1.0f32),
        (0.0, 0.0, 0.7),
        (0.0, 0.25, 0.9),
        (0.002, 0.0, 0.9),
        (10.0, 10.0, 0.9),
        (0.0003, 0.003, 0.3),
    ] {
        let mut source = follower(SR);
        source.set_attack(attack);
        source.set_release(release);
        source.set_gain(gain);
        let mut model = Model::new(SR);
        model.attack = attack;
        model.release = release;
        model.gain = gain;
        for (index, &x) in signal.iter().enumerate() {
            model.step(x);
            let out = source.process(&[x]);
            assert_eq!(
                out.to_bits(),
                model.output().to_bits(),
                "{attack} {release} {gain} at {index}"
            );
        }
    }
}

#[test]
fn any_partition_of_a_signal_gives_bit_identical_results() {
    let signal = generated_signal(40_000, 777);
    let build = || {
        let mut source = follower(SR);
        source.set_attack(0.003);
        source.set_release(0.02);
        source.set_gain(0.9);
        source
    };
    let mut model = Model::new(SR);
    model.attack = 0.003;
    model.release = 0.02;
    model.gain = 0.9;
    let mut expected = Vec::with_capacity(signal.len() + 1);
    expected.push(model.output());
    for &x in &signal {
        model.step(x);
        expected.push(model.output());
    }

    for size in [1usize, 2, 3, 7, 31, 32, 33, 64, 100, 1_000, 4_096, 40_000] {
        let mut source = build();
        let mut position = 0usize;
        for chunk in signal.chunks(size) {
            position += chunk.len();
            assert_eq!(
                source.process(chunk).to_bits(),
                expected[position].to_bits(),
                "size {size} at {position}"
            );
        }
    }

    let mut source = build();
    let mut state = 2_463_534_242u32;
    let mut position = 0usize;
    while position < signal.len() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let length = ((state >> 8) % 301) as usize;
        let end = (position + length).min(signal.len());
        let out = source.process(&signal[position..end]);
        position = end;
        assert_eq!(out.to_bits(), expected[position].to_bits(), "at {position}");
    }
    assert_eq!(position, signal.len());
}

#[test]
fn identical_inputs_give_identical_state_every_time() {
    let signal = generated_signal(20_000, 31);
    let mut first = follower(SR);
    let mut second = follower(SR);
    for source in [&mut first, &mut second] {
        source.set_attack(0.004);
        source.set_release(0.07);
        source.set_gain(0.6);
        source.process(&signal);
    }
    assert_eq!(first, second);
    assert_eq!(first.output().to_bits(), second.output().to_bits());
    first.reset();
    first.process(&signal);
    assert_eq!(first, second);
}

#[test]
fn copies_are_independent() {
    let mut source = instant(SR);
    source.process(&[0.5]);
    let mut copy = source;
    copy.process(&[0.25]);
    assert_eq!(source.output(), 0.5);
    assert_eq!(copy.output(), 0.25);
    assert_ne!(source, copy);
}

#[test]
fn a_ten_million_sample_block_completes_and_ends_where_the_maths_says() {
    let mut source = follower(SR);
    let block = vec![1.0f32; 10_000_000];
    let out = source.process(&block);
    assert!((0.9999..=1.0).contains(&out), "{out}");

    let silence = vec![0.0f32; 10_000_000];
    let out = source.process(&silence);
    assert_eq!(out.to_bits(), 0.0f32.to_bits());

    let mut source = instant(SR);
    let mut mixed = vec![0.25f32; 10_000_000];
    mixed[9_999_999] = f32::NAN;
    mixed[9_999_998] = 0.5;
    assert_eq!(source.process(&mixed), 0.0);
}

#[test]
fn extreme_settings_and_signals_always_produce_a_finite_output_in_range() {
    let extremes = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        1.0e-45,
        -1.0e-45,
        0.0,
        -0.0,
        1.0,
        -1.0,
    ];
    let signal = generated_signal(3_000, 4);
    for sample_rate in [1.0e-45f32, 1.0, 44_100.0, f32::MAX] {
        let mut source = follower(sample_rate);
        for &setting in &extremes {
            source.set_attack(setting);
            source.set_release(setting);
            source.set_gain(setting);
            for &x in &extremes {
                let out = source.process(&[x]);
                assert!(out.is_finite() && (0.0..=1.0).contains(&out));
                assert_eq!(source.output().to_bits(), out.to_bits());
            }
            let out = source.process(&signal);
            assert!(out.is_finite() && (0.0..=1.0).contains(&out));
            assert_eq!(source.polarity(), Polarity::Unipolar);
        }
        source.reset();
        assert_eq!(source.output().to_bits(), 0.0f32.to_bits());
    }
}

#[test]
fn setters_processing_and_reset_never_touch_the_heap() {
    let signal = generated_signal(200_000, 8);
    let silence = vec![0.0f32; 4_000];
    let mut source = follower(SR);
    let events = common::heap_events(|| {
        for value in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -1.0,
            0.0,
            0.001,
            0.5,
            10.0,
            1.0e9,
        ] {
            source.set_attack(value);
            source.set_release(value);
            source.set_gain(value);
            source.process(&signal[..1_000]);
            assert!(source.output().is_finite());
        }
        source.set_attack(0.01);
        source.set_release(0.1);
        source.set_gain(1.0);
        for _ in 0..5 {
            source.process(&signal);
            source.process(&silence);
            source.process(&[]);
        }
        let out = source.output();
        assert!((0.0..=1.0).contains(&out));
        assert_eq!(source.polarity(), Polarity::Unipolar);
        source.reset();
        let copy = source;
        assert_eq!(copy, source);
    });
    assert_eq!(events, 0);
}
