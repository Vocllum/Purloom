use purloom_core::{
    Addr, Command, Device, DeviceId, NodePosition, ParamKey, Project, Target, TrackId,
};
use purloom_devices::{Curve, Normalized, ParameterDefinition, Unit};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{
    ControlPhase, ControlView, DeviceAction, DeviceGraphAction, DeviceMode, LayoutView,
    ShellLayout, Tone,
};
use purloom_ui::{MenuItem, MenuState, Scroll, WidgetId};

use super::feedback::Report;
use super::graph::{self, Choice, GraphModel, Layout, LayoutModel, Selection};
use super::menus::Pick;
use super::names::display_text;
use super::panel_grid::{self, Stored};
use super::{ContextMenu, Dialog, Overlay, Workbench};
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::studio::{BrowserId, Studio};

const NO_TRACK: &str = "Select a track to see its devices";
const NO_DEVICES: &str = "This track has no devices yet. Choose one in the browser and insert it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SuiteRequest {
    Save(DeviceId),
    Nest(DeviceId),
    Insert(TrackId, usize),
    SavePreset(TrackId, DeviceId),
    LoadPreset(TrackId, DeviceId),
}

pub(super) struct Replacement {
    pub(super) generation: Generation,
    pub(super) track: TrackId,
    pub(super) device: DeviceId,
    pub(super) selection: Option<BrowserId>,
}

pub(super) fn rack_id(generation: Generation, track: TrackId) -> WidgetId {
    WidgetId::new("devices.rack")
        .child(generation.0)
        .child(track.0)
}

pub(super) struct Devices {
    request: Option<SuiteRequest>,
    pub(super) active: Option<DeviceId>,
    pub(super) mode: DeviceMode,
    gesture: Option<Addr>,
    abandoned: Option<Addr>,
    sample: Option<(DeviceId, ParamKey)>,
    pub(super) session: u64,
    pub(super) selection: Selection,
    model: Option<GraphModel>,
    layout_model: Option<LayoutModel>,
}

pub(super) type Cells = (u16, Vec<(u16, u16)>);

pub(super) fn panel_cells(device: &Device) -> Option<Cells> {
    let panel = device.inner.as_deref()?.panels.first()?;
    let Stored::Grid { columns, cells } = panel_grid::read(panel) else {
        return None;
    };
    let placed = panel_grid::resolve(&cells, columns, &panel_grid::controls(panel))?;
    Some((
        columns,
        placed.iter().map(|cell| (cell.x, cell.y)).collect(),
    ))
}

pub(super) struct Shown {
    pub(super) name: String,
    pub(super) controls: Vec<ControlView>,
    pub(super) empty: Option<String>,
    pub(super) graph: Option<GraphModel>,
    pub(super) layout: Option<LayoutModel>,
}

pub(super) fn device_name(device: &Device) -> String {
    match &device.inner {
        Some(suite) => display_text(&suite.name),
        None => {
            let kind = device.kind.as_str();
            let short = kind.strip_prefix("purloom.").unwrap_or(kind);
            let mut letters = short.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}

fn unit_text(definition: &ParameterDefinition, normalized: f64) -> String {
    let spec = definition.spec();
    let Ok(level) = Normalized::new(normalized as f32) else {
        return String::new();
    };
    let plain = spec.denormalize(level);
    if let Curve::Stepped { .. } = spec.curve() {
        return format!("{}", plain.round() as i64);
    }
    match definition.unit() {
        Unit::Hertz if plain >= 1_000.0 => format!("{:.2} kHz", plain / 1_000.0),
        Unit::Hertz => format!("{plain:.0} Hz"),
        Unit::Seconds if plain < 1.0 => format!("{:.0} ms", plain * 1_000.0),
        Unit::Seconds => format!("{plain:.2} s"),
        Unit::Decibels => format!("{plain:.1} dB"),
        Unit::Percent if spec.max() <= 1.0 => format!("{:.0} %", plain * 100.0),
        Unit::Percent => format!("{plain:.0} %"),
        Unit::Semitones => format!("{plain:+.1} st"),
        Unit::Bipolar => format!("{plain:+.2}"),
        Unit::Beats => format!("{plain:.2} beats"),
        Unit::Ratio | Unit::Unitless | Unit::Any => format!("{plain:.2}"),
    }
}

pub(super) fn value_text(studio: &Studio, addr: &Addr, value: f64) -> String {
    let leaf = studio.project().resolve(addr);
    let definition = leaf.as_ref().and_then(|leaf| definition_of(studio, leaf));
    definition.map_or_else(|| format!("{value:.2}"), |found| unit_text(found, value))
}

fn definition_of(studio: &Studio, leaf: &Addr) -> Option<&'static ParameterDefinition> {
    let device = studio.project().device(leaf.device)?;
    let module = studio.graph_module(device.kind.as_str(), device.module_version)?;
    module.params.get(leaf.key.as_str())
}

pub(super) fn control_view(studio: &Studio, addr: &Addr, label: &str) -> ControlView {
    let value = studio.device_param_value(addr);
    let leaf = studio.project().resolve(addr);
    let definition = leaf.as_ref().and_then(|leaf| definition_of(studio, leaf));
    let default = definition.map_or(0.0, |found| found.spec().default_normalized().value());
    let display = match (definition, value) {
        (Some(found), Some(value)) => unit_text(found, value),
        _ => String::new(),
    };
    ControlView {
        label: display_text(label),
        value: value.unwrap_or(0.0) as f32,
        default,
        display,
        bipolar: definition.is_some_and(|found| found.unit() == Unit::Bipolar),
        available: value.is_some() && definition.is_some(),
    }
}

fn panel_addrs(device: &Device) -> Vec<(Option<Addr>, String)> {
    let Some(suite) = &device.inner else {
        return Vec::new();
    };
    let exposed_addr = |key: &ParamKey| Addr {
        device: device.id,
        key: key.clone(),
    };
    let Some(panel) = suite.panels.first() else {
        return suite
            .exposed
            .iter()
            .map(|exposed| (Some(exposed_addr(&exposed.key)), exposed.name.clone()))
            .collect();
    };
    panel
        .bindings
        .iter()
        .map(|binding| {
            let found = suite
                .exposed
                .iter()
                .find(|exposed| exposed.key == binding.exposed);
            match found {
                Some(exposed) => (Some(exposed_addr(&exposed.key)), exposed.name.clone()),
                None => (None, binding.control.clone()),
            }
        })
        .collect()
}

pub(super) fn control_addrs(studio: &Studio, device: &Device) -> Vec<(Option<Addr>, String)> {
    if device.inner.is_some() {
        return panel_addrs(device);
    }
    let Some(module) = studio.graph_module(device.kind.as_str(), device.module_version) else {
        return Vec::new();
    };
    module
        .params
        .definitions()
        .iter()
        .filter_map(|definition| {
            let key = ParamKey::new(definition.id().as_str()).ok()?;
            let addr = Addr {
                device: device.id,
                key,
            };
            Some((Some(addr), definition.name().to_owned()))
        })
        .collect()
}

fn empty(text: &str) -> Shown {
    Shown {
        name: String::new(),
        controls: Vec::new(),
        empty: Some(text.to_owned()),
        graph: None,
        layout: None,
    }
}

impl Devices {
    pub(super) fn new() -> Self {
        Self {
            request: None,
            active: None,
            mode: DeviceMode::Panel,
            gesture: None,
            abandoned: None,
            sample: None,
            session: 0,
            selection: Selection::default(),
            model: None,
            layout_model: None,
        }
    }

    pub(super) fn layout_view(&self) -> Option<LayoutView<'_>> {
        let model = self.layout_model.as_ref()?;
        Some(LayoutView {
            slots: &model.slots,
            spare: &model.spare,
            has_panel: model.has_panel,
            columns: model.columns,
            editable: model.editable,
        })
    }

    pub(super) fn abandon(&mut self) {
        if let Some(addr) = self.gesture.take() {
            self.abandoned = Some(addr);
        }
        self.selection.amount = None;
        self.session = self.session.wrapping_add(1);
    }

    pub(super) fn flush(&mut self, studio: &mut Studio) -> Applied {
        match self.abandoned.take() {
            Some(addr) => studio.edit_device_param(addr, ControlPhase::Cancel, 0.0),
            None => Applied::default(),
        }
    }

    pub(super) fn holding(&self) -> bool {
        self.gesture.is_some() || self.abandoned.is_some()
    }

    pub(super) fn sample_target(&self) -> Option<(DeviceId, ParamKey)> {
        let model = self.model.as_ref()?;
        let target = model.sole_slot(self.selection.node?)?;
        Some((target.device, target.key))
    }

    pub(super) fn take_sample(&mut self) -> Option<(DeviceId, ParamKey)> {
        self.sample.take()
    }

    pub(super) fn take_request(&mut self) -> Option<SuiteRequest> {
        self.request.take()
    }

    pub(super) fn model(&self) -> Option<&GraphModel> {
        self.model.as_ref()
    }

    pub(super) fn nodes(&self) -> Vec<purloom_ui::views::GraphModelNode> {
        self.model
            .as_ref()
            .map_or_else(Vec::new, |model| model.nodes.clone())
    }

    pub(super) fn reset(&mut self) {
        self.active = None;
        self.mode = DeviceMode::Panel;
        self.gesture = None;
        self.abandoned = None;
        self.selection = Selection::default();
        self.model = None;
        self.layout_model = None;
    }

    pub(super) fn active_index(&self, project: &Project, track: TrackId) -> Option<usize> {
        let devices = &project.tracks().iter().find(|t| t.id == track)?.devices;
        let wanted = self.active?;
        devices.iter().position(|device| device.id == wanted)
    }

    pub(super) fn active_device_id(&self, project: &Project, track: TrackId) -> Option<DeviceId> {
        let devices = &project.tracks().iter().find(|t| t.id == track)?.devices;
        let idx = self.active_index(project, track).unwrap_or_default();
        devices.get(idx).map(|device| device.id)
    }

    pub(super) fn shown(&mut self, studio: &Studio, track: Option<TrackId>) -> Shown {
        let Some(track) = track else {
            self.abandon();
            return empty(NO_TRACK);
        };
        let project = studio.project();
        let Some(found) = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            self.abandon();
            return empty(NO_TRACK);
        };
        if found.devices.is_empty() {
            self.active = None;
            self.abandon();
            return empty(NO_DEVICES);
        }
        let index = self
            .active_index(project, track)
            .unwrap_or_default()
            .min(found.devices.len() - 1);
        let device = &found.devices[index];
        if self.active != Some(device.id) {
            self.selection = Selection::default();
            self.abandon();
        }
        self.active = Some(device.id);
        let can_edit = device.inner.is_some();
        if !can_edit {
            self.mode = DeviceMode::Panel;
        }
        if let Some(suite) = &device.inner {
            let node_gone = self
                .selection
                .node
                .is_some_and(|id| !suite.nodes.iter().any(|node| node.id == id));
            let wire_gone = self
                .selection
                .wire
                .is_some_and(|id| !suite.wires.iter().any(|wire| wire.id == id));
            if node_gone {
                self.selection.node = None;
            }
            if wire_gone {
                self.selection.wire = None;
                self.selection.amount = None;
            }
        }
        let graph = (self.mode == DeviceMode::Graph)
            .then(|| GraphModel::build(studio, device, &self.selection, self.session))
            .flatten();
        self.model.clone_from(&graph);
        let layout = (self.mode == DeviceMode::Layout)
            .then(|| LayoutModel::build(studio, device))
            .flatten();
        self.layout_model.clone_from(&layout);
        let controls = control_addrs(studio, device)
            .into_iter()
            .map(|(addr, label)| match addr {
                Some(addr) => control_view(studio, &addr, &label),
                None => ControlView {
                    label: display_text(&label),
                    value: 0.0,
                    default: 0.0,
                    display: String::new(),
                    bipolar: false,
                    available: false,
                },
            })
            .collect();
        Shown {
            name: device_name(device),
            controls,
            empty: None,
            graph,
            layout,
        }
    }

    pub(super) fn act(
        &mut self,
        studio: &mut Studio,
        track: Option<TrackId>,
        action: DeviceAction,
    ) -> Applied {
        let Some(track) = track else {
            return Applied::default();
        };
        let project = studio.project();
        let Some(found) = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Applied::default();
        };
        let index = self.active_index(project, track).unwrap_or_default();
        let Some(device) = found.devices.get(index) else {
            return Applied::default();
        };
        let id = device.id;
        let owner = device.clone();
        match action {
            DeviceAction::ChipMenu { .. } => Applied::default(),
            DeviceAction::Select(position) => {
                if let Some(chosen) = found.devices.get(position) {
                    self.active = Some(chosen.id);
                    self.abandon();
                }
                Applied::default()
            }
            DeviceAction::Bypass => studio.commit(Command::SetDeviceEnabled {
                id,
                enabled: !device.enabled,
            }),
            DeviceAction::Duplicate => {
                let applied = studio.commit(Command::DuplicateDevice {
                    id,
                    track,
                    position: index + 1,
                    with_lanes: false,
                });
                if let Some(created) = applied.changes.created.first().filter(|_| applied.changed) {
                    self.active = Some(DeviceId(*created));
                }
                applied
            }
            DeviceAction::Remove => {
                self.active = None;
                studio.commit(Command::RemoveDevice { id })
            }
            DeviceAction::MoveLeft | DeviceAction::MoveRight => {
                let position = if action == DeviceAction::MoveLeft {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                studio.commit(Command::MoveDevice {
                    id,
                    track,
                    position,
                })
            }
            DeviceAction::Preset(position) => {
                let preset = device
                    .inner
                    .as_ref()
                    .and_then(|suite| suite.presets.get(position))
                    .map(|preset| preset.id);
                let Some(preset) = preset else {
                    return Applied::default();
                };
                match studio.project().preset_commands(id, preset) {
                    Ok(command) => studio.commit(command),
                    Err(error) => Applied::failed(&error),
                }
            }
            DeviceAction::Param {
                control,
                phase,
                value,
            } => {
                let addrs = control_addrs(studio, device);
                let addr = addrs.get(control).and_then(|(found, _)| found.clone());
                self.param(studio, addr, phase, value)
            }
            DeviceAction::SaveSuite => {
                if owner.inner.is_some() {
                    self.request = Some(SuiteRequest::Save(id));
                }
                Applied::default()
            }
            DeviceAction::Mode(mode) => {
                self.mode = if owner.inner.is_some() {
                    mode
                } else {
                    DeviceMode::Panel
                };
                self.abandon();
                Applied::default()
            }
            DeviceAction::Layout(action) => match graph::layout_command(&owner, action) {
                Layout::Command(command) => studio.commit(command),
                Layout::Refused(reason) => Applied::failed(&reason),
                Layout::Nothing => Applied::default(),
            },
            DeviceAction::Graph(action) => self.graph_act(studio, &owner, action),
        }
    }

    fn graph_act(
        &mut self,
        studio: &mut Studio,
        owner: &Device,
        action: DeviceGraphAction,
    ) -> Applied {
        let Some(model) = self.model.clone() else {
            return Applied::default();
        };
        match action {
            DeviceGraphAction::Select(index) => {
                self.selection = Selection {
                    node: index.and_then(|index| model.node_at(index)),
                    ..Selection::default()
                };
                Applied::default()
            }
            DeviceGraphAction::SelectWire(index) => {
                self.selection = Selection {
                    wire: model.wire_id(index),
                    ..Selection::default()
                };
                Applied::default()
            }
            DeviceGraphAction::Connect { from, to, epoch } => {
                if epoch != model.epoch {
                    return Applied::default();
                }
                match model.connect(owner.id, from, to) {
                    Some(command) => studio.commit(command),
                    None => Applied::default(),
                }
            }
            DeviceGraphAction::Move {
                node,
                from,
                to,
                epoch,
            } => {
                let Some(id) = model.placeable(studio, owner.id, node, epoch) else {
                    return Applied::default();
                };
                let stored = studio.project().node_position(owner.id, id).ok().flatten();
                if stored.map(|at| (at.x(), at.y())) != from.map(|at| (at.x, at.y)) {
                    return Applied::default();
                }
                match NodePosition::new(to.x, to.y) {
                    Ok(position) => studio.set_node_position(owner.id, id, Some(position)),
                    Err(error) => Applied::failed(&error),
                }
            }
            DeviceGraphAction::ResetPosition { node, epoch } => {
                match model.placeable(studio, owner.id, node, epoch) {
                    Some(id) => studio.set_node_position(owner.id, id, None),
                    None => Applied::default(),
                }
            }
            DeviceGraphAction::Disconnect => {
                let Some(id) = self.selection.wire.take() else {
                    return Applied::default();
                };
                self.selection.amount = None;
                studio.commit(Command::Disconnect { id })
            }
            DeviceGraphAction::Remove => {
                let Some(id) = self.selection.node.take() else {
                    return Applied::default();
                };
                studio.commit(Command::RemoveNode { id })
            }
            DeviceGraphAction::Add(index) => {
                let applied = match model.choice(index) {
                    Some(Choice::Module(kind, version)) => {
                        studio.insert_module_node(owner.id, &kind, version)
                    }
                    Some(Choice::Suite(entry)) => {
                        studio.insert_factory_suite_node(&entry, owner.id)
                    }
                    Some(Choice::File) => {
                        self.request = Some(SuiteRequest::Nest(owner.id));
                        return Applied::default();
                    }
                    None => return Applied::default(),
                };
                if let Some(created) = applied.changes.created.first().filter(|_| applied.changed) {
                    self.selection = Selection {
                        node: Some(DeviceId(*created)),
                        ..Selection::default()
                    };
                }
                applied
            }
            DeviceGraphAction::Amount { phase, value } => self.amount(studio, phase, value),
            DeviceGraphAction::Param {
                control,
                phase,
                value,
            } => self.param(studio, model.param(control), phase, value),
            DeviceGraphAction::PickSample(index) => {
                if let Some(target) = model.live_slot(studio, self.selection.node, index) {
                    self.sample = Some((target.device, target.key));
                }
                Applied::default()
            }
            DeviceGraphAction::UseAsset { slot, asset } => {
                let target = model.live_slot(studio, self.selection.node, slot);
                let (Some(target), Some(asset)) = (target, model.asset_id(asset)) else {
                    return Applied::default();
                };
                studio.commit(Command::SetDeviceAsset {
                    id: target.device,
                    slot: target.key,
                    asset: Some(asset),
                })
            }
            DeviceGraphAction::ClearSample(index) => {
                let Some(target) = model.live_slot(studio, self.selection.node, index) else {
                    return Applied::default();
                };
                studio.commit(Command::SetDeviceAsset {
                    id: target.device,
                    slot: target.key,
                    asset: None,
                })
            }
            DeviceGraphAction::Expose(control) => {
                let (Some(node), Some(addr)) = (self.selection.node, model.param(control)) else {
                    return Applied::default();
                };
                let label = model
                    .inspector
                    .controls
                    .get(control)
                    .map(|item| item.control.label.clone())
                    .unwrap_or_default();
                match graph::expose(studio, owner, node, &addr, &label) {
                    Some(command) => studio.commit(command),
                    None => Applied::default(),
                }
            }
        }
    }

    fn amount(&mut self, studio: &mut Studio, phase: ControlPhase, value: f32) -> Applied {
        let Some(id) = self.selection.wire else {
            return Applied::default();
        };
        let value = f64::from(value).clamp(-1.0, 1.0);
        match phase {
            ControlPhase::Begin | ControlPhase::Update => {
                self.selection.amount = Some(value as f32);
                Applied::default()
            }
            ControlPhase::Cancel => {
                self.selection.amount = None;
                Applied::default()
            }
            ControlPhase::End | ControlPhase::Instant => {
                self.selection.amount = None;
                studio.commit(Command::SetWireAmount { id, amount: value })
            }
        }
    }

    pub(super) fn resolved_param_target(
        &self,
        studio: &Studio,
        track: TrackId,
        control: usize,
        phase: ControlPhase,
    ) -> Option<Target> {
        let project = studio.project();
        let addr = match phase {
            ControlPhase::Begin | ControlPhase::Instant => {
                let owner = project.tracks().iter().find(|t| t.id == track)?;
                let device = self
                    .active_device_id(project, track)
                    .and_then(|id| owner.devices.iter().find(|d| d.id == id))
                    .or_else(|| owner.devices.first())?;
                control_addrs(studio, device)
                    .get(control)
                    .and_then(|(found, _)| found.clone())?
            }
            ControlPhase::Update | ControlPhase::End | ControlPhase::Cancel => {
                self.gesture.clone()?
            }
        };
        let leaf = project.resolve(&addr)?;
        Some(Target::Param(leaf))
    }

    pub(super) fn resolved_graph_param_target(
        &self,
        studio: &Studio,
        control: usize,
        phase: ControlPhase,
    ) -> Option<Target> {
        let project = studio.project();
        let addr = match phase {
            ControlPhase::Begin | ControlPhase::Instant => self.model.as_ref()?.param(control)?,
            ControlPhase::Update | ControlPhase::End | ControlPhase::Cancel => {
                self.gesture.clone()?
            }
        };
        let leaf = project.resolve(&addr)?;
        Some(Target::Param(leaf))
    }

    fn param(
        &mut self,
        studio: &mut Studio,
        addr: Option<Addr>,
        phase: ControlPhase,
        value: f32,
    ) -> Applied {
        let value = f64::from(value).clamp(0.0, 1.0);
        match phase {
            ControlPhase::Begin | ControlPhase::Instant => {
                let Some(addr) = addr else {
                    return Applied::default();
                };
                if phase == ControlPhase::Begin {
                    self.gesture = Some(addr.clone());
                }
                studio.edit_device_param(addr, phase, value)
            }
            ControlPhase::Update | ControlPhase::End | ControlPhase::Cancel => {
                let Some(held) = self.gesture.clone() else {
                    return Applied::default();
                };
                if phase != ControlPhase::Update {
                    self.gesture = None;
                }
                studio.edit_device_param(held, phase, value)
            }
        }
    }
}

impl Workbench {
    fn visible_device(&self, track: TrackId, id: DeviceId, layout: ShellLayout) -> bool {
        if !self.studio.is_open() || !self.devices_open() || self.current_track() != Some(track) {
            return false;
        }
        let area = if self.nav.full {
            layout.page
        } else {
            layout.dock
        };
        if area.width <= 0.0 || area.height <= 0.0 {
            return false;
        }
        self.project()
            .tracks()
            .iter()
            .find(|owner| owner.id == track)
            .is_some_and(|owner| owner.devices.iter().any(|device| device.id == id))
    }

    pub(super) fn open_replacement_menu(
        &mut self,
        rack: WidgetId,
        device: DeviceId,
        at: Point,
        layout: ShellLayout,
    ) {
        let generation = self.studio.generation();
        let Some(track) = self.current_track() else {
            return;
        };
        if self.dialog() != Dialog::None
            || rack != rack_id(generation, track)
            || !self.visible_device(track, device, layout)
        {
            return;
        }
        self.browser.refresh(&self.studio, &self.plugins);
        let selection = self.browser.replacement_selection(generation).cloned();
        let label = selection
            .as_ref()
            .and_then(|_| self.browser.chosen())
            .map_or_else(
                || "Replace with Browser selection".to_owned(),
                |entry| format!("Replace with {}", entry.name),
            );
        let request = Replacement {
            generation,
            track,
            device,
            selection,
        };
        self.modals.context = Some(ContextMenu {
            state: MenuState {
                open: true,
                anchor: Rect::new(at.x, at.y, 0.0, 0.0),
                highlighted: None,
            },
            items: vec![MenuItem {
                label,
                shortcut: None,
                enabled: true,
                checked: None,
                separator_after: false,
            }],
            picks: vec![Pick::ReplaceDevice(request)],
            keep_open: false,
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn replace_device(&mut self, request: &Replacement, layout: ShellLayout) {
        let old_name = self.project().device(request.device).map(device_name);
        let result = self.apply_replacement(request, layout);
        self.frame_state.touched += 1;
        match result {
            Ok((applied, kept_lanes)) => {
                self.after(applied);
                if let (Some(old_name), Some(new)) =
                    (old_name, self.project().device(request.device))
                {
                    let new_name = device_name(new);
                    let note = format!(
                        "Replaced {old_name} with {new_name}. Hand-set values reset to factory defaults."
                    );
                    let note = match kept_lanes {
                        0 => note,
                        1 => format!("{note} Kept 1 automation lane."),
                        count => format!("{note} Kept {count} automation lanes."),
                    };
                    self.feedback.note(note, Tone::Info, self.frame_state.now);
                }
            }
            Err(lines) => {
                let report = Report {
                    title: "Device replacement refused".to_owned(),
                    lines: lines.iter().map(|line| display_text(line)).collect(),
                };
                self.modals.overlays.push(Overlay::ReplacementReport {
                    report,
                    scroll: Scroll::default(),
                });
            }
        }
    }

    fn apply_replacement(
        &mut self,
        request: &Replacement,
        layout: ShellLayout,
    ) -> Result<(Applied, usize), Vec<String>> {
        let refuse = |text: &str| Err(vec![text.to_owned()]);
        let generation = self.studio.generation();
        if request.generation != generation {
            return refuse("The project changed. Select the device again.");
        }
        if !self.visible_device(request.track, request.device, layout) {
            return refuse("The chosen device is no longer visible on this track.");
        }
        if self.device_gesture_active() || self.dialog() != Dialog::None {
            return refuse("Finish the current edit before replacing a device.");
        }
        self.browser.refresh(&self.studio, &self.plugins);
        let Some(selection) = request.selection.as_ref() else {
            return refuse("Choose a factory device in the Browser first.");
        };
        if self.browser.replacement_selection(generation) != Some(selection) {
            return refuse("The Browser selection changed. Open the device menu again.");
        }
        self.studio
            .replace_browser_device(generation, request.track, request.device, selection)
    }
}
