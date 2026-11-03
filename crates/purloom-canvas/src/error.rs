use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasError {
    EmptyGesture,
    NonFiniteGesture,
    NegativeTick,
    InvalidBrush,
    PitchClass,
}

impl fmt::Display for CanvasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EmptyGesture => "a gesture needs at least one point",
            Self::NonFiniteGesture => "gesture pitch and pressure must be finite",
            Self::NegativeTick => "gesture points cannot start before the timeline",
            Self::InvalidBrush => "brush settings are out of range",
            Self::PitchClass => "a pitch class must be between 0 and 11",
        })
    }
}

impl std::error::Error for CanvasError {}
