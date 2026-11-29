use super::{audio_port, describe, fallback, same};
use crate::builtin::Range;
use crate::modulator::{MathMode, Polarity};
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Domain, Io, ModuleDef, ModuleRuntime, Unit};

const OPERAND: Range = Range::new(-16.0, 16.0, 0.0);
const OP: Range = Range::new(0.0, 5.0, 0.0);
const SCALE: Range = Range::new(-16.0, 16.0, 1.0);
const MIX: Range = Range::new(0.0, 1.0, 0.5);
const CLAMP_MODE: Range = Range::new(0.0, 2.0, 0.0);
const SUBNORMAL_FLOOR: f32 = 1e-30;

const IN_A: usize = 0;
const IN_B: usize = 1;
const OUT: usize = 2;

const A_PARAM: usize = 0;
const B_PARAM: usize = 1;
const OP_PARAM: usize = 2;
const SCALE_PARAM: usize = 3;
const OFFSET_PARAM: usize = 4;
const MIX_PARAM: usize = 5;
const CLAMP_PARAM: usize = 6;

pub(super) fn def() -> Option<ModuleDef> {
    let mut a_port = audio_port("a", "A", In)?;
    a_port.unit = Unit::Any;
    let mut b_port = audio_port("b", "B", In)?;
    b_port.unit = Unit::Any;
    let out_port = super::port("out", "Output", Domain::Audio, Out, Unit::Any)?;
    let ports = vec![fallback(a_port), fallback(b_port), out_port];
    let params = vec![
        OPERAND.definition("a", "A", Unit::Any, Curve::Linear),
        OPERAND.definition("b", "B", Unit::Any, Curve::Linear),
        OP.definition(
            "op",
            "Operation",
            Unit::Unitless,
            Curve::Stepped { levels: 6 },
        ),
        SCALE.definition("scale", "Scale", Unit::Unitless, Curve::Linear),
        OPERAND.definition("offset", "Offset", Unit::Any, Curve::Linear),
        MIX.definition("mix", "Mix", Unit::Unitless, Curve::Linear),
        CLAMP_MODE.definition(
            "clamp_mode",
            "Clamp mode",
            Unit::Unitless,
            Curve::Stepped { levels: 3 },
        ),
    ];
    describe::<AudioMath>("purloom.audio-math", Either, 2, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(AudioMath {
        op: OP.pick(build.values, OP_PARAM),
        clamp_mode: CLAMP_MODE.pick(build.values, CLAMP_PARAM),
    })
}

struct AudioMath {
    op: f32,
    clamp_mode: f32,
}

fn clean(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < SUBNORMAL_FLOOR {
        0.0
    } else {
        value
    }
}

fn combine(op: f32, a: f32, b: f32, mix: f32) -> f32 {
    match OP.clamp(op).round() as u8 {
        0 => a + b,
        1 => a - b,
        2 => a * b,
        3 => a.min(b),
        4 => a.max(b),
        _ => a * (1.0 - mix) + b * mix,
    }
}

fn math_mode(mode: f32) -> (MathMode, Polarity) {
    match CLAMP_MODE.clamp(mode).round() as u8 {
        1 => (MathMode::Bounded, Polarity::Bipolar),
        2 => (MathMode::Bounded, Polarity::Unipolar),
        _ => (MathMode::Unclamped, Polarity::Bipolar),
    }
}

fn apply_clamp(value: f32, mode: f32) -> f32 {
    let value = clean(value);
    let (mode, polarity) = math_mode(mode);
    match mode {
        MathMode::Unclamped => value,
        MathMode::Bounded => clean(polarity.clamp(value)),
    }
}

impl ModuleRuntime for AudioMath {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            self.op = OP.clamp(io.param(OP_PARAM).to);
            self.clamp_mode = CLAMP_MODE.clamp(io.param(CLAMP_PARAM).to);
        }
        let (in_a, in_b) = (io.audio_in(IN_A, 0), io.audio_in(IN_B, 0));
        let (p_a, p_b) = (io.param(A_PARAM), io.param(B_PARAM));
        let (p_scale, p_offset, p_mix) = (
            io.param(SCALE_PARAM),
            io.param(OFFSET_PARAM),
            io.param(MIX_PARAM),
        );
        let (op, clamp_mode) = (self.op, self.clamp_mode);
        for i in 0..io.frames() {
            let a = clean(
                in_a.get(i)
                    .copied()
                    .unwrap_or_else(|| OPERAND.clamp(io.ramp(p_a, i))),
            );
            let b = clean(
                in_b.get(i)
                    .copied()
                    .unwrap_or_else(|| OPERAND.clamp(io.ramp(p_b, i))),
            );
            let scale = SCALE.clamp(io.ramp(p_scale, i));
            let offset = OPERAND.clamp(io.ramp(p_offset, i));
            let mix = MIX.clamp(io.ramp(p_mix, i));
            let raw = combine(op, a, b, mix) * scale + offset;
            let value = apply_clamp(raw, clamp_mode);
            if let Some(slot) = io.audio_out(OUT, 0).get_mut(i) {
                *slot = value;
            }
        }
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        self.op = previous.op;
        self.clamp_mode = previous.clamp_mode;
        true
    }
}
