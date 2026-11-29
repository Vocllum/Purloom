mod adsr;
mod clock;
mod follower;
mod key;
mod lfo;
mod macro_source;
mod math;
mod random;
mod step;
mod velocity;

use std::fmt;

pub use adsr::AdsrSource;
pub use clock::{Clock, Phase, Rate};
pub use follower::FollowerSource;
pub use key::KeySource;
pub use lfo::{LfoSource, LfoWave};
pub use macro_source::MacroSource;
pub use math::{MathMode, MathOp, MathSource};
pub use random::{RandomMode, RandomSource};
pub use step::StepSource;
pub use velocity::VelocitySource;

pub const CONTROL_FRAMES: u32 = 32;
pub const MAX_STEPS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulatorError {
    InvalidStepCount,
}

impl fmt::Display for ModulatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidStepCount => "a step count must be between 1 and the maximum",
        })
    }
}

impl std::error::Error for ModulatorError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    Unipolar,
    Bipolar,
}

impl Polarity {
    pub fn min(self) -> f32 {
        match self {
            Self::Unipolar => 0.0,
            Self::Bipolar => -1.0,
        }
    }

    pub fn clamp(self, value: f32) -> f32 {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(self.min(), 1.0)
        }
    }

    pub fn from_unit(self, unit: f32) -> f32 {
        let unit = if unit.is_nan() {
            0.0
        } else {
            unit.clamp(0.0, 1.0)
        };
        match self {
            Self::Unipolar => unit,
            Self::Bipolar => unit * 2.0 - 1.0,
        }
    }

    pub fn from_bipolar(self, value: f32) -> f32 {
        let value = if value.is_nan() {
            0.0
        } else {
            value.clamp(-1.0, 1.0)
        };
        match self {
            Self::Unipolar => (value + 1.0) * 0.5,
            Self::Bipolar => value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    pub frames: u32,
    pub beats: f64,
}

impl Tick {
    pub fn new(frames: u32, beats: f64) -> Self {
        Self { frames, beats }
    }

    pub fn free(frames: u32) -> Self {
        Self { frames, beats: 0.0 }
    }
}
