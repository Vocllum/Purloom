//! Device EQ Peek (`Ladder 24`) and Comp Crossfade Popover (`交叉淡化`) card painters.

use std::sync::Arc;

use purloom_gfx::{Color, Command, LineCapStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{radius, type_scale, ClipHue, InputState, PeekState, TextAlign};
use purloom_widgets::{
    draw_eq_curve, draw_knob, draw_pill_button, draw_scrub_field, draw_toggle_switch, draw_well,
    EqCurveSpec, Icon, KnobSpec, KnobStyle, PaintCtx, PillVariant, WidgetState,
};

use crate::peek::{
    PeekLayout, ID_PEEK_CLOSE_BASE, ID_PEEK_KNOB_BASE, ID_PEEK_PIN_BASE, ID_PEEK_PROMOTE_BASE,
    ID_XFADE_ZERO,
};
use crate::snapshot::{CrossfadeCurve, StudioViewModel};

pub(crate) fn paint_device_peek(
    ctx: &mut PaintCtx<'_>,
    layout: &PeekLayout,
    peek: &PeekState,
    dev_id: u64,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let r = layout.rect;
    let tcol = vm.track_color(vm.selected_track_id, ctx.theme);
    let dev = vm
        .devices
        .iter()
        .find(|d| d.id == dev_id)
        .or_else(|| vm.devices.get(1));

    ctx.cmds.push(Command::Circle {
        center: Point::new(r.x + 16.0, layout.header.center().y),
        radius: 3.0,
        color: tcol,
    });
    ctx.text.draw_label(
        "Keys ›  Poly Synth",
        &type_scale::SMALL_10_5,
        Rect::new(r.x + 24.0, r.y, 118.0, layout.header.height),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let active_pill = Rect::new(r.x + 136.0, r.y + 6.0, 74.0, 22.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: active_pill,
        radii: [radius::CHIP; 4],
        fill: pal.ink,
        border_width: 0.0,
        border_color: Color::TRANSPARENT,
    });
    ctx.text.draw_label(
        "Ladder 24",
        &type_scale::LABEL_12,
        active_pill,
        TextAlign::Center,
        pal.on_primary,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "Parallel   Tilt EQ",
        &type_scale::SMALL_10_5,
        Rect::new(active_pill.right() + 10.0, r.y, 110.0, layout.header.height),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    draw_pill_button(
        ctx,
        layout.promote_btn,
        Some("在设备中打开 ›"),
        None,
        PillVariant::Ghost,
        WidgetState::from_input(ID_PEEK_PROMOTE_BASE.child(layout.id), input),
    );
    draw_pill_button(
        ctx,
        layout.pin_btn,
        None,
        Some(Icon::Pin),
        PillVariant::Ghost,
        WidgetState::from_input(ID_PEEK_PIN_BASE.child(layout.id), input).active(peek.pinned),
    );
    draw_pill_button(
        ctx,
        layout.close_btn,
        None,
        Some(Icon::Close),
        PillVariant::Ghost,
        WidgetState::from_input(ID_PEEK_CLOSE_BASE.child(layout.id), input),
    );

    let sub_y = layout.header.bottom() + 2.0;
    ctx.text.draw_label(
        "• Warm LP ⌄     轨道效   发送   自动化",
        &type_scale::CAPTION_10,
        Rect::new(r.x + 14.0, sub_y, r.width - 28.0, 18.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );

    let eq_r = Rect::new(r.x + 14.0, sub_y + 24.0, r.width - 28.0, 126.0);
    if let Some(d) = dev {
        let cutoff = d.params.first().map_or(0.69, |p| p.value);
        let reso = d.params.get(1).map_or(0.18, |p| p.value);
        let mut spec = EqCurveSpec::new(d.filter_mode, cutoff, reso, tcol);
        spec.header_readout = Some(&d.subtitle);
        let _ = draw_eq_curve(ctx, eq_r, &spec, false, false);

        for &(pid, kr) in &layout.knobs {
            if let Some(p) = d.params.iter().find(|p| p.id == pid) {
                let wid = ID_PEEK_KNOB_BASE.child(pid);
                let kspec = KnobSpec::new(p.value, tcol)
                    .default_value(p.default_value)
                    .label(&p.name)
                    .readout(&p.readout)
                    .style(KnobStyle::Standard);
                let _ = draw_knob(ctx, kr, &kspec, WidgetState::from_input(wid, input));
            }
        }
    }
}

pub(crate) fn paint_crossfade_peek(
    ctx: &mut PaintCtx<'_>,
    layout: &PeekLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let r = layout.rect;
    let guitar_col = ClipHue::Orange.color(ctx.theme);

    ctx.text.draw_label(
        "交叉淡化",
        &type_scale::LABEL_12,
        Rect::new(r.x + 12.0, r.y + 8.0, 66.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "T3 → T5 · 19.2.1",
        &type_scale::MONO_10_5,
        Rect::new(r.x + 74.0, r.y + 8.0, r.width - 90.0, 18.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    let diag = Rect::new(r.x + 12.0, r.y + 34.0, r.width - 24.0, 56.0);
    draw_well(diag, radius::CONTROL, None, pal, ctx.cmds);
    let mut c1 = PathData::new();
    let mut c2 = PathData::new();
    let pad = 10.0;
    let (x0, x1, y0, y1) = (
        diag.x + pad,
        diag.right() - pad,
        diag.y + pad,
        diag.bottom() - pad,
    );
    c1.move_to(Point::new(x0, y0));
    c2.move_to(Point::new(x0, y1));
    if vm.comp_curve == CrossfadeCurve::EqualPower {
        c1.quad_to(Point::new((x0 + x1) * 0.56, y0 + 4.0), Point::new(x1, y1));
        c2.quad_to(Point::new((x0 + x1) * 0.44, y0 + 4.0), Point::new(x1, y0));
    } else {
        c1.line_to(Point::new(x1, y1));
        c2.line_to(Point::new(x1, y0));
    }
    let mut s1 = StrokeStyle::new(1.5, pal.sub);
    s1.cap = LineCapStyle::Round;
    let mut s2 = StrokeStyle::new(1.5, guitar_col);
    s2.cap = LineCapStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(c1),
        fill: None,
        stroke: Some(s1),
    });
    ctx.cmds.push(Command::Path {
        path: Arc::new(c2),
        fill: None,
        stroke: Some(s2),
    });

    let len_y = diag.bottom() + 10.0;
    ctx.text.draw_label(
        "长度",
        &type_scale::CAPTION_10,
        Rect::new(r.x + 12.0, len_y, 50.0, 20.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let len_txt = format!("{:.0} ms", vm.comp_crossfade_ms);
    draw_scrub_field(
        ctx,
        Rect::new(r.right() - 68.0, len_y, 56.0, 20.0),
        &len_txt,
        None,
        TextAlign::Center,
        WidgetState::NORMAL,
    );

    let curve_y = len_y + 28.0;
    ctx.text.draw_label(
        "曲线",
        &type_scale::CAPTION_10,
        Rect::new(r.x + 12.0, curve_y, 44.0, 22.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let seg_r = Rect::new(r.right() - 182.0, curve_y, 170.0, 22.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: seg_r,
        radii: [radius::CONTROL; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    let eq_r = Rect::new(seg_r.x + 2.0, seg_r.y + 2.0, 100.0, 18.0);
    let lin_r = Rect::new(eq_r.right(), seg_r.y + 2.0, 66.0, 18.0);
    let is_eq = vm.comp_curve == CrossfadeCurve::EqualPower;
    for (btn_r, lbl, active) in [(eq_r, "Equal power", is_eq), (lin_r, "Linear", !is_eq)] {
        if active {
            purloom_ui_core::Elevation::E1Raised.emit(
                btn_r,
                radius::CHIP,
                pal.raised,
                pal,
                ctx.cmds,
            );
            ctx.cmds.push(Command::Outline {
                rect: btn_r,
                radius: radius::CHIP,
                width: 0.75,
                color: pal.line,
            });
        }
        ctx.text.draw_label(
            lbl,
            if active {
                &type_scale::LABEL_12
            } else {
                &type_scale::BODY_12
            },
            btn_r,
            TextAlign::Center,
            if active { pal.ink } else { pal.muted },
            ctx.cmds,
        );
    }

    let z_y = curve_y + 30.0;
    ctx.text.draw_label(
        "吸附到过零点",
        &type_scale::CAPTION_10,
        Rect::new(r.x + 12.0, z_y, 120.0, 18.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    if let Some(zr) = layout.xfade_zero {
        draw_toggle_switch(
            ctx,
            zr,
            if vm.comp_zero_cross { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_XFADE_ZERO, input),
        );
    }
}
