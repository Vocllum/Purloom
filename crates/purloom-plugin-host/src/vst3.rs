use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::types::{
    Event, EventKind, ParamModEvent, PluginDescriptor, PluginError, PluginHostBackend,
    PluginInstance,
};

const VST3_ENVELOPE_MAGIC: &[u8; 8] = b"PLVST3S1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vst3Endpoint {
    pub component_id: String,
    pub controller_id: Option<String>,
    pub single_component_effect: bool,
    pub connected: bool,
}

impl Vst3Endpoint {
    #[must_use]
    pub fn new(
        component_id: impl Into<String>,
        controller_id: Option<String>,
        single_component_effect: bool,
    ) -> Self {
        Self {
            component_id: component_id.into(),
            controller_id,
            single_component_effect,
            connected: single_component_effect,
        }
    }

    pub fn connect(&mut self) -> Result<(), PluginError> {
        if self.single_component_effect {
            self.connected = true;
            return Ok(());
        }
        if self.controller_id.is_none() {
            return Err(PluginError::InitFailed(
                "split VST3 component requires controller_id before IConnectionPoint::connect"
                    .to_owned(),
            ));
        }
        self.connected = true;
        Ok(())
    }

    pub fn ensure_connected(&self) -> Result<(), PluginError> {
        if self.connected {
            Ok(())
        } else {
            Err(PluginError::InvalidState {
                expected: "connected IComponent/IEditController pair",
                actual: "disconnected".to_owned(),
            })
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vst3StateEnvelope {
    pub component_state: Vec<u8>,
    pub controller_state: Vec<u8>,
}

impl Vst3StateEnvelope {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let comp_len = u32::try_from(self.component_state.len()).unwrap_or(u32::MAX);
        let ctrl_len = u32::try_from(self.controller_state.len()).unwrap_or(u32::MAX);
        let total = 8 + 4 + comp_len as usize + 4 + ctrl_len as usize;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(VST3_ENVELOPE_MAGIC);
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&self.component_state[..comp_len as usize]);
        out.extend_from_slice(&ctrl_len.to_le_bytes());
        out.extend_from_slice(&self.controller_state[..ctrl_len as usize]);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PluginError> {
        if bytes.len() < 16 {
            return Err(PluginError::StateLoadFailed(
                "VST3 state envelope shorter than 16-byte header".to_owned(),
            ));
        }
        if &bytes[0..8] != VST3_ENVELOPE_MAGIC {
            return Err(PluginError::StateLoadFailed(
                "invalid VST3 state envelope magic".to_owned(),
            ));
        }
        let comp_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let comp_end = 12usize
            .checked_add(comp_len)
            .ok_or_else(|| PluginError::StateLoadFailed("VST3 component length overflow".into()))?;
        let ctrl_start = comp_end
            .checked_add(4)
            .ok_or_else(|| PluginError::StateLoadFailed("VST3 component length overflow".into()))?;
        if ctrl_start > bytes.len() {
            return Err(PluginError::StateLoadFailed(
                "truncated VST3 component_state payload".to_owned(),
            ));
        }
        let component_state = bytes[12..comp_end].to_vec();
        let ctrl_len = u32::from_le_bytes([
            bytes[comp_end],
            bytes[comp_end + 1],
            bytes[comp_end + 2],
            bytes[comp_end + 3],
        ]) as usize;
        let ctrl_end = ctrl_start.checked_add(ctrl_len).ok_or_else(|| {
            PluginError::StateLoadFailed("VST3 controller length overflow".into())
        })?;
        if ctrl_end != bytes.len() {
            return Err(PluginError::StateLoadFailed(
                "VST3 controller_state length mismatch".to_owned(),
            ));
        }
        let controller_state = bytes[ctrl_start..ctrl_end].to_vec();
        Ok(Self {
            component_state,
            controller_state,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Vst3EditEvent {
    BeginEdit { param_id: u32 },
    PerformEdit { param_id: u32, value: f64 },
    EndEdit { param_id: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Vst3HostCallback {
    Edit(Vst3EditEvent),
    RestartComponent { flags: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vst3EditDisposition {
    SuppressedEcho,
    Forwarded,
    QueuedOffThread,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vst3EditGuard {
    is_restoring_state: bool,
    suppressed_echo_edits: u64,
    forwarded_edits: Vec<Vst3EditEvent>,
    pending_callbacks: VecDeque<Vst3HostCallback>,
}

impl Vst3EditGuard {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            is_restoring_state: false,
            suppressed_echo_edits: 0,
            forwarded_edits: Vec::new(),
            pending_callbacks: VecDeque::new(),
        }
    }

    #[must_use]
    pub const fn is_restoring_state(&self) -> bool {
        self.is_restoring_state
    }

    #[must_use]
    pub const fn suppressed_echo_edits(&self) -> u64 {
        self.suppressed_echo_edits
    }

    #[must_use]
    pub fn forwarded_edits(&self) -> &[Vst3EditEvent] {
        &self.forwarded_edits
    }

    pub fn set_restoring(&mut self, restoring: bool) {
        self.is_restoring_state = restoring;
    }

    pub fn record_edit(
        &mut self,
        event: Vst3EditEvent,
        on_main_thread: bool,
    ) -> Vst3EditDisposition {
        if self.is_restoring_state {
            self.suppressed_echo_edits = self.suppressed_echo_edits.saturating_add(1);
            return Vst3EditDisposition::SuppressedEcho;
        }
        if on_main_thread {
            self.forwarded_edits.push(event);
            Vst3EditDisposition::Forwarded
        } else {
            self.pending_callbacks
                .push_back(Vst3HostCallback::Edit(event));
            Vst3EditDisposition::QueuedOffThread
        }
    }

    pub fn queue_restart_component(&mut self, flags: u32) {
        self.pending_callbacks
            .push_back(Vst3HostCallback::RestartComponent { flags });
    }

    pub fn drain_callbacks(&mut self) -> Vec<Vst3HostCallback> {
        self.pending_callbacks.drain(..).collect()
    }
}

pub trait Vst3StateTarget {
    fn set_component_state(
        &mut self,
        bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError>;
    fn set_controller_component_state(
        &mut self,
        bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError>;
    fn set_controller_state(
        &mut self,
        bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError>;
}

pub fn restore_vst3_state(
    target: &mut dyn Vst3StateTarget,
    guard: &mut Vst3EditGuard,
    envelope: &Vst3StateEnvelope,
) -> Result<(), PluginError> {
    guard.set_restoring(true);
    let result = (|| {
        target.set_component_state(&envelope.component_state, guard)?;
        target.set_controller_component_state(&envelope.component_state, guard)?;
        if !envelope.controller_state.is_empty() {
            target.set_controller_state(&envelope.controller_state, guard)?;
        }
        Ok(())
    })();
    guard.set_restoring(false);
    result
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vst3ParamPoint {
    pub param_id: u32,
    pub sample_offset: u32,
    pub value: f64,
}

#[must_use]
pub fn merge_vst3_param_points(
    events: &[Event],
    param_mods: &[ParamModEvent],
) -> Vec<Vst3ParamPoint> {
    let mut base_at: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    let mut mod_at: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    let mut keys: BTreeMap<(u32, u32), ()> = BTreeMap::new();

    for event in events {
        if let EventKind::ParamValue {
            param_id, value, ..
        } = event.kind
        {
            let clean = if value.is_finite() { value } else { 0.0 };
            base_at.insert((event.sample_offset, param_id), clean);
            keys.insert((event.sample_offset, param_id), ());
        }
    }

    for param_mod in param_mods {
        let clean = if param_mod.amount.is_finite() {
            param_mod.amount
        } else {
            0.0
        };
        let entry = mod_at
            .entry((param_mod.sample_offset, param_mod.param_id))
            .or_insert(0.0);
        *entry += clean;
        keys.insert((param_mod.sample_offset, param_mod.param_id), ());
    }

    let mut running_base: BTreeMap<u32, f64> = BTreeMap::new();
    let mut out = Vec::with_capacity(keys.len());
    for (sample_offset, param_id) in keys.keys().copied() {
        let base = if let Some(v) = base_at.get(&(sample_offset, param_id)) {
            running_base.insert(param_id, *v);
            *v
        } else {
            running_base.get(&param_id).copied().unwrap_or(0.0)
        };
        let mod_sum = mod_at
            .get(&(sample_offset, param_id))
            .copied()
            .unwrap_or(0.0);
        let merged = (base + mod_sum).clamp(0.0, 1.0);
        out.push(Vst3ParamPoint {
            param_id,
            sample_offset,
            value: merged,
        });
    }
    out
}

#[derive(Default)]
pub struct Vst3HostBackend;

impl Vst3HostBackend {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PluginHostBackend for Vst3HostBackend {
    fn scan(&mut self, _paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        Vec::new()
    }

    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        _rate: u32,
        _max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError> {
        Err(PluginError::Unsupported(format!(
            "native VST3 COM loader is not linked for {}",
            desc.stable_id
        )))
    }
}
