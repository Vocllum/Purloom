mod workbench_common;

use std::fs;
use std::path::Path;

use purloom_app::preferences::{preferences_path, Preferences, PreviewVolumePreference};
use purloom_app::shortcut_path;
use serde_json::{json, Value};
use workbench_common::Scratch;

fn write_fixture(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

#[test]
fn missing_file_uses_unity_without_creating_anything() {
    let scratch = Scratch::new("preferences-missing");
    let path = scratch.path().join("preferences.json");
    let (preferences, notices) = Preferences::load(&path);
    assert_eq!(preferences, Preferences::default());
    assert_eq!(preferences.preview_volume, PreviewVolumePreference::Db(0.0));
    assert!(notices.is_empty());
    assert!(!scratch.path().exists());
    assert_eq!(
        preferences_path(),
        shortcut_path().map(|path| path.with_file_name("preferences.json"))
    );
}

#[test]
fn finite_and_off_values_round_trip_with_stable_bytes() {
    let scratch = Scratch::new("preferences-round-trip");
    let path = scratch.path().join("config/preferences.json");
    let mut preferences = Preferences::default();
    for (volume, expected) in [
        (
            PreviewVolumePreference::Db(0.0),
            json!({"db": 0.0, "off": false}),
        ),
        (
            PreviewVolumePreference::Db(-12.48),
            json!({"db": -12.48, "off": false}),
        ),
        (
            PreviewVolumePreference::Db(-48.0),
            json!({"db": -48.0, "off": false}),
        ),
        (
            PreviewVolumePreference::Off,
            json!({"db": 0.0, "off": true}),
        ),
    ] {
        preferences.preview_volume = volume;
        preferences.save(&path).unwrap();
        let before = fs::read(&path).unwrap();
        let document: Value = serde_json::from_slice(&before).unwrap();
        assert_eq!(document["version"], 1);
        assert_eq!(document["preview_volume"], expected);
        assert_eq!(document["ui_locations"], json!({}));
        let (loaded, notices) = Preferences::load(&path);
        assert_eq!(loaded, preferences);
        assert!(notices.is_empty());
        loaded.save(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn volume_edits_keep_unknown_settings_and_leave_shortcuts_alone() {
    let scratch = Scratch::new("preferences-unknown");
    let path = scratch.path().join("preferences.json");
    let shortcuts = scratch.path().join("shortcuts.json");
    let shortcut_bytes = br#"{"version":1,"bindings":[]}"#;
    let source = br#"{
        "version": 1,
        "theme": {"accent": "\u0061", "contrast": 1.234567890123456789},
        "preview_volume": {"db": -15.0, "off": false, "meter": [true, null]},
        "ui_locations": {"piano_toolbar": {"visible": ["notes_tool_draw"]}}
    }"#;
    write_fixture(&path, source);
    fs::write(&shortcuts, shortcut_bytes).unwrap();
    let (mut preferences, notices) = Preferences::load(&path);
    assert!(notices.is_empty());
    preferences.preview_volume = PreviewVolumePreference::Db(-7.0);
    preferences.save(&path).unwrap();

    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains(r#""theme":{"accent": "\u0061", "contrast": 1.234567890123456789}"#));
    assert!(after.contains(r#""meter":[true, null]"#));
    assert!(after.contains(r#""piano_toolbar":{"visible": ["notes_tool_draw"]}"#));
    assert_eq!(Preferences::load(&path), (preferences, Vec::new()));
    assert_eq!(fs::read(&shortcuts).unwrap(), shortcut_bytes.as_slice());
}

#[test]
fn invalid_numbers_use_defaults_and_invalid_saves_preserve_the_previous_file() {
    let scratch = Scratch::new("preferences-range");
    let path = scratch.path().join("preferences.json");
    for number in ["-48.0000011", "0.0000011", "1e999", "-inf", "NaN"] {
        let input = format!(r#"{{"version":1,"preview_volume":{{"db":{number},"off":false}}}}"#);
        write_fixture(&path, input.as_bytes());
        let (preferences, notices) = Preferences::load(&path);
        assert_eq!(preferences, Preferences::default());
        assert_eq!(notices, ["Preferences are invalid. Using defaults."]);
        assert_eq!(fs::read(&path).unwrap(), input.as_bytes());
    }

    let before = br#"{"version":1}"#;
    fs::write(&path, before).unwrap();
    let mut preferences = Preferences::default();
    for db in [-49.0, 1.0, f32::NEG_INFINITY, f32::INFINITY, f32::NAN] {
        preferences.preview_volume = PreviewVolumePreference::Db(db);
        assert_eq!(
            preferences.save(&path).unwrap_err(),
            "Could not save preferences. Preview volume must be between -48 and 0 dB."
        );
        assert_eq!(fs::read(&path).unwrap(), before.as_slice());
    }
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[test]
fn the_size_limit_applies_to_input_and_output() {
    let scratch = Scratch::new("preferences-size-limit");
    let path = scratch.path().join("preferences.json");
    let empty = r#"{"version":1,"payload":""}"#;
    let payload = "X".repeat(64 * 1024 - empty.len());
    let at_limit = format!(r#"{{"version":1,"payload":"{payload}"}}"#);
    write_fixture(&path, at_limit.as_bytes());
    let (preferences, notices) = Preferences::load(&path);
    assert!(notices.is_empty());
    assert_eq!(
        preferences.save(&path).unwrap_err(),
        "Could not save preferences. The file exceeds 64 KiB."
    );
    assert_eq!(fs::read(&path).unwrap(), at_limit.as_bytes());
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[test]
fn first_save_archives_corrupt_and_newer_files_once() {
    let mut oversized = br#"{"version":1}"#.to_vec();
    oversized.resize(64 * 1024 + 1, b' ');
    assert!(serde_json::from_slice::<Value>(&oversized).is_ok());
    for (source, notice) in [
        (
            b"this is not JSON".to_vec(),
            "Preferences are invalid. Using defaults.",
        ),
        (
            br#"{"version":1,"preview_volume":{ "#.to_vec(),
            "Preferences are invalid. Using defaults.",
        ),
        (oversized, "Preferences are invalid. Using defaults."),
        (
            br#"{"version":2,"preview_volume":[-12]}"#.to_vec(),
            "Preferences are from a newer version. Using defaults.",
        ),
    ] {
        let scratch = Scratch::new("preferences-recovery");
        let path = scratch.path().join("preferences.json");
        let backup = scratch.path().join("preferences.json.bad");
        write_fixture(&path, &source);
        let (mut preferences, notices) = Preferences::load(&path);
        assert_eq!(preferences, Preferences::default());
        assert_eq!(notices, [notice]);
        assert_eq!(fs::read(&path).unwrap(), source);
        assert!(!backup.exists());

        for db in [-4.0, -8.0] {
            preferences.preview_volume = PreviewVolumePreference::Db(db);
            preferences.save(&path).unwrap();
            assert_eq!(fs::read(&backup).unwrap(), source);
            assert_eq!(Preferences::load(&path), (preferences.clone(), Vec::new()));
        }
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 2);
    }
}

#[test]
fn identical_backups_are_reused_and_distinct_originals_get_the_next_slot() {
    let scratch = Scratch::new("preferences-backup-collision");
    let path = scratch.path().join("preferences.json");
    let backup = scratch.path().join("preferences.json.bad");
    let next_backup = scratch.path().join("preferences.json.bad.1");
    let previous_backup = b"broken";
    let distinct = b"damage";
    write_fixture(&backup, previous_backup);
    let preferences = Preferences::default();
    fs::write(&path, previous_backup).unwrap();
    preferences.save(&path).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), previous_backup.as_slice());
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 2);

    for _ in 0..2 {
        fs::write(&path, distinct).unwrap();
        preferences.save(&path).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), previous_backup.as_slice());
        assert_eq!(fs::read(&next_backup).unwrap(), distinct.as_slice());
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 3);
    }
    assert_eq!(Preferences::load(&path), (preferences, Vec::new()));
}

#[test]
fn ten_occupied_backup_slots_leave_the_original_in_place() {
    let scratch = Scratch::new("preferences-backups-full");
    let path = scratch.path().join("preferences.json");
    let source = br#"{"version":2,"future":true}"#;
    write_fixture(&path, source);
    let backups: Vec<_> = std::iter::once(scratch.path().join("preferences.json.bad"))
        .chain((1..10).map(|slot| scratch.path().join(format!("preferences.json.bad.{slot}"))))
        .collect();
    for (index, backup) in backups.iter().enumerate() {
        fs::write(backup, format!("previous backup {index}")).unwrap();
    }

    assert_eq!(
        Preferences::default().save(&path).unwrap_err(),
        "Could not save preferences. All ten backup names are in use."
    );
    assert_eq!(fs::read(&path).unwrap(), source.as_slice());
    for (index, backup) in backups.iter().enumerate() {
        assert_eq!(
            fs::read_to_string(backup).unwrap(),
            format!("previous backup {index}")
        );
    }
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 11);
}

#[test]
fn an_unreadable_target_returns_notices_and_is_left_in_place() {
    let scratch = Scratch::new("preferences-unreadable");
    let path = scratch.path().join("preferences.json");
    fs::create_dir_all(&path).unwrap();
    let (preferences, notices) = Preferences::load(&path);
    assert_eq!(preferences, Preferences::default());
    assert_eq!(notices, ["Could not read preferences. Using defaults."]);
    assert_eq!(
        preferences.save(&path).unwrap_err(),
        "Could not save preferences."
    );
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn unix_saves_use_private_defaults_and_preserve_existing_permissions() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const CHILD: &str = "PURLOOM_TEST_PREFERENCES_UMASK_022";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new("sh")
            .args([
                "-c",
                "umask 022 && exec \"$1\" --exact \"$2\"",
                "preferences-test",
            ])
            .arg(std::env::current_exe().unwrap())
            .arg("unix_saves_use_private_defaults_and_preserve_existing_permissions")
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed; 0 failed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let scratch = Scratch::new("preferences-mode");
    let path = scratch.path().join("preferences.json");
    let mut preferences = Preferences::default();
    let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    preferences.save(&path).unwrap();
    assert_eq!(mode(), 0o600);
    for (expected, db) in [(0o600, -12.0), (0o640, -24.0)] {
        fs::set_permissions(&path, fs::Permissions::from_mode(expected)).unwrap();
        preferences.preview_volume = PreviewVolumePreference::Db(db);
        preferences.save(&path).unwrap();
        assert_eq!(mode(), expected);
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_directory_leaves_the_previous_preferences_untouched() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch::new("preferences-read-only");
    let directory = scratch.path();
    let path = directory.join("preferences.json");
    let before = br#"{"version":1,"preview_volume":{"db":-9.0,"off":false}}"#;
    write_fixture(&path, before);
    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = fs::File::create(directory.join("probe"));
    let result = probe.is_err().then(|| Preferences::default().save(&path));
    fs::set_permissions(directory, permissions).unwrap();

    if let Some(result) = result {
        assert_eq!(
            probe.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(result.unwrap_err(), "Could not save preferences.");
        assert_eq!(fs::read(&path).unwrap(), before.as_slice());
        assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
    }
}
