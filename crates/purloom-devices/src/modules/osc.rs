use std::f64::consts::TAU;

use purloom_dsp::sample_rate::validated;

use super::{audio_port, control_port, describe, same, TUNE};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const WAVE: Range = Range::new(0.0, 3.0, 0.0);

const PITCH: usize = 0;
const OUT: usize = 1;
const WAVE_PARAM: usize = 0;
const TUNE_PARAM: usize = 1;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        control_port("pitch", "Pitch", In, Unit::Semitones)?,
        audio_port("out", "Output", Out)?,
    ];
    let params = vec![
        WAVE.definition("wave", "Wave", Unit::Unitless, Curve::Stepped { levels: 4 }),
        TUNE.definition("tune", "Tune", Unit::Semitones, Curve::Linear),
    ];
    describe::<Osc>("purloom.osc", Either, 40, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(Osc {
        wave: Wave::from_value(WAVE.pick(build.values, WAVE_PARAM)),
        phase: 0.0,
        rate: f64::from(validated(build.rate as f32)),
    })
}

#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Saw,
    Square,
    Triangle,
}

impl Wave {
    fn from_value(value: f32) -> Self {
        match WAVE.clamp(value).round() as u8 {
            1 => Self::Saw,
            2 => Self::Square,
            3 => Self::Triangle,
            _ => Self::Sine,
        }
    }

    fn at(self, phase: f64, step: f64) -> f64 {
        match self {
            Self::Sine => (TAU * phase).sin(),
            Self::Saw => 2.0 * phase - 1.0 - blep(phase, step),
            Self::Square => {
                let naive = if phase < 0.5 { 1.0 } else { -1.0 };
                naive + blep(phase, step) - blep((phase + 0.5).fract(), step)
            }
            Self::Triangle => 1.0 - 2.0 * (2.0 * (phase + 0.25).fract() - 1.0).abs(),
        }
    }
}

// PolyBLEP residual after Valimaki and Huovilainen, "Antialiasing Oscillators in Subtractive Synthesis", IEEE Signal Processing Magazine 24(2), 2007.
fn blep(t: f64, step: f64) -> f64 {
    if t < step {
        let x = t / step;
        x + x - x * x - 1.0
    } else if t > 1.0 - step {
        let x = (t - 1.0) / step;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

struct Osc {
    wave: Wave,
    phase: f64,
    rate: f64,
}

impl ModuleRuntime for Osc {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            self.wave = Wave::from_value(io.param(WAVE_PARAM).to);
        }
        let (pitch, tune) = (io.control_in(PITCH), io.param(TUNE_PARAM));
        let hz = super::pitch_hz(io.segment(), pitch, tune);
        let n = io.frames();
        let out = io.audio_out(OUT, 0);
        if matches!(self.wave, Wave::Saw)
            && out.len() == n
            && pitch.from.to_bits() == pitch.to.to_bits()
            && tune.from.to_bits() == tune.to.to_bits()
        {
            let step = (hz(0) / self.rate).min(0.5);
            let mut phase = self.phase;
            for sample in out {
                *sample = Wave::Saw.at(phase, step) as f32;
                phase += step;
                if phase >= 1.0 {
                    phase -= 1.0;
                }
            }
            self.phase = phase;
            return;
        }
        for i in 0..n {
            let step = (hz(i) / self.rate).min(0.5);
            let sample = self.wave.at(self.phase, step) as f32;
            if let Some(slot) = out.get_mut(i) {
                *slot = sample;
            }
            self.phase += step;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
        }
    }

    fn reset(&mut self) {
        self.phase = 0.0;
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        self.phase = previous.phase;
        true
    }
}
