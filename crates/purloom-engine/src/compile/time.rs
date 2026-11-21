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

pub(super) fn edge_fade_frames(rate: u32, milliseconds: f64, clip_frames: u64) -> u32 {
    let wanted = (f64::from(rate) * milliseconds / 1_000.0).round();
    let wanted = if wanted > 0.0 {
        wanted.min(f64::from(u32::MAX)) as u32
    } else {
        0
    };
    wanted.min(u32::try_from(clip_frames / 2).unwrap_or(u32::MAX))
}

pub fn place_clip(
    view: &RateMap,
    clip: &Clip,
    native_rate: u32,
    available: u64,
) -> Result<Placement, DiagnosticKind> {
    let (pcm_start, frames) = source_slice(clip, view.rate(), native_rate, available)?;
    let start = view.frame_at(clip.start);
    if start < 0 || i128::from(start) + i128::from(frames) > i128::from(MAX_PLAN_FRAMES) {
        return Err(DiagnosticKind::ClipOutOfRange);
    }
    Ok(Placement {
        start,
        pcm_start,
        frames,
    })
}

pub(super) fn source_slice(
    clip: &Clip,
    rate: u32,
    native_rate: u32,
    available: u64,
) -> Result<(u64, u64), DiagnosticKind> {
    if native_rate == 0 {
        return Err(DiagnosticKind::ClipOutOfRange);
    }
    let offset = i128::from(clip.source_offset);
    let first = nearest_frame(offset, rate, native_rate);
    let last = nearest_frame(offset + i128::from(clip.source_frames), rate, native_rate);
    let frames = last - first;
    if frames <= 0 {
        return Err(DiagnosticKind::ClipTooShort);
    }
    if clip.source_offset < 0 || last > i128::from(available) {
        return Err(DiagnosticKind::ClipOutOfRange);
    }
    Ok((first as u64, frames as u64))
}
