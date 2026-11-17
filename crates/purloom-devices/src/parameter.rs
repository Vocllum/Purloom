use std::collections::HashSet;
use std::fmt;

use crate::{ParameterError, ParameterSpec};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParameterId(Box<str>);

impl ParameterId {
    pub fn new(id: &str) -> Result<Self, ParameterError> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(ParameterError::InvalidId);
        }
        Ok(Self(id.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ParameterId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Unitless,
    Hertz,
    Seconds,
    Decibels,
    Percent,
    Ratio,
    Semitones,
    Bipolar,
    Beats,
    Any,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterDefinition {
    id: ParameterId,
    name: Box<str>,
    unit: Unit,
    spec: ParameterSpec,
    live: bool,
}

impl ParameterDefinition {
    pub fn new(
        id: ParameterId,
        name: &str,
        unit: Unit,
        spec: ParameterSpec,
    ) -> Result<Self, ParameterError> {
        if name.trim().is_empty() {
            return Err(ParameterError::EmptyName);
        }
        Ok(Self {
            id,
            name: name.into(),
            unit,
            spec,
            live: true,
        })
    }

    /// Marks the parameter as not live: a change recompiles the bus instead of ramping.
    pub fn rebuilds(mut self) -> Self {
        self.live = false;
        self
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn id(&self) -> &ParameterId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }

    pub fn spec(&self) -> ParameterSpec {
        self.spec
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterSet(Box<[ParameterDefinition]>);

impl ParameterSet {
    pub fn new(definitions: Vec<ParameterDefinition>) -> Result<Self, ParameterError> {
        let mut seen = HashSet::with_capacity(definitions.len());
        for definition in &definitions {
            if !seen.insert(definition.id().as_str()) {
                return Err(ParameterError::DuplicateId);
            }
        }
        Ok(Self(definitions.into_boxed_slice()))
    }

    pub fn definitions(&self) -> &[ParameterDefinition] {
        &self.0
    }

    pub fn get(&self, id: &str) -> Option<&ParameterDefinition> {
        self.0
            .iter()
            .find(|definition| definition.id().as_str() == id)
    }
}
