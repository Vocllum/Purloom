use purloom_dsp::SILENCE_DB;

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParamRamp, ParameterError, ParameterSet,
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

    fn process_ramped(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        _sidechain: Option<(&[f32], &[f32])>,
        ramp: &ParamRamp<'_>,
    ) {
        let Some(slope) = ramp
            .slopes
            .first()
            .filter(|slope| slope.from.to_bits() != slope.to.to_bits())
        else {
            self.process(left, right);
            return;
        };
        let from = f64::from(linear_gain(GAIN_DB.pick(&[slope.from], 0)));
        let to = f64::from(linear_gain(GAIN_DB.pick(&[slope.to], 0)));
        for (index, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let fraction = ramp.fraction(index);
            let gain = (from * (1.0 - fraction) + to * fraction) as f32;
            *l *= gain;
            *r *= gain;
        }
    }
}
