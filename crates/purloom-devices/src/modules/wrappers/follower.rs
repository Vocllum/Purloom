use super::{at, describe, param, port, Source};
use crate::modulator::FollowerSource;
use crate::{Build, Curve, Dir, Domain, Io, ModuleDef, ScopeCap, Unit};

const ATTACK: usize = 0;
const RELEASE: usize = 1;
const GAIN: usize = 2;
const LIMIT: f32 = 16.0;

pub(super) fn def() -> Option<ModuleDef> {
    let params = vec![
        param(
            "attack",
            "Attack",
            Unit::Seconds,
            (0.001, 10.0, 0.01),
            Curve::Exponential,
        )?,
        param(
            "release",
            "Release",
            Unit::Seconds,
            (0.001, 10.0, 0.1),
            Curve::Exponential,
        )?,
        param("gain", "Gain", Unit::Ratio, (0.0, 16.0, 1.0), Curve::Linear)?,
    ];
    let ports = vec![
        port("in", "Input", Domain::Audio, Dir::In, Unit::Unitless)?,
        port("out", "Output", Domain::Control, Dir::Out, Unit::Unitless)?,
    ];
    describe::<Follower>("purloom.follower", ports, params, ScopeCap::Either, 6)
}

#[derive(Clone, Copy)]
struct Follower(FollowerSource);

impl Source for Follower {
    const COUNT: usize = 3;
    const OUT: usize = 1;

    fn create(build: &Build<'_>) -> Self {
        Self(FollowerSource::new(build.rate as f32))
    }

    fn configure(&mut self, values: &[f32]) {
        self.0.set_attack(at(values, ATTACK));
        self.0.set_release(at(values, RELEASE));
        self.0.set_gain(at(values, GAIN));
    }

    fn drive(&mut self, io: &Io<'_>) {
        let audio = io.audio_in(0, 0);
        for index in 0..io.frames() {
            let sample = audio.get(index).copied().unwrap_or(0.0);
            let limited = if sample.is_finite() {
                sample.clamp(-LIMIT, LIMIT)
            } else {
                0.0
            };
            self.0.process(&[limited]);
        }
    }

    fn output(&self) -> f32 {
        self.0.output()
    }

    fn restart(&mut self) {
        self.0.reset();
    }
}
