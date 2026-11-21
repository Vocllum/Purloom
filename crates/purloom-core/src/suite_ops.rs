use std::collections::BTreeSet;

use crate::command::{owned_step, Command, Edit, Step};
use crate::model::{validate_param_value, validate_params};
use crate::suite::{Exposed, IdMode, Panel, Preset, Suite, SuiteInit, SuitePort, Wire, SUITE_KIND};
use crate::suite_check::{check_blob, check_blobs, validate_amount, validate_suite};
use crate::suite_index::{Place, Slot};
use crate::suite_swap::{put_back, put_back_node, swap_node, swap_slot};
use crate::{
    Addr, Device, DeviceId, Error, InvariantViolation, NodePosition, PanelId, PresetId, Project,
    Result, TrackId, WireId, MAX_SUITE_PRESETS,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Lists {
    Ports(Vec<SuitePort>),
    Exposed(Vec<Exposed>),
    Presets(Vec<Preset>),
}

impl Lists {
    fn swap(self, suite: &mut Suite) -> Self {
        match self {
            Self::Ports(new) => Self::Ports(std::mem::replace(&mut suite.ports, new)),
            Self::Exposed(new) => Self::Exposed(std::mem::replace(&mut suite.exposed, new)),
            Self::Presets(new) => Self::Presets(std::mem::replace(&mut suite.presets, new)),
        }
    }
}

fn violation(violation: InvariantViolation) -> Error {
    Error::InvariantViolation(violation)
}

impl Project {
    pub(crate) fn apply_suite_command(&mut self, command: Command) -> Result<Step> {
        let next_id = self.next_id;
        let result = self.plan(command).and_then(|(forward, track)| {
            let inverse = forward.apply(self)?;
            Ok(owned_step(track, forward, inverse))
        });
        if result.is_err() {
            self.next_id = next_id;
        }
        result
    }

    fn instantiate_init(&mut self, init: &SuiteInit) -> Result<Suite> {
        validate_suite(&init.0, 1)?;
        check_blobs(&init.0)?;
        let mut alloc = || self.allocate_id();
        init.0
            .instantiate(&mut alloc, IdMode::Template)
            .map(|(suite, _)| suite)
    }

    fn suite_track(&self, owner: DeviceId) -> Result<TrackId> {
        self.suite(owner)?;
        self.owner_track(owner).ok_or(Error::MissingDevice(owner))
    }

    fn wire_owner(&self, id: WireId) -> Result<DeviceId> {
        match self.ids.slot(id.0) {
            Some(Slot::Wire(owner)) => Ok(owner),
            _ => Err(Error::MissingWire(id)),
        }
    }

    fn plan(&mut self, command: Command) -> Result<(Edit, TrackId)> {
        Ok(match command {
            Command::AddSuiteDevice {
                track,
                position,
                kind,
                module_version,
                params,
                inner,
            } => {
                if kind.as_str() != SUITE_KIND || !params.is_empty() {
                    return Err(violation(InvariantViolation::SuiteDevice));
                }
                let id = DeviceId(self.allocate_id()?);
                let inner = Some(Box::new(self.instantiate_init(&inner)?));
                let device = Device {
                    id,
                    kind,
                    module_version,
                    enabled: true,
                    params,
                    assets: Default::default(),
                    def: 0,
                    inner,
                };
                (
                    Edit::RestoreDevice {
                        track,
                        position,
                        device,
                    },
                    track,
                )
            }
            Command::AddNode {
                owner,
                kind,
                module_version,
                params,
                inner,
            } => {
                let track = self.suite_track(owner)?;
                let index = self.suite(owner)?.nodes.len();
                let params = validate_params(params)?;
                if (kind.as_str() == SUITE_KIND) != inner.is_some()
                    || (inner.is_some() && !params.is_empty())
                {
                    return Err(violation(InvariantViolation::SuiteDevice));
                }
                let id = DeviceId(self.allocate_id()?);
                let inner = inner
                    .map(|init| self.instantiate_init(&init).map(Box::new))
                    .transpose()?;
                let node = Device {
                    id,
                    kind,
                    module_version,
                    enabled: true,
                    params,
                    assets: Default::default(),
                    def: 0,
                    inner,
                };
                let edit = Edit::NodeSlot {
                    owner,
                    id,
                    index,
                    node: Some(node),
                    position: None,
                    wires: Vec::new(),
                };
                (edit, track)
            }
            Command::RemoveNode { id } => {
                let Some(Place::Suite(owner)) = self.ids.place(id) else {
                    return Err(Error::MissingDevice(id));
                };
                let edit = Edit::NodeSlot {
                    owner,
                    id,
                    index: 0,
                    node: None,
                    position: None,
                    wires: Vec::new(),
                };
                (edit, self.suite_track(owner)?)
            }
            Command::Connect {
                owner,
                from,
                to,
                amount,
            } => {
                let track = self.suite_track(owner)?;
                let index = self.suite(owner)?.wires.len();
                let amount = validate_amount(amount)?;
                let id = WireId(self.allocate_id()?);
                let wire = Some(Wire {
                    id,
                    from,
                    to,
                    amount,
                });
                (
                    Edit::WireSlot {
                        owner,
                        id,
                        index,
                        wire,
                    },
                    track,
                )
            }
            Command::Disconnect { id } => {
                let owner = self.wire_owner(id)?;
                let edit = Edit::WireSlot {
                    owner,
                    id,
                    index: 0,
                    wire: None,
                };
                (edit, self.suite_track(owner)?)
            }
            Command::SetWireAmount { id, amount } => {
                let owner = self.wire_owner(id)?;
                let amount = validate_amount(amount)?;
                let (index, wire) = self
                    .suite(owner)?
                    .wires
                    .iter()
                    .enumerate()
                    .find(|(_, wire)| wire.id == id)
                    .map(|(index, wire)| {
                        (
                            index,
                            Wire {
                                amount,
                                ..wire.clone()
                            },
                        )
                    })
                    .ok_or(Error::MissingWire(id))?;
                let edit = Edit::WireSlot {
                    owner,
                    id,
                    index,
                    wire: Some(wire),
                };
                (edit, self.suite_track(owner)?)
            }
            Command::SetSuitePorts { owner, ports } => {
                let lists = Lists::Ports(ports);
                (Edit::SetLists { owner, lists }, self.suite_track(owner)?)
            }
            Command::SetExposed { owner, exposed } => {
                let lists = Lists::Exposed(exposed);
                (Edit::SetLists { owner, lists }, self.suite_track(owner)?)
            }
            Command::SetPresets { owner, presets } => {
                let track = self.suite_track(owner)?;
                if presets.len() > MAX_SUITE_PRESETS {
                    return Err(Error::LimitExceeded("suite presets"));
                }
                let known: BTreeSet<PresetId> = self
                    .suite(owner)?
                    .presets
                    .iter()
                    .map(|preset| preset.id)
                    .collect();
                let mut resolved = Vec::with_capacity(presets.len());
                for preset in presets {
                    let id = if known.contains(&preset.id) {
                        preset.id
                    } else {
                        PresetId(self.allocate_id()?)
                    };
                    let values = preset
                        .values
                        .into_iter()
                        .map(|(key, value)| Ok((key, validate_param_value(value)?)))
                        .collect::<Result<_>>()?;
                    resolved.push(Preset {
                        id,
                        values,
                        ..preset
                    });
                }
                let lists = Lists::Presets(resolved);
                (Edit::SetLists { owner, lists }, track)
            }
            Command::SetPanel { owner, panel } => {
                let track = self.suite_track(owner)?;
                let panels = &self.suite(owner)?.panels;
                let known = panels.iter().position(|known| known.id == panel.id);
                let len = panels.len();
                let (index, id) = match known {
                    Some(index) => (index, panel.id),
                    None => (len, PanelId(self.allocate_id()?)),
                };
                let panel = Some(Panel { id, ..panel });
                (
                    Edit::PanelSlot {
                        owner,
                        id,
                        index,
                        panel,
                    },
                    track,
                )
            }
            Command::RemovePanel { owner, id } => {
                let edit = Edit::PanelSlot {
                    owner,
                    id,
                    index: 0,
                    panel: None,
                };
                (edit, self.suite_track(owner)?)
            }
            _ => unreachable!("only suite commands are planned here"),
        })
    }

    pub fn node_position(&self, owner: DeviceId, node: DeviceId) -> Result<Option<NodePosition>> {
        let suite = self.suite(owner)?;
        if self.ids.place(node) != Some(Place::Suite(owner)) {
            return Err(Error::MissingDevice(node));
        }
        Ok(suite.node_position(node))
    }

    pub(crate) fn replace_node_position(
        &mut self,
        owner: DeviceId,
        node: DeviceId,
        position: Option<NodePosition>,
    ) -> Result<Option<NodePosition>> {
        let old = self.node_position(owner, node)?;
        if old != position {
            let positions = &mut self.suite_mut(owner)?.node_positions;
            match position {
                Some(position) => positions.insert(node, position),
                None => positions.remove(&node),
            };
        }
        Ok(old)
    }

    pub(crate) fn apply_node_slot(
        &mut self,
        owner: DeviceId,
        id: DeviceId,
        index: usize,
        node: Option<Device>,
        position: Option<NodePosition>,
        wires: Vec<(usize, Wire)>,
    ) -> Result<Edit> {
        if let Some(node) = &node {
            self.validate_device_assets(node)?;
        }
        if let Some(inner) = node.as_ref().and_then(|node| node.inner.as_deref()) {
            check_blobs(inner)?;
        }
        let old = self.edit_suite(
            owner,
            |suite| swap_node(suite, id, index, node, position, wires),
            |suite, old| put_back_node(suite, id, old),
        )?;
        Ok(match old {
            Some((index, node, position, wires)) => Edit::NodeSlot {
                owner,
                id,
                index,
                node: Some(node),
                position,
                wires,
            },
            None => Edit::NodeSlot {
                owner,
                id,
                index: 0,
                node: None,
                position: None,
                wires: Vec::new(),
            },
        })
    }

    pub(crate) fn apply_wire_slot(
        &mut self,
        owner: DeviceId,
        id: WireId,
        index: usize,
        wire: Option<Wire>,
    ) -> Result<Edit> {
        let old = self.edit_suite(
            owner,
            |suite| {
                let (wrong, missing) = (
                    violation(InvariantViolation::WireEnd),
                    Error::MissingWire(id),
                );
                swap_slot(
                    &mut suite.wires,
                    |known| known.id == id,
                    index,
                    wire,
                    wrong,
                    missing,
                )
            },
            |suite, old| put_back(&mut suite.wires, |known| known.id == id, old),
        )?;
        let (index, wire) = old.map_or((0, None), |(at, wire)| (at, Some(wire)));
        Ok(Edit::WireSlot {
            owner,
            id,
            index,
            wire,
        })
    }

    pub(crate) fn apply_panel_slot(
        &mut self,
        owner: DeviceId,
        id: PanelId,
        index: usize,
        panel: Option<Panel>,
    ) -> Result<Edit> {
        if let Some(panel) = &panel {
            check_blob(&panel.blob)?;
        }
        let old = self.edit_suite(
            owner,
            |suite| {
                let (wrong, missing) = (
                    violation(InvariantViolation::SuiteKey),
                    Error::MissingPanel(id),
                );
                swap_slot(
                    &mut suite.panels,
                    |known| known.id == id,
                    index,
                    panel,
                    wrong,
                    missing,
                )
            },
            |suite, old| put_back(&mut suite.panels, |known| known.id == id, old),
        )?;
        let (index, panel) = old.map_or((0, None), |(at, panel)| (at, Some(panel)));
        Ok(Edit::PanelSlot {
            owner,
            id,
            index,
            panel,
        })
    }

    pub(crate) fn apply_lists(&mut self, owner: DeviceId, lists: Lists) -> Result<Edit> {
        let old = self.edit_suite(
            owner,
            |suite| Ok(lists.swap(suite)),
            |suite, old| drop(old.swap(suite)),
        )?;
        Ok(Edit::SetLists { owner, lists: old })
    }

    pub fn preset_commands(&self, device: DeviceId, preset: PresetId) -> Result<Command> {
        let found = self
            .suite(device)?
            .presets
            .iter()
            .find(|known| known.id == preset)
            .ok_or(Error::MissingPreset(preset))?;
        let commands: Vec<Command> = found
            .values
            .iter()
            .filter_map(|(key, value)| {
                let leaf = self.resolve(&Addr {
                    device,
                    key: key.clone(),
                })?;
                self.device(leaf.device)?
                    .inner
                    .is_none()
                    .then_some(Command::SetDeviceParam {
                        id: leaf.device,
                        key: leaf.key,
                        value: *value,
                    })
            })
            .collect();
        if commands.is_empty() {
            return Err(violation(InvariantViolation::EmptyBatch));
        }
        Ok(Command::Batch(commands))
    }
}
