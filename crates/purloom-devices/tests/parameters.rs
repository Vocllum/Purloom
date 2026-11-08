use purloom_devices::{Curve, Normalized, ParameterError, ParameterId, ParameterSpec, Unit};

fn spec(curve: Curve, min: f32, max: f32, default: f32) -> ParameterSpec {
    ParameterSpec::new(
        ParameterId::new("filter.cutoff").unwrap(),
        min,
        max,
        default,
        Unit::Hertz,
        curve,
        true,
    )
    .unwrap()
}

#[test]
fn identifiers_are_stable_ascii_names_not_display_labels() {
    for valid in ["gain", "filter.cutoff", "osc_2.pitch", "env-1.attack"] {
        assert_eq!(ParameterId::new(valid).unwrap().as_str(), valid);
    }
    for invalid in ["", "cutoff freq", "截止", "a/b", "a\0b"] {
        assert_eq!(ParameterId::new(invalid), Err(ParameterError::InvalidId));
    }
    assert_eq!(ParameterId::new("gain"), ParameterId::new("gain"));
    assert_ne!(ParameterId::new("gain"), ParameterId::new("Gain"));
}

#[test]
fn normalized_values_clamp_finite_inputs_and_reject_nonfinite_values() {
    assert_eq!(Normalized::new(-2.0).unwrap().value(), 0.0);
    assert_eq!(Normalized::new(2.0).unwrap().value(), 1.0);
    assert_eq!(Normalized::new(0.25).unwrap().value(), 0.25);
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(Normalized::new(invalid), Err(ParameterError::NonFinite));
    }
}

#[test]
fn invalid_descriptors_are_rejected_before_processing() {
    let id = ParameterId::new("test").unwrap();
    let make = |min, max, default, curve| {
        ParameterSpec::new(id, min, max, default, Unit::Unitless, curve, false)
    };
    for (min, max) in [(1.0, 1.0), (2.0, 1.0)] {
        assert_eq!(
            make(min, max, min, Curve::Linear),
            Err(ParameterError::InvalidRange)
        );
    }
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
    for default in [-1.0, 11.0] {
        assert_eq!(
            make(0.0, 10.0, default, Curve::Linear),
            Err(ParameterError::InvalidDefault)
        );
    }
    for min in [-1.0, 0.0] {
        assert_eq!(
            make(min, 10.0, 1.0, Curve::Logarithmic),
            Err(ParameterError::InvalidLogRange)
        );
    }
}

#[test]
fn linear_values_have_exact_endpoints_and_expected_midpoint() {
    let p = spec(Curve::Linear, -60.0, 12.0, -6.0);
    for (value, expected) in [
        (-60.0, 0.0),
        (-24.0, 0.5),
        (12.0, 1.0),
        (-100.0, 0.0),
        (100.0, 1.0),
    ] {
        let n = p.normalize(value).unwrap();
        assert_eq!(n.value(), expected);
        assert_eq!(p.denormalize(n), value.clamp(-60.0, 12.0));
    }
    assert_eq!(p.id().as_str(), "filter.cutoff");
    assert_eq!(p.unit(), Unit::Hertz);
    assert!(p.is_modulatable());
    assert_eq!(p.default_value(), -6.0);
    assert_eq!(p.denormalize(p.default_normalized()), -6.0);
}

#[test]
fn logarithmic_midpoint_is_geometric_not_arithmetic() {
    let p = spec(Curve::Logarithmic, 20.0, 20_000.0, 200.0);
    let actual = p.denormalize(Normalized::new(0.5).unwrap());
    assert!((actual - 632.4555).abs() < 0.001, "{actual}");
    assert!((p.normalize(200.0).unwrap().value() - 1.0 / 3.0).abs() < 1e-6);
    assert_eq!(p.normalize(-1.0).unwrap().value(), 0.0);
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(p.normalize(invalid), Err(ParameterError::NonFinite));
    }
}

#[test]
fn both_curves_are_monotonic_and_round_trip_at_full_f32_dynamic_range() {
    for p in [
        spec(Curve::Linear, -f32::MAX, f32::MAX, 0.0),
        spec(Curve::Logarithmic, f32::MIN_POSITIVE, f32::MAX, 1.0),
        spec(
            Curve::Logarithmic,
            f32::from_bits(1),
            f32::from_bits(100),
            f32::from_bits(50),
        ),
    ] {
        let mut previous = p.denormalize(Normalized::new(0.0).unwrap());
        for i in 0..=1000 {
            let n = Normalized::new(i as f32 / 1000.0).unwrap();
            let value = p.denormalize(n);
            assert!(value.is_finite() && value >= previous);
            let back = p.normalize(value).unwrap().value();
            let tolerance = if value.is_subnormal() { 0.11 } else { 2e-6 };
            assert!(
                (back - n.value()).abs() < tolerance,
                "{value}: {back} vs {}",
                n.value()
            );
            previous = value;
        }
    }
}
