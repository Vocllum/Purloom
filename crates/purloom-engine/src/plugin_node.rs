use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

use arrayvec::ArrayVec;
use purloom_devices::{Io, ModuleRuntime, StereoEffect};
use purloom_plugin_host::{
    BypassOnFaultPolicy, ControlResponse, Event as PluginEvent, EventKind as PluginEventKind,
    FaultReason, HostedPluginSlot as RawHostedPluginSlot, ParamModEvent, PluginDescriptor,
    PluginError, PluginHostBackend, PluginHostControl, PluginInstance, PluginOpaqueState,
    PluginStatus, RestoreDisposition, WorkerFence, WorkerGeneration,
};

use crate::pdc::{
    solve_dag_pdc, BusCompileSummary, BusDelayEntry, BypassPolicy, DagPdcEdge, DelayPlan,
    EdgeDelaySummary, GraphCompileSummary, NodeCompileSummary, SendDelayEntry, MAX_PDC_FRAMES,
};
use crate::pdc_delay::{PdcDelay, DEFAULT_PDC_CROSSFADE_FRAMES};
use crate::telemetry::Telemetry;

/// Alias for `purloom_plugin_host::PluginHostBackend` exposed at the engine boundary.
pub use purloom_plugin_host::PluginHostBackend as PluginBackend;
pub use purloom_plugin_host::{
    make_mock_descriptor, resolve_worker_binary, MockPluginBackend, MockPluginControl,
    SupervisorConfig, WorkerBridgeInstance, WorkerPluginSpec, WorkerSupervisorBackend,
};

const MAX_STAGED_EVENTS: usize = 64;
const MAX_HOSTED_NOTES: usize = 256;

#[derive(Clone, Copy)]
struct HostedGate {
    note: u64,
    key: u8,
    id: i32,
}
const MAX_FAULT_EVENTS: usize = 64;
const DEFAULT_PLUGIN_CROSSFADE_FRAMES: u32 = 64;
const DEFAULT_BUS_PDC_RESERVE: u32 = 4096;

/// Fault classification reported by a hosted plugin node during RT audio processing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluginFault {
    Timeout,
    BadState,
    Crashed,
}

impl PluginFault {
    #[must_use]
    pub fn from_error(err: &PluginError) -> Self {
        match err {
            PluginError::AudioHang | PluginError::WorkerTimedOut { .. } => Self::Timeout,
            PluginError::ProcessDied(_) | PluginError::WorkerCrashed { .. } => Self::Crashed,
            PluginError::InvalidFormat(_)
            | PluginError::InvalidState { .. }
            | PluginError::LoadFailed(_)
            | PluginError::SymbolMissing(_)
            | PluginError::InitFailed(_)
            | PluginError::ActivationFailed { .. }
            | PluginError::StartProcessingFailed
            | PluginError::NotActivated
            | PluginError::InvalidBufferLayout(_)
            | PluginError::ProcessFailed(_)
            | PluginError::StaleGeneration { .. }
            | PluginError::StateSaveFailed(_)
            | PluginError::StateLoadFailed(_)
            | PluginError::EditorError(_)
            | PluginError::Unsupported(_) => Self::BadState,
        }
    }

    #[must_use]
    pub const fn from_reason(reason: FaultReason) -> Self {
        match reason {
            FaultReason::AudioHang => Self::Timeout,
            FaultReason::ProcessDied(_) => Self::Crashed,
        }
    }
}

/// Telemetry event recorded whenever a hosted plugin faults and enters click-free auto-bypass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginFaultEvent {
    pub slot_id: u64,
    pub bus_id: u64,
    pub fence: WorkerFence,
    pub fault: PluginFault,
    pub auto_bypassed: bool,
}

/// Pre-allocated stereo scratch buffers for zero-allocation RT plugin audio processing.
#[derive(Clone, Debug)]
pub struct AudioProcessBuffers {
    max_frames: usize,
    dry_left: Box<[f32]>,
    dry_right: Box<[f32]>,
    dry_aligned_left: Box<[f32]>,
    dry_aligned_right: Box<[f32]>,
    wet_left: Box<[f32]>,
    wet_right: Box<[f32]>,
}

impl AudioProcessBuffers {
    #[must_use]
    pub fn new(max_frames: usize) -> Self {
        let cap = max_frames.max(1);
        Self {
            max_frames: cap,
            dry_left: vec![0.0; cap].into_boxed_slice(),
            dry_right: vec![0.0; cap].into_boxed_slice(),
            dry_aligned_left: vec![0.0; cap].into_boxed_slice(),
            dry_aligned_right: vec![0.0; cap].into_boxed_slice(),
            wet_left: vec![0.0; cap].into_boxed_slice(),
            wet_right: vec![0.0; cap].into_boxed_slice(),
        }
    }

    #[must_use]
    pub const fn max_frames(&self) -> usize {
        self.max_frames
    }

    /// Copies up to `max_frames` stereo samples into the dry input buffers and clears wet output.
    pub fn prepare_from_stereo(&mut self, left: &[f32], right: &[f32]) -> usize {
        let frames = left.len().min(right.len()).min(self.max_frames);
        self.dry_left[..frames].copy_from_slice(&left[..frames]);
        self.dry_right[..frames].copy_from_slice(&right[..frames]);
        self.wet_left[..frames].fill(0.0);
        self.wet_right[..frames].fill(0.0);
        frames
    }

    /// Returns non-overlapping input and output channel slices for `PluginInstance::process`.
    pub fn as_process_pair(&mut self, frames: usize) -> ([&[f32]; 2], [&mut [f32]; 2]) {
        let n = frames.min(self.max_frames);
        let dry_in = [&self.dry_left[..n], &self.dry_right[..n]];
        let wet_out = [&mut self.wet_left[..n], &mut self.wet_right[..n]];
        (dry_in, wet_out)
    }

    #[must_use]
    pub fn wet_left(&self, frames: usize) -> &[f32] {
        &self.wet_left[..frames.min(self.max_frames)]
    }

    #[must_use]
    pub fn wet_right(&self, frames: usize) -> &[f32] {
        &self.wet_right[..frames.min(self.max_frames)]
    }
}

/// Lock-free atomic status snapshot shared between a [`HostedPluginSlot`] on the RT audio thread
/// and control-thread observers such as `Studio`.
#[derive(Debug)]
pub struct HostedPluginMonitor {
    status: AtomicU8,
    auto_bypassed: AtomicBool,
    fault_count: AtomicU64,
    generation: AtomicU64,
    latency_frames: AtomicU32,
}

impl HostedPluginMonitor {
    fn encode_status(status: PluginStatus) -> u8 {
        match status {
            PluginStatus::Ready => 0,
            PluginStatus::Bypassed => 1,
            PluginStatus::Crashed => 2,
            PluginStatus::Respawning => 3,
        }
    }

    fn decode_status(raw: u8) -> PluginStatus {
        match raw {
            0 => PluginStatus::Ready,
            1 => PluginStatus::Bypassed,
            2 => PluginStatus::Crashed,
            _ => PluginStatus::Respawning,
        }
    }

    fn new(status: PluginStatus, generation: WorkerGeneration, latency_frames: u32) -> Self {
        Self {
            status: AtomicU8::new(Self::encode_status(status)),
            auto_bypassed: AtomicBool::new(false),
            fault_count: AtomicU64::new(0),
            generation: AtomicU64::new(generation.0),
            latency_frames: AtomicU32::new(latency_frames),
        }
    }

    #[must_use]
    pub fn status(&self) -> PluginStatus {
        Self::decode_status(self.status.load(Ordering::Acquire))
    }

    #[must_use]
    pub fn is_auto_bypassed(&self) -> bool {
        self.auto_bypassed.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn fault_count(&self) -> u64 {
        self.fault_count.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn generation(&self) -> WorkerGeneration {
        WorkerGeneration(self.generation.load(Ordering::Acquire))
    }

    #[must_use]
    pub fn latency_frames(&self) -> u32 {
        self.latency_frames.load(Ordering::Acquire)
    }
}

/// Engine-integrated hosted plugin slot with `WorkerGeneration` fencing, live latency
/// tracking, click-free raised-cosine fault auto-bypass, and pre-allocated RT buffers.
pub struct HostedPluginSlot {
    slot_id: u64,
    bus_id: u64,
    session_id: u64,
    descriptor: PluginDescriptor,
    sample_rate: u32,
    max_frames: u32,
    fence: WorkerFence,
    inner: RawHostedPluginSlot,
    buffers: AudioProcessBuffers,
    dry_delay: PdcDelay,
    latency_frames: u32,
    crossfade_frames: u32,
    status: PluginStatus,
    auto_bypassed: bool,
    manual_bypassed: bool,
    needs_recovery: bool,
    stale_replies_dropped: u64,
    last_out: [f32; 2],
    fault_fade_anchor: [f32; 2],
    fault_fade_pos: u32,
    fault_fade_len: u32,
    wet_fade_pos: u32,
    wet_fade_len: u32,
    wet_fade_to_bypass: bool,
    active_notes: ArrayVec<HostedGate, MAX_HOSTED_NOTES>,
    next_note_id: i32,
    staged_events: ArrayVec<PluginEvent, MAX_STAGED_EVENTS>,
    staged_mods: ArrayVec<ParamModEvent, MAX_STAGED_EVENTS>,
    pending_fault: Option<PluginFault>,
    fault_events: ArrayVec<PluginFaultEvent, MAX_FAULT_EVENTS>,
    fault_count: u64,
    last_fault: Option<PluginFaultEvent>,
    telemetry: Option<Arc<Telemetry>>,
    monitor: Arc<HostedPluginMonitor>,
}

impl HostedPluginSlot {
    #[must_use]
    pub fn new(
        slot_id: u64,
        bus_id: u64,
        session_id: u64,
        descriptor: PluginDescriptor,
        sample_rate: u32,
        max_frames: u32,
        instance: Box<dyn PluginInstance>,
    ) -> Self {
        let initial_latency = instance.latency_frames().min(MAX_PDC_FRAMES);
        let inner = RawHostedPluginSlot::new(
            session_id,
            slot_id,
            descriptor.clone(),
            sample_rate,
            max_frames,
            instance,
        )
        .with_bypass_policy(BypassOnFaultPolicy::CleanBypass);
        let fence = WorkerFence::new(session_id, slot_id);
        let monitor = Arc::new(HostedPluginMonitor::new(
            PluginStatus::Ready,
            fence.worker_generation,
            initial_latency,
        ));
        Self {
            slot_id,
            bus_id,
            session_id,
            descriptor,
            sample_rate,
            max_frames,
            fence,
            inner,
            buffers: AudioProcessBuffers::new(max_frames as usize),
            // The audio thread can learn any supported latency without a new slot or plan.
            dry_delay: PdcDelay::with_capacity(MAX_PDC_FRAMES, initial_latency),
            latency_frames: initial_latency,
            crossfade_frames: DEFAULT_PLUGIN_CROSSFADE_FRAMES,
            status: PluginStatus::Ready,
            auto_bypassed: false,
            manual_bypassed: false,
            needs_recovery: false,
            stale_replies_dropped: 0,
            last_out: [0.0; 2],
            fault_fade_anchor: [0.0; 2],
            fault_fade_pos: 0,
            fault_fade_len: 0,
            wet_fade_pos: 0,
            wet_fade_len: 0,
            wet_fade_to_bypass: false,
            active_notes: ArrayVec::new(),
            next_note_id: 0,
            staged_events: ArrayVec::new(),
            staged_mods: ArrayVec::new(),
            pending_fault: None,
            fault_events: ArrayVec::new(),
            fault_count: 0,
            last_fault: None,
            telemetry: None,
            monitor,
        }
    }

    pub fn instantiate(
        slot_id: u64,
        bus_id: u64,
        session_id: u64,
        backend: &mut dyn PluginHostBackend,
        descriptor: PluginDescriptor,
        sample_rate: u32,
        max_frames: u32,
    ) -> Result<Self, PluginError> {
        let instance = backend.instantiate(&descriptor, sample_rate, max_frames)?;
        Ok(Self::new(
            slot_id,
            bus_id,
            session_id,
            descriptor,
            sample_rate,
            max_frames,
            instance,
        ))
    }

    #[must_use]
    pub fn with_crossfade_frames(mut self, fade_frames: u32) -> Self {
        self.crossfade_frames = fade_frames.max(1);
        self
    }

    #[must_use]
    pub fn with_max_pdc_frames(mut self, max_pdc_frames: u32) -> Self {
        let cap = max_pdc_frames.max(self.latency_frames).min(MAX_PDC_FRAMES);
        self.dry_delay = PdcDelay::with_capacity(cap, self.latency_frames);
        self
    }

    #[must_use]
    pub fn with_telemetry(mut self, telemetry: Arc<Telemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    #[must_use]
    pub const fn slot_id(&self) -> u64 {
        self.slot_id
    }

    #[must_use]
    pub const fn bus_id(&self) -> u64 {
        self.bus_id
    }

    #[must_use]
    pub fn descriptor(&self) -> &PluginDescriptor {
        &self.descriptor
    }

    #[must_use]
    pub const fn fence(&self) -> WorkerFence {
        self.fence
    }

    #[must_use]
    pub fn monitor(&self) -> Arc<HostedPluginMonitor> {
        Arc::clone(&self.monitor)
    }

    pub fn set_generation(&mut self, generation: WorkerGeneration) {
        self.fence.worker_generation = generation;
        self.monitor
            .generation
            .store(generation.0, Ordering::Release);
    }

    #[must_use]
    pub const fn generation(&self) -> WorkerGeneration {
        self.fence.worker_generation
    }

    #[must_use]
    pub const fn status(&self) -> PluginStatus {
        self.status
    }

    #[must_use]
    pub const fn is_auto_bypassed(&self) -> bool {
        self.auto_bypassed
    }

    #[must_use]
    pub const fn is_bypassed(&self) -> bool {
        self.auto_bypassed || self.manual_bypassed
    }

    #[must_use]
    pub const fn latency_samples(&self) -> u32 {
        self.latency_frames
    }

    #[must_use]
    pub const fn effective_latency_samples(&self, policy: BypassPolicy) -> u32 {
        if self.is_bypassed() && matches!(policy, BypassPolicy::ZeroLatencyBypass) {
            0
        } else {
            self.latency_frames
        }
    }

    #[must_use]
    pub const fn stale_replies_dropped(&self) -> u64 {
        self.stale_replies_dropped
    }

    #[must_use]
    pub const fn fault_count(&self) -> u64 {
        self.fault_count
    }

    #[must_use]
    pub const fn last_fault(&self) -> Option<PluginFaultEvent> {
        self.last_fault
    }

    pub fn drain_fault_events(&mut self) -> Vec<PluginFaultEvent> {
        self.fault_events.drain(..).collect()
    }

    /// Checks whether a worker reply matches the active [`WorkerFence`]; drops stale replies.
    pub fn accept_reply(&mut self, reply_fence: WorkerFence) -> bool {
        if self.fence.matches_active(reply_fence) {
            true
        } else {
            self.stale_replies_dropped = self.stale_replies_dropped.saturating_add(1);
            false
        }
    }

    /// Applies generation fencing to a control response from a plugin worker.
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

    /// Real-time safe audio reply fence: copies worker output only when `reply_fence`
    /// matches the active `WorkerGeneration`; stale replies are dropped untouched.
    pub fn apply_worker_audio_reply(
        &mut self,
        reply_fence: WorkerFence,
        reply_left: &[f32],
        reply_right: &[f32],
        out_left: &mut [f32],
        out_right: &mut [f32],
    ) -> bool {
        if !self.accept_reply(reply_fence) {
            return false;
        }
        let frames = reply_left
            .len()
            .min(reply_right.len())
            .min(out_left.len())
            .min(out_right.len());
        for i in 0..frames {
            let l = reply_left[i];
            let r = reply_right[i];
            out_left[i] = if l.is_finite() { l } else { 0.0 };
            out_right[i] = if r.is_finite() { r } else { 0.0 };
        }
        true
    }

    /// Stages a live parameter change for delivery on the next audio block (zero RT alloc).
    pub fn set_param(&mut self, param_id: u32, value: f64) -> bool {
        self.push_event(PluginEvent {
            sample_offset: 0,
            flags: 0,
            kind: PluginEventKind::ParamValue {
                param_id,
                cookie: 0,
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value,
            },
        })
    }

    // Real-time: never truncate a note edge silently; a bad block should fail a strict render.
    fn reject_note_batch(&mut self) {
        self.active_notes.clear();
        self.pending_fault.get_or_insert(PluginFault::BadState);
    }

    fn emit_note(&mut self, sample_offset: u32, kind: PluginEventKind) {
        if !self.push_event(PluginEvent {
            sample_offset,
            flags: 0,
            kind,
        }) {
            self.reject_note_batch();
        }
    }

    fn end_note(&mut self, index: usize, sample_offset: u32, velocity: f64) {
        let gate = self.active_notes.swap_remove(index);
        self.emit_note(
            sample_offset,
            PluginEventKind::NoteOff {
                channel: 0,
                key: u16::from(gate.key),
                note_id: gate.id,
                velocity,
            },
        );
    }

    pub(crate) fn release_clip_notes(&mut self, mut release: impl FnMut(u64) -> bool) {
        let mut index = 0;
        while let Some(gate) = self.active_notes.get(index) {
            if gate.note & crate::arm::LIVE_NOTE_BIT == 0 && release(gate.note) {
                self.end_note(index, 0, 0.0);
            } else {
                index += 1;
            }
        }
    }

    pub(crate) fn chase(&mut self, event: &crate::plan::PlanNoteEvent) -> bool {
        self.stage_notes(
            &[purloom_devices::Event {
                frame: 0,
                kind: event.kind,
                note: event.note,
                key: event.key,
                value: event.velocity,
            }],
            0,
            0,
        );
        !self.auto_bypassed && self.pending_fault.is_none()
    }

    pub(crate) fn stage_notes(
        &mut self,
        feed: &[purloom_devices::Event],
        start: i64,
        dropped: u64,
    ) {
        use purloom_devices::EventKind as Kind;
        if self.auto_bypassed || self.pending_fault.is_some() {
            return;
        }
        if dropped != 0 {
            self.reject_note_batch();
            return;
        }
        for event in feed {
            let offset = event.frame.saturating_sub(start) as u32;
            let velocity = f64::from(event.value.clamp(0.0, 1.0));
            match event.kind {
                Kind::NoteOn => {
                    // Live and arranged note identities are 64-bit. Map only sounding gates to host IDs.
                    let mut id = self.next_note_id;
                    while self.active_notes.iter().any(|g| g.id == id) {
                        id = id.wrapping_add(1) & i32::MAX;
                    }
                    self.next_note_id = id.wrapping_add(1) & i32::MAX;
                    if self
                        .active_notes
                        .try_push(HostedGate {
                            note: event.note,
                            key: event.key,
                            id,
                        })
                        .is_err()
                    {
                        self.reject_note_batch();
                        return;
                    }
                    self.emit_note(
                        offset,
                        PluginEventKind::NoteOn {
                            channel: 0,
                            key: u16::from(event.key),
                            note_id: id,
                            velocity,
                        },
                    );
                }
                Kind::NoteOff => {
                    if let Some(index) = self.active_notes.iter().position(|g| g.note == event.note)
                    {
                        self.end_note(index, offset, velocity);
                    }
                }
                Kind::AllNotesOff | Kind::AllSoundOff => {
                    self.active_notes.clear();
                    self.emit_note(
                        offset,
                        if event.kind == Kind::AllNotesOff {
                            PluginEventKind::AllNotesOff
                        } else {
                            PluginEventKind::AllSoundOff
                        },
                    );
                }
                Kind::Sustain => self.emit_note(
                    offset,
                    PluginEventKind::Midi {
                        port_index: 0,
                        data: [0xb0, 64, if event.value >= 0.5 { 127 } else { 0 }],
                    },
                ),
                Kind::Trigger | Kind::Timbre | Kind::PitchBend | Kind::Pressure => {}
            }
            if self.pending_fault.is_some() {
                return;
            }
        }
    }

    pub fn push_event(&mut self, event: PluginEvent) -> bool {
        self.staged_events.try_push(event).is_ok()
    }

    pub fn push_param_mod(&mut self, param_mod: ParamModEvent) -> bool {
        self.staged_mods.try_push(param_mod).is_ok()
    }

    /// Updates reported latency in-place and initiates a click-free raised-cosine crossfade
    /// on the slot's internal dry/bypass alignment buffer.
    pub fn set_latency_samples(&mut self, new_latency_frames: u32) {
        let clamped = new_latency_frames.min(MAX_PDC_FRAMES);
        if clamped == self.latency_frames {
            return;
        }
        self.latency_frames = clamped;
        self.monitor
            .latency_frames
            .store(clamped, Ordering::Release);
        self.dry_delay
            .set_delay_crossfaded(clamped, self.crossfade_frames);
    }

    /// Polls the live plugin instance for a dynamic latency change and crossfades if changed.
    pub fn poll_latency_change(&mut self) -> Option<u32> {
        let live = self
            .inner
            .instance_mut()
            .map(|inst| inst.latency_frames().min(MAX_PDC_FRAMES))?;
        if live != self.latency_frames {
            self.set_latency_samples(live);
            Some(live)
        } else {
            None
        }
    }

    /// Schedules a fault to fire on the next RT audio block (for deterministic fault testing).
    pub fn inject_fault(&mut self, fault: PluginFault) {
        self.pending_fault = Some(fault);
    }

    /// Sets manual bypass with click-free raised-cosine crossfading.
    pub fn set_bypass(&mut self, bypassed: bool) {
        if self.manual_bypassed == bypassed {
            return;
        }
        self.manual_bypassed = bypassed;
        if !self.auto_bypassed {
            self.status = if bypassed {
                PluginStatus::Bypassed
            } else {
                PluginStatus::Ready
            };
            self.wet_fade_pos = 0;
            self.wet_fade_len = self.crossfade_frames;
            self.wet_fade_to_bypass = bypassed;
        }
    }

    pub fn save_opaque_state(&mut self, revision: u64) -> Result<PluginOpaqueState, PluginError> {
        let state = self.inner.save_opaque_state(revision)?;
        self.fence.state_revision = revision;
        Ok(state)
    }

    pub fn enqueue_state_restore(&mut self, state: PluginOpaqueState) -> u64 {
        self.inner.enqueue_state_restore(state)
    }

    pub fn flush_state_restores(&mut self) -> Vec<(u64, RestoreDisposition)> {
        let outcomes = self.inner.flush_state_restores();
        self.fence.state_revision = self.inner.fence().state_revision;
        let _ = self.poll_latency_change();
        outcomes
    }

    /// Recovers a faulted/crashed plugin by bumping [`WorkerGeneration`], instantiating a fresh
    /// worker via `backend`, restoring the latest committed state, and smoothly fading back in.
    pub fn recover(
        &mut self,
        backend: &mut dyn PluginHostBackend,
    ) -> Result<Vec<(u64, RestoreDisposition)>, PluginError> {
        if !self.needs_recovery && !self.auto_bypassed && self.status == PluginStatus::Ready {
            return Ok(Vec::new());
        }
        self.status = PluginStatus::Respawning;
        let committed = self.inner.latest_committed_state().cloned();
        let next_gen = self.fence.worker_generation.next();

        let fresh = match backend.instantiate(&self.descriptor, self.sample_rate, self.max_frames) {
            Ok(inst) => inst,
            Err(err) => {
                self.fence.worker_generation = next_gen;
                self.status = PluginStatus::Crashed;
                self.auto_bypassed = true;
                self.needs_recovery = true;
                return Err(err);
            }
        };

        let fresh_latency = fresh.latency_frames().min(MAX_PDC_FRAMES);
        let mut new_inner = RawHostedPluginSlot::new(
            self.session_id,
            self.slot_id,
            self.descriptor.clone(),
            self.sample_rate,
            self.max_frames,
            fresh,
        )
        .with_bypass_policy(BypassOnFaultPolicy::CleanBypass);

        let outcomes = if let Some(state) = committed {
            new_inner.enqueue_state_restore(state);
            let res = new_inner.flush_state_restores();
            let has_failure = res.iter().any(|(_, d)| {
                matches!(
                    d,
                    RestoreDisposition::Failed(_) | RestoreDisposition::TimedOut
                )
            });
            if has_failure {
                self.fence.worker_generation = next_gen;
                self.status = PluginStatus::Crashed;
                self.auto_bypassed = true;
                self.needs_recovery = true;
                return Ok(res);
            }
            res
        } else {
            Vec::new()
        };

        self.inner = new_inner;
        self.fence.worker_generation = next_gen;
        self.fence.state_revision = self.inner.fence().state_revision;
        self.auto_bypassed = false;
        self.needs_recovery = false;
        self.pending_fault = None;
        self.fault_fade_pos = 0;
        self.fault_fade_len = 0;
        if fresh_latency != self.latency_frames {
            self.set_latency_samples(fresh_latency);
        }
        if self.manual_bypassed {
            self.status = PluginStatus::Bypassed;
        } else {
            self.status = PluginStatus::Ready;
            self.wet_fade_pos = 0;
            self.wet_fade_len = self.crossfade_frames;
            self.wet_fade_to_bypass = false;
        }
        Ok(outcomes)
    }

    /// Hot-reloads the plugin worker with a fresh [`WorkerGeneration`] bump while preserving
    /// its opaque state and smoothly crossfading across any latency change.
    pub fn hot_reload(
        &mut self,
        backend: &mut dyn PluginHostBackend,
    ) -> Result<WorkerGeneration, PluginError> {
        if !self.auto_bypassed && self.status == PluginStatus::Ready {
            let next_rev = self.fence.state_revision.saturating_add(1);
            let _ = self.save_opaque_state(next_rev);
        }
        self.needs_recovery = true;
        let _ = self.recover(backend)?;
        Ok(self.fence.worker_generation)
    }

    fn record_fault(&mut self, fault: PluginFault) {
        self.fault_count = self.fault_count.saturating_add(1);
        self.auto_bypassed = true;
        self.needs_recovery = true;
        self.status = match fault {
            PluginFault::Timeout | PluginFault::Crashed => PluginStatus::Crashed,
            PluginFault::BadState => PluginStatus::Bypassed,
        };
        self.monitor
            .fault_count
            .store(self.fault_count, Ordering::Release);
        self.monitor.auto_bypassed.store(true, Ordering::Release);
        self.monitor.status.store(
            HostedPluginMonitor::encode_status(self.status),
            Ordering::Release,
        );
        let event = PluginFaultEvent {
            slot_id: self.slot_id,
            bus_id: self.bus_id,
            fence: self.fence,
            fault,
            auto_bypassed: true,
        };
        self.last_fault = Some(event);
        if self.fault_events.is_full() {
            self.fault_events.remove(0);
        }
        let _ = self.fault_events.try_push(event);
        if let Some(telemetry) = self.telemetry.as_ref() {
            telemetry.record_plugin_fault();
        }
        // Start click-free raised-cosine transition from the last rendered output sample
        // into the latency-aligned dry pass-through buffer.
        self.fault_fade_anchor = self.last_out;
        self.fault_fade_pos = 0;
        self.fault_fade_len = self.crossfade_frames.max(1);
        self.wet_fade_pos = 0;
        self.wet_fade_len = 0;
    }

    /// Real-time stereo processing entry point. Zero heap allocation, zero locks, and
    /// automatic click-free pass-through bypass on `Timeout`, `BadState`, or `Crashed`.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) -> PluginStatus {
        let total = left.len().min(right.len());
        if total <= self.buffers.max_frames() {
            self.process_chunk(&mut left[..total], &mut right[..total]);
        } else {
            self.process_in_chunks(left, right, total);
        }
        self.staged_events.clear();
        self.staged_mods.clear();
        self.status
    }

    // Real-time: each backend receives only the events in its own smaller processing window.
    #[inline(never)]
    fn process_in_chunks(&mut self, left: &mut [f32], right: &mut [f32], total: usize) {
        let events = std::mem::take(&mut self.staged_events);
        let mods = std::mem::take(&mut self.staged_mods);
        let mut offset = 0;
        while offset < total {
            let end = offset + (total - offset).min(self.buffers.max_frames());
            self.staged_events.clear();
            self.staged_mods.clear();
            for event in &events {
                if (offset..end).contains(&(event.sample_offset as usize)) {
                    self.staged_events.push(PluginEvent {
                        sample_offset: event.sample_offset - offset as u32,
                        ..*event
                    });
                }
            }
            for param in &mods {
                if (offset..end).contains(&(param.sample_offset as usize)) {
                    self.staged_mods.push(ParamModEvent {
                        sample_offset: param.sample_offset - offset as u32,
                        ..*param
                    });
                }
            }
            self.process_chunk(&mut left[offset..end], &mut right[offset..end]);
            offset = end;
        }
    }

    fn process_chunk(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = self.buffers.prepare_from_stereo(left, right);
        if frames == 0 {
            return;
        }
        // Always advance the dry alignment line so bypass / fault fallback stays warm.
        for i in 0..frames {
            let [dl, dr] = self
                .dry_delay
                .process_sample(self.buffers.dry_left[i], self.buffers.dry_right[i]);
            self.buffers.dry_aligned_left[i] = dl;
            self.buffers.dry_aligned_right[i] = dr;
        }

        if let Some(fault) = self.pending_fault.take() {
            self.record_fault(fault);
            self.write_fault_bypass(left, right, frames);
            return;
        }

        if self.auto_bypassed || self.status == PluginStatus::Crashed {
            self.write_fault_bypass(left, right, frames);
            return;
        }

        if self.manual_bypassed
            && self.wet_fade_pos >= self.wet_fade_len
            && !self.descriptor.supports_note_input
        {
            left[..frames].copy_from_slice(&self.buffers.dry_aligned_left[..frames]);
            right[..frames].copy_from_slice(&self.buffers.dry_aligned_right[..frames]);
            self.last_out = [left[frames - 1], right[frames - 1]];
            return;
        }

        let (process_result, live_latency) = {
            let Some(instance) = self.inner.instance_mut() else {
                self.record_fault(PluginFault::Crashed);
                self.write_fault_bypass(left, right, frames);
                return;
            };
            let (audio_in, mut audio_out) = self.buffers.as_process_pair(frames);
            let res = instance.process(
                &audio_in,
                &mut audio_out,
                &self.staged_events,
                &self.staged_mods,
            );
            (res, instance.latency_frames())
        };

        match process_result {
            Ok(()) => {
                if live_latency.min(MAX_PDC_FRAMES) != self.latency_frames {
                    self.set_latency_samples(live_latency);
                }
                for i in 0..frames {
                    let wl = sanitize_sample(self.buffers.wet_left[i]);
                    let wr = sanitize_sample(self.buffers.wet_right[i]);
                    if self.wet_fade_pos < self.wet_fade_len {
                        self.wet_fade_pos += 1;
                        let t = f64::from(self.wet_fade_pos) / f64::from(self.wet_fade_len);
                        let alpha = raised_cosine(t);
                        let bypass_w = if self.wet_fade_to_bypass {
                            alpha
                        } else {
                            1.0 - alpha
                        };
                        let wet_w = 1.0 - bypass_w;
                        let dl = f64::from(self.buffers.dry_aligned_left[i]);
                        let dr = f64::from(self.buffers.dry_aligned_right[i]);
                        left[i] = (dl * bypass_w + f64::from(wl) * wet_w) as f32;
                        right[i] = (dr * bypass_w + f64::from(wr) * wet_w) as f32;
                    } else if self.manual_bypassed {
                        left[i] = self.buffers.dry_aligned_left[i];
                        right[i] = self.buffers.dry_aligned_right[i];
                    } else {
                        left[i] = wl;
                        right[i] = wr;
                    }
                }
                self.last_out = [left[frames - 1], right[frames - 1]];
            }
            Err(err) => {
                let fault = PluginFault::from_error(&err);
                self.record_fault(fault);
                self.write_fault_bypass(left, right, frames);
            }
        }
    }

    fn write_fault_bypass(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        for i in 0..frames {
            let dl = self.buffers.dry_aligned_left[i];
            let dr = self.buffers.dry_aligned_right[i];
            if self.fault_fade_pos < self.fault_fade_len {
                self.fault_fade_pos += 1;
                let t = f64::from(self.fault_fade_pos) / f64::from(self.fault_fade_len);
                let alpha = raised_cosine(t);
                let keep = 1.0 - alpha;
                left[i] =
                    (f64::from(self.fault_fade_anchor[0]) * keep + f64::from(dl) * alpha) as f32;
                right[i] =
                    (f64::from(self.fault_fade_anchor[1]) * keep + f64::from(dr) * alpha) as f32;
            } else {
                left[i] = dl;
                right[i] = dr;
            }
        }
        self.last_out = [left[frames - 1], right[frames - 1]];
    }
}

impl StereoEffect for HostedPluginSlot {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let _ = self.process_stereo(left, right);
    }

    fn latency_samples(&self) -> u32 {
        self.latency_frames
    }
}

impl ModuleRuntime for HostedPluginSlot {
    fn process(&mut self, io: &mut Io<'_>) {
        let frames = io.frames();
        if frames == 0 {
            return;
        }
        let in_l = io.audio_in(0, 0);
        let in_r = io.audio_in(0, 1);
        let [out_l, out_r] = io.stereo_out(1);
        let n = frames.min(out_l.len()).min(out_r.len());
        for i in 0..n {
            let l = in_l.get(i).copied().unwrap_or(0.0);
            let r = in_r.get(i).copied().unwrap_or(l);
            out_l[i] = l;
            out_r[i] = r;
        }
        let _ = self.process_stereo(&mut out_l[..n], &mut out_r[..n]);
    }

    fn reset(&mut self) {
        self.dry_delay.reset();
        self.last_out = [0.0; 2];
        self.fault_fade_pos = 0;
        self.fault_fade_len = 0;
        self.wet_fade_pos = 0;
        self.wet_fade_len = 0;
    }

    fn latency_samples(&self) -> u32 {
        self.latency_frames
    }
}

/// Bus routing descriptor passed to [`PluginEngineBridge::solve_pdc`] for DAG PDC computation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginBusSpec {
    pub bus_id: u64,
    pub parent_bus_id: Option<u64>,
    pub sends: Vec<u64>,
    pub extra_intrinsic_latency: u32,
}

impl PluginBusSpec {
    #[must_use]
    pub fn new(bus_id: u64) -> Self {
        Self {
            bus_id,
            parent_bus_id: None,
            sends: Vec::new(),
            extra_intrinsic_latency: 0,
        }
    }

    #[must_use]
    pub fn with_parent(mut self, parent_bus_id: u64) -> Self {
        self.parent_bus_id = Some(parent_bus_id);
        self
    }

    #[must_use]
    pub fn with_sends(mut self, sends: Vec<u64>) -> Self {
        self.sends = sends;
        self
    }

    #[must_use]
    pub const fn with_extra_latency(mut self, latency_frames: u32) -> Self {
        self.extra_intrinsic_latency = latency_frames;
        self
    }
}

/// Coordinates hosted plugin slots with `purloom-engine`'s DAG PDC solver (`DelayPlan` +
/// `GraphCompileSummary`), dynamic crossfaded bus compensation delays, and fault telemetry.
pub struct PluginEngineBridge {
    session_id: u64,
    sample_rate: u32,
    max_frames: u32,
    bypass_policy: BypassPolicy,
    crossfade_frames: u32,
    max_pdc_frames: Option<u32>,
    slots: BTreeMap<u64, HostedPluginSlot>,
    bus_slots: BTreeMap<u64, Vec<u64>>,
    bus_pdc_delays: BTreeMap<u64, PdcDelay>,
    telemetry: Option<Arc<Telemetry>>,
    fault_log: Vec<PluginFaultEvent>,
}

impl PluginEngineBridge {
    #[must_use]
    pub fn new(session_id: u64, sample_rate: u32, max_frames: u32) -> Self {
        Self {
            session_id,
            sample_rate,
            max_frames,
            bypass_policy: BypassPolicy::LatencyPreservingBypass,
            crossfade_frames: DEFAULT_PDC_CROSSFADE_FRAMES,
            max_pdc_frames: None,
            slots: BTreeMap::new(),
            bus_slots: BTreeMap::new(),
            bus_pdc_delays: BTreeMap::new(),
            telemetry: None,
            fault_log: Vec::new(),
        }
    }

    #[must_use]
    pub const fn with_bypass_policy(mut self, policy: BypassPolicy) -> Self {
        self.bypass_policy = policy;
        self
    }

    #[must_use]
    pub fn with_crossfade_frames(mut self, fade_frames: u32) -> Self {
        self.crossfade_frames = fade_frames.max(1);
        self
    }

    #[must_use]
    pub fn with_max_pdc_frames(mut self, max_pdc_frames: u32) -> Self {
        self.max_pdc_frames = Some(max_pdc_frames.min(MAX_PDC_FRAMES));
        self
    }

    #[must_use]
    pub fn with_telemetry(mut self, telemetry: Arc<Telemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    /// Instantiates a plugin via `backend` and inserts it onto `bus_id`.
    pub fn insert_plugin(
        &mut self,
        slot_id: u64,
        bus_id: u64,
        backend: &mut dyn PluginHostBackend,
        descriptor: PluginDescriptor,
    ) -> Result<&mut HostedPluginSlot, PluginError> {
        let mut slot = HostedPluginSlot::instantiate(
            slot_id,
            bus_id,
            self.session_id,
            backend,
            descriptor,
            self.sample_rate,
            self.max_frames,
        )?
        .with_crossfade_frames(self.crossfade_frames);
        if let Some(cap) = self.max_pdc_frames {
            slot = slot.with_max_pdc_frames(cap);
        }
        if let Some(telemetry) = self.telemetry.clone() {
            slot = slot.with_telemetry(telemetry);
        }
        Ok(self.attach_slot(slot))
    }

    /// Attaches a pre-built [`HostedPluginSlot`] onto its target bus.
    pub fn attach_slot(&mut self, slot: HostedPluginSlot) -> &mut HostedPluginSlot {
        let slot_id = slot.slot_id();
        let bus_id = slot.bus_id();
        if let Some(prev) = self.slots.remove(&slot_id) {
            if let Some(list) = self.bus_slots.get_mut(&prev.bus_id()) {
                list.retain(|&id| id != slot_id);
            }
        }
        self.slots.insert(slot_id, slot);
        let list = self.bus_slots.entry(bus_id).or_default();
        if !list.contains(&slot_id) {
            list.push(slot_id);
        }
        self.slots
            .get_mut(&slot_id)
            .expect("slot was just inserted")
    }

    pub fn remove_plugin(&mut self, slot_id: u64) -> Option<HostedPluginSlot> {
        let removed = self.slots.remove(&slot_id)?;
        if let Some(list) = self.bus_slots.get_mut(&removed.bus_id()) {
            list.retain(|&id| id != slot_id);
        }
        Some(removed)
    }

    /// Removes a slot and returns it boxed as a `StereoEffect` for direct insertion into a `PlanBus`.
    pub fn take_slot_as_effect(&mut self, slot_id: u64) -> Option<Box<dyn StereoEffect>> {
        self.remove_plugin(slot_id)
            .map(|slot| Box::new(slot) as Box<dyn StereoEffect>)
    }

    /// Removes a slot and returns it boxed as a `ModuleRuntime` for direct insertion into a `GraphPlan`.
    pub fn take_slot_as_module(&mut self, slot_id: u64) -> Option<Box<dyn ModuleRuntime>> {
        self.remove_plugin(slot_id)
            .map(|slot| Box::new(slot) as Box<dyn ModuleRuntime>)
    }

    #[must_use]
    pub fn slot(&self, slot_id: u64) -> Option<&HostedPluginSlot> {
        self.slots.get(&slot_id)
    }

    pub fn slot_mut(&mut self, slot_id: u64) -> Option<&mut HostedPluginSlot> {
        self.slots.get_mut(&slot_id)
    }

    /// Sums live latency of all hosted plugins on `bus_id`, respecting `bypass_policy`.
    #[must_use]
    pub fn bus_latency_samples(&self, bus_id: u64) -> u32 {
        let Some(slot_ids) = self.bus_slots.get(&bus_id) else {
            return 0;
        };
        slot_ids
            .iter()
            .filter_map(|id| self.slots.get(id))
            .map(|slot| slot.effective_latency_samples(self.bypass_policy))
            .fold(0u32, u32::saturating_add)
    }

    /// Returns a `bus_id -> total_plugin_latency_frames` map for project compilation.
    #[must_use]
    pub fn bus_latency_map(&self) -> BTreeMap<u64, u32> {
        self.bus_slots
            .keys()
            .map(|&bus_id| (bus_id, self.bus_latency_samples(bus_id)))
            .collect()
    }

    /// Propagates live hosted plugin latencies into `purloom-engine`'s DAG PDC solver,
    /// returning `(DelayPlan, GraphCompileSummary)` and retargeting per-bus PDC delay lines
    /// with click-free raised-cosine crossfading.
    pub fn solve_pdc(&mut self, buses: &[PluginBusSpec]) -> (DelayPlan, GraphCompileSummary) {
        let n = buses.len();
        let id_to_idx: BTreeMap<u64, usize> = buses
            .iter()
            .enumerate()
            .map(|(idx, spec)| (spec.bus_id, idx))
            .collect();
        let intrinsic: Vec<u32> = buses
            .iter()
            .map(|spec| {
                self.bus_latency_samples(spec.bus_id)
                    .saturating_add(spec.extra_intrinsic_latency)
            })
            .collect();

        let sink = n;
        let mut edges = Vec::new();
        let mut main_edge_idx = vec![None; n];
        let mut send_edge_indices: Vec<Vec<(u64, usize)>> = vec![Vec::new(); n];

        for (i, spec) in buses.iter().enumerate() {
            let dest = spec
                .parent_bus_id
                .and_then(|parent| id_to_idx.get(&parent).copied())
                .unwrap_or(sink);
            let idx = edges.len();
            edges.push(DagPdcEdge {
                from: i,
                to: dest,
                extra_latency: 0,
            });
            main_edge_idx[i] = Some(idx);

            for &send_target in &spec.sends {
                if let Some(&target_idx) = id_to_idx.get(&send_target) {
                    if target_idx != i {
                        let e_idx = edges.len();
                        edges.push(DagPdcEdge {
                            from: i,
                            to: target_idx,
                            extra_latency: 0,
                        });
                        send_edge_indices[i].push((send_target, e_idx));
                    }
                }
            }
        }

        let can_be_root = vec![true; n];
        let solved = solve_dag_pdc(n, &intrinsic, &edges, &can_be_root);

        let total_latency = if solved.exceeded {
            0
        } else {
            solved.total_latency
        };
        let mut delay_buses = BTreeMap::new();
        let mut summary_buses = BTreeMap::new();
        let mut summary_nodes = BTreeMap::new();
        let mut edge_summaries = Vec::new();

        for (i, spec) in buses.iter().enumerate() {
            let align = if solved.exceeded {
                0
            } else {
                solved.root_align[i]
            };
            let main_delay = if solved.exceeded {
                0
            } else {
                main_edge_idx[i]
                    .map_or(0, |e_idx| solved.edge_delays[e_idx])
                    .saturating_add(align)
            };

            let mut send_entries = Vec::new();
            let mut summary_sends = Vec::new();
            for &(target_id, e_idx) in &send_edge_indices[i] {
                let d = if solved.exceeded {
                    0
                } else {
                    solved.edge_delays[e_idx].saturating_add(align)
                };
                send_entries.push(SendDelayEntry {
                    target_bus_id: target_id,
                    delay_frames: d,
                });
                summary_sends.push((target_id, d));
                if d > 0 {
                    edge_summaries.push(EdgeDelaySummary {
                        from_id: spec.bus_id,
                        to_id: target_id,
                        delay_frames: d,
                        is_send: true,
                    });
                }
            }
            if main_delay > 0 {
                edge_summaries.push(EdgeDelaySummary {
                    from_id: spec.bus_id,
                    to_id: spec.parent_bus_id.unwrap_or(u64::MAX),
                    delay_frames: main_delay,
                    is_send: false,
                });
            }

            // Update or allocate the bus compensation delay line with raised-cosine crossfade.
            let required_cap = self
                .max_pdc_frames
                .unwrap_or(DEFAULT_BUS_PDC_RESERVE)
                .max(main_delay);
            let bus_delay = self
                .bus_pdc_delays
                .entry(spec.bus_id)
                .or_insert_with(|| PdcDelay::with_capacity(required_cap, main_delay));
            if main_delay > bus_delay.max_delay_frames() {
                let mut resized = PdcDelay::with_capacity(required_cap, main_delay);
                resized.adopt_with_fade(bus_delay, self.crossfade_frames);
                *bus_delay = resized;
            } else {
                bus_delay.set_delay_crossfaded(main_delay, self.crossfade_frames);
            }

            delay_buses.insert(
                spec.bus_id,
                BusDelayEntry {
                    bus_id: spec.bus_id,
                    intrinsic_latency_frames: intrinsic[i],
                    root_delay_frames: 0,
                    edge_delay_frames: main_delay,
                    send_delays: send_entries,
                },
            );
            summary_buses.insert(
                spec.bus_id,
                BusCompileSummary {
                    bus_id: spec.bus_id,
                    intrinsic_latency_frames: intrinsic[i],
                    pdc_compensation_frames: main_delay,
                    total_path_latency_frames: if solved.active[i] && !solved.exceeded {
                        solved.downstream[i]
                    } else {
                        0
                    },
                    feedback_cut_frames: 0,
                    send_delays: summary_sends,
                },
            );

            if let Some(slot_ids) = self.bus_slots.get(&spec.bus_id) {
                for &slot_id in slot_ids {
                    if let Some(slot) = self.slots.get(&slot_id) {
                        summary_nodes.insert(
                            slot_id,
                            NodeCompileSummary {
                                node_id: slot_id,
                                intrinsic_latency_frames: slot
                                    .effective_latency_samples(self.bypass_policy),
                                pdc_delay_frames: main_delay,
                                feedback_domain: None,
                                audio_rate: false,
                            },
                        );
                    }
                }
            }
        }

        let delay_plan = DelayPlan {
            bypass_policy: self.bypass_policy,
            total_latency_frames: total_latency,
            buses: delay_buses,
        };
        let summary = GraphCompileSummary {
            total_latency_frames: total_latency,
            bypass_policy: self.bypass_policy,
            has_audio_rate_subgraphs: false,
            feedback_scc_count: 0,
            feedback_pairs: Vec::new(),
            buses: summary_buses,
            nodes: summary_nodes,
            edge_delays: edge_summaries,
        };
        (delay_plan, summary)
    }

    /// Updates a slot's live latency and recomputes the DAG PDC solution, crossfading all
    /// affected bus compensation delay lines cleanly without clicks.
    pub fn update_slot_latency(
        &mut self,
        slot_id: u64,
        new_latency_frames: u32,
        buses: &[PluginBusSpec],
    ) -> Option<(DelayPlan, GraphCompileSummary)> {
        let slot = self.slots.get_mut(&slot_id)?;
        slot.set_latency_samples(new_latency_frames);
        Some(self.solve_pdc(buses))
    }

    /// Processes all hosted plugins on `bus_id` followed by the bus's PDC compensation delay.
    pub fn process_bus_stereo(
        &mut self,
        bus_id: u64,
        left: &mut [f32],
        right: &mut [f32],
    ) -> PluginStatus {
        let mut status = PluginStatus::Ready;
        if let Some(slot_ids) = self.bus_slots.get(&bus_id) {
            for &slot_id in slot_ids {
                if let Some(slot) = self.slots.get_mut(&slot_id) {
                    let slot_status = slot.process_stereo(left, right);
                    let events = slot.drain_fault_events();
                    if !events.is_empty() {
                        self.fault_log.extend(events);
                    }
                    if slot_status != PluginStatus::Ready {
                        status = slot_status;
                    }
                }
            }
        }
        if let Some(delay) = self.bus_pdc_delays.get_mut(&bus_id) {
            delay.process_stereo_in_place(left, right);
        }
        status
    }

    pub fn set_param(&mut self, slot_id: u64, param_id: u32, value: f64) -> bool {
        self.slots
            .get_mut(&slot_id)
            .is_some_and(|slot| slot.set_param(param_id, value))
    }

    pub fn hot_reload_slot(
        &mut self,
        slot_id: u64,
        backend: &mut dyn PluginHostBackend,
    ) -> Result<WorkerGeneration, PluginError> {
        let Some(slot) = self.slots.get_mut(&slot_id) else {
            return Err(PluginError::InvalidState {
                expected: "registered plugin slot",
                actual: format!("unknown slot_id {slot_id}"),
            });
        };
        slot.hot_reload(backend)
    }

    pub fn recover_slot(
        &mut self,
        slot_id: u64,
        backend: &mut dyn PluginHostBackend,
    ) -> Result<Vec<(u64, RestoreDisposition)>, PluginError> {
        let Some(slot) = self.slots.get_mut(&slot_id) else {
            return Err(PluginError::InvalidState {
                expected: "registered plugin slot",
                actual: format!("unknown slot_id {slot_id}"),
            });
        };
        slot.recover(backend)
    }

    pub fn drain_fault_events(&mut self) -> Vec<PluginFaultEvent> {
        for slot in self.slots.values_mut() {
            let events = slot.drain_fault_events();
            if !events.is_empty() {
                self.fault_log.extend(events);
            }
        }
        std::mem::take(&mut self.fault_log)
    }
}

#[inline]
fn raised_cosine(t: f64) -> f64 {
    0.5 * (1.0 - (PI * t.clamp(0.0, 1.0)).cos())
}

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}
