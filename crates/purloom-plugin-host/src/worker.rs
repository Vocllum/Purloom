use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod serde_arc_bytes {
    use super::*;

    pub fn serialize<S: Serializer>(val: &Arc<[u8]>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(val)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Arc<[u8]>, D::Error> {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        Ok(Arc::from(bytes))
    }
}

use crate::types::{
    Event, ParamModEvent, PluginDescriptor, PluginError, PluginFormat, PluginHostBackend,
    PluginInstance, PluginStatus, RawWindowHandle, WorkerGeneration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkerFence {
    pub session_id: u64,
    pub worker_generation: WorkerGeneration,
    pub instance_id: u64,
    pub state_revision: u64,
}

impl WorkerFence {
    #[must_use]
    pub const fn new(session_id: u64, instance_id: u64) -> Self {
        Self {
            session_id,
            worker_generation: WorkerGeneration::INITIAL,
            instance_id,
            state_revision: 0,
        }
    }

    #[must_use]
    pub const fn matches_active(&self, reply: Self) -> bool {
        self.session_id == reply.session_id
            && self.instance_id == reply.instance_id
            && self.worker_generation.0 == reply.worker_generation.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginOpaqueState {
    pub format: PluginFormat,
    pub plugin_id: String,
    pub version: String,
    #[serde(with = "serde_arc_bytes")]
    pub blob: Arc<[u8]>,
    pub blake3_hash: [u8; 32],
    pub revision: u64,
}

impl PluginOpaqueState {
    #[must_use]
    pub fn new(
        format: PluginFormat,
        plugin_id: impl Into<String>,
        version: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
        revision: u64,
    ) -> Self {
        let vec = bytes.into();
        let hash = *blake3::hash(&vec).as_bytes();
        Self {
            format,
            plugin_id: plugin_id.into(),
            version: version.into(),
            blob: Arc::from(vec),
            blake3_hash: hash,
            revision,
        }
    }

    #[must_use]
    pub fn verify_integrity(&self) -> bool {
        *blake3::hash(&self.blob).as_bytes() == self.blake3_hash
    }

    pub fn verified_bytes(&self) -> Result<&[u8], PluginError> {
        if self.verify_integrity() {
            Ok(&self.blob)
        } else {
            Err(PluginError::StateLoadFailed(format!(
                "opaque state BLAKE3 mismatch at revision {}",
                self.revision
            )))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreDisposition {
    Applied,
    Superseded,
    Failed(String),
    TimedOut,
}

#[derive(Clone, Debug, Default)]
pub struct StateRestoreCoalescer {
    next_ticket: u64,
    pending: Option<(u64, PluginOpaqueState)>,
    outcomes: Vec<(u64, RestoreDisposition)>,
}

impl StateRestoreCoalescer {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next_ticket: 1,
            pending: None,
            outcomes: Vec::new(),
        }
    }

    pub fn enqueue(&mut self, state: PluginOpaqueState) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket = self.next_ticket.saturating_add(1);
        match self.pending.take() {
            Some((prev_ticket, prev_state)) if state.revision >= prev_state.revision => {
                self.outcomes
                    .push((prev_ticket, RestoreDisposition::Superseded));
                self.pending = Some((ticket, state));
            }
            Some((prev_ticket, prev_state)) => {
                self.outcomes.push((ticket, RestoreDisposition::Superseded));
                self.pending = Some((prev_ticket, prev_state));
            }
            None => {
                self.pending = Some((ticket, state));
            }
        }
        ticket
    }

    #[must_use]
    pub fn pending_revision(&self) -> Option<u64> {
        self.pending.as_ref().map(|(_, s)| s.revision)
    }

    #[must_use]
    pub fn pending_state(&self) -> Option<&PluginOpaqueState> {
        self.pending.as_ref().map(|(_, s)| s)
    }

    pub fn dispatch_latest<F>(&mut self, apply: F) -> Vec<(u64, RestoreDisposition)>
    where
        F: FnOnce(&PluginOpaqueState) -> RestoreDisposition,
    {
        if let Some((ticket, state)) = self.pending.take() {
            let disposition = if state.verify_integrity() {
                apply(&state)
            } else {
                RestoreDisposition::Failed(format!(
                    "opaque state BLAKE3 verification failed at revision {}",
                    state.revision
                ))
            };
            self.outcomes.push((ticket, disposition));
        }
        let mut drained = Vec::new();
        std::mem::swap(&mut drained, &mut self.outcomes);
        drained.sort_by_key(|(ticket, _)| *ticket);
        drained
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BypassOnFaultPolicy {
    Silence,
    CleanBypass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FaultReason {
    AudioHang,
    ProcessDied(Option<i32>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ControlCommand {
    Scan {
        paths: Vec<PathBuf>,
    },
    Instantiate {
        fence: WorkerFence,
        descriptor: PluginDescriptor,
        rate: u32,
        max_frames: u32,
    },
    LoadOpaqueState {
        fence: WorkerFence,
        state: PluginOpaqueState,
    },
    SaveOpaqueState {
        fence: WorkerFence,
    },
    OpenEditor {
        fence: WorkerFence,
        parent: RawWindowHandle,
        scale: f32,
    },
    CloseEditor {
        fence: WorkerFence,
    },
    Heartbeat {
        fence: WorkerFence,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ControlResponse {
    Ack {
        fence: WorkerFence,
    },
    StaleDropped {
        expected: WorkerFence,
        got: WorkerFence,
    },
    RestoreOutcome {
        fence: WorkerFence,
        disposition: RestoreDisposition,
    },
    SavedState {
        fence: WorkerFence,
        state: PluginOpaqueState,
    },
    Error {
        fence: WorkerFence,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtProcessHeader {
    pub fence: WorkerFence,
    pub frames_count: u32,
    pub timeout_us: u64,
}

pub trait PluginHostControl: Send {
    fn status(&self) -> PluginStatus;
    fn fence(&self) -> WorkerFence;
    fn latency_frames(&self) -> u32;
    fn set_bypass(&mut self, bypassed: bool);
    fn enqueue_state_restore(&mut self, state: PluginOpaqueState) -> u64;
    fn flush_state_restores(&mut self) -> Vec<(u64, RestoreDisposition)>;
    fn save_opaque_state(&mut self, revision: u64) -> Result<PluginOpaqueState, PluginError>;
    fn open_editor(&mut self, parent: RawWindowHandle, scale: f32) -> Result<(), PluginError>;
    fn close_editor(&mut self);
    fn respawn_if_needed(
        &mut self,
        backend: &mut dyn PluginHostBackend,
    ) -> Result<Vec<(u64, RestoreDisposition)>, PluginError>;
}

pub trait PluginProcessorNode: Send {
    fn process_rt(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> PluginStatus;
    fn latency_frames(&self) -> u32;
    fn status(&self) -> PluginStatus;
}

pub struct HostedPluginSlot {
    fence: WorkerFence,
    status: PluginStatus,
    bypass_policy: BypassOnFaultPolicy,
    fault_reason: Option<FaultReason>,
    faulted_generation: Option<WorkerGeneration>,
    stale_replies_dropped: u64,
    latest_committed_state: Option<PluginOpaqueState>,
    coalescer: StateRestoreCoalescer,
    instance: Option<Box<dyn PluginInstance>>,
    descriptor: PluginDescriptor,
    sample_rate: u32,
    max_frames: u32,
    cached_latency_frames: u32,
}

impl HostedPluginSlot {
    #[must_use]
    pub fn new(
        session_id: u64,
        instance_id: u64,
        descriptor: PluginDescriptor,
        sample_rate: u32,
        max_frames: u32,
        instance: Box<dyn PluginInstance>,
    ) -> Self {
        let latency = instance.latency_frames();
        Self {
            fence: WorkerFence::new(session_id, instance_id),
            status: PluginStatus::Ready,
            bypass_policy: BypassOnFaultPolicy::Silence,
            fault_reason: None,
            faulted_generation: None,
            stale_replies_dropped: 0,
            latest_committed_state: None,
            coalescer: StateRestoreCoalescer::new(),
            instance: Some(instance),
            descriptor,
            sample_rate,
            max_frames,
            cached_latency_frames: latency,
        }
    }

    #[must_use]
    pub const fn with_bypass_policy(mut self, policy: BypassOnFaultPolicy) -> Self {
        self.bypass_policy = policy;
        self
    }

    #[must_use]
    pub const fn stale_replies_dropped(&self) -> u64 {
        self.stale_replies_dropped
    }

    #[must_use]
    pub const fn fault_reason(&self) -> Option<FaultReason> {
        self.fault_reason
    }

    #[must_use]
    pub const fn faulted_generation(&self) -> Option<WorkerGeneration> {
        self.faulted_generation
    }

    #[must_use]
    pub fn latest_committed_state(&self) -> Option<&PluginOpaqueState> {
        self.latest_committed_state.as_ref()
    }

    pub fn accept_reply(&mut self, reply_fence: WorkerFence) -> bool {
        if self.fence.matches_active(reply_fence) {
            true
        } else {
            self.stale_replies_dropped = self.stale_replies_dropped.saturating_add(1);
            false
        }
    }

    pub fn handle_control_reply(&mut self, response: ControlResponse) -> Option<ControlResponse> {
        let reply_fence = match &response {
            ControlResponse::Ack { fence }
            | ControlResponse::RestoreOutcome { fence, .. }
            | ControlResponse::SavedState { fence, .. }
            | ControlResponse::Error { fence, .. } => *fence,
            ControlResponse::StaleDropped { .. } => return None,
        };
        if self.accept_reply(reply_fence) {
            Some(response)
        } else {
            None
        }
    }

    pub fn instance_mut(&mut self) -> Option<&mut (dyn PluginInstance + 'static)> {
        self.instance.as_deref_mut()
    }

    fn write_clean_passthrough(audio_in: &[&[f32]], audio_out: &mut [&mut [f32]]) {
        for (ch_idx, out_ch) in audio_out.iter_mut().enumerate() {
            if let Some(in_ch) = audio_in.get(ch_idx) {
                let len = out_ch.len().min(in_ch.len());
                out_ch[..len].copy_from_slice(&in_ch[..len]);
                if len < out_ch.len() {
                    out_ch[len..].fill(0.0);
                }
            } else {
                out_ch.fill(0.0);
            }
        }
    }

    fn write_fallback_audio(&self, audio_in: &[&[f32]], audio_out: &mut [&mut [f32]]) {
        match self.bypass_policy {
            BypassOnFaultPolicy::Silence => {
                for ch in audio_out.iter_mut() {
                    ch.fill(0.0);
                }
            }
            BypassOnFaultPolicy::CleanBypass => {
                Self::write_clean_passthrough(audio_in, audio_out);
            }
        }
    }
}

impl PluginProcessorNode for HostedPluginSlot {
    // RT constraint: no heap allocation, no locks, no blocking reconnect/respawn.
    fn process_rt(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> PluginStatus {
        match self.status {
            PluginStatus::Ready => {}
            PluginStatus::Bypassed => {
                Self::write_clean_passthrough(audio_in, audio_out);
                return PluginStatus::Bypassed;
            }
            PluginStatus::Crashed | PluginStatus::Respawning => {
                self.write_fallback_audio(audio_in, audio_out);
                return self.status;
            }
        }
        let Some(instance) = self.instance.as_mut() else {
            self.status = PluginStatus::Crashed;
            self.write_fallback_audio(audio_in, audio_out);
            return self.status;
        };
        match instance.process(audio_in, audio_out, events, param_mods) {
            Ok(()) => PluginStatus::Ready,
            Err(PluginError::AudioHang | PluginError::WorkerTimedOut { .. }) => {
                self.status = PluginStatus::Crashed;
                self.fault_reason = Some(FaultReason::AudioHang);
                self.faulted_generation = Some(self.fence.worker_generation);
                self.write_fallback_audio(audio_in, audio_out);
                PluginStatus::Crashed
            }
            Err(PluginError::ProcessDied(code)) => {
                self.status = PluginStatus::Crashed;
                self.fault_reason = Some(FaultReason::ProcessDied(code));
                self.faulted_generation = Some(self.fence.worker_generation);
                self.write_fallback_audio(audio_in, audio_out);
                PluginStatus::Crashed
            }
            Err(PluginError::WorkerCrashed { .. }) => {
                self.status = PluginStatus::Crashed;
                self.fault_reason = Some(FaultReason::ProcessDied(None));
                self.faulted_generation = Some(self.fence.worker_generation);
                self.write_fallback_audio(audio_in, audio_out);
                PluginStatus::Crashed
            }
            Err(_) => {
                self.write_fallback_audio(audio_in, audio_out);
                self.status
            }
        }
    }

    fn latency_frames(&self) -> u32 {
        self.cached_latency_frames
    }

    fn status(&self) -> PluginStatus {
        self.status
    }
}

impl PluginHostControl for HostedPluginSlot {
    fn status(&self) -> PluginStatus {
        self.status
    }

    fn fence(&self) -> WorkerFence {
        self.fence
    }

    fn latency_frames(&self) -> u32 {
        self.cached_latency_frames
    }

    fn set_bypass(&mut self, bypassed: bool) {
        if self.status == PluginStatus::Crashed || self.status == PluginStatus::Respawning {
            return;
        }
        self.status = if bypassed {
            PluginStatus::Bypassed
        } else {
            PluginStatus::Ready
        };
    }

    fn enqueue_state_restore(&mut self, state: PluginOpaqueState) -> u64 {
        self.coalescer.enqueue(state)
    }

    fn flush_state_restores(&mut self) -> Vec<(u64, RestoreDisposition)> {
        let Some(instance) = self.instance.as_mut() else {
            return self.coalescer.dispatch_latest(|_| {
                RestoreDisposition::Failed("no active plugin instance".into())
            });
        };
        let mut applied_state: Option<PluginOpaqueState> = None;
        let outcomes =
            self.coalescer
                .dispatch_latest(|state| match instance.load_opaque_state(&state.blob) {
                    Ok(()) => {
                        applied_state = Some(state.clone());
                        RestoreDisposition::Applied
                    }
                    Err(PluginError::AudioHang | PluginError::WorkerTimedOut { .. }) => {
                        RestoreDisposition::TimedOut
                    }
                    Err(err) => RestoreDisposition::Failed(err.to_string()),
                });
        if let Some(state) = applied_state {
            self.fence.state_revision = state.revision;
            self.latest_committed_state = Some(state);
            self.cached_latency_frames = instance.latency_frames();
        }
        outcomes
    }

    fn save_opaque_state(&mut self, revision: u64) -> Result<PluginOpaqueState, PluginError> {
        let Some(instance) = self.instance.as_mut() else {
            return Err(PluginError::StateSaveFailed(
                "cannot save state while plugin worker is missing".to_owned(),
            ));
        };
        let bytes = instance.save_opaque_state()?;
        let state = PluginOpaqueState::new(
            self.descriptor.format,
            self.descriptor.stable_id.clone(),
            self.descriptor.version.clone(),
            bytes,
            revision,
        );
        self.fence.state_revision = revision;
        self.latest_committed_state = Some(state.clone());
        Ok(state)
    }

    fn open_editor(&mut self, parent: RawWindowHandle, scale: f32) -> Result<(), PluginError> {
        let Some(instance) = self.instance.as_mut() else {
            return Err(PluginError::EditorError(
                "cannot open editor while plugin worker is missing".to_owned(),
            ));
        };
        instance.open_editor(parent, scale)
    }

    fn close_editor(&mut self) {
        if let Some(instance) = self.instance.as_mut() {
            instance.close_editor();
        }
    }

    fn respawn_if_needed(
        &mut self,
        backend: &mut dyn PluginHostBackend,
    ) -> Result<Vec<(u64, RestoreDisposition)>, PluginError> {
        if self.status != PluginStatus::Crashed {
            return Ok(Vec::new());
        }
        self.status = PluginStatus::Respawning;
        self.instance = None;
        self.fence.worker_generation = self.fence.worker_generation.next();

        let fresh = match backend.instantiate(&self.descriptor, self.sample_rate, self.max_frames) {
            Ok(inst) => inst,
            Err(err) => {
                self.status = PluginStatus::Crashed;
                return Err(err);
            }
        };
        self.cached_latency_frames = fresh.latency_frames();
        self.instance = Some(fresh);

        if self.coalescer.pending_revision().is_none() {
            if let Some(state) = self.latest_committed_state.clone() {
                self.coalescer.enqueue(state);
            }
        }

        if self.coalescer.pending_revision().is_some() {
            let pending_backup = self.coalescer.pending_state().cloned();
            let outcomes = self.flush_state_restores();
            let has_applied = outcomes
                .iter()
                .any(|(_, d)| matches!(d, RestoreDisposition::Applied));
            let has_failure = outcomes.iter().any(|(_, d)| {
                matches!(
                    d,
                    RestoreDisposition::Failed(_) | RestoreDisposition::TimedOut
                )
            });
            if has_applied && !has_failure {
                self.status = PluginStatus::Ready;
                self.fault_reason = None;
                Ok(outcomes)
            } else {
                if let Some(state) = pending_backup {
                    if state.verify_integrity() {
                        self.coalescer.enqueue(state);
                    }
                }
                self.status = PluginStatus::Crashed;
                Ok(outcomes)
            }
        } else {
            self.status = PluginStatus::Ready;
            self.fault_reason = None;
            Ok(Vec::new())
        }
    }
}
