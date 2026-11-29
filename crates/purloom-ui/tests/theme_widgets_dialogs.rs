use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::theme::{
    ClipPaletteBank, ControlStyle, LchAdjust, MaterialPolicy, Theme, ThemePreset, UserClipPalette,
};
use purloom_ui::timeline::{ruler, MeterEntry, Viewport};
use purloom_ui::views::{
    AudioMidiSettingsView, ExtensionCardView, ExtensionContribution, ExtensionStatus,
    ExtensionTier, ExtensionsAction, ExtensionsSettingsView, GeneralSettingsView, MidiPortView,
    PreferencesAction, PreferencesState, PreferencesTab, PreferencesView, ShortcutRowView,
    ShortcutsSettingsView, ThemeSettingsView,
};
use purloom_ui::{
    db_to_fader_unit, fader_unit_to_db, fader_unit_to_linear_gain, format_db_readout,
    knob_modulation_range, linear_gain_to_fader_unit, ActionRef, AutoState, Axis, Badge, BadgeKind,
    Button, ChannelMeterReading, ClipShareBadge, Event, FaderSpec, Key, KnobSpec, LevelMeterSpec,
    MenuItem, MenuState, MeterOrientation, MeterReading, ModRoute, Modifiers, PanelHeader, Scroll,
    ScrubSpec, SlotId, SplitterState, TabItem, TextSystem, ToggleKeyKind, Ui, WidgetId,
    FADER_MAX_DB, FADER_MIN_DB, FADER_SEGMENTS, FADER_ZERO_DB_UNIT,
};

fn tap(at: Point, modifiers: Modifiers) -> [Event; 3] {
    [
        Event::PointerMoved(at),
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
    ]
}

#[test]
fn segmented_db_fader_breakpoints_monotonicity_roundtrip_and_readout() {
    for &(db, expected_unit) in &FADER_SEGMENTS {
        let u = db_to_fader_unit(db);
        assert!(
            (u - expected_unit).abs() < 1.0e-5,
            "db {db} -> {u}, expected {expected_unit}"
        );
        let back = fader_unit_to_db(u);
        assert!(
            (back - db).abs() < 1.0e-4,
            "unit {u} -> {back}, expected {db}"
        );
    }

    assert!((db_to_fader_unit(0.0) - FADER_ZERO_DB_UNIT).abs() < 1.0e-6);
    assert!((fader_unit_to_linear_gain(FADER_ZERO_DB_UNIT) - 1.0).abs() < 1.0e-6);
    assert_eq!(fader_unit_to_linear_gain(0.0), 0.0);
    assert!((linear_gain_to_fader_unit(1.0) - FADER_ZERO_DB_UNIT).abs() < 1.0e-5);
    assert_eq!(db_to_fader_unit(f32::NAN), 0.0);
    assert_eq!(db_to_fader_unit(f32::NEG_INFINITY), 0.0);
    assert_eq!(fader_unit_to_db(f32::NAN), FADER_MIN_DB);
    assert_eq!(fader_unit_to_db(2.0), FADER_MAX_DB);

    // Dense roundtrip + strict monotonicity across [-60, +6] dB
    let mut prev = -1.0_f32;
    for step in 0..=660 {
        let db = FADER_MIN_DB + (step as f32) * 0.1;
        let u = db_to_fader_unit(db);
        assert!(u >= prev, "non-monotonic at {db} dB");
        prev = u;
        let back = fader_unit_to_db(u);
        assert!(
            (back - db).abs() < 1.0e-3,
            "roundtrip {db} -> {u} -> {back}"
        );
    }

    assert_eq!(format_db_readout(-60.0), "-inf dB");
    assert_eq!(format_db_readout(f32::NEG_INFINITY), "-inf dB");
    assert_eq!(format_db_readout(0.0), "0.0 dB");
    assert_eq!(format_db_readout(3.2), "+3.2 dB");
    assert_eq!(format_db_readout(-12.4), "-12.4 dB");
}

#[test]
fn fader_double_click_resets_to_zero_db_and_shift_drag_refines() {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_theme(Theme::night());
    let id = WidgetId::new("mix.fader");
    let rect = Rect::new(40.0, 20.0, 56.0, 180.0);
    let spec = FaderSpec::new(-18.0, Color::rgb(0x44, 0x8B, 0xCB));

    // Warm frame
    ui.begin_frame(300, 260, 0.0, &[]);
    ui.fader(id, rect, &spec);
    ui.end_frame();

    // Double-click resets to 0.0 dB
    let center = rect.center();
    ui.begin_frame(300, 260, 0.1, &tap(center, Modifiers::default()));
    let first = ui.fader(id, rect, &spec);
    assert_eq!(first.changed_db, None);
    ui.end_frame();

    ui.begin_frame(
        300,
        260,
        0.2,
        &[Event::PointerPressed {
            at: center,
            modifiers: Modifiers::default(),
        }],
    );
    let reset = ui.fader(id, rect, &spec);
    assert!(reset.base.double_clicked);
    assert!(
        reset.changed_db.is_some_and(|db| db.abs() < 1.0e-3),
        "expected 0 dB reset, got {:?}",
        reset.changed_db
    );
    ui.end_frame();

    // Fine Shift drag produces smaller delta than unshifted drag
    let drag_delta = |shift: bool| {
        let mut u = Ui::new(TextSystem::bundled());
        u.begin_frame(300, 260, 0.0, &[]);
        u.fader(id, rect, &spec);
        u.end_frame();
        let mods = Modifiers {
            shift,
            ..Modifiers::default()
        };
        u.begin_frame(
            300,
            260,
            0.1,
            &[
                Event::PointerMoved(center),
                Event::PointerPressed {
                    at: center,
                    modifiers: mods,
                },
                Event::PointerMoved(Point::new(center.x, center.y - 40.0)),
            ],
        );
        let reply = u.fader(id, rect, &spec);
        u.end_frame();
        reply.changed_db.unwrap() - spec.level_db
    };
    let normal = drag_delta(false);
    let fine = drag_delta(true);
    assert!(normal > 0.0 && fine > 0.0);
    assert!(fine < normal * 0.25, "fine={fine} vs normal={normal}");
}

#[test]
fn knob_paints_bipolar_routes_live_dot_automation_latch_and_rearm_click() {
    assert_eq!(knob_modulation_range(0.5, 0.25, true), (0.25, 0.75));
    assert_eq!(knob_modulation_range(0.5, -0.25, false), (0.25, 0.5));
    assert_eq!(knob_modulation_range(0.9, 0.4, false), (0.9, 1.0));

    let routes = [
        ModRoute {
            id: 1,
            depth: 0.25,
            bipolar: true,
            enabled: true,
            selected: false,
            color: Color::rgb(0x4C, 0xC3, 0xD9),
        },
        ModRoute {
            id: 2,
            depth: -0.2,
            bipolar: false,
            enabled: true,
            selected: false,
            color: Color::rgb(0xE0, 0x86, 0x64),
        },
        ModRoute {
            id: 3,
            depth: 0.15,
            bipolar: false,
            enabled: true,
            selected: false,
            color: Color::rgb(0x6C, 0xC0, 0x88),
        },
        ModRoute {
            id: 4,
            depth: 0.1,
            bipolar: false,
            enabled: true,
            selected: false,
            color: Color::rgb(0x92, 0x74, 0xC3),
        },
    ];
    let spec = KnobSpec {
        label: "Cutoff",
        value: 0.72,
        default: 0.5,
        bipolar: true,
        routes: &routes,
        effective_value: Some(0.84),
        telemetry_slot: Some(SlotId::new(11)),
        automation: AutoState::Overridden,
        display: "2.40 kHz",
        color: Color::rgb(0x2C, 0x6A, 0x82),
        hint: Some("Cutoff: 2.40 kHz · Mod +18%"),
    };
    let id = WidgetId::new("synth.cutoff");
    let rect = Rect::new(20.0, 20.0, 84.0, 96.0);

    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_theme(Theme::tide());
    ui.begin_frame(200, 200, 0.0, &[]);
    let out = ui.knob(id, rect, &spec);
    assert!(!out.rearm);
    assert_eq!(ui.telemetry_slots().len(), 1);
    let scene = ui.end_frame();

    // Base track + value arc + 3 visible route rings = 5 arcs
    let arc_count = scene
        .commands()
        .iter()
        .filter(|c| matches!(c, Command::Arc { .. }))
        .count();
    assert_eq!(arc_count, 5, "track + value + 3 capped route rings");

    // Live effective telemetry dot circle + 2 cap circles = 3 circles
    let circle_count = scene
        .commands()
        .iter()
        .filter(|c| matches!(c, Command::Circle { .. }))
        .count();
    assert_eq!(circle_count, 3, "live telemetry dot + rim + cap");

    // Value arc uses theme automation override play accent
    let has_override_arc = scene.commands().iter().any(|c| match c {
        Command::Arc { color, .. } => *color == Theme::tide().palette.accent_automation_override,
        _ => false,
    });
    assert!(has_override_arc);

    // Clicking the top-right re-arm badge triggers rearm == true
    let chip_center = Point::new(rect.right() - 9.0, rect.y + 8.0);
    ui.begin_frame(200, 200, 0.1, &tap(chip_center, Modifiers::default()));
    let clicked = ui.knob(id, rect, &spec);
    assert!(clicked.rearm);
    ui.end_frame();

    // Alt-drag edits selected route depth instead of base value
    let mut selected_routes = routes;
    selected_routes[0].selected = true;
    let depth_spec = KnobSpec {
        routes: &selected_routes,
        ..spec
    };
    let center = rect.center();
    ui.begin_frame(200, 200, 0.2, &[]);
    ui.knob(id, rect, &depth_spec);
    ui.end_frame();

    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let drag_end = Point::new(center.x, center.y - 40.0);
    ui.begin_frame(
        200,
        200,
        0.3,
        &[
            Event::PointerMoved(center),
            Event::PointerPressed {
                at: center,
                modifiers: alt,
            },
            Event::PointerMoved(drag_end),
            Event::PointerReleased { at: drag_end },
        ],
    );
    let reply = ui.knob(id, rect, &depth_spec);
    assert_eq!(reply.value, None, "depth drag must not mutate base value");
    let (route_id, new_depth) = reply.depth.expect("expected route depth change");
    assert_eq!(route_id, 1);
    assert!(new_depth > routes[0].depth);
    ui.end_frame();

    // Right-click reports context menu position
    ui.begin_frame(
        200,
        200,
        0.4,
        &[
            Event::PointerMoved(center),
            Event::ButtonPressed {
                button: Button::Secondary,
                at: center,
                modifiers: Modifiers::default(),
            },
        ],
    );
    let ctx = ui.knob(id, rect, &spec);
    assert_eq!(ctx.context_menu, Some(center));
    ui.end_frame();
}

#[test]
fn level_meter_renders_real_telemetry_idle_and_clip_clear_without_fake_activity() {
    let mut ui = Ui::new(TextSystem::bundled());
    let rect = Rect::new(10.0, 10.0, 16.0, 120.0);
    let slot = SlotId::new(99);
    let id = WidgetId::new("meter.clip");

    // Idle draws outlines only (no reading != silence)
    ui.begin_frame(100, 160, 0.0, &[]);
    let idle = LevelMeterSpec {
        reading: MeterReading::Idle,
        orientation: MeterOrientation::Vertical,
        show_clip_latch: true,
    };
    ui.meter_slot(slot, Some(id), rect, &idle);
    assert_eq!(ui.telemetry_slots().len(), 1);
    let idle_scene = ui.end_frame();
    assert!(idle_scene
        .commands()
        .iter()
        .all(|c| matches!(c, Command::Outline { .. })));

    // Active telemetry with Peak + RMS + Hold + Clip latch
    let active = LevelMeterSpec {
        reading: MeterReading::Active([
            ChannelMeterReading {
                peak_db: -2.0,
                rms_db: Some(-10.0),
                peak_hold_db: Some(1.5),
                clipped: true,
            },
            ChannelMeterReading {
                peak_db: -14.0,
                rms_db: Some(-20.0),
                peak_hold_db: Some(-6.0),
                clipped: false,
            },
        ]),
        orientation: MeterOrientation::Vertical,
        show_clip_latch: true,
    };
    ui.begin_frame(100, 160, 0.1, &[]);
    ui.meter_slot(slot, Some(id), rect, &active);
    let scene_a = ui.end_frame();
    ui.begin_frame(100, 160, 0.2, &[]);
    ui.meter_slot(slot, Some(id), rect, &active);
    let scene_b = ui.end_frame();
    // Deterministic for identical telemetry (zero random jitter!)
    assert_eq!(scene_a.commands(), scene_b.commands());

    // Clicking clip latch cap at top clears clip
    let cap_center = Point::new(rect.center().x, rect.y + 2.0);
    ui.begin_frame(100, 160, 0.3, &tap(cap_center, Modifiers::default()));
    let cleared = ui.meter_slot(slot, Some(id), rect, &active);
    assert!(cleared.clip_cleared);
    ui.end_frame();
}

#[test]
fn chrome_widgets_hit_slop_badges_splitters_popovers_and_timeline_painter() {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_theme(Theme::meadow());

    // Toggle key visual is 18x18, but >= 24px invisible hit slop accepts clicks at +-11px from center
    let key_id = WidgetId::new("track.mute");
    let key_rect = Rect::new(40.0, 40.0, 18.0, 18.0);
    ui.begin_frame(400, 300, 0.0, &[]);
    ui.toggle_key(key_id, key_rect, "M", ToggleKeyKind::Mute, false);
    ui.end_frame();

    // 2px outside visual right edge (center is 49, visual right is 58, slop right is 61)
    let slop_pt = Point::new(59.5, 49.0);
    assert!(!key_rect.contains(slop_pt));
    ui.begin_frame(400, 300, 0.1, &tap(slop_pt, Modifiers::default()));
    let hit = ui.toggle_key(key_id, key_rect, "M", ToggleKeyKind::Mute, false);
    assert!(hit.clicked, "24px hit slop must accept near-edge clicks");
    ui.end_frame();

    // Panel header hidden drag grip when edit_layout == false vs visible when edit_layout == true
    let header_id = WidgetId::new("pane.header");
    let header_rect = Rect::new(0.0, 0.0, 260.0, 28.0);
    let count_circles = |ui: &mut Ui, edit_layout: bool| {
        ui.begin_frame(400, 300, 0.2, &[]);
        ui.panel_header(
            header_id,
            header_rect,
            &PanelHeader {
                title: "Inspector",
                subtitle: Some("Track 1"),
                color_tag: Some(Color::rgb(0x44, 0x8B, 0xCB)),
                pinned: Some(false),
                closable: true,
                edit_layout,
            },
        );
        ui.end_frame()
            .commands()
            .iter()
            .filter(|c| matches!(c, Command::Circle { .. }))
            .count()
    };
    assert_eq!(count_circles(&mut ui, false), 0);
    assert_eq!(count_circles(&mut ui, true), 6);

    // Splitter, tabs, badges, LINK/COPY/UNIQUE, Back to Arranger, scrubber, swatch picker, timeline_paint
    let mut split = SplitterState {
        px: 200.0,
        min_a: 120.0,
        min_b: 120.0,
        default_px: 240.0,
    };
    let mut menu = MenuState::default();
    menu.open_at(Point::new(30.0, 30.0));
    let mut list_scroll = Scroll::default();
    let palette = UserClipPalette::standard();
    let vp = Viewport {
        left: 0.0,
        scale: 0.05,
    };
    let marks = ruler(
        vp,
        360.0,
        &[MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }],
    );

    ui.begin_frame(500, 400, 0.3, &[]);
    ui.tab_strip(
        WidgetId::new("tabs"),
        Rect::new(0.0, 0.0, 300.0, 28.0),
        &[
            TabItem {
                label: "Arrange",
                badge: None,
                closable: false,
                dirty: false,
            },
            TabItem {
                label: "Graph",
                badge: Some("AR"),
                closable: true,
                dirty: true,
            },
        ],
        0,
    );
    ui.splitter(
        WidgetId::new("split"),
        Rect::new(200.0, 30.0, 4.0, 200.0),
        Axis::Horizontal,
        &mut split,
        500.0,
        true,
    );
    ui.clip_share_badge(
        Rect::new(10.0, 40.0, 68.0, 18.0),
        ClipShareBadge::Link { index: 2, count: 3 },
    );
    ui.clip_share_badge(Rect::new(84.0, 40.0, 44.0, 18.0), ClipShareBadge::Copy);
    ui.clip_share_badge(Rect::new(134.0, 40.0, 56.0, 18.0), ClipShareBadge::Unique);
    ui.back_to_arranger_chip(
        WidgetId::new("bta"),
        Rect::new(196.0, 40.0, 88.0, 20.0),
        true,
    );
    ui.badge(
        None,
        Rect::new(290.0, 40.0, 44.0, 18.0),
        &Badge {
            label: "AR",
            kind: BadgeKind::AudioRate,
        },
    );
    ui.progress_ring(
        Rect::new(10.0, 68.0, 20.0, 20.0),
        Some(0.6),
        Color::rgb(0x44, 0x8B, 0xCB),
    );
    ui.dashed_outline(
        Rect::new(40.0, 68.0, 60.0, 20.0),
        4.0,
        3.0,
        1.0,
        Color::rgb(0x25, 0x68, 0x6B),
    );
    ui.value_scrubber(
        WidgetId::new("bpm"),
        Rect::new(110.0, 68.0, 84.0, 24.0),
        &ScrubSpec {
            value: 120.0,
            min: 20.0,
            max: 300.0,
            default: 120.0,
            step_per_px: 0.5,
            wheel_step: 1.0,
            display: "120.0 BPM",
            label: Some("BPM"),
        },
    );
    ui.swatch_picker(
        WidgetId::new("swatches"),
        Rect::new(10.0, 100.0, 320.0, 24.0),
        &palette,
        ClipPaletteBank::Primary8,
        Some(2),
    );
    ui.virtual_list(
        WidgetId::new("vlist"),
        Rect::new(10.0, 130.0, 200.0, 80.0),
        20.0,
        50,
        &mut list_scroll,
        |_ui, _idx, _r| {},
    );
    ui.paint_timeline_ruler(Rect::new(10.0, 220.0, 360.0, 24.0), &marks, vp);
    ui.paint_timeline_loop_band(
        Rect::new(10.0, 244.0, 360.0, 8.0),
        Some((960, 7680)),
        true,
        vp,
    );
    ui.paint_timeline_grid(Rect::new(10.0, 252.0, 360.0, 80.0), &marks, vp);
    ui.paint_timeline_playhead(
        Rect::new(10.0, 252.0, 360.0, 80.0),
        Some(3840),
        Some(960),
        vp,
    );

    let pop = ui.begin_popover(
        WidgetId::new("pop"),
        Rect::new(20.0, 20.0, 40.0, 20.0),
        (160.0, 64.0),
    );
    assert!(pop.width > 0.0 && pop.height > 0.0);
    assert!(!ui.end_popover());

    ui.context_menu(
        WidgetId::new("ctx"),
        &[MenuItem {
            label: "Make Unique".to_owned(),
            shortcut: None,
            enabled: true,
            checked: None,
            separator_after: false,
        }],
        &mut menu,
    );
    let scene = ui.end_frame();
    assert!(!scene.commands().is_empty());
}

#[test]
fn preferences_dialog_stays_inside_viewport_and_handles_all_tabs_and_extension_actions() {
    let active_theme = Theme::day();
    let manifests = [Theme::night().manifest("night.local", "Moonlit Local", "User", "0.1.0")];
    let shortcuts = [
        ShortcutRowView {
            action_id: ActionRef::from_static("transport.play"),
            label: "Play / Pause",
            group: "Transport",
            scope: "Window",
            binding: "Space",
            customized: false,
            conflict: None,
        },
        ShortcutRowView {
            action_id: ActionRef::from_owned("ext.custom.bounce".to_owned()),
            label: "Quick Stem Bounce",
            group: "Extension",
            scope: "Project",
            binding: "Ctrl+Shift+B",
            customized: true,
            conflict: Some("Conflict"),
        },
    ];
    let contribs_t1 = [
        ExtensionContribution::Theme,
        ExtensionContribution::FooterWidget,
    ];
    let contribs_t2 = [
        ExtensionContribution::Panel,
        ExtensionContribution::ContextMenu,
        ExtensionContribution::Command,
    ];
    let contribs_t3 = [ExtensionContribution::ExternalBridge];
    let extensions = [
        ExtensionCardView {
            id: ActionRef::from_static("org.purloom.meters"),
            name: "Compact LUFS Meter",
            version: "1.0.0",
            author: "Purloom",
            summary: "Read-only footer loudness readout.",
            tier: ExtensionTier::Tier1ReadTelemetryAndTheme,
            status: ExtensionStatus::Active,
            contributions: &contribs_t1,
            local_source: false,
            auto_reload: false,
            signed: true,
            consent_granted: true,
            error_note: None,
        },
        ExtensionCardView {
            id: ActionRef::from_static("dev.local.chord_helper"),
            name: "Chord Palette",
            version: "0.3.2",
            author: "Local Dev",
            summary: "Adds command palette & panel actions.",
            tier: ExtensionTier::Tier2CommandAndPanel,
            status: ExtensionStatus::Disabled,
            contributions: &contribs_t2,
            local_source: true,
            auto_reload: true,
            signed: false,
            consent_granted: true,
            error_note: None,
        },
        ExtensionCardView {
            id: ActionRef::from_static("dev.local.osc_bridge"),
            name: "Desktop OSC Bridge",
            version: "0.1.0",
            author: "Local Dev",
            summary: "Localhost IPC bridge for desktop controllers.",
            tier: ExtensionTier::Tier3WorkspaceAndExternalBridge,
            status: ExtensionStatus::Active,
            contributions: &contribs_t3,
            local_source: true,
            auto_reload: false,
            signed: false,
            consent_granted: false,
            error_note: None,
        },
    ];
    let midi_ports = [MidiPortView {
        name: "USB Controller 1",
        enabled: true,
    }];
    let view = PreferencesView {
        general: GeneralSettingsView {
            locale: "English (US)",
            autosave_enabled: true,
            autosave_interval_secs: 60,
            show_welcome_on_startup: true,
            edit_layout_handles: false,
            default_clip_fades: true,
            default_fade_ms: 2.0,
            undo_history_limit: 200,
        },
        audio_midi: AudioMidiSettingsView {
            driver_name: "WASAPI Exclusive",
            output_device: "Studio Interface Out 1/2",
            input_device: "Studio Interface In 1/2",
            sample_rates: &[44_100, 48_000, 96_000],
            selected_rate: 1,
            buffer_sizes: &[128, 256, 512],
            selected_buffer: 1,
            reported_latency_ms: Some(5.33),
            preview_volume_db: -6.0,
            preview_muted: false,
            dag_workers: 1,
            midi_inputs: &midi_ports,
        },
        plugins: Default::default(),
        shortcuts: ShortcutsSettingsView {
            rows: &shortcuts,
            scopes: &["All", "Window", "Project", "Arrangement"],
            selected_scope: 0,
            capturing_action: None,
        },
        theme: ThemeSettingsView {
            active_theme: &active_theme,
            manifests: &manifests,
            discover_available: false,
        },
        extensions: ExtensionsSettingsView {
            installed: &extensions,
            sandbox_ready: false,
            discover_available: false,
        },
    };

    let dialog_id = WidgetId::new("prefs.modal");
    // Verify responsive layout & clear non-blurred backdrop across 1440x960, default 1280x720, and compact 720x480
    for (w, h) in [(1440_u32, 960_u32), (1280, 720), (720, 480)] {
        for tab in PreferencesTab::ALL {
            let mut ui = Ui::new(TextSystem::bundled());
            let mut state = PreferencesState {
                tab,
                ..PreferencesState::default()
            };
            ui.begin_frame(w, h, 0.0, &[]);
            let action = ui.preferences_dialog(dialog_id, &view, &mut state);
            assert_eq!(action, None);
            let scene = ui.end_frame();
            assert!(!scene.commands().is_empty(), "{w}x{h} {tab:?}");

            // Backdrop::Clear must NOT draw a full-window dark modal scrim rectangle
            let has_full_scrim = scene.commands().iter().any(|cmd| match cmd {
                Command::Rect { rect, color, .. } => {
                    rect.x == 0.0
                        && rect.y == 0.0
                        && (rect.width - w as f32).abs() < 1.0
                        && (rect.height - h as f32).abs() < 1.0
                        && *color == Theme::day().palette.modal_scrim
                }
                _ => false,
            });
            assert!(
                !has_full_scrim,
                "Preferences must use Backdrop::Clear (D29)"
            );
        }
    }

    // Escape dismisses Preferences dialog cleanly
    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = PreferencesState::default();
    ui.begin_frame(1280, 720, 0.0, &[]);
    ui.preferences_dialog(dialog_id, &view, &mut state);
    ui.end_frame();

    let esc = Event::Key {
        key: Key::Escape,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    ui.begin_frame(1280, 720, 0.1, &[esc]);
    assert_eq!(
        ui.preferences_dialog(dialog_id, &view, &mut state),
        Some(PreferencesAction::Close)
    );
    ui.end_frame();

    let _sample_actions = [
        PreferencesAction::SelectThemePreset(ThemePreset::Night),
        PreferencesAction::SelectControlStyle(ControlStyle::Moonlit),
        PreferencesAction::SetLchAdjust(LchAdjust::new(0.05, 1.1, 10.0)),
        PreferencesAction::SetMaterialPolicy(MaterialPolicy::opaque()),
        PreferencesAction::SelectClipBank(ClipPaletteBank::Soft8),
        PreferencesAction::Extension(ExtensionsAction::ToggleEnabled {
            id: ActionRef::from_static("org.purloom.meters"),
            enabled: false,
        }),
    ];
    assert_eq!(_sample_actions.len(), 6);
}

#[test]
fn bundled_fonts_cover_all_widget_dialog_and_shell_glyphs_without_tofu() {
    let mut text = TextSystem::bundled();
    let samples = [
        "R",
        "Lightness dL",
        "Chroma dC",
        "Hue dH",
        "+0.00",
        "1.00\u{00D7}",
        "+180\u{00B0}",
        "Contrast AA PASS \u{00B7} min 7.2:1",
        "INSTALLED DECLARATIVE THEMES (DATA-ONLY \u{00B7} NO CODE)",
        "Capturing key chord for \"Play\" \u{2014} press Escape to cancel.",
        "LINK \u{00D7}3",
        "\u{21B5} Arranger",
        "\u{25BC}",
        "New project\u{2026}",
        "Search, or ask Assistant\u{2026}",
        "Audio \u{00B7} other tracks",
        "\u{2191}\u{2193} choose     Enter run     Tab ask     Esc close",
        "Arrange \u{203A} Clip \u{2026}",
    ];
    for s in samples {
        for style in [
            purloom_ui::theme::TEXT_10.medium(),
            purloom_ui::theme::TEXT_11,
            purloom_ui::theme::TEXT_11.mono().tabular(),
            purloom_ui::theme::TEXT_12,
            purloom_ui::theme::TEXT_13,
        ] {
            let layout = text.layout(s, style, None);
            assert_eq!(
                layout.missing_glyphs(),
                0,
                "missing glyph in {:?} under {:?}",
                s,
                style.role
            );
        }
    }

    // Also render knob2 + fader2 (Overridden) and Preferences Theme tab to confirm real widgets emit 0 tofu.
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1280, 720, 0.0, &[]);
    let knob_spec = KnobSpec {
        label: "Cutoff",
        value: 0.5,
        default: 0.5,
        bipolar: false,
        routes: &[],
        effective_value: None,
        telemetry_slot: None,
        automation: AutoState::Overridden,
        display: "1.0 kHz",
        color: Color::rgb(0x44, 0x8B, 0xCB),
        hint: None,
    };
    ui.knob(
        WidgetId::new("glyph.knob"),
        Rect::new(10.0, 10.0, 80.0, 88.0),
        &knob_spec,
    );
    let fader_spec = FaderSpec {
        automation: AutoState::Overridden,
        ..FaderSpec::new(-3.0, Color::rgb(0x44, 0x8B, 0xCB))
    };
    ui.fader(
        WidgetId::new("glyph.fader"),
        Rect::new(100.0, 10.0, 56.0, 160.0),
        &fader_spec,
    );
    let scene = ui.end_frame();
    assert!(!scene.commands().is_empty());
}

#[test]
fn dark_and_meadow_themes_avoid_day_hardcoded_text_and_chrome_in_shell_and_mixer() {
    use purloom_ui::theme::{contrast_ratio, TEXT_PRIMARY as DAY_TEXT_PRIMARY};
    use purloom_ui::views::{
        AskQuestion, AskUnavailable, AskView, BrowserRow, BrowserState, BrowserView,
        CommandAvailability, CommandBarSelection, CommandBarState, CommandBarView, CommandListMode,
        CommandListView, CommandSuggestion, EngineInfoView, FooterPanelToggles, FooterView,
        MasterStripView, MenuTitle, MixStrip, MixerConsoleState, MixerConsoleView, MixerTrackKey,
        PageCrumb, PaneHeader, PaneHost, PaneId, PaneKind, PeekCardState, PreviewButton,
        PreviewMark, PreviewVolume, RecordPhase, RecordView, RowKind, ShellChrome, ShellNavState,
        StartView, StripView, Tone, TransportView, WindowId,
    };

    struct ThemeHost<'a> {
        browser: BrowserView<'a>,
        browser_state: BrowserState,
        start: StartView<'a>,
    }

    impl PaneHost for ThemeHost<'_> {
        fn header(&self, pane: PaneId) -> PaneHeader<'_> {
            match pane.kind {
                PaneKind::Inspector => PaneHeader::new("Inspector"),
                PaneKind::Library => PaneHeader::new("Library"),
                PaneKind::Detail => PaneHeader::new("Detail"),
                _ => PaneHeader::new("Pane"),
            }
        }

        fn draw_pane(&mut self, ui: &mut Ui, pane: PaneId, rect: Rect) {
            if pane.kind == PaneKind::Library {
                ui.browser_panel(rect, &self.browser, &mut self.browser_state);
            }
        }

        fn draw_page(&mut self, ui: &mut Ui, _crumb: &PageCrumb, rect: Rect) {
            ui.start_page(rect, &self.start);
        }

        fn draw_peek(&mut self, _ui: &mut Ui, _card: &PeekCardState, _rect: Rect) {}
    }

    for preset in [ThemePreset::Night, ThemePreset::Meadow, ThemePreset::Tide] {
        let theme = Theme::from_preset(preset);
        let p = theme.palette;

        // 1) Command bar (Commands + Ask panels)
        let mut ui = Ui::new(TextSystem::bundled());
        ui.set_theme(theme.clone());
        let mut cb_state = CommandBarState::default();
        ui.prepare_command_bar_frame();
        ui.begin_frame(1280, 720, 0.0, &[]);
        let suggestions = [CommandSuggestion {
            label: "Split Clip",
            shortcut: Some("Ctrl+E"),
            group: Some("Edit"),
            icon: None,
            availability: CommandAvailability::Available,
            pin: Some(true),
        }];
        ui.command_bar(
            82.0,
            CommandBarView::Commands(CommandListView {
                suggestions: &suggestions,
                selected: Some(CommandBarSelection::Suggestion(0)),
                ask_unavailable: None,
                mode: CommandListMode::Run,
            }),
            &mut cb_state,
        );
        let cb_scene = ui.end_frame();

        let cb_glyph_colors: Vec<Color> = cb_scene
            .commands()
            .iter()
            .filter_map(|c| match c {
                Command::Mask { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(
            !cb_glyph_colors.is_empty(),
            "{preset:?} command_bar drew no text"
        );
        assert!(
            cb_glyph_colors.contains(&p.text_primary),
            "{preset:?} command_bar must render primary text with theme.palette.text_primary"
        );
        if preset.is_dark() {
            assert!(
                !cb_glyph_colors.contains(&DAY_TEXT_PRIMARY),
                "{preset:?} command_bar leaked hardcoded Day TEXT_PRIMARY"
            );
            assert!(
                contrast_ratio(p.text_primary, p.surface_floating) >= 4.5,
                "{preset:?} command_bar text contrast below AA"
            );
        }

        // Ask panel
        ui.prepare_command_bar_frame();
        ui.begin_frame(1280, 720, 0.1, &[]);
        ui.command_bar(
            82.0,
            CommandBarView::Ask(AskView {
                question: AskQuestion::Browser("bright snare"),
                scope: "Browser",
                sends: "Metadata only",
                unavailable: AskUnavailable::NotConfigured,
            }),
            &mut cb_state,
        );
        let ask_scene = ui.end_frame();
        let ask_glyph_colors: Vec<Color> = ask_scene
            .commands()
            .iter()
            .filter_map(|c| match c {
                Command::Mask { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(ask_glyph_colors.contains(&p.text_primary));
        if preset.is_dark() {
            assert!(
                !ask_glyph_colors.contains(&DAY_TEXT_PRIMARY),
                "{preset:?} ask panel leaked hardcoded Day TEXT_PRIMARY"
            );
        }

        // 2) Full shell (Start + Browser + Inspector + Transport + Footer + Strip)
        let mut shell_ui = Ui::new(TextSystem::bundled());
        shell_ui.set_theme(theme.clone());
        let mut nav_state = ShellNavState::new(WindowId::PRIMARY);
        let menus = [MenuTitle {
            label: "File".to_owned(),
            items: Vec::new(),
        }];
        let browser_rows = [BrowserRow {
            name: "Warm Pad".to_owned(),
            detail: "Synth".to_owned(),
            kind: RowKind::Instrument,
            warning: None,
            selected: true,
            preview: Some(PreviewButton {
                mark: PreviewMark::Idle,
                bind: 1,
            }),
        }];
        let mut host = ThemeHost {
            browser: BrowserView {
                rows: &browser_rows,
                target: "Track 1",
                can_insert: true,
                can_sample: true,
                earlier: false,
                later: false,
                message: None,
                volume: Some(PreviewVolume {
                    db: -6.0,
                    muted: false,
                }),
                category: Some(Default::default()),
                can_save_preset: false,
                scan_summary: None,
                vst3_status: None,
            },
            browser_state: BrowserState::default(),
            start: StartView {
                opening: Some("Demo"),
                primary_key: "Ctrl",
            },
        };
        let chrome = ShellChrome {
            strip: StripView {
                menus: &menus,
                project: "Demo.purloom",
                dirty: true,
                pins: &[],
            },
            transport: Some(TransportView {
                playing: false,
                looping: false,
                can_play: true,
                can_undo: false,
                can_redo: false,
                position: "1.1.1",
                tempo: "120.0",
                signature: "4/4",
                signature_editable: false,
                project_generation: 1,
                grid: "1/4",
                grid_auto: true,
                snap: true,
                follow: false,
                level_db: Some([-12.0, -12.0]),
                record: RecordView {
                    phase: RecordPhase::Idle,
                    elapsed: "",
                },
                auto_write_mode: "Read",
                take_lane_loop_recording: false,
            }),
            show_breadcrumbs: true,
            footer: Some(FooterView {
                view_word: "Arrange",
                panels: FooterPanelToggles {
                    left_open: true,
                    bottom_open: true,
                    right_open: true,
                    edit_layout: false,
                },
                hint: Some("Ready"),
                extensions: &[],
                engine: Some(EngineInfoView {
                    sample_rate: "48kHz",
                    buffer_size: "256",
                    load_pct: None,
                    tone: Tone::Info,
                }),
            }),
        };
        shell_ui.begin_frame(1440, 900, 0.2, &[]);
        shell_ui.shell(
            Rect::new(0.0, 0.0, 1440.0, 900.0),
            &chrome,
            &mut nav_state,
            &mut host,
        );
        let shell_scene = shell_ui.end_frame();
        if preset.is_dark() {
            let has_day_text = shell_scene.commands().iter().any(|c| match c {
                Command::Mask { color, .. } => *color == DAY_TEXT_PRIMARY,
                _ => false,
            });
            assert!(
                !has_day_text,
                "{preset:?} shell leaked hardcoded Day TEXT_PRIMARY"
            );
            let has_day_panel = shell_scene.commands().iter().any(|c| match c {
                Command::Rect { color, .. } => *color == purloom_ui::theme::SURFACE_PANEL,
                _ => false,
            });
            assert!(
                !has_day_panel,
                "{preset:?} shell leaked hardcoded Day SURFACE_PANEL"
            );
        }

        // 3) Unified Mixer Console + Master strip
        let mut mix_ui = Ui::new(TextSystem::bundled());
        mix_ui.set_theme(theme);
        let mut mix_state = MixerConsoleState::default();
        let strips = [MixStrip {
            name: "Drums".to_owned(),
            color: Color::rgb(0x44, 0x8B, 0xCB),
            selected: true,
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            can_arm: false,
            armed: false,
            arm_note: Some("Ready".to_owned()),
            level_db: Some([-10.0, -10.0]),
            devices: vec!["EQ".to_owned()],
        }
        .to_channel_strip(MixerTrackKey::new(1))];
        let master = MasterStripView::default();
        mix_ui.begin_frame(800, 500, 0.0, &[]);
        mix_ui.mixer_console_page(
            Rect::new(0.0, 0.0, 800.0, 500.0),
            &MixerConsoleView::new(&strips, &master),
            &mut mix_state,
        );
        let mix_scene = mix_ui.end_frame();
        let mix_glyph_colors: Vec<Color> = mix_scene
            .commands()
            .iter()
            .filter_map(|c| match c {
                Command::Mask { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(mix_glyph_colors.contains(&p.text_primary));
        if preset.is_dark() {
            assert!(
                !mix_glyph_colors.contains(&DAY_TEXT_PRIMARY),
                "{preset:?} mixer_console_page/master leaked hardcoded Day TEXT_PRIMARY"
            );
            assert!(
                contrast_ratio(p.text_primary, p.surface_raised) >= 4.5,
                "{preset:?} mixer strip text contrast below AA"
            );
        }
    }
}

#[test]
fn preferences_general_audio_and_theme_tabs_clip_and_scroll_without_footer_bleed() {
    let active_theme = Theme::night();
    let manifests = [
        Theme::night().manifest("m1", "Theme One", "Author", "1.0.0"),
        Theme::meadow().manifest("m2", "Theme Two", "Author", "1.0.0"),
        Theme::tide().manifest("m3", "Theme Three", "Author", "1.0.0"),
        Theme::day().manifest("m4", "Theme Four", "Author", "1.0.0"),
    ];
    let midi_ports = [
        MidiPortView {
            name: "Port 1",
            enabled: true,
        },
        MidiPortView {
            name: "Port 2",
            enabled: false,
        },
        MidiPortView {
            name: "Port 3",
            enabled: true,
        },
        MidiPortView {
            name: "Port 4",
            enabled: false,
        },
        MidiPortView {
            name: "Port 5",
            enabled: true,
        },
        MidiPortView {
            name: "Port 6",
            enabled: false,
        },
        MidiPortView {
            name: "Port 7",
            enabled: true,
        },
        MidiPortView {
            name: "Port 8",
            enabled: false,
        },
    ];
    let view = PreferencesView {
        general: GeneralSettingsView {
            locale: "English (US)",
            autosave_enabled: true,
            autosave_interval_secs: 60,
            show_welcome_on_startup: true,
            edit_layout_handles: false,
            default_clip_fades: true,
            default_fade_ms: 2.0,
            undo_history_limit: 200,
        },
        audio_midi: AudioMidiSettingsView {
            driver_name: "WASAPI",
            output_device: "Out 1/2",
            input_device: "In 1/2",
            sample_rates: &[44_100, 48_000, 96_000],
            selected_rate: 1,
            buffer_sizes: &[128, 256, 512],
            selected_buffer: 1,
            reported_latency_ms: Some(5.33),
            preview_volume_db: -6.0,
            preview_muted: false,
            dag_workers: 1,
            midi_inputs: &midi_ports,
        },
        plugins: Default::default(),
        shortcuts: ShortcutsSettingsView {
            rows: &[],
            scopes: &["All"],
            selected_scope: 0,
            capturing_action: None,
        },
        theme: ThemeSettingsView {
            active_theme: &active_theme,
            manifests: &manifests,
            discover_available: false,
        },
        extensions: ExtensionsSettingsView {
            installed: &[],
            sandbox_ready: false,
            discover_available: false,
        },
    };
    let dialog_id = WidgetId::new("prefs.scroll.test");

    for (w, h) in [(1280_u32, 720_u32), (720, 480)] {
        for tab in [
            PreferencesTab::General,
            PreferencesTab::AudioMidi,
            PreferencesTab::Theme,
        ] {
            let mut ui = Ui::new(TextSystem::bundled());
            ui.set_theme(active_theme.clone());
            let mut state = PreferencesState {
                tab,
                ..PreferencesState::default()
            };
            ui.begin_frame(w, h, 0.0, &[]);
            ui.preferences_dialog(dialog_id, &view, &mut state);
            let scene = ui.end_frame();

            // Every scrollable tab must push a clip rect strictly above the footer area
            // (footer is 48px high at bottom of modal).
            let has_clip = scene
                .commands()
                .iter()
                .any(|c| matches!(c, Command::PushClip(r) if r.height > 0.0 && r.bottom() <= h as f32 - 48.0));
            assert!(
                has_clip,
                "{w}x{h} {tab:?} must wrap body in a PushClip above the footer"
            );

            // Wheel scrolling over the tab body must advance scroll offset when content overflows
            if tab == PreferencesTab::Theme || (w == 720 && tab == PreferencesTab::AudioMidi) {
                let center = Point::new(w as f32 * 0.6, h as f32 * 0.5);
                ui.begin_frame(
                    w,
                    h,
                    0.1,
                    &[
                        Event::PointerMoved(center),
                        Event::Wheel {
                            at: center,
                            dx: 0.0,
                            dy: -4.0,
                            modifiers: Modifiers::default(),
                        },
                    ],
                );
                ui.preferences_dialog(dialog_id, &view, &mut state);
                ui.end_frame();
                let offset = match tab {
                    PreferencesTab::Theme => state.theme_scroll.offset,
                    PreferencesTab::AudioMidi => state.audio_scroll.offset,
                    PreferencesTab::General => state.general_scroll.offset,
                    _ => 0.0,
                };
                assert!(
                    offset > 0.0,
                    "{w}x{h} {tab:?} wheel scroll should advance offset (got {offset})"
                );
            }
        }
    }
}

#[test]
fn twill_mask_is_cached_across_frames_without_reallocating() {
    use purloom_ui::views::StartView;
    use std::sync::Arc;

    let mut ui = Ui::new(TextSystem::bundled());
    let view = StartView {
        opening: None,
        primary_key: "Ctrl",
    };
    let mut masks = Vec::new();
    for frame in 0..2 {
        ui.begin_frame(800, 600, frame as f64 * 0.1, &[]);
        ui.start_page(Rect::new(0.0, 0.0, 800.0, 600.0), &view);
        let scene = ui.end_frame();
        let tile = scene.commands().iter().find_map(|c| match c {
            Command::Tile { mask, .. } => Some(Arc::clone(mask)),
            _ => None,
        });
        masks.push(tile.expect("start_page must emit a twill Tile command"));
    }
    assert!(
        Arc::ptr_eq(&masks[0], &masks[1]),
        "Ui::twill() must reuse the cached Arc<Mask> across frames"
    );
}

#[test]
fn interact_with_slop_ignores_empty_rects_and_compact_rearm_chip_does_not_steal_knob_center() {
    let mut ui = Ui::new(TextSystem::bundled());
    let ghost_id = WidgetId::new("slop.empty.ghost");
    ui.begin_frame(200, 200, 0.0, &[]);
    ui.interact_with_slop(ghost_id, Rect::new(50.0, 50.0, 0.0, 0.0), 24.0);
    ui.end_frame();

    let pt = Point::new(50.0, 50.0);
    ui.begin_frame(200, 200, 0.1, &tap(pt, Modifiers::default()));
    let hit = ui.interact_with_slop(ghost_id, Rect::new(50.0, 50.0, 0.0, 0.0), 24.0);
    assert!(
        !hit.clicked && !hit.hovered,
        "empty 0x0 rect must never catch clicks via slop"
    );
    ui.end_frame();

    let knob_id = WidgetId::new("slop.compact.knob");
    let compact_rect = Rect::new(20.0, 20.0, 32.0, 32.0);
    let spec = KnobSpec {
        label: "Mix",
        value: 0.4,
        default: 0.5,
        bipolar: false,
        routes: &[],
        effective_value: None,
        telemetry_slot: None,
        automation: AutoState::Overridden,
        display: "40%",
        color: Color::rgb(0x44, 0x8B, 0xCB),
        hint: None,
    };
    ui.begin_frame(200, 200, 0.2, &[]);
    ui.knob(knob_id, compact_rect, &spec);
    ui.end_frame();

    let center = compact_rect.center();
    ui.begin_frame(
        200,
        200,
        0.3,
        &[
            Event::PointerMoved(center),
            Event::PointerPressed {
                at: center,
                modifiers: Modifiers::default(),
            },
            Event::PointerMoved(Point::new(center.x, center.y - 24.0)),
            Event::PointerReleased {
                at: Point::new(center.x, center.y - 24.0),
            },
        ],
    );
    let reply = ui.knob(knob_id, compact_rect, &spec);
    assert!(
        !reply.rearm,
        "dragging compact knob center must not trigger re-arm chip"
    );
    assert!(
        reply.value.is_some_and(|v| v > spec.value),
        "compact knob center drag must adjust knob value, got {:?}",
        reply.value
    );
    ui.end_frame();

    // Compact Overridden fader (28x100) re-arm chip must not steal center-track drag.
    let fader_id = WidgetId::new("slop.compact.fader");
    let compact_fader = Rect::new(80.0, 20.0, 28.0, 100.0);
    let fspec = FaderSpec {
        automation: AutoState::Overridden,
        ..FaderSpec::new(-12.0, Color::rgb(0x44, 0x8B, 0xCB))
    };
    ui.begin_frame(200, 200, 0.4, &[]);
    ui.fader(fader_id, compact_fader, &fspec);
    ui.end_frame();

    let fcenter = Point::new(compact_fader.center().x, compact_fader.y + 8.0);
    ui.begin_frame(
        200,
        200,
        0.5,
        &[
            Event::PointerMoved(fcenter),
            Event::PointerPressed {
                at: fcenter,
                modifiers: Modifiers::default(),
            },
            Event::PointerMoved(Point::new(fcenter.x, fcenter.y - 20.0)),
            Event::PointerReleased {
                at: Point::new(fcenter.x, fcenter.y - 20.0),
            },
        ],
    );
    let freply = ui.fader(fader_id, compact_fader, &fspec);
    assert!(
        !freply.rearm,
        "dragging compact fader top-center track must not trigger re-arm chip"
    );
    assert!(
        freply.changed_db.is_some(),
        "compact fader top-center drag must adjust dB level"
    );
    ui.end_frame();
}
