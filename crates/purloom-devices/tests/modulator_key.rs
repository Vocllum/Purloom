mod common;

use purloom_devices::modulator::{KeySource, Polarity};

#[test]
fn initial_output_is_zero_for_every_center() {
    for center in [0u8, 1, 60, 64, 126, 127] {
        for span in [1.0, 12.0, 127.0] {
            let source = KeySource::new(center, span);
            assert_eq!(source.output(), 0.0, "{center} {span}");
            assert_eq!(source.key(), center);
            assert_eq!(source.center(), center);
            assert_eq!(source.span(), span);
            assert_eq!(source.polarity(), Polarity::Bipolar);
        }
    }
}

#[test]
fn output_follows_the_distance_from_the_center_in_spans() {
    let mut source = KeySource::new(60, 12.0);
    for (key, expected) in [
        (60u8, 0.0f32),
        (66, 0.5),
        (72, 1.0),
        (84, 1.0),
        (127, 1.0),
        (63, 0.25),
        (54, -0.5),
        (48, -1.0),
        (36, -1.0),
        (0, -1.0),
        (61, 1.0 / 12.0),
        (59, -1.0 / 12.0),
    ] {
        source.set_key(key);
        assert_eq!(source.output(), expected, "key {key}");
    }

    let mut wide = KeySource::new(0, 127.0);
    wide.set_key(127);
    assert_eq!(wide.output(), 1.0);
    wide.set_key(1);
    assert_eq!(wide.output(), 1.0 / 127.0);
    wide.set_key(0);
    assert_eq!(wide.output(), 0.0);

    let mut narrow = KeySource::new(64, 1.0);
    for (key, expected) in [(64u8, 0.0f32), (65, 1.0), (66, 1.0), (63, -1.0), (62, -1.0)] {
        narrow.set_key(key);
        assert_eq!(narrow.output(), expected, "key {key}");
    }

    let mut octaves = KeySource::new(60, 24.0);
    octaves.set_key(66);
    assert_eq!(octaves.output(), 0.25);
    octaves.set_key(48);
    assert_eq!(octaves.output(), -0.5);
}

#[test]
fn keys_and_centers_above_127_clamp_to_127() {
    let mut source = KeySource::new(200, 12.0);
    assert_eq!(source.center(), 127);
    assert_eq!(source.key(), 127);
    assert_eq!(source.output(), 0.0);
    for value in [128u8, 200, 255] {
        source.set_key(value);
        assert_eq!(source.key(), 127);
        source.set_center(value);
        assert_eq!(source.center(), 127);
        assert_eq!(source.output(), 0.0);
    }
    source.set_center(115);
    assert_eq!(source.output(), 1.0);
    source.set_center(121);
    assert_eq!(source.output(), 0.5);
}

#[test]
fn span_clamps_to_one_through_127_and_ignores_nan() {
    for (span, expected) in [
        (1.0, 1.0),
        (12.0, 12.0),
        (127.0, 127.0),
        (0.5, 1.0),
        (0.0, 1.0),
        (-0.0, 1.0),
        (-5.0, 1.0),
        (127.5, 127.0),
        (1_000.0, 127.0),
        (f32::MAX, 127.0),
        (f32::MIN, 1.0),
        (f32::MIN_POSITIVE, 1.0),
        (f32::INFINITY, 127.0),
        (f32::NEG_INFINITY, 1.0),
    ] {
        let mut source = KeySource::new(60, 24.0);
        source.set_span(span);
        assert_eq!(source.span(), expected, "{span}");
        let mut built = KeySource::new(60, span);
        assert_eq!(built.span(), expected, "{span}");
        built.set_key(66);
        assert_eq!(built.output(), (6.0f32 / expected).clamp(-1.0, 1.0));
    }

    let mut source = KeySource::new(60, 24.0);
    source.set_key(66);
    source.set_span(f32::NAN);
    assert_eq!(source.span(), 24.0);
    assert_eq!(source.output(), 0.25);
    source.set_span(-f32::NAN);
    assert_eq!(source.span(), 24.0);
}

#[test]
fn a_nan_span_at_construction_falls_back_to_one_octave() {
    let source = KeySource::new(60, f32::NAN);
    assert_eq!(source.span(), 12.0);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn changing_span_or_center_recomputes_the_output_for_the_held_key() {
    let mut source = KeySource::new(60, 12.0);
    source.set_key(66);
    assert_eq!(source.output(), 0.5);
    source.set_span(24.0);
    assert_eq!(source.output(), 0.25);
    source.set_center(54);
    assert_eq!(source.output(), 0.5);
    source.set_center(78);
    assert_eq!(source.output(), -0.5);
}

#[test]
fn reset_returns_the_key_to_the_center_and_keeps_the_settings() {
    let mut source = KeySource::new(60, 24.0);
    source.set_center(48);
    source.set_key(100);
    assert_eq!(source.output(), 1.0);
    source.reset();
    assert_eq!(source.key(), 48);
    assert_eq!(source.center(), 48);
    assert_eq!(source.span(), 24.0);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Bipolar);
}

#[test]
fn every_key_center_and_span_combination_matches_the_closed_form() {
    for span in [1.0f32, 2.5, 12.0, 24.0, 100.0, 127.0] {
        for center in 0..=127u8 {
            let mut source = KeySource::new(center, span);
            let mut previous = -1.0f32;
            for key in 0..=127u8 {
                source.set_key(key);
                let expected = ((f32::from(key) - f32::from(center)) / span).clamp(-1.0, 1.0);
                let output = source.output();
                assert_eq!(output, expected, "{center} {key} {span}");
                assert!(output.is_finite() && (-1.0..=1.0).contains(&output));
                assert!(output >= previous);
                previous = output;
            }
        }
    }
}

#[test]
fn identical_calls_give_identical_results() {
    let mut first = KeySource::new(60, 18.0);
    let mut second = first;
    for key in [0u8, 127, 64, 200, 33] {
        first.set_key(key);
        second.set_key(key);
        assert_eq!(first, second);
        assert_eq!(first.output().to_bits(), second.output().to_bits());
    }
}

#[test]
fn setters_never_touch_the_heap() {
    let mut source = KeySource::new(60, 12.0);
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for step in 0..100_000u32 {
            source.set_key((step % 256) as u8);
            if step % 3 == 0 {
                source.set_center((step % 200) as u8);
            }
            if step % 5 == 0 {
                source.set_span(step as f32 * 0.01 - 3.0);
                source.set_span(f32::NAN);
            }
            if step % 10_000 == 0 {
                source.reset();
            }
            sum += source.output();
        }
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
