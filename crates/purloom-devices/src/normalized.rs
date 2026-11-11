use crate::ParameterError;

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Normalized(f32);

impl Normalized {
    pub const ZERO: Self = Self(0.0);
    pub const ONE: Self = Self(1.0);

    /// Rejects non-finite values; finite values clamp to 0..=1 and -0.0 becomes 0.0.
    pub fn new(value: f32) -> Result<Self, ParameterError> {
        if !value.is_finite() {
            return Err(ParameterError::NonFinite);
        }
        Ok(Self::from_f64(f64::from(value)))
    }

    pub fn value(self) -> f32 {
        self.0
    }

    pub(crate) fn from_f64(value: f64) -> Self {
        Self(if value > 1.0 {
            1.0
        } else if value > 0.0 {
            value as f32
        } else {
            0.0
        })
    }
}
