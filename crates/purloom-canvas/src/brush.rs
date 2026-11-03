use purloom_core::Tick;

use crate::CanvasError;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Brush {
    Melody { step: Tick, gate: f32 },
    Chord { step: Tick, voices: u8 },
    Scatter { density: f32, spread: f32 },
    Pulse { step: Tick, accent_every: u8 },
}

impl Brush {
    pub fn validate(self) -> Result<Self, CanvasError> {
        let valid = match self {
            Self::Melody { step, gate } => step.0 > 0 && gate > 0.0 && gate <= 1.0,
            Self::Chord { step, voices } => step.0 > 0 && (1..=6).contains(&voices),
            Self::Scatter { density, spread } => {
                density.is_finite() && density >= 0.0 && spread.is_finite() && spread >= 0.0
            }
            Self::Pulse { step, accent_every } => step.0 > 0 && accent_every > 0,
        };
        if valid {
            Ok(self)
        } else {
            Err(CanvasError::InvalidBrush)
        }
    }
}
