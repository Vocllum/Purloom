#![allow(dead_code)]

use purloom_gfx::{Point, Rect};

use crate::theme::{CLIP_NAME_HEIGHT, EDGE_HANDLE_PX};
use crate::{CursorIcon, Modifiers};

use super::tools::ArrangeTool;

pub const MIN_HANDLED_CLIP_PX: f32 = 12.0;
pub const HANDLE_BODY_GAP_PX: f32 = 2.0;
pub const EDGE_SLOP_PX: f32 = 4.0;
pub const FADE_HANDLE_PX: f32 = 8.0;
pub const FADE_HANDLE_HIT_SLOP_PX: f32 = 4.0;
pub const GAIN_STRIP_HALF_PX: f32 = 3.0;
pub const CLIP_GAIN_MIN_DB: f32 = -24.0;
pub const CLIP_GAIN_MAX_DB: f32 = 12.0;
const MIN_FADE_CLIP_PX: f32 = 28.0;
const MIN_LOOP_CLIP_PX: f32 = 18.0;
const MIN_GAIN_CLIP_HEIGHT_PX: f32 = 36.0;

/// Interactive hit-test zones on a commercial arranger clip (Blueprint §3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipZone {
    Header,
    Body,
    TrimStart,
    TrimEnd,
    FadeIn,
    FadeOut,
    LoopLen,
    Gain,
}

impl ClipZone {
    pub const fn cursor(self, held: bool, tool: ArrangeTool) -> Option<CursorIcon> {
        match tool {
            ArrangeTool::Range | ArrangeTool::Slice | ArrangeTool::Erase | ArrangeTool::Draw => {
                return Some(CursorIcon::Default);
            }
            ArrangeTool::Pointer => {}
        }
        match self {
            Self::TrimStart | Self::TrimEnd | Self::FadeIn | Self::FadeOut | Self::LoopLen => {
                Some(CursorIcon::ResizeHorizontal)
            }
            Self::Gain => Some(if held {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            }),
            Self::Body | Self::Header => Some(if held {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            }),
        }
    }
}

/// Geometry snapshot of one drawn clip used for multi-zone hit-testing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipZoneGeometry {
    pub rect: Rect,
    pub visible: Rect,
    pub fade_in_px: f32,
    pub fade_out_px: f32,
    pub gain_db: f32,
    pub has_loop: bool,
    pub show_handles: bool,
}

impl ClipZoneGeometry {
    pub fn simple(rect: Rect, visible: Rect) -> Self {
        Self {
            rect,
            visible,
            fade_in_px: 0.0,
            fade_out_px: 0.0,
            gain_db: 0.0,
            has_loop: false,
            show_handles: true,
        }
    }
}

/// Computes the horizontal handle width for a clip, shrinking to maintain a body gap and
/// vanishing entirely below `MIN_HANDLED_CLIP_PX` (12px).
pub fn edge_handle_width(clip_width: f32) -> f32 {
    if !clip_width.is_finite() || clip_width < MIN_HANDLED_CLIP_PX {
        0.0
    } else {
        EDGE_HANDLE_PX.min(((clip_width - HANDLE_BODY_GAP_PX) / 2.0).floor())
    }
}

/// Maps a clip gain in dB (`[-24.0, +12.0]`) to a logical Y coordinate inside the clip body.
pub fn gain_line_y(clip_rect: Rect, gain_db: f32) -> f32 {
    let body_top = clip_rect.y + CLIP_NAME_HEIGHT + 2.0;
    let body_bottom = (clip_rect.bottom() - 2.0).max(body_top + 1.0);
    let db = if gain_db.is_finite() {
        gain_db.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB)
    } else {
        0.0
    };
    let frac = (db - CLIP_GAIN_MIN_DB) / (CLIP_GAIN_MAX_DB - CLIP_GAIN_MIN_DB);
    body_bottom - frac * (body_bottom - body_top)
}

/// Inverse mapping from logical Y inside the clip body to clip gain in dB (`[-24.0, +12.0]`).
pub fn y_to_gain_db(clip_rect: Rect, y: f32) -> f32 {
    let body_top = clip_rect.y + CLIP_NAME_HEIGHT + 2.0;
    let body_bottom = (clip_rect.bottom() - 2.0).max(body_top + 1.0);
    if !y.is_finite() {
        return 0.0;
    }
    let frac = ((body_bottom - y) / (body_bottom - body_top)).clamp(0.0, 1.0);
    CLIP_GAIN_MIN_DB + frac * (CLIP_GAIN_MAX_DB - CLIP_GAIN_MIN_DB)
}

/// Hit rectangle for the top-left Fade-In handle (8×8 visual, expanded with hit slop).
pub fn fade_in_handle_rect(geom: &ClipZoneGeometry) -> Option<Rect> {
    if !geom.show_handles || geom.rect.width < MIN_FADE_CLIP_PX {
        return None;
    }
    let fade_px = if geom.fade_in_px.is_finite() {
        geom.fade_in_px.clamp(0.0, geom.rect.width * 0.5)
    } else {
        0.0
    };
    let x = geom.rect.x + fade_px.min((geom.rect.width - FADE_HANDLE_PX).max(0.0));
    Some(Rect::new(
        x - FADE_HANDLE_HIT_SLOP_PX * 0.5,
        geom.rect.y - FADE_HANDLE_HIT_SLOP_PX * 0.5,
        FADE_HANDLE_PX + FADE_HANDLE_HIT_SLOP_PX,
        FADE_HANDLE_PX + FADE_HANDLE_HIT_SLOP_PX,
    ))
}

/// Hit rectangle for the top-right Fade-Out handle (8×8 visual, expanded with hit slop).
pub fn fade_out_handle_rect(geom: &ClipZoneGeometry) -> Option<Rect> {
    if !geom.show_handles || geom.rect.width < MIN_FADE_CLIP_PX {
        return None;
    }
    let fade_px = if geom.fade_out_px.is_finite() {
        geom.fade_out_px.clamp(0.0, geom.rect.width * 0.5)
    } else {
        0.0
    };
    let x = (geom.rect.right() - fade_px - FADE_HANDLE_PX).max(geom.rect.x);
    Some(Rect::new(
        x - FADE_HANDLE_HIT_SLOP_PX * 0.5,
        geom.rect.y - FADE_HANDLE_HIT_SLOP_PX * 0.5,
        FADE_HANDLE_PX + FADE_HANDLE_HIT_SLOP_PX,
        FADE_HANDLE_PX + FADE_HANDLE_HIT_SLOP_PX,
    ))
}

/// Resolves the interactive `ClipZone` under `at` for the given `tool` and `mods`.
///
/// Returns `None` if `at` is outside the clip (including edge slop) or if `ArrangeTool::Range`
/// takes precedence over individual clip handles so cross-track range sweeps work smoothly.
pub fn pick_clip_zone(
    geom: &ClipZoneGeometry,
    at: Point,
    tool: ArrangeTool,
    mods: Modifiers,
) -> Option<ClipZone> {
    if !(at.x.is_finite() && at.y.is_finite()) || geom.visible.is_empty() {
        return None;
    }

    // In Range mode, sweeps span across clips cleanly instead of grabbing clip handles.
    if tool == ArrangeTool::Range {
        return None;
    }

    let edge = edge_handle_width(geom.rect.width);
    let inside_visible = geom.visible.contains(at);

    // Check invisible ±4px outer edge slop ONLY when Pointer tool is active and handles exist.
    let near_y = at.y >= geom.visible.y && at.y <= geom.visible.bottom();
    let in_left_slop = tool == ArrangeTool::Pointer
        && edge > 0.0
        && near_y
        && at.x >= geom.rect.x - EDGE_SLOP_PX
        && at.x < geom.rect.x + edge;
    let in_right_slop = tool == ArrangeTool::Pointer
        && edge > 0.0
        && near_y
        && at.x >= geom.rect.right() - edge
        && at.x <= geom.rect.right() + EDGE_SLOP_PX;

    if !inside_visible && !in_left_slop && !in_right_slop {
        return None;
    }

    // Slice / Erase / Draw operate uniformly on the clip body.
    if tool != ArrangeTool::Pointer {
        return inside_visible.then_some(ClipZone::Body);
    }

    // Narrow clips (< 12px) expose body only.
    if edge <= 0.0 {
        return Some(ClipZone::Body);
    }

    // 1. Fade-In / Fade-Out top-corner handles take priority when shown.
    if let Some(fade_in_hit) = fade_in_handle_rect(geom) {
        if fade_in_hit.contains(at) {
            return Some(ClipZone::FadeIn);
        }
    }
    if let Some(fade_out_hit) = fade_out_handle_rect(geom) {
        if fade_out_hit.contains(at) {
            return Some(ClipZone::FadeOut);
        }
    }

    // 2. Right edge: upper half is LoopLen when loop is active; lower half (or non-looped) is TrimEnd.
    if in_right_slop {
        let mid_y = geom.rect.y + geom.rect.height * 0.5;
        if geom.has_loop && geom.rect.width >= MIN_LOOP_CLIP_PX && at.y < mid_y {
            return Some(ClipZone::LoopLen);
        }
        return Some(ClipZone::TrimEnd);
    }

    // 3. Left edge: TrimStart.
    if in_left_slop {
        return Some(ClipZone::TrimStart);
    }

    // 4. Gain strip: 6px vertical band around the gain line when Alt is held over the body
    //    (or when clip is tall enough and gain is explicitly adjusted away from 0 dB).
    let in_header = at.y < geom.rect.y + CLIP_NAME_HEIGHT;
    if !in_header && geom.rect.height >= MIN_GAIN_CLIP_HEIGHT_PX {
        let gy = gain_line_y(geom.rect, geom.gain_db);
        let gain_active = mods.alt || geom.gain_db.abs() >= 0.05;
        if gain_active && (at.y - gy).abs() <= GAIN_STRIP_HALF_PX {
            return Some(ClipZone::Gain);
        }
    }

    // 5. Header strip vs Body.
    if in_header {
        Some(ClipZone::Header)
    } else {
        Some(ClipZone::Body)
    }
}
