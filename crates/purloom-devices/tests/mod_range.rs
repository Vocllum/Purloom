mod common;
mod modsupport;

use modsupport::{build, call, control_in, def, flat, period, silent, Case, Rng};

fn out(params: [f32; 4], x: f32) -> f32 {
    let mut module = build(&def("purloom.range"), 48_000, &params);
    let ins = [control_in(flat(x)), silent()];
    call(module.as_mut(), period(0), &ins, &params.map(flat)).control[1]
}

fn oracle([in_min, in_max, out_min, out_max]: [f64; 4], x: f64) -> f64 {
    let x = x.clamp(in_min.min(in_max), in_min.max(in_max));
    out_min + (x - in_min) / (in_max - in_min) * (out_max - out_min)
}

#[test]
fn clamping_and_rescaling_match_the_oracle_on_a_grid_and_on_random_ranges() {
    let ranges = [
        [0.0, 1.0, 0.0, 1.0],
        [-1.0, 1.0, 0.0, 1.0],
        [2.0, 4.0, -8.0, 8.0],
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 5.0, -5.0],
    ];
    for params in ranges {
        for x in (-24..=24).map(|n| n as f32 * 0.25) {
            let (got, want) = (
                f64::from(out(params, x)),
                oracle(params.map(f64::from), f64::from(x)),
            );
            assert!(
                (got - want).abs() <= 1e-6 * (1.0 + want.abs()),
                "{params:?} {x}"
            );
        }
    }
    let mut rng = Rng::new(0x52_414E_4745);
    for _ in 0..300 {
        let params: [f32; 4] = std::array::from_fn(|_| rng.sample() * 10.0);
        let x = rng.sample() * 20.0;
        let (got, want) = (
            f64::from(out(params, x)),
            oracle(params.map(f64::from), f64::from(x)),
        );
        assert!(
            (got - want).abs() <= 1e-5 * (1.0 + want.abs()),
            "{params:?} {x}"
        );
    }
}

#[test]
fn the_ends_are_exact_and_degenerate_or_non_finite_input_gives_the_output_minimum() {
    for params @ [a, b, c, d] in [
        [0.0, 1.0, 0.3, 0.7],
        [-3.0, 5.0, -0.1, 0.9],
        [1.0, 0.0, 0.2, 0.8],
    ] {
        let (low, high) = (f32::min(a, b), f32::max(a, b));
        let (at_low, at_high) = if a < b { (c, d) } else { (d, c) };
        assert_eq!(out(params, low - 5.0).to_bits(), at_low.to_bits());
        assert_eq!(out(params, high + 5.0).to_bits(), at_high.to_bits());
        assert_eq!(
            (out(params, a).to_bits(), out(params, b).to_bits()),
            (c.to_bits(), d.to_bits())
        );
    }
    for x in [0.5, 9.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(out([0.5, 0.5, 0.25, 0.75], x), 0.25);
    }
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(out([0.0, 1.0, 0.25, 0.75], bad), 0.25);
    }
    for (x, want) in [(1.5, 1.0), (-0.5, 0.0), (0.25, 0.25)] {
        assert_eq!(out([0.0, 1.0, 0.0, 1.0], x), want);
    }
}

#[test]
fn a_parameter_outside_its_range_reads_as_the_nearest_end_and_a_non_finite_one_as_its_default() {
    let nan = f32::NAN;
    let cases = [
        ([0.0, 1000.0, 0.0, 1.0], 8.0, 0.5),
        ([-1000.0, 1.0, 0.0, 1.0], -16.0, 0.0),
        ([0.0, 1.0, -1000.0, 1.0], 0.0, -16.0),
        ([0.0, 1.0, 0.0, 1000.0], 1.0, 16.0),
        ([nan, nan, nan, nan], 0.5, 0.5),
    ];
    for (params, x, want) in cases {
        assert_eq!(out(params, x), want, "{params:?}");
    }
}

#[test]
fn hostile_parameters_never_give_nan() {
    let hostile = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e30,
        -1e30,
        16.0,
        -16.0,
    ];
    let mut rng = Rng::new(11);
    for _ in 0..300 {
        let params: [f32; 4] = std::array::from_fn(|_| hostile[rng.below(hostile.len())]);
        assert!(!out(params, 0.5).is_nan(), "{params:?}");
    }
}

#[test]
fn the_range_module_keeps_the_module_contract() {
    Case::new(def("purloom.range"), 1000, &|_| {}).check();
}
