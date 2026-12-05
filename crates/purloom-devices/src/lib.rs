mod builtin;
pub mod catalog;
mod descriptor;
mod effect;
mod error;
pub mod factory;
pub mod modulator;
mod module;
mod modules;
mod normalized;
mod param;
mod parameter;
mod registry;
mod rig;
pub mod routing;
mod runtime;
mod spec;
mod wire;

pub use builtin::EffectModule;
pub use catalog::{
    all_factory_device_meta, factory_device_meta, factory_presets, resolve_preset_params,
    FactoryCategory, FactoryDeviceMeta, FactoryPresetSummary,
};
pub use descriptor::{
    aggregate_voices, BoundaryPolicy, FeedbackDomain, FeedbackPair, ModTier, ModuleDescriptor,
    ModuleOrigin, ModuleVersionId, PortSchema, RateCapability, SignalDomain, SignalRate,
    SignalUnit, TransferCurve, VoiceAggregation,
};
pub use effect::{ParamRamp, StereoEffect};
pub use error::ParameterError;
pub use module::{
    Build, Caps, DescriptionError, Dir, Domain, ModuleDef, ModuleDescription, ModuleMigration,
    PortDesc, ScopeCap,
};
pub use modules::{SAMPLER_KIND, SAMPLE_SLOT};
pub use normalized::Normalized;
pub use param::{Modulation, Param};
pub use parameter::{ParameterDefinition, ParameterId, ParameterSet, Unit};
pub use registry::{ActualValues, DuplicateModule, ModuleEntry, ModuleRegistry};
pub use rig::{partition_mismatch, Rig};
pub use runtime::{
    AsAnyMut, Event, EventBuf, EventKind, Frame, Io, ModuleRuntime, PortIn, PortOut, Slope,
    MAX_MODULE_PORTS,
};
pub use spec::{Curve, ParameterSpec};
pub use wire::{
    check_descriptor_wire_keys, check_port_wire, check_wire, check_wire_keys, Conversion,
    SignalConversion, WireCompatibility, WireError,
};

/// Test support for engine and devices tests; nothing here is registered in `ModuleRegistry::builtin()`.
pub mod testing {
    pub use crate::modules::{tap_def, tap_reader, Tap, TapReader, TapSample, TAP_CAPACITY};
}
