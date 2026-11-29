use std::fmt;

use crate::builtin;
use crate::descriptor::{ModuleDescriptor, ModuleOrigin};
use crate::{ModuleDef, ModuleMigration, Normalized, Param, ParameterSet, StereoEffect};

#[derive(Clone, Debug)]
pub struct ModuleEntry {
    pub kind: &'static str,
    pub version: u32,
    pub parameters: ParameterSet,
    pub build: fn(values: &[f32], rate: u32) -> Box<dyn StereoEffect>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActualValues {
    pub values: Vec<f32>,
    pub unknown: Vec<String>,
}

impl ModuleEntry {
    /// Maps stored normalized values to actual values in `parameters` order; unknown keys are listed, not applied.
    pub fn actual_values<'a>(
        &self,
        stored: impl IntoIterator<Item = (&'a str, f64)>,
    ) -> ActualValues {
        let definitions = self.parameters.definitions();
        let mut given: Vec<Option<f64>> = vec![None; definitions.len()];
        let mut unknown = Vec::new();
        for (key, value) in stored {
            match definitions
                .iter()
                .position(|definition| definition.id().as_str() == key)
            {
                Some(index) => given[index] = Some(value),
                None => unknown.push(key.to_owned()),
            }
        }
        unknown.sort_unstable();
        unknown.dedup();
        let values = definitions
            .iter()
            .zip(given)
            .map(|(definition, stored)| {
                let spec = definition.spec();
                let normalized = stored
                    .filter(|value| value.is_finite())
                    .and_then(|value| Normalized::new(value.clamp(0.0, 1.0) as f32).ok())
                    .unwrap_or_else(|| spec.default_normalized());
                let mut param = Param::new(spec);
                param.set_normalized(normalized);
                param.value()
            })
            .collect();
        ActualValues { values, unknown }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DuplicateModule {
    pub kind: &'static str,
    pub version: u32,
}

impl fmt::Display for DuplicateModule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "module {}@{} is already registered",
            self.kind, self.version
        )
    }
}

impl std::error::Error for DuplicateModule {}

#[derive(Clone, Debug, Default)]
pub struct ModuleRegistry {
    entries: Vec<ModuleEntry>,
    defs: Vec<ModuleDef>,
    migrations: Vec<MigrationRow>,
}

#[derive(Clone, Debug)]
struct MigrationRow {
    kind: &'static str,
    from: u32,
    to: u32,
    migration: ModuleMigration,
}

impl ModuleRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn builtin() -> Self {
        Self {
            entries: builtin::entries(),
            defs: builtin::defs(),
            migrations: Vec::new(),
        }
    }

    /// Refuses a kind and version already in either table and leaves the registry unchanged.
    pub fn register(&mut self, entry: ModuleEntry) -> Result<(), DuplicateModule> {
        if self.is_registered(entry.kind, entry.version) {
            return Err(DuplicateModule {
                kind: entry.kind,
                version: entry.version,
            });
        }
        self.entries.push(entry);
        Ok(())
    }

    pub fn get(&self, kind: &str, version: u32) -> Option<&ModuleEntry> {
        self.entries
            .iter()
            .find(|entry| entry.kind == kind && entry.version == version)
    }

    /// Entries in registration order.
    pub fn entries(&self) -> &[ModuleEntry] {
        &self.entries
    }

    /// Refuses a kind and version already in either table; `module` and `get` each see only their own.
    pub fn register_module(&mut self, d: ModuleDef) -> Result<(), DuplicateModule> {
        let (kind, version) = (d.description.kind, d.description.version);
        if self.is_registered(kind, version) {
            return Err(DuplicateModule { kind, version });
        }
        self.defs.push(d);
        Ok(())
    }

    /// Looks only at described modules, as `get` looks only at legacy entries.
    pub fn module(&self, kind: &str, version: u32) -> Option<&ModuleDef> {
        self.defs
            .iter()
            .find(|def| def.description.kind == kind && def.description.version == version)
    }

    pub fn modules(&self) -> &[ModuleDef] {
        &self.defs
    }

    pub fn descriptor(&self, kind: &str, version: u32) -> Option<ModuleDescriptor> {
        if let Some(def) = self.module(kind, version) {
            return Some(def.description.descriptor(origin_for_kind(kind)));
        }
        self.get(kind, version).map(ModuleDescriptor::from_entry)
    }

    pub fn descriptors(&self) -> Vec<ModuleDescriptor> {
        let mut out: Vec<ModuleDescriptor> = self
            .defs
            .iter()
            .map(|def| {
                def.description
                    .descriptor(origin_for_kind(def.description.kind))
            })
            .collect();
        for entry in &self.entries {
            if self.module(entry.kind, entry.version).is_none() {
                out.push(ModuleDescriptor::from_entry(entry));
            }
        }
        out
    }

    /// A repeat of a kind, from and to is ignored: the first migration stays.
    pub fn register_migration(
        &mut self,
        kind: &'static str,
        from: u32,
        to: u32,
        m: ModuleMigration,
    ) {
        if self.migration(kind, from, to).is_none() {
            self.migrations.push(MigrationRow {
                kind,
                from,
                to,
                migration: m,
            });
        }
    }

    pub fn migration(&self, kind: &str, from: u32, to: u32) -> Option<&ModuleMigration> {
        self.migrations
            .iter()
            .find(|row| row.kind == kind && row.from == from && row.to == to)
            .map(|row| &row.migration)
    }

    pub fn registered_versions(&self, kind: &str) -> Vec<u32> {
        let mut versions: Vec<u32> = self
            .entries
            .iter()
            .filter(|entry| entry.kind == kind)
            .map(|entry| entry.version)
            .chain(
                self.defs
                    .iter()
                    .filter(|def| def.description.kind == kind)
                    .map(|def| def.description.version),
            )
            .collect();
        versions.sort_unstable();
        versions.dedup();
        versions
    }

    fn is_registered(&self, kind: &str, version: u32) -> bool {
        self.get(kind, version).is_some() || self.module(kind, version).is_some()
    }
}

fn origin_for_kind(kind: &str) -> ModuleOrigin {
    if matches!(
        kind,
        "purloom.lfo" | "purloom.random" | "purloom.step" | "purloom.macro" | "purloom.follower"
    ) {
        ModuleOrigin::ModulatorWrapper
    } else {
        ModuleOrigin::BuiltinModule
    }
}
