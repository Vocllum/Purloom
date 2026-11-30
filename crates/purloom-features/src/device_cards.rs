//! Individual device card painting helpers (Poly Synth, Ladder 24, Parallel Rack, Tilt EQ).

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_eq_curve, draw_knob, draw_osc_display, draw_pill_button, draw_well, EqCurveSpec,
    FilterMode, Icon, KnobSpec, KnobStyle, OscDisplaySpec, OscWave, PaintCtx, PillVariant,
    WidgetState,
};

use crate::device_dock::{DeviceCardLayout, ID_DEV_PARAM_BASE};
use crate::snapshot::{DeviceKindVm, DeviceVm, StudioViewModel};

pub(crate) fn paint_device_card(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    vm: &StudioViewModel,
    track_color: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    let r = card.rect;
    let selected = vm.selected_device_id == dev.id;
    ctx.cmds.push(Command::RoundedRect {
        rect: r,
        radii: [radius::CARD; 4],
        fill: pal.raised,
        border_width: if selected { 1.5 } else { 1.0 },
        border_color: if selected { pal.select } else { pal.line },
    });

    // Header: bypass dot + device title + preset dropdown
    ctx.cmds.push(Command::Circle {
        center: card.bypass_dot.center(),
        radius: 3.2,
        color: if dev.enabled { pal.select } else { pal.muted },
    });
    ctx.text.draw_label(
        &dev.name,
        &type_scale::LABEL_12,
        Rect::new(
            card.bypass_dot.right() + 4.0,
            r.y + 5.0,
            r.width * 0.55,
            22.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let preset_txt = format!("{} ⌄", dev.preset);
    ctx.text.draw_label(
        &preset_txt,
        &type_scale::SMALL_10_5,
        Rect::new(r.x + r.width * 0.52, r.y + 5.0, r.width * 0.44, 22.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    let disp_h = (r.height * 0.36).clamp(52.0, 96.0);
    let disp_r = Rect::new(r.x + 10.0, r.y + 30.0, (r.width - 20.0).max(12.0), disp_h);

    match dev.kind {
        DeviceKindVm::PolySynth => paint_poly_synth_body(ctx, card, dev, disp_r, track_color),
        DeviceKindVm::Ladder24 => paint_ladder_body(ctx, card, dev, disp_r, track_color),
        DeviceKindVm::ParallelRack => paint_parallel_body(ctx, r),
        DeviceKindVm::TiltEq => paint_tilt_body(ctx, card, dev, disp_r, track_color),
    }

    let knob_style = if dev.kind == DeviceKindVm::ParallelRack {
        KnobStyle::Mini
    } else {
        KnobStyle::Standard
    };
    for &(pid, kr) in &card.knob_rects {
        if let Some(p) = dev.params.iter().find(|p| p.id == pid) {
            let wid = ID_DEV_PARAM_BASE.child(pid);
            let spec = KnobSpec::new(p.value, track_color)
                .bipolar(p.bipolar)
                .default_value(p.default_value)
                .mod_range(p.mod_range)
                .label(&p.name)
                .readout(&p.readout)
                .style(knob_style);
            let _ = draw_knob(ctx, kr, &spec, WidgetState::from_input(wid, input));
        }
    }
}

fn paint_poly_synth_body(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    disp_r: Rect,
    track_color: Color,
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
            header_readout: Some(&dev.subtitle),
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
            draw_pill_button(
                ctx,
                mr,
                None,
                Some(ic),
                PillVariant::Ghost,
                WidgetState::NORMAL.active(dev.osc_wave == w),
            );
        }
    }
    if let Some(&(_, last_m)) = card.mode_rects.last() {
        ctx.text.draw_label(
            "Osc A   Oct 0",
            &type_scale::MONO_10_5,
            Rect::new(
                last_m.right() + 6.0,
                last_m.y,
                (card.rect.right() - last_m.right() - 14.0).max(0.0),
                20.0,
            ),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }
}

fn paint_ladder_body(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    disp_r: Rect,
    track_color: Color,
) {
    let cutoff = dev.params.first().map_or(0.69, |p| p.value);
    let reso = dev.params.get(1).map_or(0.18, |p| p.value);
    let mut spec = EqCurveSpec::new(dev.filter_mode, cutoff, reso, track_color);
    spec.header_readout = Some(&dev.subtitle);
    let _ = draw_eq_curve(ctx, disp_r, &spec, false, false);
    let modes = [
        (FilterMode::LowPass24, "LP 24"),
        (FilterMode::LowPass12, "LP 12"),
        (FilterMode::BandPass, "BP"),
        (FilterMode::HighPass, "HP"),
    ];
    for (i, &(fm, lbl)) in modes.iter().enumerate() {
        if let Some(&(_, mr)) = card.mode_rects.get(i) {
            draw_pill_button(
                ctx,
                mr,
                Some(lbl),
                None,
                PillVariant::Ghost,
                WidgetState::NORMAL.active(dev.filter_mode == fm),
            );
        }
    }
}

fn paint_parallel_body(ctx: &mut PaintCtx<'_>, r: Rect) {
    let pal = ctx.palette;
    ctx.text.draw_label(
        "Macros",
        &type_scale::CAPTION_10,
        Rect::new(r.x + 28.0, r.y + 30.0, 80.0, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let chains_x = r.x + r.width * 0.49;
    let chains_w = (r.right() - chains_x - 10.0).max(40.0);
    ctx.text.draw_label(
        "Chains",
        &type_scale::CAPTION_10,
        Rect::new(chains_x, r.y + 30.0, chains_w, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let rows = [("Stereo Echo", "0.0 dB  C"), ("Room Reverb", "-2.0 dB  C")];
    for (i, &(cname, cdb)) in rows.iter().enumerate() {
        let cr = Rect::new(chains_x, r.y + 48.0 + i as f32 * 26.0, chains_w, 22.0);
        draw_well(cr, radius::CHIP, None, pal, ctx.cmds);
        ctx.cmds.push(Command::Circle {
            center: Point::new(cr.x + 9.0, cr.center().y),
            radius: 3.0,
            color: pal.select,
        });
        ctx.text.draw_label(
            cname,
            &type_scale::SMALL_10_5,
            Rect::new(cr.x + 17.0, cr.y, cr.width * 0.52, cr.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            cdb,
            &type_scale::MONO_10_5,
            Rect::new(cr.x + cr.width * 0.5, cr.y, cr.width * 0.45, cr.height),
            TextAlign::End,
            pal.sub,
            ctx.cmds,
        );
    }
    let info_y = r.y + 112.0;
    if info_y + 38.0 < r.bottom() {
        ctx.text.draw_label(
            "In Stereo Echo",
            &type_scale::CAPTION_10,
            Rect::new(chains_x, info_y, chains_w, 14.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            "Time 1/8 D · Fdbk 34% · Wet 28%",
            &type_scale::CAPTION_10,
            Rect::new(chains_x, info_y + 20.0, chains_w, 16.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }
}

fn paint_tilt_body(
    ctx: &mut PaintCtx<'_>,
    card: &DeviceCardLayout,
    dev: &DeviceVm,
    disp_r: Rect,
    track_color: Color,
) {
    let gain_n = dev.params.first().map_or(0.42, |p| p.value);
    let freq_n = dev.params.get(1).map_or(0.80, |p| p.value);
    let mut spec = EqCurveSpec::new(FilterMode::Tilt, freq_n, 0.0, track_color);
    spec.tilt_db = (gain_n - 0.5) * 12.0;
    spec.header_readout = Some(&dev.subtitle);
    spec.show_freq_grid = false;
    let _ = draw_eq_curve(ctx, disp_r, &spec, false, false);
    for (i, &(lbl, active)) in [("Linear", dev.tilt_linear), ("Natural", !dev.tilt_linear)]
        .iter()
        .enumerate()
    {
        if let Some(&(_, mr)) = card.mode_rects.get(i) {
            draw_pill_button(
                ctx,
                mr,
                Some(lbl),
                None,
                PillVariant::Ghost,
                WidgetState::NORMAL.active(active),
            );
        }
    }
}
