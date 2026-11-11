/// Returns finite positive rates unchanged and 48 kHz for anything else.
pub fn validated(rate: f32) -> f32 {
    if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        48_000.0
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn positive_finite_rates_are_not_clamped() {
        for rate in [
            f32::MIN_POSITIVE,
            0.5,
            1.0,
            32.0,
            44_100.0,
            48_000.0,
            192_000.0,
            f32::MAX,
        ] {
            assert_eq!(super::validated(rate), rate);
        }
    }
}
