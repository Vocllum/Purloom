mod common;
#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/open.rs"]
mod open;

use common::TestDirectory;
use frozen::Frozen;
use open::open_from_string;

use std::fs::{self, File};
use std::io::Write;
#[cfg(unix)]
use std::path::{Path, PathBuf};

use purloom_core::{
    hash_file, open_project, save_to_string, AssetStatus, Error, InvariantViolation, Project,
};
use serde_json::{json, Value};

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
            48_000,
            100,
        )
        .unwrap();
    let missing = project
        .add_asset("audio/missing.wav", "0".repeat(64), 1, 48_000, 100)
        .unwrap();
    let mismatch = project
        .add_asset(
            "audio/modified.wav",
            blake3::hash(b"original bytes").to_hex().to_string(),
            1,
            48_000,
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
    let id = project.add_asset("a.wav", &upper, 1, 48_000, 100).unwrap();
    assert_eq!(project.assets()[&id].content_hash, lower);
    let expected = save_to_string(&project);
    let mut value: Value = serde_json::from_str(&expected).unwrap();
    value["assets"][0]["content_hash"] = json!(upper);

    let loaded = open_from_string(&serde_json::to_string(&value).unwrap()).unwrap();

    assert_eq!(loaded.assets()[&id].content_hash, lower);
    assert_eq!(loaded, project);
    assert_eq!(save_to_string(&loaded), expected);
    assert_eq!(
        save_to_string(&open_from_string(&save_to_string(&loaded)).unwrap()),
        expected
    );
}

#[test]
fn invalid_hashes_are_typed_errors_on_add_and_load() {
    let mut project = Project::new();
    project
        .add_asset("a.wav", "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    let before = Frozen::of(&project);
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    for hash in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        "g".repeat(64),
        "é".repeat(32),
    ] {
        assert!(matches!(
            project.add_asset("b.wav", &hash, 1, 48_000, 100),
            Err(Error::InvariantViolation(InvariantViolation::ContentHash))
        ));
        before.assert_unchanged(&project);
        value["assets"][0]["content_hash"] = json!(hash);
        assert!(matches!(
            open_from_string(&serde_json::to_string(&value).unwrap()),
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

#[cfg(unix)]
fn within_ten_seconds<T: Send + 'static>(
    what: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("{what} did not return within 10 seconds"))
}

#[cfg(unix)]
fn special_files(directory: &Path) -> (PathBuf, PathBuf, PathBuf) {
    use std::os::unix::fs::symlink;
    fs::create_dir_all(directory.join("media")).unwrap();
    let zero = directory.join("media/zero.wav");
    symlink("/dev/zero", &zero).unwrap();
    let pipe = directory.join("media/pipe.wav");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    fs::write(directory.join("media/real.wav"), b"abc").unwrap();
    let link = directory.join("media/link.wav");
    symlink("real.wav", &link).unwrap();
    (zero, pipe, link)
}

#[cfg(unix)]
#[test]
fn hashing_a_special_file_fails_at_once_and_a_link_to_a_regular_file_still_works() {
    let directory = TestDirectory::new();
    let (zero, pipe, link) = special_files(directory.path());
    for path in [zero, pipe] {
        let shown = path.display().to_string();
        let result = within_ten_seconds(&shown, move || hash_file(&path));
        assert!(result.is_err(), "{shown}");
    }
    assert_eq!(
        hash_file(&link).unwrap(),
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );
}

#[cfg(unix)]
#[test]
fn opening_a_project_does_not_hang_on_special_files() {
    let directory = TestDirectory::new();
    special_files(directory.path());
    let mut project = Project::new();
    let zero = project
        .add_asset("media/zero.wav", "0".repeat(64), 1, 48_000, 100)
        .unwrap();
    let pipe = project
        .add_asset("media/pipe.wav", "1".repeat(64), 1, 48_000, 100)
        .unwrap();
    let linked = project
        .add_asset(
            "media/link.wav",
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
            1,
            48_000,
            100,
        )
        .unwrap();
    let path = directory.path().join("project.purloom");
    project.save_atomic(&path).unwrap();

    let opened = within_ten_seconds("open_project", move || open_project(&path)).unwrap();

    assert_eq!(opened.asset_statuses[&linked], AssetStatus::Ok);
    for id in [zero, pipe] {
        assert!(matches!(
            &opened.asset_statuses[&id],
            AssetStatus::Unreadable(text) if text == "not a regular file"
        ));
    }
}

#[test]
fn an_asset_that_cannot_be_read_does_not_make_the_project_unopenable() {
    let directory = TestDirectory::new();
    fs::create_dir_all(directory.path().join("media/folder.wav")).unwrap();
    fs::write(directory.path().join("media/file"), b"x").unwrap();
    fs::write(directory.path().join("media/ok.wav"), b"abc").unwrap();
    let mut project = Project::new();
    let folder = project
        .add_asset("media/folder.wav", "2".repeat(64), 1, 48_000, 100)
        .unwrap();
    let beneath = project
        .add_asset("media/file/inner.wav", "3".repeat(64), 1, 48_000, 100)
        .unwrap();
    let ok = project
        .add_asset(
            "media/ok.wav",
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
            1,
            48_000,
            100,
        )
        .unwrap();
    let path = directory.path().join("project.purloom");
    project.save_atomic(&path).unwrap();

    let opened = open_project(&path).expect("one unreadable asset must not abort the open");

    assert_eq!(opened.asset_statuses[&ok], AssetStatus::Ok);
    let status = |id| &opened.asset_statuses[&id];
    assert!(matches!(status(folder), AssetStatus::Unreadable(_)));
    assert!(matches!(
        status(beneath),
        AssetStatus::Unreadable(_) | AssetStatus::Missing
    ));
}

#[cfg(unix)]
#[test]
fn symlinks_escaping_the_project_directory_are_refused_as_unreadable() {
    use std::os::unix::fs::symlink;

    let directory = TestDirectory::new();
    let proj_dir = directory.path().join("proj");
    let sibling_dir = directory.path().join("proj_evil");
    let outside_dir = directory.path().join("outside");
    fs::create_dir_all(proj_dir.join("media")).unwrap();
    fs::create_dir_all(&sibling_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let outside_file = outside_dir.join("secret.wav");
    fs::write(&outside_file, b"abc").unwrap();
    let sibling_file = sibling_dir.join("secret.wav");
    fs::write(&sibling_file, b"abc").unwrap();
    let inside_file = proj_dir.join("media/real.wav");
    fs::write(&inside_file, b"abc").unwrap();

    let matching_hash = "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85";
    symlink(&outside_file, proj_dir.join("media/escape.wav")).unwrap();
    symlink(&outside_dir, proj_dir.join("media/sub")).unwrap();
    symlink(&sibling_file, proj_dir.join("media/prefix.wav")).unwrap();
    symlink(
        outside_dir.join("missing.wav"),
        proj_dir.join("media/broken.wav"),
    )
    .unwrap();
    symlink("real.wav", proj_dir.join("media/internal.wav")).unwrap();

    let mut project = Project::new();
    let escape = project
        .add_asset("media/escape.wav", matching_hash, 1, 48_000, 100)
        .unwrap();
    let wrong_hash = project
        .add_asset("media/sub/secret.wav", "0".repeat(64), 1, 48_000, 100)
        .unwrap();
    let prefix = project
        .add_asset("media/prefix.wav", matching_hash, 1, 48_000, 100)
        .unwrap();
    let broken = project
        .add_asset("media/broken.wav", matching_hash, 1, 48_000, 100)
        .unwrap();
    let internal = project
        .add_asset("media/internal.wav", matching_hash, 1, 48_000, 100)
        .unwrap();

    let project_path = proj_dir.join("project.purloom");
    project.save_atomic(&project_path).unwrap();

    let opened = open_project(&project_path).unwrap();
    assert_eq!(opened.asset_statuses[&internal], AssetStatus::Ok);
    for id in [escape, wrong_hash, prefix] {
        assert!(
            matches!(opened.asset_statuses[&id], AssetStatus::Unreadable(_)),
            "expected Unreadable for {id:?}, got {:?}",
            opened.asset_statuses[&id]
        );
    }
    assert_eq!(opened.asset_statuses[&broken], AssetStatus::Missing);

    // Symlinked project file itself still opens and resolves assets inside its parent directory.
    let linked_dir = directory.path().join("linked");
    fs::create_dir_all(&linked_dir).unwrap();
    let linked_project = linked_dir.join("project.purloom");
    symlink(&project_path, &linked_project).unwrap();
    let opened_link = open_project(&linked_project).unwrap();
    assert!(matches!(
        opened_link.asset_statuses[&escape],
        AssetStatus::Unreadable(_)
    ));
}

#[cfg(unix)]
#[test]
fn opening_via_symlinked_folder_allows_internal_assets_and_blocks_escaping_symlinks() {
    use std::os::unix::fs::symlink;

    let directory = TestDirectory::new();
    let real_dir = directory.path().join("real_project");
    let outside_dir = directory.path().join("outside");
    fs::create_dir_all(real_dir.join("media")).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let matching_hash = "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85";
    fs::write(real_dir.join("media/ok.wav"), b"abc").unwrap();
    let outside_file = outside_dir.join("secret.wav");
    fs::write(&outside_file, b"abc").unwrap();
    symlink(&outside_file, real_dir.join("media/hop1.wav")).unwrap();
    symlink("hop1.wav", real_dir.join("media/chained_escape.wav")).unwrap();

    let mut project = Project::new();
    let ok = project
        .add_asset("media/ok.wav", matching_hash, 1, 48_000, 100)
        .unwrap();
    let chained = project
        .add_asset("media/chained_escape.wav", matching_hash, 1, 48_000, 100)
        .unwrap();
    project
        .save_atomic(real_dir.join("project.purloom"))
        .unwrap();

    let folder_alias = directory.path().join("folder_alias");
    symlink(&real_dir, &folder_alias).unwrap();

    let opened = open_project(&folder_alias.join("project.purloom")).unwrap();
    assert_eq!(opened.asset_statuses[&ok], AssetStatus::Ok);
    assert!(matches!(
        &opened.asset_statuses[&chained],
        AssetStatus::Unreadable(reason) if reason.contains("escapes project directory")
    ));
}

#[cfg(windows)]
#[test]
fn symlinks_escaping_the_project_directory_are_refused_as_unreadable_when_permitted() {
    use std::os::windows::fs::symlink_file;

    let directory = TestDirectory::new();
    let proj_dir = directory.path().join("proj");
    fs::create_dir_all(proj_dir.join("media")).unwrap();
    let outside = directory.path().join("secret.wav");
    fs::write(&outside, b"abc").unwrap();

    if symlink_file(&outside, proj_dir.join("media/escape.wav")).is_err() {
        return;
    }

    let mut project = Project::new();
    let escape = project
        .add_asset("media/escape.wav", "0".repeat(64), 1, 48_000, 100)
        .unwrap();
    let project_path = proj_dir.join("project.purloom");
    project.save_atomic(&project_path).unwrap();

    let opened = open_project(&project_path).unwrap();
    assert!(matches!(
        opened.asset_statuses[&escape],
        AssetStatus::Unreadable(_)
    ));
}
