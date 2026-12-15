//! Full Meadow-grade MIDI Piano Roll & MPE Editor (`02_edit_meadow.png`).

#[path = "piano_roll_lanes.rs"]
mod lanes;

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, HighFreqOverlay, LineCapStyle, LineJoinStyle, PathData, Point, Rect,
    StrokeStyle,
};
use purloom_ui_core::{
    radius, type_scale, CanvasViewport, CursorIcon, Elevation, HitRegion, HitStack, InputState,
    Sense, TextAlign, WidgetId, Workspace, ZLayer, PPQ,
};
use purloom_widgets::{
    best_header_text_color, draw_float_glass, draw_layout_edit_outline, draw_pill_button,
    draw_segmented_control, draw_sheet, FloatGlassOptions, PaintCtx, PillVariant, SegmentItem,
    WidgetState,
};

pub(crate) use lanes::{auto_point_at, lane_label};
pub use lanes::{
    expr_lane_is_bipolar, expr_norm_to_value, expr_norm_to_y, expr_note_norm, expr_point_child_id,
    expr_y_to_norm, EXPR_GAIN_MAX_DB, EXPR_LANES, EXPR_PITCH_MAX_CENTS,
};

use crate::arranger::time::{guides_for_grid, paint_grid, BarGuide};
use crate::snapshot::{ClipKindVm, EditTool, ExprLaneKind, StudioViewModel};

pub const ID_PR_DRAW: WidgetId = WidgetId::named("pr.tool.draw");
pub const ID_PR_SELECT: WidgetId = WidgetId::named("pr.tool.select");
pub const ID_PR_SLICE: WidgetId = WidgetId::named("pr.tool.slice");
pub const ID_PR_GRID: WidgetId = WidgetId::named("pr.grid");
pub(crate) const ID_PR_CHORD_BASE: WidgetId = WidgetId::named("pr.chord");
pub const ID_PR_NOTE_BASE: WidgetId = WidgetId::named("pr.note");
pub const ID_PR_EXPR_BASE: WidgetId = WidgetId::named("pr.expr");
pub const ID_PR_EXPR_PLOT: WidgetId = WidgetId::named("pr.expr.plot");
pub const ID_PR_EXPR_STEM_BASE: WidgetId = WidgetId::named("pr.expr.stem");
pub const ID_PR_EXPR_POINT_BASE: WidgetId = WidgetId::named("pr.expr.point");
pub const ID_PR_SNAP: WidgetId = WidgetId::named("pr.snap");
pub const ID_PR_SCALE: WidgetId = WidgetId::named("pr.scale");
pub const ID_PR_FOLD: WidgetId = WidgetId::named("pr.fold");
pub const ID_PR_GHOST: WidgetId = WidgetId::named("pr.ghost");
pub const ID_PR_EXPR_TOGGLE: WidgetId = WidgetId::named("pr.expr_toggle");
pub const ID_PR_FOLLOW: WidgetId = WidgetId::named("pr.follow");
pub const ID_PR_AUDITION: WidgetId = WidgetId::named("pr.audition");
pub const ID_PR_AUTO_PLOT: WidgetId = WidgetId::named("pr.auto_plot");
pub const ID_PR_SELBAR_QUANTIZE: WidgetId = WidgetId::named("pr.selbar.quantize");
pub const ID_PR_SELBAR_LEGATO: WidgetId = WidgetId::named("pr.selbar.legato");
pub const ID_PR_SELBAR_OCT_DOWN: WidgetId = WidgetId::named("pr.selbar.oct_down");
pub const ID_PR_SELBAR_OCT_UP: WidgetId = WidgetId::named("pr.selbar.oct_up");
pub const ID_PR_SELBAR_HUMANIZE: WidgetId = WidgetId::named("pr.selbar.humanize");
pub const ID_PR_SELBAR_HALF_TIME: WidgetId = WidgetId::named("pr.selbar.half_time");
pub const ID_PR_SELBAR_DOUBLE_TIME: WidgetId = WidgetId::named("pr.selbar.double_time");
pub const ID_PR_SELBAR_DELETE: WidgetId = WidgetId::named("pr.selbar.delete");
pub const ID_PR_SELBAR_MORE: WidgetId = WidgetId::named("pr.selbar.more");

const NOTE_ACTIONS: [(WidgetId, &str, f32); 8] = [
    (ID_PR_SELBAR_QUANTIZE, "量化", 40.0),
    (ID_PR_SELBAR_LEGATO, "连奏", 40.0),
    (ID_PR_SELBAR_OCT_DOWN, "-12", 34.0),
    (ID_PR_SELBAR_OCT_UP, "+12", 36.0),
    (ID_PR_SELBAR_HUMANIZE, "人性化", 50.0),
    (ID_PR_SELBAR_HALF_TIME, "半速", 40.0),
    (ID_PR_SELBAR_DOUBLE_TIME, "倍速", 40.0),
    (ID_PR_SELBAR_DELETE, "删除", 40.0),
];

const KEY_COL_W: f32 = 48.0;

const SCALE_MAJOR: &[i32] = &[0, 2, 4, 5, 7, 9, 11];
const SCALE_NATURAL_MINOR: &[i32] = &[0, 2, 3, 5, 7, 8, 10];
const SCALE_HARMONIC_MINOR: &[i32] = &[0, 2, 3, 5, 7, 8, 11];
const SCALE_DORIAN: &[i32] = &[0, 2, 3, 5, 7, 9, 10];
const SCALE_PHRYGIAN: &[i32] = &[0, 1, 3, 5, 7, 8, 10];
const SCALE_LYDIAN: &[i32] = &[0, 2, 4, 6, 7, 9, 11];
const SCALE_MIXOLYDIAN: &[i32] = &[0, 2, 4, 5, 7, 9, 10];
const SCALE_LOCRIAN: &[i32] = &[0, 1, 3, 5, 6, 8, 10];
const SCALE_PENT_MAJOR: &[i32] = &[0, 2, 4, 7, 9];
const SCALE_PENT_MINOR: &[i32] = &[0, 3, 5, 7, 10];
const SCALE_BLUES: &[i32] = &[0, 3, 5, 6, 7, 10];
const SCALE_CHROMATIC: &[i32] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

/// Transient live ghost note shown while dragging a new note in `EditTool::Draw`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteDrawPreview {
    pub start_tick: i64,
    pub length_ticks: i64,
    pub key: u8,
}

#[derive(Clone, Debug)]
pub struct PianoRollLayout {
    pub upper_sheet: Rect,
    pub lower_sheet: Rect,
    pub tool_seg: Rect,
    pub tool_rects: [Rect; 3],
    pub snap_rect: Rect,
    pub scale_rect: Rect,
    pub toggle_rects: [Rect; 5],
    pub grid_rect: Rect,
    bars: Vec<BarGuide>,
    ruler_y: f32,
    chord_rects: Vec<(usize, Rect)>,
    eraser: bool,
    pub pitch_min: i32,
    pub pitch_max: i32,
    pub visible_pitches: Vec<i32>,
    pub clip_start_beat: f32,
    pub clip_beats: f32,
    pub note_rects: Vec<(u64, Rect)>,
    pub expr_list: Vec<(ExprLaneKind, Rect)>,
    pub expr_plot: Rect,
    pub expr_stems: Vec<(u64, Rect)>,
    pub expr_points: Vec<(u64, usize, Rect)>,
    pub auto_plot: Rect,
    pub note_selbar_rect: Rect,
    pub note_selbar_btns: Vec<(WidgetId, &'static str, Rect)>,
    pub note_selbar_more_rect: Rect,
    pub note_selbar_overflow_rect: Rect,
    pub note_selbar_overflow_btns: Vec<(WidgetId, &'static str, Rect)>,
}

impl PianoRollLayout {
    pub(crate) fn expand_note_menu(&mut self) {
        let folded = &NOTE_ACTIONS[self.note_selbar_btns.len()..];
        let row_width =
            |row: &[(WidgetId, &str, f32)]| row.iter().map(|(_, _, w)| w + 3.0).sum::<f32>() - 3.0;
        let cols = if row_width(folded) + 16.0 <= self.upper_sheet.width {
            folded.len()
        } else {
            folded.len().div_ceil(2)
        };
        let rows = folded.chunks(cols);
        let width = rows.clone().map(row_width).fold(0.0, f32::max) + 8.0;
        let height = 2.0 + 24.0 * rows.len() as f32;
        let x = self.note_selbar_rect.right() - width;
        let y = self.note_selbar_rect.bottom();
        self.note_selbar_overflow_rect = Rect::new(x, y, width, height);
        for (i, row) in rows.enumerate() {
            let mut bx = x + 4.0;
            let by = y + 2.0 + i as f32 * 24.0;
            for &(id, label, w) in row {
                self.note_selbar_overflow_btns
                    .push((id, label, Rect::new(bx, by, w, 22.0)));
                bx += w + 3.0;
            }
        }
    }

    pub(crate) fn beat_width(&self) -> f32 {
        self.grid_rect.width / self.clip_beats.max(1.0)
    }

    fn origin(&self) -> f64 {
        f64::from(self.clip_start_beat) * PPQ
    }

    pub(crate) fn note_at(&self, vm: &StudioViewModel, pos: Point) -> NoteDrawPreview {
        let (raw, key) = grid_pos_to_note(self, pos, 0.0);
        let measure = vm.measure_at(self.origin() + raw as f64);
        let left = (measure.start - self.origin()).round() as i64;
        let right = (measure.end - self.origin()).round() as i64;
        let snap = snap_beats_for_vm(vm, self.beat_width());
        let (start_tick, length_ticks) = if is_bar_snap(&vm.snap_label) {
            (left.max(0), right - left.max(0))
        } else if snap > 0.0 {
            let step = (f64::from(snap) * PPQ).round().max(1.0) as i64;
            let cell = left + (raw - left).div_euclid(step) * step;
            let start = cell.max(0);
            (start, (cell + step).min(right) - start)
        } else {
            (raw, 480)
        };
        NoteDrawPreview {
            start_tick,
            length_ticks: length_ticks.max(1),
            key,
        }
    }

    pub(crate) fn bar_edges(&self, vm: &StudioViewModel, tick: i64) -> (i64, i64) {
        let bar = vm.measure_at(self.origin() + tick.max(0) as f64);
        (
            (bar.start - self.origin()).round().max(0.0) as i64,
            (bar.end - self.origin()).round() as i64,
        )
    }

    pub fn row_count(&self) -> usize {
        if !self.visible_pitches.is_empty() {
            self.visible_pitches.len()
        } else {
            (self.pitch_max - self.pitch_min + 1).max(1) as usize
        }
    }

    pub fn row_height(&self) -> f32 {
        self.grid_rect.height / self.row_count().max(1) as f32
    }

    pub fn pitch_to_row(&self, pitch: i32) -> Option<usize> {
        if !self.visible_pitches.is_empty() {
            self.visible_pitches.iter().position(|&p| p == pitch)
        } else if (self.pitch_min..=self.pitch_max).contains(&pitch) {
            Some((self.pitch_max - pitch) as usize)
        } else {
            None
        }
    }

    pub fn pitch_to_y(&self, pitch: i32) -> Option<f32> {
        Some(self.grid_rect.y + self.pitch_to_row(pitch)? as f32 * self.row_height())
    }

    pub fn y_to_pitch(&self, y: f32) -> u8 {
        let row_idx = ((y - self.grid_rect.y) / self.row_height()).floor() as isize;
        if !self.visible_pitches.is_empty() {
            let max_idx = self.visible_pitches.len().saturating_sub(1) as isize;
            self.visible_pitches[row_idx.clamp(0, max_idx) as usize].clamp(0, 127) as u8
        } else {
            (self.pitch_max - row_idx as i32).clamp(0, 127) as u8
        }
    }
}

fn push_line(
    cmds: &mut Vec<Command>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: f32,
    color: Color,
) {
    cmds.push(Command::Line {
        from: Point::new(x0, y0),
        to: Point::new(x1, y1),
        width,
        color,
    });
}

fn push_rect(cmds: &mut Vec<Command>, rect: Rect, r: f32, color: Color) {
    cmds.push(Command::Rect {
        rect,
        radius: r,
        color,
    });
}

fn push_rrect(
    cmds: &mut Vec<Command>,
    rect: Rect,
    r: f32,
    fill: Color,
    border_width: f32,
    border_color: Color,
) {
    cmds.push(Command::RoundedRect {
        rect,
        radii: [r; 4],
        fill,
        border_width,
        border_color,
    });
}

/// Parses a formatted key signature (e.g. `"D 小调"`, `"C 大调"`, `"F# Dorian"`, `"B♭ Minor"`)
/// into `(root_pitch_class, scale_intervals)`.
pub fn parse_key_signature(sig: &str) -> Option<(i32, &'static [i32])> {
    let trimmed = sig.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let base = match chars.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let (root, mode_str) = if let Some(after) = rest
        .strip_prefix('#')
        .or_else(|| rest.strip_prefix('\u{266F}'))
    {
        ((base + 1) % 12, after.trim())
    } else if let Some(after) = rest
        .strip_prefix('\u{266D}')
        .or_else(|| rest.strip_prefix('b'))
    {
        ((base + 11) % 12, after.trim())
    } else {
        (base, rest.trim())
    };
    let lower = mode_str.to_ascii_lowercase();
    let intervals = if lower.contains("dorian") {
        SCALE_DORIAN
    } else if lower.contains("phrygian") {
        SCALE_PHRYGIAN
    } else if lower.contains("mixolydian") {
        SCALE_MIXOLYDIAN
    } else if lower.contains("lydian") {
        SCALE_LYDIAN
    } else if lower.contains("locrian") {
        SCALE_LOCRIAN
    } else if lower.contains("harmonic") || mode_str.contains("和声") {
        SCALE_HARMONIC_MINOR
    } else if lower.contains("blues") || mode_str.contains("布鲁斯") {
        SCALE_BLUES
    } else if lower.contains("pentatonic") || mode_str.contains("五声") {
        if lower.contains("min") || mode_str.contains("小") {
            SCALE_PENT_MINOR
        } else {
            SCALE_PENT_MAJOR
        }
    } else if lower.contains("chromatic") || mode_str.contains("半音") {
        SCALE_CHROMATIC
    } else if mode_str.contains("小")
        || lower.contains("min")
        || lower.contains("aeolian")
        || lower == "m"
    {
        SCALE_NATURAL_MINOR
    } else {
        SCALE_MAJOR
    };
    Some((root, intervals))
}

/// Returns whether MIDI `pitch` belongs to the given `(root, intervals)` scale.
pub fn pitch_in_scale(pitch: i32, root: i32, intervals: &[i32]) -> bool {
    intervals.contains(&(pitch - root).rem_euclid(12))
}

pub(crate) fn is_bar_snap(label: &str) -> bool {
    let grid = label.trim();
    matches!(grid, "1 小节" | "1/1")
        || grid.eq_ignore_ascii_case("1 bar")
        || grid.eq_ignore_ascii_case("bar")
}

/// Converts a snap division label (`"1/16"`, `"1/8T"`, `"1/4"`, `"1 Bar"`, `"自适应"`, `"关闭"`)
/// into beat step size (`0.0` when snap is off).
pub fn snap_label_to_beats(label: &str, bar_beats: f32, beat_w: f32) -> f32 {
    let trimmed = label.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "关闭" || trimmed == "无" || lower == "off" {
        return 0.0;
    }
    if trimmed == "自适应" || lower == "adaptive" {
        return if beat_w >= 96.0 {
            0.25
        } else if beat_w >= 48.0 {
            0.5
        } else {
            1.0
        };
    }
    if is_bar_snap(trimmed) {
        return bar_beats.max(1.0);
    }
    match lower.as_str() {
        "1/2" => 2.0,
        "1/2t" => 4.0 / 3.0,
        "1/4" => 1.0,
        "1/4t" => 2.0 / 3.0,
        "1/8" => 0.5,
        "1/8t" => 1.0 / 3.0,
        "1/16" => 0.25,
        "1/16t" => 1.0 / 6.0,
        "1/32" => 0.125,
        "1/32t" => 1.0 / 12.0,
        "1/64" => 0.0625,
        _ => {
            if let Some(rest) = lower.strip_prefix("1/") {
                let (num_str, triplet) = match rest.strip_suffix('t') {
                    Some(s) => (s, true),
                    None => (rest, false),
                };
                if let Ok(denom) = num_str.parse::<f32>() {
                    if denom >= 1.0 && denom.is_finite() {
                        let base = 4.0 / denom;
                        return if triplet { base * (2.0 / 3.0) } else { base };
                    }
                }
            }
            0.25
        }
    }
}

/// Resolves the active snap step in quarter-note beats for `vm.snap_label`.
pub fn snap_beats_for_vm(vm: &StudioViewModel, beat_w: f32) -> f32 {
    snap_label_to_beats(
        &vm.snap_label,
        (vm.bar_ticks() / PPQ).max(1.0) as f32,
        beat_w,
    )
}

pub fn piano_roll_bounds(vm: &StudioViewModel) -> (i32, i32, f32, f32) {
    let (pitch_min, pitch_max) = if vm.midi_notes.is_empty() {
        (48, 72)
    } else {
        let lo = vm
            .midi_notes
            .iter()
            .map(|n| n.pitch)
            .min()
            .unwrap_or(60)
            .clamp(0, 127);
        let hi = vm
            .midi_notes
            .iter()
            .map(|n| n.pitch)
            .max()
            .unwrap_or(60)
            .clamp(0, 127);
        if vm.pr_fold {
            let has_scale = parse_key_signature(&vm.key_signature).is_some();
            if has_scale && (50..=74).contains(&lo) && (50..=74).contains(&hi) {
                (50, 74)
            } else {
                let (pad, min_span) = if has_scale { (3, 12) } else { (2, 8) };
                let p_min = (lo - pad).clamp(0, 127 - min_span);
                let p_max = (hi + pad).max(p_min + min_span).min(127);
                (p_min, p_max)
            }
        } else if (50..=74).contains(&lo) && (50..=74).contains(&hi) {
            (50, 74)
        } else {
            let span = (hi - lo + 4).clamp(24, 127);
            let center = (lo + hi) / 2;
            let p_min = (center - span / 2).clamp(0, 127 - span).min(lo);
            let p_max = (p_min + span).min(127).max(hi);
            (p_min, p_max)
        }
    };
    let clip_start_beat = vm
        .selected_clip()
        .map_or(0.0, |c| (c.start_tick / PPQ).max(0.0) as f32);
    let max_note_end = vm
        .midi_notes
        .iter()
        .map(|n| n.start_beat + n.len_beats)
        .fold(0.0_f32, f32::max);
    let clip_beats = vm
        .selected_clip()
        .map_or(16.0, |c| (c.length_ticks / PPQ).max(4.0) as f32)
        .max(max_note_end)
        .max(4.0);
    (pitch_min, pitch_max, clip_start_beat, clip_beats)
}

fn compute_visible_pitches(vm: &StudioViewModel, pitch_min: i32, pitch_max: i32) -> Vec<i32> {
    let lo = pitch_min.min(pitch_max).clamp(0, 127);
    let hi = pitch_max.max(pitch_min).clamp(0, 127);
    let out: Vec<i32> = if !vm.pr_fold {
        (lo..=hi).rev().collect()
    } else if let Some((root, intervals)) = parse_key_signature(&vm.key_signature) {
        (lo..=hi)
            .rev()
            .filter(|&p| {
                pitch_in_scale(p, root, intervals) || vm.midi_notes.iter().any(|n| n.pitch == p)
            })
            .collect()
    } else {
        let used: Vec<i32> = (lo..=hi)
            .rev()
            .filter(|&p| vm.midi_notes.iter().any(|n| n.pitch == p))
            .collect();
        if used.len() >= 4 {
            used
        } else {
            (lo..=hi).rev().collect()
        }
    };
    if out.is_empty() {
        vec![60]
    } else {
        out
    }
}

pub fn grid_pos_to_note(layout: &PianoRollLayout, pos: Point, snap_beats: f32) -> (i64, u8) {
    let beat_w = layout.beat_width();
    let raw_beat = ((pos.x - layout.grid_rect.x) / beat_w).clamp(0.0, layout.clip_beats.max(0.0));
    let snapped = if snap_beats > 0.0 {
        let step = snap_beats.max(0.0625);
        (raw_beat / step).floor() * step
    } else {
        raw_beat
    };
    let start_tick = (f64::from(snapped) * PPQ).round().max(0.0) as i64;
    (start_tick, layout.y_to_pitch(pos.y))
}

fn note_row_insets(height: f32) -> (f32, f32) {
    let gap = if height >= 6.0 {
        2.0
    } else {
        (height - 1.0).clamp(0.0, 0.5)
    };
    (gap * 0.5, height - gap)
}

pub fn layout_piano_roll(rect: Rect, vm: &StudioViewModel) -> PianoRollLayout {
    let gap = 8.0;
    let (upper_sheet, lower_sheet) = if rect.height < 260.0 {
        (rect, Rect::new(rect.x, rect.bottom(), rect.width, 0.0))
    } else {
        let ratio = if vm.pr_expr_visible { 0.66 } else { 0.80 };
        let max_upper = (rect.height - 76.0 - gap).max(160.0);
        let upper_h = (rect.height * ratio)
            .clamp(160.0, max_upper)
            .min(rect.height);
        let upper = Rect::new(rect.x, rect.y, rect.width, upper_h);
        let lower_h = (rect.height - upper_h - gap).max(0.0);
        let lower = Rect::new(rect.x, upper.bottom() + gap, rect.width, lower_h);
        (upper, lower)
    };

    let compact = upper_sheet.width < 600.0;
    let second_row = upper_sheet.width < 780.0 && upper_sheet.height >= 160.0;
    let seg_w = if compact { 120.0 } else { 136.0 };
    let tool_seg = Rect::new(upper_sheet.x + 10.0, upper_sheet.y + 8.0, seg_w, 24.0);
    let sw = (tool_seg.width - 4.0) / 3.0;
    let tool_rects = [
        Rect::new(tool_seg.x + 2.0, tool_seg.y + 2.0, sw, 20.0),
        Rect::new(tool_seg.x + 2.0 + sw, tool_seg.y + 2.0, sw, 20.0),
        Rect::new(tool_seg.x + 2.0 + sw * 2.0, tool_seg.y + 2.0, sw, 20.0),
    ];

    let ty = upper_sheet.y + 9.0;
    let (pill_gap, snap_w, scale_w, toggle_widths) = if compact {
        (4.0, 60.0, 76.0, [38.0_f32, 56.0, 38.0, 38.0, 38.0])
    } else {
        (6.0, 68.0, 88.0, [44.0_f32, 64.0, 44.0, 44.0, 44.0])
    };
    let has_sel_notes =
        vm.midi_notes.iter().any(|n| n.selected) || !vm.selected_note_ids.is_empty();
    let selbar_pad_x = 5.0_f32;
    let selbar_badge_w = if compact { 38.0 } else { 44.0 };
    let selbar_gap = 3.0_f32;
    let selbar_more_w = 24.0_f32;
    let reserved_selbar_w = if has_sel_notes && upper_sheet.width >= 180.0 {
        if upper_sheet.width >= 380.0 {
            selbar_pad_x * 2.0
                + selbar_badge_w
                + 6.0
                + 40.0
                + selbar_gap
                + 40.0
                + selbar_gap
                + selbar_more_w
        } else {
            selbar_pad_x * 2.0 + selbar_badge_w + 6.0 + selbar_more_w
        }
    } else {
        0.0
    };

    let max_x = if reserved_selbar_w > 0.0 {
        (upper_sheet.right() - 8.0 - reserved_selbar_w - 6.0).max(tool_seg.right())
    } else {
        upper_sheet.right() - 6.0
    };
    let snap_rect = if tool_seg.right() + pill_gap + 2.0 + snap_w <= max_x {
        Rect::new(tool_seg.right() + pill_gap + 2.0, ty, snap_w, 22.0)
    } else {
        Rect::ZERO
    };
    let scale_x = if snap_rect.is_empty() {
        tool_seg.right() + pill_gap + 2.0
    } else {
        snap_rect.right() + pill_gap
    };
    let scale_rect = if scale_x + scale_w <= max_x {
        Rect::new(scale_x, ty, scale_w, 22.0)
    } else {
        Rect::ZERO
    };
    let mut tx = if !scale_rect.is_empty() {
        scale_rect.right() + pill_gap
    } else if !snap_rect.is_empty() {
        snap_rect.right() + pill_gap
    } else {
        tool_seg.right() + pill_gap + 2.0
    };
    let (toggle_y, toggle_limit) = if second_row {
        tx = upper_sheet.x + 10.0;
        (upper_sheet.y + 36.0, upper_sheet.right() - 6.0)
    } else {
        (ty, max_x)
    };
    let t_gap = if compact { 2.0 } else { 4.0 };
    let mut toggle_rects = [Rect::ZERO; 5];
    for (i, w) in toggle_widths.into_iter().enumerate() {
        if tx + w <= toggle_limit {
            toggle_rects[i] = Rect::new(tx, toggle_y, w, 22.0);
            tx += w + t_gap;
        }
    }

    let ruler_y = upper_sheet.y + if second_row { 64.0 } else { 40.0 };
    let available = upper_sheet.bottom() - ruler_y;
    let grid_top = ruler_y
        + if available >= 78.0 {
            48.0
        } else if available >= 52.0 {
            22.0
        } else {
            0.0
        };
    let grid_rect = Rect::new(
        upper_sheet.x + KEY_COL_W,
        grid_top,
        (upper_sheet.width - KEY_COL_W - 8.0).max(60.0),
        (upper_sheet.bottom() - grid_top - 6.0).max(24.0),
    );
    let (pitch_min, pitch_max, clip_start_beat, clip_beats) = piano_roll_bounds(vm);
    let visible_pitches = compute_visible_pitches(vm, pitch_min, pitch_max);
    let row_h = grid_rect.height / visible_pitches.len().max(1) as f32;
    let beat_w = grid_rect.width / clip_beats.max(1.0);
    let (note_pad, note_h) = note_row_insets(row_h);
    let mut pitch_rows = [None; 128];
    for (row, pitch) in visible_pitches.iter().enumerate() {
        pitch_rows[*pitch as usize] = Some(row);
    }

    let mut note_rects = Vec::with_capacity(vm.midi_notes.len());
    for note in &vm.midi_notes {
        let Some(&Some(row_idx)) = pitch_rows.get(note.pitch as usize) else {
            continue;
        };
        let nr = Rect::new(
            grid_rect.x + note.start_beat * beat_w,
            grid_rect.y + row_idx as f32 * row_h + note_pad,
            (note.len_beats * beat_w).max(0.5),
            note_h,
        );
        note_rects.push((note.id, nr));
    }

    let mut note_selbar_rect = Rect::ZERO;
    let mut note_selbar_btns = Vec::new();
    let mut note_selbar_more_rect = Rect::ZERO;
    if has_sel_notes && upper_sheet.width >= 180.0 && upper_sheet.height >= 40.0 {
        let pad_x = selbar_pad_x;
        let badge_w = selbar_badge_w;
        let gap = selbar_gap;
        let bh = 22.0;
        let bar_h = 28.0;
        let btns_w: f32 = NOTE_ACTIONS.iter().map(|(_, _, w)| *w).sum::<f32>()
            + gap * (NOTE_ACTIONS.len() as f32 - 1.0);
        let ideal_w = pad_x * 2.0 + badge_w + 6.0 + btns_w;

        let tb_left = toggle_rects
            .iter()
            .filter(|r| !r.is_empty() && !second_row)
            .map(|r| r.right())
            .fold(
                scale_rect
                    .right()
                    .max(snap_rect.right())
                    .max(tool_seg.right()),
                f32::max,
            )
            + 6.0;
        let tb_right_banner = upper_sheet.right() - 104.0;
        let tb_right_full = upper_sheet.right() - 8.0;
        let (bar_x, bar_w) = if tb_right_banner - tb_left >= ideal_w {
            (tb_right_banner - ideal_w, ideal_w)
        } else {
            let avail = (tb_right_full - tb_left).max(0.0);
            let w = ideal_w.min(avail);
            ((tb_right_full - w).max(tb_left), w)
        };
        if bar_w >= pad_x * 2.0 + badge_w + 6.0 + selbar_more_w {
            let bar_y = upper_sheet.y + (40.0 - bar_h) * 0.5;
            note_selbar_rect = Rect::new(bar_x, bar_y, bar_w, bar_h);

            let mut bx = note_selbar_rect.x + pad_x + badge_w + 6.0;
            let by = note_selbar_rect.y + (bar_h - bh) * 0.5;
            let more_x = note_selbar_rect.right() - pad_x - selbar_more_w;
            for (id, label, w) in NOTE_ACTIONS {
                if bar_w < ideal_w - 0.5 && bx + w > more_x - gap + 0.5 {
                    note_selbar_more_rect = Rect::new(more_x, by, selbar_more_w, bh);
                    break;
                }
                note_selbar_btns.push((id, label, Rect::new(bx, by, w, bh)));
                bx += w + gap;
            }
        }
    }

    let lower = lanes::layout_lower_lanes(lower_sheet, grid_rect, vm, clip_beats);
    let vp = CanvasViewport {
        origin_tick: f64::from(clip_start_beat) * PPQ,
        px_per_tick: f64::from(grid_rect.width) / (f64::from(clip_beats) * PPQ),
        ..CanvasViewport::new(grid_rect)
    };
    let bars = guides_for_grid(vm, vp, &vm.snap_label);
    let mut chord_rects = Vec::new();
    if grid_top - ruler_y >= 47.5 {
        for (idx, ch) in vm.chords.iter().enumerate() {
            let left = (grid_rect.x + ch.start_beat * beat_w + 1.0).max(grid_rect.x);
            let right = (grid_rect.x + (ch.start_beat + ch.len_beats) * beat_w - 1.0)
                .min(grid_rect.right());
            if right - left >= 1.0 {
                chord_rects.push((idx, Rect::new(left, ruler_y + 22.0, right - left, 26.0)));
            }
        }
    }
    PianoRollLayout {
        upper_sheet,
        lower_sheet,
        tool_seg,
        tool_rects,
        snap_rect,
        scale_rect,
        toggle_rects,
        grid_rect,
        bars,
        ruler_y,
        chord_rects,
        eraser: vm.edit_tool == EditTool::Slice,
        pitch_min,
        pitch_max,
        visible_pitches,
        clip_start_beat,
        clip_beats,
        note_rects,
        expr_list: lower.expr_list,
        expr_plot: lower.expr_plot,
        expr_stems: lower.expr_stems,
        expr_points: lower.expr_points,
        auto_plot: lower.auto_plot,
        note_selbar_rect,
        note_selbar_btns,
        note_selbar_more_rect,
        note_selbar_overflow_rect: Rect::ZERO,
        note_selbar_overflow_btns: Vec::new(),
    }
}

pub(crate) fn tool_hint(tool: EditTool) -> &'static str {
    match tool {
        EditTool::Slice => "单击擦除音符",
        EditTool::Draw => "单击添加音符 · 拖拽设定长度",
        EditTool::Pointer | EditTool::Range => "双击添加音符 · Shift+单击多选 · Del 删除",
    }
}

pub(crate) fn owns_note_focus(id: WidgetId, vm: &StudioViewModel) -> bool {
    id == ID_PR_GRID
        || id == ID_PR_EXPR_PLOT
        || id == ID_PR_AUTO_PLOT
        || id == ID_PR_SELBAR_MORE
        || NOTE_ACTIONS.iter().any(|(target, _, _)| *target == id)
        || vm.midi_notes.iter().any(|note| {
            id == ID_PR_NOTE_BASE.child(note.id)
                || id == ID_PR_EXPR_STEM_BASE.child(note.id)
                || (0..note.mpe_curve.len())
                    .any(|i| id == ID_PR_EXPR_POINT_BASE.child(expr_point_child_id(note.id, i)))
        })
}

pub fn register_piano_roll_hits(layout: &PianoRollLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_PR_DRAW, layout.tool_rects[0]),
        (ID_PR_SELECT, layout.tool_rects[1]),
        (ID_PR_SLICE, layout.tool_rects[2]),
        (ID_PR_SNAP, layout.snap_rect),
        (ID_PR_SCALE, layout.scale_rect),
        (ID_PR_FOLD, layout.toggle_rects[0]),
        (ID_PR_GHOST, layout.toggle_rects[1]),
        (ID_PR_EXPR_TOGGLE, layout.toggle_rects[2]),
        (ID_PR_FOLLOW, layout.toggle_rects[3]),
    ] {
        if r.is_empty() {
            continue;
        }
        hits.add(
            HitRegion::new(id, r, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
        );
    }

    if !layout.toggle_rects[4].is_empty() {
        hits.add(
            HitRegion::new(ID_PR_AUDITION, layout.toggle_rects[4], Sense::HOVER)
                .cursor(CursorIcon::NotAllowed),
        );
    }
    for &(idx, rect) in &layout.chord_rects {
        hits.add(HitRegion::new(
            ID_PR_CHORD_BASE.child(idx as u64),
            rect,
            Sense::HOVER,
        ));
    }
    hits.push_clip(layout.grid_rect);
    hits.add(
        HitRegion::new(
            ID_PR_GRID,
            layout.grid_rect,
            Sense::CLICK | Sense::DRAG | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Crosshair),
    );
    for &(nid, nr) in &layout.note_rects {
        hits.add(
            HitRegion::new(
                ID_PR_NOTE_BASE.child(nid),
                nr,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(if layout.eraser {
                CursorIcon::Crosshair
            } else {
                CursorIcon::Grab
            })
            .auto_slop(),
        );
    }
    hits.pop_clip();

    for &(id, _, r) in &layout.note_selbar_btns {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Dock)
                .cursor(CursorIcon::Pointer),
        );
    }
    if !layout.note_selbar_more_rect.is_empty() {
        hits.add(
            HitRegion::new(
                ID_PR_SELBAR_MORE,
                layout.note_selbar_more_rect,
                Sense::CLICK | Sense::FOCUS,
            )
            .layer(ZLayer::Dock)
            .cursor(CursorIcon::Pointer),
        );
    }
    if !layout.note_selbar_overflow_rect.is_empty() {
        hits.add(
            HitRegion::new(
                crate::shell::ID_POPOVER_BG,
                layout.note_selbar_overflow_rect,
                Sense::CLICK | Sense::SCROLL,
            )
            .layer(ZLayer::Popover),
        );
    }
    for &(id, _, r) in &layout.note_selbar_overflow_btns {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Popover)
                .cursor(CursorIcon::Pointer),
        );
    }

    if layout.lower_sheet.height >= 48.0 {
        lanes::register_lower_lane_hits(layout, hits);
    }
}

pub fn paint_piano_roll(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    paint_piano_roll_with_overlay(ctx, layout, vm, ws, input, None, None);
}

pub fn paint_piano_roll_with_overlay(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    draw_preview: Option<NoteDrawPreview>,
    mut overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let track_color = vm.track_color(vm.selected_track_id, ctx.theme);
    let up = layout.upper_sheet;
    draw_sheet(
        up,
        radius::SHEET,
        Some(pal.canvas),
        pal,
        ctx.craft,
        ctx.cmds,
    );
    if ws.layout_edit_mode {
        draw_layout_edit_outline(up.inflate(-3.0), radius::SHEET - 2.0, pal, ctx.cmds);
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect: up,
        radius: radius::SHEET,
    });

    let tb = Rect::new(up.x, up.y, up.width, 40.0);
    paint_toolbar(ctx, tb, layout, vm, input);

    let g = layout.grid_rect;
    let ruler_y = layout.ruler_y;
    let beat_w = layout.beat_width();
    let ph_beats = (vm.playhead_tick / PPQ) as f32 - layout.clip_start_beat;
    paint_ruler_and_chords(ctx, layout, vm, input.hovered(), ph_beats);

    let active_preview = resolve_draw_preview(draw_preview, layout, vm, input);
    let active_scale = parse_key_signature(&vm.key_signature);
    paint_pitch_rows_and_keys(
        ctx,
        up,
        g,
        layout,
        vm,
        active_scale,
        active_preview.map(|p| i32::from(p.key)).or_else(|| {
            input
                .pointer
                .filter(|&p| g.contains(p) && layout.note_selbar_overflow_rect.is_empty())
                .map(|p| i32::from(layout.y_to_pitch(p.y)))
        }),
        track_color,
    );

    ctx.cmds.push(Command::PushClip(g));
    paint_grid(ctx, g, &layout.bars, false);
    if vm.pr_ghost_notes {
        paint_ghost_clips(ctx, g, beat_w, layout, vm);
    }
    paint_notes(ctx, layout, vm, input, track_color);
    if let Some(preview) = active_preview {
        paint_draw_preview_ghost(ctx, g, beat_w, layout, preview, track_color);
    }
    ctx.cmds.push(Command::PopClip);

    if (0.0..=layout.clip_beats).contains(&ph_beats) {
        let ph_x = g.x + ph_beats * beat_w;
        let head = (ruler_y + 16.0).min(g.y);
        let ph_rect = Rect::new(ph_x - 0.75, head, 1.5, (g.bottom() - head).max(0.0));
        if let Some(ov) = overlay.as_mut() {
            ov.push_playhead(ph_rect);
        } else {
            push_rect(ctx.cmds, ph_rect, 0.0, pal.playhead);
        }
    }
    if !layout.note_selbar_rect.is_empty()
        && (!layout.note_selbar_btns.is_empty() || !layout.note_selbar_more_rect.is_empty())
    {
        paint_note_selection_bar(ctx, layout, vm, input);
    }
    ctx.cmds.push(Command::PopClip);

    let lo = layout.lower_sheet;
    if lo.height >= 48.0 {
        draw_sheet(
            lo,
            radius::SHEET,
            Some(pal.canvas),
            pal,
            ctx.craft,
            ctx.cmds,
        );
        ctx.cmds.push(Command::PushRoundedClip {
            rect: lo,
            radius: radius::SHEET,
        });
        lanes::paint_expression_and_automation(ctx, layout, vm, input, track_color, overlay);
        ctx.cmds.push(Command::PopClip);
    }
}

fn paint_note_selection_bar(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let rect = layout.note_selbar_rect;
    draw_float_glass(
        rect,
        FloatGlassOptions {
            radius: 8.0,
            reduce_transparency: ctx.reduce_transparency,
            ..FloatGlassOptions::default()
        },
        pal,
        ctx.craft,
        ctx.cmds,
    );

    let sel_count = vm
        .midi_notes
        .iter()
        .filter(|n| n.selected)
        .count()
        .max(vm.selected_note_ids.len());
    let badge_text = if sel_count > 0 && sel_count <= 99 {
        format!("{sel_count} 音符")
    } else {
        "音符".to_owned()
    };
    let badge_w = if layout.upper_sheet.width < 600.0 {
        38.0
    } else {
        44.0
    };
    let badge_r = Rect::new(rect.x + 5.0, rect.y + 4.0, badge_w, rect.height - 8.0);
    Elevation::I1Well.emit(badge_r, radius::CONTROL, pal.well, pal, ctx.cmds);
    ctx.text.draw_label(
        &badge_text,
        &type_scale::CAPTION_10,
        badge_r,
        TextAlign::Center,
        pal.select,
        ctx.cmds,
    );

    let div_x = badge_r.right() + 3.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, rect.y + 6.0),
        to: Point::new(div_x, rect.bottom() - 6.0),
        width: 1.0,
        color: pal.line.with_alpha(0.7),
    });

    for &(id, label, br) in &layout.note_selbar_btns {
        let variant = if id == ID_PR_SELBAR_DELETE {
            PillVariant::Tinted(pal.record)
        } else {
            PillVariant::Ghost
        };
        draw_pill_button(
            ctx,
            br,
            Some(label),
            None,
            variant,
            WidgetState::from_input(id, input),
        );
    }

    if !layout.note_selbar_more_rect.is_empty() {
        let open = !layout.note_selbar_overflow_rect.is_empty();
        draw_pill_button(
            ctx,
            layout.note_selbar_more_rect,
            Some("⋯"),
            None,
            if open {
                PillVariant::Neutral
            } else {
                PillVariant::Ghost
            },
            WidgetState::from_input(ID_PR_SELBAR_MORE, input).active(open),
        );
    }

    if !layout.note_selbar_overflow_rect.is_empty() && !layout.note_selbar_overflow_btns.is_empty()
    {
        draw_float_glass(
            layout.note_selbar_overflow_rect,
            FloatGlassOptions {
                radius: 8.0,
                reduce_transparency: ctx.reduce_transparency,
                ..FloatGlassOptions::default()
            },
            pal,
            ctx.craft,
            ctx.cmds,
        );
        for &(id, label, br) in &layout.note_selbar_overflow_btns {
            let variant = if id == ID_PR_SELBAR_DELETE {
                PillVariant::Tinted(pal.record)
            } else {
                PillVariant::Ghost
            };
            draw_pill_button(
                ctx,
                br,
                Some(label),
                None,
                variant,
                WidgetState::from_input(id, input),
            );
        }
    }
}

fn paint_toolbar(
    ctx: &mut PaintCtx<'_>,
    tb: Rect,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    push_rect(ctx.cmds, tb, 0.0, pal.sheet);

    let active_tool = match vm.edit_tool {
        EditTool::Draw => 0,
        EditTool::Pointer | EditTool::Range => 1,
        EditTool::Slice => 2,
    };
    let tool_ids = [ID_PR_DRAW, ID_PR_SELECT, ID_PR_SLICE];
    let hov_tool = tool_ids.iter().position(|&id| input.hovered() == Some(id));
    let prs_tool = tool_ids.iter().position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.tool_seg,
        &[
            SegmentItem::text("绘制"),
            SegmentItem::text("选择"),
            SegmentItem::text("擦除"),
        ],
        active_tool,
        hov_tool,
        prs_tool,
        false,
    );

    let snap_lbl = if vm.snap_label.trim().is_empty() {
        "吸附 关".to_owned()
    } else if layout.snap_rect.width < 66.0 {
        vm.snap_label.clone()
    } else {
        format!("吸附 {}", vm.snap_label)
    };
    let snap_on = snap_beats_for_vm(vm, 64.0) > 0.0;
    if !layout.snap_rect.is_empty() {
        draw_pill_button(
            ctx,
            layout.snap_rect,
            Some(&snap_lbl),
            None,
            if snap_on {
                PillVariant::Neutral
            } else {
                PillVariant::Ghost
            },
            WidgetState::from_input(ID_PR_SNAP, input).active(snap_on),
        );
    }

    let scale_txt = if vm.key_signature.is_empty() {
        "音阶 未设".to_owned()
    } else {
        format!("音阶 {}", vm.key_signature)
    };
    if !layout.scale_rect.is_empty() {
        draw_pill_button(
            ctx,
            layout.scale_rect,
            Some(&scale_txt),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_PR_SCALE, input).active(vm.pr_scale_lock),
        );
    }

    for (idx, (wid, lbl, active)) in [
        (ID_PR_FOLD, "折叠", vm.pr_fold),
        (
            ID_PR_GHOST,
            if layout.toggle_rects[1].width < 60.0 {
                "幽灵"
            } else {
                "幽灵音符"
            },
            vm.pr_ghost_notes,
        ),
        (ID_PR_EXPR_TOGGLE, "表情", vm.pr_expr_visible),
        (ID_PR_FOLLOW, "跟随", vm.pr_follow),
        (ID_PR_AUDITION, "试听", false),
    ]
    .into_iter()
    .enumerate()
    {
        if layout.toggle_rects[idx].is_empty() {
            continue;
        }
        draw_pill_button(
            ctx,
            layout.toggle_rects[idx],
            Some(lbl),
            None,
            if active {
                PillVariant::Neutral
            } else {
                PillVariant::Ghost
            },
            WidgetState::from_input(wid, input)
                .active(active)
                .disabled(wid == ID_PR_AUDITION),
        );
    }

    let second_row =
        !layout.toggle_rects[0].is_empty() && layout.toggle_rects[0].y >= tb.bottom() - 4.0;
    let label_row = if second_row {
        Rect::new(tb.x, layout.toggle_rects[0].y, tb.width, 22.0)
    } else {
        tb
    };
    let banner_x = if !layout.note_selbar_rect.is_empty() && !second_row {
        layout.note_selbar_rect.right() + 8.0
    } else {
        layout
            .toggle_rects
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| r.right())
            .fold(
                layout
                    .scale_rect
                    .right()
                    .max(layout.snap_rect.right())
                    .max(layout.tool_seg.right()),
                f32::max,
            )
            + 8.0
    };
    let banner_w = (tb.right() - 10.0 - banner_x).max(0.0);
    if banner_w >= 88.0 {
        let clip_banner = if let Some(c) = vm.selected_clip() {
            let s_bar = vm.measure_at(c.start_tick).index + 1;
            let e_bar = vm
                .measure_at(c.start_tick + (c.length_ticks - 1.0).max(0.0))
                .index
                + 1;
            format!("• {} · {s_bar}–{e_bar} 小节", c.title)
        } else {
            "未选择 MIDI 片段".to_owned()
        };
        ctx.text.draw_label(
            &clip_banner,
            &type_scale::SMALL_10_5,
            Rect::new(banner_x, label_row.y, banner_w, label_row.height),
            TextAlign::End,
            pal.sub,
            ctx.cmds,
        );
    }

    push_line(
        ctx.cmds,
        tb.x,
        layout.ruler_y - 0.5,
        tb.right(),
        layout.ruler_y - 0.5,
        1.0,
        pal.line,
    );
}

fn paint_ruler_and_chords(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    hovered: Option<WidgetId>,
    ph_beats: f32,
) {
    let pal = ctx.palette;
    let up = layout.upper_sheet;
    let g = layout.grid_rect;
    let ruler_y = layout.ruler_y;
    let chord_y = ruler_y + 22.0;
    if g.y < chord_y - 0.5 {
        return;
    }
    let mut next_label_x = g.x;
    let mut previous = None;
    for bar in &layout.bars {
        let new_meter = previous.replace(bar.signature) != Some(bar.signature);
        let x = bar.x.max(g.x);
        if x >= g.right() {
            break;
        }
        if x >= next_label_x && (bar.pitch() >= 22.0 || bar.strong()) {
            let label = if bar.x < g.x {
                let (number, beat, _) = vm.measure_at(layout.origin()).position(layout.origin());
                format!("{number}.{beat}")
            } else {
                (bar.index + 1).to_string()
            };
            let width = ctx.text.measure(&label, &type_scale::MONO_10_5).0.ceil() + 2.0;
            if x + width + 4.0 <= g.right() {
                ctx.text.draw_label(
                    &label,
                    &type_scale::MONO_10_5,
                    Rect::new(x + 4.0, ruler_y + 2.0, width, 18.0),
                    TextAlign::Start,
                    if bar.strong() { pal.ink } else { pal.sub },
                    ctx.cmds,
                );
                next_label_x = x + width + 12.0;
                if new_meter {
                    let (num, den) = bar.signature;
                    let meter = format!("{num}/{den}");
                    let meter_w = ctx.text.measure(&meter, &type_scale::MONO_10_5).0.ceil() + 2.;
                    if next_label_x + meter_w + 4.0 <= bar.right.min(g.right()) {
                        ctx.text.draw_label(
                            &meter,
                            &type_scale::MONO_10_5,
                            Rect::new(next_label_x, ruler_y + 2.0, meter_w, 18.0),
                            TextAlign::Start,
                            pal.select,
                            ctx.cmds,
                        );
                        next_label_x += meter_w + 4.0;
                    }
                }
            }
        }
        if bar.x >= g.x {
            push_line(
                ctx.cmds,
                bar.x,
                ruler_y + 14.0,
                bar.x,
                chord_y,
                0.75,
                pal.line_strong.with_alpha(0.6),
            );
        }
        for (x, beat) in bar.pulses(g) {
            if beat {
                push_line(
                    ctx.cmds,
                    x,
                    chord_y - 4.0,
                    x,
                    chord_y,
                    0.75,
                    pal.line_strong.with_alpha(0.5),
                );
            }
        }
    }

    if g.y - ruler_y < 47.5 {
        return;
    }
    push_line(
        ctx.cmds,
        up.x,
        chord_y,
        up.right(),
        chord_y,
        0.75,
        pal.line.with_alpha(0.65),
    );
    push_rect(
        ctx.cmds,
        Rect::new(up.x, chord_y, up.width, (g.y - chord_y).max(0.0)),
        0.0,
        pal.sheet.with_alpha(0.55),
    );
    ctx.text.draw_label(
        "和弦",
        &type_scale::CAPTION_10,
        Rect::new(up.x + 8.0, chord_y, KEY_COL_W - 12.0, 24.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    if vm.chords.is_empty() {
        ctx.text.draw_label(
            "—",
            &type_scale::CAPTION_10,
            Rect::new(g.x + 6.0, chord_y + 2.0, 24.0, 20.0),
            TextAlign::Start,
            pal.muted.with_alpha(0.65),
            ctx.cmds,
        );
    } else {
        for &(idx, rect) in &layout.chord_rects {
            let Some(ch) = vm.chords.get(idx) else {
                continue;
            };
            let x0 = rect.x;
            let w = rect.width;
            let active = hovered == Some(ID_PR_CHORD_BASE.child(idx as u64))
                || (ch.start_beat..ch.start_beat + ch.len_beats).contains(&ph_beats);
            let color = if active { pal.select } else { pal.sub };
            let room = w - 4.0;
            let style = if ctx.text.measure(&ch.name, &type_scale::LABEL_12).0.ceil() <= room {
                type_scale::LABEL_12
            } else if ctx.text.measure(&ch.name, &type_scale::CAPTION_10).0.ceil() <= room {
                type_scale::CAPTION_10
            } else {
                push_rect(
                    ctx.cmds,
                    Rect::new(x0, chord_y + 11.0, w, 2.5),
                    1.0,
                    color.with_alpha(if active { 0.85 } else { 0.26 }),
                );
                continue;
            };
            let cr = Rect::new(x0, chord_y + 2.0, w, 20.0);
            let combined = if !ch.roman.is_empty() && w >= 46.0 {
                let pair = format!("{}  {}", ch.name, ch.roman);
                (ctx.text.measure(&pair, &style).0.ceil() + 10.0 <= w).then_some(pair)
            } else {
                None
            };
            let text = combined.as_deref().unwrap_or(&ch.name);
            let inset = if ctx.text.measure(text, &style).0.ceil() + 12.0 <= w {
                6.0
            } else {
                2.0
            };
            push_rect(
                ctx.cmds,
                cr,
                radius::CHIP,
                if active {
                    pal.sheet_2.mix(pal.select, 0.14)
                } else {
                    pal.sheet_2
                },
            );
            ctx.text.draw_label(
                text,
                &style,
                cr.inflate_xy(-inset, 0.0),
                if inset < 6.0 {
                    TextAlign::Center
                } else {
                    TextAlign::Start
                },
                if active { pal.ink } else { color },
                ctx.cmds,
            );
        }
    }

    push_line(
        ctx.cmds,
        up.x,
        g.y - 0.5,
        up.right(),
        g.y - 0.5,
        1.0,
        pal.line,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_pitch_rows_and_keys(
    ctx: &mut PaintCtx<'_>,
    up: Rect,
    g: Rect,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    active_scale: Option<(i32, &'static [i32])>,
    highlighted_pitch: Option<i32>,
    track_color: Color,
) {
    let pal = ctx.palette;
    let row_h = layout.row_height();
    let mut labels = Vec::new();

    for (row_idx, &p) in layout.visible_pitches.iter().enumerate() {
        let y = g.y + row_idx as f32 * row_h;
        let is_black = matches!(p.rem_euclid(12), 1 | 3 | 6 | 8 | 10);
        let is_tonic = active_scale.is_some_and(|(root, _)| (p - root).rem_euclid(12) == 0);
        let in_scale = active_scale.is_none_or(|(root, iv)| pitch_in_scale(p, root, iv));
        let is_hl = highlighted_pitch == Some(p);

        let row_bg = if is_hl {
            Some(pal.select.with_alpha(0.11))
        } else if vm.pr_fold {
            if is_tonic {
                Some(track_color.with_alpha(0.08))
            } else if row_idx % 2 == 1 {
                Some(pal.sheet_2.with_alpha(0.35))
            } else {
                None
            }
        } else if !in_scale && (vm.pr_scale_lock || active_scale.is_some()) {
            Some(pal.well.with_alpha(0.45))
        } else if is_black {
            Some(pal.sheet_2.with_alpha(0.45))
        } else if is_tonic {
            Some(track_color.with_alpha(0.06))
        } else {
            None
        };
        if let Some(bg) = row_bg {
            push_rect(ctx.cmds, Rect::new(g.x, y, g.width, row_h), 0.0, bg);
        }

        let key_fill = if is_hl {
            pal.select.with_alpha(0.24)
        } else if is_black {
            pal.sheet_3.with_alpha(0.85)
        } else {
            pal.sheet
        };
        push_rect(
            ctx.cmds,
            Rect::new(up.x, y, KEY_COL_W, row_h),
            0.0,
            key_fill,
        );
        if is_tonic {
            push_rect(
                ctx.cmds,
                Rect::new(up.x + 2.0, y, 2.5, row_h),
                1.0,
                if vm.pr_scale_lock {
                    pal.select
                } else {
                    track_color
                },
            );
        }

        let line_w = if is_tonic || p.rem_euclid(12) == 0 {
            0.85
        } else {
            0.55
        };
        let line_c = if is_tonic {
            pal.line_strong.with_alpha(0.6)
        } else {
            pal.line.with_alpha(0.5)
        };
        if row_h >= 4.0 || is_tonic || p.rem_euclid(12) == 0 {
            push_line(ctx.cmds, up.x, y, g.right(), y, line_w, line_c);
        }

        let rank = if is_hl {
            0
        } else if is_tonic {
            1
        } else if p.rem_euclid(12) == 0 {
            2
        } else {
            3
        };
        if rank < 3 || row_h >= 12.0 || vm.pr_fold {
            let center = (y + row_h * 0.5).clamp(g.y + 6.0, g.bottom() - 6.0);
            let color = if rank < 2 {
                pal.ink
            } else if rank == 2 || in_scale || vm.pr_fold {
                pal.sub
            } else {
                pal.muted
            };
            labels.push((rank, p, center, color));
        }
    }

    labels.sort_by_key(|item| item.0);
    let mut drawn: Vec<f32> = Vec::with_capacity(labels.len());
    for (rank, p, center, color) in labels {
        if drawn.iter().any(|y| (center - y).abs() < 11.99) {
            continue;
        }
        if let Some(name) = pitch_label(p) {
            let r = Rect::new(up.x + 7.0, center - 6.0, KEY_COL_W - 13.0, 12.0);
            if row_h < 12.0 {
                push_rect(
                    ctx.cmds,
                    r,
                    2.0,
                    if rank == 0 {
                        pal.sheet.mix(pal.select, 0.18)
                    } else {
                        pal.sheet.with_alpha(0.94)
                    },
                );
            }
            ctx.text.draw_label(
                &name,
                &type_scale::CAPTION_10,
                r,
                TextAlign::Start,
                color,
                ctx.cmds,
            );
            drawn.push(center);
        }
    }

    push_line(
        ctx.cmds,
        g.x,
        g.y,
        g.x,
        g.bottom(),
        1.0,
        pal.line_strong.with_alpha(0.75),
    );
}

fn paint_ghost_clips(
    ctx: &mut PaintCtx<'_>,
    g: Rect,
    beat_w: f32,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
) {
    let pal = ctx.palette;
    let (pad, ghost_h) = note_row_insets(layout.row_height());

    for clip in &vm.clips {
        if clip.kind != ClipKindVm::Midi || clip.id == vm.selected_clip_id {
            continue;
        }
        let clip_start_b = (clip.start_tick / PPQ) as f32 - layout.clip_start_beat;
        let clip_len_b = (clip.length_ticks / PPQ).max(0.25) as f32;
        if clip_start_b + clip_len_b <= 0.0 || clip_start_b >= layout.clip_beats {
            continue;
        }
        let ghost_col = clip.color(ctx.theme).mix(pal.muted, 0.55).with_alpha(0.26);
        if !clip.mini_notes.is_empty() {
            for mn in &clip.mini_notes {
                let pitch = (36.0 + mn.pitch_norm * 48.0).round() as i32 + clip.transpose;
                let Some(y) = layout.pitch_to_y(pitch) else {
                    continue;
                };
                let gx = g.x + (clip_start_b + mn.start_norm * clip_len_b) * beat_w;
                let gw = (mn.len_norm * clip_len_b * beat_w).max(0.5);
                push_rect(
                    ctx.cmds,
                    Rect::new(gx, y + pad, gw, ghost_h),
                    2.0,
                    ghost_col,
                );
            }
        } else {
            let pitch = (60 + clip.transpose).clamp(layout.pitch_min, layout.pitch_max);
            if let Some(y) = layout.pitch_to_y(pitch) {
                let gx = g.x + clip_start_b * beat_w;
                push_rect(
                    ctx.cmds,
                    Rect::new(gx, y + pad, (clip_len_b * beat_w).max(0.5), ghost_h),
                    2.0,
                    ghost_col,
                );
            }
        }
    }
}

fn paint_notes(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
    track_color: Color,
) {
    let pal = ctx.palette;
    for (index, &(nid, nr)) in layout.note_rects.iter().enumerate() {
        let Some(note) = vm
            .midi_notes
            .get(index)
            .filter(|n| n.id == nid)
            .or_else(|| vm.midi_notes.iter().find(|n| n.id == nid))
        else {
            continue;
        };
        let vel_t = (f32::from(note.velocity) / 127.0).clamp(0.25, 1.0);
        let base_fill = pal.canvas.mix(track_color, 0.58 + vel_t * 0.42);
        let fill = if input.hovered() == Some(ID_PR_NOTE_BASE.child(nid)) {
            base_fill.mix(pal.raised, 0.16)
        } else {
            base_fill
        };
        let short_side = nr.width.min(nr.height);
        if short_side < 2.5 {
            push_rect(
                ctx.cmds,
                nr,
                0.0,
                if note.selected { pal.select } else { fill },
            );
            continue;
        }
        push_rrect(
            ctx.cmds,
            nr,
            3.0_f32.min(short_side * 0.4),
            fill,
            if note.selected { 1.5 } else { 0.75 },
            if note.selected {
                pal.select
            } else {
                track_color.mix(pal.ink, 0.25)
            },
        );
        let lbl_opt = (nr.width >= 20.0 && nr.height >= 12.0)
            .then(|| pitch_label(note.pitch))
            .flatten()
            .filter(|label| {
                ctx.text.measure(label, &type_scale::CAPTION_10).0.ceil() <= nr.width - 6.0
            });
        let lbl_w = lbl_opt
            .as_ref()
            .map_or(0.0, |lbl| ctx.text.measure(lbl, &type_scale::CAPTION_10).0);

        let curve_region = if note.selected && note.mpe_curve.len() >= 2 {
            if lbl_opt.is_none() {
                (nr.width >= 8.0 && nr.height >= 6.0).then(|| {
                    (
                        nr.x + 2.5,
                        nr.right() - 2.5,
                        nr.y + 2.0,
                        nr.bottom() - 2.0,
                        false,
                    )
                })
            } else {
                let after_x0 = nr.x + 4.0 + lbl_w + 4.0;
                let after_x1 = nr.right() - 3.0;
                if after_x1 - after_x0 >= 12.0 {
                    Some((after_x0, after_x1, nr.y + 2.5, nr.bottom() - 2.5, false))
                } else if nr.height >= 16.0 && nr.width >= 10.0 {
                    Some((
                        nr.x + 3.0,
                        nr.right() - 3.0,
                        nr.y + nr.height * 0.58,
                        nr.bottom() - 2.0,
                        true,
                    ))
                } else {
                    None
                }
            }
        } else {
            None
        };

        if let Some((cx0, cx1, cy_top, cy_bot, _split_band)) = curve_region {
            let cw = (cx1 - cx0).max(2.0);
            let ch = (cy_bot - cy_top).max(2.0);
            let mut stroke_p = PathData::new();
            let mut fill_p = PathData::new();
            let mut last_x = cx0;
            for (i, &(tn, off)) in note.mpe_curve.iter().enumerate() {
                let px = cx0 + tn.clamp(0.0, 1.0) * cw;
                let py = cy_bot - off.clamp(0.0, 1.0) * ch;
                let pt = Point::new(px, py);
                last_x = px;
                if i == 0 {
                    stroke_p.move_to(pt);
                    fill_p.move_to(Point::new(px, cy_bot));
                    fill_p.line_to(pt);
                } else {
                    stroke_p.line_to(pt);
                    fill_p.line_to(pt);
                }
            }
            fill_p.line_to(Point::new(last_x, cy_bot));
            fill_p.close();
            let curve_col = pal.select.mix(pal.on_primary, 0.35).with_alpha(0.95);
            ctx.cmds.push(Command::PushRoundedClip {
                rect: nr,
                radius: 3.0,
            });
            ctx.cmds.push(Command::Path {
                path: Arc::new(fill_p),
                fill: Some(curve_col.with_alpha(0.18)),
                stroke: None,
            });
            let mut st = StrokeStyle::new(1.5, curve_col);
            st.cap = LineCapStyle::Round;
            st.join = LineJoinStyle::Round;
            ctx.cmds.push(Command::Path {
                path: Arc::new(stroke_p),
                fill: None,
                stroke: Some(st),
            });
            ctx.cmds.push(Command::PopClip);
        }

        if let Some(lbl) = lbl_opt {
            let split_band = curve_region.is_some_and(|r| r.4);
            let lbl_rect = if split_band {
                Rect::new(
                    nr.x + 4.0,
                    nr.y + 1.0,
                    (nr.width - 6.0).max(0.0),
                    (nr.height * 0.52).max(10.0),
                )
            } else {
                Rect::new(nr.x + 4.0, nr.y, (nr.width - 6.0).max(0.0), nr.height)
            };
            ctx.text.draw_label(
                &lbl,
                &type_scale::CAPTION_10,
                lbl_rect,
                TextAlign::Start,
                best_header_text_color(fill, pal.canvas, fill.a),
                ctx.cmds,
            );
        }
    }
}

fn resolve_draw_preview(
    explicit: Option<NoteDrawPreview>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
) -> Option<NoteDrawPreview> {
    if explicit.is_some() {
        return explicit;
    }
    if vm.edit_tool != EditTool::Draw {
        return None;
    }
    if input.hovered() != Some(ID_PR_GRID) && !input.is_pressed(ID_PR_GRID) {
        return None;
    }
    let ptr = input.pointer?;
    if !layout.grid_rect.contains(ptr) {
        return None;
    }
    Some(layout.note_at(vm, ptr))
}

fn paint_draw_preview_ghost(
    ctx: &mut PaintCtx<'_>,
    g: Rect,
    beat_w: f32,
    layout: &PianoRollLayout,
    preview: NoteDrawPreview,
    track_color: Color,
) {
    let pal = ctx.palette;
    let Some(y) = layout.pitch_to_y(i32::from(preview.key)) else {
        return;
    };
    let (pad, h) = note_row_insets(layout.row_height());
    let start_b = (preview.start_tick as f64 / PPQ) as f32;
    let len_b = (preview.length_ticks.max(1) as f64 / PPQ) as f32;
    let nr = Rect::new(
        g.x + start_b * beat_w,
        y + pad,
        (len_b * beat_w).max(0.5),
        h,
    );

    let short_side = nr.width.min(nr.height);
    if short_side < 2.5 {
        push_rect(ctx.cmds, nr, 0.0, pal.select.with_alpha(0.75));
        return;
    }
    push_rrect(
        ctx.cmds,
        nr,
        3.0_f32.min(short_side * 0.4),
        track_color.with_alpha(0.32),
        1.25,
        pal.select.with_alpha(0.90),
    );
    if nr.width >= 24.0 && nr.height >= 11.0 {
        if let Some(lbl) = pitch_label(i32::from(preview.key)) {
            ctx.text.draw_label(
                &lbl,
                &type_scale::CAPTION_10,
                Rect::new(nr.x + 4.0, nr.y, (nr.width - 6.0).max(0.0), nr.height),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
        }
    }
}

pub(crate) fn pitch_label(pitch: i32) -> Option<String> {
    let octave = pitch.div_euclid(12) - 1;
    let name = match pitch.rem_euclid(12) {
        0 => "C",
        1 => "C\u{266F}",
        2 => "D",
        3 => "E\u{266D}",
        4 => "E",
        5 => "F",
        6 => "F\u{266F}",
        7 => "G",
        8 => "A\u{266D}",
        9 => "A",
        10 => "B\u{266D}",
        11 => "B",
        _ => return None,
    };
    Some(format!("{name}{octave}"))
}

#[cfg(test)]
mod tests {
    use purloom_gfx::{Command, Rect};
    use purloom_ui_core::{
        type_scale, InputState, TextEngine, ThemeCraft, ThemeId, Workspace, PPQ,
    };
    use purloom_widgets::PaintCtx;

    use super::*;
    use crate::snapshot::{AutoPointVm, ExprLaneKind, MidiNoteVm, StudioViewModel};

    #[test]
    fn pressure_tab_label_has_four_px_clearance_from_activity_dot() {
        let vm = crate::snapshot::test_fixture_vm();
        let rect = Rect::new(0.0, 0.0, 1080.0, 720.0);
        let layout = layout_piano_roll(rect, &vm);
        let mut text = TextEngine::bundled_only();
        let (pw, _) = text.measure("Pressure", &type_scale::CAPTION_10);

        let pressure_rect = layout
            .expr_list
            .iter()
            .find(|(k, _)| *k == ExprLaneKind::Pressure)
            .map(|(_, r)| *r)
            .expect("Pressure lane tab must exist");

        let label_left = pressure_rect.x + 7.0;
        let label_box_w = (pressure_rect.width - 19.5).max(8.0);
        let dot_left = pressure_rect.right() - 5.5 - 2.0;
        let text_right = label_left + pw;
        assert!(
            pw <= label_box_w,
            "Pressure label width ({pw}) must fit inside label box ({label_box_w})"
        );
        assert!(
            dot_left - text_right >= 4.0,
            "Pressure text right ({text_right}) must leave >= 4px before dot left ({dot_left})"
        );
    }

    #[test]
    fn automation_curve_endpoint_rings_are_inset_and_unclipped() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let bar = PPQ * 4.0;
        vm.piano_roll_auto = vec![
            AutoPointVm {
                tick: 24.0 * bar,
                value: 0.0,
            },
            AutoPointVm {
                tick: 28.0 * bar,
                value: 0.55,
            },
            AutoPointVm {
                tick: 32.0 * bar,
                value: 1.0,
            },
        ];
        let rect = Rect::new(0.0, 0.0, 1080.0, 720.0);
        let layout = layout_piano_roll(rect, &vm);
        let ap = layout.auto_plot;

        let mut text = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Meadow);
        let mut cmds = Vec::new();
        let ws = Workspace::default();
        let input = InputState::default();
        let mut ctx = PaintCtx::new(ThemeId::Meadow, &craft, &mut text, &mut cmds);
        paint_piano_roll(&mut ctx, &layout, &vm, &ws, &input);

        let rings: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                Command::Arc { center, radius, .. } if ap.contains(*center) => {
                    Some((*center, *radius))
                }
                _ => None,
            })
            .collect();
        assert_eq!(rings.len(), 3, "expected 3 automation breakpoint rings");
        for (center, radius) in rings {
            let outer = radius + 0.75;
            assert!(
                center.x - outer > ap.x && center.x + outer < ap.right(),
                "automation ring center.x={} outer={outer} clipped by [{}, {}]",
                center.x,
                ap.x,
                ap.right()
            );
            assert!(
                center.y - outer > ap.y && center.y + outer < ap.bottom(),
                "automation ring center.y={} outer={outer} clipped by [{}, {}]",
                center.y,
                ap.y,
                ap.bottom()
            );
        }
    }

    #[test]
    fn multi_lane_switching_reflects_each_expr_lane_kind() {
        let mut vm = crate::snapshot::test_fixture_vm();
        for note in &mut vm.midi_notes {
            if note.selected {
                note.pitch_bend_cents = 400.0;
                note.chance = 0.75;
                note.gain_db = 6.0;
                note.pan = -0.5;
            }
        }
        let rect = Rect::new(0.0, 0.0, 1080.0, 720.0);
        let ws = Workspace::default();
        let input = InputState::default();
        let craft = ThemeCraft::for_theme(ThemeId::Meadow);
        let mut text = TextEngine::bundled_only();

        let mut lane_sigs = Vec::new();
        for lane in EXPR_LANES {
            vm.expr_lane = lane;
            let layout = layout_piano_roll(rect, &vm);
            if matches!(
                lane,
                ExprLaneKind::Timbre | ExprLaneKind::Pressure | ExprLaneKind::Pitch
            ) {
                assert!(
                    !layout.expr_points.is_empty(),
                    "expected MPE breakpoint hits for {lane:?}"
                );
            } else {
                assert!(layout.expr_points.is_empty());
            }

            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(ThemeId::Meadow, &craft, &mut text, &mut cmds);
            paint_piano_roll(&mut ctx, &layout, &vm, &ws, &input);

            let poly_count = cmds
                .iter()
                .filter(|c| match c {
                    Command::Polygon { points, .. } => points
                        .first()
                        .is_some_and(|p| layout.expr_plot.contains(*p)),
                    _ => false,
                })
                .count();
            let path_count = cmds
                .iter()
                .filter(|c| match c {
                    Command::Path { path, .. } => path
                        .bounds()
                        .is_some_and(|b| layout.expr_plot.contains(b.center())),
                    _ => false,
                })
                .count();
            lane_sigs.push((lane, poly_count, path_count, layout.expr_points.len()));
        }

        // Chance uniquely renders Polygon diamonds in the expression plot
        assert!(lane_sigs
            .iter()
            .any(|(l, poly, _, _)| *l == ExprLaneKind::Chance && *poly > 0));
        // Timbre, Pressure, and Pitch expose MPE curve paths & breakpoint hit regions
        for lane in [
            ExprLaneKind::Timbre,
            ExprLaneKind::Pressure,
            ExprLaneKind::Pitch,
        ] {
            let entry = lane_sigs.iter().find(|(l, _, _, _)| *l == lane).unwrap();
            assert!(entry.2 >= 2 && entry.3 > 0, "lane {lane:?} missing curve");
        }
    }

    #[test]
    fn selected_note_mpe_polyline_does_not_overlap_pitch_label() {
        let mut vm = StudioViewModel::empty(Some("MPE Note Test"));
        vm.pr_fold = false;
        vm.midi_notes = vec![MidiNoteVm {
            id: 1,
            start_beat: 0.0,
            len_beats: 2.0,
            pitch: 60, // C4
            velocity: 100,
            selected: true,
            mpe_curve: vec![(0.0, 0.1), (0.5, 0.9), (1.0, 0.2)],
            ..MidiNoteVm::default()
        }];
        let rect = Rect::new(0.0, 0.0, 1080.0, 720.0);
        let layout = layout_piano_roll(rect, &vm);
        let (_, nr) = layout.note_rects[0];

        let mut text = TextEngine::bundled_only();
        let (lbl_w, _) = text.measure("C4", &type_scale::CAPTION_10);
        let label_box = Rect::new(nr.x + 4.0, nr.y, lbl_w, nr.height);

        let craft = ThemeCraft::for_theme(ThemeId::Meadow);
        let mut cmds = Vec::new();
        let ws = Workspace::default();
        let input = InputState::default();
        let mut ctx = PaintCtx::new(ThemeId::Meadow, &craft, &mut text, &mut cmds);
        paint_piano_roll(&mut ctx, &layout, &vm, &ws, &input);

        let note_paths: Vec<Rect> = cmds
            .iter()
            .filter_map(|c| match c {
                Command::Path {
                    path,
                    stroke: Some(_),
                    ..
                } => path.bounds().filter(|b| nr.contains(b.center())),
                _ => None,
            })
            .collect();
        assert!(
            !note_paths.is_empty(),
            "expected selected note MPE stroke path inside note rect {nr:?}"
        );
        for pb in note_paths {
            assert!(
                !pb.overlaps_or_touches(label_box),
                "MPE polyline bounds {pb:?} overlapped pitch label {label_box:?}"
            );
        }
    }
}

#[cfg(test)]
#[path = "piano_roll_timing_tests.rs"]
mod timing_tests;
