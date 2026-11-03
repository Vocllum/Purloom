use purloom_ui::views::{ChainAction, Control, DeviceChainView, ParamView};

fn percent(param: &mut ParamView, value: f32) {
    param.value = value;
    param.display = if param.bipolar {
        format!("{:+.0}%", (value - 0.5) * 200.0)
    } else {
        format!("{:.0}%", value * 100.0)
    };
}

/// Applies a view action to the illustrative chain state used by the window shell.
pub fn apply_chain_action(view: &mut DeviceChainView, action: ChainAction) {
    match action {
        ChainAction::Edit(edit) => {
            let Some(value) = edit.value else { return };
            match edit.control {
                Control::Param { device, param } => {
                    if let Some(param) = view
                        .devices
                        .get_mut(device)
                        .and_then(|device| device.params.get_mut(param))
                    {
                        percent(param, value);
                    }
                }
                Control::Macro(index) => {
                    if let Some(param) = view
                        .component
                        .as_mut()
                        .and_then(|component| component.macros.get_mut(index))
                    {
                        percent(param, value);
                    }
                }
                Control::Morph => {
                    if let Some(component) = view.component.as_mut() {
                        percent(&mut component.morph, value);
                    }
                }
                Control::Pan => percent(&mut view.channel.pan, value),
                Control::Volume => {
                    view.channel.volume = value;
                    view.channel.volume_display = format!("{:.0}%", value * 100.0);
                }
            }
        }
        ChainAction::SelectVariation(index) => {
            if let Some(component) = view.component.as_mut() {
                if index < component.variations.len() {
                    component.selected = index;
                }
            }
        }
        ChainAction::ToggleDevice(index) => {
            if let Some(device) = view.devices.get_mut(index) {
                device.enabled = !device.enabled;
            }
        }
        ChainAction::SelectModulator(index) => {
            view.selected_modulator = if view.selected_modulator == Some(index) {
                None
            } else {
                Some(index).filter(|&index| index < view.modulators.len())
            };
        }
    }
}
