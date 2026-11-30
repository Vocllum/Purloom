//! Lower enlarged waveform zoom sheet for Tide Comping Editor (`03_comp_tide.png`):
//! interactive zoom modes (`瞬态` / `过零点` / `频谱`), scrub fields (`增益` / `淡入` / `淡出` /
//! `交叉淡化`), stitched Master Comp zoom waveform with crossfade & fade curves, and
//! `固化拼接` + Clay primary CTA `拼接为新片段`.

use std::sync::Arc;

use purloom_gfx::{Color, Command, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{
    radius, type_scale, ClayBudget, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign,
    WidgetId, ZLayer, PPQ,
};
use purloom_widgets::{
    draw_pill_button, draw_scrub_field, draw_segmented_control, draw_sheet, PaintCtx, PillVariant,
    SegmentItem, WidgetState,
};

use crate::comping::{
    comp_reference_clip, draw_empty_waveform_placeholder, draw_stitched_comp_waveform,
    draw_waveform_ribbon, slice_peaks, CompLayout, CompSegmentSpan, ID_COMP_FLATTEN,
    ID_COMP_NEW_CLIP, LABEL_COL_W,
};
use crate::snapshot::{CompZoomTab, CrossfadeCurve, StudioViewModel};

pub const ID_COMP_ZOOM_TRANSIENT: WidgetId = WidgetId::named("comp.zoom.transient");
pub const ID_COMP_ZOOM_ZERO: WidgetId = WidgetId::named("comp.zoom.zero");
pub const ID_COMP_ZOOM_SPECTRUM: WidgetId = WidgetId::named("comp.zoom.spectrum");
pub const ID_COMP_SCRUB_GAIN: WidgetId = WidgetId::named("comp.scrub.gain");
pub const ID_COMP_SCRUB_FADE_IN: WidgetId = WidgetId::named("comp.scrub.fade_in");
pub const ID_COMP_SCRUB_FADE_OUT: WidgetId = WidgetId::named("comp.scrub.fade_out");
pub const ID_COMP_SCRUB_XFADE: WidgetId = WidgetId::named("comp.scrub.xfade");
pub const ID_COMP_ZOOM_WAVE: WidgetId = WidgetId::named("comp.zoom.wave");

#[derive(Clone, Copy, Debug)]
pub(crate) struct ZoomSheetLayout {
    pub flatten_btn: Rect,
    pub new_clip_btn: Rect,
    pub zoom_tab_seg: Rect,
    pub zoom_tab_rects: [Rect; 3],
    pub scrub_gain: Rect,
    pub scrub_fade_in: Rect,
    pub scrub_fade_out: Rect,
    pub scrub_xfade: Rect,
    pub zoom_wave: Rect,
}

pub(crate) fn layout_zoom_sheet(lo: Rect) -> ZoomSheetLayout {
    let new_clip_btn = Rect::new(lo.right() - 106.0, lo.y + 10.0, 94.0, 26.0);
    let flatten_btn = Rect::new(new_clip_btn.x - 76.0, lo.y + 10.0, 68.0, 26.0);

    let max_seg_w = (flatten_btn.x - lo.x - 130.0).clamp(96.0, 156.0);
    let seg_x = (lo.x + 264.0)
        .min(flatten_btn.x - max_seg_w - 8.0)
        .max(lo.x + 12.0);
    let zoom_tab_seg = Rect::new(seg_x, lo.y + 11.0, max_seg_w, 22.0);
    let sw = (zoom_tab_seg.width - 4.0) / 3.0;
    let zoom_tab_rects = [
        Rect::new(zoom_tab_seg.x + 2.0, zoom_tab_seg.y + 2.0, sw, 18.0),
        Rect::new(zoom_tab_seg.x + 2.0 + sw, zoom_tab_seg.y + 2.0, sw, 18.0),
        Rect::new(
            zoom_tab_seg.x + 2.0 + sw * 2.0,
            zoom_tab_seg.y + 2.0,
            sw,
            18.0,
        ),
    ];

    let avail_h = (lo.height - 46.0 - 6.0).max(112.0);
    let row_step = (avail_h / 4.0).clamp(28.0, 38.0);
    let field_h = (row_step - 14.0).clamp(16.0, 20.0);
    let mut scrubs = [Rect::ZERO; 4];
    for (idx, slot) in scrubs.iter_mut().enumerate() {
        let fy = lo.y + 46.0 + idx as f32 * row_step;
        *slot = Rect::new(lo.x + 12.0, fy + 13.0, 88.0, field_h);
    }

    let zoom_wave = Rect::new(
        lo.x + LABEL_COL_W + 6.0,
        lo.y + 48.0,
        (lo.width - LABEL_COL_W - 18.0).max(80.0),
        (lo.height - 60.0).max(80.0),
    );

    ZoomSheetLayout {
        flatten_btn,
        new_clip_btn,
        zoom_tab_seg,
        zoom_tab_rects,
        scrub_gain: scrubs[0],
        scrub_fade_in: scrubs[1],
        scrub_fade_out: scrubs[2],
        scrub_xfade: scrubs[3],
        zoom_wave,
    }
}

pub(crate) fn register_zoom_hits(layout: &CompLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_COMP_ZOOM_TRANSIENT, layout.zoom_tab_rects[0]),
        (ID_COMP_ZOOM_ZERO, layout.zoom_tab_rects[1]),
        (ID_COMP_ZOOM_SPECTRUM, layout.zoom_tab_rects[2]),
        (ID_COMP_FLATTEN, layout.flatten_btn),
        (ID_COMP_NEW_CLIP, layout.new_clip_btn),
    ] {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::HOVER | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }

    for (id, r) in [
        (ID_COMP_SCRUB_GAIN, layout.scrub_gain),
        (ID_COMP_SCRUB_FADE_IN, layout.scrub_fade_in),
        (ID_COMP_SCRUB_FADE_OUT, layout.scrub_fade_out),
        (ID_COMP_SCRUB_XFADE, layout.scrub_xfade),
    ] {
        hits.add(
            HitRegion::new(
                id,
                r,
                Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
    }

    hits.add(
        HitRegion::new(
            ID_COMP_ZOOM_WAVE,
            layout.zoom_wave,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::HOVER,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Crosshair),
    );
}

pub(crate) fn paint_zoom_sheet(
    ctx: &mut PaintCtx<'_>,
    layout: &CompLayout,
    vm: &StudioViewModel,
    track_col: Color,
    segments: &[CompSegmentSpan],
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

    let clip = comp_reference_clip(vm);
    let title = clip
        .map(|c| c.title.as_str())
        .or_else(|| vm.selected_track().map(|t| t.name.as_str()))
        .unwrap_or("Comp");
    let title_w = (layout.zoom_tab_seg.x - (lo.x + 12.0) - 8.0).clamp(48.0, 90.0);
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_13,
        Rect::new(lo.x + 12.0, lo.y + 12.0, title_w, 20.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    let used_takes = vm
        .comp_takes
        .iter()
        .filter(|t| !t.active_ranges.is_empty())
        .count();
    let sub_x = lo.x + 12.0 + title_w + 4.0;
    let sub_w = (layout.zoom_tab_seg.x - sub_x - 6.0).max(0.0);
    if sub_w >= 48.0 {
        let sub_lbl = format!(
            "音频 · {}–{} 小节 · 取自 {} 条",
            layout.start_bar,
            layout.start_bar + layout.span_bars,
            used_takes
        );
        ctx.text.draw_label(
            &sub_lbl,
            &type_scale::CAPTION_10,
            Rect::new(sub_x, lo.y + 13.0, sub_w, 18.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    let tab_ids = [
        ID_COMP_ZOOM_TRANSIENT,
        ID_COMP_ZOOM_ZERO,
        ID_COMP_ZOOM_SPECTRUM,
    ];
    let active_tab = match vm.comp_zoom_tab {
        CompZoomTab::Transient => 0,
        CompZoomTab::ZeroCrossing => 1,
        CompZoomTab::Spectrum => 2,
    };
    let hovered_tab = tab_ids.iter().position(|&id| input.hovered() == Some(id));
    let pressed_tab = tab_ids.iter().position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.zoom_tab_seg,
        &[
            SegmentItem::text("瞬态"),
            SegmentItem::text("过零点"),
            SegmentItem::text("频谱"),
        ],
        active_tab,
        hovered_tab,
        pressed_tab,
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

    // Interactive left-column scrub fields
    let ms_per_tick = 60_000.0 / (vm.bpm.max(20.0) * PPQ);
    let gain_db = if vm.comp_clip_gain_db.abs() > 1e-4 {
        vm.comp_clip_gain_db
    } else {
        clip.map_or(vm.comp_clip_gain_db, |c| c.gain_db)
    };
    let fi_ms = if vm.comp_fade_in_ms > 0.0 {
        vm.comp_fade_in_ms
    } else {
        clip.map_or(0.0, |c| (c.fade_in_ticks * ms_per_tick) as f32)
    };
    let fo_ms = if vm.comp_fade_out_ms > 0.0 {
        vm.comp_fade_out_ms
    } else {
        clip.map_or(0.0, |c| (c.fade_out_ticks * ms_per_tick) as f32)
    };
    let gain_str = format!("{gain_db:+.1} dB");
    let fi_str = format!("{fi_ms:.0} ms");
    let fo_str = format!("{fo_ms:.0} ms");
    let xfade_str = format!("{:.0} ms", vm.comp_crossfade_ms);

    for (id, field_r, lbl, val) in [
        (
            ID_COMP_SCRUB_GAIN,
            layout.scrub_gain,
            "增益",
            gain_str.as_str(),
        ),
        (
            ID_COMP_SCRUB_FADE_IN,
            layout.scrub_fade_in,
            "淡入",
            fi_str.as_str(),
        ),
        (
            ID_COMP_SCRUB_FADE_OUT,
            layout.scrub_fade_out,
            "淡出",
            fo_str.as_str(),
        ),
        (
            ID_COMP_SCRUB_XFADE,
            layout.scrub_xfade,
            "交叉淡化",
            xfade_str.as_str(),
        ),
    ] {
        ctx.text.draw_label(
            lbl,
            &type_scale::CAPTION_10,
            Rect::new(field_r.x, field_r.y - 13.0, field_r.width, 12.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_scrub_field(
            ctx,
            field_r,
            val,
            None,
            TextAlign::Start,
            WidgetState::from_input(id, input),
        );
    }

    // Enlarged waveform canvas
    let zw = layout.zoom_wave;
    let zw_hovered = input.hovered() == Some(ID_COMP_ZOOM_WAVE);
    ctx.cmds.push(Command::RoundedRect {
        rect: zw,
        radii: [radius::CONTROL; 4],
        fill: pal.sheet_2.with_alpha(0.6),
        border_width: 1.0,
        border_color: if zw_hovered {
            pal.line_strong
        } else {
            pal.line
        },
    });
    ctx.cmds.push(Command::PushRoundedClip {
        rect: zw,
        radius: radius::CONTROL,
    });

    let wave_inner = zw.inflate_xy(-4.0, -16.0);
    if vm.comp_zoom_tab == CompZoomTab::Spectrum {
        paint_spectrum_backdrop(ctx, wave_inner, vm, track_col, segments);
    }

    let solo_take = vm.comp_takes.iter().find(|t| t.solo);
    if let Some(st) = solo_take {
        if st.peaks.is_empty() {
            draw_empty_waveform_placeholder(ctx, wave_inner, "当前试听轨暂无波形");
        } else {
            draw_waveform_ribbon(
                wave_inner,
                &st.peaks,
                pal.playhead.with_alpha(0.78),
                ctx.cmds,
            );
        }
    } else {
        draw_stitched_comp_waveform(ctx, wave_inner, vm, track_col, segments, 0.78, false);
    }

    if vm.comp_zoom_tab == CompZoomTab::Transient {
        paint_transient_markers(ctx, zw, wave_inner, vm, segments);
    } else if vm.comp_zoom_tab == CompZoomTab::ZeroCrossing {
        let mid_y = zw.center().y;
        ctx.cmds.push(Command::Line {
            from: Point::new(zw.x + 2.0, mid_y),
            to: Point::new(zw.right() - 2.0, mid_y),
            width: 0.75,
            color: pal
                .select
                .with_alpha(if vm.comp_zero_cross { 0.40 } else { 0.20 }),
        });
    }

    // Seams, crossfade curve indicators, and take tags
    let total_ms = (layout.span_ticks * ms_per_tick).max(1.0) as f32;
    let xfade_half_px = ((vm.comp_crossfade_ms / total_ms) * zw.width * 0.5).clamp(5.0, 22.0);
    for seg in segments {
        let sx = zw.x + seg.start_norm * zw.width;
        if (0.005..0.995).contains(&seg.start_norm) {
            ctx.cmds.push(Command::Line {
                from: Point::new(sx, zw.y),
                to: Point::new(sx, zw.bottom()),
                width: 1.25,
                color: pal.select.with_alpha(0.78),
            });
            paint_seam_crossfade_overlay(
                ctx,
                sx,
                zw,
                xfade_half_px,
                vm.comp_curve,
                vm.comp_zoom_tab == CompZoomTab::ZeroCrossing && vm.comp_zero_cross,
            );
        }
        let tag = format!("T{}", seg.take_index);
        ctx.text.draw_label(
            &tag,
            &type_scale::CAPTION_10,
            Rect::new(sx + 5.0, zw.y + 4.0, 26.0, 14.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }

    // Dynamic fade-in / fade-out envelope curves
    let max_fade_px = (zw.width * 0.35).max(14.0);
    let fi_px = if fi_ms > 0.5 {
        ((fi_ms / total_ms) * zw.width).clamp(12.0, max_fade_px)
    } else {
        0.0
    };
    let fo_px = if fo_ms > 0.5 {
        ((fo_ms / total_ms) * zw.width).clamp(14.0, max_fade_px)
    } else {
        0.0
    };
    if fi_px > 0.0 {
        let mut p = PathData::new();
        p.move_to(Point::new(zw.x + 2.0, zw.center().y));
        p.quad_to(
            Point::new(zw.x + fi_px * 0.35, zw.y + 18.0),
            Point::new(zw.x + fi_px, zw.y + 14.0),
        );
        ctx.cmds.push(Command::Path {
            path: Arc::new(p),
            fill: None,
            stroke: Some(StrokeStyle::new(1.5, pal.ink.with_alpha(0.85))),
        });
    }
    if fo_px > 0.0 {
        let mut p = PathData::new();
        p.move_to(Point::new(zw.right() - fo_px, zw.y + 14.0));
        p.quad_to(
            Point::new(zw.right() - fo_px * 0.35, zw.y + 18.0),
            Point::new(zw.right() - 2.0, zw.center().y),
        );
        ctx.cmds.push(Command::Path {
            path: Arc::new(p),
            fill: None,
            stroke: Some(StrokeStyle::new(1.5, pal.ink.with_alpha(0.85))),
        });
    }

    // Playhead inside zoom wave
    let ph_norm = (vm.playhead_tick - layout.origin_tick) / layout.span_ticks.max(1.0);
    if (0.0..=1.0).contains(&ph_norm) {
        let ph_x = zw.x + ph_norm as f32 * zw.width;
        ctx.cmds.push(Command::Line {
            from: Point::new(ph_x, zw.y + 2.0),
            to: Point::new(ph_x, zw.bottom() - 2.0),
            width: 1.25,
            color: pal.playhead,
        });
    }

    ctx.cmds.push(Command::PopClip);
    ctx.cmds.push(Command::PopClip);
}

fn paint_seam_crossfade_overlay(
    ctx: &mut PaintCtx<'_>,
    sx: f32,
    zw: Rect,
    half_px: f32,
    curve: CrossfadeCurve,
    show_zero_dot: bool,
) {
    let pal = ctx.palette;
    let x0 = (sx - half_px).max(zw.x + 1.0);
    let x1 = (sx + half_px).min(zw.right() - 1.0);
    let top_y = zw.y + 18.0;
    let bot_y = zw.bottom() - 10.0;
    if x1 <= x0 + 2.0 || bot_y <= top_y + 4.0 {
        return;
    }

    let mut out_curve = PathData::new();
    let mut in_curve = PathData::new();
    out_curve.move_to(Point::new(x0, top_y));
    in_curve.move_to(Point::new(x0, bot_y));
    if curve == CrossfadeCurve::EqualPower {
        out_curve.quad_to(
            Point::new(sx + half_px * 0.2, top_y + 4.0),
            Point::new(x1, bot_y),
        );
        in_curve.quad_to(
            Point::new(sx - half_px * 0.2, top_y + 4.0),
            Point::new(x1, top_y),
        );
    } else {
        out_curve.line_to(Point::new(x1, bot_y));
        in_curve.line_to(Point::new(x1, top_y));
    }
    ctx.cmds.push(Command::Path {
        path: Arc::new(out_curve),
        fill: None,
        stroke: Some(StrokeStyle::new(1.0, pal.select.with_alpha(0.55))),
    });
    ctx.cmds.push(Command::Path {
        path: Arc::new(in_curve),
        fill: None,
        stroke: Some(StrokeStyle::new(1.0, pal.select.with_alpha(0.55))),
    });
    if show_zero_dot {
        ctx.cmds.push(Command::Circle {
            center: Point::new(sx, zw.center().y),
            radius: 3.0,
            color: pal.select,
        });
    }
}

fn paint_transient_markers(
    ctx: &mut PaintCtx<'_>,
    zw: Rect,
    wave_inner: Rect,
    vm: &StudioViewModel,
    segments: &[CompSegmentSpan],
) {
    let pal = ctx.palette;
    let mut prev_amp = 0.0_f32;
    let mut last_x = f32::NEG_INFINITY;
    let draw_from_slice = |slice: &[(f32, f32)],
                           rx: f32,
                           rw: f32,
                           prev: &mut f32,
                           last_mark_x: &mut f32,
                           cmds: &mut Vec<Command>| {
        if slice.is_empty() || rw <= 1.0 {
            return;
        }
        let n = slice.len() as f32;
        for (i, &(lo, hi)) in slice.iter().enumerate() {
            let amp = lo.abs().max(hi.abs());
            let x = rx + (i as f32 / n) * rw;
            if amp > 0.42 && (amp - *prev) > 0.20 && (x - *last_mark_x) >= 18.0 {
                cmds.push(Command::Line {
                    from: Point::new(x, zw.y + 16.0),
                    to: Point::new(x, zw.bottom() - 4.0),
                    width: 1.0,
                    color: pal.playhead.with_alpha(0.45),
                });
                cmds.push(Command::Circle {
                    center: Point::new(x, zw.y + 17.0),
                    radius: 2.0,
                    color: pal.playhead.with_alpha(0.85),
                });
                *last_mark_x = x;
            }
            *prev = amp * 0.65 + *prev * 0.35;
        }
    };

    if !segments.is_empty() {
        for seg in segments {
            let Some(take) = vm.comp_takes.iter().find(|t| t.id == seg.take_id) else {
                continue;
            };
            let slice = slice_peaks(&take.peaks, seg.start_norm, seg.end_norm);
            let rx = wave_inner.x + seg.start_norm * wave_inner.width;
            let rw = (seg.end_norm - seg.start_norm) * wave_inner.width;
            draw_from_slice(slice, rx, rw, &mut prev_amp, &mut last_x, ctx.cmds);
        }
    } else if let Some(peaks) = comp_reference_clip(vm)
        .map(|c| c.peaks.as_slice())
        .filter(|p| !p.is_empty())
    {
        draw_from_slice(
            peaks,
            wave_inner.x,
            wave_inner.width,
            &mut prev_amp,
            &mut last_x,
            ctx.cmds,
        );
    }
}

fn paint_spectrum_backdrop(
    ctx: &mut PaintCtx<'_>,
    wave_inner: Rect,
    vm: &StudioViewModel,
    track_col: Color,
    segments: &[CompSegmentSpan],
) {
    if wave_inner.width < 16.0 || wave_inner.height < 16.0 {
        return;
    }
    let bins = 48_usize;
    let bin_w = (wave_inner.width / bins as f32).max(2.0);
    for b in 0..bins {
        let u0 = b as f32 / bins as f32;
        let u1 = (b + 1) as f32 / bins as f32;
        let energy = sample_bin_energy(vm, segments, u0, u1);
        if energy <= 0.01 {
            continue;
        }
        let h = (energy * wave_inner.height * 0.92).clamp(3.0, wave_inner.height);
        let r = Rect::new(
            wave_inner.x + b as f32 * bin_w + 0.5,
            wave_inner.bottom() - h,
            (bin_w - 1.5).max(1.0),
            h,
        );
        ctx.cmds.push(Command::Rect {
            rect: r,
            radius: 1.5,
            color: track_col.with_alpha(0.16 + 0.14 * energy),
        });
    }
}

fn sample_bin_energy(vm: &StudioViewModel, segments: &[CompSegmentSpan], u0: f32, u1: f32) -> f32 {
    let mid = (u0 + u1) * 0.5;
    let peaks = if let Some(seg) = segments
        .iter()
        .find(|s| (s.start_norm..=s.end_norm).contains(&mid))
    {
        vm.comp_takes
            .iter()
            .find(|t| t.id == seg.take_id)
            .map(|t| t.peaks.as_slice())
            .unwrap_or(&[])
    } else {
        comp_reference_clip(vm)
            .map(|c| c.peaks.as_slice())
            .unwrap_or(&[])
    };
    let slice = slice_peaks(peaks, u0, u1);
    if slice.is_empty() {
        return 0.0;
    }
    let sum: f32 = slice.iter().map(|&(lo, hi)| lo.abs().max(hi.abs())).sum();
    (sum / slice.len() as f32).clamp(0.0, 1.0)
}
