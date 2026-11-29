use std::mem;

use purloom_dsp::FdnReverb;

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParameterError, ParameterSet,
    StereoEffect, Unit,
};

const PRE_DELAY_MS: Range = Range::new(0.0, 200.0, 10.0);
const SIZE: Range = Range::new(0.0, 1.0, 0.5);
const DECAY_S: Range = Range::new(0.1, 20.0, 1.8);
const DAMP: Range = Range::new(0.0, 1.0, 0.35);
const WIDTH: Range = Range::new(0.0, 1.0, 1.0);
const MIX: Range = Range::new(0.0, 1.0, 0.3);

pub(super) fn entry() -> Result<ModuleEntry, ParameterError> {
    Ok(ModuleEntry {
        kind: "purloom.reverb",
        version: 1,
        parameters: ParameterSet::new(vec![
            PRE_DELAY_MS.definition("pre_delay_ms", "Pre-Delay", Unit::Unitless, Curve::Linear)?,
            SIZE.definition("size", "Size", Unit::Ratio, Curve::Linear)?,
            DECAY_S.definition("decay_s", "Decay", Unit::Seconds, Curve::Exponential)?,
            DAMP.definition("damp", "Damping", Unit::Ratio, Curve::Linear)?,
            WIDTH.definition("width", "Width", Unit::Ratio, Curve::Linear)?,
            MIX.definition("mix", "Mix", Unit::Ratio, Curve::Linear)?,
        ])?,
        build,
    })
}

pub(super) fn def() -> Option<ModuleDef> {
    describe::<ReverbEffect>(entry().ok()?, module, 64)
}

fn build(values: &[f32], rate: u32) -> Box<dyn StereoEffect> {
    Box::new(ReverbEffect::new(values, rate))
}

fn module(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let values = [
        PRE_DELAY_MS.pick(build.values, 0),
        SIZE.pick(build.values, 1),
        DECAY_S.pick(build.values, 2),
        DAMP.pick(build.values, 3),
        WIDTH.pick(build.values, 4),
        MIX.pick(build.values, 5),
    ];
    Box::new(EffectModule::new(
        ReverbEffect::new(&values, build.rate),
        &values,
    ))
}

struct ReverbEffect {
    kernel: FdnReverb,
    rate: f32,
}

impl Clone for ReverbEffect {
    fn clone(&self) -> Self {
        Self {
            kernel: self.kernel.clone(),
            rate: self.rate,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.kernel.clone_from(&source.kernel);
        self.rate = source.rate;
    }
}

impl ReverbEffect {
    fn new(values: &[f32], rate: u32) -> Self {
        let rate = rate as f32;
        let mut fx = Self {
            kernel: FdnReverb::new(rate),
            rate,
        };
        fx.set_params(values);
        fx.kernel.snap_smoothers();
        fx
    }
}

impl StereoEffect for ReverbEffect {
    fn set_params(&mut self, actual: &[f32]) {
        self.kernel.set(
            PRE_DELAY_MS.pick(actual, 0),
            SIZE.pick(actual, 1),
            DECAY_S.pick(actual, 2),
            DAMP.pick(actual, 3),
            WIDTH.pick(actual, 4),
            MIX.pick(actual, 5),
        );
    }

    fn adopt_memory(&mut self, previous: &mut Self) {
        mem::swap(&mut self.kernel, &mut previous.kernel);
        self.kernel.set_sample_rate(self.rate);
        previous.kernel.set_sample_rate(previous.rate);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.kernel.process(left, right);
    }

    fn tail_frames(&self) -> u64 {
        self.kernel.tail_frames()
    }
}
