use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_core::{
    hash_file, load_from_str, open_project, save_to_string, AssetStatus, Error, InvariantViolation,
    Project,
};
use serde_json::{json, Value};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "purloom-asset-open-{}-{nonce}-{}",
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

#[test]
fn hash_file_matches_known_vectors_and_multibuffer_input() {
    let directory = TestDirectory::new();
    let path = directory.path().join("asset.wav");
    fs::write(&path, b"").unwrap();
    assert_eq!(
        hash_file(&path).unwrap(),
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
    fs::write(&path, b"abc").unwrap();
    assert_eq!(
        hash_file(&path).unwrap(),
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );

    let mut expected = blake3::Hasher::new();
    let mut file = File::create(&path).unwrap();
    let mut chunk = [0_u8; 8192];
    for index in 0..257_u16 {
        chunk.fill(index as u8);
        file.write_all(&chunk).unwrap();
        expected.update(&chunk);
    }
    let tail = b"an incomplete final read";
    file.write_all(tail).unwrap();
    expected.update(tail);
    drop(file);
    assert_eq!(
        hash_file(&path).unwrap(),
        expected.finalize().to_hex().as_str()
    );
}

#[test]
fn open_reports_every_asset_status_without_changing_saved_bytes() {
    let directory = TestDirectory::new();
    let project_dir = directory.path().join("nested-project");
    fs::create_dir_all(project_dir.join("audio")).unwrap();
    fs::write(project_dir.join("audio/ok.wav"), b"abc").unwrap();
    fs::write(project_dir.join("audio/modified.wav"), b"modified bytes").unwrap();
    let mut project = Project::new();
    let ok = project
        .add_asset(
            "audio/ok.wav",
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
            1,
            100,
        )
        .unwrap();
    let missing = project
        .add_asset("audio/missing.wav", "0".repeat(64), 1, 100)
        .unwrap();
    let mismatch = project
        .add_asset(
            "audio/modified.wav",
            blake3::hash(b"original bytes").to_hex().to_string(),
            1,
            100,
        )
        .unwrap();
    let path = project_dir.join("project.purloom");
    let expected = save_to_string(&project);
    project.save_atomic(&path).unwrap();

    let opened = open_project(&path).unwrap();

    assert_eq!(opened.project, project);
    assert_eq!(
        opened.asset_statuses,
        [
            (ok, AssetStatus::Ok),
            (missing, AssetStatus::Missing),
            (mismatch, AssetStatus::HashMismatch),
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(save_to_string(&opened.project), expected);
    opened.project.save_atomic(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(
        fs::read_to_string(project_dir.join("project.purloom.bak")).unwrap(),
        expected
    );
}

#[test]
fn uppercase_hashes_normalize_on_add_and_load_and_save_stably() {
    let lower = "abcdef0123456789".repeat(4);
    let upper = lower.to_ascii_uppercase();
    let mut project = Project::new();
    let id = project.add_asset("a.wav", &upper, 1, 100).unwrap();
    assert_eq!(project.assets()[&id].content_hash, lower);
    let expected = save_to_string(&project);
    let mut value: Value = serde_json::from_str(&expected).unwrap();
    value["assets"][0]["content_hash"] = json!(upper);

    let loaded = load_from_str(&serde_json::to_string(&value).unwrap()).unwrap();

    assert_eq!(loaded.assets()[&id].content_hash, lower);
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), expected);
    assert_eq!(
        save_to_string(&load_from_str(&save_to_string(&loaded)).unwrap()),
        expected
    );
}

#[test]
fn invalid_hashes_are_typed_errors_on_add_and_load() {
    let mut project = Project::new();
    project.add_asset("a.wav", "a".repeat(64), 1, 100).unwrap();
    let before = project.clone();
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    for hash in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        "g".repeat(64),
        "é".repeat(32),
    ] {
        assert!(matches!(
            project.add_asset("b.wav", &hash, 1, 100),
            Err(Error::InvariantViolation(InvariantViolation::ContentHash))
        ));
        assert_eq!(project, before);
        value["assets"][0]["content_hash"] = json!(hash);
        assert!(matches!(
            load_from_str(&serde_json::to_string(&value).unwrap()),
            Err(Error::InvariantViolation(InvariantViolation::ContentHash))
        ));
    }
}

#[test]
fn missing_project_and_hash_file_return_typed_io_errors() {
    let directory = TestDirectory::new();
    let path = directory.path().join("absent");
    assert!(matches!(
        hash_file(&path),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
    ));
    assert!(matches!(
        open_project(&path),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
    ));
}
