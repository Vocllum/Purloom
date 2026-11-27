mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use purloom_app::lifecycle::project_file;
use purloom_app::preferences::Preferences;
use purloom_app::studio::PreviewState;
use purloom_app::{AppAction, BackendEvent, Dialog, Keymap};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{AssetId, Project};
use purloom_gfx::{Color, Command as Draw, Mask, Point, Rect, Scene};
use purloom_ui::theme::{CONTROL_STANDARD, SPACE_2, TEXT_11, TEXT_SECONDARY};
use purloom_ui::views::{browser_preview_rect, browser_volume_rect};
use purloom_ui::{Event, Key, Modifiers, TextSystem};
use serde_json::{json, Value};
use window_rig::{primary, Window, SIZE, WATCHDOG};

const INTERFACE: &str = "Some interface settings were not understood. Using defaults for them.";
const VOLUME: &str = "Preview volume setting is invalid. Using the default.";
const INVALID: &str = "Preferences are invalid. Using defaults.";
const NEWER: &str = "Preferences are from a newer version. Using defaults.";
const SHORTCUTS: &[u8] = br#"{"version":1,"bindings":[]}"#;
#[cfg(unix)]
const SAVE_FAILED: &str =
    "Could not save preferences. Check that the folder with your shortcuts file can be written to.";
#[cfg(unix)]
const BACKUPS_FULL: &str = "Could not save preferences. There are too many old backup copies (preferences.json.bad) in the preferences folder. Delete some of them.";
const TONE: &str = "preferences-tone.wav";
const RATE: u32 = 48_000;
const AMPLITUDE: f32 = 0.25;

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

fn rebind(window: &mut Window) {
    let keymap = Keymap::new(vec![
        (AppAction::PreviewVolumeDown, vec!["Q".parse().unwrap()]),
        (AppAction::PreviewVolumeUp, vec!["W".parse().unwrap()]),
        (AppAction::ResetPreviewVolume, vec!["R".parse().unwrap()]),
        (AppAction::MutePreview, vec!["M".parse().unwrap()]),
    ])
    .unwrap();
    window.wb().set_keymap(keymap);
}

fn rest(window: &mut Window, seconds: f64) {
    window.now += seconds;
    window.content.poll(window.now);
}

fn muted(window: &mut Window) -> bool {
    window.wb().studio().preview_volume().muted()
}

fn document(path: &Path) -> Value {
    let bytes = fs::read(path)
        .unwrap_or_else(|error| panic!("{} was not written: {error}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

fn shortcuts_untouched(window: &Window) {
    assert_eq!(
        fs::read(config(window).join("shortcuts.json")).unwrap(),
        SHORTCUTS
    );
}

fn opened(tag: &str) -> Window {
    let mut window = Window::new(tag);
    rebind(&mut window);
    window.create_project("Prefs");
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    window.wait(20.0);
    assert_eq!(window.wb().toast_count(), 0);
    window
}

fn started(tag: &str, source: Option<&[u8]>) -> (Window, PathBuf) {
    let mut window = opened(tag);
    fs::create_dir_all(config(&window)).unwrap();
    fs::write(config(&window).join("shortcuts.json"), SHORTCUTS).unwrap();
    let path = preferences_in(&window);
    if let Some(source) = source {
        fs::write(&path, source).unwrap();
    }
    start(&mut window, &path);
    (window, path)
}

#[cfg(unix)]
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

#[cfg(not(unix))]
fn inode(path: &Path) -> u64 {
    fs::metadata(path).unwrap().len()
}

#[test]
fn a_volume_command_is_written_after_half_a_second_of_rest() {
    let (mut window, path) = started("prefs-command", None);
    let before = directory_state(&config(&window));
    assert_eq!(before.len(), 1);
    window.plain(Key::Q);
    assert_eq!(volume_db(&mut window), -1.0);
    assert_eq!(directory_state(&config(&window)), before);
    rest(&mut window, 0.2);
    rest(&mut window, 0.2);
    assert_eq!(directory_state(&config(&window)), before);

    rest(&mut window, 0.2);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -1.0, "off": false})
    );
    assert_eq!(directory_state(&config(&window)).len(), 2);
    let written = inode(&path);
    for _ in 0..10 {
        rest(&mut window, 0.2);
        window.frame(&[]);
    }
    assert_eq!(inode(&path), written);
    shortcuts_untouched(&window);
}

#[test]
fn an_idle_window_is_woken_when_the_half_second_is_over() {
    let (mut window, path) = started("prefs-wake", None);
    window.plain(Key::Q);
    let changed = window.now;
    let polled = window.content.poll(changed + 0.1);
    let wake = polled.wake_at.expect("a wake for the pending write");
    assert!((wake - (changed + 0.5)).abs() < 1.0e-9, "{wake}");
    assert!(!path.exists());

    let polled = window.content.poll(wake);
    assert!(path.exists());
    assert!(polled.wake_at.is_none_or(|next| next > wake + 1.0));
    let polled = window.content.poll(wake + 0.1);
    assert!(polled.wake_at.is_none_or(|next| next > wake + 1.0));
}

#[test]
fn changes_inside_the_half_second_are_one_write_of_the_latest_value() {
    let (mut window, path) = started("prefs-coalesce", None);
    for _ in 0..5 {
        window.plain(Key::Q);
        rest(&mut window, 0.3);
        assert!(!path.exists());
    }
    assert_eq!(volume_db(&mut window), -5.0);
    rest(&mut window, 0.3);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -5.0, "off": false})
    );
    let written = inode(&path);

    window.plain(Key::W);
    rest(&mut window, 0.3);
    window.plain(Key::Q);
    window.plain(Key::Q);
    rest(&mut window, 0.4);
    assert_eq!(document(&path)["preview_volume"]["db"], -5.0);
    assert_eq!(inode(&path), written);
    rest(&mut window, 0.2);
    assert_eq!(volume_db(&mut window), -6.0);
    assert_eq!(document(&path)["preview_volume"]["db"], -6.0);
    shortcuts_untouched(&window);
}

#[test]
fn a_finite_volume_survives_a_restart_and_mute_does_not() {
    let (mut window, path) = started("prefs-restart", None);
    for _ in 0..7 {
        window.plain(Key::Q);
    }
    window.plain(Key::M);
    assert!(muted(&mut window));
    rest(&mut window, 0.6);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -7.0, "off": false})
    );
    let written = inode(&path);
    window.plain(Key::M);
    window.plain(Key::M);
    rest(&mut window, 0.6);
    assert!(muted(&mut window));
    assert_eq!(inode(&path), written);
    assert!(window.content.close_requested());
    assert_eq!(inode(&path), written);

    let mut reopened = Window::new("prefs-restart-finite");
    start(&mut reopened, &path);
    assert_eq!(volume_db(&mut reopened), -7.0);
    assert_eq!(reopened.wb().studio().preview_volume().label(), "-7.0 dB");
    assert!(!muted(&mut reopened));
    assert_eq!(reopened.wb().status_message(), None);
    shortcuts_untouched(&window);
}

#[test]
fn the_off_position_survives_a_restart_as_the_leftmost_setting() {
    let (mut window, path) = started("prefs-restart-off-source", None);
    for _ in 0..49 {
        window.plain(Key::Q);
    }
    assert_eq!(volume_db(&mut window), f32::NEG_INFINITY);
    rest(&mut window, 0.6);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": 0.0, "off": true})
    );

    let mut off = Window::new("prefs-restart-off");
    start(&mut off, &path);
    assert_eq!(volume_db(&mut off), f32::NEG_INFINITY);
    assert_eq!(off.wb().studio().preview_volume().label(), "-inf dB");
    assert!(!muted(&mut off));
    assert_eq!(off.wb().status_message(), None);
    shortcuts_untouched(&window);
}

#[test]
fn muting_alone_writes_nothing() {
    let (mut window, path) = started("prefs-mute-only", None);
    let before = directory_state(&config(&window));
    window.plain(Key::M);
    assert!(muted(&mut window));
    rest(&mut window, 2.0);
    window.frame(&[]);
    rest(&mut window, 2.0);
    assert!(window.content.close_requested());
    assert_eq!(directory_state(&config(&window)), before);
    assert!(!path.exists());
}

#[test]
fn closing_writes_a_pending_volume_at_once_and_only_then() {
    let (mut window, path) = started("prefs-close", None);
    window.plain(Key::Q);
    window.plain(Key::Q);
    assert!(!path.exists());
    assert!(window.content.close_requested());
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -2.0, "off": false})
    );
    let written = inode(&path);
    assert!(window.content.close_requested());
    assert_eq!(inode(&path), written);

    let (mut quiet, quiet_path) = started("prefs-close-quiet", None);
    let before = directory_state(&config(&quiet));
    assert!(quiet.content.close_requested());
    assert_eq!(directory_state(&config(&quiet)), before);
    assert!(!quiet_path.exists());
}

#[test]
fn answering_the_save_question_on_close_still_writes_a_pending_volume() {
    let mut window = Window::new("prefs-close-question");
    rebind(&mut window);
    window.create_project("Dirty");
    window.import_three();
    assert!(window.wb().studio().is_dirty());
    fs::create_dir_all(config(&window)).unwrap();
    let path = preferences_in(&window);
    start(&mut window, &path);

    window.plain(Key::Q);
    let changed = window.now;
    assert!(!window.content.close_requested());
    assert_eq!(window.wb().dialog(), Dialog::Question);
    assert!(!path.exists());
    window.plain(Key::Enter);
    let deadline = Instant::now() + WATCHDOG;
    while !window.content.poll(window.now).exit {
        window.now += 1.0e-6;
        assert!(Instant::now() < deadline, "the window never asked to exit");
        thread::yield_now();
    }
    assert!(window.now - changed < 0.5, "{}", window.now - changed);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -1.0, "off": false})
    );
}

#[test]
fn a_window_without_a_preferences_path_never_writes() {
    let mut window = opened("prefs-no-path");
    let before = directory_state(window.temp.path());
    window.plain(Key::Q);
    window.plain(Key::Q);
    rest(&mut window, 2.0);
    window.frame(&[]);
    assert!(window.content.close_requested());
    assert_eq!(volume_db(&mut window), -2.0);
    assert_eq!(directory_state(window.temp.path()), before);
}

#[test]
fn a_bad_or_newer_file_is_archived_by_the_first_volume_save_and_not_announced_again() {
    for (source, notice) in [
        (br#"{"version":1,"preview_volume":{"#.as_slice(), INVALID),
        (br#"{"version":2,"future":[1e999]}"#.as_slice(), NEWER),
    ] {
        let mut window = opened("prefs-archive");
        let path = place(&window, source);
        fs::write(
            config(&window).join("preferences.json.bad"),
            b"older damage",
        )
        .unwrap();
        fs::write(
            config(&window).join("preferences.json.bad.1"),
            b"older still",
        )
        .unwrap();
        let before = directory_state(&config(&window));
        start(&mut window, &path);
        assert_eq!(window.wb().status_message().as_deref(), Some(notice));
        rest(&mut window, 2.0);
        assert_eq!(directory_state(&config(&window)), before);

        window.plain(Key::Q);
        rest(&mut window, 0.6);
        let after = directory_state(&config(&window));
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after["preferences.json.bad"], b"older damage");
        assert_eq!(after["preferences.json.bad.1"], b"older still");
        assert_eq!(after["preferences.json.bad.2"], source);
        assert_eq!(
            document(&path)["preview_volume"],
            json!({"db": -1.0, "off": false})
        );
        shortcuts_untouched(&window);

        let mut next = Window::new("prefs-archive-next");
        start(&mut next, &path);
        assert_eq!(next.wb().status_message(), None);
        assert_eq!(next.wb().toast_count(), 0);
        assert_eq!(volume_db(&mut next), -1.0);
        assert_eq!(directory_state(&config(&window)), after);
    }
}

#[test]
fn unknown_members_survive_a_volume_save() {
    let source = r#"{"version":1,"theme":{"accent": "a"},"preview_volume":{"db":-3.0,"off":false,"meter":[true, null]},"ui_locations":{"top_bar":{"pinned":["undo","future_command"],"layout":{"gap": 1.50}},"piano_toolbar":{"hidden":["notes_tool_draw"],"order":[3, 2,1]},"future_panel":[null, 1e999]}}"#;
    let (mut window, path) = started("prefs-unknown", Some(source.as_bytes()));
    assert_eq!(volume_db(&mut window), -3.0);
    window.plain(Key::Q);
    rest(&mut window, 0.6);
    let after = fs::read_to_string(&path).unwrap();
    for kept in [
        r#""theme":{"accent": "a"}"#,
        r#""meter":[true, null]"#,
        r#""top_bar":{"pinned":["undo","future_command"],"layout":{"gap": 1.50}}"#,
        r#""piano_toolbar":{"hidden":["notes_tool_draw"],"order":[3, 2,1]}"#,
        r#""future_panel":[null, 1e999]"#,
        r#""preview_volume":{"db":-4.0,"off":false,"meter":[true, null]}"#,
    ] {
        assert!(after.contains(kept), "{kept} in {after}");
    }
    let (loaded, notices) = Preferences::load(&path);
    assert!(notices.is_empty());
    assert_eq!(
        loaded.top_bar_pins(),
        Ok(Some(vec!["undo".to_owned(), "future_command".to_owned()]))
    );
    shortcuts_untouched(&window);
}

#[cfg(unix)]
fn lock(directory: &Path) -> Option<LockedDirectory> {
    use std::os::unix::fs::PermissionsExt;

    let before = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o555)).unwrap();
    let guard = LockedDirectory {
        directory: directory.to_owned(),
        before,
    };
    fs::File::create(directory.join("probe"))
        .is_err()
        .then_some(guard)
}

#[cfg(unix)]
struct LockedDirectory {
    directory: PathBuf,
    before: fs::Permissions,
}

#[cfg(unix)]
impl Drop for LockedDirectory {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.directory, self.before.clone());
    }
}

#[cfg(unix)]
#[test]
fn a_failed_save_says_what_to_check_once_and_the_next_change_tries_again() {
    let (mut window, path) = started("prefs-failure", None);
    let Some(locked) = lock(&config(&window)) else {
        return;
    };
    window.plain(Key::Q);
    rest(&mut window, 0.6);
    window.frame(&[]);
    assert_eq!(window.wb().status_message().as_deref(), Some(SAVE_FAILED));
    assert_eq!(window.wb().toast_count(), 1);
    assert!(!path.exists());

    for _ in 0..20 {
        rest(&mut window, 0.3);
        window.frame(&[]);
    }
    window.wait(20.0);
    assert_eq!(window.wb().toast_count(), 0);
    assert_eq!(window.wb().status_message(), None);

    window.plain(Key::Q);
    rest(&mut window, 0.6);
    window.frame(&[]);
    assert_eq!(window.wb().toast_count(), 0);
    assert_eq!(window.wb().status_message(), None);
    drop(locked);
    for _ in 0..10 {
        rest(&mut window, 0.3);
        window.frame(&[]);
    }
    assert!(!path.exists());

    window.plain(Key::Q);
    rest(&mut window, 0.6);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -3.0, "off": false})
    );
    assert_eq!(window.wb().toast_count(), 0);
    shortcuts_untouched(&window);

    let locked = lock(&config(&window)).unwrap();
    window.plain(Key::Q);
    rest(&mut window, 0.6);
    window.frame(&[]);
    assert_eq!(window.wb().status_message().as_deref(), Some(SAVE_FAILED));
    assert_eq!(window.wb().toast_count(), 1);
    assert_eq!(document(&path)["preview_volume"]["db"], -3.0);
    drop(locked);
    shortcuts_untouched(&window);
}

#[cfg(unix)]
#[test]
fn a_different_failure_is_announced_even_inside_a_streak() {
    let (mut window, path) = started("prefs-two-failures", None);
    let Some(locked) = lock(&config(&window)) else {
        return;
    };
    window.plain(Key::Q);
    rest(&mut window, 0.6);
    window.frame(&[]);
    assert_eq!(window.wb().status_message().as_deref(), Some(SAVE_FAILED));
    drop(locked);

    let newer = br#"{"version":2,"future":true}"#;
    fs::write(&path, newer).unwrap();
    let mut backups = vec![config(&window).join("preferences.json.bad")];
    backups
        .extend((1..10).map(|slot| config(&window).join(format!("preferences.json.bad.{slot}"))));
    for (index, backup) in backups.iter().enumerate() {
        fs::write(backup, format!("previous backup {index}")).unwrap();
    }
    window.wait(20.0);
    assert_eq!(window.wb().toast_count(), 0);
    let before = directory_state(&config(&window));

    window.plain(Key::Q);
    rest(&mut window, 0.6);
    window.frame(&[]);
    assert_eq!(window.wb().status_message().as_deref(), Some(BACKUPS_FULL));
    assert_eq!(window.wb().toast_count(), 1);
    assert_eq!(directory_state(&config(&window)), before);
    assert_eq!(fs::read(&path).unwrap(), newer.as_slice());

    window.wait(20.0);
    window.plain(Key::Q);
    rest(&mut window, 0.6);
    window.frame(&[]);
    assert_eq!(window.wb().status_message(), None);
    assert_eq!(window.wb().toast_count(), 0);
    assert_eq!(directory_state(&config(&window)), before);
    shortcuts_untouched(&window);
}

fn open_browser(window: &mut Window) {
    let layout = window.layout();
    let band = layout.pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn import_tone(window: &mut Window) {
    let path = window.temp.join(TONE);
    let samples = vec![AMPLITUDE; 96_000];
    let bytes = encode_wav(&samples, 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(&path, bytes).unwrap();
    window.frame(&[Event::FilesDropped(vec![path])]);
    window.settle();
    assert_eq!(window.wb().project().assets().len(), 1);
}

fn volume_project(tag: &str, source: Option<&[u8]>) -> (Window, PathBuf) {
    let mut window = Window::new(tag);
    rebind(&mut window);
    window.create_project("Volume");
    import_tone(&mut window);
    open_browser(&mut window);
    window.audio_ready();
    fs::create_dir_all(config(&window)).unwrap();
    fs::write(config(&window).join("shortcuts.json"), SHORTCUTS).unwrap();
    let path = preferences_in(&window);
    if let Some(source) = source {
        fs::write(&path, source).unwrap();
    }
    start(&mut window, &path);
    (window, path)
}

fn volume_area(window: &mut Window) -> Rect {
    browser_volume_rect(window.layout().browser)
}

fn slider_point(area: Rect) -> Point {
    Point::new(area.x + CONTROL_STANDARD + SPACE_2 + 70.0, area.center().y)
}

fn draw_scene(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn glyphs(scene: &Scene, area: Rect, ink: Color) -> Vec<&Mask> {
    let mut clips = vec![area];
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Draw::PushClip(rect) => {
                let clip = clips.last().unwrap().intersect(*rect);
                clips.push(clip);
                None
            }
            Draw::PopClip => {
                clips.pop();
                None
            }
            Draw::Mask { x, y, mask, color }
                if *color == ink
                    && clips
                        .last()
                        .unwrap()
                        .contains(Point::new(*x as f32, *y as f32)) =>
            {
                Some(mask.as_ref())
            }
            _ => None,
        })
        .collect()
}

fn assert_readout(window: &mut Window, text: &str) {
    let area = volume_area(window);
    let value = Rect::new(area.right() - 56.0, area.y, 56.0, area.height);
    let scene = draw_scene(window, &[]);
    let mut system = TextSystem::bundled();
    let layout = system.layout(text, TEXT_11.mono(), None);
    let mut expected = Scene::new(400, 40, Color::rgb(0, 0, 0));
    system.draw(&mut expected, &layout, Point::new(0.0, 0.0), TEXT_SECONDARY);
    let expected = glyphs(
        &expected,
        Rect::new(-100.0, -100.0, 500.0, 140.0),
        TEXT_SECONDARY,
    );
    assert!(!expected.is_empty());
    assert!(
        glyphs(&scene, value, TEXT_SECONDARY) == expected,
        "expected {text:?}"
    );
}

fn start_tone(window: &mut Window) {
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == TONE)
        .expect("the tone row");
    let browser = window.layout().browser;
    let button = browser_preview_rect(browser, index, 0.0).center();
    let assets = window.wb().project().assets();
    let asset: AssetId = assets
        .values()
        .find(|asset| asset.rel_path.ends_with(TONE))
        .map(|asset| asset.id)
        .expect("an imported asset");
    window.click(button);
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().preview() != Some((asset, PreviewState::Playing)) {
        assert!(Instant::now() < deadline, "the tone never started");
        window.poll();
        window.frame(&[]);
        thread::yield_now();
    }
}

#[test]
fn dragging_the_slider_writes_once_after_the_drag_and_the_file_matches_the_readout() {
    let (mut window, path) = volume_project("prefs-drag", None);
    let area = volume_area(&mut window);
    let slider = slider_point(area);
    window.frame(&[Event::PointerMoved(slider)]);
    window.frame(&[Event::PointerPressed {
        at: slider,
        modifiers: Modifiers::default(),
    }]);
    for step in 1..=40 {
        let at = Point::new(slider.x - step as f32 * 1.5, slider.y);
        window.frame(&[Event::PointerMoved(at)]);
        window.poll();
        assert!(!path.exists(), "written during the drag at step {step}");
    }
    let end = Point::new(slider.x - 60.0, slider.y);
    window.frame(&[Event::PointerReleased { at: end }]);
    window.frame(&[]);
    let dragged = volume_db(&mut window);
    assert!(dragged < -8.0, "{dragged}");
    rest(&mut window, 0.3);
    assert!(!path.exists());

    rest(&mut window, 0.3);
    let saved = document(&path);
    assert_eq!(saved["preview_volume"]["off"], false);
    assert_eq!(
        saved["preview_volume"]["db"].as_f64().unwrap() as f32,
        dragged
    );
    assert_readout(&mut window, &format!("{dragged:+.1} dB"));
    let written = inode(&path);
    for _ in 0..10 {
        rest(&mut window, 0.2);
        window.frame(&[]);
    }
    assert_eq!(inode(&path), written);
    shortcuts_untouched(&window);
}

#[test]
fn a_restored_volume_reaches_the_output_and_survives_a_device_change() {
    let source = br#"{"version":1,"preview_volume":{"db":-12.0,"off":false}}"#;
    let (mut window, _) = volume_project("prefs-device", Some(source));
    let device = window.devices.last().unwrap();
    assert_eq!(volume_db(&mut window), -12.0);
    assert_readout(&mut window, "-12.0 dB");
    start_tone(&mut window);
    let level = AMPLITUDE * 10.0_f32.powf(-12.0 / 20.0);
    device.render(512);
    assert_eq!(device.render(512)[2 * 511], level);

    device.sim.emit(BackendEvent::Rebuild);
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().preview().is_some() {
        assert!(Instant::now() < deadline, "the old preview never ended");
        window.poll();
        window.frame(&[]);
        thread::yield_now();
    }
    device.advance(1_000_000_000);
    while device.sim.opens().len() < 2 {
        assert!(Instant::now() < deadline, "the output never reopened");
        window.poll();
        window.frame(&[]);
        thread::yield_now();
    }
    window.audio_ready();
    assert_eq!(volume_db(&mut window), -12.0);
    start_tone(&mut window);
    device.render(512);
    assert_eq!(device.render(512)[2 * 511], level);
    assert_readout(&mut window, "-12.0 dB");
}

fn export_bytes(window: &mut Window, name: &str) -> Vec<u8> {
    let output = window.temp.join(name);
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    window.text(&output.to_string_lossy());
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    window.plain(Key::Enter);
    fs::read(output).unwrap()
}

struct Quiet {
    project: Project,
    undo: usize,
    dirty: bool,
    edits: u64,
}

impl Quiet {
    fn of(window: &mut Window) -> Self {
        let studio = window.wb().studio();
        Self {
            project: studio.project().snapshot(),
            undo: studio.history().undo_len(),
            dirty: studio.is_dirty(),
            edits: studio.edits(),
        }
    }

    fn assert_unchanged(&self, window: &mut Window) {
        let studio = window.wb().studio();
        assert_eq!(&self.project, studio.project());
        assert_eq!(self.undo, studio.history().undo_len());
        assert_eq!(self.dirty, studio.is_dirty());
        assert_eq!(self.edits, studio.edits());
    }
}

#[test]
fn saving_the_volume_leaves_the_project_its_history_and_the_export_alone() {
    let (mut window, path) = volume_project("prefs-quiet", None);
    window.key(Key::S, primary());
    window.settle();
    let file = project_file(window.wb().folder());
    let saved = fs::read(&file).unwrap();
    assert!(!window.wb().studio().is_dirty());
    let original = Quiet::of(&mut window);
    let redo = window.wb().history().redo_len();
    let mix = export_bytes(&mut window, "baseline.wav");

    window.plain(Key::Q);
    window.plain(Key::Q);
    window.plain(Key::M);
    rest(&mut window, 0.6);
    assert_eq!(
        document(&path)["preview_volume"],
        json!({"db": -2.0, "off": false})
    );
    original.assert_unchanged(&mut window);
    assert_eq!(window.wb().history().redo_len(), redo);
    assert_eq!(fs::read(&file).unwrap(), saved);
    window.plain(Key::M);
    assert_eq!(export_bytes(&mut window, "after.wav"), mix);
    original.assert_unchanged(&mut window);
    shortcuts_untouched(&window);
}
