use purloom_core::Tick;

use crate::{interpret, Brush, CanvasError, Gesture, Harmony};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StrokeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteEvent {
    pub start: Tick,
    pub length: Tick,
    pub pitch: u8,
    pub velocity: f32,
}

impl NoteEvent {
    pub fn end(&self) -> Tick {
        Tick(self.start.0.saturating_add(self.length.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    id: StrokeId,
    brush: Brush,
    gesture: Gesture,
}

impl Stroke {
    pub fn new(id: StrokeId, brush: Brush, gesture: Gesture) -> Result<Self, CanvasError> {
        Ok(Self {
            id,
            brush: brush.validate()?,
            gesture,
        })
    }

    pub fn id(&self) -> StrokeId {
        self.id
    }

    pub fn brush(&self) -> Brush {
        self.brush
    }

    pub fn gesture(&self) -> &Gesture {
        &self.gesture
    }

    pub fn tick_span(&self) -> (Tick, Tick) {
        self.gesture.tick_span()
    }

    pub fn pitch_range(&self) -> (f32, f32) {
        self.gesture.pitch_range()
    }

    pub fn with_brush(&self, brush: Brush) -> Result<Self, CanvasError> {
        Self::new(self.id, brush, self.gesture.clone())
    }

    /// Returns notes ordered by start and pitch.
    pub fn interpret(&self, harmony: Harmony) -> Vec<NoteEvent> {
        interpret::interpret(self, harmony)
    }
}
