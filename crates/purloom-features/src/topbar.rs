//! 48px single-row desk Top Bar built directly over the workspace desk:
//! - Left: Menu, Purloom mark, project title + save status, undo/redo/save, export
//! - Center: Transport, recessed 32px `I1Well` LCD readout, loop pill, metronome, automation and groove
//! - Right: Theme, workspace actions, command search, settings and window controls

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, space, type_scale, CursorIcon, HitRegion, HitStack, InputState, Palette, Sense,
    TextAlign, WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_pill_button, draw_sheet, draw_transport_button, Icon, PaintCtx, PillVariant,
    TransportKind, WidgetState,
};

use crate::snapshot::StudioViewModel;

pub const TOPBAR_H: f32 = space::TOPBAR_H;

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
    pub export: Rect,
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

pub fn layout_topbar(rect: Rect) -> TopBarLayout {
    layout_topbar_with_pins(rect, 0)
}

pub fn layout_topbar_with_pins(rect: Rect, requested_pins: usize) -> TopBarLayout {
    let cy = rect.center().y;
    let btn_h = 26.0_f32.min(rect.height - 10.0).max(20.0);
    let y_btn = cy - btn_h * 0.5;
    let well_h = 34.0_f32.min(rect.height - 8.0).max(24.0);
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
        let command_w = if w >= 1600.0 {
            128.0
        } else if w >= 1500.0 {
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
        let width = if w >= 1440.0 { 64.0 } else { 28.0 };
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

    let right_min = rx;
    let show_groove = w >= 1380.0;
    let show_auto_mode = w >= 760.0;
    let show_automation = w >= 720.0;
    let auto_gap = if compact_center { 6.0 } else { 10.0 };
    let auto_width = if show_automation {
        auto_gap + 24.0
    } else {
        0.0
    } + if show_auto_mode { 52.0 } else { 0.0 }
        + if show_groove { 80.0 } else { 0.0 };

    let mut lx = rect.x + 8.0;
    let menu = Rect::new(lx, y_btn, 24.0, btn_h);
    lx = menu.right() + 4.0;
    let brand_w = if w >= 420.0 { 64.0 } else { 0.0 };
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
    let pos_w = if w >= 1320.0 {
        104.0
    } else if compact_center {
        84.0
    } else {
        92.0
    };
    let bpm_w = if w >= 1320.0 {
        132.0
    } else if compact_center {
        100.0
    } else {
        106.0
    };
    let loop_w = if w < 960. { 56.0 } else { 64.0 };
    let gap_c = if compact_center { 5.0 } else { 8.0 };

    let transport_w = (if show_rewind { 24.0 + 2.0 } else { 0.0 })
        + 24.0
        + 3.0
        + 34.0
        + 3.0
        + 24.0
        + (if show_capture_midi { 4.0 + 24.0 } else { 0.0 });
    let lcd_w = pos_w + 1.0 + bpm_w;
    let loop_metro_w = if show_loop_metro {
        gap_c + loop_w + 4.0 + 24.0
    } else {
        0.0
    };
    let zone_b_w = transport_w + gap_c + lcd_w + loop_metro_w + auto_width;

    let show_save_text = w >= 1560.0;
    let show_title = w >= 1040.0;
    let export_w = if compact_center { 24.0 } else { 58.0 };
    let show_history_tools = w >= 660.0;
    let show_save_export = w >= 600.0;
    let left_tools_w = if show_history_tools && show_save_export {
        24.0 + 2.0 + 24.0 + 2.0 + 24.0 + 4.0 + export_w
    } else if show_save_export {
        24.0 + 4.0 + export_w
    } else {
        0.0
    };
    let save_area_w = if show_save_text {
        76.0
    } else if show_title {
        16.0
    } else {
        10.0
    };
    let title_gap_after = if show_title { 6.0 } else { 2.0 };
    let min_title_w = if w >= 1280.0 {
        136.0
    } else if show_title {
        48.0
    } else {
        0.0
    };
    let tools_outer = if left_tools_w > 0.0 { outer_gap } else { 0.0 };
    let min_bx = lx + min_title_w + save_area_w + title_gap_after + left_tools_w + tools_outer;
    let max_bx = (right_min - zone_b_w - outer_gap).max(lx);
    let mut bx = (rect.center().x - zone_b_w * 0.5).clamp(min_bx.min(max_bx), max_bx);
    let auto_x = bx + zone_b_w - auto_width + auto_gap;
    let automation = if show_automation {
        Rect::new(auto_x, y_btn, 24.0, btn_h)
    } else {
        Rect::ZERO
    };
    let auto_mode = if show_auto_mode {
        Rect::new(automation.right(), y_btn, 52.0, btn_h)
    } else {
        Rect::ZERO
    };
    let groove = if show_groove {
        Rect::new(auto_mode.right() + 4.0, y_btn, 76.0, btn_h)
    } else {
        Rect::ZERO
    };

    let title_avail = (bx - tools_outer - lx).max(0.0);
    let title_w = if show_title {
        (title_avail - left_tools_w - save_area_w - title_gap_after).clamp(min_title_w, 188.0)
    } else {
        0.0
    };
    let title = if title_w > 0.0 {
        Rect::new(lx, rect.y, title_w, rect.height)
    } else {
        Rect::ZERO
    };
    let title_right = if title_w > 0.0 { title.right() } else { lx };
    let save_dot = Point::new(title_right + if show_title { 8.0 } else { 3.0 }, cy);
    let save_text = if show_save_text && title_w > 0.0 {
        Rect::new(title_right + 14.0, rect.y, save_area_w - 16.0, rect.height)
    } else {
        Rect::ZERO
    };

    let mut ax = title_right + save_area_w + title_gap_after;
    let tools_limit = bx - tools_outer;
    let (undo, redo) = if show_history_tools && ax + 50.0 <= tools_limit + 0.01 {
        let u = Rect::new(ax, y_btn, 24.0, btn_h);
        ax = u.right() + 2.0;
        let r = Rect::new(ax, y_btn, 24.0, btn_h);
        ax = r.right() + 2.0;
        (u, r)
    } else {
        (Rect::ZERO, Rect::ZERO)
    };
    let (save, export) = if show_save_export && ax + 24.0 + 4.0 + export_w <= tools_limit + 0.01 {
        let s = Rect::new(ax, y_btn, 24.0, btn_h);
        ax = s.right() + 4.0;
        let e = Rect::new(ax, y_btn, export_w, btn_h);
        ax = e.right();
        (s, e)
    } else {
        (Rect::ZERO, Rect::ZERO)
    };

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

    let rewind = if show_rewind {
        let r = Rect::new(bx, y_btn, 24.0, btn_h);
        bx = r.right() + 2.0;
        r
    } else {
        Rect::ZERO
    };
    let stop = Rect::new(bx, y_btn, 24.0, btn_h);
    bx = stop.right() + 3.0;
    let play = Rect::new(bx, cy - 14.0, 34.0, 28.0);
    bx = play.right() + 3.0;
    let record = Rect::new(bx, y_btn, 24.0, btn_h);
    bx = record.right();
    let capture_midi = if show_capture_midi {
        let r = Rect::new(bx + 4.0, y_btn, 24.0, btn_h);
        bx = r.right();
        r
    } else {
        Rect::ZERO
    };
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
        let lp = Rect::new(bx, y_btn, loop_w, btn_h);
        bx = lp.right() + 4.0;
        let mt = Rect::new(bx, y_btn, 24.0, btn_h);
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
        export,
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
    add_btn(hits, ID_UNDO, layout.undo);
    add_btn(hits, ID_REDO, layout.redo);
    add_btn(hits, ID_SAVE, layout.save);
    add_btn(hits, ID_EXPORT, layout.export);
    for (idx, r) in layout
        .pinned_slots
        .iter()
        .take(layout.pinned_count)
        .enumerate()
    {
        add_btn(hits, ID_TOPBAR_PINNED_BASE.child(idx as u64), *r);
    }
    add_btn(hits, ID_REWIND, layout.rewind);
    add_btn(hits, ID_STOP, layout.stop);
    add_btn(hits, ID_PLAY, layout.play);
    add_btn(hits, ID_RECORD, layout.record);
    add_btn(hits, ID_CAPTURE_MIDI, layout.capture_midi);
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
                layout.bpm_field,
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
    add_btn(hits, ID_TOPBAR_ACTIONS, layout.actions_btn);
    add_btn(hits, ID_ASSISTANT, layout.assistant_btn);
    add_btn(hits, ID_TOPBAR_COMMAND_BAR, layout.command_bar_btn);
    add_btn(hits, ID_SETTINGS, layout.settings);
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
    let bg = pal.well.mix(pal.canvas, 0.22);
    let border = pal.line_strong.mix(pal.line, 0.30);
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

    // Left: Menu + Brand + Project title + Save status + Undo/Redo/Save/Export
    draw_pill_button(
        ctx,
        layout.menu,
        None,
        Some(Icon::Hamburger),
        PillVariant::Ghost,
        WidgetState::from_input(ID_MENU, input),
    );
    if !layout.brand.is_empty() {
        let brand_style = type_scale::LABEL_13.with_weight(700).with_size(14.0);
        ctx.text.draw_label(
            "Purloom",
            &brand_style,
            layout.brand,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }

    let mut save_dot = layout.save_dot;
    if !layout.title.is_empty() {
        let title_style = if vm.project_title.is_ascii() {
            &type_scale::TITLE_15
        } else {
            &type_scale::LABEL_13
        };
        let title = ctx.text.draw_label(
            &vm.project_title,
            title_style,
            layout.title,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        save_dot.x = save_dot.x.min(layout.title.x + title.width + 8.0);
    }
    ctx.cmds.push(Command::Circle {
        center: save_dot,
        radius: 2.5,
        color: if vm.is_dirty { pal.playhead } else { pal.run },
    });
    let status_x = save_dot.x + 6.0;
    let status_width = layout.undo.x - status_x - 4.0;
    if !layout.title.is_empty() && status_width >= 52.0 {
        ctx.text.draw_label(
            &vm.save_status,
            &type_scale::SMALL_10_5,
            Rect::new(status_x, layout.title.y, status_width, layout.title.height),
            TextAlign::Start,
            pal.muted,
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
    draw_pill_button(
        ctx,
        layout.export,
        (layout.export.width >= 40.0).then_some("导出"),
        Some(Icon::Export),
        PillVariant::Neutral,
        WidgetState::from_input(ID_EXPORT, input),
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
        let capsule_r = 8.0;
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
            offset: Point::new(0.0, 1.5),
            color: pal.shade_2,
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
        let pos_pad = if layout.pos_field.width < 90.0 {
            4.0
        } else {
            6.0
        };
        let timecode = vm.timecode_at(vm.playhead_tick);
        let sub_text = type_scale::MONO_10_5.with_size(9.5);
        if layout.lcd_well.height >= 30.0
            && ctx.text.measure(&timecode, &sub_text).0 <= layout.pos_field.width - 2. * pos_pad
        {
            ctx.text.draw_label(
                &pos_text,
                &type_scale::LABEL_13.with_size(13.5),
                Rect::new(
                    layout.pos_field.x + pos_pad,
                    layout.pos_field.y + 2.0,
                    (layout.pos_field.width - pos_pad * 2.0).max(0.0),
                    17.0,
                ),
                TextAlign::Center,
                capsule_ink,
                ctx.cmds,
            );
            ctx.text.draw_label(
                &timecode,
                &sub_text,
                Rect::new(
                    layout.pos_field.x + pos_pad,
                    layout.pos_field.y + 18.0,
                    (layout.pos_field.width - pos_pad * 2.0).max(0.0),
                    13.0,
                ),
                TextAlign::Center,
                capsule_sub,
                ctx.cmds,
            );
        } else {
            ctx.text.draw_label(
                &pos_text,
                &type_scale::TRANSPORT_LCD_17.with_size(15.0),
                layout.pos_field.inflate_xy(-pos_pad, 0.0),
                TextAlign::Center,
                capsule_ink,
                ctx.cmds,
            );
        }
        ctx.cmds.push(Command::Line {
            from: Point::new(layout.pos_field.right() + 0.5, layout.lcd_well.y + 6.0),
            to: Point::new(
                layout.pos_field.right() + 0.5,
                layout.lcd_well.bottom() - 6.0,
            ),
            width: 1.0,
            color: capsule_div,
        });
        let actual_bpm = vm.playhead_bpm();
        let base_edit = input.is_pressed(ID_BPM_FIELD) && vm.tempo_clock().is_some();
        let display_bpm = if base_edit { vm.bpm } else { actual_bpm };
        let bpm_text = format!("{display_bpm:.2} BPM");
        let (num, den) = vm.measure_at(vm.playhead_tick).signature;
        let mut meter_key = format!("{num}/{den}");
        let extra = if base_edit {
            "调整起始速度"
        } else if actual_bpm != vm.bpm {
            "变速"
        } else {
            vm.key_signature.trim()
        };
        if !extra.is_empty() {
            let joined = format!("{meter_key} · {extra}");
            if ctx.text.measure(&joined, &sub_text).0 <= layout.bpm_field.width - 12. {
                meter_key = joined;
            }
        }
        let bpm_top = Rect::new(
            layout.bpm_field.x + 6.0,
            layout.bpm_field.y + 3.0,
            (layout.bpm_field.width - 12.0).max(0.0),
            15.0,
        );
        let bpm_bot = Rect::new(
            layout.bpm_field.x + 6.0,
            layout.bpm_field.y + 18.0,
            (layout.bpm_field.width - 12.0).max(0.0),
            12.0,
        );
        ctx.text.draw_label(
            &bpm_text,
            &type_scale::READOUT_11,
            bpm_top,
            TextAlign::Center,
            capsule_ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &meter_key,
            &sub_text,
            bpm_bot,
            TextAlign::Center,
            capsule_sub,
            ctx.cmds,
        );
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
        Some(Icon::Expand),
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
            let gap = l.automation.x - l.metronome.right();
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
            assert!((l.bar.height - 48.0).abs() < 0.1);
            assert!(l.bpm_field.width >= 100.0, "bpm_field width at {width}");
            assert!(!l.save.is_empty(), "save vanished at {width}");
            assert!(!l.export.is_empty(), "export vanished at {width}");

            let left_items = [
                l.menu,
                l.brand,
                l.title,
                l.save_text,
                l.undo,
                l.redo,
                l.save,
                l.export,
            ];
            let center_items = [
                l.rewind,
                l.stop,
                l.play,
                l.record,
                l.capture_midi,
                l.pos_field,
                l.bpm_field,
                l.loop_pill,
                l.metronome,
            ];
            let right_items = [
                l.automation,
                l.auto_mode,
                l.groove,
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
            for pair in ordered.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].x + 0.01,
                    "overlap at {width}: {:?} vs {:?}",
                    pair[0],
                    pair[1]
                );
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
                    "Purloom",
                    &type_scale::LABEL_13.with_weight(700).with_size(14.0),
                    Some(l.brand.width),
                );
                assert!(!brand_shaped.truncated, "brand truncated at {width}");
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
                    l.save_dot.x > l.title.right(),
                    "save_dot overlaps title at {width}"
                );
                assert!(
                    l.save_dot.x + 2.5 < l.undo.x,
                    "save_dot overlaps undo at {width}"
                );
                if !l.save_text.is_empty() {
                    assert!(
                        l.save_text.x > l.save_dot.x,
                        "save_text overlaps save_dot at {width}"
                    );
                    assert!(
                        l.save_text.right() <= l.undo.x + 0.01,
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
