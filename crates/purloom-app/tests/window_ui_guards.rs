mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::PathBuf;

use purloom_app::Dialog;
use purloom_core::TrackId;
use purloom_gfx::{Command as Draw, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_SELECTION, MENU_ROW_HEIGHT, MENU_SEPARATOR_HEIGHT, RADIUS_CONTROL, RADIUS_PANEL,
    SPACE_1, SURFACE_ACTIVE, SURFACE_PANEL, SURFACE_RAISED,
};
use purloom_ui::{Button, Event, Key, Modifiers};
use window_rig::{path_in, Window, SIZE};

const OLDER: &[u8] = b"older export";
const NARROWEST: (u32, u32) = (640, 720);
const CHAIN: usize = 3;

fn scene_in(window: &mut Window, size: (u32, u32), events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, size, window.scale, window.now, events)
}

fn hint_painted(scene: &Scene) -> bool {
    let tint = ACCENT_SELECTION.with_alpha(0.10);
    scene
        .commands()
        .iter()
        .any(|command| matches!(command, Draw::Rect { color, .. } if *color == tint))
}

fn panels(scene: &Scene) -> Vec<Rect> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Draw::Rect {
                rect,
                radius,
                color,
            } if *color == SURFACE_RAISED && *radius == RADIUS_PANEL => Some(*rect),
            _ => None,
        })
        .collect()
}

fn project_with_audio(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Guard");
    window.import_three();
    window.audio_ready();
    window
}

#[test]
fn choosing_export_audio_from_the_file_menu_with_enter_only_opens_the_dialog() {
    let mut window = project_with_audio("guard-export-enter");
    let old = path_in(&window, "Guard/mixdown.wav");
    fs::write(&old, OLDER).unwrap();

    choose_file_row_with_enter(&mut window, &file_menu_rows(), "Export audio\u{2026}");

    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert!(window.wb().studio().jobs().export.is_none());
    assert_eq!(fs::read(&old).unwrap(), OLDER);

    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    assert_ne!(fs::read(&old).unwrap(), OLDER);
}

fn open_chooser(window: &mut Window) {
    assert!(window.wb().run_menu_item("File", "Import audio\u{2026}"));
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
}

#[test]
fn an_open_dialog_hides_the_drop_hint_and_it_returns_when_the_dialog_closes() {
    let mut window = Window::new("guard-hint");
    window.create_project("Guard");
    let files = window.write_wavs();
    assert!(!hint_painted(&scene_in(&mut window, SIZE, &[])));
    assert!(hint_painted(&scene_in(
        &mut window,
        SIZE,
        &[Event::FilesHovered(files.clone())]
    )));
    window.frame(&[Event::FilesCancelled]);

    open_chooser(&mut window);
    assert!(!hint_painted(&scene_in(
        &mut window,
        SIZE,
        &[Event::FilesHovered(files.clone())]
    )));
    assert!(!hint_painted(&scene_in(&mut window, SIZE, &[])));
    window.frame(&[Event::FilesCancelled]);

    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(hint_painted(&scene_in(
        &mut window,
        SIZE,
        &[Event::FilesHovered(files)]
    )));
}

#[test]
fn a_file_drop_over_an_open_dialog_imports_nothing_and_the_same_drop_imports_once_it_is_closed() {
    let mut window = Window::new("guard-drop");
    window.create_project("Guard");
    let files = window.write_wavs();

    open_chooser(&mut window);
    window.frame(&[Event::FilesHovered(files.clone())]);
    window.frame(&[Event::FilesDropped(files.clone())]);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    assert!(window.wb().project().clips().is_empty());
    assert_eq!(window.wb().history().undo_len(), 0);

    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    window.frame(&[Event::FilesDropped(files)]);
    window.settle();
    assert_eq!(window.wb().project().clips().len(), 3);
    assert_eq!(window.wb().history().undo_len(), 1);
}

#[test]
fn a_file_drop_over_the_export_dialog_imports_nothing() {
    let mut window = project_with_audio("guard-drop-export");
    let clips = window.wb().project().clips().len();
    let undo = window.wb().history().undo_len();
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    let files = window.write_wavs();
    window.frame(&[Event::FilesDropped(files)]);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert_eq!(window.wb().project().clips().len(), clips);
    assert_eq!(window.wb().history().undo_len(), undo);
}

fn open_browser(window: &mut Window) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn pick_drum_kit(window: &mut Window) {
    open_browser(window);
    let layout = window.layout();
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == "Drum Kit")
        .expect("a Drum Kit row");
    let top = layout.browser.y + 28.0 + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    window.click(Point::new(
        layout.browser.x + 70.0,
        top + 22.0 + 44.0 * index as f32,
    ));
}

fn chain_with_a_browser_selection(tag: &str) -> (Window, TrackId) {
    let mut window = Window::new(tag);
    window.create_project("Guard");
    let rack = window.add_track("Drums");
    for _ in 0..CHAIN {
        window.add_drum_kit(rack);
    }
    window.open_devices();
    pick_drum_kit(&mut window);
    (window, rack)
}

fn device_cards_area(window: &mut Window) -> Rect {
    let body = device_body(window);
    let (_, rack) = purloom_ui::layout::split_top(body, 24.0);
    purloom_ui::layout::inset(rack, SPACE_1, 2.0)
}

fn visible_cards(scene: &Scene, cards_area: Rect) -> Vec<Rect> {
    let mut rects: Vec<Rect> = scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Draw::Rect {
                rect,
                radius,
                color,
            } if *color == SURFACE_PANEL
                && *radius == RADIUS_PANEL
                && cards_area.contains(rect.center())
                && rect.height >= 80.0
                && rect.width >= 100.0 =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .collect();
    rects.sort_by(|a, b| a.x.total_cmp(&b.x));
    rects.dedup();
    rects
}

fn open_the_replace_menu(window: &mut Window, size: (u32, u32), chip: usize) -> Rect {
    let cards_area = device_cards_area(window);
    // Reset horizontal scroll back to the left edge so index `chip` counts from card 0.
    for _ in 0..16 {
        window.frame_in(
            size,
            &[
                Event::PointerMoved(cards_area.center()),
                Event::Wheel {
                    at: cards_area.center(),
                    dx: 6.0,
                    dy: 0.0,
                    modifiers: Modifiers::default(),
                },
            ],
        );
    }
    let at = chip_point(window, size, chip);
    let before = panels(&scene_in(window, size, &[]));
    window.frame_in(size, &[Event::PointerMoved(at)]);
    window.frame_in(
        size,
        &[Event::ButtonPressed {
            button: Button::Secondary,
            at,
            modifiers: Modifiers::default(),
        }],
    );
    window.frame_in(
        size,
        &[Event::ButtonReleased {
            button: Button::Secondary,
            at,
        }],
    );
    let after = panels(&scene_in(window, size, &[]));
    after
        .into_iter()
        .find(|rect| !before.contains(rect))
        .unwrap_or_else(|| panic!("{size:?} chip {chip}: the replace menu did not open"))
}

fn device_body(window: &mut Window) -> Rect {
    let layout = window.layout();
    let room = if layout.dock.height > 0.0 {
        layout.dock
    } else {
        layout.page
    };
    Rect::new(
        room.x,
        room.y + 28.0,
        room.width,
        (room.height - 28.0).max(0.0),
    )
}

fn tool_row(window: &mut Window) -> Rect {
    let body = device_body(window);
    Rect::new(body.x, body.y, body.width, 24.0)
}

fn chip_point(window: &mut Window, size: (u32, u32), chip: usize) -> Point {
    let cards_area = device_cards_area(window);
    let card_w = if window.wb().device_controls().len() >= 3
        || window
            .wb()
            .device_cells()
            .as_ref()
            .is_some_and(|(cols, _)| *cols >= 3)
    {
        270.0
    } else {
        230.0
    };
    let mut target_x = cards_area.x + chip as f32 * (card_w + 8.0) + card_w * 0.5;
    for _ in 0..24 {
        if target_x <= cards_area.right() - 24.0 {
            break;
        }
        window.frame_in(
            size,
            &[
                Event::PointerMoved(cards_area.center()),
                Event::Wheel {
                    at: cards_area.center(),
                    dx: -1.0,
                    dy: 0.0,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        target_x -= 40.0;
    }
    let scene = scene_in(window, size, &[]);
    let cards = visible_cards(&scene, cards_area);
    let card = cards
        .iter()
        .min_by(|a, b| {
            (a.center().x - target_x)
                .abs()
                .total_cmp(&(b.center().x - target_x).abs())
        })
        .copied()
        .unwrap_or(Rect::new(
            target_x - 40.0,
            cards_area.y,
            80.0,
            cards_area.height,
        ));
    Point::new(
        card.center()
            .x
            .clamp(cards_area.x + 24.0, cards_area.right() - 40.0),
        card.y + 12.0,
    )
}

fn apart(a: Rect, b: Rect) -> bool {
    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
}

fn devices_of(window: &mut Window, rack: TrackId) -> Vec<(u64, bool)> {
    let tracks = window.wb().project().tracks().to_vec();
    let track = tracks.iter().find(|track| track.id == rack).unwrap();
    track
        .devices
        .iter()
        .map(|device| (device.id.0, device.enabled))
        .collect()
}

#[test]
fn the_replace_menu_opens_clear_of_the_tool_row_at_the_default_and_the_narrowest_width() {
    for size in [SIZE, NARROWEST] {
        let (mut window, _) = chain_with_a_browser_selection("guard-replace-geometry");
        window.frame_in(size, &[]);
        for chip in 0..CHAIN {
            let popup = open_the_replace_menu(&mut window, size, chip);
            let tools = tool_row(&mut window);
            assert!(
                apart(popup, tools),
                "{size:?} chip {chip}: menu {popup:?} overlaps the tool row {tools:?}"
            );
            window.frame_in(
                size,
                &[Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                }],
            );
        }
    }
}

#[test]
fn clicking_the_replace_menu_item_twice_replaces_once_and_presses_no_tool_button() {
    let (mut window, rack) = chain_with_a_browser_selection("guard-replace-double");
    for fraction in [0.1_f32, 0.35, 0.6, 0.9] {
        let devices = devices_of(&mut window, rack);
        let undo = window.wb().history().undo_len();
        let popup = open_the_replace_menu(&mut window, SIZE, 1);
        let item = Point::new(popup.x + popup.width * fraction, popup.center().y);
        window.click(item);
        window.click(item);
        assert_eq!(window.wb().dialog(), Dialog::None, "{fraction}");
        assert_eq!(window.wb().history().undo_len(), undo + 1, "{fraction}");
        assert_eq!(devices_of(&mut window, rack), devices, "{fraction}");
    }
}

#[test]
fn choosing_new_project_from_the_file_menu_with_enter_only_opens_the_chooser() {
    let mut window = Window::new("guard-new-project");
    let start = window.temp.path().to_path_buf();

    choose_file_row_with_enter(&mut window, &file_menu_rows(), "New project\u{2026}");

    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    assert!(!window.wb().studio().is_open());
    assert!(!start.join("project.purloom").exists());

    window.text("Guarded");
    window.plain(Key::Enter);
    window.settle();
    assert!(window.wb().studio().is_open());
    assert!(start.join("Guarded").join("project.purloom").is_file());
}

#[test]
fn choosing_quit_with_unsaved_changes_from_the_file_menu_with_enter_only_asks() {
    let mut window = project_with_audio("guard-quit-enter");
    assert!(window.wb().studio().is_dirty());

    choose_file_row_with_enter(&mut window, &file_menu_rows(), "Quit");

    assert_eq!(window.wb().dialog(), Dialog::Question);
    assert!(window.wb().studio().is_dirty());
    assert!(!window.wb().studio().jobs().saving);
    assert!(!window.poll());

    window.plain(Key::Enter);
    window.settle();
    assert!(!window.wb().studio().is_dirty());
}

const NO_DIALOG: &[&str] = &["Save"];

struct MenuRow {
    label: String,
    rule: bool,
}

fn file_menu_rows() -> Vec<MenuRow> {
    let registry = purloom_app::ActionRegistry::builtins();
    registry
        .menu_items("File")
        .into_iter()
        .filter_map(|desc| {
            let placement = desc.menu_path.as_ref()?;
            Some(MenuRow {
                label: desc.label.to_string(),
                rule: placement.separator_after,
            })
        })
        .collect()
}

fn row_tops(rows: &[MenuRow]) -> Vec<f32> {
    let mut y = 0.0;
    rows.iter()
        .map(|row| {
            let top = y;
            y += MENU_ROW_HEIGHT;
            if row.rule {
                y += MENU_SEPARATOR_HEIGHT;
            }
            top
        })
        .collect()
}

fn highlighted_row(scene: &Scene, popup: Rect, tops: &[f32]) -> Option<usize> {
    scene.commands().iter().find_map(|command| match command {
        Draw::Rect {
            rect,
            radius,
            color,
        } if *color == SURFACE_ACTIVE
            && *radius == RADIUS_CONTROL
            && rect.y >= popup.y
            && rect.bottom() <= popup.bottom() =>
        {
            tops.iter()
                .position(|top| (popup.y + top - rect.y).abs() < 0.5)
        }
        _ => None,
    })
}

fn key_press(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn choose_file_row_with_enter(window: &mut Window, rows: &[MenuRow], label: &str) -> String {
    choose_file_row_with(window, rows, label, &[key_press(Key::Enter)])
}

fn file_row(rows: &[MenuRow], label: &str) -> usize {
    rows.iter()
        .position(|row| row.label == label)
        .unwrap_or_else(|| panic!("the File menu has no row {label:?}"))
}

fn open_file_menu(window: &mut Window, rows: &[MenuRow]) -> (Rect, Vec<f32>) {
    let tops = row_tops(rows);
    let before = panels(&scene_in(window, SIZE, &[]));
    window.click(Point::new(24.0, 15.0));
    let opened = panels(&scene_in(window, SIZE, &[]));
    let popup = opened
        .into_iter()
        .find(|rect| !before.contains(rect))
        .expect("the File menu opened");
    let height = tops[rows.len() - 1] + MENU_ROW_HEIGHT;
    assert!(
        (popup.height - height).abs() < 1.0,
        "the drawn File menu is {} high, the rows in menus.rs make {height}",
        popup.height
    );
    (popup, tops)
}

fn downs_to_row(
    window: &mut Window,
    popup: Rect,
    tops: &[f32],
    target: usize,
    label: &str,
) -> usize {
    let mut downs = 0;
    while highlighted_row(&scene_in(window, SIZE, &[]), popup, tops) != Some(target) {
        assert!(
            downs <= tops.len(),
            "Down never reached {label:?}: is the row disabled, or did the highlight colour or radius change?"
        );
        window.plain(Key::Down);
        downs += 1;
    }
    downs
}

fn choose_file_row_with(
    window: &mut Window,
    rows: &[MenuRow],
    label: &str,
    chosen_by: &[Event],
) -> String {
    let target = file_row(rows, label);
    let (popup, tops) = open_file_menu(window, rows);
    let downs = downs_to_row(window, popup, &tops, target, label);
    window.frame(chosen_by);
    format!("{downs} Down")
}

#[derive(Debug, PartialEq)]
struct Effects {
    open: bool,
    dirty: bool,
    folder: Option<PathBuf>,
    clips: usize,
    undo: usize,
    exporting: bool,
    saving: bool,
    importing: u32,
    opening: bool,
}

fn effects(window: &mut Window) -> Effects {
    let wb = window.wb();
    let (clips, undo) = (wb.project().clips().len(), wb.history().undo_len());
    let studio = wb.studio();
    let jobs = studio.jobs();
    Effects {
        open: studio.is_open(),
        dirty: studio.is_dirty(),
        folder: studio.folder().map(|folder| folder.to_path_buf()),
        clips,
        undo,
        exporting: jobs.export.is_some(),
        saving: jobs.saving,
        importing: jobs.importing,
        opening: jobs.opening,
    }
}

struct DialogRow {
    label: &'static str,
    dialog: Dialog,
    project: bool,
}

#[test]
fn every_file_menu_row_that_opens_a_dialog_only_opens_it_when_chosen_with_enter() {
    let rows = file_menu_rows();
    let table = [
        DialogRow {
            label: "New project\u{2026}",
            dialog: Dialog::Chooser,
            project: false,
        },
        DialogRow {
            label: "Open project\u{2026}",
            dialog: Dialog::Chooser,
            project: false,
        },
        DialogRow {
            label: "Import audio\u{2026}",
            dialog: Dialog::Chooser,
            project: true,
        },
        DialogRow {
            label: "Export audio\u{2026}",
            dialog: Dialog::Export,
            project: true,
        },
        DialogRow {
            label: "Add Audio to Project Media\u{2026}",
            dialog: Dialog::Chooser,
            project: true,
        },
        DialogRow {
            label: "Project Settings\u{2026}",
            dialog: Dialog::ProjectSettings,
            project: true,
        },
        DialogRow {
            label: "Preferences\u{2026}",
            dialog: Dialog::Preferences,
            project: false,
        },
        DialogRow {
            label: "Quit",
            dialog: Dialog::Question,
            project: true,
        },
    ];
    for row in &rows {
        assert!(
            table.iter().any(|case| case.label == row.label)
                || NO_DIALOG.contains(&row.label.as_str()),
            "the File menu has a row the table does not know: {:?}",
            row.label
        );
    }
    let mut failures = Vec::new();
    for case in &table {
        let mut window = if case.project {
            project_with_audio("guard-file-rows")
        } else {
            Window::new("guard-file-rows")
        };
        let start = window.temp.path().to_path_buf();
        let older = path_in(&window, "Guard/mixdown.wav");
        if case.project {
            fs::write(&older, OLDER).unwrap();
        }
        let first = effects(&mut window);
        let how = choose_file_row_with_enter(&mut window, &rows, case.label);
        let dialog = window.wb().dialog();
        let after = effects(&mut window);
        let exited = window.poll();
        let mut wrong = Vec::new();
        if dialog != case.dialog {
            wrong.push(format!("dialog is {dialog:?}, wanted {:?}", case.dialog));
        }
        if after != first {
            wrong.push(format!("state changed: {first:?} -> {after:?}"));
        }
        if exited {
            wrong.push("the window asked to exit".to_owned());
        }
        if !case.project && start.join("project.purloom").exists() {
            wrong.push("a project file was written into the start directory".to_owned());
        }
        if case.project && fs::read(&older).unwrap() != OLDER {
            wrong.push("mixdown.wav changed".to_owned());
        }
        if !wrong.is_empty() {
            failures.push(format!("{:?} ({how}): {}", case.label, wrong.join("; ")));
        }
    }
    for label in NO_DIALOG {
        let mut window = project_with_audio("guard-file-rows");
        choose_file_row_with_enter(&mut window, &rows, label);
        let dialog = window.wb().dialog();
        if dialog != Dialog::None {
            failures.push(format!("{label:?}: dialog is {dialog:?}, wanted None"));
        }
        window.settle();
    }
    assert!(
        failures.is_empty(),
        "rows that acted on the Enter that chose them:\n{}",
        failures.join("\n")
    );
}

fn space_text() -> Event {
    Event::Text(" ".to_owned())
}

#[test]
fn a_space_that_chooses_export_audio_does_not_blank_the_path_and_a_second_space_does() {
    let rows = file_menu_rows();
    let export = "Export audio\u{2026}";
    let space = key_press(Key::Space);
    let cases: [(&str, Vec<Event>, Vec<Event>, bool); 3] = [
        (
            "Text in its own frame",
            vec![space.clone()],
            vec![space_text()],
            true,
        ),
        (
            "Key and Text in one batch",
            vec![space.clone(), space_text()],
            vec![],
            true,
        ),
        (
            "a second real Space",
            vec![space.clone(), space_text(), space.clone(), space_text()],
            vec![],
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (name, chosen_by, then, path_kept) in cases {
        let mut window = project_with_audio("guard-export-space");
        choose_file_row_with(&mut window, &rows, export, &chosen_by);
        if !then.is_empty() {
            window.frame(&then);
        }
        window.plain(Key::Enter);
        let exporting = window.wb().studio().jobs().export.is_some();
        let problem = window.wb().export_problem().map(str::to_owned);
        if exporting != path_kept || problem.is_some() == path_kept {
            failures.push(format!(
                "{name}: exporting {exporting}, problem {problem:?}, wanted the path {}",
                if path_kept {
                    "kept"
                } else {
                    "blanked by the second Space"
                }
            ));
        }
        window.settle();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const CONTENT_SOURCE: &str = include_str!("../src/content.rs");

fn max_chunks() -> usize {
    let declaration = "const MAX_CHUNKS: usize = ";
    let at = CONTENT_SOURCE
        .find(declaration)
        .unwrap_or_else(|| panic!("content.rs no longer declares `{declaration}<number>;`"));
    let rest = &CONTENT_SOURCE[at + declaration.len()..];
    let end = rest
        .find(';')
        .unwrap_or_else(|| panic!("`{declaration}` in content.rs has no closing `;`"));
    let text = rest[..end].trim();
    text.parse()
        .unwrap_or_else(|_| panic!("`{declaration}{text}` in content.rs is not a number"))
}

fn presses_ending_on_row(
    window: &mut Window,
    rows: &[MenuRow],
    label: &str,
    count: usize,
) -> Vec<Event> {
    let target = file_row(rows, label);
    let (popup, tops) = open_file_menu(window, rows);
    let downs = downs_to_row(window, popup, &tops, target, label);
    window.plain(Key::Escape);
    assert!(
        count >= downs,
        "{label:?} takes {downs} Down, more than the {count} presses asked for"
    );
    let mut presses = vec![key_press(Key::Down); count - downs];
    presses.push(key_press(Key::Home));
    presses.extend(vec![key_press(Key::Down); downs - 1]);

    let (popup, tops) = open_file_menu(window, rows);
    window.frame(&presses);
    let highlighted = highlighted_row(&scene_in(window, SIZE, &[]), popup, &tops);
    assert_eq!(
        highlighted,
        Some(target),
        "{count} presses without a Space must leave the highlight on {label:?}"
    );
    window.plain(Key::Escape);
    presses
}

#[test]
fn a_space_that_chooses_export_audio_at_the_chunk_limit_does_not_blank_the_path_and_a_second_space_does(
) {
    let rows = file_menu_rows();
    let export = "Export audio\u{2026}";
    let space = key_press(Key::Space);
    let limit = max_chunks();
    let cases: [(&str, usize, Vec<Event>, bool); 4] = [
        (
            "Space is the chunk before the limit",
            limit - 1,
            vec![space_text()],
            true,
        ),
        (
            "Space is the last chunk that fits",
            limit,
            vec![space_text()],
            true,
        ),
        (
            "Space is the first chunk past the limit",
            limit + 1,
            vec![space_text()],
            true,
        ),
        (
            "a second real Space after the last chunk that fits",
            limit,
            vec![space_text(), space.clone(), space_text()],
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (name, position, after, path_kept) in cases {
        let mut window = project_with_audio("guard-export-chunks");
        let mut events = presses_ending_on_row(&mut window, &rows, export, position - 1);
        events.push(space.clone());
        events.extend(after);
        open_file_menu(&mut window, &rows);
        window.frame(&events);
        window.frame(&[]);
        window.plain(Key::Enter);
        let exporting = window.wb().studio().jobs().export.is_some();
        let problem = window.wb().export_problem().map(str::to_owned);
        if exporting != path_kept || problem.is_some() == path_kept {
            failures.push(format!(
                "{name}: exporting {exporting}, problem {problem:?}, wanted the path {}",
                if path_kept {
                    "kept"
                } else {
                    "blanked by the second Space"
                }
            ));
        }
        window.settle();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_space_that_chooses_rename_does_not_blank_the_name_and_a_second_space_does() {
    let space = key_press(Key::Space);
    let cases: [(&str, Vec<Event>, bool); 3] = [
        ("Text in its own frame", vec![], true),
        ("Key and Text in one batch", vec![space_text()], true),
        (
            "a second real Space",
            vec![space_text(), space.clone(), space_text()],
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (name, after, name_kept) in cases {
        let mut window = Window::new("guard-rename-space");
        window.create_project("Guard");
        window.add_track("Drums");
        let undo = window.wb().history().undo_len();
        let at = window.track_header_point(0);
        window.right_click(at);
        window.plain(Key::Down);
        let mut batch = vec![space.clone()];
        batch.extend(after.iter().cloned());
        window.frame(&batch);
        assert!(window.wb().studio().editor().renaming().is_some(), "{name}");
        if after.is_empty() {
            window.text(" ");
        }
        window.plain(Key::Enter);
        let renaming = window.wb().studio().editor().renaming().is_some();
        let names: Vec<String> = window
            .wb()
            .project()
            .tracks()
            .iter()
            .map(|track| track.name.clone())
            .collect();
        let unchanged = names == ["Drums"] && window.wb().history().undo_len() == undo;
        if renaming == name_kept || !unchanged {
            failures.push(format!(
                "{name}: still renaming {renaming}, names {names:?}, wanted the commit {}",
                if name_kept {
                    "accepted"
                } else {
                    "refused because the second Space blanked it"
                }
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
