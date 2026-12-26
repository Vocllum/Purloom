//! Device EQ Peek (`Ladder 24`) and Comp Crossfade Popover (`交叉淡化`) card painters.

use std::sync::Arc;

use purloom_gfx::{Command, LineCapStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{radius, type_scale, InputState, PeekState, TextAlign};
use purloom_widgets::{
    draw_eq_curve, draw_knob, draw_osc_display, draw_pill_button, draw_scrub_field,
    draw_toggle_switch, draw_well, EqCurveSpec, Icon, KnobSpec, KnobStyle, OscDisplaySpec,
    PaintCtx, PillVariant, WidgetState,
};

use crate::peek::{
    PeekLayout, ID_PEEK_CLOSE_BASE, ID_PEEK_KNOB_BASE, ID_PEEK_PIN_BASE, ID_PEEK_PROMOTE_BASE,
    ID_XFADE_ZERO,
};
use crate::snapshot::{CrossfadeCurve, DeviceKindVm, StudioViewModel};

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
    let dev_idx = vm.devices.iter().position(|d| d.id == dev_id);
    let dev = dev_idx.map(|i| &vm.devices[i]);
    let tr_name = vm.selected_track().map_or("轨道", |t| t.name.as_str());
    let left = layout.neighbors[0].map_or(r.x + 8., |(_, rect)| rect.right() + 3.);
    let right = layout.neighbors[1].map_or(layout.promote_btn.x - 4., |(_, rect)| rect.x - 3.);
    let space = (right - left).max(0.);
    let name_width = (space * 0.56).max(100.).min(space);
    if space - name_width > 35. {
        ctx.cmds.push(Command::Circle {
            center: Point::new(left + 4., layout.header.center().y),
            radius: 3.,
            color: tcol,
        });
        ctx.text.draw_label(
            tr_name,
            &type_scale::SMALL_10_5,
            Rect::new(
                left + 12.,
                r.y,
                space - name_width - 16.,
                layout.header.height,
            ),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }
    let active_name = dev.map_or("设备已不可用", |d| d.name.as_str());
    ctx.text.draw_label(
        active_name,
        &type_scale::LABEL_12,
        Rect::new(right - name_width, r.y, name_width, layout.header.height),
        TextAlign::Center,
        pal.ink,
        ctx.cmds,
    );
    for ((id, icon), neighbor) in [
        (super::ID_PEEK_PREV, Icon::ChevronLeft),
        (super::ID_PEEK_NEXT, Icon::Expand),
    ]
    .into_iter()
    .zip(layout.neighbors)
    {
        if let Some((_, button)) = neighbor {
            draw_pill_button(
                ctx,
                button,
                None,
                Some(icon),
                PillVariant::Ghost,
                WidgetState::from_input(id.child(layout.id), input),
            );
        }
    }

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
    let sub_lbl = if let Some(d) = dev {
        let position = dev_idx.unwrap_or_default() + 1;
        format!(
            "设备 {position}/{}   ·   {}   {}",
            vm.devices.len(),
            d.preset,
            d.subtitle
        )
    } else {
        "—".to_owned()
    };
    ctx.text.draw_label(
        &sub_lbl,
        &type_scale::CAPTION_10,
        Rect::new(r.x + 14.0, sub_y, r.width - 28.0, 18.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );

    let graph_y = sub_y + 24.;
    let knob_top = layout
        .knobs
        .first()
        .map_or(r.bottom() - 8., |(_, rect)| rect.y);
    let body_r = Rect::new(
        r.x + 14.0,
        graph_y,
        r.width - 28.0,
        (knob_top - graph_y - 6.).clamp(0., 126.),
    );
    if let Some(d) = dev {
        let accent = if d.enabled { tcol } else { pal.muted };
        let show_eq = matches!(
            d.kind,
            DeviceKindVm::Ladder24 | DeviceKindVm::TiltEq | DeviceKindVm::PeakEq
        ) || matches!(&d.kind, DeviceKindVm::Generic { suite_id, .. } if suite_id.contains("peak-eq") || suite_id.contains("lowpass"));
        let show_osc = matches!(
            d.kind,
            DeviceKindVm::PolySynth
                | DeviceKindVm::BasicSynth
                | DeviceKindVm::FmSynth
                | DeviceKindVm::WavetableSynth
                | DeviceKindVm::AudioRateFm
                | DeviceKindVm::ModMatrixVoice
        ) || matches!(&d.kind, DeviceKindVm::Generic { suite_id, .. } if suite_id.contains("basic-synth") || suite_id.contains("wavetable-synth"));
        if show_eq {
            let cutoff = d.params.first().map_or(0.69, |p| p.value);
            let reso = d.params.get(1).map_or(0.18, |p| p.value);
            let mut spec = EqCurveSpec::new(d.filter_mode, cutoff, reso, accent);
            spec.header_readout = Some(&d.subtitle);
            let _ = draw_eq_curve(ctx, body_r, &spec, false, false);
        } else if show_osc {
            let detune = d.params.first().map_or(0.35, |p| p.value);
            draw_osc_display(
                ctx,
                body_r,
                &OscDisplaySpec {
                    wave: d.osc_wave,
                    detune_norm: detune,
                    voices: 5,
                    accent,
                    header_readout: Some(&d.subtitle),
                },
            );
        } else {
            draw_well(body_r, radius::CONTROL, None, pal, ctx.cmds);
            let (cat, sid) = match &d.kind {
                DeviceKindVm::Generic { suite_id, category } => {
                    (category.as_str(), suite_id.as_str())
                }
                _ => (d.subtitle.as_str(), d.name.as_str()),
            };
            let state_txt = if d.enabled { "已启用" } else { "已旁通" };
            let summary = format!("{cat} · {sid} · {} · {state_txt}", d.preset);
            ctx.text.draw_label(
                &summary,
                &type_scale::MONO_10_5,
                body_r.inflate_xy(-12.0, -8.0),
                TextAlign::Center,
                pal.sub,
                ctx.cmds,
            );
        }

        let knob_style = if layout.knobs.len() > 5 {
            KnobStyle::Mini
        } else {
            KnobStyle::Standard
        };
        for &(pid, kr) in &layout.knobs {
            if let Some(p) = d.params.iter().find(|p| p.id == pid) {
                let wid = ID_PEEK_KNOB_BASE.child(pid);
                let kspec = KnobSpec::new(p.value, accent)
                    .bipolar(p.bipolar)
                    .default_value(p.default)
                    .mod_range(p.mod_range)
                    .label(&p.label)
                    .readout(&p.readout)
                    .style(knob_style);
                let _ = draw_knob(
                    ctx,
                    kr,
                    &kspec,
                    WidgetState::from_input(wid, input).disabled(!d.enabled),
                );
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
    let track_col = vm.track_color(vm.selected_track_id, ctx.theme);

    ctx.text.draw_label(
        "交叉淡化",
        &type_scale::LABEL_12,
        Rect::new(r.x + 12.0, r.y + 8.0, 66.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let active_indices: Vec<usize> = vm
        .comp_takes
        .iter()
        .filter(|t| !t.active_ranges.is_empty())
        .map(|t| t.index)
        .collect();
    let seam_lbl = if active_indices.len() >= 2 {
        format!(
            "T{} → T{} · {}",
            active_indices[0],
            active_indices[1],
            vm.format_playhead_bar_beat()
        )
    } else {
        vm.format_playhead_bar_beat()
    };
    ctx.text.draw_label(
        &seam_lbl,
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
    let mut s2 = StrokeStyle::new(1.5, track_col);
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
