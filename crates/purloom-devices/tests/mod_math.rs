mod common;
mod modsupport;

use modsupport::{build, call, control_in, def, flat, period, silent, Case, Rng};
use purloom_devices::{Frame, Slope};

fn out(params: [f32; 7], a: Slope, b: Slope) -> f32 {
    let mut module = build(&def("purloom.math"), 48_000, &params);
    let ins = [control_in(a), control_in(b), silent()];
    call(module.as_mut(), period(0), &ins, &params.map(flat)).control[2]
}

fn oracle(op: usize, a: f64, b: f64, [scale, offset, mix]: [f64; 3]) -> f64 {
    let core = match op {
        0 => a + b,
        1 => a - b,
        2 => a * b,
        3 => a.min(b),
        4 => a.max(b),
        _ => a * (1.0 - mix) + b * mix,
    };
    core * scale + offset
}

#[test]
fn every_operation_matches_the_arithmetic_table() {
    let mut rng = Rng::new(0x4D41_5448);
    for case in 0..600 {
        let (op, scale, offset, mix) = (
            case % 6,
            rng.sample() * 8.0,
            rng.sample() * 8.0,
            rng.sample().abs(),
        );
        let (a, b) = (rng.sample() * 12.0, rng.sample() * 12.0);
        let got = f64::from(out(
            [0.0, 0.0, op as f32, scale, offset, mix, 0.0],
            flat(a),
            flat(b),
        ));
        let want = oracle(op, a.into(), b.into(), [scale, offset, mix].map(f64::from));
        assert!(
            (got - want).abs() <= 1e-5 * (1.0 + want.abs()),
            "op {op} {a} {b}: {got} against {want}"
        );
    }
}

#[test]
fn the_period_end_decides_nothing_is_clamped_and_three_quarters_stay_exact() {
    let add = [0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.0];
    assert_eq!(
        out(
            add,
            Slope { from: 9.0, to: 2.0 },
            Slope { from: 9.0, to: 3.0 }
        ),
        5.0
    );
    assert_eq!(out(add, flat(1000.0), flat(1000.0)), 2000.0);
    assert_eq!(
        out([0.0, 0.0, 2.0, 16.0, 16.0, 0.5, 0.0], flat(-8.0), flat(8.0)),
        -1008.0
    );
    let halved = [0.0, 0.0, 0.0, 0.5, 0.0, 0.5, 0.0];
    assert_eq!(
        out(halved, flat(0.75), flat(0.75)).to_bits(),
        0.75f32.to_bits()
    );
}

#[test]
fn a_parameter_outside_its_range_reads_as_the_nearest_end() {
    let (add, mix) = (0.0, 5.0);
    let cases = [
        ([add, 100.0, 0.0, 0.5], 56.0),
        ([add, -100.0, 0.0, 0.5], -56.0),
        ([add, 1.0, 100.0, 0.5], 19.5),
        ([add, 1.0, -100.0, 0.5], -12.5),
        ([mix, 1.0, 0.0, 3.0], 2.0),
        ([mix, 1.0, 0.0, -3.0], 1.5),
        ([99.0, 1.0, 0.0, 0.5], 1.75),
        ([-4.0, 1.0, 0.0, 0.5], 3.5),
        ([2.4, 1.0, 0.0, 0.5], 3.0),
        ([2.6, 1.0, 0.0, 0.5], 1.5),
    ];
    for ([op, scale, offset, mix], want) in cases {
        let params = [0.0, 0.0, op, scale, offset, mix, 0.0];
        assert_eq!(out(params, flat(1.5), flat(2.0)), want, "{params:?}");
    }
}

#[test]
fn bad_values_never_make_nan_and_every_segment_of_a_period_agrees() {
    let mut rng = Rng::new(7);
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 3.0e38, -3.0e38];
    for _ in 0..300 {
        let params: [f32; 7] = std::array::from_fn(|i| {
            if i < 6 {
                bad[rng.below(bad.len())]
            } else {
                0.0
            }
        });
        assert!(!out(params, flat(1.5), flat(-2.5)).is_nan(), "{params:?}");
        assert!(
            !out(params, flat(bad[rng.below(5)]), flat(bad[rng.below(5)])).is_nan(),
            "{params:?}"
        );
    }
    assert!(!out(
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0],
        flat(3.0e38),
        flat(3.0e38)
    )
    .is_nan());
    let values = [0.0, 0.0, 5.0, 2.0, 1.0, 0.25, 0.0];
    let ins = [control_in(flat(1.0)), control_in(flat(3.0)), silent()];
    let mut module = build(&def("purloom.math"), 48_000, &values);
    let whole = call(module.as_mut(), period(0), &ins, &values.map(flat)).control[2];
    for (offset, frames) in [(0, 1), (5, 7), (31, 1)] {
        let frame = Frame {
            frames,
            offset,
            tick: None,
            ..period(0)
        };
        assert_eq!(
            call(module.as_mut(), frame, &ins, &values.map(flat)).control[2],
            whole
        );
    }
}

#[test]
fn clamp_modes_and_overflow_subnormal_hygiene_behave_as_specified() {
    // clamp_mode = 0.0 (unclamped), 1.0 (bipolar [-1, 1]), 2.0 (unipolar [0, 1])
    assert_eq!(
        out([0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.0], flat(0.75), flat(0.75)),
        1.5
    );
    assert_eq!(
        out([0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 1.0], flat(0.75), flat(0.75)),
        1.0
    );
    assert_eq!(
        out(
            [0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 1.0],
            flat(-0.75),
            flat(-0.75)
        ),
        -1.0
    );
    assert_eq!(
        out(
            [0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 2.0],
            flat(-0.75),
            flat(-0.75)
        ),
        0.0
    );
    assert_eq!(
        out([0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 2.0], flat(0.75), flat(0.75)),
        1.0
    );
    // Overflow to infinity and subnormals flush to 0.0
    assert_eq!(
        out(
            [0.0, 0.0, 0.0, 16.0, 0.0, 0.5, 0.0],
            flat(3.0e38),
            flat(3.0e38)
        ),
        0.0
    );
    assert_eq!(
        out(
            [0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.0],
            flat(1.0e-35),
            flat(0.0)
        ),
        0.0
    );
}

#[test]
fn the_math_module_keeps_the_module_contract() {
    Case::new(def("purloom.math"), 1000, &|_| {}).check();
}
