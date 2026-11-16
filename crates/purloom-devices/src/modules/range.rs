use super::{control_port, describe, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const LOW: Range = Range::new(-16.0, 16.0, 0.0);
const HIGH: Range = Range::new(-16.0, 16.0, 1.0);

const OUT: usize = 1;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        control_port("in", "Input", In, Unit::Any)?,
        control_port("out", "Output", Out, Unit::Any)?,
    ];
    let linear = |range: Range, id, name| range.definition(id, name, Unit::Any, Curve::Linear);
    let params = vec![
        linear(LOW, "in_min", "Input minimum"),
        linear(HIGH, "in_max", "Input maximum"),
        linear(LOW, "out_min", "Output minimum"),
        linear(HIGH, "out_max", "Output maximum"),
    ];
    describe::<Rescale>("purloom.range", Either, 1, ports, params, build)
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(Rescale)
}

struct Rescale;

fn rescale(x: f32, in_min: f64, in_max: f64, out_min: f64, out_max: f64) -> f32 {
    let span = in_max - in_min;
    if !x.is_finite() || span == 0.0 {
        return out_min as f32;
    }
    let t = ((f64::from(x) - in_min) / span).clamp(0.0, 1.0);
    (out_min * (1.0 - t) + out_max * t) as f32
}

impl ModuleRuntime for Rescale {
    fn process(&mut self, io: &mut Io<'_>) {
        let param = |index: usize, range: Range| f64::from(range.clamp(io.param(index).to));
        let (in_min, in_max) = (param(0, LOW), param(1, HIGH));
        let (out_min, out_max) = (param(2, LOW), param(3, HIGH));
        let value = rescale(io.control_in(0).to, in_min, in_max, out_min, out_max);
        io.control_out(OUT, value);
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        same::<Self>(previous).is_some()
    }
}
