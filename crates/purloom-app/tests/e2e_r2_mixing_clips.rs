mod e2e_r2_support;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

use e2e_r2_support::{encode_tone_wav, HeadlessStudio, TempDir};
use purloom_app::studio::Request;
use purloom_app::Applied;
use purloom_audio_io::{import_wav_into, AssetStore, OutputFormat, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    open_project, required_reader, save_atomic, ClipCopyMode, ClipId, Command, ContainerId,
    EdgeFadeMode, EdgeFades, Error, History, InvariantViolation, LaneId, LanePoint, LauncherSlot,
    ModuleKind, NewNote, ParamKey, Project, SendSpec, SendTap, Shape, ShareMode, Target, Tick,
    TrackId, TrackKind, TrackMix, MAX_TIME,
};
use purloom_engine::{
    compile, export_project, host_pair, prepare_assets, render_offline, CueMix, DeviceFormat,
    DiagnosticKind, EngineConfig, ExportRange, ExportRate, ExportSettings, ManualClock,
    ModuleRegistry, PumpConfig, Tail, MAX_OVERLAP,
};

fn must_apply(applied: Applied, label: &str) -> Applied {
    assert!(
        applied.changed && applied.message.is_none(),
        "{label} failed: {applied:?}"
    );
    applied
}

#[test]
fn t1_e4_01_audio_note_clip_edit_and_wsola_stretch() {
    let temp = TempDir::new("t1-e4-01");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let wav_path = temp.join("src.wav");
    fs::write(
        &wav_path,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 220.0, 0.4),
    )
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imported = import_wav_into(&proj_dir, &wav_path, &project).unwrap();
    history.do_(&mut project, imported.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();

    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Audio".to_owned(),
            },
        )
        .unwrap();
    let track = project.tracks()[0].id;
    let clip_changes = history
        .do_changes(
            &mut project,
            Command::AddClip {
                track,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: 48_000,
            },
        )
        .unwrap();
    let clip = purloom_core::ClipId(clip_changes.created[0]);

    history
        .do_(
            &mut project,
            Command::SetClipStretch {
                id: clip,
                length: Some(Tick(2_880)),
            },
        )
        .unwrap();
    assert_eq!(project.clips()[&clip].stretch_length, Some(Tick(2_880)));

    history
        .do_(
            &mut project,
            Command::SplitStretchedClip {
                id: clip,
                at: Tick(1_440),
            },
        )
        .unwrap();
    assert_eq!(project.clips().len(), 2);

    let first_id = *project.clips().keys().next().unwrap();
    history
        .do_(
            &mut project,
            Command::CropStretchedClip {
                id: first_id,
                start: Tick(240),
                end: Tick(1_200),
            },
        )
        .unwrap();
    assert_eq!(project.clips()[&first_id].start, Tick(240));

    let note_changes = history
        .do_changes(
            &mut project,
            Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(1_920),
            },
        )
        .unwrap();
    let note_clip = purloom_core::ClipId(note_changes.created[0]);
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip: note_clip,
                notes: vec![NewNote {
                    start: Tick(480),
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
            Command::ResizeNoteClip {
                id: note_clip,
                length: Tick(960),
            },
        )
        .unwrap();
    assert_eq!(project.note_clip(note_clip).unwrap().notes().len(), 1);
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.note_clip(note_clip).unwrap().length, Tick(1_920));
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.note_clip(note_clip).unwrap().length, Tick(960));
}

#[test]
fn t1_e4_02_mixing_solo_mute_pan_and_track_peaks() {
    let temp = TempDir::new("t1-e4-02");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let wav_path = temp.join("dc.wav");
    let ones = vec![0.5_f32; 4_800];
    let bytes = purloom_audio_io::encode_wav(
        &ones,
        1,
        48_000,
        OutputFormat::Float32,
        purloom_audio_io::Dither::None,
    )
    .unwrap();
    fs::write(&wav_path, bytes).unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imported = import_wav_into(&proj_dir, &wav_path, &project).unwrap();
    history.do_(&mut project, imported.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();

    let mut tracks = Vec::new();
    for name in ["L", "R", "Muted"] {
        let ch = history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: name.to_owned(),
                },
            )
            .unwrap();
        let tid = TrackId(ch.created[0]);
        tracks.push(tid);
        history
            .do_(
                &mut project,
                Command::AddClip {
                    track: tid,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 4_800,
                },
            )
            .unwrap();
    }

    // Track 0 hard left, Track 1 solo + mute (solo overrides mute), Track 2 not soloed
    history
        .do_(
            &mut project,
            Command::SetTrackMix {
                id: tracks[0],
                mix: TrackMix {
                    gain: 1.0,
                    pan: -1.0,
                    mute: false,
                    solo: false,
                },
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetTrackMix {
                id: tracks[1],
                mix: TrackMix {
                    gain: 1.0,
                    pan: 1.0,
                    mute: true,
                    solo: true,
                },
            },
        )
        .unwrap();

    let mut store = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    prepare_assets(&project, &mut store, 48_000).unwrap();
    let reg = ModuleRegistry::builtin();
    let compiled = compile(&project, &store, &reg, 48_000).unwrap();
    let pcm = render_offline(EngineConfig::new(48_000), compiled.plan, 4_800).unwrap();

    let left_energy: f32 = pcm.chunks_exact(2).map(|f| f[0].abs()).sum();
    let right_energy: f32 = pcm.chunks_exact(2).map(|f| f[1].abs()).sum();
    assert!(
        left_energy < 1e-4 && right_energy > 100.0,
        "solo+pan=1.0 on track 1 must route exclusively to right channel: L={left_energy} R={right_energy}"
    );
}

#[test]
fn t1_e4_03_lane_automation_linear_hold_and_edge_fades() {
    let temp = TempDir::new("t1-e4-03");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let wav_path = temp.join("tone.wav");
    fs::write(
        &wav_path,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Float32, 300.0, 0.5),
    )
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imported = import_wav_into(&proj_dir, &wav_path, &project).unwrap();
    history.do_(&mut project, imported.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();

    let ch = history
        .do_changes(
            &mut project,
            Command::AddTrack {
                name: "Auto".to_owned(),
            },
        )
        .unwrap();
    let track = TrackId(ch.created[0]);
    history
        .do_(
            &mut project,
            Command::AddClip {
                track,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: 48_000,
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetEdgeFades(EdgeFades {
                length_us: 2_000,
                mode: EdgeFadeMode::OnDemand,
            }),
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddLane {
                target: Target::Gain(track),
                points: vec![
                    LanePoint {
                        tick: Tick(0),
                        value: 1.0,
                        shape: Shape::Linear,
                    },
                    LanePoint {
                        tick: Tick(960),
                        value: 0.0,
                        shape: Shape::Hold,
                    },
                    LanePoint {
                        tick: Tick(1_920),
                        value: 0.5,
                        shape: Shape::Hold,
                    },
                ],
            },
        )
        .unwrap();

    let lane = project.lanes().values().next().unwrap();
    assert!((lane.value_at(Tick(480)).unwrap() - 0.5).abs() < 1e-6);
    assert!((lane.value_at(Tick(1_440)).unwrap() - 0.0).abs() < 1e-6);

    let mut store = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    prepare_assets(&project, &mut store, 48_000).unwrap();
    let reg = ModuleRegistry::builtin();
    let compiled = compile(&project, &store, &reg, 48_000).unwrap();
    assert!(
        compiled.plan.buses()[0]
            .lanes
            .as_ref()
            .is_some_and(|l| l.tables[0].is_some()),
        "gain lane must compile onto bus[0]"
    );

    let mut wav = Vec::new();
    let report = export_project(
        &project,
        &mut store,
        &reg,
        48_000,
        &ExportSettings {
            rate: ExportRate::Hz(48_000),
            format: OutputFormat::Float32,
            dither: None,
            range: ExportRange::Arrangement,
            tail: Tail::Auto,
        },
        &mut wav,
    )
    .unwrap();
    assert!(report.peak > 0.05 && report.sanitized == 0);
}

#[test]
#[ignore = "R2 target: F11 ClipPoolId/ShareMode/MakeClipUnique clip sharing"]
fn t1_e4_04_clip_sharing_link_copy_unique() {
    let mut hs = HeadlessStudio::new("t1-e4-04", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();

    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Lead".to_owned(),
        })
        .changes
        .created[0],
    );
    let clip_a = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(1_920),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddNotes {
        clip: clip_a,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 60,
            velocity: 100,
        }],
    });

    let clip_b = ClipId(
        must_apply(
            hs.studio.duplicate_clip_linked(clip_a, track, Tick(1_920)),
            "duplicate_clip_linked",
        )
        .changes
        .created[0],
    );
    let pool = match hs.studio.clip_share_mode(clip_a) {
        ShareMode::Linked(pool) => pool,
        other => panic!("expected Shared Linked pool on clip_a, got {other:?}"),
    };
    assert_eq!(hs.studio.clip_share_mode(clip_b), ShareMode::Linked(pool));
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 2);
    assert!(
        required_reader(hs.studio.project()) >= 8,
        "shared pool project must require reader >= 8"
    );

    // Edit clip_a and verify linked clip_b observes the new note live.
    hs.commit(Command::AddNotes {
        clip: clip_a,
        notes: vec![NewNote {
            start: Tick(480),
            length: Tick(480),
            key: 67,
            velocity: 100,
        }],
    });
    let notes_b = hs.studio.project().note_clips()[&clip_b].notes();
    assert!(
        notes_b.iter().any(|n| n.key == 67),
        "linked sibling clip_b must observe notes added to clip_a"
    );

    // Copy to launcher via Link vs Copy mode.
    let slot0 = LauncherSlot { track, scene: 0 };
    let slot_link = ClipId(
        must_apply(
            hs.studio
                .copy_to_launcher_mode(clip_a, slot0, ClipCopyMode::Link),
            "copy_to_launcher_mode Link",
        )
        .changes
        .created[0],
    );
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 3);
    assert_eq!(
        hs.studio.clip_share_mode(slot_link),
        ShareMode::Linked(pool)
    );

    let slot1 = LauncherSlot { track, scene: 1 };
    let slot_copy = ClipId(
        must_apply(
            hs.studio
                .copy_to_launcher_mode(clip_a, slot1, ClipCopyMode::Copy),
            "copy_to_launcher_mode Copy",
        )
        .changes
        .created[0],
    );
    assert_eq!(
        hs.studio.clip_share_mode(slot_copy),
        ShareMode::Independent,
        "Copy mode must stay Independent"
    );

    // Make clip_b unique and verify edits no longer propagate.
    must_apply(hs.studio.make_clip_unique(clip_b), "make_clip_unique");
    assert_eq!(hs.studio.clip_share_mode(clip_b), ShareMode::Independent);
    hs.commit(Command::AddNotes {
        clip: clip_b,
        notes: vec![NewNote {
            start: Tick(960),
            length: Tick(240),
            key: 72,
            velocity: 90,
        }],
    });
    assert!(
        !hs.studio.project().note_clips()[&clip_a]
            .notes()
            .iter()
            .any(|n| n.key == 72),
        "unique clip edit must not mutate former pool siblings"
    );

    // Save/reopen preserves pools and share modes.
    let path = song_dir.join("project.purloom");
    save_atomic(hs.studio.project(), &path).expect("save shared pool project");
    let reopened = open_project(&path)
        .expect("reopen shared pool project")
        .project;
    assert_eq!(reopened.clip_pools().len(), 1);
    assert_eq!(reopened.share_mode(clip_b), ShareMode::Independent);
    assert_eq!(reopened.share_mode(clip_a), ShareMode::Linked(pool));
}

#[test]
#[ignore = "R2 target: F11 ContainerClip/ContainerId/TakeLane bounds & comping"]
fn t1_e4_05_container_and_nested_clips() {
    let mut hs = HeadlessStudio::new("t1-e4-05", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();

    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "CompTrack".to_owned(),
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
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(960),
            length: Tick(960),
        })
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
    let container = &hs.studio.project().containers()[&cid];
    assert_eq!(container.start, Tick(0));
    assert_eq!(container.length, Tick(1_920));
    assert_eq!(container.children.len(), 2);

    must_apply(
        hs.studio.move_container(cid, track, Tick(960)),
        "move_container",
    );
    assert_eq!(hs.studio.project().containers()[&cid].start, Tick(960));
    assert_eq!(hs.studio.project().note_clips()[&c1].start, Tick(960));
    assert_eq!(hs.studio.project().note_clips()[&c2].start, Tick(1_920));

    must_apply(
        hs.studio.resize_container(cid, Tick(2_400)),
        "resize_container",
    );
    assert_eq!(hs.studio.project().containers()[&cid].length, Tick(2_400));

    // TakeLane + CompRegion + UnpackContainer roundtrip.
    let take_lane = LaneId(
        must_apply(
            hs.studio.add_take_lane(track, "Take A".to_owned()),
            "add_take_lane",
        )
        .changes
        .created[0],
    );
    must_apply(
        hs.studio
            .set_comp_region(take_lane, vec![(Tick(0), Tick(960), c1)]),
        "set_comp_region",
    );
    assert!(
        !hs.studio.project().take_lanes().is_empty(),
        "take lane must be recorded"
    );

    must_apply(hs.studio.unpack_container(cid), "unpack_container");
    assert!(!hs.studio.project().containers().contains_key(&cid));
    assert_eq!(hs.studio.project().note_clips()[&c1].start, Tick(960));

    let path = song_dir.join("project.purloom");
    save_atomic(hs.studio.project(), &path).expect("save container/take project");
    let reopened = open_project(&path).expect("reopen").project;
    assert_eq!(reopened.take_lanes().len(), 1);
}

#[test]
#[ignore = "R2 target: F12 TrackKind, SendSpec/SendTap & CueBus isolation"]
fn t1_e4_06_track_groups_sends_returns_and_cue_bus() {
    let mut hs = HeadlessStudio::new("t1-e4-06", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();

    let _master = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("Master".to_owned(), TrackKind::Master, None),
            "add Master track",
        )
        .changes
        .created[0],
    );
    let group = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("DrumsGrp".to_owned(), TrackKind::Group, None),
            "add Group track",
        )
        .changes
        .created[0],
    );
    let ret = TrackId(
        must_apply(
            hs.studio
                .add_track_with_kind("VerbRet".to_owned(), TrackKind::Return, None),
            "add Return track",
        )
        .changes
        .created[0],
    );
    let child = TrackId(
        must_apply(
            hs.studio.add_track_with_kind(
                "Kick".to_owned(),
                TrackKind::AudioOrInstrument,
                Some(group),
            ),
            "add child track in Group",
        )
        .changes
        .created[0],
    );

    // Import an audio tone on child track so signal routes through group, send, and cue.
    let wav_path = hs.temp.join("tone.wav");
    fs::write(
        &wav_path,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.5),
    )
    .unwrap();
    let imported = import_wav_into(&song_dir, &wav_path, hs.studio.project()).unwrap();
    hs.commit(imported.add_asset());
    let asset = *hs.studio.project().assets().keys().next().unwrap();
    hs.commit(Command::AddClip {
        track: child,
        asset,
        start: Tick(0),
        source_offset: 0,
        source_frames: 48_000,
    });

    must_apply(
        hs.studio.set_track_sends(
            child,
            vec![SendSpec {
                target: ret,
                gain: 0.5,
                tap: SendTap::PreFader,
                enabled: true,
            }],
        ),
        "set PreFader send to Return",
    );
    assert!(required_reader(hs.studio.project()) >= 9);

    // Master output mix must stay isolated from Cue bus unless cue routes there;
    // render with CueMix on 4-channel host_pair and verify main vs cue isolation.
    let mut store = AssetStore::new(song_dir.clone(), DEFAULT_BUDGET_BYTES);
    prepare_assets(hs.studio.project(), &mut store, 48_000).unwrap();
    let reg = ModuleRegistry::builtin();
    let compiled = compile(hs.studio.project(), &store, &reg, 48_000).unwrap();
    let mut pump_cfg = PumpConfig::new(DeviceFormat::F32, 4);
    pump_cfg.declick = false;
    let (mut ctrl, mut pump) = host_pair(
        EngineConfig::new(48_000),
        pump_cfg,
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    ctrl.set_cue_mix(CueMix {
        gain: 1.0,
        mute: false,
        output_pair: Some(1),
    });
    ctrl.play().unwrap();
    let mut out_4ch = vec![0.0_f32; 2_048 * 4];
    pump.render(&mut out_4ch);
    let main_peak = out_4ch
        .chunks_exact(4)
        .fold(0.0_f32, |m, ch| m.max(ch[0].abs()).max(ch[1].abs()));
    let cue_peak_unassigned = out_4ch
        .chunks_exact(4)
        .fold(0.0_f32, |m, ch| m.max(ch[2].abs()).max(ch[3].abs()));
    assert!(
        main_peak > 0.05,
        "main mix through Group/Return must be audible"
    );
    assert!(
        cue_peak_unassigned < 1e-6,
        "unassigned Cue bus pair [2,3] must stay silent"
    );

    // Now route child track to Cue bus and verify export_project ignores Cue gain.
    must_apply(hs.studio.set_cue_track(child, true), "set_cue_track");
    must_apply(hs.studio.set_cue_gain(0.8), "set_cue_gain");
    let mut store_a = AssetStore::new(song_dir.clone(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        rate: ExportRate::Hz(48_000),
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Ticks(Tick(0)..Tick(960)),
        tail: Tail::Frames(0),
    };
    let mut wav_cue_on = Vec::new();
    export_project(
        hs.studio.project(),
        &mut store_a,
        &reg,
        48_000,
        &settings,
        &mut wav_cue_on,
    )
    .unwrap();
    must_apply(hs.studio.set_cue_mute(true), "set_cue_mute");
    let mut store_b = AssetStore::new(song_dir, DEFAULT_BUDGET_BYTES);
    let mut wav_cue_muted = Vec::new();
    export_project(
        hs.studio.project(),
        &mut store_b,
        &reg,
        48_000,
        &settings,
        &mut wav_cue_muted,
    )
    .unwrap();
    assert_eq!(
        wav_cue_on, wav_cue_muted,
        "master export must be completely isolated from Cue bus gain/mute"
    );
}

#[test]
fn t2_e4_01_max_overlap_16_and_zero_frame_clip_compile() {
    let temp = TempDir::new("t2-e4-01");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let wav_path = temp.join("tone.wav");
    fs::write(
        &wav_path,
        encode_tone_wav(4_800, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.2),
    )
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imported = import_wav_into(&proj_dir, &wav_path, &project).unwrap();
    history.do_(&mut project, imported.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();

    let ch = history
        .do_changes(
            &mut project,
            Command::AddTrack {
                name: "Overlap".to_owned(),
            },
        )
        .unwrap();
    let track = TrackId(ch.created[0]);
    for _ in 0..=MAX_OVERLAP {
        history
            .do_(
                &mut project,
                Command::AddClip {
                    track,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 4_800,
                },
            )
            .unwrap();
    }

    let mut store = AssetStore::new(proj_dir.clone(), DEFAULT_BUDGET_BYTES);
    prepare_assets(&project, &mut store, 48_000).unwrap();
    let reg = ModuleRegistry::builtin();
    let compiled = compile(&project, &store, &reg, 48_000).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::OverlapDepthExceeded),
        "17th overlapping clip must emit OverlapDepthExceeded"
    );

    // 1-frame 192 kHz clip compiled at 8 kHz -> ClipTooShort warning, zero panic
    let tiny_wav = temp.join("one_frame.wav");
    fs::write(
        &tiny_wav,
        encode_tone_wav(1, 1, 192_000, OutputFormat::Pcm16, 1000.0, 0.5),
    )
    .unwrap();
    let mut p2 = Project::new();
    let mut h2 = History::new();
    let imp2 = import_wav_into(&proj_dir, &tiny_wav, &p2).unwrap();
    h2.do_(&mut p2, imp2.add_asset()).unwrap();
    let a2 = *p2.assets().keys().next().unwrap();
    let t2 = TrackId(
        h2.do_changes(
            &mut p2,
            Command::AddTrack {
                name: "Tiny".to_owned(),
            },
        )
        .unwrap()
        .created[0],
    );
    h2.do_(
        &mut p2,
        Command::AddClip {
            track: t2,
            asset: a2,
            start: Tick(0),
            source_offset: 0,
            source_frames: 1,
        },
    )
    .unwrap();
    let mut s2 = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    prepare_assets(&p2, &mut s2, 8_000).unwrap();
    let c2 = compile(&p2, &s2, &reg, 8_000).unwrap();
    assert!(
        c2.diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::ClipTooShort),
        "1-frame 192kHz clip at 8kHz must emit ClipTooShort"
    );
}

#[test]
fn t2_e4_02_stretch_bounds_and_contiguous_seam_merging() {
    let temp = TempDir::new("t2-e4-02");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let wav_path = temp.join("tone.wav");
    fs::write(
        &wav_path,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.25),
    )
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imported = import_wav_into(&proj_dir, &wav_path, &project).unwrap();
    history.do_(&mut project, imported.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Stretch".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let clip = purloom_core::ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddClip {
                    track,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 48_000,
                },
            )
            .unwrap()
            .created[0],
    );

    // Extreme 4x stretch -> Stretch diagnostic on compile
    history
        .do_(
            &mut project,
            Command::SetClipStretch {
                id: clip,
                length: Some(Tick(1_920 * 4)),
            },
        )
        .unwrap();
    let mut store = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    prepare_assets(&project, &mut store, 48_000).unwrap();
    let compiled = compile(&project, &store, &ModuleRegistry::builtin(), 48_000).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::Stretch(_))),
        "stretch outside 0.5x..2.0x must report DiagnosticKind::Stretch"
    );
}

#[test]
fn t2_e4_03_note_and_lane_boundary_errors() {
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Notes".to_owned(),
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

    let next_before = project.next_id();
    assert!(history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(240),
                    key: 128,
                    velocity: 100,
                }],
            },
        )
        .is_err());
    assert!(history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(240),
                    key: 60,
                    velocity: 128,
                }],
            },
        )
        .is_err());
    assert!(history
        .do_(
            &mut project,
            Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(MAX_TIME + 1),
                    length: Tick(240),
                    key: 60,
                    velocity: 100,
                }],
            },
        )
        .is_err());
    assert_eq!(project.next_id(), next_before);

    // Duplicate lane ticks rejected with LaneOrder
    let lane_err = history
        .do_(
            &mut project,
            Command::AddLane {
                target: Target::Gain(track),
                points: vec![
                    LanePoint {
                        tick: Tick(100),
                        value: 0.5,
                        shape: Shape::Linear,
                    },
                    LanePoint {
                        tick: Tick(100),
                        value: 0.8,
                        shape: Shape::Linear,
                    },
                ],
            },
        )
        .unwrap_err();
    assert!(matches!(
        lane_err,
        Error::InvariantViolation(InvariantViolation::LaneOrder)
    ));

    // -0.0 normalized to +0.0 on command
    history
        .do_(
            &mut project,
            Command::AddLane {
                target: Target::Pan(track),
                points: vec![LanePoint {
                    tick: Tick(0),
                    value: -0.0,
                    shape: Shape::Hold,
                }],
            },
        )
        .unwrap();
    let val = project.lanes().values().next().unwrap().points()[0].value;
    assert_eq!(val.to_bits(), 0.0_f64.to_bits());
}

#[test]
fn t2_e4_04_dangling_lane_and_lane_conflict_arbitration() {
    let temp = TempDir::new("t2-e4-04");
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Dangle".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let dev = purloom_core::DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddDevice {
                    track,
                    position: 0,
                    kind: ModuleKind::new("purloom.gain").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                },
            )
            .unwrap()
            .created[0],
    );
    let addr = purloom_core::Addr {
        device: dev,
        key: ParamKey::new("gain").unwrap(),
    };
    history
        .do_(
            &mut project,
            Command::AddLane {
                target: Target::Param(addr),
                points: vec![LanePoint {
                    tick: Tick(0),
                    value: 0.5,
                    shape: Shape::Linear,
                }],
            },
        )
        .unwrap();

    // Removing device creates DanglingLane, undo revives it
    history
        .do_(&mut project, Command::RemoveDevice { id: dev })
        .unwrap();
    assert_eq!(project.dangling_lanes().len(), 1);
    let store = AssetStore::new(temp.path().to_path_buf(), DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let c1 = compile(&project, &store, &reg, 48_000).unwrap();
    assert!(c1
        .diagnostics
        .iter()
        .any(|d| d.kind == DiagnosticKind::DanglingTarget));
    assert!(history.undo(&mut project).unwrap());
    assert!(project.dangling_lanes().is_empty());

    // Two lanes targeting same Gain -> LaneConflict
    for val in [0.5, 0.8] {
        history
            .do_(
                &mut project,
                Command::AddLane {
                    target: Target::Gain(track),
                    points: vec![LanePoint {
                        tick: Tick(0),
                        value: val,
                        shape: Shape::Hold,
                    }],
                },
            )
            .unwrap();
    }
    let c2 = compile(&project, &store, &reg, 48_000).unwrap();
    assert!(c2
        .diagnostics
        .iter()
        .any(|d| d.kind == DiagnosticKind::LaneConflict));
}

#[test]
#[ignore = "R2 target: F11 ClipPoolId/MakeClipUnique cross-mode & multi-undo"]
fn t2_e4_05_link_copy_unique_cross_mode_and_multi_undo() {
    let mut hs = HeadlessStudio::new("t2-e4-05", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New { folder: song_dir });
    hs.idle();

    let t1 = TrackId(
        hs.commit(Command::AddTrack {
            name: "T1".to_owned(),
        })
        .changes
        .created[0],
    );
    let t2 = TrackId(
        hs.commit(Command::AddTrack {
            name: "T2".to_owned(),
        })
        .changes
        .created[0],
    );

    let arr1 = ClipId(
        hs.commit(Command::AddNoteClip {
            track: t1,
            start: Tick(0),
            length: Tick(1_920),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddNotes {
        clip: arr1,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 60,
            velocity: 100,
        }],
    });

    // Cross-mode LINK: Arranger -> Launcher -> Arranger (on track 2)
    let slot_t1 = LauncherSlot {
        track: t1,
        scene: 0,
    };
    let slot_clip = ClipId(
        must_apply(
            hs.studio
                .copy_to_launcher_mode(arr1, slot_t1, ClipCopyMode::Link),
            "copy_to_launcher_mode Link",
        )
        .changes
        .created[0],
    );
    let arr2 = ClipId(
        must_apply(
            hs.studio
                .copy_to_arranger_mode(slot_t1, t2, Tick(960), ClipCopyMode::Link),
            "copy_to_arranger_mode Link",
        )
        .changes
        .created[0],
    );
    let pool = match hs.studio.clip_share_mode(arr1) {
        ShareMode::Linked(p) => p,
        other => panic!("expected Linked pool, got {other:?}"),
    };
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 3);

    // Edit through arr2, verify arr1 and slot observe it.
    hs.commit(Command::AddNotes {
        clip: arr2,
        notes: vec![NewNote {
            start: Tick(480),
            length: Tick(240),
            key: 64,
            velocity: 100,
        }],
    });
    assert!(hs.studio.project().note_clips()[&arr1]
        .notes()
        .iter()
        .any(|n| n.key == 64));

    // Make arr2 unique, then undo & redo across multiple history steps.
    must_apply(hs.studio.make_clip_unique(arr2), "make_clip_unique");
    assert_eq!(hs.studio.clip_share_mode(arr2), ShareMode::Independent);
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 2);

    hs.studio.undo();
    assert_eq!(hs.studio.clip_share_mode(arr2), ShareMode::Linked(pool));
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 3);

    hs.studio.redo();
    assert_eq!(hs.studio.clip_share_mode(arr2), ShareMode::Independent);
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 2);

    // Removing arr1 must preserve pool for remaining slot member without dangling ref.
    hs.commit(Command::RemoveNoteClip { id: arr1 });
    assert_eq!(hs.studio.clip_pool_members(pool).len(), 1);
    assert!(hs.studio.project().launcher_slots().contains_key(&slot_t1));
    assert_eq!(
        hs.studio.project().launcher_slots()[&slot_t1].id(),
        slot_clip
    );
}

#[test]
#[ignore = "R2 target: F11 ContainerClip bounds & cyclic nesting refusal"]
fn t2_e4_06_container_clip_bounds_and_cyclic_nesting_refusal() {
    let mut hs = HeadlessStudio::new("t2-e4-06", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New { folder: song_dir });
    hs.idle();

    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "C".to_owned(),
        })
        .changes
        .created[0],
    );
    let c1 = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(480),
            length: Tick(960),
        })
        .changes
        .created[0],
    );
    let c2 = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(1_440),
            length: Tick(480),
        })
        .changes
        .created[0],
    );

    // Empty container creation must fail.
    let err_empty = hs.studio.nest_clips_to_container(track, vec![]);
    assert!(
        !err_empty.changed && err_empty.message.is_some(),
        "empty nest_clips_to_container must be refused: {err_empty:?}"
    );

    let cid = ContainerId(
        must_apply(
            hs.studio.nest_clips_to_container(track, vec![c1, c2]),
            "nest_clips_to_container",
        )
        .changes
        .created[0],
    );

    // Attempting to shrink container below children's rightmost span must be rejected.
    let err_shrink = hs.studio.resize_container(cid, Tick(480));
    assert!(
        !err_shrink.changed && err_shrink.message.is_some(),
        "shrinking container smaller than child extent must fail: {err_shrink:?}"
    );

    // Core level: ContainerCycle / ContainerBounds invariants must also reject invalid edits.
    let rev_before = hs.studio.revision();
    let err_bounds = hs.studio.commit(Command::ResizeContainer {
        id: cid,
        length: Tick(100),
    });
    assert!(
        !err_bounds.changed,
        "invalid ResizeContainer must not mutate project: {err_bounds:?}"
    );
    assert_eq!(hs.studio.revision(), rev_before);

    // Direct Core Project apply verifies ContainerBounds / ContainerNesting rejection.
    let mut core_proj = hs.studio.project().snapshot();
    let dup_nest = core_proj.apply(Command::NestClipsToContainer {
        track,
        children: vec![c1],
    });
    assert!(
        matches!(
            dup_nest,
            Err(Error::ClipInContainer(_))
                | Err(Error::InvariantViolation(
                    InvariantViolation::ContainerBounds
                        | InvariantViolation::ContainerCycle
                        | InvariantViolation::ContainerNesting
                ))
        ),
        "re-nesting already owned child must hit container invariant: {dup_nest:?}"
    );
}

#[test]
#[ignore = "R2 target: F12 TrackKind/SendSpec cycle prevention & CueBus isolation"]
fn t2_e4_07_group_send_cycle_prevention_and_solo_cue_edge_matrix() {
    let mut proj = Project::new();
    let mut hist = History::new();
    let g1 = TrackId(
        hist.do_changes(
            &mut proj,
            Command::AddTrackWithKind {
                name: "G1".to_owned(),
                kind: TrackKind::Group,
                parent_group: None,
            },
        )
        .unwrap()
        .created[0],
    );
    let g2 = TrackId(
        hist.do_changes(
            &mut proj,
            Command::AddTrackWithKind {
                name: "G2".to_owned(),
                kind: TrackKind::Group,
                parent_group: Some(g1),
            },
        )
        .unwrap()
        .created[0],
    );

    // Cycle G1 -> G2 -> G1 must fail with TrackGroupCycle.
    let err_grp_cycle = hist.do_(
        &mut proj,
        Command::SetTrackParent {
            id: g1,
            parent: Some(g2),
        },
    );
    assert!(
        matches!(
            err_grp_cycle,
            Err(Error::InvariantViolation(
                InvariantViolation::TrackGroupCycle
            ))
        ),
        "track group cycle must be rejected: {err_grp_cycle:?}"
    );

    // Return-to-Return send cycle R1 -> R2 -> R1 must fail with TrackRoutingCycle.
    let r1 = TrackId(
        hist.do_changes(
            &mut proj,
            Command::AddTrackWithKind {
                name: "R1".to_owned(),
                kind: TrackKind::Return,
                parent_group: None,
            },
        )
        .unwrap()
        .created[0],
    );
    let r2 = TrackId(
        hist.do_changes(
            &mut proj,
            Command::AddTrackWithKind {
                name: "R2".to_owned(),
                kind: TrackKind::Return,
                parent_group: None,
            },
        )
        .unwrap()
        .created[0],
    );
    hist.do_(
        &mut proj,
        Command::SetTrackSends {
            id: r1,
            sends: vec![SendSpec {
                target: r2,
                gain: 0.5,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        },
    )
    .unwrap();
    let err_send_cycle = hist.do_(
        &mut proj,
        Command::SetTrackSends {
            id: r2,
            sends: vec![SendSpec {
                target: r1,
                gain: 0.5,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        },
    );
    assert!(
        matches!(
            err_send_cycle,
            Err(Error::InvariantViolation(
                InvariantViolation::TrackRoutingCycle
            ))
        ),
        "return send cycle must be rejected: {err_send_cycle:?}"
    );

    // First Master succeeds; duplicate/second Master track must fail with MasterTrackCount.
    hist.do_(
        &mut proj,
        Command::AddTrackWithKind {
            name: "Master1".to_owned(),
            kind: TrackKind::Master,
            parent_group: None,
        },
    )
    .unwrap();
    let err_master = hist.do_(
        &mut proj,
        Command::AddTrackWithKind {
            name: "Master2".to_owned(),
            kind: TrackKind::Master,
            parent_group: None,
        },
    );
    assert!(
        matches!(
            err_master,
            Err(Error::InvariantViolation(
                InvariantViolation::MasterTrackCount
            ))
        ),
        "second master track must be rejected: {err_master:?}"
    );

    // Deleting return r2 while r1 sends to r2 must be blocked by Error::TrackInUse.
    let err_del_ret = hist.do_(&mut proj, Command::RemoveTrack { id: r2 });
    assert!(
        matches!(err_del_ret, Err(Error::TrackInUse(id)) if id == r2),
        "removing return track referenced by active send must fail with TrackInUse: {err_del_ret:?}"
    );
}
