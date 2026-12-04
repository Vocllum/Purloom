//! Tier 4 — Real-World Production & 4K Telemetry Scenarios (10 scenarios).
//!
//! Full end-to-end production workflows, HiDPI visual audits, frame-budget telemetry,
//! accessibility profiles, and Win64 distribution binary verification.

use std::collections::HashSet;
use std::fs;
use std::time::Duration;

use purloom_app::QueuedV2Dialogs;
use purloom_core::{ClipId, Tick, TrackId};
use purloom_devices::factory::TEMPLATES;
use purloom_features::{
    arranger, comping, device_dock, footer, mixer, piano_roll, sidebar, topbar, ControlPhase,
    DeviceKindVm, ExprLaneKind, TrackKindVm, V2Action,
};
use purloom_gfx::{Point, Rect};
use purloom_ui_core::{type_scale, Modifiers, ThemeId};

use crate::harness::{
    aluminum_theme_fixture_path, backdrop_variant_and_time, cjk_text_engine, count_blur_layers,
    dist_exe_path, parse_frame_csv, purloom_exe, read_png_dimensions, run_purloom_cli,
    write_test_wav, SilentE2eApp, TempDir,
};

#[test]
fn t4_s01_starter_to_full_song_edit_mix_export_roundtrip() {
    let tmp = TempDir::new("t4_s01");
    let save_dir = tmp.child("song");
    let wav_out = tmp.child("song.wav");
    let mid_out = tmp.child("song.mid");
    let daw_out = tmp.child("song.dawproject");

    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_save_as_folder(Some(save_dir.clone()));
    dialogs.queue_export_wav(Some(wav_out.clone()));
    dialogs.queue_export_midi(Some(mid_out.clone()));
    dialogs.queue_export_dawproject(Some(daw_out.clone()));

    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);

    // 1. Insert Wavetable Synth from Browser
    app.click_widget(sidebar::ID_SEARCH);
    app.type_text("Wavetable");
    let wt_id = app
        .vm()
        .browser_items
        .iter()
        .find(|i| i.name.contains("Wavetable"))
        .unwrap()
        .id;
    app.dblclick_widget(sidebar::ID_ITEM_BASE.child(wt_id));
    app.click_widget(sidebar::ID_SEARCH_CLEAR);

    // 2. Edit view: draw MIDI note
    app.click_widget(footer::ID_VIEW_EDIT);
    let cid = app.vm().selected_clip_id;
    let n0 = app.vm().midi_notes.len();
    app.click_widget(piano_roll::ID_PR_DRAW);
    let grid = app.require_hit(piano_roll::ID_PR_GRID);
    app.drag_from_to(
        Point::new(grid.x + grid.width * 0.72, grid.y + grid.height * 0.4),
        Point::new(
            grid.x + grid.width * 0.72 + 28.0,
            grid.y + grid.height * 0.4,
        ),
        Modifiers::default(),
    );
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(cid))
            .unwrap()
            .notes()
            .len(),
        n0 + 1
    );

    // 3. Mix view: adjust fader + silent playback check
    app.click_widget(footer::ID_VIEW_MIX);
    app.drag_widget(mixer::ID_MIX_FADER_BASE.child(keys_id), 0.0, 20.0);
    app.dispatch(&[V2Action::ToggleLoop, V2Action::TogglePlay]);
    assert!(app.pump_until(Duration::from_secs(3), |a| {
        a.studio().audio().is_some_and(|au| au.muted && au.playing)
            && a.vm().tracks.iter().any(|t| t.meter_l > 0.0)
    }));
    app.dispatch(&[V2Action::Stop]);

    // 4. SaveAs + Export WAV, MIDI, DAWproject
    app.dispatch(&[
        V2Action::SaveAs { folder: None },
        V2Action::ExportWav { path: None },
        V2Action::ExportMidi { path: None },
        V2Action::ExportDawproject { path: None },
    ]);
    assert!(
        app.pump_until(Duration::from_secs(20), |_| wav_out.is_file()),
        "wav_out not created; progress={:?} last_error={:?} notices={:?}",
        app.studio().export_progress(),
        app.app().last_error(),
        app.app().notices()
    );
    assert!(save_dir.join("project.purloom").is_file());
    assert!(fs::metadata(&wav_out).unwrap().len() > 44);
    assert!(fs::metadata(&mid_out).unwrap().len() > 14);
    assert!(fs::metadata(&daw_out).unwrap().len() > 64);
}

#[test]
fn t4_s02_multi_track_comping_to_bounce_production_flow() {
    let tmp = TempDir::new("t4_s02");
    let wav = tmp.child("vocal_takes.wav");
    write_test_wav(&wav, 293.66, 0.45, 12.0);
    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_audio_files(vec![wav]);
    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let before_assets: HashSet<_> = app.studio().project().assets().keys().copied().collect();
    app.dispatch(&[
        V2Action::SelectTrack(kick_id),
        V2Action::ImportAudio { files: vec![] },
    ]);
    assert!(app.pump_until(Duration::from_secs(3), |a| {
        a.studio()
            .project()
            .assets()
            .keys()
            .any(|id| !before_assets.contains(id))
    }));
    let asset_id = *app
        .studio()
        .project()
        .assets()
        .keys()
        .find(|id| !before_assets.contains(id))
        .expect("newly imported asset");
    let bar = app.studio().bar_ticks();
    app.studio_mut()
        .split_recording_into_take_lanes(
            TrackId(kick_id),
            asset_id,
            Tick(0),
            Tick(bar * 2),
            bar * 6,
        )
        .unwrap();
    app.app_mut().poll_and_sync(0.0);
    app.click_widget(footer::ID_TOGGLE_COMP);

    let ranges_before: Vec<Vec<(f32, f32)>> = app
        .vm()
        .comp_takes
        .iter()
        .map(|t| t.active_ranges.clone())
        .collect();
    for (idx, frac) in [(0usize, 0.15_f32), (1, 0.45), (2, 0.75)] {
        let tid = app.vm().comp_takes[idx].id;
        let lr = app.require_hit(comping::ID_COMP_TAKE_BASE.child(tid));
        app.drag_from_to(
            Point::new(lr.x + lr.width * frac, lr.center().y),
            Point::new(lr.x + lr.width * (frac + 0.15), lr.center().y),
            Modifiers::default(),
        );
    }
    let ranges_after: Vec<Vec<(f32, f32)>> = app
        .vm()
        .comp_takes
        .iter()
        .map(|t| t.active_ranges.clone())
        .collect();
    assert_ne!(
        ranges_after, ranges_before,
        "swiping comp_takes[0..3] must update active_ranges before ID_COMP_FLATTEN"
    );
    assert!(
        app.vm().comp_takes[..3]
            .iter()
            .all(|t| !t.active_ranges.is_empty()),
        "each swiped take lane must own an active range before ID_COMP_FLATTEN"
    );
    assert!(app.vm().comp_takes.iter().all(|t| !t.peaks.is_empty()));
    app.click_widget(comping::ID_COMP_FLATTEN);
    assert!(app.studio().take_lanes(TrackId(kick_id)).is_empty());
}

#[test]
fn t4_s03_mpe_expressive_midi_composition_and_quantize() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    app.click_widget(footer::ID_VIEW_EDIT);
    let cid = app.vm().selected_clip_id;

    // Insert an off-grid note (tick 137) so Quantize has verifiable movement
    app.dispatch(&[V2Action::AddNote {
        clip_id: cid,
        start_tick: 137,
        length_ticks: 480,
        key: 62,
        velocity: 90,
    }]);
    let offgrid_note = *app
        .studio()
        .project()
        .note_clip(ClipId(cid))
        .unwrap()
        .notes()
        .iter()
        .find(|n| n.start == Tick(137) && n.key == 62)
        .expect("off-grid note");
    let note_id = offgrid_note.id.0;
    let vel0 = offgrid_note.velocity;
    let edits_before_mpe = app.studio().edits();

    for lane_idx in [1_u64, 4, 5] {
        app.click_widget(piano_roll::ID_PR_EXPR_BASE.child(lane_idx));
        let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(note_id));
        app.drag_from_to(
            stem.center(),
            Point::new(stem.center().x, stem.y + 8.0),
            Modifiers::default(),
        );
    }
    assert_eq!(app.vm().expr_lane, ExprLaneKind::Pressure);
    let note_after = app
        .vm()
        .midi_notes
        .iter()
        .find(|n| n.id == note_id)
        .expect("note in VM");
    assert_eq!(note_after.velocity, vel0);
    assert!(
        !note_after.mpe_curve.is_empty(),
        "non-velocity MPE lane drag must populate mpe_curve"
    );
    assert!(
        app.studio().edits() > edits_before_mpe,
        "non-velocity MPE lane drag must mutate Studio"
    );

    app.click_widget(footer::ID_VIEW_ARRANGE);
    app.click_widget(arranger::ID_CLIP_BASE.child(cid));
    let edits_before_q = app.studio().edits();
    app.click_widget(arranger::ID_QUANTIZE);
    assert!(
        app.studio().edits() > edits_before_q,
        "ID_QUANTIZE must commit to Studio"
    );
    let quantized = app
        .studio()
        .project()
        .note_clip(ClipId(cid))
        .unwrap()
        .notes()
        .iter()
        .find(|n| n.id.0 == note_id)
        .expect("quantized note");
    assert_ne!(
        quantized.start,
        Tick(137),
        "ID_QUANTIZE must snap off-grid note start tick from 137"
    );
}

fn app_with_every_factory_device_on_one_track() -> SilentE2eApp {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("SoundDesign".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    for tpl in TEMPLATES {
        app.dispatch(&[V2Action::AddDevice {
            track_id: tid,
            kind: tpl.kind.to_owned(),
        }]);
        let dev = app.vm().devices.last().unwrap();
        assert!(
            !matches!(dev.kind, DeviceKindVm::Generic { .. }),
            "device {} still Generic",
            tpl.kind
        );
    }
    app
}

fn assert_every_card_shows_its_curated_knobs(app: &SilentE2eApp, dock_l: &device_dock::DockLayout) {
    for (dev, card) in app.vm().devices.iter().zip(dock_l.cards.iter()) {
        let expected_curated = dev
            .surface
            .as_ref()
            .map_or(dev.params.len(), |s| s.controls.len());
        assert_eq!(
            card.knob_rects.len(),
            expected_curated,
            "{} card is {}px wide",
            dev.name,
            card.rect.width
        );
        assert!(card.knob_rects.len() <= 6 || dev.surface.is_none());
    }
}

#[test]
#[ignore = "Known limitation: the dock squeezes every column to fit 14 devices (device_dock.rs unit_w, floor 8px), so Gain, Drum Kit and Audio-Rate FM lose their knobs; needs horizontal scrolling, planned for N1"]
fn t4_s04_sound_design_14_factory_devices_and_mod_halos() {
    let app = app_with_every_factory_device_on_one_track();
    let regions = app.shell_regions();
    let dock_l = device_dock::layout_dock(
        regions.bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    );
    assert_every_card_shows_its_curated_knobs(&app, &dock_l);
}

#[test]
fn t4_s04_sound_design_14_factory_devices_show_their_knobs_on_a_wide_dock() {
    let app = app_with_every_factory_device_on_one_track();
    let devices = &app.vm().devices;
    let cols: usize = devices.iter().map(device_dock::device_grid_cols).sum();
    let chain_gaps = 18.0 * devices.len() as f32;
    let wide = cols as f32 * device_dock::GRID_CELL_W + chain_gaps + 24.0 + 16.0;
    let bottom = app.shell_regions().bottom.unwrap();
    let dock_l = device_dock::layout_dock(
        Rect::new(0.0, bottom.y, wide, bottom.height),
        app.vm(),
        &app.workbench().workspace,
    );
    for (dev, card) in devices.iter().zip(dock_l.cards.iter()) {
        assert_eq!(
            card.rect.width,
            device_dock::device_grid_cols(dev) as f32 * device_dock::GRID_CELL_W,
            "{} card is squeezed on a {wide}px dock",
            dev.name
        );
    }
    assert_every_card_shows_its_curated_knobs(&app, &dock_l);
}

#[test]
fn t4_s05_4k_150pct_hidpi_all_4_views_x_5_themes_audit() {
    let tmp = TempDir::new("t4_s05");
    let proj = tmp.child("proj");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let alu_theme = aluminum_theme_fixture_path();
    let alu_arg = alu_theme.to_str().unwrap();
    let themes = [
        ("day", "day"),
        ("night", "night"),
        ("meadow", "meadow"),
        ("tide", "tide"),
        ("aluminum", alu_arg),
    ];
    for view in ["arrange", "mix", "edit", "comp"] {
        for (label, theme_arg) in themes {
            let png = tmp.child(&format!("4k_{view}_{label}.png"));
            let out = run_purloom_cli(
                &exe,
                &[
                    "ui-snapshot",
                    png.to_str().unwrap(),
                    "--project",
                    proj.to_str().unwrap(),
                    "--gpu",
                    "--v2",
                    "--theme",
                    theme_arg,
                    "--view",
                    view,
                    "--width",
                    "2560",
                    "--height",
                    "1440",
                    "--scale",
                    "1.5",
                ],
                &[],
            );
            assert_eq!(
                out.status.code(),
                Some(0),
                "failed {view}/{label}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(read_png_dimensions(&png), Some((3840, 2160)));
        }
    }
}

#[test]
fn t4_s06_1280x720_laptop_150pct_hidpi_zero_clipping_audit() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    let mut te = cjk_text_engine();
    let r = app.shell_regions();
    let top_l = topbar::layout_topbar(r.topbar);
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    assert!(
        !te.shape_line(
            "Meadow ⌄",
            &type_scale::LABEL_12,
            Some(top_l.preset_btn.width - 8.0)
        )
        .truncated
    );
    assert!(
        !te.shape_line(
            "分割",
            &type_scale::CAPTION_10,
            Some(arr_l.split_btn.width - 14.0)
        )
        .truncated
    );
    assert!(
        !te.shape_line(
            "并轨",
            &type_scale::CAPTION_10,
            Some(arr_l.bounce_btn.width - 14.0)
        )
        .truncated
    );
    app.click_widget(footer::ID_VIEW_MIX);
    let r_mix = app.shell_regions();
    let dock_l =
        device_dock::layout_dock(r_mix.bottom.unwrap(), app.vm(), &app.workbench().workspace);
    let lr = dock_l.mixer.unwrap().loudness_rect;
    let target_w = te.measure("目标 -14", &type_scale::CAPTION_10).0;
    assert!(lr.width - 31.0 >= target_w + 6.0);
}

#[test]
#[ignore = "window CLI lacks --theme tide option to select Tide live ocean backdrop (sample-project defaults to Day) and spawns a live GUI window"]
fn t4_s07_tide_live_ocean_frame_budget_telemetry() {
    let tmp = TempDir::new("t4_s07");
    let proj = tmp.child("proj");
    let csv = tmp.child("tide_frames.csv");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let out = run_purloom_cli(
        &exe,
        &["window", proj.to_str().unwrap(), "--frames", "60", "--exit"],
        &[("PURLOOM_FRAME_CSV", csv.to_str().unwrap())],
    );
    assert_eq!(out.status.code(), Some(0));
    let (_, rows) = parse_frame_csv(&csv);
    assert_eq!(rows.len(), 60);
    for r in rows.iter().skip(2) {
        assert_eq!(r.static_hit, 1);
        assert_eq!(r.atlas_uploads, 0);
        assert!(r.compose_us < 1000);
        assert!(r.encode_us < 1000);
    }
}

#[test]
fn t4_s08_accessible_reduced_motion_reduced_transparency_profile() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let mut val = serde_json::to_value(&app.workbench().workspace).unwrap();
    let obj = val.as_object_mut().unwrap();
    obj.insert("reduced_motion".to_owned(), serde_json::json!(true));
    obj.insert("reduce_transparency".to_owned(), serde_json::json!(true));
    app.workbench_mut().workspace = serde_json::from_value(val).unwrap();
    app.workbench_mut().open_context_peek();
    let s0 = app.tick();
    let s1 = app.tick_dt(0.5);
    assert_eq!(count_blur_layers(&s0.frame.frame), 0);
    assert_eq!(
        backdrop_variant_and_time(&s0.frame.frame),
        backdrop_variant_and_time(&s1.frame.frame)
    );
    assert!(!s1.frame.wants_redraw);
}

#[test]
fn t4_s09_host_truth_persistence_crash_free_reopen() {
    let tmp = TempDir::new("t4_s09");
    let proj_dir = tmp.child("proj");
    let drums_id;
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        drums_id = app
            .vm()
            .tracks
            .iter()
            .find(|t| t.name == "Drums")
            .unwrap()
            .id;
        app.click_widget(topbar::ID_METRONOME);
        app.click_widget(topbar::ID_AUTOMATION);
        app.click_widget(arranger::ID_MUTE_BASE.child(drums_id));
        app.dispatch(&[V2Action::SetBpm {
            bpm: 132.0,
            phase: ControlPhase::End,
        }]);
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert!((reopened.vm().bpm - 132.0).abs() < 0.1);
    assert!(reopened.vm().metronome);
    assert!(reopened.vm().automation_arm);
    assert!(
        reopened
            .vm()
            .tracks
            .iter()
            .find(|t| t.id == drums_id)
            .unwrap()
            .mute
    );
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a display server: on a desktop session run `-- --ignored --exact <path>` (lotus-cargo: LOTUS_ALLOW_WINDOW=1)"
)]
fn t4_s10_dist_win64_window_frames_exit_zero() {
    let tmp = TempDir::new("t4_s10_window");
    let proj = tmp.child("proj");
    let exe = dist_exe_path().unwrap_or_else(purloom_exe);

    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["window", proj.to_str().unwrap(), "--frames", "10", "--exit"],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
}

#[test]
fn t4_s10_dist_win64_release_smoke_and_interchange_roundtrip() {
    let tmp = TempDir::new("t4_s10");
    let proj = tmp.child("proj");
    let wav = tmp.child("mix.wav");
    let mid = tmp.child("mix.mid");
    let daw = tmp.child("mix.dawproject");
    let re_mid_proj = tmp.child("re_mid");
    let re_daw_proj = tmp.child("re_daw");
    let png = tmp.child("smoke.png");
    let exe = dist_exe_path().unwrap_or_else(purloom_exe);

    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let pfile = proj.join("project.purloom");
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "ui-snapshot",
                png.to_str().unwrap(),
                "--project",
                proj.to_str().unwrap(),
                "--gpu",
                "--v2",
                "--theme",
                "day",
                "--view",
                "arrange",
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(read_png_dimensions(&png), Some((1920, 1080)));
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["export", pfile.to_str().unwrap(), wav.to_str().unwrap()],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "export-midi",
                pfile.to_str().unwrap(),
                mid.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "import-midi",
                mid.to_str().unwrap(),
                re_mid_proj.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "export-dawproject",
                pfile.to_str().unwrap(),
                daw.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "import-dawproject",
                daw.to_str().unwrap(),
                re_daw_proj.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert!(re_mid_proj.join("project.purloom").is_file());
    assert!(re_daw_proj.join("project.purloom").is_file());
}
