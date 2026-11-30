use std::collections::BTreeSet;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

use super::touch::{finite, OrderedStroke, Pad, Stroke, TapPress};
use super::{ClipEdge, ControlPhase, DragPhase};
use crate::icons::draw_icon;
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    best_text_on, composite_over, RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, TEXT_10, TEXT_11,
};
use crate::timeline::{ruler, snap, MeterEntry, RulerLevel, SnapSettings, Viewport, MAX_TICK};
use crate::{Align, Axis, Button, ButtonKind, CursorIcon, Icon, Modifiers, Scroll, Ui, WidgetId};

const ROOT: WidgetId = WidgetId::new("notes");
const GRID: WidgetId = ROOT.child(1);
const STEMS: WidgetId = ROOT.child(2);
const VBAR: WidgetId = ROOT.child(3);
const HBAR: WidgetId = ROOT.child(4);
const LANE_CYCLE: WidgetId = ROOT.child(5);
const LANE_TAB_BASE: u64 = 100;
const LAYER_PILL_BASE: u64 = 200;
const LAYER_EYE_BASE: u64 = 300;
const LAYER_LOCK_BASE: u64 = 400;
const FOLD_BUTTON: WidgetId = ROOT.child(500);
const FOLLOW_BUTTON: WidgetId = ROOT.child(501);
const TOOLS_STRIP_MENU: WidgetId = ROOT.child(502);
const TOOL_BUTTON_BASE: u64 = 510;
const MIDI_OP_BASE: u64 = 530;

pub const KEY_ROW: f32 = 14.0;
pub const KEY_ROW_MIN: f32 = 6.0;
pub const KEY_ROW_MAX: f32 = 32.0;
pub const KEY_COUNT: i32 = 128;
pub const NOTE_LABEL_MIN_HEIGHT: f32 = 12.0;
pub const NOTE_LABEL_MIN_WIDTH: f32 = 24.0;

const KEYS_WIDTH: f32 = 52.0;
const RULER_HEIGHT: f32 = 22.0;
const LANE_HEIGHT: f32 = 44.0;
const LAYER_BAR_HEIGHT: f32 = 24.0;
const EXPR_TAB_BAR_HEIGHT: f32 = 22.0;
const BAR: f32 = 12.0;
const HANDLE_PX: f32 = 6.0;
const MIN_HANDLED_PX: f32 = 12.0;
const STEM_WIDTH: f32 = 6.0;
const STEM_REACH: f32 = 3.0;
const WHEEL_ZOOM: f64 = 1.2;
const KEY_WHEEL_ZOOM: f32 = 1.12;
const LIMIT: f64 = 1.0e12;
const NEW_NOTE_VELOCITY: u8 = 100;
const DRAW_DOUBLE_CLICK_SECONDS: f64 = 0.4;
const DRAW_DOUBLE_CLICK_DISTANCE: f32 = 4.0;
const SCALE_IN_TINT_ALPHA: f32 = 0.05;
const SCALE_ROOT_TINT_ALPHA: f32 = 0.10;
const SCALE_OUT_SHADE_ALPHA: f32 = 0.16;
const GHOST_NOTE_ALPHA: f32 = 0.40;
const PITCH_BEND_DISPLAY_SEMITONES: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteLook {
    pub id: u64,
    pub start: i64,
    pub end: i64,
    pub key: u8,
    pub velocity: u8,
    pub selected: bool,
    pub ghost: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotesTool {
    Select,
    #[default]
    Draw,
    Erase,
}

impl NotesTool {
    pub const ALL: [NotesTool; 3] = [NotesTool::Select, NotesTool::Draw, NotesTool::Erase];

    pub fn name(self) -> &'static str {
        match self {
            NotesTool::Select => "Select",
            NotesTool::Draw => "Draw",
            NotesTool::Erase => "Erase",
        }
    }

    fn bit(self) -> u32 {
        1 << (self as u32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotesToolSet(u32);

impl NotesToolSet {
    pub const ALL: Self = Self((1 << NotesTool::ALL.len()) - 1);
    pub const NONE: Self = Self(0);

    pub fn contains(self, tool: NotesTool) -> bool {
        self.0 & tool.bit() != 0
    }

    pub fn with(self, tool: NotesTool, shown: bool) -> Self {
        if shown {
            Self(self.0 | tool.bit())
        } else {
            Self(self.0 & !tool.bit())
        }
    }

    pub fn count(self) -> usize {
        self.0.count_ones() as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotesTools {
    pub tool: NotesTool,
    pub snap_enabled: bool,
    pub default_length: Option<i64>,
    pub shown: NotesToolSet,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotesView<'a> {
    pub notes: &'a [NoteLook],
    pub clip: (i64, i64),
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub playhead: Option<i64>,
    pub color: Color,
    pub hint: Option<&'a str>,
    pub tools: NotesTools,
    pub tool_keys: &'a [Option<&'a str>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotePlacement {
    pub start: i64,
    pub length: i64,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteAction {
    SetTool {
        tool: NotesTool,
    },
    Tap {
        note: Option<u64>,
        modifiers: Modifiers,
    },
    Create {
        tick: f64,
        key: u8,
    },
    Draw {
        phase: ControlPhase,
        placement: Option<NotePlacement>,
    },
    Erase {
        phase: ControlPhase,
        note: Option<u64>,
    },
    Move {
        note: u64,
        phase: DragPhase,
        delta_ticks: f64,
        delta_keys: i32,
        modifiers: Modifiers,
    },
    Resize {
        note: u64,
        edge: ClipEdge,
        phase: DragPhase,
        tick: f64,
        modifiers: Modifiers,
    },
    Marquee {
        tick_from: f64,
        tick_to: f64,
        key_from: u8,
        key_to: u8,
        modifiers: Modifiers,
    },
    DrawMarquee {
        tick_from: f64,
        tick_to: f64,
        key_from: u8,
        key_to: u8,
        additive: bool,
    },
    Velocity {
        note: u64,
        velocity: u8,
        phase: ControlPhase,
    },
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
    CustomizeTools {
        anchor: Rect,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotesLayout {
    pub corner: Rect,
    pub keys: Rect,
    pub label: Rect,
    pub ruler: Rect,
    pub grid: Rect,
    pub lane: Rect,
    pub vbar: Rect,
    pub hbar: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyFoldMode {
    #[default]
    None,
    Used,
    Scale,
}

impl KeyFoldMode {
    pub const ALL: [Self; 3] = [Self::None, Self::Used, Self::Scale];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "All Keys",
            Self::Used => "Fold Used",
            Self::Scale => "Fold Scale",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::None => "All",
            Self::Used => "Used",
            Self::Scale => "Scale",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::Used,
            Self::Used => Self::Scale,
            Self::Scale => Self::None,
        }
    }
}

/// Musical scale definition represented by root pitch class (`0..12`, where `0 = C`)
/// and a 12-bit pitch-class mask relative to `root`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScaleSpec {
    pub root: u8,
    pub mask: u16,
    pub name: &'static str,
}

impl ScaleSpec {
    pub const fn new(root: u8, mask: u16, name: &'static str) -> Self {
        Self {
            root: root % 12,
            mask: mask & 0x0FFF,
            name,
        }
    }

    pub const fn major(root: u8) -> Self {
        Self::new(root, 0b1010_1011_0101, "Major")
    }

    pub const fn natural_minor(root: u8) -> Self {
        Self::new(root, 0b0101_1010_1101, "Minor")
    }

    pub const fn harmonic_minor(root: u8) -> Self {
        Self::new(root, 0b1001_1010_1101, "Harmonic Minor")
    }

    pub const fn dorian(root: u8) -> Self {
        Self::new(root, 0b0110_1010_1101, "Dorian")
    }

    pub const fn pentatonic_major(root: u8) -> Self {
        Self::new(root, 0b0010_1001_0101, "Major Pentatonic")
    }

    pub const fn pentatonic_minor(root: u8) -> Self {
        Self::new(root, 0b0100_1010_1001, "Minor Pentatonic")
    }

    pub const fn chromatic(root: u8) -> Self {
        Self::new(root, 0x0FFF, "Chromatic")
    }

    pub const fn contains(self, key: u8) -> bool {
        let degree = ((key % 12) + 12 - (self.root % 12)) % 12;
        (self.mask & (1_u16 << degree)) != 0
    }

    pub const fn is_root(self, key: u8) -> bool {
        (key % 12) == (self.root % 12)
    }
}

/// Vertical pitch axis mapper supporting smooth vertical zoom (`6..=32 px`),
/// `Fold-to-Used`, `Fold-to-Scale`, and scale highlighting.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyAxis {
    row_px: f32,
    fold: KeyFoldMode,
    scale: Option<ScaleSpec>,
    /// Descending MIDI pitch list (`[high, ..., low]`) when folded; empty means direct 128-key mode.
    folded_rows: Vec<u8>,
    folded_active: bool,
}

impl Default for KeyAxis {
    fn default() -> Self {
        Self {
            row_px: KEY_ROW,
            fold: KeyFoldMode::None,
            scale: None,
            folded_rows: Vec::new(),
            folded_active: false,
        }
    }
}

pub fn clamp_key_row_height(height: f32) -> f32 {
    if height.is_finite() {
        height.clamp(KEY_ROW_MIN, KEY_ROW_MAX)
    } else {
        KEY_ROW
    }
}

impl KeyAxis {
    pub fn build(
        row_px: f32,
        fold: KeyFoldMode,
        scale: Option<ScaleSpec>,
        used_keys: impl IntoIterator<Item = u8>,
    ) -> Self {
        let row_px = clamp_key_row_height(row_px);
        match fold {
            KeyFoldMode::None => Self {
                row_px,
                fold,
                scale,
                folded_rows: Vec::new(),
                folded_active: false,
            },
            KeyFoldMode::Scale => {
                if let Some(spec) = scale {
                    let folded_rows: Vec<u8> = (0..=127_u8)
                        .rev()
                        .filter(|&key| spec.contains(key))
                        .collect();
                    Self {
                        row_px,
                        fold,
                        scale,
                        folded_rows,
                        folded_active: true,
                    }
                } else {
                    Self {
                        row_px,
                        fold,
                        scale,
                        folded_rows: Vec::new(),
                        folded_active: false,
                    }
                }
            }
            KeyFoldMode::Used => {
                let unique: BTreeSet<u8> = used_keys.into_iter().map(|k| k.min(127)).collect();
                let folded_rows: Vec<u8> = unique.into_iter().rev().collect();
                Self {
                    row_px,
                    fold,
                    scale,
                    folded_rows,
                    folded_active: true,
                }
            }
        }
    }

    pub fn row_px(&self) -> f32 {
        self.row_px
    }

    #[allow(dead_code)]
    pub fn fold(&self) -> KeyFoldMode {
        self.fold
    }

    pub fn scale(&self) -> Option<ScaleSpec> {
        self.scale
    }

    pub fn is_folded(&self) -> bool {
        self.folded_active
    }

    pub fn row_count(&self) -> usize {
        if self.folded_active {
            self.folded_rows.len()
        } else {
            KEY_COUNT as usize
        }
    }

    pub fn total_height(&self) -> f32 {
        self.row_count() as f32 * self.row_px
    }

    pub fn key_of_row(&self, row: usize) -> Option<u8> {
        if self.folded_active {
            self.folded_rows.get(row).copied()
        } else if row < KEY_COUNT as usize {
            Some((127 - row) as u8)
        } else {
            None
        }
    }

    pub fn row_of_key(&self, key: u8) -> Option<usize> {
        let clamped = key.min(127);
        if self.folded_active {
            // `folded_rows` is strictly descending.
            self.folded_rows
                .binary_search_by(|probe| clamped.cmp(probe))
                .ok()
        } else {
            Some(usize::from(127 - clamped))
        }
    }

    pub fn row_top(&self, grid_y: f32, scroll: f32, row: usize) -> f32 {
        grid_y + row as f32 * self.row_px - scroll
    }

    pub fn key_top(&self, grid_y: f32, scroll: f32, key: u8) -> Option<f32> {
        let row = self.row_of_key(key)?;
        Some(self.row_top(grid_y, scroll, row))
    }

    pub fn row_at_y(&self, grid_y: f32, scroll: f32, y: f32) -> i32 {
        let row = ((f64::from(y) - f64::from(grid_y) + f64::from(scroll)) / f64::from(self.row_px))
            .floor();
        sane(row).clamp(i32::MIN as f64 / 2.0, i32::MAX as f64 / 2.0) as i32
    }

    pub fn key_at_y(&self, grid_y: f32, scroll: f32, y: f32) -> i32 {
        if !self.folded_active {
            let row = ((f64::from(y) - f64::from(grid_y) + f64::from(scroll))
                / f64::from(self.row_px))
            .floor();
            return (127.0 - sane(row)) as i32;
        }
        if self.folded_rows.is_empty() {
            return 60;
        }
        let max_idx = (self.folded_rows.len() - 1) as i32;
        let idx = self.row_at_y(grid_y, scroll, y).clamp(0, max_idx) as usize;
        i32::from(self.folded_rows[idx])
    }

    pub fn visible_rows(&self, grid: Rect, scroll: f32) -> std::ops::Range<usize> {
        let count = self.row_count();
        if count == 0 || grid.height <= 0.0 {
            return 0..0;
        }
        let first = self.row_at_y(grid.y, scroll, grid.y).clamp(0, count as i32) as usize;
        let last_inclusive = self
            .row_at_y(grid.y, scroll, grid.bottom())
            .clamp(0, (count - 1) as i32) as usize;
        if first > last_inclusive {
            0..0
        } else {
            first..(last_inclusive + 1)
        }
    }
}

/// Computes the visible `[start, end]` tick window for a viewport with small pixel padding
/// so thin notes right on the viewport boundary are never prematurely culled.
pub fn visible_tick_window(viewport: Viewport, width_px: f32) -> (i64, i64) {
    let width = if width_px.is_finite() && width_px > 0.0 {
        f64::from(width_px)
    } else {
        0.0
    };
    let left_raw = viewport.px_to_tick(0.0);
    let right_raw = viewport.px_to_tick(width);
    let scale = if viewport.scale.is_finite() && viewport.scale > 0.0 {
        viewport.scale
    } else {
        1.0
    };
    let pad = (4.0 / scale).clamp(0.0, MAX_TICK as f64);
    let lo = (left_raw - pad).floor().clamp(0.0, MAX_TICK as f64) as i64;
    let hi = (right_raw + pad).ceil().clamp(0.0, MAX_TICK as f64) as i64;
    (lo.min(hi), lo.max(hi))
}

/// True when a note span `[start, end]` intersects `[visible_start, visible_end]`.
pub fn note_in_tick_window(start: i64, end: i64, visible_start: i64, visible_end: i64) -> bool {
    let effective_end = end.max(start);
    effective_end >= visible_start && start <= visible_end
}

/// O(log N) binary-search range culling over notes sorted ascending by `start`.
///
/// `max_duration` is an upper bound on `note.end - note.start` within `notes`; every note that
/// can possibly intersect `[visible_start, visible_end]` is guaranteed to lie inside the
/// returned slice range.
pub fn cull_sorted_notes(
    notes: &[NoteLook],
    visible_start: i64,
    visible_end: i64,
    max_duration: i64,
) -> std::ops::Range<usize> {
    if notes.is_empty() || visible_start > visible_end {
        return 0..0;
    }
    let hi = notes.partition_point(|note| note.start <= visible_end);
    let earliest_start = visible_start.saturating_sub(max_duration.max(0));
    let lo = notes[..hi].partition_point(|note| note.start < earliest_start);
    lo..hi
}

/// Per-note MPE / Expression lane kinds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExprLaneKind {
    #[default]
    Velocity,
    ReleaseVelocity,
    PitchBend,
    Timbre,
    Pressure,
    Gain,
    Pan,
    Chance,
}

impl ExprLaneKind {
    pub const ALL: [Self; 8] = [
        Self::Velocity,
        Self::ReleaseVelocity,
        Self::PitchBend,
        Self::Timbre,
        Self::Pressure,
        Self::Gain,
        Self::Pan,
        Self::Chance,
    ];

    pub const fn bit(self) -> u8 {
        1_u8 << (self as u8)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Velocity => "Velocity",
            Self::ReleaseVelocity => "Release Velocity",
            Self::PitchBend => "Pitch Bend",
            Self::Timbre => "Timbre",
            Self::Pressure => "Pressure",
            Self::Gain => "Gain",
            Self::Pan => "Pan",
            Self::Chance => "Chance",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Velocity => "Vel.",
            Self::ReleaseVelocity => "Rel.",
            Self::PitchBend => "Pitch",
            Self::Timbre => "Timb.",
            Self::Pressure => "Pres.",
            Self::Gain => "Gain",
            Self::Pan => "Pan",
            Self::Chance => "Chnc.",
        }
    }

    pub const fn is_bipolar(self) -> bool {
        matches!(self, Self::PitchBend | Self::Gain | Self::Pan)
    }

    pub const fn is_continuous_curve(self) -> bool {
        matches!(self, Self::PitchBend | Self::Timbre | Self::Pressure)
    }

    pub const fn default_normalized(self) -> f32 {
        match self {
            Self::Velocity => 100.0 / 127.0,
            Self::ReleaseVelocity => 64.0 / 127.0,
            Self::PitchBend | Self::Gain | Self::Pan => 0.0,
            Self::Timbre | Self::Pressure => 0.0,
            Self::Chance => 1.0,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Velocity => Self::ReleaseVelocity,
            Self::ReleaseVelocity => Self::PitchBend,
            Self::PitchBend => Self::Timbre,
            Self::Timbre => Self::Pressure,
            Self::Pressure => Self::Gain,
            Self::Gain => Self::Pan,
            Self::Pan => Self::Chance,
            Self::Chance => Self::Velocity,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExprLaneAvailability {
    Available,
    Unavailable(&'static str),
}

impl ExprLaneAvailability {
    pub const fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ExprSegShape {
    Hold,
    #[default]
    Linear,
    Curve {
        tension: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExprPoint {
    pub offset_ticks: i64,
    pub value: f32,
    pub shape: ExprSegShape,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteExprData {
    pub note_id: u64,
    pub release_velocity: Option<u8>,
    pub pitch_bend: Vec<ExprPoint>,
    pub timbre: Vec<ExprPoint>,
    pub pressure: Vec<ExprPoint>,
    pub gain: Option<f32>,
    pub pan: Option<f32>,
    pub chance: Option<f32>,
}

impl NoteExprData {
    pub fn has_lane(&self, kind: ExprLaneKind) -> bool {
        match kind {
            ExprLaneKind::Velocity => true,
            ExprLaneKind::ReleaseVelocity => self.release_velocity.is_some(),
            ExprLaneKind::PitchBend => !self.pitch_bend.is_empty(),
            ExprLaneKind::Timbre => !self.timbre.is_empty(),
            ExprLaneKind::Pressure => !self.pressure.is_empty(),
            ExprLaneKind::Gain => self.gain.is_some(),
            ExprLaneKind::Pan => self.pan.is_some(),
            ExprLaneKind::Chance => self.chance.is_some(),
        }
    }

    pub fn curve_points(&self, kind: ExprLaneKind) -> &[ExprPoint] {
        match kind {
            ExprLaneKind::PitchBend => &self.pitch_bend,
            ExprLaneKind::Timbre => &self.timbre,
            ExprLaneKind::Pressure => &self.pressure,
            _ => &[],
        }
    }
}

/// Evaluates whether a given MPE / per-note expression lane is backed by core data or
/// should display a graceful-degradation status badge.
pub fn expr_lane_availability(
    kind: ExprLaneKind,
    exprs: &[NoteExprData],
    supported_mask: u8,
) -> ExprLaneAvailability {
    if kind == ExprLaneKind::Velocity
        || (supported_mask & kind.bit()) != 0
        || exprs.iter().any(|entry| entry.has_lane(kind))
    {
        return ExprLaneAvailability::Available;
    }
    ExprLaneAvailability::Unavailable(match kind {
        ExprLaneKind::Velocity => "",
        ExprLaneKind::ReleaseVelocity => "Release Velocity unavailable (core MPE data absent)",
        ExprLaneKind::PitchBend => "Per-note Pitch Bend unavailable (core MPE data absent)",
        ExprLaneKind::Timbre => "Per-note Timbre unavailable (core MPE data absent)",
        ExprLaneKind::Pressure => "Per-note Pressure unavailable (core MPE data absent)",
        ExprLaneKind::Gain => "Per-note Gain unavailable (core MPE data absent)",
        ExprLaneKind::Pan => "Per-note Pan unavailable (core MPE data absent)",
        ExprLaneKind::Chance => "Per-note Chance unavailable (core MPE data absent)",
    })
}

/// Ramer-Douglas-Peucker simplification for freehand MPE expression curves.
#[allow(dead_code)]
pub fn simplify_expr_points(
    points: &[ExprPoint],
    epsilon_ticks: f64,
    epsilon_value: f32,
) -> Vec<ExprPoint> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let eps_t = if epsilon_ticks.is_finite() && epsilon_ticks > 0.0 {
        epsilon_ticks
    } else {
        1.0
    };
    let eps_v = if epsilon_value.is_finite() && epsilon_value > 0.0 {
        f64::from(epsilon_value)
    } else {
        0.01
    };
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    rdp_mark(points, 0, points.len() - 1, eps_t, eps_v, &mut keep);
    points
        .iter()
        .zip(keep)
        .filter_map(|(pt, kept)| kept.then_some(*pt))
        .collect()
}

#[allow(dead_code)]
fn rdp_mark(
    points: &[ExprPoint],
    first: usize,
    last: usize,
    eps_t: f64,
    eps_v: f64,
    keep: &mut [bool],
) {
    if last <= first + 1 {
        return;
    }
    let a = points[first];
    let b = points[last];
    let ax = a.offset_ticks as f64 / eps_t;
    let ay = f64::from(a.value) / eps_v;
    let bx = b.offset_ticks as f64 / eps_t;
    let by = f64::from(b.value) / eps_v;
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;

    let mut best_index = None;
    let mut best_dist = 1.0_f64; // normalized threshold = 1.0
    for (idx, pt) in points.iter().enumerate().take(last).skip(first + 1) {
        let px = pt.offset_ticks as f64 / eps_t;
        let py = f64::from(pt.value) / eps_v;
        let dist = if len_sq <= 1.0e-12 {
            (px - ax).hypot(py - ay)
        } else {
            let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
            let proj_x = ax + t * dx;
            let proj_y = ay + t * dy;
            (px - proj_x).hypot(py - proj_y)
        };
        if dist > best_dist {
            best_dist = dist;
            best_index = Some(idx);
        }
    }
    if let Some(split) = best_index {
        keep[split] = true;
        rdp_mark(points, first, split, eps_t, eps_v, keep);
        rdp_mark(points, split, last, eps_t, eps_v, keep);
    }
}

/// Multi-clip layer descriptor displayed in the Piano Roll Layer Pill Bar.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteLayer {
    pub clip_id: u64,
    pub track_name: String,
    pub clip_name: String,
    pub color: Color,
    pub active: bool,
    pub visible: bool,
    pub locked: bool,
}

/// A ghost note from another visible clip/track layer, tinted in its own track color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GhostNoteLook {
    pub clip_id: u64,
    pub id: u64,
    pub start: i64,
    pub end: i64,
    pub key: u8,
    pub velocity: u8,
    pub color: Color,
}

/// Commercial multi-track layered Piano Roll + MPE view model (additive companion to `NotesView`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PianoRollView<'a> {
    pub base: NotesView<'a>,
    /// True when `base.notes` is sorted ascending by `start`, enabling O(log N) binary culling.
    pub notes_sorted: bool,
    /// Upper bound on active note duration in ticks when `notes_sorted` is true.
    pub max_note_duration: i64,
    pub layers: &'a [NoteLayer],
    pub ghost_notes: &'a [GhostNoteLook],
    pub follow_selection: bool,
    pub expressions: &'a [NoteExprData],
    /// Bitmask of `ExprLaneKind::bit()` lanes backed by the core engine.
    pub supported_expr_lanes: u8,
    pub scale: Option<ScaleSpec>,
    pub fold: KeyFoldMode,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PianoRollAction {
    Note(NoteAction),
    SetFold(KeyFoldMode),
    SetKeyRowHeight(f32),
    SelectExprLane(ExprLaneKind),
    EditExprValue {
        note: u64,
        kind: ExprLaneKind,
        value: f32,
        phase: ControlPhase,
    },
    PromoteLayer(u64),
    ToggleLayerVisible(u64),
    ToggleLayerLock(u64),
    ToggleFollowSelection,
    Quantize {
        grid_ticks: i64,
        swing_ratio: f32,
        strength: f32,
    },
    Humanize {
        timing_jitter_ticks: i64,
        velocity_jitter: u8,
    },
    ScaleLockTranspose {
        root_pitch_class: u8,
        scale_index: u8,
        semitone_shift: i8,
    },
    Legato {
        gap_ticks: i64,
    },
    VelocityRamp {
        start_vel: u8,
        end_vel: u8,
        curve_tension: f32,
    },
    Arpeggiate {
        step_ticks: i64,
        pattern_index: u8,
        octaves: u8,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PianoRollOutput {
    pub actions: Vec<PianoRollAction>,
    pub layout: NotesLayout,
    pub notes: Vec<(u64, Rect)>,
    pub tools_strip: Rect,
    pub layer_bar: Rect,
    pub expr_tabs: Rect,
    pub culled_active_count: usize,
    pub culled_ghost_count: usize,
    pub hovered_tool: Option<NotesTool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Body(u64),
    Edge(u64, ClipEdge),
}

impl Grab {
    fn note(self) -> u64 {
        match self {
            Self::Body(note) | Self::Edge(note, _) => note,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Drag {
    Note(Grab),
    Marquee { draw: bool },
    Draw,
    Erase(EraseTrail),
    Velocity(u64),
}

#[derive(Clone, Debug, PartialEq)]
struct EraseTrail {
    last: Point,
    hits: BTreeSet<u64>,
}

impl EraseTrail {
    fn start(from: Point) -> Self {
        Self {
            last: from,
            hits: BTreeSet::new(),
        }
    }

    fn advance(&mut self, shown: &[Shown], at: Point, mut hit: impl FnMut(u64)) {
        if self.last == at {
            return;
        }
        for note in shown.iter().rev() {
            if crossed(note.visible, self.last, at) && self.hits.insert(note.id) {
                hit(note.id);
            }
        }
        self.last = at;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    id: u64,
    rect: Rect,
    visible: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GhostShown {
    clip_id: u64,
    visible: Rect,
}

#[derive(Clone, Debug, PartialEq)]
struct DrawClick {
    press: TapPress,
    placement: NotePlacement,
    prior_ids: BTreeSet<u64>,
}

impl DrawClick {
    fn repeated_note(
        &self,
        press: TapPress,
        next: NotePlacement,
        notes: &[NoteLook],
    ) -> Option<u64> {
        let placed = self.placement;
        let elapsed = press.time - self.press.time;
        let distance = (press.at.x - self.press.at.x).hypot(press.at.y - self.press.at.y);
        if !(0.0..=DRAW_DOUBLE_CLICK_SECONDS).contains(&elapsed)
            || distance > DRAW_DOUBLE_CLICK_DISTANCE
            || (next.start, next.key) != (placed.start, placed.key)
        {
            return None;
        }

        let mut added = notes.iter().filter(|note| {
            !note.ghost
                && note.key == placed.key
                && note.start == placed.start
                && note.end == placed.start.saturating_add(placed.length)
                && !self.prior_ids.contains(&note.id)
        });
        let note = added.next()?;
        added.next().is_none().then_some(note.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotesState {
    pub scroll: Scroll,
    horizontal: Scroll,
    pad: Pad,
    lane: Pad,
    drag: Option<Drag>,
    draw_click: Option<DrawClick>,
    erase_pending: Option<EraseTrail>,
    velocity_note: Option<u64>,
    shown: Vec<Shown>,
    stems: Vec<Shown>,
    ghost_shown: Vec<GhostShown>,
    key_row_height: f32,
    fold_mode: KeyFoldMode,
    scale: Option<ScaleSpec>,
    active_expr_lane: ExprLaneKind,
    focused_note: Option<u64>,
}

impl Default for NotesState {
    fn default() -> Self {
        Self {
            scroll: Scroll::default(),
            horizontal: Scroll::default(),
            pad: Pad::default(),
            lane: Pad::default(),
            drag: None,
            draw_click: None,
            erase_pending: None,
            velocity_note: None,
            shown: Vec::new(),
            stems: Vec::new(),
            ghost_shown: Vec::new(),
            key_row_height: KEY_ROW,
            fold_mode: KeyFoldMode::None,
            scale: None,
            active_expr_lane: ExprLaneKind::Velocity,
            focused_note: None,
        }
    }
}

impl NotesState {
    pub fn key_row_height(&self) -> f32 {
        clamp_key_row_height(self.key_row_height)
    }

    pub fn set_key_row_height(&mut self, height: f32) {
        self.key_row_height = clamp_key_row_height(height);
    }

    pub fn zoom_keys(&mut self, factor: f32) -> f32 {
        let factor = if factor.is_finite() && factor > 0.0 {
            factor
        } else {
            1.0
        };
        self.key_row_height = clamp_key_row_height(self.key_row_height() * factor);
        self.key_row_height
    }

    pub fn fold_mode(&self) -> KeyFoldMode {
        self.fold_mode
    }

    pub fn set_fold_mode(&mut self, mode: KeyFoldMode) {
        self.fold_mode = mode;
    }

    pub fn scale(&self) -> Option<ScaleSpec> {
        self.scale
    }

    pub fn set_scale(&mut self, scale: Option<ScaleSpec>) {
        self.scale = scale;
    }

    pub fn active_expr_lane(&self) -> ExprLaneKind {
        self.active_expr_lane
    }

    pub fn set_active_expr_lane(&mut self, lane: ExprLaneKind) {
        self.active_expr_lane = lane;
    }

    pub fn focused_note(&self) -> Option<u64> {
        self.focused_note
    }

    pub fn set_focused_note(&mut self, note: Option<u64>) {
        self.focused_note = note;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotesOutput {
    pub actions: Vec<NoteAction>,
    pub layout: NotesLayout,
    pub notes: Vec<(u64, Rect)>,
    pub tools_strip: Rect,
}

pub fn notes_layout(rect: Rect) -> NotesLayout {
    let rect = tidy(rect);
    let (side, main) = split_left(rect, KEYS_WIDTH.min((rect.width / 3.0).floor()));
    let (ruler_row, main) = split_top(main, RULER_HEIGHT);
    let (hbar_row, main) = split_bottom(main, BAR);
    let (lane_row, main) = split_bottom(main, LANE_HEIGHT.min((main.height / 3.0).floor()));
    let (vbar, grid) = split_right(main, BAR);
    let (corner, below) = split_top(side, RULER_HEIGHT);
    let (keys, _) = split_top(below, grid.height);
    NotesLayout {
        corner,
        keys,
        label: Rect::new(side.x, lane_row.y, side.width, lane_row.height),
        ruler: Rect::new(ruler_row.x, ruler_row.y, grid.width, ruler_row.height),
        grid,
        lane: Rect::new(lane_row.x, lane_row.y, grid.width, lane_row.height),
        vbar,
        hbar: Rect::new(hbar_row.x, hbar_row.y, grid.width, hbar_row.height),
    }
}

pub fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(key % 12)],
        i32::from(key / 12) - 2
    )
}

fn is_black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

fn fill(ui: &mut Ui, rect: Rect, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color,
        });
    }
}

#[allow(dead_code)]
fn outline(ui: &mut Ui, rect: Rect, width: f32, color: Color) {
    let edges = [
        Rect::new(rect.x, rect.y, rect.width, width),
        Rect::new(rect.x, rect.bottom() - width, rect.width, width),
        Rect::new(rect.x, rect.y, width, rect.height),
        Rect::new(rect.right() - width, rect.y, width, rect.height),
    ];
    for edge in edges {
        fill(ui, edge, color);
    }
}

const MAX_DASHES_PER_SIDE: usize = 4096;

fn dashed_outline(ui: &mut Ui, rect: Rect, color: Color) {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || !rect.right().is_finite()
        || !rect.bottom().is_finite()
        || rect.width <= 1.0
        || rect.height <= 1.0
    {
        return;
    }
    let dash = 4.0_f32;
    let step = 7.0_f32;
    let right = rect.right();
    let bottom = rect.bottom();
    let mut x = rect.x;
    let mut count = 0_usize;
    while x < right && count < MAX_DASHES_PER_SIDE {
        let w = dash.min(right - x);
        fill(ui, Rect::new(x, rect.y, w, 1.0), color);
        fill(ui, Rect::new(x, bottom - 1.0, w, 1.0), color);
        let next = x + step;
        if next <= x {
            break;
        }
        x = next;
        count += 1;
    }
    let mut y = rect.y;
    count = 0;
    while y < bottom && count < MAX_DASHES_PER_SIDE {
        let h = dash.min(bottom - y);
        fill(ui, Rect::new(rect.x, y, 1.0, h), color);
        fill(ui, Rect::new(right - 1.0, y, 1.0, h), color);
        let next = y + step;
        if next <= y {
            break;
        }
        y = next;
        count += 1;
    }
}

fn sane(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-LIMIT, LIMIT)
    }
}

struct Frame<'a> {
    view: &'a NotesView<'a>,
    layout: NotesLayout,
    scroll: f32,
    axis: KeyAxis,
    visible_ticks: (i64, i64),
    active_lane: ExprLaneKind,
}

impl Frame<'_> {
    fn x(&self, tick: i64) -> f32 {
        self.layout.grid.x + self.view.viewport.tick_to_px(tick as f64)
    }

    fn row_top(&self, row: usize) -> f32 {
        self.axis.row_top(self.layout.grid.y, self.scroll, row)
    }

    fn tick_at(&self, x: f32) -> f64 {
        self.view
            .viewport
            .px_to_tick(f64::from(x) - f64::from(self.layout.grid.x))
    }

    fn key_at(&self, y: f32) -> i32 {
        self.axis.key_at_y(self.layout.grid.y, self.scroll, y)
    }

    fn note_rect(&self, start: i64, end: i64, key: u8) -> Option<Rect> {
        let top = self.axis.key_top(self.layout.grid.y, self.scroll, key)?;
        let left = self.x(start).round();
        let right = self.x(end).round();
        let row_px = self.axis.row_px();
        Some(Rect::new(
            left,
            top + 1.0,
            (right - left).max(2.0),
            (row_px - 2.0).max(2.0),
        ))
    }

    fn placement(&self, at: Point, modifiers: Modifiers) -> (NotePlacement, bool) {
        let tick = self.tick_at(at.x).round() as i64;
        let (clip_start, clip_end) = self.view.clip;
        let step = self.view.grid_step.max(1);
        let tools = self.view.tools;
        let settings = SnapSettings {
            enabled: tools.snap_enabled,
            to_edges: false,
        };
        let start = snap(tick, step, &[], settings, modifiers.shift);
        let clip = clip_start..clip_end;
        let allowed =
            self.layout.grid.contains(at) && clip.contains(&tick) && clip.contains(&start);
        let length = tools
            .default_length
            .filter(|length| *length > 0)
            .unwrap_or(step);
        let length = if allowed {
            length.min(clip_end.saturating_sub(start))
        } else {
            length
        };
        let note = NotePlacement {
            start,
            length,
            key: self.key_at(at.y).clamp(0, 127) as u8,
            velocity: NEW_NOTE_VELOCITY,
        };
        (note, allowed)
    }

    fn velocity_of(&self, y: f32) -> u8 {
        let lane = inset(self.layout.lane, 0.0, 4.0);
        let fraction = f64::from(lane.bottom() - y) / f64::from(lane.height.max(1.0));
        (sane(fraction) * 127.0).round().clamp(1.0, 127.0) as u8
    }

    fn expr_value_of(&self, y: f32, kind: ExprLaneKind) -> f32 {
        let lane = inset(self.layout.lane, 0.0, 4.0);
        let fraction = f64::from(lane.bottom() - y) / f64::from(lane.height.max(1.0));
        let unit = sane(fraction).clamp(0.0, 1.0) as f32;
        if kind.is_bipolar() {
            unit * 2.0 - 1.0
        } else {
            unit
        }
    }
}

fn pick(shown: &[Shown], at: Point) -> Option<Grab> {
    let note = shown.iter().rev().find(|note| note.visible.contains(at))?;
    let reach = if note.rect.width < MIN_HANDLED_PX {
        0.0
    } else {
        HANDLE_PX.min(((note.rect.width - 2.0) / 2.0).floor())
    };
    Some(if at.x < note.rect.x + reach {
        Grab::Edge(note.id, ClipEdge::Start)
    } else if at.x >= note.rect.right() - reach {
        Grab::Edge(note.id, ClipEdge::End)
    } else {
        Grab::Body(note.id)
    })
}

fn pick_stem(stems: &[Shown], at: Point) -> Option<u64> {
    stems
        .iter()
        .rev()
        .find(|stem| stem.visible.contains(at))
        .map(|stem| stem.id)
}

fn pick_ghost(ghosts: &[GhostShown], at: Point) -> Option<u64> {
    ghosts
        .iter()
        .rev()
        .find(|ghost| ghost.visible.contains(at))
        .map(|ghost| ghost.clip_id)
}

struct DrawExtras<'a> {
    notes_sorted: bool,
    max_note_duration: i64,
    ghost_notes: &'a [GhostNoteLook],
    expressions: &'a [NoteExprData],
    supported_expr_lanes: u8,
    focused_note: Option<u64>,
}

impl Default for DrawExtras<'_> {
    fn default() -> Self {
        Self {
            notes_sorted: false,
            max_note_duration: 0,
            ghost_notes: &[],
            expressions: &[],
            supported_expr_lanes: ExprLaneKind::Velocity.bit(),
            focused_note: None,
        }
    }
}

pub fn piano_roll_layout(rect: Rect, has_layers: bool) -> NotesLayout {
    let mut work = tidy(rect);
    if has_layers {
        let (_, rest) = split_top(work, LAYER_BAR_HEIGHT.min(work.height));
        work = rest;
    }
    let body_rect = if work.height >= 120.0 {
        let (_, rest) = split_bottom(work, EXPR_TAB_BAR_HEIGHT);
        rest
    } else {
        work
    };
    notes_layout(body_rect)
}

impl Ui {
    pub fn piano_roll(
        &mut self,
        rect: Rect,
        view: &PianoRollView,
        state: &mut NotesState,
    ) -> PianoRollOutput {
        let mut work = tidy(rect);
        let mut out_actions = Vec::new();

        state.scale = view.scale;
        state.fold_mode = view.fold;

        let show_bar = !view.layers.is_empty()
            || view.fold != KeyFoldMode::None
            || NotesTool::ALL
                .into_iter()
                .any(|t| view.base.tools.shown.contains(t) || t == view.base.tools.tool);
        let (layer_bar, tools_strip, hovered_tool) = if show_bar {
            let (bar, rest) = split_top(work, LAYER_BAR_HEIGHT.min(work.height));
            work = rest;
            let (strip, hovered) = self.draw_layer_bar(bar, view, &mut out_actions);
            (bar, strip, hovered)
        } else {
            (
                Rect::new(work.x, work.y, work.width, 0.0),
                Rect::new(0.0, 0.0, 0.0, 0.0),
                None,
            )
        };

        let (expr_tabs, body_rect) = if work.height >= 120.0 {
            let (tabs, rest) = split_bottom(work, EXPR_TAB_BAR_HEIGHT);
            (tabs, rest)
        } else {
            (Rect::new(work.x, work.bottom(), work.width, 0.0), work)
        };

        let layout = notes_layout(body_rect);
        let axis = KeyAxis::build(
            state.key_row_height(),
            view.fold,
            view.scale,
            view.base
                .notes
                .iter()
                .map(|n| n.key)
                .chain(view.ghost_notes.iter().map(|g| g.key)),
        );
        let content_rows = axis.total_height();
        state.scroll.offset = if state.scroll.offset.is_finite() {
            state
                .scroll
                .offset
                .clamp(0.0, (content_rows - layout.grid.height).max(0.0))
        } else {
            0.0
        };
        let frame = Frame {
            view: &view.base,
            layout,
            scroll: state.scroll.offset,
            axis,
            visible_ticks: visible_tick_window(view.base.viewport, layout.grid.width),
            active_lane: state.active_expr_lane,
        };

        let prev_row_px = state.key_row_height();
        let prev_lane = state.active_expr_lane;
        let mut base_actions = Vec::new();
        self.notes_backdrop(&frame, state);
        let mut shown = Vec::new();
        let mut stems = Vec::new();
        let mut ghost_shown = Vec::new();
        let extras = DrawExtras {
            notes_sorted: view.notes_sorted,
            max_note_duration: view.max_note_duration,
            ghost_notes: view.ghost_notes,
            expressions: view.expressions,
            supported_expr_lanes: view.supported_expr_lanes | ExprLaneKind::Velocity.bit(),
            focused_note: state.focused_note,
        };
        let (culled_active_count, culled_ghost_count) =
            self.notes_draw(&frame, &extras, &mut shown, &mut stems, &mut ghost_shown);
        self.notes_navigation(&frame, state, &mut base_actions);
        self.notes_input_with_expr(
            &frame,
            state,
            &shown,
            &extras,
            &mut base_actions,
            &mut out_actions,
        );
        self.notes_overlay(&frame, state, &shown);

        if expr_tabs.height > 0.0 {
            self.draw_expr_tabs(expr_tabs, state, &extras);
        }

        if (state.key_row_height() - prev_row_px).abs() > 1.0e-4 {
            out_actions.push(PianoRollAction::SetKeyRowHeight(state.key_row_height()));
        }
        if state.active_expr_lane != prev_lane {
            out_actions.push(PianoRollAction::SelectExprLane(state.active_expr_lane));
        }

        for act in &base_actions {
            if let NoteAction::Tap { note, .. } = act {
                state.focused_note = *note;
            }
        }
        out_actions.extend(base_actions.into_iter().map(PianoRollAction::Note));

        let listed = shown.iter().map(|note| (note.id, note.rect)).collect();
        state.shown = shown;
        state.stems = stems;
        state.ghost_shown = ghost_shown;

        PianoRollOutput {
            actions: out_actions,
            layout,
            notes: listed,
            tools_strip,
            layer_bar,
            expr_tabs,
            culled_active_count,
            culled_ghost_count,
            hovered_tool,
        }
    }

    pub fn notes_grid_or_lane_has_capture(&self) -> bool {
        self.has_capture(GRID) || self.has_capture(STEMS)
    }

    /// True while the pointer capture belongs to the notes Dock: its editor, its scrollbars, or a header control of a Notes Dock drawn this frame.
    pub fn notes_dock_has_capture(&self) -> bool {
        self.notes_grid_or_lane_has_capture()
            || self.scrollbar_has_capture(VBAR)
            || self.scrollbar_has_capture(HBAR)
    }

    fn draw_layer_bar(
        &mut self,
        bar: Rect,
        view: &PianoRollView,
        actions: &mut Vec<PianoRollAction>,
    ) -> (Rect, Option<NotesTool>) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        fill(self, bar, p.surface_panel);
        fill(
            self,
            Rect::new(bar.x, bar.bottom() - 1.0, bar.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 }),
        );
        self.push_clip(bar);
        let mut cursor_x = bar.x + SPACE_1;

        let shown_tools: Vec<NotesTool> = NotesTool::ALL
            .into_iter()
            .filter(|&tool| view.base.tools.shown.contains(tool) || tool == view.base.tools.tool)
            .collect();
        let mut hovered_tool = None;
        let tools_strip = if shown_tools.is_empty() || bar.height < 16.0 {
            Rect::new(0.0, 0.0, 0.0, 0.0)
        } else {
            let widths: Vec<f32> = shown_tools
                .iter()
                .map(|tool| {
                    (self.text().layout(tool.name(), TEXT_10, None).width() + 26.0).max(56.0)
                })
                .collect();
            let gap = 3.0_f32;
            let pad = 3.0_f32;
            let total_w = 2.0 * pad
                + widths.iter().sum::<f32>()
                + gap * widths.len().saturating_sub(1) as f32;
            let strip = Rect::new(
                cursor_x,
                bar.y,
                total_w.min((bar.right() - cursor_x).max(0.0)),
                bar.height,
            );
            let menu_strip_hit = self.interact_button(TOOLS_STRIP_MENU, strip, Button::Secondary);
            let mut right_clicked = menu_strip_hit.pressed;
            let seg_well = Rect::new(
                strip.x + 1.0,
                bar.y + 2.0,
                (strip.width - 2.0).max(0.0),
                (bar.height - 4.0).max(0.0),
            );
            let well_r = self.theme().radius(RADIUS_CONTROL);
            self.scene().push(Command::Rect {
                rect: seg_well,
                radius: well_r,
                color: p.shell_inset.with_alpha(if dark { 0.72 } else { 0.80 }),
            });
            let mut bx = strip.x + pad;
            for (tool, btn_w) in shown_tools.into_iter().zip(widths) {
                if bx + btn_w > strip.right() {
                    break;
                }
                let btn_rect = Rect::new(bx, bar.y + 3.0, btn_w, (bar.height - 6.0).max(0.0));
                let btn_id = ROOT.child(TOOL_BUTTON_BASE + tool as u64);
                let selected = view.base.tools.tool == tool;
                let resp = self.interact(btn_id, btn_rect);
                let sec_hit = self.interact_button(btn_id, btn_rect, Button::Secondary);
                let btn_r = self.theme().radius(5.0);
                if selected {
                    self.scene().push(Command::Shadow {
                        rect: btn_rect,
                        radius: btn_r,
                        offset: Point::new(0.0, 0.5),
                        blur: 4.0,
                        spread: 0.0,
                        color: p
                            .accent_selection
                            .with_alpha(if dark { 0.30 } else { 0.20 }),
                    });
                    self.scene().push(Command::Rect {
                        rect: btn_rect,
                        radius: btn_r,
                        color: p.accent_selection,
                    });
                } else if resp.hovered {
                    self.scene().push(Command::Rect {
                        rect: btn_rect,
                        radius: btn_r,
                        color: p.surface_hover,
                    });
                }
                let ink = if selected {
                    best_text_on(
                        p.accent_selection,
                        Color::rgb(0xFF, 0xFF, 0xFF),
                        Color::rgb(0x11, 0x14, 0x18),
                    )
                } else if resp.hovered {
                    p.text_primary
                } else {
                    p.text_secondary
                };
                let icon = match tool {
                    NotesTool::Select => Icon::Pointer,
                    NotesTool::Draw => Icon::Pencil,
                    NotesTool::Erase => Icon::Eraser,
                };
                let icon_rect = Rect::new(btn_rect.x + 5.0, btn_rect.center().y - 5.0, 10.0, 10.0);
                draw_icon(self.scene(), icon, icon_rect, ink);
                let text_rect = Rect::new(
                    btn_rect.x + 17.0,
                    btn_rect.y,
                    (btn_rect.width - 21.0).max(0.0),
                    btn_rect.height,
                );
                self.label(text_rect, tool.name(), TEXT_10.medium(), ink, Align::Start);
                if resp.hovered || sec_hit.hovered {
                    hovered_tool = Some(tool);
                }
                if resp.clicked {
                    actions.push(PianoRollAction::Note(NoteAction::SetTool { tool }));
                }
                if sec_hit.pressed {
                    right_clicked = true;
                }
                bx += btn_w + gap;
            }
            if right_clicked {
                actions.push(PianoRollAction::Note(NoteAction::CustomizeTools {
                    anchor: strip,
                }));
            }
            cursor_x = strip.right() + SPACE_2;
            strip
        };

        let fold_w = 64.0_f32.min((bar.right() - cursor_x).max(0.0));
        if fold_w >= 36.0 {
            let fold_rect = Rect::new(cursor_x, bar.y + 3.0, fold_w, (bar.height - 6.0).max(0.0));
            let hit = self.interact(FOLD_BUTTON, fold_rect);
            let pill_r = self.theme().radius(RADIUS_CONTROL);
            let bg = if view.fold != KeyFoldMode::None {
                p.accent_selection
                    .with_alpha(if dark { 0.24 } else { 0.16 })
            } else if hit.hovered {
                p.surface_hover
            } else {
                p.surface_raised.with_alpha(if dark { 0.72 } else { 0.90 })
            };
            self.scene().push(Command::Rect {
                rect: fold_rect,
                radius: pill_r,
                color: bg,
            });
            self.scene().push(Command::Outline {
                rect: fold_rect,
                radius: pill_r,
                width: 1.0,
                color: if view.fold != KeyFoldMode::None {
                    p.accent_selection.with_alpha(0.55)
                } else {
                    p.border_subtle.with_alpha(0.75)
                },
            });
            self.label(
                inset(fold_rect, 4.0, 0.0),
                view.fold.short_label(),
                TEXT_10.medium(),
                if view.fold != KeyFoldMode::None {
                    p.text_primary
                } else {
                    p.text_secondary
                },
                Align::Center,
            );
            if hit.clicked {
                actions.push(PianoRollAction::SetFold(view.fold.next()));
            }
            cursor_x += fold_w + SPACE_1;
        }

        if let Some(scale) = view.scale {
            let root_name = key_name(scale.root + 60);
            let root_short = root_name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-');
            let text = format!("{root_short} {}", scale.name);
            let w = (self.text().layout(&text, TEXT_10, None).width() + 16.0).min(114.0);
            if cursor_x + w <= bar.right() {
                let chip = Rect::new(cursor_x, bar.y + 3.0, w, (bar.height - 6.0).max(0.0));
                self.scene().push(Command::Rect {
                    rect: chip,
                    radius: RADIUS_PILL,
                    color: p
                        .accent_selection
                        .with_alpha(if dark { 0.20 } else { 0.13 }),
                });
                self.scene().push(Command::Outline {
                    rect: chip,
                    radius: RADIUS_PILL,
                    width: 1.0,
                    color: p.accent_selection.with_alpha(0.40),
                });
                self.label(
                    inset(chip, 6.0, 0.0),
                    &text,
                    TEXT_10.medium(),
                    p.text_primary,
                    Align::Center,
                );
                cursor_x += w + SPACE_1;
            }
        }

        for (idx, layer) in view.layers.iter().enumerate() {
            let title = if layer.active {
                format!("{} [Active]", layer.clip_name)
            } else {
                layer.clip_name.clone()
            };
            let text_w = self.text().layout(&title, TEXT_10, None).width();
            let pill_w = (text_w + 50.0).clamp(76.0, 184.0);
            if cursor_x + pill_w > bar.right() - 68.0 {
                break;
            }
            let pill = Rect::new(cursor_x, bar.y + 3.0, pill_w, (bar.height - 6.0).max(0.0));
            let pill_r = self.theme().radius(RADIUS_CONTROL);
            let bg = if layer.active {
                layer.color.with_alpha(if dark { 0.22 } else { 0.16 })
            } else {
                p.surface_raised.with_alpha(if dark { 0.65 } else { 0.85 })
            };
            self.scene().push(Command::Rect {
                rect: pill,
                radius: pill_r,
                color: bg,
            });
            self.scene().push(Command::Outline {
                rect: pill,
                radius: pill_r,
                width: 1.0,
                color: if layer.active {
                    layer.color.with_alpha(0.75)
                } else {
                    p.border_subtle.with_alpha(0.75)
                },
            });
            self.scene().push(Command::Rect {
                rect: Rect::new(
                    pill.x + 3.0,
                    pill.y + 3.0,
                    3.5,
                    (pill.height - 6.0).max(1.0),
                ),
                radius: 1.75,
                color: layer.color,
            });
            let lock_rect = Rect::new(pill.right() - 16.0, pill.y, 16.0, pill.height);
            let eye_rect = Rect::new(lock_rect.x - 16.0, pill.y, 16.0, pill.height);
            let body_rect = Rect::new(
                pill.x + 9.0,
                pill.y,
                (eye_rect.x - (pill.x + 9.0)).max(0.0),
                pill.height,
            );
            let body_hit = self.interact(ROOT.child(LAYER_PILL_BASE + idx as u64), body_rect);
            let eye_hit = self.interact(ROOT.child(LAYER_EYE_BASE + idx as u64), eye_rect);
            let lock_hit = self.interact(ROOT.child(LAYER_LOCK_BASE + idx as u64), lock_rect);

            self.label(
                body_rect,
                &title,
                TEXT_10.medium(),
                if layer.visible {
                    p.text_primary
                } else {
                    p.text_disabled
                },
                Align::Start,
            );
            draw_layer_eye_glyph(
                self,
                eye_rect.center(),
                layer.visible,
                if layer.visible {
                    p.text_secondary
                } else {
                    p.text_disabled
                },
            );
            draw_layer_lock_glyph(
                self,
                lock_rect.center(),
                layer.locked,
                if layer.locked {
                    p.state_warn
                } else {
                    p.text_muted.with_alpha(0.60)
                },
            );

            if body_hit.clicked && !layer.active {
                actions.push(PianoRollAction::PromoteLayer(layer.clip_id));
            }
            if eye_hit.clicked {
                actions.push(PianoRollAction::ToggleLayerVisible(layer.clip_id));
            }
            if lock_hit.clicked {
                actions.push(PianoRollAction::ToggleLayerLock(layer.clip_id));
            }
            cursor_x += pill_w + SPACE_1;
        }

        let mut right_limit = bar.right() - SPACE_1;
        let follow_w = 64.0_f32;
        if bar.width >= follow_w + SPACE_2 {
            let follow_rect = Rect::new(
                right_limit - follow_w,
                bar.y + 3.0,
                follow_w,
                (bar.height - 6.0).max(0.0),
            );
            let hit = self.interact(FOLLOW_BUTTON, follow_rect);
            let pill_r = self.theme().radius(RADIUS_CONTROL);
            self.scene().push(Command::Rect {
                rect: follow_rect,
                radius: pill_r,
                color: if view.follow_selection {
                    p.accent_selection
                        .with_alpha(if dark { 0.24 } else { 0.16 })
                } else if hit.hovered {
                    p.surface_hover
                } else {
                    p.surface_raised.with_alpha(if dark { 0.72 } else { 0.90 })
                },
            });
            self.scene().push(Command::Outline {
                rect: follow_rect,
                radius: pill_r,
                width: 1.0,
                color: if view.follow_selection {
                    p.accent_selection.with_alpha(0.55)
                } else {
                    p.border_subtle.with_alpha(0.75)
                },
            });
            let f_ink = if view.follow_selection {
                p.text_primary
            } else {
                p.text_secondary
            };
            draw_icon(
                self.scene(),
                if view.follow_selection {
                    Icon::Follow
                } else {
                    Icon::PinFilled
                },
                Rect::new(follow_rect.x + 5.0, follow_rect.center().y - 4.5, 9.0, 9.0),
                if view.follow_selection {
                    p.accent_selection
                } else {
                    f_ink
                },
            );
            self.label(
                Rect::new(
                    follow_rect.x + 16.0,
                    follow_rect.y,
                    (follow_rect.width - 19.0).max(0.0),
                    follow_rect.height,
                ),
                if view.follow_selection {
                    "Follow"
                } else {
                    "Pinned"
                },
                TEXT_10.medium(),
                f_ink,
                Align::Start,
            );
            if hit.clicked {
                actions.push(PianoRollAction::ToggleFollowSelection);
            }
            right_limit = follow_rect.x - SPACE_1;
        }

        let ops: [(&str, f32, bool, PianoRollAction); 6] = [
            (
                "Arp",
                42.0,
                false,
                PianoRollAction::Arpeggiate {
                    step_ticks: 240,
                    pattern_index: 0,
                    octaves: 1,
                },
            ),
            (
                "Ramp",
                48.0,
                false,
                PianoRollAction::VelocityRamp {
                    start_vel: 48,
                    end_vel: 112,
                    curve_tension: 0.0,
                },
            ),
            (
                "Legato",
                54.0,
                false,
                PianoRollAction::Legato { gap_ticks: 0 },
            ),
            (
                "Scale",
                48.0,
                false,
                PianoRollAction::ScaleLockTranspose {
                    root_pitch_class: view.scale.map_or(0, |s| s.root),
                    scale_index: 0,
                    semitone_shift: 0,
                },
            ),
            (
                "Human",
                64.0,
                true,
                PianoRollAction::Humanize {
                    timing_jitter_ticks: 20,
                    velocity_jitter: 8,
                },
            ),
            (
                "Quant",
                52.0,
                false,
                PianoRollAction::Quantize {
                    grid_ticks: 240,
                    swing_ratio: 0.5,
                    strength: 1.0,
                },
            ),
        ];
        for (idx, (label, w, sparkle, op_action)) in ops.into_iter().enumerate() {
            if right_limit - w < cursor_x + SPACE_1 {
                break;
            }
            let r = Rect::new(right_limit - w, bar.y + 3.0, w, (bar.height - 6.0).max(0.0));
            if sparkle {
                let hit = self.interact(ROOT.child(MIDI_OP_BASE + idx as u64), r);
                let pill_r = self.theme().radius(RADIUS_CONTROL);
                self.scene().push(Command::Rect {
                    rect: r,
                    radius: pill_r,
                    color: if hit.hovered {
                        p.surface_hover
                    } else {
                        p.surface_raised.with_alpha(if dark { 0.65 } else { 0.85 })
                    },
                });
                self.scene().push(Command::Outline {
                    rect: r,
                    radius: pill_r,
                    width: 1.0,
                    color: p.border_subtle.with_alpha(0.75),
                });
                draw_icon(
                    self.scene(),
                    Icon::Sparkle,
                    Rect::new(r.x + 4.0, r.center().y - 4.5, 9.0, 9.0),
                    p.accent_modulation,
                );
                self.label(
                    Rect::new(r.x + 14.0, r.y, (r.width - 16.0).max(0.0), r.height),
                    label,
                    TEXT_10,
                    p.text_primary,
                    Align::Start,
                );
                if hit.clicked {
                    actions.push(op_action);
                }
            } else if self
                .action_button(
                    ROOT.child(MIDI_OP_BASE + idx as u64),
                    r,
                    label,
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(op_action);
            }
            right_limit = r.x - 2.0;
        }

        self.pop_clip();
        (tools_strip, hovered_tool)
    }

    fn draw_expr_tabs(&mut self, bar: Rect, state: &mut NotesState, extras: &DrawExtras) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        fill(self, bar, p.surface_panel);
        fill(
            self,
            Rect::new(bar.x, bar.y, bar.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.60 } else { 0.80 }),
        );
        self.push_clip(bar);
        let mut x = bar.x + SPACE_1;
        for (idx, kind) in ExprLaneKind::ALL.into_iter().enumerate() {
            let avail =
                expr_lane_availability(kind, extras.expressions, extras.supported_expr_lanes);
            let label = kind.short_label();
            let w = (self.text().layout(label, TEXT_10, None).width() + 14.0).max(40.0);
            if x + w > bar.right() {
                break;
            }
            let tab = Rect::new(x, bar.y + 2.0, w, (bar.height - 4.0).max(0.0));
            let hit = self.interact(ROOT.child(LANE_TAB_BASE + idx as u64), tab);
            let selected = state.active_expr_lane == kind;
            let tab_r = self.theme().radius(RADIUS_CONTROL);
            if selected {
                self.scene().push(Command::Rect {
                    rect: tab,
                    radius: tab_r,
                    color: p
                        .accent_selection
                        .with_alpha(if dark { 0.22 } else { 0.14 }),
                });
                self.scene().push(Command::Rect {
                    rect: Rect::new(
                        tab.x + 6.0,
                        tab.bottom() - 2.0,
                        (tab.width - 12.0).max(0.0),
                        2.0,
                    ),
                    radius: 1.0,
                    color: p.accent_selection,
                });
            } else if hit.hovered {
                self.scene().push(Command::Rect {
                    rect: tab,
                    radius: tab_r,
                    color: p.surface_hover,
                });
            }
            let ink = if selected {
                p.text_primary
            } else if avail.is_available() {
                p.text_secondary
            } else {
                p.text_disabled
            };
            self.label(
                tab,
                label,
                if selected { TEXT_10.medium() } else { TEXT_10 },
                ink,
                Align::Center,
            );
            if hit.clicked && state.active_expr_lane != kind {
                state.active_expr_lane = kind;
            }
            x += w + 2.0;
        }
        self.pop_clip();
    }

    fn notes_backdrop(&mut self, f: &Frame, state: &mut NotesState) {
        let l = f.layout;
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let row_px = f.axis.row_px();
        fill(self, l.grid, p.surface_canvas);
        fill(self, l.ruler, p.ruler_background);
        fill(self, l.corner, p.ruler_background);
        fill(self, l.keys, p.surface_panel);
        fill(self, l.label, p.surface_panel);
        fill(
            self,
            l.lane,
            p.surface_canvas
                .mix(p.shell_inset, if dark { 0.58 } else { 0.52 }),
        );
        fill(self, l.vbar, p.shell_base);
        fill(self, l.hbar, p.shell_base);
        fill(
            self,
            Rect::new(l.ruler.x, l.ruler.bottom() - 1.0, l.grid.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 }),
        );
        fill(
            self,
            Rect::new(l.lane.x, l.lane.y, l.lane.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.60 } else { 0.80 }),
        );
        fill(
            self,
            Rect::new(l.keys.right() - 1.0, l.keys.y, 1.0, l.keys.height),
            p.border_subtle,
        );

        let lane_hit = self.interact(LANE_CYCLE, l.label);
        if lane_hit.hovered {
            let hover_r = self.theme().radius(RADIUS_CONTROL);
            self.scene().push(Command::Rect {
                rect: inset(l.label, 3.0, 4.0),
                radius: hover_r,
                color: p.surface_hover,
            });
        }
        if lane_hit.clicked {
            state.active_expr_lane = state.active_expr_lane.next();
        }
        self.label(
            inset(l.label, 8.0, 0.0),
            state.active_expr_lane.short_label(),
            TEXT_11.medium(),
            if lane_hit.hovered {
                p.text_primary
            } else {
                p.text_secondary
            },
            Align::Start,
        );

        let visible_rows = f.axis.visible_rows(l.grid, f.scroll);
        let scale = f.axis.scale();

        // Sculpted 3D piano keybed.
        self.push_clip(l.keys);
        let white_left = if dark {
            p.surface_raised.mix(p.highlight, 0.04)
        } else {
            p.surface_panel
        };
        let white_right = if dark {
            p.surface_panel.mix(p.shell_inset, 0.35)
        } else {
            p.surface_panel.mix(p.shell_inset, 0.42)
        };
        let black_left = if dark {
            Color::rgb(0x16, 0x1A, 0x22)
        } else {
            Color::rgb(0x23, 0x27, 0x31)
        };
        let black_right = if dark {
            Color::rgb(0x28, 0x2E, 0x3A)
        } else {
            Color::rgb(0x37, 0x3E, 0x4C)
        };
        let white_stops: Arc<[(f32, Color)]> = Arc::from([(0.0, white_left), (1.0, white_right)]);
        let black_stops: Arc<[(f32, Color)]> = Arc::from([(0.0, black_left), (1.0, black_right)]);
        for row_idx in visible_rows.clone() {
            let Some(key) = f.axis.key_of_row(row_idx) else {
                continue;
            };
            let row = Rect::new(l.keys.x, f.row_top(row_idx), l.keys.width - 1.0, row_px);
            self.scene().push(Command::LinearGradient {
                rect: row,
                radius: 0.0,
                from: Point::new(row.x, row.center().y),
                to: Point::new(row.right(), row.center().y),
                stops: Arc::clone(&white_stops),
            });
            if let Some(spec) = scale {
                if spec.is_root(key) {
                    fill(
                        self,
                        row,
                        p.accent_selection.with_alpha(SCALE_ROOT_TINT_ALPHA),
                    );
                } else if spec.contains(key) {
                    fill(
                        self,
                        row,
                        p.accent_selection.with_alpha(SCALE_IN_TINT_ALPHA),
                    );
                } else {
                    fill(
                        self,
                        row,
                        p.shadow.with_alpha(if dark { 0.22 } else { 0.07 }),
                    );
                }
            }
            if is_black(key) {
                let short_w = (row.width * 0.62).round();
                let short_h = (row_px - 2.0).max(2.0);
                let short = Rect::new(row.x - 2.0, row.y + 1.0, short_w + 2.0, short_h);
                let br = 2.5_f32.min(short_h * 0.5);
                self.scene().push(Command::Shadow {
                    rect: short,
                    radius: br,
                    offset: Point::new(1.5, 1.0),
                    blur: 2.5,
                    spread: 0.0,
                    color: p.shadow.with_alpha(if dark { 0.48 } else { 0.24 }),
                });
                self.scene().push(Command::LinearGradient {
                    rect: short,
                    radius: br,
                    from: Point::new(row.x, short.center().y),
                    to: Point::new(short.right(), short.center().y),
                    stops: Arc::clone(&black_stops),
                });
                // Subtle specular edge catch along top & right face of sculpted black key.
                fill(
                    self,
                    Rect::new(row.x, short.y + 0.5, (short_w - 2.0).max(0.0), 1.0),
                    p.highlight.with_alpha(if dark { 0.14 } else { 0.18 }),
                );
            }
            let sep_alpha = if key % 12 == 0 {
                if dark {
                    0.60
                } else {
                    0.78
                }
            } else if dark {
                0.34
            } else {
                0.48
            };
            fill(
                self,
                Rect::new(row.x, row.bottom() - 1.0, row.width, 1.0),
                p.border_subtle.with_alpha(sep_alpha),
            );
            let show_label = if f.axis.is_folded() {
                row_px >= 10.0
            } else {
                key % 12 == 0 || (row_px >= 20.0 && scale.is_some_and(|s| s.is_root(key)))
            };
            if show_label {
                let text_rect = if f.axis.is_folded() && !is_black(key) {
                    Rect::new(row.x + 6.0, row.y, row.width - 8.0, row_px)
                } else {
                    Rect::new(row.x + row.width * 0.62, row.y, row.width * 0.36, row_px)
                };
                self.label(
                    text_rect,
                    &key_name(key),
                    TEXT_10.mono(),
                    if key % 12 == 0 {
                        p.text_primary
                    } else {
                        p.text_secondary
                    },
                    Align::End,
                );
            }
        }
        self.pop_clip();

        // Alternating bar shading + gentle scale-row tinting across note grid & lane.
        let marks = ruler(f.view.viewport, f64::from(l.grid.width), f.view.meters);
        self.push_clip(l.grid);
        draw_notes_alternating_bars(self, l.grid, f.view.viewport, f.view.meters, &marks);
        for row_idx in visible_rows {
            let Some(key) = f.axis.key_of_row(row_idx) else {
                continue;
            };
            let row = Rect::new(l.grid.x, f.row_top(row_idx), l.grid.width, row_px);
            if let Some(spec) = scale {
                if spec.is_root(key) {
                    fill(
                        self,
                        row,
                        p.accent_selection.with_alpha(SCALE_ROOT_TINT_ALPHA),
                    );
                } else if spec.contains(key) {
                    fill(
                        self,
                        row,
                        p.accent_selection.with_alpha(SCALE_IN_TINT_ALPHA),
                    );
                } else {
                    fill(
                        self,
                        row,
                        p.shadow.with_alpha(if dark {
                            SCALE_OUT_SHADE_ALPHA * 0.75
                        } else {
                            0.045
                        }),
                    );
                }
            } else if is_black(key) {
                fill(
                    self,
                    row,
                    p.shell_inset.with_alpha(if dark { 0.36 } else { 0.34 }),
                );
            }
            let line = if key % 12 == 0 {
                p.grid_bar_line.with_alpha(if dark { 0.38 } else { 0.42 })
            } else {
                p.grid_line.with_alpha(if dark { 0.16 } else { 0.22 })
            };
            fill(self, Rect::new(row.x, row.y - 1.0, row.width, 1.0), line);
        }
        // Subtle right drop shadow cast by the sculpted piano keybed onto the grid.
        self.scene().push(Command::LinearGradient {
            rect: Rect::new(l.grid.x, l.grid.y, 7.0_f32.min(l.grid.width), l.grid.height),
            radius: 0.0,
            from: Point::new(l.grid.x, l.grid.center().y),
            to: Point::new(l.grid.x + 7.0, l.grid.center().y),
            stops: Arc::from([
                (0.0, p.shadow.with_alpha(if dark { 0.32 } else { 0.09 })),
                (1.0, p.shadow.with_alpha(0.0)),
            ]),
        });
        self.pop_clip();

        self.push_clip(l.lane);
        draw_notes_alternating_bars(self, l.lane, f.view.viewport, f.view.meters, &marks);
        self.pop_clip();
    }

    fn notes_draw(
        &mut self,
        f: &Frame,
        extras: &DrawExtras,
        shown: &mut Vec<Shown>,
        stems: &mut Vec<Shown>,
        ghost_shown: &mut Vec<GhostShown>,
    ) -> (usize, usize) {
        let l = f.layout;
        let view = f.view;
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let marks = ruler(view.viewport, f64::from(l.grid.width), view.meters);
        self.push_clip(Rect::new(
            l.ruler.x,
            l.ruler.y,
            l.grid.width,
            l.ruler.height,
        ));
        for mark in &marks {
            let x = f.x(mark.tick).round();
            let (height, color) = match mark.level {
                RulerLevel::Bar => (
                    (l.ruler.height * 0.72).floor(),
                    p.border_strong.with_alpha(0.72),
                ),
                RulerLevel::Beat => (
                    (l.ruler.height * 0.38).floor(),
                    p.border_subtle.with_alpha(0.85),
                ),
                RulerLevel::Tick => (
                    (l.ruler.height * 0.24).floor(),
                    p.border_subtle.with_alpha(0.60),
                ),
            };
            fill(
                self,
                Rect::new(x, l.ruler.bottom() - height, 1.0, height),
                color,
            );
            if let Some(text) = &mark.label {
                self.label(
                    Rect::new(x + 4.0, l.ruler.y + 2.0, 80.0, 14.0),
                    text,
                    TEXT_10.mono(),
                    p.text_secondary,
                    Align::Start,
                );
            }
        }
        self.pop_clip();
        self.push_clip(Rect::new(
            l.grid.x,
            l.grid.y,
            l.grid.width,
            l.grid.height + l.lane.height,
        ));
        let span = Rect::new(l.grid.x, l.grid.y, l.grid.width, l.grid.height);
        let bar_col = p.grid_bar_line.with_alpha(if dark { 0.42 } else { 0.44 });
        let beat_col = p.grid_line.with_alpha(if dark { 0.22 } else { 0.26 });
        for mark in &marks {
            let x = f.x(mark.tick).round();
            let color = if mark.level == RulerLevel::Bar {
                bar_col
            } else {
                beat_col
            };
            fill(self, Rect::new(x, span.y, 1.0, span.height), color);
            fill(self, Rect::new(x, l.lane.y, 1.0, l.lane.height), color);
        }
        let step = view.grid_step;
        if step > 0 && step as f64 * view.viewport.scale >= 12.0 {
            let left = view.viewport.px_to_tick(0.0);
            let right = view.viewport.px_to_tick(f64::from(l.grid.width));
            let first = (left / step as f64).ceil() as i64;
            let last = (right / step as f64).floor() as i64;
            let step_col = p.grid_line.with_alpha(if dark { 0.13 } else { 0.16 });
            for index in first..=last.min(first.saturating_add(4_096)) {
                let x = f.x(index.saturating_mul(step)).round();
                fill(self, Rect::new(x, span.y, 1.0, span.height), step_col);
            }
        }
        let (start, end) = view.clip;
        let (x0, x1) = (f.x(start).round(), f.x(end).round());
        let shade = p.shell_inset.with_alpha(if dark { 0.56 } else { 0.52 });
        fill(
            self,
            Rect::new(
                l.grid.x,
                l.grid.y,
                (x0 - l.grid.x).max(0.0),
                l.grid.height + l.lane.height,
            ),
            shade,
        );
        fill(
            self,
            Rect::new(
                x1,
                l.grid.y,
                (l.grid.right() - x1).max(0.0),
                l.grid.height + l.lane.height,
            ),
            shade,
        );
        for x in [x0, x1 - 1.0] {
            fill(
                self,
                Rect::new(
                    x,
                    l.ruler.y,
                    1.5,
                    l.ruler.height + l.grid.height + l.lane.height,
                ),
                view.color.with_alpha(0.75),
            );
        }
        self.pop_clip();

        let (vis_start, vis_end) = f.visible_ticks;
        let active_range = if extras.notes_sorted {
            cull_sorted_notes(view.notes, vis_start, vis_end, extras.max_note_duration)
        } else {
            0..view.notes.len()
        };
        let active_slice = &view.notes[active_range];
        let mut culled_active_count = view.notes.len() - active_slice.len();
        let mut culled_ghost_count = 0_usize;

        self.push_clip(l.grid);

        for ghost in extras.ghost_notes {
            if !note_in_tick_window(ghost.start, ghost.end, vis_start, vis_end) {
                culled_ghost_count += 1;
                continue;
            }
            let Some(rect) = f.note_rect(ghost.start, ghost.end, ghost.key) else {
                continue;
            };
            let visible = rect.intersect(l.grid);
            if visible.width <= 0.0 || visible.height <= 0.0 {
                culled_ghost_count += 1;
                continue;
            }
            self.draw_ghost_layer_note(ghost, visible);
            ghost_shown.push(GhostShown {
                clip_id: ghost.clip_id,
                visible,
            });
        }

        for note in active_slice {
            if !note_in_tick_window(note.start, note.end, vis_start, vis_end) {
                culled_active_count += 1;
                continue;
            }
            let Some(rect) = f.note_rect(note.start, note.end, note.key) else {
                continue;
            };
            let visible = rect.intersect(l.grid);
            if visible.width <= 0.0 || visible.height <= 0.0 {
                culled_active_count += 1;
                continue;
            }
            let expr = extras
                .expressions
                .iter()
                .find(|entry| entry.note_id == note.id);
            self.draw_note(view.color, note, rect, visible, expr, f);
            if !note.ghost {
                shown.push(Shown {
                    id: note.id,
                    rect,
                    visible,
                });
            }
        }
        self.pop_clip();

        self.draw_expression_lane(f, extras, active_slice, stems);

        if let Some(tick) = view.playhead {
            let x = f.x(tick).round();
            let band = Rect::new(
                l.grid.x,
                l.ruler.y,
                l.grid.width,
                l.ruler.height + l.grid.height + l.lane.height,
            );
            self.push_clip(band);
            fill(
                self,
                Rect::new(x - 2.0, band.y, 5.0, band.height),
                p.playhead_glow.with_alpha(p.playhead_glow.a * 0.55),
            );
            fill(
                self,
                Rect::new(x - 1.0, band.y, 3.0, band.height),
                p.playhead_glow,
            );
            fill(
                self,
                Rect::new(x, band.y, 1.5, band.height),
                p.accent_playhead,
            );
            let cx = x + 0.75;
            let mut cap = PathData::new();
            cap.move_to(Point::new(cx - 5.0, l.ruler.y + 1.0));
            cap.line_to(Point::new(cx + 5.0, l.ruler.y + 1.0));
            cap.line_to(Point::new(cx + 5.0, l.ruler.y + 5.5));
            cap.line_to(Point::new(cx, l.ruler.y + 10.5));
            cap.line_to(Point::new(cx - 5.0, l.ruler.y + 5.5));
            cap.close();
            self.scene().push(Command::Path {
                path: Arc::new(cap),
                fill: Some(p.accent_playhead),
                stroke: None,
            });
            self.pop_clip();
        }
        if let Some(text) = view.hint {
            self.push_clip(l.grid);
            let width = self.text().layout(text, TEXT_11, None).width();
            let plate = Rect::new(
                l.grid.x + 12.0,
                l.grid.y + 10.0,
                width + 20.0,
                TEXT_11.line_height + 10.0,
            );
            let plate_r = self.theme().radius(RADIUS_CONTROL);
            self.scene().push(Command::Shadow {
                rect: plate,
                radius: plate_r,
                offset: Point::new(0.0, 2.0),
                blur: 8.0,
                spread: 0.0,
                color: p.shadow.with_alpha(if dark { 0.36 } else { 0.10 }),
            });
            self.scene().push(Command::Rect {
                rect: plate,
                radius: plate_r,
                color: p.surface_panel.with_alpha(0.94),
            });
            self.scene().push(Command::Outline {
                rect: plate,
                radius: plate_r,
                width: 1.0,
                color: p.border_subtle,
            });
            self.label(
                inset(plate, 10.0, 0.0),
                text,
                TEXT_11,
                p.text_primary,
                Align::Start,
            );
            self.pop_clip();
        }
        (culled_active_count, culled_ghost_count)
    }

    fn draw_expression_lane(
        &mut self,
        f: &Frame,
        extras: &DrawExtras,
        visible_notes: &[NoteLook],
        stems: &mut Vec<Shown>,
    ) {
        let l = f.layout;
        let view = f.view;
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let (vis_start, vis_end) = f.visible_ticks;
        let kind = f.active_lane;
        let availability =
            expr_lane_availability(kind, extras.expressions, extras.supported_expr_lanes);

        self.push_clip(l.lane);
        let inner = inset(l.lane, 0.0, 4.0);

        if kind.is_bipolar() && inner.height > 0.0 {
            let mid_y = inner.center().y.round();
            fill(
                self,
                Rect::new(inner.x, mid_y, inner.width, 1.0),
                p.border_strong.with_alpha(0.45),
            );
        }

        match availability {
            ExprLaneAvailability::Unavailable(reason) => {
                // Honest graceful-degradation pill (never faked MPE curves/values).
                let badge_w = (self.text().layout(reason, TEXT_10, None).width() + 22.0)
                    .min((l.lane.width - 16.0).max(0.0));
                let badge_h = 20.0_f32.min((l.lane.height - 4.0).max(0.0));
                if badge_w > 12.0 && badge_h > 8.0 {
                    let badge = Rect::new(
                        (l.lane.center().x - badge_w / 2.0).round(),
                        (l.lane.center().y - badge_h / 2.0).round(),
                        badge_w,
                        badge_h,
                    );
                    self.scene().push(Command::Shadow {
                        rect: badge,
                        radius: RADIUS_PILL,
                        offset: Point::new(0.0, 1.0),
                        blur: 5.0,
                        spread: 0.0,
                        color: p.shadow.with_alpha(if dark { 0.30 } else { 0.08 }),
                    });
                    self.scene().push(Command::Rect {
                        rect: badge,
                        radius: RADIUS_PILL,
                        color: p.surface_panel.with_alpha(0.88),
                    });
                    self.scene().push(Command::Outline {
                        rect: badge,
                        radius: RADIUS_PILL,
                        width: 1.0,
                        color: p.border_subtle.with_alpha(0.85),
                    });
                    self.label(
                        inset(badge, 8.0, 0.0),
                        reason,
                        TEXT_10,
                        p.text_muted,
                        Align::Center,
                    );
                }
            }
            ExprLaneAvailability::Available => {
                if kind == ExprLaneKind::Velocity {
                    for note in visible_notes {
                        if !note_in_tick_window(note.start, note.end, vis_start, vis_end) {
                            continue;
                        }
                        let x = f.x(note.start).round();
                        let top = inner.bottom()
                            - f32::from(note.velocity.min(127)) / 127.0 * inner.height;
                        let stem = Rect::new(
                            x,
                            top.round(),
                            STEM_WIDTH,
                            (inner.bottom() - top).round().max(1.0),
                        );
                        let color = match (note.selected, note.ghost) {
                            (_, true) => view.color.with_alpha(0.35),
                            (true, _) => p.accent_selection,
                            _ => view
                                .color
                                .mix(p.text_primary, if dark { 0.14 } else { 0.24 }),
                        };
                        let stem_bar = Rect::new(
                            x + 1.5,
                            top.round(),
                            3.0,
                            (inner.bottom() - top).round().max(1.0),
                        );
                        self.scene().push(Command::Rect {
                            rect: stem_bar,
                            radius: 1.5,
                            color: color.with_alpha(color.a * 0.65),
                        });
                        let head_c = Point::new(x + 3.0, top.round().max(inner.y + 3.0));
                        if note.selected && !note.ghost {
                            self.scene().push(Command::Circle {
                                center: head_c,
                                radius: 5.0,
                                color: p.accent_selection.with_alpha(0.28),
                            });
                        }
                        self.scene().push(Command::Circle {
                            center: head_c,
                            radius: 3.0,
                            color,
                        });
                        if !note.ghost {
                            let reach = Rect::new(
                                x - STEM_REACH,
                                inner.y,
                                STEM_WIDTH + 2.0 * STEM_REACH,
                                inner.height,
                            );
                            stems.push(Shown {
                                id: note.id,
                                rect: stem,
                                visible: reach.intersect(l.lane),
                            });
                        }
                    }
                } else if kind.is_continuous_curve() {
                    // Smooth Bezier MPE expression curves with translucent fill wash & luminous nodes.
                    let baseline_y = if kind.is_bipolar() {
                        inner.center().y
                    } else {
                        inner.bottom()
                    };
                    for note in visible_notes {
                        if !note_in_tick_window(note.start, note.end, vis_start, vis_end) {
                            continue;
                        }
                        let Some(data) = extras.expressions.iter().find(|e| e.note_id == note.id)
                        else {
                            continue;
                        };
                        let pts = data.curve_points(kind);
                        if pts.is_empty() {
                            continue;
                        }
                        let focused = extras.focused_note.is_none_or(|id| id == note.id);
                        let alpha = if note.ghost {
                            0.25
                        } else if focused {
                            1.0
                        } else {
                            0.30
                        };
                        let stroke_color = if note.selected {
                            p.accent_selection.with_alpha(alpha)
                        } else {
                            p.accent_modulation.with_alpha(alpha)
                        };
                        let map_pt = |pt: &ExprPoint| {
                            let x = f.x(note.start.saturating_add(pt.offset_ticks));
                            let norm = if kind.is_bipolar() {
                                let clamped = if kind == ExprLaneKind::PitchBend {
                                    (pt.value / PITCH_BEND_DISPLAY_SEMITONES).clamp(-1.0, 1.0)
                                } else {
                                    pt.value.clamp(-1.0, 1.0)
                                };
                                (clamped + 1.0) * 0.5
                            } else {
                                pt.value.clamp(0.0, 1.0)
                            };
                            Point::new(x, inner.bottom() - norm * inner.height)
                        };
                        let mapped: Vec<(Point, ExprSegShape)> =
                            pts.iter().map(|pt| (map_pt(pt), pt.shape)).collect();
                        if mapped.len() >= 2 {
                            push_smooth_expr_curve(
                                self,
                                &mapped,
                                baseline_y,
                                stroke_color,
                                focused && !note.ghost,
                            );
                        }
                        if focused {
                            for &(pt, _) in &mapped {
                                self.scene().push(Command::Circle {
                                    center: pt,
                                    radius: 4.5,
                                    color: stroke_color.with_alpha(0.22),
                                });
                                self.scene().push(Command::Circle {
                                    center: pt,
                                    radius: 3.0,
                                    color: p.surface_canvas,
                                });
                                self.scene().push(Command::Circle {
                                    center: pt,
                                    radius: 2.1,
                                    color: stroke_color,
                                });
                            }
                        }
                    }
                } else {
                    for note in visible_notes {
                        if !note_in_tick_window(note.start, note.end, vis_start, vis_end) {
                            continue;
                        }
                        let data = extras.expressions.iter().find(|e| e.note_id == note.id);
                        let raw = match kind {
                            ExprLaneKind::ReleaseVelocity => data
                                .and_then(|d| d.release_velocity)
                                .map_or(kind.default_normalized(), |v| {
                                    f32::from(v.min(127)) / 127.0
                                }),
                            ExprLaneKind::Gain => {
                                data.and_then(|d| d.gain).unwrap_or(0.0).clamp(-1.0, 1.0)
                            }
                            ExprLaneKind::Pan => {
                                data.and_then(|d| d.pan).unwrap_or(0.0).clamp(-1.0, 1.0)
                            }
                            ExprLaneKind::Chance => {
                                data.and_then(|d| d.chance).unwrap_or(1.0).clamp(0.0, 1.0)
                            }
                            _ => kind.default_normalized(),
                        };
                        let x = f.x(note.start).round();
                        let (stem, tip_y) = if kind.is_bipolar() {
                            let mid = inner.center().y;
                            let target = mid - raw * (inner.height * 0.5);
                            (
                                Rect::new(
                                    x,
                                    target.min(mid).round(),
                                    STEM_WIDTH,
                                    (target - mid).abs().round().max(1.0),
                                ),
                                target.round(),
                            )
                        } else {
                            let top = inner.bottom() - raw.clamp(0.0, 1.0) * inner.height;
                            (
                                Rect::new(
                                    x,
                                    top.round(),
                                    STEM_WIDTH,
                                    (inner.bottom() - top).round().max(1.0),
                                ),
                                top.round(),
                            )
                        };
                        let color = match (note.selected, note.ghost) {
                            (_, true) => view.color.with_alpha(0.35),
                            (true, _) => p.accent_selection,
                            _ => p.accent_modulation,
                        };
                        let bar = Rect::new(x + 1.5, stem.y, 3.0, stem.height);
                        self.scene().push(Command::Rect {
                            rect: bar,
                            radius: 1.5,
                            color: color.with_alpha(color.a * 0.65),
                        });
                        self.scene().push(Command::Circle {
                            center: Point::new(
                                x + 3.0,
                                tip_y.clamp(inner.y + 3.0, inner.bottom() - 3.0),
                            ),
                            radius: 3.0,
                            color,
                        });
                        if !note.ghost {
                            let reach = Rect::new(
                                x - STEM_REACH,
                                inner.y,
                                STEM_WIDTH + 2.0 * STEM_REACH,
                                inner.height,
                            );
                            stems.push(Shown {
                                id: note.id,
                                rect: stem,
                                visible: reach.intersect(l.lane),
                            });
                        }
                    }
                }
            }
        }
        self.pop_clip();
    }

    fn draw_ghost_layer_note(&mut self, ghost: &GhostNoteLook, rect: Rect) {
        let p = self.theme().palette;
        let body = ghost.color.mix(p.surface_raised, 0.25);
        let note_r = self
            .theme()
            .radius(4.0)
            .min(rect.width * 0.5)
            .min(rect.height * 0.5);
        self.scene().push(Command::Rect {
            rect,
            radius: note_r,
            color: body.with_alpha(GHOST_NOTE_ALPHA),
        });
        dashed_outline(self, rect, ghost.color.with_alpha(0.65));
    }

    fn draw_note(
        &mut self,
        color: Color,
        note: &NoteLook,
        rect: Rect,
        visible: Rect,
        expr: Option<&NoteExprData>,
        f: &Frame,
    ) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let strength = f32::from(note.velocity.min(127)) / 127.0;
        let body_base = if dark {
            color
                .mix(p.surface_panel, 0.44 * (1.0 - strength))
                .mix(p.highlight, 0.14 * strength)
        } else {
            color
                .mix(p.text_primary, 0.12 * strength)
                .mix(p.surface_raised, 0.46 * (1.0 - strength))
        };
        let (face_top, face_bot, edge) = if note.selected {
            let sel = p
                .accent_selection
                .mix(p.highlight, if dark { 0.20 } else { 0.12 });
            (
                sel.mix(p.highlight, 0.14),
                p.accent_selection,
                p.accent_selection.mix(p.highlight, 0.48),
            )
        } else {
            (
                body_base.mix(p.highlight, if dark { 0.12 } else { 0.16 }),
                body_base.mix(p.shadow, if dark { 0.18 } else { 0.08 }),
                color.mix(if dark { p.highlight } else { p.text_primary }, 0.32),
            )
        };
        let pressure_boost = expr
            .and_then(|e| e.pressure.first())
            .map_or(1.0, |pt| 0.72 + 0.28 * pt.value.clamp(0.0, 1.0));
        let alpha = if note.ghost {
            0.45
        } else {
            pressure_boost.clamp(0.5, 1.0)
        };
        let note_r = self
            .theme()
            .radius(4.0)
            .min(rect.width * 0.5)
            .min(rect.height * 0.5);

        if note.selected && !note.ghost && visible.width >= 4.0 {
            self.scene().push(Command::Shadow {
                rect: visible,
                radius: note_r,
                offset: Point::new(0.0, 0.0),
                blur: 6.0,
                spread: 0.5,
                color: p
                    .accent_selection
                    .with_alpha(if dark { 0.44 } else { 0.28 }),
            });
        }

        if note.ghost {
            self.scene().push(Command::Rect {
                rect,
                radius: note_r,
                color: face_top.with_alpha(alpha),
            });
            dashed_outline(self, visible, edge.with_alpha(0.65));
        } else {
            self.scene().push(Command::Gradient {
                rect,
                radius: note_r,
                top: face_top.with_alpha(alpha),
                bottom: face_bot.with_alpha(alpha),
            });
            if visible.width >= 6.0 && visible.height >= 5.0 {
                fill(
                    self,
                    Rect::new(
                        visible.x + 2.0,
                        visible.y + 0.5,
                        (visible.width - 4.0).max(0.0),
                        1.0,
                    ),
                    p.highlight
                        .with_alpha((if dark { 0.24 } else { 0.44 }) * alpha),
                );
            }
            if visible.width >= 8.0 && visible.height >= 5.0 {
                let vel_h = ((visible.height - 2.0) * (0.28 + 0.72 * strength)).max(2.0);
                self.scene().push(Command::Rect {
                    rect: Rect::new(rect.x + 1.0, rect.bottom() - 1.0 - vel_h, 2.0, vel_h),
                    radius: 1.0,
                    color: p.highlight.with_alpha(0.45 * alpha),
                });
            }
            self.scene().push(Command::Outline {
                rect,
                radius: note_r,
                width: if note.selected { 1.5 } else { 1.0 },
                color: edge.with_alpha(if note.selected { 0.96 } else { 0.62 * alpha }),
            });
        }

        // Pitch label inside tall, wide notes, clamped strictly to visible grid bounds so
        // huge/off-screen note coordinates never overflow glyph layout.
        if !note.ghost
            && visible.height >= NOTE_LABEL_MIN_HEIGHT
            && visible.width >= NOTE_LABEL_MIN_WIDTH
            && visible.x.is_finite()
            && visible.y.is_finite()
            && visible.width.is_finite()
        {
            let composited = composite_over(face_bot.with_alpha(alpha), p.surface_canvas);
            let ink = best_text_on(
                composited,
                Color::rgb(0xFF, 0xFF, 0xFF),
                Color::rgb(0x11, 0x14, 0x18),
            );
            let label_rect = Rect::new(
                visible.x + 5.0,
                visible.y,
                (visible.width - 7.0).max(0.0),
                visible.height,
            );
            self.label(
                label_rect,
                &key_name(note.key),
                TEXT_10.medium(),
                ink,
                Align::Start,
            );
        }

        if let Some(expr) = expr {
            if expr.timbre.len() >= 2 {
                let inner_h = (rect.height - 4.0).max(1.0);
                let mut path = PathData::new();
                let mut prev: Option<Point> = None;
                for pt in &expr.timbre {
                    let x = f
                        .x(note.start.saturating_add(pt.offset_ticks))
                        .clamp(rect.x, rect.right());
                    let y = rect.bottom() - 2.0 - pt.value.clamp(0.0, 1.0) * inner_h;
                    let cur = Point::new(x, y);
                    if let Some(p0) = prev {
                        let mx = (p0.x + cur.x) * 0.5;
                        path.cubic_to(Point::new(mx, p0.y), Point::new(mx, cur.y), cur);
                    } else {
                        path.move_to(cur);
                    }
                    prev = Some(cur);
                }
                self.scene().push(Command::Path {
                    path: Arc::new(path),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 1.25,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: p.highlight.with_alpha(0.78),
                    }),
                });
            }
            if expr.pitch_bend.len() >= 2 {
                let row_px = f.axis.row_px();
                let center_y = rect.center().y;
                let mut path = PathData::new();
                let mut prev: Option<Point> = None;
                for pt in &expr.pitch_bend {
                    let x = f.x(note.start.saturating_add(pt.offset_ticks));
                    let semi = pt
                        .value
                        .clamp(-PITCH_BEND_DISPLAY_SEMITONES, PITCH_BEND_DISPLAY_SEMITONES);
                    let cur = Point::new(x, center_y - semi * row_px);
                    if let Some(p0) = prev {
                        let mx = (p0.x + cur.x) * 0.5;
                        path.cubic_to(Point::new(mx, p0.y), Point::new(mx, cur.y), cur);
                    } else {
                        path.move_to(cur);
                    }
                    prev = Some(cur);
                }
                self.scene().push(Command::Path {
                    path: Arc::new(path),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 1.75,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: p.accent_modulation,
                    }),
                });
            }
        }
    }

    fn notes_navigation(
        &mut self,
        f: &Frame,
        state: &mut NotesState,
        actions: &mut Vec<NoteAction>,
    ) {
        let l = f.layout;
        let content_rows = f.axis.total_height();
        self.scrollbar(
            VBAR,
            l.vbar,
            Axis::Vertical,
            content_rows,
            l.grid.height,
            &mut state.scroll,
        );
        let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
        let content_px = (f.view.content_ticks.max(0.0) * scale).min(LIMIT) as f32;
        state.horizontal.offset =
            (f.view.viewport.px_to_tick(0.0) * scale).clamp(0.0, LIMIT) as f32;
        let moved = self.scrollbar(
            HBAR,
            l.hbar,
            Axis::Horizontal,
            content_px,
            l.grid.width,
            &mut state.horizontal,
        );
        if let Some(offset) = moved.changed {
            actions.push(NoteAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }
    }

    fn notes_input_with_expr(
        &mut self,
        f: &Frame,
        state: &mut NotesState,
        shown: &[Shown],
        extras: &DrawExtras,
        actions: &mut Vec<NoteAction>,
        roll_actions: &mut Vec<PianoRollAction>,
    ) {
        let l = f.layout;
        let tool = f.view.tools.tool;
        if tool != NotesTool::Erase {
            state.erase_pending = None;
        }
        if tool != NotesTool::Draw {
            state.draw_click = None;
        }
        let (strokes, ordered) = match tool {
            NotesTool::Select => (state.pad.run(self, GRID, l.grid), Vec::new()),
            NotesTool::Draw | NotesTool::Erase => {
                (Vec::new(), state.pad.run_ordered(self, GRID, l.grid))
            }
        };
        let wheel = state.pad.wheel();
        let held = state.pad.modifiers();
        if wheel.y != 0.0 || wheel.x != 0.0 {
            let line = f64::from(crate::SCROLL_LINE_PIXELS);
            if held.control {
                let anchor = self
                    .pointer()
                    .map_or(l.grid.width / 2.0, |at| (at.x - l.grid.x).max(0.0));
                let factor = WHEEL_ZOOM.powf(f64::from(wheel.y).clamp(-8.0, 8.0));
                actions.push(NoteAction::Zoom {
                    anchor_px: anchor,
                    factor,
                });
            } else if held.alt {
                let old_row = state.key_row_height();
                let factor = KEY_WHEEL_ZOOM.powf(wheel.y.clamp(-8.0, 8.0));
                let new_row = state.zoom_keys(factor);
                if old_row > 0.0 && (new_row - old_row).abs() > 1.0e-5 {
                    let anchor_y = self
                        .pointer()
                        .map_or(l.grid.height / 2.0, |at| (at.y - l.grid.y).max(0.0));
                    let row_at_cursor = (state.scroll.offset + anchor_y) / old_row;
                    let max_scroll = (f.axis.row_count() as f32 * new_row - l.grid.height).max(0.0);
                    state.scroll.offset =
                        (row_at_cursor * new_row - anchor_y).clamp(0.0, max_scroll);
                }
            } else if held.shift || wheel.x != 0.0 {
                let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
                let pan = f64::from(wheel.x) + if held.shift { f64::from(wheel.y) } else { 0.0 };
                let left = f.view.viewport.px_to_tick(0.0) - pan * line / scale;
                actions.push(NoteAction::ScrollTimeline {
                    left_ticks: left.clamp(0.0, LIMIT),
                });
            } else {
                state.scroll.offset -= wheel.y * crate::SCROLL_LINE_PIXELS;
            }
        }
        for stroke in strokes {
            // Alt+Click or Double-click on a ghost-layer note promotes that clip layer.
            if let Stroke::Tap {
                at,
                double,
                modifiers,
            } = stroke
            {
                if (modifiers.alt || double) && pick(&state.shown, at).is_none() {
                    if let Some(clip_id) = pick_ghost(&state.ghost_shown, at) {
                        roll_actions.push(PianoRollAction::PromoteLayer(clip_id));
                        continue;
                    }
                }
            }
            grid_stroke(f, state, shown, stroke, actions);
        }
        for stroke in ordered {
            match stroke {
                OrderedStroke::Stroke(stroke) => grid_stroke(f, state, shown, stroke, actions),
                OrderedStroke::Tap {
                    at,
                    press,
                    modifiers,
                } if tool == NotesTool::Draw => {
                    if modifiers.alt && pick(shown, at).is_none() {
                        if let Some(clip_id) = pick_ghost(&state.ghost_shown, at) {
                            roll_actions.push(PianoRollAction::PromoteLayer(clip_id));
                            continue;
                        }
                    }
                    actions.extend(draw_tap(
                        f,
                        &mut state.draw_click,
                        shown,
                        at,
                        press,
                        modifiers,
                    ));
                }
                OrderedStroke::Tap { at, .. } => {
                    state.erase_pending = None;
                    if let Some(hit) = pick(shown, at) {
                        erase_note(hit.note(), actions);
                    }
                }
                OrderedStroke::ResetTapSequence => state.draw_click = None,
                OrderedStroke::BeforeDrag { from, at } if tool == NotesTool::Erase => {
                    let trail = state
                        .erase_pending
                        .get_or_insert_with(|| EraseTrail::start(from));
                    trail.advance(shown, at, |_| {});
                }
                OrderedStroke::BeforeDrag { .. } => {}
            }
        }
        let lane = state.lane.run(self, STEMS, l.lane);
        let lane_available = expr_lane_availability(
            f.active_lane,
            extras.expressions,
            extras.supported_expr_lanes,
        )
        .is_available();
        if lane_available {
            for stroke in lane {
                if f.active_lane == ExprLaneKind::Velocity {
                    lane_stroke(f, state, stroke, actions);
                } else {
                    expr_lane_stroke(f, state, stroke, roll_actions);
                }
            }
        }
        let pointer = self.pointer().and_then(finite);
        let idle = !self.is_dragging();
        let over = pointer.filter(|at| l.grid.contains(*at) && idle);
        let hit = match state.drag {
            Some(Drag::Note(grab)) => Some(grab),
            None if tool == NotesTool::Select => over.and_then(|at| pick(&state.shown, at)),
            None if tool == NotesTool::Draw => over.and_then(|at| pick(shown, at)),
            _ => None,
        };
        match hit {
            Some(Grab::Body(_)) if state.drag.is_some() => {
                self.request_cursor(CursorIcon::Grabbing)
            }
            Some(Grab::Body(_)) => self.request_cursor(CursorIcon::Grab),
            Some(Grab::Edge(..)) => self.request_cursor(CursorIcon::ResizeHorizontal),
            None => {}
        }
    }

    fn notes_overlay(&mut self, f: &Frame, state: &NotesState, shown: &[Shown]) {
        let p = self.theme().palette;
        let Some(pointer) = self.pointer().and_then(finite) else {
            return;
        };
        let origin = state.pad.origin();
        if matches!(state.drag, Some(Drag::Marquee { .. })) {
            if let Some(from) = origin {
                let area = Rect::new(
                    from.x.min(pointer.x),
                    from.y.min(pointer.y),
                    (from.x - pointer.x).abs(),
                    (from.y - pointer.y).abs(),
                );
                let area_r = self.theme().radius(4.0);
                self.push_clip(f.layout.grid);
                self.scene().push(Command::Rect {
                    rect: area,
                    radius: area_r,
                    color: p.marquee_fill,
                });
                self.scene().push(Command::Outline {
                    rect: area,
                    radius: area_r,
                    width: 1.0,
                    color: p.marquee_border,
                });
                self.pop_clip();
            }
            return;
        }
        let modifiers = state.pad.modifiers();
        let at = match state.drag {
            Some(Drag::Draw) => pointer,
            None if f.view.tools.tool == NotesTool::Draw
                && state.pad.hovered()
                && !modifiers.primary()
                && (!self.is_dragging() || origin.is_some()) =>
            {
                let from = origin.unwrap_or(pointer);
                if !f.layout.grid.contains(from) || pick(shown, from).is_some() {
                    return;
                }
                pointer
            }
            _ => return,
        };
        let (note, allowed) = f.placement(at, modifiers);
        let Some(mut rect) =
            f.note_rect(note.start, note.start.saturating_add(note.length), note.key)
        else {
            return;
        };
        let grid = f.layout.grid;
        if rect.right() <= grid.x || rect.x >= grid.right() {
            rect.width = rect.width.min(grid.width);
            rect.x = rect
                .x
                .clamp(grid.x, (grid.right() - rect.width).max(grid.x));
        }
        let (face, border) = if allowed {
            (
                f.view.color.with_alpha(0.45),
                f.view.color.mix(p.text_primary, 0.6).with_alpha(0.55),
            )
        } else {
            (p.missing_fill, p.accent_record.with_alpha(0.62))
        };
        let r = self
            .theme()
            .radius(4.0)
            .min(rect.width * 0.5)
            .min(rect.height * 0.5);
        self.push_clip(grid);
        self.scene().push(Command::Rect {
            rect,
            radius: r,
            color: face,
        });
        self.scene().push(Command::Outline {
            rect,
            radius: r,
            width: 1.0,
            color: border,
        });
        self.pop_clip();
    }
}

fn draw_layer_eye_glyph(ui: &mut Ui, center: Point, visible: bool, color: Color) {
    let mut path = PathData::new();
    let x0 = center.x - 4.2;
    let x1 = center.x + 4.2;
    path.move_to(Point::new(x0, center.y));
    path.quad_to(
        Point::new(center.x, center.y - 3.6),
        Point::new(x1, center.y),
    );
    path.quad_to(
        Point::new(center.x, center.y + 3.6),
        Point::new(x0, center.y),
    );
    path.close();
    ui.scene().push(Command::Path {
        path: Arc::new(path),
        fill: None,
        stroke: Some(StrokeStyle {
            width: 1.15,
            cap: LineCapStyle::Round,
            join: LineJoinStyle::Round,
            dash: None,
            color,
        }),
    });
    if visible {
        ui.scene().push(Command::Circle {
            center,
            radius: 1.4,
            color,
        });
    } else {
        let mut slash = PathData::new();
        slash.move_to(Point::new(center.x - 3.6, center.y + 3.2));
        slash.line_to(Point::new(center.x + 3.6, center.y - 3.2));
        ui.scene().push(Command::Path {
            path: Arc::new(slash),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 1.2,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color,
            }),
        });
    }
}

fn draw_layer_lock_glyph(ui: &mut Ui, center: Point, locked: bool, color: Color) {
    let body = Rect::new(center.x - 3.2, center.y - 0.6, 6.4, 4.4);
    ui.scene().push(Command::Outline {
        rect: body,
        radius: 1.2,
        width: 1.15,
        color,
    });
    let mut shackle = PathData::new();
    if locked {
        shackle.move_to(Point::new(center.x - 2.0, center.y - 0.6));
        shackle.line_to(Point::new(center.x - 2.0, center.y - 2.6));
        shackle.quad_to(
            Point::new(center.x, center.y - 4.8),
            Point::new(center.x + 2.0, center.y - 2.6),
        );
        shackle.line_to(Point::new(center.x + 2.0, center.y - 0.6));
    } else {
        shackle.move_to(Point::new(center.x - 2.0, center.y - 0.6));
        shackle.line_to(Point::new(center.x - 2.0, center.y - 2.8));
        shackle.quad_to(
            Point::new(center.x + 0.2, center.y - 4.8),
            Point::new(center.x + 2.2, center.y - 3.2),
        );
    }
    ui.scene().push(Command::Path {
        path: Arc::new(shackle),
        fill: None,
        stroke: Some(StrokeStyle {
            width: 1.15,
            cap: LineCapStyle::Round,
            join: LineJoinStyle::Round,
            dash: None,
            color,
        }),
    });
}

fn notes_bar_index_at(tick: i64, meters: &[MeterEntry]) -> i64 {
    let tick = tick.max(0);
    let mut bar_idx: i64 = 0;
    let mut seg_start: i64 = 0;
    let mut seg_bar: i64 = 3840;
    for m in meters
        .iter()
        .filter(|m| m.beats_per_bar > 0 && m.beat_ticks > 0)
    {
        let m_start = m.start.max(0);
        if m_start > tick {
            break;
        }
        if m_start > seg_start {
            bar_idx = bar_idx.saturating_add((m_start - seg_start + seg_bar - 1) / seg_bar);
            seg_start = m_start;
        }
        seg_bar = i64::from(m.beats_per_bar)
            .saturating_mul(m.beat_ticks)
            .max(1);
    }
    bar_idx.saturating_add((tick - seg_start) / seg_bar)
}

fn draw_notes_alternating_bars(
    ui: &mut Ui,
    area: Rect,
    viewport: Viewport,
    meters: &[MeterEntry],
    marks: &[crate::timeline::RulerMark],
) {
    if area.is_empty() {
        return;
    }
    let p = ui.theme().palette;
    let dark = ui.theme().is_dark();
    let odd_bg = p
        .surface_canvas
        .mix(p.shell_inset, if dark { 0.44 } else { 0.35 });
    let bar_ticks: Vec<i64> = marks
        .iter()
        .filter(|m| m.level == RulerLevel::Bar)
        .map(|m| m.tick)
        .collect();
    if bar_ticks.is_empty() {
        let left_tick = viewport.left.max(0.0).floor() as i64;
        if notes_bar_index_at(left_tick, meters).rem_euclid(2) == 1 {
            fill(ui, area, odd_bg);
        }
        return;
    }
    let stride = if bar_ticks.len() >= 2 {
        (notes_bar_index_at(bar_ticks[1], meters) - notes_bar_index_at(bar_ticks[0], meters)).max(1)
    } else {
        1
    };
    let first_x = (area.x + viewport.tick_to_px(bar_ticks[0] as f64))
        .round()
        .min(area.right());
    if first_x > area.x {
        let lead_group = (notes_bar_index_at(bar_ticks[0], meters) / stride) - 1;
        if lead_group.rem_euclid(2) == 1 {
            fill(
                ui,
                Rect::new(area.x, area.y, first_x - area.x, area.height),
                odd_bg,
            );
        }
    }
    for (i, &t0) in bar_ticks.iter().enumerate() {
        let x0 = (area.x + viewport.tick_to_px(t0 as f64))
            .round()
            .max(area.x);
        let x1 = bar_ticks.get(i + 1).map_or(area.right(), |&t1| {
            (area.x + viewport.tick_to_px(t1 as f64))
                .round()
                .min(area.right())
        });
        if x1 > x0 && (notes_bar_index_at(t0, meters) / stride).rem_euclid(2) == 1 {
            fill(ui, Rect::new(x0, area.y, x1 - x0, area.height), odd_bg);
        }
    }
}

fn push_smooth_expr_curve(
    ui: &mut Ui,
    points: &[(Point, ExprSegShape)],
    baseline_y: f32,
    color: Color,
    focused: bool,
) {
    if points.len() < 2 {
        return;
    }
    let mut stroke_path = PathData::new();
    let mut fill_path = PathData::new();
    let first = points[0].0;
    stroke_path.move_to(first);
    fill_path.move_to(Point::new(first.x, baseline_y));
    fill_path.line_to(first);

    for seg in points.windows(2) {
        let (a, shape) = seg[0];
        let (b, _) = seg[1];
        match shape {
            ExprSegShape::Hold => {
                let corner = Point::new(b.x, a.y);
                stroke_path.line_to(corner);
                stroke_path.line_to(b);
                fill_path.line_to(corner);
                fill_path.line_to(b);
            }
            ExprSegShape::Linear => {
                let mx = (a.x + b.x) * 0.5;
                let c1 = Point::new(mx, a.y);
                let c2 = Point::new(mx, b.y);
                stroke_path.cubic_to(c1, c2, b);
                fill_path.cubic_to(c1, c2, b);
            }
            ExprSegShape::Curve { tension } => {
                let t = if tension.is_finite() {
                    tension.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let cx = a.x + (b.x - a.x) * 0.5;
                let cy = (a.y + b.y) * 0.5 + (b.y - a.y) * 0.35 * t;
                let ctrl = Point::new(cx, cy);
                stroke_path.quad_to(ctrl, b);
                fill_path.quad_to(ctrl, b);
            }
        }
    }
    let last = points[points.len() - 1].0;
    fill_path.line_to(Point::new(last.x, baseline_y));
    fill_path.close();

    if focused {
        ui.scene().push(Command::Path {
            path: Arc::new(fill_path),
            fill: Some(color.with_alpha(color.a * 0.16)),
            stroke: None,
        });
        let arc_path = Arc::new(stroke_path);
        ui.scene().push(Command::Path {
            path: Arc::clone(&arc_path),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 4.5,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color: color.with_alpha(color.a * 0.22),
            }),
        });
        ui.scene().push(Command::Path {
            path: arc_path,
            fill: None,
            stroke: Some(StrokeStyle {
                width: 2.0,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color,
            }),
        });
    } else {
        ui.scene().push(Command::Path {
            path: Arc::new(stroke_path),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 1.2,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color,
            }),
        });
    }
}

fn grid_stroke(
    f: &Frame,
    state: &mut NotesState,
    shown: &[Shown],
    stroke: Stroke,
    actions: &mut Vec<NoteAction>,
) {
    let tool = f.view.tools.tool;
    let shown = if tool == NotesTool::Select {
        &state.shown
    } else {
        shown
    };
    match stroke {
        Stroke::Tap {
            at,
            double,
            modifiers,
        } => match pick(shown, at) {
            Some(hit) => actions.push(NoteAction::Tap {
                note: Some(hit.note()),
                modifiers,
            }),
            None if double => actions.push(NoteAction::Create {
                tick: f.tick_at(at.x),
                key: f.key_at(at.y).clamp(0, 127) as u8,
            }),
            None => actions.push(NoteAction::Tap {
                note: None,
                modifiers,
            }),
        },
        Stroke::Begin {
            from,
            at,
            modifiers,
        } => {
            state.draw_click = None;
            state.drag = Some(match tool {
                NotesTool::Erase => Drag::Erase(
                    state
                        .erase_pending
                        .take()
                        .unwrap_or_else(|| EraseTrail::start(from)),
                ),
                NotesTool::Draw | NotesTool::Select => match pick(shown, from) {
                    Some(grab) => Drag::Note(grab),
                    None if tool == NotesTool::Draw && !modifiers.primary() => Drag::Draw,
                    None => Drag::Marquee {
                        draw: tool == NotesTool::Draw,
                    },
                },
            });
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, at, modifiers),
                DragPhase::Begin,
                actions,
            );
        }
        Stroke::Update {
            from,
            at,
            modifiers,
        } => {
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, at, modifiers),
                DragPhase::Update,
                actions,
            );
        }
        Stroke::End {
            from,
            at,
            modifiers,
        } => {
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, at, modifiers),
                DragPhase::End,
                actions,
            );
            state.drag = None;
        }
        Stroke::Cancel { from } => {
            push_drag(
                f,
                &mut state.drag,
                shown,
                (from, from, Modifiers::default()),
                DragPhase::Cancel,
                actions,
            );
            state.drag = None;
            state.erase_pending = None;
            state.draw_click = None;
        }
        Stroke::Menu { at } => {
            if tool != NotesTool::Select {
                if let Some(grab) = pick(shown, at) {
                    erase_note(grab.note(), actions);
                }
            }
        }
    }
}

fn draw_tap(
    f: &Frame,
    last_click: &mut Option<DrawClick>,
    shown: &[Shown],
    at: Point,
    press: TapPress,
    modifiers: Modifiers,
) -> Option<NoteAction> {
    let previous = last_click.take();
    if let Some(hit) = pick(shown, at) {
        return Some(NoteAction::Tap {
            note: Some(hit.note()),
            modifiers,
        });
    }
    if modifiers.primary() {
        return None;
    }

    let (candidate, allowed) = f.placement(at, modifiers);
    let placement = allowed.then_some(candidate);
    let repeated =
        previous.and_then(|previous| previous.repeated_note(press, placement?, f.view.notes));
    if let Some(note) = repeated {
        return Some(NoteAction::Tap {
            note: Some(note),
            modifiers,
        });
    }
    *last_click = placement.map(|placement| DrawClick {
        press,
        placement,
        prior_ids: f
            .view
            .notes
            .iter()
            .filter(|note| !note.ghost)
            .map(|note| note.id)
            .collect(),
    });
    Some(NoteAction::Draw {
        phase: ControlPhase::Instant,
        placement,
    })
}

fn draw_note_at(
    f: &Frame,
    at: Point,
    modifiers: Modifiers,
    phase: ControlPhase,
    actions: &mut Vec<NoteAction>,
) {
    let placement = if phase == ControlPhase::Cancel {
        None
    } else {
        let (note, allowed) = f.placement(at, modifiers);
        allowed.then_some(note)
    };
    actions.push(NoteAction::Draw { phase, placement });
}

fn erase_note(note: u64, actions: &mut Vec<NoteAction>) {
    actions.push(NoteAction::Erase {
        phase: ControlPhase::Instant,
        note: Some(note),
    });
}

fn crossed(rect: Rect, from: Point, to: Point) -> bool {
    let mut enter: f64 = 0.0;
    let mut exit: f64 = 1.0;
    let mut include_enter = true;
    let mut include_exit = true;
    for (from, to, lo, hi) in [
        (from.x, to.x, rect.x, rect.right()),
        (from.y, to.y, rect.y, rect.bottom()),
    ] {
        let delta = f64::from(to) - f64::from(from);
        if delta == 0.0 {
            if from < lo || from >= hi {
                return false;
            }
            continue;
        }
        let a = (f64::from(lo) - f64::from(from)) / delta;
        let b = (f64::from(hi) - f64::from(from)) / delta;
        let entry = a.min(b);
        if entry >= enter {
            include_enter = (entry > enter || include_enter) && delta > 0.0;
            enter = entry;
        }
        let leaving = a.max(b);
        if leaving <= exit {
            include_exit = (leaving < exit || include_exit) && delta < 0.0;
            exit = leaving;
        }
    }
    enter < exit || (enter == exit && include_enter && include_exit)
}

fn control_phase(phase: DragPhase) -> ControlPhase {
    match phase {
        DragPhase::Begin => ControlPhase::Begin,
        DragPhase::Update => ControlPhase::Update,
        DragPhase::End => ControlPhase::End,
        DragPhase::Cancel => ControlPhase::Cancel,
    }
}

fn push_drag(
    f: &Frame,
    drag: &mut Option<Drag>,
    shown: &[Shown],
    (from, at, modifiers): (Point, Point, Modifiers),
    phase: DragPhase,
    actions: &mut Vec<NoteAction>,
) {
    match drag {
        Some(Drag::Note(Grab::Body(note))) => actions.push(NoteAction::Move {
            note: *note,
            phase,
            delta_ticks: f.tick_at(at.x) - f.tick_at(from.x),
            delta_keys: f.key_at(at.y) - f.key_at(from.y),
            modifiers,
        }),
        Some(Drag::Note(Grab::Edge(note, edge))) => actions.push(NoteAction::Resize {
            note: *note,
            edge: *edge,
            phase,
            tick: f.tick_at(at.x),
            modifiers,
        }),
        Some(Drag::Marquee { draw }) if phase == DragPhase::End => {
            let (a, b) = (f.tick_at(from.x), f.tick_at(at.x));
            let (ka, kb) = (f.key_at(from.y), f.key_at(at.y));
            let (tick_from, tick_to) = (a.min(b), a.max(b));
            let (key_from, key_to) = (
                ka.min(kb).clamp(0, 127) as u8,
                ka.max(kb).clamp(0, 127) as u8,
            );
            actions.push(if *draw {
                NoteAction::DrawMarquee {
                    tick_from,
                    tick_to,
                    key_from,
                    key_to,
                    additive: modifiers.shift,
                }
            } else {
                NoteAction::Marquee {
                    tick_from,
                    tick_to,
                    key_from,
                    key_to,
                    modifiers,
                }
            });
        }
        Some(Drag::Draw) => draw_note_at(f, at, modifiers, control_phase(phase), actions),
        Some(Drag::Erase(trail)) => {
            let erase = |note| NoteAction::Erase {
                phase: ControlPhase::Update,
                note: Some(note),
            };
            if phase == DragPhase::Begin {
                actions.push(NoteAction::Erase {
                    phase: ControlPhase::Begin,
                    note: None,
                });
                actions.extend(trail.hits.iter().copied().map(erase));
            }
            if phase != DragPhase::Cancel {
                trail.advance(shown, at, |note| actions.push(erase(note)));
            }
            if matches!(phase, DragPhase::End | DragPhase::Cancel) {
                actions.push(NoteAction::Erase {
                    phase: control_phase(phase),
                    note: None,
                });
            }
        }
        _ => {}
    }
}

fn lane_stroke(f: &Frame, state: &mut NotesState, stroke: Stroke, actions: &mut Vec<NoteAction>) {
    let select = f.view.tools.tool == NotesTool::Select;
    let (phase, at) = match stroke {
        Stroke::Tap { at, .. } => {
            if let Some(note) = pick_stem(&state.stems, at) {
                actions.push(NoteAction::Velocity {
                    note,
                    velocity: f.velocity_of(at.y),
                    phase: ControlPhase::Instant,
                });
            }
            return;
        }
        Stroke::Begin { from, at, .. } => {
            let note = pick_stem(&state.stems, from);
            if select {
                state.drag = note.map(Drag::Velocity);
            } else {
                state.velocity_note = note;
            }
            (ControlPhase::Begin, Some(at))
        }
        Stroke::Update { at, .. } => (ControlPhase::Update, Some(at)),
        Stroke::End { at, .. } => (ControlPhase::End, Some(at)),
        Stroke::Cancel { .. } => (ControlPhase::Cancel, None),
        Stroke::Menu { .. } => return,
    };
    let closing = matches!(phase, ControlPhase::End | ControlPhase::Cancel);
    let note = if select {
        let note = match state.drag {
            Some(Drag::Velocity(note)) => Some(note),
            _ => None,
        };
        if closing {
            state.drag = None;
        }
        note
    } else if closing {
        state.velocity_note.take()
    } else {
        state.velocity_note
    };
    if let Some(note) = note {
        actions.push(NoteAction::Velocity {
            note,
            velocity: at.map_or(64, |at| f.velocity_of(at.y)),
            phase,
        });
    }
}

fn expr_lane_stroke(
    f: &Frame,
    state: &mut NotesState,
    stroke: Stroke,
    actions: &mut Vec<PianoRollAction>,
) {
    let kind = f.active_lane;
    let (phase, at) = match stroke {
        Stroke::Tap { at, .. } => {
            if let Some(note) = pick_stem(&state.stems, at) {
                actions.push(PianoRollAction::EditExprValue {
                    note,
                    kind,
                    value: f.expr_value_of(at.y, kind),
                    phase: ControlPhase::Instant,
                });
            }
            return;
        }
        Stroke::Begin { from, at, .. } => {
            state.velocity_note = pick_stem(&state.stems, from);
            (ControlPhase::Begin, Some(at))
        }
        Stroke::Update { at, .. } => (ControlPhase::Update, Some(at)),
        Stroke::End { at, .. } => (ControlPhase::End, Some(at)),
        Stroke::Cancel { .. } => (ControlPhase::Cancel, None),
        Stroke::Menu { .. } => return,
    };
    let closing = matches!(phase, ControlPhase::End | ControlPhase::Cancel);
    let note = if closing {
        state.velocity_note.take()
    } else {
        state.velocity_note
    };
    if let Some(note) = note {
        actions.push(PianoRollAction::EditExprValue {
            note,
            kind,
            value: at.map_or(kind.default_normalized(), |pt| f.expr_value_of(pt.y, kind)),
            phase,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{TRACK_DRUMS, TRACK_INSTRUMENTS};
    use crate::{Event, TextSystem};

    fn make_note(id: u64, start: i64, end: i64, key: u8) -> NoteLook {
        NoteLook {
            id,
            start,
            end,
            key,
            velocity: 100,
            selected: false,
            ghost: false,
        }
    }

    #[test]
    fn notes_state_default_preserves_legacy_key_row_and_velocity_lane() {
        let state = NotesState::default();
        assert_eq!(state.key_row_height(), KEY_ROW);
        assert_eq!(state.fold_mode(), KeyFoldMode::None);
        assert_eq!(state.scale(), None);
        assert_eq!(state.active_expr_lane(), ExprLaneKind::Velocity);
    }

    #[test]
    fn key_row_height_clamps_smoothly_and_handles_nan() {
        let mut state = NotesState::default();
        state.set_key_row_height(2.0);
        assert_eq!(state.key_row_height(), KEY_ROW_MIN);
        state.set_key_row_height(99.0);
        assert_eq!(state.key_row_height(), KEY_ROW_MAX);
        state.set_key_row_height(f32::NAN);
        assert_eq!(state.key_row_height(), KEY_ROW);

        state.set_key_row_height(14.0);
        let bigger = state.zoom_keys(1.5);
        assert!((bigger - 21.0).abs() < 1.0e-4);
        assert_eq!(state.zoom_keys(10.0), KEY_ROW_MAX);
        assert_eq!(state.zoom_keys(0.01), KEY_ROW_MIN);
    }

    #[test]
    fn fold_to_used_maps_only_present_pitches_descending() {
        let axis = KeyAxis::build(18.0, KeyFoldMode::Used, None, [60, 67, 64, 60, 72]);
        assert!(axis.is_folded());
        assert_eq!(axis.row_count(), 4);
        assert_eq!(axis.key_of_row(0), Some(72));
        assert_eq!(axis.key_of_row(1), Some(67));
        assert_eq!(axis.key_of_row(2), Some(64));
        assert_eq!(axis.key_of_row(3), Some(60));
        assert_eq!(axis.row_of_key(67), Some(1));
        assert_eq!(axis.row_of_key(61), None);
        assert_eq!(axis.total_height(), 4.0 * 18.0);
        assert_eq!(axis.key_at_y(10.0, 0.0, 10.0 + 18.0 * 2.5), 64);
    }

    #[test]
    fn fold_to_scale_includes_only_in_scale_notes_and_highlights_roots() {
        let c_major = ScaleSpec::major(0);
        assert!(c_major.contains(60)); // C
        assert!(!c_major.contains(61)); // C#
        assert!(c_major.contains(62)); // D
        assert!(c_major.contains(64)); // E
        assert!(c_major.contains(65)); // F
        assert!(c_major.contains(67)); // G
        assert!(c_major.contains(69)); // A
        assert!(c_major.contains(71)); // B
        assert!(c_major.is_root(60));
        assert!(!c_major.is_root(67));

        let axis = KeyAxis::build(16.0, KeyFoldMode::Scale, Some(c_major), []);
        assert!(axis.is_folded());
        // 10 full octaves (0..120 -> 70 notes) + C8, D8, E8, F8, G8 (5 notes) = 75 notes.
        assert_eq!(axis.row_count(), 75);
        assert!(axis.row_of_key(60).is_some());
        assert!(axis.row_of_key(61).is_none());
    }

    #[test]
    fn time_range_culling_skips_offscreen_notes_in_o_log_n() {
        let notes: Vec<NoteLook> = (0..10_000_i64)
            .map(|i| make_note(i as u64, i * 240, i * 240 + 180, (48 + (i % 24)) as u8))
            .collect();
        let range = cull_sorted_notes(&notes, 100_000, 102_000, 240);
        assert!(range.len() < 20, "range should be tiny: {range:?}");
        for note in &notes[..range.start] {
            assert!(note.end < 100_000, "missed left note {note:?}");
        }
        for note in &notes[range.end..] {
            assert!(note.start > 102_000, "missed right note {note:?}");
        }
        assert!(notes[range.clone()]
            .iter()
            .any(|n| note_in_tick_window(n.start, n.end, 100_000, 102_000)));
    }

    #[test]
    fn mpe_lane_availability_and_graceful_degradation_cover_all_eight_lanes() {
        assert_eq!(ExprLaneKind::ALL.len(), 8);
        // With no core MPE data, only Velocity is available; all 7 MPE lanes degrade gracefully.
        for kind in ExprLaneKind::ALL {
            let avail = expr_lane_availability(kind, &[], 0);
            if kind == ExprLaneKind::Velocity {
                assert!(avail.is_available());
            } else {
                assert!(!avail.is_available(), "{kind:?} should be unavailable");
                if let ExprLaneAvailability::Unavailable(msg) = avail {
                    assert!(!msg.is_empty());
                }
            }
        }
        // Providing timbre points unlocks Timbre without faking Pressure.
        let expr = vec![NoteExprData {
            note_id: 1,
            timbre: vec![ExprPoint {
                offset_ticks: 0,
                value: 0.5,
                shape: ExprSegShape::Linear,
            }],
            ..NoteExprData::default()
        }];
        assert!(expr_lane_availability(ExprLaneKind::Timbre, &expr, 0).is_available());
        assert!(!expr_lane_availability(ExprLaneKind::Pressure, &expr, 0).is_available());
    }

    #[test]
    fn rdp_simplification_collapses_collinear_mpe_points_while_keeping_corners() {
        let points = vec![
            ExprPoint {
                offset_ticks: 0,
                value: 0.0,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: 100,
                value: 0.3,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: 200,
                value: 0.6,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: 300,
                value: 0.9,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: 400,
                value: 0.4,
                shape: ExprSegShape::Linear,
            },
        ];
        let simplified = simplify_expr_points(&points, 10.0, 0.05);
        assert_eq!(simplified.len(), 3, "{simplified:?}");
        assert_eq!(simplified[0].offset_ticks, 0);
        assert_eq!(simplified[1].offset_ticks, 300);
        assert_eq!(simplified[2].offset_ticks, 400);
    }

    #[test]
    fn piano_roll_renders_scale_tint_ghost_layers_culling_and_mpe_degradation_badge() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = NotesState::default();
        state.set_key_row_height(18.0);
        state.set_active_expr_lane(ExprLaneKind::Timbre);
        state.scroll.offset = 56.0 * 18.0;

        let notes = vec![
            make_note(1, 0, 480, 60),
            make_note(2, 480, 960, 64),
            make_note(3, 80_000, 80_480, 67), // far off-screen -> culled!
        ];
        let ghosts = vec![
            GhostNoteLook {
                clip_id: 42,
                id: 10,
                start: 240,
                end: 720,
                key: 62,
                velocity: 90,
                color: TRACK_DRUMS,
            },
            GhostNoteLook {
                clip_id: 42,
                id: 11,
                start: 90_000,
                end: 90_480,
                key: 62,
                velocity: 90,
                color: TRACK_DRUMS,
            },
        ];
        let layers = vec![
            NoteLayer {
                clip_id: 1,
                track_name: "Synth".into(),
                clip_name: "Lead".into(),
                color: TRACK_INSTRUMENTS,
                active: true,
                visible: true,
                locked: false,
            },
            NoteLayer {
                clip_id: 42,
                track_name: "Drums".into(),
                clip_name: "Groove".into(),
                color: TRACK_DRUMS,
                active: false,
                visible: true,
                locked: false,
            },
        ];
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = PianoRollView {
            base: NotesView {
                notes: &notes,
                clip: (0, 3_840),
                viewport: Viewport {
                    left: 0.0,
                    scale: 0.1,
                },
                content_ticks: 100_000.0,
                meters: &meters,
                grid_step: 240,
                playhead: Some(240),
                color: TRACK_INSTRUMENTS,
                hint: None,
                tools: NotesTools {
                    tool: NotesTool::Select,
                    snap_enabled: true,
                    default_length: None,
                    shown: NotesToolSet::ALL,
                },
                tool_keys: &[],
            },
            notes_sorted: true,
            max_note_duration: 480,
            layers: &layers,
            ghost_notes: &ghosts,
            follow_selection: true,
            expressions: &[],
            supported_expr_lanes: 0,
            scale: Some(ScaleSpec::major(0)),
            fold: KeyFoldMode::None,
        };
        let area = Rect::new(0.0, 0.0, 900.0, 420.0);
        ui.begin_frame(900, 420, 0.0, &[]);
        let output = ui.piano_roll(area, &view, &mut state);
        let scene = ui.end_frame();

        assert_eq!(output.culled_active_count, 1);
        assert_eq!(output.culled_ghost_count, 1);
        assert_eq!(output.notes.len(), 2);
        // Scale 5% accent tint present in scene.
        let expected_tint = ui
            .theme()
            .palette
            .accent_selection
            .with_alpha(SCALE_IN_TINT_ALPHA);
        assert!(scene.commands().iter().any(|cmd| matches!(
            cmd,
            Command::Rect { color, .. } if *color == expected_tint
        )));
        // Ghost note fill present in scene.
        let expected_ghost = TRACK_DRUMS
            .mix(ui.theme().palette.surface_raised, 0.25)
            .with_alpha(GHOST_NOTE_ALPHA);
        assert!(scene.commands().iter().any(|cmd| matches!(
            cmd,
            Command::Rect { color, .. } if *color == expected_ghost
        )));
        // Graceful degradation badge plate present for unavailable Timbre lane.
        let badge_bg = ui.theme().palette.surface_panel.with_alpha(0.88);
        assert!(scene.commands().iter().any(|cmd| matches!(
            cmd,
            Command::Rect { color, .. } if *color == badge_bg
        )));
    }

    #[test]
    fn dashed_outline_clips_huge_and_non_finite_ghost_notes_without_hanging() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = NotesState::default();
        // Extreme ghost note spanning 1e12 ticks at high zoom (would stall f32 loop unclipped).
        let notes = vec![NoteLook {
            id: 1,
            start: 0,
            end: 1_000_000_000_000,
            key: 60,
            velocity: 100,
            selected: false,
            ghost: true,
        }];
        let ghosts = vec![GhostNoteLook {
            id: 99,
            clip_id: 99,
            start: 0,
            end: 1_000_000_000_000,
            key: 62,
            velocity: 90,
            color: TRACK_DRUMS,
        }];
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = PianoRollView {
            base: NotesView {
                notes: &notes,
                clip: (0, 1_000_000_000_000),
                viewport: Viewport {
                    left: 0.0,
                    scale: 2.0,
                },
                content_ticks: 1_000_000_000_000.0,
                meters: &meters,
                grid_step: 240,
                playhead: None,
                color: TRACK_INSTRUMENTS,
                hint: None,
                tools: NotesTools {
                    tool: NotesTool::Select,
                    snap_enabled: true,
                    default_length: None,
                    shown: NotesToolSet::ALL,
                },
                tool_keys: &[],
            },
            notes_sorted: false,
            max_note_duration: 1_000_000_000_000,
            layers: &[],
            ghost_notes: &ghosts,
            follow_selection: false,
            expressions: &[],
            supported_expr_lanes: 0,
            scale: None,
            fold: KeyFoldMode::None,
        };
        let area = Rect::new(0.0, 0.0, 900.0, 420.0);
        ui.begin_frame(900, 420, 0.0, &[]);
        let _ = ui.piano_roll(area, &view, &mut state);
        // Direct hostile non-finite & huge calls into dashed_outline must terminate cleanly.
        dashed_outline(&mut ui, Rect::new(f32::NAN, 0.0, 100.0, 20.0), TRACK_DRUMS);
        dashed_outline(
            &mut ui,
            Rect::new(0.0, 0.0, f32::INFINITY, 20.0),
            TRACK_DRUMS,
        );
        dashed_outline(&mut ui, Rect::new(1.0e9, 0.0, 1.0e9, 20.0), TRACK_DRUMS);
        let scene = ui.end_frame();
        assert!(
            scene.commands().len() < 40_000,
            "dashed_outline command count exploded: {}",
            scene.commands().len()
        );
    }

    #[test]
    fn piano_roll_expr_tab_click_emits_single_select_expr_lane() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = NotesState::default();
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = PianoRollView {
            base: NotesView {
                notes: &[],
                clip: (0, 3_840),
                viewport: Viewport {
                    left: 0.0,
                    scale: 0.1,
                },
                content_ticks: 10_000.0,
                meters: &meters,
                grid_step: 240,
                playhead: None,
                color: TRACK_INSTRUMENTS,
                hint: None,
                tools: NotesTools {
                    tool: NotesTool::Select,
                    snap_enabled: true,
                    default_length: None,
                    shown: NotesToolSet::ALL,
                },
                tool_keys: &[],
            },
            notes_sorted: true,
            max_note_duration: 480,
            layers: &[],
            ghost_notes: &[],
            follow_selection: false,
            expressions: &[],
            supported_expr_lanes: ExprLaneKind::Timbre.bit(),
            scale: None,
            fold: KeyFoldMode::None,
        };
        let area = Rect::new(0.0, 0.0, 900.0, 420.0);
        ui.begin_frame(900, 420, 0.0, &[]);
        let first = ui.piano_roll(area, &view, &mut state);
        ui.end_frame();

        // Click second tab (PitchBend) inside expr_tabs bar.
        let tab_pt = Point::new(first.expr_tabs.x + 60.0, first.expr_tabs.center().y);
        ui.begin_frame(
            900,
            420,
            0.05,
            &[
                Event::PointerMoved(tab_pt),
                Event::PointerPressed {
                    at: tab_pt,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: tab_pt },
            ],
        );
        let second = ui.piano_roll(area, &view, &mut state);
        ui.end_frame();
        let selects: Vec<ExprLaneKind> = second
            .actions
            .iter()
            .filter_map(|a| match a {
                PianoRollAction::SelectExprLane(k) => Some(*k),
                _ => None,
            })
            .collect();
        assert_eq!(
            selects.len(),
            1,
            "expected exactly one SelectExprLane on tab click, got {selects:?}"
        );
    }
}
