mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::path::Path;
use std::thread;
use std::time::Instant;

use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{CONTROL_STANDARD, SPACE_2, SPACE_3, TEXT_13, TEXT_PRIMARY};
use purloom_ui::{Event, ImeEvent, Key, Modifiers};
use window_rig::{Window, SIZE, WATCHDOG};

fn open_replacement(window: &mut Window, folder: &Path) {
    let old = window.wb().studio().generation();
    window.wb().open_in_background(folder.to_path_buf());
    assert!(window.wb().studio().jobs().opening);
    let deadline = Instant::now() + WATCHDOG;
    while window.wb().studio().jobs().opening {
        assert!(!window.poll());
        assert!(Instant::now() < deadline, "the open never completed");
        thread::yield_now();
    }
    assert_ne!(window.wb().studio().generation(), old);
    assert_eq!(window.wb().folder(), folder);
}

fn after_chunk_budget(events: impl IntoIterator<Item = Event>) -> Vec<Event> {
    let boundary = Event::Key {
        key: Key::Other(0),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    std::iter::repeat_n(boundary, 16).chain(events).collect()
}

fn browser_query(window: &mut Window) -> Rect {
    let band = window.layout().pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    let browser = window.layout().browser;
    assert!(browser.width > 2.0 * SPACE_3);
    Rect::new(
        browser.x + SPACE_3,
        browser.y + 2.0 * SPACE_2 + TEXT_13.line_height,
        browser.width - 2.0 * SPACE_3,
        CONTROL_STANDARD,
    )
}

fn preedit(text: &str) -> Event {
    Event::Ime(ImeEvent::Preedit {
        text: text.to_owned(),
        cursor: None,
    })
}

fn draw(window: &mut Window, events: &[Event]) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, events)
}

fn shows_preedit(scene: &Scene, query: Rect) -> bool {
    scene.commands().iter().any(|command| {
        matches!(command, Command::Rect { rect, color, .. }
            if *color == TEXT_PRIMARY && rect.height == 1.0 && rect.width > 2.0
                && query.contains(rect.center()))
    })
}

#[test]
fn an_empty_old_preedit_clears_a_field_that_keeps_focus() {
    let mut window = Window::new("preedit-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("preedit-backlog-replacement");
    replacement.create_project("B");
    let folder = replacement.wb().folder().to_path_buf();

    let query = browser_query(&mut window);
    window.click(query.center());
    window.text("Basic");
    let field = window.ui.ime_request().unwrap().field;
    assert_eq!(window.ui.focused(), Some(field));
    assert!(shows_preedit(&draw(&mut window, &[preedit("old")]), query));

    let queued = after_chunk_budget([
        preedit(""),
        preedit("stale"),
        Event::Ime(ImeEvent::Commit("stale".to_owned())),
        Event::Text("stale".to_owned()),
    ]);
    assert!(shows_preedit(&draw(&mut window, &queued), query));
    open_replacement(&mut window, &folder);
    assert!(!shows_preedit(&draw(&mut window, &[]), query));
    assert_eq!(window.ui.focused(), Some(field));
    assert_eq!(window.ui.ime_request().unwrap().field, field);
    let names: Vec<_> = window
        .wb()
        .browser_entries()
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["Basic Synth"]);
}
