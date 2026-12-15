//! Bottom `音符表情` (7-lane MPE / Note Expression editor) and `自动化` curve lanes
//! for the Piano Roll editor.

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, HighFreqOverlay, LineCapStyle, LineJoinStyle, PathData, Point, Rect,
    StrokeStyle,
};
use purloom_ui_core::{
    radius, type_scale, ClipHue, CursorIcon, HitRegion, HitStack, InputState, Palette, Sense,
    TextAlign, ThemeId, ZLayer, PPQ, SMALL_TARGET_SLOP,
};
use purloom_widgets::PaintCtx;

use super::{
    pitch_label, push_line, push_rect, push_rrect, PianoRollLayout, ID_PR_AUTO_PLOT,
    ID_PR_EXPR_BASE, ID_PR_EXPR_PLOT, ID_PR_EXPR_POINT_BASE, ID_PR_EXPR_STEM_BASE,
};
use crate::snapshot::{
    automation_label, AutoPointVm, AutoScale, ExprLaneKind, MidiNoteVm, StudioViewModel,
};

/// Canonical tab order for the 7 Piano Roll expression lanes (matches `ID_PR_EXPR_BASE.child(0..7)`).
pub const EXPR_LANES: [ExprLaneKind; 7] = [
    ExprLaneKind::Velocity,
    ExprLaneKind::Chance,
    ExprLaneKind::Gain,
    ExprLaneKind::Pan,
    ExprLaneKind::Timbre,
    ExprLaneKind::Pressure,
    ExprLaneKind::Pitch,
];

/// Symmetric bipolar display/edit bound for per-note Gain (`±24 dB`, 0 dB at midline).
pub const EXPR_GAIN_MAX_DB: f32 = 24.0;
/// Symmetric bipolar display/edit bound for per-note Pitch Bend (`±2400 cents = ±24 st`, 0 st at midline).
pub const EXPR_PITCH_MAX_CENTS: f32 = 2400.0;

pub(crate) const EXPR_PAD_TOP: f32 = 8.0;
pub(crate) const EXPR_PAD_BOT: f32 = 6.0;
const EXPR_AXIS_X_OFFSET: f32 = 6.0;
const EXPR_AXIS_W: f32 = super::KEY_COL_W - EXPR_AXIS_X_OFFSET - 6.0;

pub(crate) struct LowerLanesLayout {
    pub expr_list: Vec<(ExprLaneKind, Rect)>,
    pub expr_plot: Rect,
    pub expr_stems: Vec<(u64, Rect)>,
    pub expr_points: Vec<(u64, usize, Rect)>,
    pub auto_plot: Rect,
}

fn finite_clamp(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn note_stem_x(plot: Rect, start_beat: f32, beat_w: f32) -> f32 {
    let min_x = plot.x + 3.0;
    let max_x = (plot.right() - 3.0).max(min_x);
    (plot.x + start_beat * beat_w).clamp(min_x, max_x)
}

pub(crate) fn expression_drag_fraction(plot: Rect, note: &MidiNoteVm, beat_w: f32, x: f32) -> f32 {
    let stem = note_stem_x(plot, note.start_beat, beat_w);
    if (x - stem).abs() <= 5. {
        return 0.;
    }
    let start = plot.x + note.start_beat * beat_w;
    ((x - start) / (note.len_beats * beat_w).max(0.01)).clamp(0., 1.)
}

fn expression_x(plot: Rect, note: &MidiNoteVm, beat_w: f32, fraction: f32) -> f32 {
    let beat = note.start_beat + note.len_beats * finite_clamp(fraction, 0.0, 1.0, 0.0);
    note_stem_x(plot, beat, beat_w)
}

fn auto_vertical_span(plot: Rect) -> (f32, f32) {
    let pad = 4.5_f32.min(plot.height * 0.18);
    (plot.bottom() - pad, (plot.height - pad * 2.0).max(1.0))
}

pub(crate) fn auto_point_at(
    plot: Rect,
    clip_start_beat: f32,
    clip_beats: f32,
    pos: Point,
) -> (f64, f32) {
    let tx = ((pos.x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0);
    let tick = (f64::from(clip_start_beat) + f64::from(tx) * f64::from(clip_beats)) * PPQ;
    let (bottom, height) = auto_vertical_span(plot);
    (tick, ((bottom - pos.y) / height).clamp(0.0, 1.0))
}

/// Returns true for bipolar expression lanes centered around a horizontal zero midline.
pub const fn expr_lane_is_bipolar(lane: ExprLaneKind) -> bool {
    matches!(
        lane,
        ExprLaneKind::Gain | ExprLaneKind::Pan | ExprLaneKind::Pitch
    )
}

/// Deterministic child index for `ID_PR_EXPR_POINT_BASE.child(...)` addressing an MPE breakpoint.
pub const fn expr_point_child_id(note_id: u64, point_idx: usize) -> u64 {
    note_id.wrapping_mul(256).wrapping_add(point_idx as u64)
}

/// Projects a note's real per-note value for `lane` into `[0.0, 1.0]` (`0.5` = zero for bipolar lanes).
pub fn expr_note_norm(note: &MidiNoteVm, lane: ExprLaneKind) -> f32 {
    let raw = match lane {
        ExprLaneKind::Velocity => (f32::from(note.velocity) - 1.0) / 126.0,
        ExprLaneKind::Chance => note.chance,
        ExprLaneKind::Gain => (note.gain_db / EXPR_GAIN_MAX_DB) * 0.5 + 0.5,
        ExprLaneKind::Pan => note.pan * 0.5 + 0.5,
        ExprLaneKind::Timbre => note.timbre,
        ExprLaneKind::Pressure => note.pressure,
        ExprLaneKind::Pitch => (note.pitch_bend_cents / EXPR_PITCH_MAX_CENTS) * 0.5 + 0.5,
    };
    let default_norm = if expr_lane_is_bipolar(lane) { 0.5 } else { 0.0 };
    finite_clamp(raw, 0.0, 1.0, default_norm)
}

/// Converts a normalized plot value `[0.0, 1.0]` into the domain value expected by `V2Action::SetNoteExpression`.
pub fn expr_norm_to_value(lane: ExprLaneKind, norm: f32) -> f32 {
    let t = finite_clamp(norm, 0.0, 1.0, 0.5);
    match lane {
        ExprLaneKind::Velocity => (t * 126.0 + 1.0).round().clamp(1.0, 127.0),
        ExprLaneKind::Chance | ExprLaneKind::Timbre | ExprLaneKind::Pressure => t,
        ExprLaneKind::Gain => (t * 2.0 - 1.0) * EXPR_GAIN_MAX_DB,
        ExprLaneKind::Pan => t * 2.0 - 1.0,
        ExprLaneKind::Pitch => (t * 2.0 - 1.0) * EXPR_PITCH_MAX_CENTS,
    }
}

/// Converts a plot Y coordinate inside `expr_plot` into normalized `[0.0, 1.0]`.
pub fn expr_y_to_norm(plot: Rect, y: f32) -> f32 {
    let inner_bot = plot.bottom() - EXPR_PAD_BOT;
    let inner_h = (plot.height - EXPR_PAD_TOP - EXPR_PAD_BOT).max(1.0);
    finite_clamp((inner_bot - y) / inner_h, 0.0, 1.0, 0.5)
}

/// Converts a normalized `[0.0, 1.0]` value into a Y coordinate inside `expr_plot`.
pub fn expr_norm_to_y(plot: Rect, norm: f32) -> f32 {
    let inner_bot = plot.bottom() - EXPR_PAD_BOT;
    let inner_h = (plot.height - EXPR_PAD_TOP - EXPR_PAD_BOT).max(1.0);
    inner_bot - finite_clamp(norm, 0.0, 1.0, 0.0) * inner_h
}

/// Returns true when `note.mpe_curve` carries active multi-point expression data for `lane`.
pub(crate) fn note_has_lane_mpe_curve(note: &MidiNoteVm, lane: ExprLaneKind) -> bool {
    matches!(
        lane,
        ExprLaneKind::Timbre | ExprLaneKind::Pressure | ExprLaneKind::Pitch
    ) && note.mpe_curve.len() >= 2
}

pub(crate) fn layout_lower_lanes(
    lower_sheet: Rect,
    grid: Rect,
    vm: &StudioViewModel,
    clip_beats: f32,
) -> LowerLanesLayout {
    let has_expr = vm.pr_expr_visible && lower_sheet.height >= 48.0;
    let expr_h = if !has_expr {
        0.0
    } else if lower_sheet.height >= 128.0 {
        (lower_sheet.height * 0.62).min(lower_sheet.height - 54.0)
    } else {
        lower_sheet.height
    };
    let (expr_list, expr_plot, expr_stems, expr_points) = if has_expr {
        let (columns, tab_offset, tab_gap) = if lower_sheet.width >= 348.0 {
            (7, super::KEY_COL_W, 2.0)
        } else if lower_sheet.width >= 258.0 {
            (7, 6.0, 0.0)
        } else {
            (4, 6.0, 1.0)
        };
        let rows = EXPR_LANES.len().div_ceil(columns);
        let reserve = if lower_sheet.width >= 440.0 {
            98.0
        } else {
            6.0
        };
        let tab_w = ((lower_sheet.width - tab_offset - reserve) / columns as f32).min(74.0);
        let list = EXPR_LANES
            .iter()
            .enumerate()
            .map(|(i, &k)| {
                let r = Rect::new(
                    lower_sheet.x + tab_offset + (i % columns) as f32 * tab_w,
                    lower_sheet.y + 4.0 + (i / columns) as f32 * 22.0,
                    tab_w - tab_gap,
                    20.0,
                );
                (k, r)
            })
            .collect();
        let header = 6.0 + rows as f32 * 22.0;
        let plot = Rect::new(
            grid.x,
            lower_sheet.y + header,
            grid.width,
            (expr_h - header - 5.0).max(0.0),
        );
        let beat_w = plot.width / clip_beats.max(1.0);
        let mut stems = Vec::with_capacity(vm.midi_notes.len());
        let mut points = Vec::new();
        let mut levels = Vec::new();
        let y_for = |note: &MidiNoteVm| {
            let norm = note
                .mpe_curve
                .first()
                .map_or_else(|| expr_note_norm(note, vm.expr_lane), |p| p.1);
            expr_norm_to_y(plot, norm)
        };
        for chord in vm.midi_notes.chunk_by(|a, b| a.start_beat == b.start_beat) {
            levels.clear();
            if chord.len() > 1 {
                levels.extend(chord.iter().map(y_for));
                levels.sort_unstable_by(f32::total_cmp);
                levels.dedup();
            }
            for sel_pass in [false, true] {
                for note in chord.iter().rev().filter(|n| n.selected == sel_pass) {
                    let sx = note_stem_x(plot, note.start_beat, beat_w);
                    let mut sr = Rect::new(sx - 5., plot.y, 10., plot.height);
                    if levels.len() > 1 {
                        let y = y_for(note);
                        let i = levels.partition_point(|p| *p < y);
                        let top = if i == 0 {
                            plot.y
                        } else {
                            (levels[i - 1] + y) / 2.
                        };
                        let bottom = levels.get(i + 1).map_or(plot.bottom(), |v| (v + y) / 2.);
                        sr.y = top;
                        sr.height = bottom - top;
                    }
                    stems.push((note.id, sr));
                    if note_has_lane_mpe_curve(note, vm.expr_lane) {
                        for (pt_idx, &(tn, val)) in note.mpe_curve.iter().enumerate() {
                            let px = expression_x(plot, note, beat_w, tn);
                            if (px - sx).abs() <= 8.0 {
                                continue;
                            }
                            let py = expr_norm_to_y(plot, finite_clamp(val, 0.0, 1.0, 0.5));
                            points.push((note.id, pt_idx, Rect::new(px - 4.0, py - 4.0, 8.0, 8.0)));
                        }
                    }
                }
            }
        }
        (list, plot, stems, points)
    } else {
        (Vec::new(), Rect::ZERO, Vec::new(), Vec::new())
    };

    let auto_top = if vm.pr_expr_visible {
        lower_sheet.y + expr_h + 22.0
    } else {
        lower_sheet.y + 24.0
    };
    let auto_avail_h = lower_sheet.bottom() - auto_top - 6.0;
    let auto_plot = if auto_avail_h >= 24.0 {
        Rect::new(grid.x, auto_top, grid.width, auto_avail_h)
    } else {
        Rect::ZERO
    };
    LowerLanesLayout {
        expr_list,
        expr_plot,
        expr_stems,
        expr_points,
        auto_plot,
    }
}

pub(crate) fn register_lower_lane_hits(layout: &PianoRollLayout, hits: &mut HitStack) {
    for (idx, &(_, er)) in layout.expr_list.iter().enumerate() {
        hits.add(
            HitRegion::new(ID_PR_EXPR_BASE.child(idx as u64), er, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
        );
    }
    if layout.expr_plot.height > 2.0 && layout.expr_plot.width > 2.0 {
        hits.push_clip(layout.expr_plot);
        hits.add(
            HitRegion::new(
                ID_PR_EXPR_PLOT,
                layout.expr_plot,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Crosshair),
        );
        for &(nid, sr) in &layout.expr_stems {
            hits.add(
                HitRegion::new(
                    ID_PR_EXPR_STEM_BASE.child(nid),
                    sr,
                    Sense::CLICK | Sense::DRAG | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs)
                .slop(SMALL_TARGET_SLOP),
            );
        }
        for &(nid, pt_idx, pr) in &layout.expr_points {
            hits.add(
                HitRegion::new(
                    ID_PR_EXPR_POINT_BASE.child(expr_point_child_id(nid, pt_idx)),
                    pr,
                    Sense::CLICK | Sense::DRAG | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Grab)
                .auto_slop(),
            );
        }
        hits.pop_clip();
    }
    if layout.auto_plot.height > 2.0 && layout.auto_plot.width > 2.0 {
        hits.add(
            HitRegion::new(
                ID_PR_AUTO_PLOT,
                layout.auto_plot,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Crosshair),
        );
    }
}

pub(crate) fn paint_expression_and_automation(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
    track_color: Color,
    mut overlay: Option<&mut HighFreqOverlay>,
) {
    let ph_beats = (vm.playhead_tick / PPQ) as f32 - layout.clip_start_beat;
    let ph_norm = (0.0..=layout.clip_beats)
        .contains(&ph_beats)
        .then(|| ph_beats / layout.clip_beats.max(1.0));

    if !layout.expr_plot.is_empty() {
        paint_expression_section(ctx, layout, vm, input, track_color, ph_norm, &mut overlay);
    }
    paint_automation_section(ctx, layout, vm, input, track_color, ph_norm, &mut overlay);
}

pub(crate) fn lane_label(kind: ExprLaneKind) -> &'static str {
    match kind {
        ExprLaneKind::Velocity => "力度",
        ExprLaneKind::Chance => "概率",
        ExprLaneKind::Gain => "增益",
        ExprLaneKind::Pan => "声像",
        ExprLaneKind::Timbre => "音色",
        ExprLaneKind::Pressure => "压力",
        ExprLaneKind::Pitch => "音高",
    }
}

fn lane_accent(kind: ExprLaneKind, track_color: Color, pal: &Palette, theme: ThemeId) -> Color {
    match kind {
        ExprLaneKind::Velocity => track_color,
        ExprLaneKind::Chance => pal.run,
        ExprLaneKind::Gain => pal.playhead,
        ExprLaneKind::Pan => ClipHue::Teal.color(theme),
        ExprLaneKind::Timbre => ClipHue::Violet.color(theme),
        ExprLaneKind::Pressure => ClipHue::Rose.color(theme),
        ExprLaneKind::Pitch => ClipHue::Orange.color(theme),
    }
}

fn lane_has_activity(kind: ExprLaneKind, notes: &[MidiNoteVm]) -> bool {
    let has_curve = |n: &MidiNoteVm| {
        n.envelopes
            .as_ref()
            .is_some_and(|e| !e.points(kind).is_empty())
    };
    match kind {
        ExprLaneKind::Velocity => !notes.is_empty(),
        ExprLaneKind::Chance => notes.iter().any(|n| (n.chance - 1.0).abs() > 1e-3),
        ExprLaneKind::Gain => notes.iter().any(|n| n.gain_db.abs() > 1e-2),
        ExprLaneKind::Pan => notes.iter().any(|n| n.pan.abs() > 1e-3),
        ExprLaneKind::Timbre => notes.iter().any(|n| n.timbre > 1e-3 || has_curve(n)),
        ExprLaneKind::Pressure => notes.iter().any(|n| n.pressure > 1e-3 || has_curve(n)),
        ExprLaneKind::Pitch => notes
            .iter()
            .any(|n| n.pitch_bend_cents.abs() > 0.5 || has_curve(n)),
    }
}

fn lane_axis_labels(kind: ExprLaneKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        ExprLaneKind::Velocity => ("127", "64", "1"),
        ExprLaneKind::Chance | ExprLaneKind::Timbre | ExprLaneKind::Pressure => {
            ("100%", "50%", "0%")
        }
        ExprLaneKind::Gain => ("+24", "0 dB", "-24"),
        ExprLaneKind::Pan => ("R", "C", "L"),
        ExprLaneKind::Pitch => ("+24", "0 st", "-24"),
    }
}

fn paint_playhead_hairline(
    ctx: &mut PaintCtx<'_>,
    plot: Rect,
    ph_norm: Option<f32>,
    overlay: &mut Option<&mut HighFreqOverlay>,
) {
    let Some(t) = ph_norm else {
        return;
    };
    let ph_r = Rect::new(plot.x + t * plot.width - 0.75, plot.y, 1.5, plot.height);
    if let Some(ov) = overlay.as_mut() {
        ov.push_playhead(ph_r);
    } else {
        push_rect(ctx.cmds, ph_r, 0.0, ctx.palette.playhead);
    }
}

fn paint_expression_section(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
    track_color: Color,
    ph_norm: Option<f32>,
    overlay: &mut Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let lo = layout.lower_sheet;
    let active_lane = vm.expr_lane;
    let lane_col = lane_accent(active_lane, track_color, pal, ctx.theme);

    if lo.width >= 348.0 {
        ctx.text.draw_label(
            "表情",
            &type_scale::SMALL_10_5,
            Rect::new(lo.x + 6.0, lo.y + 4.0, EXPR_AXIS_W, 20.0),
            TextAlign::Center,
            pal.sub,
            ctx.cmds,
        );
    }
    for (idx, &(kind, er)) in layout.expr_list.iter().enumerate() {
        let wid = ID_PR_EXPR_BASE.child(idx as u64);
        let active = active_lane == kind;
        let hovered = input.hovered() == Some(wid);
        let accent = lane_accent(kind, track_color, pal, ctx.theme);
        if active {
            push_rrect(
                ctx.cmds,
                er,
                radius::CHIP,
                pal.raised,
                1.0,
                accent.with_alpha(0.65),
            );
            push_rect(
                ctx.cmds,
                Rect::new(er.x + 2.0, er.y + 3.0, 2.5, (er.height - 6.0).max(4.0)),
                1.25,
                accent,
            );
        } else if hovered {
            push_rrect(ctx.cmds, er, radius::CHIP, pal.sheet_2, 0.75, pal.line);
        }
        ctx.text.draw_label(
            lane_label(kind),
            &type_scale::SMALL_10_5,
            er.inflate_xy(-5.0, 0.0),
            TextAlign::Center,
            if active || hovered {
                pal.ink
            } else {
                pal.muted
            },
            ctx.cmds,
        );
        if er.width >= 39.0 && lane_has_activity(kind, &vm.midi_notes) {
            ctx.cmds.push(Command::Circle {
                center: Point::new(er.right() - 5.5, er.center().y),
                radius: 2.0,
                color: if active {
                    accent
                } else {
                    accent.with_alpha(0.55)
                },
            });
        }
    }

    let ep = layout.expr_plot;
    if ep.height <= 2.0 || ep.width <= 2.0 {
        return;
    }

    if let Some((_, last)) = layout.expr_list.last() {
        let free = lo.right() - last.right() - 10.0;
        if free >= 80.0 {
            let readout = Rect::new(last.right() + 4.0, lo.y + 4.0, free, 20.0);
            paint_expr_summary_badge(ctx, readout, vm, input, active_lane, lane_col);
        }
    }
    let (top_lbl, mid_lbl, bot_lbl) = lane_axis_labels(active_lane);
    let axis_x = lo.x + EXPR_AXIS_X_OFFSET;
    let inner_top = ep.y + EXPR_PAD_TOP;
    let inner_bot = ep.bottom() - EXPR_PAD_BOT;
    let mid_y = inner_top + (inner_bot - inner_top) * 0.5;
    for (lbl, y, strong) in [
        (top_lbl, inner_top - 6.0, false),
        (mid_lbl, mid_y - 6.0, expr_lane_is_bipolar(active_lane)),
        (bot_lbl, inner_bot - 6.0, false),
    ] {
        if ep.height < 26.0 || (lbl == mid_lbl && ep.height < 40.0) {
            continue;
        }
        ctx.text.draw_label(
            lbl,
            &type_scale::CAPTION_10,
            Rect::new(axis_x, y, EXPR_AXIS_W, 12.0),
            TextAlign::End,
            if strong { pal.sub } else { pal.muted },
            ctx.cmds,
        );
    }

    let plot_hovered = input.hovered() == Some(ID_PR_EXPR_PLOT);
    push_rrect(
        ctx.cmds,
        ep,
        radius::CHIP,
        pal.well.with_alpha(0.32),
        1.0,
        if plot_hovered {
            lane_col.with_alpha(0.55)
        } else {
            pal.line.with_alpha(0.65)
        },
    );

    ctx.cmds.push(Command::PushRoundedClip {
        rect: ep,
        radius: radius::CHIP,
    });
    paint_plot_bar_guides(ctx, ep, layout);
    paint_expr_horizontal_guides(ctx, ep, active_lane, inner_top, mid_y, inner_bot);

    let beat_w = ep.width / layout.clip_beats.max(1.0);
    for sel_pass in [false, true] {
        for note in vm
            .midi_notes
            .chunk_by(|a, b| a.start_beat == b.start_beat)
            .flat_map(|chord| chord.iter().rev())
            .filter(|n| n.selected == sel_pass)
        {
            paint_expr_note(
                ctx,
                ep,
                note,
                active_lane,
                beat_w,
                inner_bot,
                mid_y,
                lane_col,
                input,
            );
        }
    }
    paint_playhead_hairline(ctx, ep, ph_norm, overlay);
    ctx.cmds.push(Command::PopClip);
}

fn paint_plot_bar_guides(ctx: &mut PaintCtx<'_>, plot: Rect, layout: &PianoRollLayout) {
    for bar in &layout.bars {
        if bar.x > plot.x && bar.x < plot.right() {
            let strength = if bar.strong() { 0.6 } else { 0.33 };
            push_line(
                ctx.cmds,
                bar.x,
                plot.y,
                bar.x,
                plot.bottom(),
                1.0,
                ctx.palette.line_strong.with_alpha(strength),
            );
        }
    }
}

fn paint_expr_horizontal_guides(
    ctx: &mut PaintCtx<'_>,
    ep: Rect,
    lane: ExprLaneKind,
    inner_top: f32,
    mid_y: f32,
    inner_bot: f32,
) {
    let pal = ctx.palette;
    let q1 = inner_top + (inner_bot - inner_top) * 0.25;
    let q3 = inner_top + (inner_bot - inner_top) * 0.75;
    for y in [q1, q3] {
        push_line(
            ctx.cmds,
            ep.x,
            y,
            ep.right(),
            y,
            0.5,
            pal.line.with_alpha(0.32),
        );
    }
    let (mid_w, mid_c) = if expr_lane_is_bipolar(lane) {
        (1.0, pal.line_strong.with_alpha(0.85))
    } else {
        (0.75, pal.line.with_alpha(0.45))
    };
    push_line(ctx.cmds, ep.x, mid_y, ep.right(), mid_y, mid_w, mid_c);
}

#[allow(clippy::too_many_arguments)]
fn paint_expr_note(
    ctx: &mut PaintCtx<'_>,
    ep: Rect,
    note: &MidiNoteVm,
    lane: ExprLaneKind,
    beat_w: f32,
    inner_bot: f32,
    mid_y: f32,
    lane_col: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    let sx = note_stem_x(ep, note.start_beat, beat_w);
    let ex = expression_x(ep, note, beat_w, 1.0);
    let norm = expr_note_norm(note, lane);
    let sy = expr_norm_to_y(ep, norm);
    let stem_id = ID_PR_EXPR_STEM_BASE.child(note.id);
    let hovered = input.hovered() == Some(stem_id) || input.is_dragging(stem_id);
    let active = note.selected || hovered;
    if !active
        && matches!(
            lane,
            ExprLaneKind::Timbre | ExprLaneKind::Pressure | ExprLaneKind::Pitch
        )
        && !lane_has_activity(lane, std::slice::from_ref(note))
    {
        ctx.cmds.push(Command::Circle {
            center: Point::new(sx, sy),
            radius: 1.8,
            color: pal.muted.with_alpha(0.62),
        });
        return;
    }
    let base_col = if note.selected { pal.select } else { lane_col };
    let col = if hovered {
        base_col.mix(pal.raised, 0.22)
    } else {
        base_col
    };
    let cap_r = if hovered {
        3.6
    } else if note.selected {
        3.0
    } else {
        2.5
    };

    match lane {
        ExprLaneKind::Velocity => {
            let alpha = (0.55 + norm * 0.45).clamp(0.55, 1.0);
            push_line(
                ctx.cmds,
                sx,
                inner_bot,
                sx,
                sy,
                if active { 2.0 } else { 1.4 },
                col.with_alpha(alpha),
            );
            ctx.cmds.push(Command::Circle {
                center: Point::new(sx, sy),
                radius: cap_r,
                color: col,
            });
        }
        ExprLaneKind::Chance => {
            let bw = 5.0;
            let top_y = ep.y + EXPR_PAD_TOP;
            if norm < 0.99 {
                push_rect(
                    ctx.cmds,
                    Rect::new(sx - bw * 0.5, top_y, bw, (sy - top_y).max(0.0)),
                    1.5,
                    pal.line.with_alpha(0.24),
                );
            }
            push_rect(
                ctx.cmds,
                Rect::new(sx - bw * 0.5, sy, bw, (inner_bot - sy).max(1.5)),
                1.5,
                col.with_alpha(if active { 0.46 } else { 0.30 }),
            );
            let d = cap_r + 0.6;
            ctx.cmds.push(Command::Polygon {
                points: vec![
                    Point::new(sx, sy - d),
                    Point::new(sx + d, sy),
                    Point::new(sx, sy + d),
                    Point::new(sx - d, sy),
                ],
                color: col,
            });
        }
        ExprLaneKind::Gain => {
            let delta = (sy - mid_y).abs();
            if delta > 0.75 {
                push_rect(
                    ctx.cmds,
                    Rect::new(sx - 2.0, sy.min(mid_y), 4.0, delta),
                    1.5,
                    col.with_alpha(if active { 0.85 } else { 0.68 }),
                );
                push_line(ctx.cmds, sx - 3.5, sy, sx + 3.5, sy, 1.75, col);
            } else {
                paint_center_ring(ctx, Point::new(sx, mid_y), cap_r, col, pal.raised);
            }
        }
        ExprLaneKind::Pan => {
            push_line(
                ctx.cmds,
                sx,
                mid_y,
                sx,
                sy,
                if active { 1.8 } else { 1.3 },
                col,
            );
            push_line(
                ctx.cmds,
                sx - 4.0,
                sy,
                sx + 4.0,
                sy,
                1.25,
                col.with_alpha(0.75),
            );
            paint_center_ring(ctx, Point::new(sx, sy), cap_r + 0.4, col, pal.raised);
        }
        ExprLaneKind::Timbre => {
            if note_has_lane_mpe_curve(note, lane) {
                paint_note_mpe_curve(ctx, ep, note, beat_w, lane, col, input);
            } else {
                let w = (ex - sx).max(0.5);
                push_rect(
                    ctx.cmds,
                    Rect::new(sx, sy, w, (inner_bot - sy).max(1.0)),
                    1.5,
                    col.with_alpha(if active { 0.20 } else { 0.12 }),
                );
                push_line(
                    ctx.cmds,
                    sx,
                    sy,
                    ex,
                    sy,
                    if active { 1.75 } else { 1.35 },
                    col,
                );
                push_line(ctx.cmds, sx, inner_bot, sx, sy, 1.25, col.with_alpha(0.75));
                ctx.cmds.push(Command::Circle {
                    center: Point::new(sx, sy),
                    radius: cap_r,
                    color: col,
                });
            }
        }
        ExprLaneKind::Pressure => {
            if note_has_lane_mpe_curve(note, lane) {
                paint_note_mpe_curve(ctx, ep, note, beat_w, lane, col, input);
            } else {
                let w = (ex - sx).max(0.5);
                push_rect(
                    ctx.cmds,
                    Rect::new(sx, sy, w, (inner_bot - sy).max(1.5)),
                    2.0,
                    col.with_alpha(if active { 0.30 } else { 0.18 }),
                );
                push_line(
                    ctx.cmds,
                    sx,
                    sy,
                    ex,
                    sy,
                    if active { 1.9 } else { 1.4 },
                    col,
                );
                ctx.cmds.push(Command::Circle {
                    center: Point::new(sx, sy),
                    radius: cap_r,
                    color: col,
                });
            }
        }
        ExprLaneKind::Pitch => {
            if note_has_lane_mpe_curve(note, lane) {
                paint_note_mpe_curve(ctx, ep, note, beat_w, lane, col, input);
            } else {
                let w = (ex - sx).max(0.5);
                let delta = (sy - mid_y).abs();
                if delta > 0.75 {
                    push_rect(
                        ctx.cmds,
                        Rect::new(sx, sy.min(mid_y), w, delta),
                        1.5,
                        col.with_alpha(if active { 0.26 } else { 0.16 }),
                    );
                    push_line(ctx.cmds, sx, mid_y, sx, sy, 1.4, col);
                    push_line(
                        ctx.cmds,
                        sx,
                        sy,
                        ex,
                        sy,
                        if active { 1.9 } else { 1.5 },
                        col,
                    );
                    ctx.cmds.push(Command::Circle {
                        center: Point::new(sx, sy),
                        radius: cap_r,
                        color: col,
                    });
                } else {
                    push_line(ctx.cmds, sx, mid_y, ex, mid_y, 1.2, col.with_alpha(0.55));
                    paint_center_ring(ctx, Point::new(sx, mid_y), cap_r, col, pal.raised);
                }
            }
        }
    }
}

pub(super) fn curve_paths(
    note: &MidiNoteVm,
    lane: ExprLaneKind,
    baseline: f32,
    map: impl Fn(f32, f32) -> Point,
) -> (PathData, PathData) {
    use purloom_core::{eval_curve_progress, SegmentCurve};
    let mut stroke = PathData::new();
    let mut fill = PathData::new();
    let Some(&(t, v)) = note.mpe_curve.first() else {
        return (fill, stroke);
    };
    let mut prev = map(t, v);
    stroke.move_to(prev);
    fill.move_to(Point::new(prev.x, baseline)).line_to(prev);
    for pair in note.mpe_curve.windows(2) {
        let (at, _) = pair[0];
        let (t, v) = pair[1];
        let next = map(t, v);
        let shape = note
            .envelopes
            .as_deref()
            .and_then(|env| {
                let source = env.points(lane);
                let tick = (at * env.length_ticks as f32).round() as i64;
                source
                    .binary_search_by_key(&tick, |bp| bp.offset_ticks.0)
                    .ok()
                    .map(|idx| source[idx].curve)
            })
            .unwrap_or_default();
        let mut add = |p| {
            stroke.line_to(p);
            fill.line_to(p);
        };
        match shape {
            SegmentCurve::Linear => {}
            SegmentCurve::Hold => add(Point::new(next.x, prev.y)),
            _ => {
                let steps = ((next.x - prev.x) / 3.).ceil().clamp(4., 48.) as usize;
                for i in 1..steps {
                    let t = i as f32 / steps as f32;
                    let u = eval_curve_progress(f64::from(t), shape) as f32;
                    add(Point::new(
                        prev.x + (next.x - prev.x) * t,
                        prev.y + (next.y - prev.y) * u,
                    ));
                }
            }
        }
        add(next);
        prev = next;
    }
    fill.line_to(Point::new(prev.x, baseline)).close();
    (fill, stroke)
}

fn paint_note_mpe_curve(
    ctx: &mut PaintCtx<'_>,
    ep: Rect,
    note: &MidiNoteVm,
    beat_w: f32,
    lane: ExprLaneKind,
    col: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    let baseline = expr_norm_to_y(ep, if expr_lane_is_bipolar(lane) { 0.5 } else { 0. });
    let (fill_p, stroke_p) = curve_paths(note, lane, baseline, |tn, val| {
        Point::new(expression_x(ep, note, beat_w, tn), expr_norm_to_y(ep, val))
    });
    ctx.cmds.push(Command::Path {
        path: Arc::new(fill_p),
        fill: Some(col.with_alpha(if note.selected { 0.22 } else { 0.14 })),
        stroke: None,
    });
    let mut st = StrokeStyle::new(if note.selected { 1.75 } else { 1.35 }, col);
    st.cap = LineCapStyle::Round;
    st.join = LineJoinStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(stroke_p),
        fill: None,
        stroke: Some(st),
    });
    for (pt_idx, &(tn, val)) in note.mpe_curve.iter().enumerate() {
        let px = expression_x(ep, note, beat_w, tn);
        let py = expr_norm_to_y(ep, finite_clamp(val, 0.0, 1.0, 0.5));
        let pid = ID_PR_EXPR_POINT_BASE.child(expr_point_child_id(note.id, pt_idx));
        let pt_hov = input.hovered() == Some(pid) || input.is_dragging(pid);
        paint_center_ring(
            ctx,
            Point::new(px, py),
            if pt_hov { 3.5 } else { 2.4 },
            col,
            pal.raised,
        );
    }
}

fn paint_center_ring(ctx: &mut PaintCtx<'_>, center: Point, r: f32, stroke: Color, fill: Color) {
    ctx.cmds.push(Command::Circle {
        center,
        radius: r,
        color: fill,
    });
    ctx.cmds.push(Command::Arc {
        center,
        radius: r,
        start: 0.0,
        sweep: std::f32::consts::TAU,
        width: 1.5,
        color: stroke,
    });
}

fn format_pan_value(pan: f32) -> String {
    if pan.abs() < 0.01 {
        "C".to_owned()
    } else if pan > 0.0 {
        format!("R{:.0}", pan * 100.0)
    } else {
        format!("L{:.0}", -pan * 100.0)
    }
}

pub(crate) fn note_expr_reading(lane: ExprLaneKind, note: &MidiNoteVm) -> String {
    match lane {
        ExprLaneKind::Velocity => note.velocity.to_string(),
        ExprLaneKind::Chance => format!("{:.0}%", note.chance * 100.0),
        ExprLaneKind::Gain => format!("{:+.1} dB", note.gain_db),
        ExprLaneKind::Pan => format_pan_value(note.pan),
        ExprLaneKind::Timbre => format!("{:.0}%", note.timbre * 100.0),
        ExprLaneKind::Pressure => format!("{:.0}%", note.pressure * 100.0),
        ExprLaneKind::Pitch => format!("{:+.1} st", note.pitch_bend_cents / 100.0),
    }
}

fn format_group_expr(notes: &[&MidiNoteVm], lane: ExprLaneKind) -> String {
    let count = notes.len().max(1) as f32;
    match lane {
        ExprLaneKind::Velocity => {
            let vmin = notes.iter().map(|n| n.velocity).min().unwrap_or(0);
            let vmax = notes.iter().map(|n| n.velocity).max().unwrap_or(0);
            if vmin == vmax {
                format!("力度 {vmin}")
            } else {
                format!("力度 {vmin}–{vmax}")
            }
        }
        ExprLaneKind::Chance => {
            format!(
                "概率 {:.0}%",
                notes.iter().map(|n| n.chance * 100.0).sum::<f32>() / count
            )
        }
        ExprLaneKind::Gain => {
            format!(
                "增益 {:+.1} dB",
                notes.iter().map(|n| n.gain_db).sum::<f32>() / count
            )
        }
        ExprLaneKind::Pan => format!(
            "声像 {}",
            format_pan_value(notes.iter().map(|n| n.pan).sum::<f32>() / count)
        ),
        ExprLaneKind::Timbre => {
            format!(
                "音色 {:.0}%",
                notes.iter().map(|n| n.timbre * 100.0).sum::<f32>() / count
            )
        }
        ExprLaneKind::Pressure => {
            format!(
                "压力 {:.0}%",
                notes.iter().map(|n| n.pressure * 100.0).sum::<f32>() / count
            )
        }
        ExprLaneKind::Pitch => {
            format!(
                "音高 {:+.1} st",
                notes
                    .iter()
                    .map(|n| n.pitch_bend_cents / 100.0)
                    .sum::<f32>()
                    / count
            )
        }
    }
}

pub(crate) fn breakpoint_reading(lane: ExprLaneKind, norm: f32) -> String {
    if lane == ExprLaneKind::Pitch {
        format!("{:+.1} st", expr_norm_to_value(lane, norm) / 100.)
    } else {
        format!("{:.0}%", norm * 100.)
    }
}

fn hovered_expression(
    vm: &StudioViewModel,
    input: &InputState,
    lane: ExprLaneKind,
    compact: bool,
) -> Option<String> {
    let id = input.captured().or_else(|| input.hovered())?;
    for note in &vm.midi_notes {
        let stem = ID_PR_EXPR_STEM_BASE.child(note.id);
        let pitch = || pitch_label(note.pitch).unwrap_or_else(|| format!("#{}", note.pitch));
        if note_has_lane_mpe_curve(note, lane) {
            for (idx, &(_, value)) in note.mpe_curve.iter().enumerate() {
                if (idx == 0 && id == stem)
                    || id == ID_PR_EXPR_POINT_BASE.child(expr_point_child_id(note.id, idx))
                {
                    return Some(format!("{} · {}", pitch(), breakpoint_reading(lane, value)));
                }
            }
        }
        if id == stem {
            let value = note_expr_reading(lane, note);
            let text = if compact {
                format!("{} · {value}", pitch())
            } else {
                format!("{} · {} {value}", pitch(), lane_label(lane))
            };
            return Some(text);
        }
    }
    None
}

fn paint_expr_summary_badge(
    ctx: &mut PaintCtx<'_>,
    ep: Rect,
    vm: &StudioViewModel,
    input: &InputState,
    lane: ExprLaneKind,
    lane_col: Color,
) {
    let hovered = hovered_expression(vm, input, lane, ep.width < 128.);
    let is_hovered = hovered.is_some();
    let badge_txt = if let Some(text) = hovered {
        text
    } else {
        let sel: Vec<&MidiNoteVm> = vm.midi_notes.iter().filter(|n| n.selected).collect();
        let target: Vec<&MidiNoteVm> = if sel.is_empty() {
            vm.midi_notes.iter().collect()
        } else {
            sel
        };
        if target.is_empty() {
            return;
        }
        format_group_expr(&target, lane)
    };

    let pal = ctx.palette;
    let (tw, _) = ctx.text.measure(&badge_txt, &type_scale::CAPTION_10);
    let pill_w = (tw + 12.0).clamp(60.0, ep.width);
    let pill = Rect::new(ep.right() - pill_w, ep.y + 1.0, pill_w, 18.0);
    if ep.width - pill_w > 136.0 {
        let count = vm.midi_notes.iter().filter(|n| n.selected).count();
        let stats = format!("{} 个音符 · 已选 {count}", vm.midi_notes.len());
        ctx.text.draw_label(
            &stats,
            &type_scale::CAPTION_10,
            Rect::new(ep.x, ep.y, ep.width - pill_w - 10.0, ep.height),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }
    let bg = if is_hovered {
        pal.select
    } else {
        pal.sheet.mix(lane_col, 0.14)
    };
    push_rect(ctx.cmds, pill, radius::CHIP, bg);
    ctx.text.draw_label(
        &badge_txt,
        &type_scale::CAPTION_10,
        pill,
        TextAlign::Center,
        if is_hovered { pal.on_primary } else { pal.ink },
        ctx.cmds,
    );
}

fn paint_automation_section(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    input: &InputState,
    track_color: Color,
    ph_norm: Option<f32>,
    overlay: &mut Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let lo = layout.lower_sheet;
    let ap = layout.auto_plot;
    if ap.height <= 2.0 || ap.width <= 2.0 {
        return;
    }

    let hdr_y = ap.y - 20.0;
    if vm.pr_expr_visible {
        push_line(ctx.cmds, lo.x, hdr_y, lo.right(), hdr_y, 1.0, pal.line);
    }
    ctx.text.draw_label(
        "轨道自动化",
        &type_scale::SMALL_10_5,
        Rect::new(lo.x + 10.0, hdr_y + 2.0, 66.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    let tr = vm.piano_roll_track();
    let scale = tr.map_or(AutoScale::Gain, |t| t.auto_scale());
    let auto_pts: &[AutoPointVm] = if vm.piano_roll_auto.is_empty() {
        tr.map_or(&[], |t| t.auto_points.as_slice())
    } else {
        &vm.piano_roll_auto
    };
    let label = tr
        .map(|t| automation_label(&t.auto_label))
        .filter(|label| !label.is_empty())
        .unwrap_or("音量");
    let hovered = input.hovered() == Some(ID_PR_AUTO_PLOT) || input.is_dragging(ID_PR_AUTO_PLOT);
    let hdr = if let Some(pointer) = input.pointer.filter(|_| hovered) {
        let (_, norm) = auto_point_at(ap, layout.clip_start_beat, layout.clip_beats, pointer);
        format!("{label} · {}", scale.reading(scale.value(norm)))
    } else if auto_pts.is_empty() {
        format!("{label} · 未写入")
    } else {
        format!("{label} · {} 个点", auto_pts.len())
    };
    ctx.text.draw_label(
        &hdr,
        &type_scale::CAPTION_10,
        Rect::new(lo.x + 78.0, hdr_y + 2.0, (lo.width - 88.0).max(0.0), 18.0),
        TextAlign::End,
        if hovered { pal.ink } else { pal.muted },
        ctx.cmds,
    );

    let axis_x = lo.x + EXPR_AXIS_X_OFFSET;
    let labels = match scale {
        AutoScale::Gain => ["+12", "0 dB", "−∞"],
        AutoScale::Pan => ["R", "C", "L"],
        AutoScale::Param => ["100%", "50%", "0%"],
    };
    for (i, label) in labels.iter().enumerate() {
        if i == 1 && ap.height < 36.0 {
            continue;
        }
        let y = ap.y + i as f32 * (ap.height - 12.).max(0.) * 0.5;
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(axis_x, y, EXPR_AXIS_W, 12.),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }
    push_rrect(
        ctx.cmds,
        ap,
        radius::CHIP,
        pal.well.with_alpha(0.32),
        1.0,
        if hovered {
            track_color.with_alpha(0.65)
        } else {
            pal.line.with_alpha(0.65)
        },
    );

    ctx.cmds.push(Command::PushRoundedClip {
        rect: ap,
        radius: radius::CHIP,
    });
    paint_plot_bar_guides(ctx, ap, layout);
    push_line(
        ctx.cmds,
        ap.x,
        ap.center().y,
        ap.right(),
        ap.center().y,
        0.5,
        pal.line.with_alpha(0.35),
    );

    let clip_start_tick = f64::from(layout.clip_start_beat) * PPQ;
    let clip_len_ticks = (f64::from(layout.clip_beats) * PPQ).max(1.0);
    let sampled = sample_auto_curve(auto_pts, clip_start_tick, clip_len_ticks);
    let pad_x = 4.5_f32.min(ap.width * 0.12);
    let (inner_bot, inner_h) = auto_vertical_span(ap);
    let project =
        |tx: f32, ty: f32| Point::new(ap.x + tx * ap.width, inner_bot - scale.norm(ty) * inner_h);
    let curve_col = track_color.mix(pal.select, 0.35);

    if !sampled.is_empty() {
        let mut fill_p = PathData::new();
        let mut stroke_p = PathData::new();
        fill_p.move_to(Point::new(ap.x, ap.bottom()));
        for (i, &(tx, ty, _)) in sampled.iter().enumerate() {
            let p = project(tx, ty);
            if i == 0 {
                stroke_p.move_to(p);
            } else {
                stroke_p.line_to(p);
            }
            fill_p.line_to(p);
        }
        fill_p.line_to(Point::new(ap.right(), ap.bottom()));
        fill_p.close();
        ctx.cmds.push(Command::Path {
            path: Arc::new(fill_p),
            fill: Some(curve_col.with_alpha(0.20)),
            stroke: None,
        });
        let mut st = StrokeStyle::new(1.6, curve_col);
        st.cap = LineCapStyle::Round;
        st.join = LineJoinStyle::Round;
        ctx.cmds.push(Command::Path {
            path: Arc::new(stroke_p),
            fill: None,
            stroke: Some(st),
        });
        for &(tx, ty, is_real) in &sampled {
            if is_real {
                let mut p = project(tx, ty);
                p.x = p.x.clamp(ap.x + pad_x, ap.right() - pad_x);
                paint_center_ring(ctx, p, 3.0, curve_col, pal.raised);
            }
        }
    } else {
        ctx.text.draw_label(
            "点击或拖动绘制自动化曲线",
            &type_scale::CAPTION_10,
            ap,
            TextAlign::Center,
            pal.muted.with_alpha(0.75),
            ctx.cmds,
        );
    }

    paint_playhead_hairline(ctx, ap, ph_norm, overlay);
    ctx.cmds.push(Command::PopClip);
}

/// Samples automation points over `[clip_start_tick, clip_start_tick + clip_len_ticks]` into
/// `(norm_x, value, is_real_breakpoint)` with linear interpolation at clip edges.
fn sample_auto_curve(
    pts: &[AutoPointVm],
    clip_start_tick: f64,
    clip_len_ticks: f64,
) -> Vec<(f32, f32, bool)> {
    let mut sorted: Vec<(f64, f32)> = pts
        .iter()
        .filter(|p| p.tick.is_finite() && p.value.is_finite())
        .map(|p| (p.tick, p.value))
        .collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let clip_end_tick = clip_start_tick + clip_len_ticks;
    let from = sorted.partition_point(|&(t, _)| t < clip_start_tick);
    let to = sorted.partition_point(|&(t, _)| t <= clip_end_tick);
    let visible = &sorted[from..to];
    let mut out = Vec::with_capacity(visible.len() + 2);
    if visible.first().is_none_or(|&(t, _)| t > clip_start_tick) {
        out.push((0.0, eval_sorted_auto(&sorted, clip_start_tick), false));
    }
    for &(tick, value) in visible {
        out.push((
            ((tick - clip_start_tick) / clip_len_ticks) as f32,
            value,
            true,
        ));
    }
    if visible.last().is_none_or(|&(t, _)| t < clip_end_tick) {
        out.push((1.0, eval_sorted_auto(&sorted, clip_end_tick), false));
    }
    out
}

fn eval_sorted_auto(sorted: &[(f64, f32)], tick: f64) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    if tick <= sorted[0].0 {
        return sorted[0].1;
    }
    let last = sorted[sorted.len() - 1];
    if tick >= last.0 {
        return last.1;
    }
    for win in sorted.windows(2) {
        let (t0, v0) = win[0];
        let (t1, v1) = win[1];
        if (t0..=t1).contains(&tick) {
            let frac = ((tick - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0) as f32;
            return v0 + (v1 - v0) * frac;
        }
    }
    last.1
}
