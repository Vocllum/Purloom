//! Individual device card painting helpers (Poly Synth, Ladder 24, Parallel Rack, Tilt EQ,
//! Peak EQ, Compressor) and interactive EQ band node hit/drag/wheel/double-click controller (`[B6]`).

use std::f32::consts::TAU;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, HighFreqOverlay, LineCapStyle, LineJoinStyle, PathData, Point, Rect,
    StrokeStyle,
};
use purloom_ui_core::{
    radius, type_scale, Elevation, FontRole, InputState, Palette, TextAlign, TextEngine, TypeStyle,
};
use purloom_widgets::curve::{freq_hz_to_norm, norm_to_freq_hz};
use purloom_widgets::knob::draw_knob_with_zero;
use purloom_widgets::{
    draw_eq_curve, draw_osc_display, draw_pill_button, draw_well, draw_well_crafted, EqCurveSpec,
    FilterMode, Icon, KnobSpec, KnobStyle, OscDisplaySpec, OscWave, PaintCtx, PillVariant,
    WidgetState, KNOB_START_ANGLE, KNOB_SWEEP_ANGLE,
};

use crate::device_dock::{
    card_header_right_bound, parallel_columns, DeviceCardLayout, ID_DEV_PARAM_BASE,
    ID_DEV_PRESET_BASE, ID_EQ_CURVE_BASE, ID_EQ_NODE_BASE, ID_FILTER_BASE, ID_WAVE_BASE,
};
use crate::snapshot::{
    infer_viewport_kind, ControlPhase, DeviceKindVm, DeviceParamVm, DeviceViewportKind, DeviceVm,
    StudioViewModel, V2Action,
};

pub const EQ_FREQ_MIN_HZ: f32 = 20.0;
pub const EQ_FREQ_MAX_HZ: f32 = 20_000.0;
pub const EQ_GAIN_MIN_DB: f32 = -24.0;
pub const EQ_GAIN_MAX_DB: f32 = 24.0;
pub const EQ_Q_MIN: f32 = 0.1;
pub const EQ_Q_MAX: f32 = 18.0;

const fn style_with_size(mut base: TypeStyle, size: f32) -> TypeStyle {
    base.size = size;
    base.line_height = size + 2.5;
    base
}

const MODE_LABEL_STYLES: [TypeStyle; 6] = [
    type_scale::LABEL_12,
    style_with_size(type_scale::LABEL_12, 11.0),
    type_scale::SMALL_10_5,
    type_scale::CAPTION_10,
    style_with_size(type_scale::CAPTION_10, 9.0),
    style_with_size(type_scale::CAPTION_10, 8.0),
];

const READOUT_STYLES: [TypeStyle; 8] = [
    type_scale::READOUT_11,
    style_with_size(type_scale::READOUT_11, 10.0),
    style_with_size(type_scale::READOUT_11, 9.5),
    TypeStyle {
        role: FontRole::Ui,
        tabular: true,
        ..style_with_size(type_scale::LABEL_12, 10.0)
    },
    TypeStyle {
        role: FontRole::Ui,
        tabular: true,
        ..style_with_size(type_scale::LABEL_12, 9.5)
    },
    TypeStyle {
        role: FontRole::Ui,
        tabular: true,
        ..style_with_size(type_scale::LABEL_12, 9.0)
    },
    TypeStyle {
        role: FontRole::Ui,
        tabular: true,
        ..style_with_size(type_scale::LABEL_12, 8.5)
    },
    TypeStyle {
        role: FontRole::Ui,
        tabular: true,
        ..style_with_size(type_scale::LABEL_12, 7.5)
    },
];

const KNOB_LABEL_STYLES: [TypeStyle; 5] = [
    type_scale::SMALL_10_5,
    type_scale::CAPTION_10,
    style_with_size(type_scale::SMALL_10_5, 9.5),
    style_with_size(type_scale::SMALL_10_5, 8.5),
    style_with_size(type_scale::SMALL_10_5, 7.5),
];

const PARALLEL_SUB_STYLES: [TypeStyle; 6] = [
    type_scale::CAPTION_10,
    style_with_size(type_scale::CAPTION_10, 9.5),
    style_with_size(type_scale::CAPTION_10, 9.0),
    style_with_size(type_scale::CAPTION_10, 8.5),
    style_with_size(type_scale::CAPTION_10, 8.0),
    style_with_size(type_scale::CAPTION_10, 7.5),
];

const PDC_BADGE_STYLES: [TypeStyle; 3] = [
    TypeStyle {
        role: FontRole::Mono,
        tabular: true,
        ..style_with_size(type_scale::CAPTION_10, 9.0)
    },
    TypeStyle {
        role: FontRole::Mono,
        tabular: true,
        ..style_with_size(type_scale::CAPTION_10, 8.5)
    },
    TypeStyle {
        role: FontRole::Mono,
        tabular: true,
        ..style_with_size(type_scale::CAPTION_10, 8.0)
    },
];

fn fit_text_style(
    text: &mut TextEngine,
    s: &str,
    max_w: f32,
    candidates: &[TypeStyle],
) -> TypeStyle {
    for &st in candidates {
        if text.measure(s, &st).0 <= max_w + 0.01 {
            return st;
        }
    }
    *candidates.last().unwrap_or(&type_scale::CAPTION_10)
}

pub(crate) fn fitted_mode_label_style(text: &mut TextEngine, label: &str, max_w: f32) -> TypeStyle {
    fit_text_style(text, label, max_w, &MODE_LABEL_STYLES)
}

pub(crate) fn fitted_readout_style(text: &mut TextEngine, readout: &str, max_w: f32) -> TypeStyle {
    fit_text_style(text, readout, max_w, &READOUT_STYLES)
}

pub fn clamp_eq_freq_hz(hz: f32) -> f32 {
    if hz.is_finite() {
        hz.clamp(EQ_FREQ_MIN_HZ, EQ_FREQ_MAX_HZ)
    } else {
        1_000.0
    }
}

pub fn clamp_eq_gain_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB)
    } else {
        0.0
    }
}

pub fn clamp_eq_q(q: f32) -> f32 {
    if q.is_finite() {
        q.clamp(EQ_Q_MIN, EQ_Q_MAX)
    } else {
        0.707
    }
}

pub fn eq_x_to_freq_hz(plot: Rect, x: f32) -> f32 {
    let norm = ((x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0);
    clamp_eq_freq_hz(norm_to_freq_hz(norm))
}

pub fn eq_freq_hz_to_x(plot: Rect, hz: f32) -> f32 {
    let norm = freq_hz_to_norm(clamp_eq_freq_hz(hz));
    plot.x + norm.clamp(0.0, 1.0) * plot.width
}

pub fn eq_y_to_gain_db(plot: Rect, y: f32) -> f32 {
    let norm = ((plot.bottom() - y) / plot.height.max(1.0)).clamp(0.0, 1.0);
    clamp_eq_gain_db(EQ_GAIN_MIN_DB + norm * (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB))
}

pub fn eq_gain_db_to_y(plot: Rect, db: f32) -> f32 {
    let norm = (clamp_eq_gain_db(db) - EQ_GAIN_MIN_DB) / (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB);
    plot.bottom() - norm.clamp(0.0, 1.0) * plot.height
}

fn has_real_range(p: &DeviceParamVm) -> bool {
    p.min.is_finite() && p.max.is_finite() && p.max > p.min && (p.min != 0.0 || p.max != 1.0)
}

fn param_norm_to_freq_hz(p: &DeviceParamVm) -> f32 {
    let t = p.value.clamp(0.0, 1.0);
    let hz = if has_real_range(p) {
        let raw = if p.min > 0.0 && p.max / p.min >= 10.0 {
            p.min * (p.max / p.min).powf(t)
        } else {
            p.min + (p.max - p.min) * t
        };
        if p.unit.eq_ignore_ascii_case("khz") && p.max <= 30.0 {
            raw * 1000.0
        } else {
            raw
        }
    } else {
        norm_to_freq_hz(t)
    };
    clamp_eq_freq_hz(hz)
}

fn freq_hz_to_param_norm(p: &DeviceParamVm, hz: f32) -> f32 {
    let clamped = clamp_eq_freq_hz(hz);
    if has_real_range(p) {
        let target = if p.unit.eq_ignore_ascii_case("khz") && p.max <= 30.0 {
            clamped / 1000.0
        } else {
            clamped
        };
        let t = if p.min > 0.0 && p.max / p.min >= 10.0 {
            (target.clamp(p.min, p.max) / p.min).ln() / (p.max / p.min).ln()
        } else {
            (target - p.min) / (p.max - p.min).max(1e-6)
        };
        t.clamp(0.0, 1.0)
    } else {
        freq_hz_to_norm(clamped).clamp(0.0, 1.0)
    }
}

fn param_norm_to_gain_db(p: &DeviceParamVm) -> f32 {
    let t = p.value.clamp(0.0, 1.0);
    let db = if has_real_range(p) {
        p.min + (p.max - p.min) * t
    } else {
        // Default bipolar gain span: ±24 dB for PeakEQ, ±12 dB for TiltEQ handled by caller if needed
        EQ_GAIN_MIN_DB + t * (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB)
    };
    clamp_eq_gain_db(db)
}

fn gain_db_to_param_norm(p: &DeviceParamVm, db: f32) -> f32 {
    let clamped = clamp_eq_gain_db(db);
    if has_real_range(p) {
        ((clamped.clamp(p.min, p.max) - p.min) / (p.max - p.min).max(1e-6)).clamp(0.0, 1.0)
    } else {
        ((clamped - EQ_GAIN_MIN_DB) / (EQ_GAIN_MAX_DB - EQ_GAIN_MIN_DB)).clamp(0.0, 1.0)
    }
}

fn param_norm_to_q(p: &DeviceParamVm) -> f32 {
    let t = p.value.clamp(0.0, 1.0);
    let q = if has_real_range(p) && p.min > 0.0 {
        p.min * (p.max / p.min).powf(t)
    } else {
        EQ_Q_MIN * (EQ_Q_MAX / EQ_Q_MIN).powf(t)
    };
    clamp_eq_q(q)
}

fn q_to_param_norm(p: &DeviceParamVm, q: f32) -> f32 {
    let clamped = clamp_eq_q(q);
    if has_real_range(p) && p.min > 0.0 && p.max > p.min {
        ((clamped.clamp(p.min, p.max) / p.min).ln() / (p.max / p.min).ln()).clamp(0.0, 1.0)
    } else {
        ((clamped / EQ_Q_MIN).ln() / (EQ_Q_MAX / EQ_Q_MIN).ln()).clamp(0.0, 1.0)
    }
}

/// Identifies the parameter indices of a single EQ band inside a `DeviceVm`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EqBandTarget {
    pub freq_idx: Option<usize>,
    pub gain_idx: Option<usize>,
    pub q_idx: Option<usize>,
}

impl EqBandTarget {
    pub fn resolve(dev: &DeviceVm) -> Option<Self> {
        let is_eq = matches!(
            dev.kind,
            DeviceKindVm::Ladder24 | DeviceKindVm::TiltEq | DeviceKindVm::PeakEq
        ) || matches!(
            &dev.kind,
            DeviceKindVm::Generic { suite_id, .. }
                if suite_id.contains("peak-eq") || suite_id.contains("lowpass")
        );
        if !is_eq || dev.params.is_empty() {
            return None;
        }
        let freq_idx = dev
            .params
            .iter()
            .position(|p| {
                let k = p.key.to_ascii_lowercase();
                k.contains("freq") || k.contains("cutoff")
            })
            .or(match dev.kind {
                DeviceKindVm::TiltEq => (dev.params.len() > 1).then_some(1),
                _ => Some(0),
            });
        let gain_idx = dev.params.iter().position(|p| {
            let k = p.key.to_ascii_lowercase();
            k.contains("gain") || k.contains("tilt")
        });
        let q_idx = dev
            .params
            .iter()
            .position(|p| {
                let k = p.key.to_ascii_lowercase();
                k == "q" || k.ends_with(".q") || k.contains("reso") || k.contains("res")
            })
            .or_else(|| {
                if dev.kind == DeviceKindVm::Ladder24 && dev.params.len() > 1 {
                    Some(1)
                } else {
                    None
                }
            });
        Some(Self {
            freq_idx,
            gain_idx,
            q_idx,
        })
    }
}

/// Returns the tailored `I1 Well` viewport rectangle for `card_r` and `kind`.
pub fn device_viewport_rect(card_r: Rect, kind: &DeviceKindVm) -> Option<Rect> {
    match kind {
        DeviceKindVm::Ladder24 | DeviceKindVm::TiltEq => {
            if card_r.width < 24.0 || card_r.height < 48.0 {
                return None;
            }
            let mode_y = card_r.y + card_r.height * 0.52;
            let max_h = (mode_y - (card_r.y + 30.0) - 4.0).max(0.0);
            let disp_h = (card_r.height * 0.36).clamp(24.0, 96.0).min(max_h);
            let w = (card_r.width - 16.0).max(0.0);
            if disp_h < 14.0 || w < 8.0 {
                return None;
            }
            Some(Rect::new(card_r.x + 8.0, card_r.y + 30.0, w, disp_h))
        }
        DeviceKindVm::PolySynth | DeviceKindVm::ParallelRack => None,
        _ => {
            if card_r.height < 110.0 || card_r.width < 32.0 {
                return None;
            }
            let pad = if card_r.width < 48.0 { 4.0 } else { 8.0 };
            let well_w = (card_r.width - pad * 2.0).max(0.0);
            if well_w < 8.0 {
                return None;
            }
            let well_h = if card_r.height >= 210.0 {
                (card_r.height * 0.30).clamp(64.0, 82.0)
            } else if card_r.height >= 165.0 {
                (card_r.height * 0.28).clamp(48.0, 64.0)
            } else {
                36.0
            };
            Some(Rect::new(card_r.x + pad, card_r.y + 30.0, well_w, well_h))
        }
    }
}

/// Returns the shared EQ curve display rectangle for `card_r` and `kind`.
pub fn eq_display_rect(card_r: Rect, kind: &DeviceKindVm) -> Option<Rect> {
    match kind {
        DeviceKindVm::Ladder24 | DeviceKindVm::TiltEq | DeviceKindVm::PeakEq => {
            device_viewport_rect(card_r, kind)
        }
        DeviceKindVm::Generic { suite_id, .. }
            if (suite_id.contains("peak-eq") || suite_id.contains("lowpass")) =>
        {
            device_viewport_rect(card_r, kind)
        }
        _ => None,
    }
}

/// Returns the plot sub-rectangle inside `disp_r`, matching `purloom_widgets::draw_eq_curve`.
pub fn eq_plot_rect(disp_r: Rect, has_header_readout: bool, show_freq_grid: bool) -> Rect {
    let pad_top = if has_header_readout { 18.0 } else { 8.0 };
    let pad_bot = if show_freq_grid { 15.0 } else { 6.0 };
    Rect::new(
        disp_r.x + 2.0,
        disp_r.y + pad_top,
        (disp_r.width - 4.0).max(4.0),
        (disp_r.height - pad_top - pad_bot).max(8.0),
    )
}

fn eq_header_and_grid_flags(kind: &DeviceKindVm) -> (bool, bool) {
    match kind {
        DeviceKindVm::Ladder24 => (true, true),
        DeviceKindVm::TiltEq => (true, false),
        _ => (false, false),
    }
}

/// Computes the screen-space EQ band node center for `dev` inside `disp_r`.
pub fn eq_node_center_for_device(dev: &DeviceVm, disp_r: Rect) -> Point {
    let (has_hdr, show_grid) = eq_header_and_grid_flags(&dev.kind);
    let plot = eq_plot_rect(disp_r, has_hdr, show_grid);
    let Some(target) = EqBandTarget::resolve(dev) else {
        return plot.center();
    };
    let freq_hz = target
        .freq_idx
        .and_then(|i| dev.params.get(i))
        .map_or(1_000.0, param_norm_to_freq_hz);
    let freq_norm = freq_hz_to_norm(freq_hz).clamp(0.0, 1.0);
    let nx = plot.x + freq_norm * plot.width;

    if let Some(gi) = target.gain_idx {
        if let Some(gp) = dev.params.get(gi) {
            if dev.kind == DeviceKindVm::TiltEq {
                // Tilt pivot stays at 0 dB (tilt_db = 0 at cutoff)
                let t = (12.0 - 0.0_f32) / 36.0;
                return Point::new(nx, plot.y + t * plot.height);
            }
            let db = param_norm_to_gain_db(gp);
            return Point::new(nx, eq_gain_db_to_y(plot, db));
        }
    }

    // Filter mode response at cutoff (matches purloom_widgets::curve::filter_response_db)
    let reso = target
        .q_idx
        .and_then(|i| dev.params.get(i))
        .map_or(0.2, |p| p.value.clamp(0.0, 1.0));
    let q = 0.707 + reso * 6.5;
    let db = match dev.filter_mode {
        FilterMode::LowPass12 | FilterMode::LowPass24 => (20.0 * q.log10()).clamp(-26.0, 14.0),
        FilterMode::HighPass => (20.0 * q.log10()).clamp(-26.0, 14.0),
        FilterMode::BandPass => (20.0 * (q / q.max(0.8)).log10() + reso * 6.0).clamp(-26.0, 14.0),
        FilterMode::Tilt => 0.0,
    };
    let t = (12.0 - db.clamp(-24.0, 12.0)) / 36.0;
    Point::new(nx, plot.y + t * plot.height)
}

fn format_eq_param_readout(p: &DeviceParamVm, norm: f32) -> String {
    let t = norm.clamp(0.0, 1.0);
    let k = p.key.to_ascii_lowercase();
    let u = p.unit.trim().to_ascii_lowercase();
    if k.contains("freq") || k.contains("cutoff") || u == "hz" || u == "khz" {
        let mut copy = p.clone();
        copy.value = t;
        let hz = param_norm_to_freq_hz(&copy);
        if hz >= 1000.0 {
            format!("{:.2} kHz", hz / 1000.0)
        } else {
            format!("{hz:.0} Hz")
        }
    } else if k.contains("gain") || k.contains("tilt") || u == "db" {
        let mut copy = p.clone();
        copy.value = t;
        let db = if has_real_range(p) {
            (p.min + (p.max - p.min) * t).clamp(EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB)
        } else {
            param_norm_to_gain_db(&copy)
        };
        if p.bipolar || db > 0.05 {
            format!("{db:+.1} dB")
        } else {
            format!("{db:.1} dB")
        }
    } else if k == "q" || k.ends_with(".q") {
        let mut copy = p.clone();
        copy.value = t;
        let q = param_norm_to_q(&copy);
        format!("{q:.2}")
    } else {
        format!("{:.0}%", t * 100.0)
    }
}

fn refresh_eq_subtitle(dev: &mut DeviceVm, target: EqBandTarget) {
    let freq_str = target
        .freq_idx
        .and_then(|i| dev.params.get(i))
        .map(|p| p.readout.clone());
    let second_str = if let Some(gi) = target.gain_idx {
        dev.params.get(gi).map(|p| p.readout.clone())
    } else {
        target
            .q_idx
            .and_then(|i| dev.params.get(i))
            .map(|p| format!("Q {}", p.readout))
    };
    match (freq_str, second_str) {
        (Some(f), Some(s)) => dev.subtitle = format!("{f} · {s}"),
        (Some(f), None) => dev.subtitle = f,
        _ => {}
    }
}

/// Active drag session for an EQ curve band node (`[B6]`).
#[derive(Clone, Debug, PartialEq)]
pub struct EqDragSession {
    pub device_id: u64,
    pub band_index: usize,
    pub plot_rect: Rect,
    pub start_freq_norm: Option<f32>,
    pub start_gain_norm: Option<f32>,
    pub start_q_norm: Option<f32>,
    pub start_subtitle: String,
    pub last_pos: Point,
}

/// Self-contained interactive state for EQ band node hit/drag/wheel/double-click (`[B6]`).
#[derive(Clone, Debug, Default)]
pub struct EqCurveInteractiveState {
    pub hovered_band: Option<(u64, usize)>,
    pub dragging: Option<EqDragSession>,
}

impl EqCurveInteractiveState {
    pub fn hit_test_band(card: &DeviceCardLayout, pos: Point) -> Option<usize> {
        for &(band_idx, nr) in &card.eq_node_rects {
            if nr.inflate(4.0).contains(pos) {
                return Some(band_idx);
            }
        }
        if card.eq_curve_rect.is_some_and(|r| r.contains(pos)) {
            return Some(0);
        }
        None
    }

    pub fn begin_drag(
        &mut self,
        card: &DeviceCardLayout,
        dev: &DeviceVm,
        pos: Point,
    ) -> Option<EqDragSession> {
        let eq_r = card.eq_curve_rect?;
        let band_index = Self::hit_test_band(card, pos)?;
        let (has_hdr, show_grid) = eq_header_and_grid_flags(&dev.kind);
        let plot_rect = eq_plot_rect(eq_r, has_hdr, show_grid);
        let target = EqBandTarget::resolve(dev)?;
        let session = EqDragSession {
            device_id: dev.id,
            band_index,
            plot_rect,
            start_freq_norm: target
                .freq_idx
                .and_then(|i| dev.params.get(i))
                .map(|p| p.value),
            start_gain_norm: target
                .gain_idx
                .and_then(|i| dev.params.get(i))
                .map(|p| p.value),
            start_q_norm: target
                .q_idx
                .and_then(|i| dev.params.get(i))
                .map(|p| p.value),
            start_subtitle: dev.subtitle.clone(),
            last_pos: pos,
        };
        self.dragging = Some(session.clone());
        Some(session)
    }

    pub fn update_drag(&mut self, dev: &mut DeviceVm, pos: Point, fine: bool) -> Vec<V2Action> {
        let Some(sess) = self.dragging.as_mut() else {
            return Vec::new();
        };
        if sess.device_id != dev.id {
            return Vec::new();
        }
        let prev = sess.last_pos;
        sess.last_pos = pos;
        apply_eq_band_drag(
            dev,
            sess.plot_rect,
            pos,
            fine,
            Some(prev),
            ControlPhase::Update,
        )
    }

    pub fn end_drag(&mut self, dev: &DeviceVm) -> Vec<V2Action> {
        let Some(sess) = self.dragging.take() else {
            return Vec::new();
        };
        if sess.device_id != dev.id {
            return Vec::new();
        }
        let Some(target) = EqBandTarget::resolve(dev) else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        for idx in [target.freq_idx, target.gain_idx, target.q_idx]
            .into_iter()
            .flatten()
        {
            if let Some(p) = dev.params.get(idx) {
                actions.push(V2Action::SetDeviceParam {
                    device_id: dev.id,
                    param_id: p.id,
                    param_key: p.key.clone(),
                    value: p.value.clamp(0.0, 1.0),
                    phase: ControlPhase::End,
                });
            }
        }
        actions
    }

    pub fn cancel_drag(&mut self, dev: &mut DeviceVm) -> Vec<V2Action> {
        let Some(sess) = self.dragging.take() else {
            return Vec::new();
        };
        if sess.device_id != dev.id {
            return Vec::new();
        }
        let Some(target) = EqBandTarget::resolve(dev) else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        for (idx_opt, start_opt) in [
            (target.freq_idx, sess.start_freq_norm),
            (target.gain_idx, sess.start_gain_norm),
            (target.q_idx, sess.start_q_norm),
        ] {
            if let (Some(idx), Some(val)) = (idx_opt, start_opt) {
                if let Some(p) = dev.params.get_mut(idx) {
                    p.value = val.clamp(0.0, 1.0);
                    p.readout = format_eq_param_readout(p, p.value);
                    actions.push(V2Action::SetDeviceParam {
                        device_id: dev.id,
                        param_id: p.id,
                        param_key: p.key.clone(),
                        value: p.value,
                        phase: ControlPhase::Update,
                    });
                }
            }
        }
        dev.subtitle = sess.start_subtitle;
        actions
    }
}

/// Applies pointer drag (`pos`, optional `prev_pos` for Shift fine mode) to an EQ band's
/// frequency (`20..20kHz`) and gain (`±24 dB`) or Q/resonance (`0.1..18`), emitting `SetDeviceParam`.
pub fn apply_eq_band_drag(
    dev: &mut DeviceVm,
    plot: Rect,
    pos: Point,
    fine: bool,
    prev_pos: Option<Point>,
    phase: ControlPhase,
) -> Vec<V2Action> {
    let Some(target) = EqBandTarget::resolve(dev) else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    let eff_pos = if fine {
        if let Some(prev) = prev_pos {
            Point::new(
                prev.x + (pos.x - prev.x) * 0.15,
                prev.y + (pos.y - prev.y) * 0.15,
            )
        } else {
            pos
        }
    } else {
        pos
    };

    if let Some(fi) = target
        .freq_idx
        .filter(|_| prev_pos.is_none_or(|prev| prev.x != pos.x))
    {
        if let Some(p) = dev.params.get_mut(fi) {
            let hz = if let (true, Some(prev)) = (fine, prev_pos) {
                let cur_x = eq_freq_hz_to_x(plot, param_norm_to_freq_hz(p));
                let dx = eff_pos.x - prev.x;
                eq_x_to_freq_hz(plot, cur_x + dx)
            } else {
                eq_x_to_freq_hz(plot, eff_pos.x)
            };
            let norm = freq_hz_to_param_norm(p, hz);
            p.value = norm;
            p.readout = format_eq_param_readout(p, norm);
            actions.push(V2Action::SetDeviceParam {
                device_id: dev.id,
                param_id: p.id,
                param_key: p.key.clone(),
                value: norm,
                phase,
            });
        }
    }

    let moved_y = prev_pos.is_none_or(|prev| prev.y != pos.y);
    if let Some(gi) = target.gain_idx.filter(|_| moved_y) {
        if let Some(p) = dev.params.get_mut(gi) {
            let db = if let (true, Some(prev)) = (fine, prev_pos) {
                let cur_y = eq_gain_db_to_y(plot, param_norm_to_gain_db(p));
                let dy = eff_pos.y - prev.y;
                eq_y_to_gain_db(plot, cur_y + dy)
            } else {
                eq_y_to_gain_db(plot, eff_pos.y)
            };
            let norm = gain_db_to_param_norm(p, db);
            p.value = norm;
            p.readout = format_eq_param_readout(p, norm);
            actions.push(V2Action::SetDeviceParam {
                device_id: dev.id,
                param_id: p.id,
                param_key: p.key.clone(),
                value: norm,
                phase,
            });
        }
    } else if let Some(qi) = target.q_idx.filter(|_| moved_y) {
        if let Some(p) = dev.params.get_mut(qi) {
            let q = if let (true, Some(prev)) = (fine, prev_pos) {
                let dy = eff_pos.y - prev.y;
                let cur_q = param_norm_to_q(p);
                clamp_eq_q(cur_q * 2.0_f32.powf(-dy / 36.0))
            } else {
                let t = ((plot.bottom() - eff_pos.y) / plot.height.max(1.0)).clamp(0.0, 1.0);
                clamp_eq_q(EQ_Q_MIN * (EQ_Q_MAX / EQ_Q_MIN).powf(t))
            };
            let norm = q_to_param_norm(p, q);
            p.value = norm;
            p.readout = format_eq_param_readout(p, norm);
            actions.push(V2Action::SetDeviceParam {
                device_id: dev.id,
                param_id: p.id,
                param_key: p.key.clone(),
                value: norm,
                phase,
            });
        }
    }

    refresh_eq_subtitle(dev, target);
    actions
}

/// Applies mouse-wheel scroll on an EQ band node to adjust Q (`0.1..=18.0` clamped)
/// or gain if no Q parameter exists, emitting `V2Action::SetDeviceParam`.
pub fn apply_eq_band_wheel(dev: &mut DeviceVm, wheel_y: f32, fine: bool) -> Vec<V2Action> {
    if !wheel_y.is_finite() || wheel_y.abs() <= 1e-6 {
        return Vec::new();
    }
    let Some(target) = EqBandTarget::resolve(dev) else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    let step = if fine { 0.04 } else { 0.16 } * wheel_y;

    if let Some(qi) = target.q_idx {
        if let Some(p) = dev.params.get_mut(qi) {
            let cur_q = param_norm_to_q(p);
            let next_q = clamp_eq_q(cur_q * 2.0_f32.powf(step));
            let norm = q_to_param_norm(p, next_q);
            p.value = norm;
            p.readout = format_eq_param_readout(p, norm);
            actions.push(V2Action::SetDeviceParam {
                device_id: dev.id,
                param_id: p.id,
                param_key: p.key.clone(),
                value: norm,
                phase: ControlPhase::End,
            });
        }
    } else if let Some(gi) = target.gain_idx {
        if let Some(p) = dev.params.get_mut(gi) {
            let cur_db = param_norm_to_gain_db(p);
            let db_step = if fine { 0.25 } else { 1.0 } * wheel_y;
            let next_db = clamp_eq_gain_db(cur_db + db_step);
            let norm = gain_db_to_param_norm(p, next_db);
            p.value = norm;
            p.readout = format_eq_param_readout(p, norm);
            actions.push(V2Action::SetDeviceParam {
                device_id: dev.id,
                param_id: p.id,
                param_key: p.key.clone(),
                value: norm,
                phase: ControlPhase::End,
            });
        }
    }

    refresh_eq_subtitle(dev, target);
    actions
}

/// Resets an EQ band's frequency, gain, and Q parameters to their default values.
pub fn apply_eq_band_double_click(dev: &mut DeviceVm) -> Vec<V2Action> {
    let Some(target) = EqBandTarget::resolve(dev) else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    for idx in [target.freq_idx, target.gain_idx, target.q_idx]
        .into_iter()
        .flatten()
    {
        if let Some(p) = dev.params.get_mut(idx) {
            let def = p.default.clamp(0.0, 1.0);
            p.value = def;
            p.readout = format_eq_param_readout(p, def);
            actions.push(V2Action::SetDeviceParam {
                device_id: dev.id,
                param_id: p.id,
                param_key: p.key.clone(),
                value: def,
                phase: ControlPhase::End,
            });
        }
    }
    refresh_eq_subtitle(dev, target);
    actions
}

pub fn parallel_chain_row_rects(cr: Rect, db_width: f32) -> (Rect, Rect) {
    let left_x = (cr.x + 14.0).min(cr.right());
    let max_end = (cr.right() - 5.0).max(left_x);
    let gap = 4.0;
    let avail_row = (max_end - left_x).max(0.0);
    let max_right = (avail_row * 0.50).max(0.0);
    let min_right = 16.0_f32.min(max_right);
    let sanitized_db = if db_width.is_finite() {
        db_width.max(0.0).ceil()
    } else {
        min_right
    };
    let right_w = sanitized_db.clamp(min_right, max_right);
    let right_x = (max_end - right_w).max(left_x);
    let left_w = (right_x - gap - left_x).max(0.0);
    (
        Rect::new(left_x, cr.y, left_w, cr.height),
        Rect::new(right_x, cr.y, right_w, cr.height),
    )
}

fn wave_label(w: OscWave) -> &'static str {
    match w {
        OscWave::Saw => "Saw",
        OscWave::Square => "Square",
        OscWave::Triangle => "Tri",
        OscWave::Sine => "Sine",
    }
}

fn draw_compact_mode_pill(ctx: &mut PaintCtx<'_>, rect: Rect, label: &str, state: WidgetState) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = radius::CONTROL.min(rect.height * 0.5);
    let pressed = state.pressed && !state.disabled;
    let hovered = state.hovered && !state.disabled;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let (fill, border, fg, raised) = if state.active {
        (pal.raised, pal.line, pal.ink, !pressed)
    } else if pressed {
        (pal.sheet_3, pal.line, pal.ink, false)
    } else if hovered {
        (pal.sheet_2, pal.line.with_alpha(0.6), pal.ink, false)
    } else {
        (Color::TRANSPARENT, Color::TRANSPARENT, pal.muted, false)
    };
    if fill.a > 0.001 {
        if raised && !state.disabled {
            Elevation::E1Raised.emit(rect, r, fill.with_alpha(fill.a * alpha_mul), pal, ctx.cmds);
            if border.a > 0.001 {
                ctx.cmds.push(Command::Outline {
                    rect,
                    radius: r,
                    width: 1.0,
                    color: border.with_alpha(border.a * alpha_mul),
                });
            }
        } else {
            ctx.cmds.push(Command::RoundedRect {
                rect,
                radii: [r; 4],
                fill: fill.with_alpha(fill.a * alpha_mul),
                border_width: if border.a > 0.001 { 1.0 } else { 0.0 },
                border_color: border.with_alpha(border.a * alpha_mul),
            });
        }
    }
    let pad_x = 2.0_f32.min(rect.width * 0.1);
    let inner = rect.inflate_xy(-pad_x, 0.0);
    let style = fitted_mode_label_style(ctx.text, label, inner.width);
    ctx.text.draw_label(
        label,
        &style,
        inner,
        TextAlign::Center,
        fg.with_alpha(fg.a * alpha_mul),
        ctx.cmds,
    );
}

fn bipolar_zero(p: &DeviceParamVm) -> f32 {
    if p.bipolar && has_real_range(p) && p.min < 0.0 && p.max > 0.0 {
        -p.min / (p.max - p.min)
    } else {
        0.5
    }
}

fn draw_fitted_knob(
    ctx: &mut PaintCtx<'_>,
    kr: Rect,
    p: &DeviceParamVm,
    accent: Color,
    knob_style: KnobStyle,
    state: WidgetState,
) {
    if kr.is_empty() {
        return;
    }
    let mut show_label = kr.height >= 28.0 && kr.width >= 20.0;
    let mut show_readout = kr.height >= 42.0 && kr.width >= 24.0;
    let text_w = (kr.width - 2.0).max(0.0);
    let label_fits_default =
        !show_label || ctx.text.measure(&p.label, &type_scale::SMALL_10_5).0 <= text_w + 0.01;
    let readout_fits_default =
        !show_readout || ctx.text.measure(&p.readout, &type_scale::READOUT_11).0 <= text_w + 0.01;

    if label_fits_default && readout_fits_default {
        let mut spec = KnobSpec::new(p.value, accent)
            .bipolar(p.bipolar)
            .default_value(p.default)
            .mod_range(p.mod_range)
            .style(knob_style);
        if show_label {
            spec = spec.label(&p.label);
        }
        if show_readout {
            spec = spec.readout(&p.readout);
        }
        let _ = draw_knob_with_zero(ctx, kr, &spec, state, bipolar_zero(p));
        return;
    }

    let pal = ctx.palette;
    let alpha_mul = if state.disabled { 0.45 } else { 1.0 };
    let v_pad = if kr.height >= 48.0 { 2.0 } else { 0.0 };
    let gap = if kr.height >= 54.0 { 3.0 } else { 1.5 };
    let label_h = 13.0;
    let readout_h = 13.0;
    let avail_h = (kr.height - v_pad * 2.0).max(0.0);
    let mut need_h = if show_label { label_h + gap } else { 0.0 }
        + if show_readout { readout_h + gap } else { 0.0 };
    if avail_h - need_h < 12.0 && show_label && show_readout {
        show_label = false;
        need_h = readout_h + gap;
    }
    if avail_h - need_h < 12.0 {
        show_label = false;
        show_readout = false;
    }

    let knob_top = kr.y + v_pad + if show_label { label_h + gap } else { 0.0 };
    let knob_bot = kr.bottom() - v_pad - if show_readout { readout_h + gap } else { 0.0 };
    let cap_r = Rect::new(kr.x, knob_top, kr.width, (knob_bot - knob_top).max(12.0));
    let spec = KnobSpec::new(p.value, accent)
        .bipolar(p.bipolar)
        .default_value(p.default)
        .mod_range(p.mod_range)
        .style(knob_style);
    let _ = draw_knob_with_zero(ctx, cap_r, &spec, state, bipolar_zero(p));

    if show_label {
        let lr = Rect::new(kr.x + 1.0, kr.y + v_pad, text_w, label_h);
        let style = fit_text_style(ctx.text, &p.label, text_w, &KNOB_LABEL_STYLES);
        ctx.text.draw_label(
            &p.label,
            &style,
            lr,
            TextAlign::Center,
            pal.muted.with_alpha(pal.muted.a * alpha_mul),
            ctx.cmds,
        );
    }
    if show_readout {
        let rr = Rect::new(
            kr.x + 1.0,
            kr.bottom() - v_pad - readout_h,
            text_w,
            readout_h,
        );
        let readout_c = if (state.pressed || state.hovered) && !state.disabled {
            pal.ink
        } else {
            pal.sub
        };
        let style = fitted_readout_style(ctx.text, &p.readout, text_w);
        ctx.text.draw_label(
            &p.readout,
            &style,
            rr,
            TextAlign::Center,
            readout_c.with_alpha(readout_c.a * alpha_mul),
            ctx.cmds,
        );
    }
}

fn peaking_bell_db(hz: f32, fc: f32, q: f32, gain_db: f32) -> f32 {
    if gain_db.abs() < 0.05 {
        return 0.0;
    }
    let ratio = (hz / fc.max(20.0)).max(1e-4);
    let oct = ratio.log2();
    let bw = (1.25 / q.max(0.1)).max(0.08);
    let bell = (-0.5 * (oct / bw).powi(2)).exp();
    (gain_db * bell).clamp(EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB)
}

fn paint_interactive_eq_curve(
    ctx: &mut PaintCtx<'_>,
    dev: &DeviceVm,
    disp_r: Rect,
    spec: &EqCurveSpec<'_>,
    accent: Color,
    input: &InputState,
) -> Point {
    if disp_r.is_empty() {
        return Point::new(0.0, 0.0);
    }
    let pal = ctx.palette;
    let curve_id = ID_EQ_CURVE_BASE.child(dev.id);
    let node_id = ID_EQ_NODE_BASE.child(dev.id * 16);
    let node_hovered = input.hovered() == Some(node_id) || input.hovered() == Some(curve_id);
    let node_dragging =
        input.is_dragging(node_id) || input.is_dragging(curve_id) || input.is_pressed(node_id);
    let focused = input.focus() == Some(node_id) || input.focus() == Some(curve_id);

    let is_peq_bell = dev.kind == DeviceKindVm::PeakEq
        || matches!(&dev.kind, DeviceKindVm::Generic { suite_id, .. } if suite_id.contains("peak-eq"));

    let mut node_pt = if is_peq_bell {
        let mut base_spec = EqCurveSpec::new(FilterMode::Tilt, spec.cutoff_norm, 0.0, accent);
        base_spec.tilt_db = 0.0;
        base_spec.header_readout = spec.header_readout;
        base_spec.show_freq_grid = spec.show_freq_grid;
        let base_pt = draw_eq_curve(ctx, disp_r, &base_spec, false, false);
        let plot = eq_plot_rect(disp_r, spec.header_readout.is_some(), spec.show_freq_grid);
        if let Some(target) = EqBandTarget::resolve(dev) {
            let fc = target
                .freq_idx
                .and_then(|i| dev.params.get(i))
                .map_or(1_000.0, param_norm_to_freq_hz);
            let gain_db = target
                .gain_idx
                .and_then(|i| dev.params.get(i))
                .map_or(0.0, param_norm_to_gain_db);
            let q = target
                .q_idx
                .and_then(|i| dev.params.get(i))
                .map_or(1.0, param_norm_to_q);

            ctx.cmds.push(Command::PushRoundedClip {
                rect: disp_r,
                radius: radius::CONTROL,
            });
            const SAMPLES: usize = 48;
            let zero_y = eq_gain_db_to_y(plot, 0.0);
            let mut stroke = PathData::new();
            let mut fill = PathData::new();
            for i in 0..=SAMPLES {
                let t = i as f32 / SAMPLES as f32;
                let x = plot.x + t * plot.width;
                let hz = norm_to_freq_hz(t);
                let db = peaking_bell_db(hz, fc, q, gain_db);
                let y = eq_gain_db_to_y(plot, db);
                let pt = Point::new(x, y);
                if i == 0 {
                    stroke.move_to(pt);
                    fill.move_to(Point::new(x, zero_y));
                    fill.line_to(pt);
                } else {
                    stroke.line_to(pt);
                    fill.line_to(pt);
                }
            }
            fill.line_to(Point::new(plot.right(), zero_y));
            fill.close();
            ctx.cmds.push(Command::Path {
                path: Arc::new(fill),
                fill: Some(accent.with_alpha(0.18)),
                stroke: None,
            });
            let mut st = StrokeStyle::new(1.75, accent);
            st.cap = LineCapStyle::Round;
            st.join = LineJoinStyle::Round;
            ctx.cmds.push(Command::Path {
                path: Arc::new(stroke),
                fill: None,
                stroke: Some(st),
            });

            let band_pt = Point::new(eq_freq_hz_to_x(plot, fc), eq_gain_db_to_y(plot, gain_db));
            if node_hovered || node_dragging {
                ctx.cmds.push(Command::Circle {
                    center: band_pt,
                    radius: if node_dragging { 9.0 } else { 7.5 },
                    color: accent.with_alpha(0.24),
                });
            }
            let dot_r = if node_dragging { 4.2 } else { 3.6 };
            ctx.cmds.push(Command::Circle {
                center: band_pt,
                radius: dot_r,
                color: pal.raised,
            });
            ctx.cmds.push(Command::Arc {
                center: band_pt,
                radius: dot_r,
                start: 0.0,
                sweep: TAU,
                width: 1.75,
                color: if node_dragging { pal.select } else { accent },
            });
            ctx.cmds.push(Command::PopClip);
            band_pt
        } else {
            base_pt
        }
    } else {
        draw_eq_curve(ctx, disp_r, spec, node_hovered, node_dragging)
    };

    if focused {
        ctx.cmds.push(Command::Outline {
            rect: disp_r.inflate(1.0),
            radius: radius::CONTROL + 1.0,
            width: 1.5,
            color: pal.select,
        });
    }

    if (node_hovered || node_dragging) && disp_r.width >= 60.0 {
        if let Some(target) = EqBandTarget::resolve(dev) {
            let f_txt = target
                .freq_idx
                .and_then(|i| dev.params.get(i))
                .map(|p| p.readout.clone())
                .unwrap_or_default();
            let s_txt = target
                .gain_idx
                .and_then(|i| dev.params.get(i))
                .map(|p| p.readout.clone())
                .or_else(|| {
                    target
                        .q_idx
                        .and_then(|i| dev.params.get(i))
                        .map(|p| format!("Q {}", p.readout))
                })
                .unwrap_or_default();
            let badge = if s_txt.is_empty() {
                f_txt
            } else {
                format!("{f_txt} · {s_txt}")
            };
            if !badge.is_empty() {
                let tw = ctx.text.measure(&badge, &type_scale::CAPTION_10).0;
                let bw = (tw + 8.0).min((disp_r.width - 8.0).max(0.0));
                let bx = (node_pt.x - bw * 0.5).clamp(
                    disp_r.x + 4.0,
                    (disp_r.right() - bw - 4.0).max(disp_r.x + 4.0),
                );
                let by = if node_pt.y - disp_r.y > 18.0 {
                    disp_r.y + 2.0
                } else {
                    (disp_r.bottom() - 15.0).max(disp_r.y + 2.0)
                };
                let br = Rect::new(bx, by, bw, 13.0);
                ctx.cmds.push(Command::RoundedRect {
                    rect: br,
                    radii: [radius::CHIP; 4],
                    fill: pal.raised.with_alpha(0.92),
                    border_width: 0.75,
                    border_color: pal.line,
                });
                ctx.text.draw_label(
                    &badge,
                    &type_scale::CAPTION_10,
                    br,
                    TextAlign::Center,
                    pal.ink,
                    ctx.cmds,
                );
            }
        }
    }

    node_pt.x = node_pt.x.clamp(disp_r.x, disp_r.right());
    node_pt.y = node_pt.y.clamp(disp_r.y, disp_r.bottom());
    node_pt
}

pub(crate) fn split_pdc_subtitle(subtitle: &str) -> (&str, Option<&str>) {
    if let Some(idx) = subtitle.find(" · PDC ") {
        (&subtitle[..idx], Some(&subtitle[idx + " · ".len()..]))
    } else if subtitle.starts_with("PDC ") {
        ("", Some(subtitle))
    } else {
        (subtitle, None)
    }
}

fn pdc_badge_candidates(raw: &str) -> (String, String) {
    let trimmed = raw.strip_prefix("PDC ").unwrap_or(raw).trim();
    if let Some(paren_idx) = trimmed.find(" (") {
        let smp_part = trimmed[..paren_idx].trim();
        let ms_part = trimmed[paren_idx + 2..].trim_end_matches(')').trim();
        return (format!("{smp_part} · {ms_part}"), ms_part.to_owned());
    }
    (trimmed.to_owned(), trimmed.to_owned())
}

pub(crate) fn parallel_echo_subtext(dev: &DeviceVm) -> String {
    let find_ro = |needle_a: &str, needle_b: &str, default_ro: &str| -> String {
        dev.params
            .iter()
            .find(|p| {
                let k = p.key.to_ascii_lowercase();
                let l = p.label.to_ascii_lowercase();
                k.contains(needle_a)
                    || k.contains(needle_b)
                    || l.contains(needle_a)
                    || l.contains(needle_b)
            })
            .map(|p| p.readout.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_ro.to_owned())
    };
    let time = find_ro("time", "rate", "1/8 D");
    let fdbk = find_ro("fdbk", "feedback", "34%");
    let wet = find_ro("wet", "mix", "24%");
    format!("Time {time} · Fdbk {fdbk} · Wet {wet}")
}

/// Shared well, transfer-curve plot, and vertical GR meter rectangles for `DeviceKindVm::Compressor`.
pub fn compressor_well_rects(card_r: Rect) -> Option<(Rect, Rect, Rect)> {
    let well_r = device_viewport_rect(card_r, &DeviceKindVm::Compressor)?;
    if well_r.width < 16.0 {
        return None;
    }
    let gr_w = (well_r.width * 0.14).clamp(6.0, 11.0);
    let gap = 5.0;
    let plot_w = (well_r.width - 8.0 - gr_w - gap).max(8.0);
    let plot_r = Rect::new(well_r.x + 4.0, well_r.y + 3.0, plot_w, well_r.height - 6.0);
    let gr_r = Rect::new(
        plot_r.right() + gap,
        well_r.y + 3.0,
        gr_w,
        well_r.height - 6.0,
    );
    Some((well_r, plot_r, gr_r))
}

fn compressor_transfer_out_db(in_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    let slope = 1.0 - (1.0 / ratio.max(1.0));
    let half_knee = (knee_db.max(0.0)) * 0.5;
    let delta = in_db - threshold_db;
    if half_knee <= 0.01 {
        if delta <= 0.0 {
            in_db
        } else {
            threshold_db + delta / ratio.max(1.0)
        }
    } else if delta <= -half_knee {
        in_db
    } else if delta >= half_knee {
        threshold_db + delta / ratio.max(1.0)
    } else {
        let t = delta + half_knee;
        in_db - slope * (t * t) / (2.0 * knee_db)
    }
}

fn parse_comp_gr_db(subtitle: &str) -> Option<f32> {
    let clean = split_pdc_subtitle(subtitle).0;
    let rest = clean.strip_prefix("GR ")?;
    let num = rest.strip_suffix(" dB")?.trim();
    num.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn card_knob_style(card: &DeviceCardLayout, dev: &DeviceVm) -> KnobStyle {
    let any_cramped = card
        .knob_rects
        .iter()
        .any(|(_, kr)| kr.width < 34.0 || kr.height < 48.0);
    if dev.kind == DeviceKindVm::ParallelRack
        || card.knob_rects.len() > 6
        || dev.show_all_params
        || any_cramped
    {
        KnobStyle::Mini
    } else {
        KnobStyle::Standard
    }
}

fn knob_ring_geometry(rect: Rect, style: KnobStyle) -> Option<(Point, f32, f32)> {
    if rect.is_empty() {
        return None;
    }
    let mut show_label = rect.height >= 28.0 && rect.width >= 20.0;
    let mut show_readout = rect.height >= 42.0 && rect.width >= 24.0;
    let v_pad = if rect.height >= 48.0 { 2.0 } else { 0.0 };
    let gap = if rect.height >= 54.0 { 3.0 } else { 1.5 };
    let label_h = 13.0;
    let readout_h = if style == KnobStyle::Mini && rect.height < 42.0 {
        12.0
    } else {
        13.0
    };
    let avail_h = (rect.height - v_pad * 2.0).max(0.0);
    let mut need_h = if show_label { label_h + gap } else { 0.0 }
        + if show_readout { readout_h + gap } else { 0.0 };
    if avail_h - need_h < 12.0 && show_label && show_readout {
        show_label = false;
        need_h = readout_h + gap;
    }
    if avail_h - need_h < 12.0 {
        show_label = false;
        show_readout = false;
    }
    let knob_top = rect.y + v_pad + if show_label { label_h + gap } else { 0.0 };
    let knob_bot = rect.bottom() - v_pad - if show_readout { readout_h + gap } else { 0.0 };
    let knob_area_h = (knob_bot - knob_top).max(12.0);
    let max_d = match style {
        KnobStyle::Standard => 34.0,
        KnobStyle::Mini => 20.0,
    };
    let outer_d = rect.width.min(knob_area_h).min(max_d);
    let center = Point::new(rect.center().x, knob_top + knob_area_h * 0.5);
    let arc_w = match style {
        KnobStyle::Standard => 2.25,
        KnobStyle::Mini => 1.75,
    };
    let arc_r = match style {
        KnobStyle::Standard if outer_d >= 24.0 => (outer_d * 0.5 - arc_w * 0.5 - 2.25).max(4.0),
        _ => (outer_d * 0.5 - arc_w * 0.5 - 1.2).max(4.0),
    };
    Some((center, arc_r, arc_w))
}

fn knob_angle_rad(norm: f32) -> f32 {
    KNOB_START_ANGLE + norm.clamp(0.0, 1.0) * KNOB_SWEEP_ANGLE
}

/// Emits 60 Hz high-frequency live DSP telemetry for a single device card onto [`HighFreqOverlay`]:
/// - Live log-spaced FFT spectrum curve inside EQ / Filter display wells
/// - Real Compressor Gain Reduction (`gr_db`) bar + operating-point marker
/// - Live modulator ring arcs & indicator dots on modulated knobs
#[allow(clippy::too_many_arguments, dead_code)]
pub fn emit_device_card_live_overlay(
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    spectrum_db: Option<&[f32]>,
    gr_db: Option<f32>,
    mod_live_values: &[(u64, f32)],
    track_color: Color,
    pal: &Palette,
    overlay: &mut HighFreqOverlay,
) {
    if !dev.enabled || card.rect.is_empty() {
        return;
    }
    let accent = track_color;

    // 1. Live FFT spectrum curve on EQ / Filter wells
    if let (Some(bins_db), Some(eq_r)) = (spectrum_db, eq_display_rect(card.rect, &dev.kind)) {
        if bins_db.len() >= 2 && eq_r.width >= 16.0 && eq_r.height >= 14.0 {
            let (has_hdr, show_grid) = eq_header_and_grid_flags(&dev.kind);
            let plot = eq_plot_rect(eq_r, has_hdr, show_grid);
            let mut stroke = PathData::new();
            let mut fill = PathData::new();
            let denom = (bins_db.len() - 1) as f32;
            let bot_y = eq_r.bottom() - 1.0;
            for (i, &raw_db) in bins_db.iter().enumerate() {
                let db = if raw_db.is_finite() {
                    raw_db.clamp(-72.0, 6.0)
                } else {
                    -72.0
                };
                let t = i as f32 / denom;
                let x = plot.x + t * plot.width;
                let norm_y = ((db + 72.0) / 78.0).clamp(0.0, 1.0);
                let y = bot_y - norm_y * (plot.height.max(4.0));
                let pt = Point::new(x, y);
                if i == 0 {
                    stroke.move_to(pt);
                    fill.move_to(Point::new(x, bot_y));
                    fill.line_to(pt);
                } else {
                    stroke.line_to(pt);
                    fill.line_to(pt);
                }
            }
            fill.line_to(Point::new(plot.right(), bot_y));
            fill.close();

            overlay.push_ghost(Command::PushRoundedClip {
                rect: eq_r,
                radius: radius::CONTROL,
            });
            overlay.push_ghost(Command::Path {
                path: Arc::new(fill),
                fill: Some(accent.with_alpha(0.14)),
                stroke: None,
            });
            let mut st = StrokeStyle::new(1.15, accent.with_alpha(0.75));
            st.cap = LineCapStyle::Round;
            st.join = LineJoinStyle::Round;
            overlay.push_ghost(Command::Path {
                path: Arc::new(stroke),
                fill: None,
                stroke: Some(st),
            });
            overlay.push_ghost(Command::PopClip);
        }
    }

    // 2. Live Compressor GR bar + transfer-curve operating dot
    if dev.kind == DeviceKindVm::Compressor {
        if let Some(gr) = gr_db.filter(|v| v.is_finite() && *v < -0.05) {
            if let Some((_, plot_r, gr_r)) = compressor_well_rects(card.rect) {
                let frac = ((-gr) / 24.0).clamp(0.0, 1.0);
                let bar_h = (frac * gr_r.height).clamp(2.0, gr_r.height);
                overlay.push_meter_bar(
                    Rect::new(
                        gr_r.x + 1.0,
                        gr_r.y + 1.0,
                        (gr_r.width - 2.0).max(2.0),
                        bar_h,
                    ),
                    pal.playhead,
                );
                // Live operating-point marker on transfer curve
                let thr = dev
                    .params
                    .iter()
                    .find(|p| p.key.contains("threshold"))
                    .map_or(-18.0, |p| p.min + (p.max - p.min) * p.value);
                let ratio = dev
                    .params
                    .iter()
                    .find(|p| p.key.contains("ratio"))
                    .map_or(4.0, |p| (p.min + (p.max - p.min) * p.value).max(1.0));
                let knee = dev
                    .params
                    .iter()
                    .find(|p| p.key.contains("knee"))
                    .map_or(6.0, |p| p.min + (p.max - p.min) * p.value);
                let est_in = (thr - gr * (ratio / (ratio - 1.0).max(0.1))).clamp(-48.0, 0.0);
                let out_db = compressor_transfer_out_db(est_in, thr, ratio, knee).clamp(-48.0, 0.0);
                let tx = ((est_in + 48.0) / 48.0).clamp(0.0, 1.0);
                let ty = ((out_db + 48.0) / 48.0).clamp(0.0, 1.0);
                overlay.push_ghost(Command::Circle {
                    center: Point::new(
                        plot_r.x + tx * plot_r.width,
                        plot_r.bottom() - ty * plot_r.height,
                    ),
                    radius: 2.5,
                    color: pal.playhead,
                });
            }
        }
    }

    // 3. Live modulator ring arcs on mapped knobs
    let knob_style = card_knob_style(card, dev);
    for &(pid, kr) in &card.knob_rects {
        let Some(p) = dev.params.iter().find(|p| p.id == pid) else {
            continue;
        };
        let Some(depth) = p.mod_range.filter(|d| d.abs() > 1.0e-3) else {
            continue;
        };
        let live_eff = mod_live_values
            .iter()
            .find(|&&(id, _)| id == pid)
            .map(|&(_, v)| v.clamp(0.0, 1.0))
            .unwrap_or_else(|| (p.value + depth).clamp(0.0, 1.0));
        let Some((center, arc_r, arc_w)) = knob_ring_geometry(kr, knob_style) else {
            continue;
        };
        let halo_r = arc_r + arc_w * 0.85;
        let a_base = knob_angle_rad(p.value);
        let a_live = knob_angle_rad(live_eff);
        let (a0, a1) = if a_live >= a_base {
            (a_base, a_live)
        } else {
            (a_live, a_base)
        };
        if a1 - a0 > 0.01 {
            overlay.push_ghost(Command::Arc {
                center,
                radius: halo_r,
                start: a0,
                sweep: a1 - a0,
                width: 1.75,
                color: pal.select,
            });
        }
        overlay.push_ghost(Command::Circle {
            center: Point::new(
                center.x + a_live.cos() * halo_r,
                center.y + a_live.sin() * halo_r,
            ),
            radius: 2.0,
            color: pal.select,
        });
    }
}

#[allow(dead_code)]
pub(crate) fn paint_device_card(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    vm: &StudioViewModel,
    track_color: Color,
    input: &InputState,
) {
    paint_device_card_with_overlay(ctx, card, dev, vm, track_color, input, None);
}

pub(crate) fn paint_device_card_with_overlay(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    vm: &StudioViewModel,
    track_color: Color,
    input: &InputState,
    mut overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let r = card.rect;
    let selected = vm.selected_device_id == dev.id;
    let is_light = !pal.is_dark();
    if r.width >= 32.0 && r.height >= 40.0 {
        ctx.cmds.push(Command::Shadow {
            rect: r,
            radius: radius::CARD,
            blur: 5.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.5),
            color: Color::rgb(0x00, 0x00, 0x00).with_alpha(if is_light { 0.045 } else { 0.22 }),
        });
    }
    ctx.cmds.push(Command::RoundedRect {
        rect: r,
        radii: [radius::CARD; 4],
        fill: pal.raised,
        border_width: if selected { 1.5 } else { 0.75 },
        border_color: if selected {
            pal.select
        } else {
            pal.line.with_alpha(0.68)
        },
    });
    if r.width > 16.0 {
        ctx.cmds.push(Command::Line {
            from: Point::new(r.x + radius::CARD * 0.7, r.y + 1.0),
            to: Point::new(r.right() - radius::CARD * 0.7, r.y + 1.0),
            width: 1.0,
            color: Color::rgb(0xFF, 0xFF, 0xFF).with_alpha(if is_light { 0.62 } else { 0.07 }),
        });
    }

    if r.width < 12.0 || r.height < 24.0 {
        return;
    }

    if r.height >= 42.0 && r.width >= 48.0 {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(r.x + 3.0, r.y + 8.0, 2.5, 14.0),
            radius: 1.25,
            color: if dev.enabled {
                track_color.with_alpha(0.85)
            } else {
                pal.muted.with_alpha(0.35)
            },
        });
        ctx.cmds.push(Command::Line {
            from: Point::new(r.x + 6.0, r.y + 28.0),
            to: Point::new(r.right() - 6.0, r.y + 28.0),
            width: 1.0,
            color: pal.line.with_alpha(0.38),
        });
    }

    let power = WidgetState::from_input(super::ID_DEV_BYPASS_BASE.child(dev.id), input);
    let power_color = if dev.enabled { pal.run } else { pal.muted };
    if dev.enabled || power.hovered {
        ctx.cmds.push(Command::Rect {
            rect: card.bypass_dot.inflate(1.0),
            radius: 4.0,
            color: power_color.with_alpha(if power.pressed {
                0.32
            } else if power.hovered {
                0.22
            } else {
                0.13
            }),
        });
    }
    purloom_widgets::draw_icon(Icon::Power, card.bypass_dot, power_color, ctx.cmds);
    let (clean_subtitle, pdc_tag) = split_pdc_subtitle(&dev.subtitle);
    let title_x = card.bypass_dot.right() + 4.0;
    let right_bound = card_header_right_bound(card);
    let header_right = if right_bound < r.right() {
        right_bound - 4.0
    } else {
        r.right() - 6.0
    };

    let mut title_limit_x = header_right;
    if let Some(tag) = pdc_tag.filter(|_| r.width >= 150.0) {
        let name_w = ctx.text.measure(&dev.name, &type_scale::LABEL_12).0.ceil();
        let avail_badge = header_right - (title_x + name_w + 6.0);
        if avail_badge >= 28.0 {
            let (full_b, short_b) = pdc_badge_candidates(tag);
            let mut chosen_badge: Option<(String, TypeStyle, f32)> = None;
            for cand in [full_b, short_b] {
                let st = fit_text_style(ctx.text, &cand, avail_badge - 8.0, &PDC_BADGE_STYLES);
                let tw = ctx.text.measure(&cand, &st).0.ceil();
                let bw = tw + 8.0;
                if bw <= avail_badge + 0.01 {
                    chosen_badge = Some((cand, st, bw));
                    break;
                }
            }
            if let Some((badge_txt, badge_st, bw)) = chosen_badge {
                let bx = (header_right - bw).max(title_x + name_w + 4.0);
                let br = Rect::new(bx, r.y + 8.0, bw, 15.0);
                ctx.cmds.push(Command::RoundedRect {
                    rect: br,
                    radii: [radius::CHIP; 4],
                    fill: pal.sheet_2,
                    border_width: 0.75,
                    border_color: pal.playhead.with_alpha(0.55),
                });
                ctx.text.draw_label(
                    &badge_txt,
                    &badge_st,
                    br,
                    TextAlign::Center,
                    pal.playhead,
                    ctx.cmds,
                );
                title_limit_x = (bx - 4.0).max(title_x);
            }
        }
    }

    let title_w = (title_limit_x - title_x).max(0.0);
    if title_w >= 8.0 {
        ctx.text.draw_label(
            &dev.name,
            &type_scale::LABEL_12,
            Rect::new(title_x, r.y + 5.0, title_w, 22.0),
            TextAlign::Start,
            if dev.enabled { pal.ink } else { pal.muted },
            ctx.cmds,
        );
    }
    if card.preset_rect.width > 0.0 {
        let preset_id = ID_DEV_PRESET_BASE.child(dev.id);
        let preset_hovered = input.hovered() == Some(preset_id);
        let color = if preset_hovered { pal.ink } else { pal.sub };
        let icon_r = Rect::new(
            card.preset_rect.right() - 14.0,
            card.preset_rect.center().y - 7.0,
            14.0,
            14.0,
        );
        purloom_widgets::draw_icon(Icon::Collapse, icon_r, color, ctx.cmds);
        if card.preset_rect.width >= 34.0 {
            let label_r = Rect::new(
                card.preset_rect.x,
                card.preset_rect.y,
                card.preset_rect.width - 16.0,
                card.preset_rect.height,
            );
            ctx.text.draw_label(
                &dev.preset,
                &type_scale::SMALL_10_5,
                label_r,
                TextAlign::End,
                color,
                ctx.cmds,
            );
        }
    }

    let disp_r = eq_display_rect(r, &dev.kind).unwrap_or_else(|| {
        let disp_h = (r.height * 0.36)
            .clamp(24.0, 96.0)
            .min((r.height - 34.0).max(0.0));
        Rect::new(r.x + 8.0, r.y + 30.0, (r.width - 16.0).max(0.0), disp_h)
    });
    let accent = if dev.enabled { track_color } else { pal.muted };

    if let (Some(cm), Some(cont)) = (&card.container_matrix, &dev.container) {
        paint_container_matrix_body(ctx, dev, cm, cont, accent, input);
    } else {
        match &dev.kind {
            DeviceKindVm::PolySynth => {
                paint_poly_synth_body(ctx, card, dev, clean_subtitle, disp_r, accent, input);
            }
            DeviceKindVm::Ladder24 => {
                paint_ladder_body(ctx, card, dev, clean_subtitle, disp_r, accent, input);
            }
            DeviceKindVm::ParallelRack => paint_parallel_body(ctx, r, dev),
            DeviceKindVm::TiltEq => {
                paint_tilt_body(ctx, card, dev, clean_subtitle, disp_r, accent, input);
            }
            DeviceKindVm::BasicSynth
            | DeviceKindVm::FmSynth
            | DeviceKindVm::WavetableSynth
            | DeviceKindVm::AudioRateFm
            | DeviceKindVm::ModMatrixVoice => {
                paint_osc_adsr_viewport(ctx, r, dev, accent);
            }
            DeviceKindVm::DrumMachine | DeviceKindVm::DrumKit => {
                paint_drum_pads_viewport(ctx, r, dev, accent);
            }
            DeviceKindVm::PeakEq => {
                paint_factory_eq_body(ctx, r, dev, accent, input);
            }
            DeviceKindVm::Compressor => {
                paint_compressor_body(ctx, r, dev, accent, overlay.as_deref_mut());
            }
            DeviceKindVm::Gain => {
                paint_gain_meter_viewport(ctx, r, dev, accent);
            }
            DeviceKindVm::Chorus
            | DeviceKindVm::Delay
            | DeviceKindVm::FeedbackEcho
            | DeviceKindVm::Reverb => {
                paint_time_scope_viewport(ctx, r, dev, clean_subtitle, accent);
            }
            DeviceKindVm::Generic { suite_id, category } => {
                paint_generic_body(ctx, r, dev, suite_id, category, accent, input);
            }
        }
    }

    let knob_style = card_knob_style(card, dev);
    for &(pid, kr) in &card.knob_rects {
        if let Some(p) = dev.params.iter().find(|p| p.id == pid) {
            let wid = ID_DEV_PARAM_BASE.child(pid);
            let state = WidgetState::from_input(wid, input).disabled(!dev.enabled);
            draw_fitted_knob(ctx, kr, p, accent, knob_style, state);
        }
    }

    if let Some(ov) = overlay {
        let gr_db = if dev.kind == DeviceKindVm::Compressor {
            parse_comp_gr_db(&dev.subtitle)
        } else {
            None
        };
        emit_device_card_live_overlay(card, dev, None, gr_db, &[], track_color, pal, ov);
    }
}

fn paint_compressor_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    accent: Color,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let Some((well_r, plot_r, gr_r)) = compressor_well_rects(r) else {
        return;
    };
    let pal = ctx.palette;
    draw_well_crafted(well_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    if well_r.width < 28.0 {
        return;
    }

    let find_param = |key_hint: &str, default_val: f32| -> f32 {
        dev.params
            .iter()
            .find(|p| p.key.to_ascii_lowercase().contains(key_hint))
            .map(|p| {
                if has_real_range(p) {
                    p.min + (p.max - p.min) * p.value.clamp(0.0, 1.0)
                } else {
                    default_val
                }
            })
            .unwrap_or(default_val)
    };
    let thr_db = find_param("threshold", -18.0).clamp(-48.0, 0.0);
    let ratio = find_param("ratio", 4.0).clamp(1.0, 20.0);
    let knee_db = find_param("knee", 6.0).clamp(0.0, 24.0);
    let gr_db = parse_comp_gr_db(&dev.subtitle).unwrap_or(0.0);

    ctx.cmds.push(Command::PushRoundedClip {
        rect: well_r,
        radius: radius::CONTROL,
    });

    // Subtle 1:1 unity diagonal and -24 dB crosshairs
    ctx.cmds.push(Command::Line {
        from: Point::new(plot_r.x, plot_r.bottom()),
        to: Point::new(plot_r.right(), plot_r.y),
        width: 0.75,
        color: pal.line.with_alpha(0.5),
    });
    let mid_x = plot_r.center().x;
    let mid_y = plot_r.center().y;
    ctx.cmds.push(Command::Line {
        from: Point::new(mid_x, plot_r.y),
        to: Point::new(mid_x, plot_r.bottom()),
        width: 0.65,
        color: pal.line.with_alpha(0.35),
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(plot_r.x, mid_y),
        to: Point::new(plot_r.right(), mid_y),
        width: 0.65,
        color: pal.line.with_alpha(0.35),
    });

    const SAMPLES: usize = 32;
    let mut stroke = PathData::new();
    let mut fill = PathData::new();
    for i in 0..=SAMPLES {
        let tx = i as f32 / SAMPLES as f32;
        let in_db = -48.0 + tx * 48.0;
        let out_db = compressor_transfer_out_db(in_db, thr_db, ratio, knee_db).clamp(-48.0, 0.0);
        let ty = (out_db + 48.0) / 48.0;
        let pt = Point::new(
            plot_r.x + tx * plot_r.width,
            plot_r.bottom() - ty * plot_r.height,
        );
        if i == 0 {
            stroke.move_to(pt);
            fill.move_to(Point::new(pt.x, plot_r.bottom()));
            fill.line_to(pt);
        } else {
            stroke.line_to(pt);
            fill.line_to(pt);
        }
    }
    fill.line_to(Point::new(plot_r.right(), plot_r.bottom()));
    fill.close();
    ctx.cmds.push(Command::Path {
        path: Arc::new(fill),
        fill: Some(accent.with_alpha(0.15)),
        stroke: None,
    });
    let mut st = StrokeStyle::new(1.5, accent);
    st.cap = LineCapStyle::Round;
    st.join = LineJoinStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(stroke),
        fill: None,
        stroke: Some(st),
    });

    if plot_r.width >= 56.0 {
        let gr_txt = format!("GR {gr_db:.1}");
        ctx.text.draw_label(
            &gr_txt,
            &type_scale::CAPTION_10,
            Rect::new(
                plot_r.x + 2.0,
                plot_r.y,
                (plot_r.width - 4.0).max(0.0),
                12.0,
            ),
            TextAlign::Start,
            if gr_db < -0.1 {
                pal.playhead
            } else {
                pal.muted
            },
            ctx.cmds,
        );
    }

    // GR vertical trough (always static; live bar pushed via HighFreqOverlay when available)
    ctx.cmds.push(Command::RoundedRect {
        rect: gr_r,
        radii: [2.0; 4],
        fill: pal.sheet_2,
        border_width: 0.75,
        border_color: pal.line,
    });
    if overlay.is_none() && gr_db < -0.05 {
        let frac = ((-gr_db) / 24.0).clamp(0.0, 1.0);
        let bar_h = (frac * gr_r.height).clamp(2.0, gr_r.height);
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(
                gr_r.x + 1.0,
                gr_r.y + 1.0,
                (gr_r.width - 2.0).max(2.0),
                bar_h,
            ),
            radius: 1.0,
            color: pal.playhead,
        });
    }

    ctx.cmds.push(Command::PopClip);
}

fn find_param_norm(dev: &DeviceVm, needles: &[&str], default_val: f32) -> f32 {
    for needle in needles {
        if let Some(p) = dev.params.iter().find(|p| {
            let k = p.key.to_ascii_lowercase();
            let tail = k.rsplit('.').next().unwrap_or(k.as_str());
            tail == *needle || k.contains(needle)
        }) {
            return p.value.clamp(0.0, 1.0);
        }
    }
    default_val
}

fn paint_generic_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    suite_id: &str,
    category: &str,
    accent: Color,
    input: &InputState,
) {
    let Some(well_r) = device_viewport_rect(r, &dev.kind) else {
        return;
    };
    let pal = ctx.palette;
    let clean_subtitle = split_pdc_subtitle(&dev.subtitle).0;
    let vp_kind = dev
        .surface
        .as_ref()
        .map_or_else(|| infer_viewport_kind(&dev.kind), |s| s.viewport);
    match vp_kind {
        DeviceViewportKind::FilterEq if !dev.params.is_empty() => {
            paint_factory_eq_body(ctx, r, dev, accent, input);
            return;
        }
        DeviceViewportKind::OscillatorAdsr => {
            paint_osc_adsr_viewport(ctx, r, dev, accent);
            return;
        }
        DeviceViewportKind::CompressorDynamics => {
            paint_compressor_body(ctx, r, dev, accent, None);
            return;
        }
        DeviceViewportKind::TimeScope => {
            paint_time_scope_viewport(ctx, r, dev, clean_subtitle, accent);
            return;
        }
        DeviceViewportKind::DrumPads => {
            paint_drum_pads_viewport(ctx, r, dev, accent);
            return;
        }
        DeviceViewportKind::GainMeter => {
            paint_gain_meter_viewport(ctx, r, dev, accent);
            return;
        }
        _ => {}
    }

    draw_well_crafted(well_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    if well_r.width < 28.0 {
        return;
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect: well_r,
        radius: radius::CONTROL,
    });
    let inner_w = well_r.width - 14.0;
    ctx.text.draw_label(
        category,
        &type_scale::CAPTION_10,
        Rect::new(well_r.x + 7.0, well_r.y + 4.0, inner_w * 0.55, 16.0),
        TextAlign::Start,
        if dev.enabled { pal.sub } else { pal.muted },
        ctx.cmds,
    );
    let status = if dev.enabled {
        format!("{} 参数", dev.params.len())
    } else {
        "已旁通".to_owned()
    };
    ctx.text.draw_label(
        &status,
        &type_scale::MONO_10_5,
        Rect::new(
            well_r.x + 7.0 + inner_w * 0.5,
            well_r.y + 4.0,
            inner_w * 0.5,
            16.0,
        ),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        suite_id,
        &type_scale::MONO_10_5,
        Rect::new(well_r.x + 7.0, well_r.y + 22.0, inner_w, 15.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    ctx.cmds.push(Command::PopClip);
}

fn paint_poly_synth_body(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    clean_subtitle: &str,
    disp_r: Rect,
    track_color: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    let detune = dev.params.first().map_or(0.35, |p| p.value);
    draw_osc_display(
        ctx,
        disp_r,
        &OscDisplaySpec {
            wave: dev.osc_wave,
            detune_norm: detune,
            voices: 5,
            accent: track_color,
            header_readout: (!clean_subtitle.is_empty()).then_some(clean_subtitle),
        },
    );
    let waves = [
        (OscWave::Saw, Icon::WaveSaw),
        (OscWave::Square, Icon::WaveSquare),
        (OscWave::Triangle, Icon::WaveTriangle),
        (OscWave::Sine, Icon::WaveSine),
    ];
    for (i, &(w, ic)) in waves.iter().enumerate() {
        if let Some(&(_, mr)) = card.mode_rects.get(i) {
            let wid = ID_WAVE_BASE.child(dev.id * 16 + i as u64);
            draw_pill_button(
                ctx,
                mr,
                None,
                Some(ic),
                PillVariant::Ghost,
                WidgetState::from_input(wid, input)
                    .active(dev.osc_wave == w)
                    .disabled(!dev.enabled),
            );
        }
    }
    if let Some(&(_, last_m)) = card.mode_rects.last() {
        let avail_w = (card.rect.right() - last_m.right() - 10.0).max(0.0);
        let full_lbl = format!("Osc A · {}", wave_label(dev.osc_wave));
        let short_lbl = wave_label(dev.osc_wave);
        let chosen = if ctx.text.measure(&full_lbl, &type_scale::MONO_10_5).0 <= avail_w + 0.01 {
            Some(full_lbl.as_str())
        } else if ctx.text.measure(short_lbl, &type_scale::CAPTION_10).0 <= avail_w + 0.01 {
            Some(short_lbl)
        } else {
            None
        };
        if let Some(lbl) = chosen {
            let style = if lbl == full_lbl {
                &type_scale::MONO_10_5
            } else {
                &type_scale::CAPTION_10
            };
            ctx.text.draw_label(
                lbl,
                style,
                Rect::new(last_m.right() + 4.0, last_m.y, avail_w, 20.0),
                TextAlign::End,
                pal.muted,
                ctx.cmds,
            );
        }
    }
}

fn paint_ladder_body(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    clean_subtitle: &str,
    disp_r: Rect,
    track_color: Color,
    input: &InputState,
) {
    let cutoff = dev.params.first().map_or(0.69, |p| p.value);
    let reso = dev.params.get(1).map_or(0.18, |p| p.value);
    let mut spec = EqCurveSpec::new(dev.filter_mode, cutoff, reso, track_color);
    spec.header_readout = (!clean_subtitle.is_empty()).then_some(clean_subtitle);
    let _node = paint_interactive_eq_curve(ctx, dev, disp_r, &spec, track_color, input);
    let modes = [
        (FilterMode::LowPass24, "LP 24"),
        (FilterMode::LowPass12, "LP 12"),
        (FilterMode::BandPass, "BP 12"),
        (FilterMode::HighPass, "HP 24"),
    ];
    for (i, &(fm, lbl)) in modes.iter().enumerate() {
        if let Some(&(_, mr)) = card.mode_rects.get(i) {
            let wid = ID_FILTER_BASE.child(dev.id * 16 + i as u64);
            draw_compact_mode_pill(
                ctx,
                mr,
                lbl,
                WidgetState::from_input(wid, input)
                    .active(dev.filter_mode == fm)
                    .disabled(!dev.enabled),
            );
        }
    }
}

fn paint_container_matrix_body(
    ctx: &mut PaintCtx<'_>,
    dev: &DeviceVm,
    cm: &super::ContainerMatrixLayout,
    cont: &crate::snapshot::DeviceContainerVm,
    accent: Color,
    input: &InputState,
) {
    let owner_device_id = dev.id;
    let pal = ctx.palette;
    draw_well(
        cm.well_rect,
        radius::CONTROL + 2.0,
        Some(pal.well),
        pal,
        ctx.cmds,
    );
    ctx.cmds.push(Command::PushRoundedClip {
        rect: cm.well_rect,
        radius: radius::CONTROL + 2.0,
    });

    for row in &cm.rows {
        let li = row.layer_index;
        let Some(layer) = cont.layers.get(li) else {
            continue;
        };
        let layer_cells: Vec<&super::ContainerCellLayout> =
            cm.cells.iter().filter(|c| c.layer_index == li).collect();
        if let Some((id, _)) = row.effect_menu {
            purloom_widgets::draw_select_chip(
                ctx,
                row.badge_rect,
                &layer.name,
                WidgetState::from_input(id, input),
            );
        } else {
            ctx.cmds.push(Command::RoundedRect {
                rect: row.badge_rect,
                radii: [4.0; 4],
                fill: pal.sheet_2,
                border_width: 0.75,
                border_color: pal.line,
            });
            ctx.text.draw_label(
                &layer.name,
                &type_scale::CAPTION_10.with_weight(600),
                row.badge_rect,
                TextAlign::Center,
                pal.sub,
                ctx.cmds,
            );
        }
        if let Some(empty_r) = row.empty_slot_rect {
            ctx.cmds.push(Command::RoundedRect {
                rect: empty_r,
                radii: [6.0; 4],
                fill: pal.sheet.with_alpha(0.42),
                border_width: 0.75,
                border_color: pal.line.with_alpha(0.70),
            });
            ctx.text.draw_label(
                "空层 · 直通",
                &type_scale::CAPTION_10,
                Rect::new(
                    empty_r.x + 8.0,
                    empty_r.y,
                    (empty_r.width - 16.0).max(8.0),
                    empty_r.height,
                ),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        } else {
            for (ci, cl) in layer_cells.iter().enumerate() {
                if ci > 0 {
                    let prev = layer_cells[ci - 1];
                    let ay = cl.rect.center().y;
                    ctx.cmds.push(Command::Line {
                        from: Point::new(prev.rect.right() + 1.0, ay),
                        to: Point::new(cl.rect.x - 2.0, ay),
                        width: 1.5,
                        color: accent.with_alpha(0.75),
                    });
                }
                let Some(cell_vm) = layer.cells.get(cl.stage_index) else {
                    continue;
                };
                let wid = super::ID_CONTAINER_CELL_BASE.child((owner_device_id << 24) ^ cl.node_id);
                let hovered = input.hovered() == Some(wid) || input.focus() == Some(wid);
                let fill = if !cell_vm.enabled {
                    pal.sheet_2.with_alpha(0.65)
                } else if hovered {
                    pal.raised
                } else {
                    pal.sheet
                };
                ctx.cmds.push(Command::RoundedRect {
                    rect: cl.rect,
                    radii: [6.0; 4],
                    fill,
                    border_width: if hovered { 1.25 } else { 1.0 },
                    border_color: if hovered {
                        pal.select
                    } else if cell_vm.enabled {
                        pal.line_strong
                    } else {
                        pal.line
                    },
                });
                let led_col = if !cell_vm.enabled {
                    pal.muted.with_alpha(0.45)
                } else if cell_vm.domain_badge == "INST" {
                    pal.playhead
                } else if cell_vm.domain_badge == "MOD" {
                    pal.select
                } else if cell_vm.domain_badge == "PASS" {
                    pal.muted
                } else {
                    accent
                };
                ctx.cmds.push(Command::Circle {
                    center: Point::new(cl.rect.x + 8.0, cl.rect.y + 10.0),
                    radius: 3.0,
                    color: led_col,
                });
                let txt_x = cl.rect.x + 15.0;
                let txt_w = (cl.rect.right() - txt_x - 4.0).max(10.0);
                if cl.rect.height >= 30.0 {
                    ctx.text.draw_label(
                        &cell_vm.label,
                        &type_scale::CAPTION_10.with_weight(600),
                        Rect::new(txt_x, cl.rect.y + 2.0, txt_w, 14.0),
                        TextAlign::Start,
                        if cell_vm.enabled { pal.ink } else { pal.muted },
                        ctx.cmds,
                    );
                    let readout = cell_vm.readout(dev, |candidate| {
                        ctx.text.measure(candidate, &type_scale::CAPTION_10).0 <= txt_w
                    });
                    ctx.text.draw_label(
                        &readout,
                        &type_scale::CAPTION_10,
                        Rect::new(txt_x, cl.rect.y + 15.0, txt_w, 13.0),
                        TextAlign::Start,
                        pal.muted,
                        ctx.cmds,
                    );
                } else {
                    ctx.text.draw_label(
                        &cell_vm.label,
                        &type_scale::CAPTION_10.with_weight(600),
                        Rect::new(txt_x, cl.rect.y, txt_w, cl.rect.height),
                        TextAlign::Start,
                        if cell_vm.enabled { pal.ink } else { pal.muted },
                        ctx.cmds,
                    );
                }
            }
        }

        let add_r = row.add_stage_btn;
        if let Some(last_c) = layer_cells
            .last()
            .filter(|_| !cm.pagers.iter().any(|page| page.layer == Some(li)))
        {
            let ay = add_r.center().y;
            ctx.cmds.push(Command::Line {
                from: Point::new(last_c.rect.right() + 1.0, ay),
                to: Point::new(add_r.x - 1.0, ay),
                width: 1.0,
                color: pal.line_strong,
            });
        }
        let wid = super::ID_CONTAINER_ADD_STAGE_BASE.child((owner_device_id << 8) | li as u64);
        draw_pill_button(
            ctx,
            add_r,
            None,
            Some(Icon::Plus),
            PillVariant::Neutral,
            WidgetState::from_input(wid, input),
        );

        if let Some((gid, gr)) = row.gain_knob {
            let knob_wid = super::ID_CONTAINER_LAYER_GAIN_BASE.child((owner_device_id << 24) ^ gid);
            let knob_size = gr.height.min(22.0);
            let knob_r = Rect::new(gr.x, gr.center().y - knob_size * 0.5, knob_size, knob_size);
            purloom_widgets::draw_knob(
                ctx,
                knob_r,
                &purloom_widgets::KnobSpec::new(layer.gain_norm, accent)
                    .default_value(crate::snapshot::CONTAINER_UNITY_GAIN_NORM)
                    .style(purloom_widgets::KnobStyle::Mini),
                WidgetState::from_input(knob_wid, input),
            );
            let db_lbl = crate::snapshot::format_container_layer_gain_db(layer.gain_norm);
            let txt_x = knob_r.right() + 2.0;
            let txt_w = (gr.right() - txt_x).max(8.0);
            ctx.text.draw_label(
                &db_lbl,
                &type_scale::CAPTION_10,
                Rect::new(txt_x, gr.y, txt_w, gr.height),
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
        }
    }

    for page in &cm.pagers {
        for &(id, rect, icon, target) in &page.buttons {
            draw_pill_button(
                ctx,
                rect,
                None,
                Some(icon),
                PillVariant::Neutral,
                WidgetState::from_input(id, input).disabled(target.is_none()),
            );
        }
        if !page.label_rect.is_empty() {
            ctx.text.draw_label(
                &page.label,
                &type_scale::CAPTION_10,
                page.label_rect,
                TextAlign::Center,
                pal.sub,
                ctx.cmds,
            );
        }
    }
    if !cm.add_layer_btn.is_empty() {
        let wid = super::ID_CONTAINER_ADD_LAYER_BASE.child(owner_device_id);
        draw_pill_button(
            ctx,
            cm.add_layer_btn,
            Some(if cm.voice_target.is_some() {
                "添加声部…"
            } else {
                "+ 扩展并行层"
            }),
            Some(Icon::Layers),
            PillVariant::Neutral,
            WidgetState::from_input(wid, input),
        );
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_parallel_body(ctx: &mut PaintCtx<'_>, r: Rect, dev: &DeviceVm) {
    let pal = ctx.palette;
    let (macro_x, macro_w, chains_x, chains_w) = parallel_columns(r);
    if r.y + 44.0 <= r.bottom() {
        if macro_w >= 24.0 {
            ctx.text.draw_label(
                "Macros",
                &type_scale::CAPTION_10,
                Rect::new(macro_x + 4.0, r.y + 30.0, (macro_w - 4.0).max(0.0), 14.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
        if chains_w >= 32.0 {
            ctx.text.draw_label(
                "Chains",
                &type_scale::CAPTION_10,
                Rect::new(chains_x, r.y + 30.0, chains_w, 14.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
    }
    if chains_w >= 20.0 {
        let rows = [("Stereo Echo", "0.0 dB  C"), ("Room Reverb", "-2.0 dB  C")];
        for (i, &(cname, cdb)) in rows.iter().enumerate() {
            let row_y = r.y + 48.0 + i as f32 * 26.0;
            if row_y + 22.0 > r.bottom() {
                break;
            }
            let cr = Rect::new(chains_x, row_y, chains_w, 22.0);
            draw_well(cr, radius::CHIP, None, pal, ctx.cmds);
            ctx.cmds.push(Command::Circle {
                center: Point::new(cr.x + 8.0, cr.center().y),
                radius: 3.0,
                color: pal.select,
            });
            if chains_w >= 56.0 {
                let db_w = ctx.text.measure(cdb, &type_scale::MONO_10_5).0;
                let (left_r, right_r) = parallel_chain_row_rects(cr, db_w);
                if left_r.width >= 12.0 {
                    ctx.text.draw_label(
                        cname,
                        &type_scale::SMALL_10_5,
                        left_r,
                        TextAlign::Start,
                        pal.ink,
                        ctx.cmds,
                    );
                }
                if right_r.width >= 16.0 {
                    ctx.text.draw_label(
                        cdb,
                        &type_scale::MONO_10_5,
                        right_r,
                        TextAlign::End,
                        pal.sub,
                        ctx.cmds,
                    );
                }
            }
        }
    }
    let info_y = r.y + 110.0;
    if chains_w >= 56.0 && info_y + 32.0 <= r.bottom() {
        ctx.text.draw_label(
            "In Stereo Echo",
            &type_scale::CAPTION_10,
            Rect::new(chains_x, info_y, chains_w, 14.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        let sub_txt = parallel_echo_subtext(dev);
        let sub_style = fit_text_style(ctx.text, &sub_txt, chains_w, &PARALLEL_SUB_STYLES);
        if ctx.text.measure(&sub_txt, &sub_style).0 <= chains_w + 0.01 {
            ctx.text.draw_label(
                &sub_txt,
                &sub_style,
                Rect::new(chains_x, info_y + 18.0, chains_w, 16.0),
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
        } else if let Some(split_at) = sub_txt.rfind(" · ") {
            let line1 = &sub_txt[..split_at];
            let line2 = &sub_txt[split_at + " · ".len()..];
            let s1 = fit_text_style(ctx.text, line1, chains_w, &PARALLEL_SUB_STYLES);
            let s2 = fit_text_style(ctx.text, line2, chains_w, &PARALLEL_SUB_STYLES);
            ctx.text.draw_label(
                line1,
                &s1,
                Rect::new(chains_x, info_y + 14.0, chains_w, 13.0),
                TextAlign::Start,
                pal.sub,
                ctx.cmds,
            );
            if info_y + 39.0 <= r.bottom() {
                ctx.text.draw_label(
                    line2,
                    &s2,
                    Rect::new(chains_x, info_y + 26.0, chains_w, 13.0),
                    TextAlign::Start,
                    pal.sub,
                    ctx.cmds,
                );
            }
        }
    }
}

fn paint_osc_adsr_viewport(ctx: &mut PaintCtx<'_>, r: Rect, dev: &DeviceVm, accent: Color) {
    let Some(well_r) = device_viewport_rect(r, &dev.kind) else {
        return;
    };
    if well_r.width < 110.0 || well_r.height < 44.0 {
        let detune = find_param_norm(dev, &["detune", "spread", "mod_index"], 0.25);
        draw_osc_display(
            ctx,
            well_r,
            &OscDisplaySpec {
                wave: dev.osc_wave,
                detune_norm: detune,
                voices: 3,
                accent,
                header_readout: None,
            },
        );
        return;
    }

    let pal = ctx.palette;
    draw_well_crafted(well_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    ctx.cmds.push(Command::PushRoundedClip {
        rect: well_r,
        radius: radius::CONTROL,
    });

    let split_x = well_r.x + well_r.width * 0.54;
    ctx.cmds.push(Command::Line {
        from: Point::new(split_x, well_r.y + 5.0),
        to: Point::new(split_x, well_r.bottom() - 5.0),
        width: 0.75,
        color: pal.line.with_alpha(0.5),
    });

    let osc_r = Rect::new(
        well_r.x + 6.0,
        well_r.y + 4.0,
        (split_x - well_r.x - 10.0).max(12.0),
        (well_r.height - 8.0).max(12.0),
    );
    let env_r = Rect::new(
        split_x + 5.0,
        well_r.y + 4.0,
        (well_r.right() - split_x - 10.0).max(12.0),
        (well_r.height - 8.0).max(12.0),
    );

    let mid_y = osc_r.center().y;
    ctx.cmds.push(Command::Line {
        from: Point::new(osc_r.x, mid_y),
        to: Point::new(osc_r.right(), mid_y),
        width: 0.65,
        color: pal.line.with_alpha(0.4),
    });

    let morph = find_param_norm(dev, &["morph", "cutoff", "mod_depth"], 0.4);
    let detune = find_param_norm(dev, &["detune", "spread", "resonance", "q"], 0.2);
    let mod_index = find_param_norm(dev, &["mod_index"], 0.45);
    let feedback = find_param_norm(dev, &["feedback"], 0.15);
    let ratio2 = find_param_norm(dev, &["ratio2"], 0.25);

    const SAMPLES: usize = 56;
    let eval_sample = |phase: f32, layer_shift: f32| -> f32 {
        let th = phase * TAU;
        match dev.kind {
            DeviceKindVm::WavetableSynth => {
                let fundamental = (th + layer_shift).sin();
                let odd = ((th + layer_shift) * 3.0).sin() * (0.15 + morph * 0.45);
                let high = ((th + layer_shift) * (4.0 + (morph * 4.0).round())).sin()
                    * (0.10 + morph * 0.25);
                ((fundamental + odd + high) / 1.45).clamp(-1.0, 1.0)
            }
            DeviceKindVm::FmSynth | DeviceKindVm::AudioRateFm => {
                let ratio = 1.0 + (ratio2 * 4.0).round();
                let idx = 0.4 + mod_index * 3.4;
                let mod_sig = (th * ratio + feedback * 0.85 * (th * ratio).sin()).sin();
                (th + layer_shift + idx * mod_sig).sin().clamp(-1.0, 1.0)
            }
            _ => {
                let base = match dev.osc_wave {
                    OscWave::Sine => (th + layer_shift).sin(),
                    OscWave::Triangle => {
                        1.0 - 4.0 * (((phase + layer_shift / TAU).fract() - 0.5).abs())
                    }
                    OscWave::Square => {
                        let s = (th + layer_shift).sin();
                        (s * (2.5 + morph * 6.0)).tanh()
                    }
                    OscWave::Saw => {
                        let mut sum = 0.0_f32;
                        let harm_count = 2 + (morph * 5.0).round() as usize;
                        for k in 1..=harm_count {
                            let kf = k as f32;
                            sum += ((th + layer_shift) * kf).sin() / kf;
                        }
                        (sum * 0.65).clamp(-1.0, 1.0)
                    }
                };
                let res_ring = (th * 5.0).sin() * detune * 0.18;
                (base + res_ring).clamp(-1.0, 1.0)
            }
        }
    };

    let amp = osc_r.height * 0.36;
    let draw_wave_trace =
        |cmds: &mut Vec<Command>, shift: f32, width: f32, col: Color, fill_col: Option<Color>| {
            let mut stroke = PathData::new();
            let mut fill = PathData::new();
            for i in 0..=SAMPLES {
                let t = i as f32 / SAMPLES as f32;
                let x = osc_r.x + t * osc_r.width;
                let y = mid_y - eval_sample(t * 2.0, shift) * amp;
                let pt = Point::new(x, y);
                if i == 0 {
                    stroke.move_to(pt);
                    fill.move_to(Point::new(x, mid_y));
                    fill.line_to(pt);
                } else {
                    stroke.line_to(pt);
                    fill.line_to(pt);
                }
            }
            if let Some(fc) = fill_col {
                fill.line_to(Point::new(osc_r.right(), mid_y));
                fill.close();
                cmds.push(Command::Path {
                    path: Arc::new(fill),
                    fill: Some(fc),
                    stroke: None,
                });
            }
            let mut st = StrokeStyle::new(width, col);
            st.cap = LineCapStyle::Round;
            st.join = LineJoinStyle::Round;
            cmds.push(Command::Path {
                path: Arc::new(stroke),
                fill: None,
                stroke: Some(st),
            });
        };

    let ghost_shift = 0.28 + detune * 0.75;
    draw_wave_trace(ctx.cmds, -ghost_shift, 1.0, accent.with_alpha(0.28), None);
    draw_wave_trace(ctx.cmds, ghost_shift, 1.0, accent.with_alpha(0.28), None);
    draw_wave_trace(ctx.cmds, 0.0, 1.65, accent, Some(accent.with_alpha(0.16)));

    let osc_tag = match dev.kind {
        DeviceKindVm::WavetableSynth => "WT",
        DeviceKindVm::FmSynth | DeviceKindVm::AudioRateFm => "FM",
        DeviceKindVm::ModMatrixVoice => "MOD",
        _ => "OSC",
    };
    ctx.text.draw_label(
        osc_tag,
        &type_scale::CAPTION_10,
        Rect::new(osc_r.x, osc_r.y - 1.0, 32.0, 12.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    // ADSR Envelope plot on the right half
    let a = find_param_norm(dev, &["attack"], 0.16);
    let d = find_param_norm(dev, &["decay"], 0.45);
    let s = find_param_norm(dev, &["sustain"], 0.68);
    let rel = find_param_norm(dev, &["release"], 0.42);

    let plot_top = env_r.y + 11.0;
    let plot_bot = env_r.bottom() - 2.0;
    let plot_h = (plot_bot - plot_top).max(8.0);
    let w = env_r.width;
    let p0 = Point::new(env_r.x, plot_bot);
    let p_a = Point::new(env_r.x + (0.04 + a * 0.28) * w, plot_top);
    let sus_y = plot_bot - s * plot_h;
    let p_d = Point::new(p_a.x + (0.08 + d * 0.26) * w, sus_y);
    let p_s = Point::new(env_r.x + (0.68 - rel * 0.10) * w, sus_y);
    let p_r = Point::new(
        (p_s.x + (0.10 + rel * 0.28) * w).min(env_r.right()),
        plot_bot,
    );

    let mut env_fill = PathData::new();
    env_fill.move_to(p0);
    env_fill.line_to(p_a);
    env_fill.line_to(p_d);
    env_fill.line_to(p_s);
    env_fill.line_to(p_r);
    env_fill.close();
    ctx.cmds.push(Command::Path {
        path: Arc::new(env_fill),
        fill: Some(accent.with_alpha(0.15)),
        stroke: None,
    });

    let mut env_stroke = PathData::new();
    env_stroke.move_to(p0);
    env_stroke.line_to(p_a);
    env_stroke.line_to(p_d);
    env_stroke.line_to(p_s);
    env_stroke.line_to(p_r);
    let mut est = StrokeStyle::new(1.5, accent);
    est.cap = LineCapStyle::Round;
    est.join = LineJoinStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(env_stroke),
        fill: None,
        stroke: Some(est),
    });

    for pt in [p_a, p_d, p_s] {
        ctx.cmds.push(Command::Circle {
            center: pt,
            radius: 2.3,
            color: pal.raised,
        });
        ctx.cmds.push(Command::Arc {
            center: pt,
            radius: 2.3,
            start: 0.0,
            sweep: TAU,
            width: 1.25,
            color: accent,
        });
    }

    ctx.text.draw_label(
        "ADSR",
        &type_scale::CAPTION_10,
        Rect::new(env_r.x, env_r.y - 1.0, env_r.width, 12.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    ctx.cmds.push(Command::PopClip);
}

fn paint_factory_eq_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    accent: Color,
    input: &InputState,
) {
    let Some(well_r) = eq_display_rect(r, &dev.kind) else {
        return;
    };
    let cutoff = dev
        .params
        .iter()
        .find(|p| p.key.contains("freq") || p.key.contains("cutoff"))
        .or_else(|| dev.params.first())
        .map_or(0.55, |p| p.value);
    let reso = dev
        .params
        .iter()
        .find(|p| p.key.contains("q") || p.key.contains("res"))
        .or_else(|| dev.params.get(1))
        .map_or(0.25, |p| p.value);
    let mut spec = EqCurveSpec::new(dev.filter_mode, cutoff, reso, accent);
    spec.show_freq_grid = well_r.height >= 52.0 && well_r.width >= 96.0;
    let _node = paint_interactive_eq_curve(ctx, dev, well_r, &spec, accent, input);
}

fn paint_time_scope_viewport(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    clean_subtitle: &str,
    accent: Color,
) {
    let Some(well_r) = device_viewport_rect(r, &dev.kind) else {
        return;
    };
    let pal = ctx.palette;
    draw_well_crafted(well_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    if well_r.width < 28.0 {
        return;
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect: well_r,
        radius: radius::CONTROL,
    });

    let plot = Rect::new(
        well_r.x + 6.0,
        well_r.y + 14.0,
        (well_r.width - 12.0).max(8.0),
        (well_r.height - 19.0).max(8.0),
    );

    match dev.kind {
        DeviceKindVm::Chorus => {
            let rate = find_param_norm(dev, &["rate_hz", "rate"], 0.45);
            let depth = find_param_norm(dev, &["depth"], 0.5);
            let width = find_param_norm(dev, &["width"], 0.8);
            let mix = find_param_norm(dev, &["mix", "dry_wet"], 0.5);
            let cy = plot.center().y;
            ctx.cmds.push(Command::Line {
                from: Point::new(plot.x, cy),
                to: Point::new(plot.right(), cy),
                width: 0.65,
                color: pal.line.with_alpha(0.45),
            });
            let cycles = 1.5 + rate * 3.0;
            let amp = plot.height * (0.16 + depth * 0.28);
            let phase_sep = 0.4 + width * 1.8;
            for (shift, col, w) in [
                (0.0_f32, accent, 1.6),
                (phase_sep, pal.select.with_alpha(0.78), 1.35),
            ] {
                let mut path = PathData::new();
                for i in 0..=48 {
                    let t = i as f32 / 48.0;
                    let x = plot.x + t * plot.width;
                    let y = cy - (t * cycles * TAU + shift).sin() * amp;
                    let pt = Point::new(x, y);
                    if i == 0 {
                        path.move_to(pt);
                    } else {
                        path.line_to(pt);
                    }
                }
                let mut st = StrokeStyle::new(w, col);
                st.cap = LineCapStyle::Round;
                ctx.cmds.push(Command::Path {
                    path: Arc::new(path),
                    fill: None,
                    stroke: Some(st),
                });
            }
            ctx.text.draw_label(
                &format!("Chorus · Mix {:.0}%", mix * 100.0),
                &type_scale::CAPTION_10,
                Rect::new(well_r.x + 6.0, well_r.y + 2.0, well_r.width - 12.0, 12.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
        DeviceKindVm::Reverb => {
            let decay = find_param_norm(dev, &["decay", "time"], 0.55);
            let damp = find_param_norm(dev, &["damp", "damping", "tone"], 0.4);
            let mix = find_param_norm(dev, &["mix", "dry_wet"], 0.4);
            let bot = plot.bottom();
            ctx.cmds.push(Command::Line {
                from: Point::new(plot.x, bot),
                to: Point::new(plot.right(), bot),
                width: 0.75,
                color: pal.line.with_alpha(0.5),
            });
            let mut env_fill = PathData::new();
            let mut env_stroke = PathData::new();
            env_fill.move_to(Point::new(plot.x, bot));
            let k_decay = 1.4 + (1.0 - decay) * 3.8;
            for i in 0..=44 {
                let t = i as f32 / 44.0;
                let x = plot.x + t * plot.width;
                let env = (-t * k_decay).exp();
                let shimmer = 1.0 - damp * 0.3 * t + 0.08 * (t * 26.0).sin().abs() * env;
                let h = (env * shimmer * plot.height * 0.88).clamp(1.0, plot.height);
                let pt = Point::new(x, bot - h);
                if i == 0 {
                    env_stroke.move_to(pt);
                } else {
                    env_stroke.line_to(pt);
                }
                env_fill.line_to(pt);
            }
            env_fill.line_to(Point::new(plot.right(), bot));
            env_fill.close();
            ctx.cmds.push(Command::Path {
                path: Arc::new(env_fill),
                fill: Some(accent.with_alpha(0.18)),
                stroke: None,
            });
            let mut st = StrokeStyle::new(1.5, accent);
            st.cap = LineCapStyle::Round;
            ctx.cmds.push(Command::Path {
                path: Arc::new(env_stroke),
                fill: None,
                stroke: Some(st),
            });
            for er in 0..5 {
                let tx = plot.x + (0.04 + er as f32 * 0.055) * plot.width;
                let th = plot.height * (0.85 - er as f32 * 0.12);
                ctx.cmds.push(Command::Line {
                    from: Point::new(tx, bot),
                    to: Point::new(tx, bot - th),
                    width: 1.5,
                    color: accent.with_alpha(0.7),
                });
            }
            ctx.text.draw_label(
                &format!("Reverb · Mix {:.0}%", mix * 100.0),
                &type_scale::CAPTION_10,
                Rect::new(well_r.x + 6.0, well_r.y + 2.0, well_r.width - 12.0, 12.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
        _ => {
            let delay_n = find_param_norm(dev, &["delay", "time"], 0.35);
            let fdbk_n = find_param_norm(dev, &["feedback", "gain", "fdbk"], 0.55);
            let mix_n = find_param_norm(dev, &["mix", "dry_wet", "wet"], 0.5);
            let bot = plot.bottom();
            ctx.cmds.push(Command::Line {
                from: Point::new(plot.x, bot),
                to: Point::new(plot.right(), bot),
                width: 0.75,
                color: pal.line.with_alpha(0.5),
            });
            // Dry reference impulse
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(
                    plot.x + 2.0,
                    bot - plot.height * 0.85,
                    3.0,
                    plot.height * 0.85,
                ),
                radius: 1.5,
                color: pal.muted.with_alpha(0.55),
            });
            let step_x = (0.07 + delay_n * 0.12) * plot.width;
            let bar_w = (plot.width * 0.032).clamp(3.0, 6.0);
            for tap in 1..=7 {
                let tx = plot.x + 4.0 + tap as f32 * step_x;
                if tx + bar_w > plot.right() {
                    break;
                }
                let amp = (fdbk_n.clamp(0.15, 0.94)).powi(tap) * (0.4 + mix_n * 0.6);
                let bh = (amp * plot.height * 0.88).clamp(2.0, plot.height);
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(tx, bot - bh, bar_w, bh),
                    radius: 1.5,
                    color: accent.with_alpha((0.92 - tap as f32 * 0.08).max(0.28)),
                });
            }
            let hdr = if clean_subtitle.is_empty() {
                format!(
                    "Echo · Fdbk {:.0}% · Mix {:.0}%",
                    fdbk_n * 100.0,
                    mix_n * 100.0
                )
            } else {
                clean_subtitle.to_owned()
            };
            ctx.text.draw_label(
                &hdr,
                &type_scale::CAPTION_10,
                Rect::new(well_r.x + 6.0, well_r.y + 2.0, well_r.width - 12.0, 12.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
    }

    ctx.cmds.push(Command::PopClip);
}

fn paint_drum_pads_viewport(ctx: &mut PaintCtx<'_>, r: Rect, dev: &DeviceVm, accent: Color) {
    let Some(well_r) = device_viewport_rect(r, &dev.kind) else {
        return;
    };
    let pal = ctx.palette;
    draw_well_crafted(well_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    if well_r.width < 36.0 || well_r.height < 28.0 {
        return;
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect: well_r,
        radius: radius::CONTROL,
    });
    let cols = 4_usize;
    let rows = if well_r.height >= 56.0 {
        2_usize
    } else {
        1_usize
    };
    let pad = 6.0;
    let gap = 4.0;
    let pw = ((well_r.width - pad * 2.0 - gap * (cols - 1) as f32) / cols as f32).max(4.0);
    let ph = ((well_r.height - pad * 2.0 - gap * (rows.saturating_sub(1)) as f32) / rows as f32)
        .max(4.0);
    for row in 0..rows {
        for col in 0..cols {
            let idx = row * cols + col;
            let pr = Rect::new(
                well_r.x + pad + col as f32 * (pw + gap),
                well_r.y + pad + row as f32 * (ph + gap),
                pw,
                ph,
            );
            let lit = idx == 0 || idx == 2 || idx == 5;
            ctx.cmds.push(Command::RoundedRect {
                rect: pr,
                radii: [radius::CHIP; 4],
                fill: if lit && dev.enabled {
                    accent.with_alpha(0.22)
                } else {
                    pal.raised
                },
                border_width: 0.75,
                border_color: if lit && dev.enabled {
                    accent.with_alpha(0.7)
                } else {
                    pal.line
                },
            });
        }
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_gain_meter_viewport(ctx: &mut PaintCtx<'_>, r: Rect, dev: &DeviceVm, accent: Color) {
    let Some(well_r) = device_viewport_rect(r, &dev.kind) else {
        return;
    };
    let pal = ctx.palette;
    draw_well_crafted(well_r, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    if well_r.width < 32.0 {
        return;
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect: well_r,
        radius: radius::CONTROL,
    });
    let gain = dev
        .params
        .iter()
        .find(|p| {
            matches!(
                p.key.rsplit('.').next(),
                Some("gain_db" | "gain" | "level" | "trim")
            )
        })
        .or_else(|| dev.params.first());
    let db = gain.map_or(0.0, |p| {
        let span = if has_real_range(p) {
            p.max - p.min
        } else {
            48.0
        };
        (p.value.clamp(0.0, 1.0) - bipolar_zero(p)) * span
    });
    let show_labels = well_r.height >= 44.0 && well_r.width >= 82.0;
    let cy = well_r.center().y + if show_labels { 6.5 } else { 0.0 };
    let track = Rect::new(well_r.x + 8.0, cy - 3.0, well_r.width - 16.0, 6.0);
    let mid = track.center().x;
    let level_x = |db: f32| mid + db / (6.0 + db.abs()) * track.width * 0.5;
    ctx.cmds.push(Command::RoundedRect {
        rect: track,
        radii: [3.0; 4],
        fill: pal.sheet_2,
        border_width: 0.75,
        border_color: pal.line,
    });
    if db.is_finite() && db.abs() > 0.0001 {
        let x = level_x(db);
        let w = (x - mid).abs().max(1.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: Rect::new(
                if db < 0.0 { mid - w } else { mid },
                track.y,
                w,
                track.height,
            ),
            radii: [(w * 0.5).min(3.0); 4],
            fill: accent,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
    }
    if show_labels {
        for (mark, text) in [(-12.0, "−12"), (0.0, "0"), (12.0, "+12")] {
            let x = level_x(mark);
            ctx.text.draw_label(
                text,
                &type_scale::MONO_10_5,
                Rect::new(x - 12.0, track.y - 18.5, 24.0, 14.0),
                TextAlign::Center,
                pal.sub,
                ctx.cmds,
            );
        }
    }
    for mark in [-24.0, -12.0, -6.0, -3.0, 0.0, 3.0, 6.0, 12.0, 24.0] {
        if track.width < 48.0 && mark != 0.0 {
            continue;
        }
        let x = level_x(mark);
        let (y0, y1, ink) = if mark == 0.0 {
            (track.y - 2.5, track.bottom() + 5.0, pal.ink)
        } else {
            (
                track.bottom() + 1.5,
                track.bottom() + if mark.abs() == 12.0 { 5.0 } else { 3.5 },
                pal.muted,
            )
        };
        ctx.cmds.push(Command::Line {
            from: Point::new(x, y0),
            to: Point::new(x, y1),
            width: 1.0,
            color: ink,
        });
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_tilt_body(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    clean_subtitle: &str,
    disp_r: Rect,
    track_color: Color,
    input: &InputState,
) {
    let gain_n = dev.params.first().map_or(0.42, |p| p.value);
    let freq_n = dev.params.get(1).map_or(0.80, |p| p.value);
    let mut spec = EqCurveSpec::new(FilterMode::Tilt, freq_n, 0.0, track_color);
    spec.tilt_db = (gain_n - 0.5) * 12.0;
    spec.header_readout = (!clean_subtitle.is_empty()).then_some(clean_subtitle);
    spec.show_freq_grid = false;
    let _node = paint_interactive_eq_curve(ctx, dev, disp_r, &spec, track_color, input);
    for (i, &(lbl, active)) in [("Linear", dev.tilt_linear), ("Natural", !dev.tilt_linear)]
        .iter()
        .enumerate()
    {
        if let Some(&(_, mr)) = card.mode_rects.get(i) {
            let wid = ID_FILTER_BASE.child(dev.id * 16 + i as u64);
            draw_compact_mode_pill(
                ctx,
                mr,
                lbl,
                WidgetState::from_input(wid, input)
                    .active(active)
                    .disabled(!dev.enabled),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device_dock::layout_dock;
    use crate::snapshot::{DeviceParamVm, StudioViewModel};
    use purloom_ui_core::{ThemeCraft, ThemeId, Workspace};

    fn gain_param(db: f32) -> DeviceParamVm {
        DeviceParamVm {
            id: 10,
            key: "gain_db".into(),
            label: "Gain".into(),
            unit: "dB".into(),
            min: -120.0,
            max: 24.0,
            default: 5.0 / 6.0,
            value: (db + 120.0) / 144.0,
            bipolar: true,
            mod_range: None,
            readout: format!("{db:+.1} dB"),
        }
    }

    #[test]
    fn gain_arc_starts_at_actual_zero_db_not_halfway_or_the_reset_value() {
        let theme = ThemeId::Day;
        let craft = ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let accent = Color::rgb(35, 121, 167);
        for (db, width) in [
            (-3.0, 96.0),
            (0.0, 96.0),
            (3.0, 96.0),
            (-24.0, 42.0),
            (12.0, 42.0),
        ] {
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            let mut param = gain_param(db);
            param.default = 0.7;
            draw_fitted_knob(
                &mut ctx,
                Rect::new(0.0, 0.0, width, 88.0),
                &param,
                accent,
                KnobStyle::Standard,
                WidgetState::NORMAL,
            );
            let active = cmds.iter().find_map(|cmd| match cmd {
                Command::Arc {
                    start,
                    sweep,
                    color,
                    ..
                } if *color == accent => Some((*start, *sweep)),
                _ => None,
            });
            if db == 0.0 {
                assert!(
                    active.is_none(),
                    "0 dB must leave no colored arc: {active:?}"
                );
                continue;
            }
            let (start, sweep) = active.expect("unity-to-value arc");
            let zero = purloom_widgets::knob::knob_angle(5.0 / 6.0);
            let value = purloom_widgets::knob::knob_angle(param.value);
            assert!(
                (start - zero.min(value)).abs() < 1.0e-4
                    && (start + sweep - zero.max(value)).abs() < 1.0e-4,
                "{db} dB should connect {value} to {zero}, found {start} to {}",
                start + sweep
            );
        }
    }

    #[test]
    fn gain_trim_meter_places_attenuation_left_and_amplification_right_of_unity() {
        let theme = ThemeId::Day;
        let craft = ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let accent = Color::rgb(35, 121, 167);
        for (db, h) in [
            (-3.0, 214.0),
            (3.0, 214.0),
            (0.0, 214.0),
            (-90.0, 115.0),
            (12.0, 115.0),
        ] {
            let mut dev = crate::snapshot::test_fixture_vm().devices.remove(0);
            dev.kind = DeviceKindVm::Gain;
            dev.params = vec![gain_param(db)];
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            let card = Rect::new(8.0, 10.0, 108.0, h);
            paint_gain_meter_viewport(&mut ctx, card, &dev, accent);
            let well = device_viewport_rect(card, &dev.kind).unwrap();
            let bar = cmds.iter().find_map(|cmd| match cmd {
                Command::RoundedRect { rect, fill, .. } if *fill == accent => Some(*rect),
                _ => None,
            });
            if db == 0.0 {
                assert!(bar.is_none());
                continue;
            }
            let bar = bar.expect("gain bar");
            assert!(
                bar.x >= well.x
                    && bar.right() <= well.right()
                    && bar.y >= well.y
                    && bar.bottom() <= well.bottom()
            );
            if db < 0.0 {
                assert!(
                    bar.right() <= well.center().x + 0.01,
                    "negative trim grows right: {bar:?}"
                );
            } else {
                assert!(
                    bar.x >= well.center().x - 0.01,
                    "positive trim grows left: {bar:?}"
                );
            }
        }
    }

    #[test]
    fn parallel_subtext_renders_wet_24_without_ellipsis_at_1440_and_1280_hidpi() {
        let vm = crate::snapshot::test_fixture_vm();
        let ws = Workspace::default();
        let mut text = TextEngine::bundled_only();
        text.set_scale(1.5);

        for (win_w, win_h) in [(1440.0_f32, 900.0_f32), (1280.0_f32, 720.0_f32)] {
            let left_w = ws.left_width.min(win_w * 0.28);
            let right_w = ws.right_width.min(win_w * 0.28);
            let mid_w = win_w - 16.0 - 16.0 - left_w - right_w;
            let dock_r = Rect::new(
                8.0 + left_w + 8.0,
                win_h - 32.0 - ws.bottom_height,
                mid_w,
                ws.bottom_height,
            );
            let dock_l = layout_dock(dock_r, &vm, &ws);
            let par_card = dock_l
                .cards
                .iter()
                .find(|c| c.device_id == 3)
                .expect("Parallel card");
            let par_dev = vm.devices.iter().find(|d| d.id == 3).unwrap();
            let sub_txt = parallel_echo_subtext(par_dev);
            assert!(
                sub_txt.contains("Wet 24%"),
                "expected Wet 24% in {sub_txt:?}"
            );

            let (_, _, _, chains_w) = parallel_columns(par_card.rect);
            let style = fit_text_style(&mut text, &sub_txt, chains_w, &PARALLEL_SUB_STYLES);
            let shaped = text.shape_line(&sub_txt, &style, Some(chains_w));
            if shaped.truncated {
                let split_at = sub_txt.rfind(" · ").expect("split separator");
                let line1 = &sub_txt[..split_at];
                let line2 = &sub_txt[split_at + " · ".len()..];
                let s1 = fit_text_style(&mut text, line1, chains_w, &PARALLEL_SUB_STYLES);
                let s2 = fit_text_style(&mut text, line2, chains_w, &PARALLEL_SUB_STYLES);
                assert!(!text.shape_line(line1, &s1, Some(chains_w)).truncated);
                assert!(!text.shape_line(line2, &s2, Some(chains_w)).truncated);
            }
        }
    }

    #[test]
    fn compressor_card_pdc_badge_and_high_freq_overlay_render_cleanly() {
        let mut dev = DeviceVm {
            id: 55,
            name: "Compressor".into(),
            preset: "Mix Bus Glue".into(),
            subtitle: "GR -5.4 dB · PDC 128 smp (2.7 ms)".into(),
            kind: DeviceKindVm::Compressor,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![
                DeviceParamVm {
                    id: 55_001,
                    key: "threshold_db".into(),
                    label: "Threshold".into(),
                    unit: "dB".into(),
                    min: -48.0,
                    max: 0.0,
                    default: 0.625,
                    value: 0.625,
                    bipolar: false,
                    mod_range: Some(0.22),
                    readout: "-18.0 dB".into(),
                },
                DeviceParamVm {
                    id: 55_002,
                    key: "ratio".into(),
                    label: "Ratio".into(),
                    unit: ":1".into(),
                    min: 1.0,
                    max: 20.0,
                    default: 0.2,
                    value: 0.2,
                    bipolar: false,
                    mod_range: None,
                    readout: "4.8:1".into(),
                },
            ],
            presets: Vec::new(),
            active_param_page: 0,
            surface: None,
            show_all_params: false,
            container: None,
        };
        let eq_dev = DeviceVm {
            id: 56,
            name: "Peak EQ".into(),
            preset: "Init".into(),
            subtitle: "1.00 kHz · +2.0 dB".into(),
            kind: DeviceKindVm::PeakEq,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![DeviceParamVm {
                id: 56_001,
                key: "freq".into(),
                label: "Frequency".into(),
                unit: "Hz".into(),
                min: 20.0,
                max: 20_000.0,
                default: 0.56,
                value: 0.56,
                bipolar: false,
                mod_range: Some(-0.15),
                readout: "1.00 kHz".into(),
            }],
            presets: Vec::new(),
            active_param_page: 0,
            surface: None,
            show_all_params: false,
            container: None,
        };

        let mut vm = StudioViewModel::empty(Some("Comp + EQ"));
        vm.devices = vec![dev.clone(), eq_dev.clone()];
        let ws = Workspace::default();
        let dock_r = Rect::new(0.0, 0.0, 680.0, 260.0);
        let dock_l = layout_dock(dock_r, &vm, &ws);
        assert_eq!(dock_l.cards.len(), 2);

        let mut text = TextEngine::bundled_only();
        let input = InputState::new();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut cmds = Vec::new();
            let mut ov = HighFreqOverlay::new();
            {
                let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
                paint_device_card_with_overlay(
                    &mut ctx,
                    &dock_l.cards[0],
                    &dev,
                    &vm,
                    theme.palette().select,
                    &input,
                    Some(&mut ov),
                );
            }
            assert!(!cmds.is_empty());
            assert!(
                !ov.meter_bars.is_empty(),
                "Compressor GR must route to HighFreqOverlay"
            );

            let spectrum = [-48.0_f32; 32];
            emit_device_card_live_overlay(
                &dock_l.cards[1],
                &eq_dev,
                Some(&spectrum),
                None,
                &[(56_001, 0.44)],
                theme.palette().select,
                theme.palette(),
                &mut ov,
            );
            assert!(ov
                .drag_ghosts
                .iter()
                .any(|c| matches!(c, Command::Path { .. })));
            assert!(ov
                .drag_ghosts
                .iter()
                .any(|c| matches!(c, Command::Arc { .. })));
        }
        dev.enabled = false;
        assert_eq!(
            split_pdc_subtitle(&dev.subtitle).1,
            Some("PDC 128 smp (2.7 ms)")
        );
    }
}
