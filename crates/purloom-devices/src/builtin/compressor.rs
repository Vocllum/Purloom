use std::mem;

use purloom_dsp::SoftKneeCompressor;

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParameterError, ParameterSet,
    StereoEffect, Unit,
};

const THRESHOLD_DB: Range = Range::new(-60.0, 0.0, -18.0);
const RATIO: Range = Range::new(1.0, 20.0, 4.0);
const KNEE_DB: Range = Range::new(0.0, 24.0, 6.0);
const ATTACK_MS: Range = Range::new(0.1, 200.0, 10.0);
const RELEASE_MS: Range = Range::new(5.0, 2000.0, 100.0);
const MAKEUP_DB: Range = Range::new(-12.0, 24.0, 0.0);
const MIX: Range = Range::new(0.0, 1.0, 1.0);

pub(super) fn entry() -> Result<ModuleEntry, ParameterError> {
    Ok(ModuleEntry {
        kind: "purloom.compressor",
        version: 1,
        parameters: ParameterSet::new(vec![
            THRESHOLD_DB.definition("threshold_db", "Threshold", Unit::Decibels, Curve::Linear)?,
            RATIO.definition("ratio", "Ratio", Unit::Ratio, Curve::Exponential)?,
            KNEE_DB.definition("knee_db", "Knee", Unit::Decibels, Curve::Linear)?,
            ATTACK_MS.definition("attack_ms", "Attack", Unit::Unitless, Curve::Exponential)?,
            RELEASE_MS.definition("release_ms", "Release", Unit::Unitless, Curve::Exponential)?,
            MAKEUP_DB.definition("makeup_db", "Makeup", Unit::Decibels, Curve::Linear)?,
            MIX.definition("mix", "Mix", Unit::Ratio, Curve::Linear)?,
        ])?,
        build,
    })
}

pub(super) fn def() -> Option<ModuleDef> {
    describe::<CompressorEffect>(entry().ok()?, module, 16)
}

fn build(values: &[f32], rate: u32) -> Box<dyn StereoEffect> {
    Box::new(CompressorEffect::new(values, rate))
}

fn module(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let values = [
        THRESHOLD_DB.pick(build.values, 0),
        RATIO.pick(build.values, 1),
        KNEE_DB.pick(build.values, 2),
        ATTACK_MS.pick(build.values, 3),
        RELEASE_MS.pick(build.values, 4),
        MAKEUP_DB.pick(build.values, 5),
        MIX.pick(build.values, 6),
    ];
    Box::new(EffectModule::new(
        CompressorEffect::new(&values, build.rate),
        &values,
    ))
}

#[derive(Clone)]
struct CompressorEffect {
    kernel: SoftKneeCompressor,
    rate: f32,
}

impl CompressorEffect {
    fn new(values: &[f32], rate: u32) -> Self {
        let rate = rate as f32;
        let mut fx = Self {
            kernel: SoftKneeCompressor::new(rate),
            rate,
        };
        fx.set_params(values);
        fx.kernel.snap_smoothers();
        fx
    }
}

impl StereoEffect for CompressorEffect {
    fn set_params(&mut self, actual: &[f32]) {
        self.kernel.set(
            THRESHOLD_DB.pick(actual, 0),
            RATIO.pick(actual, 1),
            KNEE_DB.pick(actual, 2),
            ATTACK_MS.pick(actual, 3),
            RELEASE_MS.pick(actual, 4),
            MAKEUP_DB.pick(actual, 5),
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

    fn process_with_sidechain(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        sidechain: Option<(&[f32], &[f32])>,
    ) {
        self.kernel.process_with_sidechain(left, right, sidechain);
    }

    fn gain_reduction_db(&self) -> Option<f32> {
        Some(self.kernel.gain_reduction_db())
    }

    fn tail_frames(&self) -> u64 {
        self.kernel.tail_frames()
    }
}
