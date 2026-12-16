use super::{audio_port, describe, fallback, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const GAIN: Range = Range::new(0.0, 1.0, 1.0);

const INPUT: usize = 0;
const GAIN_INPUT: usize = 1;
const OUT: usize = 2;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        audio_port("in", "Input", In)?,
        fallback(audio_port("gain", "Gain", In)?),
        audio_port("out", "Output", Out)?,
    ];
    let params = vec![GAIN.definition("gain", "Gain", Unit::Unitless, Curve::Linear)];
    describe::<Vca>("purloom.vca", Either, 2, ports, params, build)
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(Vca)
}

struct Vca;

impl ModuleRuntime for Vca {
    fn process(&mut self, io: &mut Io<'_>) {
        let (input, gain) = (io.audio_in(INPUT, 0), io.audio_in(GAIN_INPUT, 0));
        let segment = io.segment();
        let param = io.param(0);
        let out = io.audio_out(OUT, 0);
        if out.len() == input.len() && out.len() == gain.len() {
            for ((slot, &x), &g) in out.iter_mut().zip(input).zip(gain) {
                *slot = x * g;
            }
        } else {
            for (i, slot) in out.iter_mut().enumerate() {
                let g = gain
                    .get(i)
                    .copied()
                    .unwrap_or_else(|| GAIN.clamp(segment.ramp(param, i)));
                let x = input.get(i).copied().unwrap_or(0.0);
                *slot = x * g;
            }
        }
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        same::<Self>(previous).is_some()
    }
}
