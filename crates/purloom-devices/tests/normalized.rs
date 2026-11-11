use purloom_devices::{Normalized, ParameterError};

#[test]
fn finite_inputs_clamp_and_non_finite_inputs_are_errors() {
    for (input, expected) in [
        (0.0, 0.0),
        (1.0, 1.0),
        (0.25, 0.25),
        (-2.0, 0.0),
        (2.0, 1.0),
        (f32::MAX, 1.0),
        (f32::MIN, 0.0),
        (f32::MIN_POSITIVE, f32::MIN_POSITIVE),
        (f32::from_bits(1), f32::from_bits(1)),
        (1.000_000_1, 1.0),
        (0.999_999_94, 0.999_999_94),
    ] {
        assert_eq!(
            Normalized::new(input).unwrap().value(),
            expected,
            "{input:e}"
        );
    }
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(Normalized::new(invalid), Err(ParameterError::NonFinite));
    }
}

#[test]
fn negative_zero_and_tiny_negative_values_become_positive_zero() {
    for input in [
        -0.0f32,
        -f32::MIN_POSITIVE,
        -1e-30,
        f32::from_bits(0x8000_0001),
    ] {
        let normalized = Normalized::new(input).unwrap();
        assert_eq!(normalized.value().to_bits(), 0.0f32.to_bits(), "{input:e}");
        assert_eq!(normalized, Normalized::ZERO);
    }
}

#[test]
fn constants_are_the_endpoints_and_values_copy() {
    assert_eq!(Normalized::ZERO.value().to_bits(), 0.0f32.to_bits());
    assert_eq!(Normalized::ONE.value(), 1.0);
    assert!(Normalized::ZERO < Normalized::ONE);
    let original = Normalized::new(0.5).unwrap();
    let copy = original;
    assert_eq!(original, copy);
    assert_eq!(Normalized::new(1.0), Ok(Normalized::ONE));
}
