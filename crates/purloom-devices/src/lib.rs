mod builtin;
mod effect;
mod error;
pub mod modulator;
mod normalized;
mod param;
mod parameter;
mod registry;
pub mod routing;
mod spec;

pub use effect::StereoEffect;
pub use error::ParameterError;
pub use normalized::Normalized;
pub use param::{Modulation, Param};
pub use parameter::{ParameterDefinition, ParameterId, ParameterSet, Unit};
pub use registry::{ActualValues, DuplicateModule, ModuleEntry, ModuleRegistry};
pub use spec::{Curve, ParameterSpec};
