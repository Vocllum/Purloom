use purloom_gfx::{Color, Point, Rect};

use crate::timeline::{MeterEntry, Viewport};
use crate::views::launcher::DockedLauncherState;
use crate::{Modifiers, Scroll};

use super::controls::Grip;
use super::docked::DockedGestureState;
use super::gesture::{Press, Shown};
use super::layout::ArrangementLayout;
use super::loops::{Band, BarPress};
use super::nav_motion::NavMotion;
use super::ruler_press::RulerPress;
use super::tools::ArrangeTool;
use super::tracks::{Cell, HeaderPress};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteMark {
    pub start: i64,
    pub end: i64,
    pub key: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotesLook {
    pub marks: Vec<NoteMark>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WaveLook {
    Absent,
    Loading,
    Notes(NotesLook),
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
    pub loop_preview: Option<(i64, i64)>,
}

/// Kept by the caller across frames; it owns the scroll positions, the gestures in progress (clip, ruler, loop bar, header and control) and the regions of the previous frame they pick from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArrangementState {
    pub(super) horizontal: Scroll,
    pub(super) vertical: Scroll,
    pub(super) press: Option<Press>,
    pub(super) shown: Vec<Shown>,
    pub(super) ruler: Option<RulerPress>,
    pub(super) bar: Option<BarPress>,
    pub(super) band: Option<Band>,
    pub(super) header: Option<HeaderPress>,
    pub(super) cells: Vec<Cell>,
    pub(super) grip: Option<Grip>,
    pub(super) launcher: DockedLauncherState,
    pub(super) tool: ArrangeTool,
    pub(super) nav_motion: NavMotion,
    pub(super) docked_gesture: DockedGestureState,
}

impl ArrangementState {
    /// The vertical scroll offset of the track rows in logical pixels.
    pub fn scroll_rows(&self) -> f32 {
        self.vertical.offset
    }

    /// A negative or non-finite offset counts as 0; the view clamps the rest against its content.
    pub fn set_scroll_rows(&mut self, top_px: f32) {
        self.vertical.offset = if top_px.is_finite() {
            top_px.max(0.0)
        } else {
            0.0
        };
    }

    #[allow(dead_code)]
    pub fn tool(&self) -> ArrangeTool {
        self.tool
    }

    #[allow(dead_code)]
    pub fn set_tool(&mut self, tool: ArrangeTool) {
        self.tool = tool;
    }

    #[allow(dead_code)]
    pub fn launcher(&self) -> &DockedLauncherState {
        &self.launcher
    }

    #[allow(dead_code)]
    pub fn launcher_mut(&mut self) -> &mut DockedLauncherState {
        &mut self.launcher
    }

    #[allow(dead_code)]
    pub fn nav_motion(&self) -> &NavMotion {
        &self.nav_motion
    }

    #[allow(dead_code)]
    pub fn nav_motion_mut(&mut self) -> &mut NavMotion {
        &mut self.nav_motion
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopGrab {
    New,
    Move,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlPhase {
    Begin,
    Update,
    End,
    /// The track may be gone, and then the action keeps the last row it had.
    Cancel,
    Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContextTarget {
    Clip(u64),
    Empty { track: Option<usize>, tick: f64 },
    Track(usize),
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
    SetPlayStart {
        /// The tick under the pointer at the release, never snapped.
        tick: f64,
    },
    Loop {
        grab: LoopGrab,
        phase: DragPhase,
        /// The tick under the pointer at the press; `to_tick` is the one under it now.
        from_tick: f64,
        to_tick: f64,
        modifiers: Modifiers,
    },
    ClickTrack {
        track: usize,
        modifiers: Modifiers,
    },
    RenameTrack {
        track: usize,
    },
    ToggleMute {
        track: usize,
    },
    ToggleSolo {
        track: usize,
        modifiers: Modifiers,
    },
    SetGain {
        track: usize,
        /// Linear, 0 to 4.
        gain: f32,
        phase: ControlPhase,
    },
    SetPan {
        track: usize,
        /// -1 (left) to 1 (right).
        pan: f32,
        phase: ControlPhase,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArrangementOutput {
    pub actions: Vec<ArrangementAction>,
    pub clips: Vec<(u64, Rect)>,
    pub headers: Vec<(usize, Rect)>,
    pub overlaps: usize,
    pub layout: ArrangementLayout,
    pub opened: Vec<u64>,
}
