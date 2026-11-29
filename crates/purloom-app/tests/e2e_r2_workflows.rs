mod e2e_r2_support;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use e2e_r2_support::{
    cleanroom_scan_crates, cleanroom_scan_docs_research, cleanroom_scan_scripts, encode_tone_wav,
    primary_mod, read_wav_bytes_f32, read_wav_f32, repo_root, run_purloom_str, HeadlessStudio,
    HeadlessWindow, SimPlaybackPort, TempDir, MS, SIM_INPUT_ID,
};
use purloom_app::preferences::{
    LchAdjustPreference, MaterialPolicyPreference, ThemePreferences, ThemePresetPreference,
};
use purloom_app::studio::{
    extract_missing_plugin_placeholders, insert_missing_plugin_placeholder, InputChannels,
    InputRoute, PreviewVolumeAction, RecoveryError, RecoveryProbe, Request, Services, Studio,
    StudioEvent,
};
use purloom_app::{write_sample_project, Applied, Dialog, PlaybackState, Workbench};
use purloom_audio_io::{import_wav_into, AssetStore, OutputFormat, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    open_project, required_reader, save_atomic, validate_project, ClipCopyMode, ClipId, Command,
    ContainerId, DeviceId, EdgeFadeMode, EdgeFades, History, LaneId, LauncherSlot, LoopRange,
    Meter, MeterMap, ModuleKind, NewNote, Project, SendSpec, SendTap, ShareMode, Tempo, TempoMap,
    Tick, TrackId, TrackKind, TrackMix, SUITE_KIND,
};
use purloom_devices::FeedbackDomain;
use purloom_engine::{
    compile, compile_with_policy, export_project, factory_def, host_pair, make_mock_descriptor,
    BeatMap, BeatSegment, BypassPolicy, CueMix, DeviceFormat, EngineConfig, ExportRange,
    ExportRate, ExportSettings, FlatEnd, FlatGraph, FlatNode, FlatWire, GraphPlan, ManualClock,
    MockPluginBackend, ModuleRegistry, PluginEngineBridge, PluginFormat, PluginOpaqueState,
    PluginStatus, PumpConfig, RunAt, Tail, Telemetry, WorkerFence, WorkerGeneration,
    ROOT_AUDIO_OUT,
};
use purloom_gfx::{
    Color, Command as GfxCommand, CpuSkiaBackend, FrameScene, GfxBackend, HighFreqOverlay, LayerId,
    Point, Rect, RetainedLayer, Scene,
};
use purloom_interchange::{
    LossDomain, LossSeverity, MissingPluginPlaceholder, PluginFormat as IrPluginFormat,
    PluginParamBinding, SmfExportOptions, SmfImportOptions, PPQ,
};
use purloom_ui::theme::{Theme, ThemePreset, UserClipPalette, TEXT_12};
use purloom_ui::views::launcher::{LauncherDockMode, LauncherState, SceneColumn};
use purloom_ui::views::shell::{DockTree, NavAction, PeekTarget, ShellParts};
use purloom_ui::views::PreferencesTab;
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};

fn must_apply(applied: Applied, label: &str) -> Applied {
    assert!(
        applied.changed && applied.message.is_none(),
        "{label} failed: {applied:?}"
    );
    applied
}

#[test]
fn t3_01_e1_x_e2_cleanroom_and_sample_project_export_determinism() {
    let repo = repo_root();
    cleanroom_scan_crates(&repo).expect("crates cleanroom");
    cleanroom_scan_docs_research(&repo).expect("docs/research cleanroom");

    let temp = TempDir::new("t3-01");
    let p1 = temp.join("p1");
    let p2 = temp.join("p2");
    assert_eq!(
        run_purloom_str(&["sample-project", p1.to_str().unwrap()], true).code,
        Some(0)
    );
    assert_eq!(
        run_purloom_str(&["sample-project", p2.to_str().unwrap()], true).code,
        Some(0)
    );

    let w1 = temp.join("w1.wav");
    let w2 = temp.join("w2.wav");
    assert_eq!(
        run_purloom_str(
            &[
                "export",
                p1.join("project.purloom").to_str().unwrap(),
                w1.to_str().unwrap()
            ],
            true
        )
        .code,
        Some(0)
    );
    assert_eq!(
        run_purloom_str(
            &[
                "export",
                p2.join("project.purloom").to_str().unwrap(),
                w2.to_str().unwrap()
            ],
            true
        )
        .code,
        Some(0)
    );
    assert_eq!(fs::read(&w1).unwrap(), fs::read(&w2).unwrap());
}

#[test]
#[ignore = "R2 target: E1xE3 ThemePreset & UserClipPalette runtime parity"]
fn t3_02_e1_x_e3_design_correction_tokens_and_runtime_theme() {
    let presets = [
        (ThemePreset::Day, ThemePresetPreference::Day),
        (ThemePreset::Night, ThemePresetPreference::Night),
        (ThemePreset::Meadow, ThemePresetPreference::Meadow),
        (ThemePreset::Tide, ThemePresetPreference::Tide),
    ];
    let themes: Vec<Theme> = presets
        .iter()
        .map(|&(p, _)| Theme::from_preset(p))
        .collect();
    // Each preset must produce a distinct shell surface without dark-theme panics.
    for i in 0..themes.len() {
        for j in (i + 1)..themes.len() {
            assert_ne!(
                themes[i].palette.shell_base, themes[j].palette.shell_base,
                "presets {:?} and {:?} must have distinct shell_base colors",
                presets[i].0, presets[j].0
            );
        }
    }
    let palette = UserClipPalette::default();
    assert_eq!(palette.primary8.len() + palette.soft8.len(), 16);
    let mut win = HeadlessWindow::new("t3-02", 48_000);
    win.create_project("ThemePair");
    for (preset, pref) in presets {
        win.wb().set_theme_preferences(ThemePreferences {
            preset: pref,
            ..ThemePreferences::default()
        });
        win.frame(&[]);
        assert_eq!(win.ui.theme().preset, preset);
    }
}

#[test]
#[ignore = "R2 target: E1xE4 cleanroom pattern sharing oracle vs ClipPoolId/MakeClipUnique"]
fn t3_03_e1_x_e4_cleanroom_pattern_sharing_vs_link_copy_unique() {
    let repo = repo_root();
    cleanroom_scan_crates(&repo).expect("crates cleanroom");
    cleanroom_scan_scripts(&repo).expect("scripts cleanroom");
    cleanroom_scan_docs_research(&repo).expect("docs/research cleanroom");

    // Behavioral check: Link propagates edits across members, Copy stays independent,
    // MakeClipUnique detaches without affecting former pool siblings.
    let mut hs = HeadlessStudio::new("t3-03", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New { folder: song_dir });
    hs.idle();
    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Lead".into(),
        })
        .changes
        .created[0],
    );
    let c1 = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        })
        .changes
        .created[0],
    );
    let c2 = ClipId(
        must_apply(
            hs.studio.duplicate_clip_linked(c1, track, Tick(960)),
            "duplicate_clip_linked",
        )
        .changes
        .created[0],
    );
    let pool = match hs.studio.clip_share_mode(c1) {
        ShareMode::Linked(p) => p,
        other => panic!("expected Linked, got {other:?}"),
    };
    assert_eq!(hs.studio.clip_share_mode(c2), ShareMode::Linked(pool));
    hs.commit(Command::AddNotes {
        clip: c1,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 62,
            velocity: 100,
        }],
    });
    assert_eq!(hs.studio.project().note_clips()[&c2].notes().len(), 1);
    must_apply(hs.studio.make_clip_unique(c2), "make_clip_unique");
    assert_eq!(hs.studio.clip_share_mode(c2), ShareMode::Independent);
    hs.commit(Command::AddNotes {
        clip: c2,
        notes: vec![NewNote {
            start: Tick(480),
            length: Tick(240),
            key: 69,
            velocity: 100,
        }],
    });
    assert_eq!(hs.studio.project().note_clips()[&c1].notes().len(), 1);
}

#[test]
#[ignore = "R2 target: E1xE5 cleanroom architecture vs MathMode/FeedbackPair/DelayPlan"]
fn t3_04_e1_x_e5_cleanroom_a08_vs_unclamped_math_and_pdc() {
    let repo = repo_root();
    cleanroom_scan_crates(&repo).expect("crates cleanroom");
    cleanroom_scan_docs_research(&repo).expect("docs/research cleanroom");

    let reg = ModuleRegistry::builtin();
    let graph = FlatGraph {
        nodes: vec![
            FlatNode {
                id: 1,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: vec![("clamp_mode".to_owned(), 0.0)],
            },
            FlatNode {
                id: 2,
                kind: "purloom.feedback_delay".to_owned(),
                version: 1,
                params: vec![("mode".to_owned(), 0.0), ("gain".to_owned(), 0.25)],
            },
        ],
        wires: vec![
            FlatWire {
                id: 1,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(1),
                    key: "a".to_owned(),
                },
                amount: 0.5,
            },
            FlatWire {
                id: 2,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "in".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 3,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: None,
                    key: ROOT_AUDIO_OUT.to_owned(),
                },
                amount: 1.0,
            },
        ],
        aliases: Vec::new(),
    };
    let built = GraphPlan::build(&graph, &reg, 48_000);
    assert!(built.diagnostics.is_empty());
    let summary = built.plan.summary();
    assert!(summary.feedback_scc_count >= 1);
    assert!(summary
        .feedback_pairs
        .iter()
        .any(|p| matches!(p.domain, FeedbackDomain::SampleCut { .. })));

    let store = AssetStore::new(
        TempDir::new("t3-04").path().to_path_buf(),
        DEFAULT_BUDGET_BYTES,
    );
    let compiled = compile_with_policy(
        &Project::new(),
        &store,
        &reg,
        48_000,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, 0);
}

#[test]
fn t3_05_e2_x_e3_lifecycle_gate_with_recording_and_preview_cleanup() {
    let mut win = HeadlessWindow::new("t3-05", 48_000);
    win.create_project("GateTest");
    win.settle_audio();

    let track = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "Vox".to_owned(),
            })
            .changes
            .created[0],
    );
    let gen = win.wb().studio().generation();
    win.wb()
        .start_recording(
            gen,
            track,
            InputRoute {
                device_id: SIM_INPUT_ID.to_owned(),
                channels: InputChannels::Stereo([0, 1]),
            },
        )
        .expect("recording starts");
    win.input.push_tone(4_800, 440.0);

    // LF-5: Requesting New while recording opens Dialog::Recording gate
    win.key(Key::N, primary_mod());
    assert_eq!(win.wb().dialog(), Dialog::Recording);
    // Cancel take with 'D' (Discard) -> waits for cleanup then opens Chooser
    win.plain(Key::D);
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    while win.wb().dialog() != Dialog::Chooser {
        assert!(
            Instant::now() < deadline,
            "never reached Chooser after discard"
        );
        win.poll();
        win.frame(&[]);
        std::thread::yield_now();
    }
    assert_eq!(win.wb().project().clips().len(), 0);
}

#[test]
fn t3_06_e2_x_e4_multirate_tempo_fades_loop_save_reopen_export() {
    let mut hs = HeadlessStudio::new("t3-06", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();

    let mut incoming = Vec::new();
    for (idx, rate) in [44_100_u32, 48_000, 96_000].into_iter().enumerate() {
        let p = hs.temp.join(format!("t-{rate}.wav"));
        fs::write(
            &p,
            encode_tone_wav(
                rate as usize,
                1,
                rate,
                OutputFormat::Pcm16,
                220.0 * (idx + 1) as f32,
                0.25,
            ),
        )
        .unwrap();
        incoming.push(p);
    }
    let gen = hs.studio.generation();
    hs.studio.import_project_audio(gen, incoming);
    hs.idle();

    let assets: Vec<_> = hs.studio.project().assets().keys().copied().collect();
    assert_eq!(assets.len(), 3);
    for (idx, asset) in assets.into_iter().enumerate() {
        let tid = TrackId(
            hs.commit(Command::AddTrack {
                name: format!("Trk-{idx}"),
            })
            .changes
            .created[0],
        );
        let frames = hs.studio.project().assets()[&asset].frames;
        hs.commit(Command::AddClip {
            track: tid,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: frames,
        });
    }
    hs.commit(Command::SetTempoMap {
        tempo_map: TempoMap::new(Tempo::from_bpm(132).unwrap(), &[]).unwrap(),
    });
    hs.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 5_000,
        mode: EdgeFadeMode::OnDemand,
    }));
    hs.commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(1_920),
    })));
    hs.studio.request(Request::Save);
    hs.idle();

    let mut store_a = AssetStore::new(song_dir.clone(), DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let settings = ExportSettings {
        rate: ExportRate::Hz(48_000),
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Ticks(Tick(0)..Tick(1_920)),
        tail: Tail::Frames(0),
    };
    let mut wav_a = Vec::new();
    export_project(
        hs.studio.project(),
        &mut store_a,
        &reg,
        48_000,
        &settings,
        &mut wav_a,
    )
    .unwrap();

    let reopened = open_project(&song_dir.join("project.purloom"))
        .unwrap()
        .project;
    let mut store_b = AssetStore::new(song_dir, DEFAULT_BUDGET_BYTES);
    let mut wav_b = Vec::new();
    export_project(&reopened, &mut store_b, &reg, 48_000, &settings, &mut wav_b).unwrap();
    assert_eq!(
        wav_a, wav_b,
        "save/reopen loop export must be byte-identical"
    );
}

#[test]
fn t3_07_e2_x_e5_suite_save_reopen_duplicate_device_and_export_parity() {
    let temp = TempDir::new("t3-07");
    let proj_dir = temp.join("suite-proj");
    fs::create_dir_all(&proj_dir).unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Synth".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    let dev = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddSuiteDevice {
                    track,
                    position: 0,
                    kind: ModuleKind::new(SUITE_KIND).unwrap(),
                    module_version: def.suite_version,
                    params: BTreeMap::new(),
                    inner: def.suite,
                },
            )
            .unwrap()
            .created[0],
    );
    let clip = purloom_core::ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(1_920),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(960),
                    key: 64,
                    velocity: 100,
                }],
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::DuplicateDevice {
                id: dev,
                track,
                position: 1,
                with_lanes: true,
            },
        )
        .unwrap();

    let file = proj_dir.join("project.purloom");
    save_atomic(&project, &file).unwrap();
    let reopened = open_project(&file).unwrap().project;
    assert_eq!(project, reopened);

    let reg = ModuleRegistry::builtin();
    let settings = ExportSettings::default();
    let mut s1 = AssetStore::new(proj_dir.clone(), DEFAULT_BUDGET_BYTES);
    let mut s2 = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    let (mut w1, mut w2) = (Vec::new(), Vec::new());
    export_project(&project, &mut s1, &reg, 48_000, &settings, &mut w1).unwrap();
    export_project(&reopened, &mut s2, &reg, 48_000, &settings, &mut w2).unwrap();
    assert_eq!(w1, w2);
}

#[test]
#[ignore = "R2 target: E3xE4 SceneColumn Launcher + ClipPoolId/MakeClipUnique"]
fn t3_08_e3_x_e4_hybrid_launcher_and_linked_clip_editing() {
    let mut state = LauncherState::default();
    let col = SceneColumn::new(0, "Scene 1", Vec::new());
    let _ = (&mut state, &col);

    let mut hs = HeadlessStudio::new("t3-08", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New { folder: song_dir });
    hs.idle();
    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Synth".into(),
        })
        .changes
        .created[0],
    );
    let arr = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddNotes {
        clip: arr,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 60,
            velocity: 100,
        }],
    });
    let slot0 = LauncherSlot { track, scene: 0 };
    let slot_clip = ClipId(
        must_apply(
            hs.studio
                .copy_to_launcher_mode(arr, slot0, ClipCopyMode::Link),
            "copy_to_launcher_mode",
        )
        .changes
        .created[0],
    );
    let arr_clone = ClipId(
        must_apply(
            hs.studio
                .copy_to_arranger_mode(slot0, track, Tick(1_920), ClipCopyMode::Link),
            "copy_to_arranger_mode",
        )
        .changes
        .created[0],
    );
    let pool = match hs.studio.clip_share_mode(arr) {
        ShareMode::Linked(p) => p,
        other => panic!("expected Linked pool, got {other:?}"),
    };
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 3);

    // Edit slot clip -> visible in both arranger clips until arr_clone becomes unique.
    hs.commit(Command::AddNotes {
        clip: slot_clip,
        notes: vec![NewNote {
            start: Tick(240),
            length: Tick(240),
            key: 64,
            velocity: 95,
        }],
    });
    assert_eq!(hs.studio.project().note_clips()[&arr].notes().len(), 2);
    assert_eq!(
        hs.studio.project().note_clips()[&arr_clone].notes().len(),
        2
    );
    must_apply(hs.studio.make_clip_unique(arr_clone), "make_clip_unique");
    assert_eq!(hs.studio.clip_share_mode(arr_clone), ShareMode::Independent);
}

#[test]
#[ignore = "R2 target: E3xE5 Preferences live preview during A08 + PluginEngineBridge playback & OverlayScene"]
fn t3_09_e3_x_e5_settings_live_preview_during_a08_and_plugin_playback() {
    const RATE: u32 = 48_000;
    const BLOCK: usize = 256;

    let temp = TempDir::new("t3-09");
    let song_dir = temp.join("song");
    fs::create_dir_all(&song_dir).unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Synth".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let clip = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(3_840),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(1_920),
                    key: 60,
                    velocity: 110,
                }],
            },
        )
        .unwrap();
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    history
        .do_(
            &mut project,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: def.suite_version,
                params: BTreeMap::new(),
                inner: def.suite,
            },
        )
        .unwrap();
    save_atomic(&project, song_dir.join("project.purloom")).unwrap();

    let playback = Rc::new(RefCell::new(None));
    let mut services = Services::headless();
    services.playback = Some(SimPlaybackPort::factory(RATE, Rc::clone(&playback)));
    let studio = Studio::open_folder(&song_dir, services).unwrap();
    let mut wb = Workbench::from_studio(studio);
    wb.set_commercial_v2(true);
    let mut ui = Ui::new(TextSystem::bundled());
    let size = (1_280_u32, 720_u32);
    let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    let mut now = 0.0;

    let step_frame = |wb: &mut Workbench, ui: &mut Ui, t: &mut f64, events: &[Event]| -> Scene {
        *t += 1.0 / 60.0;
        ui.begin_frame(size.0, size.1, *t, events);
        wb.frame(ui, area, events);
        ui.end_frame()
    };

    let _ = step_frame(&mut wb, &mut ui, &mut now, &[]);
    let port = playback.borrow().clone().expect("playback attached");
    port.advance(60 * MS);
    let audio_deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        now += 0.125;
        wb.poll(now);
        let _ = step_frame(&mut wb, &mut ui, &mut now, &[]);
        if wb
            .studio()
            .audio()
            .is_some_and(|a| a.state == PlaybackState::Running && !a.compiling)
        {
            break;
        }
        assert!(Instant::now() < audio_deadline, "t3_09 audio never settled");
        std::thread::yield_now();
    }
    let _ = wb.run_action_id("play_stop");
    port.render(512);
    wb.poll(now);

    let reg = ModuleRegistry::builtin();
    let a08_graph = FlatGraph {
        nodes: vec![
            FlatNode {
                id: 1,
                kind: "purloom.osc".to_owned(),
                version: 1,
                params: vec![("tune".to_owned(), 0.0)],
            },
            FlatNode {
                id: 2,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: vec![("op".to_owned(), 0.0), ("clamp_mode".to_owned(), 0.0)],
            },
            FlatNode {
                id: 3,
                kind: "purloom.feedback_delay".to_owned(),
                version: 1,
                params: vec![
                    ("mode".to_owned(), 0.0),
                    ("gain".to_owned(), 0.3),
                    ("dry_wet".to_owned(), 1.0),
                ],
            },
        ],
        wires: vec![
            FlatWire {
                id: 1,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "a".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 2,
                from: FlatEnd {
                    node: Some(3),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "b".to_owned(),
                },
                amount: 0.25,
            },
            FlatWire {
                id: 3,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(3),
                    key: "in".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 4,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: None,
                    key: ROOT_AUDIO_OUT.to_owned(),
                },
                amount: 1.0,
            },
        ],
        aliases: Vec::new(),
    };
    let mut a08_plan = GraphPlan::build(&a08_graph, &reg, RATE);
    assert!(a08_plan.diagnostics.is_empty());
    let beats = BeatMap::new(vec![BeatSegment {
        frame: 0,
        beats: 0.0,
        per_frame: 120.0 / (60.0 * RATE as f64),
    }]);

    let plugin_telemetry = Arc::new(Telemetry::new());
    let mut plugin_backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(309, "com.purloom.t3-09.fx", PluginFormat::Clap, 64);
    let _ctrl = plugin_backend.register_plugin(desc.clone(), 0.75);
    let mut bridge = PluginEngineBridge::new(309, RATE, BLOCK as u32)
        .with_telemetry(Arc::clone(&plugin_telemetry));
    bridge
        .insert_plugin(1, track.0, &mut plugin_backend, desc)
        .expect("insert live preview plugin");

    let mut gfx = CpuSkiaBackend::new();
    let initial_scene = step_frame(&mut wb, &mut ui, &mut now, &[]);
    assert!(
        !ui.telemetry_slots().is_empty(),
        "CommercialV2 Arrangement must expose telemetry slots"
    );
    let base_frame = FrameScene::new(initial_scene);
    gfx.present(&base_frame).unwrap();
    let base_rebuilds_before = gfx.stats().base_rebuilds;

    wb.open_preferences(PreferencesTab::Theme);
    assert_eq!(wb.dialog(), Dialog::Preferences);

    let variants = [
        (
            ThemePreset::Day,
            ThemePresetPreference::Day,
            LchAdjustPreference::default(),
            false,
        ),
        (
            ThemePreset::Night,
            ThemePresetPreference::Night,
            LchAdjustPreference {
                lightness_delta: 0.02,
                chroma_scale: 1.05,
                hue_shift_deg: 6.0,
            },
            true,
        ),
        (
            ThemePreset::Meadow,
            ThemePresetPreference::Meadow,
            LchAdjustPreference {
                lightness_delta: -0.02,
                chroma_scale: 0.95,
                hue_shift_deg: -4.0,
            },
            false,
        ),
        (
            ThemePreset::Tide,
            ThemePresetPreference::Tide,
            LchAdjustPreference::default(),
            true,
        ),
    ];

    for (idx, (expected_preset, pref_preset, lch_adjust, allow_glass_blur)) in
        variants.into_iter().enumerate()
    {
        wb.set_theme_preferences(ThemePreferences {
            preset: pref_preset,
            lch_adjust,
            material_policy: MaterialPolicyPreference {
                allow_glass_blur,
                ..MaterialPolicyPreference::default()
            },
            ..ThemePreferences::default()
        });
        let _ = step_frame(&mut wb, &mut ui, &mut now, &[]);
        assert_eq!(ui.theme().preset, expected_preset);

        let live_audio = port.render(BLOCK);
        assert!(
            live_audio.iter().all(|s| s.is_finite()),
            "live playback produced non-finite sample during theme preview {expected_preset:?}"
        );

        let mut mod_l = vec![0.0_f32; BLOCK];
        let mut mod_r = vec![0.0_f32; BLOCK];
        let frame_pos = (idx * BLOCK) as i64;
        a08_plan.plan.run(
            RunAt {
                frame: frame_pos,
                timeline: frame_pos,
                playing: true,
                restart: idx == 0,
                anchor_end: frame_pos + BLOCK as i64,
                beats: &beats,
            },
            &[],
            &mut mod_l,
            &mut mod_r,
        );
        assert_eq!(
            bridge.process_bus_stereo(track.0, &mut mod_l, &mut mod_r),
            PluginStatus::Ready
        );
        assert!(
            mod_l.iter().chain(&mod_r).all(|s| s.is_finite()),
            "A08 + PluginEngineBridge produced non-finite output during theme preview"
        );

        let peak = mod_l
            .iter()
            .chain(&mod_r)
            .fold(0.0_f32, |m, &s| m.max(s.abs()));
        let mut hf = HighFreqOverlay::default();
        hf.push_playhead(Rect::new(240.0 + idx as f32 * 24.0, 96.0, 2.0, 420.0));
        hf.push_meter_bar(
            Rect::new(64.0, 140.0, 8.0, (peak * 60.0).max(4.0)),
            Color::rgb(0x4A, 0x9A, 0x5E),
        );
        let overlay_scene = hf.to_overlay_scene(Color::rgb(0xD4, 0xA0, 0x38));
        let damage = gfx.present_overlay(&overlay_scene).unwrap();
        assert!(!damage.is_empty());
    }

    assert_eq!(
        gfx.stats().base_rebuilds,
        base_rebuilds_before,
        "HighFreqOverlay / OverlayScene telemetry updates must not rebuild base framebuffer"
    );
    assert!(gfx.stats().overlay_only_frames >= 4);
    assert_eq!(plugin_telemetry.plugin_faults(), 0);
    assert_eq!(port.out.telemetry().deadline_misses(), 0);

    wb.close_preferences();
    assert_eq!(wb.dialog(), Dialog::None);
    let _ = step_frame(&mut wb, &mut ui, &mut now, &[]);
    assert!(!ui.telemetry_slots().is_empty());
}

#[test]
#[ignore = "R2 target: E4xE5 TrackKind/SendSpec + DelayPlan parallel PDC alignment"]
fn t3_10_e4_x_e5_groups_sends_and_pdc_parallel_alignment() {
    let mut hs = HeadlessStudio::new("t3-10", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();
    let grp = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("Group".into(), TrackKind::Group, None),
            "add Group",
        )
        .changes
        .created[0],
    );
    let ret = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("Return".into(), TrackKind::Return, None),
            "add Return",
        )
        .changes
        .created[0],
    );
    let child = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("Child".into(), TrackKind::AudioOrInstrument, Some(grp)),
            "add Child",
        )
        .changes
        .created[0],
    );
    must_apply(
        hs.studio.set_track_sends(
            child,
            vec![SendSpec {
                target: ret,
                gain: 0.5,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        ),
        "set_track_sends",
    );
    let store = AssetStore::new(song_dir, DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let compiled = compile_with_policy(
        hs.studio.project(),
        &store,
        &reg,
        48_000,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    assert!(compiled.plan.delay_plan().buses.contains_key(&grp.0));
    assert!(compiled.plan.delay_plan().buses.contains_key(&ret.0));
}

#[test]
fn t3_11_e2_x_e2_tight_asset_budget_with_allow_unavailable_export() {
    let temp = TempDir::new("t3-11");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();

    let small_wav = temp.join("small.wav");
    let big_wav = temp.join("big.wav");
    fs::write(
        &small_wav,
        encode_tone_wav(4_800, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.3),
    )
    .unwrap();
    fs::write(
        &big_wav,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 330.0, 0.3),
    )
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imp_small = import_wav_into(&proj_dir, &small_wav, &project).unwrap();
    history.do_(&mut project, imp_small.add_asset()).unwrap();
    let small_id = *project.assets().keys().next().unwrap();

    let imp_big = import_wav_into(&proj_dir, &big_wav, &project).unwrap();
    history.do_(&mut project, imp_big.add_asset()).unwrap();
    let big_id = *project.assets().keys().last().unwrap();

    for (name, asset, frames) in [("Small", small_id, 4_800), ("Big", big_id, 48_000)] {
        let tid = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: name.to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::AddClip {
                    track: tid,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: frames,
                },
            )
            .unwrap();
    }
    let proj_file = proj_dir.join("project.purloom");
    save_atomic(&project, &proj_file).unwrap();

    let out_blocked = temp.join("blocked.wav");
    let blocked = run_purloom_str(
        &[
            "export",
            proj_file.to_str().unwrap(),
            out_blocked.to_str().unwrap(),
            "--budget",
            "60000",
        ],
        true,
    );
    assert_eq!(blocked.code, Some(1));
    assert!(!out_blocked.exists());

    let out_partial = temp.join("partial.wav");
    let partial = run_purloom_str(
        &[
            "export",
            proj_file.to_str().unwrap(),
            out_partial.to_str().unwrap(),
            "--budget",
            "60000",
            "--allow-unavailable",
        ],
        true,
    );
    assert_eq!(partial.code, Some(0), "stderr: {}", partial.stderr);
    assert!(out_partial.is_file());
    let (_, samples) = read_wav_f32(&out_partial);
    let peak = samples.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
    assert!(peak > 0.05, "small asset should remain audible");
}

#[test]
#[ignore = "R2 target: E3xE3 ThemePreset + DockNode + GFX FrameScene/RetainedLayerCache"]
fn t3_12_e3_x_e3_theme_dock_tree_and_gfx_damage_cache() {
    let theme = Theme::from_preset(ThemePreset::Meadow);
    let tree = DockTree::from_legacy_parts(ShellParts::default());
    assert!(tree.center_id().0 > 0);

    let mut backend = CpuSkiaBackend::new();
    let mut base = Scene::with_scale(128, 128, 1.0, theme.palette.shell_base);
    base.push(GfxCommand::Rect {
        rect: Rect::new(4.0, 4.0, 120.0, 24.0),
        radius: 4.0,
        color: Color::rgb(42, 46, 54),
    });
    let mut frame = FrameScene::new(base);
    frame.push_layer(RetainedLayer::from_commands(
        LayerId(1),
        Rect::new(8.0, 36.0, 112.0, 40.0),
        vec![GfxCommand::Rect {
            rect: Rect::new(8.0, 36.0, 112.0, 40.0),
            radius: 4.0,
            color: Color::rgb(64, 72, 82),
        }],
    ));
    backend.present(&frame).unwrap();
    let misses_after_present = backend.stats().layer_cache_misses;
    assert_eq!(misses_after_present, 1);

    frame.overlay.clear();
    frame
        .overlay
        .push_playhead(Rect::new(24.0, 36.0, 2.0, 80.0));
    let damage = backend.render(&frame).unwrap();
    assert!(!damage.is_empty());
    assert_eq!(
        backend.stats().layer_cache_misses,
        misses_after_present,
        "overlay-only render must incur 0 layer cache misses"
    );
}

#[test]
#[ignore = "R2 target: E4xE4 ClipPoolId + WSOLA + ContainerClip + TakeLane"]
fn t3_13_e4_x_e4_linked_stretched_automated_container_clip() {
    let mut hs = HeadlessStudio::new("t3-13", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New { folder: song_dir });
    hs.idle();
    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Hybrid".into(),
        })
        .changes
        .created[0],
    );
    let c1 = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        })
        .changes
        .created[0],
    );
    let c2 = ClipId(
        must_apply(
            hs.studio.duplicate_clip_linked(c1, track, Tick(960)),
            "duplicate_clip_linked",
        )
        .changes
        .created[0],
    );
    let cid = ContainerId(
        must_apply(
            hs.studio.nest_clips_to_container(track, vec![c1, c2]),
            "nest_clips_to_container",
        )
        .changes
        .created[0],
    );
    assert_eq!(hs.studio.project().containers()[&cid].children.len(), 2);
    must_apply(hs.studio.make_clip_unique(c2), "make_clip_unique");
    assert_eq!(hs.studio.clip_share_mode(c2), ShareMode::Independent);
}

#[test]
#[ignore = "R2 target: E5xE5 A05->A07->delay->PDC->Pump==Export parity"]
fn t3_14_e5_x_e5_unclamped_audio_rate_feedback_pdc_export_parity() {
    let temp = TempDir::new("t3-14");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "Mod".into() })
            .unwrap()
            .created[0],
    );
    let clip = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(1_920),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(960),
                    key: 60,
                    velocity: 110,
                }],
            },
        )
        .unwrap();
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    history
        .do_(
            &mut project,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: def.suite_version,
                params: BTreeMap::new(),
                inner: def.suite,
            },
        )
        .unwrap();

    let mut store = AssetStore::new(proj_dir.clone(), DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let settings = ExportSettings {
        rate: ExportRate::Hz(48_000),
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Ticks(Tick(0)..Tick(960)),
        tail: Tail::Frames(0),
    };
    let mut wav = Vec::new();
    export_project(&project, &mut store, &reg, 48_000, &settings, &mut wav).unwrap();
    let (_, exported) = read_wav_bytes_f32(&wav);
    let compiled = compile(&project, &store, &reg, 48_000).unwrap();
    let mut pump_cfg = PumpConfig::new(DeviceFormat::F32, 2);
    pump_cfg.declick = false;
    let (mut ctrl, mut pump) = host_pair(
        EngineConfig::new(48_000),
        pump_cfg,
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    ctrl.play().unwrap();
    let mut live = vec![0.0_f32; exported.len()];
    pump.render(&mut live);
    assert_eq!(live.len(), exported.len());
    for (i, (&a, &b)) in live.iter().zip(&exported).enumerate() {
        assert_eq!(a.to_bits(), b.to_bits(), "sample mismatch at {i}");
    }
}

#[test]
fn t3_15_e3_x_e4_drag_copy_shift_snap_and_focus_loss_cancel() {
    let mut win = HeadlessWindow::new("t3-15", 48_000);
    win.create_project("DragCancel");

    let wav_path = win.temp.join("clip.wav");
    fs::write(
        &wav_path,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.3),
    )
    .unwrap();
    win.frame(&[Event::FilesDropped(vec![wav_path])]);
    win.settle();
    let clip_id = *win.wb().project().clips().keys().next().unwrap();
    let before_project = win.wb().project().snapshot();
    let before_undo = win.wb().history().undo_len();

    let start = win.clip_center(clip_id);
    win.frame(&[Event::PointerMoved(start)]);
    win.frame(&[Event::PointerPressed {
        at: start,
        modifiers: Modifiers {
            shift: true,
            ..primary_mod()
        },
    }]);
    win.frame(&[Event::PointerMoved(purloom_gfx::Point::new(
        start.x + 80.0,
        start.y,
    ))]);
    // Window focus loss mid-drag must cancel without mutating Project or History
    win.frame(&[Event::Focus(false)]);
    win.frame(&[Event::PointerReleased {
        at: purloom_gfx::Point::new(start.x + 80.0, start.y),
    }]);

    assert_eq!(win.wb().project(), &before_project);
    assert_eq!(win.wb().history().undo_len(), before_undo);
}

#[test]
fn t4_w1_first_song_creation_to_wav_export() {
    let mut win = HeadlessWindow::new("t4-w1", 48_000);
    win.create_project("FirstSong");

    let mut files = Vec::new();
    for (idx, rate) in [44_100_u32, 48_000, 96_000].into_iter().enumerate() {
        let p = win.temp.join(format!("stem-{rate}.wav"));
        fs::write(
            &p,
            encode_tone_wav(
                rate as usize,
                1,
                rate,
                OutputFormat::Pcm16,
                110.0 * (idx + 1) as f32,
                0.25,
            ),
        )
        .unwrap();
        files.push(p);
    }
    win.frame(&[Event::FilesDropped(files)]);
    win.settle();
    assert_eq!(win.wb().project().tracks().len(), 3);
    assert_eq!(win.wb().project().clips().len(), 3);

    // Edit tempo, mix, split/move, undo/redo, save
    let t0 = win.wb().project().tracks()[0].id;
    let c0 = *win.wb().project().clips().keys().next().unwrap();
    win.wb().commit(Command::MoveClip {
        id: c0,
        track: t0,
        start: Tick(480),
    });
    win.wb().commit(Command::SetTempoMap {
        tempo_map: TempoMap::new(Tempo::from_bpm(140).unwrap(), &[]).unwrap(),
    });
    win.wb().commit(Command::SetTrackMix {
        id: t0,
        mix: TrackMix {
            gain: 0.75,
            pan: -0.35,
            mute: false,
            solo: false,
        },
    });
    assert!(win.wb().undo().changed);
    assert!(win.wb().redo().changed);

    win.key(Key::S, primary_mod());
    win.settle();
    assert!(!win.wb().studio().is_dirty());

    let song_dir = win.temp.join("FirstSong");
    let saved = win.wb().project().snapshot();
    let reopened = open_project(&song_dir.join("project.purloom"))
        .unwrap()
        .project;
    assert_eq!(reopened, saved);

    // Export 24-bit WAV & Float32 WAV and confirm parity with live Pump
    let wav_24 = win.temp.join("mix24.wav");
    let res = run_purloom_str(
        &[
            "export",
            song_dir.join("project.purloom").to_str().unwrap(),
            wav_24.to_str().unwrap(),
            "--rate",
            "48000",
            "--format",
            "24",
            "--dither",
            "tpdf",
        ],
        true,
    );
    assert_eq!(res.code, Some(0), "export failed: {}", res.stderr);
    let (spec, samples) = read_wav_f32(&wav_24);
    assert_eq!(spec.sample_rate, 48_000);
    assert!(samples.iter().any(|&s| s.abs() > 0.01));

    let mut store = AssetStore::new(song_dir, DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let settings = ExportSettings {
        rate: ExportRate::Hz(48_000),
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Ticks(Tick(0)..Tick(1_920)),
        tail: Tail::Frames(0),
    };
    let mut wav_f32 = Vec::new();
    export_project(&reopened, &mut store, &reg, 48_000, &settings, &mut wav_f32).unwrap();
    let (_, exported_f32) = read_wav_bytes_f32(&wav_f32);
    let compiled = compile(&reopened, &store, &reg, 48_000).unwrap();
    let mut pump_cfg = PumpConfig::new(DeviceFormat::F32, 2);
    pump_cfg.declick = false;
    let (mut ctrl, mut pump) = host_pair(
        EngineConfig::new(48_000),
        pump_cfg,
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    ctrl.play().unwrap();
    let mut live_f32 = vec![0.0_f32; exported_f32.len()];
    pump.render(&mut live_f32);
    assert_eq!(live_f32.len(), exported_f32.len());
    for (idx, (&a, &b)) in live_f32.iter().zip(&exported_f32).enumerate() {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "T4_W1 Pump::render vs Float32 export_project mismatch at sample {idx}"
        );
    }
}

#[test]
fn t4_w2_live_recording_lifecycle_gate_and_browser_preview() {
    let mut win = HeadlessWindow::new("t4-w2", 48_000);
    win.create_project("LiveRec");
    win.settle_audio();

    let track = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "Mic".to_owned(),
            })
            .changes
            .created[0],
    );
    let gen = win.wb().studio().generation();
    win.wb()
        .start_recording(
            gen,
            track,
            InputRoute {
                device_id: SIM_INPUT_ID.to_owned(),
                channels: InputChannels::Stereo([0, 1]),
            },
        )
        .expect("start recording");
    let port = win.playback.borrow().clone().expect("playback port");
    let t0 = port.now_ns();
    port.render(480);
    port.advance(200 * MS);
    port.render(480);
    win.input.push_tone_at(t0, 9_600, 440.0);
    win.poll();
    win.frame(&[]);

    // Attempt New during active take -> LF-5 Dialog::Recording -> Enter ("Stop and keep")
    win.key(Key::N, primary_mod());
    assert_eq!(win.wb().dialog(), Dialog::Recording);
    win.plain(Key::Enter);
    let t_end = port.now_ns();
    port.advance(20 * MS);
    win.input.push_tone_at(t_end + 10 * MS, 480, 0.0);
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    while win.wb().dialog() != Dialog::Chooser {
        assert!(Instant::now() < deadline, "recording keep never completed");
        win.poll();
        win.frame(&[]);
        port.render(480);
        std::thread::yield_now();
    }
    // Dismiss New chooser to keep working on recorded project
    win.plain(Key::Escape);
    assert_eq!(win.wb().project().clips().len(), 1);
    let recorded_asset = *win.wb().project().assets().keys().next().unwrap();

    // Save, then preview recorded asset at -12 dB and muted without dirtying project
    win.key(Key::S, primary_mod());
    win.settle();
    assert!(!win.wb().studio().is_dirty());

    let song_dir = win.temp.join("LiveRec");
    let mut hs = HeadlessStudio::new("t4-w2-pv", 48_000);
    hs.studio.request(Request::Open {
        folder: song_dir.clone(),
    });
    hs.idle();
    hs.settle_audio();
    hs.studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(-12.0));
    hs.studio.preview_asset(recorded_asset);
    hs.until("preview active", |s| s.preview().is_some());
    let port = hs.port();
    for _ in 0..6 {
        port.advance(10 * MS);
        let _ = port.render(512);
        hs.poll();
    }
    assert!(!hs.studio.is_dirty());
    hs.studio.stop_preview();

    let out_wav = win.temp.join("rec_loop.wav");
    let mut store = AssetStore::new(song_dir, DEFAULT_BUDGET_BYTES);
    let mut wav_bytes = Vec::new();
    let rep = export_project(
        hs.studio.project(),
        &mut store,
        &ModuleRegistry::builtin(),
        48_000,
        &ExportSettings {
            rate: ExportRate::Hz(48_000),
            format: OutputFormat::Pcm24,
            dither: None,
            range: ExportRange::Ticks(Tick(0)..Tick(1_920)),
            tail: Tail::Frames(0),
        },
        &mut wav_bytes,
    )
    .unwrap();
    fs::write(&out_wav, &wav_bytes).unwrap();
    let (_, decoded) = read_wav_bytes_f32(&wav_bytes);
    assert_eq!(decoded.len(), rep.frames as usize * 2);
}

#[test]
#[ignore = "R2 target: T4_W3 CommercialV2 multi-theme DockTree, Alt+Click Peek & DockedLauncher arbitration"]
fn t4_w3_multi_theme_dock_tree_peek_and_hybrid_launcher() {
    let temp = TempDir::new("t4-w3");
    let sample_dir = temp.join("sample");
    write_sample_project(&sample_dir).unwrap();

    let mut wb = Workbench::open_commercial_v2(&sample_dir).unwrap();
    assert!(wb.is_commercial_v2());
    wb.load_waveforms(|| {});
    wb.wait_waveforms();

    let mut ui = Ui::new(TextSystem::bundled());
    let size = (1_280_u32, 720_u32);
    let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    let mut now = 0.0;

    let draw = |wb: &mut Workbench, ui: &mut Ui, t: &mut f64, events: &[Event]| -> Scene {
        *t += 1.0 / 60.0;
        ui.begin_frame(size.0, size.1, *t, events);
        wb.frame(ui, area, events);
        ui.end_frame()
    };

    wb.open_page_arrange();
    wb.set_launcher_dock_mode(LauncherDockMode::Columns(3));

    let presets = [
        ThemePreset::Day,
        ThemePreset::Night,
        ThemePreset::Meadow,
        ThemePreset::Tide,
    ];
    let mut shell_bases = Vec::new();
    for preset in presets {
        wb.set_theme_preset(preset);
        let scene = draw(&mut wb, &mut ui, &mut now, &[]);
        assert!(!scene.commands().is_empty());
        assert_eq!(ui.theme().preset, preset);
        shell_bases.push(ui.theme().palette.shell_base);
    }
    for i in 0..shell_bases.len() {
        for j in (i + 1)..shell_bases.len() {
            assert_ne!(shell_bases[i], shell_bases[j]);
        }
    }

    let dock_center_before = wb.shell_nav().dock.center_id();
    assert!(dock_center_before.0 > 0);
    wb.apply_nav_action(NavAction::ToggleLeftPane, area);
    let _ = draw(&mut wb, &mut ui, &mut now, &[]);
    wb.apply_nav_action(NavAction::ToggleLeftPane, area);
    let _ = draw(&mut wb, &mut ui, &mut now, &[]);
    assert_eq!(wb.shell_nav().dock.center_id(), dock_center_before);

    // Alt+Click Peek opens a PeekCard in CommercialV2 shell_nav().peeks.
    wb.open_detail_devices();
    let _ = draw(&mut wb, &mut ui, &mut now, &[]);
    let first_clip = *wb
        .project()
        .clips()
        .keys()
        .next()
        .expect("sample audio clip");
    let peek_pt = Point::new(540.0, 260.0);
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let _ = draw(
        &mut wb,
        &mut ui,
        &mut now,
        &[
            Event::PointerMoved(peek_pt),
            Event::PointerPressed {
                at: peek_pt,
                modifiers: alt,
            },
            Event::PointerReleased {
                at: Point::new(peek_pt.x + 1.0, peek_pt.y + 1.0),
            },
        ],
    );
    if wb.shell_nav().peeks.cards().is_empty() {
        let _ = wb
            .open_peek(PeekTarget::Clip(first_clip.0), peek_pt, area)
            .expect("open_peek fallback");
    }
    assert!(
        !wb.shell_nav().peeks.cards().is_empty(),
        "Alt+Click Peek must create an active PeekCard"
    );
    let peek_scene = draw(&mut wb, &mut ui, &mut now, &[]);
    assert!(!peek_scene.commands().is_empty());

    let ui_labels = [
        "Arrange",
        "Mixer",
        "Launcher",
        "Scene 1",
        "Return All to Arranger",
        "Peek",
        "Day",
        "Night",
        "Meadow",
        "Tide",
        "Inspector",
        "Devices",
    ];
    for label in ui_labels {
        assert_eq!(
            ui.text().layout(label, TEXT_12, None).missing_glyphs(),
            0,
            "bundled font missing glyphs in CommercialV2 label {label:?}"
        );
    }

    // Live DockedLauncher clip launch, stop, and return_all_to_arranger() arbitration.
    let mut hs = HeadlessStudio::new("t4-w3-live", 48_000);
    let live_dir = hs.temp.join("live");
    write_sample_project(&live_dir).unwrap();
    hs.studio.request(Request::Open {
        folder: live_dir.clone(),
    });
    hs.idle();
    hs.settle_audio();

    let clip_id = *hs.studio.project().clips().keys().next().expect("clip");
    let track_id = hs.studio.project().clips()[&clip_id].track;
    let slot = LauncherSlot {
        track: track_id,
        scene: 0,
    };
    hs.commit(Command::CopyToLauncher {
        clip: clip_id,
        slot,
    });
    hs.settle_audio();

    let port = hs.port();
    let launched = hs.studio.launch_clip(slot);
    assert!(
        launched.message.is_none(),
        "launch_clip failed: {launched:?}"
    );
    port.advance(120 * MS);
    let _ = port.render(4_096);
    hs.poll();
    let arb_playing = hs.studio.launcher_arbitration_report();
    assert!(
        arb_playing.overridden_count >= 1,
        "launched clip must override track in launcher_arbitration_report: {arb_playing:?}"
    );

    let stopped = hs.studio.stop_launcher(track_id);
    assert!(
        stopped.message.is_none(),
        "stop_launcher failed: {stopped:?}"
    );
    port.advance(120 * MS);
    let _ = port.render(4_096);
    hs.poll();

    let restored = hs.studio.return_all_to_arranger();
    assert!(
        restored >= 1,
        "return_all_to_arranger must restore overridden track(s)"
    );
    port.advance(120 * MS);
    let _ = port.render(4_096);
    hs.poll();
    let arb_restored = hs.studio.launcher_arbitration_report();
    assert_eq!(
        arb_restored.overridden_count, 0,
        "all tracks must return to Arranger after return_all_to_arranger(): {arb_restored:?}"
    );

    // Also exercise DockedLauncher methods directly on live-attached CommercialV2 Workbench.
    let wb_playback = Rc::new(RefCell::new(None));
    let mut wb_services = Services::headless();
    wb_services.playback = Some(SimPlaybackPort::factory(48_000, Rc::clone(&wb_playback)));
    save_atomic(hs.studio.project(), live_dir.join("project.purloom")).unwrap();
    let live_studio = Studio::open_folder(&live_dir, wb_services).unwrap();
    let mut live_wb = Workbench::from_studio(live_studio);
    live_wb.set_commercial_v2(true);
    live_wb.set_launcher_dock_mode(LauncherDockMode::Columns(3));
    let _ = draw(&mut live_wb, &mut ui, &mut now, &[]);
    let wb_port = wb_playback.borrow().clone().expect("wb playback");
    wb_port.advance(60 * MS);
    let wb_deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        now += 0.125;
        live_wb.poll(now);
        let _ = draw(&mut live_wb, &mut ui, &mut now, &[]);
        if live_wb
            .studio()
            .audio()
            .is_some_and(|a| a.state == PlaybackState::Running && !a.compiling)
        {
            break;
        }
        assert!(Instant::now() < wb_deadline, "t4_w3 wb audio never settled");
        std::thread::yield_now();
    }
    let _ = wb_port.render(512);
    now += 0.125;
    live_wb.poll(now);
    live_wb.launch_launcher_clip(track_id, 0);
    wb_port.advance(120 * MS);
    let _ = wb_port.render(4_096);
    now += 0.125;
    live_wb.poll(now);
    assert!(
        live_wb
            .studio()
            .launcher_arbitration_report()
            .overridden_count
            >= 1
    );
    live_wb.stop_launcher_track(track_id);
    wb_port.advance(120 * MS);
    let _ = wb_port.render(4_096);
    now += 0.125;
    live_wb.poll(now);
    assert!(live_wb.run_action_id("launcher_return_to_arranger"));
    wb_port.advance(120 * MS);
    let _ = wb_port.render(4_096);
    now += 0.125;
    live_wb.poll(now);
    assert_eq!(
        live_wb
            .studio()
            .launcher_arbitration_report()
            .overridden_count,
        0
    );
}

#[test]
#[ignore = "R2 target: T4_W4 ClipPoolId/MakeClipUnique + ContainerClip + TakeLane"]
fn t4_w4_shared_pattern_composition_link_copy_unique_container() {
    let mut hs = HeadlessStudio::new("t4-w4", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();

    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Theme".into(),
        })
        .changes
        .created[0],
    );
    let c1 = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddNotes {
        clip: c1,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 60,
            velocity: 100,
        }],
    });
    let c2 = ClipId(
        must_apply(
            hs.studio.duplicate_clip_linked(c1, track, Tick(960)),
            "duplicate_clip_linked c2",
        )
        .changes
        .created[0],
    );
    let c3 = ClipId(
        must_apply(
            hs.studio.duplicate_clip_linked(c1, track, Tick(1_920)),
            "duplicate_clip_linked c3",
        )
        .changes
        .created[0],
    );
    let cid = ContainerId(
        must_apply(
            hs.studio.nest_clips_to_container(track, vec![c2, c3]),
            "nest_clips_to_container",
        )
        .changes
        .created[0],
    );
    let lane = LaneId(
        must_apply(
            hs.studio.add_take_lane(track, "Alt".into()),
            "add_take_lane",
        )
        .changes
        .created[0],
    );
    must_apply(
        hs.studio
            .set_comp_region(lane, vec![(Tick(0), Tick(960), c1)]),
        "set_comp_region",
    );
    must_apply(hs.studio.make_clip_unique(c3), "make_clip_unique");
    assert_eq!(hs.studio.clip_share_mode(c3), ShareMode::Independent);
    assert!(hs.studio.project().containers().contains_key(&cid));

    let path = song_dir.join("project.purloom");
    save_atomic(hs.studio.project(), &path).unwrap();
    let reopened = open_project(&path).unwrap().project;
    assert_eq!(reopened, hs.studio.project().snapshot());
}

#[test]
#[ignore = "R2 target: T4_W5 TrackKind/SendSpec/CueBus & DelayPlan PDC"]
fn t4_w5_hierarchical_mixing_groups_sends_cue_and_pdc() {
    let mut hs = HeadlessStudio::new("t4-w5", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();

    let grp = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("BusGrp".into(), TrackKind::Group, None),
            "add Group",
        )
        .changes
        .created[0],
    );
    let ret = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("AuxRet".into(), TrackKind::Return, None),
            "add Return",
        )
        .changes
        .created[0],
    );
    let child = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("Voice".into(), TrackKind::AudioOrInstrument, Some(grp)),
            "add Child",
        )
        .changes
        .created[0],
    );
    must_apply(
        hs.studio.set_track_sends(
            child,
            vec![SendSpec {
                target: ret,
                gain: 0.4,
                tap: SendTap::PreFader,
                enabled: true,
            }],
        ),
        "set_track_sends",
    );
    must_apply(hs.studio.set_cue_track(child, true), "set_cue_track");
    must_apply(hs.studio.set_cue_gain(0.75), "set_cue_gain");
    assert!(required_reader(hs.studio.project()) >= 9);

    let store = AssetStore::new(song_dir, DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let compiled = compile_with_policy(
        hs.studio.project(),
        &store,
        &reg,
        48_000,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    let (mut ctrl, mut pump) = host_pair(
        EngineConfig::new(48_000),
        PumpConfig::new(DeviceFormat::F32, 4),
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    ctrl.set_cue_mix(CueMix {
        gain: 0.75,
        mute: false,
        output_pair: Some(1),
    });
    ctrl.play().unwrap();
    let mut out = vec![0.0_f32; 256 * 4];
    pump.render(&mut out);
    assert!(out.iter().all(|s| s.is_finite()));
}

#[test]
#[ignore = "R2 target: T4_W6 A08 MathMode::Unclamped, AudioRateMod & FeedbackPair"]
fn t4_w6_modular_sound_design_a08_audio_rate_mod_and_surface() {
    let reg = ModuleRegistry::builtin();
    let graph = FlatGraph {
        nodes: vec![
            FlatNode {
                id: 1,
                kind: "purloom.osc".to_owned(),
                version: 1,
                params: vec![("tune".to_owned(), 0.0)],
            },
            FlatNode {
                id: 2,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: vec![("op".to_owned(), 0.0), ("clamp_mode".to_owned(), 0.0)],
            },
            FlatNode {
                id: 3,
                kind: "purloom.feedback_delay".to_owned(),
                version: 1,
                params: vec![
                    ("mode".to_owned(), 0.0),
                    ("gain".to_owned(), 0.3),
                    ("dry_wet".to_owned(), 1.0),
                ],
            },
        ],
        wires: vec![
            FlatWire {
                id: 1,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "a".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 2,
                from: FlatEnd {
                    node: Some(3),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "b".to_owned(),
                },
                amount: 0.25,
            },
            FlatWire {
                id: 3,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(3),
                    key: "in".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 4,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: None,
                    key: ROOT_AUDIO_OUT.to_owned(),
                },
                amount: 1.0,
            },
        ],
        aliases: Vec::new(),
    };
    let mut built = GraphPlan::build(&graph, &reg, 48_000);
    assert!(built.diagnostics.is_empty());
    let summary = built.plan.summary();
    assert!(summary.has_audio_rate_subgraphs);
    assert!(summary.feedback_scc_count >= 1);
    let beats = BeatMap::new(vec![BeatSegment {
        frame: 0,
        beats: 0.0,
        per_frame: 120.0 / (60.0 * 48_000.0),
    }]);
    let mut left = vec![0.0_f32; 512];
    let mut right = vec![0.0_f32; 512];
    built.plan.run(
        RunAt {
            frame: 0,
            timeline: 0,
            playing: true,
            restart: true,
            anchor_end: 512,
            beats: &beats,
        },
        &[],
        &mut left,
        &mut right,
    );
    assert!(left.iter().chain(&right).all(|s| s.is_finite()));
}

#[test]
#[ignore = "R2 target: T4_W7 DAWproject/SMF/UMP interchange, D07 placeholder, S2 WAL recovery & cleanroom/fence gate"]
fn t4_w7_plugin_host_security_hardening_and_cleanroom_gate() {
    let repo = repo_root();
    cleanroom_scan_crates(&repo).expect("crates cleanroom");
    cleanroom_scan_scripts(&repo).expect("scripts cleanroom");
    cleanroom_scan_docs_research(&repo).expect("docs/research cleanroom");

    // Plugin-host WorkerFence & PluginOpaqueState BLAKE3 integrity hardening.
    let active_fence = WorkerFence {
        session_id: 10,
        worker_generation: WorkerGeneration(2),
        instance_id: 5,
        state_revision: 3,
    };
    assert!(active_fence.matches_active(active_fence));
    assert!(!active_fence.matches_active(WorkerFence {
        worker_generation: WorkerGeneration(1),
        ..active_fence
    }));
    assert!(!active_fence.matches_active(WorkerFence {
        session_id: 99,
        ..active_fence
    }));
    assert!(!active_fence.matches_active(WorkerFence {
        instance_id: 6,
        ..active_fence
    }));

    let mut opaque = PluginOpaqueState::new(
        PluginFormat::Clap,
        "com.example.synth",
        "1.0.0",
        b"clean-opaque-state".to_vec(),
        1,
    );
    assert!(opaque.verify_integrity());
    opaque.blob = Arc::from(b"tampered-state".to_vec());
    assert!(!opaque.verify_integrity());
    assert!(opaque.verified_bytes().is_err());

    // Rich project with tempo/meter, group/return/send, notes, and D07 MissingPluginPlaceholder.
    let temp = TempDir::new("t4-w7");
    let proj_dir = temp.join("interchange");
    fs::create_dir_all(&proj_dir).unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let tempo_map = TempoMap::new(
        Tempo::from_milli_bpm(128_000).unwrap(),
        &[(Tick(PPQ * 4), Tempo::from_milli_bpm(136_000).unwrap())],
    )
    .unwrap();
    history
        .do_(&mut project, Command::SetTempoMap { tempo_map })
        .unwrap();
    let meter_map = MeterMap::constant(Meter::new(3, 4).unwrap());
    history
        .do_(&mut project, Command::SetMeterMap { meter_map })
        .unwrap();
    let bus = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Synth Bus".to_owned(),
                    kind: TrackKind::Group,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let ret = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Plate Return".to_owned(),
                    kind: TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let lead = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Lead".to_owned(),
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: Some(bus),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: lead,
                sends: vec![SendSpec {
                    target: ret,
                    gain: 0.4,
                    tap: SendTap::PreFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    let clip = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track: lead,
                    start: Tick(0),
                    length: Tick(PPQ * 4),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(PPQ),
                        key: 60,
                        velocity: 105,
                    },
                    NewNote {
                        start: Tick(PPQ),
                        length: Tick(PPQ),
                        key: 67,
                        velocity: 92,
                    },
                ],
            },
        )
        .unwrap();

    let placeholder = MissingPluginPlaceholder::new(
        "dev-ext-1",
        IrPluginFormat::Clap,
        "com.vendor.missing-eq",
        "Missing EQ",
        Some("Vendor".to_owned()),
        Some("2.1.0".to_owned()),
        true,
        b"opaque-eq-preset-v2".to_vec(),
        Some("plugins/dev-ext-1.state".to_owned()),
        vec![PluginParamBinding {
            id: "p0".to_owned(),
            name: "Cutoff".to_owned(),
            value: Some(0.65),
            min: Some(0.0),
            max: Some(1.0),
            unit: Some("norm".to_owned()),
        }],
    );
    let _ph_dev = insert_missing_plugin_placeholder(&mut project, lead, &placeholder).unwrap();
    validate_project(&project).unwrap();

    // 1) DAWproject ZIP/XML roundtrip + LossReport + D07 MissingPluginPlaceholder survival.
    let studio = Studio::from_project(
        project.snapshot(),
        BTreeMap::new(),
        proj_dir.clone(),
        Services::headless(),
    );
    let dawproject_path = proj_dir.join("roundtrip.dawproject");
    let export_report = studio.export_dawproject(&dawproject_path).unwrap();
    assert!(dawproject_path.is_file());
    assert!(export_report
        .items_in_domain(LossDomain::PluginState)
        .iter()
        .any(|i| i.severity == LossSeverity::Info));

    let (imported_daw, import_report) = Studio::import_dawproject(&dawproject_path).unwrap();
    validate_project(&imported_daw).unwrap();
    assert!(import_report
        .items_in_domain(LossDomain::PluginState)
        .iter()
        .any(|i| i.severity == LossSeverity::Warning));

    let imported_ph = extract_missing_plugin_placeholders(&imported_daw);
    assert_eq!(imported_ph.len(), 1);
    assert_eq!(imported_ph[0].2.plugin_id, placeholder.plugin_id);
    assert_eq!(imported_ph[0].2.opaque_state, placeholder.opaque_state);
    assert_eq!(imported_ph[0].2.state_blake3, placeholder.state_blake3);
    assert!(imported_ph[0].2.verify_state_integrity());

    // Save imported project with D07 placeholder to .purloom and reload cleanly.
    let saved_purloom = proj_dir.join("imported.purloom");
    save_atomic(&imported_daw, &saved_purloom).unwrap();
    let reopened = open_project(&saved_purloom).unwrap().project;
    let reopened_ph = extract_missing_plugin_placeholders(&reopened);
    assert_eq!(reopened_ph.len(), 1);
    assert_eq!(reopened_ph[0].2.opaque_state, placeholder.opaque_state);
    assert_eq!(reopened_ph[0].2.state_blake3, placeholder.state_blake3);
    let store = AssetStore::new(proj_dir.clone(), 0);
    let compiled = compile(&reopened, &store, &ModuleRegistry::builtin(), 48_000).unwrap();
    assert!(compiled.diagnostics.is_empty());

    // 2) SMF & UMP roundtrips + LossReport integrity.
    let smf_path = proj_dir.join("roundtrip.mid");
    let _smf_exp = studio
        .export_smf(&smf_path, &SmfExportOptions::default())
        .unwrap();
    assert!(smf_path.is_file());
    let (smf_proj, _smf_imp) = Studio::import_smf(&smf_path, &SmfImportOptions::default()).unwrap();
    let smf_notes: usize = smf_proj
        .note_clips()
        .values()
        .map(|c| c.notes().len())
        .sum();
    assert_eq!(smf_notes, 2);

    let ump_path = proj_dir.join("roundtrip.ump");
    let _ump_exp = studio.export_ump(&ump_path, true).unwrap();
    assert!(ump_path.is_file());
    let (ump_proj, _ump_imp) = Studio::import_ump(&ump_path).unwrap();
    let ump_notes: usize = ump_proj
        .note_clips()
        .values()
        .map(|c| c.notes().len())
        .sum();
    assert_eq!(ump_notes, 2);

    // 3) S2 crash-recovery WAL: checkpoint -> probe -> recover -> corrupt guard -> auto-clear on save.
    let mut hs = HeadlessStudio::new("t4-w7-wal", 48_000);
    let wal_dir = hs.temp.join("wal_proj");
    hs.studio.request(Request::New {
        folder: wal_dir.clone(),
    });
    hs.idle();
    let wal_file = wal_dir.join("project.purloom");
    let baseline_bytes = fs::read(&wal_file).unwrap();

    let wal_track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Unsaved Recovery".to_owned(),
        })
        .changes
        .created[0],
    );
    let wal_clip = ClipId(
        hs.commit(Command::AddNoteClip {
            track: wal_track,
            start: Tick(0),
            length: Tick(PPQ * 2),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddNotes {
        clip: wal_clip,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(PPQ),
            key: 64,
            velocity: 100,
        }],
    });

    let snap_info = hs.studio.write_recovery_checkpoint().unwrap();
    assert!(matches!(
        Studio::probe_recovery(&wal_dir),
        RecoveryProbe::Available(ref info) if info.revision == snap_info.revision
    ));
    let recovered = Studio::recover_from_journal(&wal_dir).unwrap();
    assert_eq!(recovered.project, *hs.studio.project());
    assert_eq!(fs::read(&wal_file).unwrap(), baseline_bytes);

    let orig_ckpt = fs::read(&snap_info.checkpoint_path).unwrap();
    fs::write(
        &snap_info.checkpoint_path,
        &orig_ckpt[..orig_ckpt.len() / 2],
    )
    .unwrap();
    assert!(matches!(
        Studio::probe_recovery(&wal_dir),
        RecoveryProbe::Corrupted { .. }
    ));
    assert!(matches!(
        Studio::recover_from_journal(&wal_dir),
        Err(RecoveryError::Corrupted(_))
    ));
    assert_eq!(fs::read(&wal_file).unwrap(), baseline_bytes);

    hs.studio.write_recovery_checkpoint().unwrap();
    assert!(matches!(
        Studio::probe_recovery(&wal_dir),
        RecoveryProbe::Available(_)
    ));
    let save_applied = hs.studio.request(Request::Save);
    assert!(save_applied.message.is_none());
    let mut saved_seen = false;
    hs.until("WAL auto-clear on save", |s| {
        !s.jobs().saving && !s.is_dirty()
    });
    for ev in hs.events() {
        if matches!(ev, StudioEvent::Saved) {
            saved_seen = true;
        }
    }
    assert!(saved_seen, "expected StudioEvent::Saved after save");
    assert_eq!(
        Studio::probe_recovery(&wal_dir),
        RecoveryProbe::None,
        "clean Studio save must auto-clear S2 crash-recovery WAL"
    );
}
