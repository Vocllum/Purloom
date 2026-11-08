#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParameterId(&'static str);

impl ParameterId {
    pub fn new(id: &'static str) -> Result<Self, ParameterError> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err(ParameterError::InvalidId);
        }
        Ok(Self(id))
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Normalized(f32);

impl Normalized {
    pub fn new(value: f32) -> Result<Self, ParameterError> {
        if !value.is_finite() {
            return Err(ParameterError::NonFinite);
        }
        Ok(Self(value.clamp(0.0, 1.0)))
    }

    pub fn value(self) -> f32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    Linear,
    Logarithmic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Unitless,
    Hertz,
    Seconds,
    Decibels,
    Percent,
    Ratio,
    Semitones,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterError {
    InvalidId,
    NonFinite,
    InvalidRange,
    InvalidDefault,
    InvalidLogRange,
}

impl std::fmt::Display for ParameterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidId => {
                "parameter ID must be a nonempty ASCII name using letters, digits, '.', '_' or '-'"
            }
            Self::NonFinite => "parameter values must be finite",
            Self::InvalidRange => "parameter minimum must be less than maximum",
            Self::InvalidDefault => "parameter default must lie within its range",
            Self::InvalidLogRange => "logarithmic parameter minimum must be positive",
        })
    }
}

impl std::error::Error for ParameterError {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParameterSpec {
    id: ParameterId,
    min: f32,
    max: f32,
    default: f32,
    unit: Unit,
    curve: Curve,
    modulatable: bool,
    log_min: f64,
    log_span: f64,
}

impl ParameterSpec {
    pub fn new(
        id: ParameterId,
        min: f32,
        max: f32,
        default: f32,
        unit: Unit,
        curve: Curve,
        modulatable: bool,
    ) -> Result<Self, ParameterError> {
        if !min.is_finite() || !max.is_finite() || !default.is_finite() {
            return Err(ParameterError::NonFinite);
        }
        if min >= max {
            return Err(ParameterError::InvalidRange);
        }
        if !(min..=max).contains(&default) {
            return Err(ParameterError::InvalidDefault);
        }
        if curve == Curve::Logarithmic && min <= 0.0 {
            return Err(ParameterError::InvalidLogRange);
        }
        let (log_min, log_span) = match curve {
            Curve::Linear => (0.0, 0.0),
            Curve::Logarithmic => {
                let log_min = f64::from(min).ln();
                (log_min, f64::from(max).ln() - log_min)
            }
        };
        Ok(Self {
            id,
            min,
            max,
            default,
            unit,
            curve,
            modulatable,
            log_min,
            log_span,
        })
    }

    pub fn id(self) -> ParameterId {
        self.id
    }

    pub fn unit(self) -> Unit {
        self.unit
    }

    pub fn is_modulatable(self) -> bool {
        self.modulatable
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
        self.normalized_finite(self.default)
    }

    pub fn normalize(self, value: f32) -> Result<Normalized, ParameterError> {
        if !value.is_finite() {
            return Err(ParameterError::NonFinite);
        }
        Ok(self.normalized_finite(value))
    }

    fn normalized_finite(self, value: f32) -> Normalized {
        if value <= self.min {
            return Normalized(0.0);
        }
        if value >= self.max {
            return Normalized(1.0);
        }
        let value = f64::from(value);
        let normalized = match self.curve {
            Curve::Linear => {
                (value - f64::from(self.min)) / (f64::from(self.max) - f64::from(self.min))
            }
            Curve::Logarithmic => (value.ln() - self.log_min) / self.log_span,
        };
        Normalized((normalized as f32).clamp(0.0, 1.0))
    }

    pub fn denormalize(self, value: Normalized) -> f32 {
        if value.0 == 0.0 {
            return self.min;
        }
        if value.0 == 1.0 {
            return self.max;
        }
        let normalized = f64::from(value.0);
        let value = match self.curve {
            Curve::Linear => {
                f64::from(self.min) + normalized * (f64::from(self.max) - f64::from(self.min))
            }
            Curve::Logarithmic => (self.log_min + normalized * self.log_span).exp(),
        };
        (value as f32).clamp(self.min, self.max)
    }
}
