mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;

use purloom_app::{ActionId, ActionRegistry, AppAction};
use purloom_core::{save_to_string, ClipId, Command, Meter, Tick};
use purloom_ui::timeline::{fit_scale, Viewport};
use purloom_ui::Key;
use studio_e2e_support::device::MS;
use window_rig::{path_in, primary, Window};

fn viewport(window: &mut Window) -> Viewport {
    window.wb().view_state().viewport
}

fn whole_song(window: &mut Window, end: Tick) -> Viewport {
    let width = f64::from(window.arrangement().layout.rows.width);
    assert!(width > 0.0);
    Viewport {
        left: 0.0,
        scale: fit_scale(end.0 as f64, width),
    }
}

fn fit_from_menu(window: &mut Window) {
    assert!(window.wb().run_menu_item("View", "Zoom to fit"));
}

#[test]
fn menu_fits_the_current_song_and_width_without_editing_the_project() {
    let mut window = Window::new("zoom-fit-project");
    window.create_project("Song");
    let track = window.add_track("Keys");
    let bar = Meter::COMMON.bar().0;
    let clip = window.edit(Command::AddNoteClip {
        track,
        start: Tick(2 * bar),
        length: Tick(14 * bar),
    });
    let clip = ClipId(clip.changes.created[0]);
    let end = Tick(16 * bar);
    let generation = window.wb().studio().generation();
    window.wb().set_tempo("121", generation);
    assert!(window.wb().undo().changed);
    window.key(Key::A, primary());
    window.plain(Key::Plus);
    let original_width = window.arrangement().layout.rows.width;
    let size = (1_040, 720);
    window.frame_in(size, &[]);
    assert!(window.arrangement().layout.rows.width < original_width);
    let expected = whole_song(&mut window, end);
    let zoomed = viewport(&mut window);
    assert!(zoomed.left > 0.0 && zoomed.scale > expected.scale);

    let project = save_to_string(window.wb().project());
    let selection = window.wb().editor().selection().clone();
    let edits = window.wb().studio().edits();
    let undo = window.wb().history().undo_len();
    let redo = window.wb().history().redo_len();
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    assert!(undo > 0 && redo > 0);
    assert!(window.wb().studio().is_dirty());

    for _ in 0..2 {
        fit_from_menu(&mut window);
        window.frame_in(size, &[]);
        assert_eq!(viewport(&mut window), expected);
    }
    assert_eq!(save_to_string(window.wb().project()), project);
    assert_eq!(window.wb().editor().selection(), &selection);
    assert_eq!(window.wb().selected_note_clips(), [clip]);
    assert_eq!(window.wb().studio().edits(), edits);
    assert_eq!(window.wb().history().undo_len(), undo);
    assert_eq!(window.wb().history().redo_len(), redo);
    assert!(window.wb().studio().is_dirty());

    window.frame(&[]);
    fit_from_menu(&mut window);
    let save_fit = viewport(&mut window);
    window.plain(Key::Plus);
    let before_save = viewport(&mut window);
    assert!(before_save.scale > save_fit.scale);
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    assert_eq!(viewport(&mut window), before_save);

    let mut reopened = Window::new("zoom-fit-reopened");
    reopened.wb().open_in_background(path_in(&window, "Song"));
    reopened.settle();
    assert_eq!(save_to_string(reopened.wb().project()), project);
    assert!(reopened.wb().selected_note_clips().is_empty());
    let reopened_fit = whole_song(&mut reopened, end);
    assert_ne!(reopened_fit, before_save);
    assert_eq!(viewport(&mut reopened), reopened_fit);
}

#[test]
fn empty_project_fits_by_menu_and_an_opt_in_shortcut() {
    let mut window = Window::new("zoom-fit-empty");
    window.create_project("Empty");
    let expected = whole_song(&mut window, Tick(4 * Meter::COMMON.bar().0));

    window.plain(Key::Plus);
    let zoomed = viewport(&mut window);
    assert!(zoomed.scale > expected.scale);
    fit_from_menu(&mut window);
    assert_eq!(viewport(&mut window), expected);

    let path = window.temp.join("shortcuts.json");
    let defaults = ActionRegistry::load_shortcuts(&path).unwrap();
    let zoom_fit = ActionId::from_app_action(AppAction::ZoomFit).unwrap();
    assert!(defaults.effective_triggers(&zoom_fit).is_empty());
    window.wb().apply_registry(defaults);
    window.plain(Key::Plus);
    window.plain(Key::J);
    assert_eq!(viewport(&mut window), zoomed);

    fs::write(
        &path,
        r#"{"version":1,"bindings":[{"command":"zoom_fit","keys":["J"]}]}"#,
    )
    .unwrap();
    window
        .wb()
        .apply_registry(ActionRegistry::load_shortcuts(path).unwrap());
    window.plain(Key::J);
    assert_eq!(viewport(&mut window), expected);
    assert!(!window.wb().studio().is_dirty());
}

#[test]
fn zoom_to_fit_keeps_playback_and_follow_running() {
    let mut window = Window::new("zoom-fit-playing");
    window.create_project("Playing");
    window.import_three();
    window.audio_ready();
    let end = Tick(4 * Meter::COMMON.bar().0);
    let expected = whole_song(&mut window, end);
    assert!(window.wb().following());
    window.plain(Key::Plus);
    assert!(viewport(&mut window).scale > expected.scale);

    window.plain(Key::Space);
    let device = window.devices.last().unwrap();
    device.advance(30 * MS);
    device.render(4_096);
    window.tick();
    let before = window.wb().studio().audio().unwrap().clone();
    assert!(before.playing && before.position.0 > 0);

    fit_from_menu(&mut window);
    assert_eq!(viewport(&mut window), expected);
    device.advance(30 * MS);
    device.render(4_096);
    window.tick();
    window.frame(&[]);
    let after = window.wb().studio().audio().unwrap();
    assert!(after.playing && after.position > before.position && after.position < end);
    assert!(window.wb().following());
    assert_eq!(viewport(&mut window), expected);
}
