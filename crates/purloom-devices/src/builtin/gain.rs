use purloom_dsp::SILENCE_DB;

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParameterError, ParameterSet,
    StereoEffect, Unit,
};

const GAIN_DB: Range = Range {
    min: -120.0,
    max: 24.0,
    default: 0.0,
};

pub(super) fn entry() -> Result<ModuleEntry, ParameterError> {
    Ok(ModuleEntry {
        kind: "purloom.gain",
        version: 1,
        parameters: ParameterSet::new(vec![GAIN_DB.definition(
            "gain_db",
            "Gain",
            Unit::Decibels,
            Curve::Linear,
        )?])?,
        build,
    })
}

pub(super) fn def() -> Option<ModuleDef> {
    describe::<Gain>(entry().ok()?, module, 2)
}

fn build(values: &[f32], _rate: u32) -> Box<dyn StereoEffect> {
    Box::new(Gain::new(values))
}

fn module(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let values = [GAIN_DB.pick(build.values, 0)];
    Box::new(EffectModule::new(Gain::new(&values), &values))
}

fn linear_gain(db: f32) -> f32 {
    if db <= SILENCE_DB {
        0.0
    } else {
        10f64.powf(f64::from(db) / 20.0) as f32
    }
}

#[derive(Clone)]
struct Gain {
    gain: f32,
}

impl Gain {
    fn new(values: &[f32]) -> Self {
        Self {
            gain: linear_gain(GAIN_DB.pick(values, 0)),
        }
    }
}

impl StereoEffect for Gain {
    fn set_params(&mut self, actual: &[f32]) {
        *self = Self::new(actual);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample *= self.gain;
        }
    }
}
