use std::mem;

use purloom_dsp::{ChorusFlanger, ModDelayMode};

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParameterError, ParameterSet,
    StereoEffect, Unit,
};

const MODE: Range = Range::new(0.0, 1.0, 0.0);
const RATE_HZ: Range = Range::new(0.05, 10.0, 0.6);
const DEPTH: Range = Range::new(0.0, 1.0, 0.5);
const DELAY_MS: Range = Range::new(0.5, 30.0, 8.0);
const FEEDBACK: Range = Range::new(-0.95, 0.95, 0.25);
const WIDTH: Range = Range::new(0.0, 1.0, 1.0);
const MIX: Range = Range::new(0.0, 1.0, 0.5);

pub(super) fn entry() -> Result<ModuleEntry, ParameterError> {
    Ok(ModuleEntry {
        kind: "purloom.chorus",
        version: 1,
        parameters: ParameterSet::new(vec![
            MODE.definition("mode", "Mode", Unit::Unitless, Curve::Stepped { levels: 2 })?,
            RATE_HZ.definition("rate_hz", "Rate", Unit::Hertz, Curve::Exponential)?,
            DEPTH.definition("depth", "Depth", Unit::Ratio, Curve::Linear)?,
            DELAY_MS.definition("delay_ms", "Delay", Unit::Unitless, Curve::Exponential)?,
            FEEDBACK.definition("feedback", "Feedback", Unit::Ratio, Curve::Linear)?,
            WIDTH.definition("width", "Width", Unit::Ratio, Curve::Linear)?,
            MIX.definition("mix", "Mix", Unit::Ratio, Curve::Linear)?,
        ])?,
        build,
    })
}

pub(super) fn def() -> Option<ModuleDef> {
    describe::<ChorusEffect>(entry().ok()?, module, 24)
}

fn build(values: &[f32], rate: u32) -> Box<dyn StereoEffect> {
    Box::new(ChorusEffect::new(values, rate))
}

fn module(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let values = [
        MODE.pick(build.values, 0),
        RATE_HZ.pick(build.values, 1),
        DEPTH.pick(build.values, 2),
        DELAY_MS.pick(build.values, 3),
        FEEDBACK.pick(build.values, 4),
        WIDTH.pick(build.values, 5),
        MIX.pick(build.values, 6),
    ];
    Box::new(EffectModule::new(
        ChorusEffect::new(&values, build.rate),
        &values,
    ))
}

struct ChorusEffect {
    kernel: ChorusFlanger,
    rate: f32,
}

impl Clone for ChorusEffect {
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

impl ChorusEffect {
    fn new(values: &[f32], rate: u32) -> Self {
        let rate = rate as f32;
        let mut fx = Self {
            kernel: ChorusFlanger::new(rate),
            rate,
        };
        fx.set_params(values);
        fx.kernel.snap_smoothers();
        fx
    }
}

impl StereoEffect for ChorusEffect {
    fn set_params(&mut self, actual: &[f32]) {
        let mode = if MODE.pick(actual, 0) >= 0.5 {
            ModDelayMode::Flanger
        } else {
            ModDelayMode::Chorus
        };
        self.kernel.set(
            mode,
            RATE_HZ.pick(actual, 1),
            DEPTH.pick(actual, 2),
            DELAY_MS.pick(actual, 3),
            FEEDBACK.pick(actual, 4),
            WIDTH.pick(actual, 5),
            MIX.pick(actual, 6),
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
