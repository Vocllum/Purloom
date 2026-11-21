use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{
    Command, Device, DeviceId, End, Error, Exposed, IdMode, InvariantViolation, LanePoint,
    ModuleKind, Panel, PanelId, ParamKey, PortDir, Preset, PresetId, Project, Rename, Suite,
    SuiteDef, SuitePort, SuiteRef, Wire, WireId,
};
use purloom_devices::ModuleRegistry;

use super::lanes;
use super::migrate::{hops, migrate, Hop};
use super::{Dropped, Fresh, Planned, UpgradeError};

#[derive(Clone)]
pub(super) struct KeyMap<'a> {
    pub(super) hops: Vec<Hop<'a>>,
    pub(super) renames: Vec<&'a Rename>,
}

impl KeyMap<'_> {
    fn suite(&self, key: &str) -> String {
        self.renames.iter().fold(key.to_owned(), |name, rename| {
            if rename.from == name {
                rename.to.clone()
            } else {
                name
            }
        })
    }

    fn full(&self, key: &ParamKey) -> Result<Option<ParamKey>, Error> {
        let mut name = key.as_str().to_owned();
        for hop in &self.hops {
            let migration = hop.migration;
            if migration.dropped.contains(&name.as_str()) {
                return Ok(None);
            }
            if let Some((_, to)) = migration
                .renames
                .iter()
                .chain(&migration.port_renames)
                .find(|(from, _)| *from == name)
            {
                name = (*to).to_owned();
            }
        }
        ParamKey::new(self.suite(&name)).map(Some)
    }

    pub(super) fn lane(
        &self,
        key: &ParamKey,
        points: &[LanePoint],
    ) -> Result<Option<(ParamKey, Vec<LanePoint>, bool)>, Error> {
        let (mut name, mut points, mut clamped) = (key.as_str().to_owned(), points.to_vec(), false);
        for hop in &self.hops {
            let Some(next) = hop.rename(&name).map(str::to_owned) else {
                return Ok(None);
            };
            for point in &mut points {
                let (value, cut) = hop.convert(&name, &next, point.value);
                (point.value, clamped) = (value, clamped || cut);
            }
            name = next;
        }
        ParamKey::new(self.suite(&name)).map(|key| Some((key, points, clamped)))
    }
}

struct Nodes<'a> {
    list: Vec<Device>,
    template_ids: BTreeMap<u64, DeviceId>,
    keys: BTreeMap<DeviceId, KeyMap<'a>>,
    alive: BTreeSet<DeviceId>,
    user: BTreeSet<DeviceId>,
}

impl Nodes<'_> {
    fn rekey(&self, node: DeviceId, key: &ParamKey) -> Result<Option<ParamKey>, Error> {
        match self.keys.get(&node) {
            Some(keys) => keys.full(key),
            None => Ok(Some(key.clone())),
        }
    }
}

fn def_of(node: &Device) -> Result<u32, Error> {
    let def = match node.def {
        0 => u32::try_from(node.id.0).unwrap_or(0),
        def => def,
    };
    match def {
        0 => Err(Error::LimitExceeded("template node id")),
        def => Ok(def),
    }
}

fn keep<'a>(
    old: &Device,
    node: &Device,
    def: &'a SuiteDef,
    from_version: u32,
    registry: &'a ModuleRegistry,
    dropped: &mut Vec<Dropped>,
) -> Result<(Device, KeyMap<'a>), UpgradeError> {
    let def_id = def_of(node)?;
    let kind = node.kind.as_str();
    let path = if old.module_version == node.module_version {
        Vec::new()
    } else {
        hops(registry, kind, old.module_version, node.module_version)?
    };
    let migrated = migrate(&path, old.id, old.params.clone(), dropped)?;
    let mut renames: Vec<&Rename> = def
        .renames
        .iter()
        .filter(|rename| {
            rename.def == def_id && (from_version..def.suite_version).contains(&rename.from_version)
        })
        .collect();
    renames.sort_by_key(|rename| rename.from_version);
    let keys = KeyMap {
        hops: path,
        renames,
    };
    let mut params = migrated
        .into_iter()
        .map(|(key, value)| Ok((ParamKey::new(keys.suite(key.as_str()))?, value)))
        .collect::<Result<BTreeMap<_, _>, Error>>()?;
    for (key, value) in &node.params {
        params.entry(key.clone()).or_insert(*value);
    }
    let device = Device {
        id: old.id,
        kind: node.kind.clone(),
        module_version: node.module_version,
        enabled: old.enabled,
        params,
        assets: old.assets.clone(),
        def: def_id,
        inner: old.inner.clone(),
    };
    Ok((device, keys))
}

fn merge_nodes<'a>(
    before: &Suite,
    def: &'a SuiteDef,
    from_version: u32,
    registry: &'a ModuleRegistry,
    fresh: &mut Fresh,
    dropped: &mut Vec<Dropped>,
) -> Result<Nodes<'a>, UpgradeError> {
    let by_def: BTreeMap<u32, &Device> = before
        .nodes
        .iter()
        .filter(|node| node.def != 0)
        .map(|node| (node.def, node))
        .collect();
    let mut nodes = Nodes {
        list: Vec::new(),
        template_ids: BTreeMap::new(),
        keys: BTreeMap::new(),
        alive: BTreeSet::new(),
        user: BTreeSet::new(),
    };
    for node in &def.suite.0.nodes {
        let found = by_def
            .get(&def_of(node)?)
            .copied()
            .filter(|old| old.kind == node.kind);
        if let Some(old) = found {
            let (device, keys) = keep(old, node, def, from_version, registry, dropped)?;
            nodes.template_ids.insert(node.id.0, old.id);
            nodes.alive.insert(old.id);
            nodes.keys.insert(old.id, keys);
            nodes.list.push(device);
            continue;
        }
        let id = DeviceId(fresh.take()?);
        let inner = node
            .inner
            .as_deref()
            .map(|inner| {
                inner
                    .instantiate(&mut || fresh.take(), IdMode::Template)
                    .map(|(suite, _)| Box::new(suite))
            })
            .transpose()?;
        nodes.template_ids.insert(node.id.0, id);
        nodes.list.push(Device {
            id,
            kind: node.kind.clone(),
            module_version: node.module_version,
            enabled: node.enabled,
            params: node.params.clone(),
            assets: node.assets.clone(),
            def: def_of(node)?,
            inner,
        });
    }
    for old in &before.nodes {
        if old.def == 0 {
            nodes.user.insert(old.id);
            nodes.alive.insert(old.id);
            nodes.list.push(old.clone());
        } else if !nodes.keys.contains_key(&old.id) {
            dropped.push(Dropped::Node(old.id));
        }
    }
    Ok(nodes)
}

fn old_end(nodes: &Nodes<'_>, end: &End) -> Result<Option<End>, Error> {
    let Some(node) = end.node else {
        return Ok(Some(end.clone()));
    };
    if !nodes.alive.contains(&node) {
        return Ok(None);
    }
    Ok(nodes.rekey(node, &end.key)?.map(|key| End {
        node: Some(node),
        key,
    }))
}

fn mapped_wires(wires: &[Wire], nodes: &Nodes<'_>) -> Result<Vec<Option<(End, End)>>, Error> {
    wires
        .iter()
        .map(|wire| Ok(old_end(nodes, &wire.from)?.zip(old_end(nodes, &wire.to)?)))
        .collect()
}

fn def_end(nodes: &Nodes<'_>, end: &End) -> Result<End, Error> {
    let Some(node) = end.node else {
        return Ok(end.clone());
    };
    let id = nodes
        .template_ids
        .get(&node.0)
        .ok_or(Error::InvariantViolation(InvariantViolation::WireEnd))?;
    Ok(End {
        node: Some(*id),
        key: end.key.clone(),
    })
}

fn port_alive(end: &End, boundary: PortDir, ports: &[SuitePort]) -> bool {
    end.node.is_some()
        || ports
            .iter()
            .any(|port| port.key == end.key && port.dir == boundary)
}

fn merge_wires(
    before: &Suite,
    ports: &[SuitePort],
    def_wires: &[Wire],
    nodes: &Nodes<'_>,
    fresh: &mut Fresh,
    dropped: &mut Vec<Dropped>,
) -> Result<Vec<Wire>, Error> {
    let mapped = mapped_wires(&before.wires, nodes)?;
    let mut used = vec![false; mapped.len()];
    let mut wires = Vec::new();
    for wire in def_wires {
        let (from, to) = (def_end(nodes, &wire.from)?, def_end(nodes, &wire.to)?);
        let hit = mapped.iter().enumerate().position(|(index, ends)| {
            !used[index]
                && ends
                    .as_ref()
                    .is_some_and(|(old_from, old_to)| *old_from == from && *old_to == to)
        });
        wires.push(match hit {
            Some(index) => {
                used[index] = true;
                Wire {
                    id: before.wires[index].id,
                    from,
                    to,
                    amount: before.wires[index].amount,
                }
            }
            None => Wire {
                id: WireId(fresh.take()?),
                from,
                to,
                amount: wire.amount,
            },
        });
    }
    let user = |end: &End| end.node.is_some_and(|node| nodes.user.contains(&node));
    for (index, wire) in before.wires.iter().enumerate() {
        if used[index] {
            continue;
        }
        match &mapped[index] {
            Some((from, to))
                if (user(from) || user(to))
                    && port_alive(from, PortDir::In, ports)
                    && port_alive(to, PortDir::Out, ports) =>
            {
                wires.push(Wire {
                    id: wire.id,
                    from: from.clone(),
                    to: to.clone(),
                    amount: wire.amount,
                });
            }
            _ => dropped.push(Dropped::Wire(wire.id)),
        }
    }
    Ok(wires)
}

fn merge_exposed(
    before: &Suite,
    def_suite: &Suite,
    nodes: &Nodes<'_>,
    dropped: &mut Vec<Dropped>,
) -> Result<Vec<Exposed>, Error> {
    let ports: BTreeSet<&ParamKey> = def_suite.ports.iter().map(|port| &port.key).collect();
    let mut defined = BTreeSet::new();
    let mut exposed = Vec::new();
    for entry in &def_suite.exposed {
        let node = nodes.template_ids.get(&entry.node.0);
        if let (Some(node), false) = (node, ports.contains(&entry.key)) {
            if defined.insert(&entry.key) {
                exposed.push(Exposed {
                    node: *node,
                    ..entry.clone()
                });
                continue;
            }
        }
        dropped.push(Dropped::Exposed(entry.key.clone()));
    }
    exposed.extend(old_exposed(before, nodes, &defined, &ports, dropped)?);
    Ok(exposed)
}

fn old_exposed(
    before: &Suite,
    nodes: &Nodes<'_>,
    superseded: &BTreeSet<&ParamKey>,
    ports: &BTreeSet<&ParamKey>,
    dropped: &mut Vec<Dropped>,
) -> Result<Vec<Exposed>, Error> {
    let mut kept = Vec::new();
    for entry in before
        .exposed
        .iter()
        .filter(|entry| !superseded.contains(&entry.key))
    {
        let target = if ports.contains(&entry.key) || !nodes.alive.contains(&entry.node) {
            None
        } else {
            nodes.rekey(entry.node, &entry.target)?
        };
        match target {
            Some(target) => kept.push(Exposed {
                target,
                ..entry.clone()
            }),
            None => dropped.push(Dropped::Exposed(entry.key.clone())),
        }
    }
    Ok(kept)
}

fn ids_by_name(
    before: Vec<(u64, &str)>,
    defined: Vec<&str>,
    fresh: &mut Fresh,
) -> Result<Vec<u64>, Error> {
    let mut taken = BTreeSet::new();
    defined
        .into_iter()
        .map(|name| {
            match before
                .iter()
                .find(|(id, old)| *old == name && !taken.contains(id))
            {
                Some((id, _)) => {
                    taken.insert(*id);
                    Ok(*id)
                }
                None => fresh.take(),
            }
        })
        .collect()
}

pub(super) fn upgrade_node(
    owner: &Device,
    leaf: Device,
    keys: &BTreeMap<DeviceId, KeyMap<'_>>,
    mut dropped: Vec<Dropped>,
) -> Result<Planned, UpgradeError> {
    let before = owner.inner.as_deref().ok_or(UpgradeError::NotASuite)?;
    let nodes = Nodes {
        list: before
            .nodes
            .iter()
            .map(|node| {
                if node.id == leaf.id {
                    leaf.clone()
                } else {
                    node.clone()
                }
            })
            .collect(),
        template_ids: BTreeMap::new(),
        keys: keys.clone(),
        alive: before.nodes.iter().map(|node| node.id).collect(),
        user: BTreeSet::new(),
    };
    let mut wires = Vec::new();
    for (wire, ends) in before
        .wires
        .iter()
        .zip(mapped_wires(&before.wires, &nodes)?)
    {
        match ends {
            Some((from, to)) => wires.push(Wire {
                from,
                to,
                ..wire.clone()
            }),
            None => dropped.push(Dropped::Wire(wire.id)),
        }
    }
    let none = BTreeSet::new();
    let exposed = old_exposed(before, &nodes, &none, &none, &mut dropped)?;
    let inner = Suite {
        nodes: nodes.list,
        wires,
        exposed,
        ..before.clone()
    };
    Ok(Planned {
        command: Command::ReplaceInstance {
            id: owner.id,
            kind: owner.kind.clone(),
            module_version: owner.module_version,
            params: owner.params.clone(),
            inner: Some(Box::new(inner)),
        },
        dropped,
    })
}

pub(super) fn upgrade(
    project: &Project,
    device: &Device,
    def: &SuiteDef,
    registry: &ModuleRegistry,
) -> Result<Planned, UpgradeError> {
    let before = device.inner.as_deref().ok_or(UpgradeError::NotASuite)?;
    let origin = before
        .origin
        .as_ref()
        .filter(|origin| origin.kind.as_str() == def.kind && origin.version < def.suite_version)
        .ok_or(UpgradeError::NoMigration)?;
    let def_suite = &def.suite.0;
    let mut fresh = Fresh::after(project);
    let mut dropped = Vec::new();
    let nodes = merge_nodes(
        before,
        def,
        origin.version,
        registry,
        &mut fresh,
        &mut dropped,
    )?;
    let wires = merge_wires(
        before,
        &def_suite.ports,
        &def_suite.wires,
        &nodes,
        &mut fresh,
        &mut dropped,
    )?;
    let exposed = merge_exposed(before, def_suite, &nodes, &mut dropped)?;
    let panel_ids = ids_by_name(
        before
            .panels
            .iter()
            .map(|panel| (panel.id.0, panel.name.as_str()))
            .collect(),
        def_suite
            .panels
            .iter()
            .map(|panel| panel.name.as_str())
            .collect(),
        &mut fresh,
    )?;
    let preset_ids = ids_by_name(
        before
            .presets
            .iter()
            .map(|preset| (preset.id.0, preset.name.as_str()))
            .collect(),
        def_suite
            .presets
            .iter()
            .map(|preset| preset.name.as_str())
            .collect(),
        &mut fresh,
    )?;
    let positioned_new = def_suite
        .node_positions
        .iter()
        .filter_map(|(template, position)| {
            let id = *nodes.template_ids.get(&template.0)?;
            (!nodes.alive.contains(&id)).then_some((id, *position))
        });
    let positioned_survivors = before
        .node_positions
        .iter()
        .filter_map(|(id, position)| nodes.alive.contains(id).then_some((*id, *position)));
    let node_positions = positioned_survivors.chain(positioned_new).collect();
    let inner = Suite {
        name: before.name.clone(),
        nodes: nodes.list,
        node_positions,
        wires,
        ports: def_suite.ports.clone(),
        exposed,
        panels: def_suite
            .panels
            .iter()
            .zip(panel_ids)
            .map(|(panel, id)| Panel {
                id: PanelId(id),
                ..panel.clone()
            })
            .collect(),
        presets: def_suite
            .presets
            .iter()
            .zip(preset_ids)
            .map(|(preset, id)| Preset {
                id: PresetId(id),
                ..preset.clone()
            })
            .collect(),
        origin: Some(SuiteRef {
            kind: ModuleKind::new(def.kind.as_str())?,
            version: def.suite_version,
        }),
    };
    let planned = Planned {
        command: Command::ReplaceInstance {
            id: device.id,
            kind: device.kind.clone(),
            module_version: device.module_version,
            params: BTreeMap::new(),
            inner: Some(Box::new(inner)),
        },
        dropped,
    };
    Ok(lanes::follow(project, &nodes.keys, planned)?)
}
