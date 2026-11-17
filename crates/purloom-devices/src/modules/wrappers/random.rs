use std::mem;

use super::{at, describe, level, polarity, port, rate, switch, timing, Source};
use crate::modulator::{RandomMode, RandomSource};
use crate::{Build, Dir, Domain, Io, ModuleDef, ScopeCap, Unit};

const MODE: usize = 3;
const POLARITY: usize = 4;

pub(super) fn def() -> Option<ModuleDef> {
    let mut params = timing()?;
    params.extend([
        switch("mode", "Smooth", 0.0)?,
        switch("polarity", "Bipolar", 1.0)?,
    ]);
    let ports = vec![port(
        "out",
        "Output",
        Domain::Control,
        Dir::Out,
        Unit::Bipolar,
    )?];
    describe::<Random>("purloom.random", ports, params, ScopeCap::Either, 2)
}

#[derive(Clone, Copy)]
struct Random {
    source: RandomSource,
    seed: u64,
}

impl Source for Random {
    const COUNT: usize = 5;

    fn create(build: &Build<'_>) -> Self {
        let seed = (build.instance << 16) | u64::from(build.voice);
        Self {
            source: RandomSource::new(build.rate as f32, seed),
            seed,
        }
    }

    fn configure(&mut self, values: &[f32]) {
        self.source.set_rate(rate(values));
        self.source.set_mode(match level(at(values, MODE), 1) {
            0 => RandomMode::SampleHold,
            _ => RandomMode::Smooth,
        });
        self.source.set_polarity(polarity(at(values, POLARITY)));
    }

    fn drive(&mut self, io: &Io<'_>) {
        if let Some(tick) = io.tick() {
            self.source.advance(tick);
        }
    }

    fn output(&self) -> f32 {
        self.source.output()
    }

    fn restart(&mut self) {
        self.source.reset();
    }

    fn adopt(&mut self, previous: &mut Self) {
        mem::swap(&mut self.source, &mut previous.source);
        self.source.set_seed(self.seed);
    }
}
