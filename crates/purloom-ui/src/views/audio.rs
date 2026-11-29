use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

use super::touch::{finite, Pad, Stroke};
use super::{ClipEdge, DragPhase, WaveLook, ZOOM_STEP};
use crate::icons::draw_icon;
use crate::layout::{inset, split_bottom, split_right, split_top, tidy};
use crate::paint::{pixel_loader_colored, pixel_loader_size};
use crate::theme::{
    DIMMED_ALPHA, GHOST_BORDER_ALPHA, GHOST_FILL_ALPHA, RADIUS_CONTROL, RADIUS_PILL, SPACE_1,
    SPACE_2, TEXT_10, TEXT_11, TEXT_12, WAVE_MIX,
};
use crate::timeline::{ruler, MeterEntry, RulerLevel, RulerMark, Viewport};
use crate::{Align, Axis, ButtonKind, CursorIcon, Icon, Modifiers, Scroll, Ui, WidgetId};

const ROOT: WidgetId = WidgetId::new("audio.editor");
const WAVE: WidgetId = ROOT.child(1);
const HBAR: WidgetId = ROOT.child(2);
const SPLIT: WidgetId = ROOT.child(3);
const FIT: WidgetId = ROOT.child(4);
const ZOOM_OUT: WidgetId = ROOT.child(5);
const ZOOM_IN: WidgetId = ROOT.child(6);
const REVERSE_BTN: WidgetId = ROOT.child(7);
const PITCH_DOWN: WidgetId = ROOT.child(8);
const PITCH_UP: WidgetId = ROOT.child(9);
const PITCH_RESET: WidgetId = ROOT.child(10);
const SLICE_MIDI_BTN: WidgetId = ROOT.child(11);
const ALGO_BASE: u64 = 100;

pub const STEREO_SPLIT_MIN_HEIGHT: f32 = 96.0;
pub const CLIP_GAIN_MIN_DB: f32 = -60.0;
pub const CLIP_GAIN_MAX_DB: f32 = 24.0;
pub const WARP_STRIP_HEIGHT: f32 = 16.0;
pub const WARP_MAP_UNAVAILABLE_TEXT: &str = "WarpMap N/A · Uniform only";

const TOOLS_HEIGHT: f32 = 28.0;
const WARP_BAR_HEIGHT: f32 = 24.0;
const RULER_ROW: f32 = 22.0;
const BAR: f32 = 12.0;
const BUTTON_GAP: f32 = 4.0;
const SPLIT_WIDTH: f32 = 72.0;
const FIT_WIDTH: f32 = 44.0;
const ZOOM_SIDE: f32 = 28.0;
const MIN_BUTTON_PX: f32 = 8.0;
const HANDLE_REACH: f32 = 6.0;
const FADE_HANDLE_SIZE: f32 = 8.0;
const FADE_HANDLE_Y_OFFSET: f32 = 6.0;
const FADE_HANDLE_PICK_RADIUS: f32 = 9.0;
const FADE_CURVE_PICK_RADIUS: f32 = 9.0;
const GAIN_LINE_PICK_RADIUS: f32 = 6.0;
const GAIN_MARGIN_PX: f32 = 10.0;
const WARP_PIN_PICK_RADIUS: f32 = 8.0;
const WARP_LINE_PICK_PX: f32 = 5.0;
const TRANSIENT_PICK_RADIUS: f32 = 7.0;
const EDGE_BAR: f32 = 2.0;
const EDGE_MARGIN: f32 = 12.0;
const GRIP_WIDTH: f32 = 8.0;
const GRIP_HEIGHT: f32 = 22.0;
const FACT_GAP: f32 = 22.0;
const LABEL_GAP: f32 = 6.0;
const MIN_GRID_PX: f64 = 12.0;
const GRID_LINES: i64 = 4_096;
const WHEEL_ZOOM: f64 = 1.2;
const LIMIT: f64 = 1.0e12;
const PLAY_START_GLYPH: &str = "\u{25BC}";
const MISSING_TEXT: &str = "The audio file is missing";
const NO_WAVE_TEXT: &str = "No waveform";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioView<'a> {
    pub facts: &'a [(String, String)],
    pub wave: &'a WaveLook,
    pub lead: &'a WaveLook,
    pub tail: &'a WaveLook,
    pub missing: bool,
    pub clip: (i64, i64),
    pub preview: Option<(i64, i64)>,
    pub guide: Option<i64>,
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub play_start: i64,
    pub playhead: Option<i64>,
    pub color: Color,
    pub can_split: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioAction {
    Trim {
        edge: ClipEdge,
        phase: DragPhase,
        tick: f64,
        modifiers: Modifiers,
    },
    SetPlayStart {
        tick: f64,
    },
    Split,
    Fit,
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioLayout {
    pub facts: Rect,
    pub split: Rect,
    pub fit: Rect,
    pub zoom_out: Rect,
    pub zoom_in: Rect,
    pub ruler: Rect,
    pub wave: Rect,
    pub hbar: Rect,
}

/// Peak `(min, max)` + inner `rms` envelope for one horizontal pixel column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveSample {
    pub min: f32,
    pub max: f32,
    pub rms: f32,
}

impl WaveSample {
    pub fn new(min: f32, max: f32, rms: f32) -> Self {
        let low = unit(min).min(unit(max));
        let high = unit(min).max(unit(max));
        let peak_abs = low.abs().max(high.abs());
        let rms = if rms.is_finite() {
            rms.abs().min(peak_abs).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            min: low,
            max: high,
            rms,
        }
    }

    pub fn from_peak(min: f32, max: f32) -> Self {
        let low = unit(min).min(unit(max));
        let high = unit(min).max(unit(max));
        let rms = (low.abs().max(high.abs()) * std::f32::consts::FRAC_1_SQRT_2).clamp(0.0, 1.0);
        Self {
            min: low,
            max: high,
            rms,
        }
    }

    pub fn combine(a: Self, b: Self) -> Self {
        let min = a.min.min(b.min);
        let max = a.max.max(b.max);
        let rms = ((a.rms * a.rms + b.rms * b.rms) * 0.5).sqrt();
        Self::new(min, max, rms)
    }
}

/// Mono or split Stereo (L/R) waveform columns with RMS inner envelope.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum StereoWaveLook {
    #[default]
    Absent,
    Loading,
    Mono {
        first: i32,
        columns: Vec<Option<WaveSample>>,
    },
    Stereo {
        first: i32,
        left: Vec<Option<WaveSample>>,
        right: Vec<Option<WaveSample>>,
    },
}

impl StereoWaveLook {
    pub fn from_wave_look(look: &WaveLook) -> Self {
        match look {
            WaveLook::Absent | WaveLook::Notes(_) => Self::Absent,
            WaveLook::Loading => Self::Loading,
            WaveLook::Columns { first, values } => Self::Mono {
                first: *first,
                columns: values
                    .iter()
                    .map(|col| col.map(|(min, max)| WaveSample::from_peak(min, max)))
                    .collect(),
            },
        }
    }

    pub fn channel_count(&self) -> u8 {
        match self {
            Self::Absent | Self::Loading => 0,
            Self::Mono { .. } => 1,
            Self::Stereo { .. } => 2,
        }
    }
}

/// Non-destructive clip fade-in or fade-out specification.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClipFade {
    pub length_ticks: i64,
    /// Curvature in `[-1.0, 1.0]`: `0.0` linear, `> 0.0` convex (fast), `< 0.0` concave (slow).
    pub curve: f32,
}

pub fn clamp_fade_curve(curve: f32) -> f32 {
    if curve.is_finite() {
        curve.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

pub fn clamp_clip_gain_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB)
    } else {
        0.0
    }
}

/// Evaluates fade gain `∈ [0.0, 1.0]` at normalized fade progress `t ∈ [0.0, 1.0]`.
pub fn eval_fade_gain(t: f32, curve: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let k = clamp_fade_curve(curve);
    if k.abs() <= 1.0e-6 {
        return t;
    }
    let exp = 2.0_f32.powf(-2.5 * k);
    t.powf(exp).clamp(0.0, 1.0)
}

pub fn gain_db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(clamp_clip_gain_db(db) / 20.0)
}

pub fn gain_db_to_y(well: Rect, gain_db: f32) -> f32 {
    let inner = inset(well, 0.0, GAIN_MARGIN_PX);
    let norm =
        (clamp_clip_gain_db(gain_db) - CLIP_GAIN_MIN_DB) / (CLIP_GAIN_MAX_DB - CLIP_GAIN_MIN_DB);
    inner.bottom() - norm * inner.height
}

pub fn y_to_gain_db(well: Rect, y: f32) -> f32 {
    let inner = inset(well, 0.0, GAIN_MARGIN_PX);
    if !y.is_finite() || inner.height <= 0.0 {
        return 0.0;
    }
    let norm = ((inner.bottom() - y) / inner.height).clamp(0.0, 1.0);
    clamp_clip_gain_db(CLIP_GAIN_MIN_DB + norm * (CLIP_GAIN_MAX_DB - CLIP_GAIN_MIN_DB))
}

/// Computes effective clamped `(fade_in_ticks, fade_out_ticks)` such that they never overlap.
pub fn effective_fade_lengths(
    clip: (i64, i64),
    fade_in: ClipFade,
    fade_out: ClipFade,
) -> (i64, i64) {
    let span = clip.1.saturating_sub(clip.0).max(0);
    let fi = fade_in.length_ticks.clamp(0, span);
    let fo = fade_out.length_ticks.clamp(0, span.saturating_sub(fi));
    (fi, fo)
}

/// Computes the screen positions of the top-corner Fade-In and Fade-Out drag handles.
pub fn clip_fade_handles(
    well: Rect,
    clip: (i64, i64),
    viewport: Viewport,
    fade_in: ClipFade,
    fade_out: ClipFade,
) -> (Point, Point) {
    let (fi, fo) = effective_fade_lengths(clip, fade_in, fade_out);
    let y = well.y + FADE_HANDLE_Y_OFFSET;
    let x_in = well.x + viewport.tick_to_px(clip.0.saturating_add(fi) as f64);
    let x_out = well.x + viewport.tick_to_px(clip.1.saturating_sub(fo) as f64);
    (Point::new(x_in, y), Point::new(x_out, y))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StretchAlgorithm {
    #[default]
    Off,
    Uniform,
    RePitch,
    Beats,
    Monophonic,
    Polyphonic,
    Texture,
}

impl StretchAlgorithm {
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Uniform,
        Self::RePitch,
        Self::Beats,
        Self::Monophonic,
        Self::Polyphonic,
        Self::Texture,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Uniform => "Uniform",
            Self::RePitch => "RePitch",
            Self::Beats => "Beats",
            Self::Monophonic => "Monophonic",
            Self::Polyphonic => "Polyphonic",
            Self::Texture => "Texture",
        }
    }

    pub const fn requires_warp_map(self) -> bool {
        matches!(
            self,
            Self::Beats | Self::Monophonic | Self::Polyphonic | Self::Texture
        )
    }

    pub const fn is_available(self, has_warp_map: bool) -> bool {
        !self.requires_warp_map() || has_warp_map
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WarpMarker {
    pub id: u64,
    pub source_frame: i64,
    pub tick: i64,
    pub selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WarpOverlay {
    pub markers: Vec<WarpMarker>,
    pub transients: Vec<i64>,
    pub algorithm: StretchAlgorithm,
    pub detected_bpm: Option<f32>,
}

/// Interactive hit zone inside the commercial audio clip waveform canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioHitZone {
    WarpPin(u64),
    Transient(i64),
    FadeHandle(ClipEdge),
    FadeCurve(ClipEdge),
    ClipGain,
    Trim(ClipEdge),
}

/// Commercial audio clip editor view model (additive companion to `AudioView`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioClipView<'a> {
    pub base: AudioView<'a>,
    pub stereo_wave: &'a StereoWaveLook,
    pub stereo_lead: &'a StereoWaveLook,
    pub stereo_tail: &'a StereoWaveLook,
    pub gain_db: f32,
    pub fade_in: ClipFade,
    pub fade_out: ClipFade,
    pub warp: Option<&'a WarpOverlay>,
    pub stretch_algorithm: StretchAlgorithm,
    pub pitch_semitones: f32,
    pub reverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioClipAction {
    Clip(AudioAction),
    SetFade {
        edge: ClipEdge,
        length_ticks: i64,
        phase: DragPhase,
    },
    SetFadeCurve {
        edge: ClipEdge,
        curve: f32,
        phase: DragPhase,
    },
    SetGainDb {
        gain_db: f32,
        phase: DragPhase,
    },
    AddWarpMarker {
        tick: i64,
    },
    MoveWarpMarker {
        id: u64,
        tick: f64,
        phase: DragPhase,
        modifiers: Modifiers,
    },
    DeleteWarpMarker {
        id: u64,
    },
    SelectWarpMarker(Option<u64>),
    SetStretchAlgorithm(StretchAlgorithm),
    ToggleReverse,
    SetPitchSemitones {
        semitones: f32,
        phase: DragPhase,
    },
    SliceTransientsToMidi,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ClipDrag {
    Trim(ClipEdge),
    Fade {
        edge: ClipEdge,
    },
    FadeCurve {
        edge: ClipEdge,
        start_y: f32,
        start_curve: f32,
    },
    Gain {
        start_y: f32,
        start_db: f32,
    },
    WarpPin {
        id: u64,
        origin_tick: i64,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    horizontal: Scroll,
    pad: Pad,
    grab: Option<ClipEdge>,
    clip_drag: Option<ClipDrag>,
    selected_warp: Option<u64>,
}

impl AudioState {
    pub fn grab(&self) -> Option<ClipEdge> {
        self.grab
    }

    pub fn active_zone(&self) -> Option<AudioHitZone> {
        if let Some(edge) = self.grab {
            return Some(AudioHitZone::Trim(edge));
        }
        self.clip_drag.map(|drag| match drag {
            ClipDrag::Trim(edge) => AudioHitZone::Trim(edge),
            ClipDrag::Fade { edge } => AudioHitZone::FadeHandle(edge),
            ClipDrag::FadeCurve { edge, .. } => AudioHitZone::FadeCurve(edge),
            ClipDrag::Gain { .. } => AudioHitZone::ClipGain,
            ClipDrag::WarpPin { id, .. } => AudioHitZone::WarpPin(id),
        })
    }

    pub fn selected_warp_marker(&self) -> Option<u64> {
        self.selected_warp
    }

    pub fn set_selected_warp_marker(&mut self, id: Option<u64>) {
        self.selected_warp = id;
    }
}

/// Deterministic priority hit-tester for Warp Pins, Transients, Fade Handles/Curves,
/// Clip Gain line, and Clip Trim edges.
#[allow(clippy::too_many_arguments)]
pub fn pick_audio_zone(
    well: Rect,
    clip: (i64, i64),
    viewport: Viewport,
    gain_db: f32,
    fade_in: ClipFade,
    fade_out: ClipFade,
    warp: Option<&WarpOverlay>,
    at: Point,
    alt_held: bool,
) -> Option<AudioHitZone> {
    if !well.contains(at) {
        return None;
    }
    let x_of = |tick: i64| well.x + viewport.tick_to_px(tick as f64);
    let x0 = x_of(clip.0);
    let x1 = x_of(clip.1);
    let in_warp_strip = at.y <= well.y + WARP_STRIP_HEIGHT;

    if let Some(overlay) = warp {
        for marker in overlay.markers.iter().rev() {
            let mx = x_of(marker.tick);
            let head = Point::new(mx, well.y + WARP_STRIP_HEIGHT * 0.5);
            let near_head = f64::from(at.x - head.x).hypot(f64::from(at.y - head.y))
                <= f64::from(WARP_PIN_PICK_RADIUS);
            let near_line = (at.x - mx).abs() <= WARP_LINE_PICK_PX;
            if near_head || near_line {
                return Some(AudioHitZone::WarpPin(marker.id));
            }
        }
        if in_warp_strip {
            for &tick in &overlay.transients {
                let tx = x_of(tick);
                if (at.x - tx).abs() <= TRANSIENT_PICK_RADIUS {
                    return Some(AudioHitZone::Transient(tick));
                }
            }
        }
    }

    let (h_in, h_out) = clip_fade_handles(well, clip, viewport, fade_in, fade_out);
    let dist_in = f64::from(at.x - h_in.x).hypot(f64::from(at.y - h_in.y));
    let dist_out = f64::from(at.x - h_out.x).hypot(f64::from(at.y - h_out.y));
    let hit_in = dist_in <= f64::from(FADE_HANDLE_PICK_RADIUS);
    let hit_out = dist_out <= f64::from(FADE_HANDLE_PICK_RADIUS);
    match (hit_in, hit_out) {
        (true, true) => {
            return Some(AudioHitZone::FadeHandle(if dist_in <= dist_out {
                ClipEdge::Start
            } else {
                ClipEdge::End
            }));
        }
        (true, false) => return Some(AudioHitZone::FadeHandle(ClipEdge::Start)),
        (false, true) => return Some(AudioHitZone::FadeHandle(ClipEdge::End)),
        (false, false) => {}
    }

    if alt_held {
        let (fi, fo) = effective_fade_lengths(clip, fade_in, fade_out);
        if fi > 0 {
            let fx0 = x0;
            let fx1 = x_of(clip.0.saturating_add(fi));
            if (fx1 - fx0) >= 12.0 {
                let mid_x = (fx0 + fx1) * 0.5;
                let mid_y = well.bottom() - eval_fade_gain(0.5, fade_in.curve) * well.height;
                if f64::from(at.x - mid_x).hypot(f64::from(at.y - mid_y))
                    <= f64::from(FADE_CURVE_PICK_RADIUS)
                {
                    return Some(AudioHitZone::FadeCurve(ClipEdge::Start));
                }
            }
        }
        if fo > 0 {
            let fx0 = x_of(clip.1.saturating_sub(fo));
            let fx1 = x1;
            if (fx1 - fx0) >= 12.0 {
                let mid_x = (fx0 + fx1) * 0.5;
                let mid_y = well.bottom() - eval_fade_gain(0.5, fade_out.curve) * well.height;
                if f64::from(at.x - mid_x).hypot(f64::from(at.y - mid_y))
                    <= f64::from(FADE_CURVE_PICK_RADIUS)
                {
                    return Some(AudioHitZone::FadeCurve(ClipEdge::End));
                }
            }
        }
    }

    let gain_y = gain_db_to_y(well, gain_db);
    if at.x >= x0 + HANDLE_REACH
        && at.x <= x1 - HANDLE_REACH
        && (at.y - gain_y).abs() <= GAIN_LINE_PICK_RADIUS
    {
        return Some(AudioHitZone::ClipGain);
    }

    let near = |edge: f32| (at.x - edge).abs() <= HANDLE_REACH;
    match (near(x0), near(x1)) {
        (true, true) => Some(AudioHitZone::Trim(
            if (at.x - x0).abs() < (at.x - x1).abs() {
                ClipEdge::Start
            } else {
                ClipEdge::End
            },
        )),
        (true, false) => Some(AudioHitZone::Trim(ClipEdge::Start)),
        (false, true) => Some(AudioHitZone::Trim(ClipEdge::End)),
        (false, false) => None,
    }
}

pub fn audio_clip_layout(rect: Rect) -> AudioLayout {
    let rect = tidy(rect);
    let (tools_row, rest) = split_top(rect, TOOLS_HEIGHT);
    let (_warp_bar, below_warp) = if rest.height >= WARP_BAR_HEIGHT + RULER_ROW + BAR + 24.0 {
        split_top(rest, WARP_BAR_HEIGHT)
    } else {
        (Rect::new(rest.x, rest.y, rest.width, 0.0), rest)
    };
    let (ruler_row, below_ruler) = split_top(below_warp, RULER_ROW);
    let (hbar_row, wave) = split_bottom(below_ruler, BAR);
    let mut left = tools_row;
    let mut take = |width: f32| {
        let (cell, rest) = split_right(left, width);
        let (_, rest) = split_right(rest, BUTTON_GAP);
        left = rest;
        cell
    };
    let split = take(SPLIT_WIDTH);
    let zoom_in = take(ZOOM_SIDE);
    let zoom_out = take(ZOOM_SIDE);
    let fit = take(FIT_WIDTH);
    AudioLayout {
        facts: left,
        split,
        fit,
        zoom_out,
        zoom_in,
        ruler: Rect::new(ruler_row.x, ruler_row.y, wave.width, ruler_row.height),
        wave,
        hbar: Rect::new(hbar_row.x, hbar_row.y, wave.width, hbar_row.height),
    }
}

pub fn audio_layout(rect: Rect) -> AudioLayout {
    let rect = tidy(rect);
    let (tools, rest) = split_top(rect, TOOLS_HEIGHT);
    let (ruler_row, rest) = split_top(rest, RULER_ROW);
    let (hbar_row, wave) = split_bottom(rest, BAR);
    let mut left = tools;
    let mut take = |width: f32| {
        let (cell, rest) = split_right(left, width);
        let (_, rest) = split_right(rest, BUTTON_GAP);
        left = rest;
        cell
    };
    let split = take(SPLIT_WIDTH);
    let zoom_in = take(ZOOM_SIDE);
    let zoom_out = take(ZOOM_SIDE);
    let fit = take(FIT_WIDTH);
    AudioLayout {
        facts: left,
        split,
        fit,
        zoom_out,
        zoom_in,
        ruler: Rect::new(ruler_row.x, ruler_row.y, wave.width, ruler_row.height),
        wave,
        hbar: Rect::new(hbar_row.x, hbar_row.y, wave.width, hbar_row.height),
    }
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

fn audio_bar_index_at(tick: i64, meters: &[MeterEntry]) -> i64 {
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

fn draw_audio_alternating_bars(
    ui: &mut Ui,
    area: Rect,
    origin_x: f32,
    viewport: Viewport,
    meters: &[MeterEntry],
    marks: &[RulerMark],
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
        if audio_bar_index_at(left_tick, meters).rem_euclid(2) == 1 {
            fill(ui, area, odd_bg);
        }
        return;
    }
    let stride = if bar_ticks.len() >= 2 {
        (audio_bar_index_at(bar_ticks[1], meters) - audio_bar_index_at(bar_ticks[0], meters)).max(1)
    } else {
        1
    };
    let first_x = (origin_x + viewport.tick_to_px(bar_ticks[0] as f64))
        .round()
        .clamp(area.x, area.right());
    if first_x > area.x {
        let lead_group = (audio_bar_index_at(bar_ticks[0], meters) / stride) - 1;
        if lead_group.rem_euclid(2) == 1 {
            fill(
                ui,
                Rect::new(area.x, area.y, first_x - area.x, area.height),
                odd_bg,
            );
        }
    }
    for (i, &t0) in bar_ticks.iter().enumerate() {
        let x0 = (origin_x + viewport.tick_to_px(t0 as f64))
            .round()
            .clamp(area.x, area.right());
        let x1 = bar_ticks.get(i + 1).map_or(area.right(), |&t1| {
            (origin_x + viewport.tick_to_px(t1 as f64))
                .round()
                .clamp(area.x, area.right())
        });
        if x1 > x0 && (audio_bar_index_at(t0, meters) / stride).rem_euclid(2) == 1 {
            fill(ui, Rect::new(x0, area.y, x1 - x0, area.height), odd_bg);
        }
    }
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    }
}

struct Frame<'a> {
    view: &'a AudioView<'a>,
    layout: AudioLayout,
}

impl Frame<'_> {
    fn x(&self, tick: i64) -> f32 {
        self.layout.wave.x + self.view.viewport.tick_to_px(tick as f64)
    }

    fn shows(&self, x: f32) -> bool {
        let well = self.layout.wave;
        x.is_finite() && x >= well.x - EDGE_MARGIN && x <= well.right() + EDGE_MARGIN
    }

    fn tick_at(&self, x: f32) -> f64 {
        self.view
            .viewport
            .px_to_tick(f64::from(x) - f64::from(self.layout.wave.x))
    }
}

impl Ui {
    /// Commercial Audio Clip & Warp Editor supporting Stereo (L/R) + RMS waveforms,
    /// non-destructive Fade-In/Fade-Out & Clip Gain handles, Warp Markers + Transients,
    /// stretch algorithm selection with graceful `WarpMap N/A` degradation, Pitch & Reverse badges.
    pub fn audio_clip_editor(
        &mut self,
        rect: Rect,
        view: &AudioClipView,
        state: &mut AudioState,
    ) -> Vec<AudioClipAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let (tools_row, rest) = split_top(rect, TOOLS_HEIGHT);
        let (warp_bar, below_warp) = if rest.height >= WARP_BAR_HEIGHT + RULER_ROW + BAR + 24.0 {
            split_top(rest, WARP_BAR_HEIGHT)
        } else {
            (Rect::new(rest.x, rest.y, rest.width, 0.0), rest)
        };
        let (ruler_row, below_ruler) = split_top(below_warp, RULER_ROW);
        let (hbar_row, wave) = split_bottom(below_ruler, BAR);

        let mut left = tools_row;
        let mut take = |width: f32| {
            let (cell, rest) = split_right(left, width);
            let (_, rest) = split_right(rest, BUTTON_GAP);
            left = rest;
            cell
        };
        let split = take(SPLIT_WIDTH);
        let zoom_in = take(ZOOM_SIDE);
        let zoom_out = take(ZOOM_SIDE);
        let fit = take(FIT_WIDTH);
        let layout = AudioLayout {
            facts: left,
            split,
            fit,
            zoom_out,
            zoom_in,
            ruler: Rect::new(ruler_row.x, ruler_row.y, wave.width, ruler_row.height),
            wave,
            hbar: Rect::new(hbar_row.x, hbar_row.y, wave.width, hbar_row.height),
        };
        let frame = Frame {
            view: &view.base,
            layout,
        };
        let marks = ruler(
            view.base.viewport,
            f64::from(layout.wave.width),
            view.base.meters,
        );

        let mut legacy = Vec::new();
        self.audio_tools(&frame, &mut legacy);
        if warp_bar.height > 0.0 {
            self.audio_warp_toolbar(warp_bar, view, &mut actions);
        }
        self.audio_ruler(&frame, &marks);
        self.audio_clip_wave(&frame, view, &marks);
        self.audio_marks(&frame);
        self.audio_navigation(&frame, state, &mut legacy);
        self.audio_clip_input(&frame, view, state, &mut legacy, &mut actions);

        actions.extend(legacy.into_iter().map(AudioClipAction::Clip));
        actions
    }

    fn audio_warp_toolbar(
        &mut self,
        bar: Rect,
        view: &AudioClipView,
        actions: &mut Vec<AudioClipAction>,
    ) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        fill(self, bar, p.surface_panel);
        fill(
            self,
            Rect::new(bar.x, bar.bottom() - 1.0, bar.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 }),
        );
        self.push_clip(bar);

        let has_warp_map = view.warp.is_some();
        let active_algo = view
            .warp
            .map_or(view.stretch_algorithm, |overlay| overlay.algorithm);
        let mut x = bar.x + SPACE_1;
        let chip_r = self.theme().radius(RADIUS_CONTROL);

        for (idx, algo) in StretchAlgorithm::ALL.into_iter().enumerate() {
            let available = algo.is_available(has_warp_map);
            let label = algo.label();
            let w = (self.text().layout(label, TEXT_10, None).width() + 14.0).max(36.0);
            if x + w > bar.right() {
                break;
            }
            let chip = Rect::new(x, bar.y + 3.0, w, (bar.height - 6.0).max(0.0));
            let selected = active_algo == algo && available;
            let hit = if available {
                Some(self.interact(ROOT.child(ALGO_BASE + idx as u64), chip))
            } else {
                None
            };
            let bg = if selected {
                p.accent_selection
                    .with_alpha(if dark { 0.24 } else { 0.16 })
            } else if hit.is_some_and(|h| h.hovered) {
                p.surface_hover
            } else if available {
                p.surface_raised.with_alpha(if dark { 0.68 } else { 0.88 })
            } else {
                p.shell_inset.with_alpha(0.60)
            };
            self.scene().push(Command::Rect {
                rect: chip,
                radius: chip_r,
                color: bg,
            });
            self.scene().push(Command::Outline {
                rect: chip,
                radius: chip_r,
                width: 1.0,
                color: if selected {
                    p.accent_selection.with_alpha(0.65)
                } else {
                    p.border_subtle
                        .with_alpha(if available { 0.72 } else { 0.42 })
                },
            });
            self.label(
                chip,
                label,
                if selected { TEXT_10.medium() } else { TEXT_10 },
                if selected {
                    p.text_primary
                } else if available {
                    p.text_secondary
                } else {
                    p.text_disabled
                },
                Align::Center,
            );
            if hit.is_some_and(|h| h.clicked) && active_algo != algo {
                actions.push(AudioClipAction::SetStretchAlgorithm(algo));
            }
            x += w + 3.0;
        }

        if !has_warp_map {
            let bw = self
                .text()
                .layout(WARP_MAP_UNAVAILABLE_TEXT, TEXT_10, None)
                .width()
                + 16.0;
            if x + bw <= bar.right() - 140.0 {
                let badge = Rect::new(x + 2.0, bar.y + 3.0, bw, (bar.height - 6.0).max(0.0));
                self.scene().push(Command::Rect {
                    rect: badge,
                    radius: RADIUS_PILL,
                    color: p.shell_inset.with_alpha(0.75),
                });
                self.scene().push(Command::Outline {
                    rect: badge,
                    radius: RADIUS_PILL,
                    width: 1.0,
                    color: p.border_subtle.with_alpha(0.65),
                });
                self.label(
                    badge,
                    WARP_MAP_UNAVAILABLE_TEXT,
                    TEXT_10,
                    p.text_muted,
                    Align::Center,
                );
            }
        } else if let Some(bpm) = view.warp.and_then(|w| w.detected_bpm) {
            if bpm.is_finite() && bpm > 0.0 {
                let text = format!("{bpm:.1} BPM");
                let bw = self.text().layout(&text, TEXT_10.mono(), None).width() + 14.0;
                if x + bw <= bar.right() - 140.0 {
                    let badge = Rect::new(x + 2.0, bar.y + 3.0, bw, (bar.height - 6.0).max(0.0));
                    self.scene().push(Command::Rect {
                        rect: badge,
                        radius: RADIUS_PILL,
                        color: p.shell_inset.with_alpha(0.65),
                    });
                    self.label(
                        badge,
                        &text,
                        TEXT_10.mono(),
                        p.text_secondary,
                        Align::Center,
                    );
                }
            }
        }

        let mut right = bar.right() - SPACE_1;

        let rev_w = 42.0_f32;
        if right - rev_w >= x {
            let rev_rect = Rect::new(
                right - rev_w,
                bar.y + 3.0,
                rev_w,
                (bar.height - 6.0).max(0.0),
            );
            let hit = self.interact(REVERSE_BTN, rev_rect);
            self.scene().push(Command::Rect {
                rect: rev_rect,
                radius: chip_r,
                color: if view.reverse {
                    p.accent_selection
                        .with_alpha(if dark { 0.24 } else { 0.18 })
                } else if hit.hovered {
                    p.surface_hover
                } else {
                    p.surface_raised.with_alpha(if dark { 0.68 } else { 0.88 })
                },
            });
            self.scene().push(Command::Outline {
                rect: rev_rect,
                radius: chip_r,
                width: 1.0,
                color: if view.reverse {
                    p.accent_selection.with_alpha(0.70)
                } else {
                    p.border_subtle.with_alpha(0.72)
                },
            });
            self.label(
                rev_rect,
                "Rev",
                if view.reverse {
                    TEXT_10.medium()
                } else {
                    TEXT_10
                },
                if view.reverse {
                    p.text_primary
                } else {
                    p.text_secondary
                },
                Align::Center,
            );
            if hit.clicked {
                actions.push(AudioClipAction::ToggleReverse);
            }
            right -= rev_w + SPACE_1;
        }

        let pitch_st = if view.pitch_semitones.is_finite() {
            view.pitch_semitones.clamp(-48.0, 48.0)
        } else {
            0.0
        };
        let pitch_text = if pitch_st.abs() < 0.05 {
            "0.0 st".to_owned()
        } else {
            format!("{pitch_st:+.1} st")
        };
        let pitch_w = 88.0_f32;
        if right - pitch_w >= x {
            let pitch_box = Rect::new(
                right - pitch_w,
                bar.y + 3.0,
                pitch_w,
                (bar.height - 6.0).max(0.0),
            );
            let down = Rect::new(pitch_box.x, pitch_box.y, 16.0, pitch_box.height);
            let up = Rect::new(
                pitch_box.right() - 16.0,
                pitch_box.y,
                16.0,
                pitch_box.height,
            );
            let mid = Rect::new(
                down.right(),
                pitch_box.y,
                (up.x - down.right()).max(0.0),
                pitch_box.height,
            );
            let hit_down = self.interact(PITCH_DOWN, down);
            let hit_up = self.interact(PITCH_UP, up);
            let hit_mid = self.interact(PITCH_RESET, mid);
            self.scene().push(Command::Rect {
                rect: pitch_box,
                radius: chip_r,
                color: if pitch_st.abs() >= 0.05 {
                    p.accent_info.with_alpha(if dark { 0.22 } else { 0.15 })
                } else {
                    p.surface_raised.with_alpha(if dark { 0.68 } else { 0.88 })
                },
            });
            self.scene().push(Command::Outline {
                rect: pitch_box,
                radius: chip_r,
                width: 1.0,
                color: if pitch_st.abs() >= 0.05 {
                    p.accent_info.with_alpha(0.50)
                } else {
                    p.border_subtle.with_alpha(0.72)
                },
            });
            self.label(down, "-", TEXT_10, p.text_secondary, Align::Center);
            self.label(
                mid,
                &pitch_text,
                TEXT_10.mono(),
                p.text_primary,
                Align::Center,
            );
            self.label(up, "+", TEXT_10, p.text_secondary, Align::Center);
            if hit_down.clicked {
                actions.push(AudioClipAction::SetPitchSemitones {
                    semitones: (pitch_st - 1.0).clamp(-48.0, 48.0),
                    phase: DragPhase::End,
                });
            }
            if hit_up.clicked {
                actions.push(AudioClipAction::SetPitchSemitones {
                    semitones: (pitch_st + 1.0).clamp(-48.0, 48.0),
                    phase: DragPhase::End,
                });
            }
            if hit_mid.double_clicked && pitch_st.abs() >= 0.05 {
                actions.push(AudioClipAction::SetPitchSemitones {
                    semitones: 0.0,
                    phase: DragPhase::End,
                });
            }
            right -= pitch_w + SPACE_1;
        }

        let gain_db = clamp_clip_gain_db(view.gain_db);
        let gain_text = format!("{gain_db:+.1} dB");
        let gain_w = 54.0_f32;
        if right - gain_w >= x {
            let gain_rect = Rect::new(
                right - gain_w,
                bar.y + 3.0,
                gain_w,
                (bar.height - 6.0).max(0.0),
            );
            self.label(
                gain_rect,
                &gain_text,
                TEXT_10.mono(),
                p.text_secondary,
                Align::End,
            );
            right -= gain_w + SPACE_1;
        }

        let slice_w = 88.0_f32;
        if right - slice_w >= x {
            let slice_rect = Rect::new(
                right - slice_w,
                bar.y + 3.0,
                slice_w,
                (bar.height - 6.0).max(0.0),
            );
            let hit = self.interact(SLICE_MIDI_BTN, slice_rect);
            self.scene().push(Command::Rect {
                rect: slice_rect,
                radius: chip_r,
                color: if hit.hovered {
                    p.surface_hover
                } else {
                    p.surface_raised.with_alpha(if dark { 0.68 } else { 0.88 })
                },
            });
            self.scene().push(Command::Outline {
                rect: slice_rect,
                radius: chip_r,
                width: 1.0,
                color: p.border_subtle.with_alpha(0.75),
            });
            draw_icon(
                self.scene(),
                Icon::Slice,
                Rect::new(slice_rect.x + 5.0, slice_rect.center().y - 4.5, 9.0, 9.0),
                p.accent_modulation,
            );
            self.label(
                Rect::new(
                    slice_rect.x + 16.0,
                    slice_rect.y,
                    (slice_rect.width - 19.0).max(0.0),
                    slice_rect.height,
                ),
                "Slice MIDI",
                TEXT_10.medium(),
                p.text_primary,
                Align::Start,
            );
            if hit.clicked {
                actions.push(AudioClipAction::SliceTransientsToMidi);
            }
        }

        self.pop_clip();
    }

    fn audio_clip_wave(&mut self, f: &Frame, view: &AudioClipView, marks: &[RulerMark]) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let base = f.view;
        let well = f.layout.wave;
        if well.width <= 0.0 || well.height <= 0.0 {
            return;
        }
        self.push_clip(well);
        fill(self, well, p.shell_inset);
        let (x0, x1) = (f.x(base.clip.0).round(), f.x(base.clip.1).round());
        let inside = Rect::new(
            x0.max(well.x),
            well.y,
            (x1.min(well.right()) - x0.max(well.x)).max(0.0),
            well.height,
        );
        fill(self, inside, p.surface_canvas);
        if !inside.is_empty() {
            draw_audio_alternating_bars(self, inside, well.x, base.viewport, base.meters, marks);
        }
        self.audio_grid(f, marks);

        // Subtle recessed inner top depth shadow along the waveform canvas ceiling.
        self.scene().push(Command::Gradient {
            rect: Rect::new(well.x, well.y, well.width, 6.0_f32.min(well.height)),
            radius: 0.0,
            top: p.shadow.with_alpha(if dark { 0.24 } else { 0.07 }),
            bottom: p.shadow.with_alpha(0.0),
        });

        let ink = base.color.mix(
            if dark { p.highlight } else { p.text_primary },
            if dark { 0.14 } else { WAVE_MIX * 0.72 },
        );
        let dim = ink.with_alpha(DIMMED_ALPHA);
        let gain_scale = gain_db_to_linear(view.gain_db).clamp(0.05, 4.0);
        self.draw_stereo_rms_wave(well, view.stereo_lead, dim, 1.0);
        self.draw_stereo_rms_wave(well, view.stereo_tail, dim, 1.0);
        self.draw_stereo_rms_wave(well, view.stereo_wave, ink, gain_scale);

        self.draw_clip_fades(f, view);

        self.draw_clip_gain(f, view, (x0, x1));

        if let Some(overlay) = view.warp {
            self.draw_warp_overlay(f, overlay);
        }

        self.audio_clip_notice(f, view);
        self.audio_preview(f);
        self.audio_handles(f, (x0, x1));
        self.pop_clip();
    }

    fn draw_stereo_rms_wave(
        &mut self,
        well: Rect,
        look: &StereoWaveLook,
        ink: Color,
        gain_scale: f32,
    ) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let peak_ink = ink.with_alpha(ink.a * if dark { 0.52 } else { 0.58 });
        let rms_ink = ink
            .mix(if dark { p.highlight } else { p.text_primary }, 0.18)
            .with_alpha((ink.a * 0.96).min(1.0));
        let zero_line = ink
            .mix(p.border_strong, 0.55)
            .with_alpha(if dark { 0.34 } else { 0.38 });
        match look {
            StereoWaveLook::Absent | StereoWaveLook::Loading => {}
            StereoWaveLook::Mono { first, columns } => {
                let mid = well.y + (well.height / 2.0).floor();
                fill(self, Rect::new(well.x, mid, well.width, 1.0), zero_line);
                let half = (well.height / 2.0 - SPACE_2).max(1.0);
                self.draw_rms_channel(
                    well,
                    *first,
                    columns,
                    peak_ink,
                    rms_ink,
                    (mid, half),
                    gain_scale,
                );
            }
            StereoWaveLook::Stereo { first, left, right } => {
                if well.height >= STEREO_SPLIT_MIN_HEIGHT {
                    let split_y = well.y + (well.height / 2.0).floor();
                    let top_lane = Rect::new(well.x, well.y, well.width, split_y - well.y);
                    let bot_lane = Rect::new(well.x, split_y, well.width, well.bottom() - split_y);
                    fill(
                        self,
                        Rect::new(well.x, split_y, well.width, 1.0),
                        p.border_subtle.with_alpha(if dark { 0.55 } else { 0.72 }),
                    );
                    for (lane, cols, tag) in [(top_lane, left, "L"), (bot_lane, right, "R")] {
                        let mid = lane.y + (lane.height / 2.0).floor();
                        fill(self, Rect::new(lane.x, mid, lane.width, 1.0), zero_line);
                        let half = (lane.height / 2.0 - SPACE_1).max(1.0);
                        self.draw_rms_channel(
                            lane,
                            *first,
                            cols,
                            peak_ink,
                            rms_ink,
                            (mid, half),
                            gain_scale,
                        );
                        let tag_pill = Rect::new(lane.x + 5.0, lane.y + 4.0, 16.0, 14.0);
                        self.scene().push(Command::Rect {
                            rect: tag_pill,
                            radius: 4.0,
                            color: p.surface_panel.with_alpha(if dark { 0.72 } else { 0.84 }),
                        });
                        self.scene().push(Command::Outline {
                            rect: tag_pill,
                            radius: 4.0,
                            width: 1.0,
                            color: p.border_subtle.with_alpha(0.65),
                        });
                        self.label(
                            tag_pill,
                            tag,
                            TEXT_10.mono(),
                            p.text_secondary,
                            Align::Center,
                        );
                    }
                } else {
                    // Compact folded L/R lane for Peek-size heights < 96px.
                    let mid = well.y + (well.height / 2.0).floor();
                    fill(self, Rect::new(well.x, mid, well.width, 1.0), zero_line);
                    let half = (well.height / 2.0 - SPACE_2).max(1.0);
                    let len = left.len().max(right.len());
                    let merged: Vec<Option<WaveSample>> = (0..len)
                        .map(|i| {
                            let l = left.get(i).copied().flatten();
                            let r = right.get(i).copied().flatten();
                            match (l, r) {
                                (Some(a), Some(b)) => Some(WaveSample::combine(a, b)),
                                (Some(a), None) | (None, Some(a)) => Some(a),
                                (None, None) => None,
                            }
                        })
                        .collect();
                    self.draw_rms_channel(
                        well,
                        *first,
                        &merged,
                        peak_ink,
                        rms_ink,
                        (mid, half),
                        gain_scale,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_rms_channel(
        &mut self,
        lane: Rect,
        first: i32,
        columns: &[Option<WaveSample>],
        peak_ink: Color,
        rms_ink: Color,
        (mid, half): (f32, f32),
        gain_scale: f32,
    ) {
        let scene = self.scene();
        for (offset, sample) in columns.iter().enumerate() {
            let column = i64::from(first) + offset as i64;
            let Some(sample) = sample else { continue };
            if column < 0 || column as f32 >= lane.width {
                continue;
            }
            let x = lane.x + column as f32;
            let low = (unit(sample.min) * gain_scale).clamp(-1.0, 1.0);
            let high = (unit(sample.max) * gain_scale).clamp(-1.0, 1.0);
            let top = (mid - high * half).round();
            let bottom = (mid - low * half).round().max(top + 1.0);
            scene.push(Command::Rect {
                rect: Rect::new(x, top, 1.0, bottom - top),
                radius: 0.0,
                color: peak_ink,
            });
            let rms = (sample.rms.abs() * gain_scale).clamp(0.0, 1.0);
            if rms > 0.0 {
                let r_top = (mid - rms * half).round().max(top);
                let r_bot = (mid + rms * half).round().min(bottom).max(r_top + 1.0);
                scene.push(Command::Rect {
                    rect: Rect::new(x, r_top, 1.0, r_bot - r_top),
                    radius: 0.0,
                    color: rms_ink,
                });
            }
        }
    }

    fn draw_clip_fades(&mut self, f: &Frame, view: &AudioClipView) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let well = f.layout.wave;
        let (fi, fo) = effective_fade_lengths(f.view.clip, view.fade_in, view.fade_out);
        let curtain = p.shell_inset.with_alpha(if dark { 0.50 } else { 0.36 });
        let stroke = p.text_primary.with_alpha(if dark { 0.88 } else { 0.82 });
        let glow = p.accent_info.with_alpha(if dark { 0.24 } else { 0.16 });
        let steps = 20_usize;

        if fi > 0 {
            let x0 = f.x(f.view.clip.0);
            let x_end = f.x(f.view.clip.0.saturating_add(fi));
            if x_end > x0 + 1.0 {
                let mut curve_pts = Vec::with_capacity(steps + 1);
                let mut path = PathData::new();
                for i in 0..=steps {
                    let t = i as f32 / steps as f32;
                    let gain = eval_fade_gain(t, view.fade_in.curve);
                    let pt = Point::new(x0 + (x_end - x0) * t, well.bottom() - gain * well.height);
                    if i == 0 {
                        path.move_to(pt);
                    } else {
                        path.line_to(pt);
                    }
                    curve_pts.push(pt);
                }
                let mut poly = Vec::with_capacity(curve_pts.len() + 2);
                poly.push(Point::new(x0, well.y));
                poly.push(Point::new(x_end, well.y));
                poly.extend(curve_pts.iter().rev().copied());
                self.scene().push(Command::Polygon {
                    points: poly,
                    color: curtain,
                });
                let arc_path = Arc::new(path);
                self.scene().push(Command::Path {
                    path: Arc::clone(&arc_path),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 4.5,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: glow,
                    }),
                });
                self.scene().push(Command::Path {
                    path: arc_path,
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 2.0,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: stroke,
                    }),
                });
            }
        }

        if fo > 0 {
            let x_start = f.x(f.view.clip.1.saturating_sub(fo));
            let x1 = f.x(f.view.clip.1);
            if x1 > x_start + 1.0 {
                let mut curve_pts = Vec::with_capacity(steps + 1);
                let mut path = PathData::new();
                for i in 0..=steps {
                    let t = i as f32 / steps as f32;
                    let gain = eval_fade_gain(1.0 - t, view.fade_out.curve);
                    let pt = Point::new(
                        x_start + (x1 - x_start) * t,
                        well.bottom() - gain * well.height,
                    );
                    if i == 0 {
                        path.move_to(pt);
                    } else {
                        path.line_to(pt);
                    }
                    curve_pts.push(pt);
                }
                let mut poly = Vec::with_capacity(curve_pts.len() + 2);
                poly.push(Point::new(x_start, well.y));
                poly.push(Point::new(x1, well.y));
                poly.extend(curve_pts.iter().rev().copied());
                self.scene().push(Command::Polygon {
                    points: poly,
                    color: curtain,
                });
                let arc_path = Arc::new(path);
                self.scene().push(Command::Path {
                    path: Arc::clone(&arc_path),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 4.5,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: glow,
                    }),
                });
                self.scene().push(Command::Path {
                    path: arc_path,
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 2.0,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: stroke,
                    }),
                });
            }
        }

        let (h_in, h_out) = clip_fade_handles(
            well,
            f.view.clip,
            f.view.viewport,
            view.fade_in,
            view.fade_out,
        );
        for handle in [h_in, h_out] {
            if f.shows(handle.x) {
                let r = FADE_HANDLE_SIZE * 0.5;
                self.scene().push(Command::Circle {
                    center: handle,
                    radius: r + 1.5,
                    color: p.shadow.with_alpha(if dark { 0.34 } else { 0.14 }),
                });
                self.scene().push(Command::Circle {
                    center: handle,
                    radius: r,
                    color: p.surface_raised,
                });
                self.scene().push(Command::Circle {
                    center: handle,
                    radius: r - 1.5,
                    color: p.accent_selection,
                });
            }
        }
    }

    fn draw_clip_gain(&mut self, f: &Frame, view: &AudioClipView, (x0, x1): (f32, f32)) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let well = f.layout.wave;
        let left = x0.max(well.x);
        let right = x1.min(well.right());
        if right <= left + 4.0 {
            return;
        }
        let gain_db = clamp_clip_gain_db(view.gain_db);
        let y = gain_db_to_y(well, gain_db).round();
        let active = gain_db.abs() > 0.05;
        let line_color = if active {
            p.accent_selection.with_alpha(0.85)
        } else {
            p.text_muted.with_alpha(0.45)
        };
        if active {
            fill(
                self,
                Rect::new(left, y - 1.0, right - left, 3.0),
                p.accent_selection.with_alpha(0.16),
            );
        }
        fill(self, Rect::new(left, y, right - left, 1.0), line_color);

        let pill_w = 50.0_f32;
        if right - left >= pill_w + 16.0 {
            let pill = Rect::new(
                (left + (right - left) * 0.5 - pill_w * 0.5).round(),
                (y - 8.0).clamp(well.y + 2.0, well.bottom() - 18.0),
                pill_w,
                16.0,
            );
            self.scene().push(Command::Shadow {
                rect: pill,
                radius: RADIUS_PILL,
                offset: Point::new(0.0, 1.0),
                blur: 4.0,
                spread: 0.0,
                color: p.shadow.with_alpha(if dark { 0.30 } else { 0.10 }),
            });
            self.scene().push(Command::Rect {
                rect: pill,
                radius: RADIUS_PILL,
                color: p.surface_panel.with_alpha(0.92),
            });
            self.scene().push(Command::Outline {
                rect: pill,
                radius: RADIUS_PILL,
                width: 1.0,
                color: line_color,
            });
            self.label(
                pill,
                &format!("{gain_db:+.1}"),
                TEXT_10.mono(),
                p.text_primary,
                Align::Center,
            );
        }
    }

    fn draw_warp_overlay(&mut self, f: &Frame, overlay: &WarpOverlay) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let well = f.layout.wave;
        let strip = Rect::new(
            well.x,
            well.y,
            well.width,
            WARP_STRIP_HEIGHT.min(well.height),
        );
        fill(
            self,
            strip,
            p.surface_panel.with_alpha(if dark { 0.64 } else { 0.72 }),
        );
        fill(
            self,
            Rect::new(strip.x, strip.bottom() - 1.0, strip.width, 1.0),
            p.border_subtle.with_alpha(0.75),
        );

        for &tick in &overlay.transients {
            let x = f.x(tick).round();
            if !f.shows(x) {
                continue;
            }
            fill(
                self,
                Rect::new(
                    x,
                    strip.bottom(),
                    1.0,
                    (well.height - strip.height).max(0.0),
                ),
                p.text_muted.with_alpha(if dark { 0.22 } else { 0.26 }),
            );
            self.scene().push(Command::Polygon {
                points: vec![
                    Point::new(x - 3.5, strip.y + 3.0),
                    Point::new(x + 3.5, strip.y + 3.0),
                    Point::new(x, strip.y + 9.0),
                ],
                color: p.text_muted.with_alpha(0.58),
            });
        }

        for marker in &overlay.markers {
            let x = f.x(marker.tick).round();
            if !f.shows(x) {
                continue;
            }
            let pin_color = if marker.selected {
                p.accent_selection
            } else {
                p.accent_playhead
            };
            let stem_h = (well.height - strip.height).max(0.0);
            // Luminous glow behind warp marker stem.
            fill(
                self,
                Rect::new(x - 1.5, strip.bottom(), 4.5, stem_h),
                pin_color.with_alpha(if marker.selected { 0.28 } else { 0.18 }),
            );
            fill(self, Rect::new(x, strip.bottom(), 1.5, stem_h), pin_color);
            let cy = strip.y + strip.height * 0.5;
            if marker.selected {
                self.scene().push(Command::Polygon {
                    points: vec![
                        Point::new(x, cy - 7.5),
                        Point::new(x + 7.5, cy),
                        Point::new(x, cy + 7.5),
                        Point::new(x - 7.5, cy),
                    ],
                    color: pin_color.with_alpha(0.28),
                });
            }
            self.scene().push(Command::Polygon {
                points: vec![
                    Point::new(x, cy - 5.5),
                    Point::new(x + 5.5, cy),
                    Point::new(x, cy + 5.5),
                    Point::new(x - 5.5, cy),
                ],
                color: pin_color,
            });
            self.scene().push(Command::Polygon {
                points: vec![
                    Point::new(x, cy - 2.2),
                    Point::new(x + 2.2, cy),
                    Point::new(x, cy + 2.2),
                    Point::new(x - 2.2, cy),
                ],
                color: p.highlight.with_alpha(0.82),
            });
        }
    }

    fn audio_clip_notice(&mut self, f: &Frame, view: &AudioClipView) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let well = f.layout.wave;
        let text = if f.view.missing {
            MISSING_TEXT
        } else {
            match view.stereo_wave {
                StereoWaveLook::Absent => NO_WAVE_TEXT,
                StereoWaveLook::Loading => {
                    let side = pixel_loader_size();
                    let seconds = self.now();
                    let at = Point::new(
                        (well.center().x - side / 2.0).round(),
                        (well.center().y - side / 2.0).round(),
                    );
                    pixel_loader_colored(self.scene(), at, seconds, p.pixel_on, p.pixel_off);
                    return;
                }
                StereoWaveLook::Mono { .. } | StereoWaveLook::Stereo { .. } => return,
            }
        };
        let width = self.text().layout(text, TEXT_12, None).width();
        let plate = Rect::new(
            (well.center().x - width / 2.0 - 12.0).round(),
            (well.center().y - 12.0).round(),
            width + 24.0,
            24.0,
        );
        self.scene().push(Command::Shadow {
            rect: plate,
            radius: RADIUS_PILL,
            offset: Point::new(0.0, 2.0),
            blur: 8.0,
            spread: 0.0,
            color: p.shadow.with_alpha(if dark { 0.34 } else { 0.10 }),
        });
        self.scene().push(Command::Rect {
            rect: plate,
            radius: RADIUS_PILL,
            color: p.surface_panel.with_alpha(0.94),
        });
        self.scene().push(Command::Outline {
            rect: plate,
            radius: RADIUS_PILL,
            width: 1.0,
            color: p.border_subtle,
        });
        self.label(plate, text, TEXT_12, p.text_muted, Align::Center);
    }

    fn audio_clip_input(
        &mut self,
        f: &Frame,
        view: &AudioClipView,
        state: &mut AudioState,
        legacy: &mut Vec<AudioAction>,
        actions: &mut Vec<AudioClipAction>,
    ) {
        let l = f.layout;
        let strokes = state.pad.run(self, WAVE, l.wave);
        let wheel = state.pad.wheel();
        let held = state.pad.modifiers();
        if wheel.x != 0.0 || wheel.y != 0.0 {
            let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
            if held.control {
                let anchor_px = self
                    .pointer()
                    .map_or(l.wave.width / 2.0, |at| (at.x - l.wave.x).max(0.0));
                let factor = WHEEL_ZOOM.powf(f64::from(wheel.y).clamp(-8.0, 8.0));
                legacy.push(AudioAction::Zoom { anchor_px, factor });
            } else {
                let line = f64::from(crate::SCROLL_LINE_PIXELS);
                let pan = f64::from(wheel.x) + f64::from(wheel.y);
                let left = f.view.viewport.px_to_tick(0.0) - pan * line / scale;
                legacy.push(AudioAction::ScrollTimeline {
                    left_ticks: left.clamp(0.0, LIMIT),
                });
            }
        }
        for stroke in strokes {
            audio_clip_stroke(f, view, state, stroke, legacy, actions);
        }
        let pointer = self.pointer().and_then(finite);
        let idle = !self.is_dragging();
        let over = pointer.filter(|at| l.wave.contains(*at) && idle);
        let hovered_zone = over.and_then(|at| {
            pick_audio_zone(
                l.wave,
                f.view.clip,
                f.view.viewport,
                view.gain_db,
                view.fade_in,
                view.fade_out,
                view.warp,
                at,
                held.alt,
            )
        });
        match state.active_zone().or(hovered_zone) {
            Some(
                AudioHitZone::Trim(_) | AudioHitZone::FadeHandle(_) | AudioHitZone::WarpPin(_),
            ) => {
                self.request_cursor(CursorIcon::ResizeHorizontal);
            }
            Some(AudioHitZone::ClipGain | AudioHitZone::FadeCurve(_)) => {
                self.request_cursor(if state.clip_drag.is_some() {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                });
            }
            Some(AudioHitZone::Transient(_)) | None => {}
        }
    }

    fn audio_tools(&mut self, f: &Frame, actions: &mut Vec<AudioAction>) {
        let l = f.layout;
        self.audio_facts(l.facts, f.view.facts);
        let roomy = |rect: Rect| rect.width >= MIN_BUTTON_PX;
        if roomy(l.fit) && self.button(FIT, l.fit, "Fit").clicked {
            actions.push(AudioAction::Fit);
        }
        let anchor_px = l.wave.width / 2.0;
        if roomy(l.zoom_out) && self.icon_button(ZOOM_OUT, l.zoom_out, Icon::Minus).clicked {
            actions.push(AudioAction::Zoom {
                anchor_px,
                factor: 1.0 / ZOOM_STEP,
            });
        }
        if roomy(l.zoom_in) && self.icon_button(ZOOM_IN, l.zoom_in, Icon::Plus).clicked {
            actions.push(AudioAction::Zoom {
                anchor_px,
                factor: ZOOM_STEP,
            });
        }
        if roomy(l.split) {
            let enabled = f.view.can_split;
            let split = self.action_button(SPLIT, l.split, "Split", ButtonKind::Primary, enabled);
            if split.clicked {
                actions.push(AudioAction::Split);
            }
        }
    }

    fn audio_facts(&mut self, line: Rect, facts: &[(String, String)]) {
        let p = self.theme().palette;
        let mut x = line.x;
        for (label, value) in facts {
            let text = self.text();
            let label_width = text.layout(label, TEXT_11, None).width();
            let value_width = text.layout(value, TEXT_12.mono(), None).width();
            let width = label_width + LABEL_GAP + value_width;
            if x + width > line.right() {
                break;
            }
            let first = Rect::new(x, line.y, label_width, line.height);
            self.label(first, label, TEXT_11, p.text_muted, Align::Start);
            let second = Rect::new(
                x + label_width + LABEL_GAP,
                line.y,
                value_width,
                line.height,
            );
            self.label(
                second,
                value,
                TEXT_12.mono(),
                p.text_secondary,
                Align::Start,
            );
            x += width + FACT_GAP;
        }
    }

    fn audio_ruler(&mut self, f: &Frame, marks: &[RulerMark]) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let l = f.layout;
        fill(self, l.ruler, p.ruler_background);
        fill(
            self,
            Rect::new(l.ruler.x, l.ruler.bottom() - 1.0, l.ruler.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 }),
        );
        self.push_clip(l.ruler);
        for mark in marks {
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
    }

    fn audio_grid(&mut self, f: &Frame, marks: &[RulerMark]) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let view = f.view;
        let well = f.layout.wave;
        let bar_col = p.grid_bar_line.with_alpha(if dark { 0.40 } else { 0.42 });
        let beat_col = p.grid_line.with_alpha(if dark { 0.20 } else { 0.24 });
        for mark in marks {
            let color = if mark.level == RulerLevel::Bar {
                bar_col
            } else {
                beat_col
            };
            let x = f.x(mark.tick).round();
            fill(self, Rect::new(x, well.y, 1.0, well.height), color);
        }
        let step = view.grid_step;
        if step > 0 && step as f64 * view.viewport.scale >= MIN_GRID_PX {
            let left = view.viewport.px_to_tick(0.0);
            let right = view.viewport.px_to_tick(f64::from(well.width));
            let first = (left / step as f64).ceil() as i64;
            let last = (right / step as f64).floor() as i64;
            let sub_col = p.grid_line.with_alpha(if dark { 0.12 } else { 0.15 });
            for index in first..=last.min(first.saturating_add(GRID_LINES)) {
                let x = f.x(index.saturating_mul(step)).round();
                fill(self, Rect::new(x, well.y, 1.0, well.height), sub_col);
            }
        }
    }

    fn audio_preview(&mut self, f: &Frame) {
        let p = self.theme().palette;
        let well = f.layout.wave;
        if let Some((start, end)) = f.view.preview {
            let (x0, x1) = (f.x(start).round(), f.x(end).round());
            let span = Rect::new(x0, well.y, (x1 - x0).max(1.0), well.height);
            fill(
                self,
                span.intersect(well),
                p.accent_selection.with_alpha(GHOST_FILL_ALPHA),
            );
            let edge = p.accent_selection.with_alpha(GHOST_BORDER_ALPHA.max(0.8));
            if f.shows(x0) {
                fill(self, Rect::new(x0, well.y, EDGE_BAR, well.height), edge);
            }
            if f.shows(x1) {
                fill(
                    self,
                    Rect::new(x1 - EDGE_BAR, well.y, EDGE_BAR, well.height),
                    edge,
                );
            }
        }
        if let Some(tick) = f.view.guide {
            let x = f.x(tick).round();
            if f.shows(x) {
                fill(self, Rect::new(x, well.y, 1.0, well.height), p.guide_line);
            }
        }
    }

    fn audio_handles(&mut self, f: &Frame, (x0, x1): (f32, f32)) {
        let p = self.theme().palette;
        let well = f.layout.wave;
        let bars = Rect::new(
            well.x,
            f.layout.ruler.y,
            well.width,
            f.layout.ruler.height + well.height,
        );
        self.push_clip(bars);
        let mid = well.y + (well.height / 2.0).floor();
        for x in [x0, x1 - EDGE_BAR].into_iter().filter(|x| f.shows(*x)) {
            fill(
                self,
                Rect::new(x, bars.y, EDGE_BAR, bars.height),
                f.view.color,
            );
        }
        for x in [x0, x1].into_iter().filter(|x| f.shows(*x)) {
            let grip = Rect::new(
                (x - GRIP_WIDTH / 2.0).round(),
                (mid - GRIP_HEIGHT / 2.0).round(),
                GRIP_WIDTH,
                GRIP_HEIGHT,
            );
            self.scene().push(Command::Rect {
                rect: grip,
                radius: RADIUS_PILL,
                color: f.view.color,
            });
            fill(
                self,
                Rect::new(
                    grip.center().x.floor(),
                    grip.y + 4.0,
                    1.0,
                    grip.height - 8.0,
                ),
                p.highlight.with_alpha(0.65),
            );
        }
        self.pop_clip();
    }

    fn audio_marks(&mut self, f: &Frame) {
        let p = self.theme().palette;
        let l = f.layout;
        let band = Rect::new(
            l.wave.x,
            l.ruler.y,
            l.wave.width,
            l.ruler.height + l.wave.height,
        );
        self.push_clip(band);
        let x = f.x(f.view.play_start).round();
        if f.shows(x) {
            fill(
                self,
                Rect::new(x, l.ruler.y, 1.0, band.height),
                p.play_start_mark.with_alpha(0.80),
            );
            let (scene, system) = self.parts();
            let glyph = system.layout(PLAY_START_GLYPH, TEXT_11, None);
            let at = Point::new(
                (x + 0.5 - glyph.width() / 2.0).round(),
                l.ruler.bottom() - glyph.height() + 1.0,
            );
            system.draw(scene, &glyph, at, p.play_start_mark);
        }
        let head = f.view.playhead.map(|tick| f.x(tick).round());
        if let Some(x) = head.filter(|x| f.shows(*x)) {
            fill(
                self,
                Rect::new(x - 2.0, l.ruler.y, 5.0, band.height),
                p.playhead_glow.with_alpha(p.playhead_glow.a * 0.55),
            );
            fill(
                self,
                Rect::new(x - 1.0, l.ruler.y, 3.0, band.height),
                p.playhead_glow,
            );
            fill(
                self,
                Rect::new(x, l.ruler.y, 1.5, band.height),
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
        }
        self.pop_clip();
    }

    fn audio_navigation(
        &mut self,
        f: &Frame,
        state: &mut AudioState,
        actions: &mut Vec<AudioAction>,
    ) {
        let l = f.layout;
        let scale = f.view.viewport.scale.max(f64::MIN_POSITIVE);
        let content_px = (f.view.content_ticks.max(0.0) * scale).min(LIMIT) as f32;
        state.horizontal.offset =
            (f.view.viewport.px_to_tick(0.0) * scale).clamp(0.0, LIMIT) as f32;
        let moved = self.scrollbar(
            HBAR,
            l.hbar,
            Axis::Horizontal,
            content_px,
            l.wave.width,
            &mut state.horizontal,
        );
        if let Some(offset) = moved.changed {
            actions.push(AudioAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }
    }
}

fn fade_length_for_x(f: &Frame, edge: ClipEdge, x: f32) -> i64 {
    let tick = f.tick_at(x).round() as i64;
    let span = f.view.clip.1.saturating_sub(f.view.clip.0).max(0);
    match edge {
        ClipEdge::Start => tick.saturating_sub(f.view.clip.0).clamp(0, span),
        ClipEdge::End => f.view.clip.1.saturating_sub(tick).clamp(0, span),
    }
}

fn audio_clip_stroke(
    f: &Frame,
    view: &AudioClipView,
    state: &mut AudioState,
    stroke: Stroke,
    legacy: &mut Vec<AudioAction>,
    actions: &mut Vec<AudioClipAction>,
) {
    let well = f.layout.wave;
    let pick = |at: Point, alt: bool| {
        pick_audio_zone(
            well,
            f.view.clip,
            f.view.viewport,
            view.gain_db,
            view.fade_in,
            view.fade_out,
            view.warp,
            at,
            alt,
        )
    };
    match stroke {
        Stroke::Tap {
            at,
            double,
            modifiers,
        } => match pick(at, modifiers.alt) {
            Some(AudioHitZone::WarpPin(id)) => {
                if double {
                    state.selected_warp = None;
                    actions.push(AudioClipAction::DeleteWarpMarker { id });
                } else {
                    state.selected_warp = Some(id);
                    actions.push(AudioClipAction::SelectWarpMarker(Some(id)));
                }
            }
            Some(AudioHitZone::Transient(tick)) if double => {
                actions.push(AudioClipAction::AddWarpMarker { tick });
            }
            Some(AudioHitZone::ClipGain) if double => {
                actions.push(AudioClipAction::SetGainDb {
                    gain_db: 0.0,
                    phase: DragPhase::End,
                });
            }
            Some(AudioHitZone::FadeCurve(edge)) if double => {
                actions.push(AudioClipAction::SetFadeCurve {
                    edge,
                    curve: 0.0,
                    phase: DragPhase::End,
                });
            }
            None if double && view.warp.is_some() && at.y <= well.y + WARP_STRIP_HEIGHT => {
                actions.push(AudioClipAction::AddWarpMarker {
                    tick: f.tick_at(at.x).round() as i64,
                });
            }
            _ => {
                state.selected_warp = None;
                legacy.push(AudioAction::SetPlayStart {
                    tick: f.tick_at(at.x),
                });
            }
        },
        Stroke::Menu { at } => {
            if let Some(AudioHitZone::WarpPin(id)) = pick(at, false) {
                state.selected_warp = None;
                actions.push(AudioClipAction::DeleteWarpMarker { id });
            }
        }
        Stroke::Begin {
            from,
            at,
            modifiers,
        } => match pick(from, modifiers.alt) {
            Some(AudioHitZone::WarpPin(id)) => {
                let origin_tick = view
                    .warp
                    .and_then(|w| w.markers.iter().find(|m| m.id == id))
                    .map_or_else(|| f.tick_at(from.x).round() as i64, |m| m.tick);
                state.selected_warp = Some(id);
                state.clip_drag = Some(ClipDrag::WarpPin { id, origin_tick });
                actions.push(AudioClipAction::MoveWarpMarker {
                    id,
                    tick: f.tick_at(at.x),
                    phase: DragPhase::Begin,
                    modifiers,
                });
            }
            Some(AudioHitZone::FadeHandle(edge)) => {
                state.clip_drag = Some(ClipDrag::Fade { edge });
                actions.push(AudioClipAction::SetFade {
                    edge,
                    length_ticks: fade_length_for_x(f, edge, at.x),
                    phase: DragPhase::Begin,
                });
            }
            Some(AudioHitZone::FadeCurve(edge)) => {
                let start_curve = match edge {
                    ClipEdge::Start => clamp_fade_curve(view.fade_in.curve),
                    ClipEdge::End => clamp_fade_curve(view.fade_out.curve),
                };
                let scale = if modifiers.shift { 400.0 } else { 100.0 };
                let curve = clamp_fade_curve(start_curve - (at.y - from.y) / scale);
                state.clip_drag = Some(ClipDrag::FadeCurve {
                    edge,
                    start_y: from.y,
                    start_curve,
                });
                actions.push(AudioClipAction::SetFadeCurve {
                    edge,
                    curve,
                    phase: DragPhase::Begin,
                });
            }
            Some(AudioHitZone::ClipGain) => {
                let start_db = clamp_clip_gain_db(view.gain_db);
                let next_db = if modifiers.shift {
                    let dy_db = (y_to_gain_db(well, at.y) - y_to_gain_db(well, from.y)) * 0.25;
                    clamp_clip_gain_db(start_db + dy_db)
                } else {
                    y_to_gain_db(well, at.y)
                };
                state.clip_drag = Some(ClipDrag::Gain {
                    start_y: from.y,
                    start_db,
                });
                actions.push(AudioClipAction::SetGainDb {
                    gain_db: next_db,
                    phase: DragPhase::Begin,
                });
            }
            Some(AudioHitZone::Trim(edge)) => {
                state.grab = Some(edge);
                state.clip_drag = Some(ClipDrag::Trim(edge));
                legacy.push(AudioAction::Trim {
                    edge,
                    phase: DragPhase::Begin,
                    tick: f.tick_at(at.x),
                    modifiers,
                });
            }
            Some(AudioHitZone::Transient(_)) | None => {}
        },
        Stroke::Update { at, modifiers, .. } => match state.clip_drag {
            Some(ClipDrag::WarpPin { id, .. }) => {
                actions.push(AudioClipAction::MoveWarpMarker {
                    id,
                    tick: f.tick_at(at.x),
                    phase: DragPhase::Update,
                    modifiers,
                });
            }
            Some(ClipDrag::Fade { edge }) => {
                actions.push(AudioClipAction::SetFade {
                    edge,
                    length_ticks: fade_length_for_x(f, edge, at.x),
                    phase: DragPhase::Update,
                });
            }
            Some(ClipDrag::FadeCurve {
                edge,
                start_y,
                start_curve,
            }) => {
                let scale = if modifiers.shift { 400.0 } else { 100.0 };
                let curve = clamp_fade_curve(start_curve - (at.y - start_y) / scale);
                actions.push(AudioClipAction::SetFadeCurve {
                    edge,
                    curve,
                    phase: DragPhase::Update,
                });
            }
            Some(ClipDrag::Gain { start_y, start_db }) => {
                let next_db = if modifiers.shift {
                    let dy_db = (y_to_gain_db(well, at.y) - y_to_gain_db(well, start_y)) * 0.25;
                    clamp_clip_gain_db(start_db + dy_db)
                } else {
                    y_to_gain_db(well, at.y)
                };
                actions.push(AudioClipAction::SetGainDb {
                    gain_db: next_db,
                    phase: DragPhase::Update,
                });
            }
            Some(ClipDrag::Trim(edge)) => {
                legacy.push(AudioAction::Trim {
                    edge,
                    phase: DragPhase::Update,
                    tick: f.tick_at(at.x),
                    modifiers,
                });
            }
            None => {}
        },
        Stroke::End { at, modifiers, .. } => {
            state.grab = None;
            match state.clip_drag.take() {
                Some(ClipDrag::WarpPin { id, .. }) => {
                    actions.push(AudioClipAction::MoveWarpMarker {
                        id,
                        tick: f.tick_at(at.x),
                        phase: DragPhase::End,
                        modifiers,
                    });
                }
                Some(ClipDrag::Fade { edge }) => {
                    actions.push(AudioClipAction::SetFade {
                        edge,
                        length_ticks: fade_length_for_x(f, edge, at.x),
                        phase: DragPhase::End,
                    });
                }
                Some(ClipDrag::FadeCurve {
                    edge,
                    start_y,
                    start_curve,
                }) => {
                    let scale = if modifiers.shift { 400.0 } else { 100.0 };
                    let curve = clamp_fade_curve(start_curve - (at.y - start_y) / scale);
                    actions.push(AudioClipAction::SetFadeCurve {
                        edge,
                        curve,
                        phase: DragPhase::End,
                    });
                }
                Some(ClipDrag::Gain { start_y, start_db }) => {
                    let next_db = if modifiers.shift {
                        let dy_db = (y_to_gain_db(well, at.y) - y_to_gain_db(well, start_y)) * 0.25;
                        clamp_clip_gain_db(start_db + dy_db)
                    } else {
                        y_to_gain_db(well, at.y)
                    };
                    actions.push(AudioClipAction::SetGainDb {
                        gain_db: next_db,
                        phase: DragPhase::End,
                    });
                }
                Some(ClipDrag::Trim(edge)) => {
                    legacy.push(AudioAction::Trim {
                        edge,
                        phase: DragPhase::End,
                        tick: f.tick_at(at.x),
                        modifiers,
                    });
                }
                None => {}
            }
        }
        Stroke::Cancel { from } => {
            state.grab = None;
            match state.clip_drag.take() {
                Some(ClipDrag::WarpPin { id, origin_tick }) => {
                    actions.push(AudioClipAction::MoveWarpMarker {
                        id,
                        tick: origin_tick as f64,
                        phase: DragPhase::Cancel,
                        modifiers: Modifiers::default(),
                    });
                }
                Some(ClipDrag::Fade { edge }) => {
                    let orig = match edge {
                        ClipEdge::Start => view.fade_in.length_ticks,
                        ClipEdge::End => view.fade_out.length_ticks,
                    };
                    actions.push(AudioClipAction::SetFade {
                        edge,
                        length_ticks: orig,
                        phase: DragPhase::Cancel,
                    });
                }
                Some(ClipDrag::FadeCurve {
                    edge, start_curve, ..
                }) => {
                    actions.push(AudioClipAction::SetFadeCurve {
                        edge,
                        curve: start_curve,
                        phase: DragPhase::Cancel,
                    });
                }
                Some(ClipDrag::Gain { start_db, .. }) => {
                    actions.push(AudioClipAction::SetGainDb {
                        gain_db: start_db,
                        phase: DragPhase::Cancel,
                    });
                }
                Some(ClipDrag::Trim(edge)) => {
                    legacy.push(AudioAction::Trim {
                        edge,
                        phase: DragPhase::Cancel,
                        tick: f.tick_at(from.x),
                        modifiers: Modifiers::default(),
                    });
                }
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::TRACK_DRUMS;
    use crate::{Button, Event, TextSystem};

    const TEST_AREA: Rect = Rect::new(0.0, 0.0, 900.0, 320.0);
    const TEST_VP: Viewport = Viewport {
        left: 0.0,
        scale: 0.1,
    };

    fn make_base<'a>(wave: &'a WaveLook, meters: &'a [MeterEntry]) -> AudioView<'a> {
        AudioView {
            facts: &[],
            wave,
            lead: &WaveLook::Absent,
            tail: &WaveLook::Absent,
            missing: false,
            clip: (1_000, 5_000),
            preview: None,
            guide: None,
            viewport: TEST_VP,
            content_ticks: 20_000.0,
            meters,
            grid_step: 240,
            play_start: 2_000,
            playhead: None,
            color: TRACK_DRUMS,
            can_split: true,
        }
    }

    #[test]
    fn fade_gain_and_clip_gain_db_mappings_roundtrip_cleanly() {
        assert_eq!(eval_fade_gain(0.0, 0.0), 0.0);
        assert_eq!(eval_fade_gain(0.5, 0.0), 0.5);
        assert_eq!(eval_fade_gain(1.0, 0.0), 1.0);
        assert!(eval_fade_gain(0.5, 0.8) > 0.75);
        assert!(eval_fade_gain(0.5, -0.8) < 0.25);
        assert_eq!(eval_fade_gain(f32::NAN, f32::NAN), 0.0);

        let well = Rect::new(0.0, 50.0, 800.0, 200.0);
        for db in [-60.0_f32, -48.0, -24.0, -6.0, 0.0, 6.0, 12.0, 24.0] {
            let y = gain_db_to_y(well, db);
            let round = y_to_gain_db(well, y);
            assert!((round - db).abs() < 1e-3, "db={db}, round={round}");
        }
        assert!((gain_db_to_linear(0.0) - 1.0).abs() < 1e-5);
        assert!((gain_db_to_linear(6.0) - 1.99526).abs() < 1e-3);
    }

    #[test]
    fn hit_testing_distinguishes_warp_pins_transients_fades_gain_and_trim_edges() {
        let well = Rect::new(0.0, 60.0, 800.0, 180.0);
        let clip = (1_000, 5_000);
        let fade_in = ClipFade {
            length_ticks: 600,
            curve: 0.0,
        };
        let fade_out = ClipFade {
            length_ticks: 800,
            curve: 0.0,
        };
        let warp = WarpOverlay {
            markers: vec![WarpMarker {
                id: 9,
                source_frame: 44_100,
                tick: 2_500,
                selected: false,
            }],
            transients: vec![3_500],
            algorithm: StretchAlgorithm::Beats,
            detected_bpm: Some(120.0),
        };
        let (h_in, h_out) = clip_fade_handles(well, clip, TEST_VP, fade_in, fade_out);
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                0.0,
                fade_in,
                fade_out,
                Some(&warp),
                h_in,
                false
            ),
            Some(AudioHitZone::FadeHandle(ClipEdge::Start))
        );
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                0.0,
                fade_in,
                fade_out,
                Some(&warp),
                h_out,
                false
            ),
            Some(AudioHitZone::FadeHandle(ClipEdge::End))
        );

        let pin_head = Point::new(well.x + 250.0, well.y + 8.0);
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                0.0,
                fade_in,
                fade_out,
                Some(&warp),
                pin_head,
                false
            ),
            Some(AudioHitZone::WarpPin(9))
        );

        let transient = Point::new(well.x + 350.0, well.y + 8.0);
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                0.0,
                fade_in,
                fade_out,
                Some(&warp),
                transient,
                false
            ),
            Some(AudioHitZone::Transient(3_500))
        );

        let gain_pt = Point::new(well.x + 300.0, gain_db_to_y(well, -6.0));
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                -6.0,
                fade_in,
                fade_out,
                Some(&warp),
                gain_pt,
                false
            ),
            Some(AudioHitZone::ClipGain)
        );

        let trim_left = Point::new(well.x + 100.0, well.center().y);
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                0.0,
                fade_in,
                fade_out,
                Some(&warp),
                trim_left,
                false
            ),
            Some(AudioHitZone::Trim(ClipEdge::Start))
        );
        let trim_right = Point::new(well.x + 500.0, well.center().y);
        assert_eq!(
            pick_audio_zone(
                well,
                clip,
                TEST_VP,
                0.0,
                fade_in,
                fade_out,
                Some(&warp),
                trim_right,
                false
            ),
            Some(AudioHitZone::Trim(ClipEdge::End))
        );
    }

    #[test]
    fn stretch_algorithm_gracefully_gates_warp_map_modes_when_absent() {
        assert!(StretchAlgorithm::Off.is_available(false));
        assert!(StretchAlgorithm::Uniform.is_available(false));
        assert!(StretchAlgorithm::RePitch.is_available(false));
        assert!(!StretchAlgorithm::Beats.is_available(false));
        assert!(!StretchAlgorithm::Monophonic.is_available(false));
        assert!(!StretchAlgorithm::Polyphonic.is_available(false));
        assert!(!StretchAlgorithm::Texture.is_available(false));
        for algo in StretchAlgorithm::ALL {
            assert!(algo.is_available(true));
        }
    }

    #[test]
    fn stereo_rms_wave_splits_into_l_r_channels_and_supports_warp_pin_lifecycle() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = AudioState::default();
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let legacy_wave = WaveLook::Absent;
        let stereo = StereoWaveLook::Stereo {
            first: 100,
            left: vec![Some(WaveSample::new(-0.8, 0.8, 0.45)); 200],
            right: vec![Some(WaveSample::new(-0.6, 0.7, 0.35)); 200],
        };
        let warp = WarpOverlay {
            markers: vec![WarpMarker {
                id: 5,
                source_frame: 22_050,
                tick: 2_500,
                selected: false,
            }],
            transients: vec![3_500],
            algorithm: StretchAlgorithm::Beats,
            detected_bpm: Some(124.0),
        };
        let view = AudioClipView {
            base: make_base(&legacy_wave, &meters),
            stereo_wave: &stereo,
            stereo_lead: &StereoWaveLook::Absent,
            stereo_tail: &StereoWaveLook::Absent,
            gain_db: -3.0,
            fade_in: ClipFade {
                length_ticks: 400,
                curve: 0.25,
            },
            fade_out: ClipFade {
                length_ticks: 400,
                curve: -0.25,
            },
            warp: Some(&warp),
            stretch_algorithm: StretchAlgorithm::Beats,
            pitch_semitones: 2.0,
            reverse: true,
        };

        // Frame 1: render stereo L/R + RMS + fades + warp markers and prime hit boxes.
        ui.begin_frame(900, 320, 0.0, &[]);
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        let scene = ui.end_frame();
        // Verify stereo split drew both channels (> 400 peak+RMS rects) + warp polygons.
        let rect_count = scene
            .commands()
            .iter()
            .filter(|c| matches!(c, Command::Rect { rect, .. } if rect.width == 1.0))
            .count();
        assert!(
            rect_count >= 800,
            "expected L+R peak & RMS columns, got {rect_count}"
        );
        assert!(scene
            .commands()
            .iter()
            .any(|c| matches!(c, Command::Polygon { .. })));

        // Drag warp marker 5 right by 40px (400 ticks).
        let wave_top = TOOLS_HEIGHT + WARP_BAR_HEIGHT + RULER_ROW;
        let pin_from = Point::new(250.0, wave_top + 8.0);
        let pin_to = Point::new(290.0, wave_top + 8.0);
        ui.begin_frame(
            900,
            320,
            0.016,
            &[
                Event::PointerMoved(pin_from),
                Event::PointerPressed {
                    at: pin_from,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();

        ui.begin_frame(900, 320, 0.032, &[Event::PointerMoved(pin_to)]);
        let moved = ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        assert!(
            moved.iter().any(|a| matches!(
                a,
                AudioClipAction::MoveWarpMarker {
                    id: 5,
                    phase: DragPhase::Begin,
                    ..
                }
            )),
            "{moved:?}"
        );

        ui.begin_frame(900, 320, 0.048, &[Event::PointerReleased { at: pin_to }]);
        let ended = ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        assert!(
            ended.iter().any(|a| matches!(
                a,
                AudioClipAction::MoveWarpMarker { id: 5, tick, phase: DragPhase::End, .. }
                    if (*tick - 2_900.0).abs() < 1.0
            )),
            "{ended:?}"
        );

        // Right-click warp pin 5 -> DeleteWarpMarker { id: 5 }.
        ui.begin_frame(
            900,
            320,
            0.064,
            &[
                Event::PointerMoved(pin_from),
                Event::ButtonPressed {
                    button: Button::Secondary,
                    at: pin_from,
                    modifiers: Modifiers::default(),
                },
                Event::ButtonReleased {
                    button: Button::Secondary,
                    at: pin_from,
                },
            ],
        );
        let deleted = ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        assert!(
            deleted.contains(&AudioClipAction::DeleteWarpMarker { id: 5 }),
            "{deleted:?}"
        );

        // Double-click transient at 3500 -> AddWarpMarker { tick: 3500 }.
        let tr = Point::new(350.0, wave_top + 8.0);
        let tap = [
            Event::PointerMoved(tr),
            Event::PointerPressed {
                at: tr,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: tr },
        ];
        ui.begin_frame(900, 320, 0.10, &tap);
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        ui.begin_frame(900, 320, 0.15, &tap);
        let added = ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        assert!(
            added.contains(&AudioClipAction::AddWarpMarker { tick: 3_500 }),
            "{added:?}"
        );
    }

    #[test]
    fn absent_warp_map_renders_graceful_disabled_state_and_allows_fade_and_gain_drags() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = AudioState::default();
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let legacy_wave = WaveLook::Absent;
        let mono = StereoWaveLook::Mono {
            first: 100,
            columns: vec![Some(WaveSample::from_peak(-0.5, 0.5)); 400],
        };
        let view = AudioClipView {
            base: make_base(&legacy_wave, &meters),
            stereo_wave: &mono,
            stereo_lead: &StereoWaveLook::Absent,
            stereo_tail: &StereoWaveLook::Absent,
            gain_db: 0.0,
            fade_in: ClipFade {
                length_ticks: 500,
                curve: 0.0,
            },
            fade_out: ClipFade::default(),
            warp: None,
            stretch_algorithm: StretchAlgorithm::Uniform,
            pitch_semitones: 0.0,
            reverse: false,
        };
        ui.begin_frame(900, 320, 0.0, &[]);
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();

        // Drag Fade-In handle from tick 1500 (x=150) to tick 2200 (x=220).
        let wave_top = TOOLS_HEIGHT + WARP_BAR_HEIGHT + RULER_ROW;
        let fade_from = Point::new(150.0, wave_top + FADE_HANDLE_Y_OFFSET);
        let fade_to = Point::new(220.0, wave_top + FADE_HANDLE_Y_OFFSET);
        ui.begin_frame(
            900,
            320,
            0.016,
            &[
                Event::PointerMoved(fade_from),
                Event::PointerPressed {
                    at: fade_from,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        ui.begin_frame(900, 320, 0.032, &[Event::PointerMoved(fade_to)]);
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        ui.begin_frame(900, 320, 0.048, &[Event::PointerReleased { at: fade_to }]);
        let fade_actions = ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        ui.end_frame();
        assert!(
            fade_actions.iter().any(|a| matches!(
                a,
                AudioClipAction::SetFade {
                    edge: ClipEdge::Start,
                    length_ticks: 1_200,
                    phase: DragPhase::End,
                }
            )),
            "{fade_actions:?}"
        );
    }

    #[test]
    fn audio_reverse_label_and_loading_loader_use_geist_and_active_theme() {
        let mut text = TextSystem::bundled();
        for s in ["Rev", "\u{25BC}"] {
            assert_eq!(text.layout(s, TEXT_10, None).missing_glyphs(), 0);
        }

        let mut ui = Ui::new(TextSystem::bundled());
        ui.set_theme(crate::theme::Theme::from_preset(
            crate::theme::ThemePreset::Night,
        ));
        let night = ui.theme().palette;
        let mut state = AudioState::default();
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let legacy_wave = WaveLook::Loading;
        let base = make_base(&legacy_wave, &meters);
        let view = AudioClipView {
            base,
            stereo_wave: &StereoWaveLook::Loading,
            stereo_lead: &StereoWaveLook::Absent,
            stereo_tail: &StereoWaveLook::Absent,
            gain_db: 0.0,
            fade_in: ClipFade::default(),
            fade_out: ClipFade::default(),
            warp: None,
            stretch_algorithm: StretchAlgorithm::Uniform,
            pitch_semitones: 0.0,
            reverse: true,
        };
        ui.begin_frame(900, 320, 0.25, &[]);
        ui.audio_clip_editor(TEST_AREA, &view, &mut state);
        let clip_scene = ui.end_frame();
        assert!(
            !clip_scene.commands().iter().any(|cmd| matches!(
                cmd,
                Command::Rect { color, .. } if *color == crate::theme::PIXEL_ON
            )),
            "Night theme audio_clip_editor loader must not emit Day PIXEL_ON"
        );
        assert!(clip_scene.commands().iter().any(|cmd| matches!(
            cmd,
            Command::Rect { rect, color, .. }
                if (rect.width - crate::theme::PIXEL_SIZE).abs() < 1e-3
                    && (color.r - night.pixel_off.r).abs() < 0.5
        )));
    }
}
