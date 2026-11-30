//! Tide-grade Comping Editor (`03_comp_tide.png`): Master Comp stitched lane with crossfade
//! markers (`T3/T5/T1/T3/T4`), 5 Take swipe lanes with highlighted active regions, and bottom
//! enlarged waveform zoom with `固化拼接` + Clay primary CTA `拼接为新片段`.

#[path = "comping_zoom.rs"]
mod zoom;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, ClayBudget, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_layout_edit_outline, draw_pill_button, draw_segmented_control, draw_sheet, PaintCtx,
    PillVariant, SegmentItem, WidgetState,
};

use crate::snapshot::{synth_waveform, StudioViewModel};

pub const ID_COMP_FLATTEN: WidgetId = WidgetId::named("comp.flatten");
pub const ID_COMP_NEW_CLIP: WidgetId = WidgetId::named("comp.new_clip");
pub const ID_COMP_TAKE_BASE: WidgetId = WidgetId::named("comp.take");
pub const ID_COMP_XFADE_BADGE: WidgetId = WidgetId::named("comp.xfade_badge");

const LABEL_COL_W: f32 = 112.0;

#[derive(Clone, Debug)]
pub struct CompLayout {
    pub upper_sheet: Rect,
    pub lower_sheet: Rect,
    pub master_lane: Rect,
    pub take_lanes: Vec<(u64, Rect)>,
    pub xfade_anchor: Rect,
    pub flatten_btn: Rect,
    pub new_clip_btn: Rect,
    pub zoom_wave: Rect,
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

    let lane_x = upper_sheet.x + LABEL_COL_W;
    let lane_w = (upper_sheet.width - LABEL_COL_W - 12.0).max(80.0);
    let master_lane = Rect::new(lane_x, upper_sheet.y + 66.0, lane_w, 56.0);

    let takes_top = master_lane.bottom() + 8.0;
    let count = vm.comp_takes.len().max(1);
    let take_h = ((upper_sheet.bottom() - takes_top - 10.0) / count as f32).clamp(48.0, 92.0);
    let mut take_lanes = Vec::with_capacity(count);
    for (i, t) in vm.comp_takes.iter().enumerate() {
        take_lanes.push((
            t.id,
            Rect::new(lane_x, takes_top + i as f32 * take_h, lane_w, take_h - 4.0),
        ));
    }

    // First seam or clip start offset
    let first_seam_bar = vm
        .comp_takes
        .iter()
        .flat_map(|t| t.active_ranges.iter().map(|&(s, _)| s))
        .filter(|&s| s > 0.01)
        .min_by(|a, b| a.total_cmp(b))
        .unwrap_or(2.25);
    let bar_ticks = vm.bar_ticks();
    let span_bars = vm
        .selected_clip()
        .map_or(8.0, |c| (c.length_ticks / bar_ticks).max(1.0) as f32);
    let seam_x = master_lane.x + (first_seam_bar / span_bars).clamp(0.0, 1.0) * master_lane.width;
    let xfade_anchor = Rect::new(seam_x - 8.0, master_lane.y + 2.0, 16.0, 16.0);

    let new_clip_btn = Rect::new(
        lower_sheet.right() - 106.0,
        lower_sheet.y + 10.0,
        94.0,
        26.0,
    );
    let flatten_btn = Rect::new(new_clip_btn.x - 76.0, lower_sheet.y + 10.0, 68.0, 26.0);
    let zoom_wave = Rect::new(
        lower_sheet.x + LABEL_COL_W + 6.0,
        lower_sheet.y + 48.0,
        (lower_sheet.width - LABEL_COL_W - 18.0).max(80.0),
        (lower_sheet.height - 62.0).max(80.0),
    );

    CompLayout {
        upper_sheet,
        lower_sheet,
        master_lane,
        take_lanes,
        xfade_anchor,
        flatten_btn,
        new_clip_btn,
        zoom_wave,
    }
}

pub fn register_comping_hits(layout: &CompLayout, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(ID_COMP_XFADE_BADGE, layout.xfade_anchor, Sense::CLICK)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .slop(4.0),
    );
    for &(tid, tr) in &layout.take_lanes {
        hits.add(
            HitRegion::new(ID_COMP_TAKE_BASE.child(tid), tr, Sense::CLICK | Sense::DRAG)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Crosshair),
        );
    }
    hits.add(
        HitRegion::new(
            ID_COMP_FLATTEN,
            layout.flatten_btn,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_COMP_NEW_CLIP,
            layout.new_clip_btn,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
}

pub fn paint_comping(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    clay_budget: &mut ClayBudget,
    input: &InputState,
) {
    let pal = ctx.palette;
    let track_col = vm.track_color(vm.selected_track_id, ctx.theme);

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

    // Comp toolbar
    let tb = Rect::new(up.x, up.y, up.width, 40.0);
    ctx.cmds.push(Command::Rect {
        rect: tb,
        radius: 0.0,
        color: pal.sheet,
    });
    let _ = draw_segmented_control(
        ctx,
        Rect::new(tb.x + 10.0, tb.y + 8.0, 148.0, 24.0),
        &[
            SegmentItem::text("Comp"),
            SegmentItem::text("试听"),
            SegmentItem::text("修剪"),
        ],
        0,
        None,
        None,
        false,
    );
    let mut tx = tb.x + 170.0;
    let ty = tb.center().y - 11.0;
    let take_summary = format!(
        "循环录音 {} 遍     交叉淡化 {:.0} ms",
        vm.comp_takes.len(),
        vm.comp_crossfade_ms
    );
    ctx.text.draw_label(
        &take_summary,
        &type_scale::SMALL_10_5,
        Rect::new(tx, tb.y, 190.0, tb.height),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    tx += 196.0;
    for (lbl, active) in [
        ("自动交叉淡化", vm.comp_auto_xfade),
        ("隐藏未用", vm.comp_hide_unused),
        ("跟随", vm.follow_playhead),
        ("试听", false),
    ] {
        let w = if lbl.len() > 12 {
            86.0
        } else if lbl.len() > 6 {
            64.0
        } else {
            46.0
        };
        draw_pill_button(
            ctx,
            Rect::new(tx, ty, w, 22.0),
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::NORMAL.active(active),
        );
        tx += w + 5.0;
    }
    let bar_ticks = vm.bar_ticks();
    let (start_bar, span_bars) = vm.selected_clip().map_or((1_u32, 8_u32), |c| {
        let s = (c.start_tick / bar_ticks).floor() as u32 + 1;
        let len = (c.length_ticks / bar_ticks).ceil().max(1.0) as u32;
        (s, len)
    });
    let tr_name = vm.selected_track().map_or("未选择轨道", |t| t.name.as_str());
    let banner = if let Some(c) = vm.selected_clip() {
        format!(
            "• {}  {} · {}–{} 小节",
            tr_name,
            c.title,
            start_bar,
            start_bar + span_bars
        )
    } else {
        format!("• {} · 未选择录音片段", tr_name)
    };
    ctx.text.draw_label(
        &banner,
        &type_scale::SMALL_10_5,
        Rect::new(up.right() - 208.0, tb.y, 196.0, tb.height),
        TextAlign::End,
        pal.sub,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Line {
        from: Point::new(up.x, tb.bottom() - 0.5),
        to: Point::new(up.right(), tb.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });

    // Ruler
    let ml = layout.master_lane;
    for b in 0..span_bars {
        let bx = ml.x + (b as f32 / span_bars.max(1) as f32) * ml.width;
        let lbl = format!("{}", start_bar + b);
        ctx.text.draw_label(
            &lbl,
            &type_scale::MONO_10_5,
            Rect::new(bx + 3.0, tb.bottom() + 4.0, 24.0, 18.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, ml.y),
            to: Point::new(bx, up.bottom() - 6.0),
            width: 0.75,
            color: pal.line.with_alpha(0.45),
        });
    }

    // Master Comp row
    ctx.text.draw_label(
        "Comp",
        &type_scale::LABEL_12,
        Rect::new(up.x + 12.0, ml.y, 64.0, ml.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    if vm.project_title == "Quiet Hours" {
        let comp_peaks = synth_waveform(888, 640, 0.76);
        draw_waveform_ribbon(
            ml.inflate_xy(0.0, -6.0),
            &comp_peaks,
            track_col.with_alpha(0.82),
            ctx.cmds,
        );
    } else if let Some(peaks) = vm
        .selected_clip()
        .map(|c| &c.peaks)
        .filter(|p| !p.is_empty())
    {
        draw_waveform_ribbon(
            ml.inflate_xy(0.0, -6.0),
            peaks,
            track_col.with_alpha(0.82),
            ctx.cmds,
        );
    }

    // Crossfade seam lines & badges derived from active take ranges
    let mut seams: Vec<(f32, String)> = Vec::new();
    for take in &vm.comp_takes {
        for &(s, _) in &take.active_ranges {
            seams.push((s, format!("T{}", take.index)));
        }
    }
    seams.sort_by(|a, b| a.0.total_cmp(&b.0));
    let span_f = span_bars.max(1) as f32;
    let first_nonzero = seams
        .iter()
        .find(|&&(off, _)| off > 0.01)
        .map(|&(off, _)| off);
    for (off, tag) in &seams {
        let sx = ml.x + (*off / span_f).clamp(0.0, 1.0) * ml.width;
        let is_primary = first_nonzero.is_some_and(|f| (*off - f).abs() < 0.05);
        if *off > 0.01 {
            ctx.cmds.push(Command::Line {
                from: Point::new(sx, ml.y),
                to: Point::new(sx, ml.bottom()),
                width: 1.5,
                color: pal.select,
            });
            let badge = Rect::new(sx - 6.0, ml.y + 1.0, 12.0, 12.0);
            ctx.cmds.push(Command::RoundedRect {
                rect: badge,
                radii: [3.0; 4],
                fill: if is_primary { pal.select } else { pal.raised },
                border_width: 1.0,
                border_color: pal.select,
            });
            ctx.text.draw_label(
                "×",
                &type_scale::CAPTION_10,
                badge,
                TextAlign::Center,
                if is_primary {
                    pal.on_primary
                } else {
                    pal.select
                },
                ctx.cmds,
            );
        }
        ctx.text.draw_label(
            tag,
            &type_scale::CAPTION_10,
            Rect::new(
                sx + if *off > 0.01 { 12.0 } else { 4.0 },
                ml.y + 3.0,
                26.0,
                14.0,
            ),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }

    // Take lanes
    for (idx, &(tid, tr)) in layout.take_lanes.iter().enumerate() {
        let Some(take) = vm.comp_takes.get(idx) else {
            continue;
        };
        ctx.cmds.push(Command::Line {
            from: Point::new(up.x + 8.0, tr.y - 2.0),
            to: Point::new(up.right() - 8.0, tr.y - 2.0),
            width: 1.0,
            color: pal.line,
        });
        ctx.text.draw_label(
            &take.label,
            &type_scale::LABEL_12,
            Rect::new(up.x + 12.0, tr.y + 4.0, 68.0, 16.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &take.subtitle,
            &type_scale::CAPTION_10,
            Rect::new(up.x + 12.0, tr.y + 21.0, 88.0, 14.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &take.usage_label,
            &type_scale::CAPTION_10,
            Rect::new(up.x + 12.0, tr.y + 36.0, 88.0, 14.0),
            TextAlign::Start,
            if take.active_ranges.is_empty() {
                pal.muted
            } else {
                pal.sub
            },
            ctx.cmds,
        );

        // Full take waveform
        let alpha = if take.active_ranges.is_empty() {
            0.42
        } else {
            0.72
        };
        draw_waveform_ribbon(
            tr.inflate_xy(0.0, -6.0),
            &take.peaks,
            track_col.with_alpha(alpha),
            ctx.cmds,
        );

        // Highlighted active swipe segments!
        for &(s_bar, e_bar) in &take.active_ranges {
            let sx = tr.x + (s_bar / span_f) * tr.width;
            let ex = tr.x + (e_bar / span_f) * tr.width;
            let seg = Rect::new(sx, tr.y + 2.0, (ex - sx).max(6.0), tr.height - 4.0);
            ctx.cmds.push(Command::RoundedRect {
                rect: seg,
                radii: [radius::CHIP; 4],
                fill: track_col.with_alpha(0.18),
                border_width: 1.25,
                border_color: track_col.with_alpha(0.80),
            });
        }
        let _ = tid;
    }

    // Playhead vertical line
    let clip_start_tick = vm.selected_clip().map_or(0.0, |c| c.start_tick);
    let clip_len_ticks = vm
        .selected_clip()
        .map_or(8.0 * bar_ticks, |c| c.length_ticks.max(1.0));
    let ph_norm = (vm.playhead_tick - clip_start_tick) / clip_len_ticks;
    if (0.0..=1.0).contains(&ph_norm) {
        let ph_x = ml.x + ph_norm as f32 * ml.width;
        ctx.cmds.push(Command::Line {
            from: Point::new(ph_x, tb.bottom() + 14.0),
            to: Point::new(ph_x, up.bottom() - 4.0),
            width: 1.5,
            color: pal.playhead,
        });
    }
    ctx.cmds.push(Command::PopClip);

    // 2. Lower Enlarged Waveform Zoom Sheet
    zoom::paint_zoom_sheet(
        ctx,
        layout,
        vm,
        track_col,
        start_bar,
        span_bars,
        &seams,
        clay_budget,
        input,
    );
}

pub(crate) fn draw_waveform_ribbon(
    rect: Rect,
    peaks: &[(f32, f32)],
    color: Color,
    cmds: &mut Vec<Command>,
) {
    purloom_widgets::draw_waveform_columns(rect, peaks, color, cmds);
}
