mod chorus;
mod compressor;
mod delay;
mod effect_module;
mod gain;
mod keyfilter;
mod peq;
mod reverb;

pub use effect_module::EffectModule;

use crate::{
    Curve, ModuleDef, ModuleEntry, ParameterDefinition, ParameterError, ParameterId, ParameterSpec,
    Unit,
};

pub(crate) fn entries() -> Vec<ModuleEntry> {
    [
        gain::entry(),
        peq::entry(),
        reverb::entry(),
        delay::entry(),
        compressor::entry(),
        chorus::entry(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(crate) fn defs() -> Vec<ModuleDef> {
    [
        gain::def(),
        peq::def(),
        reverb::def(),
        delay::def(),
        compressor::def(),
        chorus::def(),
        keyfilter::def(),
    ]
    .into_iter()
    .flatten()
    .chain(crate::modules::defs())
    .chain(crate::modules::wrappers::defs())
    .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct Range {
    min: f32,
    max: f32,
    default: f32,
}

impl Range {
    pub(crate) const fn new(min: f32, max: f32, default: f32) -> Self {
        Self { min, max, default }
    }

    pub(crate) fn clamp(self, value: f32) -> f32 {
        if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.default
        }
    }

    pub(crate) fn definition(
        self,
        id: &str,
        name: &str,
        unit: Unit,
        curve: Curve,
    ) -> Result<ParameterDefinition, ParameterError> {
        ParameterDefinition::new(
            ParameterId::new(id)?,
            name,
            unit,
            ParameterSpec::new(self.min, self.max, self.default, curve, true)?,
        )
    }

    pub(crate) fn structural_definition(
        self,
        id: &str,
        name: &str,
        unit: Unit,
        curve: Curve,
    ) -> Result<ParameterDefinition, ParameterError> {
        ParameterDefinition::new(
            ParameterId::new(id)?,
            name,
            unit,
            ParameterSpec::new(self.min, self.max, self.default, curve, false)?,
        )
        .map(ParameterDefinition::rebuilds)
    }

    pub(crate) fn pick(self, values: &[f32], index: usize) -> f32 {
        match values.get(index) {
            Some(value) if value.is_finite() => value.clamp(self.min, self.max),
            _ => self.default,
        }
    }
}
