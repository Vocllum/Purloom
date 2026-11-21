use std::collections::BTreeMap;

use serde_json::Value;

use crate::{
    Device, DeviceId, Error, InvariantViolation, ModuleKind, PanelId, ParamKey, PresetId, Result,
    WireId, MAX_NESTING,
};

pub const SUITE_KIND: &str = "purloom.suite";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suite {
    pub name: String,
    pub nodes: Vec<Device>,
    pub node_positions: BTreeMap<DeviceId, NodePosition>,
    pub wires: Vec<Wire>,
    pub ports: Vec<SuitePort>,
    pub exposed: Vec<Exposed>,
    pub panels: Vec<Panel>,
    pub presets: Vec<Preset>,
    pub origin: Option<SuiteRef>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodePosition {
    x: f32,
    y: f32,
}

impl NodePosition {
    pub const MAX_ABS: f32 = 1_048_576.0;

    pub fn new(x: f32, y: f32) -> Result<Self> {
        Self::from_coordinates(f64::from(x), f64::from(y))
    }

    pub fn x(self) -> f32 {
        self.x
    }

    pub fn y(self) -> f32 {
        self.y
    }

    pub(crate) fn from_coordinates(x: f64, y: f64) -> Result<Self> {
        let limit = f64::from(Self::MAX_ABS);
        let range = -limit..=limit;
        if !range.contains(&x) || !range.contains(&y) {
            return Err(Error::InvariantViolation(InvariantViolation::NodePosition));
        }
        let canonical = |value: f64| {
            let value = value as f32;
            if value == 0.0 {
                0.0
            } else {
                value
            }
        };
        Ok(Self {
            x: canonical(x),
            y: canonical(y),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteRef {
    pub kind: ModuleKind,
    pub version: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub id: WireId,
    pub from: End,
    pub to: End,
    pub amount: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub node: Option<DeviceId>,
    pub key: ParamKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortDomain {
    Audio,
    Control,
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortDir {
    In,
    Out,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuitePort {
    pub key: ParamKey,
    pub domain: PortDomain,
    pub dir: PortDir,
    pub channels: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exposed {
    pub key: ParamKey,
    pub name: String,
    pub node: DeviceId,
    pub target: ParamKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub control: String,
    pub exposed: ParamKey,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub id: PanelId,
    pub name: String,
    pub schema: u32,
    pub bindings: Vec<Binding>,
    pub blob: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: PresetId,
    pub name: String,
    pub values: BTreeMap<ParamKey, f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuiteInit(pub Suite);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdMode {
    Template,
    Copy,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdMap(pub BTreeMap<u64, u64>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dangling {
    pub owner: DeviceId,
    pub item: DanglingItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DanglingItem {
    Exposed(ParamKey),
    Binding { panel: PanelId, control: String },
    PresetValue { preset: PresetId, key: ParamKey },
}

type Alloc<'a> = &'a mut dyn FnMut() -> Result<u64>;

impl Suite {
    pub fn node_position(&self, node: DeviceId) -> Option<NodePosition> {
        self.node_positions.get(&node).copied()
    }

    pub(crate) fn has_node_positions(&self) -> bool {
        !self.node_positions.is_empty()
            || self
                .nodes
                .iter()
                .filter_map(|node| node.inner.as_deref())
                .any(Self::has_node_positions)
    }

    pub fn instantiate(&self, alloc: Alloc<'_>, mode: IdMode) -> Result<(Suite, IdMap)> {
        let mut map = IdMap::default();
        let suite = renumber(self, alloc, mode, 1, &mut map)?;
        Ok((suite, map))
    }
}

fn fresh(old: u64, alloc: Alloc<'_>, map: &mut IdMap) -> Result<u64> {
    let new = alloc()?;
    match map.0.insert(old, new) {
        None => Ok(new),
        Some(_) => Err(Error::DuplicateId { id: old }),
    }
}

const NO_NODE: DeviceId = DeviceId(u64::MAX);

fn mapped(map: &IdMap, id: DeviceId, mode: IdMode) -> DeviceId {
    match (map.0.get(&id.0), mode) {
        (Some(new), _) => DeviceId(*new),
        (None, IdMode::Copy) => id,
        (None, IdMode::Template) => NO_NODE,
    }
}

fn renumber(
    suite: &Suite,
    alloc: Alloc<'_>,
    mode: IdMode,
    depth: usize,
    map: &mut IdMap,
) -> Result<Suite> {
    if depth > MAX_NESTING {
        return Err(Error::LimitExceeded("suite nesting"));
    }
    let mut nodes = Vec::with_capacity(suite.nodes.len());
    let mut node_positions = BTreeMap::new();
    for node in &suite.nodes {
        let id = DeviceId(fresh(node.id.0, alloc, map)?);
        if let Some(position) = suite.node_position(node.id) {
            node_positions.insert(id, position);
        }
        let def = match (mode, node.def) {
            (IdMode::Template, 0) => match u32::try_from(node.id.0) {
                Ok(local) if local != 0 => local,
                _ => return Err(Error::LimitExceeded("template node id")),
            },
            (_, def) => def,
        };
        let inner = node
            .inner
            .as_deref()
            .map(|inner| renumber(inner, alloc, mode, depth + 1, map).map(Box::new))
            .transpose()?;
        nodes.push(Device {
            id,
            kind: node.kind.clone(),
            module_version: node.module_version,
            enabled: node.enabled,
            params: node.params.clone(),
            assets: node.assets.clone(),
            def,
            inner,
        });
    }
    let mut wires = Vec::with_capacity(suite.wires.len());
    for wire in &suite.wires {
        let end = |end: &End| End {
            node: end.node.map(|node| mapped(map, node, mode)),
            key: end.key.clone(),
        };
        let (from, to) = (end(&wire.from), end(&wire.to));
        let id = WireId(fresh(wire.id.0, alloc, map)?);
        wires.push(Wire {
            id,
            from,
            to,
            amount: wire.amount,
        });
    }
    let exposed = suite
        .exposed
        .iter()
        .map(|exposed| Exposed {
            node: mapped(map, exposed.node, mode),
            ..exposed.clone()
        })
        .collect();
    let mut panels = Vec::with_capacity(suite.panels.len());
    for panel in &suite.panels {
        let id = PanelId(fresh(panel.id.0, alloc, map)?);
        panels.push(Panel {
            id,
            ..panel.clone()
        });
    }
    let mut presets = Vec::with_capacity(suite.presets.len());
    for preset in &suite.presets {
        let id = PresetId(fresh(preset.id.0, alloc, map)?);
        presets.push(Preset {
            id,
            ..preset.clone()
        });
    }
    Ok(Suite {
        name: suite.name.clone(),
        nodes,
        node_positions,
        wires,
        ports: suite.ports.clone(),
        exposed,
        panels,
        presets,
        origin: suite.origin.clone(),
    })
}
