#[path = "../../purloom-ui/tests/ask_rig/mod.rs"]
mod ask_rig;
mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::{Path, PathBuf};

use ask_rig::{solid, tap, text_at, visible_masks};
use purloom_app::preferences::Preferences;
use purloom_app::{ActionHandlerKind, ActionRegistry};
use purloom_core::{save_to_string, ClipId};
use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{
    MENU_CHECK_RADIUS, MODAL_SCRIM, SHELL_BASE, SPACE_3, TEXT_11, TEXT_12, TEXT_13, TEXT_DISABLED,
    TEXT_MUTED, TEXT_PRIMARY,
};
use purloom_ui::{Event, Key, TextStyle, TextSystem};
use studio_e2e_support::device::MS;
use window_rig::{note, path_in, primary, Window, SIZE};

const BAR: i64 = 3_840;
const NAMES: [&str; 3] = ["Select", "Draw", "Erase"];
const NO_NOTES_DOCK: &str = "Open a note clip to customize its tools.";

struct Row {
    name: &'static str,
    enabled: bool,
    checked: bool,
    key: Option<String>,
    at: Point,
}

impl Row {
    fn view(&self) -> (&'static str, bool, bool, Option<&str>) {
        (self.name, self.enabled, self.checked, self.key.as_deref())
    }

    fn center(&self) -> Point {
        Point::new(self.at.x + 4.0, self.at.y + 9.0)
    }
}

fn view(rows: &[Row]) -> Vec<(&'static str, bool, bool, Option<&str>)> {
    rows.iter().map(Row::view).collect()
}

fn phrase_window(tag: &str) -> (Window, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Notes");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let notes = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let clip = window.add_phrase(track, 0, 2 * BAR, notes);
    window.key(Key::S, primary());
    window.settle();
    window.frame(&[]);
    (window, clip)
}

fn open_editor(window: &mut Window, clip: ClipId) {
    let center = window.clip_center(clip);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(clip));
    assert!(window.wb().last_frame().unwrap().notes.is_some());
}

fn toolbar_window(tag: &str) -> (Window, ClipId) {
    let (mut window, clip) = phrase_window(tag);
    open_editor(&mut window, clip);
    (window, clip)
}

fn preferences_file(window: &Window) -> PathBuf {
    path_in(window, "preferences.json")
}

fn attach(window: &mut Window, path: &Path) {
    let (loaded, notices) = Preferences::load(path);
    assert!(notices.is_empty(), "{notices:?}");
    window
        .wb()
        .set_preferences(Some(path.to_path_buf()), loaded, notices);
    window.frame(&[]);
}

fn saved(path: &Path) -> Preferences {
    Preferences::load(path).0
}

fn hidden(path: &Path) -> Vec<String> {
    saved(path).notes_tools_hidden().unwrap()
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn draw(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn key_down(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

fn strip(window: &mut Window) -> Rect {
    window
        .wb()
        .last_frame()
        .and_then(|frame| frame.notes.as_ref())
        .expect("the note editor is shown")
        .tools_strip
}

fn drawn_tools(window: &mut Window) -> Vec<(Rect, bool)> {
    let scene = draw(window, &[]);
    let strip = strip(window);
    let mut buttons: Vec<_> = scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Gradient { rect, bottom, .. } if inside(*rect, strip) => {
                Some((*rect, bottom.b > bottom.r))
            }
            _ => None,
        })
        .collect();
    buttons.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    buttons
}

fn active_flags(window: &mut Window) -> Vec<bool> {
    drawn_tools(window)
        .into_iter()
        .map(|(_, active)| active)
        .collect()
}

fn text_points(
    scene: &Scene,
    fonts: &mut TextSystem,
    text: &str,
    style: TextStyle,
    color: Color,
) -> Vec<Point> {
    let scale = scene.scale();
    let mut expected = Scene::with_scale(scene.width(), scene.height(), scale, SHELL_BASE);
    let layout = fonts.layout(text, style, None);
    fonts.draw(&mut expected, &layout, Point::new(0.0, 0.0), color);
    let wanted: Vec<_> = expected
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Mask { x, y, mask, .. } => Some((*x, *y, mask.as_ref())),
            _ => None,
        })
        .collect();
    let Some(&(left, top, _)) = wanted.first() else {
        return Vec::new();
    };
    let actual = visible_masks(scene, color);
    actual
        .windows(wanted.len())
        .filter_map(|window| {
            let (x, y, _, _) = window[0];
            window
                .iter()
                .zip(&wanted)
                .all(|(&(ax, ay, a, whole), &(bx, by, b))| {
                    whole && (ax - x, ay - y, a) == (bx - left, by - top, b)
                })
                .then_some(Point::new(
                    (x - left) as f32 / scale,
                    (y - top) as f32 / scale,
                ))
        })
        .collect()
}

fn read_rows(scene: &Scene, below: f32) -> Vec<Row> {
    let mut fonts = TextSystem::bundled();
    let mut rows = Vec::new();
    for name in NAMES {
        let found = [(TEXT_PRIMARY, true), (TEXT_DISABLED, false)]
            .into_iter()
            .find_map(|(color, enabled)| {
                text_points(scene, &mut fonts, name, TEXT_13, color)
                    .into_iter()
                    .find(|at| at.y >= below)
                    .map(|at| (at, enabled))
            });
        let Some((at, enabled)) = found else {
            continue;
        };
        let muted = if enabled { TEXT_MUTED } else { TEXT_DISABLED };
        let key = ('1'..='9').find_map(|digit| {
            text_points(scene, &mut fonts, &digit.to_string(), TEXT_13, muted)
                .into_iter()
                .any(|found| found.y == at.y && found.x > at.x)
                .then(|| digit.to_string())
        });
        let middle = at.y + TEXT_13.line_height / 2.0;
        let checked = scene.commands().iter().any(|command| {
            matches!(command, Command::Circle { center, radius, .. }
                if *radius == MENU_CHECK_RADIUS
                    && (center.y - middle).abs() < 1.0
                    && (center.x - (at.x - SPACE_3)).abs() < 1.0)
        });
        rows.push(Row {
            name,
            enabled,
            checked,
            key,
            at,
        });
    }
    rows
}

fn rows(window: &mut Window) -> Vec<Row> {
    let scene = draw(window, &[]);
    let below = strip(window).bottom();
    read_rows(&scene, below)
}

fn row(window: &mut Window, name: &str) -> Row {
    rows(window)
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("no menu row {name}"))
}

fn menu_rows_anywhere(window: &mut Window) -> usize {
    let scene = draw(window, &[]);
    read_rows(&scene, 0.0).len()
}

fn click_row(window: &mut Window, name: &str) {
    let at = row(window, name).center();
    window.click(at);
}

fn open_menu(window: &mut Window) {
    let strip = strip(window);
    window.right_click(Point::new(strip.x + 26.0, strip.center().y));
    assert_eq!(rows(window).len(), 3, "the menu is open");
}

fn dock_point(window: &mut Window) -> Point {
    let dock = window.layout().dock;
    Point::new(dock.x + 2.0, dock.y + 2.0)
}

fn undo_len(window: &mut Window) -> usize {
    window.wb().history().undo_len()
}

fn playing(window: &mut Window) -> bool {
    window
        .wb()
        .studio()
        .audio()
        .is_some_and(|status| status.playing)
}

fn space_toggles_playback(window: &mut Window) -> bool {
    let device = window.devices.last().expect("a simulated device");
    let was = playing(window);
    window.plain(Key::Space);
    for _ in 0..6 {
        device.advance(30 * MS);
        device.render(1_024);
        window.tick();
        window.frame(&[]);
    }
    playing(window) != was
}

fn assert_project_untouched(window: &mut Window, bytes: &str, history: usize) {
    assert_eq!(save_to_string(window.wb().project()), bytes);
    assert_eq!(undo_len(window), history);
    assert!(!window.wb().studio().is_dirty());
}

#[test]
fn right_clicking_the_strip_opens_a_checked_menu_with_each_tools_key_and_changes_nothing() {
    let (mut window, _) = toolbar_window("toolbar-menu");
    let path = preferences_file(&window);
    attach(&mut window, &path);
    let bytes = save_to_string(window.wb().project());
    let history = undo_len(&mut window);
    assert_eq!(active_flags(&mut window), [false, true, false]);

    let on_draw = drawn_tools(&mut window)[1].0.center();
    window.right_click(on_draw);
    let all = [
        ("Select", true, true, Some("1")),
        ("Draw", true, true, Some("2")),
        ("Erase", true, true, Some("3")),
    ];
    assert_eq!(view(&rows(&mut window)), all);
    assert!(window.ui.wants_keyboard());
    assert_eq!(active_flags(&mut window), [false, true, false]);
    assert_project_untouched(&mut window, &bytes, history);
    assert!(!path.exists());

    window.plain(Key::Escape);
    assert!(rows(&mut window).is_empty());
    let strip = strip(&mut window);
    window.right_click(Point::new(strip.x + 26.0, strip.center().y));
    assert_eq!(view(&rows(&mut window)), all);
    assert_eq!(active_flags(&mut window), [false, true, false]);
    window.plain(Key::Escape);
    assert!(rows(&mut window).is_empty());
    assert!(!window.ui.wants_keyboard());
}

#[test]
fn the_menu_and_the_hover_title_show_the_keys_the_user_has_bound() {
    let (mut window, _) = toolbar_window("toolbar-keys");
    let shortcuts = path_in(&window, "shortcuts.json");
    fs::write(
        &shortcuts,
        r#"{"version":1,"bindings":[{"command":"notes_tool_select","keys":["4"]}]}"#,
    )
    .unwrap();
    let rebound = ActionRegistry::load_shortcuts(&shortcuts).unwrap();

    let titled = |window: &mut Window, index: usize, title: &str| {
        let at = drawn_tools(window)[index].0.center();
        window.frame(&[Event::PointerMoved(at)]);
        let scene = draw(window, &[]);
        let found = text_at(
            &scene,
            &mut TextSystem::bundled(),
            title,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            None,
        );
        assert!(found.is_some(), "the Dock is titled {title:?}");
    };
    titled(&mut window, 0, "Select (1)");
    titled(&mut window, 1, "Draw (2)");
    titled(&mut window, 2, "Erase (3)");

    window.wb().apply_registry(rebound);
    titled(&mut window, 0, "Select (4)");
    open_menu(&mut window);
    let keys: Vec<_> = rows(&mut window)
        .into_iter()
        .map(|row| row.key.unwrap())
        .collect();
    assert_eq!(keys, ["4", "2", "3"]);

    window.wb().apply_registry(ActionRegistry::builtins());
    let keys: Vec<_> = rows(&mut window)
        .into_iter()
        .map(|row| row.key.unwrap())
        .collect();
    assert_eq!(keys, ["1", "2", "3"]);
}

#[test]
fn unchecking_a_tool_keeps_the_menu_open_and_hides_the_button_until_it_is_checked_again() {
    let (mut window, _) = toolbar_window("toolbar-toggle");
    let path = preferences_file(&window);
    attach(&mut window, &path);
    let bytes = save_to_string(window.wb().project());
    let history = undo_len(&mut window);
    open_menu(&mut window);

    click_row(&mut window, "Select");
    assert_eq!(
        view(&rows(&mut window)),
        [
            ("Select", true, false, Some("1")),
            ("Draw", true, true, Some("2")),
            ("Erase", true, true, Some("3")),
        ]
    );
    assert!(window.ui.wants_keyboard());
    assert_eq!(active_flags(&mut window), [true, false]);
    assert_eq!(hidden(&path), ids(&["notes_tool_select"]));

    click_row(&mut window, "Select");
    assert!(rows(&mut window).iter().all(|row| row.checked));
    assert_eq!(active_flags(&mut window), [false, true, false]);
    assert!(hidden(&path).is_empty());

    window.plain(Key::Home);
    window.plain(Key::Enter);
    let after_enter = rows(&mut window);
    assert_eq!(after_enter.len(), 3);
    assert!(!after_enter[0].checked);
    assert_eq!(hidden(&path), ids(&["notes_tool_select"]));
    window.plain(Key::Space);
    assert!(rows(&mut window)[0].checked);
    assert!(hidden(&path).is_empty());
    assert!(window.ui.wants_keyboard());

    click_row(&mut window, "Erase");
    assert_eq!(active_flags(&mut window), [false, true]);
    assert_eq!(hidden(&path), ids(&["notes_tool_erase"]));
    assert_project_untouched(&mut window, &bytes, history);

    window.plain(Key::Escape);
    assert!(rows(&mut window).is_empty());
    let mut restarted = toolbar_window("toolbar-restarted").0;
    assert_eq!(active_flags(&mut restarted), [false, true, false]);
    attach(&mut restarted, &path);
    assert_eq!(active_flags(&mut restarted), [false, true]);
}

#[test]
fn the_last_shown_tool_is_greyed_out_and_refuses_the_click() {
    let (mut window, _) = toolbar_window("toolbar-last");
    let path = preferences_file(&window);
    attach(&mut window, &path);
    open_menu(&mut window);
    click_row(&mut window, "Select");
    click_row(&mut window, "Draw");
    assert_eq!(
        view(&rows(&mut window)),
        [
            ("Select", true, false, Some("1")),
            ("Draw", true, false, Some("2")),
            ("Erase", false, true, Some("3")),
        ]
    );
    assert_eq!(active_flags(&mut window), [true, false]);
    let before = hidden(&path);
    assert_eq!(before, ids(&["notes_tool_select", "notes_tool_draw"]));

    click_row(&mut window, "Erase");
    assert_eq!(hidden(&path), before);
    let unchanged = rows(&mut window);
    assert_eq!(unchanged.len(), 3);
    assert!(unchanged[2].checked && !unchanged[2].enabled);

    click_row(&mut window, "Draw");
    let restored = rows(&mut window);
    assert!(restored[2].enabled && restored[1].checked && !restored[0].checked);
    assert_eq!(hidden(&path), ids(&["notes_tool_select"]));
}

#[test]
fn saving_keeps_the_ids_this_version_does_not_know_and_the_other_settings() {
    let (mut window, _) = toolbar_window("toolbar-unknown");
    let path = preferences_file(&window);
    fs::write(
        &path,
        r#"{"version":1,"preview_volume":{"db":0.0,"off":false},"ui_locations":{"top_bar":{"pinned":["undo"]},"piano_toolbar":{"hidden":["notes_tool_future","notes_tool_draw"]}}}"#,
    )
    .unwrap();
    attach(&mut window, &path);
    let corner = dock_point(&mut window);
    window.click(corner);
    window.plain(Key::Digit1);
    assert_eq!(active_flags(&mut window), [true, false]);

    open_menu(&mut window);
    assert_eq!(
        view(&rows(&mut window)),
        [
            ("Select", true, true, Some("1")),
            ("Draw", true, false, Some("2")),
            ("Erase", true, true, Some("3")),
        ]
    );
    click_row(&mut window, "Erase");
    assert_eq!(
        hidden(&path),
        ids(&["notes_tool_draw", "notes_tool_erase", "notes_tool_future"])
    );
    click_row(&mut window, "Draw");
    assert_eq!(
        hidden(&path),
        ids(&["notes_tool_erase", "notes_tool_future"])
    );
    assert_eq!(saved(&path).top_bar_pins(), Ok(Some(ids(&["undo"]))));
}

#[test]
fn a_hidden_setting_of_the_wrong_type_shows_every_tool_and_the_first_choice_replaces_it() {
    let (mut window, _) = toolbar_window("toolbar-wrong-type");
    let path = preferences_file(&window);
    fs::write(
        &path,
        r#"{"version":1,"ui_locations":{"piano_toolbar":{"hidden":"nothing"}}}"#,
    )
    .unwrap();
    attach(&mut window, &path);
    assert_eq!(active_flags(&mut window), [false, true, false]);
    open_menu(&mut window);
    click_row(&mut window, "Erase");
    assert_eq!(hidden(&path), ids(&["notes_tool_erase"]));
    assert_eq!(active_flags(&mut window), [false, true]);
}

#[test]
fn a_hidden_tool_still_switches_by_its_key_and_the_command_bar_and_is_drawn_while_current() {
    let (mut window, _) = toolbar_window("toolbar-hidden-key");
    let path = preferences_file(&window);
    fs::write(
        &path,
        r#"{"version":1,"ui_locations":{"piano_toolbar":{"hidden":["notes_tool_select"]}}}"#,
    )
    .unwrap();
    attach(&mut window, &path);
    assert_eq!(active_flags(&mut window), [true, false]);

    let first = window.notes_point(100, 60);
    window.click(first);
    window.plain(Key::Digit1);
    assert_eq!(active_flags(&mut window), [true, false, false]);
    window.plain(Key::Digit2);
    assert_eq!(active_flags(&mut window), [true, false]);
    window.plain(Key::Digit1);
    assert_eq!(active_flags(&mut window), [true, false, false]);
    window.plain(Key::Digit3);
    assert_eq!(active_flags(&mut window), [false, true]);

    window.key(Key::K, primary());
    window.text("notes_tool_select");
    window.plain(Key::Enter);
    assert_eq!(active_flags(&mut window), [true, false, false]);
    window.plain(Key::Digit2);
    assert_eq!(active_flags(&mut window), [true, false]);
}

#[test]
fn the_tool_key_cancels_a_held_stroke_before_a_hidden_tool_takes_over() {
    let (mut window, clip) = toolbar_window("toolbar-hidden-cancel");
    let path = preferences_file(&window);
    fs::write(
        &path,
        r#"{"version":1,"ui_locations":{"piano_toolbar":{"hidden":["notes_tool_select"]}}}"#,
    )
    .unwrap();
    attach(&mut window, &path);
    assert_eq!(active_flags(&mut window), [true, false]);
    let bytes = save_to_string(window.wb().project());
    let history = undo_len(&mut window);
    let first = window.notes_point(100, 60);
    let from = window.notes_point(2_880, 61);
    let to = window.notes_point(3_840, 62);
    window.click(first);
    window.frame(&[
        Event::PointerMoved(from),
        Event::PointerPressed {
            at: from,
            modifiers: Default::default(),
        },
        Event::PointerMoved(to),
    ]);
    assert!(window.ui.is_dragging());
    assert!(window.wb().notes_gesture_active());

    window.frame(&[key_down(Key::Digit1), Event::PointerReleased { at: to }]);
    assert_eq!(active_flags(&mut window), [true, false, false]);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().notes_gesture_active());
    let notes = window.wb().project().note_clip(clip).unwrap().notes().len();
    assert_eq!(notes, 3);
    assert_project_untouched(&mut window, &bytes, history);
}

#[test]
fn escape_a_press_outside_a_new_project_and_a_removed_clip_close_the_menu_and_free_the_keyboard() {
    let ways = ["escape", "outside", "project", "clip"];
    for way in ways {
        let (mut window, clip) = toolbar_window(&format!("toolbar-close-{way}"));
        let mut sibling = Window::new(&format!("toolbar-close-other-{way}"));
        sibling.create_project("Other");
        sibling.key(Key::S, primary());
        sibling.settle();
        let other = path_in(&sibling, "Other");
        window.audio_ready();
        let first = window.notes_point(100, 60);
        window.click(first);
        let selected = window.wb().selected_notes();
        assert_eq!(selected.len(), 1);

        open_menu(&mut window);
        click_row(&mut window, "Erase");
        assert!(!row(&mut window, "Erase").checked, "{way}");
        assert!(window.ui.wants_keyboard(), "{way}");

        match way {
            "escape" => window.plain(Key::Escape),
            "outside" => {
                let page = window.layout().page;
                let away = Point::new(page.x + 4.0, page.bottom() - 4.0);
                window.frame(&[Event::PointerMoved(away)]);
                window.frame(&tap(away));
            }
            "project" => {
                window.frame(&[Event::FilesDropped(vec![other])]);
                window.settle();
            }
            _ => {
                window.edit(purloom_core::Command::RemoveNoteClip { id: clip });
                window.frame(&[]);
                assert_eq!(window.wb().detail(), None);
            }
        }
        window.frame(&[]);
        assert_eq!(menu_rows_anywhere(&mut window), 0, "{way}");
        assert!(!window.ui.wants_keyboard(), "{way}");
        if way == "project" {
            continue;
        }
        assert!(space_toggles_playback(&mut window), "{way}");
        assert!(space_toggles_playback(&mut window), "{way}");
        if way == "escape" || way == "outside" {
            assert_eq!(window.wb().selected_notes(), selected, "{way}");
            window.plain(Key::Digit3);
            assert_eq!(active_flags(&mut window), [false, false, true], "{way}");
        }
    }
}

#[test]
fn the_command_bar_finds_customize_tools_greys_it_with_the_reason_and_runs_it_into_the_same_menu() {
    let customize = ActionRegistry::builtins()
        .get_str("customize_tools")
        .expect("customize_tools is registered")
        .clone();
    assert!(!matches!(customize.handler, ActionHandlerKind::App(_)));
    let mut bare = Window::new("toolbar-bar-start");
    bare.key(Key::K, primary());
    bare.text("customize tools");
    assert_unavailable(&mut bare);
    bare.plain(Key::Enter);
    assert_eq!(solid(&draw(&mut bare, &[]), MODAL_SCRIM).len(), 1);
    bare.plain(Key::Escape);
    assert!(solid(&draw(&mut bare, &[]), MODAL_SCRIM).is_empty());

    let (mut window, clip) = phrase_window("toolbar-bar");
    let path = preferences_file(&window);
    attach(&mut window, &path);
    window.key(Key::K, primary());
    window.text("customize tools");
    assert_unavailable(&mut window);
    window.plain(Key::Enter);
    assert_eq!(solid(&draw(&mut window, &[]), MODAL_SCRIM).len(), 1);
    window.plain(Key::Escape);

    open_editor(&mut window, clip);
    let bytes = save_to_string(window.wb().project());
    let history = undo_len(&mut window);
    let tool = active_flags(&mut window);
    window.key(Key::K, primary());
    window.text("customize tools");
    let listed = draw(&mut window, &[]);
    let mut fonts = TextSystem::bundled();
    let enabled = text_points(
        &listed,
        &mut fonts,
        "Customize Tools…",
        TEXT_12,
        TEXT_PRIMARY,
    );
    assert_eq!(enabled.len(), 1);
    assert!(text_points(&listed, &mut fonts, NO_NOTES_DOCK, TEXT_11, TEXT_MUTED).is_empty());
    let opened = draw(&mut window, &[key_down(Key::Enter)]);
    assert!(solid(&opened, MODAL_SCRIM).is_empty());
    let below = strip(&mut window).bottom();
    let at_once = read_rows(&opened, below);
    assert_eq!(
        at_once.len(),
        3,
        "the menu is drawn in the frame that ran the command"
    );
    let from_bar: Vec<_> = at_once.iter().map(|row| (row.view(), row.at)).collect();
    for _ in 0..3 {
        assert_eq!(rows(&mut window).len(), 3);
    }
    assert!(window.ui.wants_keyboard());
    assert!(at_once.iter().all(|row| row.checked && row.enabled));
    assert!(!path.exists());
    assert_eq!(active_flags(&mut window), tool);
    assert_project_untouched(&mut window, &bytes, history);

    window.plain(Key::Escape);
    assert!(rows(&mut window).is_empty());
    assert!(!window.ui.wants_keyboard());
    open_menu(&mut window);
    let reopened = rows(&mut window);
    let from_strip: Vec<_> = reopened.iter().map(|row| (row.view(), row.at)).collect();
    assert_eq!(from_bar, from_strip);
    window.plain(Key::Escape);
}

fn assert_unavailable(window: &mut Window) {
    let scene = draw(window, &[]);
    let mut fonts = TextSystem::bundled();
    let dimmed = text_points(
        &scene,
        &mut fonts,
        "Customize Tools…",
        TEXT_12,
        TEXT_DISABLED,
    );
    assert_eq!(dimmed.len(), 1);
    assert_eq!(
        text_points(&scene, &mut fonts, NO_NOTES_DOCK, TEXT_11, TEXT_MUTED).len(),
        1
    );
    assert!(!text_points(&scene, &mut fonts, "Piano Roll", TEXT_11, TEXT_MUTED).is_empty());
}

#[test]
fn a_choice_and_an_escape_in_one_frame_toggle_once_and_then_close_the_menu() {
    let (mut window, _) = toolbar_window("toolbar-one-frame");
    let path = preferences_file(&window);
    attach(&mut window, &path);
    open_menu(&mut window);

    window.frame_whole(&[
        key_down(Key::Down),
        key_down(Key::Enter),
        key_down(Key::Escape),
    ]);
    window.frame(&[]);
    assert_eq!(hidden(&path), ids(&["notes_tool_select"]));
    assert!(rows(&mut window).is_empty());
    assert!(!window.ui.wants_keyboard());
    assert_eq!(active_flags(&mut window), [true, false]);

    open_menu(&mut window);
    window.frame_whole(&[
        key_down(Key::Down),
        key_down(Key::Enter),
        key_down(Key::Enter),
    ]);
    window.frame(&[]);
    assert!(hidden(&path).is_empty());
    assert_eq!(rows(&mut window).len(), 3);
    assert!(window.ui.wants_keyboard());
    window.plain(Key::Escape);
    assert!(rows(&mut window).is_empty());
}
