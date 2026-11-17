use purloom_dsp::sample_rate::validated;
use purloom_dsp::Adsr;

use super::{audio_port, describe, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const RANGES: [Range; 4] = [
    Range::new(0.001, 10.0, 0.005),
    Range::new(0.001, 10.0, 0.1),
    Range::new(0.0, 1.0, 0.7),
    Range::new(0.001, 10.0, 0.2),
];

const GATE: usize = 0;
const ENV: usize = 1;
const RELEASE: usize = 3;
const GATE_THRESHOLD: f32 = 0.5;
const ACTIVE_LEVEL: f32 = 1e-4;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        audio_port("gate", "Gate", In)?,
        audio_port("env", "Envelope", Out)?,
    ];
    let [attack, decay, sustain, release] = RANGES;
    let time = |id, name, r: Range| r.definition(id, name, Unit::Seconds, Curve::Exponential);
    let params = vec![
        time("attack", "Attack", attack),
        time("decay", "Decay", decay),
        sustain.definition("sustain", "Sustain", Unit::Unitless, Curve::Linear),
        time("release", "Release", release),
    ];
    describe::<Envelope>("purloom.adsr", Either, 6, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let mut envelope = Envelope {
        env: Adsr::default(),
        gate: false,
        level: 0.0,
        rate: validated(build.rate as f32),
        values: std::array::from_fn(|i| RANGES[i].pick(build.values, i)),
    };
    envelope.apply();
    Box::new(envelope)
}

struct Envelope {
    env: Adsr,
    gate: bool,
    level: f32,
    rate: f32,
    values: [f32; 4],
}

impl Envelope {
    fn apply(&mut self) {
        let [attack, decay, sustain, release] = self.values;
        self.env.set(attack, decay, sustain, release, self.rate);
    }
}

impl ModuleRuntime for Envelope {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            let values = std::array::from_fn(|i| RANGES[i].clamp(io.param(i).to));
            if values != self.values {
                self.values = values;
                self.apply();
            }
        }
        let gate = io.audio_in(GATE, 0);
        for (i, slot) in io.audio_out(ENV, 0).iter_mut().enumerate() {
            let high = gate.get(i).is_some_and(|g| *g >= GATE_THRESHOLD);
            if high != self.gate {
                match high {
                    true => self.env.gate_on(),
                    false => self.env.gate_off(),
                }
                self.gate = high;
            }
            self.level = self.env.next_level();
            *slot = self.level;
        }
    }

    fn reset(&mut self) {
        self.env.reset();
        self.gate = false;
        self.level = 0.0;
    }

    fn tail_frames(&self) -> u64 {
        (2.0 * f64::from(self.values[RELEASE]) * f64::from(self.rate)).ceil() as u64
    }

    fn active(&self) -> bool {
        self.gate || self.level > ACTIVE_LEVEL
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        (self.env, self.gate, self.level) = (previous.env, previous.gate, previous.level);
        self.apply();
        true
    }
}
