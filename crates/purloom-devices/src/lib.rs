mod error;
pub mod modulator;
mod normalized;
mod param;
mod parameter;
pub mod routing;
mod spec;

pub use error::ParameterError;
pub use normalized::Normalized;
pub use param::{Modulation, Param};
pub use parameter::{ParameterDefinition, ParameterId, ParameterSet, Unit};
pub use spec::{Curve, ParameterSpec};
