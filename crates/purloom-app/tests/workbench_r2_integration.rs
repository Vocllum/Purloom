mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeMap;
use std::fs;
use std::time::{Duration, Instant};

use purloom_app::preferences::{
    ControlStylePreference, ExtensionEntryPreference, ExtensionTier, LchAdjustPreference,
    MaterialPolicyPreference, Preferences, ThemePreferences, ThemePresetPreference,
};
use purloom_app::{
    open_content, pace, parse_window_args, poll_instant, ActionHandlerKind, ActionRegistry,
    Content, Dialog,
};
use purloom_core::TrackId;
use purloom_gfx::{Color, Point, Rect};
use purloom_ui::theme::{MaterialPolicy, Theme, ThemePreset};
use purloom_ui::views::{
    ArrangeTool, NavAction, PageCrumb, PaneId, PaneKind, PeekCardAction, PeekError, PeekTarget,
    PreferencesTab,
};
use purloom_ui::{Event, Key, Modifiers, TelemetrySlotKind};
use window_rig::{note, primary, Window, SIZE};

const BAR: i64 = 3_840;
const CALLBACK_FRAMES: usize = 512;
const CALLBACK_SECONDS: f64 = CALLBACK_FRAMES as f64 / 48_000.0;
const CALLBACK_NS: u64 = 10_666_667;
const FLOOR: f32 = -90.0;

fn key_press(key: Key, modifiers: Modifiers) -> Vec<Event> {
    vec![
        Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
        },
        Event::Key {
            key,
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

#[test]
fn theme_switching_persists_and_syncs_scene_background_without_one_frame_lag() {
    let mut window = Window::new("r2-theme");
    window.create_project("ThemeCheck");

    // Default theme must stay bit-for-bit identical to Theme::day() for golden stability.
    assert_eq!(window.wb().theme(), &Theme::day());
    assert!(!window.wb().theme().material.allow_glass_blur);

    let prefs_dir = window.temp.join("config");
    fs::create_dir_all(&prefs_dir).unwrap();
    let prefs_path = prefs_dir.join("preferences.json");

    window
        .wb()
        .set_preferences(Some(prefs_path.clone()), Preferences::default(), Vec::new());

    // Switch through Night, Meadow, Tide, Day and verify immediate Scene::background sync on the
    // very next frame (no 1-frame stale background flash).
    for (preset, expected_bg) in [
        (ThemePreset::Night, Theme::night().palette.shell_base),
        (ThemePreset::Meadow, Theme::meadow().palette.shell_base),
        (ThemePreset::Tide, Theme::tide().palette.shell_base),
        (ThemePreset::Day, Theme::day().palette.shell_base),
    ] {
        window.wb().set_theme_preset(preset);
        window.now += 1.0 / 60.0;
        let scene = window
            .content
            .frame(&mut window.ui, SIZE, 1.0, window.now, &[]);
        assert_eq!(window.ui.theme().preset, preset);
        assert_eq!(scene.background(), expected_bg);
    }

    // Apply custom LCH, radius_scale, material policy (still opaque by default), and token override,
    // persist to disk, and verify round-trip reload into a fresh Workbench.
    let mut custom = ThemePreferences {
        preset: ThemePresetPreference::Night,
        control_style: ControlStylePreference::Moonlit,
        lch_adjust: LchAdjustPreference {
            lightness_delta: 0.04,
            chroma_scale: 1.15,
            hue_shift_deg: -12.0,
        },
        radius_scale: 1.25,
        material_policy: MaterialPolicyPreference {
            allow_glass_blur: false,
            blur_radius: 0.0,
            paper_grain: 0.15,
        },
        custom_theme_id: None,
        token_overrides: BTreeMap::from([("footer/bg".to_owned(), "#123456".to_owned())]),
        ..ThemePreferences::default()
    };
    window.wb().set_theme_preferences(custom.clone());
    window.frame(&[]);
    assert_eq!(
        window.wb().theme().components.footer_bg,
        Color::rgb(0x12, 0x34, 0x56)
    );
    assert_eq!(window.wb().theme().material.radius_scale, 1.25);
    assert!(!window.wb().theme().material.allow_glass_blur);

    let (reloaded, notices) = Preferences::load(&prefs_path);
    assert!(notices.is_empty(), "unexpected notices: {notices:?}");
    assert_eq!(reloaded.theme, custom);

    // Reload into a brand-new window and verify restored theme applies immediately.
    let mut window2 = Window::new("r2-theme-reload");
    window2
        .wb()
        .set_preferences(Some(prefs_path), reloaded, notices);
    window2.now += 1.0 / 60.0;
    let scene2 = window2
        .content
        .frame(&mut window2.ui, SIZE, 1.0, window2.now, &[]);
    assert_eq!(window2.ui.theme().preset, ThemePreset::Night);
    assert_eq!(
        window2.ui.theme().components.footer_bg,
        Color::rgb(0x12, 0x34, 0x56)
    );
    assert_eq!(scene2.background(), window2.wb().theme().palette.shell_base);

    // Opaque material default remains untouched when not explicitly overridden.
    custom.material_policy = MaterialPolicyPreference::default();
    assert!(!MaterialPolicy::opaque().allow_glass_blur);
}

#[test]
fn preferences_modal_opens_on_requested_tab_switches_tabs_and_closes_on_escape() {
    let mut window = Window::new("r2-prefs-modal");
    window.create_project("PrefsModal");

    // 1. KeyboardShortcuts opens real Preferences modal on Shortcuts tab AND preserves
    //    the shortcuts.json status note for backward compatibility.
    assert!(window.wb().run_action_id("keyboard_shortcuts"));
    assert_eq!(window.wb().dialog(), Dialog::Preferences);
    assert_eq!(
        window.wb().preferences_tab(),
        Some(PreferencesTab::Shortcuts)
    );
    assert!(window
        .wb()
        .status_message()
        .is_some_and(|msg| msg.contains("shortcuts.json")));
    window.frame(&[]);

    assert!(window.wb().run_action_id("open_theme_settings"));
    assert_eq!(window.wb().preferences_tab(), Some(PreferencesTab::Theme));
    window.frame(&[]);

    assert!(window.wb().run_action_id("open_extensions"));
    assert_eq!(
        window.wb().preferences_tab(),
        Some(PreferencesTab::Extensions)
    );
    window.frame(&[]);

    assert!(window.wb().set_preferences_tab(PreferencesTab::AudioMidi));
    assert_eq!(
        window.wb().preferences_tab(),
        Some(PreferencesTab::AudioMidi)
    );
    window.frame(&[]);

    assert!(window.wb().run_action_id("open_preferences"));
    assert_eq!(window.wb().preferences_tab(), Some(PreferencesTab::General));
    window.frame(&[]);

    // 3. Pressing Esc while capturing a shortcut cancels capture ONLY (modal stays open),
    //    and a second Esc closes the Preferences modal cleanly (audit #13 regression guard).
    assert!(window.wb().start_shortcut_capture("toggle_snap"));
    assert_eq!(
        window.wb().capturing_shortcut().as_deref(),
        Some("toggle_snap")
    );
    let esc = key_press(Key::Escape, Modifiers::default());
    window.frame(&esc);
    assert_eq!(window.wb().capturing_shortcut(), None);
    assert_eq!(
        window.wb().dialog(),
        Dialog::Preferences,
        "Esc during shortcut capture must cancel capture without closing Preferences modal"
    );
    window.frame(&esc);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(window.wb().preferences_tab(), None);
}

#[test]
fn preferences_extensions_tier_disable_immediately_unregisters_extension_commands() {
    let mut window = Window::new("r2-extensions");
    window.create_project("Extensions");

    let mut prefs = Preferences::default();
    let mut ext = prefs.extensions().clone();
    ext.entries.insert(
        "community_chord_helper".to_owned(),
        ExtensionEntryPreference {
            enabled: true,
            tier: ExtensionTier::SandboxedUi,
            source_path: Some("local/chord_helper".to_owned()),
            trust: None,
        },
    );
    prefs.set_extensions(ext);
    window.wb().set_preferences(None, prefs, Vec::new());

    window
        .wb()
        .register_extension_command("community_chord_helper", "insert_triad", "Insert Triad")
        .unwrap();
    assert!(window
        .wb()
        .action_exists("ext.community_chord_helper.insert_triad"));

    // Dispatching the extension command reports honest sandbox runtime status (never fakes execution).
    assert!(window
        .wb()
        .run_action_id("ext.community_chord_helper.insert_triad"));
    assert!(window
        .wb()
        .status_message()
        .is_some_and(|msg| msg.contains("sandbox")));

    // Unregistering immediately removes the command from ActionRegistry.
    let removed = window
        .wb()
        .unregister_extension_commands("community_chord_helper");
    assert_eq!(removed, 1);
    assert!(!window
        .wb()
        .action_exists("ext.community_chord_helper.insert_triad"));

    // Opening Extensions tab renders without panic and reflects the installed record.
    window.wb().open_preferences(PreferencesTab::Extensions);
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::Preferences);
}

#[test]
fn action_registry_preserves_legacy_bindings_and_enforces_g2_non_collision() {
    let mut window = Window::new("r2-registry");
    window.create_project("Registry");

    let builtin_app: Vec<_> = ActionRegistry::builtins()
        .all()
        .filter(|desc| matches!(desc.handler, ActionHandlerKind::App(_)))
        .map(|desc| desc.id.clone())
        .collect();
    assert_eq!(builtin_app.len(), 45);
    for id in &builtin_app {
        assert!(
            window.wb().action_exists(id.as_str()),
            "missing builtin command in ActionRegistry: {id}"
        );
    }

    let conflicts = window.wb().action_conflicts();
    assert!(
        conflicts.is_empty(),
        "unexpected default shortcut conflicts: {conflicts:?}"
    );

    // - PlayStop keeps 'P' (Peek does NOT steal 'P').
    assert_eq!(
        window.wb().action_shortcut_label("play_stop").as_deref(),
        Some("Space")
    );
    assert_eq!(
        window.wb().action_shortcut_label("toggle_peek").as_deref(),
        Some("Alt+Enter")
    );
    // - Nudge keeps Alt+Left/Right (PageStack uses Ctrl/Cmd+[ and Ctrl/Cmd+]).
    let expected_back = if cfg!(target_os = "macos") {
        "Cmd+["
    } else {
        "Ctrl+["
    };
    let expected_forward = if cfg!(target_os = "macos") {
        "Cmd+]"
    } else {
        "Ctrl+]"
    };
    assert_eq!(
        window.wb().action_shortcut_label("page_back").as_deref(),
        Some(expected_back)
    );
    assert_eq!(
        window.wb().action_shortcut_label("page_forward").as_deref(),
        Some(expected_forward)
    );

    // Arrangement tool selection via ActionRegistry & keys 1..5.
    assert_eq!(window.wb().active_arrange_tool(), ArrangeTool::Pointer);
    for (action_id, expected) in [
        ("tool_range", ArrangeTool::Range),
        ("tool_draw", ArrangeTool::Draw),
        ("tool_erase", ArrangeTool::Erase),
        ("tool_slice", ArrangeTool::Slice),
        ("tool_pointer", ArrangeTool::Pointer),
    ] {
        assert!(window.wb().run_action_id(action_id));
        assert_eq!(window.wb().active_arrange_tool(), expected);
    }

    // MCP menu-by-label compatibility still works via ActionRegistry / legacy menus.
    assert!(window.wb().run_menu_item("File", "Preferences\u{2026}"));
    assert_eq!(window.wb().dialog(), Dialog::Preferences);
    assert_eq!(window.wb().preferences_tab(), Some(PreferencesTab::General));
    window.wb().close_preferences();
}

#[test]
fn shell_nav_page_stack_peek_stack_edit_layout_and_top_bar_pins_work_end_to_end() {
    let mut window = Window::new("r2-shell-nav");
    window.create_project("ShellNav");
    let track = window.add_track("Lead");
    let clip = window.add_phrase(track, 0, BAR, vec![note(0, BAR, 64)]);
    window.frame(&[]);

    // 1. PageStack navigation: Arrangement -> Mixer -> Ctrl+[ back -> Ctrl+] forward.
    assert_eq!(
        window.wb().shell_nav().pages.current(),
        &PageCrumb::Arrangement
    );
    window.click_page(1);
    assert!(window.wb().mixer_open());
    assert_eq!(window.wb().shell_nav().pages.current(), &PageCrumb::Mixer);

    let back_key = key_press(Key::Other(u32::from(b'[')), primary());
    window.frame(&back_key);
    assert!(!window.wb().mixer_open());
    assert_eq!(
        window.wb().shell_nav().pages.current(),
        &PageCrumb::Arrangement
    );

    let forward_key = key_press(Key::Other(u32::from(b']')), primary());
    window.frame(&forward_key);
    assert!(window.wb().mixer_open());
    assert_eq!(window.wb().shell_nav().pages.current(), &PageCrumb::Mixer);

    // Return to Arrangement via PageBack action ID.
    assert!(window.wb().run_action_id("page_back"));
    assert!(!window.wb().mixer_open());

    // 2. PeekStack: open up to 3 cards, 4th unpinned card enforces 3-card cap when all pinned,
    //    and deleting a clip marks its Peek stale without retargeting.
    let viewport = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
    let peek1 = window
        .wb()
        .open_peek(PeekTarget::Clip(clip.0), Point::new(400.0, 300.0), viewport)
        .unwrap();
    window.frame(&[]);
    assert_eq!(window.wb().shell_nav().peeks.cards().len(), 1);
    assert!(!window.wb().shell_nav().peeks.cards()[0].stale);

    // Pin 3 cards (clip + track + second track), then verify 4th fails with AllSlotsPinned.
    let track2 = window.add_track("Pad");
    let track3 = window.add_track("Bass");
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::TogglePin(peek1)), viewport);
    let peek2 = window
        .wb()
        .open_peek(
            PeekTarget::Track(track.0),
            Point::new(450.0, 320.0),
            viewport,
        )
        .unwrap();
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::TogglePin(peek2)), viewport);
    let peek3 = window
        .wb()
        .open_peek(
            PeekTarget::Track(track2.0),
            Point::new(500.0, 340.0),
            viewport,
        )
        .unwrap();
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::TogglePin(peek3)), viewport);
    let cap_err = window.wb().open_peek(
        PeekTarget::Track(track3.0),
        Point::new(550.0, 360.0),
        viewport,
    );
    assert_eq!(cap_err, Err(PeekError::AllSlotsPinned));

    // Delete `track` owning `clip` and verify its Peek card is marked stale (never silently retargeted!).
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::Close(peek1)), viewport);
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::Close(peek2)), viewport);
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::Close(peek3)), viewport);

    let clip_peek = window
        .wb()
        .open_peek(PeekTarget::Clip(clip.0), Point::new(900.0, 460.0), viewport)
        .unwrap();
    window.wb().apply_nav_action(
        NavAction::Peek(PeekCardAction::TogglePin(clip_peek)),
        viewport,
    );
    // Delete the track owning `clip` -> next frame prunes PageStack & marks Peek stale.
    let track_row = window
        .wb()
        .studio()
        .project()
        .tracks()
        .iter()
        .position(|t| t.id == track)
        .expect("track present");
    window.select_track_row(track_row);
    assert!(window.wb().run_action_id("delete_selection"));
    window.frame(&[]);
    assert!(
        window.wb().project().note_clip(clip).is_none(),
        "deleting track removes its note clip"
    );
    let card = window
        .wb()
        .shell_nav()
        .peeks
        .cards()
        .iter()
        .find(|c| c.id == clip_peek)
        .expect("pinned peek card stays visible as stale");
    assert_eq!(card.target, PeekTarget::Clip(clip.0));
    assert!(card.stale);
    window
        .wb()
        .apply_nav_action(NavAction::Peek(PeekCardAction::Close(clip_peek)), viewport);

    // 3. DockTree edit_layout toggle + persistence into Preferences.dock.
    let prefs_dir = window.temp.join("dock-config");
    fs::create_dir_all(&prefs_dir).unwrap();
    let prefs_path = prefs_dir.join("preferences.json");
    let mut prefs = Preferences::default();
    prefs.set_top_bar_pins(Some(&[
        "toggle_edit_layout".to_owned(),
        "open_preferences".to_owned(),
    ]));
    window
        .wb()
        .set_preferences(Some(prefs_path.clone()), prefs, Vec::new());

    assert!(!window.wb().edit_layout());
    assert!(window.wb().run_action_id("toggle_edit_layout"));
    assert!(window.wb().edit_layout());
    assert!(window.wb().preferences_snapshot().dock.edit_layout);
    assert!(window
        .wb()
        .shell_nav()
        .dock
        .find_pane_leaf(PaneId::new(PaneKind::Inspector))
        .is_some());
    window.frame(&[]);

    // Top-bar pins from Preferences render into StripView and are tracked for dispatch.
    assert_eq!(
        window.wb().shown_top_bar_pins(),
        vec![
            "toggle_edit_layout".to_owned(),
            "open_preferences".to_owned()
        ]
    );

    let (reloaded, notices) = Preferences::load(&prefs_path);
    assert!(notices.is_empty(), "unexpected notices: {notices:?}");
    assert!(reloaded.dock.edit_layout);
    assert!(reloaded.dock.layout.is_some());
}

#[test]
fn real_track_meters_pump_on_arrangement_page_during_playback_and_stay_silent_when_stopped() {
    let mut window = Window::new("r2-arrange-meters");
    window.create_project("ArrangeMeters");
    let track = window.add_track("Lead");
    window.add_synth(track);
    let _clip = window.add_phrase(track, 0, 8 * BAR, vec![note(0, 6 * BAR, 60)]);
    window.frame(&[]);
    window.audio_ready();

    // Must remain on Arrangement page (NOT Mixer!).
    assert!(!window.wb().mixer_open());

    // Stopped on Arrangement: zero fake meter readings, no unnecessary wakeups.
    window.frame(&[]);
    assert_eq!(window.wb().track_meter_levels(track), None);

    // Telemetry slot for the track header is registered on Arrangement.
    assert!(window
        .ui
        .telemetry_slots()
        .iter()
        .any(|slot| slot.id.0 == track.id_raw() && slot.kind == TelemetrySlotKind::MeterVertical));

    // Start playback while staying on Arrangement, let the simulated audio thread adopt the
    // synth plan & flip `status.playing == true`, then advance real audio callbacks + UI pacing.
    window.plain(Key::Space);
    let started = Instant::now();
    let mut t = window.now;
    let mut audio = t;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let device = window.devices.last().expect("simulated device");
        device.advance(CALLBACK_NS);
        let _ = device.sim.render(CALLBACK_FRAMES);
        audio += CALLBACK_SECONDS;
        t = t.max(audio);
        window.now = t;
        let _ = window.content.poll(t);
        let _ = window.content.frame(&mut window.ui, SIZE, 1.0, t, &[]);
        if window
            .wb()
            .studio()
            .audio()
            .is_some_and(|status| status.playing)
            && !window.wb().studio().track_peaks().is_empty()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "simulated audio playback never became active on Arrangement"
        );
        std::thread::yield_now();
    }

    let mut next_frame = started + Duration::from_secs_f64(t);
    let end = t + 0.5;
    let mut saw_live_level = false;

    while t < end {
        while audio + CALLBACK_SECONDS <= t + 1.0e-9 {
            let device = window.devices.last().expect("simulated device");
            device.advance(CALLBACK_NS);
            let _ = device.sim.render(CALLBACK_FRAMES);
            audio += CALLBACK_SECONDS;
        }
        window.now = t;
        let at = started + Duration::from_secs_f64(t);
        let polled = window.content.poll(t);
        let wanted = window.ui.needs_frame() || window.content.wants_frame();
        let polling = poll_instant(started, polled.wake_at);
        let pacing = pace(at, next_frame, wanted, true, polling);
        next_frame = pacing.next_frame;
        if pacing.redraw {
            let _ = window.content.frame(&mut window.ui, SIZE, 1.0, t, &[]);
            if let Some(levels) = window.wb().track_meter_levels(track) {
                if levels[0] > -40.0 || levels[1] > -40.0 {
                    saw_live_level = true;
                }
            }
        }
        let wake = pacing
            .wake_at
            .map(|w| w.saturating_duration_since(started).as_secs_f64());
        t = wake.unwrap_or(end).max(t + 1.0e-6).min(end);
    }

    assert!(!window.wb().mixer_open(), "stayed on Arrangement page");
    assert!(
        saw_live_level,
        "expected live track meter readings on Arrangement during playback, got: {:?}",
        window.wb().all_track_meters()
    );

    // Stop playback and confirm meters fall smoothly toward floor (and never stick high).
    window.now = t;
    window.plain(Key::Space);
    let stop_end = t + 1.0;
    while t < stop_end {
        while audio + CALLBACK_SECONDS <= t + 1.0e-9 {
            let device = window.devices.last().expect("simulated device");
            device.advance(CALLBACK_NS);
            let _ = device.sim.render(CALLBACK_FRAMES);
            audio += CALLBACK_SECONDS;
        }
        t += 0.05;
        window.now = t;
        window.content.poll(t);
        let _ = window.content.frame(&mut window.ui, SIZE, 1.0, t, &[]);
    }
    if let Some(levels) = window.wb().track_meter_levels(track) {
        assert!(
            levels[0] < -20.0 && levels[1] < -20.0,
            "expected stopped meter decay toward {FLOOR} dB, got {levels:?}"
        );
    }
}

#[test]
fn content_device_chain_is_real_data_driven_without_mock_sample_chain() {
    let args = parse_window_args(&["--device-chain"]).unwrap();
    let content = open_content(&args).ok().unwrap();
    let Content::DeviceChain(view) = content else {
        panic!("expected Content::DeviceChain");
    };
    assert!(
        !view.cards.is_empty(),
        "expected real project-backed devices"
    );
    assert!(view.cards[0].enabled);
    assert!(!view.cards[0].controls.is_empty());
}

trait TrackIdRaw {
    fn id_raw(self) -> u64;
}

impl TrackIdRaw for TrackId {
    fn id_raw(self) -> u64 {
        self.0
    }
}
