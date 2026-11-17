use std::collections::BTreeMap;

use purloom_core::{Command, Device, DeviceId, Error, ParamKey, Project};
use purloom_devices::{ModuleMigration, ModuleRegistry, Normalized, ParameterSet, ParameterSpec};

use super::suite::KeyMap;
use super::{lanes, suite, Dropped, Planned, UpgradeError};

#[derive(Clone)]
pub(super) struct Hop<'a> {
    pub(super) to: u32,
    pub(super) migration: &'a ModuleMigration,
    old: Option<&'a ParameterSet>,
    new: Option<&'a ParameterSet>,
}

impl Hop<'_> {
    pub(super) fn rename<'k>(&self, key: &'k str) -> Option<&'k str> {
        if self.migration.dropped.contains(&key) {
            return None;
        }
        let renamed = self.migration.renames.iter().find(|(from, _)| *from == key);
        Some(renamed.map_or(key, |(_, to)| *to))
    }

    pub(super) fn convert(&self, key: &str, name: &str, value: f64) -> (f64, bool) {
        let specs = self
            .old
            .and_then(|set| set.get(key))
            .zip(self.new.and_then(|set| set.get(name)));
        match specs {
            Some((old, new)) => convert(old.spec(), new.spec(), value),
            None => (value, false),
        }
    }
}

fn parameters<'a>(
    registry: &'a ModuleRegistry,
    kind: &str,
    version: u32,
) -> Option<&'a ParameterSet> {
    registry
        .module(kind, version)
        .map(|def| &def.description.params)
        .or_else(|| registry.get(kind, version).map(|entry| &entry.parameters))
}

pub(super) fn hops<'a>(
    registry: &'a ModuleRegistry,
    kind: &str,
    from: u32,
    to: u32,
) -> Result<Vec<Hop<'a>>, UpgradeError> {
    let versions = registry.registered_versions(kind);
    if !versions.contains(&from) || !versions.contains(&to) {
        return Err(UpgradeError::UnknownKind);
    }
    if from > to {
        return Err(UpgradeError::NoMigration);
    }
    let mut path = Vec::new();
    let mut current = from;
    while current < to {
        let hop = versions
            .iter()
            .rev()
            .filter(|version| **version > current && **version <= to)
            .find_map(|version| {
                registry
                    .migration(kind, current, *version)
                    .map(|migration| Hop {
                        to: *version,
                        migration,
                        old: parameters(registry, kind, current),
                        new: parameters(registry, kind, *version),
                    })
            })
            .ok_or(UpgradeError::NoMigration)?;
        current = hop.to;
        path.push(hop);
    }
    Ok(path)
}

fn convert(old: ParameterSpec, new: ParameterSpec, stored: f64) -> (f64, bool) {
    if old.min() == new.min() && old.max() == new.max() && old.curve() == new.curve() {
        return (stored, false);
    }
    let Ok(normalized) = Normalized::new(stored as f32) else {
        return (stored, false);
    };
    let actual = old.denormalize(normalized);
    let clamped = actual < new.min() || actual > new.max();
    match new.normalize(actual) {
        Ok(converted) => (f64::from(converted.value()), clamped),
        Err(_) => (stored, false),
    }
}

fn apply_hop(
    hop: &Hop<'_>,
    node: DeviceId,
    params: BTreeMap<ParamKey, f64>,
    dropped: &mut Vec<Dropped>,
) -> Result<BTreeMap<ParamKey, f64>, Error> {
    let mut migrated = BTreeMap::new();
    for (key, value) in params {
        let Some(name) = hop.rename(key.as_str()) else {
            dropped.push(Dropped::Param { node, key });
            continue;
        };
        let (value, clamped) = hop.convert(key.as_str(), name, value);
        let renamed = ParamKey::new(name)?;
        if clamped {
            dropped.push(Dropped::Clamped {
                node,
                key: renamed.clone(),
            });
        }
        migrated.insert(renamed, value);
    }
    Ok(migrated)
}

pub(super) fn migrate(
    path: &[Hop<'_>],
    node: DeviceId,
    mut params: BTreeMap<ParamKey, f64>,
    dropped: &mut Vec<Dropped>,
) -> Result<BTreeMap<ParamKey, f64>, Error> {
    for hop in path {
        params = apply_hop(hop, node, params, dropped)?;
    }
    Ok(params)
}

pub(super) fn upgrade_leaf(
    project: &Project,
    device: &Device,
    owner: Option<&Device>,
    registry: &ModuleRegistry,
) -> Result<Planned, UpgradeError> {
    let kind = device.kind.as_str();
    let newest = registry
        .registered_versions(kind)
        .last()
        .copied()
        .ok_or(UpgradeError::UnknownKind)?;
    let path = hops(registry, kind, device.module_version, newest)?;
    if path.is_empty() {
        return Err(UpgradeError::NoMigration);
    }
    let mut dropped = Vec::new();
    let params = migrate(&path, device.id, device.params.clone(), &mut dropped)?;
    let upgraded = Device {
        module_version: newest,
        params,
        ..device.clone()
    };
    let keys = BTreeMap::from([(
        device.id,
        KeyMap {
            hops: path,
            renames: Vec::new(),
        },
    )]);
    let planned = match owner {
        Some(owner) => suite::upgrade_node(owner, upgraded, &keys, dropped)?,
        None => Planned {
            command: Command::ReplaceInstance {
                id: device.id,
                kind: upgraded.kind,
                module_version: newest,
                params: upgraded.params,
                inner: None,
            },
            dropped,
        },
    };
    Ok(lanes::follow(project, &keys, planned)?)
}
