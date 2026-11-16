use purloom_gfx::{Color, Point, Rect};

use crate::timeline::{MeterEntry, Viewport};
use crate::{Modifiers, Scroll};

use super::gesture::{Press, Shown};
use super::layout::ArrangementLayout;

#[derive(Clone, Debug, PartialEq)]
pub struct TrackView {
    pub id: u64,
    pub name: String,
    pub color: Color,
    pub selected: bool,
    pub mute: bool,
    pub solo: bool,
    /// Linear gain, 0 to 4.
    pub gain: f32,
    /// -1 (left) to 1 (right).
    pub pan: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipLook {
    Normal,
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WaveLook {
    Absent,
    Loading,
    /// `values[k]` is the (min, max) in -1 to 1 of pixel column `first + k` counted from the viewport's left edge.
    Columns {
        first: i32,
        values: Vec<Option<(f32, f32)>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipView {
    pub id: u64,
    pub track: usize,
    pub start: i64,
    pub end: i64,
    pub name: String,
    pub selected: bool,
    pub look: ClipLook,
    pub wave: WaveLook,
    pub dimmed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ghost {
    pub track: usize,
    pub start: i64,
    pub end: i64,
    pub copy: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArrangementView {
    pub tracks: Vec<TrackView>,
    pub clips: Vec<ClipView>,
    pub viewport: Viewport,
    pub meters: Vec<MeterEntry>,
    pub grid_step: i64,
    pub playhead: Option<i64>,
    pub play_start: i64,
    pub loop_range: Option<(i64, i64)>,
    pub loop_enabled: bool,
    pub content_ticks: f64,
    pub ghosts: Vec<Ghost>,
    pub guide: Option<i64>,
}

/// Kept by the caller across frames; it owns the vertical scroll position, the scrollbar drags and the clip gesture in progress.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArrangementState {
    pub(super) horizontal: Scroll,
    pub(super) vertical: Scroll,
    pub(super) press: Option<Press>,
    pub(super) shown: Vec<Shown>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragPhase {
    Begin,
    Update,
    End,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipEdge {
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContextTarget {
    Clip(u64),
    Empty { track: Option<usize>, tick: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArrangementAction {
    /// `anchor_px` counts from the timeline's left edge.
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
    ScrollRows {
        top_px: f32,
    },
    ClickClip {
        clip: u64,
        modifiers: Modifiers,
    },
    ClickEmpty {
        /// `None` below the last track.
        track: Option<usize>,
        tick: f64,
        modifiers: Modifiers,
    },
    ClipDrag {
        clip: u64,
        phase: DragPhase,
        /// The tick under the pointer minus the tick under the press, never snapped and not refined by Shift.
        delta_ticks: f64,
        /// Track under the pointer minus the clip's track, limited to the existing tracks.
        delta_rows: i32,
        modifiers: Modifiers,
    },
    Trim {
        clip: u64,
        edge: ClipEdge,
        phase: DragPhase,
        /// The tick under the pointer, never snapped.
        tick: f64,
        modifiers: Modifiers,
    },
    Marquee {
        tick_from: f64,
        tick_to: f64,
        row_from: usize,
        row_to: usize,
        modifiers: Modifiers,
    },
    ContextMenu {
        target: ContextTarget,
        at: Point,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArrangementOutput {
    pub actions: Vec<ArrangementAction>,
    pub clips: Vec<(u64, Rect)>,
    pub headers: Vec<(usize, Rect)>,
    pub overlaps: usize,
    pub layout: ArrangementLayout,
}
