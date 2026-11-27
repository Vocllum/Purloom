mod workbench_common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use purloom_app::preferences::{preferences_path, Preferences, PreviewVolumePreference};
use purloom_app::shortcut_path;
use serde_json::{json, Value};
use workbench_common::Scratch;

const VOLUME_FALLBACK: &str = "Preview volume setting is invalid. Using the default.";
const SAVE_FAILED: &str =
    "Could not save preferences. Check that the folder with your shortcuts file can be written to.";
const BACKUPS_FULL: &str = "Could not save preferences. There are too many old backup copies (preferences.json.bad) in the preferences folder. Delete some of them.";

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
fn unparsable_numbers_use_defaults_and_invalid_saves_preserve_the_previous_file() {
    let scratch = Scratch::new("preferences-range");
    let path = scratch.path().join("preferences.json");
    for number in ["-inf", "NaN"] {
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
        BACKUPS_FULL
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
    assert_eq!(preferences.save(&path).unwrap_err(), SAVE_FAILED);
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
        assert_eq!(result.unwrap_err(), SAVE_FAILED);
        assert_eq!(fs::read(&path).unwrap(), before.as_slice());
        assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
    }
}

const FUTURE: &str = r#"{"raw": [1e999, 123456789123456789123456789], "label": "a"}"#;
const LOCATIONS: &str = r#"{"top_bar":{"pinned":["save_project","no_such_command"],"layout":{"gap": 1.50}},"piano_toolbar":{"hidden":[],"order":[3, 2,1]},"future_panel":[null, 1e999]}"#;
const BAD_VOLUMES: [&str; 9] = [
    r#"{"db":-48.0000011,"off":false}"#,
    r#"{"db":0.0000011}"#,
    r#"{"db":1e999}"#,
    r#"{"db":"loud"}"#,
    r#"{"db":null,"off":true}"#,
    r#"{"db":-12.0,"off":null}"#,
    r#"{"off":"yes"}"#,
    r#"[-12.0]"#,
    r#"5"#,
];

fn partly_bad(volume: &str) -> String {
    format!(
        r#"{{"version":1,"future":{FUTURE},"preview_volume":{volume},"ui_locations":{LOCATIONS}}}"#
    )
}

fn assert_interface_settings_kept(after: &str) {
    assert!(after.contains(&format!(r#""future":{FUTURE}"#)), "{after}");
    for member in [
        r#""top_bar":{"pinned":["save_project","no_such_command"],"layout":{"gap": 1.50}}"#,
        r#""piano_toolbar":{"hidden":[],"order":[3, 2,1]}"#,
        r#""future_panel":[null, 1e999]"#,
    ] {
        assert!(after.contains(member), "{member} in {after}");
    }
}

fn directory_state(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_bad_preview_volume_gives_the_default_volume_and_one_notice_for_that_setting() {
    for volume in BAD_VOLUMES {
        let scratch = Scratch::new("preferences-bad-volume");
        let path = scratch.path().join("preferences.json");
        let source = partly_bad(volume);
        write_fixture(&path, source.as_bytes());
        let (preferences, notices) = Preferences::load(&path);
        assert_eq!(
            preferences.preview_volume,
            PreviewVolumePreference::Db(0.0),
            "{volume}"
        );
        assert_eq!(notices, [VOLUME_FALLBACK], "{volume}");
        assert_eq!(fs::read(&path).unwrap(), source.as_bytes(), "{volume}");
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
}

#[test]
fn a_bad_preview_volume_does_not_cost_the_other_settings_on_the_next_save() {
    for volume in BAD_VOLUMES {
        let scratch = Scratch::new("preferences-bad-volume-kept");
        let path = scratch.path().join("preferences.json");
        write_fixture(&path, partly_bad(volume).as_bytes());
        let (mut preferences, _) = Preferences::load(&path);
        preferences.preview_volume = PreviewVolumePreference::Db(-6.0);
        preferences.save(&path).unwrap();

        let after = fs::read_to_string(&path).unwrap();
        assert_interface_settings_kept(&after);
        assert!(
            after.contains(r#""preview_volume":{"db":-6.0,"off":false}"#),
            "{after}"
        );
        let (reloaded, notices) = Preferences::load(&path);
        assert_eq!(reloaded, preferences);
        assert!(notices.is_empty());
        reloaded.save(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    }
}

#[test]
fn a_save_after_a_partial_fallback_treats_the_file_as_valid_version_one() {
    for volume in BAD_VOLUMES {
        let scratch = Scratch::new("preferences-bad-volume-valid");
        let path = scratch.path().join("preferences.json");
        write_fixture(&path, partly_bad(volume).as_bytes());
        let (mut preferences, _) = Preferences::load(&path);
        for db in [-6.0, -9.0] {
            preferences.preview_volume = PreviewVolumePreference::Db(db);
            preferences.save(&path).unwrap();
            assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1, "{volume}");
        }
        assert!(!scratch.path().join("preferences.json.bad").exists());
        assert_eq!(Preferences::load(&path), (preferences, Vec::new()));
    }
}

#[test]
fn a_rejected_pending_volume_leaves_a_partially_valid_file_untouched() {
    for volume in BAD_VOLUMES {
        let scratch = Scratch::new("preferences-bad-volume-rejected");
        let path = scratch.path().join("preferences.json");
        let source = partly_bad(volume);
        write_fixture(&path, source.as_bytes());
        let (mut preferences, _) = Preferences::load(&path);
        for db in [-49.0, 1.0, f32::NEG_INFINITY, f32::INFINITY, f32::NAN] {
            preferences.preview_volume = PreviewVolumePreference::Db(db);
            assert_eq!(
                preferences.save(&path).unwrap_err(),
                "Could not save preferences. Preview volume must be between -48 and 0 dB."
            );
            assert_eq!(fs::read(&path).unwrap(), source.as_bytes(), "{volume}");
            assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
        }
    }
}

#[test]
fn a_bad_interface_member_costs_neither_the_volume_nor_the_other_member() {
    for (bad, good) in [
        (
            r#""top_bar":5"#,
            r#""piano_toolbar":{"hidden":["notes_tool_draw"]}"#,
        ),
        (
            r#""top_bar":{"pinned":"save"}"#,
            r#""piano_toolbar":{"hidden":[]}"#,
        ),
        (
            r#""piano_toolbar":[1]"#,
            r#""top_bar":{"pinned":["save_project"]}"#,
        ),
        (
            r#""piano_toolbar":{"hidden":[7]}"#,
            r#""top_bar":{"pinned":[]}"#,
        ),
    ] {
        let scratch = Scratch::new("preferences-bad-member");
        let path = scratch.path().join("preferences.json");
        let source = format!(
            r#"{{"version":1,"preview_volume":{{"db":-12.0,"off":false}},"ui_locations":{{{bad},{good}}}}}"#
        );
        write_fixture(&path, source.as_bytes());
        let (mut preferences, notices) = Preferences::load(&path);
        assert_eq!(
            preferences.preview_volume,
            PreviewVolumePreference::Db(-12.0)
        );
        assert!(notices.is_empty(), "{bad}");
        preferences.preview_volume = PreviewVolumePreference::Db(-3.0);
        preferences.save(&path).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.contains(bad), "{bad} in {after}");
        assert!(after.contains(good), "{good} in {after}");
        let document: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(
            document["preview_volume"],
            json!({"db": -3.0, "off": false})
        );
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
}

#[test]
fn fresh_starts_on_a_bad_or_newer_file_change_nothing_until_the_first_save() {
    for (source, notice) in [
        (
            b"{\"version\":1,\"preview_volume\":{".to_vec(),
            "Preferences are invalid. Using defaults.",
        ),
        (
            br#"{"version":2,"future":[1e999]}"#.to_vec(),
            "Preferences are from a newer version. Using defaults.",
        ),
    ] {
        let scratch = Scratch::new("preferences-fresh-starts");
        let directory = scratch.path();
        let path = directory.join("preferences.json");
        write_fixture(&path, &source);
        fs::write(directory.join("preferences.json.bad"), b"older damage").unwrap();
        fs::write(directory.join("preferences.json.bad.1"), b"older still").unwrap();
        let before = directory_state(directory);
        for _ in 0..2 {
            let (preferences, notices) = Preferences::load(&path);
            assert_eq!(preferences, Preferences::default());
            assert_eq!(notices, [notice]);
            assert_eq!(directory_state(directory), before);
        }

        let (mut preferences, _) = Preferences::load(&path);
        preferences.preview_volume = PreviewVolumePreference::Db(-4.0);
        preferences.save(&path).unwrap();
        let after = directory_state(directory);
        assert_eq!(after.len(), 4);
        assert_eq!(after["preferences.json.bad"], b"older damage");
        assert_eq!(after["preferences.json.bad.1"], b"older still");
        assert_eq!(after["preferences.json.bad.2"], source);
        assert_eq!(Preferences::load(&path), (preferences, Vec::new()));
        assert_eq!(directory_state(directory), after);
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_directory_without_a_file_returns_the_same_notice_and_leaves_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch::new("preferences-read-only-empty");
    let directory = scratch.path();
    fs::create_dir_all(directory).unwrap();
    let path = directory.join("preferences.json");
    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = fs::File::create(directory.join("probe"));
    let result = probe.is_err().then(|| Preferences::default().save(&path));
    fs::set_permissions(directory, permissions).unwrap();

    if let Some(result) = result {
        assert_eq!(result.unwrap_err(), SAVE_FAILED);
        assert_eq!(fs::read_dir(directory).unwrap().count(), 0);
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

fn locations_of(path: &Path) -> Value {
    let document: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    document["ui_locations"].clone()
}

#[test]
fn interface_members_round_trip_with_stable_bytes() {
    let scratch = Scratch::new("preferences-interface-round-trip");
    let path = scratch.path().join("preferences.json");
    let mut preferences = Preferences::default();
    assert_eq!(preferences.notes_tools_hidden(), Ok(Vec::new()));
    assert_eq!(preferences.top_bar_pins(), Ok(None));

    preferences.set_notes_tools_hidden(&ids(&["notes_tool_select"]));
    preferences.set_top_bar_pins(Some(&ids(&["save_project", "zoom_fit"])));
    preferences.save(&path).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(
        locations_of(&path),
        json!({
            "top_bar": {"pinned": ["save_project", "zoom_fit"]},
            "piano_toolbar": {"hidden": ["notes_tool_select"]}
        })
    );
    let (loaded, notices) = Preferences::load(&path);
    assert!(notices.is_empty());
    assert_eq!(loaded, preferences);
    assert_eq!(loaded.notes_tools_hidden(), Ok(ids(&["notes_tool_select"])));
    assert_eq!(
        loaded.top_bar_pins(),
        Ok(Some(ids(&["save_project", "zoom_fit"])))
    );
    loaded.save(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[test]
fn each_member_is_read_without_the_other_and_a_missing_one_means_the_default() {
    let scratch = Scratch::new("preferences-interface-missing");
    let path = scratch.path().join("preferences.json");
    for (source, hidden, pins) in [
        (r#"{"version":1}"#, Vec::new(), None),
        (r#"{"version":1,"ui_locations":{}}"#, Vec::new(), None),
        (
            r#"{"version":1,"ui_locations":{"piano_toolbar":{"hidden":["notes_tool_draw"]}}}"#,
            ids(&["notes_tool_draw"]),
            None,
        ),
        (
            r#"{"version":1,"ui_locations":{"top_bar":{"pinned":["undo"]}}}"#,
            Vec::new(),
            Some(ids(&["undo"])),
        ),
        (
            r#"{"version":1,"ui_locations":{"top_bar":{"layout":1},"piano_toolbar":{}}}"#,
            Vec::new(),
            None,
        ),
    ] {
        write_fixture(&path, source.as_bytes());
        let (preferences, notices) = Preferences::load(&path);
        assert!(notices.is_empty(), "{source}");
        assert_eq!(preferences.notes_tools_hidden(), Ok(hidden), "{source}");
        assert_eq!(preferences.top_bar_pins(), Ok(pins), "{source}");
    }
}

#[test]
fn a_member_of_the_wrong_type_is_an_error_for_that_member_only() {
    let scratch = Scratch::new("preferences-interface-wrong-type");
    let path = scratch.path().join("preferences.json");
    for bad in [
        "5",
        "null",
        "[]",
        r#""pinned""#,
        r#"{"pinned":"save"}"#,
        r#"{"pinned":null}"#,
        r#"{"pinned":["undo",1]}"#,
        r#"{"pinned":{"undo":true}}"#,
    ] {
        let source = format!(
            r#"{{"version":1,"preview_volume":{{"db":-9.0,"off":false}},"ui_locations":{{"top_bar":{bad},"piano_toolbar":{{"hidden":["notes_tool_erase"]}}}}}}"#
        );
        write_fixture(&path, source.as_bytes());
        let (preferences, notices) = Preferences::load(&path);
        assert!(notices.is_empty(), "{bad}");
        assert!(preferences.top_bar_pins().is_err(), "{bad}");
        assert_eq!(
            preferences.notes_tools_hidden(),
            Ok(ids(&["notes_tool_erase"]))
        );
        assert_eq!(
            preferences.preview_volume,
            PreviewVolumePreference::Db(-9.0)
        );
    }
    for bad in [
        "5",
        "[]",
        r#"{"hidden":"notes_tool_draw"}"#,
        r#"{"hidden":[null]}"#,
        r#"{"hidden":[["notes_tool_draw"]]}"#,
    ] {
        let source = format!(
            r#"{{"version":1,"preview_volume":{{"db":-9.0,"off":false}},"ui_locations":{{"piano_toolbar":{bad},"top_bar":{{"pinned":[]}}}}}}"#
        );
        write_fixture(&path, source.as_bytes());
        let (preferences, notices) = Preferences::load(&path);
        assert!(notices.is_empty(), "{bad}");
        assert!(preferences.notes_tools_hidden().is_err(), "{bad}");
        assert_eq!(preferences.top_bar_pins(), Ok(Some(Vec::new())));
        assert_eq!(
            preferences.preview_volume,
            PreviewVolumePreference::Db(-9.0)
        );
    }
}

#[test]
fn an_empty_hidden_list_deletes_the_key_and_an_empty_pin_list_differs_from_a_missing_one() {
    let scratch = Scratch::new("preferences-interface-empty");
    let path = scratch.path().join("preferences.json");
    let mut preferences = Preferences::default();
    preferences.set_notes_tools_hidden(&ids(&["notes_tool_draw"]));
    preferences.set_top_bar_pins(Some(&[]));
    preferences.save(&path).unwrap();
    assert_eq!(
        locations_of(&path),
        json!({"top_bar": {"pinned": []}, "piano_toolbar": {"hidden": ["notes_tool_draw"]}})
    );
    let (loaded, _) = Preferences::load(&path);
    assert_eq!(loaded.top_bar_pins(), Ok(Some(Vec::new())));
    assert_ne!(loaded.top_bar_pins(), Preferences::default().top_bar_pins());

    preferences.set_notes_tools_hidden(&[]);
    preferences.save(&path).unwrap();
    assert_eq!(locations_of(&path), json!({"top_bar": {"pinned": []}}));
    assert_eq!(preferences.notes_tools_hidden(), Ok(Vec::new()));

    preferences.set_top_bar_pins(None);
    preferences.save(&path).unwrap();
    assert_eq!(locations_of(&path), json!({}));
    assert_eq!(preferences.top_bar_pins(), Ok(None));
    assert_eq!(Preferences::load(&path), (preferences, Vec::new()));
}

#[test]
fn unknown_ids_and_unknown_keys_survive_edits_of_the_two_members() {
    let scratch = Scratch::new("preferences-interface-unknown");
    let path = scratch.path().join("preferences.json");
    let source = r#"{"version":1,"ui_locations":{"top_bar":{"pinned":["save_project","future_command"],"layout":{"gap": 1.50}},"piano_toolbar":{"hidden":["notes_tool_future"],"order":[3, 2,1]},"future_panel":[null, 1e999]}}"#;
    write_fixture(&path, source.as_bytes());
    let (mut preferences, notices) = Preferences::load(&path);
    assert!(notices.is_empty());
    assert_eq!(
        preferences.top_bar_pins(),
        Ok(Some(ids(&["save_project", "future_command"])))
    );
    assert_eq!(
        preferences.notes_tools_hidden(),
        Ok(ids(&["notes_tool_future"]))
    );

    preferences.set_top_bar_pins(Some(&ids(&["future_command", "save_project"])));
    preferences.set_notes_tools_hidden(&ids(&["notes_tool_future", "notes_tool_select"]));
    preferences.save(&path).unwrap();
    let after = fs::read_to_string(&path).unwrap();
    for kept in [
        r#""layout":{"gap": 1.50}"#,
        r#""order":[3, 2,1]"#,
        r#""future_panel":[null, 1e999]"#,
        r#""pinned":["future_command","save_project"]"#,
        r#""hidden":["notes_tool_future","notes_tool_select"]"#,
    ] {
        assert!(after.contains(kept), "{kept} in {after}");
    }

    preferences.set_top_bar_pins(None);
    preferences.set_notes_tools_hidden(&[]);
    preferences.save(&path).unwrap();
    let cleared = fs::read_to_string(&path).unwrap();
    assert!(cleared.contains(r#""top_bar":{"layout":{"gap": 1.50}}"#));
    assert!(cleared.contains(r#""piano_toolbar":{"order":[3, 2,1]}"#));
    assert!(cleared.contains(r#""future_panel":[null, 1e999]"#));
    assert!(!cleared.contains("pinned") && !cleared.contains("hidden"));
    let (reloaded, _) = Preferences::load(&path);
    assert_eq!(reloaded.top_bar_pins(), Ok(None));
    assert_eq!(reloaded.notes_tools_hidden(), Ok(Vec::new()));
}

#[test]
fn pins_are_deduplicated_on_read_keeping_the_first_occurrence() {
    let scratch = Scratch::new("preferences-interface-dedupe");
    let path = scratch.path().join("preferences.json");
    let source = r#"{"version":1,"ui_locations":{"top_bar":{"pinned":["a","b","a","c","b","a"]}}}"#;
    write_fixture(&path, source.as_bytes());
    let (preferences, _) = Preferences::load(&path);
    assert_eq!(preferences.top_bar_pins(), Ok(Some(ids(&["a", "b", "c"]))));
}

#[test]
fn the_first_edit_replaces_a_member_of_the_wrong_type_and_leaves_the_other_alone() {
    let scratch = Scratch::new("preferences-interface-replace");
    let path = scratch.path().join("preferences.json");
    let source = r#"{"version":1,"ui_locations":{"top_bar":5,"piano_toolbar":{"hidden":["notes_tool_draw"]}}}"#;
    write_fixture(&path, source.as_bytes());
    let (mut preferences, _) = Preferences::load(&path);
    assert!(preferences.top_bar_pins().is_err());

    preferences.set_top_bar_pins(Some(&ids(&["undo"])));
    assert_eq!(preferences.top_bar_pins(), Ok(Some(ids(&["undo"]))));
    preferences.save(&path).unwrap();
    assert_eq!(
        locations_of(&path),
        json!({"top_bar": {"pinned": ["undo"]}, "piano_toolbar": {"hidden": ["notes_tool_draw"]}})
    );

    write_fixture(&path, source.as_bytes());
    let (mut preferences, _) = Preferences::load(&path);
    preferences.set_top_bar_pins(None);
    assert_eq!(preferences.top_bar_pins(), Ok(None));
    preferences.save(&path).unwrap();
    assert_eq!(
        locations_of(&path),
        json!({"piano_toolbar": {"hidden": ["notes_tool_draw"]}})
    );
}

#[test]
fn ids_with_quotes_and_non_ascii_text_round_trip_and_the_size_limit_still_applies() {
    let scratch = Scratch::new("preferences-interface-text");
    let path = scratch.path().join("preferences.json");
    let odd = ids(&["quote\"slash\\", "tab\tnew\nline", "caf\u{e9} \u{1f3b9}"]);
    let mut preferences = Preferences::default();
    preferences.set_top_bar_pins(Some(&odd));
    preferences.save(&path).unwrap();
    assert_eq!(Preferences::load(&path).0.top_bar_pins(), Ok(Some(odd)));

    let before = fs::read(&path).unwrap();
    let long: Vec<String> = (0..6_000)
        .map(|index| format!("command_number_{index}"))
        .collect();
    preferences.set_notes_tools_hidden(&long);
    assert_eq!(
        preferences.save(&path).unwrap_err(),
        "Could not save preferences. The file exceeds 64 KiB."
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
}
