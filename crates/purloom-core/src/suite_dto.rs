use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dto::{
    build_device_at, device_dto, items, prune_all, prune_device, retain_keys, DeviceDto, TrackDto,
};
use crate::model::validate_param_value;
use crate::suite::{
    Binding, End, Exposed, NodePosition, Panel, PortDir, PortDomain, Preset, Suite, SuitePort,
    SuiteRef, Wire,
};
use crate::suite_check::{check_blob, check_counts, validate_amount};
use crate::{
    DeviceId, Error, ModuleKind, PanelId, ParamKey, PresetId, Result, WireId, MAX_NESTING,
    MAX_NODES_PER_PROJECT, MAX_SUITE_NODES,
};

pub(crate) const SUITE_KEYS: [&str; 9] = [
    "name",
    "nodes",
    "node_positions",
    "wires",
    "ports",
    "exposed",
    "panels",
    "presets",
    "origin",
];
const NODE_POSITION_KEYS: [&str; 3] = ["node", "x", "y"];
pub(crate) const WIRE_KEYS: [&str; 4] = ["id", "from", "to", "amount"];
pub(crate) const END_KEYS: [&str; 2] = ["node", "key"];
pub(crate) const PORT_KEYS: [&str; 4] = ["key", "domain", "dir", "channels"];
pub(crate) const EXPOSED_KEYS: [&str; 4] = ["key", "name", "node", "target"];
pub(crate) const PANEL_KEYS: [&str; 5] = ["id", "name", "schema", "bindings", "blob"];
pub(crate) const BINDING_KEYS: [&str; 2] = ["control", "exposed"];
pub(crate) const PRESET_KEYS: [&str; 3] = ["id", "name", "values"];
pub(crate) const ORIGIN_KEYS: [&str; 2] = ["kind", "version"];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SuiteDto {
    #[serde(default)]
    name: String,
    #[serde(default)]
    nodes: Vec<DeviceDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    node_positions: Vec<NodePositionDto>,
    #[serde(default)]
    wires: Vec<WireDto>,
    #[serde(default)]
    ports: Vec<PortDto>,
    #[serde(default)]
    exposed: Vec<ExposedDto>,
    #[serde(default)]
    panels: Vec<PanelDto>,
    #[serde(default)]
    presets: Vec<PresetDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<OriginDto>,
}

impl SuiteDto {
    pub(crate) fn has_node_positions(&self) -> bool {
        !self.node_positions.is_empty()
            || self
                .nodes
                .iter()
                .filter_map(|node| node.inner.as_deref())
                .any(Self::has_node_positions)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NodePositionDto {
    node: u64,
    x: f64,
    y: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireDto {
    id: u64,
    from: EndDto,
    to: EndDto,
    amount: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EndDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    node: Option<u64>,
    key: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum DomainDto {
    Audio,
    Control,
    Event,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum DirDto {
    In,
    Out,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortDto {
    key: String,
    domain: DomainDto,
    dir: DirDto,
    channels: u8,
}

fn domain_dto(domain: PortDomain) -> DomainDto {
    match domain {
        PortDomain::Audio => DomainDto::Audio,
        PortDomain::Control => DomainDto::Control,
        PortDomain::Event => DomainDto::Event,
    }
}

fn build_domain(dto: DomainDto) -> PortDomain {
    match dto {
        DomainDto::Audio => PortDomain::Audio,
        DomainDto::Control => PortDomain::Control,
        DomainDto::Event => PortDomain::Event,
    }
}

fn dir_dto(dir: PortDir) -> DirDto {
    match dir {
        PortDir::In => DirDto::In,
        PortDir::Out => DirDto::Out,
    }
}

fn build_dir(dto: DirDto) -> PortDir {
    match dto {
        DirDto::In => PortDir::In,
        DirDto::Out => PortDir::Out,
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExposedDto {
    key: String,
    name: String,
    node: u64,
    target: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PanelDto {
    id: u64,
    name: String,
    schema: u32,
    #[serde(default)]
    bindings: Vec<BindingDto>,
    #[serde(default)]
    blob: Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BindingDto {
    control: String,
    exposed: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetDto {
    id: u64,
    name: String,
    values: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OriginDto {
    kind: String,
    version: u32,
}

pub(crate) fn prune_suite(suite: &mut Value) {
    let Some(map) = retain_keys(suite, &SUITE_KEYS) else {
        return;
    };
    for node in items(map.get_mut("nodes")) {
        prune_device(node);
    }
    prune_all(map.get_mut("node_positions"), &NODE_POSITION_KEYS);
    for wire in items(map.get_mut("wires")) {
        if let Some(wire) = retain_keys(wire, &WIRE_KEYS) {
            for end in ["from", "to"] {
                if let Some(end) = wire.get_mut(end) {
                    retain_keys(end, &END_KEYS);
                }
            }
        }
    }
    prune_all(map.get_mut("ports"), &PORT_KEYS);
    prune_all(map.get_mut("exposed"), &EXPOSED_KEYS);
    for panel in items(map.get_mut("panels")) {
        if let Some(panel) = retain_keys(panel, &PANEL_KEYS) {
            prune_all(panel.get_mut("bindings"), &BINDING_KEYS);
        }
    }
    prune_all(map.get_mut("presets"), &PRESET_KEYS);
    if let Some(origin) = map.get_mut("origin") {
        retain_keys(origin, &ORIGIN_KEYS);
    }
}

fn end_dto(end: &End) -> EndDto {
    EndDto {
        node: end.node.map(|node| node.0),
        key: end.key.as_str().to_owned(),
    }
}

pub(crate) fn suite_dto(suite: &Suite) -> SuiteDto {
    SuiteDto {
        name: suite.name.clone(),
        nodes: suite.nodes.iter().map(device_dto).collect(),
        node_positions: suite
            .node_positions
            .iter()
            .map(|(node, position)| NodePositionDto {
                node: node.0,
                x: f64::from(position.x()),
                y: f64::from(position.y()),
            })
            .collect(),
        wires: suite
            .wires
            .iter()
            .map(|wire| WireDto {
                id: wire.id.0,
                from: end_dto(&wire.from),
                to: end_dto(&wire.to),
                amount: wire.amount,
            })
            .collect(),
        ports: suite
            .ports
            .iter()
            .map(|port| PortDto {
                key: port.key.as_str().to_owned(),
                domain: domain_dto(port.domain),
                dir: dir_dto(port.dir),
                channels: port.channels,
            })
            .collect(),
        exposed: suite
            .exposed
            .iter()
            .map(|exposed| ExposedDto {
                key: exposed.key.as_str().to_owned(),
                name: exposed.name.clone(),
                node: exposed.node.0,
                target: exposed.target.as_str().to_owned(),
            })
            .collect(),
        panels: suite
            .panels
            .iter()
            .map(|panel| PanelDto {
                id: panel.id.0,
                name: panel.name.clone(),
                schema: panel.schema,
                bindings: panel
                    .bindings
                    .iter()
                    .map(|binding| BindingDto {
                        control: binding.control.clone(),
                        exposed: binding.exposed.as_str().to_owned(),
                    })
                    .collect(),
                blob: panel.blob.clone(),
            })
            .collect(),
        presets: suite
            .presets
            .iter()
            .map(|preset| PresetDto {
                id: preset.id.0,
                name: preset.name.clone(),
                values: preset
                    .values
                    .iter()
                    .map(|(key, value)| (key.as_str().to_owned(), *value))
                    .collect(),
            })
            .collect(),
        origin: suite.origin.as_ref().map(|origin| OriginDto {
            kind: origin.kind.as_str().to_owned(),
            version: origin.version,
        }),
    }
}

fn check_suite_limits(suite: &SuiteDto, depth: usize, nodes: &mut usize) -> Result<()> {
    if depth > MAX_NESTING {
        return Err(Error::LimitExceeded("suite nesting"));
    }
    *nodes += suite.nodes.len();
    if *nodes > MAX_NODES_PER_PROJECT {
        return Err(Error::LimitExceeded("nodes per project"));
    }
    suite
        .panels
        .iter()
        .try_for_each(|panel| check_blob(&panel.blob))?;
    suite
        .nodes
        .iter()
        .filter_map(|node| node.inner.as_deref())
        .try_for_each(|inner| check_suite_limits(inner, depth + 1, nodes))
}

pub(crate) fn check_file_limits(tracks: &[TrackDto]) -> Result<()> {
    let mut nodes = 0;
    tracks
        .iter()
        .flat_map(|track| &track.devices)
        .filter_map(|device| device.inner.as_deref())
        .try_for_each(|inner| check_suite_limits(inner, 1, &mut nodes))
}

fn build_end(dto: EndDto) -> Result<End> {
    Ok(End {
        node: dto.node.map(DeviceId),
        key: ParamKey::new(dto.key)?,
    })
}

pub(crate) fn build_suite(dto: SuiteDto, depth: usize) -> Result<Suite> {
    if depth > MAX_NESTING {
        return Err(Error::LimitExceeded("suite nesting"));
    }
    check_counts(
        dto.nodes.len(),
        dto.wires.len(),
        dto.ports.len(),
        dto.exposed.len(),
        dto.panels.len(),
        dto.presets.len(),
    )?;
    let nodes = dto
        .nodes
        .into_iter()
        .map(|node| build_device_at(node, depth))
        .collect::<Result<_>>()?;
    if dto.node_positions.len() > MAX_SUITE_NODES {
        return Err(Error::LimitExceeded("suite node positions"));
    }
    let mut node_positions = BTreeMap::new();
    for position in dto.node_positions {
        let point = NodePosition::from_coordinates(position.x, position.y)?;
        if node_positions
            .insert(DeviceId(position.node), point)
            .is_some()
        {
            return Err(Error::DuplicateId { id: position.node });
        }
    }
    let wires = dto
        .wires
        .into_iter()
        .map(|wire| {
            Ok(Wire {
                id: WireId(wire.id),
                from: build_end(wire.from)?,
                to: build_end(wire.to)?,
                amount: validate_amount(wire.amount)?,
            })
        })
        .collect::<Result<_>>()?;
    let ports = dto
        .ports
        .into_iter()
        .map(|port| {
            Ok(SuitePort {
                key: ParamKey::new(port.key)?,
                domain: build_domain(port.domain),
                dir: build_dir(port.dir),
                channels: port.channels,
            })
        })
        .collect::<Result<_>>()?;
    let exposed = dto
        .exposed
        .into_iter()
        .map(|exposed| {
            Ok(Exposed {
                key: ParamKey::new(exposed.key)?,
                name: exposed.name,
                node: DeviceId(exposed.node),
                target: ParamKey::new(exposed.target)?,
            })
        })
        .collect::<Result<_>>()?;
    let panels = dto
        .panels
        .into_iter()
        .map(|panel| {
            let bindings = panel
                .bindings
                .into_iter()
                .map(|binding| {
                    Ok(Binding {
                        control: binding.control,
                        exposed: ParamKey::new(binding.exposed)?,
                    })
                })
                .collect::<Result<_>>()?;
            Ok(Panel {
                id: PanelId(panel.id),
                name: panel.name,
                schema: panel.schema,
                bindings,
                blob: panel.blob,
            })
        })
        .collect::<Result<_>>()?;
    let presets = dto
        .presets
        .into_iter()
        .map(|preset| {
            let values = preset
                .values
                .into_iter()
                .map(|(key, value)| Ok((ParamKey::new(key)?, validate_param_value(value)?)))
                .collect::<Result<_>>()?;
            Ok(Preset {
                id: PresetId(preset.id),
                name: preset.name,
                values,
            })
        })
        .collect::<Result<_>>()?;
    let origin = dto
        .origin
        .map(|origin| {
            Ok::<_, Error>(SuiteRef {
                kind: ModuleKind::new(origin.kind)?,
                version: origin.version,
            })
        })
        .transpose()?;
    Ok(Suite {
        name: dto.name,
        nodes,
        node_positions,
        wires,
        ports,
        exposed,
        panels,
        presets,
        origin,
    })
}
