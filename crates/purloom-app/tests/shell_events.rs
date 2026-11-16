use std::path::PathBuf;
use std::time::{Duration, Instant};

use purloom_app::{blit, cursor_icon, logical_size, pace, poll_instant, xrgb};
use purloom_app::{KeyInput, Pacing, Translator};
use purloom_gfx::{rasterize, Color, Point, Rect, Scene};
use purloom_ui::theme::SHELL_BASE;
use purloom_ui::{Button, CursorIcon, Event, ImeEvent, Key, Modifiers, TextSystem, Ui, WidgetId};
use winit::dpi::PhysicalPosition;
use winit::event::MouseButton::{Back, Forward, Left, Middle, Other, Right};
use winit::event::{DeviceId, ElementState, Ime, Modifiers as WinitModifiers, MouseButton};
use winit::event::{MouseScrollDelta as Delta, TouchPhase, WindowEvent};
use winit::keyboard::{Key as WinitKey, KeyCode as C, ModifiersState, NamedKey as N};
use winit::keyboard::{NativeKey, NativeKeyCode, PhysicalKey};
use winit::window::CursorIcon as WinitCursor;

const DEVICE: DeviceId = DeviceId::dummy();

enum Step {
    Win(WindowEvent),
    Keyboard(KeyInput),
    Synthetic(KeyInput),
    Scale(f64),
    Flush,
}

use Step::{Flush, Keyboard, Scale, Synthetic, Win};

fn run(translator: &mut Translator, step: Step, out: &mut Vec<Event>) {
    match step {
        Win(event) => translator.window_event(&event),
        Keyboard(input) => translator.key(&input, false),
        Synthetic(input) => translator.key(&input, true),
        Scale(scale) => translator.set_scale(scale),
        Flush => translator.flush(out),
    }
}

fn play(steps: Vec<Step>) -> Vec<Event> {
    let mut translator = Translator::new();
    let mut events = Vec::new();
    for step in steps {
        run(&mut translator, step, &mut events);
    }
    translator.flush(&mut events);
    events
}

fn moved(x: f64, y: f64) -> Step {
    Win(WindowEvent::CursorMoved {
        device_id: DEVICE,
        position: PhysicalPosition::new(x, y),
    })
}

fn click(state: ElementState, button: MouseButton) -> Step {
    Win(WindowEvent::MouseInput {
        device_id: DEVICE,
        state,
        button,
    })
}

fn scroll(delta: Delta) -> Step {
    Win(WindowEvent::MouseWheel {
        device_id: DEVICE,
        delta,
        phase: TouchPhase::Moved,
    })
}

fn press(button: MouseButton) -> Step {
    click(ElementState::Pressed, button)
}
fn release(button: MouseButton) -> Step {
    click(ElementState::Released, button)
}
fn mods(state: ModifiersState) -> Step {
    Win(WindowEvent::ModifiersChanged(WinitModifiers::from(state)))
}
fn leave() -> Step {
    Win(WindowEvent::CursorLeft { device_id: DEVICE })
}
fn enter() -> Step {
    Win(WindowEvent::CursorEntered { device_id: DEVICE })
}
fn focus(gained: bool) -> Step {
    Win(WindowEvent::Focused(gained))
}
fn ime(event: Ime) -> Step {
    Win(WindowEvent::Ime(event))
}
fn preedit(text: &str) -> Step {
    ime(Ime::Preedit(text.to_owned(), None))
}
fn hover(name: &str) -> Step {
    Win(WindowEvent::HoveredFile(PathBuf::from(name)))
}
fn drop_file(name: &str) -> Step {
    Win(WindowEvent::DroppedFile(PathBuf::from(name)))
}
fn at(x: f32, y: f32) -> Point {
    Point::new(x, y)
}
fn down(at: Point, modifiers: Modifiers) -> Event {
    Event::PointerPressed { at, modifiers }
}

fn spelled(button: Button, at: Point, modifiers: Modifiers) -> Event {
    Event::ButtonPressed {
        button,
        at,
        modifiers,
    }
}

fn wheel(at: Point, dx: f32, dy: f32, modifiers: Modifiers) -> Event {
    Event::Wheel {
        at,
        dx,
        dy,
        modifiers,
    }
}

fn key_event(key: Key, pressed: bool, repeat: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        pressed,
        repeat,
        modifiers,
    }
}

fn input(logical: WinitKey, unmodified: WinitKey, physical: C) -> KeyInput {
    KeyInput {
        logical,
        unmodified,
        physical: PhysicalKey::Code(physical),
        text: None,
        pressed: true,
        repeat: false,
    }
}

fn named(name: N, code: C) -> KeyInput {
    input(WinitKey::Named(name), WinitKey::Named(name), code)
}

fn chars(logical: &str, unmodified: &str, code: C) -> KeyInput {
    let key = |text: &str| WinitKey::Character(text.into());
    input(key(logical), key(unmodified), code)
}

fn typed_as(text: &str, unmodified: &str) -> KeyInput {
    let text_field = Some(text.into());
    KeyInput {
        text: text_field,
        ..chars(text, unmodified, C::KeyA)
    }
}

fn typed(text: &str) -> KeyInput {
    typed_as(text, text)
}

fn key_of(input: KeyInput) -> Key {
    match play(vec![Keyboard(input)]).as_slice() {
        [Event::Key { key, .. }, ..] => *key,
        other => panic!("no key event in {other:?}"),
    }
}

fn texts(events: &[Event]) -> String {
    let text = |event: &Event| match event {
        Event::Text(text) => text.clone(),
        _ => String::new(),
    };
    events.iter().map(text).collect()
}

#[test]
fn the_three_buttons_map_to_the_primary_shorthand_or_the_spelled_out_events() {
    let (here, none) = (at(30.0, 20.0), Modifiers::default());
    let up = |button| Event::ButtonReleased { button, at: here };
    let rows = [
        (Left, down(here, none), Event::PointerReleased { at: here }),
        (
            Right,
            spelled(Button::Secondary, here, none),
            up(Button::Secondary),
        ),
        (
            Middle,
            spelled(Button::Middle, here, none),
            up(Button::Middle),
        ),
    ];
    for (button, pressed, released) in rows {
        let events = play(vec![moved(30.0, 20.0), press(button), release(button)]);
        assert_eq!(events, [Event::PointerMoved(here), pressed, released]);
    }
    for button in [Back, Forward, Other(9)] {
        assert!(play(vec![press(button), release(button)]).is_empty());
    }
}

#[test]
fn positions_are_divided_by_the_scale_and_only_finite_ones_and_valid_scales_count() {
    let none = Modifiers::default();
    for (scale, (x, y), (lx, ly)) in [
        (2.0, (30.0, 20.0), (15.0, 10.0)),
        (1.5, (30.0, 45.0), (20.0, 30.0)),
    ] {
        let events = play(vec![Scale(scale), moved(x, y), press(Left)]);
        assert_eq!(
            events,
            [Event::PointerMoved(at(lx, ly)), down(at(lx, ly), none)]
        );
    }
    for bad in [f64::NAN, 0.0, -1.0, f64::INFINITY, f64::NEG_INFINITY] {
        let events = play(vec![Scale(2.0), Scale(bad), moved(30.0, 20.0)]);
        assert_eq!(events, [Event::PointerMoved(at(15.0, 10.0))], "scale {bad}");
    }
    for (x, y) in [
        (f64::NAN, 1.0),
        (1.0, f64::INFINITY),
        (f64::NEG_INFINITY, 0.0),
        (1e300, 1.0),
    ] {
        let events = play(vec![moved(10.0, 12.0), moved(x, y), press(Left)]);
        let here = at(10.0, 12.0);
        assert_eq!(
            events,
            [Event::PointerMoved(here), down(here, none)],
            "({x}, {y})"
        );
    }
}

#[test]
fn both_axes_of_a_wheel_turn_share_one_event_in_lines() {
    let none = Modifiers::default();
    let pixels = |x, y| Delta::PixelDelta(PhysicalPosition::new(x, y));
    let rows = [
        (Delta::LineDelta(1.0, -2.0), 1.0, -2.0),
        (Delta::LineDelta(-3.0, 0.0), -3.0, 0.0),
        (pixels(80.0, -20.0), 2.0, -0.5),
        (pixels(0.0, 120.0), 0.0, 3.0),
        (Delta::LineDelta(f32::NAN, f32::INFINITY), 0.0, 0.0),
        (pixels(f64::NEG_INFINITY, f64::NAN), 0.0, 0.0),
    ];
    for (delta, dx, dy) in rows {
        let events = play(vec![moved(4.0, 8.0), scroll(delta)]);
        let expected = [
            Event::PointerMoved(at(4.0, 8.0)),
            wheel(at(4.0, 8.0), dx, dy, none),
        ];
        assert_eq!(events, expected, "{delta:?}");
    }
    let scaled_rows = [
        (2.0, pixels(80.0, -20.0), 1.0, -0.25),
        (1.5, pixels(60.0, -30.0), 1.0, -0.5),
        (2.0, Delta::LineDelta(1.0, -2.0), 1.0, -2.0),
    ];
    for (scale, delta, dx, dy) in scaled_rows {
        let events = play(vec![Scale(scale), scroll(delta)]);
        let expected = [wheel(at(0.0, 0.0), dx, dy, none)];
        assert_eq!(events, expected, "{delta:?} at {scale}");
    }
}

#[test]
fn modifier_state_is_reported_and_carried_by_presses_wheels_and_keys() {
    let one = |shift, control, alt, meta| Modifiers {
        shift,
        control,
        alt,
        meta,
    };
    let rows = [
        (ModifiersState::empty(), one(false, false, false, false)),
        (ModifiersState::SHIFT, one(true, false, false, false)),
        (ModifiersState::CONTROL, one(false, true, false, false)),
        (ModifiersState::ALT, one(false, false, true, false)),
        (ModifiersState::SUPER, one(false, false, false, true)),
        (ModifiersState::all(), one(true, true, true, true)),
    ];
    for (state, m) in rows {
        let key = Keyboard(chars("a", "a", C::KeyA));
        let steps = vec![
            mods(state),
            press(Left),
            press(Right),
            scroll(Delta::LineDelta(0.0, 1.0)),
            key,
        ];
        let o = at(0.0, 0.0);
        let expected = [
            Event::ModifiersChanged(m),
            down(o, m),
            spelled(Button::Secondary, o, m),
            wheel(o, 0.0, 1.0, m),
            key_event(Key::A, true, false, m),
        ];
        assert_eq!(play(steps), expected, "{state:?}");
    }
}

#[test]
fn keys_come_from_the_shift_independent_key_with_letters_and_digits_falling_back_to_the_position() {
    let named_keys = [
        (N::ArrowLeft, C::ArrowLeft, Key::Left),
        (N::ArrowRight, C::ArrowRight, Key::Right),
        (N::ArrowUp, C::ArrowUp, Key::Up),
        (N::ArrowDown, C::ArrowDown, Key::Down),
        (N::Home, C::Home, Key::Home),
        (N::End, C::End, Key::End),
        (N::PageUp, C::PageUp, Key::PageUp),
        (N::PageDown, C::PageDown, Key::PageDown),
        (N::Space, C::Space, Key::Space),
        (N::Enter, C::Enter, Key::Enter),
        (N::Escape, C::Escape, Key::Escape),
        (N::Tab, C::Tab, Key::Tab),
        (N::Backspace, C::Backspace, Key::Backspace),
        (N::Delete, C::Delete, Key::Delete),
    ];
    for (name, code, expected) in named_keys {
        assert_eq!(key_of(named(name, code)), expected, "{name:?}");
    }
    let numpad_seven = |logical, unmodified| input(logical, unmodified, C::Numpad7);
    let (home, seven) = (WinitKey::Named(N::Home), WinitKey::Character("7".into()));
    let dead = input(WinitKey::Dead(Some('`')), WinitKey::Dead(None), C::KeyB);
    let rows = [
        (chars("A", "a", C::KeyA), Key::A),
        (chars("!", "1", C::Digit1), Key::Digit1),
        (chars("<", ",", C::Comma), Key::Comma),
        (chars(".", ".", C::Period), Key::Period),
        (chars("?", "/", C::Slash), Key::Slash),
        (chars("_", "-", C::Minus), Key::Minus),
        (chars("_", "-", C::Slash), Key::Minus),
        (chars("+", "=", C::Equal), Key::Plus),
        (chars("=", "=", C::Equal), Key::Plus),
        (chars("+", "+", C::NumpadAdd), Key::Plus),
        (chars("-", "-", C::NumpadSubtract), Key::Minus),
        (chars("Ф", "ф", C::KeyA), Key::A),
        (chars("1", "&", C::Digit1), Key::Digit1),
        (chars("ab", "ab", C::KeyC), Key::C),
        (dead, Key::B),
        (chars("=", "0", C::Digit0), Key::Digit0),
        (chars("/", "7", C::Digit7), Key::Digit7),
        (numpad_seven(seven, home.clone()), Key::Digit7),
        (numpad_seven(home.clone(), home), Key::Home),
    ];
    for (input, expected) in rows {
        let described = format!(
            "{:?} {:?} {:?}",
            input.logical, input.unmodified, input.physical
        );
        assert_eq!(key_of(input), expected, "{described}");
    }
}

#[test]
fn every_letter_and_digit_maps_by_name_from_the_character_and_from_the_position() {
    let name = |key: Key| format!("{key:?}");
    for letter in 'a'..='z' {
        let key = key_of(chars(
            &letter.to_uppercase().to_string(),
            &letter.to_string(),
            C::Space,
        ));
        assert_eq!(name(key), letter.to_ascii_uppercase().to_string());
    }
    for digit in '0'..='9' {
        let key = key_of(chars(&digit.to_string(), &digit.to_string(), C::Space));
        assert_eq!(name(key), format!("Digit{digit}"));
    }
    use C::*;
    let letters = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    for (code, letter) in letters.into_iter().zip('A'..='Z') {
        assert_eq!(name(key_of(chars("я", "я", code))), letter.to_string());
    }
    let digits = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    for (code, digit) in digits.into_iter().zip(0..) {
        assert_eq!(name(key_of(chars("§", "§", code))), format!("Digit{digit}"));
    }
}

#[test]
fn a_key_without_a_variant_is_other_with_the_platform_scancode_of_its_physical_key() {
    let f1 = || named(N::F1, C::F1);
    let f1_scancode = if cfg!(target_os = "macos") { 0x7a } else { 59 };
    assert_eq!(key_of(f1()), Key::Other(f1_scancode));
    assert_eq!(
        key_of(KeyInput {
            pressed: false,
            ..f1()
        }),
        Key::Other(f1_scancode)
    );
    let physical = |code| KeyInput {
        physical: PhysicalKey::Code(code),
        ..f1()
    };
    let keys: Vec<Key> = [C::F1, C::F2, C::Insert, C::CapsLock]
        .into_iter()
        .map(|c| key_of(physical(c)))
        .collect();
    assert!(keys
        .iter()
        .enumerate()
        .all(|(i, key)| matches!(key, Key::Other(_)) && !keys[..i].contains(key)));
    assert!(matches!(key_of(chars("ß", "ß", C::Minus)), Key::Other(_)));
    let unknown = WinitKey::Unidentified(NativeKey::Unidentified);
    let physical = PhysicalKey::Unidentified(NativeKeyCode::Android(1));
    let unidentified = KeyInput {
        logical: unknown.clone(),
        unmodified: unknown,
        physical,
        ..f1()
    };
    assert_eq!(key_of(unidentified), Key::Other(u32::MAX));
    for (pressed, repeat) in [(true, false), (true, true), (false, false)] {
        let key = KeyInput {
            pressed,
            repeat,
            ..chars("a", "a", C::KeyA)
        };
        let expected = key_event(Key::A, pressed, repeat, Modifiers::default());
        assert_eq!(play(vec![Keyboard(key)]), [expected]);
    }
}

#[test]
fn text_follows_a_press_unless_a_shortcut_a_control_character_or_a_composition_is_in_the_way() {
    let none = ModifiersState::empty();
    let (shift, control, alt) = (
        ModifiersState::SHIFT,
        ModifiersState::CONTROL,
        ModifiersState::ALT,
    );
    let with_text = |text: &str| KeyInput {
        text: Some(text.into()),
        ..named(N::Enter, C::Enter)
    };
    let state = |pressed, repeat, key: KeyInput| KeyInput {
        pressed,
        repeat,
        ..key
    };
    let rows = [
        ("plain", none, typed("a"), "a"),
        ("shift", shift, typed("A"), "A"),
        ("repeat", none, state(true, true, typed("a")), "a"),
        ("release", none, state(false, false, typed("a")), ""),
        ("control", control, typed("a"), ""),
        ("meta", ModifiersState::SUPER, typed("a"), ""),
        ("alt same", alt, typed("a"), ""),
        ("alt shift same", alt | shift, typed_as("A", "a"), ""),
        ("alt shift cyrillic", alt | shift, typed_as("Ф", "ф"), ""),
        ("alt shift symbol", alt | shift, typed_as("!", "1"), "!"),
        ("option", alt, typed_as("å", "a"), "å"),
        ("altgr as winit reports it", none, typed_as("@", "q"), "@"),
        (
            "control alt changed",
            control | alt,
            typed_as("@", "q"),
            "@",
        ),
        ("control alt same", control | alt, typed("a"), ""),
        ("space", none, typed(" "), " "),
        ("dead keys", none, typed("´a"), "´a"),
        ("enter", none, with_text("\r"), ""),
        ("tab", none, with_text("\t"), ""),
        ("backspace", none, with_text("\u{8}"), ""),
        ("escape", none, with_text("\u{1b}"), ""),
        ("delete", none, with_text("\u{7f}"), ""),
        ("empty", none, with_text(""), ""),
        ("no text", none, chars("a", "a", C::KeyA), ""),
    ];
    for (name, modifiers, key, expected) in rows {
        let events = play(vec![mods(modifiers), Keyboard(key)]);
        assert_eq!(texts(&events), expected, "{name}");
        assert_eq!(events.len(), 2 + expected.len().min(1), "{name}");
    }
    let events = play(vec![Keyboard(typed("a"))]);
    let key = key_event(Key::A, true, false, Modifiers::default());
    assert_eq!(events, [key, Event::Text("a".into())]);
}

#[test]
fn synthetic_keys_that_winit_replays_queue_neither_a_key_nor_text() {
    let released = |key: KeyInput| KeyInput {
        pressed: false,
        ..key
    };
    let steps = vec![
        Synthetic(typed("a")),
        Keyboard(typed("b")),
        Synthetic(released(typed("b"))),
        Keyboard(released(typed("b"))),
        Synthetic(named(N::Enter, C::Enter)),
    ];
    let none = Modifiers::default();
    let expected = [
        key_event(Key::B, true, false, none),
        Event::Text("b".into()),
        key_event(Key::B, false, false, none),
    ];
    assert_eq!(play(steps), expected);
}

#[test]
fn the_four_ime_states_map_one_to_one_and_text_waits_only_while_a_preedit_is_open() {
    let commit = || ime(Ime::Commit("你好".to_owned()));
    let steps = vec![
        ime(Ime::Enabled),
        ime(Ime::Preedit("ni".to_owned(), Some((0, 2)))),
        preedit("你"),
        preedit(""),
        commit(),
        ime(Ime::Disabled),
    ];
    let preedit_event = |text: &str, cursor| ImeEvent::Preedit {
        text: text.to_owned(),
        cursor,
    };
    let expected = [
        ImeEvent::Enabled,
        preedit_event("ni", Some((0, 2))),
        preedit_event("你", None),
        preedit_event("", None),
        ImeEvent::Commit("你好".to_owned()),
        ImeEvent::Disabled,
    ];
    assert_eq!(play(steps), expected.map(Event::Ime));
    let rows = [
        ("open", vec![preedit("n")], 0),
        ("cleared", vec![preedit("n"), preedit("")], 1),
        ("committed", vec![preedit("n"), commit()], 1),
        ("disabled", vec![preedit("n"), ime(Ime::Disabled)], 1),
        ("focus lost", vec![preedit("n"), focus(false)], 1),
    ];
    for (name, mut steps, expected) in rows {
        steps.push(Keyboard(typed("a")));
        assert_eq!(texts(&play(steps)).len(), expected, "{name}");
    }
}

#[test]
fn the_files_of_one_drag_merge_into_one_event_and_a_cancel_stands_alone() {
    let list = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    let hovered = |names: &[&str]| Event::FilesHovered(list(names));
    let dropped = |names: &[&str]| Event::FilesDropped(list(names));
    let cancel = Win(WindowEvent::HoveredFileCancelled);
    let pointer = || Event::PointerMoved(at(3.0, 4.0));
    let rows = [
        (
            vec![hover("a"), hover("b"), hover("c")],
            vec![hovered(&["a", "b", "c"])],
        ),
        (
            vec![drop_file("a"), drop_file("b")],
            vec![dropped(&["a", "b"])],
        ),
        (
            vec![hover("a"), hover("b"), cancel],
            vec![hovered(&["a", "b"]), Event::FilesCancelled],
        ),
        (
            vec![hover("a"), drop_file("a")],
            vec![hovered(&["a"]), dropped(&["a"])],
        ),
        (
            vec![drop_file("a"), hover("b")],
            vec![dropped(&["a"]), hovered(&["b"])],
        ),
        (
            vec![drop_file("a"), Flush, drop_file("b")],
            vec![dropped(&["a"]), dropped(&["b"])],
        ),
        (
            vec![hover("a"), moved(3.0, 4.0), drop_file("a")],
            vec![hovered(&["a"]), pointer(), dropped(&["a"])],
        ),
        (
            vec![hover("a"), moved(3.0, 4.0), hover("b")],
            vec![hovered(&["a"]), pointer(), hovered(&["b"])],
        ),
    ];
    for (steps, expected) in rows {
        assert_eq!(play(steps), expected);
    }
}

#[test]
fn focus_changes_keep_their_place_among_the_events() {
    let events = play(vec![
        moved(1.0, 1.0),
        focus(false),
        moved(2.0, 2.0),
        focus(true),
    ]);
    let moved = |x, y| Event::PointerMoved(at(x, y));
    assert_eq!(
        events,
        [
            moved(1.0, 1.0),
            Event::Focus(false),
            moved(2.0, 2.0),
            Event::Focus(true)
        ]
    );
}

#[test]
fn a_pointer_that_comes_back_silent_with_a_button_down_queues_a_loss_where_it_came_back() {
    let none = Modifiers::default();
    let origin = at(0.0, 0.0);
    let pressed = |button| match button {
        Left => down(origin, none),
        Right => spelled(Button::Secondary, origin, none),
        _ => spelled(Button::Middle, origin, none),
    };
    let up = Event::PointerReleased { at: origin };
    let (gone, lost) = (Event::PointerLeft, Event::Focus(false));
    let rows = [
        (
            "silent return",
            vec![press(Left), leave(), enter()],
            vec![pressed(Left), gone.clone(), lost.clone()],
        ),
        (
            "captured drag",
            vec![press(Left), leave(), moved(-20.0, 5.0), enter()],
            vec![
                pressed(Left),
                gone.clone(),
                Event::PointerMoved(at(-20.0, 5.0)),
            ],
        ),
        (
            "released first",
            vec![press(Left), release(Left), leave(), enter()],
            vec![pressed(Left), up.clone(), gone.clone()],
        ),
        (
            "released outside",
            vec![press(Left), leave(), release(Left), enter()],
            vec![pressed(Left), gone.clone(), up.clone()],
        ),
        (
            "focus lost outside",
            vec![press(Left), leave(), focus(false), enter()],
            vec![pressed(Left), gone.clone(), lost.clone()],
        ),
        (
            "secondary",
            vec![press(Right), leave(), enter()],
            vec![pressed(Right), gone.clone(), lost.clone()],
        ),
        (
            "middle",
            vec![press(Middle), leave(), enter()],
            vec![pressed(Middle), gone.clone(), lost.clone()],
        ),
        (
            "one of two",
            vec![press(Left), press(Right), release(Left), leave(), enter()],
            vec![
                pressed(Left),
                pressed(Right),
                up.clone(),
                gone.clone(),
                lost.clone(),
            ],
        ),
        (
            "focus loss first",
            vec![press(Left), focus(false), leave(), enter()],
            vec![pressed(Left), lost.clone(), gone.clone()],
        ),
        ("no leave", vec![press(Left), enter()], vec![pressed(Left)]),
        (
            "ignored button",
            vec![press(Back), leave(), enter()],
            vec![gone.clone()],
        ),
    ];
    for (name, steps, expected) in rows {
        assert_eq!(play(steps), expected, "{name}");
    }
    let mut translator = Translator::new();
    let mut out = Vec::new();
    for step in [press(Left), leave(), enter(), Flush, Flush] {
        run(&mut translator, step, &mut out);
    }
    for step in [leave(), enter(), Flush] {
        run(&mut translator, step, &mut out);
    }
    assert_eq!(out, [pressed(Left), gone.clone(), lost, gone]);
}

#[test]
fn a_press_after_a_silent_return_is_not_cancelled_by_the_loss_that_came_before_it() {
    let (first, second) = (WidgetId::new("first"), WidgetId::new("second"));
    let (left, right) = (
        Rect::new(0.0, 0.0, 50.0, 50.0),
        Rect::new(60.0, 0.0, 50.0, 50.0),
    );
    let mut ui = Ui::new(TextSystem::bundled());
    let frame = |ui: &mut Ui, now: f64, events: &[Event]| {
        ui.begin_frame(200, 100, now, events);
        let seen = (ui.interact(first, left), ui.interact(second, right));
        ui.end_frame();
        seen
    };
    frame(&mut ui, 0.0, &[]);
    let events = play(vec![
        moved(10.0, 10.0),
        press(Left),
        leave(),
        enter(),
        moved(70.0, 10.0),
        press(Left),
    ]);
    let (old, new) = frame(&mut ui, 0.016, &events);
    assert!(old.pressed && old.cancelled && !old.active);
    assert!(new.pressed && new.active && !new.cancelled);
}

#[test]
fn a_press_on_the_widget_the_loss_just_cancelled_is_dropped_in_that_frame_and_starts_in_the_next() {
    let id = WidgetId::new("only");
    let area = Rect::new(0.0, 0.0, 50.0, 50.0);
    let mut ui = Ui::new(TextSystem::bundled());
    let frame = |ui: &mut Ui, now: f64, events: &[Event]| {
        ui.begin_frame(100, 100, now, events);
        let seen = ui.interact(id, area);
        ui.end_frame();
        seen
    };
    frame(&mut ui, 0.0, &[]);
    let events = play(vec![
        moved(10.0, 10.0),
        press(Left),
        leave(),
        enter(),
        moved(12.0, 10.0),
        press(Left),
    ]);
    let same = frame(&mut ui, 0.016, &events);
    assert!(same.pressed && same.cancelled && !same.active);
    let next = frame(&mut ui, 0.5, &play(vec![press(Left)]));
    assert!(next.pressed && next.active && !next.cancelled);
}

#[test]
fn the_cursor_icons_map_to_winit_cursors() {
    let rows = [
        (CursorIcon::Default, WinitCursor::Default),
        (CursorIcon::Text, WinitCursor::Text),
        (CursorIcon::ResizeHorizontal, WinitCursor::EwResize),
        (CursorIcon::Grab, WinitCursor::Grab),
        (CursorIcon::Grabbing, WinitCursor::Grabbing),
    ];
    for (icon, expected) in rows {
        assert_eq!(cursor_icon(icon), expected, "{icon:?}");
    }
}

#[test]
fn a_redraw_needs_a_wanted_frame_a_usable_surface_and_a_deadline_that_has_come() {
    let base = Instant::now();
    let t = |ms: u64| base + Duration::from_millis(ms);
    let rows = [
        ("before", (5, true, true), (false, 16, Some(16))),
        ("just before", (15, true, true), (false, 16, Some(16))),
        ("at the deadline", (16, true, true), (true, 32, Some(32))),
        ("just after", (17, true, true), (true, 33, Some(33))),
        ("a late wake-up", (116, true, true), (true, 132, Some(132))),
        ("nothing wanted before", (5, false, true), (false, 16, None)),
        ("nothing wanted at", (16, false, true), (false, 16, None)),
        ("nothing wanted late", (116, false, true), (false, 16, None)),
        ("no surface before", (5, true, false), (false, 16, None)),
        ("no surface at", (16, true, false), (false, 16, None)),
        ("no surface late", (116, true, false), (false, 16, None)),
        ("nothing at all", (16, false, false), (false, 16, None)),
    ];
    for (name, (now, wanted, usable), (redraw, next, wake)) in rows {
        let expected = Pacing {
            redraw,
            next_frame: t(next),
            wake_at: wake.map(t),
        };
        assert_eq!(
            pace(t(now), t(16), wanted, usable, None),
            expected,
            "{name}"
        );
    }
}

#[test]
fn a_late_wake_up_leaves_the_deadline_ahead_so_no_catch_up_redraws_follow() {
    let base = Instant::now();
    let t = |ms: u64| base + Duration::from_millis(ms);
    let (mut next_frame, mut redrawn) = (t(16), Vec::new());
    for ms in [116, 116, 117, 120, 131, 132, 133, 148, 150, 164] {
        let pacing = pace(t(ms), next_frame, true, true, None);
        assert!(pacing.wake_at.is_some_and(|wake| wake > t(ms)), "{ms}");
        next_frame = pacing.next_frame;
        if pacing.redraw {
            redrawn.push(ms);
        }
    }
    assert_eq!(redrawn, [116, 132, 148, 164]);
}

#[test]
fn a_poll_time_of_the_studio_is_an_instant_after_the_start_or_nothing() {
    let base = Instant::now();
    let t = |ms: u64| base + Duration::from_millis(ms);
    assert_eq!(poll_instant(base, None), None);
    assert_eq!(poll_instant(base, Some(0.0)), Some(base));
    assert_eq!(poll_instant(base, Some(0.25)), Some(t(250)));
    assert_eq!(
        poll_instant(base, Some(86_400.0)),
        Some(base + Duration::from_secs(86_400))
    );
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -0.5,
        -1e-300,
        1e300,
        f64::MAX,
    ] {
        assert_eq!(poll_instant(base, Some(bad)), None, "{bad}");
    }
    let _ = poll_instant(base, Some(1e18));
    let overflow = poll_instant(base, Some(1.8e19));
    assert!(!cfg!(unix) || overflow.is_none());
}

#[test]
fn the_wake_up_is_the_sooner_of_the_next_frame_and_the_poll_even_when_no_frame_can_be_drawn() {
    let base = Instant::now();
    let t = |ms: u64| base + Duration::from_millis(ms);
    let rows = [
        ("a poll, no frame wanted", (5, false, true, 50), 50),
        ("a poll, no surface", (5, true, false, 50), 50),
        ("the frame is sooner", (5, true, true, 50), 16),
        ("the poll is sooner", (5, true, true, 10), 10),
        ("both at once", (5, true, true, 16), 16),
        ("a poll already due", (116, true, true, 100), 100),
        ("a redraw, a later poll", (16, true, true, 40), 32),
    ];
    for (name, (now, wanted, usable, poll), wake) in rows {
        let plain = pace(t(now), t(16), wanted, usable, None);
        let expected = Pacing {
            wake_at: Some(t(wake)),
            ..plain
        };
        let pacing = pace(t(now), t(16), wanted, usable, Some(t(poll)));
        assert_eq!(pacing, expected, "{name}");
    }
}

const SCALES: [(u64, u64); 7] = [(1, 1), (11, 10), (5, 4), (3, 2), (7, 4), (2, 1), (5, 2)];
const SIZES: [(u32, u32); 6] = [
    (0, 0),
    (1, 1),
    (126, 126),
    (639, 399),
    (1100, 700),
    (3840, 2160),
];

#[test]
fn the_logical_size_is_the_device_size_over_the_scale_rounded_down_exactly() {
    for (numerator, denominator) in SCALES {
        let scale = numerator as f64 / denominator as f64;
        for (width, height) in SIZES {
            let exact = |device: u32| (u64::from(device) * denominator / numerator) as u32;
            let expected = (exact(width), exact(height));
            assert_eq!(
                logical_size((width, height), scale),
                expected,
                "{width}x{height} at {scale}"
            );
        }
    }
    let most = (u32::MAX, u32::MAX);
    let rows = [
        ((126, 126), 1.25, (100, 100)),
        ((1, 1), 2.0, (0, 0)),
        ((639, 399), 1.5, (426, 266)),
        ((1100, 700), 1.1, (1000, 636)),
        ((3840, 2160), 2.5, (1536, 864)),
        ((640, 400), f64::NAN, (640, 400)),
        ((640, 400), -2.0, (640, 400)),
        ((640, 400), 0.0, (640, 400)),
        ((640, 400), f64::INFINITY, (640, 400)),
        ((1, 1), 1e-300, most),
        (most, 1e300, (0, 0)),
        (most, 1.0, most),
    ];
    for (physical, scale, logical) in rows {
        assert_eq!(
            logical_size(physical, scale),
            logical,
            "{physical:?} at {scale}"
        );
    }
}

#[test]
fn the_painted_area_always_covers_the_physical_buffer() {
    for (numerator, denominator) in SCALES {
        let scale = numerator as f64 / denominator as f64;
        for (width, height) in SIZES {
            let logical = logical_size((width, height), scale);
            let device =
                |logical: u32| (u64::from(logical) * numerator).div_ceil(denominator) as u32;
            let image = (device(logical.0), device(logical.1));
            let described = format!("{width}x{height} at {scale}");
            assert!(image.0 <= width && image.1 <= height, "{described}");
            assert!(f64::from(width - image.0) < scale && f64::from(height - image.1) < scale);
            if width * height > 1100 * 700 {
                continue;
            }
            let source = vec![1; (image.0 * image.1) as usize];
            let mut buffer = vec![2; (width * height) as usize];
            blit(&mut buffer, (width, height), &source, image, 3);
            let covered = |i: u32| {
                if i % width < image.0 && i / width < image.1 {
                    1
                } else {
                    3
                }
            };
            assert_eq!(
                buffer,
                (0..width * height).map(covered).collect::<Vec<_>>(),
                "{described}"
            );
        }
    }
}

#[test]
fn the_strip_beside_a_rendered_frame_is_filled_with_the_scene_background() {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_scale(1.25);
    let (width, height) = logical_size((126, 126), 1.25);
    ui.begin_frame(width, height, 0.0, &[]);
    let scene = ui.end_frame();
    let image = rasterize(&scene).unwrap();
    assert_eq!((image.width(), image.height()), (125, 125));
    let mut pixels = vec![0; 125 * 125];
    image.write_xrgb(&mut pixels);
    let mut buffer = vec![u32::MAX; 126 * 126];
    let fill = xrgb(scene.background());
    blit(&mut buffer, (126, 126), &pixels, (125, 125), fill);
    let strip: Vec<u32> = (0..126 * 126)
        .filter(|i| i % 126 == 125 || i / 126 == 125)
        .map(|i| buffer[i])
        .collect();
    assert_eq!(strip, vec![fill; 126 + 125]);
}

#[test]
fn blit_copies_the_overlap_fills_the_rest_and_survives_slices_that_do_not_match_their_sizes() {
    let pixel = |x: u32, y: u32| 100 + y * 10 + x;
    for (dw, dh, sw, sh) in (0..4 * 4 * 5 * 5).map(|i| (i % 4, i / 4 % 4, i / 16 % 5, i / 80)) {
        let source: Vec<u32> = (0..sw * sh).map(|i| pixel(i % sw, i / sw)).collect();
        let mut buffer = vec![0xFF; (dw * dh) as usize];
        blit(&mut buffer, (dw, dh), &source, (sw, sh), 0xAA);
        let expected = |i: u32| {
            if i % dw < sw && i / dw < sh {
                pixel(i % dw, i / dw)
            } else {
                0xAA
            }
        };
        assert_eq!(
            buffer,
            (0..dw * dh).map(expected).collect::<Vec<_>>(),
            "{dw}x{dh} from {sw}x{sh}"
        );
    }
    let huge = (u32::MAX, u32::MAX);
    for (len, dst_size, src_size) in [
        (3, (2, 2), (2, 2)),
        (9, (2, 2), (3, 3)),
        (4, huge, (2, 2)),
        (4, (2, 2), huge),
    ] {
        blit(&mut vec![0; len], dst_size, &[7; 6], src_size, 5);
    }
}

#[test]
fn xrgb_packs_the_channels_like_the_rasterizer_writes_them() {
    let colors = [
        Color::rgb(0, 255, 0),
        Color::rgb(1, 254, 127),
        Color::rgb(128, 1, 255),
        SHELL_BASE,
    ];
    for color in colors {
        let image = rasterize(&Scene::new(2, 2, color)).unwrap();
        let mut pixels = [0; 4];
        image.write_xrgb(&mut pixels);
        assert_eq!(pixels, [xrgb(color); 4]);
    }
    assert_eq!(xrgb(Color::rgb(1, 2, 3)), (1 << 16) | (2 << 8) | 3);
}
