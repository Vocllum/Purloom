mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::preferences::Preferences;
use window_rig::Window;

const INTERFACE: &str = "Some interface settings were not understood. Using defaults for them.";
const VOLUME: &str = "Preview volume setting is invalid. Using the default.";
const INVALID: &str = "Preferences are invalid. Using defaults.";
const NEWER: &str = "Preferences are from a newer version. Using defaults.";
const SHORTCUTS: &[u8] = br#"{"version":1,"bindings":[]}"#;

fn config(window: &Window) -> PathBuf {
    window.temp.join("config")
}

fn preferences_in(window: &Window) -> PathBuf {
    config(window).join("preferences.json")
}

fn place(window: &Window, source: &[u8]) -> PathBuf {
    fs::create_dir_all(config(window)).unwrap();
    fs::write(config(window).join("shortcuts.json"), SHORTCUTS).unwrap();
    let path = preferences_in(window);
    fs::write(&path, source).unwrap();
    path
}

fn start(window: &mut Window, path: &Path) {
    let (loaded, notices) = Preferences::load(path);
    window
        .wb()
        .set_preferences(Some(path.to_owned()), loaded, notices);
    window.frame(&[]);
}

fn directory_state(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, directory: &Path, state: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                state.insert(format!("{name}/"), Vec::new());
                walk(root, &path, state);
            } else {
                state.insert(name, fs::read(&path).unwrap());
            }
        }
    }

    let mut state = BTreeMap::new();
    walk(directory, directory, &mut state);
    state
}

fn volume_db(window: &mut Window) -> f32 {
    window.wb().studio().preview_volume().db()
}

fn idle(window: &mut Window, seconds: u32) {
    for _ in 0..seconds * 4 {
        window.poll();
        window.frame(&[]);
    }
}

#[test]
fn without_a_file_the_volume_is_the_default_nothing_is_said_and_nothing_is_created() {
    let mut window = Window::new("prefs-none");
    let path = preferences_in(&window);
    let before = directory_state(window.temp.path());
    start(&mut window, &path);
    assert_eq!(volume_db(&mut window), 0.0);
    assert!(!window.wb().studio().preview_volume().muted());
    assert_eq!(window.wb().status_message(), None);
    assert_eq!(window.wb().toast_count(), 0);

    idle(&mut window, 3);
    assert_eq!(directory_state(window.temp.path()), before);
    assert!(window.content.close_requested());
    assert_eq!(directory_state(window.temp.path()), before);
}

#[test]
fn a_saved_volume_is_applied_at_start_and_the_off_position_is_the_leftmost() {
    for (source, db, label) in [
        (
            r#"{"version":1,"preview_volume":{"db":-12.5,"off":false}}"#,
            -12.5,
            "-12.5 dB",
        ),
        (
            r#"{"version":1,"preview_volume":{"db":-48.0,"off":false}}"#,
            -48.0,
            "-48.0 dB",
        ),
        (
            r#"{"version":1,"preview_volume":{"db":0.0,"off":true}}"#,
            f32::NEG_INFINITY,
            "-inf dB",
        ),
    ] {
        let mut window = Window::new("prefs-volume-applied");
        let path = place(&window, source.as_bytes());
        let before = directory_state(window.temp.path());
        start(&mut window, &path);
        assert_eq!(volume_db(&mut window), db, "{source}");
        let volume = window.wb().studio().preview_volume();
        assert_eq!(volume.label(), label);
        assert!(!volume.muted());
        assert_eq!(window.wb().status_message(), None);
        assert_eq!(window.wb().toast_count(), 0);
        idle(&mut window, 2);
        assert_eq!(directory_state(window.temp.path()), before);
    }
}

#[test]
fn a_bad_or_newer_file_shows_one_notice_on_each_fresh_start_and_changes_nothing() {
    for (source, notice) in [
        (br#"{"version":1,"preview_volume":{"#.as_slice(), INVALID),
        (b"this is not JSON".as_slice(), INVALID),
        (br#"{"version":2,"preview_volume":[-12]}"#.as_slice(), NEWER),
    ] {
        for start_number in 0..2 {
            let mut window = Window::new("prefs-bad-start");
            let path = place(&window, source);
            let before = directory_state(window.temp.path());
            start(&mut window, &path);
            let message = window.wb().status_message();
            assert_eq!(message.as_deref(), Some(notice), "start {start_number}");
            assert_eq!(window.wb().toast_count(), 1);
            assert_eq!(volume_db(&mut window), 0.0);
            idle(&mut window, 1);
            assert_eq!(window.wb().toast_count(), 1);
            assert!(window.content.close_requested());
            assert_eq!(directory_state(window.temp.path()), before);
        }
    }
}

#[test]
fn a_bad_volume_gives_the_default_with_its_own_notice_and_leaves_the_file_alone() {
    let mut window = Window::new("prefs-bad-volume");
    let source = r#"{"version":1,"preview_volume":{"db":-99.0},"ui_locations":{"top_bar":{"pinned":["undo"]}}}"#;
    let path = place(&window, source.as_bytes());
    let before = directory_state(window.temp.path());
    start(&mut window, &path);
    assert_eq!(volume_db(&mut window), 0.0);
    assert_eq!(window.wb().status_message().as_deref(), Some(VOLUME));
    assert_eq!(window.wb().toast_count(), 1);
    idle(&mut window, 2);
    assert!(window.content.close_requested());
    assert_eq!(directory_state(window.temp.path()), before);
}

#[test]
fn interface_settings_that_are_not_understood_give_one_notice_and_the_file_is_kept() {
    let mut window = Window::new("prefs-interface-notice");
    let source = r#"{"version":1,"preview_volume":{"db":-6.0,"off":false},"ui_locations":{"top_bar":5,"piano_toolbar":{"hidden":[7]}}}"#;
    let path = place(&window, source.as_bytes());
    let before = directory_state(window.temp.path());
    start(&mut window, &path);
    assert_eq!(window.wb().status_message().as_deref(), Some(INTERFACE));
    assert_eq!(window.wb().toast_count(), 1);
    assert_eq!(volume_db(&mut window), -6.0);
    idle(&mut window, 2);
    assert_eq!(window.wb().toast_count(), 1);
    assert!(window.content.close_requested());
    assert_eq!(directory_state(window.temp.path()), before);

    let mut window = Window::new("prefs-interface-and-volume-notice");
    let source = r#"{"version":1,"preview_volume":[1],"ui_locations":{"top_bar":5}}"#;
    let path = place(&window, source.as_bytes());
    start(&mut window, &path);
    assert_eq!(window.wb().toast_count(), 2);
    assert_eq!(window.wb().status_message().as_deref(), Some(INTERFACE));
}
