//! Industrial 2-row 70px DAW Top Bar built with `taffy` (`28px` Row 1 title/menu/telemetry bar +
//! `42px` Row 2 transport, recessed `I1Well` LCD readout, automation/groove controls, and stereo
//! master peak/clip-latch meter).

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, space, sty, type_scale, CursorIcon, HitRegion, HitStack, InputState, LayoutTree,
    Sense, TextAlign, WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_icon, draw_pill_button, draw_seam, draw_transport_button, draw_well, Icon, PaintCtx,
    PillVariant, TransportKind, WidgetState,
};

use crate::snapshot::StudioViewModel;

pub const TITLEBAR_H: f32 = space::TITLEBAR_H;
pub const TRANSPORT_H: f32 = space::TRANSPORT_H;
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
    pub row1: Rect,
    pub row2: Rect,
    pub menu: Rect,
    pub brand: Rect,
    pub menu_bar: Rect,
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
    pub lcd_well: Rect,
    pub pos_field: Rect,
    pub bpm_field: Rect,
    pub loop_pill: Rect,
    pub metronome: Rect,
    pub automation: Rect,
    pub auto_mode: Rect,
    pub groove: Rect,
    pub freeze_track: Rect,
    pub master_meter: Rect,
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
    let mut tree = LayoutTree::new();
    let r1_h = TITLEBAR_H.min(rect.height * 0.44);
    let row1_n = tree.leaf(sty::basis(r1_h)).expect("row1");
    let row2_n = tree.leaf(sty::grow()).expect("row2");
    let root = tree
        .node(sty::column(), &[row1_n, row2_n])
        .expect("topbar_root");
    let _ = tree.compute(root, rect);
    let row1 = tree.rect(row1_n);
    let row2 = tree.rect(row2_n);

    // ---- Row 1 (28px): Menu + App mark + Desktop menu | Centered plain title | DSP + Settings + Theme + Caption ----
    let r1_cy = row1.center().y;
    let r1_btn_h = (row1.height - 6.0).clamp(18.0, 22.0);
    let r1_btn_y = r1_cy - r1_btn_h * 0.5;

    let mut lx = row1.x + 8.0;
    let menu = Rect::new(lx, r1_btn_y, 24.0, r1_btn_h);
    lx = menu.right() + 6.0;
    let brand = Rect::new(lx, row1.y, 58.0, row1.height);
    lx = brand.right() + 8.0;

    // Right cluster on Row 1
    let mut rx = row1.right() - 6.0;
    let win_close = Rect::new(rx - 26.0, r1_btn_y, 26.0, r1_btn_h);
    rx = win_close.x - 2.0;
    let win_max = Rect::new(rx - 26.0, r1_btn_y, 26.0, r1_btn_h);
    rx = win_max.x - 2.0;
    let win_min = Rect::new(rx - 26.0, r1_btn_y, 26.0, r1_btn_h);
    rx = win_min.x - 8.0;
    let preset_btn = Rect::new(rx - 96.0, r1_btn_y, 96.0, r1_btn_h);
    let theme_menu_btn = Rect::new(preset_btn.right() - 22.0, r1_btn_y, 22.0, r1_btn_h);
    rx = preset_btn.x - 4.0;
    let settings = Rect::new(rx - 24.0, r1_btn_y, 24.0, r1_btn_h);
    rx = settings.x - 6.0;
    let link_chip = Rect::new(rx - 74.0, r1_btn_y, 74.0, r1_btn_h);
    rx = link_chip.x - 4.0;
    let studio_chip = Rect::new(rx - 80.0, r1_btn_y, 80.0, r1_btn_h);

    // Centered plain project title + dirty status dot
    let title_block_w = 216.0_f32.min((studio_chip.x - lx - 16.0).max(80.0));
    let title_block_x = (row1.center().x - title_block_w * 0.5)
        .max(lx + 4.0)
        .min((studio_chip.x - title_block_w - 8.0).max(lx + 4.0));
    let title_w = (title_block_w - 58.0).max(60.0);
    let title = Rect::new(title_block_x, row1.y, title_w, row1.height);
    let save_dot = Point::new(title.right() + 6.0, r1_cy);
    let save_text = Rect::new(title.right() + 13.0, row1.y, 44.0, row1.height);

    let menu_bar_w = (title.x - lx - 12.0).max(0.0);
    let menu_bar = Rect::new(lx, row1.y, menu_bar_w, row1.height);

    // ---- Row 2 (42px): Zone A Undo/Redo/Save/Export | Zone B Transport + I1Well LCD + Loop/Metro | Zone C Auto + Groove + Master Peak ----
    let r2_cy = row2.center().y;
    let btn_h = 26.0_f32.min(row2.height - 8.0).max(20.0);
    let y_btn = r2_cy - btn_h * 0.5;
    let well_h = 30.0_f32.min(row2.height - 6.0).max(22.0);
    let y_well = r2_cy - well_h * 0.5;

    // Zone A (Left)
    let mut ax = row2.x + 10.0;
    let undo = Rect::new(ax, y_btn, 26.0, btn_h);
    ax = undo.right() + 2.0;
    let redo = Rect::new(ax, y_btn, 26.0, btn_h);
    ax = redo.right() + 4.0;
    let save = Rect::new(ax, y_btn, 26.0, btn_h);
    ax = save.right() + 6.0;
    let export = Rect::new(ax, y_btn, 62.0, btn_h);

    // Zone C (Right): Master Peak + Groove + Auto Mode + Auto Arm
    let mut zx = row2.right() - 10.0;
    let master_meter = Rect::new(zx - 78.0, r2_cy - 10.0, 78.0, 20.0);
    zx = master_meter.x - 10.0;
    let groove = Rect::new(zx - 72.0, y_btn, 72.0, btn_h);
    zx = groove.x - 6.0;
    let auto_mode = Rect::new(zx - 58.0, y_btn, 58.0, btn_h);
    zx = auto_mode.x - 4.0;
    let automation = Rect::new(zx - 26.0, y_btn, 26.0, btn_h);

    // Zone B (Centered between Zone A and Zone C)
    let transport_w = 26.0 + 2.0 + 26.0 + 3.0 + 36.0 + 3.0 + 26.0 + 4.0 + 26.0;
    let lcd_w = 108.0 + 1.0 + 116.0;
    let loop_metro_w = 68.0 + 4.0 + 26.0;
    let zone_b_w = transport_w + 10.0 + lcd_w + 10.0 + loop_metro_w;
    let min_bx = export.right() + 12.0;
    let max_bx = (automation.x - zone_b_w - 12.0).max(min_bx);
    let mut bx = (row2.center().x - zone_b_w * 0.5).clamp(min_bx, max_bx);

    let rewind = Rect::new(bx, y_btn, 26.0, btn_h);
    bx = rewind.right() + 2.0;
    let stop = Rect::new(bx, y_btn, 26.0, btn_h);
    bx = stop.right() + 3.0;
    let play = Rect::new(bx, r2_cy - 14.0, 36.0, 28.0);
    bx = play.right() + 3.0;
    let record = Rect::new(bx, y_btn, 26.0, btn_h);
    bx = record.right() + 4.0;
    let capture_midi = Rect::new(bx, y_btn, 26.0, btn_h);
    bx = capture_midi.right() + 10.0;

    let lcd_well = Rect::new(bx, y_well, lcd_w, well_h);
    let pos_field = Rect::new(lcd_well.x, lcd_well.y, 108.0, lcd_well.height);
    let bpm_field = Rect::new(pos_field.right() + 1.0, lcd_well.y, 116.0, lcd_well.height);
    bx = lcd_well.right() + 10.0;

    let loop_pill = Rect::new(bx, y_btn, 68.0, btn_h);
    bx = loop_pill.right() + 4.0;
    let metronome = Rect::new(bx, y_btn, 26.0, btn_h);

    TopBarLayout {
        row1,
        row2,
        menu,
        brand,
        menu_bar,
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
        lcd_well,
        pos_field,
        bpm_field,
        loop_pill,
        metronome,
        automation,
        auto_mode,
        groove,
        freeze_track: Rect::ZERO,
        master_meter,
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
    hits.add(btn(ID_SETTINGS, layout.settings));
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
    _rect: Rect,
    layout: &TopBarLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    auto_mode: TopBarAutoMode,
) {
    let pal = ctx.palette;

    // Row 1 flat desk surface + 1px bottom seam
    ctx.cmds.push(Command::Rect {
        rect: layout.row1,
        radius: 0.0,
        color: pal.desk,
    });
    draw_seam(
        Point::new(layout.row1.x, layout.row1.bottom() - 0.5),
        Point::new(layout.row1.right(), layout.row1.bottom() - 0.5),
        pal,
        ctx.cmds,
    );

    // Row 2 flat sheet surface + 1px bottom seam separating topbar from workspace monoplate
    ctx.cmds.push(Command::Rect {
        rect: layout.row2,
        radius: 0.0,
        color: pal.sheet,
    });
    draw_seam(
        Point::new(layout.row2.x, layout.row2.bottom() - 0.5),
        Point::new(layout.row2.right(), layout.row2.bottom() - 0.5),
        pal,
        ctx.cmds,
    );

    // ---- Row 1: Menu + Brand + Quiet Menu Strip + Plain UI Title + Telemetry + Theme + Caption ----
    draw_pill_button(
        ctx,
        layout.menu,
        None,
        Some(Icon::Hamburger),
        PillVariant::Ghost,
        WidgetState::from_input(ID_MENU, input),
    );
    let brand_style = type_scale::LABEL_13.with_weight(700).with_size(14.0);
    ctx.text.draw_label(
        "Purloom",
        &brand_style,
        layout.brand,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    // Quiet desktop menu labels when space permits
    if layout.menu_bar.width >= 160.0 {
        const MENUS: &[&str] = &["文件", "编辑", "视图", "轨道", "片段", "设备", "传输", "窗口", "帮助"];
        let mut mx = layout.menu_bar.x;
        for &item in MENUS {
            let w = ctx.text.measure(item, &type_scale::SMALL_10_5).0 + 12.0;
            if mx + w > layout.menu_bar.right() {
                break;
            }
            ctx.text.draw_label(
                item,
                &type_scale::SMALL_10_5,
                Rect::new(mx, layout.menu_bar.y, w, layout.menu_bar.height),
                TextAlign::Center,
                pal.sub,
                ctx.cmds,
            );
            mx += w;
        }
    }

    // Centered project title in crisp non-italic UI typography (never CJK italic serif)
    ctx.text.draw_label(
        &vm.project_title,
        &type_scale::LABEL_13,
        layout.title,
        TextAlign::Center,
        pal.ink,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Circle {
        center: layout.save_dot,
        radius: 2.5,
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

    // Row 1 right telemetry chips (quiet monochrome chrome)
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

    draw_pill_button(
        ctx,
        layout.settings,
        None,
        Some(Icon::Gear),
        PillVariant::Ghost,
        WidgetState::from_input(ID_SETTINGS, input),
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

    let div_x = layout.win_min.x - 4.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, layout.row1.y + 6.0),
        to: Point::new(div_x, layout.row1.bottom() - 6.0),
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

    // ---- Row 2: Zone A Undo/Redo/Save/Export ----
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

    // ---- Row 2: Zone B Transport + Unified I1Well LCD + Loop/Metronome ----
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
        PillVariant::Neutral,
        WidgetState::from_input(ID_CAPTURE_MIDI, input),
    );

    // Unified recessed I1Well LCD display
    draw_well(layout.lcd_well, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
    let pos_text = vm.format_playhead_bar_beat();
    let pos_state = WidgetState::from_input(ID_POS_FIELD, input);
    ctx.text.draw_label(
        &pos_text,
        &type_scale::TRANSPORT_LCD_17,
        layout.pos_field.inflate_xy(-8.0, 0.0),
        TextAlign::Center,
        if pos_state.hovered || pos_state.pressed {
            pal.ink
        } else {
            pal.ink
        },
        ctx.cmds,
    );
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.pos_field.right() + 0.5, layout.lcd_well.y + 5.0),
        to: Point::new(layout.pos_field.right() + 0.5, layout.lcd_well.bottom() - 5.0),
        width: 1.0,
        color: pal.line,
    });
    let bpm_text = format!("{:.2} BPM", vm.bpm);
    let meter_sub = format!("{}/{}", vm.meter_num, vm.meter_den);
    let bpm_top = Rect::new(
        layout.bpm_field.x + 6.0,
        layout.bpm_field.y + 2.0,
        (layout.bpm_field.width - 12.0).max(0.0),
        15.0,
    );
    let bpm_bot = Rect::new(
        layout.bpm_field.x + 6.0,
        layout.bpm_field.y + 16.0,
        (layout.bpm_field.width - 12.0).max(0.0),
        12.0,
    );
    ctx.text.draw_label(
        &bpm_text,
        &type_scale::READOUT_11,
        bpm_top,
        TextAlign::Center,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &meter_sub,
        &type_scale::MONO_10_5,
        bpm_bot,
        TextAlign::Center,
        pal.muted,
        ctx.cmds,
    );

    let bar_ticks = vm.bar_ticks();
    let loop_label = format!(
        "{}-{}",
        (vm.loop_start_tick / bar_ticks).round() as u32 + 1,
        (vm.loop_end_tick / bar_ticks).round() as u32 + 1
    );
    draw_pill_button(
        ctx,
        layout.loop_pill,
        Some(&loop_label),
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

    // ---- Row 2: Zone C Automation + Groove + Stereo Master Peak Bar ----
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
        TopBarAutoMode::Read => PillVariant::Neutral,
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
        PillVariant::Neutral,
        WidgetState::from_input(ID_GROOVE, input),
    );

    draw_compact_master_peak(ctx, layout.master_meter, vm);
}

fn draw_compact_master_peak(ctx: &mut PaintCtx<'_>, rect: Rect, vm: &StudioViewModel) {
    let pal = ctx.palette;
    draw_well(rect, radius::CHIP, Some(pal.well), pal, ctx.cmds);
    let bar_x = rect.x + 4.0;
    let bar_w = (rect.width - 14.0).max(8.0);
    let clip_r = Rect::new(rect.right() - 7.0, rect.y + 3.0, 4.0, rect.height - 6.0);
    let clipped = vm.master_clip_l || vm.master_clip_r;
    ctx.cmds.push(Command::Rect {
        rect: clip_r,
        radius: 1.0,
        color: if clipped {
            pal.record
        } else {
            pal.line_strong.with_alpha(0.45)
        },
    });
    let (fallback_l, fallback_r) = vm.master_peaks.last().copied().unwrap_or((0.0, 0.0));
    let peak_l = if vm.master_peak_hold_l > 0.0 {
        vm.master_peak_hold_l
    } else {
        fallback_l
    };
    let peak_r = if vm.master_peak_hold_r > 0.0 {
        vm.master_peak_hold_r
    } else {
        fallback_r
    };
    for (idx, peak) in [peak_l, peak_r].iter().enumerate() {
        let level = peak.clamp(0.0, 1.0);
        let y = rect.y + 4.0 + idx as f32 * 7.0;
        let track_r = Rect::new(bar_x, y, bar_w, 4.5);
        ctx.cmds.push(Command::Rect {
            rect: track_r,
            radius: 1.0,
            color: pal.line.with_alpha(0.35),
        });
        let fill_w = (bar_w * level).min(bar_w);
        if fill_w > 0.5 {
            let col = if level > 0.92 {
                pal.record
            } else if level > 0.72 {
                pal.playhead
            } else {
                pal.run
            };
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(bar_x, y, fill_w, 4.5),
                radius: 1.0,
                color: col,
            });
        }
    }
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
        radii: [radius::CHIP; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    let icon_r = Rect::new(rect.x + 5.0, rect.center().y - 5.5, 11.0, 11.0);
    draw_icon(icon, icon_r, pal.sub, ctx.cmds);
    let text_x = icon_r.right() + 4.0;
    let right_pad = if dot.is_some() { 13.0 } else { 5.0 };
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
            center: Point::new(rect.right() - 7.0, rect.center().y),
            radius: 2.2,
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
            assert!((l.row1.height - TITLEBAR_H).abs() < 0.1);
            assert!((l.row2.height - TRANSPORT_H).abs() < 0.1);
            assert!(l.bpm_field.width >= 100.0);

            let row1_ordered = [
                l.menu,
                l.brand,
                l.title,
                l.save_text,
                l.studio_chip,
                l.link_chip,
                l.settings,
                l.preset_btn,
                l.win_min,
                l.win_max,
                l.win_close,
            ];
            for r in row1_ordered {
                assert!(r.x >= bar.x && r.right() <= bar.right(), "row1 out of bounds at {width}: {r:?}");
                assert!(r.y >= l.row1.y && r.bottom() <= l.row1.bottom(), "row1 vertical bounds at {width}: {r:?}");
            }
            for pair in row1_ordered.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].x + 0.01,
                    "row1 overlap at {width}: {:?} vs {:?}",
                    pair[0],
                    pair[1]
                );
            }

            let row2_ordered = [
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
                l.master_meter,
            ];
            for r in row2_ordered {
                assert!(r.x >= bar.x && r.right() <= bar.right(), "row2 out of bounds at {width}: {r:?}");
                assert!(r.y >= l.row2.y && r.bottom() <= l.row2.bottom(), "row2 vertical bounds at {width}: {r:?}");
            }
            for pair in row2_ordered.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].x + 0.01,
                    "row2 overlap at {width}: {:?} vs {:?}",
                    pair[0],
                    pair[1]
                );
            }

            for lbl in ["音频就绪", "音频离线"] {
                let shaped = te.shape_line(
                    lbl,
                    &type_scale::SMALL_10_5,
                    Some(l.studio_chip.width - 34.0),
                );
                assert!(!shaped.truncated, "studio_chip truncated '{lbl}'");
            }
            let smp = te.shape_line(
                "256 smp",
                &type_scale::SMALL_10_5,
                Some(l.link_chip.width - 26.0),
            );
            assert!(!smp.truncated, "link_chip truncated '256 smp'");
            for mode_lbl in ["Read", "Touch", "Latch", "Write"] {
                let shaped = te.shape_line(
                    mode_lbl,
                    &type_scale::LABEL_12,
                    Some(l.auto_mode.width - 12.0),
                );
                assert!(!shaped.truncated, "auto_mode truncated '{mode_lbl}' at {width}");
            }
            for theme_lbl in ["Day ⌄", "Night ⌄", "Meadow ⌄", "Tide ⌄"] {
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
        assert!(hits.get(ID_FREEZE_TRACK).is_none(), "freeze evicted from topbar");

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
}
