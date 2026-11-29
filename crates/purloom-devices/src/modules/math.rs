use super::{control_port, describe, fallback, same};
use crate::builtin::Range;
use crate::modulator::{MathMode, Polarity};
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const OPERAND: Range = Range::new(-16.0, 16.0, 0.0);
const OP: Range = Range::new(0.0, 5.0, 0.0);
const SCALE: Range = Range::new(-16.0, 16.0, 1.0);
const MIX: Range = Range::new(0.0, 1.0, 0.5);
const CLAMP_MODE: Range = Range::new(0.0, 2.0, 0.0);
const SUBNORMAL_FLOOR: f32 = 1e-30;

const OUT: usize = 2;
const OP_PARAM: usize = 2;
const SCALE_PARAM: usize = 3;
const OFFSET_PARAM: usize = 4;
const MIX_PARAM: usize = 5;
const CLAMP_PARAM: usize = 6;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        fallback(control_port("a", "A", In, Unit::Any)?),
        fallback(control_port("b", "B", In, Unit::Any)?),
        control_port("out", "Output", Out, Unit::Any)?,
    ];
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
    describe::<Math>("purloom.math", Either, 1, ports, params, build)
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(Math)
}

struct Math;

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

impl ModuleRuntime for Math {
    fn process(&mut self, io: &mut Io<'_>) {
        let param = |index: usize| io.param(index).to;
        let (a, b, mix) = (
            clean(io.control_in(0).to),
            clean(io.control_in(1).to),
            MIX.clamp(param(MIX_PARAM)),
        );
        let scaled = combine(param(OP_PARAM), a, b, mix) * SCALE.clamp(param(SCALE_PARAM));
        let value = scaled + OPERAND.clamp(param(OFFSET_PARAM));
        io.control_out(OUT, apply_clamp(value, param(CLAMP_PARAM)));
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        same::<Self>(previous).is_some()
    }
}
