use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, space, type_scale, CursorIcon, HitRegion, HitStack, InputState, Palette, Sense,
    TextAlign, WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_pill_button, draw_sheet, draw_transport_button, Icon, PaintCtx, PillVariant,
    TransportKind, WidgetState,
};

use crate::footer::{ID_TOGGLE_BOTTOM, ID_TOGGLE_LEFT, ID_TOGGLE_RIGHT};
use crate::snapshot::StudioViewModel;

pub const TOPBAR_H: f32 = space::TOPBAR_H;

pub const ID_PROJECT: WidgetId = WidgetId::named("topbar.project");
pub const ID_MENU: WidgetId = WidgetId::named("topbar.menu");
pub const ID_UNDO: WidgetId = WidgetId::named("topbar.undo");
pub const ID_REDO: WidgetId = WidgetId::named("topbar.redo");
pub const ID_SAVE: WidgetId = WidgetId::named("topbar.save");
pub const ID_EXPORT: WidgetId = WidgetId::named("topbar.export");
pub const ID_REWIND: WidgetId = WidgetId::named("topbar.rewind");
pub const ID_STOP: WidgetId = WidgetId::named("topbar.stop");
pub const ID_PLAY: WidgetId = WidgetId::named("topbar.play");
pub const ID_RECORD: WidgetId = WidgetId::named("topbar.record");
pub const ID_CAPTURE_MIDI: WidgetId = WidgetId::named("topbar.capture_midi");
pub const ID_POS_FIELD: WidgetId = WidgetId::named("topbar.pos");
pub const ID_BPM_FIELD: WidgetId = WidgetId::named("topbar.bpm");
pub const ID_LOOP: WidgetId = WidgetId::named("topbar.loop");
pub const ID_METRONOME: WidgetId = WidgetId::named("topbar.metronome");
pub const ID_AUTOMATION: WidgetId = WidgetId::named("topbar.automation");
pub const ID_AUTO_MODE: WidgetId = WidgetId::named("topbar.auto_mode");
pub const ID_GROOVE: WidgetId = WidgetId::named("topbar.groove");
pub const ID_FREEZE_TRACK: WidgetId = WidgetId::named("topbar.freeze_track");
pub const ID_TOPBAR_ACTIONS: WidgetId = WidgetId::named("topbar.actions");
pub const ID_ASSISTANT: WidgetId = WidgetId::named("topbar.assistant");
pub const ID_TOPBAR_COMMAND_BAR: WidgetId = WidgetId::named("topbar.command_bar");
pub const ID_TOPBAR_PINNED_BASE: WidgetId = WidgetId::named("topbar.pinned");
pub const ID_SETTINGS: WidgetId = WidgetId::named("topbar.settings");
pub const ID_LAYOUT_PRESET: WidgetId = WidgetId::named("topbar.layout_preset");
pub const ID_THEME_MENU_BTN: WidgetId = WidgetId::named("topbar.theme_menu");
pub const ID_WIN_MIN: WidgetId = WidgetId::named("topbar.win_min");
pub const ID_WIN_MAX: WidgetId = WidgetId::named("topbar.win_max");
pub const ID_WIN_CLOSE: WidgetId = WidgetId::named("topbar.win_close");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TopBarAutoMode {
    #[default]
    Read,
    Touch,
    Latch,
    Write,
}

impl TopBarAutoMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Read => "读取",
            Self::Touch => "触碰",
            Self::Latch => "锁定",
            Self::Write => "写入",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Read => Self::Touch,
            Self::Touch => Self::Latch,
            Self::Latch => Self::Write,
            Self::Write => Self::Read,
        }
    }

    pub fn from_vm(vm: &StudioViewModel) -> Self {
        if !vm.automation_arm {
            return Self::Read;
        }
        if vm.auto_write_mode != Self::Read {
            return vm.auto_write_mode;
        }
        for tr in &vm.tracks {
            let src = tr.auto_source.trim();
            if src.eq_ignore_ascii_case("Write") || src.ends_with("Write") {
                return Self::Write;
            }
            if src.eq_ignore_ascii_case("Latch") || src.ends_with("Latch") {
                return Self::Latch;
            }
            if src.eq_ignore_ascii_case("Touch") || src.ends_with("Touch") {
                return Self::Touch;
            }
        }
        Self::Touch
    }
}

/// Returns whether the currently selected track holds a frozen-track snapshot.
pub fn is_selected_track_frozen(vm: &StudioViewModel) -> bool {
    vm.selected_track()
        .is_some_and(|tr| tr.inserts.iter().any(|name| name == "Frozen Track State"))
        || vm.devices.iter().any(|d| d.name == "Frozen Track State")
}

pub const MAX_TOPBAR_PINNED: usize = 6;

pub fn is_topbar_pin_domain(action_id: &str) -> bool {
    matches!(
        action_id,
        "freeze"
            | "capture_midi"
            | "metronome"
            | "loop"
            | "mixer"
            | "browser"
            | "theme"
            | "settings"
    )
}

pub fn topbar_pinned_actions(ws: &Workspace) -> Vec<&str> {
    ws.pinned_actions
        .iter()
        .map(String::as_str)
        .filter(|id| is_topbar_pin_domain(id))
        .take(MAX_TOPBAR_PINNED)
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub struct TopBarLayout {
    pub bar: Rect,
    pub menu: Rect,
    pub brand: Rect,
    pub title: Rect,
    pub save_dot: Point,
    pub save_text: Rect,
    pub undo: Rect,
    pub redo: Rect,
    pub save: Rect,
    pub panel_buttons: [Rect; 3],
    pub launcher_in_left_slot: bool,
    pub pinned_slots: [Rect; MAX_TOPBAR_PINNED],
    pub pinned_count: usize,
    pub rewind: Rect,
    pub stop: Rect,
    pub play: Rect,
    pub record: Rect,
    pub capture_midi: Rect,
    pub lcd_well: Rect,
    pub pos_field: Rect,
    pub bpm_field: Rect,
    pub loop_pill: Rect,
    pub metronome: Rect,
    pub automation: Rect,
    pub auto_mode: Rect,
    pub groove: Rect,
    pub freeze_track: Rect,
    pub actions_btn: Rect,
    pub assistant_btn: Rect,
    pub command_bar_btn: Rect,
    pub settings: Rect,
    pub preset_btn: Rect,
    pub theme_menu_btn: Rect,
    pub win_min: Rect,
    pub win_max: Rect,
    pub win_close: Rect,
}

impl TopBarLayout {
    pub fn tempo_and_meter(&self) -> (Rect, Rect) {
        let field = self.bpm_field;
        let split = (field.width * 0.59).round();
        (
            Rect::new(field.x, field.y, split, field.height),
            Rect::new(
                field.x + split + 1.,
                field.y,
                (field.width - split - 1.).max(0.),
                field.height,
            ),
        )
    }
}

pub fn layout_topbar(rect: Rect) -> TopBarLayout {
    layout_topbar_with_pins(rect, 0)
}

pub fn layout_topbar_with_pins(rect: Rect, requested_pins: usize) -> TopBarLayout {
    let cy = rect.center().y;
    let btn_h = 26.0_f32.min(rect.height - 10.0).max(20.0);
    let y_btn = cy - btn_h * 0.5;
    let well_h = 48.0_f32.min(rect.height - 8.0).max(24.0);
    let y_well = cy - well_h * 0.5;

    let w = rect.width;
    let compact_right = w < 1260.0;
    let compact_center = w < 1160.0;
    let outer_gap = if compact_center { 6.0 } else { 10.0 };

    let mut rx = rect.right() - 8.0;
    let win_close = Rect::new(rx - 24.0, y_btn, 24.0, btn_h);
    rx = win_close.x - 2.0;
    let win_max = Rect::new(rx - 24.0, y_btn, 24.0, btn_h);
    rx = win_max.x - 2.0;
    let win_min = Rect::new(rx - 24.0, y_btn, 24.0, btn_h);
    rx = win_min.x - if compact_center { 6.0 } else { 9.0 };
    let settings = Rect::new(rx - 24.0, y_btn, 24.0, btn_h);
    rx = settings.x - 4.0;
    let command_bar_btn = if w >= 1040.0 {
        let command_w = if w >= 1720.0 {
            128.0
        } else if w >= 1570.0 {
            64.0
        } else {
            26.0
        };
        let r = Rect::new(rx - command_w, y_btn, command_w, btn_h);
        rx = r.x - 4.0;
        r
    } else {
        Rect::ZERO
    };
    let assistant_btn = if w >= 1280.0 {
        let width = if w >= 1570.0 { 64.0 } else { 28.0 };
        let r = Rect::new(rx - width, y_btn, width, btn_h);
        rx = r.x - 4.0;
        r
    } else {
        Rect::ZERO
    };
    let actions_btn = if w >= 960.0 {
        let r = Rect::new(rx - 24.0, y_btn, 24.0, btn_h);
        rx = r.x - 4.0;
        r
    } else {
        Rect::ZERO
    };
    let preset_w = if compact_right { 74.0 } else { 86.0 };
    let theme_menu_w = if compact_right { 20.0 } else { 22.0 };
    let preset_btn = Rect::new(rx - preset_w, y_btn, preset_w, btn_h);
    let theme_menu_btn = Rect::new(
        preset_btn.right() - theme_menu_w,
        y_btn,
        theme_menu_w,
        btn_h,
    );
    rx = preset_btn.x - if compact_right { 5.0 } else { 8.0 };

    let panel_buttons =
        std::array::from_fn(|i| Rect::new(rx - 76. + i as f32 * 26., y_btn, 24., btn_h));
    let right_min = panel_buttons[0].x - 5.;
    let show_groove = w >= 1380.0;
    let stacked_tools = w < 1760. && rect.height >= 56.;
    let auto_gap = if compact_center { 6.0 } else { 10.0 };
    let auto_width =
        if stacked_tools { 0. } else { auto_gap + 76. } + if show_groove { 80. } else { 0. };

    let mut lx = rect.x + 8.0;
    let menu = Rect::new(lx, y_btn, 24.0, btn_h);
    lx = menu.right() + 4.0;
    let brand_w = if w >= 1440.0 { 82.0 } else { 0.0 };
    let brand = if brand_w > 0.0 {
        let r = Rect::new(lx, rect.y, brand_w, rect.height);
        lx = r.right() + 6.0;
        r
    } else {
        Rect::ZERO
    };

    let show_rewind = w >= 780.0;
    let show_capture_midi = w >= 1180.0;
    let show_loop_metro = w >= 820.0;
    let (key_w, play_w, pos_w, bpm_w) = if w >= 1760. {
        (48., 62., 124., 204.)
    } else if w >= 1520. {
        (46., 56., 112., 180.)
    } else if w >= 1280. {
        (42., 54., 106., 172.)
    } else if w >= 1100. {
        (40., 50., 100., 150.)
    } else {
        (36., 44., 90., 124.)
    };
    let key_h = (rect.height - 16.).clamp(28., 40.);
    let loop_w = 64.;
    let gap_c = if compact_center { 5.0 } else { 8.0 };
    let transport_w = (if show_rewind { 26. } else { 0. })
        + 2. * key_w
        + play_w
        + 8.
        + if show_capture_midi { 28. } else { 0. };
    let lcd_w = pos_w + 1.0 + bpm_w;
    let loop_metro_w = if show_loop_metro {
        gap_c + loop_w + 4.0 + 24.0
    } else {
        0.0
    };
    let zone_b_w = transport_w + gap_c + lcd_w + loop_metro_w + auto_width;

    let history_width = if w >= 1000. { 52. } else { 0. };
    let left_tools_w = history_width + 24.;
    let save_area_w = 16.;
    let title_gap_after = if compact_center { 2. } else { 6. };
    let min_title_w = if w >= 1280. { 136. } else { 48. };
    let min_bx = lx + min_title_w + save_area_w + title_gap_after + left_tools_w + outer_gap;
    let max_bx = (right_min - zone_b_w - outer_gap).max(lx);
    let mut bx = (rect.center().x - zone_b_w * 0.5).clamp(min_bx.min(max_bx), max_bx);
    let utilities_x = bx + transport_w + gap_c + lcd_w + gap_c;
    let auto_x = if stacked_tools {
        utilities_x
    } else {
        utilities_x + loop_w + 28. + auto_gap
    };
    let auto_y = if stacked_tools { cy + 1. } else { y_btn };
    let automation = Rect::new(auto_x, auto_y, 24., btn_h);
    let auto_mode = Rect::new(
        automation.right(),
        auto_y,
        if stacked_tools { 68. } else { 52. },
        btn_h,
    );
    let groove = if show_groove {
        Rect::new(auto_mode.right() + 4., y_btn, 76., btn_h)
    } else {
        Rect::ZERO
    };

    let tools_limit = bx - outer_gap;
    let title_w = (tools_limit - lx - left_tools_w - save_area_w - title_gap_after).clamp(0., 188.);
    let title = Rect::new(lx, cy - 21., title_w, 23.);
    let save_dot = Point::new(title.x + 3., cy + 10.5);
    let save_text = Rect::new(lx, cy + 2., title_w + 8., 17.);
    let tool_x = title.right() + save_area_w + title_gap_after;
    let (undo, redo) = if history_width > 0. {
        (
            Rect::new(tool_x, y_btn, 24., btn_h),
            Rect::new(tool_x + 26., y_btn, 24., btn_h),
        )
    } else {
        (Rect::ZERO, Rect::ZERO)
    };
    let save = Rect::new(tool_x + history_width, y_btn, 24., btn_h);
    let ax = save.right();
    let mut pinned_slots = [Rect::ZERO; MAX_TOPBAR_PINNED];
    let mut pinned_count = 0usize;
    let pin_cap = requested_pins.min(MAX_TOPBAR_PINNED);
    if pin_cap > 0 && ax + 8.0 + 24.0 <= tools_limit + 0.01 {
        let mut px = ax + 8.0;
        for slot in pinned_slots.iter_mut().take(pin_cap) {
            if px + 24.0 <= tools_limit + 0.01 {
                *slot = Rect::new(px, y_btn, 24.0, btn_h);
                px = slot.right() + 3.0;
                pinned_count += 1;
            } else {
                break;
            }
        }
    }

    let capture_midi = if show_capture_midi {
        let r = Rect::new(bx, y_btn, 24., btn_h);
        bx = r.right() + 4.;
        r
    } else {
        Rect::ZERO
    };
    let rewind = if show_rewind {
        let r = Rect::new(bx, y_btn, 24.0, btn_h);
        bx = r.right() + 2.0;
        r
    } else {
        Rect::ZERO
    };
    let key_y = cy - key_h * 0.5;
    let stop = Rect::new(bx, key_y, key_w, key_h);
    let play = Rect::new(stop.right() + 4., key_y, play_w, key_h);
    let record = Rect::new(play.right() + 4., key_y, key_w, key_h);
    bx = record.right();
    bx += gap_c;

    let lcd_well = if bx + lcd_w <= right_min + 0.01 {
        Rect::new(bx, y_well, lcd_w, well_h)
    } else {
        Rect::ZERO
    };
    let pos_field = if !lcd_well.is_empty() {
        Rect::new(lcd_well.x, lcd_well.y, pos_w, lcd_well.height)
    } else {
        Rect::ZERO
    };
    let bpm_field = if !lcd_well.is_empty() {
        Rect::new(pos_field.right() + 1.0, lcd_well.y, bpm_w, lcd_well.height)
    } else {
        Rect::ZERO
    };
    bx = lcd_well.right() + gap_c;

    let (loop_pill, metronome) = if show_loop_metro && !lcd_well.is_empty() {
        let row_y = if stacked_tools {
            cy - 1. - btn_h
        } else {
            y_btn
        };
        let lp = Rect::new(bx, row_y, loop_w, btn_h);
        bx = lp.right() + 4.0;
        let mt = Rect::new(bx, row_y, 24.0, btn_h);
        (lp, mt)
    } else {
        (Rect::ZERO, Rect::ZERO)
    };

    TopBarLayout {
        bar: rect,
        menu,
        brand,
        title,
        save_dot,
        save_text,
        undo,
        redo,
        save,
        panel_buttons,
        launcher_in_left_slot: false,
        pinned_slots,
        pinned_count,
        rewind,
        stop,
        play,
        record,
        capture_midi,
        lcd_well,
        pos_field,
        bpm_field,
        loop_pill,
        metronome,
        automation,
        auto_mode,
        groove,
        freeze_track: Rect::ZERO,
        actions_btn,
        assistant_btn,
        command_bar_btn,
        settings,
        preset_btn,
        theme_menu_btn,
        win_min,
        win_max,
        win_close,
    }
}

pub fn register_topbar_hits(layout: &TopBarLayout, hits: &mut HitStack) {
    let add_btn = |hits: &mut HitStack, id: WidgetId, r: Rect| {
        if !r.is_empty() {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
    };
    add_btn(hits, ID_MENU, layout.menu);
    add_btn(
        hits,
        ID_PROJECT,
        Rect::new(
            layout.title.x,
            layout.title.y,
            layout.save_text.width,
            layout.save_text.bottom() - layout.title.y,
        ),
    );
    add_btn(hits, ID_UNDO, layout.undo);
    add_btn(hits, ID_REDO, layout.redo);
    add_btn(hits, ID_SAVE, layout.save);
    for (idx, r) in layout
        .pinned_slots
        .iter()
        .take(layout.pinned_count)
        .enumerate()
    {
        add_btn(hits, ID_TOPBAR_PINNED_BASE.child(idx as u64), *r);
    }
    add_btn(hits, ID_CAPTURE_MIDI, layout.capture_midi);
    add_btn(hits, ID_REWIND, layout.rewind);
    add_btn(hits, ID_STOP, layout.stop);
    add_btn(hits, ID_PLAY, layout.play);
    add_btn(hits, ID_RECORD, layout.record);
    if !layout.pos_field.is_empty() {
        hits.add(
            HitRegion::new(
                ID_POS_FIELD,
                layout.pos_field,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
    }
    if !layout.bpm_field.is_empty() {
        hits.add(
            HitRegion::new(
                ID_BPM_FIELD,
                layout.tempo_and_meter().0,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
    }
    add_btn(hits, ID_LOOP, layout.loop_pill);
    add_btn(hits, ID_METRONOME, layout.metronome);
    add_btn(hits, ID_AUTOMATION, layout.automation);
    add_btn(hits, ID_AUTO_MODE, layout.auto_mode);
    if !layout.groove.is_empty() {
        hits.add(
            HitRegion::new(
                ID_GROOVE,
                layout.groove,
                Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
    }
    for (id, rect) in [ID_TOGGLE_LEFT, ID_TOGGLE_BOTTOM, ID_TOGGLE_RIGHT]
        .into_iter()
        .zip(layout.panel_buttons)
    {
        add_btn(hits, id, rect);
    }
    if !layout.preset_btn.is_empty() {
        let preset_cycle_rect = Rect::new(
            layout.preset_btn.x,
            layout.preset_btn.y,
            (layout.preset_btn.width - layout.theme_menu_btn.width).max(1.0),
            layout.preset_btn.height,
        );
        add_btn(hits, ID_LAYOUT_PRESET, preset_cycle_rect);
    }
    add_btn(hits, ID_THEME_MENU_BTN, layout.theme_menu_btn);
    add_btn(hits, ID_TOPBAR_ACTIONS, layout.actions_btn);
    add_btn(hits, ID_ASSISTANT, layout.assistant_btn);
    add_btn(hits, ID_TOPBAR_COMMAND_BAR, layout.command_bar_btn);
    add_btn(hits, ID_SETTINGS, layout.settings);
    add_btn(hits, ID_WIN_MIN, layout.win_min);
    add_btn(hits, ID_WIN_MAX, layout.win_max);
    add_btn(hits, ID_WIN_CLOSE, layout.win_close);
}

fn srgb_relative_luminance(c: Color) -> f32 {
    let lin = |u: f32| {
        if u <= 0.03928 {
            u / 12.92
        } else {
            ((u + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

fn capsule_wcag_contrast(a: Color, b: Color) -> f32 {
    let la = srgb_relative_luminance(a);
    let lb = srgb_relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Derives theme-palette-driven transport readout capsule colours (D45) with WCAG AA (>= 4.5:1)
/// text contrast guaranteed across built-in themes and custom JSON theme packs.
pub fn transport_capsule_colors(pal: &Palette) -> (Color, Color, Color, Color, Color) {
    let bg = pal.sheet.mix(pal.raised, 0.52);
    let border = pal.line.mix(pal.line_strong, 0.18);
    let dark_fallback = Color::rgb(0x14, 0x18, 0x1E);
    let light_fallback = Color::rgb(0xF6, 0xF8, 0xFB);
    let ink = if capsule_wcag_contrast(pal.ink, bg) >= 4.5 {
        pal.ink
    } else if capsule_wcag_contrast(dark_fallback, bg) >= capsule_wcag_contrast(light_fallback, bg)
    {
        dark_fallback
    } else {
        light_fallback
    };
    let mut sub = pal.sub;
    if capsule_wcag_contrast(sub, bg) < 4.5 {
        for step in 1..=10 {
            let t = step as f32 * 0.1;
            let candidate = pal.sub.mix(ink, t);
            if capsule_wcag_contrast(candidate, bg) >= 4.5 {
                sub = candidate;
                break;
            }
            sub = candidate;
        }
    }
    let div = pal.line_strong.with_alpha(0.55);
    (bg, border, ink, sub, div)
}

pub fn paint_topbar(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &TopBarLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    let mode = TopBarAutoMode::from_vm(vm);
    paint_topbar_with_auto_mode(ctx, rect, layout, vm, ws, input, mode);
}

pub fn paint_topbar_with_auto_mode(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &TopBarLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    auto_mode: TopBarAutoMode,
) {
    let pal = ctx.palette;
    if (ctx.craft.topbar_needs_backing || pal.topbar_needs_contrast_backing()) && !rect.is_empty() {
        let bar_r = Rect::new(
            rect.x + 4.0,
            rect.y + 4.0,
            (rect.width - 8.0).max(0.0),
            (rect.height - 4.0).max(0.0),
        );
        draw_sheet(
            bar_r,
            radius::FLOAT,
            Some(pal.sheet),
            pal,
            ctx.craft,
            ctx.cmds,
        );
    }

    draw_pill_button(
        ctx,
        layout.menu,
        None,
        Some(Icon::Hamburger),
        PillVariant::Ghost,
        WidgetState::from_input(ID_MENU, input),
    );
    if !layout.brand.is_empty() {
        let brand_style = type_scale::LABEL_13.with_weight(700).with_size(19.0);
        ctx.text.draw_label(
            "purloom",
            &brand_style,
            layout.brand,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }

    if !layout.title.is_empty() {
        let state = WidgetState::from_input(ID_PROJECT, input);
        if state.hovered || state.focused || state.pressed {
            ctx.cmds.push(Command::RoundedRect {
                rect: Rect::new(
                    layout.title.x - 3.,
                    layout.title.y - 1.,
                    layout.save_text.width + 6.,
                    layout.save_text.bottom() - layout.title.y + 2.,
                ),
                radii: [6.; 4],
                fill: pal.raised.with_alpha(0.7),
                border_width: 1.,
                border_color: if state.focused {
                    pal.select
                } else {
                    pal.line_strong
                },
            });
        }
        ctx.text.draw_label(
            &vm.project_title,
            &type_scale::LABEL_13.with_size(14.).with_weight(600),
            layout.title,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let status = layout.save_text;
        ctx.cmds.push(Command::Circle {
            center: layout.save_dot,
            radius: 3.,
            color: if vm.is_dirty { pal.playhead } else { pal.run },
        });
        ctx.text.draw_label(
            &vm.save_status,
            &type_scale::LABEL_12,
            Rect::new(
                status.x + 12.,
                status.y,
                (status.width - 12.).max(0.),
                status.height,
            ),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }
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
    if layout.pinned_count > 0 {
        let top_pins = topbar_pinned_actions(ws);
        for (idx, r) in layout
            .pinned_slots
            .iter()
            .take(layout.pinned_count)
            .enumerate()
        {
            let Some(&action_id) = top_pins.get(idx) else {
                break;
            };
            let (icon, active) = pinned_action_icon_and_active(action_id, vm, ws);
            draw_pill_button(
                ctx,
                *r,
                None,
                Some(icon),
                if active {
                    PillVariant::Neutral
                } else {
                    PillVariant::Ghost
                },
                WidgetState::from_input(ID_TOPBAR_PINNED_BASE.child(idx as u64), input)
                    .active(active),
            );
        }
    }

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
    draw_pill_button(
        ctx,
        layout.capture_midi,
        None,
        Some(Icon::TrackMidi),
        PillVariant::Ghost,
        WidgetState::from_input(ID_CAPTURE_MIDI, input),
    );

    if !layout.lcd_well.is_empty() {
        let capsule_r = 12.0;
        let (capsule_bg, capsule_border, capsule_ink, capsule_sub, capsule_div) =
            transport_capsule_colors(pal);
        ctx.cmds.push(Command::Shadow {
            rect: layout.lcd_well,
            radius: capsule_r,
            blur: 4.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: pal.shade_2,
        });
        ctx.cmds.push(Command::RoundedRect {
            rect: layout.lcd_well,
            radii: [capsule_r; 4],
            fill: capsule_bg,
            border_width: 1.0,
            border_color: capsule_border,
        });
        ctx.cmds.push(Command::InnerShadow {
            rect: layout.lcd_well,
            radius: capsule_r,
            blur: 4.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: pal.shade,
        });
        ctx.cmds.push(Command::InnerShadow {
            rect: layout.lcd_well,
            radius: capsule_r,
            blur: 0.0,
            spread: 0.0,
            offset: Point::new(0.0, -1.0),
            color: pal.light.with_alpha(0.45),
        });

        let pos_text = vm.format_playhead_bar_beat();
        let timecode = vm.timecode_at(vm.playhead_tick);
        let actual_bpm = vm.playhead_bpm();
        let base_edit = input.is_pressed(ID_BPM_FIELD) && vm.tempo_clock().is_some();
        let bpm = if base_edit { vm.bpm } else { actual_bpm };
        let (num, den) = vm.measure_at(vm.playhead_tick).signature;
        let meter = format!("{num}/{den}");
        let extra = if base_edit {
            "起始速度"
        } else if actual_bpm != vm.bpm {
            "变速"
        } else {
            vm.key_signature.trim()
        };
        let (tempo, signature) = layout.tempo_and_meter();
        let primary = if rect.width >= 1280. { 20. } else { 17. };
        for (field, main, caption) in [
            (layout.pos_field, pos_text, timecode),
            (
                tempo,
                format!("{bpm:.2}"),
                if base_edit || actual_bpm != vm.bpm {
                    format!("BPM · {extra}")
                } else {
                    "BPM".to_owned()
                },
            ),
            (
                signature,
                meter,
                if extra.is_empty() || base_edit || actual_bpm != vm.bpm {
                    "拍号".to_owned()
                } else {
                    extra.to_owned()
                },
            ),
        ] {
            if field.x > layout.lcd_well.x {
                ctx.cmds.push(Command::Line {
                    from: Point::new(field.x - 0.5, field.y + 8.),
                    to: Point::new(field.x - 0.5, field.bottom() - 8.),
                    width: 1.,
                    color: capsule_div,
                });
            }
            let x = field.x + 4.;
            let width = (field.width - 8.).max(0.);
            let upper = Rect::new(x, field.center().y - 21., width, 25.);
            let lower = Rect::new(x, field.center().y + 4., width, 16.);
            let mut value = type_scale::TRANSPORT_LCD_17
                .with_weight(600)
                .with_size(primary);
            while value.size > 11. && ctx.text.measure(&main, &value).0 > width {
                value.size -= 1.;
            }
            let mut label = type_scale::LABEL_12;
            while label.size > 10. && ctx.text.measure(&caption, &label).0 > width {
                label.size -= 1.;
            }
            ctx.text.draw_label(
                &main,
                &value,
                upper,
                TextAlign::Center,
                capsule_ink,
                ctx.cmds,
            );
            ctx.text.draw_label(
                &caption,
                &label,
                lower,
                TextAlign::Center,
                capsule_sub,
                ctx.cmds,
            );
        }
    }

    let region = vm.loop_end_tick > vm.loop_start_tick;
    let a = vm.measure_at(vm.loop_start_tick);
    let b = vm.measure_at(vm.loop_end_tick);
    let label = if region && a.start == vm.loop_start_tick && b.start == vm.loop_end_tick {
        format!("{}–{}", a.index + 1, b.index + 1)
    } else {
        "循环".to_owned()
    };
    let loop_label = [label.as_str(), "循环"].into_iter().find(|&s| {
        purloom_widgets::pill_ideal_width(ctx.text, Some(s), true, layout.loop_pill.height)
            <= layout.loop_pill.width
    });
    draw_pill_button(
        ctx,
        layout.loop_pill,
        loop_label,
        Some(Icon::Loop),
        if vm.loop_enabled {
            PillVariant::Tinted(pal.playhead)
        } else {
            PillVariant::Neutral
        },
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

    let auto_armed = vm.automation_arm || auto_mode != TopBarAutoMode::Read;
    draw_pill_button(
        ctx,
        layout.automation,
        None,
        Some(Icon::Automation),
        if auto_armed {
            PillVariant::Tinted(pal.record)
        } else {
            PillVariant::Ghost
        },
        WidgetState::from_input(ID_AUTOMATION, input).active(auto_armed),
    );
    let mode_variant = match auto_mode {
        TopBarAutoMode::Read => PillVariant::Ghost,
        TopBarAutoMode::Touch => PillVariant::Tinted(pal.playhead),
        TopBarAutoMode::Latch => PillVariant::Neutral,
        TopBarAutoMode::Write => PillVariant::Tinted(pal.record),
    };
    draw_pill_button(
        ctx,
        layout.auto_mode,
        Some(auto_mode.label()),
        None,
        mode_variant,
        WidgetState::from_input(ID_AUTO_MODE, input).active(auto_mode != TopBarAutoMode::Read),
    );
    let groove_label = format!("律动 {}%", vm.groove_pct);
    draw_pill_button(
        ctx,
        layout.groove,
        Some(&groove_label),
        None,
        if vm.groove_pct > 0 {
            PillVariant::Neutral
        } else {
            PillVariant::Ghost
        },
        WidgetState::from_input(ID_GROOVE, input).active(vm.groove_pct > 0),
    );

    for ((id, icon, active), rect) in [
        (
            ID_TOGGLE_LEFT,
            Icon::PanelLeft,
            ws.left_open && !layout.launcher_in_left_slot,
        ),
        (ID_TOGGLE_BOTTOM, Icon::PanelBottom, ws.bottom_open),
        (ID_TOGGLE_RIGHT, Icon::PanelRight, ws.right_open),
    ]
    .into_iter()
    .zip(layout.panel_buttons)
    {
        draw_pill_button(
            ctx,
            rect,
            None,
            Some(icon),
            PillVariant::Ghost,
            WidgetState::from_input(id, input).active(active),
        );
    }
    let theme_lbl = format!("{} ⌄", ws.active_theme_name());
    let theme_state = WidgetState::from_input(ID_LAYOUT_PRESET, input);
    let theme_hovered = theme_state.hovered || input.hovered() == Some(ID_THEME_MENU_BTN);
    let theme_pressed = theme_state.pressed || input.is_pressed(ID_THEME_MENU_BTN);
    draw_pill_button(
        ctx,
        layout.preset_btn,
        Some(&theme_lbl),
        None,
        PillVariant::Ghost,
        theme_state.hovered(theme_hovered).pressed(theme_pressed),
    );
    draw_pill_button(
        ctx,
        layout.actions_btn,
        None,
        Some(Icon::Grid),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOPBAR_ACTIONS, input),
    );
    draw_pill_button(
        ctx,
        layout.assistant_btn,
        Some(if layout.assistant_btn.width >= 60. {
            "AI 助手"
        } else {
            "AI"
        }),
        None,
        PillVariant::Ghost,
        WidgetState::from_input(ID_ASSISTANT, input)
            .active(ws.right_open && ws.right_tab == purloom_ui_core::RightTab::Assistant),
    );
    draw_pill_button(
        ctx,
        layout.command_bar_btn,
        if layout.command_bar_btn.width >= 120. {
            Some(if cfg!(target_os = "macos") {
                "命令   ⌘K"
            } else {
                "命令   Ctrl+K"
            })
        } else {
            (layout.command_bar_btn.width >= 60.).then_some("命令")
        },
        Some(Icon::Search),
        PillVariant::Ghost,
        WidgetState::from_input(ID_TOPBAR_COMMAND_BAR, input),
    );
    draw_pill_button(
        ctx,
        layout.settings,
        None,
        Some(Icon::Gear),
        PillVariant::Ghost,
        WidgetState::from_input(ID_SETTINGS, input),
    );

    let div_x = layout.win_min.x - 5.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, layout.bar.y + 13.0),
        to: Point::new(div_x, layout.bar.bottom() - 13.0),
        width: 1.0,
        color: pal.line,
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

fn pinned_action_icon_and_active(
    action_id: &str,
    vm: &StudioViewModel,
    ws: &Workspace,
) -> (Icon, bool) {
    match action_id {
        "select" => (
            Icon::Pointer,
            vm.edit_tool == crate::snapshot::EditTool::Pointer,
        ),
        "range" => (
            Icon::Range,
            vm.edit_tool == crate::snapshot::EditTool::Range,
        ),
        "draw" => (Icon::Draw, vm.edit_tool == crate::snapshot::EditTool::Draw),
        "slice" => (
            Icon::Slice,
            vm.edit_tool == crate::snapshot::EditTool::Slice,
        ),
        "snap" => (Icon::Link, vm.arr_snap_enabled),
        "undo" => (Icon::Undo, false),
        "redo" => (Icon::Redo, false),
        "split" => (Icon::Split, false),
        "duplicate" => (Icon::Duplicate, false),
        "consolidate" => (Icon::Consolidate, false),
        "quantize" => (Icon::Quantize, false),
        "bounce" => (Icon::Bounce, false),
        "freeze" => (Icon::Layers, is_selected_track_frozen(vm)),
        "capture_midi" => (Icon::TrackMidi, false),
        "metronome" => (Icon::Metronome, vm.metronome),
        "loop" => (Icon::Loop, vm.loop_enabled),
        "mixer" => (
            Icon::PanelBottom,
            ws.bottom_open && ws.bottom_tab == purloom_ui_core::BottomTab::Mixer,
        ),
        "launcher" => (Icon::Grid, false),
        "browser" => (Icon::Folder, ws.right_open),
        "theme" => (Icon::Synth, ws.theme.is_dark()),
        "settings" => (Icon::Gear, false),
        _ => (Icon::Grid, false),
    }
}

#[cfg(test)]
mod tests {
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    use super::*;

    #[test]
    fn master_levels_change_the_footer_not_the_transport() {
        use crate::footer::{layout_footer, paint_footer, FOOTER_H};
        let ws = Workspace::default();
        let input = InputState::new();
        let mut te = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        for width in [960., 1280., 1920.] {
            let mut vm = crate::snapshot::test_fixture_vm();
            let top = Rect::new(0., 0., width, TOPBAR_H);
            let bottom = Rect::new(0., 660., width, FOOTER_H);
            let mut render = |vm: &StudioViewModel| {
                let mut cmds = Vec::new();
                let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut te, &mut cmds);
                paint_topbar(&mut ctx, top, &layout_topbar(top), vm, &ws, &input);
                let split = ctx.cmds.len();
                paint_footer(
                    &mut ctx,
                    bottom,
                    &layout_footer(bottom, false),
                    vm,
                    &ws,
                    &input,
                );
                let footer = cmds.split_off(split);
                (cmds, footer)
            };
            vm.master_peak_hold_l = 0.;
            vm.master_peak_hold_r = 0.;
            vm.master_clip_l = false;
            let (idle_top, idle_footer) = render(&vm);
            vm.master_peak_hold_l = 0.95;
            vm.master_peak_hold_r = 0.35;
            vm.master_clip_l = true;
            let (active_top, active_footer) = render(&vm);
            assert!(idle_top == active_top, "top bar reacts to peaks at {width}");
            assert!(
                idle_footer != active_footer,
                "missing output meter in footer at {width}"
            );
        }
    }

    #[test]
    fn changing_a_single_digit_loop_keeps_both_bar_numbers_on_a_small_screen() {
        let l = layout_topbar(Rect::new(0., 0., 960., TOPBAR_H));
        for mut text in [TextEngine::new(), TextEngine::bundled_only()] {
            for label in ["1–5", "3–5", "5–6", "8–9"] {
                let wanted = purloom_widgets::pill_ideal_width(
                    &mut text,
                    Some(label),
                    true,
                    l.loop_pill.height,
                );
                assert!(
                    l.loop_pill.width >= wanted,
                    "{label} needs {wanted} at {:?}",
                    l.loop_pill
                );
            }
        }
    }

    #[test]
    fn transport_and_automation_form_one_group_on_desktop() {
        for width in [1280., 1440., 1920., 2560.] {
            let l = layout_topbar(Rect::new(0., 0., width, TOPBAR_H));
            let gap = if l.automation.y >= l.metronome.bottom() {
                assert_eq!(l.automation.x, l.loop_pill.x);
                l.automation.y - l.metronome.bottom()
            } else {
                l.automation.x - l.metronome.right()
            };
            assert!(
                (0.0..=18.0).contains(&gap),
                "detached automation: {gap} at {width}"
            );
            assert!(
                l.command_bar_btn.width >= 24.,
                "command search missing at {width}"
            );
        }
    }

    #[test]
    fn topbar_1440_and_1280_layout_has_no_clipping_or_overlap() {
        let mut te = TextEngine::bundled_only();
        let mut te_sys = TextEngine::new();
        for wi in 960..=1920 {
            let width = wi as f32;
            let bar = Rect::new(0.0, 0.0, width, TOPBAR_H);
            let l = layout_topbar(bar);
            assert!((l.bar.height - 60.0).abs() < 0.1);
            assert!(l.bpm_field.width >= 100.0, "bpm_field width at {width}");
            assert!(!l.save.is_empty(), "save vanished at {width}");
            assert!(l.title.width >= 48., "title missing at {width}");

            let left_items = [
                l.menu,
                l.brand,
                l.title,
                l.save_text,
                l.undo,
                l.redo,
                l.save,
            ];
            let center_items = [
                l.capture_midi,
                l.rewind,
                l.stop,
                l.play,
                l.record,
                l.pos_field,
                l.bpm_field,
                l.loop_pill,
                l.metronome,
                l.automation,
                l.auto_mode,
            ];
            let right_items = [
                l.groove,
                l.panel_buttons[0],
                l.panel_buttons[1],
                l.panel_buttons[2],
                l.preset_btn,
                l.actions_btn,
                l.assistant_btn,
                l.command_bar_btn,
                l.settings,
                l.win_min,
                l.win_max,
                l.win_close,
            ];
            let ordered: Vec<Rect> = left_items
                .into_iter()
                .chain(center_items)
                .chain(right_items)
                .filter(|r| !r.is_empty())
                .collect();

            for r in &ordered {
                assert!(
                    r.x >= bar.x && r.right() <= bar.right(),
                    "out of bounds at {width}: {r:?}"
                );
                assert!(
                    r.y >= bar.y && r.bottom() <= bar.bottom(),
                    "vertical bounds at {width}: {r:?}"
                );
            }
            for (idx, a) in ordered.iter().enumerate() {
                for b in &ordered[idx + 1..] {
                    assert!(
                        a.intersect(*b).is_empty(),
                        "overlap at {width}: {a:?} vs {b:?}"
                    );
                }
            }
            let left_max = left_items
                .into_iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.right())
                .fold(bar.x, f32::max);
            let center_min = center_items
                .into_iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.x)
                .fold(bar.right(), f32::min);
            let center_max = center_items
                .into_iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.right())
                .fold(bar.x, f32::max);
            let right_min = right_items
                .into_iter()
                .filter(|r| !r.is_empty())
                .map(|r| r.x)
                .fold(bar.right(), f32::min);
            assert!(
                left_max <= center_min + 0.01,
                "left overlaps center at {width}: {left_max} > {center_min}"
            );
            assert!(
                center_max <= right_min + 0.01,
                "center overlaps right at {width}: {center_max} > {right_min}"
            );

            if !l.groove.is_empty() {
                for groove_lbl in ["律动 25%", "律动 50%", "律动 66%", "律动 100%"] {
                    let shaped = te_sys.shape_line(
                        groove_lbl,
                        &type_scale::LABEL_12,
                        Some(l.groove.width - 12.0),
                    );
                    assert!(
                        !shaped.truncated,
                        "groove truncated '{groove_lbl}' inside width {} at {width}",
                        l.groove.width
                    );
                }
            }

            if [1920, 1440, 1280, 1260, 1200, 1080, 1024, 1020, 960].contains(&wi) {
                let brand_shaped = te.shape_line(
                    "purloom",
                    &type_scale::LABEL_13.with_weight(700).with_size(19.0),
                    Some(l.brand.width),
                );
                assert!(
                    l.brand.is_empty() || !brand_shaped.truncated,
                    "brand truncated at {width}"
                );
                if width >= 1280.0 {
                    let title_shaped = te.shape_line(
                        "Reference Session",
                        &type_scale::TITLE_15,
                        Some(l.title.width),
                    );
                    assert!(!title_shaped.truncated, "title truncated at {width}");
                }
                for mode in [
                    TopBarAutoMode::Read,
                    TopBarAutoMode::Touch,
                    TopBarAutoMode::Latch,
                    TopBarAutoMode::Write,
                ] {
                    let mode_lbl = mode.label();
                    let shaped = te_sys.shape_line(
                        mode_lbl,
                        &type_scale::LABEL_12,
                        Some(l.auto_mode.width - 12.0),
                    );
                    assert!(
                        !shaped.truncated,
                        "auto_mode truncated '{mode_lbl}' at {width}"
                    );
                }
                for theme_lbl in ["Day ⌄", "Night ⌄", "Meadow ⌄", "Tide ⌄"] {
                    let shaped = te.shape_line(
                        theme_lbl,
                        &type_scale::LABEL_12,
                        Some(l.preset_btn.width - 8.0),
                    );
                    assert!(
                        !shaped.truncated,
                        "preset_btn truncated '{theme_lbl}' at {width}"
                    );
                }
            }
        }

        // Long CJK project title + save_text must not bleed or overlap across compact and wide widths
        let mut cjk_vm = crate::snapshot::test_fixture_vm();
        cjk_vm.project_title =
            "这是一个非常长的中文工程名称测试标题用于验证顶部栏不溢出不重叠".to_owned();
        cjk_vm.save_status = "已保存 · v14".to_owned();
        let ws = Workspace::default();
        let input = InputState::new();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        for width in [1440.0_f32, 1280.0, 1024.0, 1020.0, 960.0] {
            let bar = Rect::new(0.0, 0.0, width, TOPBAR_H);
            let l = layout_topbar(bar);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut te, &mut cmds);
            paint_topbar_with_auto_mode(
                &mut ctx,
                bar,
                &l,
                &cjk_vm,
                &ws,
                &input,
                TopBarAutoMode::Read,
            );
            assert!(!cmds.is_empty());
            if !l.title.is_empty() {
                assert!(
                    l.save_dot.y - 3. >= l.title.bottom(),
                    "save_dot overlaps title at {width}"
                );
                assert!(
                    l.save_dot.x + 2.5
                        < if l.undo.is_empty() {
                            l.save.x
                        } else {
                            l.undo.x
                        },
                    "save_dot overlaps undo at {width}"
                );
                if !l.save_text.is_empty() {
                    assert!(
                        l.save_text.y >= l.title.bottom(),
                        "save_text overlaps save_dot at {width}"
                    );
                    assert!(
                        l.save_text.right()
                            <= if l.undo.is_empty() {
                                l.save.x
                            } else {
                                l.undo.x
                            } + 0.01,
                        "save_text overlaps undo at {width}"
                    );
                }
            }
        }
    }

    #[test]
    fn topbar_paints_all_auto_modes_and_hits_across_four_themes() {
        let vm = crate::snapshot::test_fixture_vm();
        let bar = Rect::new(0.0, 0.0, 1440.0, TOPBAR_H);
        let layout = layout_topbar(bar);
        let mut hits = HitStack::new();
        register_topbar_hits(&layout, &mut hits);
        for id in [
            ID_CAPTURE_MIDI,
            ID_METRONOME,
            ID_AUTOMATION,
            ID_AUTO_MODE,
            ID_GROOVE,
            ID_SETTINGS,
        ] {
            assert!(hits.get(id).is_some(), "missing hit region for {id:?}");
        }
        assert!(
            hits.get(ID_FREEZE_TRACK).is_none(),
            "freeze evicted from topbar"
        );

        let mut te = TextEngine::bundled_only();
        let input = InputState::new();
        for theme in ThemeId::ALL {
            let ws = Workspace {
                theme,
                ..Workspace::default()
            };
            let craft = ThemeCraft::for_theme(theme);
            for mode in [
                TopBarAutoMode::Read,
                TopBarAutoMode::Touch,
                TopBarAutoMode::Latch,
                TopBarAutoMode::Write,
            ] {
                let mut cmds = Vec::new();
                let mut ctx = PaintCtx::new(theme, &craft, &mut te, &mut cmds);
                paint_topbar_with_auto_mode(&mut ctx, bar, &layout, &vm, &ws, &input, mode);
                assert!(!cmds.is_empty());
            }
        }
    }

    #[test]
    fn topbar_emits_sheet_backing_when_ink_to_desk_contrast_is_low() {
        let vm = crate::snapshot::test_fixture_vm();
        let bar = Rect::new(0.0, 0.0, 1440.0, TOPBAR_H);
        let layout = layout_topbar(bar);
        let mut te = TextEngine::bundled_only();
        let ws = Workspace::default();
        let input = InputState::new();

        // Even if craft.topbar_needs_backing is false, Tide palette's dark desk (#092734) vs dark ink (#12232A)
        // must still emit the pal.sheet backing in defense-in-depth.
        let mut craft = ThemeCraft::for_theme(ThemeId::Day);
        craft.topbar_needs_backing = false;
        let tide_pal = ThemeId::Tide.palette();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::with_palette(ThemeId::Tide, tide_pal, &craft, &mut te, &mut cmds);
        paint_topbar_with_auto_mode(
            &mut ctx,
            bar,
            &layout,
            &vm,
            &ws,
            &input,
            TopBarAutoMode::Read,
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                Command::RoundedRect { rect, fill, .. }
                    if (rect.width - (bar.width - 8.0)).abs() < 0.01 && *fill == tide_pal.sheet
            )),
            "low ink-on-desk contrast must trigger topbar sheet backing"
        );

        // Built-in Day has high ink-on-desk contrast and must NOT emit extra backing.
        let day_pal = ThemeId::Day.palette();
        let mut day_cmds = Vec::new();
        let mut day_ctx =
            PaintCtx::with_palette(ThemeId::Day, day_pal, &craft, &mut te, &mut day_cmds);
        paint_topbar_with_auto_mode(
            &mut day_ctx,
            bar,
            &layout,
            &vm,
            &ws,
            &input,
            TopBarAutoMode::Read,
        );
        assert!(
            !day_cmds.iter().any(|c| matches!(
                c,
                Command::RoundedRect { rect, fill, .. }
                    if (rect.width - (bar.width - 8.0)).abs() < 0.01 && *fill == day_pal.sheet
            )),
            "high-contrast Day desk must not emit extra topbar backing"
        );
    }

    #[test]
    fn transport_capsule_is_theme_palette_driven_with_wcag_aa_contrast() {
        let mut bgs = Vec::new();
        for theme in ThemeId::ALL {
            let pal = theme.palette();
            let (bg, _border, ink, sub, _div) = transport_capsule_colors(pal);
            let ink_cr = capsule_wcag_contrast(ink, bg);
            let sub_cr = capsule_wcag_contrast(sub, bg);
            assert!(
                ink_cr >= 4.5,
                "{theme:?} transport capsule ink contrast {ink_cr:.2}:1 < 4.5:1"
            );
            assert!(
                sub_cr >= 4.5,
                "{theme:?} transport capsule sub contrast {sub_cr:.2}:1 < 4.5:1"
            );
            bgs.push(bg);
        }
        assert_ne!(
            bgs[0], bgs[1],
            "Day and Night transport capsules must differ"
        );
        assert_ne!(
            bgs[0], bgs[2],
            "Day and Meadow transport capsules must differ"
        );
        assert_ne!(
            bgs[0], bgs[3],
            "Day and Tide transport capsules must differ"
        );
    }
}
