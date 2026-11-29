use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    DevicePreset, ExternalPluginRef, LibraryCategory, LibraryError, LibrarySource,
    MediaLibraryIndex, Services, Studio, PRESET_SCHEMA_VERSION,
};
use purloom_core::{Addr, Command, DeviceId, ModuleKind, ParamKey, Project, TrackId, SUITE_KIND};
use purloom_devices::factory::TEMPLATES;
use purloom_engine::factory_def;
use purloom_ui::views::ControlPhase;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r5-library-{label}-{}-{}",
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

fn open_studio_with_track(folder: PathBuf) -> (Studio, TrackId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder,
        Services::headless(),
    );
    let applied = studio.commit(Command::AddTrack {
        name: "Track 1".to_owned(),
    });
    assert!(applied.changed);
    (studio, TrackId(applied.changes.created[0]))
}

fn add_factory_suite(studio: &mut Studio, track_id: TrackId, kind: &str) -> DeviceId {
    let def = factory_def(kind, 1)
        .unwrap_or_else(|| panic!("factory template {kind} must exist"))
        .unwrap_or_else(|err| panic!("factory template {kind} must parse: {err}"));
    let position = studio
        .project()
        .tracks()
        .iter()
        .find(|t| t.id == track_id)
        .unwrap()
        .devices
        .len();
    let applied = studio.commit(Command::AddSuiteDevice {
        track: track_id,
        position,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: BTreeMap::new(),
        inner: def.suite,
    });
    assert!(applied.changed);
    DeviceId(applied.changes.created[0])
}

fn param_addr(device: DeviceId, key: &str) -> Addr {
    Addr {
        device,
        key: ParamKey::new(key).unwrap(),
    }
}

fn set_param(studio: &mut Studio, device: DeviceId, key: &str, value: f64) {
    let addr = param_addr(device, key);
    let applied = studio.edit_device_param(addr, ControlPhase::Instant, value);
    assert!(
        applied.changed,
        "Instant param edit failed: {:?}",
        applied.message
    );
}

#[test]
fn filesystem_indexing_incremental_refresh_and_cycle_protection() {
    let root = TempDir::new("index-refresh");
    let samples_dir = root.0.join("samples");
    let midi_dir = root.0.join("midi");
    let projects_dir = root.0.join("projects");
    let presets_dir = root.0.join("presets");
    fs::create_dir_all(&samples_dir).unwrap();
    fs::create_dir_all(&midi_dir).unwrap();
    fs::create_dir_all(&projects_dir).unwrap();
    fs::create_dir_all(&presets_dir).unwrap();

    let wav_path = samples_dir.join("Kick_808.wav");
    let mid_path = midi_dir.join("Arp_Lead.mid");
    let daw_path = projects_dir.join("Demo_Song.dawproject");
    let preset_path = presets_dir.join("warm_pad.purloom-preset");
    let ignored_path = samples_dir.join("notes.txt");

    fs::write(&wav_path, b"RIFF0000WAVE").unwrap();
    fs::write(&mid_path, b"MThd0000").unwrap();
    fs::write(&daw_path, b"PK\x03\x04").unwrap();
    fs::write(&ignored_path, b"ignore me").unwrap();

    let preset = DevicePreset::new(
        "Warm Analog Pad",
        "purloom.basic-synth",
        vec!["pad".to_owned(), "warm".to_owned()],
        BTreeMap::from([("cutoff".to_owned(), 0.42_f32)]),
    );
    fs::write(&preset_path, serde_json::to_vec_pretty(&preset).unwrap()).unwrap();

    // Create a directory loop (junction on Windows, symlink on Unix) to verify cycle safety.
    let loop_link = samples_dir.join("loop_to_root");
    #[cfg(windows)]
    let cycle_created = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &loop_link.to_string_lossy(),
            &root.0.to_string_lossy(),
        ])
        .output()
        .is_ok_and(|out| out.status.success());
    #[cfg(unix)]
    let cycle_created = std::os::unix::fs::symlink(&root.0, &loop_link).is_ok();

    let mut index = MediaLibraryIndex::with_roots(vec![root.0.clone()]);
    let first = index.refresh();
    assert_eq!(first.scanned_files, 4);
    assert_eq!(first.added, 4);
    assert_eq!(first.updated, 0);
    assert_eq!(first.unchanged_skipped, 0);
    assert_eq!(first.removed, 0);
    if cycle_created {
        assert!(
            first.cycles_skipped >= 1,
            "expected cycle protection to skip directory loop"
        );
    }

    // Factory templates must be merged into Instruments + Effects.
    let instruments = index.search("", LibraryCategory::Instruments);
    let effects = index.search("", LibraryCategory::Effects);
    assert_eq!(instruments.len() + effects.len(), TEMPLATES.len());
    assert!(instruments.iter().any(|e| e.display_name == "Basic Synth"
        && matches!(e.source, LibrarySource::FactoryTemplate { .. })));
    assert!(effects.iter().any(|e| e.display_name == "Peak EQ"
        && matches!(e.source, LibrarySource::FactoryTemplate { .. })));

    // Verify all 4 indexed local categories.
    assert_eq!(index.search("", LibraryCategory::Samples).len(), 1);
    assert_eq!(index.search("", LibraryCategory::Midi).len(), 1);
    assert_eq!(index.search("", LibraryCategory::Projects).len(), 1);
    let preset_hits = index.search("Warm Analog Pad", LibraryCategory::Presets);
    assert_eq!(preset_hits.len(), 1);
    assert_eq!(preset_hits[0].display_name, "Warm Analog Pad");
    assert!(matches!(
        preset_hits[0].source,
        LibrarySource::UserPreset(_)
    ));
    assert!(preset_hits[0]
        .tags
        .iter()
        .any(|t| t == "purloom.basic-synth"));

    // Second refresh with no filesystem changes must skip all 4 unchanged files.
    let second = index.refresh();
    assert_eq!(second.scanned_files, 4);
    assert_eq!(second.added, 0);
    assert_eq!(second.updated, 0);
    assert_eq!(second.unchanged_skipped, 4);
    assert_eq!(second.removed, 0);

    // Add a new WAV file, modify existing WAV file (changing size), and delete the MIDI file.
    let wav_added = samples_dir.join("Snare_909.wav");
    fs::write(&wav_added, b"RIFF1111WAVE").unwrap();
    fs::write(&wav_path, b"RIFF0000WAVE-extended-payload-bytes").unwrap();
    fs::remove_file(&mid_path).unwrap();

    let third = index.refresh();
    assert_eq!(third.scanned_files, 4);
    assert_eq!(third.added, 1);
    assert_eq!(third.updated, 1);
    assert_eq!(third.unchanged_skipped, 2);
    assert_eq!(third.removed, 1);

    assert_eq!(index.search("", LibraryCategory::Samples).len(), 2);
    assert!(index.search("", LibraryCategory::Midi).is_empty());

    // Clean up junction before TempDir drop on Windows.
    if cycle_created {
        let _ = fs::remove_dir(&loop_link);
    }
}

#[test]
fn fuzzy_search_ranking_and_category_filtering() {
    let root = TempDir::new("fuzzy-rank");
    let samples = root.0.join("samples");
    let presets = root.0.join("presets");
    fs::create_dir_all(&samples).unwrap();
    fs::create_dir_all(&presets).unwrap();

    // Sample names crafted to exercise exact > prefix > word-boundary > subsequence + tie-break.
    for name in [
        "bass.wav",                 // Exact match for "bass"
        "bass_beta.wav",            // Prefix (tie-break after bass_alpha)
        "bass_alpha.wav",           // Prefix (tie-break before bass_beta)
        "deep_bass.wav",            // WordBoundary (word prefix)
        "big_analog_sub_synth.wav", // WordBoundary (word-initial acronym B-A-S-S)
        "xb_x_a_x_s_x_s.wav",       // Subsequence
        "kick_909.wav",             // Non-match
    ] {
        fs::write(samples.join(name), b"RIFFWAVE").unwrap();
    }

    let user_preset = DevicePreset::new(
        "Bass Sub Punch",
        "purloom.basic-synth",
        vec!["bass".to_owned(), "sub".to_owned()],
        BTreeMap::from([("cutoff".to_owned(), 0.3_f32)]),
    );
    fs::write(
        presets.join("bass_sub_punch.purloom-preset"),
        serde_json::to_vec_pretty(&user_preset).unwrap(),
    )
    .unwrap();

    let mut index = MediaLibraryIndex::with_roots(vec![root.0.clone()]);
    index.set_external_plugins(vec![
        ExternalPluginRef {
            uid: "com.acme.bassline".to_owned(),
            display_name: "Acme Bassline".to_owned(),
            path: PathBuf::from("/plugins/acme_bassline.clap"),
            tags: vec!["clap".to_owned(), "synth".to_owned()],
        },
        ExternalPluginRef {
            uid: "com.acme.reverb".to_owned(),
            display_name: "Hall Verb".to_owned(),
            path: PathBuf::from("/plugins/hall_verb.vst3"),
            tags: vec!["vst3".to_owned(), "reverb".to_owned()],
        },
    ]);
    index.refresh();

    let sample_hits: Vec<String> = index
        .search("bass", LibraryCategory::Samples)
        .into_iter()
        .map(|e| e.display_name)
        .collect();
    assert_eq!(
        sample_hits,
        vec![
            "bass",
            "bass_alpha",
            "bass_beta",
            "big_analog_sub_synth",
            "deep_bass",
            "xb_x_a_x_s_x_s",
        ]
    );

    // Instruments: acronym / word-boundary search "bs" matches "Basic Synth".
    let inst_hits = index.search("bs", LibraryCategory::Instruments);
    assert!(!inst_hits.is_empty());
    assert_eq!(inst_hits[0].display_name, "Basic Synth");

    // Effects: prefix / word-boundary search.
    let fx_hits = index.search("echo", LibraryCategory::Effects);
    assert_eq!(fx_hits.len(), 1);
    assert_eq!(fx_hits[0].display_name, "Feedback Echo");

    // Presets: matches user preset by display name and tag.
    let preset_hits = index.search("bass", LibraryCategory::Presets);
    assert_eq!(preset_hits.len(), 1);
    assert_eq!(preset_hits[0].display_name, "Bass Sub Punch");

    // Plugins: matches external plugin entry and preserves ExternalPlugin metadata.
    let plugin_hits = index.search("bassline", LibraryCategory::Plugins);
    assert_eq!(plugin_hits.len(), 1);
    assert_eq!(plugin_hits[0].display_name, "Acme Bassline");
    assert_eq!(
        plugin_hits[0].source,
        LibrarySource::ExternalPlugin {
            uid: "com.acme.bassline".to_owned(),
            path: PathBuf::from("/plugins/acme_bassline.clap"),
        }
    );

    // Determinism check: repeated searches return identical ordering.
    assert_eq!(
        index.search("bass", LibraryCategory::All),
        index.search("bass", LibraryCategory::All)
    );
}

#[test]
fn save_mutate_load_preset_rejections_and_single_step_undo() {
    let dir = TempDir::new("preset-roundtrip");
    let (mut studio, track_id) = open_studio_with_track(dir.0.clone());
    let synth_id = add_factory_suite(&mut studio, track_id, "purloom.basic-synth");
    let eq_id = add_factory_suite(&mut studio, track_id, "purloom.peak-eq");

    // Configure distinct normalized values on the synth (exact f32 values for bit-exact roundtrip).
    set_param(&mut studio, synth_id, "cutoff", 0.25);
    set_param(&mut studio, synth_id, "attack", 0.625);
    set_param(&mut studio, synth_id, "release", 0.875);

    let preset_path = dir.0.join("user_presets").join("glass_lead.purloom-preset");
    let saved = studio
        .save_device_preset(
            track_id,
            synth_id,
            &preset_path,
            "Glass Lead",
            vec!["lead".to_owned(), "bright".to_owned()],
        )
        .expect("saving device preset should succeed");

    assert_eq!(saved.schema_version, PRESET_SCHEMA_VERSION);
    assert_eq!(saved.name, "Glass Lead");
    assert_eq!(saved.device_kind, "purloom.basic-synth");
    assert_eq!(saved.params.get("cutoff"), Some(&0.25_f32));
    assert_eq!(saved.params.get("attack"), Some(&0.625_f32));
    assert_eq!(saved.params.get("release"), Some(&0.875_f32));

    // Confirm atomic write left no orphan temp files behind.
    let preset_dir_files: Vec<String> = fs::read_dir(preset_path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(preset_dir_files, vec!["glass_lead.purloom-preset"]);

    // Index the saved preset via MediaLibraryIndex and confirm it resolves cleanly.
    let mut index = MediaLibraryIndex::with_roots(vec![dir.0.clone()]);
    index.refresh();
    let indexed_presets = index.search("Glass Lead", LibraryCategory::Presets);
    assert_eq!(indexed_presets.len(), 1);
    let indexed_path = match &indexed_presets[0].source {
        LibrarySource::UserPreset(path) => path.clone(),
        other => panic!("expected UserPreset source, got {other:?}"),
    };

    // Mutate all 3 parameters to completely different values.
    set_param(&mut studio, synth_id, "cutoff", 0.9);
    set_param(&mut studio, synth_id, "attack", 0.1);
    set_param(&mut studio, synth_id, "release", 0.2);

    let rev_before_load = studio.revision();
    let loaded = studio
        .load_device_preset(track_id, synth_id, &indexed_path)
        .expect("loading matching preset should succeed");
    assert_eq!(loaded, saved);
    assert_eq!(studio.revision(), rev_before_load + 1);

    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "cutoff")),
        Some(0.25)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "attack")),
        Some(0.625)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "release")),
        Some(0.875)
    );

    // ONE studio.undo() must revert all 3 parameters back to the mutated state atomically.
    let undone = studio.undo();
    assert!(undone.changed);
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "cutoff")),
        Some(0.9)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "attack")),
        Some(0.1)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "release")),
        Some(0.2)
    );

    // And ONE studio.redo() re-applies the entire preset.
    let redone = studio.redo();
    assert!(redone.changed);
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "cutoff")),
        Some(0.25)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "attack")),
        Some(0.625)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(synth_id, "release")),
        Some(0.875)
    );

    // Device-kind mismatch refusal: loading a basic-synth preset onto peak-eq must fail cleanly.
    let rev_before_reject = studio.revision();
    let eq_snapshot = studio.project().snapshot();
    let mismatch = studio.load_device_preset(track_id, eq_id, &preset_path);
    assert!(
        matches!(
            mismatch,
            Err(LibraryError::DeviceKindMismatch { ref expected, ref actual })
            if expected == "purloom.peak-eq" && actual == "purloom.basic-synth"
        ),
        "expected DeviceKindMismatch, got {mismatch:?}"
    );
    assert_eq!(studio.revision(), rev_before_reject);
    assert_eq!(studio.project(), &eq_snapshot);

    // Corrupt JSON preset rejection.
    let corrupt_path = dir.0.join("corrupt.purloom-preset");
    fs::write(&corrupt_path, b"{ \"schema_version\": 1, broken").unwrap();
    let corrupt_res = studio.load_device_preset(track_id, synth_id, &corrupt_path);
    assert!(
        matches!(corrupt_res, Err(LibraryError::InvalidPreset(_))),
        "expected InvalidPreset for corrupt JSON, got {corrupt_res:?}"
    );

    // Literal NaN in preset JSON rejection.
    let nan_json_path = dir.0.join("nan.purloom-preset");
    fs::write(
        &nan_json_path,
        br#"{"schema_version":1,"name":"NaN","device_kind":"purloom.basic-synth","tags":[],"params":{"cutoff":NaN}}"#,
    )
    .unwrap();
    assert!(matches!(
        studio.load_device_preset(track_id, synth_id, &nan_json_path),
        Err(LibraryError::InvalidPreset(_))
    ));

    // Overflow-to-infinity in JSON (valid JSON float overflowing f32) rejection.
    let inf_json_path = dir.0.join("inf.purloom-preset");
    fs::write(
        &inf_json_path,
        br#"{"schema_version":1,"name":"Inf","device_kind":"purloom.basic-synth","tags":[],"params":{"cutoff":1e40}}"#,
    )
    .unwrap();
    assert!(matches!(
        studio.load_device_preset(track_id, synth_id, &inf_json_path),
        Err(LibraryError::InvalidPreset(_)) | Err(LibraryError::InvalidParameterValue { .. })
    ));

    // Out-of-range normalized parameter (> 1.0) rejection.
    let oor_path = dir.0.join("oor.purloom-preset");
    fs::write(
        &oor_path,
        br#"{"schema_version":1,"name":"TooHigh","device_kind":"purloom.basic-synth","tags":[],"params":{"cutoff":1.5}}"#,
    )
    .unwrap();
    assert!(matches!(
        studio.load_device_preset(track_id, synth_id, &oor_path),
        Err(LibraryError::InvalidParameterValue { ref key, .. }) if key == "cutoff"
    ));

    // Unsupported schema version rejection.
    let bad_schema_path = dir.0.join("v99.purloom-preset");
    fs::write(
        &bad_schema_path,
        br#"{"schema_version":99,"name":"Future","device_kind":"purloom.basic-synth","tags":[],"params":{"cutoff":0.5}}"#,
    )
    .unwrap();
    assert!(matches!(
        studio.load_device_preset(track_id, synth_id, &bad_schema_path),
        Err(LibraryError::UnsupportedSchemaVersion {
            expected: 1,
            actual: 99
        })
    ));

    // Direct in-memory NaN and Inf parameter rejection via apply_device_preset.
    for bad_value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let bad_preset = DevicePreset::new(
            "Direct NonFinite",
            "purloom.basic-synth",
            vec![],
            BTreeMap::from([("cutoff".to_owned(), bad_value)]),
        );
        assert!(matches!(
            studio.apply_device_preset(track_id, synth_id, &bad_preset),
            Err(LibraryError::InvalidParameterValue { ref key, .. }) if key == "cutoff"
        ));
    }

    // None of the rejected loads may have mutated project state or revision.
    assert_eq!(studio.revision(), rev_before_reject);
    assert_eq!(studio.project(), &eq_snapshot);
}

#[test]
fn leaf_device_preset_roundtrip_and_single_undo() {
    let dir = TempDir::new("leaf-preset");
    let (mut studio, track_id) = open_studio_with_track(dir.0.clone());

    let added = studio.commit(Command::AddDevice {
        track: track_id,
        position: 0,
        kind: ModuleKind::new("purloom.lowpass").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([
            (ParamKey::new("cutoff").unwrap(), 0.375),
            (ParamKey::new("q").unwrap(), 0.75),
        ]),
    });
    assert!(added.changed);
    let lp_id = DeviceId(added.changes.created[0]);

    let path = dir.0.join("lp_warm.purloom-preset");
    let saved = studio
        .save_device_preset(track_id, lp_id, &path, "LP Warm", vec!["filter".to_owned()])
        .expect("saving leaf device preset should succeed");
    assert_eq!(saved.device_kind, "purloom.lowpass");
    assert_eq!(saved.params.get("cutoff"), Some(&0.375_f32));
    assert_eq!(saved.params.get("q"), Some(&0.75_f32));

    set_param(&mut studio, lp_id, "cutoff", 0.875);
    set_param(&mut studio, lp_id, "q", 0.125);

    studio
        .load_device_preset(track_id, lp_id, &path)
        .expect("loading leaf device preset should succeed");
    assert_eq!(
        studio.device_param_value(&param_addr(lp_id, "cutoff")),
        Some(0.375)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(lp_id, "q")),
        Some(0.75)
    );

    let undone = studio.undo();
    assert!(undone.changed);
    assert_eq!(
        studio.device_param_value(&param_addr(lp_id, "cutoff")),
        Some(0.875)
    );
    assert_eq!(
        studio.device_param_value(&param_addr(lp_id, "q")),
        Some(0.125)
    );
}
