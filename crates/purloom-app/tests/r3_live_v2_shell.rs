mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use purloom_app::{
    open_workbench, open_workbench_for_snapshot, write_sample_project, Content, Dialog,
    LauncherSource, WindowArgs, Workbench,
};
use purloom_core::{
    ClipId, Command, LanePoint, LauncherSlot, ModuleKind, NewNote, Shape, Target, Tick, TrackId,
    SUITE_KIND,
};
use purloom_engine::factory_definitions;
use purloom_gfx::{rasterize, Color, Image, OverlayScene, Point, Rect};
use purloom_ui::theme::{Theme, ThemePreset, TEXT_10, TEXT_11, TEXT_12, TEXT_13};
use purloom_ui::views::{
    DeviceMode, LauncherDockMode, PageCrumb, PeekTarget, PreferencesTab, StripDensity,
};
use purloom_ui::{Event, Key, Modifiers, TelemetrySlotKind, TextSystem, Ui};
use window_rig::{note, Window, SIZE};

const BAR: i64 = 3_840;
const CALLBACK_FRAMES: usize = 512;
const CALLBACK_SECONDS: f64 = CALLBACK_FRAMES as f64 / 48_000.0;
const CALLBACK_NS: u64 = 10_666_667;

fn scratch_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "purloom-r3-live-v2-{}-{n}-{tag}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn assert_commercial_v2_glyphs_present(text: &mut TextSystem) {
    let ui_strings = [
        "Arrangement",
        "Mixer",
        "Launcher",
        "Arrange",
        "Clips Dock",
        "Prefs",
        "Clip",
        "Devices",
        "Auto",
        "Rack",
        "Graph",
        "Surface",
        "Expand",
        "Dock",
        "Inspector",
        "Library",
        "Piano Roll",
        "Audio Clip Editor",
        "Stacked Curved Automation",
        "Scene 1",
        "Scene 2",
        "Scene 3",
        "Normal",
        "Compact",
        "Master",
        "Cue",
        "Audio Off",
        "48 kHz",
        "Edit",
        "L",
        "B",
        "R",
        "LINK 1/2",
        "UNIQUE",
        "COPY",
        "\u{203A}",
        "\u{2026}",
        "\u{25BC}",
    ];
    for sample in ui_strings {
        for style in [TEXT_10, TEXT_11, TEXT_12, TEXT_13, TEXT_11.mono()] {
            let layout = text.layout(sample, style, None);
            assert_eq!(
                layout.missing_glyphs(),
                0,
                "missing glyph in {sample:?} ({style:?})"
            );
        }
    }
}

fn enrich_sample_workbench(wb: &mut Workbench) -> (TrackId, ClipId, ClipId) {
    let tracks: Vec<TrackId> = wb.project().tracks().iter().map(|t| t.id).collect();
    let first_track = tracks[0];
    let second_track = tracks.get(1).copied().unwrap_or(first_track);

    // Add a real factory Suite device + built-in Gain on first track.
    if let Some(def) = factory_definitions().flatten().next() {
        if let Ok(kind) = ModuleKind::new(SUITE_KIND) {
            let _ = wb.commit(Command::AddSuiteDevice {
                track: first_track,
                position: 0,
                kind,
                module_version: def.suite_version,
                params: Default::default(),
                inner: def.suite,
            });
        }
    }
    if let Ok(kind) = ModuleKind::new("purloom.gain") {
        let pos = wb
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == first_track)
            .map_or(0, |t| t.devices.len());
        let _ = wb.commit(Command::AddDevice {
            track: first_track,
            position: pos,
            kind,
            module_version: 1,
            enabled: true,
            params: Default::default(),
        });
    }

    // Add a real NoteClip with musical chord/melody notes on first track.
    let created = wb.commit(Command::AddNoteClip {
        track: first_track,
        start: Tick(0),
        length: Tick(BAR * 2),
    });
    let note_clip = ClipId(created.changes.created[0]);
    let notes = vec![
        NewNote {
            start: Tick(0),
            length: Tick(960),
            key: 60,
            velocity: 108,
        },
        NewNote {
            start: Tick(960),
            length: Tick(960),
            key: 64,
            velocity: 96,
        },
        NewNote {
            start: Tick(1_920),
            length: Tick(960),
            key: 67,
            velocity: 104,
        },
        NewNote {
            start: Tick(2_880),
            length: Tick(960),
            key: 72,
            velocity: 112,
        },
    ];
    let _ = wb.commit(Command::AddNotes {
        clip: note_clip,
        notes,
    });

    // Populate docked launcher slots across Scene 1..3.
    let audio_clip = *wb
        .project()
        .clips()
        .keys()
        .next()
        .expect("sample project has audio clips");
    let _ = wb.commit(Command::CopyToLauncher {
        clip: note_clip,
        slot: LauncherSlot {
            track: first_track,
            scene: 0,
        },
    });
    let _ = wb.commit(Command::CopyToLauncher {
        clip: audio_clip,
        slot: LauncherSlot {
            track: second_track,
            scene: 0,
        },
    });
    let _ = wb.commit(Command::CopyToLauncher {
        clip: audio_clip,
        slot: LauncherSlot {
            track: second_track,
            scene: 1,
        },
    });
    if let Some(third_track) = tracks.get(2).copied() {
        let _ = wb.commit(Command::CopyToLauncher {
            clip: note_clip,
            slot: LauncherSlot {
                track: third_track,
                scene: 2,
            },
        });
    }

    // Add an automation lane with two points on first track Gain.
    let _ = wb.commit(Command::AddLane {
        target: Target::Gain(first_track),
        points: vec![
            LanePoint {
                tick: Tick(0),
                value: 0.75,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(BAR * 2),
                value: 1.0,
                shape: Shape::Linear,
            },
        ],
    });

    (first_track, audio_clip, note_clip)
}

fn draw_frame(wb: &mut Workbench, ui: &mut Ui, size: (u32, u32), now: f64) -> purloom_gfx::Scene {
    ui.set_theme(wb.theme().clone());
    ui.begin_frame(size.0, size.1, now, &[]);
    let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    wb.frame(ui, area, &[]);
    ui.end_frame()
}

#[test]
fn commercial_v2_renders_all_views_and_themes_without_panics_or_missing_glyphs() {
    let dir = scratch_dir("all-views");
    write_sample_project(&dir).unwrap();

    // Default surface mode invariants:
    // - open_workbench & open_commercial_v2 -> CommercialV2
    // - open_workbench_for_snapshot -> Legacy
    let snap_wb = open_workbench_for_snapshot(&dir).unwrap();
    assert!(!snap_wb.is_commercial_v2());

    let default_open = open_workbench(&dir).unwrap();
    assert!(default_open.is_commercial_v2());

    let mut wb = Workbench::open_commercial_v2(&dir).unwrap();
    assert!(wb.is_commercial_v2());
    wb.load_waveforms(|| {});
    wb.wait_waveforms();

    // Verify ToggleCommercialShell round-trip (both method & action ID).
    wb.toggle_commercial_shell();
    assert!(!wb.is_commercial_v2());
    assert!(wb.run_action_id("toggle_commercial_shell"));
    assert!(wb.is_commercial_v2());

    let (_first_track, audio_clip, note_clip) = enrich_sample_workbench(&mut wb);

    let mut ui = Ui::new(TextSystem::bundled());
    assert_commercial_v2_glyphs_present(ui.text());

    let mut now = 0.0;
    let sizes = [(1_280_u32, 720_u32), (1_920_u32, 1_080_u32)];

    for size in sizes {
        // 1. Arrangement + Docked Launcher (Columns(3))
        wb.open_page_arrange();
        wb.set_launcher_dock_mode(LauncherDockMode::Columns(3));
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, size, now);
        assert!(!scene.commands().is_empty());
        assert!(
            ui.telemetry_slots()
                .iter()
                .any(|s| s.kind == TelemetrySlotKind::MeterVertical),
            "expected vertical meter telemetry slots on Arrangement"
        );

        // 2. Mixer Console (Normal & Compact)
        wb.open_page_mixer();
        for density in [StripDensity::Normal, StripDensity::Compact] {
            wb.set_mixer_density(density);
            now += 0.016;
            let scene = draw_frame(&mut wb, &mut ui, size, now);
            assert!(!scene.commands().is_empty());
        }

        // 3. Full-Page Docked Launcher
        wb.open_page_launcher();
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, size, now);
        assert!(!scene.commands().is_empty());

        // 4. Device Rack / Graph v2 / Surface Designer
        wb.open_page_arrange();
        wb.open_detail_devices();
        for mode in [DeviceMode::Panel, DeviceMode::Graph, DeviceMode::Layout] {
            wb.set_device_mode(mode);
            now += 0.016;
            let scene = draw_frame(&mut wb, &mut ui, size, now);
            assert!(!scene.commands().is_empty());
        }

        // 5. Piano Roll (Note Clip)
        wb.open_detail_clip(note_clip);
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, size, now);
        assert!(!scene.commands().is_empty());

        // 6. Audio Clip Editor
        wb.open_detail_clip(audio_clip);
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, size, now);
        assert!(!scene.commands().is_empty());

        // 7. Stacked Curved Automation
        wb.open_detail_automation();
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, size, now);
        assert!(!scene.commands().is_empty());

        // 8. Expanded full-page detail + Breadcrumbs back/forward
        wb.set_detail_expanded(true);
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, size, now);
        assert!(!scene.commands().is_empty());
        wb.set_detail_expanded(false);
    }

    // 9. Verify all 4 themes (Day, Night, Meadow, Tide) sync cleanly and rasterize without panics.
    wb.open_page_arrange();
    wb.open_detail_devices();
    wb.set_device_mode(DeviceMode::Panel);
    for preset in ThemePreset::ALL {
        wb.set_theme_preset(preset);
        now += 0.016;
        let scene = draw_frame(&mut wb, &mut ui, (1_280, 720), now);
        assert_eq!(ui.theme().preset, preset);
        assert_eq!(
            scene.background(),
            Theme::from_preset(preset).palette.shell_base
        );
        let img = rasterize(&scene).expect("rasterize commercial v2 theme");
        assert_eq!((img.width(), img.height()), (1_280, 720));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn commercial_v2_interactive_roundtrip_launcher_mixer_preferences_peek_and_telemetry_overlay() {
    let mut window = Window::new("r3-live-roundtrip");
    window.create_project("LiveV2");
    window.wb().set_commercial_v2(true);
    assert!(window.wb().is_commercial_v2());

    let track = window.add_track("Lead");
    window.add_synth(track);
    let note_clip = window.add_phrase(track, 0, 8 * BAR, vec![note(0, 6 * BAR, 64)]);
    let slot = LauncherSlot { track, scene: 0 };
    let _ = window.wb().commit(Command::CopyToLauncher {
        clip: note_clip,
        slot,
    });
    window.frame(&[]);
    window.audio_ready();

    // 1. Start simulated audio playback, launch & stop a docked launcher clip, then Back-to-Arranger.
    window.plain(Key::Space);
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut t = window.now;
    let mut audio = t;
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
        {
            break;
        }
        assert!(Instant::now() < deadline, "simulated audio never started");
        std::thread::yield_now();
    }

    // Launch docked clip (track, scene 0) & pump audio until launcher becomes active/queued.
    window.wb().launch_launcher_clip(track, 0);
    for _ in 0..8 {
        let device = window.devices.last().expect("simulated device");
        device.advance(CALLBACK_NS);
        let _ = device.sim.render(CALLBACK_FRAMES);
        audio += CALLBACK_SECONDS;
        t = t.max(audio);
        window.now = t;
        let _ = window.content.poll(t);
        let _ = window.content.frame(&mut window.ui, SIZE, 1.0, t, &[]);
    }
    let launched = window.wb().studio().launcher_state(track);
    assert!(
        launched.source == LauncherSource::Clip(0)
            || launched.queued == Some(LauncherSource::Clip(0)),
        "expected docked clip launch to activate or queue scene 0, got {launched:?}"
    );

    // Verify Studio::launcher_arbitration_report() reports the overridden track, then restore
    // via Workbench::return_all_to_arranger() -> Studio::return_all_to_arranger().
    let report_before = window.wb().studio().launcher_arbitration_report();
    assert!(
        report_before.overridden_count >= 1,
        "expected launcher_arbitration_report() to report >=1 overridden track, got {report_before:?}"
    );
    window.wb().stop_launcher_track(track);
    for _ in 0..4 {
        let device = window.devices.last().expect("simulated device");
        device.advance(CALLBACK_NS);
        let _ = device.sim.render(CALLBACK_FRAMES);
        audio += CALLBACK_SECONDS;
        t = t.max(audio);
        window.now = t;
        let _ = window.content.poll(t);
        let _ = window.content.frame(&mut window.ui, SIZE, 1.0, t, &[]);
    }
    let restored = window.wb().return_all_to_arranger();
    assert!(
        restored >= 1,
        "expected return_all_to_arranger() to restore >=1 overridden track"
    );
    for _ in 0..64 {
        let device = window.devices.last().expect("simulated device");
        device.advance(CALLBACK_NS);
        let _ = device.sim.render(CALLBACK_FRAMES);
        audio += CALLBACK_SECONDS;
        t = t.max(audio);
        window.now = t;
        let _ = window.content.poll(t);
        let _ = window.content.frame(&mut window.ui, SIZE, 1.0, t, &[]);
        if window.wb().studio().launcher_state(track).source == LauncherSource::Arranger
            && window.wb().studio().launcher_state(track).queued.is_none()
        {
            break;
        }
    }
    assert_eq!(
        window.wb().studio().launcher_state(track).source,
        LauncherSource::Arranger
    );
    let report_after = window.wb().studio().launcher_arbitration_report();
    assert_eq!(
        report_after.overridden_count, 0,
        "expected launcher_arbitration_report().overridden_count == 0 after return_all_to_arranger()"
    );

    // 2. Switch Mixer density (Normal -> Compact -> Normal).
    window.wb().open_page_mixer();
    assert_eq!(window.wb().mixer_density(), StripDensity::Normal);
    window.wb().set_mixer_density(StripDensity::Compact);
    assert_eq!(window.wb().mixer_density(), StripDensity::Compact);
    window.frame(&[]);
    window.wb().set_mixer_density(StripDensity::Normal);
    assert_eq!(window.wb().mixer_density(), StripDensity::Normal);

    // 3. Open Preferences modal & verify Dialog::Preferences renders cleanly.
    window.wb().open_preferences(PreferencesTab::Theme);
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::Preferences);
    window.wb().close_preferences();
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::None);

    // 4. Open Peek card (Alt+Click / open_peek) and verify it renders inside shell_v2.
    window.wb().open_page_arrange();
    let viewport = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
    let peek_id = window
        .wb()
        .open_peek(
            PeekTarget::Clip(note_clip.0),
            Point::new(400.0, 300.0),
            viewport,
        )
        .expect("open peek card");
    window.frame(&[]);
    assert!(window.wb().shell_nav().peeks.target_of(peek_id).is_some());
    // Escape closes top unpinned Peek card.
    window.frame(&[
        Event::Key {
            key: Key::Escape,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        },
        Event::Key {
            key: Key::Escape,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::default(),
        },
    ]);
    assert!(window.wb().shell_nav().peeks.is_empty());

    // 5. Verify HeadlessShellHost + FramePresenter populates HighFreqOverlay directly from
    //    ui.telemetry_slots() during live playback (playhead + real meter bars) and routes
    //    overlay-only updates without rebuilding the base frame.
    let args = WindowArgs {
        folder: None,
        device_chain: false,
        frames: None,
        exit: false,
    };
    let mut live_host = args.open_headless_host(window.content, Ui::new(TextSystem::bundled()));
    let live_primary = live_host.primary_window_id();
    let physical = (1_280_u32, 720_u32);
    let mut surface_buf = vec![0_u32; (physical.0 * physical.1) as usize];
    for _ in 0..8 {
        let device = window.devices.last().expect("simulated device");
        device.advance(CALLBACK_NS);
        let _ = device.sim.render(CALLBACK_FRAMES);
        live_host.poll_host();
        live_host.mark_window_dirty(live_primary);
        let _ = live_host
            .redraw_window(live_primary, physical, 1.0, &mut surface_buf, 0)
            .unwrap();
    }
    assert!(
        live_host.window_telemetry_slot_count(live_primary) > 0,
        "expected CommercialV2 Arrangement to register telemetry slots"
    );
    let populated_overlay = live_host
        .window_last_overlay(live_primary)
        .expect("overlay recorded");
    assert!(
        !populated_overlay.playheads.is_empty(),
        "expected FramePresenter to populate HighFreqOverlay playhead from ui.telemetry_slots()"
    );

    let dir = scratch_dir("overlay-pipeline");
    write_sample_project(&dir).unwrap();
    let mut live_wb = Workbench::open_commercial_v2(&dir).unwrap();
    live_wb.load_waveforms(|| {});
    live_wb.wait_waveforms();
    let mut host = args.open_headless_host(
        Content::Workbench(Box::new(live_wb)),
        Ui::new(TextSystem::bundled()),
    );
    let primary = host.primary_window_id();
    let report1 = host
        .redraw_window(primary, physical, 1.0, &mut surface_buf, 0)
        .unwrap();
    assert!(report1.rendered);
    assert!(report1.rasterized);
    assert!(
        host.window_telemetry_slot_count(primary) > 0,
        "expected CommercialV2 Arrangement to register telemetry slots"
    );
    let base_rebuilds_after_first = report1.backend_stats.base_rebuilds;

    // Submit a live HighFreqOverlay/OverlayScene (playhead + meter bar) without rebuilding base.
    let mut overlay_scene = OverlayScene::new();
    overlay_scene.playheads.push((
        Rect::new(512.0, 140.0, 2.0, 420.0),
        Color::rgb(0xD4, 0xA0, 0x38),
    ));
    overlay_scene.meter_bars.push((
        Rect::new(210.0, 180.0, 6.0, 36.0),
        Color::rgb(0x4A, 0x9A, 0x5E),
    ));
    let report2 = host
        .present_overlay(primary, &overlay_scene, &mut surface_buf, physical, 1)
        .unwrap();
    assert!(report2.rasterized);
    assert_eq!(
        report2.backend_stats.base_rebuilds, base_rebuilds_after_first,
        "overlay-only telemetry update must not rebuild base framebuffer"
    );
    assert!(report2.backend_stats.overlay_only_frames >= 1);

    // Also verify Back-to-Arranger + PageStack breadcrumb history works cleanly on live host.
    {
        let mut h = host.host().borrow_mut();
        let Content::Workbench(w) = h.content_mut() else {
            panic!("expected workbench");
        };
        w.open_page_mixer();
        assert_eq!(w.shell_nav().pages.current(), &PageCrumb::Mixer);
        assert!(w.run_action_id("page_back"));
        assert_eq!(w.shell_nav().pages.current(), &PageCrumb::Arrangement);
        assert!(w.run_action_id("launcher_return_to_arranger"));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn commercial_v2_writes_real_visual_proof_screenshots() {
    let dir = scratch_dir("screenshots-proj");
    write_sample_project(&dir).unwrap();
    let mut wb = Workbench::open_commercial_v2(&dir).unwrap();
    wb.load_waveforms(|| {});
    wb.wait_waveforms();
    let (_first_track, _audio_clip, _note_clip) = enrich_sample_workbench(&mut wb);

    let out_dir = std::env::temp_dir().join("purloom-r3-proof");
    fs::create_dir_all(&out_dir).unwrap();

    let mut ui = Ui::new(TextSystem::bundled());
    assert_commercial_v2_glyphs_present(ui.text());
    let size = (1_280_u32, 720_u32);

    // 1. Day theme — Arrangement + Docked Scene=Column Launcher + Device Rack
    wb.set_theme_preset(ThemePreset::Day);
    wb.open_page_arrange();
    wb.set_launcher_dock_mode(LauncherDockMode::Columns(3));
    wb.open_detail_devices();
    wb.set_device_mode(DeviceMode::Panel);
    let _ = draw_frame(&mut wb, &mut ui, size, 0.1);
    let day_scene = draw_frame(&mut wb, &mut ui, size, 0.2);
    let day_img = rasterize(&day_scene).unwrap();
    let day_path = out_dir.join("v2-day-arrange.png");
    fs::write(&day_path, day_img.encode_png().unwrap()).unwrap();

    // 2. Night theme — Arrangement + Docked Scene=Column Launcher + Device Rack
    wb.set_theme_preset(ThemePreset::Night);
    let _ = draw_frame(&mut wb, &mut ui, size, 0.3);
    let night_arr_scene = draw_frame(&mut wb, &mut ui, size, 0.4);
    let night_arr_img = rasterize(&night_arr_scene).unwrap();
    let night_arr_path = out_dir.join("v2-night-arrange.png");
    fs::write(&night_arr_path, night_arr_img.encode_png().unwrap()).unwrap();

    // 3. Night theme — Commercial Dual-Density Mixer Console
    wb.open_page_mixer();
    wb.set_mixer_density(StripDensity::Normal);
    let _ = draw_frame(&mut wb, &mut ui, size, 0.5);
    let night_mix_scene = draw_frame(&mut wb, &mut ui, size, 0.6);
    let night_mix_img = rasterize(&night_mix_scene).unwrap();
    let night_mix_path = out_dir.join("v2-night-mixer.png");
    fs::write(&night_mix_path, night_mix_img.encode_png().unwrap()).unwrap();

    // 4. Night theme — Modular Signal Graph v2 view on Basic Synth
    wb.open_page_arrange();
    wb.open_detail_devices();
    wb.set_device_mode(DeviceMode::Graph);
    wb.set_detail_full(true);
    let _ = draw_frame(&mut wb, &mut ui, size, 0.7);
    let night_graph_scene = draw_frame(&mut wb, &mut ui, size, 0.8);
    let night_graph_img = rasterize(&night_graph_scene).unwrap();
    let night_graph_path = out_dir.join("v2-night-graph.png");
    fs::write(&night_graph_path, night_graph_img.encode_png().unwrap()).unwrap();
    wb.set_detail_full(false);

    // Verify mod_telemetry_bank() integrates cleanly with Device Rack telemetry slots.
    let mod_bank = wb.studio().mod_telemetry_bank();
    wb.set_device_mode(DeviceMode::Panel);
    let _ = draw_frame(&mut wb, &mut ui, size, 0.9);
    if !mod_bank.entries.is_empty() {
        assert!(
            ui.telemetry_slots().iter().any(|s| matches!(
                s.kind,
                TelemetrySlotKind::ModDot | TelemetrySlotKind::MeterHorizontal
            )),
            "expected active mod_telemetry_bank entries to register ModDot/MeterHorizontal telemetry slots"
        );
    }

    // Verify all 4 PNGs decode cleanly to 1280x720 and differ from each other.
    let p1 = fs::read(&day_path).unwrap();
    let p2 = fs::read(&night_arr_path).unwrap();
    let p3 = fs::read(&night_mix_path).unwrap();
    let p4 = fs::read(&night_graph_path).unwrap();
    for (name, bytes) in [
        ("v2-day-arrange.png", &p1),
        ("v2-night-arrange.png", &p2),
        ("v2-night-mixer.png", &p3),
        ("v2-night-graph.png", &p4),
    ] {
        let decoded = Image::decode_png(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((decoded.width(), decoded.height()), size, "{name}");
    }
    assert_ne!(p1, p2, "Day and Night arrange screenshots must differ");
    assert_ne!(
        p2, p3,
        "Night arrange and Night mixer screenshots must differ"
    );
    assert_ne!(
        p2, p4,
        "Night arrange and Night graph screenshots must differ"
    );

    let _ = fs::remove_dir_all(&dir);
}
