mod e2e_r2_support;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::time::Instant;

use e2e_r2_support::{
    cleanroom_scan_crates, cleanroom_scan_docs_research, cleanroom_scan_scripts, encode_tone_wav,
    primary_mod, read_wav_bytes_f32, read_wav_f32, repo_root, run_purloom_str, HeadlessStudio,
    HeadlessWindow, TempDir, MS, SIM_INPUT_ID,
};
use purloom_app::preferences::{ThemePreferences, ThemePresetPreference};
use purloom_app::studio::{InputChannels, InputRoute, PreviewVolumeAction, Request};
use purloom_app::{Applied, Dialog};
use purloom_audio_io::{import_wav_into, AssetStore, OutputFormat, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    open_project, required_reader, save_atomic, ClipCopyMode, ClipId, Command, ContainerId,
    DeviceId, EdgeFadeMode, EdgeFades, History, LaneId, LauncherSlot, LoopRange, ModuleKind,
    NewNote, Project, SendSpec, SendTap, ShareMode, Tempo, TempoMap, Tick, TrackId, TrackKind,
    TrackMix, SUITE_KIND,
};
use purloom_devices::FeedbackDomain;
use purloom_engine::{
    compile, compile_with_policy, export_project, factory_def, host_pair, BeatMap, BeatSegment,
    BypassPolicy, CueMix, DeviceFormat, EngineConfig, ExportRange, ExportRate, ExportSettings,
    FlatEnd, FlatGraph, FlatNode, FlatWire, GraphPlan, ManualClock, ModuleRegistry, PumpConfig,
    RunAt, Tail, ROOT_AUDIO_OUT,
};
use purloom_gfx::{
    Color, Command as GfxCommand, CpuSkiaBackend, FrameScene, GfxBackend, LayerId, Rect,
    RetainedLayer, Scene,
};
use purloom_ui::theme::{Theme, ThemePreset, UserClipPalette};
use purloom_ui::views::launcher::{LauncherState, SceneColumn};
use purloom_ui::views::shell::{DockTree, ShellParts};
use purloom_ui::{Event, Key, Modifiers};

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
#[ignore = "R2 behavioral stub: pending M3/M4 (E3xE5 Settings live preview + purloom-plugin-host) — see TEST_INFRA.md"]
fn t3_09_e3_x_e5_settings_live_preview_during_a08_and_plugin_playback() {
    unimplemented!("F14 purloom-plugin-host crate not yet implemented in workspace")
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
#[ignore = "R2 behavioral stub: pending M3/M4 (T4_W3 multi-theme DockNode/Peek/SceneColumn live Workbench UI) — see TEST_INFRA.md"]
fn t4_w3_multi_theme_dock_tree_peek_and_hybrid_launcher() {
    unimplemented!("T4_W3 full Workbench live DockTree + Peek + Hybrid Launcher wiring pending")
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
#[ignore = "R2 behavioral stub: pending M3/M4 (T4_W7 purloom-plugin-host WorkerFence & Interchange) — see TEST_INFRA.md"]
fn t4_w7_plugin_host_security_hardening_and_cleanroom_gate() {
    unimplemented!("F14 purloom-plugin-host & InterchangeIr not yet implemented in workspace")
}
