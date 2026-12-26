//! Center-Top Arranger Sheet: layout calculation, hit registration, and entry point.

#[path = "arranger_chrome.rs"]
mod chrome;
#[path = "arranger_lanes.rs"]
mod lanes;
#[path = "arranger_overview.rs"]
mod overview;
#[path = "arranger_time.rs"]
pub(crate) mod time;
#[path = "arranger_titles.rs"]
mod titles;

pub(crate) use lanes::{hit_smart_clip_zone, ClipDragPreview, SmartClipZone};

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, CanvasViewport, CursorIcon, Elevation, HitRegion, HitStack, InputState, Palette, Sense,
    ShadowKind, ThemeCraft, WidgetId, Workspace, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{draw_layout_edit_outline, draw_sheet, PaintCtx};

use crate::snapshot::{StudioViewModel, TrackKindVm};

pub const TRACK_HEADER_W: f32 = 224.0;
const TOOLBAR_H: f32 = 36.0;
pub(crate) const TOOLBAR_HIDE_LAUNCHER_W: f32 = 430.0;
pub(crate) const TOOLBAR_HIDE_ZOOM_LABEL_W: f32 = 520.0;
pub(crate) const TOOLBAR_COMPACT_W: f32 = 791.0;
pub(crate) const TOOLBAR_LAUNCHER_TEXT_W: f32 = 843.0;
pub(crate) const RULER_H: f32 = 42.0;
const MASTER_H: f32 = 34.0;
const MINIMAP_H: f32 = 26.0;
const GROUP_ROW_H: f32 = 32.0;
const TRACK_ROW_H: f32 = 56.0;
const AUTO_ROW_H: f32 = 58.0;

pub const ID_TOOL_PTR: WidgetId = WidgetId::named("arr.tool.ptr");
pub const ID_TOOL_RANGE: WidgetId = WidgetId::named("arr.tool.range");
pub const ID_TOOL_DRAW: WidgetId = WidgetId::named("arr.tool.draw");
pub const ID_TOOL_SLICE: WidgetId = WidgetId::named("arr.tool.slice");
pub const ID_SNAP_TOGGLE: WidgetId = WidgetId::named("arr.snap");
pub const ID_GRID_CYCLE: WidgetId = WidgetId::named("arr.grid");
pub const ID_LAUNCHER_TOGGLE: WidgetId = WidgetId::named("arr.launcher_toggle");
pub const ID_SPLIT: WidgetId = WidgetId::named("arr.split");
pub const ID_DUP: WidgetId = WidgetId::named("arr.dup");
pub const ID_CONSOLIDATE: WidgetId = WidgetId::named("arr.consolidate");
pub const ID_QUANTIZE: WidgetId = WidgetId::named("arr.quantize");
pub const ID_BOUNCE: WidgetId = WidgetId::named("arr.bounce");
pub const ID_FOLLOW: WidgetId = WidgetId::named("arr.follow");
pub const ID_ZOOM_OUT: WidgetId = WidgetId::named("arr.zoom_out");
pub const ID_ZOOM_IN: WidgetId = WidgetId::named("arr.zoom_in");
pub const ID_ADD_TRACK: WidgetId = WidgetId::named("arr.add_track");
pub const ID_DEL_TRACK: WidgetId = WidgetId::named("arr.del_track");
pub const ID_DEL_CLIP: WidgetId = WidgetId::named("arr.del_clip");
pub const ID_RULER: WidgetId = WidgetId::named("arr.ruler");
pub const ID_TIMELINE: WidgetId = WidgetId::named("arr.timeline");
pub const ID_ARR_HEADER_COL: WidgetId = WidgetId::named("arr.header_col");
pub const ID_MINIMAP: WidgetId = WidgetId::named("arr.minimap");
pub const ID_TRACK_BASE: WidgetId = WidgetId::named("arr.track");
pub const ID_FOLD_BASE: WidgetId = WidgetId::named("arr.fold");
pub const ID_AUTO_BASE: WidgetId = WidgetId::named("arr.auto");
pub const ID_AUTO_CLOSE_BASE: WidgetId = WidgetId::named("arr.auto.close");
pub const ID_AUTO_LANE_BASE: WidgetId = WidgetId::named("arr.auto_lane");
pub const ID_MUTE_BASE: WidgetId = WidgetId::named("arr.mute");
pub const ID_SOLO_BASE: WidgetId = WidgetId::named("arr.solo");
pub const ID_ARM_BASE: WidgetId = WidgetId::named("arr.arm");
pub const ID_GAIN_BASE: WidgetId = WidgetId::named("arr.gain");
pub const ID_CLIP_BASE: WidgetId = WidgetId::named("arr.clip");

#[derive(Clone, Debug)]
pub struct ArrangerRowLayout {
    pub track_id: u64,
    pub is_auto_lane: bool,
    pub header: Rect,
    pub identity: Rect,
    pub lane: Rect,
    pub fold_btn: Option<Rect>,
    pub gain_slider: Option<Rect>,
    pub meter_rect: Option<Rect>,
    pub auto_btn: Option<Rect>,
    pub mute_btn: Option<Rect>,
    pub solo_btn: Option<Rect>,
    pub arm_btn: Option<Rect>,
}

#[derive(Clone, Debug)]
pub struct ArrangerLayout {
    pub toolbar: Rect,
    pub tool_rects: [Rect; 4],
    pub snap_btn: Rect,
    pub grid_btn: Rect,
    pub launcher_btn: Rect,
    pub split_btn: Rect,
    pub dup_btn: Rect,
    pub consolidate_btn: Rect,
    pub quantize_btn: Rect,
    pub bounce_btn: Rect,
    pub del_clip: Rect,
    pub follow_btn: Rect,
    pub zoom_out: Rect,
    pub zoom_in: Rect,
    pub add_track: Rect,
    pub del_track: Rect,
    pub ruler_rect: Rect,
    pub body_rect: Rect,
    pub timeline_rect: Rect,
    pub master_rect: Rect,
    pub minimap_rect: Rect,
    pub viewport: CanvasViewport,
    pub rows: Vec<ArrangerRowLayout>,
    pub clip_rects: Vec<(u64, Rect)>,
    clip_indices: Vec<usize>,
    pub(crate) clip_preview: Option<ClipDragPreview>,
}

/// Monotonic non-decreasing selection-bar width budget derived from the arranger toolbar width.
/// Guarantees `budget(w) <= actual_inline_avail(w)` and `0 <= budget(w + 1) - budget(w) <= 1`
/// across all toolbar chrome transitions (`430`, `520`, `791`, `843`).
pub(crate) fn selection_bar_monotonic_budget(toolbar_w: f32) -> f32 {
    let raw = if toolbar_w < TOOLBAR_HIDE_LAUNCHER_W {
        (toolbar_w - 293.0).min(109.0)
    } else if toolbar_w < TOOLBAR_HIDE_ZOOM_LABEL_W {
        (toolbar_w - 321.0).min(135.0)
    } else if toolbar_w < TOOLBAR_COMPACT_W {
        (toolbar_w - 385.0).min(281.0)
    } else if toolbar_w < TOOLBAR_LAUNCHER_TEXT_W {
        (toolbar_w - 510.0).min(281.0)
    } else {
        toolbar_w - 562.0
    };
    raw.max(0.0)
}

pub fn layout_arranger(rect: Rect, vm: &StudioViewModel) -> ArrangerLayout {
    let toolbar = Rect::new(rect.x, rect.y, rect.width, TOOLBAR_H);
    let bh = 24.0;
    let by = toolbar.center().y - bh * 0.5;
    let compact = toolbar.width < TOOLBAR_COMPACT_W;
    let x = toolbar.x + if compact { 8.0 } else { 10.0 };
    let tool_rects = [
        Rect::new(x, by, 24.0, bh),
        Rect::new(x + 26.0, by, 24.0, bh),
        Rect::new(x + 52.0, by, 24.0, bh),
        Rect::new(x + 78.0, by, 24.0, bh),
    ];
    let (snap_btn, grid_btn, launcher_btn, zoom_in, zoom_out, follow_btn) = if compact {
        let sx = tool_rects[3].right() + 4.0;
        let snap_btn = Rect::new(sx, by, 44.0, bh);
        let grid_btn = Rect::new(snap_btn.right() + 4.0, by, 51.0, bh);
        let (zoom_in, zoom_out, follow_btn) = if toolbar.width < TOOLBAR_HIDE_ZOOM_LABEL_W {
            let zoom_in = Rect::new(toolbar.right() - 24.0, by, 24.0, bh);
            let zoom_out = Rect::new(zoom_in.x - 24.0, by, 24.0, bh);
            let follow_btn = Rect::new(zoom_out.x - 24.0, by, 24.0, bh);
            (zoom_in, zoom_out, follow_btn)
        } else {
            let zoom_in = Rect::new(toolbar.right() - 26.0, by, 24.0, bh);
            let zoom_out = Rect::new(zoom_in.x - 62.0, by, 24.0, bh);
            let follow_btn = Rect::new(zoom_out.x - 48.0, by, 42.0, bh);
            (zoom_in, zoom_out, follow_btn)
        };
        let launcher_x = grid_btn.right() + 4.0;
        let launcher_btn = if toolbar.width >= TOOLBAR_HIDE_LAUNCHER_W
            && launcher_x + 24.0 <= follow_btn.x - 6.0
        {
            Rect::new(launcher_x, by, 24.0, bh)
        } else {
            Rect::ZERO
        };
        (
            snap_btn,
            grid_btn,
            launcher_btn,
            zoom_in,
            zoom_out,
            follow_btn,
        )
    } else {
        let sx = tool_rects[3].right() + 10.0;
        let snap_btn = Rect::new(sx + 24.0, by, 48.0, bh);
        let grid_btn = Rect::new(snap_btn.right() + 30.0, by, 62.0, bh);
        let zoom_in = Rect::new(toolbar.right() - 30.0, by, 24.0, bh);
        let zoom_out = Rect::new(zoom_in.x - 70.0, by, 24.0, bh);
        let follow_btn = Rect::new(zoom_out.x - 72.0, by, 64.0, bh);
        let launcher_x = grid_btn.right() + 10.0;
        let launcher_btn = if toolbar.width >= TOOLBAR_LAUNCHER_TEXT_W
            && launcher_x + 78.0 <= follow_btn.x - 8.0
        {
            Rect::new(launcher_x, by, 78.0, bh)
        } else if launcher_x + 26.0 <= follow_btn.x - 8.0 {
            Rect::new(launcher_x, by, 26.0, bh)
        } else {
            Rect::ZERO
        };
        (
            snap_btn,
            grid_btn,
            launcher_btn,
            zoom_in,
            zoom_out,
            follow_btn,
        )
    };
    let split_btn = Rect::ZERO;
    let dup_btn = Rect::ZERO;
    let consolidate_btn = Rect::ZERO;
    let quantize_btn = Rect::ZERO;
    let bounce_btn = Rect::ZERO;
    let del_clip = Rect::ZERO;

    let ruler_y = toolbar.bottom();
    let add_track = Rect::new(rect.x + TRACK_HEADER_W - 72.0, ruler_y + 10.0, 64.0, 22.0);
    let del_track = Rect::new(add_track.x - 26.0, ruler_y + 10.0, 22.0, 22.0);
    let ruler_rect = Rect::new(
        rect.x + TRACK_HEADER_W,
        ruler_y,
        (rect.width - TRACK_HEADER_W).max(1.0),
        RULER_H,
    );
    let minimap_rect = Rect::new(rect.x, rect.bottom() - MINIMAP_H, rect.width, MINIMAP_H);
    let master_rect = Rect::new(rect.x, minimap_rect.y - MASTER_H, rect.width, MASTER_H);
    let body_top = ruler_rect.bottom();
    let body_h = (master_rect.y - body_top).max(0.0);
    let body_rect = Rect::new(rect.x, body_top, rect.width, body_h);
    let timeline_rect = Rect::new(
        rect.x + TRACK_HEADER_W,
        body_top,
        (rect.width - TRACK_HEADER_W).max(1.0),
        body_h,
    );

    let bar = vm.bar_ticks();
    let mut viewport = CanvasViewport::new(timeline_rect);
    let visible_span = f64::from(vm.visible_bars.max(4)) * bar;
    let mut base_origin = if vm.arranger_origin_tick > 0.0 {
        vm.arranger_origin_tick
    } else {
        0.0
    };
    if vm.follow_playhead && vm.playhead_tick >= base_origin + visible_span {
        base_origin = ((vm.playhead_tick - visible_span * 0.75).max(0.0) / bar).floor() * bar;
    }
    viewport.origin_tick = base_origin + vm.arranger_overscroll_tick;
    viewport.px_per_tick = f64::from(timeline_rect.width.max(100.0)) / visible_span.max(bar);

    let mut rows = Vec::new();
    let mut y = body_top - vm.arranger_scroll_y.max(0.0);
    let mut folded = Vec::new();
    for tr in &vm.tracks {
        if matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master) {
            continue;
        }
        if tr.kind == TrackKindVm::Group && tr.folded {
            folded.push(tr.id);
        }
        if tr.parent_group.is_some_and(|g| folded.contains(&g)) {
            continue;
        }
        let h = if tr.kind == TrackKindVm::Group {
            GROUP_ROW_H
        } else {
            TRACK_ROW_H
        };
        let header = Rect::new(rect.x, y, TRACK_HEADER_W, h);
        let lane = Rect::new(timeline_rect.x, y, timeline_rect.width, h);
        let (fold_btn, gain_slider, meter_rect, auto_btn, mute_btn, solo_btn, arm_btn) =
            if tr.kind == TrackKindVm::Group {
                let fold = Rect::new(header.x + 8.0, header.center().y - 8.0, 16.0, 16.0);
                let meter = Rect::new(
                    header.right() - 10.0,
                    header.y + 5.0,
                    6.0,
                    header.height - 10.0,
                );
                let s = 18.0;
                let g = 4.0;
                let rx = meter.x - 6.0;
                let solo = Rect::new(rx - s, header.center().y - s * 0.5, s, s);
                let mute = Rect::new(solo.x - g - s, header.center().y - s * 0.5, s, s);
                (
                    Some(fold),
                    None,
                    Some(meter),
                    None,
                    Some(mute),
                    Some(solo),
                    None,
                )
            } else {
                let meter = Rect::new(
                    header.right() - 11.0,
                    header.y + 5.0,
                    7.0,
                    header.height - 10.0,
                );
                let rx = meter.x - 6.0;
                let gain_pill = Rect::new(rx - 88.0, header.y + 3.0, 88.0, 25.0);
                let slots = purloom_widgets::layout_track_msr(
                    Rect::new(rx - 81.0, header.bottom() - 23.0, 81.0, 18.0),
                    true,
                );
                (
                    None,
                    Some(gain_pill),
                    Some(meter),
                    slots.auto,
                    Some(slots.mute),
                    Some(slots.solo),
                    Some(slots.arm),
                )
            };
        let mark_x = if let Some(fold) = fold_btn {
            fold.right() + SMALL_TARGET_SLOP
        } else {
            header.x + if tr.parent_group.is_some() { 14.0 } else { 6.0 }
        };
        let identity = Rect::new(
            mark_x,
            header.y + 5.0,
            crate::track_identity::WIDTH,
            header.height - 10.0,
        );
        rows.push(ArrangerRowLayout {
            track_id: tr.id,
            identity,
            is_auto_lane: false,
            header,
            lane,
            fold_btn,
            gain_slider,
            meter_rect,
            auto_btn,
            mute_btn,
            solo_btn,
            arm_btn,
        });
        y += h;
        if tr.auto_open {
            rows.push(ArrangerRowLayout {
                track_id: tr.id,
                is_auto_lane: true,
                identity: Rect::ZERO,
                header: Rect::new(rect.x, y, TRACK_HEADER_W, AUTO_ROW_H),
                lane: Rect::new(timeline_rect.x, y, timeline_rect.width, AUTO_ROW_H),
                fold_btn: None,
                gain_slider: None,
                meter_rect: None,
                auto_btn: None,
                mute_btn: None,
                solo_btn: None,
                arm_btn: None,
            });
            y += AUTO_ROW_H;
        }
    }

    let lane_by_track: std::collections::BTreeMap<_, _> = rows
        .iter()
        .filter(|row| !row.is_auto_lane)
        .map(|row| (row.track_id, row))
        .collect();
    let mut clip_rects = Vec::new();
    let mut clip_indices = Vec::new();
    for (i, clip) in vm.clips.iter().enumerate() {
        if let Some(row) = lane_by_track.get(&clip.track_id) {
            let x0 = viewport.tick_to_x(clip.start_tick);
            let x1 = viewport.tick_to_x(clip.start_tick + clip.length_ticks);
            let cr = Rect::new(
                x0,
                row.lane.y + 3.0,
                (x1 - x0).max(6.0),
                row.lane.height - 6.0,
            );
            if cr.right() >= timeline_rect.x && cr.x <= timeline_rect.right() {
                clip_rects.push((clip.id, cr));
                clip_indices.push(i);
            }
        }
    }

    ArrangerLayout {
        toolbar,
        tool_rects,
        snap_btn,
        grid_btn,
        launcher_btn,
        split_btn,
        dup_btn,
        consolidate_btn,
        quantize_btn,
        bounce_btn,
        del_clip,
        follow_btn,
        zoom_out,
        zoom_in,
        add_track,
        del_track,
        ruler_rect,
        body_rect,
        timeline_rect,
        master_rect,
        minimap_rect,
        viewport,
        rows,
        clip_rects,
        clip_indices,
        clip_preview: None,
    }
}

impl ArrangerLayout {
    pub(crate) fn matching_clip<'a>(
        &self,
        vm: &'a StudioViewModel,
        slot: usize,
        id: u64,
    ) -> Option<&'a crate::snapshot::ClipVm> {
        self.clip_indices
            .get(slot)
            .and_then(|&i| vm.clips.get(i))
            .filter(|clip| clip.id == id)
            .or_else(|| vm.clips.iter().find(|clip| clip.id == id))
    }
}

pub fn register_arranger_hits(layout: &ArrangerLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_TOOL_PTR, layout.tool_rects[0]),
        (ID_TOOL_RANGE, layout.tool_rects[1]),
        (ID_TOOL_DRAW, layout.tool_rects[2]),
        (ID_TOOL_SLICE, layout.tool_rects[3]),
        (ID_SNAP_TOGGLE, layout.snap_btn),
        (ID_GRID_CYCLE, layout.grid_btn),
        (ID_LAUNCHER_TOGGLE, layout.launcher_btn),
        (ID_SPLIT, layout.split_btn),
        (ID_DUP, layout.dup_btn),
        (ID_CONSOLIDATE, layout.consolidate_btn),
        (ID_QUANTIZE, layout.quantize_btn),
        (ID_BOUNCE, layout.bounce_btn),
        (ID_DEL_CLIP, layout.del_clip),
        (ID_FOLLOW, layout.follow_btn),
        (ID_ZOOM_OUT, layout.zoom_out),
        (ID_ZOOM_IN, layout.zoom_in),
        (ID_ADD_TRACK, layout.add_track),
        (ID_DEL_TRACK, layout.del_track),
    ] {
        if !r.is_empty() {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }
    hits.add(
        HitRegion::new(ID_RULER, layout.ruler_rect, Sense::CLICK | Sense::DRAG)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_MINIMAP,
            layout.overview_hit_area(),
            Sense::CLICK | Sense::DRAG,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );

    hits.push_clip(layout.body_rect);
    hits.add(
        HitRegion::new(
            ID_ARR_HEADER_COL,
            Rect::new(
                layout.body_rect.x,
                layout.body_rect.y,
                TRACK_HEADER_W,
                layout.body_rect.height,
            ),
            Sense::SCROLL,
        )
        .layer(ZLayer::Base),
    );
    hits.add(
        HitRegion::new(
            ID_TIMELINE,
            layout.timeline_rect,
            Sense::SCROLL | Sense::CLICK | Sense::DRAG,
        )
        .layer(ZLayer::Base),
    );
    for row in &layout.rows {
        if row.is_auto_lane {
            hits.add(
                HitRegion::new(
                    ID_AUTO_CLOSE_BASE.child(row.track_id),
                    Rect::new(row.header.x + 5., row.header.y + 4., 24., 24.),
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
            hits.push_clip(layout.timeline_rect);
            hits.add(
                HitRegion::new(
                    ID_AUTO_LANE_BASE.child(row.track_id),
                    row.lane,
                    Sense::CLICK | Sense::DRAG,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Crosshair),
            );
            hits.pop_clip();
            continue;
        }
        let track_id = ID_TRACK_BASE.child(row.track_id);
        let btn_left = [
            row.gain_slider,
            row.auto_btn,
            row.mute_btn,
            row.solo_btn,
            row.arm_btn,
        ]
        .into_iter()
        .flatten()
        .map(|r| r.x)
        .min_by(|a, b| a.total_cmp(b));
        if let Some(bx) = btn_left {
            let safe_right = (bx - SMALL_TARGET_SLOP).max(row.header.x);
            let left_x = row.fold_btn.map_or(row.header.x, |fb| {
                (fb.right() + SMALL_TARGET_SLOP).min(safe_right)
            });
            let select_strip = Rect::new(
                left_x,
                row.header.y,
                (safe_right - left_x).max(0.0),
                row.header.height,
            );
            if !select_strip.is_empty() {
                hits.add(
                    HitRegion::new(track_id, select_strip, Sense::CLICK | Sense::FOCUS)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer),
                );
            }
        } else {
            hits.add(
                HitRegion::new(track_id, row.header, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }

        if let Some(r) = row.fold_btn {
            hits.add(
                HitRegion::new(ID_FOLD_BASE.child(row.track_id), r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
            );
        }
        if let Some(r) = row.gain_slider {
            hits.add(
                HitRegion::new(
                    ID_GAIN_BASE.child(row.track_id),
                    r,
                    Sense::CLICK | Sense::DRAG | Sense::FOCUS | Sense::SCROLL,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeEw),
            );
        }
        for (opt, base) in [
            (row.auto_btn, ID_AUTO_BASE),
            (row.mute_btn, ID_MUTE_BASE),
            (row.solo_btn, ID_SOLO_BASE),
            (row.arm_btn, ID_ARM_BASE),
        ] {
            if let Some(r) =
                opt.filter(|r| r.y >= layout.body_rect.y && r.bottom() <= layout.body_rect.bottom())
            {
                hits.add(
                    HitRegion::new(base.child(row.track_id), r, Sense::CLICK)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer)
                        .auto_slop(),
                );
            }
        }
    }
    hits.push_clip(layout.timeline_rect);
    for &(cid, cr) in &layout.clip_rects {
        hits.add(
            HitRegion::new(
                ID_CLIP_BASE.child(cid),
                cr,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Grab),
        );
    }
    hits.pop_clip();
    hits.pop_clip();
}

pub(crate) fn has_scenic_timeline(craft: &ThemeCraft, ws: &Workspace) -> bool {
    !ws.reduce_transparency
        && (matches!(craft.backdrop_variant, Some(3 | 4)) || ws.custom_backdrop_image.is_some())
}

pub(crate) fn is_dark_scenic_timeline(pal: &Palette, craft: &ThemeCraft, ws: &Workspace) -> bool {
    let dark_desk = 0.2126 * pal.desk.r + 0.7152 * pal.desk.g + 0.0722 * pal.desk.b < 0.35;
    !ws.reduce_transparency
        && (craft.backdrop_variant == Some(3)
            || ((craft.backdrop_variant == Some(4) || ws.custom_backdrop_image.is_some())
                && dark_desk))
}

pub fn paint_arranger(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) -> Option<Rect> {
    let pal = ctx.palette;
    let scenic = has_scenic_timeline(ctx.craft, ws);
    let dark_scenic = is_dark_scenic_timeline(pal, ctx.craft, ws);
    let r = (radius::SHEET * ctx.craft.sheet_material.corner_radius_scale.clamp(0.0, 2.0)).max(0.0);

    if scenic {
        let sheet_alpha = ctx.craft.sheet_material.sheet_opacity.clamp(0.78, 1.0);
        let layers = Elevation::E2Sheet.layers(pal);
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Drop) {
            ctx.cmds.push(Command::Shadow {
                rect,
                radius: r,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
        if ws.layout_edit_mode {
            draw_layout_edit_outline(rect.inflate(-3.0), (r - 2.0).max(0.0), pal, ctx.cmds);
        }
        ctx.cmds.push(Command::PushRoundedClip { rect, radius: r });
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(
                rect.x,
                layout.body_rect.y,
                TRACK_HEADER_W.min(rect.width),
                layout.body_rect.height,
            ),
            radius: 0.0,
            color: pal.sheet.with_alpha(sheet_alpha),
        });
        ctx.cmds.push(Command::Rect {
            rect: layout.timeline_rect,
            radius: 0.0,
            color: if dark_scenic {
                Color::rgba(0x0A, 0x38, 0x46, 0x10)
            } else {
                pal.canvas.with_alpha(0.22)
            },
        });
        ctx.cmds.push(Command::InnerShadow {
            rect: layout.timeline_rect,
            radius: 0.0,
            blur: 6.0,
            spread: 0.0,
            offset: Point::new(0.0, 2.0),
            color: Color::rgba(0x04, 0x16, 0x20, if dark_scenic { 0x42 } else { 0x18 }),
        });
    } else {
        draw_sheet(
            rect,
            radius::SHEET,
            Some(pal.canvas),
            pal,
            ctx.craft,
            ctx.cmds,
        );
        if ws.layout_edit_mode {
            draw_layout_edit_outline(rect.inflate(-3.0), radius::SHEET - 2.0, pal, ctx.cmds);
        }
        ctx.cmds.push(Command::PushRoundedClip {
            rect,
            radius: radius::SHEET,
        });
    }

    chrome::paint_toolbar(ctx, layout, vm, input);
    let guides = time::metric_guides(vm, layout.viewport);
    chrome::paint_ruler_and_sections(&guides, ctx, rect, layout, vm, input);
    lanes::paint_rows_and_clips(&guides, ctx, layout, vm, input, dark_scenic);
    lanes::paint_master(ctx, layout, vm);
    overview::paint(ctx, layout, vm);

    let px = layout.viewport.tick_to_x(vm.playhead_tick);
    let ph = (px >= layout.timeline_rect.x && px <= layout.timeline_rect.right()).then(|| {
        Rect::new(
            px - 0.75,
            layout.ruler_rect.y + 20.0,
            1.5,
            layout.master_rect.bottom() - (layout.ruler_rect.y + 20.0),
        )
    });
    ctx.cmds.push(Command::PopClip);
    if scenic {
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.0,
            color: pal.line,
        });
        for l in Elevation::E2Sheet
            .layers(pal)
            .into_iter()
            .filter(|l| l.kind == ShadowKind::Inner)
        {
            ctx.cmds.push(Command::InnerShadow {
                rect,
                radius: r,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
    }
    ph
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::SectionMarkerVm;
    use purloom_ui_core::{type_scale, TextEngine, ThemeCraft, ThemeId};
    use purloom_widgets::pill_ideal_width;

    #[test]
    fn toolbar_action_buttons_fit_cjk_labels_without_truncation_at_1440_and_1280() {
        let vm = crate::snapshot::test_fixture_vm();
        let mut te = TextEngine::new();

        for (label, center_w) in [("1440x900@1.5x", 844.0_f32), ("1280x720@1.5x", 684.0_f32)] {
            let layout = layout_arranger(Rect::new(0.0, 0.0, center_w, 520.0), &vm);
            assert!(
                layout.split_btn.is_empty(),
                "{label}: clip ops moved to contextual selection bar"
            );
            assert!(
                !layout.launcher_btn.is_empty(),
                "{label}: launcher toggle visible"
            );
            let sel_bar = crate::selection_bar::layout_selection_bar(&layout, &vm, None)
                .expect("selection bar visible for selected fixture clip");
            assert!(!sel_bar.buttons.is_empty());
            for pair in sel_bar.buttons.windows(2) {
                assert!(pair[0].rect.right() <= pair[1].rect.x + 0.01);
            }

            let follow_icon_ideal =
                pill_ideal_width(&mut te, Some("跟随"), true, layout.follow_btn.height) + 2.0;
            let follow_has_icon = layout.follow_btn.width >= follow_icon_ideal;
            let follow_avail = if follow_has_icon {
                let pad_x = 8.0_f32.min(layout.follow_btn.width * 0.12);
                let icon_s = (layout.follow_btn.height * 0.56).clamp(11.0, 15.0);
                layout.follow_btn.width - pad_x * 2.0 - icon_s - 5.0
            } else {
                let pad_x = 6.0_f32.min(layout.follow_btn.width * 0.15);
                layout.follow_btn.width - pad_x * 2.0
            };
            let follow_shaped = te.shape_line("跟随", &type_scale::LABEL_12, Some(follow_avail));
            assert!(
                !follow_shaped.truncated,
                "{label}: follow label truncated inside width={}",
                layout.follow_btn.width
            );
        }
    }

    #[test]
    fn tick_zero_playhead_pill_avoids_bar_one_label_collision() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.arranger_origin_tick = 0.0;
        vm.playhead_tick = 0.0;
        vm.sections.insert(
            0,
            SectionMarkerVm {
                name: "Intro".into(),
                range_label: "1–8".into(),
                start_tick: 0.0,
                end_tick: 8.0 * vm.bar_ticks(),
            },
        );
        let arr_r = Rect::new(0.0, 0.0, 844.0, 520.0);
        let layout = layout_arranger(arr_r, &vm);
        let mut te = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        let input = InputState::new();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut te, &mut cmds);
        chrome::paint_ruler_and_sections(
            &time::metric_guides(&vm, layout.viewport),
            &mut ctx,
            arr_r,
            &layout,
            &vm,
            &input,
        );

        let playhead_col = ThemeId::Day.palette().playhead;
        let pill_rect = cmds
            .iter()
            .find_map(|c| match c {
                Command::Rect { rect, color, .. }
                    if *color == playhead_col && rect.height <= 20.0 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("playhead pill rect emitted");
        let bar_one_lbl = Rect::new(
            layout.ruler_rect.x + 4.0,
            layout.ruler_rect.y + 22.0,
            28.0,
            18.0,
        );
        assert!(
            !pill_rect.intersects(bar_one_lbl),
            "playhead pill {pill_rect:?} collides with bar 1 label {bar_one_lbl:?}"
        );
    }

    fn timeline_lines(vm: &StudioViewModel, width: f32) -> (ArrangerLayout, Vec<f32>) {
        let layout = layout_arranger(Rect::new(32.0, 16.0, width + TRACK_HEADER_W, 420.0), vm);
        let mut text = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut text, &mut cmds);
        lanes::paint_rows_and_clips(
            &time::metric_guides(vm, layout.viewport),
            &mut ctx,
            &layout,
            vm,
            &InputState::new(),
            false,
        );
        let tl = layout.timeline_rect;
        let lines = cmds
            .iter()
            .filter_map(|c| match c {
                Command::Line { from, to, .. }
                    if from.x == to.x && from.y == tl.y && to.y == tl.bottom() =>
                {
                    Some(from.x)
                }
                _ => None,
            })
            .collect();
        (layout, lines)
    }

    #[test]
    fn musical_grid_resolves_the_chosen_division_and_stays_legible_when_zoomed_out() {
        let mut vm = StudioViewModel {
            visible_bars: 8,
            grid_label: "1/4".to_owned(),
            ..StudioViewModel::default()
        };
        let (layout, quarters) = timeline_lines(&vm, 1024.0);
        let start = layout.timeline_rect.x;
        assert!(quarters.iter().any(|x| (*x - start - 32.0).abs() < 0.55));
        assert!(!quarters.iter().any(|x| (*x - start - 16.0).abs() < 0.55));
        vm.grid_label = "1/8".to_owned();
        let (_, eighths) = timeline_lines(&vm, 1024.0);
        assert!(eighths.iter().any(|x| (*x - start - 16.0).abs() < 0.55));
        vm.grid_label = "1 小节".to_owned();
        let (_, bars) = timeline_lines(&vm, 1024.0);
        assert!(bars.len() <= 9 && bars.len() >= 8);
        vm.grid_label = "1/32".to_owned();
        vm.visible_bars = 48;
        let (_, mut compressed) = timeline_lines(&vm, 240.0);
        compressed.sort_by(f32::total_cmp);
        assert!(compressed.len() <= 49);
        assert!(compressed.windows(2).all(|w| w[1] - w[0] >= 4.99));
    }

    #[test]
    fn musical_grid_changes_meter_and_beat_at_the_same_tick_as_the_counter() {
        use purloom_core::{Command, History, Meter, MeterMap, Project, Tick};
        let meter_map = MeterMap::new(&[
            (Tick::ZERO, Meter::new(3, 4).unwrap()),
            (Tick(5760), Meter::new(6, 8).unwrap()),
            (Tick(8640), Meter::new(5, 4).unwrap()),
        ])
        .unwrap();
        let mut project = Project::new();
        History::new()
            .do_(&mut project, Command::SetMeterMap { meter_map })
            .unwrap();
        let mut vm = StudioViewModel::from_project(&project, None);
        vm.playhead_tick = 8160.0;
        assert_eq!(vm.format_playhead_bar_beat(), "3.6.1");
        vm.playhead_tick = 13440.0;
        assert_eq!(vm.format_playhead_bar_beat(), "5.1.1");
        vm.grid_label = "1 小节".to_owned();
        vm.visible_bars = 8;
        vm.arranger_origin_tick = 4800.0;
        let (layout, lines) = timeline_lines(&vm, 1024.0);
        for tick in [5760.0, 8640.0, 13440.0, 18240.0] {
            let target = layout.viewport.tick_to_x(tick);
            assert!(
                lines.iter().any(|x| (*x - target).abs() < 0.55),
                "{tick}: {lines:?}"
            );
        }
        let stale = layout.viewport.tick_to_x(11520.0);
        assert!(lines.iter().all(|x| (*x - stale).abs() > 0.55));
    }

    #[test]
    fn overview_click_region_starts_at_the_actual_map_not_the_duration() {
        let vm = crate::snapshot::test_fixture_vm();
        for width in [464.0, 844.0, 1280.0] {
            let layout = layout_arranger(Rect::new(80.0, 56.0, width, 440.0), &vm);
            let mut hits = HitStack::new();
            register_arranger_hits(&layout, &mut hits);
            let m = layout.minimap_rect;
            let label = Point::new(m.x + 44.0, m.center().y);
            assert_ne!(
                hits.hit(label, Sense::CLICK).map(|hit| hit.id),
                Some(ID_MINIMAP)
            );
            let plot = Point::new(m.x + TRACK_HEADER_W + 8.0, m.center().y);
            assert_eq!(
                hits.hit(plot, Sense::CLICK).map(|hit| hit.id),
                Some(ID_MINIMAP)
            );
        }
    }
}
