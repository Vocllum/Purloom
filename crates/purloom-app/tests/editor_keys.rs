use purloom_app::{
    key_actions, resolve_for, ActionHandlerKind, ActionRegistry, ActionScope, AppAction as A,
};
use purloom_ui::views::NotesTool;
use purloom_ui::{Event, Key, Modifiers};

const MAC: bool = cfg!(target_os = "macos");

fn keys() -> Vec<Key> {
    let extra = [
        Key::B,
        Key::Digit4,
        Key::Tab,
        Key::Enter,
        Key::End,
        Key::Other(0),
        Key::Other(9),
    ];
    let mut all: Vec<Key> = Vec::new();
    let registry = ActionRegistry::builtins();
    for desc in registry.all() {
        if !matches!(desc.handler, ActionHandlerKind::App(_)) {
            continue;
        }
        for trigger in &desc.default_triggers {
            if let purloom_app::ActionTrigger::Key(chord) = trigger {
                if let Some(key) = chord.key.to_ui_key() {
                    if !all.contains(&key) {
                        all.push(key);
                    }
                }
            }
        }
    }
    for key in extra {
        if !all.contains(&key) {
            all.push(key);
        }
    }
    all
}

fn held(bits: u8) -> Modifiers {
    let on = |bit: u8| bits & bit != 0;
    Modifiers {
        shift: on(1),
        control: on(2),
        alt: on(4),
        meta: on(8),
    }
}

fn expected(key: Key, m: Modifiers, mac: bool) -> Option<A> {
    let (primary, other) = if mac {
        (m.meta, m.control)
    } else {
        (m.control, m.meta)
    };
    let (shift, alt) = (m.shift, m.alt);
    if other {
        return None;
    }
    match (key, primary, alt) {
        (Key::Z, true, false) => Some(if shift { A::Redo } else { A::Undo }),
        (Key::Y, true, false) if !mac && !shift => Some(A::Redo),
        (Key::A, true, false) if !shift => Some(A::SelectAll),
        (Key::D, true, false) if !shift => Some(A::DuplicateSelection),
        (Key::E, true, false) if !shift => Some(A::SplitAtPlayStart),
        (Key::N, true, false) if !shift => Some(A::NewProject),
        (Key::O, true, false) if !shift => Some(A::OpenProject),
        (Key::S, true, false) if !shift => Some(A::SaveProject),
        (Key::K, true, false) => Some(if shift {
            A::KeyboardShortcuts
        } else {
            A::OpenCommandBar
        }),
        (Key::Escape, false, false) if !shift => Some(A::Escape),
        (Key::Delete | Key::Backspace, false, false) if !shift => Some(A::DeleteSelection),
        (Key::Left, false, false) => Some(A::SelectClipPrev { extend: shift }),
        (Key::Right, false, false) => Some(A::SelectClipNext { extend: shift }),
        (Key::Up, false, false) if !shift => Some(A::SelectTrackAbove),
        (Key::Down, false, false) if !shift => Some(A::SelectTrackBelow),
        (Key::Left, false, true) => Some(A::NudgeLeft { fine: shift }),
        (Key::Right, false, true) => Some(A::NudgeRight { fine: shift }),
        (Key::Space | Key::P, false, false) if !shift => Some(A::PlayStop),
        (Key::Home, false, false) if !shift => Some(A::StopOrHome),
        (Key::Plus, false, false) => Some(A::ZoomIn),
        (Key::Minus, false, false) => Some(A::ZoomOut),
        (Key::Comma, false, false) => Some(A::GridFiner),
        (Key::Period, false, false) => Some(A::GridCoarser),
        (Key::Slash, false, false) => Some(A::ToggleAdaptiveGrid),
        (Key::Digit1, false, false) if !shift => Some(A::SetNotesTool(NotesTool::Select)),
        (Key::Digit2, false, false) if !shift => Some(A::SetNotesTool(NotesTool::Draw)),
        (Key::Digit3, false, false) if !shift => Some(A::SetNotesTool(NotesTool::Erase)),
        _ => None,
    }
}

fn press(key: Key, modifiers: Modifiers, pressed: bool, repeat: bool) -> [Event; 1] {
    [Event::Key {
        key,
        pressed,
        repeat,
        modifiers,
    }]
}

#[test]
fn every_key_with_every_modifier_set_resolves_as_the_spec_says_on_both_platforms() {
    let mut resolved = 0;
    for mac in [false, true] {
        for key in keys() {
            for bits in 0..16 {
                let want = expected(key, held(bits), mac);
                let got = resolve_for(mac, key, held(bits), false);
                assert_eq!(got, want, "{key:?} {bits:04b} {mac}");
                resolved += usize::from(want.is_some());
            }
        }
    }
    assert_eq!(resolved, 40 + 39);
}

#[test]
fn no_two_rows_share_a_chord_within_a_scope() {
    let registry = ActionRegistry::builtins();
    for scope in ActionScope::ALL {
        let scoped: Vec<_> = registry.in_scope(scope).collect();
        for (index, a) in scoped.iter().enumerate() {
            for b in &scoped[index + 1..] {
                for ta in &a.default_triggers {
                    for tb in &b.default_triggers {
                        assert!(
                            !ta.overlaps(tb),
                            "{} and {} share a trigger in {scope:?}",
                            a.id,
                            b.id
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn only_the_open_command_bar_chord_works_with_text_focus_and_repeat_rules_still_apply() {
    for mac in [false, true] {
        for key in keys() {
            for bits in 0..16 {
                let expected =
                    expected(key, held(bits), mac).filter(|action| *action == A::OpenCommandBar);
                assert_eq!(resolve_for(mac, key, held(bits), true), expected);
            }
        }
    }
    let plain = Modifiers::default();
    let primary = Modifiers {
        control: !MAC,
        meta: MAC,
        ..plain
    };
    let alt = Modifiers { alt: true, ..plain };
    let redo = held(if MAC { 9 } else { 3 });
    let repeating = [
        (Key::Z, primary),
        (Key::Left, plain),
        (Key::Right, held(1)),
        (Key::Up, plain),
        (Key::Down, plain),
    ];
    let repeating = [
        &repeating[..],
        &[
            (Key::Left, alt),
            (Key::Right, alt),
            (Key::Z, redo),
            (Key::Delete, plain),
            (Key::Backspace, plain),
            (Key::Plus, plain),
            (Key::Minus, plain),
        ],
    ]
    .concat();
    let once = [
        (Key::Escape, plain),
        (Key::Space, plain),
        (Key::P, plain),
        (Key::Home, plain),
        (Key::Comma, plain),
    ];
    let once = [
        &once[..],
        &[
            (Key::Period, plain),
            (Key::Slash, plain),
            (Key::A, primary),
            (Key::S, primary),
            (Key::D, primary),
            (Key::E, primary),
            (Key::N, primary),
            (Key::O, primary),
            (Key::Digit1, plain),
            (Key::Digit2, plain),
            (Key::Digit3, plain),
            (Key::K, primary),
            (Key::K, held(if MAC { 9 } else { 3 })),
        ],
    ]
    .concat();
    for chord @ (key, m) in repeating.iter().chain(&once) {
        let (text, release) = (press(*key, *m, true, false), press(*key, *m, false, false));
        let (action, held_down) = (
            resolve_for(MAC, *key, *m, false),
            press(*key, *m, true, true),
        );
        assert_eq!(key_actions(&text, false).next(), action);
        assert!(action.is_some());
        assert_eq!(
            key_actions(&text, true).next(),
            action.filter(|action| *action == A::OpenCommandBar)
        );
        assert_eq!(key_actions(&release, false).count(), 0);
        let again = key_actions(&held_down, false).next().is_some();
        assert_eq!(again, repeating.contains(chord), "{key:?}");
    }
    let others = [
        Event::Text("z".to_owned()),
        Event::Focus(true),
        Event::ModifiersChanged(held(2)),
    ];
    assert_eq!(key_actions(&others, false).count(), 0);
}
