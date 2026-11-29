use std::fmt;
use std::sync::Arc;

use purloom_audio_io::Pcm;

use crate::descriptor::{ModuleDescriptor, ModuleOrigin, RateCapability, SignalRate};
use crate::runtime::{ModuleRuntime, MAX_MODULE_PORTS};
use crate::{ParameterId, ParameterSet, Unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Audio,
    Control,
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeCap {
    Global,
    Voice,
    Either,
    Reduce,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortDesc {
    pub id: ParameterId,
    pub name: Box<str>,
    pub domain: Domain,
    pub dir: Dir,
    pub unit: Unit,
    pub channels: u8,
    pub fallback: bool,
}

impl PortDesc {
    pub(crate) fn has_valid_channels(&self) -> bool {
        match self.domain {
            Domain::Audio => matches!(self.channels, 1 | 2),
            _ => self.channels == 1,
        }
    }

    pub fn signal_rate(&self) -> SignalRate {
        match self.domain {
            Domain::Audio => SignalRate::AudioRate,
            Domain::Control | Domain::Event => SignalRate::ControlBlock,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub scope: ScopeCap,
    pub latency_frames: u32,
    pub cost: u32,
    pub state_bytes: u32,
}

impl Caps {
    pub fn latency_samples(&self) -> u32 {
        self.latency_frames
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleDescription {
    pub kind: &'static str,
    pub version: u32,
    pub ports: Box<[PortDesc]>,
    pub params: ParameterSet,
    pub caps: Caps,
    pub asset_slots: &'static [&'static str],
    /// Low and high parameter IDs used to admit notes to a voice region.
    pub note_range: Option<[&'static str; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptionError {
    TooManyPorts,
    DuplicatePort,
    KeyClash,
    BadFallback,
    Channels,
}

impl fmt::Display for DescriptionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TooManyPorts => "a module has at most MAX_MODULE_PORTS ports",
            Self::DuplicatePort => "port IDs must be unique within a module",
            Self::KeyClash => "a port shares its ID with a parameter without being a fallback",
            Self::BadFallback => {
                "a fallback port must be an Audio or Control input named like a parameter"
            }
            Self::Channels => "Audio ports have one or two channels, other ports exactly one",
        })
    }
}

impl std::error::Error for DescriptionError {}

impl ModuleDescription {
    /// Refuses a description whose ports and parameters do not share one key namespace.
    pub fn new(
        kind: &'static str,
        version: u32,
        ports: Vec<PortDesc>,
        params: ParameterSet,
        caps: Caps,
    ) -> Result<Self, DescriptionError> {
        if ports.len() > MAX_MODULE_PORTS {
            return Err(DescriptionError::TooManyPorts);
        }
        for (index, port) in ports.iter().enumerate() {
            if !port.has_valid_channels() {
                return Err(DescriptionError::Channels);
            }
            if ports[..index].iter().any(|other| other.id == port.id) {
                return Err(DescriptionError::DuplicatePort);
            }
            let shares_key = params.get(port.id.as_str()).is_some();
            if port.fallback && (port.dir != Dir::In || port.domain == Domain::Event || !shares_key)
            {
                return Err(DescriptionError::BadFallback);
            }
            if shares_key && !port.fallback {
                return Err(DescriptionError::KeyClash);
            }
        }
        Ok(Self {
            kind,
            version,
            ports: ports.into_boxed_slice(),
            params,
            caps,
            asset_slots: &[],
            note_range: None,
        })
    }

    /// The explicit port of that id, else the implicit Control input of the parameter of that id.
    pub fn port(&self, id: &str) -> Option<PortDesc> {
        if let Some(port) = self.ports.iter().find(|port| port.id.as_str() == id) {
            return Some(port.clone());
        }
        let definition = self.params.get(id)?;
        Some(PortDesc {
            id: definition.id().clone(),
            name: definition.name().into(),
            domain: Domain::Control,
            dir: Dir::In,
            unit: definition.unit(),
            channels: 1,
            fallback: false,
        })
    }

    pub fn latency_samples(&self) -> u32 {
        self.caps.latency_frames
    }

    pub fn rate_capability(&self) -> RateCapability {
        if self.ports.iter().any(|port| port.domain == Domain::Audio) {
            RateCapability::AudioRate
        } else {
            RateCapability::ControlRate
        }
    }

    pub fn is_cycle_cut(&self) -> bool {
        self.kind == "purloom.feedback_delay"
    }

    pub fn descriptor(&self, origin: ModuleOrigin) -> ModuleDescriptor {
        ModuleDescriptor::from_description(self, origin)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Build<'a> {
    pub rate: u32,
    pub values: &'a [f32],
    pub instance: u64,
    pub voice: u16,
    pub assets: &'a [(&'static str, Arc<Pcm>)],
}

impl Build<'_> {
    pub fn asset(&self, slot: &str) -> Option<&Arc<Pcm>> {
        self.assets
            .iter()
            .find(|(key, _)| *key == slot)
            .map(|(_, pcm)| pcm)
    }
}

#[derive(Clone, Debug)]
pub struct ModuleDef {
    pub description: ModuleDescription,
    pub build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleMigration {
    pub renames: Vec<(&'static str, &'static str)>,
    pub port_renames: Vec<(&'static str, &'static str)>,
    pub dropped: Vec<&'static str>,
}
