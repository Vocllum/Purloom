use purloom_core::RateMap;
use purloom_engine::{PlanError, PlanNote, PlanTrack, RenderPlan};

use crate::Sketch;

pub fn compile(sketch: &Sketch, rate: &RateMap) -> Result<RenderPlan, PlanError> {
    let tracks = sketch
        .layers
        .iter()
        .map(|layer| PlanTrack {
            instrument: layer.instrument,
            gain: layer.gain,
            pan: layer.pan,
            notes: layer
                .strokes
                .iter()
                .flat_map(|stroke| stroke.interpret(sketch.harmony))
                .map(|note| {
                    let start = rate.frame_at(note.start);
                    let end = rate.frame_at(note.end());
                    PlanNote {
                        start,
                        length: (end - start).max(1),
                        pitch: note.pitch,
                        velocity: note.velocity,
                    }
                })
                .collect(),
        })
        .collect();
    RenderPlan::new(tracks)
}
