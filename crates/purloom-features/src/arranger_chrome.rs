//! Arranger local toolbar, section markers, and beat ruler painters.

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{radius, type_scale, InputState, TextAlign};
use purloom_widgets::{
    draw_pill_button, draw_select_chip, pill_ideal_width, Icon, PaintCtx, PillVariant,
    WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ID_ADD_TRACK, ID_BOUNCE, ID_CONSOLIDATE, ID_DEL_CLIP, ID_DEL_TRACK, ID_DUP,
    ID_FOLLOW, ID_GRID_CYCLE, ID_QUANTIZE, ID_SNAP_TOGGLE, ID_SPLIT, ID_TOOL_DRAW, ID_TOOL_PTR,
    ID_TOOL_SLICE, ID_ZOOM_IN, ID_ZOOM_OUT, RULER_H, TRACK_HEADER_W,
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

    for (i, (id, ic, tool)) in [
        (ID_TOOL_PTR, Icon::Pointer, EditTool::Pointer),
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

    let compact = tb.width < 780.0;
    let sx = layout.tool_rects[2].right() + if compact { 6.0 } else { 8.0 };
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

    let action_buttons = [
        (ID_SPLIT, layout.split_btn, "分割", Icon::Split),
        (ID_DUP, layout.dup_btn, "复制", Icon::Duplicate),
        (
            ID_CONSOLIDATE,
            layout.consolidate_btn,
            "合并",
            Icon::Consolidate,
        ),
        (ID_QUANTIZE, layout.quantize_btn, "量化", Icon::Quantize),
        (ID_BOUNCE, layout.bounce_btn, "并轨", Icon::Bounce),
        (ID_DEL_CLIP, layout.del_clip, "删除", Icon::Close),
    ];
    let min_btn_w = action_buttons
        .iter()
        .map(|(_, r, _, _)| r.width)
        .fold(f32::INFINITY, f32::min);
    let max_icon_ideal = action_buttons
        .iter()
        .map(|(_, r, lbl, _)| pill_ideal_width(ctx.text, Some(lbl), true, r.height) + 2.0)
        .fold(0.0_f32, f32::max);
    let show_icons = min_btn_w >= max_icon_ideal;
    for (id, r, lbl, ic) in action_buttons {
        let text_ideal = pill_ideal_width(ctx.text, Some(lbl), false, r.height);
        let show_lbl = (r.width + 0.5 >= text_ideal || r.width >= 34.0).then_some(lbl);
        let icon = (show_icons || show_lbl.is_none()).then_some(ic);
        draw_pill_button(
            ctx,
            r,
            show_lbl,
            icon,
            PillVariant::Ghost,
            WidgetState::from_input(id, input),
        );
    }

    let follow_icon_ideal =
        pill_ideal_width(ctx.text, Some("跟随"), true, layout.follow_btn.height) + 2.0;
    let follow_text_ideal =
        pill_ideal_width(ctx.text, Some("跟随"), false, layout.follow_btn.height);
    let follow_icon = (layout.follow_btn.width >= follow_icon_ideal).then_some(Icon::Follow);
    let follow_lbl = (layout.follow_btn.width + 0.5 >= follow_text_ideal
        || layout.follow_btn.width >= 34.0)
        .then_some("跟随");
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
    let z = format!("{} 小节", vm.visible_bars);
    let zoom_lbl_w = (layout.zoom_in.x - layout.zoom_out.right()).max(0.0);
    ctx.text.draw_label(
        &z,
        &type_scale::MONO_10_5,
        Rect::new(layout.zoom_out.right(), tb.y, zoom_lbl_w, tb.height),
        TextAlign::Center,
        pal.sub,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.zoom_in,
        None,
        Some(Icon::Plus),
        PillVariant::Ghost,
        WidgetState::from_input(ID_ZOOM_IN, input),
    );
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
        // Avoid overlapping bar labels (especially bar "1" at tick 0) on the lower ruler row.
        let overlaps_bar_label = (start_bar..(start_bar + vm.visible_bars as i32 + 2)).any(|b| {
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

    for b in start_bar..(start_bar + vm.visible_bars as i32 + 2) {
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
