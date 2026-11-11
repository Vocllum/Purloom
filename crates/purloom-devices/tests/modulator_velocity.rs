mod common;

use purloom_devices::modulator::{Polarity, VelocitySource};

#[test]
fn initial_output_is_zero_and_unipolar() {
    let source = VelocitySource::new();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(VelocitySource::default(), source);
}

#[test]
fn set_velocity_clamps_to_the_unit_range() {
    for (velocity, expected) in [
        (0.0, 0.0),
        (0.25, 0.25),
        (0.5, 0.5),
        (1.0, 1.0),
        (-0.001, 0.0),
        (-5.0, 0.0),
        (1.001, 1.0),
        (7.0, 1.0),
        (f32::MAX, 1.0),
        (f32::MIN, 0.0),
        (f32::MIN_POSITIVE, f32::MIN_POSITIVE),
        (f32::INFINITY, 1.0),
        (f32::NEG_INFINITY, 0.0),
    ] {
        let mut source = VelocitySource::new();
        source.set_velocity(velocity);
        assert_eq!(source.output(), expected, "{velocity}");
    }
}

#[test]
fn nan_velocity_is_ignored() {
    let mut source = VelocitySource::new();
    source.set_velocity(0.625);
    source.set_velocity(f32::NAN);
    assert_eq!(source.output(), 0.625);
    source.set_velocity(-f32::NAN);
    assert_eq!(source.output(), 0.625);
}

#[test]
fn midi_velocity_is_the_value_over_127() {
    let mut source = VelocitySource::new();
    source.set_midi(0);
    assert_eq!(source.output(), 0.0);
    source.set_midi(127);
    assert_eq!(source.output(), 1.0);
    source.set_midi(1);
    assert_eq!(source.output(), 1.0 / 127.0);
    source.set_midi(64);
    assert_eq!(source.output(), 64.0 / 127.0);

    let mut previous = -1.0f32;
    for value in 0..=127u8 {
        source.set_midi(value);
        let output = source.output();
        assert_eq!(output, f32::from(value) / 127.0, "{value}");
        assert!(output > previous);
        previous = output;
    }
}

#[test]
fn midi_values_above_127_give_full_velocity() {
    let mut source = VelocitySource::new();
    for value in [128u8, 129, 200, 255] {
        source.set_midi(0);
        source.set_midi(value);
        assert_eq!(source.output(), 1.0, "{value}");
    }
}

#[test]
fn reset_returns_the_velocity_to_zero() {
    let mut source = VelocitySource::new();
    source.set_velocity(0.8);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source, VelocitySource::new());
}

#[test]
fn output_is_always_finite_and_unipolar() {
    let mut source = VelocitySource::new();
    for velocity in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
        1.0e-45,
        -0.0,
        0.5,
        2.0,
    ] {
        source.set_velocity(velocity);
        assert!(source.output().is_finite());
        assert!((0.0..=1.0).contains(&source.output()), "{velocity}");
    }
}

#[test]
fn identical_calls_give_identical_results() {
    let mut first = VelocitySource::new();
    let mut second = VelocitySource::new();
    for midi in [0u8, 100, 127, 255, 3] {
        first.set_midi(midi);
        second.set_midi(midi);
        assert_eq!(first, second);
        assert_eq!(first.output().to_bits(), second.output().to_bits());
    }
}

#[test]
fn setters_never_touch_the_heap() {
    let mut source = VelocitySource::new();
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for step in 0..100_000u32 {
            source.set_midi((step % 256) as u8);
            source.set_velocity(step as f32 * 0.0001 - 2.0);
            source.set_velocity(f32::NAN);
            if step % 10_000 == 0 {
                source.reset();
            }
            sum += source.output();
        }
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
