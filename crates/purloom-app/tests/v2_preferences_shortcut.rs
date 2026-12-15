use purloom_app::{
    studio::{Services, Studio},
    QueuedV2Dialogs, V2Controller,
};
use purloom_features::{
    dialogs_settings::{SettingsTab, ID_SETTINGS_DONE},
    shell::ShellDialogSlot,
    V2Action,
};
use purloom_ui_core::{InputEvent, Key, Modifiers};

fn controller() -> V2Controller {
    V2Controller::new(
        Studio::empty(Services::headless()),
        None,
        true,
        Box::<QueuedV2Dialogs>::default(),
    )
}

fn primary() -> Modifiers {
    Modifiers {
        ctrl: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

fn step(app: &mut V2Controller, key: Key, mods: Modifiers) -> Vec<V2Action> {
    app.step_logical(1280, 860, 1., 0.016, &[InputEvent::Key { key, mods }], 0.)
        .frame
        .actions
}

fn assert_general(app: &V2Controller) {
    assert!(app.workbench().settings_state.open);
    assert_eq!(app.workbench().settings_state.tab, SettingsTab::General);
    assert!(matches!(
        app.workbench().active_dialog,
        Some(ShellDialogSlot::Preferences { .. })
    ));
    assert!(app.workbench().hit_stack().get(ID_SETTINGS_DONE).is_some());
}

#[test]
fn n3x_primary_comma_opens_general_without_dispatching_the_next_key() {
    let mut app = controller();
    let comma = Key::Char(',');
    for mods in [
        Modifiers::default(),
        Modifiers {
            ctrl: primary().meta,
            meta: primary().ctrl,
            ..Modifiers::default()
        },
        Modifiers {
            shift: true,
            ..primary()
        },
        Modifiers {
            alt: true,
            ..primary()
        },
        Modifiers {
            ctrl: true,
            meta: true,
            ..Modifiers::default()
        },
    ] {
        assert!(step(&mut app, comma, mods).is_empty());
        assert!(app.workbench().active_dialog.is_none());
    }

    let out = app.step_logical(
        1280,
        860,
        1.,
        0.016,
        &[
            InputEvent::Key {
                key: comma,
                mods: primary(),
            },
            InputEvent::Key {
                key: Key::Space,
                mods: Modifiers::default(),
            },
        ],
        0.,
    );
    assert_eq!(
        out.frame.actions,
        [V2Action::OpenSettings(SettingsTab::General)]
    );
    assert_general(&app);
    assert!(!app.vm().playing);
}

#[test]
fn n3x_preferences_follow_a_captured_rebind_and_reset() {
    let mut app = controller();
    app.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Shortcuts)]);
    app.workbench_mut().settings_state.capturing_action_id = Some("open_preferences".into());
    let custom = Key::Char('P');
    let mods = Modifiers {
        shift: true,
        ..primary()
    };
    assert_eq!(
        step(&mut app, custom, mods),
        [V2Action::RebindShortcut {
            action_id: "open_preferences".into(),
            key: custom,
            mods
        }]
    );
    assert_eq!(app.workbench().settings_state.tab, SettingsTab::Shortcuts);
    app.workbench_mut().close_dialog();

    assert!(step(&mut app, Key::Char(','), primary()).is_empty());
    assert!(app.workbench().active_dialog.is_none());
    assert_eq!(
        step(&mut app, custom, mods),
        [V2Action::OpenSettings(SettingsTab::General)]
    );
    assert_general(&app);

    app.dispatch_actions(&[V2Action::ResetShortcut("open_preferences".into())]);
    app.workbench_mut().close_dialog();
    assert!(step(&mut app, custom, mods).is_empty());
    assert!(app.workbench().active_dialog.is_none());
    assert_eq!(
        step(&mut app, Key::Char(','), primary()),
        [V2Action::OpenSettings(SettingsTab::General)]
    );
    assert_general(&app);
}

#[test]
fn n3x_preferences_shortcut_preserves_text_focus_and_modal_routing() {
    let mut app = controller();
    assert!(step(&mut app, Key::F1, Modifiers::default()).is_empty());
    assert!(app.workbench().text_input_active());
    assert!(step(&mut app, Key::Char(','), Modifiers::default()).is_empty());
    assert!(step(&mut app, Key::Char(','), primary()).is_empty());
    assert_eq!(app.vm().assistant_prompt, ",");
    assert!(app.workbench().active_dialog.is_none());
    step(&mut app, Key::Escape, Modifiers::default());

    app.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Audio)]);
    assert!(step(&mut app, Key::Char(','), primary()).is_empty());
    assert_eq!(app.workbench().settings_state.tab, SettingsTab::Audio);
    app.workbench_mut().open_unsaved_changes(false);
    assert!(step(&mut app, Key::Char(','), primary()).is_empty());
    assert!(matches!(
        app.workbench().active_dialog,
        Some(ShellDialogSlot::UnsavedChanges { save_as: false })
    ));
}

#[test]
fn n3x_escape_dismisses_preferences_opened_in_the_same_input_batch() {
    let mut app = controller();
    let out = app.step_logical(
        1280,
        860,
        1.,
        0.016,
        &[
            InputEvent::Key {
                key: Key::Char(','),
                mods: primary(),
            },
            InputEvent::ModifiersChanged(Modifiers::default()),
            InputEvent::Key {
                key: Key::Space,
                mods: Modifiers::default(),
            },
            InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            },
        ],
        0.,
    );
    assert!(app.workbench().active_dialog.is_none());
    assert!(!app.workbench().settings_state.open);
    assert!(out.frame.actions.is_empty(), "{:?}", out.frame.actions);
    assert!(!app.vm().playing);
}

#[test]
fn n3x_an_earlier_delete_finishes_before_the_preferences_shortcut() {
    let mut app = purloom_app::V2HeadlessApp::new_starter(Services::headless()).unwrap();
    let clip = app.vm().clips.first().expect("starter clip").id;
    app.dispatch_actions(&[V2Action::SelectClip(clip)]);
    assert_eq!(app.vm().selected_clip_id, clip);
    let out = app.tick(
        1280,
        860,
        1.,
        0.016,
        &[
            InputEvent::Key {
                key: Key::Delete,
                mods: Modifiers::default(),
            },
            InputEvent::Key {
                key: Key::Char(','),
                mods: primary(),
            },
            InputEvent::Key {
                key: Key::Space,
                mods: Modifiers::default(),
            },
        ],
        1.,
    );
    assert_eq!(
        out.frame.actions,
        [
            V2Action::DeleteSelectedClip,
            V2Action::OpenSettings(SettingsTab::General)
        ]
    );
    assert_general(app.controller());
    assert!(app.vm().clips.iter().all(|row| row.id != clip));
    assert!(!app.vm().playing);
}

#[test]
fn n3x_the_two_entry_shortcuts_respect_each_others_displaced_defaults() {
    let mut app = controller();
    let chord = primary();
    let comma = Key::Char(',');
    let k = Key::Char('k');
    app.dispatch_actions(&[V2Action::RebindShortcut {
        action_id: "open_command_bar".into(),
        key: comma,
        mods: chord,
    }]);

    assert!(step(&mut app, k, chord).is_empty());
    assert!(!app.workbench().text_input_active());
    assert!(step(&mut app, comma, chord).is_empty());
    assert!(app.workbench().text_input_active());
    assert!(app.workbench().active_dialog.is_none());
    assert_eq!(app.vm().assistant_prompt, "");
    assert!(step(&mut app, comma, chord).is_empty());
    assert!(!app.workbench().text_input_active());

    app.dispatch_actions(&[V2Action::ResetShortcut("open_command_bar".into())]);
    assert_eq!(
        step(&mut app, comma, chord),
        [V2Action::OpenSettings(SettingsTab::General)]
    );
    assert_general(&app);
    app.workbench_mut().close_dialog();
    assert!(step(&mut app, k, chord).is_empty());
    assert!(app.workbench().text_input_active());
    step(&mut app, Key::Escape, Modifiers::default());

    app.dispatch_actions(&[V2Action::RebindShortcut {
        action_id: "open_preferences".into(),
        key: k,
        mods: chord,
    }]);
    assert!(step(&mut app, comma, chord).is_empty());
    assert!(app.workbench().active_dialog.is_none());
    assert_eq!(
        step(&mut app, k, chord),
        [V2Action::OpenSettings(SettingsTab::General)]
    );
    assert_general(&app);
}
