mod workbench_common;

use std::fs;

use purloom_app::{
    ActionHandlerKind, ActionId, ActionKey, ActionRegistry, ActionScope, ActionTrigger,
    AppAction as A, RegistryError, ShortcutConfigError,
};
use purloom_ui::views::NotesTool;
use purloom_ui::{Event, Key, Modifiers};
use workbench_common::Scratch;

fn trigger(text: &str) -> ActionTrigger {
    text.parse().unwrap()
}

fn id(name: &str) -> ActionId {
    ActionId::owned(name)
}

#[test]
fn each_command_id_is_unique_and_every_default_has_one() {
    let registry = ActionRegistry::builtins();
    let app_entries: Vec<_> = registry
        .all()
        .filter(|desc| matches!(desc.handler, ActionHandlerKind::App(_)))
        .collect();
    assert_eq!(app_entries.len(), 45);
    for (index, desc) in app_entries.iter().enumerate() {
        assert!(!app_entries[..index]
            .iter()
            .any(|earlier| earlier.handler == desc.handler || earlier.id == desc.id));
    }
    for (tool, expected_id) in [
        (NotesTool::Select, "notes_tool_select"),
        (NotesTool::Draw, "notes_tool_draw"),
        (NotesTool::Erase, "notes_tool_erase"),
    ] {
        assert_eq!(A::SetNotesTool(tool).shortcut_id(), Some(expected_id));
    }
}

#[test]
fn aliases_and_unbinding_round_trip_as_overrides_then_defaults_can_be_restored() {
    let scratch = Scratch::new("shortcut-roundtrip");
    let path = scratch.path().join("prefs/shortcuts.json");
    assert_eq!(
        ActionRegistry::load_shortcuts(&path)
            .unwrap()
            .overrides()
            .count(),
        0
    );
    ActionRegistry::with_shortcut_overrides(vec![
        (
            id("play_stop"),
            vec![trigger("J"), trigger("Primary+Shift+J")],
        ),
        (id("undo"), vec![]),
    ])
    .unwrap()
    .save_shortcuts(&path)
    .unwrap();
    let keys = ActionRegistry::load_shortcuts(&path).unwrap();
    let scopes = [ActionScope::Global];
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
        assert_eq!(keys.trigger_labels(&id("play_stop"), mac), ["J", label]);
        assert_eq!(
            keys.resolve_key(ActionKey::J, plain, &scopes, mac, false),
            Some(&id("play_stop"))
        );
        assert_eq!(
            keys.resolve_key(ActionKey::J, shifted, &scopes, mac, false),
            Some(&id("play_stop"))
        );
        assert_eq!(
            keys.resolve_key(ActionKey::J, shifted, &scopes, mac, true),
            None
        );
        assert_eq!(
            keys.resolve_key(ActionKey::P, plain, &scopes, mac, false),
            None
        );
        assert_eq!(
            keys.resolve_key(ActionKey::Z, primary, &scopes, mac, false),
            None
        );
    }
    let event = Event::Key {
        key: Key::J,
        pressed: true,
        repeat: true,
        modifiers: Modifiers::default(),
    };
    assert_eq!(keys.resolve_event(&event, &scopes, false, false), None);
    ActionRegistry::builtins().save_shortcuts(&path).unwrap();
    assert_eq!(
        ActionRegistry::load_shortcuts(&path).unwrap().resolve_key(
            ActionKey::P,
            Modifiers::default(),
            &scopes,
            false,
            false
        ),
        Some(&id("play_stop"))
    );
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn conflicts_include_default_aliases_and_chords_that_ignore_shift() {
    for (key, expected) in [("Primary+Y", "redo"), ("Shift+Plus", "zoom_in")] {
        let result =
            ActionRegistry::with_shortcut_overrides(vec![(id("toggle_loop"), vec![trigger(key)])]);
        assert!(matches!(
            result,
            Err(RegistryError::TriggerConflict(conflict))
                if conflict.first == id(expected) && conflict.second == id("toggle_loop")
        ));
    }
    let map = ActionRegistry::with_shortcut_overrides(vec![
        (id("toggle_loop"), vec![trigger("Primary+Y")]),
        (id("redo"), vec![trigger("Primary+Shift+Z")]),
    ])
    .unwrap();
    assert_eq!(map.effective_triggers(&id("redo")).len(), 1);
    assert_eq!(
        map.primary_shortcut_label(&id("toggle_loop"), false)
            .as_deref(),
        Some("Ctrl+Y")
    );
    assert!(matches!(
        ActionRegistry::with_shortcut_overrides(vec![(
            id("toggle_loop"),
            vec![trigger("Q"), trigger("Q")],
        )]),
        Err(RegistryError::TriggerConflict(_))
    ));
    assert!(matches!(
        ActionRegistry::with_shortcut_overrides(vec![
            (id("toggle_loop"), vec![]),
            (id("toggle_loop"), vec![]),
        ]),
        Err(RegistryError::DuplicateAction(found)) if found == id("toggle_loop")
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
            ActionRegistry::load_shortcuts(&path),
            Err(ShortcutConfigError::InvalidFile(_))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), input);
    }
    fs::write(&path, vec![b' '; 64 * 1024 + 1]).unwrap();
    assert!(matches!(
        ActionRegistry::load_shortcuts(&path),
        Err(ShortcutConfigError::InvalidFile(_))
    ));
    let directory = scratch.path().join("directory");
    fs::create_dir(&directory).unwrap();
    assert!(ActionRegistry::builtins()
        .save_shortcuts(&directory)
        .is_err());
    assert!(directory.is_dir());
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 2);
}
