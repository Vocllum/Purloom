mod common;

use purloom_devices::modulator::{MathOp, MathSource, Polarity};

const OPS: [MathOp; 5] = [
    MathOp::Add,
    MathOp::Multiply,
    MathOp::Min,
    MathOp::Max,
    MathOp::Crossfade,
];

const POLARITIES: [Polarity; 2] = [Polarity::Unipolar, Polarity::Bipolar];

fn combined(op: MathOp, polarity: Polarity, mix: f32, a: f32, b: f32) -> f32 {
    let mut source = MathSource::new(op, polarity);
    source.set_mix(mix);
    source.combine(a, b)
}

#[test]
fn initial_state_is_silent_with_an_even_mix() {
    for op in OPS {
        for polarity in POLARITIES {
            let source = MathSource::new(op, polarity);
            assert_eq!(source.output(), 0.0);
            assert_eq!(source.op(), op);
            assert_eq!(source.polarity(), polarity);
            assert_eq!(source.mix(), 0.5);
        }
    }
}

#[test]
fn bipolar_reference_points_follow_the_operator_definitions() {
    for (op, mix, a, b, expected) in [
        (MathOp::Add, 0.5, 0.25, 0.5, 0.75),
        (MathOp::Add, 0.5, 0.75, 0.75, 1.0),
        (MathOp::Add, 0.5, -0.75, -0.75, -1.0),
        (MathOp::Add, 0.5, 1.0, -1.0, 0.0),
        (MathOp::Multiply, 0.5, 0.5, -0.5, -0.25),
        (MathOp::Multiply, 0.5, -0.5, -0.5, 0.25),
        (MathOp::Multiply, 0.5, 1.0, 0.375, 0.375),
        (MathOp::Min, 0.5, 0.3, -0.2, -0.2),
        (MathOp::Min, 0.5, -0.9, 0.9, -0.9),
        (MathOp::Max, 0.5, 0.3, -0.2, 0.3),
        (MathOp::Max, 0.5, -0.9, -0.8, -0.8),
        (MathOp::Crossfade, 0.5, 0.5, -0.5, 0.0),
        (MathOp::Crossfade, 0.25, 1.0, -1.0, 0.5),
        (MathOp::Crossfade, 0.75, 1.0, -1.0, -0.5),
        (MathOp::Crossfade, 0.0, 0.625, -0.25, 0.625),
        (MathOp::Crossfade, 1.0, 0.625, -0.25, -0.25),
    ] {
        assert_eq!(
            combined(op, Polarity::Bipolar, mix, a, b),
            expected,
            "{op:?} mix {mix} of {a} and {b}"
        );
    }
}

#[test]
fn unipolar_results_clip_negative_values_to_zero() {
    for (op, mix, a, b, expected) in [
        (MathOp::Add, 0.5, -0.5, 0.25, 0.0),
        (MathOp::Add, 0.5, 0.25, 0.5, 0.75),
        (MathOp::Add, 0.5, 0.75, 0.75, 1.0),
        (MathOp::Multiply, 0.5, -0.5, 0.5, 0.0),
        (MathOp::Multiply, 0.5, -0.5, -0.5, 0.25),
        (MathOp::Min, 0.5, -0.5, 0.5, 0.0),
        (MathOp::Min, 0.5, 0.25, 0.5, 0.25),
        (MathOp::Max, 0.5, -0.5, 0.25, 0.25),
        (MathOp::Max, 0.5, -0.5, -0.25, 0.0),
        (MathOp::Crossfade, 0.5, -1.0, 1.0, 0.0),
        (MathOp::Crossfade, 0.75, -1.0, 1.0, 0.5),
        (MathOp::Crossfade, 0.25, -1.0, 1.0, 0.0),
    ] {
        assert_eq!(
            combined(op, Polarity::Unipolar, mix, a, b),
            expected,
            "{op:?} mix {mix} of {a} and {b}"
        );
    }
}

#[test]
fn combine_returns_and_stores_the_result() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    assert_eq!(source.combine(0.25, 0.5), 0.75);
    assert_eq!(source.output(), 0.75);
    assert_eq!(source.combine(-0.5, 0.125), -0.375);
    assert_eq!(source.output(), -0.375);
}

#[test]
fn non_finite_inputs_count_as_zero() {
    let bad = [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    for value in bad {
        assert_eq!(
            combined(MathOp::Add, Polarity::Bipolar, 0.5, value, 0.5),
            0.5
        );
        assert_eq!(
            combined(MathOp::Add, Polarity::Bipolar, 0.5, 0.5, value),
            0.5
        );
        assert_eq!(
            combined(MathOp::Multiply, Polarity::Bipolar, 0.5, value, 0.5),
            0.0
        );
        assert_eq!(
            combined(MathOp::Max, Polarity::Bipolar, 0.5, value, -0.5),
            0.0
        );
        assert_eq!(
            combined(MathOp::Min, Polarity::Bipolar, 0.5, value, 0.5),
            0.0
        );
        assert_eq!(
            combined(MathOp::Crossfade, Polarity::Bipolar, 0.25, 0.5, value),
            0.375
        );
        assert_eq!(
            combined(MathOp::Crossfade, Polarity::Bipolar, 0.25, value, 0.5),
            0.125
        );
        for other in bad {
            for op in OPS {
                assert_eq!(combined(op, Polarity::Bipolar, 0.5, value, other), 0.0);
            }
        }
    }
}

#[test]
fn inputs_outside_the_unit_range_clamp_before_the_operator_runs() {
    assert_eq!(
        combined(MathOp::Multiply, Polarity::Bipolar, 0.5, 5.0, 0.5),
        0.5
    );
    assert_eq!(
        combined(MathOp::Multiply, Polarity::Bipolar, 0.5, -5.0, 0.5),
        -0.5
    );
    assert_eq!(
        combined(MathOp::Add, Polarity::Bipolar, 0.5, 5.0, -5.0),
        0.0
    );
    assert_eq!(
        combined(MathOp::Add, Polarity::Bipolar, 0.5, 5.0, 0.25),
        1.0
    );
    assert_eq!(combined(MathOp::Min, Polarity::Bipolar, 0.5, 5.0, 3.0), 1.0);
    assert_eq!(
        combined(MathOp::Min, Polarity::Bipolar, 0.5, -5.0, 0.5),
        -1.0
    );
    assert_eq!(
        combined(MathOp::Max, Polarity::Bipolar, 0.5, -5.0, -3.0),
        -1.0
    );
    assert_eq!(
        combined(MathOp::Crossfade, Polarity::Bipolar, 0.5, 9.0, -9.0),
        0.0
    );
    assert_eq!(
        combined(MathOp::Crossfade, Polarity::Bipolar, 0.0, f32::MAX, 0.0),
        1.0
    );
    assert_eq!(
        combined(MathOp::Crossfade, Polarity::Bipolar, 0.0, f32::MIN, 0.0),
        -1.0
    );
    assert_eq!(
        combined(MathOp::Multiply, Polarity::Bipolar, 0.5, f32::MAX, f32::MAX),
        1.0
    );
    assert_eq!(
        combined(MathOp::Multiply, Polarity::Bipolar, 0.5, f32::MAX, f32::MIN),
        -1.0
    );
    assert_eq!(
        combined(MathOp::Add, Polarity::Bipolar, 0.5, f32::MAX, f32::MAX),
        1.0
    );
    assert_eq!(
        combined(MathOp::Add, Polarity::Bipolar, 0.5, f32::MIN, f32::MIN),
        -1.0
    );
}

#[test]
fn mix_clamps_to_the_unit_range_and_ignores_nan() {
    for (mix, expected) in [
        (0.0, 0.0),
        (0.3, 0.3),
        (1.0, 1.0),
        (-0.1, 0.0),
        (1.5, 1.0),
        (f32::MAX, 1.0),
        (f32::MIN, 0.0),
        (f32::INFINITY, 1.0),
        (f32::NEG_INFINITY, 0.0),
    ] {
        let mut source = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
        source.set_mix(mix);
        assert_eq!(source.mix(), expected, "{mix}");
    }
    let mut source = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
    source.set_mix(0.125);
    source.set_mix(f32::NAN);
    source.set_mix(-f32::NAN);
    assert_eq!(source.mix(), 0.125);
    assert_eq!(source.combine(1.0, 0.0), 0.875);
}

#[test]
fn mix_only_affects_the_crossfade_operator() {
    for op in [MathOp::Add, MathOp::Multiply, MathOp::Min, MathOp::Max] {
        let reference = combined(op, Polarity::Bipolar, 0.5, 0.375, -0.25);
        for mix in [0.0, 0.25, 1.0] {
            assert_eq!(
                combined(op, Polarity::Bipolar, mix, 0.375, -0.25),
                reference
            );
        }
    }
}

#[test]
fn changing_the_operator_applies_from_the_next_combine() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    assert_eq!(source.combine(0.5, 0.25), 0.75);
    source.set_op(MathOp::Multiply);
    assert_eq!(source.op(), MathOp::Multiply);
    assert_eq!(source.output(), 0.75);
    assert_eq!(source.combine(0.5, 0.25), 0.125);
    source.set_op(MathOp::Min);
    assert_eq!(source.combine(0.5, 0.25), 0.25);
    source.set_op(MathOp::Max);
    assert_eq!(source.combine(0.5, 0.25), 0.5);
}

#[test]
fn changing_polarity_reclamps_the_stored_output() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    source.combine(-0.5, -0.25);
    assert_eq!(source.output(), -0.75);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.output(), 0.0);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), 0.0);

    source.combine(0.5, 0.25);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.output(), 0.75);
    assert_eq!(source.combine(-0.5, 0.25), 0.0);
}

#[test]
fn reset_silences_the_output_and_keeps_every_setting() {
    let mut source = MathSource::new(MathOp::Crossfade, Polarity::Unipolar);
    source.set_mix(0.25);
    source.combine(0.5, 1.0);
    assert_eq!(source.output(), 0.625);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.op(), MathOp::Crossfade);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.mix(), 0.25);
    assert_eq!(source.combine(0.5, 1.0), 0.625);
}

#[test]
fn a_grid_of_inputs_matches_the_closed_form_definitions() {
    let inputs: Vec<f32> = (-12..=12).map(|step| step as f32 * 0.125).collect();
    for polarity in POLARITIES {
        for mix in [0.0f32, 0.125, 0.5, 0.875, 1.0] {
            for &a in &inputs {
                for &b in &inputs {
                    let a1 = a.clamp(-1.0, 1.0);
                    let b1 = b.clamp(-1.0, 1.0);
                    let expected = [
                        a1 + b1,
                        a1 * b1,
                        a1.min(b1),
                        a1.max(b1),
                        a1 * (1.0 - mix) + b1 * mix,
                    ];
                    for (op, raw) in OPS.into_iter().zip(expected) {
                        let output = combined(op, polarity, mix, a, b);
                        let wanted = raw.clamp(polarity.min(), 1.0);
                        assert_eq!(output, wanted, "{op:?} {polarity:?} {mix} {a} {b}");
                        assert!(output.is_finite());
                        assert!((polarity.min()..=1.0).contains(&output));
                    }
                }
            }
        }
    }
}

#[test]
fn identical_calls_give_identical_results() {
    let mut first = MathSource::new(MathOp::Crossfade, Polarity::Bipolar);
    first.set_mix(0.3);
    let mut second = first;
    for (a, b) in [(0.1, 0.9), (f32::NAN, 0.5), (2.0, -2.0), (-0.3, 0.3)] {
        let left = first.combine(a, b);
        let right = second.combine(a, b);
        assert_eq!(left.to_bits(), right.to_bits());
        assert_eq!(first, second);
    }
}

#[test]
fn combining_and_setters_never_touch_the_heap() {
    let mut source = MathSource::new(MathOp::Add, Polarity::Bipolar);
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for step in 0..100_000u32 {
            let a = (step % 200) as f32 * 0.01 - 1.0;
            let b = f32::from((step % 7) as u8) * 0.3 - 1.0;
            sum += source.combine(a, b);
            sum += source.combine(f32::NAN, f32::INFINITY);
            if step % 50 == 0 {
                source.set_op(OPS[(step / 50) as usize % OPS.len()]);
                source.set_mix(a);
                source.set_mix(f32::NAN);
            }
            if step % 1_000 == 0 {
                source.set_polarity(POLARITIES[(step / 1_000) as usize % 2]);
                source.reset();
            }
        }
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
