use purloom_gfx::Color;
use purloom_ui::views::{
    ChainOwner, ControlPhase, DeviceCardView, DeviceRackAction, DeviceRackState, DeviceRackView,
    ModAction, ModAssignMode, ModSourceSlot, ParamControlView,
};
use purloom_ui::WidgetId;

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRackModel {
    pub owner: ChainOwner,
    pub epoch: u64,
    pub color: Color,
    pub rack: WidgetId,
    pub cards: Vec<DeviceCardView>,
    pub modulators: Vec<ModSourceSlot>,
    pub state: DeviceRackState,
}

impl DeviceRackModel {
    pub fn as_view(&self) -> DeviceRackView<'_> {
        DeviceRackView {
            owner: &self.owner,
            epoch: self.epoch,
            color: self.color,
            rack: self.rack,
            cards: &self.cards,
            modulators: &self.modulators,
            insert_caret: None,
            empty: self.cards.is_empty().then_some("No devices"),
        }
    }
}

fn percent(param: &mut ParamControlView, value: f32) {
    let clamped = value.clamp(0.0, 1.0);
    param.value = clamped;
    param.display = if param.bipolar {
        format!("{:+.0}%", (clamped - 0.5) * 200.0)
    } else {
        format!("{:.0}%", clamped * 100.0)
    };
}

pub fn apply_chain_action(model: &mut DeviceRackModel, action: DeviceRackAction) {
    match action {
        DeviceRackAction::SelectDevice { device, .. } => {
            for card in &mut model.cards {
                card.selected = card.key == device;
            }
        }
        DeviceRackAction::ToggleBypass { device, .. } => {
            if let Some(card) = model.cards.iter_mut().find(|card| card.key == device) {
                card.enabled = !card.enabled;
            }
        }
        DeviceRackAction::ToggleCollapse { device, .. } => {
            if let Some(card) = model.cards.iter_mut().find(|card| card.key == device) {
                card.collapsed = !card.collapsed;
            }
        }
        DeviceRackAction::SetMode { device, mode, .. } => {
            if let Some(card) = model.cards.iter_mut().find(|card| card.key == device) {
                card.mode = mode;
            }
        }
        DeviceRackAction::Param {
            device,
            param,
            phase,
            value,
            ..
        } => {
            if matches!(phase, ControlPhase::Cancel) {
                return;
            }
            if let Some(ctrl) = model
                .cards
                .iter_mut()
                .find(|card| card.key == device)
                .and_then(|card| card.controls.iter_mut().find(|ctrl| ctrl.key == param))
            {
                percent(ctrl, value);
            }
        }
        DeviceRackAction::Mod(mod_action) => match mod_action {
            ModAction::ToggleAssign { source } => {
                let valid = model.modulators.iter().any(|slot| slot.key == source);
                if !valid {
                    return;
                }
                if model.state.selected_modulator == Some(source) {
                    model.state.selected_modulator = None;
                    model.state.assign_mode = ModAssignMode::Inactive;
                } else {
                    model.state.selected_modulator = Some(source);
                    model.state.assign_mode = ModAssignMode::Armed {
                        source,
                        selected_route: None,
                    };
                }
            }
            ModAction::CancelAssign => {
                model.state.selected_modulator = None;
                model.state.assign_mode = ModAssignMode::Inactive;
            }
            ModAction::SetDepth { route, depth, .. } => {
                let clamped = depth.clamp(-1.0, 1.0);
                for card in &mut model.cards {
                    for ctrl in &mut card.controls {
                        for ring in &mut ctrl.routes {
                            if ring.route == route {
                                ring.depth = clamped;
                            }
                        }
                    }
                }
                for slot in &mut model.modulators {
                    for route_ref in &mut slot.routes {
                        if route_ref.route == route {
                            route_ref.depth = clamped;
                        }
                    }
                }
            }
            ModAction::ToggleRouteEnabled { route } => {
                for card in &mut model.cards {
                    for ctrl in &mut card.controls {
                        for ring in &mut ctrl.routes {
                            if ring.route == route {
                                ring.enabled = !ring.enabled;
                            }
                        }
                    }
                }
                for slot in &mut model.modulators {
                    for route_ref in &mut slot.routes {
                        if route_ref.route == route {
                            route_ref.enabled = !route_ref.enabled;
                        }
                    }
                }
            }
            ModAction::RemoveRoute { route } => {
                for card in &mut model.cards {
                    for ctrl in &mut card.controls {
                        ctrl.routes.retain(|ring| ring.route != route);
                    }
                }
                for slot in &mut model.modulators {
                    slot.routes.retain(|route_ref| route_ref.route != route);
                }
            }
            ModAction::AssignRoute { .. }
            | ModAction::SelectRoute { .. }
            | ModAction::TogglePolarity { .. }
            | ModAction::SetCurve { .. } => {}
        },
        DeviceRackAction::PeekDevice { .. }
        | DeviceRackAction::DuplicateDevice { .. }
        | DeviceRackAction::RemoveDevice { .. }
        | DeviceRackAction::ReorderDevice { .. }
        | DeviceRackAction::SaveSuite { .. }
        | DeviceRackAction::ApplySwapRevision { .. }
        | DeviceRackAction::SelectPreset { .. }
        | DeviceRackAction::RestoreAutomation { .. }
        | DeviceRackAction::CardMenu { .. }
        | DeviceRackAction::ParamMenu { .. }
        | DeviceRackAction::SavePreset { .. }
        | DeviceRackAction::LoadPreset { .. }
        | DeviceRackAction::OpenChooser => {}
    }
}
