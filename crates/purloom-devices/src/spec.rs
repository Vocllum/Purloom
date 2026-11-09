use crate::{Normalized, ParameterError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    Linear,
    Exponential,
    Stepped { levels: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParameterSpec {
    min: f32,
    max: f32,
    default: f32,
    default_normalized: Normalized,
    curve: Curve,
    modulatable: bool,
    ln_min: f64,
    ln_max: f64,
}

fn canonical_zero(value: f32) -> f32 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let virtual_b = sum - a;
    let error = (a - (sum - virtual_b)) + (b - virtual_b);
    (sum, error)
}

impl ParameterSpec {
    /// A default must map back exactly: stepped defaults are levels, and no default rounds onto an endpoint it differs from.
    pub fn new(
        min: f32,
        max: f32,
        default: f32,
        curve: Curve,
        modulatable: bool,
    ) -> Result<Self, ParameterError> {
        if !min.is_finite() || !max.is_finite() || !default.is_finite() {
            return Err(ParameterError::NonFinite);
        }
        let (min, max, default) = (
            canonical_zero(min),
            canonical_zero(max),
            canonical_zero(default),
        );
        if min >= max {
            return Err(ParameterError::InvalidRange);
        }
        if !(min..=max).contains(&default) {
            return Err(ParameterError::InvalidDefault);
        }
        match curve {
            Curve::Exponential if min <= 0.0 => return Err(ParameterError::InvalidCurve),
            Curve::Stepped { levels } if levels < 2 => return Err(ParameterError::InvalidCurve),
            _ => {}
        }
        let (ln_min, ln_max) = if curve == Curve::Exponential {
            (f64::from(min).ln(), f64::from(max).ln())
        } else {
            (0.0, 0.0)
        };
        let mut spec = Self {
            min,
            max,
            default,
            default_normalized: Normalized::ZERO,
            curve,
            modulatable,
            ln_min,
            ln_max,
        };
        if let Curve::Stepped { levels } = curve {
            let intervals = u32::from(levels - 1);
            let mut previous = min;
            for index in 1..=intervals {
                let value = spec.level_value(index, intervals);
                if value <= previous {
                    return Err(ParameterError::InvalidCurve);
                }
                previous = value;
            }
        }
        spec.default_normalized = spec.normalize_finite(default);
        let on_wrong_endpoint = (spec.default_normalized == Normalized::ZERO && default != min)
            || (spec.default_normalized == Normalized::ONE && default != max);
        let off_level =
            matches!(curve, Curve::Stepped { .. }) && spec.map(spec.default_normalized) != default;
        if on_wrong_endpoint || off_level {
            return Err(ParameterError::InvalidDefault);
        }
        Ok(spec)
    }

    pub fn min(self) -> f32 {
        self.min
    }

    pub fn max(self) -> f32 {
        self.max
    }

    pub fn curve(self) -> Curve {
        self.curve
    }

    pub fn default_value(self) -> f32 {
        self.default
    }

    pub fn default_normalized(self) -> Normalized {
        self.default_normalized
    }

    pub fn is_modulatable(self) -> bool {
        self.modulatable
    }

    /// Rejects non-finite values; stepped curves choose the nearest level, with exact ties going to the upper one.
    pub fn normalize(self, value: f32) -> Result<Normalized, ParameterError> {
        if !value.is_finite() {
            return Err(ParameterError::NonFinite);
        }
        Ok(self.normalize_finite(value))
    }

    pub fn denormalize(self, normalized: Normalized) -> f32 {
        if normalized == self.default_normalized {
            return self.default;
        }
        self.map(normalized)
    }

    pub(crate) fn quantize(self, normalized: Normalized) -> Normalized {
        match self.curve {
            Curve::Stepped { levels } => {
                let intervals = f64::from(levels - 1);
                Normalized::from_f64(
                    (f64::from(normalized.value()) * intervals).round() / intervals,
                )
            }
            Curve::Linear | Curve::Exponential => normalized,
        }
    }

    fn normalize_finite(self, value: f32) -> Normalized {
        if value <= self.min {
            return Normalized::ZERO;
        }
        if value >= self.max {
            return Normalized::ONE;
        }
        let actual = f64::from(value);
        Normalized::from_f64(match self.curve {
            Curve::Linear => {
                (actual - f64::from(self.min)) / (f64::from(self.max) - f64::from(self.min))
            }
            Curve::Exponential => (actual.ln() - self.ln_min) / (self.ln_max - self.ln_min),
            Curve::Stepped { levels } => {
                f64::from(self.nearest_level(value, levels)) / f64::from(levels - 1)
            }
        })
    }

    fn map(self, normalized: Normalized) -> f32 {
        let normalized = normalized.value();
        if normalized == 0.0 {
            return self.min;
        }
        if normalized == 1.0 {
            return self.max;
        }
        let normalized = f64::from(normalized);
        let value = match self.curve {
            Curve::Linear => {
                (f64::from(self.min) + normalized * (f64::from(self.max) - f64::from(self.min)))
                    as f32
            }
            Curve::Exponential => {
                (self.ln_min + normalized * (self.ln_max - self.ln_min)).exp() as f32
            }
            Curve::Stepped { levels } => {
                let intervals = u32::from(levels - 1);
                self.level_value(
                    (normalized * f64::from(intervals)).round() as u32,
                    intervals,
                )
            }
        };
        value.clamp(self.min, self.max)
    }

    fn level_value(self, index: u32, intervals: u32) -> f32 {
        let (min, max) = (f64::from(self.min), f64::from(self.max));
        ((min * f64::from(intervals - index) + max * f64::from(index)) / f64::from(intervals))
            as f32
    }

    fn nearest_level(self, value: f32, levels: u16) -> u16 {
        let intervals = u32::from(levels - 1);
        let mut low = 0;
        let mut high = levels - 1;
        // Real-time: the binary search needs at most 16 iterations for a u16 level count.
        while low < high {
            let middle = low + (high - low) / 2;
            if self.level_value(u32::from(middle), intervals) < value {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low == 0 {
            return 0;
        }
        let lower = f64::from(self.level_value(u32::from(low - 1), intervals));
        let upper = f64::from(self.level_value(u32::from(low), intervals));
        let (sum, error) = two_sum(lower, upper);
        if (2.0 * f64::from(value) - sum) - error < 0.0 {
            low - 1
        } else {
            low
        }
    }
}
