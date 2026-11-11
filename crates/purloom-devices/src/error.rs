use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterError {
    InvalidId,
    EmptyName,
    DuplicateId,
    NonFinite,
    InvalidRange,
    InvalidDefault,
    InvalidCurve,
}

impl fmt::Display for ParameterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidId => {
                "a parameter ID must be a nonempty ASCII name using letters, digits, '.', '_' or '-'"
            }
            Self::EmptyName => "a parameter name must not be blank",
            Self::DuplicateId => "parameter IDs must be unique within a set",
            Self::NonFinite => "parameter values must be finite",
            Self::InvalidRange => "a parameter minimum must be less than its maximum",
            Self::InvalidDefault => {
                "a parameter default must lie in its range, map back exactly, and not round onto an endpoint it differs from"
            }
            Self::InvalidCurve => {
                "an exponential range must be positive; a stepped curve needs at least two levels that stay distinct as f32 values"
            }
        })
    }
}

impl std::error::Error for ParameterError {}
