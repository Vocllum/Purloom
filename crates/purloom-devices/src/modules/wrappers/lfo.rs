use super::{at, describe, level, param, polarity, port, rate, switch, timing, Source};
use crate::modulator::{LfoSource, LfoWave};
use crate::{Build, Curve, Dir, Domain, Io, ModuleDef, ScopeCap, Unit};

const WAVE: usize = 3;
const PHASE: usize = 4;
const POLARITY: usize = 5;

pub(super) fn def() -> Option<ModuleDef> {
    let mut params = timing()?;
    params.extend([
        param(
            "wave",
            "Wave",
            Unit::Unitless,
            (0.0, 4.0, 0.0),
            Curve::Stepped { levels: 5 },
        )?,
        param(
            "phase",
            "Phase",
            Unit::Unitless,
            (0.0, 1.0, 0.0),
            Curve::Linear,
        )?,
        switch("polarity", "Bipolar", 1.0)?,
    ]);
    let ports = vec![port(
        "out",
        "Output",
        Domain::Control,
        Dir::Out,
        Unit::Bipolar,
    )?];
    describe::<Lfo>("purloom.lfo", ports, params, ScopeCap::Either, 3)
}

#[derive(Clone, Copy)]
struct Lfo(LfoSource);

impl Source for Lfo {
    const COUNT: usize = 6;

    fn create(build: &Build<'_>) -> Self {
        Self(LfoSource::new(build.rate as f32))
    }

    fn configure(&mut self, values: &[f32]) {
        self.0.set_rate(rate(values));
        self.0.set_wave(match level(at(values, WAVE), 4) {
            0 => LfoWave::Sine,
            1 => LfoWave::Triangle,
            2 => LfoWave::SawUp,
            3 => LfoWave::SawDown,
            _ => LfoWave::Square,
        });
        self.0.set_phase_offset(at(values, PHASE));
        self.0.set_polarity(polarity(at(values, POLARITY)));
    }

    fn drive(&mut self, io: &Io<'_>) {
        if let Some(tick) = io.tick() {
            self.0.advance(tick);
        }
    }

    fn output(&self) -> f32 {
        self.0.output()
    }

    fn restart(&mut self) {
        self.0.reset();
    }
}
