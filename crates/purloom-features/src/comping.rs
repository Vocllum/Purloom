//! Tide-grade Comping Editor (`03_comp_tide.png`): Master Comp stitched lane with crossfade
//! markers, Take swipe lanes with accurately aligned active regions & real peak waveforms,
//! per-take audition/solo toggles, mode/toolbar controls, and bottom enlarged waveform zoom
//! (`comping_zoom.rs`) with `固化拼接` + Clay primary CTA `拼接为新片段`.

#[path = "comping_zoom.rs"]
mod zoom;

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, HighFreqOverlay, LineCapStyle, LineJoinStyle, PathData, PathVerb, Point, Rect,
    StrokeStyle,
};
use purloom_ui_core::{
    radius, type_scale, ClayBudget, CursorIcon, HitRegion, HitStack, InputState, Palette, Sense,
    TextAlign, WidgetId, Workspace, ZLayer, PPQ, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_layout_edit_outline, draw_pill_button, draw_segmented_control, draw_sheet, PaintCtx,
    PillVariant, SegmentItem, WidgetState,
};

use crate::snapshot::{ClipVm, CompTakeVm, CompToolMode, StudioViewModel};

pub use zoom::{
    ID_COMP_SCRUB_FADE_IN, ID_COMP_SCRUB_FADE_OUT, ID_COMP_SCRUB_GAIN, ID_COMP_SCRUB_XFADE,
    ID_COMP_ZOOM_SPECTRUM, ID_COMP_ZOOM_TRANSIENT, ID_COMP_ZOOM_WAVE, ID_COMP_ZOOM_ZERO,
};

pub const ID_COMP_FLATTEN: WidgetId = WidgetId::named("comp.flatten");
pub const ID_COMP_NEW_CLIP: WidgetId = WidgetId::named("comp.new_clip");
pub const ID_COMP_TAKE_BASE: WidgetId = WidgetId::named("comp.take");
pub const ID_COMP_TAKE_SOLO_BASE: WidgetId = WidgetId::named("comp.take.solo");
pub const ID_COMP_XFADE_BADGE: WidgetId = WidgetId::named("comp.xfade_badge");
pub const ID_COMP_XFADE_BADGE_BASE: WidgetId = WidgetId::named("comp.xfade_badge.seam");
pub const ID_COMP_MODE_COMP: WidgetId = WidgetId::named("comp.mode.comp");
pub const ID_COMP_MODE_AUDITION: WidgetId = WidgetId::named("comp.mode.audition");
pub const ID_COMP_MODE_TRIM: WidgetId = WidgetId::named("comp.mode.trim");
pub const ID_COMP_AUTO_XFADE: WidgetId = WidgetId::named("comp.toolbar.auto_xfade");
pub const ID_COMP_HIDE_UNUSED: WidgetId = WidgetId::named("comp.toolbar.hide_unused");
pub const ID_COMP_FOLLOW: WidgetId = WidgetId::named("comp.toolbar.follow");
pub const ID_COMP_AUDITION: WidgetId = WidgetId::named("comp.toolbar.audition");
pub const ID_COMP_RULER: WidgetId = WidgetId::named("comp.ruler");

pub(crate) const LABEL_COL_W: f32 = 112.0;

#[derive(Clone, Debug)]
pub(crate) struct CompSegmentSpan {
    pub take_id: u64,
    pub take_index: usize,
    pub start_norm: f32,
    pub end_norm: f32,
}

#[derive(Clone, Debug)]
pub struct CompLayout {
    pub upper_sheet: Rect,
    pub lower_sheet: Rect,
    pub toolbar: Rect,
    pub mode_seg: Rect,
    pub mode_rects: [Rect; 3],
    pub auto_xfade_btn: Rect,
    pub hide_unused_btn: Rect,
    pub follow_btn: Rect,
    pub audition_btn: Rect,
    pub ruler_rect: Rect,
    pub master_lane: Rect,
    pub take_lanes: Vec<(u64, Rect)>,
    pub take_solo_btns: Vec<(u64, Rect)>,
    pub xfade_anchor: Rect,
    pub xfade_badges: Vec<(usize, Rect)>,
    pub flatten_btn: Rect,
    pub new_clip_btn: Rect,
    pub zoom_tab_seg: Rect,
    pub zoom_tab_rects: [Rect; 3],
    pub scrub_gain: Rect,
    pub scrub_fade_in: Rect,
    pub scrub_fade_out: Rect,
    pub scrub_xfade: Rect,
    pub zoom_wave: Rect,
    pub origin_tick: f64,
    pub span_ticks: f64,
    pub start_bar: u32,
    pub span_bars: u32,
    pub take_cursor: CursorIcon,
}

/// True only for the `Quiet Hours` showcase fixture where `active_ranges` holds relative bar
/// offsets `(0.0..8.0)` and no take lane references a real `Studio` clip (`source_clip_id == None`).
/// Real `Studio` projects project `active_ranges` in absolute beats (`tick / PPQ`).
pub(crate) fn is_showcase_bar_ranges(vm: &StudioViewModel) -> bool {
    vm.project_title == "Quiet Hours"
        && !vm.comp_takes.is_empty()
        && vm.comp_takes.iter().all(|t| t.source_clip_id.is_none())
}

pub(crate) fn comp_reference_clip(vm: &StudioViewModel) -> Option<&ClipVm> {
    vm.comp_takes
        .iter()
        .filter_map(|t| t.source_clip_id)
        .find_map(|cid| vm.clips.iter().find(|c| c.id == cid))
        .or_else(|| {
            vm.selected_clip()
                .filter(|c| c.track_id == vm.selected_track_id)
        })
        .or_else(|| vm.clips.iter().find(|c| c.track_id == vm.selected_track_id))
        .or_else(|| vm.selected_clip())
}

/// Computes `(origin_tick, span_ticks)` for the comp timeline in project ticks.
pub(crate) fn comp_time_span(vm: &StudioViewModel) -> (f64, f64) {
    let bar_ticks = vm.bar_ticks().max(1.0);
    if is_showcase_bar_ranges(vm) {
        let ref_clip = comp_reference_clip(vm);
        let origin = ref_clip.map_or(0.0, |c| c.start_tick.max(0.0));
        let clip_len = ref_clip.map_or(8.0 * bar_ticks, |c| c.length_ticks.max(bar_ticks));
        let max_bar = vm
            .comp_takes
            .iter()
            .flat_map(|t| t.active_ranges.iter().map(|&(_, e)| e))
            .filter(|v| v.is_finite())
            .fold(0.0_f32, f32::max);
        let span = clip_len.max(f64::from(max_bar) * bar_ticks).max(bar_ticks);
        return (origin, span);
    }

    let mut min_tick = f64::INFINITY;
    let mut max_tick = f64::NEG_INFINITY;
    for take in &vm.comp_takes {
        if let Some(cid) = take.source_clip_id {
            if let Some(clip) = vm.clips.iter().find(|c| c.id == cid) {
                let s = clip.start_tick.max(0.0);
                let e = (s + clip.length_ticks.max(1.0)).max(s);
                min_tick = min_tick.min(s);
                max_tick = max_tick.max(e);
            }
        }
        for &(sb, eb) in &take.active_ranges {
            let s = f64::from(sb) * PPQ;
            let e = f64::from(eb) * PPQ;
            if s.is_finite() && e.is_finite() && e > s {
                min_tick = min_tick.min(s.max(0.0));
                max_tick = max_tick.max(e.max(0.0));
            }
        }
    }
    if min_tick.is_finite() && max_tick.is_finite() && max_tick > min_tick {
        let origin = min_tick.max(0.0);
        let span = (max_tick - origin).max(bar_ticks);
        return (origin, span);
    }

    if let Some(clip) = comp_reference_clip(vm) {
        return (clip.start_tick.max(0.0), clip.length_ticks.max(bar_ticks));
    }

    (0.0, 8.0 * bar_ticks)
}

/// Converts a `CompTakeVm::active_ranges` entry to normalized `[0.0, 1.0]` lane coordinates,
/// resolving the 4x beats-vs-bars unit difference between real `Studio` projects and showcase.
pub(crate) fn comp_range_to_norm(
    vm: &StudioViewModel,
    origin_tick: f64,
    span_ticks: f64,
    range: (f32, f32),
) -> (f32, f32) {
    let span = span_ticks.max(1.0);
    let (s, e) = (f64::from(range.0), f64::from(range.1));
    if !s.is_finite() || !e.is_finite() {
        return (0.0, 0.0);
    }
    let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
    let (s_tick, e_tick) = if is_showcase_bar_ranges(vm) {
        let bar_ticks = vm.bar_ticks().max(1.0);
        (origin_tick + lo * bar_ticks, origin_tick + hi * bar_ticks)
    } else {
        (lo * PPQ, hi * PPQ)
    };
    let sn = ((s_tick - origin_tick) / span).clamp(0.0, 1.0) as f32;
    let en = ((e_tick - origin_tick) / span).clamp(0.0, 1.0) as f32;
    (sn, en)
}

/// Maps a `CompTakeVm::active_ranges` entry to absolute project ticks `(start_tick, end_tick)`.
pub fn comp_range_to_ticks(
    vm: &StudioViewModel,
    layout: &CompLayout,
    range: (f32, f32),
) -> (f64, f64) {
    let (s, e) = (f64::from(range.0), f64::from(range.1));
    if !s.is_finite() || !e.is_finite() {
        return (layout.origin_tick, layout.origin_tick);
    }
    let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
    if is_showcase_bar_ranges(vm) {
        let bar_ticks = vm.bar_ticks().max(1.0);
        (
            layout.origin_tick + lo * bar_ticks,
            layout.origin_tick + hi * bar_ticks,
        )
    } else {
        (lo * PPQ, hi * PPQ)
    }
}

/// Converts absolute project ticks `(start_tick, end_tick)` back into `CompTakeVm::active_ranges`
/// units for optimistic UI updates.
pub fn comp_ticks_to_range(
    vm: &StudioViewModel,
    layout: &CompLayout,
    start_tick: f64,
    end_tick: f64,
) -> (f32, f32) {
    let (lo, hi) = if start_tick <= end_tick {
        (start_tick, end_tick)
    } else {
        (end_tick, start_tick)
    };
    if is_showcase_bar_ranges(vm) {
        let bar_ticks = vm.bar_ticks().max(1.0);
        (
            ((lo - layout.origin_tick) / bar_ticks) as f32,
            ((hi - layout.origin_tick) / bar_ticks) as f32,
        )
    } else {
        ((lo / PPQ) as f32, (hi / PPQ) as f32)
    }
}

/// Maps pointer X inside `master_lane` / `take_lanes` to a clamped absolute project tick.
pub fn comp_x_to_tick(layout: &CompLayout, x: f32) -> f64 {
    let w = layout.master_lane.width.max(1.0);
    let norm = f64::from(((x - layout.master_lane.x) / w).clamp(0.0, 1.0));
    layout.origin_tick + norm * layout.span_ticks
}

/// Maps pointer X inside `zoom_wave` to a clamped absolute project tick.
pub fn comp_zoom_x_to_tick(layout: &CompLayout, x: f32) -> f64 {
    let w = layout.zoom_wave.width.max(1.0);
    let norm = f64::from(((x - layout.zoom_wave.x) / w).clamp(0.0, 1.0));
    layout.origin_tick + norm * layout.span_ticks
}

pub(crate) fn collect_comp_segments(
    vm: &StudioViewModel,
    origin_tick: f64,
    span_ticks: f64,
) -> Vec<CompSegmentSpan> {
    let mut out = Vec::new();
    for take in &vm.comp_takes {
        for &range in &take.active_ranges {
            let (s_norm, e_norm) = comp_range_to_norm(vm, origin_tick, span_ticks, range);
            if e_norm > s_norm + 1e-4 {
                out.push(CompSegmentSpan {
                    take_id: take.id,
                    take_index: take.index,
                    start_norm: s_norm,
                    end_norm: e_norm,
                });
            }
        }
    }
    out.sort_by(|a, b| a.start_norm.total_cmp(&b.start_norm));
    out
}

pub(crate) fn slice_peaks(peaks: &[(f32, f32)], s_norm: f32, e_norm: f32) -> &[(f32, f32)] {
    if peaks.is_empty() {
        return &[];
    }
    let n = peaks.len();
    let i0 = ((s_norm.clamp(0.0, 1.0) * n as f32).floor() as usize).min(n.saturating_sub(1));
    let i1 = ((e_norm.clamp(0.0, 1.0) * n as f32).ceil() as usize).clamp(i0 + 1, n);
    &peaks[i0..i1]
}

fn visible_takes(vm: &StudioViewModel) -> Vec<&CompTakeVm> {
    let any_used = vm.comp_takes.iter().any(|t| !t.active_ranges.is_empty());
    vm.comp_takes
        .iter()
        .filter(|t| !vm.comp_hide_unused || !any_used || !t.active_ranges.is_empty() || t.solo)
        .collect()
}

pub fn layout_comping(rect: Rect, vm: &StudioViewModel) -> CompLayout {
    let gap = 8.0;
    let upper_h = (rect.height * 0.68).max(320.0);
    let upper_sheet = Rect::new(rect.x, rect.y, rect.width, upper_h);
    let lower_sheet = Rect::new(
        rect.x,
        upper_sheet.bottom() + gap,
        rect.width,
        (rect.height - upper_h - gap).max(160.0),
    );

    let toolbar = Rect::new(upper_sheet.x, upper_sheet.y, upper_sheet.width, 40.0);
    let mode_seg = Rect::new(toolbar.x + 10.0, toolbar.y + 8.0, 144.0, 24.0);
    let mw = (mode_seg.width - 4.0) / 3.0;
    let mode_rects = [
        Rect::new(mode_seg.x + 2.0, mode_seg.y + 2.0, mw, 20.0),
        Rect::new(mode_seg.x + 2.0 + mw, mode_seg.y + 2.0, mw, 20.0),
        Rect::new(mode_seg.x + 2.0 + mw * 2.0, mode_seg.y + 2.0, mw, 20.0),
    ];

    let ty = toolbar.y + 9.0;
    let auto_xfade_btn = Rect::new(toolbar.x + 162.0, ty, 90.0, 22.0);
    let hide_unused_btn = Rect::new(auto_xfade_btn.right() + 6.0, ty, 66.0, 22.0);
    let follow_btn = Rect::new(hide_unused_btn.right() + 6.0, ty, 46.0, 22.0);
    let audition_btn = Rect::new(follow_btn.right() + 6.0, ty, 46.0, 22.0);

    let lane_x = upper_sheet.x + LABEL_COL_W;
    let lane_w = (upper_sheet.width - LABEL_COL_W - 12.0).max(80.0);
    let ruler_rect = Rect::new(lane_x, toolbar.bottom(), lane_w, 26.0);
    let master_lane = Rect::new(lane_x, upper_sheet.y + 66.0, lane_w, 56.0);

    let visible = visible_takes(vm);
    let takes_top = master_lane.bottom() + 8.0;
    let count = visible.len().max(1);
    let take_h = ((upper_sheet.bottom() - takes_top - 10.0) / count as f32).clamp(44.0, 92.0);
    let mut take_lanes = Vec::with_capacity(visible.len());
    let mut take_solo_btns = Vec::with_capacity(visible.len());
    for (i, t) in visible.iter().enumerate() {
        let tr = Rect::new(lane_x, takes_top + i as f32 * take_h, lane_w, take_h - 4.0);
        take_lanes.push((t.id, tr));
        take_solo_btns.push((
            t.id,
            Rect::new(upper_sheet.x + LABEL_COL_W - 26.0, tr.y + 4.0, 20.0, 18.0),
        ));
    }

    let bar_ticks = vm.bar_ticks().max(1.0);
    let (origin_tick, span_ticks) = comp_time_span(vm);
    let start_bar = (origin_tick / bar_ticks).floor().max(0.0) as u32 + 1;
    let span_bars = (span_ticks / bar_ticks).ceil().max(1.0) as u32;
    let segments = collect_comp_segments(vm, origin_tick, span_ticks);

    let mut xfade_badges = Vec::new();
    for seg in &segments {
        if (0.005..0.995).contains(&seg.start_norm) {
            let sx = master_lane.x + seg.start_norm * master_lane.width;
            let idx = xfade_badges.len();
            xfade_badges.push((idx, Rect::new(sx - 8.0, master_lane.y + 1.0, 16.0, 16.0)));
        }
    }
    let xfade_anchor = xfade_badges.first().map_or_else(
        || {
            let sx = master_lane.x + (2.25_f32 / 8.0_f32) * master_lane.width;
            Rect::new(sx - 8.0, master_lane.y + 1.0, 16.0, 16.0)
        },
        |&(_, r)| r,
    );

    let zoom_l = zoom::layout_zoom_sheet(lower_sheet);
    let take_cursor = match vm.comp_mode {
        CompToolMode::Comp => CursorIcon::Crosshair,
        CompToolMode::Audition => CursorIcon::Pointer,
        CompToolMode::Trim => CursorIcon::ResizeEw,
    };

    CompLayout {
        upper_sheet,
        lower_sheet,
        toolbar,
        mode_seg,
        mode_rects,
        auto_xfade_btn,
        hide_unused_btn,
        follow_btn,
        audition_btn,
        ruler_rect,
        master_lane,
        take_lanes,
        take_solo_btns,
        xfade_anchor,
        xfade_badges,
        flatten_btn: zoom_l.flatten_btn,
        new_clip_btn: zoom_l.new_clip_btn,
        zoom_tab_seg: zoom_l.zoom_tab_seg,
        zoom_tab_rects: zoom_l.zoom_tab_rects,
        scrub_gain: zoom_l.scrub_gain,
        scrub_fade_in: zoom_l.scrub_fade_in,
        scrub_fade_out: zoom_l.scrub_fade_out,
        scrub_xfade: zoom_l.scrub_xfade,
        zoom_wave: zoom_l.zoom_wave,
        origin_tick,
        span_ticks,
        start_bar,
        span_bars,
        take_cursor,
    }
}

pub fn register_comping_hits(layout: &CompLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_COMP_MODE_COMP, layout.mode_rects[0]),
        (ID_COMP_MODE_AUDITION, layout.mode_rects[1]),
        (ID_COMP_MODE_TRIM, layout.mode_rects[2]),
        (ID_COMP_AUTO_XFADE, layout.auto_xfade_btn),
        (ID_COMP_HIDE_UNUSED, layout.hide_unused_btn),
        (ID_COMP_FOLLOW, layout.follow_btn),
        (ID_COMP_AUDITION, layout.audition_btn),
    ] {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::HOVER | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }

    hits.add(
        HitRegion::new(
            ID_COMP_RULER,
            layout.ruler_rect,
            Sense::CLICK | Sense::DRAG | Sense::HOVER,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );

    hits.add(
        HitRegion::new(
            ID_COMP_XFADE_BADGE,
            layout.xfade_anchor,
            Sense::CLICK | Sense::HOVER | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer)
        .slop(SMALL_TARGET_SLOP),
    );
    for &(seam_idx, r) in layout.xfade_badges.iter().skip(1) {
        hits.add(
            HitRegion::new(
                ID_COMP_XFADE_BADGE_BASE.child(seam_idx as u64),
                r,
                Sense::CLICK | Sense::HOVER,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .slop(SMALL_TARGET_SLOP),
        );
    }

    hits.push_clip(layout.upper_sheet);
    for &(tid, tr) in &layout.take_lanes {
        hits.add(
            HitRegion::new(
                ID_COMP_TAKE_BASE.child(tid),
                tr,
                Sense::CLICK | Sense::DRAG | Sense::HOVER | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(layout.take_cursor),
        );
    }
    for &(tid, sr) in &layout.take_solo_btns {
        hits.add(
            HitRegion::new(
                ID_COMP_TAKE_SOLO_BASE.child(tid),
                sr,
                Sense::CLICK | Sense::HOVER | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .auto_slop(),
        );
    }
    hits.pop_clip();

    zoom::register_zoom_hits(layout, hits);
}

pub fn paint_comping(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    clay_budget: &mut ClayBudget,
    input: &InputState,
) {
    paint_comping_with_overlay(ctx, layout, vm, ws, clay_budget, input, None);
}

pub fn paint_comping_with_overlay(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    clay_budget: &mut ClayBudget,
    input: &InputState,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let track_col = vm.track_color(vm.selected_track_id, ctx.theme);
    let segments = collect_comp_segments(vm, layout.origin_tick, layout.span_ticks);

    // 1. Upper Comp & Take Lanes Sheet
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

    paint_comp_toolbar(ctx, layout, vm, input);
    paint_comp_ruler(ctx, layout, vm);
    paint_master_comp_lane(ctx, layout, vm, track_col, &segments, input);
    paint_take_lanes(ctx, layout, vm, track_col, input);

    // Playhead vertical line
    let ph_norm = (vm.playhead_tick - layout.origin_tick) / layout.span_ticks.max(1.0);
    if (0.0..=1.0).contains(&ph_norm) {
        let ph_x = layout.master_lane.x + ph_norm as f32 * layout.master_lane.width;
        let ph_top = layout.toolbar.bottom() + 14.0;
        let ph_bot = up.bottom() - 4.0;
        if let Some(ov) = overlay {
            ov.push_playhead(Rect::new(
                ph_x - 0.75,
                ph_top,
                1.5,
                (ph_bot - ph_top).max(0.0),
            ));
        } else {
            ctx.cmds.push(Command::Line {
                from: Point::new(ph_x, ph_top),
                to: Point::new(ph_x, ph_bot),
                width: 1.5,
                color: pal.playhead,
            });
        }
    }
    ctx.cmds.push(Command::PopClip);

    // 2. Lower Enlarged Waveform Zoom Sheet
    let zoom_cmd_start = ctx.cmds.len();
    zoom::paint_zoom_sheet(ctx, layout, vm, track_col, &segments, clay_budget, input);
    polish_zoom_fade_curves(ctx.cmds, zoom_cmd_start, layout.zoom_wave, pal);
}

fn color_approx_eq(a: Color, b: Color) -> bool {
    (a.r - b.r).abs() < 0.015
        && (a.g - b.g).abs() < 0.015
        && (a.b - b.b).abs() < 0.015
        && (a.a - b.a).abs() < 0.015
}

/// Replaces `zoom::paint_zoom_sheet`'s harsh `pal.ink` fade-in / fade-out stroke hooks (most
/// noticeable as a dark `\` arc at the right edge of `03_comp_tide.png`) with a subtle
/// theme-matched translucent fade wedge + bright rounded-cap accent curve stroke matching left
/// `淡入` and right `淡出`.
fn polish_zoom_fade_curves(
    cmds: &mut Vec<Command>,
    start_idx: usize,
    zw: Rect,
    pal: &Palette,
) {
    if start_idx >= cmds.len() {
        return;
    }
    let dark_fade = pal.ink.with_alpha(0.85);
    let wedge_color = pal.select.with_alpha(0.13);
    let mut accent_stroke = StrokeStyle::new(1.5, pal.select.with_alpha(0.88));
    accent_stroke.cap = LineCapStyle::Round;
    accent_stroke.join = LineJoinStyle::Round;

    let orig: Vec<Command> = cmds.drain(start_idx..).collect();
    for cmd in orig {
        if let Command::Path {
            ref path,
            fill: None,
            stroke: Some(ref stroke),
        } = cmd
        {
            if color_approx_eq(stroke.color, dark_fade) {
                if let [PathVerb::MoveTo(p0), PathVerb::QuadTo(ctrl, p1)] = path.verbs() {
                    if zw.contains(*p0) || zw.contains(*p1) {
                        let mut wedge = PathData::new();
                        if p0.y > p1.y {
                            // Left fade-in: top-left corner sits at (p0.x, p1.y).
                            wedge.move_to(Point::new(p0.x, p1.y));
                            wedge.line_to(*p0);
                            wedge.quad_to(*ctrl, *p1);
                            wedge.close();
                        } else {
                            // Right fade-out: top-right corner sits at (p1.x, p0.y).
                            wedge.move_to(*p0);
                            wedge.quad_to(*ctrl, *p1);
                            wedge.line_to(Point::new(p1.x, p0.y));
                            wedge.close();
                        }
                        cmds.push(Command::Path {
                            path: Arc::new(wedge),
                            fill: Some(wedge_color),
                            stroke: None,
                        });
                        cmds.push(Command::Path {
                            path: Arc::clone(path),
                            fill: None,
                            stroke: Some(accent_stroke.clone()),
                        });
                        continue;
                    }
                }
            }
        }
        cmds.push(cmd);
    }
}

fn paint_comp_toolbar(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let tb = layout.toolbar;
    ctx.cmds.push(Command::Rect {
        rect: tb,
        radius: 0.0,
        color: pal.sheet,
    });

    let mode_ids = [ID_COMP_MODE_COMP, ID_COMP_MODE_AUDITION, ID_COMP_MODE_TRIM];
    let active_mode = match vm.comp_mode {
        CompToolMode::Comp => 0,
        CompToolMode::Audition => 1,
        CompToolMode::Trim => 2,
    };
    let hovered_mode = mode_ids.iter().position(|&id| input.hovered() == Some(id));
    let pressed_mode = mode_ids.iter().position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.mode_seg,
        &[
            SegmentItem::text("Comp"),
            SegmentItem::text("试听"),
            SegmentItem::text("修剪"),
        ],
        active_mode,
        hovered_mode,
        pressed_mode,
        false,
    );

    let solo_active = vm.comp_audition || vm.comp_takes.iter().any(|t| t.solo);
    for (id, rect, lbl, active) in [
        (
            ID_COMP_AUTO_XFADE,
            layout.auto_xfade_btn,
            "自动交叉淡化",
            vm.comp_auto_xfade,
        ),
        (
            ID_COMP_HIDE_UNUSED,
            layout.hide_unused_btn,
            "隐藏未用",
            vm.comp_hide_unused,
        ),
        (ID_COMP_FOLLOW, layout.follow_btn, "跟随", vm.comp_follow),
        (ID_COMP_AUDITION, layout.audition_btn, "试听", solo_active),
    ] {
        let variant = if active {
            PillVariant::Tinted(pal.select)
        } else {
            PillVariant::Neutral
        };
        draw_pill_button(
            ctx,
            rect,
            Some(lbl),
            None,
            variant,
            WidgetState::from_input(id, input).active(active),
        );
    }

    let right_x = layout.audition_btn.right() + 10.0;
    let right_avail = (tb.right() - 10.0 - right_x).max(0.0);
    let tr_name = vm
        .selected_track()
        .map_or("未选择轨道", |t| t.name.as_str());
    let end_bar = layout.start_bar + layout.span_bars;
    if right_avail >= 340.0 {
        let take_summary = format!(
            "循环录音 {} 遍 · 交叉淡化 {:.0} ms",
            vm.comp_takes.len(),
            vm.comp_crossfade_ms
        );
        let summary_w = (right_avail * 0.48).min(210.0);
        ctx.text.draw_label(
            &take_summary,
            &type_scale::SMALL_10_5,
            Rect::new(right_x, tb.y, summary_w, tb.height),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        let banner = if let Some(c) = comp_reference_clip(vm) {
            format!(
                "• {}  {} · {}–{} 小节",
                tr_name, c.title, layout.start_bar, end_bar
            )
        } else {
            format!("• {} · {}–{} 小节", tr_name, layout.start_bar, end_bar)
        };
        ctx.text.draw_label(
            &banner,
            &type_scale::SMALL_10_5,
            Rect::new(
                right_x + summary_w + 6.0,
                tb.y,
                (right_avail - summary_w - 6.0).max(0.0),
                tb.height,
            ),
            TextAlign::End,
            pal.sub,
            ctx.cmds,
        );
    } else if right_avail >= 60.0 {
        let compact = format!(
            "{} 遍 · {:.0} ms · {} · {}–{} 小节",
            vm.comp_takes.len(),
            vm.comp_crossfade_ms,
            tr_name,
            layout.start_bar,
            end_bar
        );
        ctx.text.draw_label(
            &compact,
            &type_scale::SMALL_10_5,
            Rect::new(right_x, tb.y, right_avail, tb.height),
            TextAlign::End,
            pal.sub,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::Line {
        from: Point::new(tb.x, tb.bottom() - 0.5),
        to: Point::new(tb.right(), tb.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });
}

fn paint_comp_ruler(ctx: &mut PaintCtx<'_>, layout: &CompLayout, vm: &StudioViewModel) {
    let pal = ctx.palette;
    let ml = layout.master_lane;
    let rr = layout.ruler_rect;
    let beat_ticks = vm.beat_ticks().max(1.0);
    let beats_per_bar = vm.meter_num.max(1);
    let bar_ticks = (f64::from(beats_per_bar) * beat_ticks).max(1.0);
    let span_ticks = layout.span_ticks.max(1.0);
    let first_bar_idx = (layout.origin_tick / bar_ticks).floor().max(0.0) as u32;
    let last_bar_idx = ((layout.origin_tick + span_ticks) / bar_ticks)
        .ceil()
        .max(f64::from(first_bar_idx.saturating_add(1))) as u32;
    let total_bars = last_bar_idx.saturating_sub(first_bar_idx).max(1);
    let label_step = ((total_bars as f32 * 24.0) / ml.width.max(1.0))
        .ceil()
        .max(1.0) as u32;
    let beat_px = ((beat_ticks / span_ticks) as f32) * ml.width;
    let grid_bot = layout.upper_sheet.bottom() - 6.0;

    for b_idx in first_bar_idx..=last_bar_idx {
        let bar_tick = f64::from(b_idx) * bar_ticks;
        let norm = ((bar_tick - layout.origin_tick) / span_ticks) as f32;
        if (-0.0005..=1.0005).contains(&norm) {
            let bx = ml.x + norm.clamp(0.0, 1.0) * ml.width;
            if (b_idx - first_bar_idx) % label_step == 0 && norm <= 0.995 {
                let lbl = format!("{}", b_idx + 1);
                ctx.text.draw_label(
                    &lbl,
                    &type_scale::MONO_10_5,
                    Rect::new(bx + 3.0, layout.toolbar.bottom() + 4.0, 28.0, 18.0),
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
            }
            ctx.cmds.push(Command::Line {
                from: Point::new(bx, rr.bottom() - 8.0),
                to: Point::new(bx, rr.bottom()),
                width: 0.9,
                color: pal.line_strong.with_alpha(0.75),
            });
            ctx.cmds.push(Command::Line {
                from: Point::new(bx, ml.y),
                to: Point::new(bx, grid_bot),
                width: 0.75,
                color: pal.line.with_alpha(0.45),
            });
        }

        if beat_px >= 12.0 && b_idx < last_bar_idx {
            for beat_idx in 1..beats_per_bar {
                let beat_tick = bar_tick + f64::from(beat_idx) * beat_ticks;
                let b_norm = ((beat_tick - layout.origin_tick) / span_ticks) as f32;
                if !(0.0005..=0.9995).contains(&b_norm) {
                    continue;
                }
                let sub_x = ml.x + b_norm * ml.width;
                ctx.cmds.push(Command::Line {
                    from: Point::new(sub_x, rr.bottom() - 4.0),
                    to: Point::new(sub_x, rr.bottom()),
                    width: 0.65,
                    color: pal.line_strong.with_alpha(0.55),
                });
                ctx.cmds.push(Command::Line {
                    from: Point::new(sub_x, ml.y),
                    to: Point::new(sub_x, grid_bot),
                    width: 0.5,
                    color: pal.line.with_alpha(0.20),
                });
            }
        }
    }
}

fn paint_master_comp_lane(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    track_col: Color,
    segments: &[CompSegmentSpan],
    input: &InputState,
) {
    let pal = ctx.palette;
    let up = layout.upper_sheet;
    let ml = layout.master_lane;

    let solo_take = vm.comp_takes.iter().find(|t| t.solo);
    ctx.text.draw_label(
        "Comp",
        &type_scale::LABEL_12,
        Rect::new(up.x + 12.0, ml.y + 8.0, 68.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let master_sub = if let Some(st) = solo_take {
        format!("试听 T{}", st.index)
    } else if segments.is_empty() {
        "待拼接".to_owned()
    } else {
        format!("{} 段拼接", segments.len())
    };
    ctx.text.draw_label(
        &master_sub,
        &type_scale::CAPTION_10,
        Rect::new(up.x + 12.0, ml.y + 28.0, LABEL_COL_W - 18.0, 14.0),
        TextAlign::Start,
        if solo_take.is_some() {
            pal.playhead
        } else {
            pal.muted
        },
        ctx.cmds,
    );

    // Master lane well backing
    ctx.cmds.push(Command::RoundedRect {
        rect: ml,
        radii: [radius::CHIP; 4],
        fill: pal.sheet_2.with_alpha(0.45),
        border_width: 1.0,
        border_color: if solo_take.is_some() {
            pal.playhead.with_alpha(0.65)
        } else {
            pal.line.with_alpha(0.75)
        },
    });

    let wave_area = ml.inflate_xy(-1.0, -5.0);
    if let Some(st) = solo_take {
        if st.peaks.is_empty() {
            draw_empty_waveform_placeholder(ctx, wave_area, "当前试听轨暂无波形");
        } else {
            draw_waveform_ribbon(
                wave_area,
                &st.peaks,
                pal.playhead.with_alpha(0.85),
                ctx.cmds,
            );
        }
    } else {
        draw_stitched_comp_waveform(ctx, wave_area, vm, track_col, segments, 0.84, true);
    }

    // Crossfade seam lines, interactive × badges & take tags
    let mut interior_idx = 0_usize;
    for seg in segments {
        let sx = ml.x + seg.start_norm * ml.width;
        let is_interior = (0.005..0.995).contains(&seg.start_norm);
        if is_interior {
            let wid = if interior_idx == 0 {
                ID_COMP_XFADE_BADGE
            } else {
                ID_COMP_XFADE_BADGE_BASE.child(interior_idx as u64)
            };
            let hovered = input.hovered() == Some(wid);
            let pressed = input.is_pressed(wid);
            ctx.cmds.push(Command::Line {
                from: Point::new(sx, ml.y),
                to: Point::new(sx, ml.bottom()),
                width: if hovered { 2.0 } else { 1.5 },
                color: pal.select,
            });
            let badge = Rect::new(sx - 7.0, ml.y + 2.0, 14.0, 14.0);
            let filled = interior_idx == 0 || hovered || pressed;
            ctx.cmds.push(Command::RoundedRect {
                rect: badge,
                radii: [3.0; 4],
                fill: if pressed {
                    pal.select.mix(pal.ink, 0.15)
                } else if filled {
                    pal.select
                } else {
                    pal.raised
                },
                border_width: 1.0,
                border_color: pal.select,
            });
            ctx.text.draw_label(
                "×",
                &type_scale::CAPTION_10,
                badge,
                TextAlign::Center,
                if filled { pal.on_primary } else { pal.select },
                ctx.cmds,
            );
            interior_idx += 1;
        }
        let tag = format!("T{}", seg.take_index);
        ctx.text.draw_label(
            &tag,
            &type_scale::CAPTION_10,
            Rect::new(
                sx + if is_interior { 11.0 } else { 5.0 },
                ml.y + 3.0,
                26.0,
                14.0,
            ),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }

    // Fallback clickable badge when there are 0 interior seams yet (ensures Crossfade Peek is
    // always reachable from the Master Comp lane).
    if interior_idx == 0 {
        let hovered = input.hovered() == Some(ID_COMP_XFADE_BADGE);
        let pressed = input.is_pressed(ID_COMP_XFADE_BADGE);
        let badge = layout.xfade_anchor.inflate(-1.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: badge,
            radii: [3.0; 4],
            fill: if pressed || hovered {
                pal.select
            } else {
                pal.raised
            },
            border_width: 1.0,
            border_color: pal.select.with_alpha(0.8),
        });
        ctx.text.draw_label(
            "×",
            &type_scale::CAPTION_10,
            badge,
            TextAlign::Center,
            if pressed || hovered {
                pal.on_primary
            } else {
                pal.select
            },
            ctx.cmds,
        );
    }
}

fn paint_take_lanes(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    track_col: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    let up = layout.upper_sheet;

    if layout.take_lanes.is_empty() {
        let empty_r = Rect::new(
            layout.master_lane.x,
            layout.master_lane.bottom() + 14.0,
            layout.master_lane.width,
            (up.bottom() - layout.master_lane.bottom() - 24.0).max(48.0),
        );
        ctx.cmds.push(Command::RoundedRect {
            rect: empty_r,
            radii: [radius::CONTROL; 4],
            fill: pal.sheet_2.with_alpha(0.35),
            border_width: 1.0,
            border_color: pal.line.with_alpha(0.6),
        });
        ctx.text.draw_label(
            "暂无循环录音条 · 开启循环录音或导入多条 Take 以开始拼接",
            &type_scale::SMALL_10_5,
            empty_r,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
        return;
    }

    for (idx, &(tid, tr)) in layout.take_lanes.iter().enumerate() {
        let Some(take) = vm.comp_takes.iter().find(|t| t.id == tid) else {
            continue;
        };
        let take_wid = ID_COMP_TAKE_BASE.child(tid);
        let lane_hovered = input.hovered() == Some(take_wid);
        let lane_dragging = input.is_dragging(take_wid);

        ctx.cmds.push(Command::Line {
            from: Point::new(up.x + 8.0, tr.y - 2.0),
            to: Point::new(up.right() - 8.0, tr.y - 2.0),
            width: 1.0,
            color: pal.line,
        });

        ctx.text.draw_label(
            &take.label,
            &type_scale::LABEL_12,
            Rect::new(up.x + 12.0, tr.y + 4.0, LABEL_COL_W - 42.0, 16.0),
            TextAlign::Start,
            if take.solo { pal.playhead } else { pal.ink },
            ctx.cmds,
        );
        if let Some(&(_, solo_r)) = layout.take_solo_btns.get(idx) {
            let solo_wid = ID_COMP_TAKE_SOLO_BASE.child(tid);
            let solo_variant = if take.solo {
                PillVariant::Tinted(pal.playhead)
            } else {
                PillVariant::Ghost
            };
            draw_pill_button(
                ctx,
                solo_r,
                Some("S"),
                None,
                solo_variant,
                WidgetState::from_input(solo_wid, input).active(take.solo),
            );
        }
        ctx.text.draw_label(
            &take.subtitle,
            &type_scale::CAPTION_10,
            Rect::new(up.x + 12.0, tr.y + 21.0, LABEL_COL_W - 18.0, 14.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        if tr.height >= 48.0 {
            ctx.text.draw_label(
                &take.usage_label,
                &type_scale::CAPTION_10,
                Rect::new(up.x + 12.0, tr.y + 36.0, LABEL_COL_W - 18.0, 14.0),
                TextAlign::Start,
                if take.active_ranges.is_empty() {
                    pal.muted
                } else {
                    pal.sub
                },
                ctx.cmds,
            );
        }

        // Subtle hover/solo backing behind lane
        if take.solo || lane_hovered || lane_dragging {
            let fill = if take.solo {
                pal.playhead.with_alpha(0.08)
            } else if lane_dragging {
                pal.select.with_alpha(0.08)
            } else {
                pal.sheet_2.with_alpha(0.45)
            };
            ctx.cmds.push(Command::RoundedRect {
                rect: tr,
                radii: [radius::CHIP; 4],
                fill,
                border_width: if take.solo || lane_dragging { 1.0 } else { 0.0 },
                border_color: if take.solo {
                    pal.playhead.with_alpha(0.55)
                } else {
                    pal.select.with_alpha(0.55)
                },
            });
        }

        // Real CompTakeVm::peaks waveform or clean empty-take placeholder
        let wave_r = tr.inflate_xy(0.0, -5.0);
        if take.peaks.is_empty() {
            let hint = if take.source_clip_id.is_some() {
                "等待波形峰值..."
            } else {
                "空录音条"
            };
            draw_empty_waveform_placeholder(ctx, wave_r, hint);
        } else {
            let alpha = if take.solo {
                0.88
            } else if take.active_ranges.is_empty() {
                0.42
            } else {
                0.74
            };
            draw_waveform_ribbon(wave_r, &take.peaks, track_col.with_alpha(alpha), ctx.cmds);
        }

        // Highlighted active swipe regions (unit-aligned across both real Studio and showcase!)
        for &range in &take.active_ranges {
            let (s_norm, e_norm) =
                comp_range_to_norm(vm, layout.origin_tick, layout.span_ticks, range);
            if e_norm <= s_norm + 1e-4 {
                continue;
            }
            let sx = tr.x + s_norm * tr.width;
            let ex = tr.x + e_norm * tr.width;
            let seg = Rect::new(sx, tr.y + 2.0, (ex - sx).max(6.0), tr.height - 4.0);
            ctx.cmds.push(Command::RoundedRect {
                rect: seg,
                radii: [radius::CHIP; 4],
                fill: track_col.with_alpha(0.20),
                border_width: 1.25,
                border_color: track_col.with_alpha(0.85),
            });
        }
    }
}

pub(crate) fn draw_stitched_comp_waveform(
    ctx: &mut PaintCtx<'_>,
    wave_rect: Rect,
    vm: &StudioViewModel,
    track_col: Color,
    segments: &[CompSegmentSpan],
    alpha: f32,
    show_segment_tint: bool,
) {
    if wave_rect.is_empty() {
        return;
    }
    if !segments.is_empty() {
        for (idx, seg) in segments.iter().enumerate() {
            let sx = wave_rect.x + seg.start_norm * wave_rect.width;
            let ex = wave_rect.x + seg.end_norm * wave_rect.width;
            let seg_r = Rect::new(sx, wave_rect.y, (ex - sx).max(1.0), wave_rect.height);
            if show_segment_tint {
                let tint_a = if idx % 2 == 0 { 0.09 } else { 0.04 };
                ctx.cmds.push(Command::Rect {
                    rect: seg_r,
                    radius: 0.0,
                    color: track_col.with_alpha(tint_a),
                });
            }
            let take_peaks = vm
                .comp_takes
                .iter()
                .find(|t| t.id == seg.take_id)
                .map(|t| t.peaks.as_slice())
                .unwrap_or(&[]);
            let sliced = slice_peaks(take_peaks, seg.start_norm, seg.end_norm);
            if !sliced.is_empty() {
                draw_waveform_ribbon(seg_r, sliced, track_col.with_alpha(alpha), ctx.cmds);
            } else {
                let mid_y = seg_r.center().y;
                ctx.cmds.push(Command::Line {
                    from: Point::new(seg_r.x, mid_y),
                    to: Point::new(seg_r.right(), mid_y),
                    width: 1.0,
                    color: track_col.with_alpha(0.35),
                });
            }
        }
        return;
    }

    if let Some(peaks) = comp_reference_clip(vm)
        .map(|c| c.peaks.as_slice())
        .filter(|p| !p.is_empty())
    {
        draw_waveform_ribbon(wave_rect, peaks, track_col.with_alpha(alpha), ctx.cmds);
    } else {
        draw_empty_waveform_placeholder(ctx, wave_rect, "拖拽下方 Take 区域以拼接 Master Comp");
    }
}

pub(crate) fn draw_empty_waveform_placeholder(ctx: &mut PaintCtx<'_>, rect: Rect, caption: &str) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let mid_y = rect.center().y;
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x + 6.0, mid_y),
        to: Point::new(rect.right() - 6.0, mid_y),
        width: 1.0,
        color: pal.line_strong.with_alpha(0.55),
    });
    if rect.height >= 18.0 && rect.width >= 80.0 {
        ctx.text.draw_label(
            caption,
            &type_scale::CAPTION_10,
            rect,
            TextAlign::Center,
            pal.muted.with_alpha(0.85),
            ctx.cmds,
        );
    }
}

pub(crate) fn draw_waveform_ribbon(
    rect: Rect,
    peaks: &[(f32, f32)],
    color: Color,
    cmds: &mut Vec<Command>,
) {
    purloom_widgets::draw_waveform_columns(rect, peaks, color, cmds);
}

#[cfg(test)]
mod tests {
    use purloom_gfx::{Command, LineCapStyle, PathVerb};
    use purloom_ui_core::ThemeId;

    use super::{color_approx_eq, layout_comping};
    use crate::shell::V2Workbench;
    use crate::snapshot::{StudioViewModel, ViewMode};

    #[test]
    fn tide_comp_zoom_polishes_fade_in_and_fade_out_without_dark_ink_arc() {
        let mut wb = V2Workbench::bundled_for_tests(StudioViewModel::showcase());
        wb.set_theme(ThemeId::Tide);
        wb.set_view_mode(ViewMode::Comp);
        let out = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
        let cmds = out.frame.base.commands();

        let dark_fade = ThemeId::Tide.palette().ink.with_alpha(0.85);
        let has_dark_fade_arc = cmds.iter().any(|cmd| {
            matches!(
                cmd,
                Command::Path {
                    path,
                    fill: None,
                    stroke: Some(s),
                } if color_approx_eq(s.color, dark_fade)
                    && matches!(
                        path.verbs(),
                        [PathVerb::MoveTo(_), PathVerb::QuadTo(_, _)]
                    )
            )
        });
        assert!(
            !has_dark_fade_arc,
            "Tide comp zoom must not render harsh dark ink fade arc"
        );

        let wedge_fill = ThemeId::Tide.palette().select.with_alpha(0.13);
        let accent_stroke = ThemeId::Tide.palette().select.with_alpha(0.88);
        let wedge_count = cmds
            .iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    Command::Path {
                        fill: Some(c),
                        stroke: None,
                        ..
                    } if color_approx_eq(*c, wedge_fill)
                )
            })
            .count();
        let accent_count = cmds
            .iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    Command::Path {
                        path,
                        fill: None,
                        stroke: Some(s),
                    } if color_approx_eq(s.color, accent_stroke)
                        && s.cap == LineCapStyle::Round
                        && matches!(
                            path.verbs(),
                            [PathVerb::MoveTo(_), PathVerb::QuadTo(_, _)]
                        )
                )
            })
            .count();
        assert_eq!(wedge_count, 2, "expected subtle fade wedges on both fade-in and fade-out");
        assert_eq!(accent_count, 2, "expected bright accent curve strokes on both fade-in and fade-out");
    }

    #[test]
    fn comp_ruler_aligns_beat_subticks_with_time_signature() {
        for (meter_num, meter_den, expected_beat_lines) in [(3_u8, 4_u8, 2_usize), (7_u8, 8_u8, 6_usize)]
        {
            let mut vm = StudioViewModel::showcase();
            vm.meter_num = meter_num;
            vm.meter_den = meter_den;
            vm.visible_bars = 4;
            let mut wb = V2Workbench::bundled_for_tests(vm.clone());
            wb.set_theme(ThemeId::Tide);
            wb.set_view_mode(ViewMode::Comp);
            let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
            let layout = layout_comping(
                purloom_gfx::Rect::new(220.0, 48.0, 1000.0, 760.0),
                &vm,
            );
            let rr = layout.ruler_rect;
            let beat_ticks_in_bar = out
                .frame
                .base
                .commands()
                .iter()
                .filter(|cmd| match cmd {
                    Command::Line {
                        from, to, width, ..
                    } => {
                        (*width - 0.65).abs() < 0.05
                            && (from.x - to.x).abs() < 0.05
                            && (to.y - from.y - 4.0).abs() < 0.1
                            && to.y >= rr.y
                    }
                    _ => false,
                })
                .count();
            assert!(
                beat_ticks_in_bar >= expected_beat_lines,
                "expected at least {expected_beat_lines} beat sub-ticks for {meter_num}/{meter_den}, got {beat_ticks_in_bar}"
            );
        }
    }
}
