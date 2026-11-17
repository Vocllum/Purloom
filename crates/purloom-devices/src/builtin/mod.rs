mod effect_module;
mod gain;
mod peq;

pub use effect_module::EffectModule;

use crate::{
    Curve, ModuleDef, ModuleEntry, ParameterDefinition, ParameterError, ParameterId, ParameterSpec,
    Unit,
};

pub(crate) fn entries() -> Vec<ModuleEntry> {
    [gain::entry(), peq::entry()]
        .into_iter()
        .flatten()
        .collect()
}

pub(crate) fn defs() -> Vec<ModuleDef> {
    [gain::def(), peq::def()].into_iter().flatten().collect()
}

#[derive(Clone, Copy)]
struct Range {
    min: f32,
    max: f32,
    default: f32,
}

impl Range {
    fn definition(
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

    fn pick(self, values: &[f32], index: usize) -> f32 {
        match values.get(index) {
            Some(value) if value.is_finite() => value.clamp(self.min, self.max),
            _ => self.default,
        }
    }
}
