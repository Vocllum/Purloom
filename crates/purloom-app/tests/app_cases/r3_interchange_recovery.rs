use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    extract_missing_plugin_placeholders, insert_missing_plugin_placeholder, recovery_dir_for,
    ArbitrationOwner, ArbitrationPending, RecoveryError, RecoveryProbe, Request, Services, Studio,
    StudioEvent, RECOVERY_JOURNAL_FILE,
};
use purloom_app::{
    LaunchTiming, LauncherAction, LauncherSource, LauncherState, PlaybackPort, PlaybackState,
    PlaybackStatus,
};
use purloom_audio_io::AssetStore;
use purloom_core::{
    open_project, save_atomic, validate_project, ChangeSet, ClipId, Command, DeviceId, End,
    LoopRange, Meter, MeterMap, ModuleKind, NewNote, ParamKey, PortDir, PortDomain, Project,
    SendSpec, SendTap, Suite, SuiteInit, SuitePort, Tempo, TempoMap, Tick, TrackId, TrackKind,
    TrackMix, Wire, WireId, PPQ, SUITE_KIND,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::compile;
use purloom_interchange::{
    LossDomain, LossSeverity, MissingPluginPlaceholder, PluginFormat, PluginParamBinding,
    SmfExportOptions, SmfImportOptions,
};
use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r3-interchange-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_rich_project() -> (Project, MissingPluginPlaceholder) {
    let mut project = Project::new();

    // Tempo map: 128 BPM at bar 1, 140 BPM at bar 2 (tick 3840)
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(128).unwrap(),
        &[(Tick(PPQ * 4), Tempo::from_bpm(140).unwrap())],
    )
    .unwrap();
    project.apply(Command::SetTempoMap { tempo_map }).unwrap();

    // Meter: 3/4
    let meter_map = MeterMap::constant(Meter::new(3, 4).unwrap());
    project.apply(Command::SetMeterMap { meter_map }).unwrap();

    // Loop range: 0..4 beats
    project
        .apply(Command::SetLoopRange(Some(LoopRange {
            start: Tick::ZERO,
            end: Tick(PPQ * 4),
        })))
        .unwrap();

    // Group track, Return track, and two child tracks with sends & notes
    let bus_group = project
        .add_track_with_kind("Synth Bus", TrackKind::Group, None)
        .unwrap();
    let reverb_return = project
        .add_track_with_kind("Hall Return", TrackKind::Return, None)
        .unwrap();
    let lead = project
        .add_track_with_kind("Lead Synth", TrackKind::AudioOrInstrument, Some(bus_group))
        .unwrap();
    let bass = project
        .add_track_with_kind("Sub Bass", TrackKind::AudioOrInstrument, Some(bus_group))
        .unwrap();

    project
        .apply(Command::SetTrackMix {
            id: lead,
            mix: TrackMix {
                gain: 0.85,
                pan: -0.25,
                mute: false,
                solo: false,
            },
        })
        .unwrap();

    project
        .apply(Command::SetTrackSends {
            id: lead,
            sends: vec![SendSpec {
                target: reverb_return,
                gain: 0.42,
                tap: SendTap::PreFader,
                enabled: true,
            }],
        })
        .unwrap();

    // Built-in gain device on lead
    let mut gain_params = BTreeMap::new();
    gain_params.insert(ParamKey::new("gain_db").unwrap(), 0.75);
    project
        .apply(Command::AddDevice {
            track: lead,
            position: 0,
            kind: ModuleKind::new("purloom.gain").unwrap(),
            module_version: 1,
            enabled: true,
            params: gain_params,
        })
        .unwrap();

    // D07 MissingPluginPlaceholder (CLAP plugin with opaque state + BLAKE3)
    let opaque_bytes = b"CLAP_OPAQUE_PATCH_V2:\x00\x01\xfe\xffpreset=AuroraPad".to_vec();
    let placeholder = MissingPluginPlaceholder::new(
        "plug_aurora_1",
        PluginFormat::Clap,
        "com.example.aurora-synth",
        "Aurora Synth",
        Some("Example Audio".to_owned()),
        Some("2.3.1".to_owned()),
        true,
        opaque_bytes,
        Some("plugins/aurora_1.clapstate".to_owned()),
        vec![PluginParamBinding {
            id: "cutoff".to_owned(),
            name: "Cutoff".to_owned(),
            value: Some(0.625),
            min: Some(0.0),
            max: Some(1.0),
            unit: Some("linear".to_owned()),
        }],
    );
    assert!(placeholder.verify_state_integrity());
    insert_missing_plugin_placeholder(&mut project, lead, &placeholder).unwrap();

    // Note clip on Lead
    let lead_clip = ClipId(project.next_id());
    project
        .apply(Command::AddNoteClip {
            track: lead,
            start: Tick(PPQ),
            length: Tick(PPQ * 4),
        })
        .unwrap();
    project
        .apply(Command::AddNotes {
            clip: lead_clip,
            notes: vec![
                NewNote {
                    start: Tick::ZERO,
                    length: Tick(PPQ),
                    key: 64,
                    velocity: 108,
                },
                NewNote {
                    start: Tick(PPQ * 2),
                    length: Tick(PPQ / 2),
                    key: 67,
                    velocity: 92,
                },
            ],
        })
        .unwrap();

    // Note clip on Bass
    let bass_clip = ClipId(project.next_id());
    project
        .apply(Command::AddNoteClip {
            track: bass,
            start: Tick::ZERO,
            length: Tick(PPQ * 4),
        })
        .unwrap();
    project
        .apply(Command::AddNotes {
            clip: bass_clip,
            notes: vec![NewNote {
                start: Tick::ZERO,
                length: Tick(PPQ * 2),
                key: 40,
                velocity: 118,
            }],
        })
        .unwrap();

    validate_project(&project).unwrap();
    (project, placeholder)
}

#[test]
fn dawproject_roundtrip_preserves_tempo_tracks_notes_groups_sends_and_d07_placeholder() {
    let dir = TempDir::new("dawproject-rt");
    let (project, expected_placeholder) = build_rich_project();
    let studio = Studio::from_project(
        project,
        BTreeMap::new(),
        dir.0.clone(),
        Services::headless(),
    );

    let archive = dir.0.join("session.dawproject");
    let export_report = studio.export_dawproject(&archive).unwrap();
    assert!(archive.is_file());
    // Exporting a MissingPluginPlaceholder records an informational PluginState note.
    assert!(
        export_report
            .items_in_domain(LossDomain::PluginState)
            .iter()
            .any(|item| item.severity == LossSeverity::Info),
        "expected Info plugin-state item in export report: {export_report:?}"
    );

    let (imported, import_report) = Studio::import_dawproject(&archive).unwrap();
    validate_project(&imported).unwrap();

    // Import flags unavailable third-party plugin with Warning in PluginState domain.
    assert!(
        import_report
            .items_in_domain(LossDomain::PluginState)
            .iter()
            .any(|item| item.severity == LossSeverity::Warning),
        "expected Warning for unavailable CLAP plugin: {import_report:?}"
    );

    // Tempo & meter preserved
    let tempos: Vec<(Tick, u32)> = imported
        .tempo_map()
        .changes()
        .map(|(t, tempo)| (t, tempo.milli_bpm()))
        .collect();
    assert_eq!(
        tempos,
        vec![(Tick::ZERO, 128_000), (Tick(PPQ * 4), 140_000)]
    );
    assert_eq!(
        imported.meter_map().meter_at(Tick::ZERO),
        Meter::new(3, 4).unwrap()
    );
    assert_eq!(
        imported.loop_range(),
        Some(LoopRange {
            start: Tick::ZERO,
            end: Tick(PPQ * 4),
        })
    );

    // Tracks, group hierarchy, and sends preserved
    assert_eq!(imported.tracks().len(), 4);
    let bus = imported
        .tracks()
        .iter()
        .find(|t| t.name == "Synth Bus")
        .unwrap();
    assert_eq!(bus.kind, TrackKind::Group);
    let ret = imported
        .tracks()
        .iter()
        .find(|t| t.name == "Hall Return")
        .unwrap();
    assert_eq!(ret.kind, TrackKind::Return);
    let lead = imported
        .tracks()
        .iter()
        .find(|t| t.name == "Lead Synth")
        .unwrap();
    assert_eq!(lead.parent_group, Some(bus.id));
    assert!((lead.mix.gain - 0.85).abs() < 1e-4);
    assert!((lead.mix.pan - (-0.25)).abs() < 1e-4);
    assert_eq!(lead.sends.len(), 1);
    assert_eq!(lead.sends[0].target, ret.id);
    assert_eq!(lead.sends[0].tap, SendTap::PreFader);
    assert!((lead.sends[0].gain - 0.42).abs() < 1e-4);

    // Notes preserved on Lead and Bass
    let lead_clips: Vec<_> = imported.track_note_clips(lead.id).collect();
    assert_eq!(lead_clips.len(), 1);
    assert_eq!(lead_clips[0].start, Tick(PPQ));
    assert_eq!(lead_clips[0].notes().len(), 2);
    assert_eq!(lead_clips[0].notes()[0].key, 64);
    assert_eq!(lead_clips[0].notes()[0].velocity, 108);
    assert_eq!(lead_clips[0].notes()[1].key, 67);
    assert_eq!(lead_clips[0].notes()[1].velocity, 92);

    // D07 MissingPluginPlaceholder preserved bit-for-bit across roundtrip!
    let placeholders = extract_missing_plugin_placeholders(&imported);
    assert_eq!(placeholders.len(), 1);
    let (ph_track, ph_dev_id, ph) = &placeholders[0];
    assert_eq!(*ph_track, lead.id);
    let dev = lead.devices.iter().find(|d| d.id == *ph_dev_id).unwrap();
    assert!(
        !dev.enabled,
        "placeholder device must stay disabled in DSP graph"
    );
    assert_eq!(ph.format, expected_placeholder.format);
    assert_eq!(ph.plugin_id, expected_placeholder.plugin_id);
    assert_eq!(ph.plugin_name, expected_placeholder.plugin_name);
    assert_eq!(ph.vendor, expected_placeholder.vendor);
    assert_eq!(ph.version, expected_placeholder.version);
    assert_eq!(ph.opaque_state, expected_placeholder.opaque_state);
    assert_eq!(ph.state_blake3, expected_placeholder.state_blake3);
    assert!(ph.verify_state_integrity());
    assert_eq!(ph.param_bindings.len(), 1);
    assert_eq!(ph.param_bindings[0].name, "Cutoff");

    // Re-exporting imported project preserves placeholder opaque state identically!
    let studio2 = Studio::from_project(
        imported,
        BTreeMap::new(),
        dir.0.clone(),
        Services::headless(),
    );
    let archive2 = dir.0.join("session-rt2.dawproject");
    studio2.export_dawproject(&archive2).unwrap();
    let (imported2, _) = Studio::import_dawproject(&archive2).unwrap();
    let ph2 = extract_missing_plugin_placeholders(&imported2);
    assert_eq!(ph2.len(), 1);
    assert_eq!(ph2[0].2.opaque_state, expected_placeholder.opaque_state);
    assert_eq!(ph2[0].2.state_blake3, expected_placeholder.state_blake3);

    // Engine compiles imported project with zero errors (placeholder safely bypassed).
    let store = AssetStore::new(dir.0.clone(), 0);
    let compiled = compile(&imported2, &store, &ModuleRegistry::builtin(), 48_000).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "unexpected engine diagnostics: {:?}",
        compiled.diagnostics
    );
}

#[test]
fn smf_and_ump_roundtrips_preserve_multitrack_notes_and_tempo() {
    let dir = TempDir::new("midi-rt");
    let (project, _) = build_rich_project();
    let studio = Studio::from_project(
        project,
        BTreeMap::new(),
        dir.0.clone(),
        Services::headless(),
    );

    // 1. SMF Type 1 roundtrip
    let mid_path = dir.0.join("multitrack.mid");
    let _exp = studio
        .export_smf(
            &mid_path,
            &SmfExportOptions {
                format: 1,
                target_ppq: PPQ as u16,
            },
        )
        .unwrap();
    assert!(mid_path.is_file());

    let (imported_smf, _imp) = Studio::import_smf(&mid_path, &SmfImportOptions::default()).unwrap();
    validate_project(&imported_smf).unwrap();
    assert_eq!(
        imported_smf.tempo_map().tempo_at(Tick::ZERO).milli_bpm(),
        128_000
    );
    assert_eq!(
        imported_smf.tempo_map().tempo_at(Tick(PPQ * 4)).milli_bpm(),
        140_000
    );

    let mut all_notes: Vec<(i64, i64, u8, u8)> = imported_smf
        .note_clips()
        .values()
        .flat_map(|c| {
            c.notes()
                .iter()
                .map(move |n| (c.start.0 + n.start.0, n.length.0, n.key, n.velocity))
        })
        .collect();
    all_notes.sort();
    assert_eq!(
        all_notes,
        vec![
            (0, PPQ * 2, 40, 118),
            (PPQ, PPQ, 64, 108),
            (PPQ * 3, PPQ / 2, 67, 92),
        ]
    );

    // 2. MIDI 2.0 UMP roundtrip
    let ump_path = dir.0.join("multitrack.ump");
    let ump_exp = studio.export_ump(&ump_path, true).unwrap();
    assert!(ump_exp.is_lossless());
    let (imported_ump, _) = Studio::import_ump(&ump_path).unwrap();
    let mut ump_notes: Vec<(i64, i64, u8, u8)> = imported_ump
        .note_clips()
        .values()
        .flat_map(|c| {
            c.notes()
                .iter()
                .map(move |n| (c.start.0 + n.start.0, n.length.0, n.key, n.velocity))
        })
        .collect();
    ump_notes.sort();
    assert_eq!(ump_notes, all_notes);
}

#[test]
fn cli_interchange_subcommands_produce_valid_files_and_structured_json() {
    let dir = TempDir::new("cli-interchange");
    let bin = env!("CARGO_BIN_EXE_purloom");

    let (project, _) = build_rich_project();
    let src_dir = dir.0.join("src-proj");
    fs::create_dir_all(&src_dir).unwrap();
    let src_file = src_dir.join("project.purloom");
    save_atomic(&project, &src_file).unwrap();

    // 1. export-dawproject --json
    let dawproj_path = dir.0.join("out.dawproject");
    let exp_out = ProcessCommand::new(bin)
        .args([
            "export-dawproject",
            src_file.to_str().unwrap(),
            dawproj_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        exp_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&exp_out.stderr)
    );
    let exp_json: Value = serde_json::from_slice(&exp_out.stdout).unwrap();
    assert_eq!(exp_json["status"], "ok");
    assert_eq!(exp_json["command"], "export-dawproject");
    assert_eq!(exp_json["tracks"], 4);
    assert_eq!(exp_json["notes"], 3);
    assert_eq!(exp_json["placeholder_count"], 1);
    assert_eq!(
        exp_json["missing_plugin_placeholders"][0]["plugin_id"],
        "com.example.aurora-synth"
    );
    assert!(exp_json["loss_report"]["counts"]["info"].as_u64().unwrap() >= 1);
    assert!(dawproj_path.is_file());

    // 2. import-dawproject --json
    let reimported_file = dir.0.join("reimported/project.purloom");
    let imp_out = ProcessCommand::new(bin)
        .args([
            "import-dawproject",
            dawproj_path.to_str().unwrap(),
            reimported_file.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        imp_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&imp_out.stderr)
    );
    let imp_json: Value = serde_json::from_slice(&imp_out.stdout).unwrap();
    assert_eq!(imp_json["status"], "ok");
    assert_eq!(imp_json["command"], "import-dawproject");
    assert_eq!(imp_json["tracks"], 4);
    assert_eq!(imp_json["notes"], 3);
    assert_eq!(imp_json["placeholder_count"], 1);
    assert_eq!(
        imp_json["missing_plugin_placeholders"][0]["plugin_name"],
        "Aurora Synth"
    );
    assert!(
        imp_json["loss_report"]["counts"]["warning"]
            .as_u64()
            .unwrap()
            >= 1
    );
    assert!(reimported_file.is_file());
    let opened = open_project(&reimported_file).unwrap();
    assert_eq!(opened.project.tracks().len(), 4);

    // 3. export-midi --json & import-midi --json
    let midi_path = dir.0.join("out.mid");
    let midi_exp = ProcessCommand::new(bin)
        .args([
            "export-midi",
            src_file.to_str().unwrap(),
            midi_path.to_str().unwrap(),
            "--format",
            "1",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        midi_exp.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&midi_exp.stderr)
    );
    let midi_exp_json: Value = serde_json::from_slice(&midi_exp.stdout).unwrap();
    assert_eq!(midi_exp_json["status"], "ok");
    assert_eq!(midi_exp_json["format"], "smf1");
    assert!(midi_path.is_file());

    let midi_proj = dir.0.join("from-midi/project.purloom");
    let midi_imp = ProcessCommand::new(bin)
        .args([
            "import-midi",
            midi_path.to_str().unwrap(),
            midi_proj.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        midi_imp.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&midi_imp.stderr)
    );
    let midi_imp_json: Value = serde_json::from_slice(&midi_imp.stdout).unwrap();
    assert_eq!(midi_imp_json["status"], "ok");
    assert_eq!(midi_imp_json["format"], "smf");
    assert_eq!(midi_imp_json["notes"], 3);
    assert!(midi_proj.is_file());
}

#[test]
fn s2_crash_recovery_journal_detects_dirty_crash_restores_refuses_corrupt_and_clears_on_save() {
    let dir = TempDir::new("s2-recovery");
    let proj_folder = dir.0.join("song");

    let mut studio = Studio::empty(Services::headless());
    let applied = studio.request(Request::New {
        folder: proj_folder.clone(),
    });
    assert!(applied.message.is_none());
    let project_file = proj_folder.join("project.purloom");
    let baseline_bytes = fs::read(&project_file).unwrap();
    assert_eq!(Studio::probe_recovery(&proj_folder), RecoveryProbe::None);

    // Make unsaved edits and write an atomic S2 crash-recovery checkpoint (simulating autosave before crash).
    studio.commit(Command::AddTrack {
        name: "Unsaved Lead".to_owned(),
    });
    let track_id = studio.project().tracks()[0].id;
    let clip_id = ClipId(studio.project().next_id());
    studio.commit(Command::AddNoteClip {
        track: track_id,
        start: Tick::ZERO,
        length: Tick(PPQ * 2),
    });
    studio.commit(Command::AddNotes {
        clip: clip_id,
        notes: vec![NewNote {
            start: Tick::ZERO,
            length: Tick(PPQ),
            key: 60,
            velocity: 100,
        }],
    });
    let dirty_rev = studio.revision();
    let info = studio.write_recovery_checkpoint().unwrap();
    assert_eq!(info.revision, dirty_rev);
    assert!(info.checkpoint_path.is_file());
    assert!(info.journal_path.is_file());

    // Probe detects dirty crash snapshot (works via folder OR .purloom file path).
    let probe = Studio::probe_recovery(&project_file);
    assert!(matches!(probe, RecoveryProbe::Available(ref snap) if snap.revision == dirty_rev));

    // Recover restores exact unsaved project state without mutating the last good project.purloom.
    let recovered = Studio::recover_from_journal(&proj_folder).unwrap();
    assert_eq!(recovered.project, *studio.project());
    assert_eq!(recovered.info.revision, dirty_rev);
    assert_eq!(fs::read(&project_file).unwrap(), baseline_bytes);

    // Corrupt checkpoint (truncate) -> probe reports Corrupted, recover refuses cleanly, project.purloom untouched!
    let saved_checkpoint = fs::read(&info.checkpoint_path).unwrap();
    fs::write(
        &info.checkpoint_path,
        &saved_checkpoint[..saved_checkpoint.len() / 2],
    )
    .unwrap();
    assert!(matches!(
        Studio::probe_recovery(&proj_folder),
        RecoveryProbe::Corrupted { .. }
    ));
    assert!(matches!(
        Studio::recover_from_journal(&proj_folder),
        Err(RecoveryError::Corrupted(_))
    ));
    assert_eq!(fs::read(&project_file).unwrap(), baseline_bytes);

    // Corrupt journal.json (truncated JSON) -> refused cleanly, project.purloom untouched!
    let journal_path = recovery_dir_for(&proj_folder).join(RECOVERY_JOURNAL_FILE);
    fs::write(
        &journal_path,
        b"{\"format\":\"purloom-recovery-journal\",\"state\":",
    )
    .unwrap();
    assert!(matches!(
        Studio::probe_recovery(&proj_folder),
        RecoveryProbe::Corrupted { .. }
    ));
    assert!(matches!(
        Studio::recover_from_journal(&proj_folder),
        Err(RecoveryError::Corrupted(_))
    ));
    assert_eq!(fs::read(&project_file).unwrap(), baseline_bytes);

    // Re-write a healthy checkpoint, verify clean shutdown transitions to RecoveryProbe::Clean.
    studio.write_recovery_checkpoint().unwrap();
    studio.mark_recovery_clean_shutdown().unwrap();
    assert_eq!(Studio::probe_recovery(&proj_folder), RecoveryProbe::Clean);
    assert!(matches!(
        Studio::recover_from_journal(&proj_folder),
        Err(RecoveryError::NotAvailable)
    ));

    // Write another dirty checkpoint, then perform a clean Studio save -> automatically clears recovery!
    studio.write_recovery_checkpoint().unwrap();
    assert!(matches!(
        Studio::probe_recovery(&proj_folder),
        RecoveryProbe::Available(_)
    ));
    let save_req = studio.request(Request::Save);
    assert!(save_req.message.is_none());
    let mut saved_event = false;
    for _ in 0..200 {
        studio.poll(0.01);
        for ev in studio.take_events() {
            if matches!(ev, StudioEvent::Saved) {
                saved_event = true;
            }
        }
        if saved_event {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(saved_event, "expected StudioEvent::Saved");
    assert_eq!(Studio::probe_recovery(&proj_folder), RecoveryProbe::None);
}

struct MockLauncherPort {
    states: BTreeMap<TrackId, LauncherState>,
    playing: bool,
    peaks: Vec<(TrackId, [f32; 2])>,
}

impl MockLauncherPort {
    fn new(playing: bool) -> Self {
        Self {
            states: BTreeMap::new(),
            playing,
            peaks: Vec::new(),
        }
    }
}

impl PlaybackPort for MockLauncherPort {
    fn play_from(&mut self, _tick: Tick) {
        self.playing = true;
    }

    fn stop(&mut self) -> Tick {
        self.playing = false;
        Tick::ZERO
    }

    fn seek(&mut self, _tick: Tick) {}
    fn set_loop(&mut self, _range: Option<LoopRange>) {}
    fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}
    fn poll(&mut self) {}

    fn status(&mut self) -> PlaybackStatus {
        PlaybackStatus {
            state: PlaybackState::Running,
            rate: Some(48_000),
            buffer_frames: Some(512),
            muted: false,
            cpu_pct: 0.0,
            latency_ms: 0.0,
            playing: self.playing,
            position: Tick::ZERO,
            compiling: false,
            deadline_misses: 0,
            late_callbacks: 0,
            max_callback_ns: 0,
            notices: Vec::new(),
            banner: None,
        }
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        [0.5, 0.5]
    }

    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        self.peaks.clone()
    }

    fn launcher(&mut self, action: LauncherAction, _timing: LaunchTiming) -> Result<(), String> {
        match action {
            LauncherAction::Clip { slot, .. } => {
                self.states.insert(
                    slot.track,
                    LauncherState {
                        source: LauncherSource::Clip(slot.scene),
                        queued: None,
                    },
                );
            }
            LauncherAction::Stop(track) => {
                self.states.insert(
                    track,
                    LauncherState {
                        source: LauncherSource::Stopped,
                        queued: None,
                    },
                );
            }
            LauncherAction::ReturnToArranger(track) => {
                self.states.insert(
                    track,
                    LauncherState {
                        source: LauncherSource::Arranger,
                        queued: None,
                    },
                );
            }
            LauncherAction::Scene(_) => {}
        }
        Ok(())
    }

    fn launch_from(&mut self, action: LauncherAction, _tick: Tick) -> Result<(), String> {
        self.playing = true;
        self.launcher(action, LaunchTiming::Immediate)
    }

    fn launcher_state(&self, track: TrackId) -> LauncherState {
        self.states.get(&track).copied().unwrap_or_default()
    }
}

#[test]
fn return_all_to_arranger_launcher_arbitration_and_mod_telemetry_bank_work() {
    let dir = TempDir::new("arbitration-mod");
    let mut project = Project::new();
    let t1 = project.add_track("Drums").unwrap();
    let t2 = project.add_track("Bass").unwrap();
    let t3 = project.add_track("Pad").unwrap();

    // Add a Suite device with a modulation wire on t1 so ModTelemetryBank captures it.
    let suite_init = SuiteInit(Suite {
        name: "ModRack".to_owned(),
        nodes: Vec::new(),
        node_positions: BTreeMap::new(),
        wires: vec![Wire {
            id: WireId(1),
            from: End {
                node: None,
                key: ParamKey::new("mod_in").unwrap(),
            },
            to: End {
                node: None,
                key: ParamKey::new("mod_out").unwrap(),
            },
            amount: 0.5,
        }],
        ports: vec![
            SuitePort {
                key: ParamKey::new("mod_in").unwrap(),
                domain: PortDomain::Control,
                dir: PortDir::In,
                channels: 1,
            },
            SuitePort {
                key: ParamKey::new("mod_out").unwrap(),
                domain: PortDomain::Control,
                dir: PortDir::Out,
                channels: 1,
            },
        ],
        exposed: Vec::new(),
        panels: Vec::new(),
        presets: Vec::new(),
        origin: None,
    });
    let suite_dev_id = DeviceId(project.next_id());
    project
        .apply(Command::AddSuiteDevice {
            track: t1,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: 1,
            params: BTreeMap::new(),
            inner: suite_init,
        })
        .unwrap();

    let mut studio = Studio::from_project(
        project,
        BTreeMap::new(),
        dir.0.clone(),
        Services::headless(),
    );

    let mut port = MockLauncherPort::new(true);
    port.states.insert(
        t1,
        LauncherState {
            source: LauncherSource::Clip(2),
            queued: Some(LauncherSource::Clip(3)),
        },
    );
    port.states.insert(
        t2,
        LauncherState {
            source: LauncherSource::Stopped,
            queued: None,
        },
    );
    port.states.insert(
        t3,
        LauncherState {
            source: LauncherSource::Arranger,
            queued: None,
        },
    );
    port.peaks = vec![(t1, [0.8, 0.6]), (t2, [0.2, 0.2])];
    studio.attach_playback(Box::new(port));
    studio.poll(0.01);

    // 1. Verify 3-fact LauncherArbitrationReport
    let report = studio.launcher_arbitration_report();
    assert_eq!(report.tracks.len(), 3);
    assert_eq!(report.overridden_count, 2);
    assert!(report.has_overrides());

    let s1 = report.track(t1).unwrap();
    assert_eq!(s1.owner, ArbitrationOwner::Launcher { scene: 2 });
    assert_eq!(s1.pending, Some(ArbitrationPending::Launch { scene: 3 }));
    assert!(s1.overridden);

    let s2 = report.track(t2).unwrap();
    assert_eq!(s2.owner, ArbitrationOwner::Stopped);
    assert_eq!(s2.pending, None);
    assert!(s2.overridden);

    let s3 = report.track(t3).unwrap();
    assert_eq!(s3.owner, ArbitrationOwner::Arranger);
    assert_eq!(s3.pending, None);
    assert!(!s3.overridden);

    // 2. Verify return_all_to_arranger restores exactly the 2 overridden tracks
    let restored = studio.return_all_to_arranger();
    assert_eq!(restored, 2);
    let after = studio.launcher_arbitration_report();
    assert_eq!(after.overridden_count, 0);
    assert!(!after.has_overrides());
    assert_eq!(after.track(t1).unwrap().owner, ArbitrationOwner::Arranger);
    assert_eq!(after.track(t2).unwrap().owner, ArbitrationOwner::Arranger);

    // Second call is idempotent and returns 0
    assert_eq!(studio.return_all_to_arranger(), 0);

    // 3. Verify ModTelemetryBank captures real modulation wire + live value + track peaks
    let bank = studio.mod_telemetry_bank();
    assert!(bank.running);
    assert_eq!(bank.len(), 1);
    assert_eq!(bank.for_track(t1).len(), 1);
    assert_eq!(bank.for_device(suite_dev_id).len(), 1);
    let entry = &bank.entries[0];
    assert_eq!(entry.owner_device, suite_dev_id);
    assert!((entry.depth - 0.5).abs() < 1e-6);
    assert!(entry.active);
    let live = bank.live_value_for_wire(entry.wire_id).unwrap();
    assert!(
        (live - 0.4).abs() < 1e-5,
        "0.5 depth * 0.8 peak = 0.4, got {live}"
    );
    assert_eq!(bank.track_peaks.get(&t1), Some(&[0.8, 0.6]));
}
