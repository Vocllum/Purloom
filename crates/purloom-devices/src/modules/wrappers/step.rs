use super::{at, describe, level, param, polarity, port, rate, switch, timing, Source};
use crate::modulator::{StepSource, MAX_STEPS};
use crate::{Build, Curve, Dir, Domain, Io, ModuleDef, ScopeCap, Unit};

const LENGTH: usize = 3;
const GLIDE: usize = 4;
const POLARITY: usize = 5;
const FIRST: usize = 6;

pub(super) fn def() -> Option<ModuleDef> {
    let mut params = timing()?;
    params.extend([
        param(
            "length",
            "Length",
            Unit::Unitless,
            (1.0, MAX_STEPS as f32, 16.0),
            Curve::Stepped {
                levels: MAX_STEPS as u16,
            },
        )?,
        param(
            "glide",
            "Glide",
            Unit::Unitless,
            (0.0, 1.0, 0.0),
            Curve::Linear,
        )?,
        switch("polarity", "Bipolar", 0.0)?,
    ]);
    for number in 1..=MAX_STEPS {
        params.push(param(
            &format!("step{number}"),
            &format!("Step {number}"),
            Unit::Unitless,
            (0.0, 1.0, 0.0),
            Curve::Linear,
        )?);
    }
    let ports = vec![port(
        "out",
        "Output",
        Domain::Control,
        Dir::Out,
        Unit::Unitless,
    )?];
    describe::<Step>("purloom.step", ports, params, ScopeCap::Either, 2)
}

#[derive(Clone, Copy)]
struct Step(Option<StepSource>);

impl Source for Step {
    const COUNT: usize = FIRST + MAX_STEPS;

    fn create(build: &Build<'_>) -> Self {
        Self(StepSource::new(build.rate as f32, 1).ok())
    }

    fn configure(&mut self, values: &[f32]) {
        let Some(source) = &mut self.0 else {
            return;
        };
        source.set_rate(rate(values));
        source.set_length(level(at(values, LENGTH), MAX_STEPS));
        source.set_glide(at(values, GLIDE));
        source.set_polarity(polarity(at(values, POLARITY)));
        for index in 0..MAX_STEPS {
            source.set_step(index, at(values, FIRST + index));
        }
    }

    fn drive(&mut self, io: &Io<'_>) {
        if let (Some(source), Some(tick)) = (&mut self.0, io.tick()) {
            source.advance(tick);
        }
    }

    fn output(&self) -> f32 {
        self.0.map_or(0.0, |source| source.output())
    }

    fn restart(&mut self) {
        if let Some(source) = &mut self.0 {
            source.reset();
        }
    }
}
