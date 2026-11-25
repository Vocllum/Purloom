mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;

use purloom_app::Dialog;
use purloom_core::TrackId;
use purloom_gfx::{Command as Draw, Point, Rect, Scene};
use purloom_ui::theme::{ACCENT_SELECTION, RADIUS_PANEL, SURFACE_RAISED};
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

fn choose_export_with_the_keyboard(window: &mut Window) {
    window.click(Point::new(24.0, 15.0));
    for _ in 0..5 {
        window.plain(Key::Down);
    }
    window.plain(Key::Enter);
}

#[test]
fn choosing_export_audio_from_the_file_menu_with_enter_only_opens_the_dialog() {
    let mut window = project_with_audio("guard-export-enter");
    let old = path_in(&window, "Guard/mixdown.wav");
    fs::write(&old, OLDER).unwrap();

    choose_export_with_the_keyboard(&mut window);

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
    let band = window.layout().pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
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
    let top = layout.browser.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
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

fn open_the_replace_menu(window: &mut Window, size: (u32, u32), chip: usize) -> Rect {
    let before = panels(&scene_in(window, size, &[]));
    let at = chip_point(window, chip);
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
    purloom_ui::views::dock_body(room)
}

fn tool_row(window: &mut Window) -> Rect {
    let body = device_body(window);
    Rect::new(body.x, body.y + 32.0, body.width, 28.0)
}

fn chip_point(window: &mut Window, chip: usize) -> Point {
    let body = device_body(window);
    let gaps = 4.0 * (CHAIN - 1) as f32;
    let width = ((body.width - gaps) / CHAIN as f32).clamp(64.0, 150.0);
    Point::new(
        body.x + chip as f32 * (width + 4.0) + width / 2.0,
        body.y + 14.0,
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

    window.click(Point::new(24.0, 15.0));
    window.plain(Key::Down);
    window.plain(Key::Enter);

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

    window.click(Point::new(24.0, 15.0));
    for _ in 0..7 {
        window.plain(Key::Down);
    }
    window.plain(Key::Enter);

    assert_eq!(window.wb().dialog(), Dialog::Question);
    assert!(window.wb().studio().is_dirty());
    assert!(!window.wb().studio().jobs().saving);
    assert!(!window.poll());

    window.plain(Key::Enter);
    window.settle();
    assert!(!window.wb().studio().is_dirty());
}
