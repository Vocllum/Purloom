use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_core::{
    load_from_str, save_atomic, save_to_string, AssetId, ClipId, Error, InvariantViolation,
    Project, TrackId,
};
use serde_json::{json, Value};

const GOLDEN: &str = include_str!("golden/v0_basic.purloom");

fn basic_project() -> Project {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/basic.wav", "a".repeat(64), 2, 96_000)
        .unwrap();
    let track = project.add_track("Main").unwrap();
    project
        .add_clip(track, asset, 24_000, 12_000, 48_000)
        .unwrap();
    project
}

fn basic_json() -> Value {
    serde_json::from_str(GOLDEN).unwrap()
}

fn load_value(value: &Value) -> Result<Project, Error> {
    load_from_str(&serde_json::to_string(value).unwrap())
}

#[test]
fn round_trip_is_equal_and_byte_identical() {
    let original = basic_project();
    let first = save_to_string(&original);
    let loaded = load_from_str(&first).unwrap();
    assert_eq!(loaded, original);
    assert_eq!(save_to_string(&loaded), first);
}

#[test]
fn empty_project_round_trip_is_equal() {
    let original = Project::new();
    let serialized = save_to_string(&original);
    assert_eq!(load_from_str(&serialized).unwrap(), original);
    assert!(serialized.ends_with('\n'));
}

#[test]
fn save_matches_checked_in_golden_bytes() {
    assert_eq!(save_to_string(&basic_project()), GOLDEN);
}

#[test]
fn large_integer_ids_and_times_survive_unchanged() {
    let base = (1_u64 << 60) + 123;
    let large_start = (1_i64 << 60) + 7;
    let large_offset = (1_i64 << 54) + 11;
    let large_length = (1_i64 << 54) + 13;
    let mut value = basic_json();
    value["next_id"] = json!(base + 3);
    value["assets"][0]["id"] = json!(base);
    value["assets"][0]["frames"] = json!(i64::MAX);
    value["tracks"][0]["id"] = json!(base + 1);
    value["clips"][0]["id"] = json!(base + 2);
    value["clips"][0]["track"] = json!(base + 1);
    value["clips"][0]["asset"] = json!(base);
    value["clips"][0]["start"] = json!(large_start);
    value["clips"][0]["src_offset"] = json!(large_offset);
    value["clips"][0]["length"] = json!(large_length);

    let project = load_value(&value).unwrap();
    assert_eq!(project.next_id(), base + 3);
    assert_eq!(project.assets()[&AssetId(base)].frames, i64::MAX);
    let clip = &project.clips()[&ClipId(base + 2)];
    assert_eq!(clip.track, TrackId(base + 1));
    assert_eq!(clip.asset, AssetId(base));
    assert_eq!(clip.start, large_start);
    assert_eq!(clip.src_offset, large_offset);
    assert_eq!(clip.length, large_length);

    let serialized = save_to_string(&project);
    assert!(serialized.contains(&format!("\"next_id\": {}", base + 3)));
    assert!(serialized.contains(&format!("\"start\": {large_start}")));
    let loaded = load_from_str(&serialized).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), serialized);
}

#[test]
fn arrays_sort_by_id_and_tracks_restore_explicit_order() {
    let mut value = basic_json();
    value["next_id"] = json!(7);
    let mut second_asset = value["assets"][0].clone();
    second_asset["id"] = json!(4);
    second_asset["rel_path"] = json!("audio/second.wav");
    value["assets"] = json!([second_asset, value["assets"][0].clone()]);
    value["tracks"][0]["order"] = json!(1);
    value["tracks"] = json!([
        { "id": 5, "name": "First in order", "order": 0 },
        value["tracks"][0].clone()
    ]);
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
        ("tracks", [2_u64, 5]),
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
    assert_eq!(serialized["tracks"][0]["order"], json!(1));
    assert_eq!(serialized["tracks"][1]["order"], json!(0));
    let loaded = load_from_str(&saved).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), saved);
    assert_eq!(loaded.clips_on_track(TrackId(5)).count(), 1);
    assert_eq!(loaded.visible_clips(TrackId(5), 30_000, 31_000).len(), 1);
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
fn load_rejects_unknown_version() {
    let mut value = basic_json();
    value["version"] = json!(1);
    assert!(matches!(
        load_value(&value),
        Err(Error::UnsupportedVersion { version: 1 })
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
fn load_rejects_sample_rate_invariant() {
    let mut value = basic_json();
    value["sample_rate"] = json!(44_100);
    assert!(matches!(
        load_value(&value),
        Err(Error::InvariantViolation(InvariantViolation::SampleRate))
    ));
}

#[test]
fn load_rejects_asset_invariants() {
    for (field, invalid, expected) in [
        ("channels", json!(0), InvariantViolation::AssetChannels),
        ("frames", json!(-1), InvariantViolation::AssetFrames),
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
        ("length", 0, InvariantViolation::ClipLength),
        ("length", -1, InvariantViolation::ClipLength),
        ("src_offset", -1, InvariantViolation::SourceOffset),
        ("length", 96_001, InvariantViolation::SourceRange),
        ("src_offset", i64::MAX, InvariantViolation::SourceRange),
        ("length", i64::MAX, InvariantViolation::SourceRange),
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
fn load_rejects_duplicate_and_non_contiguous_track_order() {
    for invalid_order in [0_u64, 2, u64::MAX] {
        let mut value = basic_json();
        value["next_id"] = json!(5);
        value["tracks"].as_array_mut().unwrap().push(json!({
            "id": 4,
            "name": "Second",
            "order": invalid_order
        }));
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(InvariantViolation::TrackOrder))
        ));
    }
}

#[test]
fn load_rejects_malformed_and_noninteger_json() {
    for input in ["", "{", "null", "[]"] {
        assert!(matches!(load_from_str(input), Err(Error::InvalidJson(_))));
    }
    for (field, invalid) in [
        ("next_id", json!(4.5)),
        ("next_id", json!(-1)),
        ("sample_rate", json!(48_000.5)),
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
        project.add_clip(TrackId(2), AssetId(1), 0, 0, 1).unwrap(),
        ClipId(initial + 1)
    );
    assert_eq!(project.next_id(), initial + 2);
    assert_eq!(load_from_str(&save_to_string(&project)).unwrap(), project);
}

#[test]
fn restore_clip_preserves_an_exhausted_allocator_and_saved_bytes() {
    let mut value = basic_json();
    value["next_id"] = json!(u64::MAX);
    let mut project = load_value(&value).unwrap();
    let original = project.clone();
    let saved = save_to_string(&original);
    let removed = project.remove_clip(ClipId(3)).unwrap();

    project.restore_clip(removed).unwrap();

    assert_eq!(project, original);
    assert_eq!(project.next_id(), u64::MAX);
    assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
}

#[test]
fn allocator_exhaustion_returns_error_without_mutation() {
    let mut value = basic_json();
    value["next_id"] = json!(u64::MAX);
    let mut project = load_value(&value).unwrap();
    let original = project.clone();
    assert!(matches!(project.add_track("Full"), Err(Error::IdExhausted)));
    assert!(matches!(
        project.add_asset("audio/more.wav", "b".repeat(64), 1, 10),
        Err(Error::IdExhausted)
    ));
    assert!(matches!(
        project.add_clip(TrackId(2), AssetId(1), 0, 0, 1),
        Err(Error::IdExhausted)
    ));
    assert_eq!(project, original);
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "purloom-project-file-{}-{nonce}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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
    assert_eq!(
        load_from_str(&fs::read_to_string(&path).unwrap()).unwrap(),
        project
    );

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
