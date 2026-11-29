use std::mem;

use purloom_dsp::{NoteDivision, StereoDelay};

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParameterError, ParameterSet,
    StereoEffect, Unit,
};

const SYNC: Range = Range::new(0.0, 1.0, 1.0);
const DIVISION: Range = Range::new(0.0, (NoteDivision::COUNT - 1) as f32, 7.0);
const TIME_MS: Range = Range::new(1.0, 2000.0, 250.0);
const TEMPO_BPM: Range = Range::new(20.0, 300.0, 120.0);
const FEEDBACK: Range = Range::new(-0.95, 0.95, 0.35);
const DAMP_HZ: Range = Range::new(200.0, 20_000.0, 8_000.0);
const PING_PONG: Range = Range::new(0.0, 1.0, 0.0);
const WIDTH: Range = Range::new(0.0, 1.0, 1.0);
const MIX: Range = Range::new(0.0, 1.0, 0.35);

pub(super) fn entry() -> Result<ModuleEntry, ParameterError> {
    Ok(ModuleEntry {
        kind: "purloom.delay",
        version: 1,
        parameters: ParameterSet::new(vec![
            SYNC.definition("sync", "Sync", Unit::Unitless, Curve::Stepped { levels: 2 })?,
            DIVISION.definition(
                "division",
                "Division",
                Unit::Unitless,
                Curve::Stepped {
                    levels: NoteDivision::COUNT as u16,
                },
            )?,
            TIME_MS.definition("time_ms", "Time", Unit::Unitless, Curve::Exponential)?,
            TEMPO_BPM.definition("tempo_bpm", "Tempo", Unit::Unitless, Curve::Linear)?,
            FEEDBACK.definition("feedback", "Feedback", Unit::Ratio, Curve::Linear)?,
            DAMP_HZ.definition("damp_hz", "Damping", Unit::Hertz, Curve::Exponential)?,
            PING_PONG.definition(
                "ping_pong",
                "Ping Pong",
                Unit::Unitless,
                Curve::Stepped { levels: 2 },
            )?,
            WIDTH.definition("width", "Width", Unit::Ratio, Curve::Linear)?,
            MIX.definition("mix", "Mix", Unit::Ratio, Curve::Linear)?,
        ])?,
        build,
    })
}

pub(super) fn def() -> Option<ModuleDef> {
    describe::<DelayEffect>(entry().ok()?, module, 32)
}

fn build(values: &[f32], rate: u32) -> Box<dyn StereoEffect> {
    Box::new(DelayEffect::new(values, rate))
}

fn module(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let values = [
        SYNC.pick(build.values, 0),
        DIVISION.pick(build.values, 1),
        TIME_MS.pick(build.values, 2),
        TEMPO_BPM.pick(build.values, 3),
        FEEDBACK.pick(build.values, 4),
        DAMP_HZ.pick(build.values, 5),
        PING_PONG.pick(build.values, 6),
        WIDTH.pick(build.values, 7),
        MIX.pick(build.values, 8),
    ];
    Box::new(EffectModule::new(
        DelayEffect::new(&values, build.rate),
        &values,
    ))
}

struct DelayEffect {
    kernel: StereoDelay,
    rate: f32,
    param_tempo_bpm: f32,
    host_tempo_bpm: Option<f64>,
}

impl Clone for DelayEffect {
    fn clone(&self) -> Self {
        Self {
            kernel: self.kernel.clone(),
            rate: self.rate,
            param_tempo_bpm: self.param_tempo_bpm,
            host_tempo_bpm: self.host_tempo_bpm,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.kernel.clone_from(&source.kernel);
        self.rate = source.rate;
        self.param_tempo_bpm = source.param_tempo_bpm;
        self.host_tempo_bpm = source.host_tempo_bpm;
    }
}

impl DelayEffect {
    fn new(values: &[f32], rate: u32) -> Self {
        let rate = rate as f32;
        let param_tempo_bpm = TEMPO_BPM.pick(values, 3);
        let mut fx = Self {
            kernel: StereoDelay::new(rate),
            rate,
            param_tempo_bpm,
            host_tempo_bpm: None,
        };
        fx.apply(values);
        fx.kernel.snap_smoothers();
        fx
    }

    fn apply(&mut self, actual: &[f32]) {
        let sync = SYNC.pick(actual, 0) >= 0.5;
        let div_idx = DIVISION.pick(actual, 1).round() as usize;
        let division = NoteDivision::from_index(div_idx);
        let time_ms = TIME_MS.pick(actual, 2);
        let param_tempo = TEMPO_BPM.pick(actual, 3);
        if param_tempo.to_bits() != self.param_tempo_bpm.to_bits() {
            self.param_tempo_bpm = param_tempo;
            self.host_tempo_bpm = None;
        }
        let tempo_bpm = self.host_tempo_bpm.unwrap_or(f64::from(param_tempo));
        let feedback = FEEDBACK.pick(actual, 4);
        let damp_hz = DAMP_HZ.pick(actual, 5);
        let ping_pong = PING_PONG.pick(actual, 6) >= 0.5;
        let width = WIDTH.pick(actual, 7);
        let mix = MIX.pick(actual, 8);
        self.kernel.set(
            sync, division, time_ms, tempo_bpm, feedback, damp_hz, ping_pong, width, mix,
        );
    }
}

impl StereoEffect for DelayEffect {
    fn set_params(&mut self, actual: &[f32]) {
        self.apply(actual);
    }

    fn set_tempo_bpm(&mut self, bpm: f64) {
        if bpm.is_finite() && bpm > 0.0 {
            let clamped = bpm.clamp(f64::from(TEMPO_BPM.min), f64::from(TEMPO_BPM.max));
            self.host_tempo_bpm = Some(clamped);
            self.kernel.set_tempo_bpm(clamped);
        }
    }

    fn adopt_memory(&mut self, previous: &mut Self) {
        mem::swap(&mut self.kernel, &mut previous.kernel);
        self.host_tempo_bpm = previous.host_tempo_bpm;
        self.param_tempo_bpm = previous.param_tempo_bpm;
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
