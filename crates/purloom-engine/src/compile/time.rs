use purloom_core::{Clip, RateMap};

use super::DiagnosticKind;
use crate::plan::MAX_PLAN_FRAMES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub start: i64,
    pub pcm_start: u64,
    pub frames: u64,
}

fn nearest_frame(frame: i128, engine_rate: u32, native_rate: u32) -> i128 {
    let (engine, native) = (i128::from(engine_rate), i128::from(native_rate));
    (2 * frame * engine + native).div_euclid(2 * native)
}

pub fn place_clip(
    view: &RateMap,
    clip: &Clip,
    native_rate: u32,
    available: u64,
) -> Result<Placement, DiagnosticKind> {
    if native_rate == 0 {
        return Err(DiagnosticKind::ClipOutOfRange);
    }
    let offset = i128::from(clip.source_offset);
    let first = nearest_frame(offset, view.rate(), native_rate);
    let last = nearest_frame(
        offset + i128::from(clip.source_frames),
        view.rate(),
        native_rate,
    );
    let frames = last - first;
    if frames <= 0 {
        return Err(DiagnosticKind::ClipTooShort);
    }
    let start = i128::from(view.frame_at(clip.start));
    if clip.source_offset < 0
        || last > i128::from(available)
        || start < 0
        || start + frames > i128::from(MAX_PLAN_FRAMES)
    {
        return Err(DiagnosticKind::ClipOutOfRange);
    }
    Ok(Placement {
        start: start as i64,
        pcm_start: first as u64,
        frames: frames as u64,
    })
}
