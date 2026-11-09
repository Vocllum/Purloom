use purloom_devices::{Curve, Modulation, Normalized, Param, ParameterError, ParameterSpec};

fn spec(curve: Curve, min: f32, max: f32, default: f32, modulatable: bool) -> ParameterSpec {
    ParameterSpec::new(min, max, default, curve, modulatable).unwrap()
}

fn gain(modulatable: bool) -> ParameterSpec {
    spec(Curve::Linear, -60.0, 12.0, 0.0, modulatable)
}

fn mode() -> ParameterSpec {
    spec(Curve::Stepped { levels: 5 }, -2.0, 2.0, 0.0, true)
}

fn cutoff() -> ParameterSpec {
    spec(Curve::Exponential, 20.0, 20_480.0, 640.0, true)
}

fn normalized(value: f32) -> Normalized {
    Normalized::new(value).unwrap()
}

fn route(source: f32, amount: f32) -> Modulation {
    Modulation { source, amount }
}

fn near(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected} (tolerance {tolerance})"
    );
}

fn assert_copy<T: Copy>() {}

#[test]
fn params_and_routes_are_plain_copies_of_numbers() {
    assert_copy::<Param>();
    assert_copy::<Modulation>();
    let original = Param::new(gain(true));
    let mut copy = original;
    copy.try_set_normalized(1.0).unwrap();
    assert_eq!(original.value(), 0.0);
    assert_eq!(copy.value(), 12.0);
}

#[test]
fn new_params_start_at_the_exact_default_and_reset_returns_to_it() {
    for spec in [gain(true), mode(), cutoff()] {
        let mut param = Param::new(spec);
        assert_eq!(param.spec(), spec);
        assert_eq!(param.value(), spec.default_value());
        assert_eq!(param.normalized(), spec.default_normalized());
        param.try_set_normalized(1.0).unwrap();
        assert_ne!(param.value(), spec.default_value());
        param.reset();
        assert_eq!(param.value(), spec.default_value());
        assert_eq!(param.normalized(), spec.default_normalized());
    }
}

#[test]
fn typed_writes_snap_stepped_bases_and_leave_continuous_bases_alone() {
    let mut stepped = Param::new(mode());
    stepped.set_normalized(normalized(0.61));
    assert_eq!(stepped.normalized().value(), 0.5);
    assert_eq!(stepped.value(), 0.0);
    stepped.set_normalized(normalized(0.63));
    assert_eq!(stepped.normalized().value(), 0.75);
    assert_eq!(stepped.value(), 1.0);
    stepped.set_normalized(normalized(0.125));
    assert_eq!(stepped.normalized().value(), 0.25);
    let mut continuous = Param::new(gain(true));
    continuous.set_normalized(normalized(0.123_456_79));
    assert_eq!(continuous.normalized().value(), 0.123_456_79);
}

#[test]
fn raw_writes_reject_non_finite_input_and_keep_the_previous_base() {
    for spec in [gain(true), mode(), cutoff()] {
        let mut param = Param::new(spec);
        param.try_set_normalized(0.75).unwrap();
        let before = param;
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                param.try_set_normalized(invalid),
                Err(ParameterError::NonFinite)
            );
            assert_eq!(param, before);
            assert_eq!(param.set_value(invalid), Err(ParameterError::NonFinite));
            assert_eq!(param, before);
        }
    }
}

#[test]
fn finite_raw_writes_clamp_to_the_range() {
    let mut param = Param::new(gain(true));
    param.try_set_normalized(7.0).unwrap();
    assert_eq!(param.normalized(), Normalized::ONE);
    assert_eq!(param.value(), 12.0);
    param.try_set_normalized(-7.0).unwrap();
    assert_eq!(param.normalized(), Normalized::ZERO);
    assert_eq!(param.value(), -60.0);
    param.try_set_normalized(-0.0).unwrap();
    assert_eq!(param.normalized().value().to_bits(), 0.0f32.to_bits());
    param.set_value(1e9).unwrap();
    assert_eq!(param.value(), 12.0);
    param.set_value(-1e9).unwrap();
    assert_eq!(param.value(), -60.0);
    param.set_value(f32::MAX).unwrap();
    assert_eq!(param.normalized(), Normalized::ONE);
}

#[test]
fn actual_value_writes_pick_the_strictly_nearer_level_when_endpoints_differ_hugely_in_magnitude() {
    let tiny = 1e-20f32;
    let mut negative_side = Param::new(spec(Curve::Stepped { levels: 2 }, -1.0, tiny, -1.0, true));
    negative_side.set_value(-0.5).unwrap();
    assert_eq!(negative_side.value(), -1.0);
    let mut positive_side = Param::new(spec(Curve::Stepped { levels: 2 }, tiny, 1.0, tiny, true));
    positive_side.set_value(0.5).unwrap();
    assert_eq!(positive_side.value(), tiny);
}

#[test]
fn actual_value_writes_snap_stepped_values_and_keep_defaults_and_levels_exact() {
    let mut stepped = Param::new(mode());
    stepped.set_value(-1.49).unwrap();
    assert_eq!(stepped.value(), -1.0);
    stepped.set_value(0.5).unwrap();
    assert_eq!(stepped.value(), 1.0);
    for level in [-2.0, -1.0, 0.0, 1.0, 2.0] {
        stepped.set_value(level).unwrap();
        assert_eq!(stepped.value(), level);
    }
    let mut continuous = Param::new(gain(true));
    continuous.set_value(-24.0).unwrap();
    assert_eq!(continuous.value(), -24.0);
    continuous.set_value(-17.3).unwrap();
    near(continuous.value(), -17.3, 2e-6);
    continuous.set_value(0.0).unwrap();
    assert_eq!(continuous.value(), 0.0);
    assert_eq!(
        continuous.normalized(),
        continuous.spec().default_normalized()
    );
}

#[test]
fn routes_sum_before_the_final_clamp_and_leave_the_base_unchanged() {
    let mut param = Param::new(gain(true));
    param.try_set_normalized(0.5).unwrap();
    let routes = [route(1.0, 0.8), route(-1.0, 0.8)];
    assert_eq!(param.effective_normalized(&routes).value(), 0.5);
    assert_eq!(
        param.effective_normalized(&[routes[1], routes[0]]).value(),
        0.5
    );
    assert_eq!(param.normalized().value(), 0.5);
    assert_eq!(param.effective_normalized(&[routes[0]]), Normalized::ONE);
    assert_eq!(param.effective_normalized(&[routes[1]]), Normalized::ZERO);
    let routes = [route(0.5, 0.25), route(1.0, -0.25)];
    assert_eq!(param.effective_normalized(&routes).value(), 0.375);
    assert_eq!(param.effective_value(&routes), -33.0);
}

#[test]
fn the_final_clamp_applies_once_to_the_exact_sum_not_to_each_step() {
    let mut param = Param::new(gain(true));
    param.try_set_normalized(0.5).unwrap();
    let up_up_down = [route(1.0, 1.0), route(1.0, 1.0), route(-1.0, 1.0)];
    assert_eq!(param.effective_normalized(&up_up_down), Normalized::ONE);
    let down_down_up = [route(-1.0, 1.0), route(-1.0, 1.0), route(1.0, 1.0)];
    assert_eq!(param.effective_normalized(&down_down_up), Normalized::ZERO);
}

#[test]
fn non_finite_routes_are_ignored_whole_and_finite_terms_clamp_to_unit_range() {
    let mut param = Param::new(gain(true));
    param.try_set_normalized(0.5).unwrap();
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            param.effective_normalized(&[route(invalid, 0.5)]).value(),
            0.5
        );
        assert_eq!(
            param.effective_normalized(&[route(0.5, invalid)]).value(),
            0.5
        );
        assert_eq!(
            param
                .effective_normalized(&[route(invalid, 1.0), route(0.5, 0.5)])
                .value(),
            0.75
        );
    }
    assert_eq!(
        param.effective_normalized(&[route(3.0, -3.0)]),
        Normalized::ZERO
    );
    assert_eq!(
        param.effective_normalized(&[route(-3.0, -3.0)]),
        Normalized::ONE
    );
    for route in [route(3.0, 0.1), route(0.1, 3.0), route(-0.1, -3.0)] {
        near(param.effective_normalized(&[route]).value(), 0.6, 1e-6);
    }
}

#[test]
fn zero_contributions_leave_the_base_bit_for_bit() {
    for spec in [gain(true), mode(), cutoff()] {
        let mut param = Param::new(spec);
        for base in [0.0, 0.1, 0.3, 0.5, 0.999_999_94, 1.0] {
            param.try_set_normalized(base).unwrap();
            let expected = param.normalized();
            assert_eq!(param.effective_normalized(&[]), expected);
            let zeros = [
                route(0.0, 1.0),
                route(1.0, 0.0),
                route(-0.0, -0.0),
                route(1.0, -0.0),
            ];
            assert_eq!(param.effective_normalized(&zeros), expected);
            assert_eq!(param.effective_value(&zeros), param.value());
            assert_eq!(param.effective_value(&[]), param.value());
        }
    }
    let mut at_zero = Param::new(gain(true));
    at_zero.try_set_normalized(0.0).unwrap();
    let effective = at_zero.effective_normalized(&[route(-0.0, 1.0)]);
    assert_eq!(effective.value().to_bits(), 0.0f32.to_bits());
}

#[test]
fn non_modulatable_params_return_the_base_for_any_routes() {
    let mut param = Param::new(gain(false));
    param.try_set_normalized(0.5).unwrap();
    let routes = [route(1.0, 0.25), route(f32::NAN, 1.0), route(0.5, 0.5)];
    assert_eq!(param.effective_normalized(&routes).value(), 0.5);
    assert_eq!(param.effective_value(&routes), -24.0);
    let modulated = Param::new(gain(true));
    assert_eq!(modulated.effective_value(&routes), 12.0);
}

#[test]
fn routes_accumulate_in_slice_order() {
    let mut param = Param::new(spec(Curve::Linear, 0.0, 1.0, 0.5, true));
    param.try_set_normalized(0.5).unwrap();
    let forward = [
        route(1.0, 1.0),
        route(2f32.powi(-53), 1.0),
        route(-1.0, 1.0),
        route(2f32.powi(-25), 1.0),
    ];
    let mut backward = forward;
    backward.reverse();
    assert_eq!(param.effective_normalized(&forward).value(), 0.5);
    assert_eq!(
        param.effective_normalized(&backward).value(),
        0.5 + 2f32.powi(-24)
    );
}

#[test]
fn routes_map_through_the_curve_only_after_the_final_clamp() {
    let frequency = Param::new(cutoff());
    near(frequency.effective_value(&[route(1.0, 0.1)]), 1280.0, 0.01);
    let stepped = Param::new(mode());
    assert_eq!(stepped.normalized().value(), 0.5);
    assert_eq!(
        stepped.effective_normalized(&[route(1.0, 0.2)]).value(),
        0.7
    );
    assert_eq!(stepped.effective_value(&[route(1.0, 0.2)]), 1.0);
    assert_eq!(
        stepped.effective_value(&[route(1.0, 0.1), route(1.0, 0.1)]),
        1.0
    );
    assert_eq!(stepped.effective_value(&[route(1.0, 0.05); 4]), 1.0);
    assert_eq!(stepped.effective_value(&[route(1.0, 0.04)]), 0.0);
}

#[test]
fn long_route_lists_accumulate_in_f64() {
    let param = Param::new(spec(Curve::Linear, 0.0, 1.0, 0.5, true));
    let routes = vec![route(1.0, 1e-8); 100_000];
    near(param.effective_normalized(&routes).value(), 0.501, 1e-6);
}

#[test]
fn random_route_lists_match_a_plain_f64_model_and_stay_in_range() {
    struct Rng(u64);
    impl Rng {
        fn bits(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn unit(&mut self) -> f32 {
            (self.bits() >> 40) as f32 / (1u64 << 24) as f32
        }

        fn signal(&mut self) -> f32 {
            match self.bits() % 23 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => f32::NEG_INFINITY,
                _ => self.unit() * 6.0 - 3.0,
            }
        }
    }
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for spec in [gain(true), mode(), cutoff()] {
        let mut param = Param::new(spec);
        for _ in 0..5_000 {
            param.try_set_normalized(rng.unit()).unwrap();
            let count = rng.bits() % 6;
            let routes: Vec<Modulation> = (0..count)
                .map(|_| route(rng.signal(), rng.signal()))
                .collect();
            let mut sum = f64::from(param.normalized().value());
            for route in &routes {
                if route.source.is_finite() && route.amount.is_finite() {
                    sum += f64::from(route.source.clamp(-1.0, 1.0))
                        * f64::from(route.amount.clamp(-1.0, 1.0));
                }
            }
            let expected = Normalized::new(sum.clamp(0.0, 1.0) as f32).unwrap();
            let effective = param.effective_normalized(&routes);
            assert_eq!(effective, expected);
            let value = param.effective_value(&routes);
            assert!(value.is_finite() && (spec.min()..=spec.max()).contains(&value));
            assert_eq!(value, spec.denormalize(expected));
        }
    }
}
