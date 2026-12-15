mod common;
#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/open.rs"]
mod open;

use common::TestDirectory;
use frozen::Frozen;
use open::open_from_string;

use std::fs;
use std::path::{Path, PathBuf};

use purloom_core::{
    open_project, required_reader, save_atomic, save_to_string, AssetId, ClipId, Command,
    EdgeFadeMode, EdgeFades, Error, InvariantViolation, LoopRange, Project, Tick, TrackId,
    MAX_TIME,
};
use serde_json::{json, Value};

const GOLDEN: &str = include_str!("golden/v1_basic.purloom");

fn basic_project() -> Project {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/basic.wav", "a".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let track = project.add_track("Main").unwrap();
    project
        .add_clip(track, asset, Tick(960), 12_000, 48_000)
        .unwrap();
    project
}

fn basic_json() -> Value {
    serde_json::from_str(GOLDEN).unwrap()
}

fn load_value(value: &Value) -> Result<Project, Error> {
    open_from_string(&serde_json::to_string(value).unwrap())
}

fn range(start: i64, end: i64) -> Option<LoopRange> {
    Some(LoopRange {
        start: Tick(start),
        end: Tick(end),
    })
}

#[test]
fn a_loop_range_round_trips_and_snapshots_stay_independent() {
    let mut project = basic_project();
    assert!(!save_to_string(&project).contains("loop_range"));
    project
        .apply(Command::SetLoopRange(range(960, 3_840)))
        .unwrap();
    let saved = save_to_string(&project);
    let written: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(written["loop_range"], json!({ "start": 960, "end": 3_840 }));
    let loaded = open_from_string(&saved).unwrap();
    assert_eq!(loaded.loop_range(), range(960, 3_840));
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), saved);

    let mut copy = project.snapshot();
    assert_eq!(copy, project);
    copy.apply(Command::SetLoopRange(None)).unwrap();
    assert_eq!(project.loop_range(), range(960, 3_840));
    project.apply(Command::SetLoopRange(range(0, 1))).unwrap();
    assert_eq!(copy.loop_range(), None);
    assert_ne!(copy, project);
}

#[test]
fn a_v1_file_without_the_key_has_no_loop_range() {
    assert!(!GOLDEN.contains("loop_range"));
    assert_eq!(open_from_string(GOLDEN).unwrap().loop_range(), None);
}

#[test]
fn loop_ranges_in_a_file_follow_the_same_rule_as_the_command() {
    for (start, end) in [
        (5, 5),
        (6, 5),
        (-1, 5),
        (i64::MIN, 0),
        (0, MAX_TIME + 1),
        (MAX_TIME, MAX_TIME),
    ] {
        let mut value = basic_json();
        value["loop_range"] = json!({ "start": start, "end": end });
        assert!(
            matches!(
                load_value(&value),
                Err(Error::InvariantViolation(InvariantViolation::LoopRange))
            ),
            "{start}..{end}"
        );
    }
    for (start, end) in [(0, 1), (MAX_TIME - 1, MAX_TIME), (0, MAX_TIME)] {
        let mut value = basic_json();
        value["loop_range"] = json!({ "start": start, "end": end });
        assert_eq!(load_value(&value).unwrap().loop_range(), range(start, end));
    }
    for shape in [
        json!({ "start": 1 }),
        json!({ "end": 2 }),
        json!({ "start": 1, "end": 2, "extra": 0 }),
        json!({ "start": 0.5, "end": 2 }),
        json!(5),
    ] {
        let mut value = basic_json();
        value["loop_range"] = shape.clone();
        assert!(
            matches!(load_value(&value), Err(Error::InvalidJson(_))),
            "{shape}"
        );
    }
}

#[test]
fn round_trip_is_equal_and_byte_identical() {
    let original = basic_project();
    let first = save_to_string(&original);
    let loaded = open_from_string(&first).unwrap();
    assert_eq!(loaded, original);
    assert_eq!(save_to_string(&loaded), first);
}

#[test]
fn empty_project_round_trip_is_equal() {
    let original = Project::new();
    let serialized = save_to_string(&original);
    assert_eq!(open_from_string(&serialized).unwrap(), original);
    assert!(serialized.ends_with('\n'));
}

#[test]
fn save_matches_checked_in_golden_bytes() {
    assert_eq!(save_to_string(&basic_project()), GOLDEN);
}

#[test]
fn large_integer_ids_and_times_survive_unchanged() {
    let base = (1_u64 << 60) + 123;
    let large_start = (1_i64 << 52) + 7;
    let large_offset = (1_i64 << 52) + 11;
    let large_length = (1_i64 << 52) - 11;
    let mut value = basic_json();
    value["next_id"] = json!(base + 3);
    value["assets"][0]["id"] = json!(base);
    value["assets"][0]["frames"] = json!(MAX_TIME);
    value["tracks"][0]["id"] = json!(base + 1);
    value["clips"][0]["id"] = json!(base + 2);
    value["clips"][0]["track"] = json!(base + 1);
    value["clips"][0]["asset"] = json!(base);
    value["clips"][0]["start"] = json!(large_start);
    value["clips"][0]["source_offset"] = json!(large_offset);
    value["clips"][0]["source_frames"] = json!(large_length);

    let project = load_value(&value).unwrap();
    assert_eq!(project.next_id(), base + 3);
    assert_eq!(project.assets()[&AssetId(base)].frames, MAX_TIME);
    let clip = &project.clips()[&ClipId(base + 2)];
    assert_eq!(clip.track, TrackId(base + 1));
    assert_eq!(clip.asset, AssetId(base));
    assert_eq!(clip.start, Tick(large_start));
    assert_eq!(clip.source_offset, large_offset);
    assert_eq!(clip.source_frames, large_length);

    let serialized = save_to_string(&project);
    assert!(serialized.contains(&format!("\"next_id\": {}", base + 3)));
    assert!(serialized.contains(&format!("\"start\": {large_start}")));
    let loaded = open_from_string(&serialized).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), serialized);
}

#[test]
fn arrays_sort_by_id_and_tracks_keep_timeline_order() {
    let mut value = basic_json();
    value["next_id"] = json!(7);
    let mut second_asset = value["assets"][0].clone();
    second_asset["id"] = json!(4);
    second_asset["rel_path"] = json!("audio/second.wav");
    value["assets"] = json!([second_asset, value["assets"][0].clone()]);
    let mut first_in_order = value["tracks"][0].clone();
    first_in_order["id"] = json!(5);
    first_in_order["name"] = json!("First in order");
    value["tracks"] = json!([first_in_order, value["tracks"][0].clone()]);
    let mut second_clip = value["clips"][0].clone();
    second_clip["id"] = json!(6);
    second_clip["track"] = json!(5);
    second_clip["asset"] = json!(4);
    value["clips"] = json!([second_clip, value["clips"][0].clone()]);

    let project = load_value(&value).unwrap();
    assert_eq!(project.tracks()[0].id, TrackId(5));
    assert_eq!(project.tracks()[1].id, TrackId(2));
    let saved = save_to_string(&project);
    let serialized: Value = serde_json::from_str(&saved).unwrap();
    for (field, expected) in [
        ("assets", [1_u64, 4]),
        ("tracks", [5_u64, 2]),
        ("clips", [3_u64, 6]),
    ] {
        let ids: Vec<_> = serialized[field]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, expected);
    }
    assert!(serialized["tracks"][0].get("order").is_none());
    let loaded = open_from_string(&saved).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), saved);
    assert_eq!(loaded.clips_on_track(TrackId(5)).count(), 1);
    assert_eq!(
        loaded
            .visible_clips(TrackId(5), Tick(1_000), Tick(1_100))
            .len(),
        1
    );
}

#[test]
fn load_rejects_wrong_format() {
    let mut value = basic_json();
    value["format"] = json!("some-other-project");
    assert!(matches!(
        load_value(&value),
        Err(Error::InvalidFormat { found }) if found == "some-other-project"
    ));
}

#[test]
fn load_rejects_a_file_that_needs_a_newer_reader() {
    let beyond = purloom_core::CLIP_MUTE_READER_VERSION + 1;
    for (version, min_reader) in [
        (beyond, beyond),
        (beyond + 1, beyond),
        (2, beyond),
        (u64::MAX, u64::MAX),
    ] {
        let mut value = basic_json();
        value["version"] = json!(version);
        value["min_reader"] = json!(min_reader);
        assert!(matches!(
            load_value(&value),
            Err(Error::UnsupportedVersion { version: found }) if found == version.max(min_reader)
        ));
    }
}

#[test]
fn omitted_and_explicit_legacy_edge_fades_both_save_as_the_original_bytes() {
    let mut value = basic_json();
    for explicit in [false, true] {
        if explicit {
            value["edge_fades"] = json!({ "length_us": 4_000, "mode": "always" });
        }
        let project = load_value(&value).unwrap();
        assert_eq!(project.edge_fades(), EdgeFades::LEGACY);
        assert_eq!(required_reader(&project), 1);
        assert_eq!(save_to_string(&project), GOLDEN);
    }
}

#[test]
fn nonlegacy_edge_fades_require_seven_even_without_audio_clips() {
    let mut value: Value = serde_json::from_str(&save_to_string(&Project::new())).unwrap();
    value["version"] = json!(7);
    for (length_us, mode) in [(2_000, "always"), (4_000, "on_demand"), (0, "always")] {
        value["edge_fades"] = json!({ "length_us": length_us, "mode": mode });
        value["min_reader"] = json!(6);
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(InvariantViolation::MinReader))
        ));
        value["min_reader"] = json!(7);
        let project = load_value(&value).unwrap();
        assert_eq!(required_reader(&project), 7);
        assert!(project.clips().is_empty());
        assert_ne!(project, Project::new());
    }
}

#[test]
fn additive_fields_keep_the_edge_fade_settings_when_a_future_file_is_pruned() {
    let mut value: Value =
        serde_json::from_str(include_str!("golden/v7_edge_fades.purloom")).unwrap();
    value["version"] = json!(8);
    value["edge_fades"]["future_metadata"] = json!({ "enabled": true });
    let project = load_value(&value).unwrap();
    assert_eq!(
        project.edge_fades(),
        EdgeFades {
            length_us: 2_000,
            mode: EdgeFadeMode::OnDemand
        }
    );
    assert_eq!(required_reader(&project), 7);
}

#[test]
fn malformed_edge_fade_settings_are_refused() {
    let mut value: Value =
        serde_json::from_str(include_str!("golden/v7_edge_fades.purloom")).unwrap();
    for fades in [
        json!({ "length_us": -1, "mode": "always" }),
        json!({ "length_us": 2.5, "mode": "always" }),
        json!({ "length_us": 2_000, "mode": "unknown" }),
        json!({ "length_us": 2_000 }),
    ] {
        value["edge_fades"] = fades;
        assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    }
    value["edge_fades"] = json!({ "length_us": 50_001, "mode": "always" });
    assert!(matches!(
        load_value(&value),
        Err(Error::InvariantViolation(
            InvariantViolation::EdgeFadeLength
        ))
    ));
}

#[test]
fn load_rejects_duplicate_ids_in_each_collection() {
    for field in ["assets", "tracks", "clips"] {
        let mut value = basic_json();
        let duplicate = value[field][0].clone();
        let id = duplicate["id"].as_u64().unwrap();
        value[field].as_array_mut().unwrap().push(duplicate);
        assert!(matches!(
            load_value(&value),
            Err(Error::DuplicateId { id: found }) if found == id
        ));
    }
}

#[test]
fn load_rejects_duplicate_ids_across_collections() {
    for (field, id) in [("tracks", 1_u64), ("clips", 1), ("clips", 2)] {
        let mut value = basic_json();
        value[field][0]["id"] = json!(id);
        assert!(matches!(
            load_value(&value),
            Err(Error::DuplicateId { id: found }) if found == id
        ));
    }
}

#[test]
fn load_rejects_ids_at_or_above_next_id() {
    for field in ["assets", "tracks", "clips"] {
        for id in [4_u64, 5, u64::MAX] {
            let mut value = basic_json();
            value[field][0]["id"] = json!(id);
            assert!(matches!(
                load_value(&value),
                Err(Error::IdNotBelowNextId { id: found, next_id: 4 }) if found == id
            ));
        }
    }
}

#[test]
fn load_rejects_missing_track() {
    let mut value = basic_json();
    value["clips"][0]["track"] = json!(99);
    assert!(matches!(
        load_value(&value),
        Err(Error::MissingTrack(TrackId(99)))
    ));
}

#[test]
fn load_rejects_missing_asset() {
    let mut value = basic_json();
    value["clips"][0]["asset"] = json!(99);
    assert!(matches!(
        load_value(&value),
        Err(Error::MissingAsset(AssetId(99)))
    ));
}

#[test]
fn load_rejects_preferred_sample_rate_outside_the_supported_range() {
    for rate in [0, 7_999, 192_001, u32::MAX] {
        let mut value = basic_json();
        value["preferred_sample_rate"] = json!(rate);
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(InvariantViolation::SampleRate))
        ));
    }
    for rate in [8_000, 44_100, 192_000] {
        let mut value = basic_json();
        value["preferred_sample_rate"] = json!(rate);
        assert_eq!(load_value(&value).unwrap().preferred_sample_rate(), rate);
    }
}

#[test]
fn load_rejects_asset_invariants() {
    for (field, invalid, expected) in [
        ("channels", json!(0), InvariantViolation::AssetChannels),
        ("channels", json!(129), InvariantViolation::AssetChannels),
        ("sample_rate", json!(0), InvariantViolation::SampleRate),
        ("sample_rate", json!(7_999), InvariantViolation::SampleRate),
        (
            "sample_rate",
            json!(192_001),
            InvariantViolation::SampleRate,
        ),
        ("frames", json!(-1), InvariantViolation::AssetFrames),
        (
            "frames",
            json!(MAX_TIME + 1),
            InvariantViolation::AssetFrames,
        ),
        (
            "content_hash",
            json!("bad"),
            InvariantViolation::ContentHash,
        ),
        (
            "content_hash",
            json!("g".repeat(64)),
            InvariantViolation::ContentHash,
        ),
    ] {
        let mut value = basic_json();
        value["assets"][0][field] = invalid;
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(found)) if found == expected
        ));
    }
}

#[test]
fn load_rejects_clip_invariants_and_source_overflow() {
    for (field, invalid, expected) in [
        ("start", -1_i64, InvariantViolation::ClipStart),
        ("start", MAX_TIME + 1, InvariantViolation::ClipStart),
        ("start", MAX_TIME, InvariantViolation::ClipEnd),
        ("source_frames", 0, InvariantViolation::ClipLength),
        ("source_frames", -1, InvariantViolation::ClipLength),
        ("source_offset", -1, InvariantViolation::SourceOffset),
        ("source_frames", 96_001, InvariantViolation::SourceRange),
        ("source_offset", i64::MAX, InvariantViolation::SourceRange),
        ("source_frames", i64::MAX, InvariantViolation::SourceRange),
    ] {
        let mut value = basic_json();
        value["clips"][0][field] = json!(invalid);
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(found)) if found == expected
        ));
    }
}

#[test]
fn load_accepts_a_clip_that_ends_exactly_at_the_time_bound() {
    let mut value = basic_json();
    value["clips"][0]["start"] = json!(MAX_TIME - 1_920);
    value["clips"][0]["source_offset"] = json!(0);
    value["clips"][0]["source_frames"] = json!(48_000);
    let project = load_value(&value).unwrap();
    assert_eq!(project.clip_end(ClipId(3)), Some(Tick(MAX_TIME)));
    value["clips"][0]["source_frames"] = json!(48_001);
    assert!(matches!(
        load_value(&value),
        Err(Error::InvariantViolation(InvariantViolation::ClipEnd))
    ));
}

#[test]
fn load_rejects_malformed_and_noninteger_json() {
    for input in ["", "{", "null", "[]"] {
        assert!(matches!(
            open_from_string(input),
            Err(Error::InvalidJson(_))
        ));
    }
    for (field, invalid) in [
        ("next_id", json!(4.5)),
        ("next_id", json!(-1)),
        ("preferred_sample_rate", json!(48_000.5)),
    ] {
        let mut value = basic_json();
        value[field] = invalid;
        assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    }
    let mut value = basic_json();
    value["clips"][0]["start"] = json!(0.5);
    assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    value["clips"][0]["start"] = json!(u64::MAX);
    assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
}

#[test]
fn persisted_next_id_allocates_monotonically_without_reusing_removed_ids() {
    let mut value = basic_json();
    value["next_id"] = json!((1_u64 << 60) + 123);
    let mut project = load_value(&value).unwrap();
    let initial = project.next_id();
    project.remove_clip(ClipId(3)).unwrap();
    assert_eq!(project.add_track("Later").unwrap(), TrackId(initial));
    assert_eq!(project.next_id(), initial + 1);
    assert_eq!(
        project
            .add_clip(TrackId(2), AssetId(1), Tick(0), 0, 1)
            .unwrap(),
        ClipId(initial + 1)
    );
    assert_eq!(project.next_id(), initial + 2);
    assert_eq!(
        open_from_string(&save_to_string(&project)).unwrap(),
        project
    );
}

#[test]
fn restore_clip_preserves_an_exhausted_allocator_and_saved_bytes() {
    let mut value = basic_json();
    value["next_id"] = json!(u64::MAX);
    let mut project = load_value(&value).unwrap();
    let original = Frozen::of(&project);
    let saved = save_to_string(&project);
    let removed = project.remove_clip(ClipId(3)).unwrap();

    project.restore_clip(removed).unwrap();

    original.assert_unchanged(&project);
    assert_eq!(project.next_id(), u64::MAX);
    assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
}

#[test]
fn allocator_exhaustion_returns_error_without_mutation() {
    let mut value = basic_json();
    value["next_id"] = json!(u64::MAX);
    let mut project = load_value(&value).unwrap();
    let original = Frozen::of(&project);
    assert!(matches!(project.add_track("Full"), Err(Error::IdExhausted)));
    assert!(matches!(
        project.add_asset("audio/more.wav", "b".repeat(64), 1, 48_000, 10),
        Err(Error::IdExhausted)
    ));
    assert!(matches!(
        project.add_clip(TrackId(2), AssetId(1), Tick(0), 0, 1),
        Err(Error::IdExhausted)
    ));
    original.assert_unchanged(&project);
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn directory_entries(path: &Path) -> Vec<std::ffi::OsString> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    entries
}

#[test]
fn save_atomic_creates_backup_on_overwrite_and_correct_target() {
    let directory = TestDirectory::new();
    let path = directory.path().join("basic.purloom");
    let mut project = basic_project();

    save_atomic(&project, &path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), GOLDEN);
    assert!(!suffixed(&path, ".bak").exists());
    assert!(!suffixed(&path, ".tmp").exists());

    project.add_track("Overdub").unwrap();
    let expected = save_to_string(&project);
    save_atomic(&project, &path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak")).unwrap(), GOLDEN);
    assert!(!suffixed(&path, ".tmp").exists());
    assert_eq!(open_project(&path).unwrap().project, project);

    project.add_track("Third save").unwrap();
    save_atomic(&project, &path).unwrap();
    assert_eq!(
        fs::read_to_string(suffixed(&path, ".bak")).unwrap(),
        expected
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), save_to_string(&project));
}

#[test]
fn save_atomic_reports_io_errors_and_preserves_existing_target() {
    let directory = TestDirectory::new();
    let absent_parent = directory.path().join("absent/project.purloom");
    assert!(matches!(
        save_atomic(&basic_project(), &absent_parent),
        Err(Error::Io(_))
    ));

    let path = directory.path().join("existing.purloom");
    fs::write(&path, "existing target bytes").unwrap();
    fs::create_dir(suffixed(&path, ".bak")).unwrap();
    let before = directory_entries(directory.path());
    assert!(matches!(
        save_atomic(&basic_project(), &path),
        Err(Error::Io(_))
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "existing target bytes");
    assert_eq!(directory_entries(directory.path()), before);
}

#[test]
fn save_atomic_ignores_a_preexisting_fixed_temp_directory() {
    let directory = TestDirectory::new();
    let path = directory.path().join("basic.purloom");
    let stale = suffixed(&path, ".tmp");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("sentinel"), b"untouched").unwrap();

    save_atomic(&basic_project(), &path).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), GOLDEN);
    assert_eq!(fs::read(stale.join("sentinel")).unwrap(), b"untouched");
    assert_eq!(
        directory_entries(directory.path()),
        ["basic.purloom", "basic.purloom.tmp"].map(std::ffi::OsString::from)
    );
}

#[cfg(unix)]
#[test]
fn save_atomic_does_not_follow_a_preexisting_fixed_temp_symlink() {
    let directory = TestDirectory::new();
    let path = directory.path().join("basic.purloom");
    let sentinel = directory.path().join("sentinel");
    fs::write(&sentinel, b"untouched").unwrap();
    let stale = suffixed(&path, ".tmp");
    std::os::unix::fs::symlink(&sentinel, &stale).unwrap();

    save_atomic(&basic_project(), &path).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), GOLDEN);
    assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
    assert!(fs::symlink_metadata(&stale).unwrap().is_symlink());
    assert_eq!(
        directory_entries(directory.path()),
        ["basic.purloom", "basic.purloom.tmp", "sentinel"].map(std::ffi::OsString::from)
    );
}

#[cfg(unix)]
#[test]
fn save_atomic_does_not_follow_a_preexisting_lock_symlink() {
    let directory = TestDirectory::new();
    let path = directory.path().join("basic.purloom");
    let sentinel = directory.path().join("sentinel");
    fs::write(&sentinel, b"untouched").unwrap();
    let lock = suffixed(&path, ".lock");
    std::os::unix::fs::symlink(&sentinel, &lock).unwrap();

    let err = save_atomic(&basic_project(), &path).unwrap_err();
    assert!(
        matches!(err, Error::Io(_)),
        "expected Io error, got {err:?}"
    );
    assert!(!path.exists());
    assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
    assert!(fs::symlink_metadata(&lock).unwrap().is_symlink());
}

#[test]
fn concurrent_save_atomic_calls_leave_valid_project_and_no_lock() {
    let directory = TestDirectory::new();
    let path = directory.path().join("concurrent.purloom");
    save_atomic(&basic_project(), &path).unwrap();

    std::thread::scope(|scope| {
        for index in 0..8 {
            let path = path.clone();
            scope.spawn(move || {
                let mut project = basic_project();
                project.add_track(format!("Worker {index}")).unwrap();
                save_atomic(&project, &path).unwrap();
            });
        }
    });

    assert!(!suffixed(&path, ".lock").exists());
    let opened = open_project(&path).unwrap();
    assert_eq!(opened.project.tracks().len(), 2);
}

#[test]
fn save_atomic_preserves_valid_backup_when_target_is_corrupted_and_rotates_generations() {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    let mut project = basic_project();

    let v1 = save_to_string(&project);
    save_atomic(&project, &path).unwrap();

    project.add_track("Gen 2").unwrap();
    let v2 = save_to_string(&project);
    save_atomic(&project, &path).unwrap();

    project.add_track("Gen 3").unwrap();
    let v3 = save_to_string(&project);
    save_atomic(&project, &path).unwrap();

    project.add_track("Gen 4").unwrap();
    let v4 = save_to_string(&project);
    save_atomic(&project, &path).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), v4);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak")).unwrap(), v3);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak.1")).unwrap(), v2);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak.2")).unwrap(), v1);

    // Corrupt the current target on disk; saving v5 must NOT overwrite the good .bak generations.
    fs::write(&path, b"{truncated corrupt\0project").unwrap();

    project.add_track("Gen 5").unwrap();
    let v5 = save_to_string(&project);
    save_atomic(&project, &path).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), v5);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak")).unwrap(), v3);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak.1")).unwrap(), v2);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak.2")).unwrap(), v1);
    assert_eq!(open_project(&path).unwrap().project, project);
    assert!(open_project(&suffixed(&path, ".bak")).is_ok());
    assert!(open_project(&suffixed(&path, ".bak.1")).is_ok());
    assert!(open_project(&suffixed(&path, ".bak.2")).is_ok());
}
