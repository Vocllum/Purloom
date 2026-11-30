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
pub const ID_CAPTURE_MIDI: WidgetId = WidgetId::named("topbar.capture_midi");
pub const ID_POS_FIELD: WidgetId = WidgetId::named("topbar.pos");
pub const ID_BPM_FIELD: WidgetId = WidgetId::named("topbar.bpm");
pub const ID_LOOP: WidgetId = WidgetId::named("topbar.loop");
pub const ID_METRONOME: WidgetId = WidgetId::named("topbar.metronome");
pub const ID_AUTOMATION: WidgetId = WidgetId::named("topbar.automation");
pub const ID_AUTO_MODE: WidgetId = WidgetId::named("topbar.auto_mode");
pub const ID_GROOVE: WidgetId = WidgetId::named("topbar.groove");
pub const ID_FREEZE_TRACK: WidgetId = WidgetId::named("topbar.freeze_track");
pub const ID_SETTINGS: WidgetId = WidgetId::named("topbar.settings");
pub const ID_LAYOUT_PRESET: WidgetId = WidgetId::named("topbar.layout_preset");
pub const ID_THEME_MENU_BTN: WidgetId = WidgetId::named("topbar.theme_menu");
pub const ID_WIN_MIN: WidgetId = WidgetId::named("topbar.win_min");
pub const ID_WIN_MAX: WidgetId = WidgetId::named("topbar.win_max");
pub const ID_WIN_CLOSE: WidgetId = WidgetId::named("topbar.win_close");

/// Global automation write mode displayed in the Topbar pill (`Read` / `Touch` / `Latch` / `Write`).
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
            Self::Read => "Read",
            Self::Touch => "Touch",
            Self::Latch => "Latch",
            Self::Write => "Write",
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
        if vm.automation_arm {
            Self::Touch
        } else {
            Self::Read
        }
    }
}

/// Returns whether the currently selected track holds a frozen-track snapshot.
pub fn is_selected_track_frozen(vm: &StudioViewModel) -> bool {
    vm.selected_track()
        .is_some_and(|tr| tr.inserts.iter().any(|name| name == "Frozen Track State"))
        || vm.devices.iter().any(|d| d.name == "Frozen Track State")
}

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
    pub capture_midi: Rect,
    pub pos_field: Rect,
    pub bpm_field: Rect,
    pub loop_pill: Rect,
    pub metronome: Rect,
    pub automation: Rect,
    pub auto_mode: Rect,
    pub groove: Rect,
    pub freeze_track: Rect,
    pub studio_chip: Rect,
    pub link_chip: Rect,
    pub settings: Rect,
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

    // Left cluster (ends at 396px from rect.x)
    let mut x = rect.x + 10.0;
    let menu = Rect::new(x, y_btn, 26.0, btn_h);
    x = menu.right() + 4.0;
    let brand = Rect::new(x, rect.y, 68.0, rect.height);
    x = brand.right() + 6.0;
    let title = Rect::new(x, rect.y, 76.0, rect.height);
    x = title.right() + 6.0;
    let save_dot = Point::new(x + 4.0, cy);
    let save_text = Rect::new(x + 11.0, rect.y, 44.0, rect.height);
    x = save_text.right() + 6.0;
    let undo = Rect::new(x, y_btn, 24.0, btn_h);
    let redo = Rect::new(undo.right() + 2.0, y_btn, 24.0, btn_h);
    let save = Rect::new(redo.right() + 2.0, y_btn, 24.0, btn_h);
    let export = Rect::new(save.right() + 5.0, y_btn, 58.0, btn_h);

    // Center transport + timing + automation + freeze cluster (634px wide)
    let center_w = 634.0;
    let mut cx = (rect.center().x - center_w * 0.5).max(export.right() + 10.0);
    let rewind = Rect::new(cx, y_btn, 24.0, btn_h);
    cx = rewind.right() + 2.0;
    let stop = Rect::new(cx, y_btn, 24.0, btn_h);
    cx = stop.right() + 3.0;
    let play = Rect::new(cx, cy - 14.0, 34.0, 28.0);
    cx = play.right() + 3.0;
    let record = Rect::new(cx, y_btn, 24.0, btn_h);
    cx = record.right() + 3.0;
    let capture_midi = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = capture_midi.right() + 7.0;
    let pos_field = Rect::new(cx, y_well, 76.0, well_h);
    cx = pos_field.right() + 4.0;
    let bpm_field = Rect::new(cx, y_well, 98.0, well_h);
    cx = bpm_field.right() + 6.0;
    let loop_pill = Rect::new(cx, y_btn, 64.0, btn_h);
    cx = loop_pill.right() + 4.0;
    let metronome = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = metronome.right() + 3.0;
    let automation = Rect::new(cx, y_btn, 26.0, btn_h);
    cx = automation.right() + 3.0;
    let auto_mode = Rect::new(cx, y_btn, 50.0, btn_h);
    cx = auto_mode.right() + 4.0;
    let groove = Rect::new(cx, y_btn, 64.0, btn_h);
    cx = groove.right() + 4.0;
    let freeze_track = Rect::new(cx, y_btn, 52.0, btn_h);

    // Right cluster (Audio status chips · Settings Gear · Theme preset · Window controls)
    let mut rx = rect.right() - 10.0;
    let win_close = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = win_close.x - 2.0;
    let win_max = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = win_max.x - 2.0;
    let win_min = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = win_min.x - 8.0;
    let preset_btn = Rect::new(rx - 98.0, y_btn, 98.0, btn_h);
    let theme_menu_btn = Rect::new(preset_btn.right() - 22.0, y_btn, 22.0, btn_h);
    rx = preset_btn.x - 6.0;
    let settings = Rect::new(rx - 26.0, y_btn, 26.0, btn_h);
    rx = settings.x - 6.0;
    let link_chip = Rect::new(rx - 62.0, y_btn, 62.0, btn_h);
    rx = link_chip.x - 5.0;
    let studio_chip = Rect::new(rx - 74.0, y_btn, 74.0, btn_h);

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
        capture_midi,
        pos_field,
        bpm_field,
        loop_pill,
        metronome,
        automation,
        auto_mode,
        groove,
        freeze_track,
        studio_chip,
        link_chip,
        settings,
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
    hits.add(btn(ID_CAPTURE_MIDI, layout.capture_midi));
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
    hits.add(btn(ID_AUTO_MODE, layout.auto_mode));
    hits.add(
        HitRegion::new(
            ID_GROOVE,
            layout.groove,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::ResizeNs),
    );
    hits.add(btn(ID_FREEZE_TRACK, layout.freeze_track));
    if layout.settings.x > layout.freeze_track.right() + 4.0 {
        hits.add(btn(ID_SETTINGS, layout.settings));
    }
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
    draw_pill_button(
        ctx,
        layout.capture_midi,
        None,
        Some(Icon::TrackMidi),
        PillVariant::Tinted(pal.select),
        WidgetState::from_input(ID_CAPTURE_MIDI, input),
    );
    ctx.cmds.push(Command::Circle {
        center: Point::new(layout.capture_midi.right() - 5.0, layout.capture_midi.y + 5.0),
        radius: 2.2,
        color: pal.playhead,
    });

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
    ctx.cmds.push(Command::Circle {
        center: Point::new(layout.automation.right() - 4.5, layout.automation.y + 4.5),
        radius: 2.0,
        color: if auto_armed { pal.record } else { pal.muted.with_alpha(0.55) },
    });

    let mode_variant = match auto_mode {
        TopBarAutoMode::Read => PillVariant::Neutral,
        TopBarAutoMode::Touch => PillVariant::Tinted(pal.playhead),
        TopBarAutoMode::Latch => PillVariant::Tinted(pal.select),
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
        PillVariant::Neutral,
        WidgetState::from_input(ID_GROOVE, input),
    );

    let frozen = is_selected_track_frozen(vm);
    let has_track = vm.selected_track().is_some();
    draw_pill_button(
        ctx,
        layout.freeze_track,
        Some(if frozen { "已冻结" } else { "冻结" }),
        None,
        if frozen {
            PillVariant::Tinted(pal.select)
        } else {
            PillVariant::Neutral
        },
        WidgetState::from_input(ID_FREEZE_TRACK, input)
            .active(frozen)
            .disabled(!has_track),
    );

    // Right: Audio / Showcase status + Settings gear + Theme preset + Windows caption controls
    if layout.studio_chip.x > layout.freeze_track.right() + 10.0 {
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
    if layout.settings.x > layout.freeze_track.right() + 4.0 {
        draw_pill_button(
            ctx,
            layout.settings,
            None,
            Some(Icon::Gear),
            PillVariant::Ghost,
            WidgetState::from_input(ID_SETTINGS, input),
        );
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

#[cfg(test)]
mod tests {
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    use super::*;

    #[test]
    fn topbar_1440_and_1280_layout_has_no_clipping_or_overlap() {
        let mut te = TextEngine::bundled_only();
        for width in [1440.0_f32, 1280.0] {
            let bar = Rect::new(0.0, 0.0, width, TOPBAR_H);
            let l = layout_topbar(bar);

            let ordered_left_to_right = [
                l.menu,
                l.brand,
                l.title,
                l.save_text,
                l.undo,
                l.redo,
                l.save,
                l.export,
                l.rewind,
                l.stop,
                l.play,
                l.record,
                l.capture_midi,
                l.pos_field,
                l.bpm_field,
                l.loop_pill,
                l.metronome,
                l.automation,
                l.auto_mode,
                l.groove,
                l.freeze_track,
                l.settings,
                l.preset_btn,
                l.win_min,
                l.win_max,
                l.win_close,
            ];
            for r in ordered_left_to_right {
                assert!(r.x >= bar.x && r.right() <= bar.right(), "out of bounds at {width}: {r:?}");
                assert!(r.y >= bar.y && r.bottom() <= bar.bottom(), "vertical bounds at {width}: {r:?}");
            }
            for pair in ordered_left_to_right.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].x + 0.01,
                    "overlap at {width}: {:?} vs {:?}",
                    pair[0],
                    pair[1]
                );
            }

            if width >= 1440.0 {
                assert!(l.freeze_track.right() + 10.0 <= l.studio_chip.x);
                assert!(l.studio_chip.right() < l.link_chip.x);
                assert!(l.link_chip.right() < l.settings.x);
                for lbl in ["音频就绪", "音频离线"] {
                    let shaped = te.shape_line(
                        lbl,
                        &type_scale::SMALL_10_5,
                        Some(l.studio_chip.width - 36.0),
                    );
                    assert!(!shaped.truncated, "studio_chip truncated '{lbl}'");
                }
                let smp = te.shape_line("256 smp", &type_scale::SMALL_10_5, Some(l.link_chip.width - 28.0));
                assert!(!smp.truncated, "link_chip truncated '256 smp'");
            }

            for mode_lbl in ["Read", "Touch", "Latch", "Write"] {
                let shaped = te.shape_line(
                    mode_lbl,
                    &type_scale::LABEL_12,
                    Some(l.auto_mode.width - 12.0),
                );
                assert!(!shaped.truncated, "auto_mode truncated '{mode_lbl}' at {width}");
            }
            for freeze_lbl in ["冻结", "已冻结"] {
                let shaped = te.shape_line(
                    freeze_lbl,
                    &type_scale::LABEL_12,
                    Some(l.freeze_track.width - 12.0),
                );
                assert!(!shaped.truncated, "freeze_track truncated '{freeze_lbl}' at {width}");
            }
            for theme_lbl in ["Day ⌄", "Night ⌄", "Meadow ⌄", "Tide ⌄", "Aluminum ⌄"] {
                let shaped = te.shape_line(
                    theme_lbl,
                    &type_scale::LABEL_12,
                    Some(l.preset_btn.width - 8.0),
                );
                assert!(!shaped.truncated, "preset_btn truncated '{theme_lbl}' at {width}");
            }
        }
    }

    #[test]
    fn topbar_paints_all_auto_modes_frozen_pill_and_hits_across_five_themes() {
        let mut vm = StudioViewModel::showcase();
        if let Some(tr) = vm.tracks.first_mut() {
            vm.selected_track_id = tr.id;
            tr.inserts.push("Frozen Track State".to_owned());
        }
        assert!(is_selected_track_frozen(&vm));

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
            ID_FREEZE_TRACK,
            ID_SETTINGS,
        ] {
            assert!(hits.get(id).is_some(), "missing hit region for {id:?}");
        }

        assert_eq!(TopBarAutoMode::Read.next(), TopBarAutoMode::Touch);
        assert_eq!(TopBarAutoMode::Touch.next(), TopBarAutoMode::Latch);
        assert_eq!(TopBarAutoMode::Latch.next(), TopBarAutoMode::Write);
        assert_eq!(TopBarAutoMode::Write.next(), TopBarAutoMode::Read);

        let mut te = TextEngine::bundled_only();
        let input = InputState::new();
        for theme in [
            ThemeId::Day,
            ThemeId::Night,
            ThemeId::Meadow,
            ThemeId::Tide,
            ThemeId::Aluminum,
        ] {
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
}
