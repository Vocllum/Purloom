#[path = "../../purloom-ui/tests/ask_rig/mod.rs"]
mod ask_rig;
mod export_job_common;
mod lifecycle_support;
mod playback_sim;
mod record_rig;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::Path;
use std::thread;
use std::time::Instant;

use ask_rig::{solid, tap, text_at, visible_masks};
use export_job_common::Probe;
use lifecycle_support::Temp;
use purloom_app::studio::{RecordingActivity, Services, Studio};
use purloom_app::{
    write_sample_project, ActionId, ActionRegistry, ActionTrigger, AppAction as A, Content, Dialog,
    Workbench,
};
use purloom_core::{Command, EdgeFadeMode, EdgeFades};
use purloom_gfx::{Color, Point, Scene};
use purloom_ui::theme::{
    ACCENT_RECORD, MODAL_SCRIM, TEXT_11, TEXT_12, TEXT_13, TEXT_15, TEXT_DISABLED, TEXT_MUTED,
    TEXT_ON_PRIMARY, TEXT_PRIMARY, TEXT_SECONDARY,
};
use purloom_ui::{Event, Key, Modifiers, TextStyle, TextSystem, Ui, WidgetId};
use record_rig::Rig;
use studio_e2e_support::device::{Devices, MS};
use window_rig::{path_in, primary, shifted, Window, SIZE, WATCHDOG};

const V1_FULL: &str = include_str!("../../purloom-core/tests/golden/v1_full.purloom");
const NEW_DEFAULT: EdgeFades = EdgeFades {
    length_us: 2_000,
    mode: EdgeFadeMode::OnDemand,
};
const THREE_MS: EdgeFades = EdgeFades {
    length_us: 3_000,
    mode: EdgeFadeMode::OnDemand,
};
const SETTINGS_ROW: f32 = 213.0;
const QUERY: WidgetId = WidgetId::new("shell.command_bar").child(3);
const TEMPO: WidgetId = WidgetId::new("shell.transport").child(6);
const LENGTH: WidgetId = WidgetId::new("workbench.project-settings").child(32);
const NARROWEST: (u32, u32) = (640, 400);
const PROBLEM_COLUMN: f32 = 424.0;
const NOT_A_NUMBER: &str = "Enter a number of milliseconds.";
const OUT_OF_RANGE: &str = "Fade length needs 0 to 50 ms.";
const LEGACY_RULE: &str = "This project uses the original fade: 4.0 ms on every edge.";
const STALE_VALUE: &str = "Not applied: settings changed elsewhere. Close and reopen.";
const NO_PROJECT: &str = "Open a project before changing project settings.";
const BUSY: &str = "Another project operation is in progress.";
const RECORDING: &str = "Stop recording to use this command.";
const CHANGED: &str = "Fade settings changed.";
const FADES_OFF: &str = "Clip edge fades are off.";
const DRAG_REFUSED: &str = "Could not change the fade settings. finish the drag before editing";

fn project(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Settings");
    window
}

fn with_audio(tag: &str) -> Window {
    let mut window = project(tag);
    window.import_three();
    window.audio_ready();
    window
}

fn bind(window: &mut Window) {
    let chord: ActionTrigger = "Primary+Comma".parse().unwrap();
    window
        .wb()
        .set_shortcut_overrides(vec![
            (ActionId::builtin("project_settings"), vec![chord]),
            (ActionId::builtin("open_preferences"), vec![]),
        ])
        .unwrap();
}

fn fades(window: &mut Window) -> EdgeFades {
    window.wb().project().edge_fades()
}

fn steps(window: &mut Window) -> usize {
    window.wb().history().undo_len()
}

fn dirty(window: &mut Window) -> bool {
    window.wb().studio().is_dirty()
}

fn dialog(window: &mut Window) -> Dialog {
    window.wb().dialog()
}

fn note(window: &mut Window) -> Option<String> {
    window.wb().status_message()
}

fn press(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn draw(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn draw_in(window: &mut Window, size: (u32, u32), events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, size, window.scale, window.now, events)
}

fn keep_scene(window: &mut Window, size: (u32, u32), name: &str) {
    let dir = std::env::temp_dir().join("purloom-j42-scenes");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{name}.png")), window.picture(size, 1.0)).unwrap();
}

fn shows(scene: &Scene, text: &str, style: TextStyle, color: Color) -> Option<Point> {
    text_at(scene, &mut TextSystem::bundled(), text, style, color, None)
}

fn problem(scene: &Scene, text: &str) -> bool {
    shows(scene, text, TEXT_12, ACCENT_RECORD).is_some()
}

fn accent_runs(scene: &Scene) -> usize {
    visible_masks(scene, ACCENT_RECORD).len()
}

fn open_from_menu(window: &mut Window) {
    window.menu_item(24.0, SETTINGS_ROW);
    assert_eq!(dialog(window), Dialog::ProjectSettings);
}

fn open_from_bar(window: &mut Window, query: &str) {
    search(window, query);
    window.plain(Key::Enter);
    assert_eq!(dialog(window), Dialog::ProjectSettings);
}

fn search(window: &mut Window, query: &str) {
    window.key(Key::K, primary());
    assert_eq!(window.ui.focused(), Some(QUERY));
    window.text(query);
}

fn close_panel(window: &mut Window) {
    window.plain(Key::Escape);
    assert_eq!(dialog(window), Dialog::None);
}

fn enter(window: &mut Window) {
    window.plain(Key::Enter);
}

fn click_label(window: &mut Window, text: &str, style: TextStyle, color: Color) {
    let scene = draw(window, &[]);
    let at = shows(&scene, text, style, color).unwrap_or_else(|| panic!("no {text:?}"));
    window.click(Point::new(at.x + 6.0, at.y + 5.0));
}

fn apply_is_enabled(window: &mut Window) -> bool {
    let scene = draw(window, &[]);
    let on = shows(&scene, "Apply", TEXT_12.medium(), TEXT_ON_PRIMARY).is_some();
    let off = shows(&scene, "Apply", TEXT_12.medium(), TEXT_DISABLED).is_some();
    assert!(on != off, "Apply is drawn once, enabled or grey");
    on
}

fn field_point(window: &mut Window, shown: &str) -> Point {
    let scene = draw(window, &[]);
    let at = shows(&scene, shown, TEXT_13, TEXT_PRIMARY)
        .unwrap_or_else(|| panic!("the length shows no {shown:?}"));
    Point::new(at.x + 6.0, at.y + 5.0)
}

fn wheel(window: &mut Window, over: Point, dy: f32, shift: bool) {
    let modifiers = Modifiers {
        shift,
        ..Modifiers::default()
    };
    window.frame(&[Event::Wheel {
        at: over,
        dx: 0.0,
        dy,
        modifiers,
    }]);
    window.frame(&[]);
}

fn reopen(folder: &Path, tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.wb().set_start_directory(folder.to_path_buf());
    window.key(Key::O, primary());
    assert_eq!(dialog(&mut window), Dialog::Chooser);
    window.plain(Key::Enter);
    window.settle();
    assert!(window.wb().studio().is_open());
    window.audio_ready();
    window
}

fn save(window: &mut Window) {
    window.key(Key::S, primary());
    window.settle();
    assert!(!dirty(window));
}

fn export_named(window: &mut Window, name: &str) -> Vec<u8> {
    let path = path_in(window, name);
    window.menu_item(24.0, 156.0);
    assert_eq!(dialog(window), Dialog::Export);
    window.text(&path.to_string_lossy());
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    window.plain(Key::Enter);
    assert_eq!(dialog(window), Dialog::None);
    fs::read(&path).unwrap()
}

#[test]
fn the_file_menu_row_opens_the_panel_on_the_open_value_and_typing_replaces_the_selected_length() {
    let mut window = project("settings-file-row");
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    window.menu_item(24.0, SETTINGS_ROW);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(window.ui.focused(), Some(LENGTH));
    let scene = draw(&mut window, &[]);
    assert_eq!(solid(&scene, MODAL_SCRIM).len(), 1);
    assert!(shows(&scene, "Project Settings", TEXT_15.medium(), TEXT_PRIMARY).is_some());
    assert!(shows(&scene, "2.0", TEXT_13, TEXT_PRIMARY).is_some());
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_none());
    assert!(!apply_is_enabled(&mut window));
    assert_eq!((steps(&mut window), dirty(&mut window)), (0, false));

    window.text("3");
    assert!(apply_is_enabled(&mut window));
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!((steps(&mut window), dirty(&mut window)), (1, true));
    assert_eq!(note(&mut window).as_deref(), Some(CHANGED));
    assert_eq!(window.ui.focused(), None);

    window.key(Key::Z, primary());
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    window.key(Key::Z, shifted());
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);
}

#[test]
fn the_command_bar_opens_the_panel_with_the_length_focused_and_the_next_enter_applies() {
    let mut window = project("settings-bar");
    open_from_bar(&mut window, "project settings");
    assert_eq!(window.ui.focused(), Some(LENGTH));
    assert_eq!((steps(&mut window), dirty(&mut window)), (0, false));
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "Project Settings", TEXT_15.medium(), TEXT_PRIMARY).is_some());
    assert_ne!(window.ui.focused(), Some(QUERY));

    window.text("3");
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);
}

#[test]
fn fade_fades_and_edge_fade_find_the_same_command_the_bar_runs_and_the_panel_closes_cleanly() {
    let mut window = project("settings-aliases");
    for query in ["fade", "fades", "edge fade"] {
        search(&mut window, query);
        let scene = draw(&mut window, &[]);
        assert!(
            shows(&scene, "Project Settings\u{2026}", TEXT_12, TEXT_PRIMARY).is_some(),
            "{query}"
        );
        window.plain(Key::Enter);
        assert_eq!(dialog(&mut window), Dialog::ProjectSettings, "{query}");
        assert_eq!(window.ui.focused(), Some(LENGTH), "{query}");
        close_panel(&mut window);
        assert_eq!(window.ui.focused(), None, "{query}");
        assert_eq!(steps(&mut window), 0);
    }
}

#[test]
fn a_configured_binding_opens_the_panel_once_and_the_menu_and_bar_show_its_chord() {
    let mut window = project("settings-binding");
    let path = window.temp.join("shortcuts.json");
    let json =
        r#"{"version":1,"bindings":[{"command":"project_settings","keys":["Primary+Comma"]}]}"#;
    fs::write(&path, json).unwrap();
    window
        .wb()
        .apply_registry(ActionRegistry::load_shortcuts(&path).unwrap());

    window.click(Point::new(24.0, 15.0));
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "Project Settings\u{2026}", TEXT_13, TEXT_PRIMARY).is_some());
    let chord = if cfg!(target_os = "macos") {
        "Cmd+,"
    } else {
        "Ctrl+,"
    };
    assert!(shows(&scene, chord, TEXT_13, TEXT_MUTED).is_some());
    window.plain(Key::Escape);

    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(window.ui.focused(), Some(LENGTH));
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    window.text("3");
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);

    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    close_panel(&mut window);
    assert_eq!(steps(&mut window), 1);
}

#[test]
fn the_command_has_a_stable_id_and_no_default_chord() {
    let id = ActionId::from_app_action(A::ProjectSettings).expect("project_settings id");
    assert_eq!(id.as_str(), "project_settings");
    let registry = ActionRegistry::builtins();
    let desc = registry.get(&id).expect("project_settings descriptor");
    assert!(desc.default_triggers.is_empty());
    assert!(registry.effective_triggers(&id).is_empty());
    let mut window = project("settings-unbound");
    window.click(Point::new(24.0, 15.0));
    let scene = draw(&mut window, &[]);
    let row = shows(&scene, "Project Settings\u{2026}", TEXT_13, TEXT_PRIMARY)
        .expect("Project Settings row");
    assert!(
        shows(&scene, "Ctrl+,", TEXT_13, TEXT_MUTED).is_none_or(|pt| (pt.y - row.y).abs() > 2.0)
    );
    assert!(shows(&scene, "Cmd+,", TEXT_13, TEXT_MUTED).is_none_or(|pt| (pt.y - row.y).abs() > 2.0));
}

#[test]
fn a_binding_does_nothing_while_a_text_field_has_the_keyboard() {
    let mut window = project("settings-typing");
    bind(&mut window);
    search(&mut window, "bpm");
    enter(&mut window);
    assert_eq!(window.ui.focused(), Some(TEMPO));
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(window.ui.focused(), Some(TEMPO));
    window.plain(Key::Escape);
    assert_eq!(window.ui.focused(), None);
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
}

#[test]
fn without_a_project_every_entry_is_grey_with_one_reason_and_a_binding_stays_silent() {
    let mut window = Window::new("settings-none");
    bind(&mut window);
    window.menu_item(24.0, SETTINGS_ROW);
    assert_eq!(dialog(&mut window), Dialog::None);
    window.plain(Key::Escape);

    search(&mut window, "project settings");
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, NO_PROJECT, TEXT_11, TEXT_MUTED).is_some());
    window.plain(Key::Enter);
    assert_eq!(window.ui.focused(), Some(QUERY));
    assert_eq!(dialog(&mut window), Dialog::None);
    window.plain(Key::Escape);

    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(note(&mut window), None);

    assert!(window
        .wb()
        .run_menu_item("File", "Project Settings\u{2026}"));
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(note(&mut window).as_deref(), Some(NO_PROJECT));
}

#[test]
fn a_save_in_flight_blocks_every_entry_until_it_ends() {
    let mut window = project("settings-saving");
    bind(&mut window);
    window.edit(Command::AddTrack {
        name: "Edit".to_owned(),
    });
    window.key(Key::S, primary());
    assert!(window.wb().studio().jobs().saving);

    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(note(&mut window).as_deref(), Some(BUSY));
    assert!(window
        .wb()
        .run_menu_item("File", "Project Settings\u{2026}"));
    assert_eq!(dialog(&mut window), Dialog::None);
    search(&mut window, "project settings");
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, BUSY, TEXT_11, TEXT_MUTED).is_some());
    window.plain(Key::Enter);
    assert_eq!(dialog(&mut window), Dialog::None);
    window.plain(Key::Escape);

    window.settle();
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
}

#[test]
fn an_open_in_flight_blocks_the_entries_and_the_new_project_then_opens_normally() {
    let other = project("settings-other");
    let folder = path_in(&other, "Settings");
    let mut window = project("settings-opening");
    bind(&mut window);
    window.wb().open_in_background(folder);
    assert!(window.wb().studio().jobs().opening);
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(note(&mut window).as_deref(), Some(BUSY));
    window.settle();
    assert!(!window.wb().studio().jobs().opening);
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
}

#[test]
fn a_pending_save_question_blocks_the_direct_entry_and_cancelling_it_frees_the_panel() {
    let mut window = project("settings-asking");
    window.edit(Command::AddTrack {
        name: "Edit".to_owned(),
    });
    assert!(dirty(&mut window));
    assert!(!window.content.close_requested());
    assert_eq!(dialog(&mut window), Dialog::Question);
    assert!(window.wb().studio().jobs().asking);
    assert!(window
        .wb()
        .run_menu_item("File", "Project Settings\u{2026}"));
    assert_eq!(dialog(&mut window), Dialog::Question);
    assert_eq!(note(&mut window).as_deref(), Some(BUSY));
    window.plain(Key::Escape);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert!(window
        .wb()
        .run_menu_item("File", "Project Settings\u{2026}"));
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
}

#[test]
fn recording_disables_every_entry_with_the_stop_recording_reason_and_stopping_frees_them() {
    let mut rig = Rig::new();
    bind(&mut rig.window);
    rig.select(1);
    rig.click_record();
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.open_start(882);

    rig.window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut rig.window), Dialog::None);
    assert_eq!(note(&mut rig.window).as_deref(), Some(RECORDING));
    assert!(rig.wb().run_menu_item("File", "Project Settings\u{2026}"));
    assert_eq!(dialog(&mut rig.window), Dialog::None);
    search(&mut rig.window, "project settings");
    let scene = draw(&mut rig.window, &[]);
    assert!(shows(&scene, RECORDING, TEXT_11, TEXT_MUTED).is_some());
    rig.window.plain(Key::Enter);
    assert_eq!(dialog(&mut rig.window), Dialog::None);
    rig.window.plain(Key::Escape);

    rig.click_record();
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut rig.window), Dialog::ProjectSettings);
}

#[test]
fn escape_cancel_and_a_press_outside_close_the_panel_without_touching_the_project() {
    let mut window = project("settings-cancel");
    for how in ["escape", "cancel button", "outside"] {
        open_from_menu(&mut window);
        window.text("3");
        match how {
            "escape" => window.plain(Key::Escape),
            "cancel button" => {
                click_label(&mut window, "Cancel", TEXT_12.medium(), TEXT_PRIMARY);
            }
            _ => window.click(Point::new(640.0, 700.0)),
        }
        assert_eq!(dialog(&mut window), Dialog::None, "{how}");
        assert_eq!(window.ui.focused(), None, "{how}");
        assert_eq!(fades(&mut window), NEW_DEFAULT, "{how}");
        assert_eq!(
            (steps(&mut window), dirty(&mut window)),
            (0, false),
            "{how}"
        );
    }
}

#[test]
fn enter_with_nothing_changed_keeps_the_panel_open_and_edits_nothing() {
    let mut window = project("settings-unchanged");
    open_from_menu(&mut window);
    enter(&mut window);
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!((steps(&mut window), dirty(&mut window)), (0, false));
    window.text("2.0");
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert!(!apply_is_enabled(&mut window));
    assert_eq!(note(&mut window), None);
    close_panel(&mut window);
}

#[test]
fn a_length_that_is_blank_not_a_number_or_out_of_range_says_which_and_edits_nothing() {
    let mut window = project("settings-illegal");
    let cases = [
        ("", NOT_A_NUMBER),
        ("   ", NOT_A_NUMBER),
        ("abc", NOT_A_NUMBER),
        ("2 ms", NOT_A_NUMBER),
        ("51", OUT_OF_RANGE),
        ("-1", OUT_OF_RANGE),
        ("50.0004", OUT_OF_RANGE),
    ];
    for (text, said) in cases {
        open_from_menu(&mut window);
        if text.is_empty() {
            window.plain(Key::Backspace);
        } else {
            window.text(text);
        }
        assert!(!apply_is_enabled(&mut window), "{text:?}");
        enter(&mut window);
        assert_eq!(dialog(&mut window), Dialog::ProjectSettings, "{text:?}");
        let scene = draw(&mut window, &[]);
        assert!(problem(&scene, said), "{text:?} says {said:?}");
        assert!(!problem(&scene, NOT_A_NUMBER) || said == NOT_A_NUMBER);
        assert!(!problem(&scene, OUT_OF_RANGE) || said == OUT_OF_RANGE);
        assert_eq!(fades(&mut window), NEW_DEFAULT, "{text:?}");
        assert_eq!((steps(&mut window), dirty(&mut window)), (0, false));
        close_panel(&mut window);
    }
}

#[test]
fn a_comma_or_a_point_and_the_edge_values_are_accepted_and_round_trip_on_reopening() {
    let mut window = project("settings-decimals");
    let cases = [
        ("2,345", 2_345),
        ("50", 50_000),
        ("0.001", 1),
        ("49.999", 49_999),
        ("2,5", 2_500),
        ("4", 4_000),
        ("0", 0),
    ];
    for (text, length_us) in cases {
        open_from_menu(&mut window);
        window.text(text);
        enter(&mut window);
        assert_eq!(dialog(&mut window), Dialog::None, "{text}");
        assert_eq!(fades(&mut window).length_us, length_us, "{text}");
        let shown = shown_length(length_us);
        open_from_menu(&mut window);
        if length_us == 0 {
            let scene = draw(&mut window, &[]);
            assert!(shows(&scene, "0.0", TEXT_13, TEXT_DISABLED).is_some());
        } else {
            let scene = draw(&mut window, &[]);
            assert!(
                shows(&scene, &shown, TEXT_13, TEXT_PRIMARY).is_some(),
                "{length_us} reopens as {shown}"
            );
        }
        close_panel(&mut window);
    }
}

fn shown_length(length_us: u32) -> String {
    let (ms, rest) = (length_us / 1_000, length_us % 1_000);
    if rest == 0 {
        return format!("{ms}.0");
    }
    format!("{ms}.{}", format!("{rest:03}").trim_end_matches('0'))
}

#[test]
fn the_toggles_stage_zero_keep_the_mode_and_restore_the_opening_length() {
    let mut window = project("settings-toggles");
    open_from_menu(&mut window);
    click_label(
        &mut window,
        "Create fades at clip edges",
        TEXT_12.medium(),
        TEXT_PRIMARY,
    );
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "0.0", TEXT_13, TEXT_DISABLED).is_some());
    assert!(apply_is_enabled(&mut window));
    click_label(
        &mut window,
        "Create fades at clip edges",
        TEXT_12.medium(),
        TEXT_SECONDARY,
    );
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "2.0", TEXT_13, TEXT_PRIMARY).is_some());
    assert!(!apply_is_enabled(&mut window));
    click_label(
        &mut window,
        "Create fades at clip edges",
        TEXT_12.medium(),
        TEXT_PRIMARY,
    );
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(
        fades(&mut window),
        EdgeFades {
            length_us: 0,
            mode: EdgeFadeMode::OnDemand
        }
    );
    assert_eq!(note(&mut window).as_deref(), Some(FADES_OFF));
    assert_eq!(steps(&mut window), 1);

    open_from_menu(&mut window);
    click_label(
        &mut window,
        "Create fades at clip edges",
        TEXT_12.medium(),
        TEXT_SECONDARY,
    );
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "2.0", TEXT_13, TEXT_PRIMARY).is_some());
    enter(&mut window);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    assert_eq!(steps(&mut window), 2);
}

#[test]
fn skipping_silent_edges_and_the_original_rule_note_follow_the_draft() {
    let mut window = project("settings-skip");
    let skip = "Skip fades on silent edges";
    open_from_menu(&mut window);
    window.text("4");
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_none());
    click_label(&mut window, skip, TEXT_12.medium(), TEXT_PRIMARY);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_some());
    click_label(&mut window, skip, TEXT_12.medium(), TEXT_SECONDARY);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_none());
    click_label(&mut window, skip, TEXT_12.medium(), TEXT_PRIMARY);
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    assert_eq!(steps(&mut window), 1);

    open_from_menu(&mut window);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_some());
    assert!(shows(&scene, "4.0", TEXT_13, TEXT_PRIMARY).is_some());
    assert!(!apply_is_enabled(&mut window));
    window.text("3.999");
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_none());
    window.key(Key::A, primary());
    window.text("4,0");
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_some());
    assert!(!apply_is_enabled(&mut window));
}

#[test]
fn the_wheel_steps_half_a_millisecond_or_a_tenth_with_shift_and_stops_at_the_ends() {
    let mut window = project("settings-wheel");
    open_from_menu(&mut window);
    let field = field_point(&mut window, "2.0");
    wheel(&mut window, field, 1.0, false);
    wheel(&mut window, field, 1.0, false);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "3.0", TEXT_13, TEXT_PRIMARY).is_some());
    wheel(&mut window, field, -1.0, true);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "2.9", TEXT_13, TEXT_PRIMARY).is_some());
    enter(&mut window);
    assert_eq!(fades(&mut window).length_us, 2_900);

    open_from_menu(&mut window);
    window.text("49.8");
    let field = field_point(&mut window, "49.8");
    wheel(&mut window, field, 1.0, false);
    wheel(&mut window, field, 1.0, false);
    enter(&mut window);
    assert_eq!(fades(&mut window).length_us, 50_000);

    open_from_menu(&mut window);
    window.text("0.2");
    let field = field_point(&mut window, "0.2");
    wheel(&mut window, field, -1.0, false);
    enter(&mut window);
    assert_eq!(fades(&mut window).length_us, 0);
    assert_eq!(steps(&mut window), 3);
}

#[test]
fn a_wheel_over_text_that_is_not_a_finished_number_leaves_it_alone() {
    let mut window = project("settings-wheel-text");
    for text in ["abc", "2.", "51", "-1"] {
        open_from_menu(&mut window);
        window.text(text);
        let field = field_point(&mut window, text);
        wheel(&mut window, field, 1.0, false);
        wheel(&mut window, field, -2.0, true);
        enter(&mut window);
        assert_eq!(dialog(&mut window), Dialog::ProjectSettings, "{text:?}");
        assert_eq!(fades(&mut window), NEW_DEFAULT, "{text:?}");
        close_panel(&mut window);
    }
    assert_eq!(steps(&mut window), 0);
}

#[test]
fn an_edit_and_enter_in_one_frame_applies_the_new_text_and_refuses_text_that_turned_illegal() {
    let mut window = project("settings-same-frame");
    open_from_menu(&mut window);
    assert!(!apply_is_enabled(&mut window));
    window.frame(&[Event::Text("3".to_owned()), press(Key::Enter)]);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);

    open_from_menu(&mut window);
    window.text("4");
    assert!(apply_is_enabled(&mut window));
    window.frame(&[Event::Text("x".to_owned()), press(Key::Enter)]);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);
    let scene = draw(&mut window, &[]);
    assert!(problem(&scene, NOT_A_NUMBER));
    assert!(!apply_is_enabled(&mut window));
}

#[test]
fn the_apply_button_reads_the_text_as_it_is_when_clicked() {
    let mut window = project("settings-button");
    open_from_menu(&mut window);
    window.text("3");
    click_label(&mut window, "Apply", TEXT_12.medium(), TEXT_ON_PRIMARY);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);
}

#[test]
fn undo_redo_save_reopen_and_export_agree_on_the_applied_fades() {
    let mut window = with_audio("settings-roundtrip");
    let folder = path_in(&window, "Settings");
    let before = export_named(&mut window, "before.wav");
    let applied = steps(&mut window);

    open_from_menu(&mut window);
    click_label(
        &mut window,
        "Create fades at clip edges",
        TEXT_12.medium(),
        TEXT_PRIMARY,
    );
    enter(&mut window);
    assert_eq!(fades(&mut window).length_us, 0);
    assert_eq!(steps(&mut window), applied + 1);
    let off = export_named(&mut window, "off.wav");
    assert_ne!(before, off);

    save(&mut window);
    let text = fs::read_to_string(folder.join("project.purloom")).unwrap();
    assert!(text.contains("\"length_us\": 0"), "{text}");
    assert!(text.contains("\"min_reader\": 7"), "{text}");
    let mut reopened = reopen(&folder, "settings-roundtrip-reopened");
    assert_eq!(
        fades(&mut reopened),
        EdgeFades {
            length_us: 0,
            mode: EdgeFadeMode::OnDemand
        }
    );
    assert_eq!(steps(&mut reopened), 0);
    assert_eq!(export_named(&mut reopened, "off-again.wav"), off);

    window.key(Key::Z, primary());
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    assert_eq!(steps(&mut window), applied);
    assert_eq!(export_named(&mut window, "undone.wav"), before);
    window.key(Key::Z, shifted());
    assert_eq!(fades(&mut window).length_us, 0);
    assert_eq!(export_named(&mut window, "redone.wav"), off);
}

#[test]
fn changing_back_to_the_original_rule_saves_the_file_without_the_setting_byte_for_byte() {
    let mut window = project("settings-legacy");
    let folder = path_in(&window, "Settings");
    let file = folder.join("project.purloom");
    open_from_menu(&mut window);
    window.text("4");
    click_label(
        &mut window,
        "Skip fades on silent edges",
        TEXT_12.medium(),
        TEXT_PRIMARY,
    );
    enter(&mut window);
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    save(&mut window);
    let original = fs::read(&file).unwrap();
    let text = String::from_utf8(original.clone()).unwrap();
    assert!(!text.contains("edge_fades"), "{text}");
    assert!(text.contains("\"min_reader\": 1,"), "{text}");

    open_from_menu(&mut window);
    window.text("3");
    enter(&mut window);
    assert_eq!(fades(&mut window).length_us, 3_000);
    save(&mut window);
    let changed = fs::read_to_string(&file).unwrap();
    assert!(changed.contains("\"edge_fades\""), "{changed}");
    assert!(changed.contains("\"min_reader\": 7,"), "{changed}");

    open_from_menu(&mut window);
    window.text("4");
    enter(&mut window);
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    save(&mut window);
    assert_eq!(fs::read(&file).unwrap(), original);

    let mut reopened = reopen(&folder, "settings-legacy-reopened");
    open_from_menu(&mut reopened);
    let scene = draw(&mut reopened, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_some());
    close_panel(&mut reopened);
    assert!(!dirty(&mut reopened));
    reopened.key(Key::S, primary());
    reopened.settle();
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn a_v1_golden_project_keeps_its_bytes_through_the_panel_untouched_and_after_a_change_and_back() {
    let source = Window::new("settings-golden-source");
    let folder = path_in(&source, "Golden");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("project.purloom");
    fs::write(&file, V1_FULL).unwrap();

    let mut window = reopen(&folder, "settings-golden");
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    assert!(!dirty(&mut window));
    open_from_menu(&mut window);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, LEGACY_RULE, TEXT_11, TEXT_MUTED).is_some());
    assert!(shows(&scene, "4.0", TEXT_13, TEXT_PRIMARY).is_some());
    close_panel(&mut window);
    window.key(Key::S, primary());
    window.settle();
    assert_eq!(fs::read_to_string(&file).unwrap(), V1_FULL);

    open_from_menu(&mut window);
    window.text("3");
    enter(&mut window);
    assert_eq!(fades(&mut window).length_us, 3_000);
    save(&mut window);
    let changed = fs::read_to_string(&file).unwrap();
    assert!(changed.contains("\"edge_fades\""), "{changed}");
    assert!(changed.contains("\"min_reader\": 7,"), "{changed}");

    open_from_menu(&mut window);
    window.text("4");
    enter(&mut window);
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    assert_eq!(steps(&mut window), 2);
    save(&mut window);
    assert_eq!(fs::read_to_string(&file).unwrap(), V1_FULL);
}

#[test]
fn a_value_changed_elsewhere_while_the_panel_is_open_is_refused_and_kept() {
    let mut window = project("settings-elsewhere");
    assert!(window
        .wb()
        .run_menu_item("File", "Project Settings\u{2026}"));
    draw_in(&mut window, NARROWEST, &[]);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    draw_in(&mut window, NARROWEST, &[Event::Text("3".to_owned())]);
    let quiet = accent_runs(&draw_in(&mut window, NARROWEST, &[]));
    let elsewhere = EdgeFades {
        length_us: 1_500,
        mode: EdgeFadeMode::Always,
    };
    assert!(window.wb().commit(Command::SetEdgeFades(elsewhere)).changed);
    let external = window.wb().project().snapshot();

    let first = draw_in(&mut window, NARROWEST, &[press(Key::Enter)]);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    let said = note(&mut window).expect("the refusal is in the status line too");
    assert!(problem(&first, &said), "the panel draws the whole sentence");
    assert_eq!(said, STALE_VALUE);
    assert!(accent_runs(&first) > quiet);
    keep_scene(&mut window, NARROWEST, "first-apply");

    let again = draw_in(&mut window, NARROWEST, &[press(Key::Enter)]);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(note(&mut window).as_deref(), Some(STALE_VALUE));
    assert!(problem(&again, STALE_VALUE), "the same sentence again");
    keep_scene(&mut window, NARROWEST, "repeated-apply");

    assert!(*window.wb().project() == external);
    assert_eq!(fades(&mut window), elsewhere);
    assert_eq!((steps(&mut window), dirty(&mut window)), (1, true));

    assert!(window.wb().undo().changed);
    draw_in(&mut window, NARROWEST, &[]);
    draw_in(&mut window, NARROWEST, &[press(Key::Enter)]);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), 1);
    assert_eq!(note(&mut window).as_deref(), Some(CHANGED));
}

#[test]
fn cancel_and_escape_reopen_on_the_real_current_value_after_a_stale_refusal() {
    let cases = [
        (
            "escape",
            EdgeFades {
                length_us: 1_500,
                mode: EdgeFadeMode::Always,
            },
            "1.5",
            TEXT_SECONDARY,
        ),
        (
            "cancel button",
            EdgeFades {
                length_us: 2_750,
                mode: EdgeFadeMode::OnDemand,
            },
            "2.75",
            TEXT_PRIMARY,
        ),
    ];
    for (how, elsewhere, shown, skip_ink) in cases {
        let mut window = project("settings-stale-reopen");
        open_from_menu(&mut window);
        window.text("3");
        assert!(window.wb().commit(Command::SetEdgeFades(elsewhere)).changed);
        window.frame(&[]);
        enter(&mut window);
        let scene = draw(&mut window, &[]);
        assert!(problem(&scene, STALE_VALUE), "{how}");
        if how == "escape" {
            window.plain(Key::Escape);
        } else {
            click_label(&mut window, "Cancel", TEXT_12.medium(), TEXT_PRIMARY);
        }
        assert_eq!(dialog(&mut window), Dialog::None, "{how}");
        assert_eq!(fades(&mut window), elsewhere, "{how}");
        assert_eq!(steps(&mut window), 1, "{how}");

        open_from_menu(&mut window);
        let reopened = draw(&mut window, &[]);
        assert!(
            shows(&reopened, shown, TEXT_13, TEXT_PRIMARY).is_some(),
            "{how}"
        );
        let skip = shows(
            &reopened,
            "Skip fades on silent edges",
            TEXT_12.medium(),
            skip_ink,
        );
        assert!(skip.is_some(), "{how}");
        assert!(!problem(&reopened, STALE_VALUE), "{how}");
        close_panel(&mut window);
    }
}

#[test]
fn the_stale_sentence_fits_the_problem_row_of_the_narrowest_supported_window() {
    let mut window = project("settings-stale-fit");
    assert!(window
        .wb()
        .run_menu_item("File", "Project Settings\u{2026}"));
    draw_in(&mut window, NARROWEST, &[]);
    draw_in(&mut window, NARROWEST, &[Event::Text("3".to_owned())]);
    let calm = draw_in(&mut window, NARROWEST, &[]);
    let label = shows(&calm, "Default fade length", TEXT_12, TEXT_SECONDARY)
        .expect("the length label of the panel");
    let row = 2.0 * (NARROWEST.0 as f32 / 2.0 - label.x);
    assert!(
        (row - PROBLEM_COLUMN).abs() < 2.0,
        "the problem row is {row} px wide"
    );

    let elsewhere = EdgeFades {
        length_us: 1_500,
        mode: EdgeFadeMode::Always,
    };
    assert!(window.wb().commit(Command::SetEdgeFades(elsewhere)).changed);
    let refused = draw_in(&mut window, NARROWEST, &[press(Key::Enter)]);
    let said = note(&mut window).expect("the refusal sentence");
    let width = window.ui.text().layout(&said, TEXT_12, None).width();
    assert!(width <= row, "{said:?} is {width} px in a {row} px row");
    assert!(
        problem(&refused, &said),
        "{said:?} is drawn whole at {NARROWEST:?}"
    );
    assert_eq!(said, STALE_VALUE);
    keep_scene(&mut window, NARROWEST, "narrowest-refusal");
}

#[test]
fn a_host_undo_while_the_panel_is_open_is_refused_the_same_way() {
    let mut window = project("settings-elsewhere-undo");
    let elsewhere = EdgeFades {
        length_us: 1_500,
        mode: EdgeFadeMode::Always,
    };
    window.edit(Command::SetEdgeFades(elsewhere));
    open_from_menu(&mut window);
    let scene = draw(&mut window, &[]);
    assert!(shows(&scene, "1.5", TEXT_13, TEXT_PRIMARY).is_some());
    window.text("3");
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    assert_eq!(steps(&mut window), 0);
    assert_eq!(note(&mut window).as_deref(), Some(STALE_VALUE));
    let scene = draw(&mut window, &[]);
    assert!(problem(&scene, STALE_VALUE));
}

#[test]
fn a_drag_held_when_the_panel_opens_is_cancelled_and_the_commit_is_not_refused() {
    let mut window = with_audio("settings-drag");
    bind(&mut window);
    let clip = window.clip_ids()[0];
    let from = window.clip_center(clip);
    window.press_at(from);
    window.move_to(Point::new(from.x + 40.0, from.y));
    assert!(window.wb().editor().busy());
    let before = steps(&mut window);

    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert!(!window.wb().editor().busy());
    assert_eq!(steps(&mut window), before);
    window.text("3");
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_ne!(note(&mut window).as_deref(), Some(DRAG_REFUSED));
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), before + 1);

    window.release_at(Point::new(from.x + 40.0, from.y));
    assert!(!window.wb().editor().busy());
    assert_eq!(steps(&mut window), before + 1);
}

fn poll_open(window: &mut Window) {
    assert!(window.wb().studio().jobs().opening);
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().jobs().opening {
        assert!(!window.poll());
        assert!(Instant::now() < deadline, "the open never completed");
        thread::yield_now();
    }
}

#[test]
fn replacing_the_project_drops_the_panel_its_focus_and_the_input_queued_for_it() {
    let other = project("settings-replacement-source");
    let folder = path_in(&other, "Settings");
    let mut window = project("settings-replacement");
    open_from_menu(&mut window);
    window.text("3");
    assert_eq!(window.ui.focused(), Some(LENGTH));
    let mut queued = vec![press(Key::Other(0)); 15];
    queued.extend([
        press(Key::Digit9),
        Event::Text("9".to_owned()),
        press(Key::Enter),
    ]);
    window.frame(&queued);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(fades(&mut window), NEW_DEFAULT);

    let old = window.wb().studio().generation();
    window.wb().open_in_background(folder);
    poll_open(&mut window);
    assert_ne!(window.wb().studio().generation(), old);
    window.frame(&[]);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(window.ui.focused(), None);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    assert_eq!((steps(&mut window), dirty(&mut window)), (0, false));
    window.text("9");
    enter(&mut window);
    window.frame(&[]);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    assert_eq!((steps(&mut window), dirty(&mut window)), (0, false));
    assert_eq!(window.ui.focused(), None);
}

#[test]
fn closing_the_window_throws_the_draft_away_even_when_the_close_is_then_cancelled() {
    let mut window = project("settings-close");
    open_from_menu(&mut window);
    window.text("3");
    assert!(window.content.close_requested());
    assert_eq!(dialog(&mut window), Dialog::None);

    let mut window = project("settings-close-dirty");
    window.edit(Command::AddTrack {
        name: "Edit".to_owned(),
    });
    open_from_menu(&mut window);
    window.text("3");
    assert!(!window.content.close_requested());
    assert_eq!(dialog(&mut window), Dialog::Question);
    window.plain(Key::Escape);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), NEW_DEFAULT);
    assert_eq!(steps(&mut window), 1);
}

#[test]
fn the_command_bar_cannot_open_over_the_panel_and_the_panel_keeps_its_draft() {
    let mut window = project("settings-no-bar");
    open_from_menu(&mut window);
    window.text("3");
    window.key(Key::K, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    assert_eq!(window.ui.focused(), Some(LENGTH));
    enter(&mut window);
    assert_eq!(fades(&mut window), THREE_MS);
}

#[test]
fn a_press_inside_the_panel_does_not_dismiss_it() {
    let mut window = project("settings-inside");
    open_from_menu(&mut window);
    let scene = draw(&mut window, &[]);
    let title = shows(&scene, "Project Settings", TEXT_15.medium(), TEXT_PRIMARY).unwrap();
    let inside = Point::new(title.x + 20.0, title.y + 4.0);
    let taps = tap(inside);
    window.frame(&[Event::PointerMoved(inside)]);
    window.frame(&taps);
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
}

fn export_window(tag: &str, probe: &Probe) -> Window {
    let temp = Temp::new(tag);
    let folder = temp.join("song");
    write_sample_project(&folder).unwrap();
    let mut services = Services::headless();
    services.wake = probe.wake();
    let studio = Studio::open_folder(&folder, services).unwrap();
    let mut window = Window {
        content: Content::Workbench(Box::new(Workbench::from_studio(studio))),
        ui: Ui::new(TextSystem::bundled()),
        devices: Devices::default(),
        now: 0.0,
        temp,
        scale: 1.0,
    };
    window.frame(&[]);
    window
}

#[test]
fn an_export_in_flight_keeps_the_fades_it_started_with_and_the_next_export_reads_the_committed_ones(
) {
    let probe = Probe::new(Some(1));
    let mut window = export_window("settings-export", &probe);
    bind(&mut window);
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    let first = path_in(&window, "in-flight.wav");
    window.menu_item(24.0, 156.0);
    assert_eq!(dialog(&mut window), Dialog::Export);
    window.text(&first.to_string_lossy());
    window.plain(Key::Enter);
    assert!(window.wb().studio().jobs().export.is_some());
    probe.reach(1);

    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    window.plain(Key::Backspace);
    window.text("0");
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window).length_us, 0);
    assert!(window.wb().studio().jobs().export.is_some());

    probe.release();
    window.settle();
    while dialog(&mut window) != Dialog::Report {
        window.poll();
        window.frame(&[]);
    }
    window.plain(Key::Enter);
    assert_eq!(dialog(&mut window), Dialog::None);
    let old = fs::read(&first).unwrap();

    let after = export_named(&mut window, "after.wav");
    assert_ne!(old, after);
    window.key(Key::Z, primary());
    assert_eq!(fades(&mut window), EdgeFades::LEGACY);
    let legacy = export_named(&mut window, "legacy.wav");
    assert_eq!(old, legacy);
}

#[test]
fn playback_keeps_running_while_the_panel_opens_and_applies() {
    let mut window = with_audio("settings-playing");
    bind(&mut window);
    let playing = |window: &mut Window| {
        window
            .wb()
            .studio()
            .audio()
            .is_some_and(|status| status.playing)
    };
    let run = |window: &mut Window| {
        let device = window.devices.last().unwrap();
        for _ in 0..8 {
            device.advance(30 * MS);
            device.render(4_096);
            window.tick();
            window.frame(&[]);
        }
    };
    let before = steps(&mut window);
    window.plain(Key::Space);
    run(&mut window);
    assert!(playing(&mut window));
    window.key(Key::Comma, primary());
    assert_eq!(dialog(&mut window), Dialog::ProjectSettings);
    window.text("3");
    enter(&mut window);
    assert_eq!(dialog(&mut window), Dialog::None);
    assert_eq!(fades(&mut window), THREE_MS);
    assert_eq!(steps(&mut window), before + 1);
    run(&mut window);
    assert!(playing(&mut window));
    window.plain(Key::Space);
}
