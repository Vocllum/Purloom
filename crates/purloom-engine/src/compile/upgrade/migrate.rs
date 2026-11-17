use std::collections::BTreeMap;

use purloom_core::{Command, Device, DeviceId, Error, ParamKey};
use purloom_devices::{ModuleMigration, ModuleRegistry, Normalized, ParameterSet, ParameterSpec};

use super::{suite, Dropped, Planned, UpgradeError};

pub(super) struct Hop<'a> {
    pub(super) from: u32,
    pub(super) to: u32,
    pub(super) migration: &'a ModuleMigration,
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
                        from: current,
                        to: *version,
                        migration,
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
    registry: &ModuleRegistry,
    kind: &str,
    hop: &Hop<'_>,
    node: DeviceId,
    params: BTreeMap<ParamKey, f64>,
    dropped: &mut Vec<Dropped>,
) -> Result<BTreeMap<ParamKey, f64>, Error> {
    let old = parameters(registry, kind, hop.from);
    let new = parameters(registry, kind, hop.to);
    let mut migrated = BTreeMap::new();
    for (key, value) in params {
        if hop.migration.dropped.contains(&key.as_str()) {
            dropped.push(Dropped::Param { node, key });
            continue;
        }
        let name = hop
            .migration
            .renames
            .iter()
            .find(|(from, _)| *from == key.as_str())
            .map_or(key.as_str(), |(_, to)| *to);
        let specs = old
            .and_then(|set| set.get(key.as_str()))
            .zip(new.and_then(|set| set.get(name)));
        let (value, clamped) = match specs {
            Some((old, new)) => convert(old.spec(), new.spec(), value),
            None => (value, false),
        };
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
    registry: &ModuleRegistry,
    kind: &str,
    path: &[Hop<'_>],
    node: DeviceId,
    mut params: BTreeMap<ParamKey, f64>,
    dropped: &mut Vec<Dropped>,
) -> Result<BTreeMap<ParamKey, f64>, Error> {
    for hop in path {
        params = apply_hop(registry, kind, hop, node, params, dropped)?;
    }
    Ok(params)
}

pub(super) fn upgrade_leaf(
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
    let params = migrate(
        registry,
        kind,
        &path,
        device.id,
        device.params.clone(),
        &mut dropped,
    )?;
    let upgraded = Device {
        module_version: newest,
        params,
        ..device.clone()
    };
    if let Some(owner) = owner {
        return suite::upgrade_node(owner, upgraded, &path, dropped);
    }
    Ok(Planned {
        command: Command::ReplaceInstance {
            id: device.id,
            kind: upgraded.kind,
            module_version: newest,
            params: upgraded.params,
            inner: None,
        },
        dropped,
    })
}
