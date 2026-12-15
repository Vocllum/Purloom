use purloom_app::{
    studio::Services, v2_app::V2SettingsRuntime, ActionChord, ActionDescriptor, ActionId,
    ActionKey, ActionScope, ActionTrigger, V2HeadlessApp,
};
use purloom_features::{
    dialogs_settings::{SettingsDialogVm, SettingsTab, ID_SETTINGS_SHORTCUT_SEARCH},
    ShortcutEntryVm, StudioViewModel, V2Action,
};

const PREFS: &str = "open_preferences";

fn binding<'a>(vm: &'a SettingsDialogVm, id: &str) -> &'a ShortcutEntryVm {
    vm.shortcuts.iter().find(|row| row.action_id == id).unwrap()
}

fn shared(a: &SettingsDialogVm, b: &SettingsDialogVm) {
    assert!(!a.shortcuts.is_empty());
    assert_eq!(a.shortcuts.len(), b.shortcuts.len());
    assert!(
        std::ptr::eq(a.shortcuts.as_ptr(), b.shortcuts.as_ptr()),
        "unchanged shortcut rows were rebuilt"
    );
}

#[test]
fn n3x_key_rows_are_shared_on_closed_polls_and_immediately_available_on_open() {
    let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
    let boot = app.vm().settings.clone();
    assert!(!app.workbench().settings_state.open);
    assert!(!binding(&boot, PREFS).binding.is_empty());
    for i in 1..=3 {
        app.poll_and_sync(f64::from(i));
        shared(&boot, &app.vm().settings);
    }

    app.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Shortcuts)]);
    app.tick(1280, 860, 1., 0.016, &[], 4.);
    assert!(app
        .workbench()
        .hit_stack()
        .get(ID_SETTINGS_SHORTCUT_SEARCH)
        .is_some());
    shared(&boot, &app.vm().settings);
}

#[test]
fn n3x_key_rows_refresh_on_real_rebind_and_resets() {
    use purloom_ui_core::{InputEvent, Key, Modifiers};

    let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
    let original = app.vm().settings.clone();
    app.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Shortcuts)]);
    let ctrl = app.controller_mut();
    ctrl.workbench_mut().settings_state.capturing_action_id = Some(PREFS.into());
    let mods = Modifiers {
        ctrl: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        shift: true,
        ..Modifiers::default()
    };
    let key = Key::Char('P');
    let out = ctrl.step_logical(1280, 860, 1., 0.016, &[InputEvent::Key { key, mods }], 1.0);
    assert_eq!(
        out.frame.actions,
        [V2Action::RebindShortcut {
            action_id: PREFS.into(),
            key,
            mods
        }]
    );
    let edited = ctrl.vm().settings.clone();
    assert!(binding(&edited, PREFS).customized);
    assert_ne!(
        binding(&edited, PREFS).binding,
        binding(&original, PREFS).binding
    );
    ctrl.poll_and_sync(2.0);
    shared(&edited, &ctrl.vm().settings);
    for reset in [
        V2Action::ResetShortcut(PREFS.into()),
        V2Action::ResetAllShortcuts,
    ] {
        ctrl.dispatch_actions(&[reset]);
        ctrl.poll_and_sync(3.0);
        assert_eq!(
            binding(&ctrl.vm().settings, PREFS),
            binding(&original, PREFS)
        );
        ctrl.dispatch_actions(&[V2Action::RebindShortcut {
            action_id: PREFS.into(),
            key,
            mods,
        }]);
        ctrl.poll_and_sync(4.0);
        assert_eq!(binding(&ctrl.vm().settings, PREFS), binding(&edited, PREFS));
    }
}

#[test]
fn n3x_key_rows_follow_dynamic_registry_and_registry_replacement() {
    let mut rt = V2SettingsRuntime::in_memory();
    let mut vm = StudioViewModel::empty(None);
    rt.sync_to_vm(&mut vm, &[]);
    let original = vm.settings.clone();
    let saved_registry = rt.registry.clone();

    let desc =
        ActionDescriptor::extension("fixture", "mark", "Mark", "Fixture", ActionScope::Global);
    let id = desc.id.clone();
    rt.registry
        .register_extension_action("fixture", desc)
        .unwrap();
    rt.sync_to_vm(&mut vm, &[]);
    assert_eq!(vm.settings.shortcuts.len(), original.shortcuts.len() + 1);
    assert!(binding(&vm.settings, id.as_str()).binding.is_empty());

    rt.registry
        .set_user_triggers(
            &id,
            vec![ActionTrigger::key(ActionChord::exact(
                ActionKey::Comma,
                true,
                false,
                false,
            ))],
        )
        .unwrap();
    rt.sync_to_vm(&mut vm, &[]);
    let dynamic = vm.settings.clone();
    assert!(binding(&dynamic, PREFS).binding.is_empty());
    assert!(binding(&dynamic, id.as_str()).customized);

    assert_eq!(rt.registry.unregister_extension_actions("fixture"), 1);
    rt.sync_to_vm(&mut vm, &[]);
    assert_eq!(vm.settings.shortcuts, original.shortcuts);
    assert!(binding(&dynamic, PREFS).binding.is_empty());

    rt.registry = saved_registry;
    rt.sync_to_vm(&mut vm, &[]);
    shared(&original, &vm.settings);

    let prefs = ActionId::builtin(PREFS);
    rt.registry.set_user_triggers(&prefs, vec![]).unwrap();
    rt.sync_to_vm(&mut vm, &[]);
    assert!(binding(&vm.settings, PREFS).customized);
    assert!(binding(&vm.settings, PREFS).binding.is_empty());
    assert!(!binding(&original, PREFS).binding.is_empty());
}
