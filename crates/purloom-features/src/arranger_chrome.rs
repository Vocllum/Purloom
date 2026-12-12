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
            PillVariant::Neutral,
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
        PillVariant::Neutral,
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
        let z = format!("{} 小节", vm.visible_bars);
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

pub(crate) fn paint_ruler_and_sections(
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
        PillVariant::Neutral,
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

    let bar = vm.bar_ticks();
    let start_bar = (layout.viewport.origin_tick / bar).floor() as i32;
    let end_bar = start_bar + vm.visible_bars as i32 + 2;
    let px_per_bar = (layout.viewport.px_per_tick * bar) as f32;
    let max_bar_num = end_bar.max(1);
    let max_lbl = format!("{max_bar_num}");
    let (max_label_w, _) = ctx.text.measure(&max_lbl, &type_scale::MONO_10_5);
    let bar_step = ruler_bar_label_step(px_per_bar, max_label_w);

    let px = layout.viewport.tick_to_x(vm.playhead_tick);
    let playhead_pill = (px >= r.x && px <= r.right()).then(|| {
        let beats = (vm.playhead_tick / vm.beat_ticks()).max(0.0);
        let meter = f64::from(vm.meter_num.max(1));
        let p_lbl = format!(
            "{}.{}",
            (beats / meter).floor() as u32 + 1,
            (beats % meter).floor() as u32 + 1
        );
        let (pw, _) = ctx.text.measure(&p_lbl, &type_scale::CAPTION_10);
        let pill_w = (pw + 12.0).max(36.0).min((r.width - 4.0).max(16.0));
        let pill_x =
            (px - pill_w * 0.5).clamp(r.x + 2.0, (r.right() - pill_w - 2.0).max(r.x + 2.0));
        let mut pill = Rect::new(pill_x, r.y + 23.0, pill_w, 16.0);
        // Avoid overlapping drawn bar labels on the lower ruler row (thinned-out bars are ignored).
        let overlaps_bar_label = (start_bar..end_bar).any(|b| {
            if b.rem_euclid(bar_step) != 0 {
                return false;
            }
            let bx = layout.viewport.tick_to_x(f64::from(b) * bar);
            if bx < r.x - 4.0 || bx > r.right() {
                return false;
            }
            let lbl = format!("{}", b + 1);
            let (lw, _) = ctx.text.measure(&lbl, &type_scale::MONO_10_5);
            let lbl_r = Rect::new(bx + 3.0, r.y + 21.0, lw.max(10.0) + 4.0, 18.0);
            pill.intersects(lbl_r)
        });
        if overlaps_bar_label {
            pill.y = r.y + 2.0;
        }
        (pill, p_lbl)
    });

    let serif = type_scale::DISPLAY_SERIF_13.with_size(13.0);
    for sec in &vm.sections {
        let raw_sx = layout.viewport.tick_to_x(sec.start_tick);
        if raw_sx < r.x - 40.0 || raw_sx > r.right() {
            continue;
        }
        let (nw, _) = ctx.text.measure(&sec.name, &serif);
        let sec_span = 16.0 + nw + 48.0;
        let sx = match playhead_pill.as_ref() {
            Some((pill, _))
                if pill.y < r.y + 20.0
                    && raw_sx >= r.x - 8.0
                    && raw_sx + sec_span > pill.x - 2.0
                    && raw_sx < pill.right() + 4.0 =>
            {
                pill.right() + 4.0
            }
            _ => raw_sx,
        };
        if sx + 12.0 > r.right() {
            continue;
        }
        ctx.cmds.push(Command::Circle {
            center: Point::new(sx + 6.0, r.y + 10.0),
            radius: 2.0,
            color: pal.muted,
        });
        ctx.text.draw_label(
            &sec.name,
            &serif,
            Rect::new(sx + 12.0, r.y + 1.0, nw + 8.0, 18.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &sec.range_label,
            &type_scale::CAPTION_10,
            Rect::new(sx + 16.0 + nw, r.y + 2.0, 48.0, 16.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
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

    for b in start_bar..end_bar {
        let bx = layout.viewport.tick_to_x(f64::from(b) * bar);
        if bx < r.x - 4.0 || bx > r.right() {
            continue;
        }
        let major = b % 4 == 0;
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, r.bottom() - if major { 8.0 } else { 4.0 }),
            to: Point::new(bx, r.bottom()),
            width: 1.0,
            color: if major { pal.line_strong } else { pal.line },
        });
        if b.rem_euclid(bar_step) != 0 {
            continue;
        }
        let lbl = format!("{}", b + 1);
        let lbl_x = bx + 4.0;
        let avail_w = r.right() - lbl_x - 2.0;
        if avail_w >= 14.0 {
            ctx.text.draw_label(
                &lbl,
                &type_scale::MONO_10_5,
                Rect::new(lbl_x, r.y + 22.0, avail_w.min(28.0), 18.0),
                TextAlign::Start,
                if major { pal.ink } else { pal.muted },
                ctx.cmds,
            );
        }
    }

    if let Some((pill, p_lbl)) = playhead_pill {
        ctx.cmds.push(Command::Rect {
            rect: pill,
            radius: radius::CHIP,
            color: pal.playhead,
        });
        ctx.text.draw_label(
            &p_lbl,
            &type_scale::CAPTION_10,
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
