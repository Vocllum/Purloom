mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::path::Path;
use std::thread;
use std::time::Instant;

use purloom_app::lifecycle::Choice;
use purloom_app::Dialog;
use purloom_core::{Meter, Tick};
use purloom_gfx::Point;
use purloom_ui::{Event, Key, Modifiers};
use window_rig::{path_in, primary, Window, WATCHDOG};

const TEMPO_X: f32 = 450.0;
const SIGNATURE_X: f32 = 554.0;

fn field_point(window: &mut Window, offset: f32) -> Point {
    let transport = window.layout().transport;
    Point::new(
        transport.x + offset,
        transport.y + (transport.height - 1.0) / 2.0,
    )
}

fn select_field(window: &mut Window, at: Point) {
    window.click(at);
    assert!(window.ui.wants_keyboard());
    window.key(Key::A, primary());
}

fn edit_field(window: &mut Window, offset: f32, text: &str) {
    let at = field_point(window, offset);
    select_field(window, at);
    window.text(text);
    window.plain(Key::Enter);
}

fn transport_values(window: &mut Window) -> (u32, Meter) {
    let project = window.wb().project();
    (
        project.tempo_map().tempo_at(Tick::ZERO).milli_bpm(),
        project.meter_map().meter_at(Tick::ZERO),
    )
}

fn history_depth(window: &mut Window) -> (usize, usize) {
    let history = window.wb().history();
    (history.undo_len(), history.redo_len())
}

fn key_down(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn chunk_prefix() -> Vec<Event> {
    vec![key_down(Key::Other(0)); 15]
}

fn queue_digit(window: &mut Window, at: Point, digit: Key, text: &str, submit: bool) {
    select_field(window, at);
    window.wait(0.5);
    let focus = window.ui.focused();
    let before = history_depth(window);
    let mut events = chunk_prefix();
    events.extend([key_down(digit), Event::Text(text.to_owned())]);
    if submit {
        events.push(key_down(Key::Enter));
    }
    window.frame(&events);
    assert_eq!(window.ui.focused(), focus);
    assert_eq!(history_depth(window), before);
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

fn open_replacement(window: &mut Window, folder: &Path) {
    let old = window.wb().studio().generation();
    window.wb().open_in_background(folder.to_path_buf());
    poll_open(window);
    assert_ne!(window.wb().studio().generation(), old);
    assert_eq!(window.wb().folder(), folder);
}

fn click_and_submit(window: &mut Window, at: Point) {
    window.frame(&[
        Event::PointerMoved(at),
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at },
        key_down(Key::Enter),
    ]);
}

#[test]
fn an_old_bpm_digit_cannot_extend_the_replacement_projects_bpm() {
    let mut window = Window::new("tempo-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("tempo-backlog-replacement");
    replacement.create_project("B");
    edit_field(&mut replacement, TEMPO_X, "12");
    replacement.key(Key::S, primary());
    replacement.settle();
    assert!(!replacement.wb().studio().is_dirty());

    let at = field_point(&mut window, TEMPO_X);
    queue_digit(&mut window, at, Key::Digit0, "0", false);
    open_replacement(&mut window, &path_in(&replacement, "B"));
    let expected = (12_000, Meter::COMMON);
    assert_eq!(transport_values(&mut window), expected);
    let (undo, redo) = history_depth(&mut window);

    click_and_submit(&mut window, at);
    assert_eq!(
        (transport_values(&mut window), history_depth(&mut window)),
        (expected, (undo, redo)),
    );

    edit_field(&mut window, TEMPO_X, "137");
    assert_eq!(transport_values(&mut window), (137_000, expected.1));
    assert_eq!(history_depth(&mut window), (undo + 1, redo));
}

#[test]
fn an_old_signature_digit_cannot_extend_the_replacement_projects_denominator() {
    let mut window = Window::new("signature-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("signature-backlog-replacement");
    replacement.create_project("B");
    edit_field(&mut replacement, SIGNATURE_X, "3/1");
    replacement.key(Key::S, primary());
    replacement.settle();
    assert!(!replacement.wb().studio().is_dirty());

    let at = field_point(&mut window, SIGNATURE_X);
    queue_digit(&mut window, at, Key::Digit6, "6", false);
    open_replacement(&mut window, &path_in(&replacement, "B"));
    let expected = (120_000, Meter::new(3, 1).unwrap());
    assert_eq!(transport_values(&mut window), expected);
    let (undo, redo) = history_depth(&mut window);

    click_and_submit(&mut window, at);
    assert_eq!(
        (transport_values(&mut window), history_depth(&mut window)),
        (expected, (undo, redo)),
    );

    edit_field(&mut window, SIGNATURE_X, "7/8");
    assert_eq!(
        transport_values(&mut window),
        (expected.0, Meter::new(7, 8).unwrap()),
    );
    assert_eq!(history_depth(&mut window), (undo + 1, redo));
}

#[test]
fn replacement_keeps_the_pointer_release_but_discards_the_queued_save_key() {
    let mut window = Window::new("release-backlog-source");
    window.create_project("A");
    let mut replacement = Window::new("release-backlog-replacement");
    replacement.create_project("B");

    let at = field_point(&mut window, TEMPO_X);
    let mut events = chunk_prefix();
    events.extend([
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        key_down(Key::Digit0),
        Event::PointerReleased { at },
        Event::Key {
            key: Key::S,
            pressed: true,
            repeat: false,
            modifiers: primary(),
        },
    ]);
    window.frame(&events);
    assert!(window.ui.is_dragging());
    open_replacement(&mut window, &path_in(&replacement, "B"));
    assert!(window.ui.is_dragging());

    window.frame(&[]);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().studio().jobs().saving);
}

#[test]
fn cancelled_and_failed_opens_keep_the_current_projects_queued_input_in_order() {
    for cancel in [true, false] {
        let mut window = Window::new("unchanged-generation-backlog");
        window.create_project("A");
        let source = path_in(&window, "A");
        let target = if cancel {
            edit_field(&mut window, TEMPO_X, "125");
            assert!(window.wb().studio().is_dirty());
            source.clone()
        } else {
            path_in(&window, "Missing")
        };
        let old = window.wb().studio().generation();
        let at = field_point(&mut window, TEMPO_X);
        queue_digit(&mut window, at, Key::Digit1, "137", true);
        let (undo, redo) = history_depth(&mut window);

        window.wb().open_in_background(target);
        if cancel {
            assert_eq!(window.wb().dialog(), Dialog::Question);
            window.wb().answer(Choice::Cancel);
        } else {
            poll_open(&mut window);
        }
        assert_eq!(window.wb().dialog(), Dialog::None);
        assert_eq!(window.wb().studio().generation(), old);
        assert_eq!(window.wb().folder(), source.as_path());

        window.frame(&[]);
        assert_eq!(transport_values(&mut window).0, 137_000, "cancel={cancel}");
        assert_eq!(history_depth(&mut window), (undo + 1, redo));
    }
}

#[test]
fn bpm_field_edits_survive_save_and_reopen() {
    let mut window = Window::new("bpm-save-source");
    window.create_project("Tempo");
    assert_eq!(transport_values(&mut window).0, 120_000);

    edit_field(&mut window, TEMPO_X, "137.125");
    assert_eq!(transport_values(&mut window).0, 137_125);
    assert!(window.wb().studio().is_dirty());
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());

    let folder = path_in(&window, "Tempo");
    let mut reopened = Window::new("bpm-save-reopened");
    reopened.frame(&[Event::FilesDropped(vec![folder.clone()])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    assert_eq!(reopened.wb().folder(), folder.as_path());
    assert_eq!(transport_values(&mut reopened).0, 137_125);
}
