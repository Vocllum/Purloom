mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;

use purloom_app::Dialog;
use purloom_gfx::{Command as Draw, Point, Scene};
use purloom_ui::theme::ACCENT_SELECTION;
use purloom_ui::{Event, Key};
use window_rig::{path_in, Window, SIZE};

const OLDER: &[u8] = b"older export";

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
