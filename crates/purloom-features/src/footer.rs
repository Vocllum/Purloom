//! 32px Bitwig/Figma Footer bar: Left `Arrange | Mix | Edit` segmented switcher + panel dock
//! toggles, Center live hover/selection contextual hint, Right engine CPU% & latency readout.

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
    Workspace, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_segmented_control, Icon, PaintCtx, PillVariant, SegmentItem,
    WidgetState,
};

use crate::snapshot::{StudioViewModel, ViewMode};

pub const FOOTER_H: f32 = 32.0;

pub const ID_VIEW_ARRANGE: WidgetId = WidgetId::named("footer.view.arrange");
pub const ID_VIEW_MIX: WidgetId = WidgetId::named("footer.view.mix");
pub const ID_VIEW_EDIT: WidgetId = WidgetId::named("footer.view.edit");
pub const ID_TOGGLE_LEFT: WidgetId = WidgetId::named("footer.toggle.left");
pub const ID_TOGGLE_BOTTOM: WidgetId = WidgetId::named("footer.toggle.bottom");
pub const ID_TOGGLE_RIGHT: WidgetId = WidgetId::named("footer.toggle.right");
pub const ID_TOGGLE_COMP: WidgetId = WidgetId::named("footer.toggle.comp");
pub const ID_TOGGLE_LAYOUT_EDIT: WidgetId = WidgetId::named("footer.toggle.layout_edit");
pub const ID_ENGINE_GEAR: WidgetId = WidgetId::named("footer.engine.gear");

#[derive(Clone, Copy, Debug)]
pub struct FooterLayout {
    pub view_seg: Rect,
    pub view_rects: [Rect; 3],
    pub toggle_left: Rect,
    pub toggle_bottom: Rect,
    pub toggle_right: Rect,
    pub toggle_comp: Rect,
    pub toggle_layout_edit: Rect,
    pub hint_rect: Rect,
    pub pass_badge: Option<Rect>,
    pub engine_rect: Rect,
}

pub fn layout_footer(rect: Rect, is_comp: bool) -> FooterLayout {
    let h = 22.0;
    let y = rect.center().y - h * 0.5;
    let view_seg = Rect::new(rect.x + 10.0, y, 168.0, h);
    let sw = (view_seg.width - 4.0) / 3.0;
    let view_rects = [
        Rect::new(view_seg.x + 2.0, view_seg.y + 2.0, sw, h - 4.0),
        Rect::new(view_seg.x + 2.0 + sw, view_seg.y + 2.0, sw, h - 4.0),
        Rect::new(view_seg.x + 2.0 + sw * 2.0, view_seg.y + 2.0, sw, h - 4.0),
    ];

    let mut x = view_seg.right() + 14.0;
    let btn_w = 24.0;
    let toggle_left = Rect::new(x, y, btn_w, h);
    x += btn_w + 3.0;
    let toggle_bottom = Rect::new(x, y, btn_w, h);
    x += btn_w + 3.0;
    let toggle_right = Rect::new(x, y, btn_w, h);
    x += btn_w + 8.0;
    let toggle_comp = Rect::new(x, y, btn_w, h);
    x += btn_w + 3.0;
    let toggle_layout_edit = Rect::new(x, y, btn_w, h);

    let engine_w = 104.0;
    let engine_rect = Rect::new(
        rect.right() - engine_w - 10.0,
        rect.y,
        engine_w,
        rect.height,
    );
    let pass_badge = is_comp.then(|| Rect::new(engine_rect.x - 76.0, y, 68.0, h));
    let hint_right = pass_badge.map_or(engine_rect.x - 12.0, |b| b.x - 12.0);
    let hint_x = toggle_layout_edit.right() + 16.0;
    let hint_rect = Rect::new(hint_x, rect.y, (hint_right - hint_x).max(0.0), rect.height);

    FooterLayout {
        view_seg,
        view_rects,
        toggle_left,
        toggle_bottom,
        toggle_right,
        toggle_comp,
        toggle_layout_edit,
        hint_rect,
        pass_badge,
        engine_rect,
    }
}

pub fn register_footer_hits(layout: &FooterLayout, hits: &mut HitStack) {
    let add = |id: WidgetId, r: Rect, hits: &mut HitStack| {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    };
    let add_small = |id: WidgetId, r: Rect, hits: &mut HitStack| {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .slop(SMALL_TARGET_SLOP),
        );
    };
    add(ID_VIEW_ARRANGE, layout.view_rects[0], hits);
    add(ID_VIEW_MIX, layout.view_rects[1], hits);
    add(ID_VIEW_EDIT, layout.view_rects[2], hits);
    add_small(ID_TOGGLE_LEFT, layout.toggle_left, hits);
    add_small(ID_TOGGLE_BOTTOM, layout.toggle_bottom, hits);
    add_small(ID_TOGGLE_RIGHT, layout.toggle_right, hits);
    add_small(ID_TOGGLE_COMP, layout.toggle_comp, hits);
    add_small(ID_TOGGLE_LAYOUT_EDIT, layout.toggle_layout_edit, hits);
    add(ID_ENGINE_GEAR, layout.engine_rect, hits);
}

pub fn paint_footer(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &FooterLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::Rect {
        rect,
        radius: 0.0,
        color: pal.footer_bg,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, rect.y + 0.5),
        to: Point::new(rect.right(), rect.y + 0.5),
        width: 1.0,
        color: pal.line,
    });

    // Segmented view switcher: Arrange | Mix | Edit
    let items = [
        SegmentItem::text("Arrange"),
        SegmentItem::text("Mix"),
        SegmentItem::text("Edit"),
    ];
    let active_idx = match vm.view_mode {
        ViewMode::Arrange => 0,
        ViewMode::Mix => 1,
        ViewMode::Edit | ViewMode::Comp => 2,
    };
    let hovered = [ID_VIEW_ARRANGE, ID_VIEW_MIX, ID_VIEW_EDIT]
        .iter()
        .position(|&id| input.hovered() == Some(id));
    let pressed = [ID_VIEW_ARRANGE, ID_VIEW_MIX, ID_VIEW_EDIT]
        .iter()
        .position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.view_seg,
        &items,
        active_idx,
        hovered,
        pressed,
        false,
    );

    // Subtle divider
    let div_x = layout.view_seg.right() + 7.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, rect.y + 7.0),
        to: Point::new(div_x, rect.bottom() - 7.0),
        width: 1.0,
        color: pal.line,
    });

    // Panel dock toggles
    draw_pill_button(
        ctx,
        layout.toggle_left,
        None,
        Some(Icon::PanelLeft),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_LEFT, input).active(ws.left_open),
    );
    draw_pill_button(
        ctx,
        layout.toggle_bottom,
        None,
        Some(Icon::PanelBottom),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_BOTTOM, input).active(ws.bottom_open),
    );
    draw_pill_button(
        ctx,
        layout.toggle_right,
        None,
        Some(Icon::PanelRight),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_RIGHT, input).active(ws.right_open),
    );
    draw_pill_button(
        ctx,
        layout.toggle_comp,
        None,
        Some(Icon::Automation),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_COMP, input).active(vm.view_mode == ViewMode::Comp),
    );
    draw_pill_button(
        ctx,
        layout.toggle_layout_edit,
        None,
        Some(Icon::LayoutEdit),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOGGLE_LAYOUT_EDIT, input).active(ws.layout_edit_mode),
    );

    // Center live hover/selection contextual hint
    let default_hint = match vm.view_mode {
        ViewMode::Arrange => {
            if let Some(d) = vm.selected_device() {
                if let Some(p) = d.params.first() {
                    format!("{} › {}  {}", d.name, p.label, p.readout)
                } else {
                    format!("{} · {}", d.name, d.subtitle)
                }
            } else if let Some(t) = vm.selected_track() {
                format!("{} · {:.1} dB", t.name, t.gain_db)
            } else {
                "就绪".to_owned()
            }
        }
        ViewMode::Mix => {
            if let Some(t) = vm.selected_track() {
                format!("{} › Fader  {:.1} dB  峰值 {:.1}", t.name, t.gain_db, t.peak_db)
            } else {
                "混音台".to_owned()
            }
        }
        ViewMode::Edit => {
            let clip_name = vm.selected_clip().map_or("Piano Roll", |c| c.title.as_str());
            let sel_cnt = vm.midi_notes.iter().filter(|n| n.selected).count();
            if sel_cnt > 0 {
                format!("{clip_name} › 已选 {sel_cnt} 个音符")
            } else {
                format!("{clip_name} › {} 个音符", vm.midi_notes.len())
            }
        }
        ViewMode::Comp => {
            let tr_name = vm.selected_track().map_or("Comp", |t| t.name.as_str());
            let used = vm
                .comp_takes
                .iter()
                .filter(|t| !t.active_ranges.is_empty())
                .count();
            format!("{tr_name} › Comp  {} 遍  已选 {used} 条", vm.comp_takes.len())
        }
    };
    let hint = ws.hover_hint.as_deref().unwrap_or(&default_hint);
    ctx.text.draw_label(
        hint,
        &type_scale::MONO_10_5,
        layout.hint_rect,
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );

    // Comp pass badge
    if let Some(badge) = layout.pass_badge {
        ctx.cmds.push(Command::RoundedRect {
            rect: badge,
            radii: [radius::CHIP; 4],
            fill: pal.sheet_2,
            border_width: 1.0,
            border_color: pal.line,
        });
        let used = vm
            .comp_takes
            .iter()
            .filter(|t| !t.active_ranges.is_empty())
            .count();
        let pass_lbl = format!("录音 {} / {}", used, vm.comp_takes.len());
        ctx.text.draw_label(
            &pass_lbl,
            &type_scale::MONO_10_5,
            badge,
            TextAlign::Center,
            pal.sub,
            ctx.cmds,
        );
    }

    // Right: engine CPU & latency readout (clickable for Engine Settings popover)
    let eng_hovered = input.hovered() == Some(ID_ENGINE_GEAR);
    let eng_pressed = input.is_pressed(ID_ENGINE_GEAR);
    if eng_hovered || eng_pressed {
        ctx.cmds.push(Command::RoundedRect {
            rect: layout.engine_rect.inflate_xy(-2.0, -4.0),
            radii: [radius::CONTROL; 4],
            fill: if eng_pressed { pal.sheet_3 } else { pal.sheet_2 },
            border_width: 1.0,
            border_color: pal.line,
        });
    }
    let gear = Rect::new(layout.engine_rect.x + 4.0, rect.center().y - 6.0, 12.0, 12.0);
    draw_icon(
        Icon::Gear,
        gear,
        if eng_hovered { pal.ink } else { pal.muted },
        ctx.cmds,
    );
    let eng_text = format!("{:.0}%  {:.1} ms", vm.cpu_pct, vm.latency_ms);
    let eng_r = Rect::new(
        gear.right() + 5.0,
        rect.y,
        (layout.engine_rect.right() - gear.right() - 7.0).max(0.0),
        rect.height,
    );
    ctx.text.draw_label(
        &eng_text,
        &type_scale::MONO_10_5,
        eng_r,
        TextAlign::End,
        if eng_hovered { pal.ink } else { pal.muted },
        ctx.cmds,
    );
}
