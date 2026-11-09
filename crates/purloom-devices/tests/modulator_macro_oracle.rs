mod common;

use std::fmt::Debug;
use std::hint::black_box;

use purloom_devices::modulator::{
    KeySource, MacroSource, MathOp, MathSource, Polarity, VelocitySource,
};

const POLARITIES: [Polarity; 2] = [Polarity::Unipolar, Polarity::Bipolar];

const OPS: [MathOp; 5] = [
    MathOp::Add,
    MathOp::Multiply,
    MathOp::Min,
    MathOp::Max,
    MathOp::Crossfade,
];

const EDGE: &[f32] = &[
    f32::NEG_INFINITY,
    f32::MIN,
    -1.0e30,
    -2.0,
    -1.0,
    -0.75,
    -0.5,
    -0.25,
    -f32::MIN_POSITIVE,
    -0.0,
    0.0,
    f32::MIN_POSITIVE,
    0.1,
    0.25,
    0.5,
    0.75,
    1.0,
    1.5,
    3.0e9,
    f32::MAX,
    f32::INFINITY,
    f32::NAN,
];

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 32) as u32
    }
}

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 1.0e-6,
        "{actual} is not near {expected}"
    );
}

fn lowest(polarity: Polarity) -> f32 {
    match polarity {
        Polarity::Unipolar => 0.0,
        Polarity::Bipolar => -1.0,
    }
}

fn bounded(polarity: Polarity, value: f32) -> f32 {
    let low = lowest(polarity);
    if value.is_nan() {
        0.0
    } else if value < low {
        low
    } else if value > 1.0 {
        1.0
    } else {
        value
    }
}

fn assert_plain_value<T: Clone + Copy + Debug + PartialEq>() {}

#[test]
fn every_type_is_a_plain_copyable_value() {
    assert_plain_value::<MacroSource>();
    assert_plain_value::<KeySource>();
    assert_plain_value::<VelocitySource>();
    assert_plain_value::<MathSource>();
    assert_plain_value::<MathOp>();
    assert!(std::mem::size_of::<MacroSource>() <= 16);
    assert!(std::mem::size_of::<KeySource>() <= 16);
    assert!(std::mem::size_of::<VelocitySource>() <= 16);
    assert!(std::mem::size_of::<MathSource>() <= 32);
}

#[test]
fn macro_initial_output_is_the_clamped_value() {
    for polarity in POLARITIES {
        for &value in EDGE {
            let source = MacroSource::new(polarity, value);
            assert_eq!(source.output(), bounded(polarity, value), "{value}");
            assert_eq!(source.polarity(), polarity);
        }
    }
}

#[test]
fn macro_hand_computed_reference_points() {
    assert_eq!(MacroSource::new(Polarity::Bipolar, -0.5).output(), -0.5);
    assert_eq!(MacroSource::new(Polarity::Unipolar, -0.5).output(), 0.0);
    assert_eq!(MacroSource::new(Polarity::Unipolar, 0.75).output(), 0.75);
    assert_eq!(MacroSource::new(Polarity::Bipolar, 3.0).output(), 1.0);
    assert_eq!(MacroSource::new(Polarity::Bipolar, -3.0).output(), -1.0);
    assert_eq!(MacroSource::new(Polarity::Unipolar, f32::NAN).output(), 0.0);
    assert_eq!(MacroSource::new(Polarity::Bipolar, f32::NAN).output(), 0.0);
}

#[test]
fn macro_setter_clamps_and_ignores_nan() {
    for polarity in POLARITIES {
        for &start in EDGE {
            for &next in EDGE {
                let mut source = MacroSource::new(polarity, start);
                let before = source.output();
                source.set_value(next);
                let expected = if next.is_nan() {
                    before
                } else {
                    bounded(polarity, next)
                };
                assert_eq!(source.output(), expected, "{start} -> {next}");
                assert_eq!(source.polarity(), polarity);
            }
        }
    }
}

#[test]
fn macro_nan_after_a_real_value_keeps_that_value() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.0);
    source.set_value(0.3);
    source.set_value(f32::NAN);
    assert_eq!(source.output(), 0.3);
    source.set_value(f32::INFINITY);
    assert_eq!(source.output(), 1.0);
    source.set_value(f32::NEG_INFINITY);
    assert_eq!(source.output(), -1.0);
    source.set_value(f32::NAN);
    assert_eq!(source.output(), -1.0);
}

#[test]
fn macro_in_range_values_are_stored_bit_exactly() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.0);
    for index in -1000..=1000 {
        let value = index as f32 / 1000.0;
        source.set_value(value);
        assert_eq!(source.output().to_bits(), value.to_bits(), "{value}");
    }
}

#[test]
fn macro_polarity_switch_reclamps_the_stored_value_for_good() {
    let mut source = MacroSource::new(Polarity::Bipolar, -0.5);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.output(), 0.0);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.output(), 0.0);

    let mut source = MacroSource::new(Polarity::Unipolar, 0.5);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), 0.5);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.output(), 0.5);
}

#[test]
fn macro_polarity_switch_matches_the_model_for_every_edge_value() {
    for from in POLARITIES {
        for to in POLARITIES {
            for &value in EDGE {
                let mut source = MacroSource::new(from, value);
                source.set_polarity(to);
                let expected = bounded(to, bounded(from, value));
                assert_eq!(source.output(), expected, "{value}");
                source.set_polarity(from);
                let back = bounded(from, expected);
                assert_eq!(source.output(), back, "{value}");
            }
        }
    }
}

#[test]
fn macro_setter_uses_the_current_polarity() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.0);
    source.set_value(-0.3);
    assert_eq!(source.output(), -0.3);
    source.set_polarity(Polarity::Unipolar);
    source.set_value(-0.3);
    assert_eq!(source.output(), 0.0);
    source.set_value(0.6);
    assert_eq!(source.output(), 0.6);
    source.set_polarity(Polarity::Bipolar);
    source.set_value(-0.3);
    assert_eq!(source.output(), -0.3);
}

#[test]
fn macro_is_deterministic_and_equality_follows_state() {
    let mut a = MacroSource::new(Polarity::Bipolar, 0.2);
    let mut b = a;
    assert_eq!(a, b);
    a.set_value(0.4);
    assert_ne!(a, b);
    b.set_value(0.4);
    assert_eq!(a, b);
    a.set_polarity(Polarity::Unipolar);
    assert_ne!(a, b);
}

#[test]
fn macro_setters_never_touch_the_heap() {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.0);
    let mut rng = Lcg(1);
    let mut sum = 0.0f32;
    let events = common::heap_events(|| {
        for index in 0..200_000u32 {
            source.set_value(f32::from_bits(rng.next()));
            if index % 7 == 0 {
                source.set_polarity(POLARITIES[(index as usize / 7) % 2]);
            }
            sum += source.output();
        }
    });
    black_box(sum);
    assert_eq!(events, 0);
}

#[test]
fn heap_event_counter_is_live() {
    assert!(common::heap_events(|| drop(black_box(vec![1u8, 2, 3]))) > 0);
}

fn key_reference(key: u8, center: u8, span: f32) -> f32 {
    let quotient = (f64::from(key) - f64::from(center)) / f64::from(span);
    (quotient as f32).clamp(-1.0, 1.0)
}

#[derive(Clone, Copy)]
struct KeyModel {
    key: u8,
    center: u8,
    span: f32,
}

impl KeyModel {
    fn new(center: u8, span: f32) -> Self {
        let center = center.min(127);
        Self {
            key: center,
            center,
            span: span.clamp(1.0, 127.0),
        }
    }

    fn set_key(&mut self, key: u8) {
        self.key = key.min(127);
    }

    fn set_center(&mut self, center: u8) {
        self.center = center.min(127);
    }

    fn set_span(&mut self, span: f32) {
        if !span.is_nan() {
            self.span = span.clamp(1.0, 127.0);
        }
    }

    fn output(&self) -> f32 {
        key_reference(self.key, self.center, self.span)
    }
}

#[test]
fn key_initial_output_is_zero_for_every_centre_and_span() {
    for center in 0..=255u8 {
        for &span in EDGE {
            let source = KeySource::new(center, span);
            assert_eq!(source.output(), 0.0, "{center} {span}");
            assert_eq!(source.polarity(), Polarity::Bipolar);
        }
    }
}

#[test]
fn key_hand_computed_reference_points() {
    let mut source = KeySource::new(60, 12.0);
    for (key, expected) in [
        (60u8, 0.0f32),
        (72, 1.0),
        (66, 0.5),
        (48, -1.0),
        (54, -0.5),
        (63, 0.25),
        (57, -0.25),
        (127, 1.0),
        (0, -1.0),
    ] {
        source.set_key(key);
        assert_eq!(source.output(), expected, "key {key}");
    }
    source.set_key(64);
    assert_eq!(source.output(), 4.0f32 / 12.0);
    near(source.output(), 0.333_333_34);
    source.set_key(59);
    assert_eq!(source.output(), -1.0f32 / 12.0);
}

#[test]
fn key_matches_the_closed_form_for_every_key_centre_and_span() {
    let spans = [
        1.0f32, 1.5, 2.0, 7.0, 12.0, 24.0, 48.0, 63.5, 100.0, 126.5, 127.0,
    ];
    let centers = [0u8, 1, 12, 60, 64, 100, 126, 127, 128, 200, 255];
    for &span in &spans {
        for &center in &centers {
            let mut source = KeySource::new(center, span);
            for key in 0..=255u8 {
                source.set_key(key);
                let expected = key_reference(key.min(127), center.min(127), span);
                assert_eq!(source.output(), expected, "{key} {center} {span}");
            }
        }
    }
}

#[test]
fn key_values_above_127_clamp_to_127() {
    let mut source = KeySource::new(0, 127.0);
    for key in [127u8, 128, 200, 255] {
        source.set_key(key);
        assert_eq!(source.output(), 1.0, "{key}");
    }
    let mut source = KeySource::new(255, 12.0);
    source.set_key(127);
    assert_eq!(source.output(), 0.0);
    source.set_key(121);
    assert_eq!(source.output(), -0.5);
    source.set_key(115);
    assert_eq!(source.output(), -1.0);
    source.set_center(255);
    source.set_key(121);
    assert_eq!(source.output(), -0.5);
    source.set_center(128);
    source.set_key(121);
    assert_eq!(source.output(), -0.5);
}

#[test]
fn key_span_clamps_to_one_to_127_semitones() {
    let mut source = KeySource::new(0, 127.0);
    source.set_key(127);
    for span in [128.0f32, 1000.0, f32::MAX, f32::INFINITY, 127.0, 127.0001] {
        source.set_span(span);
        assert_eq!(source.output(), 1.0, "{span}");
    }
    source.set_key(63);
    for span in [127.0f32, 128.0, 5000.0, f32::INFINITY, f32::MAX] {
        source.set_span(span);
        assert_eq!(source.output(), 63.0f32 / 127.0, "{span}");
    }

    let mut source = KeySource::new(64, 24.0);
    source.set_key(65);
    for span in [
        1.0f32,
        0.5,
        0.0,
        -0.0,
        -5.0,
        f32::MIN,
        f32::NEG_INFINITY,
        1.0e-40,
    ] {
        source.set_span(span);
        assert_eq!(source.output(), 1.0, "{span}");
    }
    source.set_key(63);
    source.set_span(0.0);
    assert_eq!(source.output(), -1.0);
}

#[test]
fn key_zero_span_with_zero_offset_is_finite() {
    for span in [0.0f32, -0.0, -3.0, f32::NEG_INFINITY, 1.0e-45] {
        let mut source = KeySource::new(64, 24.0);
        source.set_span(span);
        assert_eq!(source.output(), 0.0, "{span}");
        source.set_key(70);
        assert!(source.output().is_finite());
        source.set_key(64);
        assert_eq!(source.output(), 0.0, "{span}");
    }
}

#[test]
fn key_span_boundaries_are_inclusive() {
    let mut source = KeySource::new(64, 24.0);
    source.set_key(65);
    source.set_span(1.5);
    assert_eq!(source.output(), 1.0f32 / 1.5);
    source.set_span(1.0);
    assert_eq!(source.output(), 1.0);
    source.set_key(66);
    source.set_span(2.0);
    assert_eq!(source.output(), 1.0);
    source.set_span(126.0);
    assert_eq!(source.output(), 2.0f32 / 126.0);
    source.set_span(127.0);
    assert_eq!(source.output(), 2.0f32 / 127.0);
}

#[test]
fn key_span_nan_is_ignored() {
    let mut source = KeySource::new(60, 24.0);
    source.set_key(66);
    assert_eq!(source.output(), 6.0f32 / 24.0);
    source.set_span(f32::NAN);
    assert_eq!(source.output(), 6.0f32 / 24.0);
    source.set_key(72);
    assert_eq!(source.output(), 0.5);
    source.set_span(f32::NAN);
    source.set_key(54);
    assert_eq!(source.output(), -0.25);
}

#[test]
fn key_constructor_with_nan_span_stays_finite() {
    let mut source = KeySource::new(60, f32::NAN);
    assert_eq!(source.output(), 0.0);
    for key in 0..=255u8 {
        source.set_key(key);
        let output = source.output();
        assert!(
            output.is_finite() && (-1.0..=1.0).contains(&output),
            "{key}"
        );
    }
}

#[test]
fn key_each_setter_refreshes_the_output() {
    let mut source = KeySource::new(60, 12.0);
    source.set_key(66);
    assert_eq!(source.output(), 0.5);
    source.set_center(54);
    assert_eq!(source.output(), 1.0);
    source.set_center(66);
    assert_eq!(source.output(), 0.0);
    source.set_center(70);
    assert_eq!(source.output(), -4.0f32 / 12.0);
    source.set_span(8.0);
    assert_eq!(source.output(), -0.5);
}

#[test]
fn key_follows_a_random_setter_sequence_like_the_model() {
    let mut rng = Lcg(7);
    for round in 0..40u32 {
        let center = rng.next() as u8;
        let span = 1.0 + (rng.next() % 12_700) as f32 / 100.0;
        let mut model = KeyModel::new(center, span);
        let mut source = KeySource::new(center, span);
        assert_eq!(source.output(), model.output());
        for step in 0..2000u32 {
            match rng.next() % 4 {
                0 => {
                    let key = rng.next() as u8;
                    model.set_key(key);
                    source.set_key(key);
                }
                1 => {
                    let center = rng.next() as u8;
                    model.set_center(center);
                    source.set_center(center);
                }
                2 => {
                    let span = 1.0 + (rng.next() % 12_700) as f32 / 100.0;
                    model.set_span(span);
                    source.set_span(span);
                }
                _ => {
                    let span = f32::from_bits(rng.next());
                    model.set_span(span);
                    source.set_span(span);
                }
            }
            assert_eq!(source.output(), model.output(), "round {round} step {step}");
        }
    }
}

#[test]
fn key_is_antisymmetric_around_the_centre_and_monotonic() {
    for span in [1.0f32, 3.5, 12.0, 77.0, 127.0] {
        for center in [0u8, 5, 63, 64, 120, 127] {
            let mut source = KeySource::new(center, span);
            let mut previous = -2.0f32;
            for key in 0..=127u8 {
                source.set_key(key);
                let output = source.output();
                assert!(output >= previous, "{key} {center} {span}");
                previous = output;
                let mirrored = i16::from(center) * 2 - i16::from(key);
                if (0..=127).contains(&mirrored) {
                    let mut other = KeySource::new(center, span);
                    other.set_key(mirrored as u8);
                    assert_eq!(other.output(), -output, "{key} {center} {span}");
                }
            }
        }
    }
}

#[test]
fn key_setters_never_touch_the_heap() {
    let mut source = KeySource::new(60, 12.0);
    let mut rng = Lcg(3);
    let mut sum = 0.0f32;
    let events = common::heap_events(|| {
        for _ in 0..200_000u32 {
            source.set_key(rng.next() as u8);
            source.set_center(rng.next() as u8);
            source.set_span(f32::from_bits(rng.next()));
            sum += source.output();
        }
    });
    black_box(sum);
    assert_eq!(events, 0);
}

#[test]
fn velocity_starts_at_zero_and_is_unipolar() {
    let source = VelocitySource::new();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Unipolar);
}

#[test]
fn velocity_midi_is_value_over_127_with_saturation() {
    let mut source = VelocitySource::new();
    for value in 0..=255u8 {
        source.set_midi(value);
        let expected = if value >= 127 {
            1.0
        } else {
            (f64::from(value) / 127.0) as f32
        };
        assert_eq!(source.output(), expected, "{value}");
    }
}

#[test]
fn velocity_midi_hand_computed_reference_points() {
    let mut source = VelocitySource::new();
    source.set_midi(0);
    assert_eq!(source.output(), 0.0);
    source.set_midi(127);
    assert_eq!(source.output(), 1.0);
    source.set_midi(128);
    assert_eq!(source.output(), 1.0);
    source.set_midi(255);
    assert_eq!(source.output(), 1.0);
    source.set_midi(64);
    near(source.output(), 0.503_937);
    source.set_midi(1);
    near(source.output(), 0.007_874_016);
    source.set_midi(126);
    near(source.output(), 0.992_126);
}

#[test]
fn velocity_midi_is_strictly_increasing_until_127() {
    let mut source = VelocitySource::new();
    let mut previous = -1.0f32;
    for value in 0..=127u8 {
        source.set_midi(value);
        assert!(source.output() > previous, "{value}");
        previous = source.output();
    }
}

#[test]
fn velocity_setter_clamps_and_ignores_nan() {
    for &start in EDGE {
        for &next in EDGE {
            let mut source = VelocitySource::new();
            source.set_velocity(start);
            let before = source.output();
            source.set_velocity(next);
            let expected = if next.is_nan() {
                before
            } else {
                next.clamp(0.0, 1.0)
            };
            assert_eq!(source.output(), expected, "{start} -> {next}");
        }
    }
}

#[test]
fn velocity_nan_keeps_the_last_real_value() {
    let mut source = VelocitySource::new();
    source.set_velocity(f32::NAN);
    assert_eq!(source.output(), 0.0);
    source.set_velocity(0.4);
    source.set_velocity(f32::NAN);
    assert_eq!(source.output(), 0.4);
    source.set_velocity(f32::INFINITY);
    assert_eq!(source.output(), 1.0);
    source.set_velocity(f32::NAN);
    assert_eq!(source.output(), 1.0);
    source.set_velocity(f32::NEG_INFINITY);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn velocity_in_range_values_are_stored_bit_exactly() {
    let mut source = VelocitySource::new();
    for index in 1..=1000 {
        let value = index as f32 / 1000.0;
        source.set_velocity(value);
        assert_eq!(source.output().to_bits(), value.to_bits(), "{value}");
    }
    source.set_velocity(f32::MIN_POSITIVE);
    assert_eq!(source.output(), f32::MIN_POSITIVE);
    source.set_velocity(-f32::MIN_POSITIVE);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn velocity_midi_and_float_setters_override_each_other() {
    let mut source = VelocitySource::new();
    source.set_velocity(0.25);
    source.set_midi(127);
    assert_eq!(source.output(), 1.0);
    source.set_velocity(0.25);
    assert_eq!(source.output(), 0.25);
    source.set_midi(0);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn velocity_is_deterministic() {
    let mut a = VelocitySource::new();
    let mut b = a;
    assert_eq!(a, b);
    a.set_midi(90);
    assert_ne!(a, b);
    b.set_midi(90);
    assert_eq!(a, b);
    assert_eq!(a.output().to_bits(), b.output().to_bits());
}

#[test]
fn velocity_setters_never_touch_the_heap() {
    let mut source = VelocitySource::new();
    let mut rng = Lcg(5);
    let mut sum = 0.0f32;
    let events = common::heap_events(|| {
        for _ in 0..200_000u32 {
            source.set_velocity(f32::from_bits(rng.next()));
            source.set_midi(rng.next() as u8);
            sum += source.output();
        }
    });
    black_box(sum);
    assert_eq!(events, 0);
}

fn sanitised(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn math_reference(op: MathOp, polarity: Polarity, mix: f32, a: f32, b: f32) -> f32 {
    let (a, b) = (sanitised(a), sanitised(b));
    let raw = match op {
        MathOp::Add => a + b,
        MathOp::Multiply => a * b,
        MathOp::Min => {
            if a < b {
                a
            } else {
                b
            }
        }
        MathOp::Max => {
            if a > b {
                a
            } else {
                b
            }
        }
        MathOp::Crossfade => a * (1.0 - mix) + b * mix,
    };
    bounded(polarity, raw)
}

fn configured(op: MathOp, polarity: Polarity, mix: f32) -> MathSource {
    let mut source = MathSource::new(op, polarity);
    source.set_mix(mix);
    source
}

#[test]
fn math_starts_at_zero_with_the_requested_polarity() {
    for op in OPS {
        for polarity in POLARITIES {
            let source = MathSource::new(op, polarity);
            assert_eq!(source.output(), 0.0);
            assert_eq!(source.polarity(), polarity);
        }
    }
}

#[test]
fn math_hand_computed_reference_points() {
    let table: &[(MathOp, Polarity, f32, f32, f32)] = &[
        (MathOp::Add, Polarity::Bipolar, 0.25, 0.5, 0.75),
        (MathOp::Add, Polarity::Bipolar, 0.75, 0.75, 1.0),
        (MathOp::Add, Polarity::Bipolar, -0.75, -0.75, -1.0),
        (MathOp::Add, Polarity::Bipolar, 0.5, -0.25, 0.25),
        (MathOp::Add, Polarity::Unipolar, 0.5, -0.25, 0.25),
        (MathOp::Add, Polarity::Unipolar, -0.5, 0.25, 0.0),
        (MathOp::Add, Polarity::Unipolar, 0.75, 0.75, 1.0),
        (MathOp::Multiply, Polarity::Bipolar, 0.5, -0.5, -0.25),
        (MathOp::Multiply, Polarity::Bipolar, -0.5, -0.5, 0.25),
        (MathOp::Multiply, Polarity::Bipolar, 1.0, 1.0, 1.0),
        (MathOp::Multiply, Polarity::Unipolar, 0.5, -0.5, 0.0),
        (MathOp::Multiply, Polarity::Unipolar, 0.5, 0.5, 0.25),
        (MathOp::Min, Polarity::Bipolar, 0.3, -0.2, -0.2),
        (MathOp::Min, Polarity::Bipolar, -0.3, -0.2, -0.3),
        (MathOp::Min, Polarity::Unipolar, 0.3, -0.2, 0.0),
        (MathOp::Min, Polarity::Unipolar, 0.3, 0.2, 0.2),
        (MathOp::Max, Polarity::Bipolar, 0.3, -0.2, 0.3),
        (MathOp::Max, Polarity::Bipolar, -0.3, -0.2, -0.2),
        (MathOp::Max, Polarity::Unipolar, -0.3, -0.2, 0.0),
        (MathOp::Crossfade, Polarity::Bipolar, 0.4, -0.2, 0.1),
        (MathOp::Crossfade, Polarity::Bipolar, -0.8, 0.2, -0.3),
        (MathOp::Crossfade, Polarity::Unipolar, -0.8, 0.2, 0.0),
        (MathOp::Crossfade, Polarity::Unipolar, 0.2, 0.8, 0.5),
    ];
    for &(op, polarity, a, b, expected) in table {
        let mut source = MathSource::new(op, polarity);
        let result = source.combine(a, b);
        near(result, expected);
        assert_eq!(source.output(), result);
    }
}

#[test]
fn math_crossfade_endpoints_and_quarter_mix() {
    let mut source = configured(MathOp::Crossfade, Polarity::Bipolar, 0.0);
    assert_eq!(source.combine(0.3, -0.7), 0.3);
    source.set_mix(1.0);
    assert_eq!(source.combine(0.3, -0.7), -0.7);
    source.set_mix(0.25);
    near(source.combine(0.2, 0.8), 0.35);
    assert_eq!(source.combine(0.2, 0.8), 0.2f32 * 0.75 + 0.8 * 0.25);
}

#[test]
fn math_default_mix_is_one_half() {
    let mut source = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
    assert_eq!(source.combine(0.5, -0.25), 0.125);
    assert_eq!(source.combine(1.0, 0.0), 0.5);
    assert_eq!(source.combine(-1.0, 1.0), 0.0);
}

#[test]
fn math_mix_clamps_and_ignores_nan() {
    let mut source = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
    source.set_mix(0.25);
    source.set_mix(f32::NAN);
    assert_eq!(source.combine(0.0, 1.0), 0.25);
    source.set_mix(f32::INFINITY);
    assert_eq!(source.combine(0.2, 0.9), 0.9);
    source.set_mix(2.0);
    assert_eq!(source.combine(0.2, 0.9), 0.9);
    source.set_mix(f32::NEG_INFINITY);
    assert_eq!(source.combine(0.2, 0.9), 0.2);
    source.set_mix(-3.0);
    assert_eq!(source.combine(0.2, 0.9), 0.2);
    source.set_mix(f32::NAN);
    assert_eq!(source.combine(0.2, 0.9), 0.2);

    let mut fresh = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
    fresh.set_mix(f32::NAN);
    assert_eq!(fresh.combine(0.0, 1.0), 0.5);
}

#[test]
fn math_mix_survives_changing_the_operation() {
    let mut source = configured(MathOp::Crossfade, Polarity::Bipolar, 0.2);
    source.set_op(MathOp::Add);
    assert_eq!(source.combine(0.1, 0.2), 0.1f32 + 0.2);
    source.set_op(MathOp::Crossfade);
    assert_eq!(source.combine(0.0, 1.0), 0.2);
}

#[test]
fn math_inputs_are_clamped_before_the_operation() {
    let cases: &[(MathOp, f32, f32, f32)] = &[
        (MathOp::Add, 5.0, -1.0, 0.0),
        (MathOp::Add, -7.0, 1.0, 0.0),
        (MathOp::Multiply, 5.0, 0.5, 0.5),
        (MathOp::Multiply, -5.0, 0.5, -0.5),
        (MathOp::Crossfade, 5.0, 0.0, 0.5),
        (MathOp::Crossfade, 0.0, -5.0, -0.5),
        (MathOp::Min, -9.0, 9.0, -1.0),
        (MathOp::Max, -9.0, 9.0, 1.0),
        (MathOp::Max, f32::MAX, -f32::MAX, 1.0),
    ];
    for &(op, a, b, expected) in cases {
        let mut source = MathSource::new(op, Polarity::Bipolar);
        let result = source.combine(a, b);
        assert_eq!(result, expected, "{op:?} {a} {b}");
    }
}

#[test]
fn math_non_finite_inputs_count_as_zero() {
    let mut add = MathSource::new(MathOp::Add, Polarity::Bipolar);
    assert_eq!(add.combine(f32::INFINITY, 0.5), 0.5);
    assert_eq!(add.combine(f32::NEG_INFINITY, 0.5), 0.5);
    assert_eq!(add.combine(f32::NAN, 0.25), 0.25);
    assert_eq!(add.combine(0.25, f32::NAN), 0.25);
    assert_eq!(add.combine(0.25, f32::INFINITY), 0.25);
    assert_eq!(add.combine(f32::NAN, f32::NAN), 0.0);

    let mut multiply = MathSource::new(MathOp::Multiply, Polarity::Bipolar);
    assert_eq!(multiply.combine(f32::INFINITY, 0.5), 0.0);
    assert_eq!(multiply.combine(f32::NAN, 1.0), 0.0);

    let mut max = MathSource::new(MathOp::Max, Polarity::Bipolar);
    assert_eq!(max.combine(f32::INFINITY, -0.5), 0.0);
    assert_eq!(max.combine(f32::NAN, -0.5), 0.0);
    assert_eq!(max.combine(-0.5, f32::NAN), 0.0);

    let mut min = MathSource::new(MathOp::Min, Polarity::Bipolar);
    assert_eq!(min.combine(f32::NEG_INFINITY, 0.5), 0.0);
    assert_eq!(min.combine(f32::NAN, 0.5), 0.0);
    assert_eq!(min.combine(0.5, f32::NAN), 0.0);

    let mut crossfade = configured(MathOp::Crossfade, Polarity::Bipolar, 1.0);
    assert_eq!(crossfade.combine(0.9, f32::INFINITY), 0.0);
    crossfade.set_mix(0.0);
    assert_eq!(crossfade.combine(f32::INFINITY, 0.5), 0.0);
    assert_eq!(crossfade.combine(f32::NAN, 0.5), 0.0);
}

#[test]
fn math_matches_the_reference_model_on_the_full_edge_grid() {
    for op in OPS {
        for polarity in POLARITIES {
            for mix in [0.0f32, 0.1, 0.25, 0.5, 0.9, 1.0, 5.0, f32::NEG_INFINITY] {
                let clamped_mix = mix.clamp(0.0, 1.0);
                let mut source = configured(op, polarity, mix);
                for &a in EDGE {
                    for &b in EDGE {
                        let expected = math_reference(op, polarity, clamped_mix, a, b);
                        let result = source.combine(a, b);
                        assert_eq!(result, expected, "{op:?} {polarity:?} {mix} {a} {b}");
                        assert_eq!(source.output(), expected);
                    }
                }
            }
        }
    }
}

#[test]
fn math_random_bit_patterns_stay_finite_and_inside_the_polarity_range() {
    let mut rng = Lcg(11);
    for op in OPS {
        for polarity in POLARITIES {
            let mut source = MathSource::new(op, polarity);
            source.set_mix(0.37);
            for _ in 0..50_000 {
                let a = f32::from_bits(rng.next());
                let b = f32::from_bits(rng.next());
                let result = source.combine(a, b);
                assert!(result.is_finite());
                assert!(result >= lowest(polarity) && result <= 1.0);
                assert_eq!(result, math_reference(op, polarity, 0.37, a, b));
                assert_eq!(source.output(), result);
            }
        }
    }
}

#[test]
fn math_is_memoryless() {
    let mut rng = Lcg(21);
    for op in OPS {
        for polarity in POLARITIES {
            let mut running = configured(op, polarity, 0.3);
            for _ in 0..2000 {
                let a = f32::from_bits(rng.next()) % 3.0;
                let b = f32::from_bits(rng.next()) % 3.0;
                let mut fresh = configured(op, polarity, 0.3);
                assert_eq!(running.combine(a, b), fresh.combine(a, b));
            }
        }
    }
}

#[test]
fn math_follows_a_random_setter_sequence_like_the_model() {
    let mut rng = Lcg(99);
    for _ in 0..20 {
        let mut op = OPS[(rng.next() % 5) as usize];
        let mut polarity = POLARITIES[(rng.next() % 2) as usize];
        let mut mix = 0.5f32;
        let mut output = 0.0f32;
        let mut source = MathSource::new(op, polarity);
        for step in 0..3000u32 {
            match rng.next() % 4 {
                0 => {
                    op = OPS[(rng.next() % 5) as usize];
                    source.set_op(op);
                }
                1 => {
                    polarity = POLARITIES[(rng.next() % 2) as usize];
                    source.set_polarity(polarity);
                    output = bounded(polarity, output);
                }
                2 => {
                    let value = f32::from_bits(rng.next());
                    source.set_mix(value);
                    if !value.is_nan() {
                        mix = value.clamp(0.0, 1.0);
                    }
                }
                _ => {
                    let a = (rng.next() % 2001) as f32 / 1000.0 - 1.0;
                    let b = (rng.next() % 2001) as f32 / 1000.0 - 1.0;
                    output = math_reference(op, polarity, mix, a, b);
                    assert_eq!(source.combine(a, b), output, "step {step}");
                }
            }
            assert_eq!(source.output(), output, "step {step}");
            assert_eq!(source.polarity(), polarity);
        }
    }
}

#[test]
fn math_polarity_switch_keeps_the_output_inside_the_new_range() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    assert_eq!(source.combine(-0.5, 0.0), -0.5);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.combine(-0.5, 0.0), 0.0);
    assert_eq!(source.combine(0.5, 0.0), 0.5);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), 0.5);
    assert_eq!(source.combine(-0.5, 0.0), -0.5);
}

#[test]
fn math_changing_operation_or_mix_does_not_recompute_the_output() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    assert_eq!(source.combine(0.25, 0.5), 0.75);
    source.set_op(MathOp::Multiply);
    assert_eq!(source.output(), 0.75);
    source.set_mix(0.9);
    assert_eq!(source.output(), 0.75);
    assert_eq!(source.combine(0.25, 0.5), 0.125);
}

#[test]
fn math_every_operation_is_wired_to_its_own_formula() {
    let mut results = Vec::new();
    for op in OPS {
        let mut source = MathSource::new(op, Polarity::Bipolar);
        results.push(source.combine(0.25, -0.5));
    }
    assert_eq!(results, vec![-0.25, -0.125, -0.5, 0.25, -0.125]);
}

#[test]
fn math_is_deterministic_and_equality_follows_state() {
    let mut a = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
    let mut b = a;
    assert_eq!(a, b);
    assert_eq!(a.combine(0.1, 0.9).to_bits(), b.combine(0.1, 0.9).to_bits());
    assert_eq!(a, b);
    a.set_mix(0.1);
    assert_ne!(a, b);
    assert!(!format!("{a:?} {:?}", MathOp::Min).is_empty());
}

#[test]
fn math_operations_never_touch_the_heap() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    let mut rng = Lcg(13);
    let mut sum = 0.0f32;
    let events = common::heap_events(|| {
        for index in 0..200_000usize {
            source.set_op(OPS[index % 5]);
            source.set_polarity(POLARITIES[(index / 5) % 2]);
            source.set_mix(f32::from_bits(rng.next()));
            sum += source.combine(f32::from_bits(rng.next()), f32::from_bits(rng.next()));
            sum += source.output();
        }
    });
    black_box(sum);
    assert_eq!(events, 0);
}

#[test]
fn macro_reset_keeps_the_value_and_polarity() {
    for polarity in POLARITIES {
        let mut source = MacroSource::new(polarity, 0.4);
        source.set_value(-0.6);
        let before = source;
        source.reset();
        assert_eq!(source, before);
        assert_eq!(source.output(), bounded(polarity, -0.6));
        assert_eq!(source.polarity(), polarity);
    }
}

#[test]
fn key_reset_returns_to_the_centre_and_keeps_the_settings() {
    let mut source = KeySource::new(60, 12.0);
    source.set_center(64);
    source.set_span(8.0);
    source.set_key(70);
    assert_eq!(source.output(), 0.75);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    source.set_key(68);
    assert_eq!(source.output(), 0.5);
    source.set_key(56);
    assert_eq!(source.output(), -1.0);
    source.set_key(100);
    source.reset();
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source, {
        let mut fresh = KeySource::new(64, 8.0);
        fresh.set_key(64);
        fresh
    });
}

#[test]
fn velocity_reset_returns_to_zero() {
    let mut source = VelocitySource::new();
    source.set_velocity(0.8);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source, VelocitySource::new());
    assert_eq!(source.polarity(), Polarity::Unipolar);
    source.set_midi(127);
    assert_eq!(source.output(), 1.0);
    source.reset();
    source.reset();
    assert_eq!(source.output(), 0.0);
}

#[test]
fn math_reset_clears_the_output_and_keeps_the_settings() {
    let mut source = configured(MathOp::Crossfade, Polarity::Unipolar, 0.25);
    let before = source;
    assert_eq!(source.combine(0.2, 0.8), 0.2f32 * 0.75 + 0.8 * 0.25);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source, before);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.combine(-0.8, 0.0), 0.0);
    assert_eq!(source.combine(0.4, 0.8), 0.4f32 * 0.75 + 0.8 * 0.25);
    source.reset();
    source.reset();
    assert_eq!(source.output(), 0.0);
}
