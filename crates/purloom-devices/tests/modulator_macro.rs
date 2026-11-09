mod common;

use purloom_devices::modulator::{MacroSource, Polarity};

#[test]
fn initial_output_is_the_clamped_construction_value() {
    for (polarity, value, expected) in [
        (Polarity::Unipolar, 0.25, 0.25),
        (Polarity::Unipolar, 0.0, 0.0),
        (Polarity::Unipolar, 1.0, 1.0),
        (Polarity::Unipolar, -0.5, 0.0),
        (Polarity::Unipolar, 3.0, 1.0),
        (Polarity::Bipolar, -0.5, -0.5),
        (Polarity::Bipolar, -1.0, -1.0),
        (Polarity::Bipolar, 0.75, 0.75),
        (Polarity::Bipolar, -3.0, -1.0),
        (Polarity::Bipolar, 3.0, 1.0),
        (Polarity::Unipolar, f32::NAN, 0.0),
        (Polarity::Bipolar, f32::NAN, 0.0),
        (Polarity::Unipolar, f32::INFINITY, 1.0),
        (Polarity::Unipolar, f32::NEG_INFINITY, 0.0),
        (Polarity::Bipolar, f32::INFINITY, 1.0),
        (Polarity::Bipolar, f32::NEG_INFINITY, -1.0),
    ] {
        let source = MacroSource::new(polarity, value);
        assert_eq!(source.output(), expected, "{polarity:?} {value}");
        assert_eq!(source.polarity(), polarity);
    }
}

#[test]
fn set_value_stores_values_inside_the_polarity_range() {
    for (polarity, value, expected) in [
        (Polarity::Unipolar, 0.5, 0.5),
        (Polarity::Unipolar, 1.0, 1.0),
        (Polarity::Unipolar, -0.001, 0.0),
        (Polarity::Unipolar, 1.001, 1.0),
        (Polarity::Unipolar, f32::MAX, 1.0),
        (Polarity::Unipolar, f32::MIN, 0.0),
        (Polarity::Unipolar, f32::INFINITY, 1.0),
        (Polarity::Unipolar, f32::NEG_INFINITY, 0.0),
        (Polarity::Bipolar, -0.5, -0.5),
        (Polarity::Bipolar, -1.001, -1.0),
        (Polarity::Bipolar, 1.001, 1.0),
        (Polarity::Bipolar, f32::MAX, 1.0),
        (Polarity::Bipolar, f32::MIN, -1.0),
        (Polarity::Bipolar, f32::INFINITY, 1.0),
        (Polarity::Bipolar, f32::NEG_INFINITY, -1.0),
        (Polarity::Bipolar, f32::MIN_POSITIVE, f32::MIN_POSITIVE),
    ] {
        let mut source = MacroSource::new(polarity, 0.5);
        source.set_value(value);
        assert_eq!(source.output(), expected, "{polarity:?} {value}");
    }
}

#[test]
fn nan_values_are_ignored_by_the_setter() {
    for polarity in [Polarity::Unipolar, Polarity::Bipolar] {
        let mut source = MacroSource::new(polarity, 0.375);
        source.set_value(f32::NAN);
        assert_eq!(source.output(), 0.375);
        source.set_value(-f32::NAN);
        assert_eq!(source.output(), 0.375);
    }
}

#[test]
fn changing_polarity_reclamps_the_stored_value() {
    let mut source = MacroSource::new(Polarity::Bipolar, -0.5);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.output(), 0.0);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.output(), 0.0);

    let mut source = MacroSource::new(Polarity::Unipolar, 0.75);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), 0.75);
    source.set_value(-0.25);
    assert_eq!(source.output(), -0.25);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), -0.25);
}

#[test]
fn new_values_are_clamped_with_the_current_polarity() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.0);
    source.set_polarity(Polarity::Unipolar);
    source.set_value(-0.5);
    assert_eq!(source.output(), 0.0);
    source.set_polarity(Polarity::Bipolar);
    source.set_value(-0.5);
    assert_eq!(source.output(), -0.5);
}

#[test]
fn reset_keeps_the_value_and_polarity_settings() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.5);
    source.set_value(-0.25);
    source.reset();
    assert_eq!(source.output(), -0.25);
    assert_eq!(source.polarity(), Polarity::Bipolar);
}

#[test]
fn output_is_always_finite_and_inside_the_polarity_range() {
    let values = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        1.0e-45,
        -0.0,
        0.0,
        0.5,
        -0.5,
        1.0,
        -1.0,
        2.0,
    ];
    for start in [Polarity::Unipolar, Polarity::Bipolar] {
        let mut source = MacroSource::new(start, 0.0);
        for &value in &values {
            for polarity in [Polarity::Unipolar, Polarity::Bipolar] {
                source.set_polarity(polarity);
                source.set_value(value);
                let output = source.output();
                assert!(output.is_finite(), "{value}");
                assert!((polarity.min()..=1.0).contains(&output), "{value}");
            }
        }
    }
}

#[test]
fn identical_calls_give_identical_results() {
    let mut first = MacroSource::new(Polarity::Bipolar, 0.1);
    let mut second = first;
    for value in [0.3, -0.7, 2.0, f32::NAN, -9.0] {
        first.set_value(value);
        second.set_value(value);
        assert_eq!(first, second);
        assert_eq!(first.output().to_bits(), second.output().to_bits());
    }
}

#[test]
fn setters_never_touch_the_heap() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.5);
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for step in 0..100_000u32 {
            let value = step as f32 * 0.0001 - 5.0;
            source.set_value(value);
            if step % 7 == 0 {
                source.set_value(f32::NAN);
            }
            if step % 1_000 == 0 {
                source.set_polarity(if step % 2_000 == 0 {
                    Polarity::Unipolar
                } else {
                    Polarity::Bipolar
                });
                source.reset();
            }
            sum += source.output();
        }
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
