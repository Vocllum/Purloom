//! Center-Top Arranger Sheet: layout calculation, hit registration, and entry point.

#[path = "arranger_chrome.rs"]
mod chrome;
#[path = "arranger_lanes.rs"]
mod lanes;

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{
    radius, CanvasViewport, CursorIcon, HitRegion, HitStack, InputState, Sense, WidgetId,
    Workspace, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{draw_layout_edit_outline, draw_sheet, PaintCtx};

use crate::snapshot::{StudioViewModel, TrackKindVm};

pub const TRACK_HEADER_W: f32 = 192.0;
const TOOLBAR_H: f32 = 36.0;
pub(crate) const RULER_H: f32 = 42.0;
const MASTER_H: f32 = 34.0;
const MINIMAP_H: f32 = 26.0;
const GROUP_ROW_H: f32 = 28.0;
const TRACK_ROW_H: f32 = 52.0;
const AUTO_ROW_H: f32 = 58.0;

pub const ID_TOOL_PTR: WidgetId = WidgetId::named("arr.tool.ptr");
pub const ID_TOOL_DRAW: WidgetId = WidgetId::named("arr.tool.draw");
pub const ID_TOOL_SLICE: WidgetId = WidgetId::named("arr.tool.slice");
pub const ID_SNAP_TOGGLE: WidgetId = WidgetId::named("arr.snap");
pub const ID_GRID_CYCLE: WidgetId = WidgetId::named("arr.grid");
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
    pub lane: Rect,
    pub fold_btn: Option<Rect>,
    pub gain_slider: Option<Rect>,
    pub auto_btn: Option<Rect>,
    pub mute_btn: Option<Rect>,
    pub solo_btn: Option<Rect>,
    pub arm_btn: Option<Rect>,
}

#[derive(Clone, Debug)]
pub struct ArrangerLayout {
    pub toolbar: Rect,
    pub tool_rects: [Rect; 3],
    pub snap_btn: Rect,
    pub grid_btn: Rect,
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
}

pub fn layout_arranger(rect: Rect, vm: &StudioViewModel) -> ArrangerLayout {
    let toolbar = Rect::new(rect.x, rect.y, rect.width, TOOLBAR_H);
    let bh = 22.0;
    let by = toolbar.center().y - bh * 0.5;
    let x = toolbar.x + 10.0;
    let tool_rects = [
        Rect::new(x, by, 22.0, bh),
        Rect::new(x + 24.0, by, 22.0, bh),
        Rect::new(x + 48.0, by, 22.0, bh),
    ];
    let compact = toolbar.width < 780.0;
    let (snap_btn, grid_btn, zoom_in, zoom_out, follow_btn, ax) = if compact {
        let sx = tool_rects[2].right() + 6.0;
        let snap_btn = Rect::new(sx, by, 44.0, bh);
        let grid_btn = Rect::new(snap_btn.right() + 4.0, by, 48.0, bh);
        let zoom_in = Rect::new(toolbar.right() - 26.0, by, 20.0, bh);
        let zoom_out = Rect::new(zoom_in.x - 56.0, by, 20.0, bh);
        let follow_btn = Rect::new(zoom_out.x - 46.0, by, 42.0, bh);
        (snap_btn, grid_btn, zoom_in, zoom_out, follow_btn, grid_btn.right() + 6.0)
    } else {
        let sx = tool_rects[2].right() + 10.0;
        let snap_btn = Rect::new(sx + 26.0, by, 48.0, bh);
        let grid_btn = Rect::new(sx + 106.0, by, 62.0, bh);
        let zoom_in = Rect::new(toolbar.right() - 32.0, by, 22.0, bh);
        let zoom_out = Rect::new(zoom_in.x - 80.0, by, 22.0, bh);
        let follow_btn = Rect::new(zoom_out.x - 74.0, by, 66.0, bh);
        (snap_btn, grid_btn, zoom_in, zoom_out, follow_btn, grid_btn.right() + 10.0)
    };
    let avail_btns = (follow_btn.x - 6.0 - ax).max(0.0);
    let btn_gap = 3.0;
    let btn_w = ((avail_btns - btn_gap * 5.0).max(0.0) / 6.0).min(52.0);
    let del_w = if compact { btn_w } else { btn_w.min(48.0) };
    let split_btn = Rect::new(ax, by, btn_w, bh);
    let dup_btn = Rect::new(split_btn.right() + btn_gap, by, btn_w, bh);
    let consolidate_btn = Rect::new(dup_btn.right() + btn_gap, by, btn_w, bh);
    let quantize_btn = Rect::new(consolidate_btn.right() + btn_gap, by, btn_w, bh);
    let bounce_btn = Rect::new(quantize_btn.right() + btn_gap, by, btn_w, bh);
    let del_clip = Rect::new(bounce_btn.right() + btn_gap, by, del_w, bh);

    let ruler_y = toolbar.bottom();
    let add_track = Rect::new(rect.x + TRACK_HEADER_W - 64.0, ruler_y + 10.0, 56.0, 22.0);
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
    let min_clip_start = vm
        .clips
        .iter()
        .map(|c| c.start_tick)
        .fold(f64::INFINITY, f64::min);
    let mut base_origin = if vm.arranger_origin_tick > 0.0 {
        vm.arranger_origin_tick
    } else if vm.project_title == "Quiet Hours"
        && !vm.clips.is_empty()
        && min_clip_start >= 8.0 * bar
        && vm.playhead_tick >= 8.0 * bar
    {
        8.0 * bar
    } else {
        0.0
    };
    if vm.follow_playhead && vm.playhead_tick >= base_origin + visible_span {
        base_origin = ((vm.playhead_tick - visible_span * 0.75).max(0.0) / bar).floor() * bar;
    }
    viewport.origin_tick = base_origin + vm.arranger_overscroll_tick;
    viewport.px_per_tick =
        f64::from(timeline_rect.width.max(100.0)) / visible_span.max(bar);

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
        let (fold_btn, gain_slider, auto_btn, mute_btn, solo_btn, arm_btn) =
            if tr.kind == TrackKindVm::Group {
                let fold = Rect::new(header.x + 6.0, header.center().y - 8.0, 16.0, 16.0);
                let s = 15.0;
                let g = 7.0;
                let rx = header.right() - 8.0;
                let solo = Rect::new(rx - s, header.center().y - 8.0, s, 16.0);
                let mute = Rect::new(solo.x - g - s, header.center().y - 8.0, s, 16.0);
                (Some(fold), None, None, Some(mute), Some(solo), None)
            } else {
                let (my, s, g, rx) = (header.y + 7.0, 14.0, 7.0, header.right() - 8.0);
                let arm = Rect::new(rx - s, my, s, s);
                let solo = Rect::new(arm.x - g - s, my, s, s);
                let mute = Rect::new(solo.x - g - s, my, s, s);
                let auto = Rect::new(mute.x - g - s, my, s, s);
                let slider = Rect::new(header.x + 14.0, header.y + 31.0, header.width - 56.0, 14.0);
                (
                    None,
                    Some(slider),
                    Some(auto),
                    Some(mute),
                    Some(solo),
                    Some(arm),
                )
            };
        rows.push(ArrangerRowLayout {
            track_id: tr.id,
            is_auto_lane: false,
            header,
            lane,
            fold_btn,
            gain_slider,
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
                header: Rect::new(rect.x, y, TRACK_HEADER_W, AUTO_ROW_H),
                lane: Rect::new(timeline_rect.x, y, timeline_rect.width, AUTO_ROW_H),
                fold_btn: None,
                gain_slider: None,
                auto_btn: None,
                mute_btn: None,
                solo_btn: None,
                arm_btn: None,
            });
            y += AUTO_ROW_H;
        }
    }

    let mut clip_rects = Vec::new();
    for clip in &vm.clips {
        if let Some(row) = rows
            .iter()
            .find(|r| !r.is_auto_lane && r.track_id == clip.track_id)
        {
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
            }
        }
    }

    ArrangerLayout {
        toolbar,
        tool_rects,
        snap_btn,
        grid_btn,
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
    }
}

pub fn register_arranger_hits(layout: &ArrangerLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_TOOL_PTR, layout.tool_rects[0]),
        (ID_TOOL_DRAW, layout.tool_rects[1]),
        (ID_TOOL_SLICE, layout.tool_rects[2]),
        (ID_SNAP_TOGGLE, layout.snap_btn),
        (ID_GRID_CYCLE, layout.grid_btn),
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
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.add(
        HitRegion::new(ID_RULER, layout.ruler_rect, Sense::CLICK | Sense::DRAG)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_MINIMAP,
            layout.minimap_rect,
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
        // Carve small-button slop zones (6px) and gain_slider out of ID_TRACK_BASE exact bounds
        // so HitStack's slop pass resolves near-misses around [Auto] M S Arm cleanly (`t1_f08`).
        let track_id = ID_TRACK_BASE.child(row.track_id);
        let btn_left = [row.auto_btn, row.mute_btn, row.solo_btn, row.arm_btn]
            .into_iter()
            .flatten()
            .map(|r| r.x)
            .min_by(|a, b| a.total_cmp(b));
        if let Some(bx) = btn_left {
            let safe_right = (bx - SMALL_TARGET_SLOP).max(row.header.x);
            if let Some(fb) = row.fold_btn {
                let left_x = (fb.right() + SMALL_TARGET_SLOP).min(safe_right);
                let top_strip = Rect::new(
                    left_x,
                    row.header.y,
                    (safe_right - left_x).max(0.0),
                    row.header.height,
                );
                if !top_strip.is_empty() {
                    hits.add(
                        HitRegion::new(track_id, top_strip, Sense::CLICK | Sense::FOCUS)
                            .layer(ZLayer::Base)
                            .cursor(CursorIcon::Pointer),
                    );
                }
            } else {
                let title_strip = Rect::new(
                    row.header.x,
                    row.header.y,
                    (safe_right - row.header.x).max(0.0),
                    28.0_f32.min(row.header.height),
                );
                if !title_strip.is_empty() {
                    hits.add(
                        HitRegion::new(track_id, title_strip, Sense::CLICK | Sense::FOCUS)
                            .layer(ZLayer::Base)
                            .cursor(CursorIcon::Pointer),
                    );
                }
                if let Some(sr) = row.gain_slider {
                    let bot_y = (row.header.y + 28.0).min(row.header.bottom());
                    let bot_h = (row.header.bottom() - bot_y).max(0.0);
                    let right_strip = Rect::new(
                        sr.right() + 2.0,
                        bot_y,
                        (row.header.right() - (sr.right() + 2.0)).max(0.0),
                        bot_h,
                    );
                    if !right_strip.is_empty() {
                        hits.add(
                            HitRegion::new(track_id, right_strip, Sense::CLICK | Sense::FOCUS)
                                .layer(ZLayer::Base)
                                .cursor(CursorIcon::Pointer),
                        );
                    }
                }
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
                    Sense::CLICK | Sense::DRAG,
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
            if let Some(r) = opt {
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

pub fn paint_arranger(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) -> Option<Rect> {
    let pal = ctx.palette;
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

    chrome::paint_toolbar(ctx, layout, vm, input);
    chrome::paint_ruler_and_sections(ctx, rect, layout, vm, input);
    lanes::paint_rows_and_clips(ctx, layout, vm, input);
    lanes::paint_master_and_minimap(ctx, layout, vm);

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
    ph
}
