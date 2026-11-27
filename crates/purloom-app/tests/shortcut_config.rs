mod workbench_common;

use std::fs;

use purloom_app::{AppAction as A, Keymap, KeymapError, Shortcut, BINDINGS, SHORTCUT_COMMANDS};
use purloom_ui::views::NotesTool;
use purloom_ui::{Event, Key, Modifiers};
use workbench_common::Scratch;

fn chord(text: &str) -> Shortcut {
    text.parse().unwrap()
}

#[test]
fn each_command_id_is_unique_and_every_default_has_one() {
    assert_eq!(SHORTCUT_COMMANDS.len(), 45);
    for (index, &(command, id)) in SHORTCUT_COMMANDS.iter().enumerate() {
        assert!(!SHORTCUT_COMMANDS[..index]
            .iter()
            .any(|&(earlier, name)| earlier == command || name == id));
    }
    assert!(BINDINGS
        .iter()
        .all(|binding| binding.action.shortcut_id().is_some()));
    for (tool, id) in [
        (NotesTool::Select, "notes_tool_select"),
        (NotesTool::Draw, "notes_tool_draw"),
        (NotesTool::Erase, "notes_tool_erase"),
    ] {
        assert_eq!(A::SetNotesTool(tool).shortcut_id(), Some(id));
    }
}

#[test]
fn aliases_and_unbinding_round_trip_as_overrides_then_defaults_can_be_restored() {
    let scratch = Scratch::new("shortcut-roundtrip");
    let path = scratch.path().join("prefs/shortcuts.json");
    assert!(Keymap::load(&path).unwrap().overrides().is_empty());
    Keymap::new(vec![
        (A::PlayStop, vec![chord("J"), chord("Primary+Shift+J")]),
        (A::Undo, vec![]),
    ])
    .unwrap()
    .save(&path)
    .unwrap();
    let keys = Keymap::load(&path).unwrap();
    for mac in [false, true] {
        let plain = Modifiers::default();
        let primary = Modifiers {
            control: !mac,
            meta: mac,
            ..plain
        };
        let shifted = Modifiers {
            shift: true,
            ..primary
        };
        let label = if mac { "Cmd+Shift+J" } else { "Ctrl+Shift+J" };
        assert_eq!(
            keys.bindings(A::PlayStop, mac)
                .map(|binding| binding.label(mac))
                .collect::<Vec<_>>(),
            ["J", label]
        );
        assert_eq!(keys.resolve(mac, Key::J, plain, false), Some(A::PlayStop));
        assert_eq!(keys.resolve(mac, Key::J, shifted, false), Some(A::PlayStop));
        assert_eq!(keys.resolve(mac, Key::J, shifted, true), None);
        assert_eq!(keys.resolve(mac, Key::P, plain, false), None);
        assert_eq!(keys.resolve(mac, Key::Z, primary, false), None);
    }
    let event = Event::Key {
        key: Key::J,
        pressed: true,
        repeat: true,
        modifiers: Modifiers::default(),
    };
    assert_eq!(keys.action_for_event(&event, false), None);
    Keymap::default().save(&path).unwrap();
    assert_eq!(
        Keymap::load(&path)
            .unwrap()
            .resolve(false, Key::P, Modifiers::default(), false),
        Some(A::PlayStop)
    );
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn conflicts_include_default_aliases_and_chords_that_ignore_shift() {
    for (key, expected) in [("Primary+Y", A::Redo), ("Shift+Plus", A::ZoomIn)] {
        let result = Keymap::new(vec![(A::ToggleLoop, vec![chord(key)])]);
        assert!(
            matches!(result, Err(KeymapError::Conflict { first, second }) if first.action == expected && second.action == A::ToggleLoop)
        );
    }
    let map = Keymap::new(vec![
        (A::ToggleLoop, vec![chord("Primary+Y")]),
        (A::Redo, vec![chord("Primary+Shift+Z")]),
    ])
    .unwrap();
    assert_eq!(map.bindings(A::Redo, false).count(), 1);
    assert_eq!(
        map.bindings(A::ToggleLoop, false)
            .next()
            .unwrap()
            .label(false),
        "Ctrl+Y"
    );
    assert!(matches!(
        Keymap::new(vec![(A::ToggleLoop, vec![chord("Q"), chord("Q")])]),
        Err(KeymapError::Conflict { .. })
    ));
    assert!(matches!(
        Keymap::new(vec![(A::ToggleLoop, vec![]), (A::ToggleLoop, vec![])]),
        Err(KeymapError::DuplicateCommand(A::ToggleLoop))
    ));
}

#[test]
fn invalid_config_is_read_only_and_a_failed_save_cleans_its_temporary_file() {
    let scratch = Scratch::new("shortcut-invalid");
    let path = scratch.path().join("shortcuts.json");
    fs::create_dir_all(scratch.path()).unwrap();
    for input in [
        r#"{"version":2,"bindings":[]}"#,
        r#"{"version":1,"bindings":[{"command":"unknown","keys":["J"]}]}"#,
        r#"{"version":1,"bindings":[{"command":"play_stop","keys":["Primary+Primary+J"]}]}"#,
        r#"{"version":1,"bindings":[{"command":"play_stop","keys":["Other(123)"]}]}"#,
        r#"{"version":1,"bindings":[],"bindings":[]}"#,
    ] {
        fs::write(&path, input).unwrap();
        assert!(matches!(
            Keymap::load(&path),
            Err(KeymapError::InvalidFile(_))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), input);
    }
    fs::write(&path, vec![b' '; 64 * 1024 + 1]).unwrap();
    assert!(matches!(
        Keymap::load(&path),
        Err(KeymapError::InvalidFile(_))
    ));
    let directory = scratch.path().join("directory");
    fs::create_dir(&directory).unwrap();
    assert!(Keymap::default().save(&directory).is_err());
    assert!(directory.is_dir());
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 2);
}
