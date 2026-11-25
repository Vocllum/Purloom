mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;

use purloom_app::Dialog;
use purloom_gfx::Point;
use purloom_ui::Key;
use window_rig::{path_in, Window};

const OLDER: &[u8] = b"older export";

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
