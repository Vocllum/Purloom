use super::{at, describe, param, polarity, port, switch, Source};
use crate::modulator::{MacroSource, Polarity};
use crate::{Build, Curve, Dir, Domain, Io, ModuleDef, ScopeCap, Unit};

const VALUE: usize = 0;
const POLARITY: usize = 1;

pub(super) fn def() -> Option<ModuleDef> {
    let params = vec![
        param(
            "value",
            "Value",
            Unit::Bipolar,
            (-1.0, 1.0, 0.0),
            Curve::Linear,
        )?,
        switch("polarity", "Bipolar", 1.0)?,
    ];
    let ports = vec![port(
        "out",
        "Output",
        Domain::Control,
        Dir::Out,
        Unit::Bipolar,
    )?];
    describe::<Macro>("purloom.macro", ports, params, ScopeCap::Global, 1)
}

#[derive(Clone, Copy)]
struct Macro(MacroSource);

impl Source for Macro {
    const COUNT: usize = 2;

    fn create(_build: &Build<'_>) -> Self {
        Self(MacroSource::new(Polarity::Bipolar, 0.0))
    }

    fn configure(&mut self, values: &[f32]) {
        self.0.set_polarity(polarity(at(values, POLARITY)));
        self.0.set_value(at(values, VALUE));
    }

    fn drive(&mut self, _io: &Io<'_>) {}

    fn output(&self) -> f32 {
        self.0.output()
    }

    fn restart(&mut self) {
        self.0.reset();
    }
}
