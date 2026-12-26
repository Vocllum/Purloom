//! Arranger local toolbar, section markers, and beat ruler painters.

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_pill_button, draw_select_chip, pill_ideal_width, Icon, PaintCtx, PillVariant, WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ID_ADD_TRACK, ID_DEL_TRACK, ID_FOLLOW, ID_GRID_CYCLE, ID_LAUNCHER_TOGGLE,
    ID_SNAP_TOGGLE, ID_TOOL_DRAW, ID_TOOL_PTR, ID_TOOL_RANGE, ID_TOOL_SLICE, ID_ZOOM_IN,
    ID_ZOOM_OUT, RULER_H, TOOLBAR_COMPACT_W, TRACK_HEADER_W,
};
use crate::snapshot::{EditTool, StudioViewModel};

pub(crate) fn paint_toolbar(
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let tb = layout.toolbar;
    ctx.cmds.push(Command::Rect {
        rect: tb,
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(tb.x, tb.bottom() - 0.5),
        to: Point::new(tb.right(), tb.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });

    let tool_tray = Rect::new(
        layout.tool_rects[0].x - 2.0,
        layout.tool_rects[0].y - 2.0,
        (layout.tool_rects[3].right() - layout.tool_rects[0].x) + 4.0,
        layout.tool_rects[0].height + 4.0,
    );
    ctx.cmds.push(Command::RoundedRect {
        rect: tool_tray,
        radii: [radius::CONTROL + 2.0; 4],
        fill: pal.sheet_2.with_alpha(0.55),
        border_width: 0.0,
        border_color: purloom_gfx::Color::TRANSPARENT,
    });
    for (i, (id, ic, tool)) in [
        (ID_TOOL_PTR, Icon::Pointer, EditTool::Pointer),
        (ID_TOOL_RANGE, Icon::Range, EditTool::Range),
        (ID_TOOL_DRAW, Icon::Draw, EditTool::Draw),
        (ID_TOOL_SLICE, Icon::Slice, EditTool::Slice),
    ]
    .into_iter()
    .enumerate()
    {
        draw_pill_button(
            ctx,
            layout.tool_rects[i],
            None,
            Some(ic),
            PillVariant::Ghost,
            WidgetState::from_input(id, input).active(vm.edit_tool == tool),
        );
    }

    let compact = tb.width < TOOLBAR_COMPACT_W;
    let sx = layout.tool_rects[3].right() + if compact { 4.0 } else { 10.0 };
    let snap_lbl = if vm.arr_snap_enabled {
        vm.snap_label.as_str()
    } else {
        "关闭"
    };
    if !compact {
        ctx.text.draw_label(
            "吸附",
            &type_scale::CAPTION_10,
            Rect::new(sx, tb.y, 24.0, tb.height),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            "网格",
            &type_scale::CAPTION_10,
            Rect::new(layout.snap_btn.right() + 6.0, tb.y, 24.0, tb.height),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }
    draw_select_chip(
        ctx,
        layout.snap_btn,
        snap_lbl,
        WidgetState::from_input(ID_SNAP_TOGGLE, input).active(vm.arr_snap_enabled),
    );
    draw_select_chip(
        ctx,
        layout.grid_btn,
        &vm.grid_label,
        WidgetState::from_input(ID_GRID_CYCLE, input),
    );
    if !layout.launcher_btn.is_empty() {
        let lbl = (layout.launcher_btn.width >= 58.0).then_some("启动台");
        draw_pill_button(
            ctx,
            layout.launcher_btn,
            lbl,
            Some(Icon::Grid),
            PillVariant::Ghost,
            WidgetState::from_input(ID_LAUNCHER_TOGGLE, input),
        );
    }

    let follow_icon_ideal =
        pill_ideal_width(ctx.text, Some("跟随"), true, layout.follow_btn.height) + 2.0;
    let follow_text_ideal =
        pill_ideal_width(ctx.text, Some("跟随"), false, layout.follow_btn.height);
    let follow_lbl = (layout.follow_btn.width + 0.5 >= follow_text_ideal
        || layout.follow_btn.width >= 34.0)
        .then_some("跟随");
    let follow_icon = (layout.follow_btn.width >= follow_icon_ideal || follow_lbl.is_none())
        .then_some(Icon::Follow);
    draw_pill_button(
        ctx,
        layout.follow_btn,
        follow_lbl,
        follow_icon,
        PillVariant::Ghost,
        WidgetState::from_input(ID_FOLLOW, input).active(vm.follow_playhead),
    );
    draw_pill_button(
        ctx,
        layout.zoom_out,
        None,
        Some(Icon::Minus),
        PillVariant::Ghost,
        WidgetState::from_input(ID_ZOOM_OUT, input),
    );
    let zoom_lbl_w = (layout.zoom_in.x - layout.zoom_out.right()).max(0.0);
    if zoom_lbl_w >= 28.0 {
        let long = format!("{} 小节", vm.visible_bars);
        let z = if ctx.text.measure(&long, &type_scale::MONO_10_5).0 <= zoom_lbl_w {
            long
        } else {
            vm.visible_bars.to_string()
        };
        ctx.text.draw_label(
            &z,
            &type_scale::MONO_10_5,
            Rect::new(layout.zoom_out.right(), tb.y, zoom_lbl_w, tb.height),
            TextAlign::Center,
            pal.sub,
            ctx.cmds,
        );
    }
    draw_pill_button(
        ctx,
        layout.zoom_in,
        None,
        Some(Icon::Plus),
        PillVariant::Ghost,
        WidgetState::from_input(ID_ZOOM_IN, input),
    );
}

/// Smallest power-of-two bar label step (`1, 2, 4, 8, ...`) ensuring adjacent bar numbers
/// have at least `max_label_w + 4.0` px of horizontal pitch.
pub(crate) fn ruler_bar_label_step(px_per_bar: f32, max_label_w: f32) -> i32 {
    let min_pitch = max_label_w + 4.0;
    let mut step = 1_i32;
    if px_per_bar > 0.0 {
        while px_per_bar * (step as f32) < min_pitch && step < 1024 {
            step *= 2;
        }
    }
    step
}

pub(super) fn paint_ruler_and_sections(
    guides: &[super::time::BarGuide],
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(rect.x, layout.ruler_rect.y, TRACK_HEADER_W, RULER_H),
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.text.draw_label(
        "轨道",
        &type_scale::LABEL_12,
        Rect::new(rect.x + 12.0, layout.ruler_rect.y, 48.0, RULER_H),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, layout.ruler_rect.bottom() - 0.5),
        to: Point::new(rect.x + TRACK_HEADER_W, layout.ruler_rect.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });
    draw_pill_button(
        ctx,
        layout.del_track,
        None,
        Some(Icon::Minus),
        PillVariant::Ghost,
        WidgetState::from_input(ID_DEL_TRACK, input),
    );
    draw_pill_button(
        ctx,
        layout.add_track,
        Some("轨道"),
        Some(Icon::Plus),
        PillVariant::Ghost,
        WidgetState::from_input(ID_ADD_TRACK, input),
    );

    let r = layout.ruler_rect;
    ctx.cmds.push(Command::Rect {
        rect: r,
        radius: 0.0,
        color: pal.sheet_2,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(r.x, r.y + 20.0),
        to: Point::new(r.right(), r.y + 20.0),
        width: 1.0,
        color: pal.line,
    });

    let px = layout.viewport.tick_to_x(vm.playhead_tick);
    let playhead_pill = (px >= r.x && px <= r.right() && r.width > 26.0).then(|| {
        let (bar, beat, _) = vm.measure_at(vm.playhead_tick).position(vm.playhead_tick);
        let label = format!("{bar}.{beat}");
        let (pw, _) = ctx.text.measure(&label, &type_scale::READOUT_11);
        let width = (pw + 12.0).max(34.0).min(r.width - 4.0);
        let x = (px - width * 0.5).clamp(r.x + 2.0, (r.right() - width - 2.0).max(r.x + 2.0));
        (Rect::new(x, r.y + 2.0, width, 16.0), label)
    });
    let reserved = playhead_pill
        .as_ref()
        .map(|(pill, _)| pill.inflate_xy(4.0, 0.0));
    let has_sections = vm.sections.iter().any(|s| {
        layout.viewport.tick_to_x(s.end_tick) > r.x
            && layout.viewport.tick_to_x(s.start_tick) < r.right()
    });
    if has_sections {
        let mut free_left = r.x;
        let serif = type_scale::DISPLAY_SERIF_13.with_size(13.0);
        for sec in &vm.sections {
            let mut left = layout.viewport.tick_to_x(sec.start_tick).max(free_left);
            let mut right = layout.viewport.tick_to_x(sec.end_tick).min(r.right());
            if let Some(pill) = reserved.filter(|p| p.right() > left && p.x < right) {
                if pill.x - left >= right - pill.right() {
                    right = pill.x;
                } else {
                    left = pill.right();
                }
            }
            if right - left < 30.0 {
                continue;
            }
            let (name_w, _) = ctx.text.measure(&sec.name, &serif);
            let (range_w, _) = ctx.text.measure(&sec.range_label, &type_scale::CAPTION_10);
            let show_range = 22.0 + name_w + range_w <= right - left;
            ctx.cmds.push(Command::Circle {
                center: Point::new(left + 6.0, r.y + 10.0),
                radius: 2.0,
                color: pal.muted,
            });
            ctx.text.draw_label(
                &sec.name,
                &serif,
                Rect::new(
                    left + 12.0,
                    r.y + 1.0,
                    (right - left - 16.0).min(name_w + 3.0),
                    18.0,
                ),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            if show_range {
                ctx.text.draw_label(
                    &sec.range_label,
                    &type_scale::CAPTION_10,
                    Rect::new(left + 17.0 + name_w, r.y + 2.0, range_w + 3.0, 16.0),
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
            }
            free_left = right;
        }
    }

    if vm.loop_enabled {
        let lx0 = layout.viewport.tick_to_x(vm.loop_start_tick).max(r.x);
        let lx1 = layout.viewport.tick_to_x(vm.loop_end_tick).min(r.right());
        if lx1 > lx0 {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(lx0, r.y + 20.0, lx1 - lx0, 22.0),
                radius: 0.0,
                color: pal.playhead.with_alpha(0.14),
            });
            ctx.cmds.push(Command::Line {
                from: Point::new(lx0, r.y + 21.0),
                to: Point::new(lx1, r.y + 21.0),
                width: 2.0,
                color: pal.playhead,
            });
        }
    }

    let last_bar = guides.last().map_or(1, |b| b.index + 1).to_string();
    let (label_w, _) = ctx.text.measure(&last_bar, &type_scale::READOUT_11);
    let mut number_left = r.x;
    let mut clock_left = r.x;
    for bar in guides {
        for (x, beat) in bar.pulses(r) {
            ctx.cmds.push(Command::Line {
                from: Point::new(x, r.bottom() - if beat { 4.0 } else { 2.0 }),
                to: Point::new(x, r.bottom()),
                width: 1.0,
                color: pal.line_strong.with_alpha(if beat { 0.72 } else { 0.47 }),
            });
        }
        let x = bar.x;
        if x < r.x || x >= r.right() {
            continue;
        }
        let strong = bar.strong();
        ctx.cmds.push(Command::Line {
            from: Point::new(x, r.bottom() - if strong { 13.0 } else { 8.0 }),
            to: Point::new(x, r.bottom()),
            width: 1.0,
            color: if strong { pal.muted } else { pal.line_strong },
        });
        let label_x = x + 4.0;
        let step = ruler_bar_label_step(bar.pitch(), label_w + 6.0) as u64;
        if bar.index % step == 0 && label_x >= number_left && label_x + label_w + 2.0 <= r.right() {
            ctx.text.draw_label(
                &(bar.index + 1).to_string(),
                &type_scale::READOUT_11,
                Rect::new(label_x, r.y + 21.0, label_w + 2.0, 17.0),
                TextAlign::Start,
                if strong { pal.ink } else { pal.muted },
                ctx.cmds,
            );
            number_left = label_x + label_w + 7.0;
        }
        if has_sections || label_x < clock_left {
            continue;
        }
        let clock_step = (ruler_bar_label_step(bar.pitch(), 56.0) as u64).max(2);
        if bar.index % clock_step != 0 {
            continue;
        }
        let ms = vm.elapsed_ms(bar.tick);
        let label = format!(
            "{:02}:{:02}.{}",
            ms / 60_000,
            ms / 1000 % 60,
            ms % 1000 / 100
        );
        let (w, _) = ctx.text.measure(&label, &type_scale::MONO_10_5);
        let slot = Rect::new(label_x, r.y + 1.0, w + 2.0, 18.0);
        if slot.right() <= r.right() - 2.0 && reserved.is_none_or(|pill| !pill.intersects(slot)) {
            ctx.text.draw_label(
                &label,
                &type_scale::MONO_10_5,
                slot,
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            clock_left = slot.right() + 10.0;
        }
    }
    if let Some((pill, label)) = playhead_pill {
        ctx.cmds.push(Command::Rect {
            rect: pill,
            radius: radius::CHIP,
            color: pal.playhead,
        });
        ctx.text.draw_label(
            &label,
            &type_scale::READOUT_11,
            pill,
            TextAlign::Center,
            pal.on_primary,
            ctx.cmds,
        );
    }
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, r.bottom() - 0.5),
        to: Point::new(rect.right(), r.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });
}
