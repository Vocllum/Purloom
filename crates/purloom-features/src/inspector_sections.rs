//! Lower sections of the Left Inspector Sheet: Mixed-state widgets,
//! multi-selection statistical Histograms, Devices, Sends, and Automation.

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_knob, draw_pill_button, draw_scrub_field, draw_select_chip, draw_well, Icon, KnobSpec,
    KnobStyle, PaintCtx, PillVariant, WidgetState,
};

use crate::inspector::{
    draw_section_header, InspectorHits, ID_ADD_DEVICE, ID_ADD_SEND, ID_DEVICE_ROW_BASE,
    ID_INSP_AUTO_MODE, ID_INSP_AUTO_TARGET, ID_INSP_HIST_CANVAS, ID_INSP_HIST_HUMANIZE,
    ID_INSP_HIST_OFFSET, ID_INSP_HIST_SPREAD, ID_INSP_HIST_TARGET_BASE, ID_SEND_KNOB_BASE,
};
use crate::snapshot::{
    HistogramSummaryVm, HistogramTargetKind, StudioViewModel, ViewMode, HISTOGRAM_BINS,
};

pub(crate) const HISTOGRAM_SECTION_HEIGHT: f32 = 132.0;

pub(crate) fn draw_badge_pill(ctx: &mut PaintCtx<'_>, rect: Rect, label: &str, tint: Color) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let fill_a = if ctx.is_dark() { 0.22 } else { 0.14 };
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [radius::CHIP; 4],
        fill: tint.with_alpha(fill_a),
        border_width: 0.0,
        border_color: Color::TRANSPARENT,
    });
    let fg = tint.mix(pal.ink, if ctx.is_dark() { 0.42 } else { 0.28 });
    ctx.text.draw_label(
        label,
        &type_scale::CAPTION_10,
        rect,
        TextAlign::Center,
        fg,
        ctx.cmds,
    );
}

/// Paints diagonal hatch lines and a top dashed accent inside `rect` to signify a mixed
/// scalar property across multi-selected items (mixed-state striping).
pub(crate) fn draw_mixed_striping(ctx: &mut PaintCtx<'_>, rect: Rect, r: f32) {
    if rect.width < 4.0 || rect.height < 4.0 {
        return;
    }
    let pal = ctx.palette;
    let hatch_col = pal
        .select
        .with_alpha(if ctx.is_dark() { 0.16 } else { 0.11 });
    let dash_col = pal.select.with_alpha(0.58);
    let inner = rect.inflate(-1.0);
    ctx.cmds.push(Command::PushRoundedClip {
        rect: inner,
        radius: (r - 0.5).max(0.0),
    });
    let step = 8.0;
    let mut x = inner.x - inner.height;
    let end_x = inner.right();
    while x < end_x {
        ctx.cmds.push(Command::Line {
            from: Point::new(x, inner.bottom()),
            to: Point::new(x + inner.height, inner.y),
            width: 1.0,
            color: hatch_col,
        });
        x += step;
    }
    let mut dx = inner.x + 2.0;
    let y_top = inner.y + 1.0;
    while dx < inner.right() - 2.0 {
        let seg_end = (dx + 4.5).min(inner.right() - 2.0);
        ctx.cmds.push(Command::Line {
            from: Point::new(dx, y_top),
            to: Point::new(seg_end, y_top),
            width: 1.25,
            color: dash_col,
        });
        dx += 8.0;
    }
    ctx.cmds.push(Command::PopClip);
}

pub(crate) fn draw_mixed_scrub_field(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    value: &str,
    is_mixed: bool,
    align: TextAlign,
    state: WidgetState,
) {
    let display = if is_mixed { "混合" } else { value };
    draw_scrub_field(ctx, rect, display, None, align, state);
    if is_mixed {
        draw_mixed_striping(ctx, rect, radius::CONTROL);
    }
}

pub(crate) fn draw_mixed_select_chip(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    value: &str,
    is_mixed: bool,
    state: WidgetState,
) {
    let display = if is_mixed { "混合" } else { value };
    draw_select_chip(ctx, rect, display, state);
    if is_mixed {
        draw_mixed_striping(ctx, rect, radius::CONTROL);
    }
}

pub(crate) struct HistogramBlockRects {
    pub targets: Vec<(HistogramTargetKind, Rect)>,
    pub canvas: Rect,
    pub offset: Rect,
    pub spread: Rect,
    pub humanize: Rect,
    pub next_y: f32,
}

pub(crate) fn layout_histogram_block(
    x: f32,
    y: f32,
    inner_w: f32,
    target_kinds: &[HistogramTargetKind],
) -> HistogramBlockRects {
    let targets_y = y + 18.0;
    let n = target_kinds.len().max(1);
    let t_gap = 4.0;
    let tw = ((inner_w - t_gap * (n.saturating_sub(1) as f32)) / n as f32).max(16.0);
    let targets = target_kinds
        .iter()
        .enumerate()
        .map(|(i, &k)| {
            (
                k,
                Rect::new(x + i as f32 * (tw + t_gap), targets_y, tw, 18.0),
            )
        })
        .collect();

    let canvas_y = targets_y + 21.0;
    let canvas = Rect::new(x, canvas_y, inner_w, 46.0);

    let ctrl_y = canvas_y + 49.0;
    let gap3 = 5.0;
    let cw3 = ((inner_w - gap3 * 2.0) / 3.0).max(20.0);
    let offset = Rect::new(x, ctrl_y + 14.0, cw3, 20.0);
    let spread = Rect::new(x + cw3 + gap3, ctrl_y + 14.0, cw3, 20.0);
    let humanize = Rect::new(x + (cw3 + gap3) * 2.0, ctrl_y + 14.0, cw3, 20.0);

    HistogramBlockRects {
        targets,
        canvas,
        offset,
        spread,
        humanize,
        next_y: y + HISTOGRAM_SECTION_HEIGHT,
    }
}

pub(crate) fn format_hist_value(v: f32, target: HistogramTargetKind) -> String {
    if !v.is_finite() {
        return "—".to_owned();
    }
    match target {
        HistogramTargetKind::NoteVelocity => format!("{:.0}", v.round()),
        HistogramTargetKind::NotePitch => {
            let midi = (v.round() as i32).clamp(0, 127);
            const NAMES: [&str; 12] = [
                "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
            ];
            let note = NAMES[(midi % 12) as usize];
            let oct = (midi / 12) - 1;
            format!("{note}{oct}")
        }
        HistogramTargetKind::NoteTimingOffset => format!("{:+.2}", v),
        HistogramTargetKind::NoteDuration | HistogramTargetKind::ClipFades => format!("{:.2}", v),
        HistogramTargetKind::ClipGain | HistogramTargetKind::TrackGain => format!("{:+.1}", v),
        HistogramTargetKind::ClipTranspose => format!("{:+.0}", v.round()),
        HistogramTargetKind::ClipPan | HistogramTargetKind::TrackPan => {
            if v.abs() < 1.0 {
                "C".to_owned()
            } else if v < 0.0 {
                format!("L{:.0}", v.abs() * 0.5)
            } else {
                format!("R{:.0}", v * 0.5)
            }
        }
    }
}

pub(crate) fn format_hist_offset_delta(delta: f32, target: HistogramTargetKind) -> String {
    match target {
        HistogramTargetKind::NoteVelocity
        | HistogramTargetKind::NotePitch
        | HistogramTargetKind::ClipTranspose => format!("{:+.0}", delta.round()),
        HistogramTargetKind::ClipGain | HistogramTargetKind::TrackGain => {
            format!("{:+.1} dB", delta)
        }
        HistogramTargetKind::NoteTimingOffset
        | HistogramTargetKind::NoteDuration
        | HistogramTargetKind::ClipFades => format!("{:+.2}", delta),
        HistogramTargetKind::ClipPan | HistogramTargetKind::TrackPan => {
            format!("{:+.0}%", delta)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_histogram_section(
    ctx: &mut PaintCtx<'_>,
    x: f32,
    y: f32,
    inner_w: f32,
    title: &str,
    active_target: HistogramTargetKind,
    hist: &HistogramSummaryVm,
    offset_delta: f32,
    spread_pct: f32,
    humanize_pct: f32,
    track_color: Color,
    layout: &InspectorHits,
    input: &InputState,
) {
    let pal = ctx.palette;
    let range_lbl = if hist.count == 0 {
        "—".to_owned()
    } else if hist.is_mixed {
        format!(
            "{}..{} {}",
            format_hist_value(hist.min, active_target),
            format_hist_value(hist.max, active_target),
            active_target.unit()
        )
        .trim()
        .to_owned()
    } else {
        format!(
            "{} {}",
            format_hist_value(hist.mean, active_target),
            active_target.unit()
        )
        .trim()
        .to_owned()
    };
    draw_section_header(ctx, x, y, inner_w, title, Some(&range_lbl));

    for (idx, &(kind, tr)) in layout.hist_targets.iter().enumerate() {
        let active = kind == active_target;
        let variant = if active {
            PillVariant::Tinted(track_color)
        } else {
            PillVariant::Ghost
        };
        let state = WidgetState::from_input(ID_INSP_HIST_TARGET_BASE.child(idx as u64), input)
            .active(active);
        draw_pill_button(ctx, tr, Some(kind.short_tab()), None, variant, state);
    }

    let well_r = layout.hist_canvas;
    draw_well(well_r, radius::CONTROL, None, pal, ctx.cmds);
    let canvas_st = WidgetState::from_input(ID_INSP_HIST_CANVAS, input);
    if canvas_st.pressed || canvas_st.focused {
        ctx.cmds.push(Command::Outline {
            rect: well_r,
            radius: radius::CONTROL,
            width: 1.25,
            color: pal.select,
        });
    } else if canvas_st.hovered {
        ctx.cmds.push(Command::Outline {
            rect: well_r,
            radius: radius::CONTROL,
            width: 1.0,
            color: pal.line_strong,
        });
    }

    let stats_r = Rect::new(
        well_r.x + 6.0,
        well_r.y + 2.0,
        (well_r.width - 12.0).max(0.0),
        12.0,
    );
    let stats_txt = if hist.count > 0 {
        format!(
            "最小 {}  均值 {}  最大 {}",
            format_hist_value(hist.min, active_target),
            format_hist_value(hist.mean, active_target),
            format_hist_value(hist.max, active_target)
        )
    } else {
        "暂无数值".to_owned()
    };
    ctx.text.draw_label(
        &stats_txt,
        &type_scale::MONO_10_5,
        stats_r,
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );

    let plot_r = Rect::new(
        well_r.x + 6.0,
        well_r.y + 15.0,
        (well_r.width - 12.0).max(16.0),
        (well_r.height - 20.0).max(8.0),
    );
    let mid_y = plot_r.y + plot_r.height * 0.5;
    ctx.cmds.push(Command::Line {
        from: Point::new(plot_r.x, mid_y),
        to: Point::new(plot_r.right(), mid_y),
        width: 1.0,
        color: pal.line.with_alpha(0.45),
    });

    let bin_gap = 2.0;
    let bin_w =
        ((plot_r.width - bin_gap * (HISTOGRAM_BINS as f32 - 1.0)) / HISTOGRAM_BINS as f32).max(2.0);
    let bar_alpha = if ctx.is_dark() { 0.78 } else { 0.68 };
    let bar_col = track_color.with_alpha(bar_alpha);
    let cap_col = track_color.with_alpha(0.96);
    let floor_col = pal.line_strong.with_alpha(0.45);
    for (i, &frac) in hist.buckets.iter().enumerate() {
        let bx = plot_r.x + i as f32 * (bin_w + bin_gap);
        if frac > 0.001 {
            let bh = (frac.clamp(0.0, 1.0) * plot_r.height).max(3.0);
            let by = plot_r.bottom() - bh;
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(bx, by, bin_w, bh),
                radius: 1.5,
                color: bar_col,
            });
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(bx, by, bin_w, 1.5),
                radius: 0.75,
                color: cap_col,
            });
        } else {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(bx, plot_r.bottom() - 1.5, bin_w, 1.5),
                radius: 0.5,
                color: floor_col,
            });
        }
    }

    if hist.count > 0 {
        let mean_x = plot_r.x + hist.mean_norm() * plot_r.width;
        ctx.cmds.push(Command::Line {
            from: Point::new(mean_x, plot_r.y),
            to: Point::new(mean_x, plot_r.bottom()),
            width: 1.25,
            color: pal.playhead.with_alpha(0.88),
        });
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(mean_x - 1.5, plot_r.y - 1.0, 3.0, 3.0),
            radius: 1.0,
            color: pal.playhead,
        });
    }

    let ctrl_y = layout.hist_offset.y - 14.0;
    let off_str = format_hist_offset_delta(offset_delta, active_target);
    let spr_str = format!("{:.0}%", spread_pct);
    let hum_str = format!("{:.0}%", humanize_pct);
    for (label, val, field_r, wid) in [
        (
            "偏移",
            off_str.as_str(),
            layout.hist_offset,
            ID_INSP_HIST_OFFSET,
        ),
        (
            "分散",
            spr_str.as_str(),
            layout.hist_spread,
            ID_INSP_HIST_SPREAD,
        ),
        (
            "人性化",
            hum_str.as_str(),
            layout.hist_humanize,
            ID_INSP_HIST_HUMANIZE,
        ),
    ] {
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(field_r.x, ctrl_y, field_r.width, 13.0),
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
            WidgetState::from_input(wid, input),
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_lower_sections(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    pad: f32,
    inner_w: f32,
    half: f32,
    track_color: Color,
    layout: &InspectorHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    if !layout.add_device.is_empty() {
        let y = layout.panels.section_y[1];
        let dev_hdr = if vm.view_mode == ViewMode::Comp {
            "插入"
        } else {
            "设备"
        };
        let dev_cnt_lbl = format!("{} 个设备", vm.devices.len());
        draw_section_header(ctx, rect.x + pad, y, inner_w, dev_hdr, Some(&dev_cnt_lbl));

        for &(dev_id, row) in &layout.device_rows {
            if !layout.panels.lower.intersects(row) {
                continue;
            }
            let (d_name, d_preset) = if let Some(d) = vm.devices.iter().find(|d| d.id == dev_id) {
                (d.name.as_str(), d.preset.as_str())
            } else {
                ("设备", "")
            };
            let is_sel = vm.selected_device_id == dev_id;
            let hov = input.hovered() == Some(ID_DEVICE_ROW_BASE.child(dev_id));
            if is_sel || hov {
                ctx.cmds.push(Command::RoundedRect {
                    rect: row,
                    radii: [radius::CONTROL; 4],
                    fill: if is_sel {
                        pal.select.with_alpha(0.14)
                    } else {
                        pal.sheet_2
                    },
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                });
            }
            if is_sel {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(row.x + 2.0, row.y + 5.0, 2.5, (row.height - 10.0).max(4.0)),
                    radius: 1.25,
                    color: pal.select,
                });
            } else {
                ctx.cmds.push(Command::Line {
                    from: Point::new(row.x + 4.0, row.bottom()),
                    to: Point::new(row.right() - 4.0, row.bottom()),
                    width: 1.0,
                    color: pal.line.with_alpha(0.42),
                });
            }
            ctx.text.draw_label(
                d_name,
                &type_scale::LABEL_12,
                Rect::new(row.x + 8.0, row.y, row.width * 0.52 - 12.0, row.height),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            ctx.text.draw_label(
                d_preset,
                &type_scale::SMALL_10_5,
                Rect::new(
                    row.x + row.width * 0.52,
                    row.y,
                    row.width * 0.44,
                    row.height,
                ),
                TextAlign::End,
                pal.muted,
                ctx.cmds,
            );
        }

        draw_pill_button(
            ctx,
            layout.add_device,
            Some("添加设备"),
            Some(Icon::Plus),
            PillVariant::Neutral,
            WidgetState::from_input(ID_ADD_DEVICE, input),
        );
    }

    if !layout.add_send.is_empty() {
        let send_hdr_y = layout.panels.section_y[2];
        draw_section_header(ctx, rect.x + pad, send_hdr_y, inner_w, "发送", None);
        for (i, &(sid, knob_r)) in layout.send_knobs.iter().enumerate() {
            if let Some(s) = vm.sends.get(i) {
                let row = Rect::new(rect.x + pad, knob_r.y - 2.0, inner_w, 26.0);
                if !layout.panels.lower.intersects(row) {
                    continue;
                }
                if input.hovered() == Some(ID_SEND_KNOB_BASE.child(sid)) {
                    ctx.cmds.push(Command::RoundedRect {
                        rect: row,
                        radii: [radius::CONTROL; 4],
                        fill: pal.sheet_2,
                        border_width: 0.0,
                        border_color: Color::TRANSPARENT,
                    });
                } else {
                    ctx.cmds.push(Command::Line {
                        from: Point::new(row.x + 4.0, row.bottom()),
                        to: Point::new(row.right() - 4.0, row.bottom()),
                        width: 1.0,
                        color: pal.line.with_alpha(0.42),
                    });
                }
                ctx.text.draw_label(
                    &s.name,
                    &type_scale::LABEL_12,
                    Rect::new(row.x + 8.0, row.y, row.width - 90.0, row.height),
                    TextAlign::Start,
                    pal.ink,
                    ctx.cmds,
                );
                let spec = KnobSpec::new(s.norm, track_color).style(KnobStyle::Mini);
                let _ = draw_knob(
                    ctx,
                    knob_r,
                    &spec,
                    WidgetState::from_input(ID_SEND_KNOB_BASE.child(sid), input),
                );
                let db_txt = format!("{:.1} dB", s.db);
                ctx.text.draw_label(
                    &db_txt,
                    &type_scale::MONO_10_5,
                    Rect::new(knob_r.right() + 4.0, row.y, 58.0, row.height),
                    TextAlign::End,
                    pal.sub,
                    ctx.cmds,
                );
            }
        }

        draw_pill_button(
            ctx,
            layout.add_send,
            Some("添加发送"),
            Some(Icon::Plus),
            PillVariant::Neutral,
            WidgetState::from_input(ID_ADD_SEND, input),
        );
    }

    if !layout.auto_mode.is_empty() {
        let auto_y = layout.panels.section_y[3];
        draw_section_header(ctx, rect.x + pad, auto_y, inner_w, "自动化", None);
        let fy = auto_y + 18.0;
        let tr = vm.selected_track();
        let auto_lbl = tr
            .map(|t| t.auto_label.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("未启用");
        let auto_mode = crate::topbar::TopBarAutoMode::from_vm(vm).label();
        ctx.text.draw_label(
            "目标",
            &type_scale::CAPTION_10,
            Rect::new(rect.x + pad, fy, half, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_select_chip(
            ctx,
            layout.auto_target,
            crate::snapshot::automation_label(auto_lbl),
            WidgetState::from_input(ID_INSP_AUTO_TARGET, input),
        );
        ctx.text.draw_label(
            "模式",
            &type_scale::CAPTION_10,
            Rect::new(rect.x + pad + half + 6.0, fy, half, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_select_chip(
            ctx,
            layout.auto_mode,
            auto_mode,
            WidgetState::from_input(ID_INSP_AUTO_MODE, input),
        );
    }
}
