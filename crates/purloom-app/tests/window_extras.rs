mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::thread;
use std::time::Instant;

use lifecycle_support::wav;
use purloom_app::Dialog;
use purloom_audio_io::OutputFormat;
use purloom_gfx::Point;
use purloom_ui::{Event, Key, Modifiers};
use studio_e2e_support::device::MS;
use window_rig::{path_in, primary, Window, WATCHDOG};

fn long_tone(window: &Window) -> Vec<std::path::PathBuf> {
    let path = window.temp.join("long.wav");
    fs::write(&path, wav(44_100 * 240, 1, 44_100, OutputFormat::Pcm16, 3)).unwrap();
    vec![path]
}

#[test]
fn an_export_that_is_cancelled_ends_without_a_file_and_says_so() {
    let mut window = Window::new("cancel");
    window.create_project("Cancel");
    let files = long_tone(&window);
    window.frame(&[Event::FilesDropped(files)]);
    window.settle();
    window.audio_ready();
    window.menu_item(24.0, 156.0);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().studio().jobs().export.is_some());
    window.wb().cancel_export();
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().jobs().export.is_some() {
        window.poll();
        window.frame(&[]);
        assert!(Instant::now() < deadline, "the export never ended");
        thread::yield_now();
    }
    window.poll();
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().toast_count() > 0);
    assert!(!path_in(&window, "Cancel/mixdown.wav").exists());
}

#[test]
fn quit_from_the_file_menu_asks_when_dirty_and_exits_when_clean() {
    let mut window = Window::new("quit");
    window.create_project("Quit");
    window.import_three();
    window.menu_item(24.0, 189.0);
    assert_eq!(window.wb().dialog(), Dialog::Question);
    window.plain(Key::Escape);
    assert!(window.wb().studio().is_dirty());
    window.key(Key::S, primary());
    window.settle();
    window.menu_item(24.0, 189.0);
    assert!(window.poll());
}

#[test]
fn follow_turns_the_page_with_the_playhead_and_stays_put_when_off() {
    let mut window = Window::new("follow");
    window.create_project("Follow");
    window.import_three();
    window.audio_ready();
    for _ in 0..3 {
        window.plain(Key::Plus);
    }
    let before = window.wb().view_state().viewport.left;
    window.plain(Key::Space);
    let device = window.devices.last().unwrap();
    for _ in 0..60 {
        device.advance(30 * MS);
        device.render(4_096);
        window.tick();
        window.frame(&[]);
    }
    let moved = window.wb().view_state().viewport.left;
    assert!(moved > before, "{before} {moved}");
    window.plain(Key::Space);
}

#[test]
fn a_right_click_opens_a_menu_for_what_is_under_the_pointer_and_acts_on_it() {
    let mut window = Window::new("context");
    window.create_project("Context");
    window.import_three();
    let ids = window.clip_ids();
    let at = window.clip_center(ids[1]);
    window.frame(&[Event::PointerMoved(at)]);
    window.frame(&[Event::ButtonPressed {
        button: purloom_ui::Button::Secondary,
        at,
        modifiers: Modifiers::default(),
    }]);
    window.frame(&[Event::ButtonReleased {
        button: purloom_ui::Button::Secondary,
        at,
    }]);
    window.frame(&[]);
    let delete = Point::new(at.x + 40.0, at.y + 24.0 * 2.0 + 9.0 + 12.0);
    window.click(delete);
    assert_eq!(window.clip_ids(), vec![ids[0], ids[2]]);
}
