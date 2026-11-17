use std::f64::consts::{LN_2, TAU};

use purloom_dsp::sample_rate::validated;

use super::{audio_port, describe, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const CUTOFF: Range = Range::new(20.0, 20_000.0, 1_000.0);
const Q: Range = Range::new(0.1, 40.0, 0.707);

const NYQUIST_LIMIT: f64 = 0.45;
const FLUSH_BELOW: f64 = 1e-30;
const RING_OUT: f64 = 13.815_510_557_964_274;
const TAIL_CAP_SECONDS: f64 = 10.0;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        audio_port("in", "Input", In)?,
        audio_port("out", "Output", Out)?,
    ];
    let params = vec![
        CUTOFF.definition("cutoff", "Cutoff", Unit::Hertz, Curve::Exponential),
        Q.definition("q", "Resonance", Unit::Unitless, Curve::Exponential),
    ];
    describe::<Lowpass>("purloom.lowpass", Either, 12, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let mut lowpass = Lowpass {
        rate: f64::from(validated(build.rate as f32)),
        values: [CUTOFF.pick(build.values, 0), Q.pick(build.values, 1)],
        coefficients: [0.0; 5],
        state: [0.0; 2],
    };
    lowpass.design();
    Box::new(lowpass)
}

struct Lowpass {
    rate: f64,
    values: [f32; 2],
    coefficients: [f64; 5],
    state: [f64; 2],
}

fn flush(value: f64) -> f64 {
    if value.abs() < FLUSH_BELOW {
        0.0
    } else {
        value
    }
}

impl Lowpass {
    // RBJ Audio EQ Cookbook lowpass, normalised by a0 and stored as b0, b1, b2, a1, a2.
    fn design(&mut self) {
        let cutoff = f64::from(self.values[0]).min(NYQUIST_LIMIT * self.rate);
        let (sin, cos) = (TAU * cutoff / self.rate).sin_cos();
        let alpha = sin / (2.0 * f64::from(self.values[1]));
        let a0 = 1.0 + alpha;
        let half = (1.0 - cos) / (2.0 * a0);
        self.coefficients = [half, 2.0 * half, half, -2.0 * cos / a0, (1.0 - alpha) / a0];
    }

    fn step(&mut self, input: f32) -> f32 {
        let [b0, b1, b2, a1, a2] = self.coefficients;
        let x = if input.is_finite() {
            f64::from(input)
        } else {
            0.0
        };
        let y = b0 * x + self.state[0];
        self.state = [
            flush(b1 * x - a1 * y + self.state[1]),
            flush(b2 * x - a2 * y),
        ];
        y as f32
    }
}

impl ModuleRuntime for Lowpass {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            let values = [CUTOFF.clamp(io.param(0).to), Q.clamp(io.param(1).to)];
            if values != self.values {
                self.values = values;
                self.design();
            }
        }
        let input = io.audio_in(0, 0);
        for (i, slot) in io.audio_out(1, 0).iter_mut().enumerate() {
            *slot = self.step(input.get(i).copied().unwrap_or(0.0));
        }
    }

    fn reset(&mut self) {
        self.state = [0.0; 2];
    }

    fn tail_frames(&self) -> u64 {
        let [.., a1, a2] = self.coefficients;
        let discriminant = a1 * a1 - 4.0 * a2;
        let (radius, spread) = match discriminant < 0.0 {
            true => (a2.sqrt(), 2.0 * a2.sqrt() / (-discriminant).sqrt()),
            false => {
                let radius = (a1.abs() + discriminant.sqrt()) / 2.0;
                let ratio = a2.abs() / (radius * radius);
                (radius, 1.0 / (1.0 - ratio).max(0.0))
            }
        };
        let decay = -radius.ln();
        let mut frames = RING_OUT / decay;
        for _ in 0..2 {
            frames = (RING_OUT + LN_2 + (frames + 1.0).min(spread).ln()) / decay;
        }
        let cap = TAIL_CAP_SECONDS * self.rate;
        let ring_out = if decay > 0.0 { frames + 3.0 } else { cap };
        ring_out.min(cap).ceil() as u64
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        self.state = previous.state;
        self.values = previous.values;
        self.design();
        true
    }
}
