/// Returns finite positive rates unchanged and 48 kHz for anything else.
pub fn validated(rate: f32) -> f32 {
    if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        48_000.0
    }
}
