use super::{control_port, describe, fallback, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const OPERAND: Range = Range::new(-16.0, 16.0, 0.0);
const OP: Range = Range::new(0.0, 5.0, 0.0);
const SCALE: Range = Range::new(-16.0, 16.0, 1.0);
const MIX: Range = Range::new(0.0, 1.0, 0.5);

const OUT: usize = 2;
const OP_PARAM: usize = 2;
const SCALE_PARAM: usize = 3;
const OFFSET_PARAM: usize = 4;
const MIX_PARAM: usize = 5;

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
    ];
    describe::<Math>("purloom.math", Either, 1, ports, params, build)
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(Math)
}

struct Math;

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

impl ModuleRuntime for Math {
    fn process(&mut self, io: &mut Io<'_>) {
        let param = |index: usize| io.param(index).to;
        let (a, b, mix) = (
            io.control_in(0).to,
            io.control_in(1).to,
            MIX.clamp(param(MIX_PARAM)),
        );
        let scaled = combine(param(OP_PARAM), a, b, mix) * SCALE.clamp(param(SCALE_PARAM));
        let value = scaled + OPERAND.clamp(param(OFFSET_PARAM));
        io.control_out(OUT, if value.is_nan() { 0.0 } else { value });
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        same::<Self>(previous).is_some()
    }
}
