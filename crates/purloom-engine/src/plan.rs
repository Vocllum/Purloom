use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Instrument {
    Bell,
    Pluck,
    Pad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanNote {
    pub start: i64,
    pub length: i64,
    pub pitch: u8,
    pub velocity: f32,
}

impl PlanNote {
    pub fn end(&self) -> i64 {
        self.start.saturating_add(self.length)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanTrack {
    pub instrument: Instrument,
    pub gain: f32,
    pub pan: f32,
    pub notes: Vec<PlanNote>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Gain,
    Pan,
    NoteStart,
    NoteLength,
    Velocity,
    Pitch,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gain => "track gain must be finite and not negative",
            Self::Pan => "track pan must be between -1 and 1",
            Self::NoteStart => "notes cannot start before frame 0",
            Self::NoteLength => "notes must last at least one frame",
            Self::Velocity => "note velocity must be between 0 and 1",
            Self::Pitch => "note pitch must be between 0 and 127",
        })
    }
}

impl std::error::Error for PlanError {}

/// Per-track notes in sample frames, sorted by start.
#[derive(Clone, Debug)]
pub struct RenderPlan {
    pub(crate) tracks: Vec<PlanTrack>,
    pub(crate) cursors: Vec<usize>,
}

impl RenderPlan {
    pub fn new(mut tracks: Vec<PlanTrack>) -> Result<Self, PlanError> {
        for track in &mut tracks {
            validate(track)?;
            track.notes.sort_by_key(|note| note.start);
        }
        let cursors = vec![0; tracks.len()];
        Ok(Self { tracks, cursors })
    }

    pub fn empty() -> Self {
        Self {
            tracks: Vec::new(),
            cursors: Vec::new(),
        }
    }

    pub fn tracks(&self) -> &[PlanTrack] {
        &self.tracks
    }

    pub fn end(&self) -> i64 {
        self.tracks
            .iter()
            .flat_map(|track| &track.notes)
            .map(PlanNote::end)
            .max()
            .unwrap_or(0)
    }
}

fn validate(track: &PlanTrack) -> Result<(), PlanError> {
    if !track.gain.is_finite() || track.gain < 0.0 {
        return Err(PlanError::Gain);
    }
    if !(-1.0..=1.0).contains(&track.pan) {
        return Err(PlanError::Pan);
    }
    for note in &track.notes {
        if note.start < 0 {
            return Err(PlanError::NoteStart);
        }
        if note.length <= 0 {
            return Err(PlanError::NoteLength);
        }
        if !(0.0..=1.0).contains(&note.velocity) {
            return Err(PlanError::Velocity);
        }
        if note.pitch > 127 {
            return Err(PlanError::Pitch);
        }
    }
    Ok(())
}
