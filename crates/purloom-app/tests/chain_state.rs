use purloom_app::{apply_chain_action, sample_chain};
use purloom_ui::views::{
    ControlPhase, DeviceKey, DeviceMode, DeviceRackAction, ModAction, ModAssignMode, ModRouteKey,
    ModSourceKey, ParamKeyView,
};

#[test]
fn edits_update_the_addressed_control_and_its_display() {
    let mut model = sample_chain();
    let epoch = model.epoch;
    apply_chain_action(
        &mut model,
        DeviceRackAction::Param {
            device: DeviceKey(2),
            param: ParamKeyView(202),
            phase: ControlPhase::End,
            value: 0.8,
            epoch,
        },
    );
    assert_eq!(model.cards[1].controls[1].value, 0.8);
    assert_eq!(model.cards[1].controls[1].display, "80%");

    apply_chain_action(
        &mut model,
        DeviceRackAction::Param {
            device: DeviceKey(1),
            param: ParamKeyView(105),
            phase: ControlPhase::End,
            value: 0.25,
            epoch,
        },
    );
    assert_eq!(model.cards[0].controls[4].display, "-50%");

    apply_chain_action(
        &mut model,
        DeviceRackAction::Mod(ModAction::SetDepth {
            route: ModRouteKey(2),
            phase: ControlPhase::End,
            depth: 0.6,
        }),
    );
    assert_eq!(model.cards[0].controls[2].routes[0].depth, 0.6);
    assert_eq!(model.modulators[0].routes[0].depth, 0.6);
}

#[test]
fn edits_without_a_value_or_target_change_nothing() {
    let original = sample_chain();
    let mut model = original.clone();
    let epoch = model.epoch;
    apply_chain_action(
        &mut model,
        DeviceRackAction::Param {
            device: DeviceKey(1),
            param: ParamKeyView(101),
            phase: ControlPhase::Cancel,
            value: 0.9,
            epoch,
        },
    );
    apply_chain_action(
        &mut model,
        DeviceRackAction::Param {
            device: DeviceKey(999),
            param: ParamKeyView(101),
            phase: ControlPhase::End,
            value: 0.3,
            epoch,
        },
    );
    apply_chain_action(
        &mut model,
        DeviceRackAction::ToggleBypass {
            device: DeviceKey(999),
            epoch,
        },
    );
    assert_eq!(model, original);
}

#[test]
fn selection_and_toggles_follow_the_actions() {
    let mut model = sample_chain();
    let epoch = model.epoch;
    apply_chain_action(
        &mut model,
        DeviceRackAction::SelectDevice {
            device: DeviceKey(2),
            epoch,
        },
    );
    assert!(!model.cards[0].selected);
    assert!(model.cards[1].selected);

    apply_chain_action(
        &mut model,
        DeviceRackAction::ToggleBypass {
            device: DeviceKey(1),
            epoch,
        },
    );
    assert!(!model.cards[0].enabled);
    apply_chain_action(
        &mut model,
        DeviceRackAction::ToggleBypass {
            device: DeviceKey(1),
            epoch,
        },
    );
    assert!(model.cards[0].enabled);

    apply_chain_action(
        &mut model,
        DeviceRackAction::SetMode {
            device: DeviceKey(1),
            mode: DeviceMode::Graph,
            epoch,
        },
    );
    assert_eq!(model.cards[0].mode, DeviceMode::Graph);

    apply_chain_action(
        &mut model,
        DeviceRackAction::Mod(ModAction::ToggleAssign {
            source: ModSourceKey(2),
        }),
    );
    assert_eq!(model.state.selected_modulator, Some(ModSourceKey(2)));
    assert!(matches!(
        model.state.assign_mode,
        ModAssignMode::Armed {
            source: ModSourceKey(2),
            ..
        }
    ));
    apply_chain_action(
        &mut model,
        DeviceRackAction::Mod(ModAction::ToggleAssign {
            source: ModSourceKey(2),
        }),
    );
    assert_eq!(model.state.selected_modulator, None);
    assert_eq!(model.state.assign_mode, ModAssignMode::Inactive);

    apply_chain_action(
        &mut model,
        DeviceRackAction::Mod(ModAction::ToggleAssign {
            source: ModSourceKey(999),
        }),
    );
    assert_eq!(model.state.selected_modulator, None);
}
