use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use purloom_core::{
    Addr, AssetId, AssetStatus, Binding, Command, Device, DeviceId, End, Exposed, Panel, ParamKey,
    PortDir, PortDomain, Suite, WireId, MAX_NESTING,
};
use purloom_devices::{Dir, Domain};
use purloom_gfx::Point;
use purloom_ui::views::{
    ControlView, GraphModelNode, GraphModelPort, GraphModelWire, Inspector, InspectorControl,
    LayoutAction, NodeKind, SampleSlot, Signal, SlotView, SpareView, WireInspect,
};
use purloom_ui::MenuItem;

use super::devices::{control_view, device_name};
use super::names::{asset_name, display_text};
use super::panel_grid::{self, Cell, Goal, Refusal, Stored};
use crate::lifecycle::Generation;
use crate::studio::{BrowserId, Studio};

const MAX_PASSES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    Source,
    Node(DeviceId),
    Sink,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct SampleRef {
    pub(super) device: DeviceId,
    pub(super) key: ParamKey,
}

#[derive(Clone, Debug)]
pub(super) enum Choice {
    File,
    Module(String, u32),
    Suite(BrowserId),
}

#[derive(Clone)]
pub(super) struct GraphModel {
    pub(super) nodes: Vec<GraphModelNode>,
    pub(super) wires: Vec<GraphModelWire>,
    pub(super) inspector: Inspector,
    pub(super) catalogue: Vec<MenuItem>,
    pub(super) epoch: u64,
    slots: Vec<Slot>,
    inputs: Vec<Vec<ParamKey>>,
    outputs: Vec<Vec<ParamKey>>,
    wire_ids: Vec<WireId>,
    choices: Vec<Option<Choice>>,
    params: Vec<Option<Addr>>,
    sample_slots: Vec<SampleRef>,
    sample_node: Option<DeviceId>,
    owner: DeviceId,
    generation: Generation,
    session: u64,
    pub(super) assets: Vec<MenuItem>,
    asset_ids: Vec<AssetId>,
    asset_digest: u64,
}

#[derive(Default)]
pub(super) struct Selection {
    pub(super) node: Option<DeviceId>,
    pub(super) wire: Option<WireId>,
    pub(super) amount: Option<f32>,
}

#[derive(Clone)]
pub(super) struct LayoutModel {
    pub(super) slots: Vec<SlotView>,
    pub(super) spare: Vec<SpareView>,
    pub(super) has_panel: bool,
    pub(super) columns: u16,
    pub(super) editable: bool,
}

pub(super) enum Layout {
    Command(Command),
    Refused(&'static str),
    Nothing,
}

const NEWER_LAYOUT: &str =
    "This panel's layout comes from a newer format, so its positions are read-only here.";
const NO_ROOM: &str =
    "This panel has more controls than its grid can hold, so its positions cannot be edited.";

fn signal(domain: Domain) -> Signal {
    match domain {
        Domain::Audio => Signal::Audio,
        Domain::Control => Signal::Control,
        Domain::Event => Signal::Event,
    }
}

fn suite_signal(domain: PortDomain) -> Signal {
    match domain {
        PortDomain::Audio => Signal::Audio,
        PortDomain::Control => Signal::Control,
        PortDomain::Event => Signal::Event,
    }
}

struct Ports {
    inputs: Vec<(ParamKey, String, Signal)>,
    outputs: Vec<(ParamKey, String, Signal)>,
}

fn ports_of(studio: &Studio, device: &Device) -> Ports {
    let mut found = Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
    };
    if let Some(suite) = &device.inner {
        for port in &suite.ports {
            let entry = (
                port.key.clone(),
                display_text(port.key.as_str()),
                suite_signal(port.domain),
            );
            match port.dir {
                PortDir::In => found.inputs.push(entry),
                PortDir::Out => found.outputs.push(entry),
            }
        }
        return found;
    }
    let Some(module) = studio.graph_module(device.kind.as_str(), device.module_version) else {
        return found;
    };
    for port in module.ports.iter() {
        let Ok(key) = ParamKey::new(port.id.as_str()) else {
            continue;
        };
        let entry = (key, display_text(&port.name), signal(port.domain));
        match port.dir {
            Dir::In => found.inputs.push(entry),
            Dir::Out => found.outputs.push(entry),
        }
    }
    for definition in module.params.definitions() {
        let Ok(key) = ParamKey::new(definition.id().as_str()) else {
            continue;
        };
        let known = found.inputs.iter().any(|(known, _, _)| *known == key);
        if definition.spec().is_modulatable() && !known {
            let label = display_text(definition.name());
            found.inputs.push((key, label, Signal::Control));
        }
    }
    found
}

type Entries = Vec<(ParamKey, String, Signal)>;

fn boundary(suite: &Suite) -> (Entries, Entries) {
    let mut sources = Vec::new();
    let mut sinks = Vec::new();
    for port in &suite.ports {
        let entry = (
            port.key.clone(),
            display_text(port.key.as_str()),
            suite_signal(port.domain),
        );
        match port.dir {
            PortDir::In => sources.push(entry),
            PortDir::Out => sinks.push(entry),
        }
    }
    (sources, sinks)
}

fn short_kind(device: &Device) -> String {
    let kind = device.kind.as_str();
    kind.strip_prefix("purloom.").unwrap_or(kind).to_owned()
}

fn on_panel(outer: &Suite, node: DeviceId, target: &ParamKey) -> bool {
    outer
        .exposed
        .iter()
        .any(|exposed| exposed.node == node && &exposed.target == target)
}

fn node_controls(studio: &Studio, outer: &Suite, device: &Device) -> Vec<(Addr, String, bool)> {
    if let Some(inner) = &device.inner {
        return inner
            .exposed
            .iter()
            .map(|exposed| {
                let addr = Addr {
                    device: device.id,
                    key: exposed.key.clone(),
                };
                let shown = on_panel(outer, device.id, &exposed.key);
                (addr, exposed.name.clone(), shown)
            })
            .collect();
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
            let shown = on_panel(outer, device.id, &key);
            let addr = Addr {
                device: device.id,
                key,
            };
            Some((addr, definition.name().to_owned(), shown))
        })
        .collect()
}

impl GraphModel {
    pub(super) fn build(
        studio: &Studio,
        owner: &Device,
        selection: &Selection,
        session: u64,
    ) -> Option<Self> {
        let suite = owner.inner.as_deref()?;
        let (sources, sinks) = boundary(suite);
        let mut slots = Vec::new();
        let mut views: Vec<GraphModelNode> = Vec::new();
        let mut ins: Vec<Vec<ParamKey>> = Vec::new();
        let mut outs: Vec<Vec<ParamKey>> = Vec::new();
        let port_view = |entry: &(ParamKey, String, Signal)| GraphModelPort {
            label: entry.1.clone(),
            signal: entry.2,
            connected: false,
        };
        if !sources.is_empty() {
            slots.push(Slot::Source);
            ins.push(Vec::new());
            outs.push(sources.iter().map(|entry| entry.0.clone()).collect());
            views.push(GraphModelNode {
                name: "Suite inputs".to_owned(),
                detail: String::new(),
                kind: NodeKind::Source,
                column: 0,
                inputs: Vec::new(),
                outputs: sources.iter().map(port_view).collect(),
                selected: false,
                enabled: true,
                position: None,
            });
        }
        for node in &suite.nodes {
            let ports = ports_of(studio, node);
            slots.push(Slot::Node(node.id));
            ins.push(ports.inputs.iter().map(|entry| entry.0.clone()).collect());
            outs.push(ports.outputs.iter().map(|entry| entry.0.clone()).collect());
            views.push(GraphModelNode {
                name: device_name(node),
                detail: if node.inner.is_some() {
                    "suite".to_owned()
                } else {
                    short_kind(node)
                },
                kind: if node.inner.is_some() {
                    NodeKind::Suite
                } else {
                    NodeKind::Module
                },
                column: 0,
                inputs: ports.inputs.iter().map(port_view).collect(),
                outputs: ports.outputs.iter().map(port_view).collect(),
                selected: selection.node == Some(node.id),
                enabled: node.enabled,
                position: suite
                    .node_position(node.id)
                    .map(|at| Point::new(at.x(), at.y())),
            });
        }
        if !sinks.is_empty() {
            slots.push(Slot::Sink);
            ins.push(sinks.iter().map(|entry| entry.0.clone()).collect());
            outs.push(Vec::new());
            views.push(GraphModelNode {
                name: "Suite outputs".to_owned(),
                detail: String::new(),
                kind: NodeKind::Sink,
                column: 0,
                inputs: sinks.iter().map(port_view).collect(),
                outputs: Vec::new(),
                selected: false,
                enabled: true,
                position: None,
            });
        }
        let at = |slots: &[Slot], node: Option<DeviceId>, sink: bool| -> usize {
            match node {
                Some(id) => slots
                    .iter()
                    .position(|slot| *slot == Slot::Node(id))
                    .unwrap_or(usize::MAX),
                None => slots
                    .iter()
                    .position(|slot| *slot == if sink { Slot::Sink } else { Slot::Source })
                    .unwrap_or(usize::MAX),
            }
        };
        for wire in &suite.wires {
            let (from, to) = (
                at(&slots, wire.from.node, false),
                at(&slots, wire.to.node, true),
            );
            if let (Some(keys), Some(view)) = (outs.get_mut(from), views.get_mut(from)) {
                if !keys.contains(&wire.from.key) {
                    keys.push(wire.from.key.clone());
                    view.outputs.push(GraphModelPort {
                        label: display_text(wire.from.key.as_str()),
                        signal: Signal::Control,
                        connected: false,
                    });
                }
            }
            if let (Some(keys), Some(view)) = (ins.get_mut(to), views.get_mut(to)) {
                if !keys.contains(&wire.to.key) {
                    keys.push(wire.to.key.clone());
                    view.inputs.push(GraphModelPort {
                        label: display_text(wire.to.key.as_str()),
                        signal: Signal::Control,
                        connected: false,
                    });
                }
            }
        }
        let index_of = |node: Option<DeviceId>, sink: bool| -> usize {
            match node {
                Some(id) => slots
                    .iter()
                    .position(|slot| *slot == Slot::Node(id))
                    .unwrap_or(usize::MAX),
                None => slots
                    .iter()
                    .position(|slot| *slot == if sink { Slot::Sink } else { Slot::Source })
                    .unwrap_or(usize::MAX),
            }
        };
        let mut wires = Vec::new();
        let mut wire_ids = Vec::new();
        for wire in &suite.wires {
            let from = index_of(wire.from.node, false);
            let to = index_of(wire.to.node, true);
            let (Some(from_port), Some(to_port)) = (
                outs.get(from)
                    .and_then(|keys| keys.iter().position(|key| *key == wire.from.key)),
                ins.get(to)
                    .and_then(|keys| keys.iter().position(|key| *key == wire.to.key)),
            ) else {
                continue;
            };
            views[from].outputs[from_port].connected = true;
            views[to].inputs[to_port].connected = true;
            wires.push(GraphModelWire {
                from: (from, from_port),
                to: (to, to_port),
                amount: wire.amount as f32,
                selected: selection.wire == Some(wire.id),
                signal: views[from].outputs[from_port].signal,
            });
            wire_ids.push(wire.id);
        }
        let count = views.len();
        let depth = {
            let mut depth = vec![0_usize; count];
            for _ in 0..MAX_PASSES {
                let mut changed = false;
                for wire in &wires {
                    let wanted = depth[wire.from.0] + 1;
                    if depth[wire.to.0] < wanted && wanted <= count {
                        depth[wire.to.0] = wanted;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            depth
        };
        let last = depth.iter().copied().max().unwrap_or(0);
        for (index, view) in views.iter_mut().enumerate() {
            view.column = match slots[index] {
                Slot::Source => 0,
                Slot::Sink => last.max(1),
                Slot::Node(_) => depth[index].max(usize::from(!sources.is_empty())),
            };
        }
        let epoch = {
            let mut hasher = DefaultHasher::new();
            studio.generation().hash(&mut hasher);
            owner.id.hash(&mut hasher);
            slots.hash(&mut hasher);
            ins.hash(&mut hasher);
            outs.hash(&mut hasher);
            wire_ids.hash(&mut hasher);
            for wire in &wires {
                (wire.from, wire.to).hash(&mut hasher);
            }
            hasher.finish()
        };
        let mut model = Self {
            nodes: views,
            wires,
            inspector: Inspector::default(),
            catalogue: Vec::new(),
            epoch,
            slots,
            inputs: ins,
            outputs: outs,
            wire_ids,
            choices: Vec::new(),
            params: Vec::new(),
            sample_slots: Vec::new(),
            sample_node: None,
            owner: owner.id,
            generation: studio.generation(),
            session,
            assets: Vec::new(),
            asset_ids: Vec::new(),
            asset_digest: 0,
        };
        model.assets(studio);
        model.inspect(studio, owner, suite, selection);
        model.catalogue(studio);
        Some(model)
    }

    fn inspect(&mut self, studio: &Studio, owner: &Device, suite: &Suite, selection: &Selection) {
        let wire = selection
            .wire
            .and_then(|id| self.wire_ids.iter().position(|known| *known == id));
        if let Some(index) = wire {
            let shown = &self.wires[index];
            let name = |end: (usize, usize), output: bool| {
                let node = &self.nodes[end.0];
                let port = if output {
                    &node.outputs[end.1]
                } else {
                    &node.inputs[end.1]
                };
                format!("{} {}", node.name, port.label)
            };
            let amount = selection.amount.unwrap_or(shown.amount);
            self.inspector = Inspector {
                title: "Connection".to_owned(),
                samples: Vec::new(),
                controls: Vec::new(),
                wire: Some(WireInspect {
                    from: name(shown.from, true),
                    to: name(shown.to, false),
                    amount,
                }),
                can_remove: false,
            };
            self.params = Vec::new();
            self.sample_slots = Vec::new();
            self.sample_node = None;
            return;
        }
        let node = selection
            .node
            .and_then(|id| suite.nodes.iter().find(|candidate| candidate.id == id));
        let Some(node) = node else {
            self.inspector = Inspector {
                title: "Select a module".to_owned(),
                samples: Vec::new(),
                controls: Vec::new(),
                wire: None,
                can_remove: false,
            };
            self.params = Vec::new();
            self.sample_slots = Vec::new();
            self.sample_node = None;
            return;
        };
        let mut controls = Vec::new();
        let mut params = Vec::new();
        for (addr, label, shown) in
            node_controls(studio, owner.inner.as_deref().unwrap_or(suite), node)
        {
            let control: ControlView = control_view(studio, &addr, &label);
            controls.push(InspectorControl {
                control,
                on_panel: shown,
            });
            params.push(Some(addr));
        }
        let found = sample_slots(studio, node);
        let samples = found
            .iter()
            .map(|slot| slot.view(studio, self.identity(owner.id, &slot.target())))
            .collect();
        self.sample_slots = found.iter().map(Found::target).collect();
        self.sample_node = Some(node.id);
        self.inspector = Inspector {
            title: device_name(node),
            samples,
            controls,
            wire: None,
            can_remove: true,
        };
        self.params = params;
    }

    fn catalogue(&mut self, studio: &Studio) {
        let item = |label: &str, enabled: bool, rule: bool| MenuItem {
            label: label.to_owned(),
            shortcut: None,
            enabled,
            checked: None,
            separator_after: rule,
        };
        let mut rows = vec![
            item("From file...", true, true),
            item("Modules", false, false),
        ];
        let mut choices = vec![Some(Choice::File), None];
        for module in studio.graph_modules("") {
            let name = module.kind.strip_prefix("purloom.").unwrap_or(module.kind);
            rows.push(item(&format!("  {name}"), true, false));
            choices.push(Some(Choice::Module(module.kind.to_owned(), module.version)));
        }
        rows.push(item("Nest a suite", false, false));
        choices.push(None);
        for entry in studio.browser_entries("") {
            if matches!(entry.id, BrowserId::Asset(_)) {
                continue;
            }
            rows.push(item(
                &format!("  {}", display_text(&entry.name)),
                true,
                false,
            ));
            choices.push(Some(Choice::Suite(entry.id)));
        }
        self.catalogue = rows;
        self.choices = choices;
    }

    pub(super) fn node_at(&self, index: usize) -> Option<DeviceId> {
        match self.slots.get(index)? {
            Slot::Node(id) => Some(*id),
            _ => None,
        }
    }

    pub(super) fn placeable(
        &self,
        studio: &Studio,
        owner: DeviceId,
        index: usize,
        epoch: u64,
    ) -> Option<DeviceId> {
        let current =
            self.owner == owner && self.epoch == epoch && self.generation == studio.generation();
        current.then(|| self.node_at(index)).flatten()
    }

    fn assets(&mut self, studio: &Studio) {
        let mut found: Vec<(String, AssetId, bool)> = studio
            .project()
            .assets()
            .iter()
            .map(|(id, asset)| {
                let present = studio
                    .statuses()
                    .get(id)
                    .is_some_and(|status| matches!(status, AssetStatus::Ok));
                (asset_name(&asset.rel_path), *id, present)
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        self.assets = found
            .iter()
            .map(|(name, _, present)| MenuItem {
                label: if *present {
                    name.clone()
                } else {
                    format!("{name} (missing)")
                },
                shortcut: None,
                enabled: true,
                checked: None,
                separator_after: false,
            })
            .collect();
        self.asset_ids = found.into_iter().map(|(_, id, _)| id).collect();
        let mut hasher = DefaultHasher::new();
        self.asset_ids.hash(&mut hasher);
        self.asset_digest = hasher.finish();
    }

    pub(super) fn asset_id(&self, index: usize) -> Option<AssetId> {
        self.asset_ids.get(index).copied()
    }

    fn identity(&self, owner: DeviceId, target: &SampleRef) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.generation.hash(&mut hasher);
        self.session.hash(&mut hasher);
        owner.hash(&mut hasher);
        target.hash(&mut hasher);
        self.asset_digest.hash(&mut hasher);
        hasher.finish()
    }

    pub(super) fn live_slot(
        &self,
        studio: &Studio,
        selected: Option<DeviceId>,
        index: usize,
    ) -> Option<SampleRef> {
        let shown = self.sample_slots.get(index)?;
        let node = selected.filter(|node| self.sample_node == Some(*node))?;
        let device = studio.project().device(node)?;
        let current = sample_slots(studio, device);
        let unchanged = self.generation == studio.generation()
            && current.get(index).map(Found::target).as_ref() == Some(shown);
        unchanged.then(|| shown.clone())
    }

    pub(super) fn sole_slot(&self, selected: DeviceId) -> Option<SampleRef> {
        match self.sample_slots.as_slice() {
            [only] if self.sample_node == Some(selected) => Some(only.clone()),
            _ => None,
        }
    }

    pub(super) fn param(&self, control: usize) -> Option<Addr> {
        self.params.get(control).cloned().flatten()
    }

    pub(super) fn wire_id(&self, index: usize) -> Option<WireId> {
        self.wire_ids.get(index).copied()
    }

    pub(super) fn end(&self, index: usize, port: usize, output: bool) -> Option<End> {
        let keys = if output {
            self.outputs.get(index)?
        } else {
            self.inputs.get(index)?
        };
        let key = keys.get(port)?.clone();
        let node = match self.slots.get(index)? {
            Slot::Node(id) => Some(*id),
            Slot::Source | Slot::Sink => None,
        };
        Some(End { node, key })
    }

    pub(super) fn connect(
        &self,
        owner: DeviceId,
        from: (usize, usize),
        to: (usize, usize),
    ) -> Option<Command> {
        Some(Command::Connect {
            owner,
            from: self.end(from.0, from.1, true)?,
            to: self.end(to.0, to.1, false)?,
            amount: 1.0,
        })
    }

    pub(super) fn choice(&self, index: usize) -> Option<Choice> {
        self.choices.get(index).cloned().flatten()
    }
}

fn unique_key(suite: &Suite, wanted: &ParamKey) -> ParamKey {
    let taken: BTreeSet<&str> = suite
        .exposed
        .iter()
        .map(|exposed| exposed.key.as_str())
        .collect();
    if !taken.contains(wanted.as_str()) {
        return wanted.clone();
    }
    (2..)
        .find_map(|suffix| {
            let candidate = ParamKey::new(format!("{}-{suffix}", wanted.as_str())).ok()?;
            (!taken.contains(candidate.as_str())).then_some(candidate)
        })
        .unwrap_or_else(|| wanted.clone())
}

struct Found<'a> {
    device: &'a Device,
    key: ParamKey,
    label: String,
}

impl Found<'_> {
    fn target(&self) -> SampleRef {
        SampleRef {
            device: self.device.id,
            key: self.key.clone(),
        }
    }

    fn view(&self, studio: &Studio, identity: u64) -> SampleSlot {
        let bound = self.device.assets.get(&self.key);
        let file = bound
            .and_then(|id| studio.project().assets().get(id))
            .map(|asset| asset_name(&asset.rel_path));
        let missing = bound.is_some_and(|id| {
            !studio
                .statuses()
                .get(id)
                .is_some_and(|status| matches!(status, AssetStatus::Ok))
        });
        SampleSlot {
            label: self.label.clone(),
            file,
            missing,
            identity,
        }
    }
}

fn gather<'a>(
    studio: &Studio,
    device: &'a Device,
    path: &mut Vec<String>,
    found: &mut Vec<Found<'a>>,
) {
    if let Some(suite) = device.inner.as_deref() {
        if path.len() >= MAX_NESTING {
            return;
        }
        for child in &suite.nodes {
            let nested = child.inner.is_some();
            if nested {
                path.push(device_name(child));
            }
            gather(studio, child, path, found);
            if nested {
                path.pop();
            }
        }
        return;
    }
    let Some(module) = studio.graph_module(device.kind.as_str(), device.module_version) else {
        return;
    };
    for name in module.asset_slots {
        let Ok(key) = ParamKey::new(*name) else {
            continue;
        };
        let mut parts = path.clone();
        parts.push(display_text(name));
        found.push(Found {
            device,
            key,
            label: parts.join(" / "),
        });
    }
}

fn number_repeats(found: &mut [Found<'_>]) {
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for slot in found.iter() {
        *totals.entry(slot.label.clone()).or_default() += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for slot in found.iter_mut() {
        if totals[&slot.label] > 1 {
            let count = seen.entry(slot.label.clone()).or_default();
            *count += 1;
            slot.label = format!("{} {count}", slot.label);
        }
    }
}

fn sample_slots<'a>(studio: &Studio, node: &'a Device) -> Vec<Found<'a>> {
    let mut found = Vec::new();
    gather(studio, node, &mut Vec::new(), &mut found);
    number_repeats(&mut found);
    found
}

pub(super) fn expose(
    studio: &Studio,
    owner: &Device,
    node: DeviceId,
    addr: &Addr,
    label: &str,
) -> Option<Command> {
    let suite = owner.inner.as_deref()?;
    let target = studio.project().resolve(addr).map(|_| addr.key.clone())?;
    let key = unique_key(suite, &target);
    let mut exposed = suite.exposed.clone();
    exposed.push(Exposed {
        key: key.clone(),
        name: label.to_owned(),
        node,
        target,
    });
    let binding = Binding {
        control: key.as_str().to_owned(),
        exposed: key,
    };
    let panel = match suite.panels.first() {
        Some(panel) => {
            let mut next = panel.clone();
            next.bindings.push(binding);
            next
        }
        None => Panel {
            id: purloom_core::PanelId(0),
            name: display_text(&suite.name),
            schema: 1,
            bindings: vec![binding],
            blob: Default::default(),
        },
    };
    Some(Command::Batch(vec![
        Command::SetExposed {
            owner: owner.id,
            exposed,
        },
        Command::SetPanel {
            owner: owner.id,
            panel,
        },
    ]))
}

impl LayoutModel {
    pub(super) fn build(studio: &Studio, owner: &Device) -> Option<Self> {
        let suite = owner.inner.as_deref()?;
        let target_text = |exposed: &Exposed| {
            let name = suite
                .nodes
                .iter()
                .find(|node| node.id == exposed.node)
                .map_or_else(|| "missing".to_owned(), device_name);
            format!("{name} / {}", display_text(exposed.target.as_str()))
        };
        let available = |exposed: &Exposed| {
            let addr = Addr {
                device: owner.id,
                key: exposed.key.clone(),
            };
            studio.device_param_value(&addr).is_some()
        };
        let Some(panel) = suite.panels.first() else {
            return Some(Self {
                slots: Vec::new(),
                spare: suite
                    .exposed
                    .iter()
                    .map(|exposed| SpareView {
                        label: display_text(&exposed.name),
                        target: target_text(exposed),
                    })
                    .collect(),
                has_panel: false,
                columns: 0,
                editable: false,
            });
        };
        let controls = panel_grid::controls(panel);
        let (columns, placed, editable) = match panel_grid::read(panel) {
            Stored::Grid { columns, cells } => {
                match panel_grid::resolve(&cells, columns, &controls) {
                    Some(placed) => (columns, Some(placed), true),
                    None => (0, None, false),
                }
            }
            Stored::Auto => (0, None, true),
            Stored::Unknown => (0, None, false),
        };
        let slots = panel
            .bindings
            .iter()
            .enumerate()
            .map(|(index, binding)| {
                let cell = placed
                    .as_ref()
                    .map(|placed| (placed[index].x, placed[index].y));
                match suite.exposed.iter().find(|e| e.key == binding.exposed) {
                    Some(exposed) => SlotView {
                        label: display_text(&exposed.name),
                        target: target_text(exposed),
                        available: available(exposed),
                        cell,
                    },
                    None => SlotView {
                        label: display_text(&binding.control),
                        target: String::new(),
                        available: false,
                        cell,
                    },
                }
            })
            .collect();
        let spare = suite
            .exposed
            .iter()
            .filter(|exposed| {
                !panel
                    .bindings
                    .iter()
                    .any(|binding| binding.exposed == exposed.key)
            })
            .map(|exposed| SpareView {
                label: display_text(&exposed.name),
                target: target_text(exposed),
            })
            .collect();
        Some(Self {
            slots,
            spare,
            has_panel: true,
            columns,
            editable,
        })
    }
}

fn refused(refusal: Refusal) -> Layout {
    match refusal {
        Refusal::Newer => Layout::Refused(NEWER_LAYOUT),
        Refusal::Full => Layout::Refused(NO_ROOM),
        Refusal::Nothing => Layout::Nothing,
    }
}

pub(super) fn layout_command(owner: &Device, action: LayoutAction) -> Layout {
    let Some(suite) = owner.inner.as_deref() else {
        return Layout::Nothing;
    };
    let mut panel = match (suite.panels.first(), action) {
        (Some(panel), _) => panel.clone(),
        (None, LayoutAction::Create) => Panel {
            id: purloom_core::PanelId(0),
            name: display_text(&suite.name),
            schema: 1,
            bindings: Vec::new(),
            blob: Default::default(),
        },
        (None, _) => return Layout::Nothing,
    };
    let stored = panel_grid::read(&panel);
    let before = panel_grid::controls(&panel);
    match action {
        LayoutAction::Create => {
            panel.bindings = suite
                .exposed
                .iter()
                .map(|exposed| Binding {
                    control: exposed.key.as_str().to_owned(),
                    exposed: exposed.key.clone(),
                })
                .collect();
        }
        LayoutAction::Place {
            slot,
            x,
            y,
            columns,
        } => {
            if let Err(refusal) = panel_grid::relocate(&mut panel, slot, Goal::At(x, y), columns) {
                return refused(refusal);
            }
        }
        LayoutAction::Step {
            slot,
            dx,
            dy,
            columns,
        } => {
            if let Err(refusal) = panel_grid::relocate(&mut panel, slot, Goal::By(dx, dy), columns)
            {
                return refused(refusal);
            }
        }
        LayoutAction::Remove(slot) => {
            if slot >= panel.bindings.len() {
                return Layout::Nothing;
            }
            let removed = panel.bindings.remove(slot);
            if let Stored::Grid { columns, cells } = &stored {
                if let Some(resolved) = panel_grid::resolve(cells, *columns, &before) {
                    let kept: Vec<(String, Cell)> = before
                        .iter()
                        .cloned()
                        .zip(resolved)
                        .filter(|(control, _)| *control != removed.control)
                        .collect();
                    panel_grid::store(&mut panel, *columns, &kept, &[removed.control]);
                }
            }
        }
        LayoutAction::Add(index) => {
            let spare = suite.exposed.iter().filter(|exposed| {
                !panel
                    .bindings
                    .iter()
                    .any(|binding| binding.exposed == exposed.key)
            });
            let Some(chosen) = spare.into_iter().nth(index) else {
                return Layout::Nothing;
            };
            panel.bindings.push(Binding {
                control: chosen.key.as_str().to_owned(),
                exposed: chosen.key.clone(),
            });
            match &stored {
                Stored::Grid { columns, cells } => {
                    let after = panel_grid::controls(&panel);
                    let placed = panel_grid::resolve(cells, *columns, &before).and_then(|old| {
                        let declared = before.iter().cloned().zip(old).collect();
                        panel_grid::resolve(&declared, *columns, &after)
                    });
                    let Some(all) = placed else {
                        return Layout::Refused(NO_ROOM);
                    };
                    let pairs: Vec<(String, Cell)> = after.into_iter().zip(all).collect();
                    panel_grid::store(&mut panel, *columns, &pairs, &[]);
                }
                Stored::Auto | Stored::Unknown => {}
            }
        }
    }
    Layout::Command(Command::SetPanel {
        owner: owner.id,
        panel,
    })
}
