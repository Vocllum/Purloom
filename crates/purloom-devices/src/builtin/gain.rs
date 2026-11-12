use purloom_dsp::SILENCE_DB;

use super::Range;
use crate::{Curve, ModuleEntry, ParameterError, ParameterSet, StereoEffect, Unit};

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

fn build(values: &[f32], _rate: u32) -> Box<dyn StereoEffect> {
    Box::new(Gain {
        gain: linear_gain(GAIN_DB.pick(values, 0)),
    })
}

fn linear_gain(db: f32) -> f32 {
    if db <= SILENCE_DB {
        0.0
    } else {
        10f64.powf(f64::from(db) / 20.0) as f32
    }
}

struct Gain {
    gain: f32,
}

impl StereoEffect for Gain {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample *= self.gain;
        }
    }
}
