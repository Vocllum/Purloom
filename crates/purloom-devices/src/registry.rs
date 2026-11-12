use std::fmt;

use crate::builtin;
use crate::{Normalized, Param, ParameterSet, StereoEffect};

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
}

impl ModuleRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn builtin() -> Self {
        Self {
            entries: builtin::entries(),
        }
    }

    /// Refuses a second entry for the same kind and version and leaves the registry unchanged.
    pub fn register(&mut self, entry: ModuleEntry) -> Result<(), DuplicateModule> {
        if self.get(entry.kind, entry.version).is_some() {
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
}
