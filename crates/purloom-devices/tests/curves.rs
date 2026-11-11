use purloom_devices::{Curve, Normalized, ParameterError, ParameterSpec};

fn spec(curve: Curve, min: f32, max: f32, default: f32) -> ParameterSpec {
    ParameterSpec::new(min, max, default, curve, true).unwrap()
}

fn make(min: f32, max: f32, default: f32, curve: Curve) -> Result<ParameterSpec, ParameterError> {
    ParameterSpec::new(min, max, default, curve, false)
}

fn normalized(value: f32) -> Normalized {
    Normalized::new(value).unwrap()
}

fn near(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected} (tolerance {tolerance})"
    );
}

fn previous_float(value: f32) -> f32 {
    f32::from_bits(value.to_bits() - 1)
}

fn next_float(value: f32) -> f32 {
    f32::from_bits(value.to_bits() + 1)
}

fn above(value: f32) -> f32 {
    if value == 0.0 {
        f32::from_bits(1)
    } else if value > 0.0 {
        f32::from_bits(value.to_bits() + 1)
    } else {
        f32::from_bits(value.to_bits() - 1)
    }
}

fn below(value: f32) -> f32 {
    -above(-value)
}

fn two_levels(min: f32, max: f32) -> ParameterSpec {
    spec(Curve::Stepped { levels: 2 }, min, max, min)
}

fn pick(p: ParameterSpec, value: f32) -> f32 {
    p.denormalize(p.normalize(value).unwrap())
}

fn decompose(value: f32) -> (i128, i32) {
    let bits = value.to_bits();
    let field = ((bits >> 23) & 0xff) as i32;
    let fraction = i128::from(bits & 0x7f_ffff);
    let (magnitude, exponent) = if field == 0 {
        (fraction, -149)
    } else {
        (fraction | (1 << 23), field - 150)
    };
    (
        if bits >> 31 == 1 {
            -magnitude
        } else {
            magnitude
        },
        exponent,
    )
}

fn is_nearer_to_lower(lower: f32, upper: f32, value: f32) -> Option<bool> {
    let parts = [decompose(lower), decompose(upper), decompose(value)];
    let nonzero = parts.iter().filter(|(magnitude, _)| *magnitude != 0);
    let floor = nonzero.clone().map(|(_, exponent)| *exponent).min()?;
    let ceiling = nonzero.map(|(_, exponent)| *exponent).max()?;
    if ceiling - floor > 100 {
        return None;
    }
    let scaled = |(magnitude, exponent): (i128, i32)| {
        if magnitude == 0 {
            0
        } else {
            magnitude << (exponent - floor)
        }
    };
    Some(2 * scaled(parts[2]) < scaled(parts[0]) + scaled(parts[1]))
}

fn next_random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn random_float(state: &mut u64, exponent_field: u32) -> f32 {
    let random = next_random(state);
    let sign = ((random >> 63) as u32) << 31;
    f32::from_bits(sign | (exponent_field << 23) | ((random as u32) & 0x7f_ffff))
}

fn assert_copy<T: Copy>() {}

#[test]
fn numeric_cores_are_copy_and_own_no_strings() {
    assert_copy::<ParameterSpec>();
    assert_copy::<Curve>();
    assert_copy::<Normalized>();
}

#[test]
fn invalid_numeric_cores_return_specific_errors() {
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            make(value, 10.0, 5.0, Curve::Linear),
            Err(ParameterError::NonFinite)
        );
        assert_eq!(
            make(0.0, value, 5.0, Curve::Linear),
            Err(ParameterError::NonFinite)
        );
        assert_eq!(
            make(0.0, 10.0, value, Curve::Linear),
            Err(ParameterError::NonFinite)
        );
    }
    for (min, max) in [(1.0, 1.0), (2.0, 1.0)] {
        assert_eq!(
            make(min, max, min, Curve::Linear),
            Err(ParameterError::InvalidRange)
        );
    }
    for default in [-1.0, 11.0, -f32::from_bits(1), next_float(10.0)] {
        assert_eq!(
            make(0.0, 10.0, default, Curve::Linear),
            Err(ParameterError::InvalidDefault),
            "{default:e}"
        );
    }
    for min in [-1.0, 0.0, -f32::MIN_POSITIVE] {
        assert_eq!(
            make(min, 10.0, 1.0, Curve::Exponential),
            Err(ParameterError::InvalidCurve)
        );
    }
    for levels in [0, 1] {
        assert_eq!(
            make(0.0, 1.0, 0.0, Curve::Stepped { levels }),
            Err(ParameterError::InvalidCurve)
        );
    }
    assert_eq!(
        make(0.0, 2.0, 0.5, Curve::Stepped { levels: 3 }),
        Err(ParameterError::InvalidDefault)
    );
}

#[test]
fn accessors_report_the_declared_numbers_curve_and_modulatability() {
    let modulatable = ParameterSpec::new(-3.0, 9.0, 1.0, Curve::Linear, true).unwrap();
    let fixed = ParameterSpec::new(2.0, 8.0, 4.0, Curve::Exponential, false).unwrap();
    let stepped = ParameterSpec::new(0.0, 4.0, 4.0, Curve::Stepped { levels: 5 }, false).unwrap();
    assert_eq!(
        (
            modulatable.min(),
            modulatable.max(),
            modulatable.default_value()
        ),
        (-3.0, 9.0, 1.0)
    );
    assert_eq!(
        (fixed.min(), fixed.max(), fixed.default_value()),
        (2.0, 8.0, 4.0)
    );
    assert_eq!(modulatable.curve(), Curve::Linear);
    assert_eq!(fixed.curve(), Curve::Exponential);
    assert_eq!(stepped.curve(), Curve::Stepped { levels: 5 });
    assert!(modulatable.is_modulatable());
    assert!(!fixed.is_modulatable());
    assert!(!stepped.is_modulatable());
    near(modulatable.default_normalized().value(), 1.0 / 3.0, 1e-7);
    assert_eq!(stepped.default_normalized(), Normalized::ONE);
}

#[test]
fn negative_zero_endpoints_and_defaults_become_positive_zero() {
    let from_zero = spec(Curve::Linear, -0.0, 1.0, -0.0);
    assert_eq!(from_zero.min().to_bits(), 0.0f32.to_bits());
    assert_eq!(from_zero.default_value().to_bits(), 0.0f32.to_bits());
    assert_eq!(
        from_zero.denormalize(Normalized::ZERO).to_bits(),
        0.0f32.to_bits()
    );
    let to_zero = spec(Curve::Linear, -1.0, -0.0, -0.0);
    assert_eq!(to_zero.max().to_bits(), 0.0f32.to_bits());
    assert_eq!(
        to_zero.denormalize(Normalized::ONE).to_bits(),
        0.0f32.to_bits()
    );
}

#[test]
fn linear_values_have_exact_endpoints_midpoint_and_clamp_outside_the_range() {
    let p = spec(Curve::Linear, -60.0, 12.0, -6.0);
    for (value, expected) in [
        (-60.0, 0.0),
        (-24.0, 0.5),
        (12.0, 1.0),
        (-100.0, 0.0),
        (100.0, 1.0),
        (f32::MAX, 1.0),
        (f32::MIN, 0.0),
    ] {
        let n = p.normalize(value).unwrap();
        assert_eq!(n.value(), expected);
        assert_eq!(p.denormalize(n), value.clamp(-60.0, 12.0));
    }
    assert_eq!(p.denormalize(normalized(0.25)), -42.0);
    assert_eq!(p.denormalize(normalized(0.75)), -6.0);
    assert_eq!(p.default_value(), -6.0);
    assert_eq!(p.denormalize(p.default_normalized()), -6.0);
    for index in 0..=1000 {
        let n = index as f32 / 1000.0;
        near(
            p.normalize(p.denormalize(normalized(n))).unwrap().value(),
            n,
            1e-7,
        );
    }
}

#[test]
fn exponential_midpoint_is_geometric_and_equal_ratios_are_equal_steps() {
    let p = spec(Curve::Exponential, 20.0, 20_000.0, 200.0);
    near(p.denormalize(normalized(0.5)), 632.455_5, 0.001);
    near(p.normalize(200.0).unwrap().value(), 1.0 / 3.0, 1e-7);
    assert_eq!(p.normalize(-1.0).unwrap().value(), 0.0);
    assert_eq!(p.normalize(1e9).unwrap().value(), 1.0);
    let cutoff = spec(Curve::Exponential, 20.0, 20_480.0, 640.0);
    assert_eq!(cutoff.denormalize(Normalized::ZERO), 20.0);
    assert_eq!(cutoff.denormalize(Normalized::ONE), 20_480.0);
    assert_eq!(cutoff.denormalize(normalized(0.5)), 640.0);
    near(cutoff.default_normalized().value(), 0.5, 1e-7);
    for octave in 0..=10 {
        near(
            cutoff.denormalize(normalized(octave as f32 / 10.0)),
            20.0 * 2f32.powi(octave),
            0.01,
        );
    }
    for index in 0..=1000 {
        let n = index as f32 / 1000.0;
        near(
            cutoff
                .normalize(cutoff.denormalize(normalized(n)))
                .unwrap()
                .value(),
            n,
            5e-8,
        );
    }
}

#[test]
fn exponential_midpoints_are_exact_at_f32_precision() {
    for (min, max, middle) in [
        (1.0, 1e6, 1_000.0),
        (20.0, 20_480.0, 640.0),
        (1e-3, 1e3, 1.0),
    ] {
        let p = spec(Curve::Exponential, min, max, min);
        assert_eq!(p.denormalize(normalized(0.5)), middle, "{min}..={max}");
        assert_eq!(p.normalize(middle).unwrap().value(), 0.5, "{min}..={max}");
    }
}

#[test]
fn stepped_values_snap_and_halfway_values_round_up() {
    let p = spec(Curve::Stepped { levels: 5 }, -2.0, 2.0, 0.0);
    assert_eq!(p.denormalize(normalized(0.0)), -2.0);
    assert_eq!(p.denormalize(normalized(0.124)), -2.0);
    assert_eq!(p.denormalize(normalized(0.125)), -1.0);
    assert_eq!(p.denormalize(normalized(0.375)), 0.0);
    assert_eq!(p.denormalize(normalized(0.875)), 2.0);
    assert_eq!(p.normalize(-1.5).unwrap().value(), 0.25);
    assert_eq!(p.normalize(-1.51).unwrap().value(), 0.0);
    for value in [-2.0, -1.0, 0.0, 1.0, 2.0] {
        assert_eq!(p.denormalize(p.normalize(value).unwrap()), value);
    }
    assert_eq!(p.normalize(-1.49).unwrap().value(), 0.25);
    assert_eq!(p.default_normalized().value(), 0.5);
}

#[test]
fn actual_value_midpoints_round_up_before_normalized_precision_is_reduced() {
    for levels in [4u16, 6, 7, 8, 12, 14] {
        let p = spec(Curve::Stepped { levels }, 0.0, f32::from(levels - 1), 0.0);
        for index in 0..levels - 1 {
            let value = f32::from(index) + 0.5;
            let at = |actual: f32| p.denormalize(p.normalize(actual).unwrap());
            assert_eq!(
                at(value),
                f32::from(index + 1),
                "{levels} levels at {value}"
            );
            assert_eq!(at(previous_float(value)), f32::from(index));
            assert_eq!(at(next_float(value)), f32::from(index + 1));
        }
    }
}

#[test]
fn narrow_stepped_ranges_choose_the_nearest_representable_output() {
    let min = 1.0f32;
    let max = f32::from_bits(min.to_bits() + 5);
    let p = spec(Curve::Stepped { levels: 3 }, min, max, min);
    assert_eq!(
        p.denormalize(normalized(0.5)),
        f32::from_bits(min.to_bits() + 2)
    );
    for offset in 0..=5 {
        let input = f32::from_bits(min.to_bits() + offset);
        let expected_offset = match offset {
            0 => 0,
            1..=3 => 2,
            _ => 5,
        };
        assert_eq!(
            p.denormalize(p.normalize(input).unwrap()),
            f32::from_bits(min.to_bits() + expected_offset)
        );
    }
}

#[test]
fn stepped_curves_with_two_and_the_maximum_number_of_levels_work() {
    let two = spec(Curve::Stepped { levels: 2 }, -1.0, 1.0, 1.0);
    assert_eq!(two.default_normalized(), Normalized::ONE);
    assert_eq!(two.denormalize(normalized(0.49)), -1.0);
    assert_eq!(two.denormalize(normalized(0.5)), 1.0);
    assert_eq!(two.normalize(0.0).unwrap(), Normalized::ONE);
    let many = spec(Curve::Stepped { levels: u16::MAX }, 0.0, 65_534.0, 32_767.0);
    let mut previous = -1.0;
    for index in 0..=65_534u32 {
        let n = normalized(index as f32 / 65_534.0);
        let value = many.denormalize(n);
        assert_eq!(value, index as f32, "level {index}");
        assert!(value > previous);
        previous = value;
        assert_eq!(
            many.denormalize(many.normalize(index as f32).unwrap()),
            index as f32
        );
    }
}

#[test]
fn every_curve_is_monotonic_finite_and_inside_its_range_over_the_full_f32_dynamic_range() {
    let subnormal_low = f32::from_bits(1);
    let subnormal_high = f32::from_bits(100);
    for p in [
        spec(Curve::Linear, -f32::MAX, f32::MAX, 0.0),
        spec(Curve::Exponential, f32::MIN_POSITIVE, f32::MAX, 1.0),
        spec(
            Curve::Exponential,
            subnormal_low,
            subnormal_high,
            f32::from_bits(50),
        ),
        spec(Curve::Stepped { levels: 2 }, -f32::MAX, f32::MAX, -f32::MAX),
        spec(Curve::Stepped { levels: 5 }, -f32::MAX, f32::MAX, 0.0),
    ] {
        let mut previous = p.denormalize(Normalized::ZERO);
        assert_eq!(previous, p.min());
        assert_eq!(p.denormalize(Normalized::ONE), p.max());
        let mut probes: Vec<f32> = (0..=1000).map(|index| index as f32 / 1000.0).collect();
        probes.extend([previous_float(1.0), f32::MIN_POSITIVE, f32::from_bits(1)]);
        probes.sort_by(f32::total_cmp);
        for probe in probes {
            let n = normalized(probe);
            let value = p.denormalize(n);
            assert!(value.is_finite() && value >= previous, "{probe}: {value}");
            assert!((p.min()..=p.max()).contains(&value), "{probe}: {value}");
            previous = value;
            let back = p.normalize(value).unwrap();
            assert!((0.0..=1.0).contains(&back.value()));
            if let Curve::Stepped { .. } = p.curve() {
                assert_eq!(p.denormalize(back), value, "{probe}");
            } else {
                let tolerance = if value.is_subnormal() { 0.11 } else { 2e-7 };
                assert!(
                    (back.value() - probe).abs() <= tolerance,
                    "{value}: {back:?} vs {probe}"
                );
            }
        }
    }
}

#[test]
fn extreme_finite_ranges_never_overflow_during_mapping() {
    let linear = spec(Curve::Linear, -f32::MAX, f32::MAX, 0.0);
    assert_eq!(linear.denormalize(normalized(0.5)), 0.0);
    assert_eq!(linear.normalize(0.0).unwrap().value(), 0.5);
    let exponential = spec(Curve::Exponential, f32::from_bits(1), f32::MAX, 1.0);
    for index in 0..=1000 {
        let n = normalized(index as f32 / 1000.0);
        for p in [linear, exponential] {
            let value = p.denormalize(n);
            assert!(value.is_finite());
            assert!((p.min()..=p.max()).contains(&value));
            assert!(p.normalize(value).unwrap().value().is_finite());
        }
    }
    near(
        exponential.denormalize(exponential.normalize(1.0).unwrap()),
        1.0,
        1e-5,
    );
}

#[test]
fn declared_defaults_map_back_exactly() {
    for (min, max) in [(-60.0, 12.0), (-200.0, 1.0), (-48.0, 30.0), (-7.0, 100.0)] {
        let p = spec(Curve::Linear, min, max, 0.0);
        assert_eq!(p.denormalize(p.default_normalized()), 0.0, "{min}..={max}");
        assert_eq!(
            p.denormalize(p.normalize(0.0).unwrap()),
            0.0,
            "{min}..={max}"
        );
        assert_eq!(p.normalize(0.0).unwrap(), p.default_normalized());
    }
    let cutoff = spec(Curve::Exponential, 20.0, 20_480.0, 1_000.0);
    assert_eq!(cutoff.denormalize(cutoff.default_normalized()), 1_000.0);
    assert_eq!(
        cutoff.normalize(1_000.0).unwrap(),
        cutoff.default_normalized()
    );
}

#[test]
fn zero_defaults_are_exact_across_a_sweep_of_integer_ranges() {
    for min in -200..0 {
        for max in 1..=200 {
            let p = spec(Curve::Linear, min as f32, max as f32, 0.0);
            assert_eq!(p.denormalize(p.default_normalized()), 0.0, "{min}..={max}");
        }
    }
}

#[test]
fn stepped_levels_that_land_on_zero_are_exactly_zero() {
    for (min, max, levels, step) in [(-60.0, 50.0, 12u16, 10.0), (-30.0, 25.0, 12, 5.0)] {
        let p = spec(Curve::Stepped { levels }, min, max, 0.0);
        assert_eq!(p.denormalize(p.default_normalized()), 0.0);
        for index in 0..levels {
            let expected = min + step * f32::from(index);
            let n = normalized(f32::from(index) / f32::from(levels - 1));
            assert_eq!(p.denormalize(n), expected, "{min}..={max} level {index}");
            assert_eq!(p.denormalize(p.normalize(expected).unwrap()), expected);
        }
    }
}

#[test]
fn stepped_values_stay_inside_wide_ratio_ranges() {
    let just_below_one = previous_float(1.0);
    let two = spec(Curve::Stepped { levels: 2 }, -1e3, 1e-8, -1e3);
    assert_eq!(two.denormalize(normalized(just_below_one)), 1e-8);
    assert_eq!(two.denormalize(Normalized::ONE), 1e-8);
    let ten = spec(
        Curve::Stepped { levels: 10 },
        -6.804_733_8,
        -1.322_746_2e-16,
        -6.804_733_8,
    );
    assert_eq!(
        ten.denormalize(normalized(just_below_one)),
        -1.322_746_2e-16
    );
    for index in 0..=9u32 {
        let value = ten.denormalize(normalized(index as f32 / 9.0));
        assert!(
            (ten.min()..=ten.max()).contains(&value),
            "level {index}: {value:e}"
        );
    }
}

#[test]
fn stepped_nearest_level_survives_endpoints_of_very_different_magnitude() {
    let low = 3.408_897_3e18_f32;
    let high = 7.374_313_7e34_f32;
    let p = spec(Curve::Stepped { levels: 2 }, low, high, low);
    assert_eq!(p.normalize(high * 0.5).unwrap().value(), 0.0);
    assert_eq!(p.normalize(high * 0.75).unwrap().value(), 1.0);
}

#[test]
fn defaults_that_round_onto_an_endpoint_without_being_it_are_rejected() {
    for (min, max, default, curve) in [
        (0.0, 1e30, 1e-30, Curve::Linear),
        (-100.0, 1.0, 0.999_999_94, Curve::Linear),
        (1.0, 100.0, 99.999_99, Curve::Exponential),
    ] {
        assert_eq!(
            make(min, max, default, curve),
            Err(ParameterError::InvalidDefault),
            "{min}..={max} default {default}"
        );
    }
    for (min, max) in [(0.0, 1e30), (-100.0, 1.0)] {
        for default in [min, max] {
            let p = make(min, max, default, Curve::Linear).unwrap();
            assert_eq!(p.denormalize(p.default_normalized()), default);
            assert_eq!(p.denormalize(Normalized::ZERO), min);
            assert_eq!(p.denormalize(Normalized::ONE), max);
        }
    }
    let at_upper = make(0.0, 10.0, 10.0, Curve::Linear).unwrap();
    assert_eq!(at_upper.default_normalized(), Normalized::ONE);
    let at_lower = make(1.0, 10.0, 1.0, Curve::Exponential).unwrap();
    assert_eq!(at_lower.default_normalized(), Normalized::ZERO);
}

#[test]
fn stepped_levels_must_stay_distinct_up_to_the_last_interval() {
    let low = next_float(1.0);
    let high = next_float(low);
    assert_eq!(
        make(low, high, low, Curve::Stepped { levels: 3 }),
        Err(ParameterError::InvalidCurve)
    );
    assert_eq!(
        make(1.0, next_float(1.0), 1.0, Curve::Stepped { levels: 3 }),
        Err(ParameterError::InvalidCurve)
    );
    assert!(make(
        1.0,
        next_float(next_float(1.0)),
        1.0,
        Curve::Stepped { levels: 3 }
    )
    .is_ok());
}

#[test]
fn a_value_strictly_nearer_the_lower_level_is_never_rounded_into_a_tie() {
    let tiny = 1e-20f32;
    let negative_side = two_levels(-1.0, tiny);
    assert_eq!(pick(negative_side, -0.5), -1.0);
    assert_eq!(pick(negative_side, below(-0.5)), -1.0);
    assert_eq!(pick(negative_side, above(-0.5)), tiny);
    let positive_side = two_levels(tiny, 1.0);
    assert_eq!(pick(positive_side, 0.5), tiny);
    assert_eq!(pick(positive_side, below(0.5)), tiny);
    assert_eq!(pick(positive_side, above(0.5)), 1.0);
    let mirrored_negative = two_levels(-1.0, -tiny);
    assert_eq!(pick(mirrored_negative, -0.5), -tiny);
    assert_eq!(pick(mirrored_negative, below(-0.5)), -1.0);
    let mirrored_positive = two_levels(-tiny, 1.0);
    assert_eq!(pick(mirrored_positive, 0.5), 1.0);
    assert_eq!(pick(mirrored_positive, below(0.5)), -tiny);
}

#[test]
fn nearest_level_is_exact_between_the_largest_and_smallest_magnitudes() {
    let smallest = f32::from_bits(1);
    let half_max = f32::MAX / 2.0;
    let from_subnormal = two_levels(smallest, f32::MAX);
    assert_eq!(pick(from_subnormal, half_max), smallest);
    assert_eq!(pick(from_subnormal, below(half_max)), smallest);
    assert_eq!(pick(from_subnormal, above(half_max)), f32::MAX);
    let to_subnormal = two_levels(-f32::MAX, smallest);
    assert_eq!(pick(to_subnormal, -half_max), -f32::MAX);
    assert_eq!(pick(to_subnormal, below(-half_max)), -f32::MAX);
    assert_eq!(pick(to_subnormal, above(-half_max)), smallest);
    let below_zero = two_levels(-f32::MAX, -smallest);
    assert_eq!(pick(below_zero, -half_max), -smallest);
    assert_eq!(pick(below_zero, below(-half_max)), -f32::MAX);
}

#[test]
fn exact_ties_go_to_the_upper_level_at_every_scale() {
    let symmetric = two_levels(-f32::MAX, f32::MAX);
    assert_eq!(pick(symmetric, 0.0), f32::MAX);
    assert_eq!(pick(symmetric, -0.0), f32::MAX);
    assert_eq!(pick(symmetric, below(0.0)), -f32::MAX);
    assert_eq!(pick(symmetric, above(0.0)), f32::MAX);
    let three = spec(Curve::Stepped { levels: 3 }, -f32::MAX, f32::MAX, 0.0);
    assert_eq!(pick(three, -f32::MAX / 2.0), 0.0);
    assert_eq!(pick(three, below(-f32::MAX / 2.0)), -f32::MAX);
    assert_eq!(pick(three, f32::MAX / 2.0), f32::MAX);
    assert_eq!(pick(three, below(f32::MAX / 2.0)), 0.0);
    let subnormal = two_levels(0.0, f32::from_bits(2));
    assert_eq!(pick(subnormal, f32::from_bits(1)), f32::from_bits(2));
    let ordinary = two_levels(3.0, 5.0);
    assert_eq!(pick(ordinary, 4.0), 5.0);
    assert_eq!(pick(ordinary, below(4.0)), 3.0);
    assert_eq!(pick(ordinary, above(4.0)), 5.0);
}

#[test]
fn nearest_level_agrees_with_exact_integer_arithmetic_for_wide_two_level_ranges() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut checked = 0;
    for _ in 0..20_000 {
        let anchor = 1 + (next_random(&mut state) % 150) as u32;
        let subnormal = anchor < 60 && next_random(&mut state) % 8 == 0;
        let gap = (next_random(&mut state) % if subnormal { 40 } else { 91 }) as u32;
        let first = random_float(&mut state, anchor + gap);
        let second = random_float(&mut state, if subnormal { 0 } else { anchor });
        let (min, max) = if first < second {
            (first, second)
        } else {
            (second, first)
        };
        if min == max {
            continue;
        }
        let p = two_levels(min, max);
        let midpoint = ((f64::from(min) + f64::from(max)) / 2.0) as f32;
        let mut candidate = below(below(midpoint));
        for _ in 0..5 {
            if candidate > min && candidate < max {
                if let Some(lower) = is_nearer_to_lower(min, max, candidate) {
                    let expected = if lower { min } else { max };
                    assert_eq!(
                        pick(p, candidate),
                        expected,
                        "{min:e}..={max:e} at {candidate:e}"
                    );
                    checked += 1;
                }
            }
            candidate = above(candidate);
        }
    }
    assert!(checked > 40_000, "{checked}");
}

#[test]
fn normalize_rejects_non_finite_values_and_clamps_finite_ones_for_every_curve() {
    for p in [
        spec(Curve::Linear, 1.0, 9.0, 3.0),
        spec(Curve::Exponential, 1.0, 9.0, 3.0),
        spec(Curve::Stepped { levels: 5 }, 1.0, 9.0, 3.0),
    ] {
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(p.normalize(invalid), Err(ParameterError::NonFinite));
        }
        assert_eq!(p.normalize(f32::MIN).unwrap(), Normalized::ZERO);
        assert_eq!(p.normalize(-0.0).unwrap(), Normalized::ZERO);
        assert_eq!(p.normalize(1.0).unwrap(), Normalized::ZERO);
        assert_eq!(p.normalize(9.0).unwrap(), Normalized::ONE);
        assert_eq!(p.normalize(f32::MAX).unwrap(), Normalized::ONE);
        assert_eq!(p.denormalize(p.normalize(3.0).unwrap()), 3.0);
    }
}
