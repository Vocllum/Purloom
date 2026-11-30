//! Individual device card painting helpers (Poly Synth, Ladder 24, Parallel Rack, Tilt EQ).

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_eq_curve, draw_knob, draw_osc_display, draw_pill_button, draw_well, EqCurveSpec,
    FilterMode, Icon, KnobSpec, KnobStyle, OscDisplaySpec, OscWave, PaintCtx, PillVariant,
    WidgetState,
};

use crate::device_dock::{
    parallel_columns, DeviceCardLayout, ID_DEV_PARAM_BASE, ID_DEV_PRESET_BASE,
};
use crate::snapshot::{DeviceKindVm, DeviceVm, StudioViewModel};

pub fn parallel_chain_row_rects(cr: Rect, db_width: f32) -> (Rect, Rect) {
    let left_x = (cr.x + 14.0).min(cr.right());
    let max_end = (cr.right() - 5.0).max(left_x);
    let gap = 4.0;
    let avail_row = (max_end - left_x).max(0.0);
    let max_right = (avail_row * 0.50).max(0.0);
    let min_right = 16.0_f32.min(max_right);
    let sanitized_db = if db_width.is_finite() {
        db_width.max(0.0).ceil()
    } else {
        min_right
    };
    let right_w = sanitized_db.clamp(min_right, max_right);
    let right_x = (max_end - right_w).max(left_x);
    let left_w = (right_x - gap - left_x).max(0.0);
    (
        Rect::new(left_x, cr.y, left_w, cr.height),
        Rect::new(right_x, cr.y, right_w, cr.height),
    )
}

fn wave_label(w: OscWave) -> &'static str {
    match w {
        OscWave::Saw => "Saw",
        OscWave::Square => "Square",
        OscWave::Triangle => "Tri",
        OscWave::Sine => "Sine",
    }
}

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

    if r.width < 12.0 || r.height < 24.0 {
        return;
    }

    // Header: bypass dot + device title + preset dropdown
    ctx.cmds.push(Command::Circle {
        center: card.bypass_dot.center(),
        radius: 3.2,
        color: if dev.enabled { pal.select } else { pal.muted },
    });
    let title_x = card.bypass_dot.right() + 4.0;
    let title_w = if r.width >= 90.0 {
        (r.width * 0.55).min((r.right() - title_x - 4.0).max(0.0))
    } else {
        (r.right() - title_x - 4.0).max(0.0)
    };
    if title_w >= 8.0 {
        ctx.text.draw_label(
            &dev.name,
            &type_scale::LABEL_12,
            Rect::new(title_x, r.y + 5.0, title_w, 22.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }
    if card.preset_rect.width > 0.0 {
        let preset_id = ID_DEV_PRESET_BASE.child(dev.id);
        let preset_hovered = input.hovered() == Some(preset_id);
        let preset_txt = format!("{} ⌄", dev.preset);
        ctx.text.draw_label(
            &preset_txt,
            &type_scale::SMALL_10_5,
            card.preset_rect,
            TextAlign::End,
            if preset_hovered { pal.ink } else { pal.muted },
            ctx.cmds,
        );
    }

    let disp_h = (r.height * 0.36).clamp(24.0, 96.0).min((r.height - 34.0).max(0.0));
    let disp_r = Rect::new(r.x + 10.0, r.y + 30.0, (r.width - 20.0).max(0.0), disp_h);
    let accent = if dev.enabled { track_color } else { pal.muted };

    match &dev.kind {
        DeviceKindVm::PolySynth => paint_poly_synth_body(ctx, card, dev, disp_r, accent),
        DeviceKindVm::Ladder24 => paint_ladder_body(ctx, card, dev, disp_r, accent),
        DeviceKindVm::ParallelRack => paint_parallel_body(ctx, r),
        DeviceKindVm::TiltEq => paint_tilt_body(ctx, card, dev, disp_r, accent),
        DeviceKindVm::BasicSynth
        | DeviceKindVm::FmSynth
        | DeviceKindVm::WavetableSynth
        | DeviceKindVm::AudioRateFm
        | DeviceKindVm::ModMatrixVoice => {
            paint_factory_synth_body(ctx, r, dev, accent);
        }
        DeviceKindVm::DrumMachine | DeviceKindVm::DrumKit => {
            paint_factory_summary_body(ctx, r, dev, "Drums", "16 Pads · Kit", accent);
        }
        DeviceKindVm::PeakEq => {
            paint_factory_eq_body(ctx, r, dev, accent);
        }
        DeviceKindVm::Compressor => {
            paint_factory_summary_body(ctx, r, dev, "Dynamics", "Ratio · Thr · GR", accent);
        }
        DeviceKindVm::Gain => {
            paint_factory_summary_body(ctx, r, dev, "Utility", "Level · Trim", accent);
        }
        DeviceKindVm::Chorus
        | DeviceKindVm::Delay
        | DeviceKindVm::FeedbackEcho
        | DeviceKindVm::Reverb => {
            paint_factory_summary_body(ctx, r, dev, "Time / Mod", "Sync · Mix", accent);
        }
        DeviceKindVm::Generic { suite_id, category } => {
            paint_generic_body(ctx, r, dev, suite_id, category, accent);
        }
    }

    let knob_style = if dev.kind == DeviceKindVm::ParallelRack || card.knob_rects.len() > 4 {
        KnobStyle::Mini
    } else {
        KnobStyle::Standard
    };
    for &(pid, kr) in &card.knob_rects {
        if let Some(p) = dev.params.iter().find(|p| p.id == pid) {
            let wid = ID_DEV_PARAM_BASE.child(pid);
            let mut spec = KnobSpec::new(p.value, accent)
                .bipolar(p.bipolar)
                .default_value(p.default)
                .mod_range(p.mod_range)
                .style(knob_style);
            if kr.height >= 28.0 && kr.width >= 20.0 {
                spec = spec.label(&p.label);
            }
            if kr.height >= 42.0 && kr.width >= 24.0 {
                spec = spec.readout(&p.readout);
            }
            let _ = draw_knob(
                ctx,
                kr,
                &spec,
                WidgetState::from_input(wid, input).disabled(!dev.enabled),
            );
        }
    }
}

fn paint_generic_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    suite_id: &str,
    category: &str,
    accent: Color,
) {
    if r.height < 110.0 {
        return;
    }
    let pal = ctx.palette;
    let pad = if r.width < 48.0 { 4.0 } else { 10.0 };
    let well_w = (r.width - pad * 2.0).max(0.0);
    if well_w < 8.0 {
        return;
    }
    let well_r = Rect::new(r.x + pad, r.y + 30.0, well_w, 36.0);
    if (suite_id.contains("peak-eq") || suite_id.contains("lowpass")) && !dev.params.is_empty() {
        let cutoff = dev
            .params
            .iter()
            .find(|p| p.key.contains("freq") || p.key.contains("cutoff"))
            .or_else(|| dev.params.first())
            .map_or(0.55, |p| p.value);
        let reso = dev
            .params
            .iter()
            .find(|p| p.key.contains("q") || p.key.contains("res"))
            .or_else(|| dev.params.get(1))
            .map_or(0.25, |p| p.value);
        let mut spec = EqCurveSpec::new(dev.filter_mode, cutoff, reso, accent);
        spec.show_freq_grid = false;
        let _ = draw_eq_curve(ctx, well_r, &spec, false, false);
        return;
    }
    if suite_id.contains("basic-synth") || suite_id.contains("wavetable-synth") {
        let detune = dev.params.first().map_or(0.25, |p| p.value);
        draw_osc_display(
            ctx,
            well_r,
            &OscDisplaySpec {
                wave: dev.osc_wave,
                detune_norm: detune,
                voices: 3,
                accent,
                header_readout: None,
            },
        );
        return;
    }

    draw_well(well_r, radius::CONTROL, None, pal, ctx.cmds);
    if well_r.width < 28.0 {
        return;
    }
    let inner_w = well_r.width - 14.0;
    ctx.text.draw_label(
        category,
        &type_scale::CAPTION_10,
        Rect::new(well_r.x + 7.0, well_r.y + 2.0, inner_w * 0.55, 16.0),
        TextAlign::Start,
        if dev.enabled { pal.sub } else { pal.muted },
        ctx.cmds,
    );
    let status = if dev.enabled {
        format!("{} 参数", dev.params.len())
    } else {
        "已旁通".to_owned()
    };
    ctx.text.draw_label(
        &status,
        &type_scale::MONO_10_5,
        Rect::new(
            well_r.x + 7.0 + inner_w * 0.5,
            well_r.y + 2.0,
            inner_w * 0.5,
            16.0,
        ),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        suite_id,
        &type_scale::MONO_10_5,
        Rect::new(well_r.x + 7.0, well_r.y + 18.0, inner_w, 15.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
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
        let osc_lbl = format!("Osc A · {}", wave_label(dev.osc_wave));
        ctx.text.draw_label(
            &osc_lbl,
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
    let (macro_x, macro_w, chains_x, chains_w) = parallel_columns(r);
    if r.y + 44.0 <= r.bottom() {
        if macro_w >= 24.0 {
            ctx.text.draw_label(
                "Macros",
                &type_scale::CAPTION_10,
                Rect::new(macro_x + 4.0, r.y + 30.0, (macro_w - 4.0).max(0.0), 14.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
        if chains_w >= 32.0 {
            ctx.text.draw_label(
                "Chains",
                &type_scale::CAPTION_10,
                Rect::new(chains_x, r.y + 30.0, chains_w, 14.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
    }
    if chains_w >= 20.0 {
        let rows = [("Stereo Echo", "0.0 dB  C"), ("Room Reverb", "-2.0 dB  C")];
        for (i, &(cname, cdb)) in rows.iter().enumerate() {
            let row_y = r.y + 48.0 + i as f32 * 26.0;
            if row_y + 22.0 > r.bottom() {
                break;
            }
            let cr = Rect::new(chains_x, row_y, chains_w, 22.0);
            draw_well(cr, radius::CHIP, None, pal, ctx.cmds);
            ctx.cmds.push(Command::Circle {
                center: Point::new(cr.x + 8.0, cr.center().y),
                radius: 3.0,
                color: pal.select,
            });
            if chains_w >= 56.0 {
                let db_w = ctx.text.measure(cdb, &type_scale::MONO_10_5).0;
                let (left_r, right_r) = parallel_chain_row_rects(cr, db_w);
                if left_r.width >= 12.0 {
                    ctx.text.draw_label(
                        cname,
                        &type_scale::SMALL_10_5,
                        left_r,
                        TextAlign::Start,
                        pal.ink,
                        ctx.cmds,
                    );
                }
                if right_r.width >= 16.0 {
                    ctx.text.draw_label(
                        cdb,
                        &type_scale::MONO_10_5,
                        right_r,
                        TextAlign::End,
                        pal.sub,
                        ctx.cmds,
                    );
                }
            }
        }
    }
    let info_y = r.y + 112.0;
    if chains_w >= 56.0 && info_y + 38.0 < r.bottom() {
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

fn paint_factory_synth_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    accent: Color,
) {
    if r.height < 110.0 {
        return;
    }
    let pad = if r.width < 48.0 { 4.0 } else { 10.0 };
    let well_w = (r.width - pad * 2.0).max(0.0);
    if well_w < 8.0 {
        return;
    }
    let well_r = Rect::new(r.x + pad, r.y + 30.0, well_w, 36.0);
    let detune = dev.params.first().map_or(0.25, |p| p.value);
    draw_osc_display(
        ctx,
        well_r,
        &OscDisplaySpec {
            wave: dev.osc_wave,
            detune_norm: detune,
            voices: 3,
            accent,
            header_readout: None,
        },
    );
}

fn paint_factory_eq_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    accent: Color,
) {
    if r.height < 110.0 {
        return;
    }
    let pad = if r.width < 48.0 { 4.0 } else { 10.0 };
    let well_w = (r.width - pad * 2.0).max(0.0);
    if well_w < 8.0 {
        return;
    }
    let well_r = Rect::new(r.x + pad, r.y + 30.0, well_w, 36.0);
    let cutoff = dev
        .params
        .iter()
        .find(|p| p.key.contains("freq") || p.key.contains("cutoff"))
        .or_else(|| dev.params.first())
        .map_or(0.55, |p| p.value);
    let reso = dev
        .params
        .iter()
        .find(|p| p.key.contains("q") || p.key.contains("res"))
        .or_else(|| dev.params.get(1))
        .map_or(0.25, |p| p.value);
    let mut spec = EqCurveSpec::new(dev.filter_mode, cutoff, reso, accent);
    spec.show_freq_grid = false;
    let _ = draw_eq_curve(ctx, well_r, &spec, false, false);
}

fn paint_factory_summary_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    category: &str,
    hint: &str,
    accent: Color,
) {
    if r.height < 110.0 {
        return;
    }
    let pal = ctx.palette;
    let pad = if r.width < 48.0 { 4.0 } else { 10.0 };
    let well_w = (r.width - pad * 2.0).max(0.0);
    if well_w < 8.0 {
        return;
    }
    let well_r = Rect::new(r.x + pad, r.y + 30.0, well_w, 36.0);
    draw_well(well_r, radius::CONTROL, None, pal, ctx.cmds);
    if well_r.width < 28.0 {
        return;
    }
    let inner_w = well_r.width - 14.0;
    ctx.text.draw_label(
        category,
        &type_scale::CAPTION_10,
        Rect::new(well_r.x + 7.0, well_r.y + 2.0, inner_w * 0.55, 16.0),
        TextAlign::Start,
        if dev.enabled { pal.sub } else { pal.muted },
        ctx.cmds,
    );
    ctx.text.draw_label(
        if dev.subtitle.is_empty() { hint } else { dev.subtitle.as_str() },
        &type_scale::MONO_10_5,
        Rect::new(well_r.x + 7.0, well_r.y + 16.0, inner_w, 16.0),
        TextAlign::Start,
        accent,
        ctx.cmds,
    );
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
