use purloom_app::{apply_chain_action, sample_chain};
use purloom_ui::views::{ChainAction, Control, Edit};

fn edit(control: Control, value: Option<f32>) -> ChainAction {
    ChainAction::Edit(Edit {
        control,
        value,
        began: false,
        ended: false,
        cancelled: false,
    })
}

#[test]
fn edits_update_the_addressed_control_and_its_display() {
    let mut view = sample_chain();
    apply_chain_action(
        &mut view,
        edit(
            Control::Param {
                device: 1,
                param: 1,
            },
            Some(0.8),
        ),
    );
    assert_eq!(view.devices[1].params[1].value, 0.8);
    assert_eq!(view.devices[1].params[1].display, "80%");
    apply_chain_action(&mut view, edit(Control::Macro(0), Some(0.25)));
    assert_eq!(view.component.as_ref().unwrap().macros[0].display, "25%");
    apply_chain_action(&mut view, edit(Control::Morph, Some(0.5)));
    assert_eq!(view.component.as_ref().unwrap().morph.value, 0.5);
    apply_chain_action(&mut view, edit(Control::Pan, Some(0.25)));
    assert_eq!(view.channel.pan.display, "-50%");
    apply_chain_action(&mut view, edit(Control::Volume, Some(0.6)));
    assert_eq!(
        (view.channel.volume, view.channel.volume_display.as_str()),
        (0.6, "60%")
    );
}

#[test]
fn edits_without_a_value_or_target_change_nothing() {
    let original = sample_chain();
    let mut view = original.clone();
    apply_chain_action(&mut view, edit(Control::Morph, None));
    apply_chain_action(
        &mut view,
        edit(
            Control::Param {
                device: 9,
                param: 0,
            },
            Some(0.3),
        ),
    );
    apply_chain_action(&mut view, edit(Control::Macro(42), Some(0.3)));
    apply_chain_action(&mut view, ChainAction::SelectVariation(42));
    apply_chain_action(&mut view, ChainAction::ToggleDevice(42));
    assert_eq!(view, original);
}

#[test]
fn selection_and_toggles_follow_the_actions() {
    let mut view = sample_chain();
    apply_chain_action(&mut view, ChainAction::SelectVariation(3));
    assert_eq!(view.component.as_ref().unwrap().selected, 3);
    apply_chain_action(&mut view, ChainAction::ToggleDevice(0));
    assert!(!view.devices[0].enabled);
    apply_chain_action(&mut view, ChainAction::ToggleDevice(0));
    assert!(view.devices[0].enabled);
    apply_chain_action(&mut view, ChainAction::SelectModulator(2));
    assert_eq!(view.selected_modulator, Some(2));
    apply_chain_action(&mut view, ChainAction::SelectModulator(2));
    assert_eq!(view.selected_modulator, None);
    apply_chain_action(&mut view, ChainAction::SelectModulator(99));
    assert_eq!(view.selected_modulator, None);
}
