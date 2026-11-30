//! Unified 48px Figma Top Bar: single crisp chrome bar with left project controls,
//! centered transport + beat/BPM wells + loop/groove pills, and right studio/theme/preset controls.

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, ThemeId,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_scrub_field, draw_transport_button, Icon, PaintCtx,
    PillVariant, TransportKind, WidgetState,
};

use crate::snapshot::StudioViewModel;

pub const TOPBAR_H: f32 = 48.0;

pub const ID_MENU: WidgetId = WidgetId::named("topbar.menu");
pub const ID_UNDO: WidgetId = WidgetId::named("topbar.undo");
pub const ID_REDO: WidgetId = WidgetId::named("topbar.redo");
pub const ID_SAVE: WidgetId = WidgetId::named("topbar.save");
pub const ID_EXPORT: WidgetId = WidgetId::named("topbar.export");
pub const ID_REWIND: WidgetId = WidgetId::named("topbar.rewind");
pub const ID_STOP: WidgetId = WidgetId::named("topbar.stop");
pub const ID_PLAY: WidgetId = WidgetId::named("topbar.play");
pub const ID_RECORD: WidgetId = WidgetId::named("topbar.record");
pub const ID_POS_FIELD: WidgetId = WidgetId::named("topbar.pos");
pub const ID_BPM_FIELD: WidgetId = WidgetId::named("topbar.bpm");
pub const ID_LOOP: WidgetId = WidgetId::named("topbar.loop");
pub const ID_METRONOME: WidgetId = WidgetId::named("topbar.metronome");
pub const ID_AUTOMATION: WidgetId = WidgetId::named("topbar.automation");
pub const ID_GROOVE: WidgetId = WidgetId::named("topbar.groove");
pub const ID_LAYOUT_PRESET: WidgetId = WidgetId::named("topbar.layout_preset");
pub const ID_THEME_MENU_BTN: WidgetId = WidgetId::named("topbar.theme_menu");
pub const ID_WIN_MIN: WidgetId = WidgetId::named("topbar.win_min");
pub const ID_WIN_MAX: WidgetId = WidgetId::named("topbar.win_max");
pub const ID_WIN_CLOSE: WidgetId = WidgetId::named("topbar.win_close");

/// Computed layout rects for same-frame hit testing and painting.
#[derive(Clone, Copy, Debug)]
pub struct TopBarLayout {
    pub menu: Rect,
    pub brand: Rect,
    pub title: Rect,
    pub save_dot: Point,
    pub save_text: Rect,
    pub undo: Rect,
    pub redo: Rect,
    pub save: Rect,
    pub export: Rect,
    pub rewind: Rect,
    pub stop: Rect,
    pub play: Rect,
    pub record: Rect,
    pub pos_field: Rect,
    pub bpm_field: Rect,
    pub loop_pill: Rect,
    pub metronome: Rect,
    pub automation: Rect,
    pub groove: Rect,
    pub studio_chip: Rect,
    pub link_chip: Rect,
    pub preset_btn: Rect,
    pub theme_menu_btn: Rect,
    pub win_min: Rect,
    pub win_max: Rect,
    pub win_close: Rect,
}

pub fn layout_topbar(rect: Rect) -> TopBarLayout {
    let cy = rect.center().y;
    let btn_h = 26.0;
    let well_h = 32.0;
    let y_btn = cy - btn_h * 0.5;
    let y_well = cy - well_h * 0.5;

    // Left cluster
    let mut x = rect.x + 12.0;
    let menu = Rect::new(x, y_btn, 26.0, btn_h);
    x = menu.right() + 6.0;
    let brand = Rect::new(x, rect.y, 78.0, rect.height);
    x = brand.right() + 8.0;
    let title = Rect::new(x, rect.y, 92.0, rect.height);
    x = title.right() + 8.0;
    let save_dot = Point::new(x + 4.0, cy);
    let save_text = Rect::new(x + 11.0, rect.y, 84.0, rect.height);
    x = save_text.right() + 8.0;
    let undo = Rect::new(x, y_btn, 26.0, btn_h);
    let redo = Rect::new(undo.right() + 3.0, y_btn, 26.0, btn_h);
    let save = Rect::new(redo.right() + 3.0, y_btn, 26.0, btn_h);
    let export = Rect::new(save.right() + 8.0, y_btn, 58.0, btn_h);

    // Center transport cluster (total ~544px centered in bar)
    let center_w = 544.0;
    let mut cx = (rect.center().x - center_w * 0.5).max(export.right() + 14.0);
    let rewind = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = rewind.right() + 3.0;
    let stop = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = stop.right() + 4.0;
    let play = Rect::new(cx, cy - 14.0, 36.0, 28.0);
    cx = play.right() + 4.0;
    let record = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = record.right() + 10.0;
    let pos_field = Rect::new(cx, y_well, 84.0, well_h);
    cx = pos_field.right() + 6.0;
    let bpm_field = Rect::new(cx, y_well, 108.0, well_h);
    cx = bpm_field.right() + 8.0;
    let loop_pill = Rect::new(cx, y_btn, 74.0, btn_h);
    cx = loop_pill.right() + 6.0;
    let metronome = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = metronome.right() + 4.0;
    let automation = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = automation.right() + 6.0;
    let groove = Rect::new(cx, y_btn, 68.0, btn_h);

    // Right cluster (right-aligned: Studio B · Link · 创作 ⌄ | – □ ×)
    let mut rx = rect.right() - 10.0;
    let win_close = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = win_close.x - 2.0;
    let win_max = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = win_max.x - 2.0;
    let win_min = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = win_min.x - 10.0;
    let preset_btn = Rect::new(rx - 98.0, y_btn, 98.0, btn_h);
    let theme_menu_btn = Rect::new(preset_btn.right() - 22.0, y_btn, 22.0, btn_h);
    rx = preset_btn.x - 6.0;
    let link_chip = Rect::new(rx - 68.0, y_btn, 68.0, btn_h);
    rx = link_chip.x - 6.0;
    let studio_chip = Rect::new(rx - 82.0, y_btn, 82.0, btn_h);

    TopBarLayout {
        menu,
        brand,
        title,
        save_dot,
        save_text,
        undo,
        redo,
        save,
        export,
        rewind,
        stop,
        play,
        record,
        pos_field,
        bpm_field,
        loop_pill,
        metronome,
        automation,
        groove,
        studio_chip,
        link_chip,
        preset_btn,
        theme_menu_btn,
        win_min,
        win_max,
        win_close,
    }
}

pub fn register_topbar_hits(layout: &TopBarLayout, hits: &mut HitStack) {
    let btn = |id: WidgetId, r: Rect| {
        HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
    };
    hits.add(btn(ID_MENU, layout.menu));
    hits.add(btn(ID_UNDO, layout.undo));
    hits.add(btn(ID_REDO, layout.redo));
    hits.add(btn(ID_SAVE, layout.save));
    hits.add(btn(ID_EXPORT, layout.export));
    hits.add(btn(ID_REWIND, layout.rewind));
    hits.add(btn(ID_STOP, layout.stop));
    hits.add(btn(ID_PLAY, layout.play));
    hits.add(btn(ID_RECORD, layout.record));
    hits.add(
        HitRegion::new(
            ID_POS_FIELD,
            layout.pos_field,
            Sense::CLICK | Sense::DRAG | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::ResizeNs),
    );
    hits.add(
        HitRegion::new(
            ID_BPM_FIELD,
            layout.bpm_field,
            Sense::CLICK | Sense::DRAG | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::ResizeNs),
    );
    hits.add(btn(ID_LOOP, layout.loop_pill));
    hits.add(btn(ID_METRONOME, layout.metronome));
    hits.add(btn(ID_AUTOMATION, layout.automation));
    hits.add(
        HitRegion::new(
            ID_GROOVE,
            layout.groove,
            Sense::CLICK | Sense::DRAG | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::ResizeNs),
    );
    let preset_cycle_rect = Rect::new(
        layout.preset_btn.x,
        layout.preset_btn.y,
        (layout.preset_btn.width - layout.theme_menu_btn.width).max(1.0),
        layout.preset_btn.height,
    );
    hits.add(btn(ID_LAYOUT_PRESET, preset_cycle_rect));
    hits.add(btn(ID_THEME_MENU_BTN, layout.theme_menu_btn));
    hits.add(btn(ID_WIN_MIN, layout.win_min));
    hits.add(btn(ID_WIN_MAX, layout.win_max));
    hits.add(btn(ID_WIN_CLOSE, layout.win_close));
}

pub fn paint_topbar(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &TopBarLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    // Subtle hairline separator under the bar (desk flows behind topbar)
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, rect.bottom() - 0.5),
        to: Point::new(rect.right(), rect.bottom() - 0.5),
        width: 1.0,
        color: pal.line.with_alpha(0.55),
    });

    // Left: menu + purloom wordmark + Instrument Serif Italic project title + save status
    draw_pill_button(
        ctx,
        layout.menu,
        None,
        Some(Icon::Hamburger),
        PillVariant::Ghost,
        WidgetState::from_input(ID_MENU, input),
    );
    let brand_style = type_scale::LABEL_13.with_weight(700).with_size(18.5);
    ctx.text.draw_label(
        "purloom",
        &brand_style,
        layout.brand,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let title_style = type_scale::TITLE_15.with_size(17.5);
    ctx.text.draw_label(
        &vm.project_title,
        &title_style,
        layout.title,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    ctx.cmds.push(Command::Circle {
        center: layout.save_dot,
        radius: 2.75,
        color: if vm.is_dirty { pal.playhead } else { pal.run },
    });
    ctx.text.draw_label(
        &vm.save_status,
        &type_scale::SMALL_10_5,
        layout.save_text,
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    draw_pill_button(
        ctx,
        layout.undo,
        None,
        Some(Icon::Undo),
        PillVariant::Ghost,
        WidgetState::from_input(ID_UNDO, input),
    );
    draw_pill_button(
        ctx,
        layout.redo,
        None,
        Some(Icon::Redo),
        PillVariant::Ghost,
        WidgetState::from_input(ID_REDO, input),
    );
    draw_pill_button(
        ctx,
        layout.save,
        None,
        Some(Icon::Save),
        PillVariant::Ghost,
        WidgetState::from_input(ID_SAVE, input),
    );
    draw_pill_button(
        ctx,
        layout.export,
        Some("导出"),
        Some(Icon::Export),
        PillVariant::Neutral,
        WidgetState::from_input(ID_EXPORT, input),
    );

    // Center: transport controls + position & BPM wells + loop/metronome/automation/groove
    draw_pill_button(
        ctx,
        layout.rewind,
        None,
        Some(Icon::SkipBack),
        PillVariant::Ghost,
        WidgetState::from_input(ID_REWIND, input),
    );
    draw_transport_button(
        ctx,
        layout.stop,
        TransportKind::Stop,
        false,
        WidgetState::from_input(ID_STOP, input),
    );
    draw_transport_button(
        ctx,
        layout.play,
        TransportKind::Play,
        vm.playing,
        WidgetState::from_input(ID_PLAY, input),
    );
    draw_transport_button(
        ctx,
        layout.record,
        TransportKind::Record,
        vm.recording,
        WidgetState::from_input(ID_RECORD, input),
    );

    let pos_text = vm.format_playhead_bar_beat();
    draw_scrub_field(
        ctx,
        layout.pos_field,
        &pos_text,
        Some("小节 ⇄"),
        TextAlign::Start,
        WidgetState::from_input(ID_POS_FIELD, input),
    );
    let bpm_text = format!("{:.2} BPM", vm.bpm);
    let key_trimmed = vm.key_signature.trim();
    let meter_sub = if key_trimmed.is_empty() {
        format!("{}/{}", vm.meter_num, vm.meter_den)
    } else {
        format!("{}/{} {}", vm.meter_num, vm.meter_den, key_trimmed)
    };
    draw_scrub_field(
        ctx,
        layout.bpm_field,
        &bpm_text,
        Some(&meter_sub),
        TextAlign::Start,
        WidgetState::from_input(ID_BPM_FIELD, input),
    );

    let bar_ticks = vm.bar_ticks();
    let loop_label = format!(
        "{}–{}",
        (vm.loop_start_tick / bar_ticks).round() as u32 + 1,
        (vm.loop_end_tick / bar_ticks).round() as u32 + 1
    );
    draw_pill_button(
        ctx,
        layout.loop_pill,
        Some(&loop_label),
        Some(Icon::Loop),
        PillVariant::Tinted(pal.playhead),
        WidgetState::from_input(ID_LOOP, input).active(vm.loop_enabled),
    );
    draw_pill_button(
        ctx,
        layout.metronome,
        None,
        Some(Icon::Metronome),
        PillVariant::Neutral,
        WidgetState::from_input(ID_METRONOME, input).active(vm.metronome),
    );
    draw_pill_button(
        ctx,
        layout.automation,
        None,
        Some(Icon::Automation),
        PillVariant::Ghost,
        WidgetState::from_input(ID_AUTOMATION, input).active(vm.automation_arm),
    );
    let groove_label = format!("律动 {}%", vm.groove_pct);
    draw_pill_button(
        ctx,
        layout.groove,
        Some(&groove_label),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_GROOVE, input),
    );

    // Right: Audio / Showcase status + Theme preset + Windows caption controls
    if layout.studio_chip.x > layout.groove.right() + 10.0 {
        if vm.project_title == "Quiet Hours" {
            draw_status_chip(
                ctx,
                layout.studio_chip,
                Icon::Remote,
                "Studio B",
                Some(pal.run),
            );
            draw_status_chip(ctx, layout.link_chip, Icon::Link, "Link · 3", None);
        } else {
            let audio_ready = vm.buffer_frames.is_some() || vm.audio_summary.active;
            let (audio_lbl, audio_dot) = if audio_ready {
                ("音频就绪", Some(pal.run))
            } else {
                ("音频离线", Some(pal.muted))
            };
            draw_status_chip(ctx, layout.studio_chip, Icon::Remote, audio_lbl, audio_dot);
            let buf_lbl = if let Some(bf) = vm.buffer_frames {
                format!("{bf} smp")
            } else if vm.audio_summary.buffer_size > 0 && vm.audio_summary.active {
                format!("{} smp", vm.audio_summary.buffer_size)
            } else {
                format!("{:.1} ms", vm.latency_ms)
            };
            draw_status_chip(ctx, layout.link_chip, Icon::Link, &buf_lbl, None);
        }
    }

    let theme_lbl = match ws.theme {
        ThemeId::Day => "Day ⌄",
        ThemeId::Night => "Night ⌄",
        ThemeId::Meadow => "Meadow ⌄",
        ThemeId::Tide => "Tide ⌄",
        ThemeId::Aluminum => "Aluminum ⌄",
    };
    let theme_state = WidgetState::from_input(ID_LAYOUT_PRESET, input);
    let theme_hovered = theme_state.hovered || input.hovered() == Some(ID_THEME_MENU_BTN);
    let theme_pressed = theme_state.pressed || input.is_pressed(ID_THEME_MENU_BTN);
    draw_pill_button(
        ctx,
        layout.preset_btn,
        Some(theme_lbl),
        None,
        PillVariant::Ghost,
        theme_state.hovered(theme_hovered).pressed(theme_pressed),
    );
    let div_x = layout.win_min.x - 5.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, rect.center().y - 8.0),
        to: Point::new(div_x, rect.center().y + 8.0),
        width: 1.0,
        color: pal.line.with_alpha(0.65),
    });
    draw_pill_button(
        ctx,
        layout.win_min,
        None,
        Some(Icon::Minimize),
        PillVariant::Ghost,
        WidgetState::from_input(ID_WIN_MIN, input),
    );
    draw_pill_button(
        ctx,
        layout.win_max,
        None,
        Some(Icon::Maximize),
        PillVariant::Ghost,
        WidgetState::from_input(ID_WIN_MAX, input),
    );
    draw_pill_button(
        ctx,
        layout.win_close,
        None,
        Some(Icon::Close),
        PillVariant::Ghost,
        WidgetState::from_input(ID_WIN_CLOSE, input),
    );
}

fn draw_status_chip(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    icon: Icon,
    label: &str,
    dot: Option<purloom_gfx::Color>,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [radius::CONTROL; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    let icon_r = Rect::new(rect.x + 6.0, rect.center().y - 6.0, 12.0, 12.0);
    draw_icon(icon, icon_r, pal.sub, ctx.cmds);
    let text_x = icon_r.right() + 4.0;
    let right_pad = if dot.is_some() { 14.0 } else { 6.0 };
    let text_r = Rect::new(
        text_x,
        rect.y,
        (rect.right() - right_pad - text_x).max(0.0),
        rect.height,
    );
    ctx.text.draw_label(
        label,
        &type_scale::SMALL_10_5,
        text_r,
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    if let Some(c) = dot {
        ctx.cmds.push(Command::Circle {
            center: Point::new(rect.right() - 8.0, rect.center().y),
            radius: 2.5,
            color: c,
        });
    }
}
