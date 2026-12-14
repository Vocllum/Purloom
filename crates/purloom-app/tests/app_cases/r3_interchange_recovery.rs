use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::interchange::import_project_dawproject_in_folder;
use purloom_app::studio::{
    export_project_dawproject, extract_missing_plugin_placeholders,
    insert_missing_plugin_placeholder, recovery_dir_for, ArbitrationOwner, ArbitrationPending,
    RecoveryError, RecoveryProbe, Request, Services, Studio, StudioEvent, RECOVERY_JOURNAL_FILE,
};
use purloom_app::{
    LaunchTiming, LauncherAction, LauncherSource, LauncherState, PlaybackPort, PlaybackState,
    PlaybackStatus,
};
use purloom_audio_io::AssetStore;
use purloom_core::{
    open_project, save_atomic, validate_project, AssetStatus, ChangeSet, ClipId, Command, DeviceId,
    End, LauncherClip, LoopRange, Meter, MeterMap, ModuleKind, NewNote, ParamKey, PortDir,
    PortDomain, Project, SendSpec, SendTap, Suite, SuiteInit, SuitePort, Tempo, TempoMap, Tick,
    TrackId, TrackKind, TrackMix, Wire, WireId, PPQ, SUITE_KIND,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::compile;
use purloom_interchange::zip_container::{write_zip_entries, ZipMethod};
use purloom_interchange::{
    AllPluginsUnavailable, LossDomain, LossReport, LossSeverity, MissingPluginPlaceholder,
    PluginFormat, PluginParamBinding, SmfExportOptions, SmfImportOptions,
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

fn audio_archive(dir: &TempDir, first: &[u8], second: &[u8]) -> PathBuf {
    let xml = br#"<Project version="1.0"><Application name="Test" version="1"/>
      <Structure><Track id="t" name="Audio" contentType="audio"/></Structure>
      <Arrangement><Lanes track="t"><Clips><Clip id="main" time="0" duration="1">
        <Audio gain="-4.5" duration="0.1" sampleRate="48000"><File path="first/loop.wav"/></Audio>
      </Clip></Clips></Lanes></Arrangement>
      <Scenes><Scene id="scene"><ClipSlot track="t"><Clip id="slot" duration="1">
        <Audio gain="3.25" duration="0.1" sampleRate="48000"><File path="second/loop.wav"/></Audio>
      </Clip></ClipSlot></Scene></Scenes></Project>"#;
    let bytes = write_zip_entries(
        [
            ("project.xml", xml.as_slice()),
            ("first/loop.wav", first),
            ("second/loop.wav", second),
        ],
        ZipMethod::Deflate,
    )
    .unwrap();
    let archive = dir.0.join("audio.dawproject");
    fs::write(&archive, bytes).unwrap();
    archive
}

#[test]
fn dawproject_cli_import_reopens_both_wavs_without_overwriting_media() {
    let dir = TempDir::new("cli-media");
    let first = purloom_app::encode_wav(&[0.25; 9_600], 48_000);
    let second = purloom_app::encode_wav(&[-0.5; 9_600], 48_000);
    let archive = audio_archive(&dir, &first, &second);
    let folder = dir.0.join("destination");
    let media = folder.join("media");
    fs::create_dir_all(&media).unwrap();
    let existing = ["loop.wav", "0_loop.wav", "1_loop.wav"];
    for name in existing {
        fs::write(media.join(name), name).unwrap();
    }
    let output = folder.join("song.purloom");
    let result = ProcessCommand::new(env!("CARGO_BIN_EXE_purloom"))
        .arg("import-dawproject")
        .arg(archive)
        .arg(&output)
        .arg("--json")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let json: Value = serde_json::from_slice(&result.stdout).unwrap();
    for name in existing {
        assert_eq!(fs::read(media.join(name)).unwrap(), name.as_bytes());
    }
    let opened = open_project(&output).unwrap();
    assert_eq!(opened.asset_statuses.len(), 2, "{json}");
    assert!(opened
        .asset_statuses
        .values()
        .all(|s| *s == AssetStatus::Ok));
    assert_eq!(json["loss_report"]["counts"]["dropped"], 0);
    let project = opened.project;
    let main = project.clips().values().next().unwrap();
    let LauncherClip::Audio(slot) = project.launcher_slots().values().next().unwrap() else {
        panic!("missing launcher audio");
    };
    for (clip, expected) in [(main, first), (slot, second)] {
        let asset = &project.assets()[&clip.asset];
        assert_eq!(fs::read(folder.join(&asset.rel_path)).unwrap(), expected);
        assert_eq!(clip.source_frames, 4_800);
    }
}

#[test]
fn dawproject_invalid_wav_does_not_remove_existing_media() {
    let dir = TempDir::new("invalid-wav");
    let wav = purloom_app::encode_wav(&[0.25; 9_600], 48_000);
    let archive = audio_archive(&dir, b"invalid", &wav);
    let media = dir.0.join("media");
    fs::create_dir(&media).unwrap();
    fs::write(media.join("loop.wav"), b"existing").unwrap();
    fs::write(media.join("0_loop.wav"), b"existing backup").unwrap();
    let (project, _, report) =
        import_project_dawproject_in_folder(&archive, &dir.0, &AllPluginsUnavailable).unwrap();
    assert_eq!(
        fs::read(media.join("0_loop.wav")).unwrap(),
        b"existing backup"
    );
    assert_eq!(fs::read(media.join("loop.wav")).unwrap(), b"existing");
    assert_eq!(project.assets().len(), 1);
    assert_eq!(project.launcher_slots().len(), 1);
    assert!(report
        .items
        .iter()
        .any(|item| item.domain == LossDomain::Asset && item.severity == LossSeverity::Dropped));
}

fn roundtrip_audio(dir: &TempDir, source: &Project) -> (Project, LossReport) {
    let output = dir.0.join("exported.dawproject");
    let export = export_project_dawproject(source, Some(&dir.0), &output).unwrap();
    let (project, _, import) = import_project_dawproject_in_folder(
        &output,
        &dir.0.join("reopened"),
        &AllPluginsUnavailable,
    )
    .unwrap();
    assert!(import.is_lossless(), "{import:?}");
    (project, export)
}

#[test]
fn dawproject_zip_roundtrip_preserves_arrangement_and_launcher_gain() {
    let dir = TempDir::new("audio-gain");
    let wav = purloom_app::encode_wav(&[0.25; 9_600], 48_000);
    let archive = audio_archive(&dir, &wav, &wav);
    let (source, _, _) =
        import_project_dawproject_in_folder(&archive, &dir.0, &AllPluginsUnavailable).unwrap();
    let (project, report) = roundtrip_audio(&dir, &source);
    assert!(report.is_lossless(), "{report:?}");
    let main = *project.clips().keys().next().unwrap();
    let slot = project.launcher_slots().values().next().unwrap().id();
    let gains = [main, slot].map(|id| project.clip_mix_props(id).map_or(0.0, |p| p.gain_db));
    assert_eq!(gains, [-4.5, 3.25], "{report:?}");
}

fn linked_audio_project(dir: &TempDir) -> (Project, ClipId, ClipId) {
    let wav = purloom_app::encode_wav(&[0.25; 9_600], 48_000);
    let archive = audio_archive(dir, &wav, &wav);
    let (mut project, _, _) =
        import_project_dawproject_in_folder(&archive, &dir.0, &AllPluginsUnavailable).unwrap();
    let source = *project.clips().keys().next().unwrap();
    let target = project.launcher_slots().values().next().unwrap().id();
    project
        .apply(Command::LinkClips { source, target })
        .unwrap();
    (project, source, target)
}

#[test]
fn dawproject_linked_audio_does_not_silently_inherit_a_different_gain() {
    let dir = TempDir::new("linked-gain");
    let (project, _, target) = linked_audio_project(&dir);
    assert_eq!(project.clip_mix_props(target).unwrap().gain_db, 3.25);
    let (reopened, report) = roundtrip_audio(&dir, &project);
    let slot = reopened.launcher_slots().values().next().unwrap().id();
    assert_eq!(
        reopened.clip_mix_props(slot).unwrap().gain_db,
        3.25,
        "{report:?}"
    );
    let main = *reopened.clips().keys().next().unwrap();
    assert_eq!(reopened.clip_mix_props(main).unwrap().gain_db, -4.5);
    assert!(!reopened.clip_links().contains_key(&slot));
    assert!(report.items.iter().any(|item| {
        item.domain == LossDomain::Asset
            && item.severity == LossSeverity::Degraded
            && item.source_locator == format!("Clip[lclip_{}].Link", target.0)
    }));
}

#[test]
fn dawproject_linked_audio_preserves_distinct_warp_markers_at_equal_gain() {
    use purloom_core::{ClipWarpSpec, WarpPin, WarpStretchMode};

    let dir = TempDir::new("linked-warp");
    let (mut project, source, target) = linked_audio_project(&dir);
    project
        .set_clip_mix_props(target, project.clip_mix_props(source).copied())
        .unwrap();
    let warp = |source_frame| ClipWarpSpec {
        mode: WarpStretchMode::Beats,
        pins: vec![WarpPin {
            source_frame,
            song_tick: Tick(PPQ),
            locked: true,
        }],
    };
    project
        .set_clip_warp_spec(source, Some(warp(1_200)))
        .unwrap();
    project
        .set_clip_warp_spec(target, Some(warp(2_400)))
        .unwrap();
    let (reopened, report) = roundtrip_audio(&dir, &project);
    let main = *reopened.clips().keys().next().unwrap();
    let slot = reopened.launcher_slots().values().next().unwrap().id();
    assert_eq!(reopened.clip_warp_spec(main), Some(&warp(1_200)));
    assert_eq!(
        reopened.clip_warp_spec(slot),
        Some(&warp(2_400)),
        "{report:?}"
    );
    assert!(report.items.iter().any(|item| {
        item.domain == LossDomain::Asset
            && item.severity == LossSeverity::Degraded
            && item.source_locator == format!("Clip[lclip_{}].Link", target.0)
    }));
}

#[test]
fn dawproject_audio_reference_links_the_actual_launcher_clip_through_zip() {
    let dir = TempDir::new("audio-link");
    let wav = purloom_app::encode_wav(&[0.25; 9_600], 48_000);
    let xml = br#"<Project version="1.0"><Structure><Track id="t" name="Audio"/></Structure>
      <Arrangement><Lanes track="t"><Clip id="main">
        <Audio gain="-2.5" duration="0.1" sampleRate="48000"><File path="loop.wav"/></Audio>
      </Clip></Lanes></Arrangement>
      <Scenes><Scene id="s"><ClipSlot track="t"><Clip id="alias" reference="main"/></ClipSlot></Scene></Scenes>
    </Project>"#;
    let archive = dir.0.join("audio.dawproject");
    let bytes = write_zip_entries(
        [("project.xml", xml.as_slice()), ("loop.wav", &wav)],
        ZipMethod::Deflate,
    )
    .unwrap();
    fs::write(&archive, bytes).unwrap();
    let (source, _, _) =
        import_project_dawproject_in_folder(&archive, &dir.0, &AllPluginsUnavailable).unwrap();
    assert_eq!(source.clip_links().len(), 2);
    let (project, report) = roundtrip_audio(&dir, &source);
    assert!(report.is_lossless(), "{report:?}");
    let main = *project.clips().keys().next().unwrap();
    let slot = project.launcher_slots().values().next().unwrap().id();
    assert_eq!(project.clip_links()[&main], project.clip_links()[&slot]);
    assert_eq!(project.clip_mix_props(slot).unwrap().gain_db, -2.5);
}

#[test]
fn dawproject_forward_chain_links_arrangement_and_launcher_through_zip() {
    let dir = TempDir::new("clip-chain");
    let xml = br#"<Project version="1.0"><Application name="Test" version="1"/>
      <Structure><Track id="t" name="Lead" contentType="notes"/></Structure>
      <Arrangement><Lanes track="t"><Clips>
        <Clip id="first" time="0" duration="4" reference="middle"/>
        <Clip id="last" time="4" duration="4" reference="first"/>
      </Clips></Lanes></Arrangement>
      <Scenes>
        <Scene id="s1"><ClipSlot track="t"><Clip id="middle" duration="4" reference="root"/></ClipSlot></Scene>
        <Scene id="s2"><ClipSlot track="t"><Clip id="root" duration="4">
          <Notes><Note time="0" duration="1" key="64" vel="0.75"/></Notes>
        </Clip></ClipSlot></Scene>
      </Scenes></Project>"#;
    let archive = dir.0.join("notes.dawproject");
    fs::write(
        &archive,
        write_zip_entries([("project.xml", xml.as_slice())], ZipMethod::Deflate).unwrap(),
    )
    .unwrap();
    let (source, _, report) =
        import_project_dawproject_in_folder(&archive, &dir.0, &AllPluginsUnavailable).unwrap();
    assert_eq!(source.note_clips().len(), 2, "{report:?}");
    assert_eq!(source.launcher_slots().len(), 2);
    assert_eq!(source.clip_links().len(), 4);
    let output = dir.0.join("exported.dawproject");
    export_project_dawproject(&source, Some(&dir.0), &output).unwrap();
    let (mut project, _, _) =
        import_project_dawproject_in_folder(&output, &dir.0, &AllPluginsUnavailable).unwrap();
    assert_eq!(project.note_clips().len(), 2);
    assert_eq!(project.launcher_slots().len(), 2);
    let clip = *project.note_clips().keys().next().unwrap();
    project
        .apply(Command::AddNotes {
            clip,
            notes: vec![NewNote {
                start: Tick(PPQ),
                length: Tick(PPQ),
                key: 67,
                velocity: 90,
            }],
        })
        .unwrap();
    for slot in project.launcher_slots().values() {
        let LauncherClip::Notes(notes) = slot else {
            panic!("expected note clip")
        };
        assert_eq!(
            notes.notes().iter().map(|n| n.key).collect::<Vec<_>>(),
            [64, 67]
        );
    }
    validate_project(&project).unwrap();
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

mod exchange_cli_guard {
    use super::{
        build_rich_project, fs, open_project, save_atomic, validate_project, PathBuf,
        ProcessCommand, SmfImportOptions, Studio, TempDir, Value,
    };
    use std::path::Path;

    fn session() -> (TempDir, PathBuf, Vec<u8>) {
        let dir = TempDir::new("exchange-guard");
        let src = dir.0.join("project.purloom");
        let (project, _) = build_rich_project();
        save_atomic(&project, &src).unwrap();
        let bytes = fs::read(&src).unwrap();
        (dir, src, bytes)
    }

    fn export(src: &Path, dest: &Path, extension: &str) -> Value {
        let (verb, options): (&str, &[&str]) = match extension {
            "dawproject" => ("export-dawproject", &[]),
            "mid" => ("export-midi", &["--format", "1"]),
            "ump" => ("export-midi", &["--format", "ump2"]),
            _ => unreachable!(),
        };
        let result = ProcessCommand::new(env!("CARGO_BIN_EXE_purloom"))
            .arg(verb)
            .arg(src)
            .arg(dest)
            .args(options)
            .arg("--json")
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&result.stdout).unwrap_or_else(|err| {
            panic!("{verb} {err}: {}", String::from_utf8_lossy(&result.stderr))
        });
        assert_eq!(report["command"], verb);
        assert_eq!(report["exit_code"], result.status.code().unwrap());
        report
    }

    fn assert_original(src: &Path, original: &[u8]) {
        assert!(
            fs::read(src).unwrap() == original,
            "export changed the original project"
        );
        let opened = open_project(src).unwrap();
        validate_project(&opened.project).unwrap();
        assert_eq!(opened.project.tracks().len(), 4);
        assert_eq!(opened.project.note_clips().len(), 2);
    }

    fn assert_refused(report: &Value) {
        assert_eq!(report["status"], "error", "{report}");
        assert_eq!(report["kind"], "export", "{report}");
        assert_ne!(report["exit_code"], 0);
    }

    fn assert_delivery(path: &Path, extension: &str, report: &Value) {
        assert_eq!(report["status"], "ok", "{report}");
        assert_eq!(report["exit_code"], 0);
        assert!(fs::symlink_metadata(path).unwrap().is_file());
        let (imported, _) = match extension {
            "dawproject" => Studio::import_dawproject(path),
            "mid" => Studio::import_smf(path, &SmfImportOptions::default()),
            "ump" => Studio::import_ump(path),
            _ => unreachable!(),
        }
        .unwrap();
        validate_project(&imported).unwrap();
        let mut keys: Vec<_> = imported
            .note_clips()
            .values()
            .flat_map(|clip| clip.notes().iter().map(|note| note.key))
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, [40, 64, 67]);
    }

    #[test]
    fn empty_ump_audio_song_has_a_valid_smf_but_no_packet_file() {
        let song = crate::export_job_common::three_rates("no-midi", 10);
        let src = song.path("song.purloom");
        let mid = song.path("tempo.mid");
        assert_eq!(export(&src, &mid, "mid")["status"], "ok");
        let (opened, _) = Studio::import_smf(&mid, &SmfImportOptions::default()).unwrap();
        assert!(opened.note_clips().is_empty());
        let packet = song.path("audio.ump");
        let report = export(&src, &packet, "ump");
        assert_refused(&report);
        assert!(!packet.exists());
    }

    #[test]
    fn empty_ump_note_clip_is_not_a_midi1_packet() {
        use super::{Command, Project, Tick, PPQ};
        let dir = TempDir::new("empty-note-clip");
        let mut song = Project::new();
        let track = song.add_track("Blank").unwrap();
        song.apply(Command::AddNoteClip {
            track,
            start: Tick::ZERO,
            length: Tick(PPQ),
        })
        .unwrap();
        save_atomic(&song, &dir.0.join("project.purloom")).unwrap();
        let output = dir.0.join("blank.ump");
        let result = ProcessCommand::new(env!("CARGO_BIN_EXE_purloom"))
            .arg("export-midi")
            .arg(&dir.0)
            .arg(&output)
            .args(["--format", "ump1"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(!result.stderr.is_empty());
        assert!(!output.exists());
    }

    fn protect_project(extension: &str) {
        let (_dir, src, original) = session();
        let report = export(&src, &src, extension);
        assert_original(&src, &original);
        assert_refused(&report);
    }

    #[test]
    fn dawproject_cannot_replace_its_input_project() {
        protect_project("dawproject");
    }

    #[test]
    fn smf_cannot_replace_its_input_project() {
        protect_project("mid");
    }

    #[test]
    fn ump_cannot_replace_its_input_project() {
        protect_project("ump");
    }

    fn preserve_delivery(extension: &str) {
        let (dir, src, original) = session();
        let path = dir.0.join(format!("delivery.{extension}"));
        let first = export(&src, &path, extension);
        assert_delivery(&path, extension, &first);
        let before = fs::read(&path).unwrap();
        let retry = export(&src, &path, extension);
        assert!(
            fs::read(&path).unwrap() == before,
            "existing delivery changed"
        );
        assert_original(&src, &original);
        assert_refused(&retry);
    }

    #[test]
    fn dawproject_can_be_imported_and_is_not_overwritten_on_retry() {
        preserve_delivery("dawproject");
    }

    #[test]
    fn smf_can_be_imported_and_is_not_overwritten_on_retry() {
        preserve_delivery("mid");
    }

    #[test]
    fn ump_can_be_imported_and_is_not_overwritten_on_retry() {
        preserve_delivery("ump");
    }

    #[test]
    fn dawproject_does_not_touch_an_existing_neighbor_at_the_old_stage_name() {
        let (dir, src, original) = session();
        let dest = dir.0.join("delivery.dawproject");
        let neighbor = dir.0.join("delivery.dawproject.dawproject.tmp");
        fs::write(&neighbor, b"another unfinished take").unwrap();
        let result = export(&src, &dest, "dawproject");
        assert_eq!(fs::read(&neighbor).unwrap(), b"another unfinished take");
        assert_original(&src, &original);
        assert_delivery(&dest, "dawproject", &result);
    }

    #[cfg(unix)]
    #[test]
    fn dawproject_does_not_follow_or_move_a_link_at_the_old_stage_name() {
        use std::os::unix::fs::symlink;
        let (dir, src, original) = session();
        let dest = dir.0.join("delivery.dawproject");
        let neighbor = dir.0.join("delivery.dawproject.dawproject.tmp");
        symlink(&src, &neighbor).unwrap();
        let result = export(&src, &dest, "dawproject");
        assert_original(&src, &original);
        assert_eq!(fs::read_link(&neighbor).unwrap(), src);
        assert_delivery(&dest, "dawproject", &result);
    }
}

mod import_preservation {
    use super::{
        audio_archive, build_rich_project, fs, open_project, save_atomic, AssetStatus, BTreeMap,
        PathBuf, ProcessCommand, Project, Services, Studio, TempDir, Value,
    };
    use std::path::Path;

    #[derive(Clone, Copy)]
    enum Input {
        Daw,
        Smf,
        Ump,
    }

    impl Input {
        fn source(self, dir: &TempDir) -> PathBuf {
            if matches!(self, Self::Daw) {
                let a = purloom_app::encode_wav(&[0.25; 9600], 48_000);
                let b = purloom_app::encode_wav(&[-0.5; 9600], 48_000);
                return audio_archive(dir, &a, &b);
            }
            let studio = Studio::from_project(
                build_rich_project().0,
                BTreeMap::new(),
                dir.0.clone(),
                Services::headless(),
            );
            let path = dir.0.join(if matches!(self, Self::Ump) {
                "notes.ump"
            } else {
                "notes.mid"
            });
            if matches!(self, Self::Ump) {
                studio.export_ump(&path, true).unwrap();
            } else {
                studio.export_smf(&path, &Default::default()).unwrap();
            }
            path
        }

        fn run(self, source: &Path, output: &Path, success: bool) {
            let mut cli = ProcessCommand::new(env!("CARGO_BIN_EXE_purloom"));
            let command = if matches!(self, Self::Daw) {
                "import-dawproject"
            } else {
                "import-midi"
            };
            cli.arg(command).arg(source).arg(output).arg("--json");
            match self {
                Self::Daw => {}
                Self::Smf => {
                    cli.args(["--format", "smf"]);
                }
                Self::Ump => {
                    cli.args(["--format", "ump"]);
                }
            }
            let result = cli.output().unwrap();
            let json: Value =
                serde_json::from_slice(&result.stdout).unwrap_or_else(|_| panic!("{result:?}"));
            assert_eq!(json["command"], command);
            assert_eq!(
                result.status.code(),
                Some(if success { 0 } else { 1 }),
                "{json}"
            );
            assert_eq!(
                json["status"],
                if success { "ok" } else { "error" },
                "{json}"
            );
        }
    }

    #[test]
    fn empty_ump_import_does_not_create_a_project() {
        let dir = TempDir::new("empty-ump");
        let source = dir.0.join("blank.ump");
        let folder = dir.0.join("imported");
        fs::write(&source, b"").unwrap();
        Input::Ump.run(&source, &folder, false);
        assert!(!folder.exists());
        assert_eq!(fs::metadata(source).unwrap().len(), 0);
    }

    #[test]
    fn empty_ump_guard_accepts_a_controller_packet_without_notes() {
        let dir = TempDir::new("controller-ump");
        let source = dir.0.join("wheel.ump");
        let target = dir.0.join("wheel.purloom");
        fs::write(&source, 0x20b0_0140u32.to_be_bytes()).unwrap();
        Input::Ump.run(&source, &target, true);
        let song = open_project(&target).unwrap().project;
        assert_eq!(song.tracks().len(), 1);
        assert!(song.note_clips().is_empty());
    }

    fn preserves_project(input: Input, directory: bool) {
        let dir = TempDir::new("refuse-import");
        let source = input.source(&dir);
        let original = fs::read(&source).unwrap();
        let folder = dir.0.join("existing");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("project.purloom");
        let mut prior = Project::new();
        prior.add_track("Do not replace").unwrap();
        save_atomic(&prior, &file).unwrap();
        let bytes = fs::read(&file).unwrap();
        input.run(&source, if directory { &folder } else { &file }, false);
        assert!(fs::read(source).unwrap() == original);
        assert!(fs::read(&file).unwrap() == bytes);
        assert_eq!(open_project(&file).unwrap().project, prior);
        assert!(
            !folder.join("media").exists(),
            "media was unpacked before checking the destination"
        );
        assert!(!folder.join("project.purloom.bak").exists());
    }

    #[test]
    fn dawproject_refuses_an_occupied_folder_before_unpacking_audio() {
        preserves_project(Input::Daw, true);
    }

    #[test]
    fn smf_does_not_replace_an_existing_project_file() {
        preserves_project(Input::Smf, false);
    }

    #[test]
    fn ump_does_not_replace_an_existing_project_folder() {
        preserves_project(Input::Ump, true);
    }

    #[test]
    fn the_output_cannot_be_the_input_even_if_it_has_a_project_suffix() {
        for input in [Input::Daw, Input::Smf, Input::Ump] {
            let dir = TempDir::new("import-in-place");
            let source = dir.0.join("project.purloom");
            fs::rename(input.source(&dir), &source).unwrap();
            let bytes = fs::read(&source).unwrap();
            input.run(&source, &source, false);
            assert!(fs::read(&source).unwrap() == bytes);
            assert!(!dir.0.join("media").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_project_symlink_cannot_redirect_an_import_onto_its_source() {
        let dir = TempDir::new("import-alias");
        let source = Input::Daw.source(&dir);
        let bytes = fs::read(&source).unwrap();
        let output = dir.0.join("project.purloom");
        std::os::unix::fs::symlink(&source, &output).unwrap();
        Input::Daw.run(&source, &output, false);
        assert_eq!(fs::read_link(&output).unwrap(), source);
        assert!(fs::read(&source).unwrap() == bytes);
        assert!(!dir.0.join("media").exists());
    }

    #[cfg(unix)]
    #[test]
    fn archived_audio_cannot_escape_into_a_linked_media_directory() {
        let dir = TempDir::new("media-alias");
        let source = Input::Daw.source(&dir);
        let external = dir.0.join("unrelated");
        fs::create_dir(&external).unwrap();
        let media = dir.0.join("media");
        std::os::unix::fs::symlink(&external, &media).unwrap();
        let output = dir.0.join("project.purloom");
        Input::Daw.run(&source, &output, false);
        assert!(!output.exists());
        assert_eq!(fs::read_link(media).unwrap(), external);
        assert_eq!(fs::read_dir(external).unwrap().count(), 0);
    }

    #[test]
    fn fresh_imports_still_open_in_existing_empty_folders() {
        for input in [Input::Daw, Input::Smf, Input::Ump] {
            let dir = TempDir::new("new-import");
            let source = input.source(&dir);
            let bytes = fs::read(&source).unwrap();
            let folder = dir.0.join("new");
            fs::create_dir(&folder).unwrap();
            input.run(&source, &folder, true);
            assert!(fs::read(&source).unwrap() == bytes);
            let opened = open_project(&folder.join("project.purloom")).unwrap();
            if matches!(input, Input::Daw) {
                assert_eq!(opened.asset_statuses.len(), 2);
                assert!(opened
                    .asset_statuses
                    .values()
                    .all(|s| *s == AssetStatus::Ok));
            } else {
                let notes: usize = opened
                    .project
                    .note_clips()
                    .values()
                    .map(|c| c.notes().len())
                    .sum();
                assert_eq!(notes, 3);
            }
        }
    }
}
