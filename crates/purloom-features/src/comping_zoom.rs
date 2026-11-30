//! Lower enlarged waveform zoom sheet for Tide Comping Editor (`03_comp_tide.png`).

use std::sync::Arc;

use purloom_gfx::{Color, Command, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{radius, type_scale, ClayBudget, InputState, TextAlign, PPQ};
use purloom_widgets::{
    draw_pill_button, draw_scrub_field, draw_segmented_control, draw_sheet, PaintCtx, PillVariant,
    SegmentItem, WidgetState,
};

use crate::comping::{draw_waveform_ribbon, CompLayout, ID_COMP_FLATTEN, ID_COMP_NEW_CLIP};
use crate::snapshot::{synth_waveform, StudioViewModel};

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_zoom_sheet(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    track_col: Color,
    start_bar: u32,
    span_bars: u32,
    seams: &[(f32, String)],
    clay_budget: &mut ClayBudget,
    input: &InputState,
) {
    let pal = ctx.palette;
    let lo = layout.lower_sheet;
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

    let title = vm
        .selected_clip()
        .map(|c| c.title.as_str())
        .or_else(|| vm.selected_track().map(|t| t.name.as_str()))
        .unwrap_or("Comp");
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_13,
        Rect::new(lo.x + 12.0, lo.y + 12.0, 96.0, 20.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let used_takes = vm
        .comp_takes
        .iter()
        .filter(|t| !t.active_ranges.is_empty())
        .count();
    let sub_lbl = format!(
        "音频 · {}–{} 小节 · 取自 {} 条",
        start_bar,
        start_bar + span_bars,
        used_takes
    );
    ctx.text.draw_label(
        &sub_lbl,
        &type_scale::CAPTION_10,
        Rect::new(lo.x + 104.0, lo.y + 13.0, 160.0, 18.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let _ = draw_segmented_control(
        ctx,
        Rect::new(lo.x + 266.0, lo.y + 11.0, 156.0, 22.0),
        &[
            SegmentItem::text("瞬态"),
            SegmentItem::text("过零点"),
            SegmentItem::text("频谱"),
        ],
        1,
        None,
        None,
        false,
    );

    draw_pill_button(
        ctx,
        layout.flatten_btn,
        Some("固化拼接"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_COMP_FLATTEN, input),
    );
    let cta_variant = PillVariant::primary_in(clay_budget, 0xC04F);
    draw_pill_button(
        ctx,
        layout.new_clip_btn,
        Some("拼接为新片段"),
        None,
        cta_variant,
        WidgetState::from_input(ID_COMP_NEW_CLIP, input),
    );

    let ms_per_tick = 60_000.0 / (vm.bpm.max(20.0) * PPQ);
    let clip = vm.selected_clip();
    let gain_str = format!("{:.1} dB", clip.map_or(0.0, |c| c.gain_db));
    let fi_ms = clip.map_or(0.0, |c| c.fade_in_ticks * ms_per_tick);
    let fo_ms = clip.map_or(0.0, |c| c.fade_out_ticks * ms_per_tick);
    let fi_str = format!("{fi_ms:.0} ms");
    let fo_str = format!("{fo_ms:.0} ms");
    let xfade_str = format!("{:.0} ms", vm.comp_crossfade_ms);
    let mut fy = lo.y + 48.0;
    for (lbl, val) in [
        ("增益", gain_str.as_str()),
        ("淡入", fi_str.as_str()),
        ("淡出", fo_str.as_str()),
        ("交叉淡化", xfade_str.as_str()),
    ] {
        ctx.text.draw_label(
            lbl,
            &type_scale::CAPTION_10,
            Rect::new(lo.x + 12.0, fy, 88.0, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_scrub_field(
            ctx,
            Rect::new(lo.x + 12.0, fy + 14.0, 88.0, 20.0),
            val,
            None,
            TextAlign::Start,
            WidgetState::NORMAL,
        );
        fy += 38.0;
    }

    let zw = layout.zoom_wave;
    ctx.cmds.push(Command::RoundedRect {
        rect: zw,
        radii: [radius::CONTROL; 4],
        fill: pal.sheet_2.with_alpha(0.6),
        border_width: 1.0,
        border_color: pal.line,
    });
    if vm.project_title == "Quiet Hours" {
        let big_peaks = synth_waveform(888, 1024, 0.74);
        draw_waveform_ribbon(
            zw.inflate_xy(-4.0, -18.0),
            &big_peaks,
            track_col.with_alpha(0.75),
            ctx.cmds,
        );
    } else if let Some(peaks) = clip.map(|c| &c.peaks).filter(|p| !p.is_empty()) {
        draw_waveform_ribbon(
            zw.inflate_xy(-4.0, -18.0),
            peaks,
            track_col.with_alpha(0.75),
            ctx.cmds,
        );
    }

    let span_f = span_bars.max(1) as f32;
    for (off, tag) in seams {
        let sx = zw.x + (*off / span_f).clamp(0.0, 1.0) * zw.width;
        if *off > 0.01 {
            ctx.cmds.push(Command::Line {
                from: Point::new(sx, zw.y),
                to: Point::new(sx, zw.bottom()),
                width: 1.25,
                color: pal.select.with_alpha(0.75),
            });
        }
        ctx.text.draw_label(
            tag,
            &type_scale::CAPTION_10,
            Rect::new(sx + 5.0, zw.y + 14.0, 24.0, 14.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }
    let mut fade_p = PathData::new();
    fade_p.move_to(Point::new(zw.right() - 28.0, zw.y + 16.0));
    fade_p.quad_to(
        Point::new(zw.right() - 8.0, zw.y + 22.0),
        Point::new(zw.right() - 2.0, zw.center().y),
    );
    ctx.cmds.push(Command::Path {
        path: Arc::new(fade_p),
        fill: None,
        stroke: Some(StrokeStyle::new(1.5, pal.ink)),
    });
    ctx.cmds.push(Command::PopClip);
}
