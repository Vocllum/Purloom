use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use crate::ipc::ParamChange;
use crate::types::{
    Event, EventKind, ParamModEvent, PluginError, PluginInstance, RawWindowHandle, WorkerGeneration,
};
use crate::worker::BypassOnFaultPolicy;

use super::{PluginWorkerSupervisor, SupervisorFault};

const BRIDGE_RING_CAP: usize = 4;
const BRIDGE_RING_MASK: usize = BRIDGE_RING_CAP - 1;
pub(super) const BRIDGE_MAX_PARAM_CHANGES: usize = 64;
pub(super) const BRIDGE_MAX_EVENTS: usize = 128;
pub(super) const BRIDGE_MAX_PARAM_MODS: usize = 128;

const FAULT_NONE: u8 = 0;
const FAULT_TIMEOUT: u8 = 1;
const FAULT_CRASHED: u8 = 2;
const FAULT_BAD_STATE: u8 = 3;

const EMPTY_EVENT: Event = Event {
    sample_offset: 0,
    flags: 0,
    kind: EventKind::AllNotesOff,
};

const EMPTY_PARAM_MOD: ParamModEvent = ParamModEvent {
    sample_offset: 0,
    param_id: 0,
    cookie: 0,
    note_id: -1,
    port_index: -1,
    channel: -1,
    key: -1,
    amount: 0.0,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedMidiMessage {
    NoteOff {
        channel: u8,
        key: u8,
        velocity: u8,
    },
    NoteOn {
        channel: u8,
        key: u8,
        velocity: u8,
    },
    PolyAftertouch {
        channel: u8,
        key: u8,
        pressure: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
    ChannelAftertouch {
        channel: u8,
        pressure: u8,
    },
    PitchBend {
        channel: u8,
        value_14bit: u16,
    },
}

#[must_use]
pub const fn decode_midi_channel_message(data: [u8; 3]) -> Option<DecodedMidiMessage> {
    let status = data[0] & 0xF0;
    let channel = data[0] & 0x0F;
    let d1 = data[1] & 0x7F;
    let d2 = data[2] & 0x7F;
    match status {
        0x80 => Some(DecodedMidiMessage::NoteOff {
            channel,
            key: d1,
            velocity: d2,
        }),
        0x90 => {
            if d2 == 0 {
                Some(DecodedMidiMessage::NoteOff {
                    channel,
                    key: d1,
                    velocity: 0,
                })
            } else {
                Some(DecodedMidiMessage::NoteOn {
                    channel,
                    key: d1,
                    velocity: d2,
                })
            }
        }
        0xA0 => Some(DecodedMidiMessage::PolyAftertouch {
            channel,
            key: d1,
            pressure: d2,
        }),
        0xB0 => Some(DecodedMidiMessage::ControlChange {
            channel,
            controller: d1,
            value: d2,
        }),
        0xD0 => Some(DecodedMidiMessage::ChannelAftertouch {
            channel,
            pressure: d1,
        }),
        0xE0 => Some(DecodedMidiMessage::PitchBend {
            channel,
            value_14bit: (d1 as u16) | ((d2 as u16) << 7),
        }),
        _ => None,
    }
}

struct BridgeAudioSlot {
    generation: WorkerGeneration,
    frames: u32,
    event_count: u32,
    param_mod_count: u32,
    start_frame: u64,
    samples: Box<[f32]>,
    events: [Event; BRIDGE_MAX_EVENTS],
    param_mods: [ParamModEvent; BRIDGE_MAX_PARAM_MODS],
}

impl BridgeAudioSlot {
    fn new(max_frames: usize) -> Self {
        Self {
            generation: WorkerGeneration::INITIAL,
            frames: 0,
            event_count: 0,
            param_mod_count: 0,
            start_frame: 0,
            samples: vec![0.0; max_frames.saturating_mul(2)].into_boxed_slice(),
            events: [EMPTY_EVENT; BRIDGE_MAX_EVENTS],
            param_mods: [EMPTY_PARAM_MOD; BRIDGE_MAX_PARAM_MODS],
        }
    }
}

struct SpscSlotRing {
    slots: Box<[UnsafeCell<BridgeAudioSlot>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: Single-producer/single-consumer protocol coordinated by `head` and `tail`
// atomic Release/Acquire indices guarantees disjoint mutable/immutable access per slot.
unsafe impl Sync for SpscSlotRing {}

impl SpscSlotRing {
    fn new(max_frames: usize) -> Self {
        let slots = (0..BRIDGE_RING_CAP)
            .map(|_| UnsafeCell::new(BridgeAudioSlot::new(max_frames)))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            slots,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn try_push(&self, write: impl FnOnce(&mut BridgeAudioSlot)) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= BRIDGE_RING_CAP {
            return false;
        }
        let idx = head & BRIDGE_RING_MASK;
        // SAFETY: `head` owns the slot until stored below.
        let slot = unsafe { &mut *self.slots[idx].get() };
        write(slot);
        self.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    fn try_pop(&self, read: impl FnOnce(&BridgeAudioSlot)) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if head == tail {
            return false;
        }
        let idx = tail & BRIDGE_RING_MASK;
        // SAFETY: `tail` exclusively reads this committed slot until stored below.
        let slot = unsafe { &*self.slots[idx].get() };
        read(slot);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        true
    }
}

struct BridgeShared {
    max_frames: usize,
    req_ring: SpscSlotRing,
    processed: AtomicUsize,
    controls: AtomicU64,
    read_in_flight: AtomicBool,
    idle_save: AtomicBool,
    rep_ring: SpscSlotRing,
    active_generation: AtomicU64,
    latency_samples: AtomicU32,
    fault_kind: AtomicU8,
    fault_generation: AtomicU64,
    release_pending: AtomicBool,
    stale_replies_dropped: AtomicU64,
    stale_requests_dropped: AtomicU64,
    dropped_events: AtomicU64,
    dropped_param_mods: AtomicU64,
    midi_events_processed: AtomicU64,
    param_mods_processed: AtomicU64,
    shutdown: AtomicBool,
    bypass_policy: BypassOnFaultPolicy,
}

impl BridgeShared {
    fn count_dropped(&self, events: usize, mods: usize) {
        self.dropped_events
            .fetch_add(events as u64, Ordering::Relaxed);
        self.dropped_param_mods
            .fetch_add(mods as u64, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SnapshotBoundary {
    submitted: usize,
    controls: u64,
}

impl BridgeShared {
    fn snapshot_boundary(
        &self,
        generation: WorkerGeneration,
    ) -> Result<SnapshotBoundary, PluginError> {
        let current = WorkerGeneration(self.active_generation.load(Ordering::Acquire));
        if current != generation {
            return Err(PluginError::StaleGeneration {
                expected: current,
                got: generation,
            });
        }
        if self.shutdown.load(Ordering::Acquire)
            || self.fault_kind.load(Ordering::Acquire) != FAULT_NONE
        {
            return Err(PluginError::StateSaveFailed(
                "plugin bridge unavailable".into(),
            ));
        }
        let controls = self.controls.load(Ordering::Acquire);
        let submitted = self.req_ring.head.load(Ordering::Acquire);
        if controls & 1 != 0 || self.release_pending.load(Ordering::Acquire) {
            return Err(PluginError::StateSaveFailed("plugin bridge busy".into()));
        }
        Ok(SnapshotBoundary {
            submitted,
            controls,
        })
    }
}

#[derive(Clone, Copy)]
struct SnapshotTicket {
    generation: WorkerGeneration,
    boundary: SnapshotBoundary,
    deadline: Instant,
    at_rest: bool,
}

struct SnapshotLease(Arc<BridgeShared>);

impl Drop for SnapshotLease {
    fn drop(&mut self) {
        self.0.idle_save.store(false, Ordering::Release);
        self.0.read_in_flight.store(false, Ordering::Release);
    }
}

impl SnapshotTicket {
    fn check(self, shared: &BridgeShared, preflight: bool) -> Result<(), PluginError> {
        if Instant::now() >= self.deadline {
            return Err(PluginError::WorkerTimedOut {
                generation: self.generation,
            });
        }
        let current = shared.snapshot_boundary(self.generation)?;
        if current != self.boundary {
            if preflight && self.at_rest && current.controls == self.boundary.controls {
                return Err(PluginError::StateSaveFailed(
                    WorkerStateReader::AUDIO_PENDING.into(),
                ));
            }
            return Err(PluginError::StateSaveFailed(
                "plugin state changed during snapshot".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct WorkerStateReader {
    shared: Weak<BridgeShared>,
    generation: WorkerGeneration,
    control: Sender<BridgeControlReq>,
    worker: Thread,
}

impl WorkerStateReader {
    const AUDIO_PENDING: &'static str = "plugin audio pending at snapshot";

    /// Only an unsettled audio boundary at preflight can be retried. No Save was sent.
    #[must_use]
    pub fn is_busy(err: &PluginError) -> bool {
        matches!(err, PluginError::StateSaveFailed(reason) if reason == Self::AUDIO_PENDING)
    }

    #[must_use]
    pub fn generation(&self) -> WorkerGeneration {
        self.generation
    }

    /// Non-RT only. Reads one idle worker generation; never retries. Waits at most five seconds.
    pub fn snapshot(&self, timeout: Duration) -> Result<Vec<u8>, PluginError> {
        self.read_snapshot(timeout, false)
    }

    /// Non-RT only. Caller must fence transport and recording for the entire request.
    pub fn snapshot_at_rest(&self, timeout: Duration) -> Result<Vec<u8>, PluginError> {
        self.read_snapshot(timeout, true)
    }

    fn read_snapshot(&self, timeout: Duration, at_rest: bool) -> Result<Vec<u8>, PluginError> {
        let deadline = Instant::now() + timeout.min(Duration::from_secs(5));
        let closed = || PluginError::StateSaveFailed("plugin bridge stopped".into());
        let shared = self.shared.upgrade().ok_or_else(closed)?;
        let ticket = SnapshotTicket {
            generation: self.generation,
            boundary: shared.snapshot_boundary(self.generation)?,
            deadline,
            at_rest,
        };
        ticket.check(&shared, true)?;
        if ticket.boundary.submitted != shared.processed.load(Ordering::Acquire) {
            if shared.read_in_flight.load(Ordering::Acquire) {
                return Err(PluginError::StateSaveFailed(
                    "plugin snapshot already pending".into(),
                ));
            }
            return Err(PluginError::StateSaveFailed(Self::AUDIO_PENDING.into()));
        }
        shared
            .read_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| PluginError::StateSaveFailed("plugin snapshot already pending".into()))?;
        let (reply, response) = mpsc::channel();
        if self
            .control
            .send(BridgeControlReq::Snapshot { ticket, reply })
            .is_err()
        {
            shared.read_in_flight.store(false, Ordering::Release);
            return Err(closed());
        }
        self.worker.unpark();
        let (result, _lease) = response
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| {
                shared.idle_save.store(false, Ordering::Release);
                match e {
                    mpsc::RecvTimeoutError::Timeout => PluginError::WorkerTimedOut {
                        generation: self.generation,
                    },
                    mpsc::RecvTimeoutError::Disconnected => closed(),
                }
            })?;
        let bytes = result?;
        ticket.check(&shared, false)?;
        Ok(bytes)
    }
}

type SnapshotResponse = (Result<Vec<u8>, PluginError>, SnapshotLease);

enum BridgeControlReq {
    Snapshot {
        ticket: SnapshotTicket,
        reply: Sender<SnapshotResponse>,
    },
    SaveState {
        generation: WorkerGeneration,
        reply: Sender<Result<Vec<u8>, PluginError>>,
    },
    LoadState {
        generation: WorkerGeneration,
        bytes: Vec<u8>,
        reply: Sender<Result<(), PluginError>>,
    },
    Respawn {
        expected_generation: WorkerGeneration,
        reply: Sender<Result<WorkerGeneration, PluginError>>,
    },
}

enum BridgeWorker {
    Supervisor(PluginWorkerSupervisor),
    Instance {
        instance: Box<dyn PluginInstance>,
        generation: WorkerGeneration,
        in_l: Vec<f32>,
        in_r: Vec<f32>,
        out_l: Vec<f32>,
        out_r: Vec<f32>,
    },
}

impl BridgeWorker {
    fn generation(&self) -> WorkerGeneration {
        match self {
            Self::Supervisor(sup) => sup.generation(),
            Self::Instance { generation, .. } => *generation,
        }
    }

    fn latency_samples(&self) -> u32 {
        match self {
            Self::Supervisor(sup) => sup.latency_samples(),
            Self::Instance { instance, .. } => instance.latency_frames(),
        }
    }

    fn save_state(&mut self) -> Result<Vec<u8>, PluginError> {
        match self {
            Self::Supervisor(sup) => sup.save_state(),
            Self::Instance { instance, .. } => instance.save_opaque_state(),
        }
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        match self {
            Self::Supervisor(sup) => sup.load_state(bytes),
            Self::Instance { instance, .. } => instance.load_opaque_state(bytes),
        }
    }

    fn respawn(&mut self) -> Result<WorkerGeneration, PluginError> {
        match self {
            Self::Supervisor(sup) => sup.respawn(),
            Self::Instance { generation, .. } => {
                *generation = generation.next();
                Ok(*generation)
            }
        }
    }

    fn shutdown(&mut self) {
        if let Self::Supervisor(sup) = self {
            sup.shutdown();
        }
    }
}

#[derive(Default)]
struct RestHistory {
    silent: u64,
    next_frame: u64,
    unchanged_since: Option<Instant>,
}

impl RestHistory {
    fn may_hold(&mut self, rate: u32, cap: usize, latency: u32) -> Result<bool, PluginError> {
        let needed = u64::from(rate)
            .saturating_add(cap as u64)
            .saturating_add(u64::from(latency));
        if self.silent >= needed {
            return Ok(true);
        }
        if self.next_frame != 0
            && self
                .unchanged_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                < Duration::from_millis(150)
        {
            return Err(PluginError::StateSaveFailed(
                WorkerStateReader::AUDIO_PENDING.into(),
            ));
        }
        Ok(false)
    }
}

fn run_bridge_thread(
    mut worker: BridgeWorker,
    shared: Arc<BridgeShared>,
    control_rx: Receiver<BridgeControlReq>,
) {
    let rate = match &worker {
        BridgeWorker::Supervisor(sup) => sup.config.sample_rate,
        BridgeWorker::Instance { .. } => super::SupervisorConfig::default().sample_rate,
    };
    let mut rest = RestHistory::default();
    let cap = shared.max_frames.saturating_mul(2);
    let mut block_in = vec![0.0_f32; cap];
    let mut block_out = vec![0.0_f32; cap];
    let mut events = [EMPTY_EVENT; BRIDGE_MAX_EVENTS];
    let mut midi_events = [EMPTY_EVENT; BRIDGE_MAX_EVENTS];
    let mut param_mods = [EMPTY_PARAM_MOD; BRIDGE_MAX_PARAM_MODS];
    let mut params = [ParamChange {
        sample_offset: 0,
        param_id: 0,
        value: 0.0,
    }; BRIDGE_MAX_PARAM_CHANGES];

    while !shared.shutdown.load(Ordering::Acquire) {
        let mut did_work = false;

        while !shared.release_pending.load(Ordering::Acquire)
            || shared.fault_kind.load(Ordering::Acquire) != FAULT_NONE
        {
            let Ok(req) = control_rx.try_recv() else {
                break;
            };
            did_work = true;
            let current_gen = worker.generation();
            match req {
                BridgeControlReq::Snapshot { ticket, reply } => {
                    let lease = SnapshotLease(Arc::clone(&shared));
                    let result = if current_gen != ticket.generation {
                        Err(PluginError::StaleGeneration {
                            expected: current_gen,
                            got: ticket.generation,
                        })
                    } else {
                        ticket.check(&shared, true).and_then(|()| {
                            if ticket.at_rest
                                && rest.may_hold(
                                    rate,
                                    shared.max_frames,
                                    worker.latency_samples(),
                                )?
                            {
                                shared.idle_save.store(true, Ordering::Release);
                                ticket.check(&shared, true)?;
                            }
                            let bytes = worker.save_state().map_err(|err| {
                                if WorkerStateReader::is_busy(&err) {
                                    PluginError::StateSaveFailed(
                                        "plugin refused state snapshot".into(),
                                    )
                                } else {
                                    err
                                }
                            })?;
                            ticket.check(&shared, false)?;
                            Ok(bytes)
                        })
                    };
                    let _ = reply.send((result, lease));
                }
                BridgeControlReq::SaveState { generation, reply } => {
                    if generation != current_gen {
                        shared
                            .stale_requests_dropped
                            .fetch_add(1, Ordering::Relaxed);
                        let _ = reply.send(Err(PluginError::StaleGeneration {
                            expected: current_gen,
                            got: generation,
                        }));
                    } else {
                        let _ = reply.send(worker.save_state());
                    }
                }
                BridgeControlReq::LoadState {
                    generation,
                    bytes,
                    reply,
                } => {
                    if generation != current_gen {
                        shared
                            .stale_requests_dropped
                            .fetch_add(1, Ordering::Relaxed);
                        let _ = reply.send(Err(PluginError::StaleGeneration {
                            expected: current_gen,
                            got: generation,
                        }));
                    } else {
                        shared.controls.fetch_add(1, Ordering::AcqRel);
                        shared.idle_save.store(false, Ordering::Release);
                        rest = RestHistory::default();
                        let res = worker.load_state(&bytes);
                        shared.controls.fetch_add(1, Ordering::Release);
                        shared
                            .latency_samples
                            .store(worker.latency_samples(), Ordering::Release);
                        let _ = reply.send(res);
                    }
                }
                BridgeControlReq::Respawn {
                    expected_generation,
                    reply,
                } => {
                    if expected_generation != current_gen {
                        shared
                            .stale_requests_dropped
                            .fetch_add(1, Ordering::Relaxed);
                        let _ = reply.send(Err(PluginError::StaleGeneration {
                            expected: current_gen,
                            got: expected_generation,
                        }));
                    } else {
                        shared.controls.fetch_add(1, Ordering::AcqRel);
                        shared.idle_save.store(false, Ordering::Release);
                        rest = RestHistory::default();
                        let res = worker.respawn();
                        if let Ok(new_gen) = res {
                            shared.active_generation.store(new_gen.0, Ordering::Release);
                            shared
                                .latency_samples
                                .store(worker.latency_samples(), Ordering::Release);
                            shared.fault_generation.store(new_gen.0, Ordering::Release);
                            shared.fault_kind.store(FAULT_NONE, Ordering::Release);
                        }
                        shared.controls.fetch_add(1, Ordering::Release);
                        let _ = reply.send(res);
                    }
                }
            }
        }

        while !shared.shutdown.load(Ordering::Acquire) {
            let mut req_gen = WorkerGeneration(0);
            let mut start_frame = 0;
            let mut frames = 0usize;
            let mut event_count = 0usize;
            let mut param_mod_count = 0usize;
            // While the producer fences new requests, drain the old prefix before
            // releasing voices, even if the host stops calling process after the error.
            let release = shared.release_pending.load(Ordering::Acquire);
            if release && shared.fault_kind.load(Ordering::Acquire) != FAULT_NONE {
                break;
            }
            let popped = shared.req_ring.try_pop(|req| {
                if release {
                    shared.count_dropped(req.event_count as usize, req.param_mod_count as usize);
                    return;
                }
                req_gen = req.generation;
                start_frame = req.start_frame;
                frames = (req.frames as usize).min(shared.max_frames);
                let sample_count = frames * 2;
                block_in[..sample_count].copy_from_slice(&req.samples[..sample_count]);
                event_count = (req.event_count as usize).min(BRIDGE_MAX_EVENTS);
                events[..event_count].copy_from_slice(&req.events[..event_count]);
                param_mod_count = (req.param_mod_count as usize).min(BRIDGE_MAX_PARAM_MODS);
                param_mods[..param_mod_count].copy_from_slice(&req.param_mods[..param_mod_count]);
            });
            if release {
                if popped {
                    continue;
                }
                req_gen = worker.generation();
                frames = 1;
                block_in[..2].fill(0.0);
                events[0] = Event {
                    kind: EventKind::AllSoundOff,
                    ..EMPTY_EVENT
                };
                event_count = 1;
                // CLAP native note choke and raw MIDI receivers use different dialects.
                for channel in 0..16 {
                    for controller in [64, 120] {
                        events[event_count] = Event {
                            kind: EventKind::Midi {
                                port_index: 0,
                                data: [0xb0 | channel, controller, 0],
                            },
                            ..EMPTY_EVENT
                        };
                        event_count += 1;
                    }
                }
            } else if !popped {
                break;
            }
            did_work = true;
            rest.unchanged_since = None;
            let previous = std::mem::take(&mut rest.silent);
            let latency = shared.latency_samples.load(Ordering::Acquire);
            let current_gen = worker.generation();
            if req_gen != current_gen {
                shared
                    .stale_requests_dropped
                    .fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let sample_count = frames * 2;
            if sample_count == 0 {
                continue;
            }

            let mut block_midi_events = 0_u64;
            for event in &events[..event_count] {
                match event.kind {
                    EventKind::NoteOn { .. }
                    | EventKind::NoteOff { .. }
                    | EventKind::NoteChoke { .. }
                    | EventKind::AllNotesOff
                    | EventKind::AllSoundOff => {
                        block_midi_events += 1;
                    }
                    EventKind::Midi { data, .. } => {
                        if decode_midi_channel_message(data).is_some() {
                            block_midi_events += 1;
                        }
                    }
                    EventKind::ParamValue { .. } => {}
                }
            }
            if block_midi_events > 0 {
                shared
                    .midi_events_processed
                    .fetch_add(block_midi_events, Ordering::Relaxed);
            }
            if param_mod_count > 0 {
                shared
                    .param_mods_processed
                    .fetch_add(param_mod_count as u64, Ordering::Relaxed);
            }

            match &mut worker {
                BridgeWorker::Supervisor(supervisor) => {
                    let mut param_count = 0usize;
                    let mut midi_count = 0usize;
                    if param_mod_count > 0 {
                        let merged = crate::vst3::merge_vst3_param_points(
                            &events[..event_count],
                            &param_mods[..param_mod_count],
                        );
                        for pt in merged {
                            if param_count >= BRIDGE_MAX_PARAM_CHANGES {
                                break;
                            }
                            params[param_count] = ParamChange {
                                sample_offset: pt.sample_offset,
                                param_id: pt.param_id,
                                value: pt.value,
                            };
                            param_count += 1;
                        }
                        for event in &events[..event_count] {
                            if !matches!(event.kind, EventKind::ParamValue { .. })
                                && midi_count < BRIDGE_MAX_EVENTS
                            {
                                midi_events[midi_count] = *event;
                                midi_count += 1;
                            }
                        }
                    } else {
                        for event in &events[..event_count] {
                            match event.kind {
                                EventKind::ParamValue {
                                    param_id, value, ..
                                } => {
                                    if param_count < BRIDGE_MAX_PARAM_CHANGES {
                                        params[param_count] = ParamChange {
                                            sample_offset: event.sample_offset,
                                            param_id,
                                            value,
                                        };
                                        param_count += 1;
                                    }
                                }
                                _ => {
                                    if midi_count < BRIDGE_MAX_EVENTS {
                                        midi_events[midi_count] = *event;
                                        midi_count += 1;
                                    }
                                }
                            }
                        }
                    }

                    let outcome = supervisor.process_stereo_block_with_events(
                        &block_in[..sample_count],
                        &mut block_out[..sample_count],
                        &params[..param_count],
                        &midi_events[..midi_count],
                    );
                    shared
                        .latency_samples
                        .store(outcome.latency_samples, Ordering::Release);

                    if let Some(fault) = outcome.fault {
                        let kind = match fault {
                            SupervisorFault::WatchdogTimeout { .. } => FAULT_TIMEOUT,
                            SupervisorFault::WorkerCrashed { .. } => FAULT_CRASHED,
                            SupervisorFault::NonFiniteOutput { .. } if !release => continue,
                            SupervisorFault::NonFiniteOutput { .. }
                            | SupervisorFault::StaleGeneration { .. }
                            | SupervisorFault::ProtocolError { .. }
                            | SupervisorFault::PluginFault { .. } => FAULT_BAD_STATE,
                        };
                        shared
                            .fault_generation
                            .store(outcome.generation.0, Ordering::Release);
                        shared.fault_kind.store(kind, Ordering::Release);
                        supervisor.shutdown();
                        break;
                    }
                }
                BridgeWorker::Instance {
                    instance,
                    generation,
                    in_l,
                    in_r,
                    out_l,
                    out_r,
                } => {
                    for frame in 0..frames {
                        in_l[frame] = block_in[frame * 2];
                        in_r[frame] = block_in[frame * 2 + 1];
                    }
                    out_l[..frames].fill(0.0);
                    out_r[..frames].fill(0.0);
                    let audio_in: [&[f32]; 2] = [&in_l[..frames], &in_r[..frames]];
                    let mut audio_out: [&mut [f32]; 2] =
                        [&mut out_l[..frames], &mut out_r[..frames]];

                    let res = instance.process(
                        &audio_in,
                        &mut audio_out,
                        &events[..event_count],
                        &param_mods[..param_mod_count],
                    );
                    let latency = instance.latency_frames();
                    shared.latency_samples.store(latency, Ordering::Release);

                    match res {
                        Ok(()) => {
                            let mut has_non_finite = false;
                            for frame in 0..frames {
                                let l = out_l[frame];
                                let r = out_r[frame];
                                if !l.is_finite() || !r.is_finite() {
                                    has_non_finite = true;
                                    break;
                                }
                                block_out[frame * 2] = l;
                                block_out[frame * 2 + 1] = r;
                            }
                            if has_non_finite {
                                if release {
                                    shared
                                        .fault_generation
                                        .store(generation.0, Ordering::Release);
                                    shared.fault_kind.store(FAULT_BAD_STATE, Ordering::Release);
                                    break;
                                }
                                continue;
                            }
                        }
                        Err(err) => {
                            let kind = match err {
                                PluginError::AudioHang | PluginError::WorkerTimedOut { .. } => {
                                    FAULT_TIMEOUT
                                }
                                PluginError::ProcessDied(_) | PluginError::WorkerCrashed { .. } => {
                                    FAULT_CRASHED
                                }
                                _ => FAULT_BAD_STATE,
                            };
                            shared
                                .fault_generation
                                .store(generation.0, Ordering::Release);
                            shared.fault_kind.store(kind, Ordering::Release);
                            break;
                        }
                    }
                }
            }
            if release {
                shared.controls.fetch_add(2, Ordering::Release);
                shared.release_pending.store(false, Ordering::Release);
                continue;
            }
            if event_count == 0
                && param_mod_count == 0
                && latency == shared.latency_samples.load(Ordering::Acquire)
                && block_in[..sample_count]
                    .iter()
                    .chain(&block_out[..sample_count])
                    .all(|&s| s == 0.0)
            {
                let prefix = if start_frame == rest.next_frame {
                    previous
                } else {
                    0
                };
                rest.silent = prefix.saturating_add(frames as u64);
            }
            rest.next_frame = start_frame.saturating_add(frames as u64);
            let _ = shared.rep_ring.try_push(|rep| {
                rep.generation = req_gen;
                rep.start_frame = start_frame;
                rep.frames = frames as u32;
                rep.samples[..sample_count].copy_from_slice(&block_out[..sample_count]);
            });
        }

        if did_work {
            // SPSC tail advances on copy, before the plug-in processes the block.
            let tail = shared.req_ring.tail.load(Ordering::Relaxed);
            shared.processed.store(tail, Ordering::Release);
        } else if !shared.shutdown.load(Ordering::Acquire) {
            thread::park_timeout(Duration::from_millis(2));
        }
    }

    worker.shutdown();
}

/// Real-time lock-free audio-thread bridge to a [`PluginWorkerSupervisor`] or in-thread
/// [`PluginInstance`] running on a dedicated non-RT bridge thread. Performs zero heap
/// allocations, zero locks, and zero pipe/watchdog blocking in `process()`.
/// The reported latency includes one maximum block of bridge delay.
pub struct WorkerBridgeInstance {
    shared: Arc<BridgeShared>,
    next_frame: u64,
    first_valid_reply: u64,
    output: Box<[[f32; 2]]>,
    control_tx: Sender<BridgeControlReq>,
    bridge_thread: Thread,
    handle: Option<JoinHandle<()>>,
}

impl WorkerBridgeInstance {
    pub(super) fn from_supervisor(supervisor: PluginWorkerSupervisor) -> Result<Self, PluginError> {
        let max_frames = supervisor.config.max_block_size.max(1) as usize;
        let latency = supervisor.latency_samples();
        let generation = supervisor.generation();
        let bypass_policy = supervisor.config.bypass_policy;
        Self::spawn_worker(
            BridgeWorker::Supervisor(supervisor),
            max_frames,
            latency,
            generation,
            bypass_policy,
        )
    }

    pub fn from_instance(
        instance: Box<dyn PluginInstance>,
        generation: WorkerGeneration,
        max_frames: u32,
        bypass_policy: BypassOnFaultPolicy,
    ) -> Result<Self, PluginError> {
        let cap = max_frames.max(1) as usize;
        let latency = instance.latency_frames();
        let worker = BridgeWorker::Instance {
            instance,
            generation,
            in_l: vec![0.0; cap],
            in_r: vec![0.0; cap],
            out_l: vec![0.0; cap],
            out_r: vec![0.0; cap],
        };
        Self::spawn_worker(worker, cap, latency, generation, bypass_policy)
    }

    fn spawn_worker(
        worker: BridgeWorker,
        max_frames: usize,
        latency: u32,
        generation: WorkerGeneration,
        bypass_policy: BypassOnFaultPolicy,
    ) -> Result<Self, PluginError> {
        let shared = Arc::new(BridgeShared {
            max_frames,
            req_ring: SpscSlotRing::new(max_frames),
            processed: AtomicUsize::new(0),
            controls: AtomicU64::new(0),
            read_in_flight: AtomicBool::new(false),
            idle_save: AtomicBool::new(false),
            rep_ring: SpscSlotRing::new(max_frames),
            active_generation: AtomicU64::new(generation.0),
            latency_samples: AtomicU32::new(latency),
            fault_kind: AtomicU8::new(FAULT_NONE),
            fault_generation: AtomicU64::new(generation.0),
            release_pending: AtomicBool::new(false),
            stale_replies_dropped: AtomicU64::new(0),
            stale_requests_dropped: AtomicU64::new(0),
            dropped_events: AtomicU64::new(0),
            dropped_param_mods: AtomicU64::new(0),
            midi_events_processed: AtomicU64::new(0),
            param_mods_processed: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            bypass_policy,
        });
        let (control_tx, control_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("purloom-plugin-bridge".to_owned())
            .spawn(move || run_bridge_thread(worker, thread_shared, control_rx))
            .map_err(|err| {
                PluginError::InitFailed(format!("failed to spawn plugin bridge thread: {err}"))
            })?;
        let bridge_thread = handle.thread().clone();
        // Bound plugin-reported dry delay to the engine's PDC range before allocating.
        let capacity = match bypass_policy {
            BypassOnFaultPolicy::Silence => max_frames,
            BypassOnFaultPolicy::CleanBypass => max_frames
                .saturating_add(latency as usize)
                .clamp(4096, 1 << 18)
                .max(max_frames),
        };
        Ok(Self {
            shared,
            next_frame: 0,
            first_valid_reply: 0,
            output: vec![[0.0; 2]; capacity].into_boxed_slice(),
            control_tx,
            bridge_thread,
            handle: Some(handle),
        })
    }

    #[must_use]
    pub fn generation(&self) -> WorkerGeneration {
        WorkerGeneration(self.shared.active_generation.load(Ordering::Acquire))
    }

    #[must_use]
    pub fn state_reader(&self) -> WorkerStateReader {
        WorkerStateReader {
            shared: Arc::downgrade(&self.shared),
            generation: self.generation(),
            control: self.control_tx.clone(),
            worker: self.bridge_thread.clone(),
        }
    }

    #[must_use]
    pub fn stale_replies_dropped(&self) -> u64 {
        self.shared.stale_replies_dropped.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn stale_requests_dropped(&self) -> u64 {
        self.shared.stale_requests_dropped.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn dropped_events(&self) -> u64 {
        self.shared.dropped_events.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn dropped_param_mods(&self) -> u64 {
        self.shared.dropped_param_mods.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn midi_events_processed(&self) -> u64 {
        self.shared.midi_events_processed.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn param_mods_processed(&self) -> u64 {
        self.shared.param_mods_processed.load(Ordering::Acquire)
    }

    pub fn respawn(&mut self) -> Result<WorkerGeneration, PluginError> {
        let expected_generation = self.generation();
        let (tx, rx) = mpsc::channel();
        self.control_tx
            .send(BridgeControlReq::Respawn {
                expected_generation,
                reply: tx,
            })
            .map_err(|_| PluginError::InitFailed("plugin bridge thread stopped".to_owned()))?;
        self.bridge_thread.unpark();
        let generation = rx
            .recv()
            .map_err(|_| PluginError::InitFailed("plugin bridge reply dropped".to_owned()))??;
        self.output.fill([0.0; 2]);
        self.next_frame = 0;
        self.first_valid_reply = 0;
        Ok(generation)
    }

    fn revoke_idle_save(&self) {
        if self.shared.idle_save.load(Ordering::Acquire) {
            self.shared.controls.fetch_add(2, Ordering::AcqRel);
            self.shared.idle_save.store(false, Ordering::Release);
        }
    }

    fn reject_packet(
        &mut self,
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        self.revoke_idle_save();
        self.shared.count_dropped(events.len(), mods.len());
        // Never scan an unbounded tail on the RT thread: a release may be its last event.
        if events.len() <= BRIDGE_MAX_EVENTS
            && events
                .iter()
                .all(|e| matches!(e.kind, EventKind::ParamValue { .. }))
        {
            return Ok(());
        }
        for channel in audio_out.iter_mut().take(2) {
            let frames = channel.len().min(self.shared.max_frames);
            channel[..frames].fill(0.0);
        }
        self.first_valid_reply = self.next_frame + self.shared.max_frames as u64;
        self.shared.release_pending.store(true, Ordering::Release);
        self.bridge_thread.unpark();
        Err(PluginError::ProcessFailed(String::new()))
    }

    fn collect_replies(&mut self, generation: WorkerGeneration) {
        let capacity = self.output.len() as u64;
        // A request ends at or before next_frame. Its reply fits in the next max_frames
        // slots, even if a callback only consumes part of it.
        for _ in 0..BRIDGE_RING_CAP {
            if !self.shared.rep_ring.try_pop(|rep| {
                let due = rep.start_frame + self.shared.max_frames as u64;
                let late = self.next_frame.saturating_sub(due);
                if rep.generation != generation
                    || due < self.first_valid_reply
                    || late >= u64::from(rep.frames)
                {
                    self.shared
                        .stale_replies_dropped
                        .fetch_add(1, Ordering::Relaxed);
                    return;
                }
                for i in late as usize..rep.frames as usize {
                    let slot = ((due + i as u64) % capacity) as usize;
                    self.output[slot] = [rep.samples[2 * i], rep.samples[2 * i + 1]];
                }
            }) {
                break;
            }
        }
    }

    fn render(&mut self, audio_in: &[&[f32]], audio_out: &mut [&mut [f32]], frames: usize) {
        let delay = self.latency_frames() as usize;
        let capacity = self.output.len();
        let clean =
            self.shared.bypass_policy == BypassOnFaultPolicy::CleanBypass && delay <= capacity;
        let mute = self.first_valid_reply.saturating_sub(self.next_frame) as usize;
        for frame in 0..frames {
            let slot = ((self.next_frame + frame as u64) % capacity as u64) as usize;
            let mut sample = std::mem::take(&mut self.output[slot]);
            if frame < mute {
                sample = [0.0; 2];
            }
            for (channel, value) in audio_out.iter_mut().zip(sample) {
                if let Some(out) = channel.get_mut(frame) {
                    *out = value;
                }
            }
            // Seed the aligned dry path before the worker can replace it with a wet reply.
            if clean {
                let left = audio_in
                    .first()
                    .and_then(|ch| ch.get(frame))
                    .copied()
                    .filter(|s| s.is_finite())
                    .unwrap_or(0.0);
                let right = audio_in
                    .get(1)
                    .and_then(|ch| ch.get(frame))
                    .copied()
                    .filter(|s| s.is_finite())
                    .unwrap_or(left);
                self.output[(slot + delay) % capacity] = [left, right];
            }
        }
        self.next_frame += frames as u64;
    }
}

impl Drop for WorkerBridgeInstance {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.bridge_thread.unpark();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl PluginInstance for WorkerBridgeInstance {
    fn latency_frames(&self) -> u32 {
        self.shared
            .latency_samples
            .load(Ordering::Acquire)
            .saturating_add(self.shared.max_frames as u32)
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        let fault = self.shared.fault_kind.load(Ordering::Acquire);
        if fault != FAULT_NONE {
            let generation = WorkerGeneration(self.shared.fault_generation.load(Ordering::Acquire));
            return Err(match fault {
                FAULT_TIMEOUT => PluginError::WorkerTimedOut { generation },
                FAULT_CRASHED => PluginError::WorkerCrashed {
                    generation,
                    reason: String::new(),
                },
                _ => PluginError::ProcessFailed(String::new()),
            });
        }

        let frames = audio_out
            .first()
            .map(|ch| ch.len())
            .or_else(|| audio_in.first().map(|ch| ch.len()))
            .unwrap_or(0);
        if frames == 0 {
            return self.reject_packet(audio_out, events, param_mods);
        }
        if frames > self.shared.max_frames {
            self.reject_packet(audio_out, events, param_mods)?;
            return Err(PluginError::InvalidBufferLayout(String::new()));
        }

        let active_gen = self.generation();
        let start_frame = self.next_frame;
        self.collect_replies(active_gen);
        self.render(audio_in, audio_out, frames);

        if self.shared.release_pending.load(Ordering::Acquire)
            || events.len() > BRIDGE_MAX_EVENTS
            || events.iter().any(|e| {
                e.sample_offset as usize >= frames
                    && !matches!(e.kind, EventKind::ParamValue { .. })
            })
        {
            return self.reject_packet(audio_out, events, param_mods);
        }
        // RT: keep the reply clock running, but leave the four request slots free for a live wake-up.
        if self.shared.idle_save.load(Ordering::Acquire) {
            if events.is_empty()
                && param_mods.is_empty()
                && audio_in
                    .iter()
                    .take(2)
                    .all(|ch| ch.iter().take(frames).all(|&s| s == 0.0))
                && audio_out
                    .iter()
                    .take(2)
                    .all(|ch| ch.iter().take(frames).all(|&s| s == 0.0))
            {
                return Ok(());
            }
            self.revoke_idle_save();
        }
        let pushed = self.shared.req_ring.try_push(|req| {
            req.generation = active_gen;
            req.start_frame = start_frame;
            req.frames = frames as u32;
            for frame in 0..frames {
                req.samples[frame * 2] = audio_in
                    .first()
                    .and_then(|ch| ch.get(frame).copied())
                    .unwrap_or(0.0);
                req.samples[frame * 2 + 1] = audio_in
                    .get(1)
                    .or_else(|| audio_in.first())
                    .and_then(|ch| ch.get(frame).copied())
                    .unwrap_or(0.0);
            }
            req.events[..events.len()].copy_from_slice(events);
            req.event_count = events.len() as u32;

            let mod_count = param_mods.len().min(BRIDGE_MAX_PARAM_MODS);
            req.param_mods[..mod_count].copy_from_slice(&param_mods[..mod_count]);
            req.param_mod_count = mod_count as u32;
            if param_mods.len() > mod_count {
                self.shared
                    .dropped_param_mods
                    .fetch_add((param_mods.len() - mod_count) as u64, Ordering::Relaxed);
            }
        });
        if !pushed {
            return self.reject_packet(audio_out, events, param_mods);
        }
        self.bridge_thread.unpark();
        Ok(())
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        let generation = self.generation();
        let (tx, rx) = mpsc::channel();
        self.control_tx
            .send(BridgeControlReq::SaveState {
                generation,
                reply: tx,
            })
            .map_err(|_| PluginError::StateSaveFailed("plugin bridge thread stopped".to_owned()))?;
        self.bridge_thread.unpark();
        rx.recv()
            .map_err(|_| PluginError::StateSaveFailed("plugin bridge reply dropped".to_owned()))?
    }

    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        let generation = self.generation();
        let (tx, rx) = mpsc::channel();
        self.control_tx
            .send(BridgeControlReq::LoadState {
                generation,
                bytes: bytes.to_vec(),
                reply: tx,
            })
            .map_err(|_| PluginError::StateLoadFailed("plugin bridge thread stopped".to_owned()))?;
        self.bridge_thread.unpark();
        rx.recv()
            .map_err(|_| PluginError::StateLoadFailed("plugin bridge reply dropped".to_owned()))?
    }

    fn open_editor(&mut self, _parent: RawWindowHandle, _scale: f32) -> Result<(), PluginError> {
        Err(PluginError::Unsupported(
            "out-of-process editor embedding is not configured on this bridge".to_owned(),
        ))
    }

    fn close_editor(&mut self) {}
}

#[cfg(test)]
mod tests {
    use std::ffi::{c_char, c_void, CStr};
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use crate::clap::abi::{
        ClapEventHeader, ClapEventMidi, ClapEventNote, ClapEventParamMod, ClapEventParamValue,
        ClapHost, ClapPlugin, ClapPluginDescriptor, ClapPluginEntry, ClapPluginFactory,
        ClapProcess, ClapProcessStatus, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI,
        CLAP_EVENT_NOTE_OFF, CLAP_EVENT_NOTE_ON, CLAP_EVENT_PARAM_MOD, CLAP_EVENT_PARAM_VALUE,
        CLAP_PLUGIN_FACTORY_ID, CLAP_PROCESS_CONTINUE, CLAP_VERSION,
    };
    use crate::clap::loader::{ClapLibrary, ClapPluginInstance};
    use crate::types::{Event, EventKind, ParamModEvent, PluginInstance, WorkerGeneration};
    use crate::worker::BypassOnFaultPolicy;

    use super::{decode_midi_channel_message, DecodedMidiMessage, WorkerBridgeInstance};

    static BRIDGE_NOTE_ON_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BRIDGE_NOTE_OFF_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BRIDGE_MIDI_CC_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BRIDGE_MIDI_PB_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BRIDGE_MIDI_AT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BRIDGE_PARAM_MOD_COUNT: AtomicUsize = AtomicUsize::new(0);
    static BRIDGE_LAST_MOD_BITS: AtomicU64 = AtomicU64::new(0);
    static BRIDGE_LAST_GAIN_BITS: AtomicU64 = AtomicU64::new(0x3FF0_0000_0000_0000); // 1.0_f64

    static TEST_ID: &[u8] = b"com.purloom.bridge.test.clap\0";
    static TEST_NAME: &[u8] = b"BridgeTestCLAP\0";
    static TEST_VENDOR: &[u8] = b"Purloom\0";
    static TEST_VERSION: &[u8] = b"1.2.0\0";

    struct SyncStatic<T>(T);

    // SAFETY: Test vtables hold immutable function pointers and static NUL-terminated byte literals.
    unsafe impl<T> Sync for SyncStatic<T> {}

    static TEST_DESC: SyncStatic<ClapPluginDescriptor> = SyncStatic(ClapPluginDescriptor {
        clap_version: CLAP_VERSION,
        id: TEST_ID.as_ptr().cast::<c_char>(),
        name: TEST_NAME.as_ptr().cast::<c_char>(),
        vendor: TEST_VENDOR.as_ptr().cast::<c_char>(),
        url: std::ptr::null(),
        manual_url: std::ptr::null(),
        support_url: std::ptr::null(),
        version: TEST_VERSION.as_ptr().cast::<c_char>(),
        description: std::ptr::null(),
        features: std::ptr::null(),
    });

    unsafe extern "C" fn test_entry_init(_path: *const c_char) -> bool {
        true
    }

    unsafe extern "C" fn test_entry_deinit() {}

    unsafe extern "C" fn test_get_factory(factory_id: *const c_char) -> *const c_void {
        if factory_id.is_null() {
            return std::ptr::null();
        }
        // SAFETY: `factory_id` is NUL-terminated.
        let req = unsafe { CStr::from_ptr(factory_id) }.to_bytes_with_nul();
        if req == CLAP_PLUGIN_FACTORY_ID {
            (&raw const TEST_FACTORY).cast::<c_void>()
        } else {
            std::ptr::null()
        }
    }

    unsafe extern "C" fn test_factory_count(_factory: *const ClapPluginFactory) -> u32 {
        1
    }

    unsafe extern "C" fn test_factory_desc(
        _factory: *const ClapPluginFactory,
        index: u32,
    ) -> *const ClapPluginDescriptor {
        if index == 0 {
            &raw const TEST_DESC.0
        } else {
            std::ptr::null()
        }
    }

    unsafe extern "C" fn test_factory_create(
        _factory: *const ClapPluginFactory,
        _host: *const ClapHost,
        plugin_id: *const c_char,
    ) -> *const ClapPlugin {
        if plugin_id.is_null() {
            return std::ptr::null();
        }
        // SAFETY: `plugin_id` is NUL-terminated.
        let req = unsafe { CStr::from_ptr(plugin_id) }.to_bytes_with_nul();
        if req == TEST_ID {
            &raw const TEST_PLUGIN.0
        } else {
            std::ptr::null()
        }
    }

    unsafe extern "C" fn test_plugin_init(_plugin: *const ClapPlugin) -> bool {
        true
    }

    unsafe extern "C" fn test_plugin_destroy(_plugin: *const ClapPlugin) {}

    unsafe extern "C" fn test_plugin_activate(
        _plugin: *const ClapPlugin,
        _rate: f64,
        _min: u32,
        _max: u32,
    ) -> bool {
        true
    }

    unsafe extern "C" fn test_plugin_deactivate(_plugin: *const ClapPlugin) {}

    unsafe extern "C" fn test_plugin_start_processing(_plugin: *const ClapPlugin) -> bool {
        true
    }

    unsafe extern "C" fn test_plugin_stop_processing(_plugin: *const ClapPlugin) {}

    unsafe extern "C" fn test_plugin_process(
        _plugin: *const ClapPlugin,
        process: *const ClapProcess,
    ) -> ClapProcessStatus {
        // SAFETY: `process` is provided by `ClapPluginInstance::process`.
        let proc_ref = unsafe { &*process };
        if !proc_ref.in_events.is_null() {
            // SAFETY: `in_events` points to `ClapInputEvents`.
            let list = unsafe { &*proc_ref.in_events };
            if let (Some(size_fn), Some(get_fn)) = (list.size, list.get) {
                // SAFETY: Calling `ClapInputEvents::size` and `get`.
                let count = unsafe { size_fn(proc_ref.in_events) };
                for idx in 0..count {
                    // SAFETY: `idx < count`.
                    let hdr = unsafe { get_fn(proc_ref.in_events, idx) };
                    if hdr.is_null() {
                        continue;
                    }
                    // SAFETY: `hdr` points to `ClapEventHeader`.
                    let h: ClapEventHeader = unsafe { *hdr };
                    if h.space_id != CLAP_CORE_EVENT_SPACE_ID {
                        continue;
                    }
                    match h.r#type {
                        CLAP_EVENT_NOTE_ON => {
                            // SAFETY: `CLAP_EVENT_NOTE_ON` header precedes `ClapEventNote`.
                            let _note = unsafe { *(hdr.cast::<ClapEventNote>()) };
                            BRIDGE_NOTE_ON_COUNT.fetch_add(1, Ordering::AcqRel);
                        }
                        CLAP_EVENT_NOTE_OFF => {
                            BRIDGE_NOTE_OFF_COUNT.fetch_add(1, Ordering::AcqRel);
                        }
                        CLAP_EVENT_PARAM_VALUE => {
                            // SAFETY: `CLAP_EVENT_PARAM_VALUE` header precedes `ClapEventParamValue`.
                            let pv = unsafe { *(hdr.cast::<ClapEventParamValue>()) };
                            BRIDGE_LAST_GAIN_BITS.store(pv.value.to_bits(), Ordering::Release);
                        }
                        CLAP_EVENT_PARAM_MOD => {
                            // SAFETY: `CLAP_EVENT_PARAM_MOD` header precedes `ClapEventParamMod`.
                            let pm = unsafe { *(hdr.cast::<ClapEventParamMod>()) };
                            BRIDGE_PARAM_MOD_COUNT.fetch_add(1, Ordering::AcqRel);
                            BRIDGE_LAST_MOD_BITS.store(pm.amount.to_bits(), Ordering::Release);
                        }
                        CLAP_EVENT_MIDI => {
                            // SAFETY: `CLAP_EVENT_MIDI` header precedes `ClapEventMidi`.
                            let midi = unsafe { *(hdr.cast::<ClapEventMidi>()) };
                            match decode_midi_channel_message(midi.data) {
                                Some(DecodedMidiMessage::ControlChange { .. }) => {
                                    BRIDGE_MIDI_CC_COUNT.fetch_add(1, Ordering::AcqRel);
                                }
                                Some(DecodedMidiMessage::PitchBend { .. }) => {
                                    BRIDGE_MIDI_PB_COUNT.fetch_add(1, Ordering::AcqRel);
                                }
                                Some(
                                    DecodedMidiMessage::ChannelAftertouch { .. }
                                    | DecodedMidiMessage::PolyAftertouch { .. },
                                ) => {
                                    BRIDGE_MIDI_AT_COUNT.fetch_add(1, Ordering::AcqRel);
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        let base_gain = f64::from_bits(BRIDGE_LAST_GAIN_BITS.load(Ordering::Acquire));
        let mod_amt = f64::from_bits(BRIDGE_LAST_MOD_BITS.load(Ordering::Acquire));
        let total_gain = (base_gain + mod_amt) as f32;
        if proc_ref.audio_inputs_count > 0 && proc_ref.audio_outputs_count > 0 {
            // SAFETY: Host provided valid audio input/output buffers for `frames_count`.
            let in_buf = unsafe { &*proc_ref.audio_inputs };
            // SAFETY: Host provided valid audio output buffer.
            let out_buf = unsafe { &*proc_ref.audio_outputs };
            let chans = in_buf.channel_count.min(out_buf.channel_count) as usize;
            let frames = proc_ref.frames_count as usize;
            for ch in 0..chans {
                // SAFETY: Channel pointer arrays have length >= `chans`.
                let src = unsafe { std::slice::from_raw_parts(*in_buf.data32.add(ch), frames) };
                // SAFETY: Channel pointer arrays have length >= `chans`.
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(*out_buf.data32.add(ch), frames) };
                for (d, s) in dst.iter_mut().zip(src.iter()) {
                    *d = *s * total_gain;
                }
            }
        }
        CLAP_PROCESS_CONTINUE
    }

    unsafe extern "C" fn test_plugin_get_extension(
        _plugin: *const ClapPlugin,
        _id: *const c_char,
    ) -> *const c_void {
        std::ptr::null()
    }

    static TEST_PLUGIN: SyncStatic<ClapPlugin> = SyncStatic(ClapPlugin {
        desc: &raw const TEST_DESC.0,
        plugin_data: std::ptr::null_mut(),
        init: Some(test_plugin_init),
        destroy: Some(test_plugin_destroy),
        activate: Some(test_plugin_activate),
        deactivate: Some(test_plugin_deactivate),
        start_processing: Some(test_plugin_start_processing),
        stop_processing: Some(test_plugin_stop_processing),
        reset: None,
        process: Some(test_plugin_process),
        get_extension: Some(test_plugin_get_extension),
        on_main_thread: None,
    });
    static TEST_FACTORY: ClapPluginFactory = ClapPluginFactory {
        get_plugin_count: Some(test_factory_count),
        get_plugin_descriptor: Some(test_factory_desc),
        create_plugin: Some(test_factory_create),
    };
    static TEST_ENTRY: ClapPluginEntry = ClapPluginEntry {
        clap_version: CLAP_VERSION,
        init: Some(test_entry_init),
        deinit: Some(test_entry_deinit),
        get_factory: Some(test_get_factory),
    };

    #[test]
    fn midi_channel_voice_decoder_handles_note_cc_pitchbend_aftertouch() {
        assert_eq!(
            decode_midi_channel_message([0x92, 60, 100]),
            Some(DecodedMidiMessage::NoteOn {
                channel: 2,
                key: 60,
                velocity: 100,
            })
        );
        assert_eq!(
            decode_midi_channel_message([0x92, 60, 0]),
            Some(DecodedMidiMessage::NoteOff {
                channel: 2,
                key: 60,
                velocity: 0,
            })
        );
        assert_eq!(
            decode_midi_channel_message([0x81, 64, 40]),
            Some(DecodedMidiMessage::NoteOff {
                channel: 1,
                key: 64,
                velocity: 40,
            })
        );
        assert_eq!(
            decode_midi_channel_message([0xB0, 74, 96]),
            Some(DecodedMidiMessage::ControlChange {
                channel: 0,
                controller: 74,
                value: 96,
            })
        );
        assert_eq!(
            decode_midi_channel_message([0xE0, 0x00, 0x40]),
            Some(DecodedMidiMessage::PitchBend {
                channel: 0,
                value_14bit: 8192,
            })
        );
        assert_eq!(
            decode_midi_channel_message([0xD3, 72, 0]),
            Some(DecodedMidiMessage::ChannelAftertouch {
                channel: 3,
                pressure: 72,
            })
        );
        assert_eq!(
            decode_midi_channel_message([0xA4, 60, 88]),
            Some(DecodedMidiMessage::PolyAftertouch {
                channel: 4,
                key: 60,
                pressure: 88,
            })
        );
        assert_eq!(decode_midi_channel_message([0xF8, 0, 0]), None);
    }

    #[test]
    fn bridge_discards_expired_frames_but_keeps_the_on_time_suffix() {
        use crate::{make_mock_descriptor, MockPluginBackend, PluginFormat, PluginHostBackend};

        let mut backend = MockPluginBackend::new();
        let desc = make_mock_descriptor(1, "late.reply", PluginFormat::Clap, 0);
        backend.register_plugin(desc.clone(), 1.0);
        let instance = backend.instantiate(&desc, 48_000, 8).unwrap();
        let generation = WorkerGeneration::INITIAL;
        let mut bridge = WorkerBridgeInstance::from_instance(
            instance,
            generation,
            8,
            BypassOnFaultPolicy::CleanBypass,
        )
        .unwrap();
        bridge.next_frame = 20;
        for (start_frame, frames) in [(0, 8), (8, 8), (16, 4)] {
            assert!(bridge.shared.rep_ring.try_push(|rep| {
                rep.generation = generation;
                rep.start_frame = start_frame;
                rep.frames = frames;
                for i in 0..frames as usize {
                    rep.samples[2 * i] = (start_frame + i as u64) as f32;
                }
            }));
        }
        let mut out = [0.0; 8];
        bridge
            .process(&[&[0.75; 8]], &mut [&mut out], &[], &[])
            .unwrap();
        assert_eq!(out, [12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0, 19.0]);
        assert_eq!(bridge.stale_replies_dropped(), 1);
        bridge.respawn().unwrap();
        bridge
            .process(&[&[0.5; 8]], &mut [&mut out], &[], &[])
            .unwrap();
        assert_eq!(out, [0.0; 8]);
    }

    #[test]
    fn worker_bridge_forwards_clap_midi_and_param_mods_with_generation_fencing() {
        BRIDGE_NOTE_ON_COUNT.store(0, Ordering::Release);
        BRIDGE_NOTE_OFF_COUNT.store(0, Ordering::Release);
        BRIDGE_MIDI_CC_COUNT.store(0, Ordering::Release);
        BRIDGE_MIDI_PB_COUNT.store(0, Ordering::Release);
        BRIDGE_MIDI_AT_COUNT.store(0, Ordering::Release);
        BRIDGE_PARAM_MOD_COUNT.store(0, Ordering::Release);
        BRIDGE_LAST_MOD_BITS.store(0.0_f64.to_bits(), Ordering::Release);
        BRIDGE_LAST_GAIN_BITS.store(0.5_f64.to_bits(), Ordering::Release);

        let lib = Arc::new(
            ClapLibrary::from_in_memory_entry(&raw const TEST_ENTRY, Path::new("bridge.clap"))
                .expect("entry init"),
        );
        let descs = lib.descriptors(Path::new("bridge.clap")).expect("descs");
        let inst =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 64)
                .expect("instantiate clap");

        let mut bridge = WorkerBridgeInstance::from_instance(
            Box::new(inst),
            WorkerGeneration(3),
            64,
            BypassOnFaultPolicy::CleanBypass,
        )
        .expect("spawn bridge");
        assert_eq!(bridge.generation(), WorkerGeneration(3));

        // Inject a stale reply into `rep_ring` and verify `process()` fences it out.
        let pushed_stale_rep = bridge.shared.rep_ring.try_push(|rep| {
            rep.generation = WorkerGeneration(2);
            rep.frames = 8;
            rep.samples[..16].fill(99.0);
        });
        assert!(pushed_stale_rep);

        let events = [
            Event {
                sample_offset: 0,
                flags: 0,
                kind: EventKind::NoteOn {
                    channel: 0,
                    key: 60,
                    note_id: 1,
                    velocity: 0.9,
                },
            },
            Event {
                sample_offset: 1,
                flags: 0,
                kind: EventKind::Midi {
                    port_index: 0,
                    data: [0xB0, 1, 100],
                },
            },
            Event {
                sample_offset: 2,
                flags: 0,
                kind: EventKind::Midi {
                    port_index: 0,
                    data: [0xE0, 0x00, 0x60],
                },
            },
            Event {
                sample_offset: 3,
                flags: 0,
                kind: EventKind::Midi {
                    port_index: 0,
                    data: [0xD0, 64, 0],
                },
            },
            Event {
                sample_offset: 4,
                flags: 0,
                kind: EventKind::Midi {
                    port_index: 0,
                    data: [0xA0, 60, 80],
                },
            },
            Event {
                sample_offset: 5,
                flags: 0,
                kind: EventKind::NoteOff {
                    channel: 0,
                    key: 60,
                    note_id: 1,
                    velocity: 0.0,
                },
            },
            Event {
                sample_offset: 0,
                flags: 0,
                kind: EventKind::ParamValue {
                    param_id: 0,
                    cookie: 0,
                    note_id: -1,
                    port_index: 0,
                    channel: 0,
                    key: 0,
                    value: 0.5,
                },
            },
        ];
        let param_mods = [ParamModEvent {
            sample_offset: 0,
            param_id: 0,
            cookie: 0,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            amount: 0.25,
        }];

        let in_l = [1.0_f32; 8];
        let in_r = [0.5_f32; 8];
        let mut out_l = [0.0_f32; 8];
        let mut out_r = [0.0_f32; 8];

        bridge
            .process(
                &[&in_l, &in_r],
                &mut [&mut out_l, &mut out_r],
                &events,
                &param_mods,
            )
            .expect("bridge process 0");
        assert_eq!(bridge.stale_replies_dropped(), 1);
        assert_eq!(out_l, [0.0; 8]);
        assert_eq!(out_r, [0.0; 8]);

        // Wait for bridge thread to deliver gen-3 processed block (0.5 + 0.25 = 0.75 gain).
        let mut saw_modulated = false;
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(2));
            bridge
                .process(&[&in_l, &in_r], &mut [&mut out_l, &mut out_r], &[], &[])
                .expect("bridge process poll");
            if (out_l[0] - 0.75).abs() < 1e-5 && (out_r[0] - 0.375).abs() < 1e-5 {
                saw_modulated = true;
                break;
            }
        }
        assert!(saw_modulated, "expected modulated CLAP output via bridge");
        assert_eq!(BRIDGE_NOTE_ON_COUNT.load(Ordering::Acquire), 1);
        assert_eq!(BRIDGE_NOTE_OFF_COUNT.load(Ordering::Acquire), 1);
        assert_eq!(BRIDGE_MIDI_CC_COUNT.load(Ordering::Acquire), 1);
        assert_eq!(BRIDGE_MIDI_PB_COUNT.load(Ordering::Acquire), 1);
        assert_eq!(BRIDGE_MIDI_AT_COUNT.load(Ordering::Acquire), 2);
        assert_eq!(BRIDGE_PARAM_MOD_COUNT.load(Ordering::Acquire), 1);
        assert_eq!(bridge.midi_events_processed(), 6);
        assert_eq!(bridge.param_mods_processed(), 1);
        assert_eq!(bridge.dropped_events(), 0);
        assert_eq!(bridge.dropped_param_mods(), 0);

        // Inject a stale gen-1 request into `req_ring` and verify worker thread drops it.
        let pushed_stale_req = bridge.shared.req_ring.try_push(|req| {
            req.generation = WorkerGeneration(1);
            req.frames = 8;
        });
        assert!(pushed_stale_req);
        bridge.bridge_thread.unpark();
        for _ in 0..30 {
            if bridge.stale_requests_dropped() >= 1 {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(bridge.stale_requests_dropped(), 1);

        let next_gen = bridge.respawn().expect("bridge respawn");
        assert_eq!(next_gen, WorkerGeneration(4));
        assert_eq!(bridge.generation(), WorkerGeneration(4));
    }
}

#[cfg(test)]
mod midi_backlog {
    use super::*;

    const ON: Event = Event {
        kind: EventKind::NoteOn {
            channel: 0,
            key: 60,
            note_id: 7,
            velocity: 1.0,
        },
        ..EMPTY_EVENT
    };
    const OFF: Event = Event {
        kind: EventKind::NoteOff {
            channel: 0,
            key: 60,
            note_id: 7,
            velocity: 0.0,
        },
        ..EMPTY_EVENT
    };

    struct HeldNote {
        entered: Option<Sender<()>>,
        released: Receiver<()>,
        sounding: bool,
        attacks: u8,
    }

    impl PluginInstance for HeldNote {
        fn latency_frames(&self) -> u32 {
            0
        }

        fn process(
            &mut self,
            _: &[&[f32]],
            out: &mut [&mut [f32]],
            events: &[Event],
            _: &[ParamModEvent],
        ) -> Result<(), PluginError> {
            for event in events {
                match event.kind {
                    EventKind::NoteOn { .. } => {
                        self.attacks += 1;
                        self.sounding = true;
                    }
                    EventKind::NoteOff { .. } | EventKind::AllNotesOff | EventKind::AllSoundOff => {
                        self.sounding = false;
                    }
                    _ => {}
                }
            }
            if let Some(entered) = self.entered.take() {
                entered.send(()).unwrap();
                self.released.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            for channel in out {
                channel.fill(if self.sounding { 1.0 } else { 0.0 });
            }
            Ok(())
        }

        fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
            Ok(vec![u8::from(self.sounding), self.attacks])
        }

        fn load_opaque_state(&mut self, _: &[u8]) -> Result<(), PluginError> {
            unreachable!()
        }
        fn open_editor(&mut self, _: RawWindowHandle, _: f32) -> Result<(), PluginError> {
            unreachable!()
        }
        fn close_editor(&mut self) {}
    }

    fn held_bridge() -> (WorkerBridgeInstance, Sender<()>) {
        let (entered, started) = mpsc::channel();
        let (resume, released) = mpsc::channel();
        let synth = HeldNote {
            entered: Some(entered),
            released,
            sounding: false,
            attacks: 0,
        };
        let mut bridge = WorkerBridgeInstance::from_instance(
            Box::new(synth),
            WorkerGeneration::INITIAL,
            16,
            BypassOnFaultPolicy::Silence,
        )
        .unwrap();
        bridge.process(&[], &mut [&mut [0.0]], &[ON], &[]).unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        (bridge, resume)
    }

    fn check_rejected(mut bridge: WorkerBridgeInstance, resume: Sender<()>, events: &[Event]) {
        let result = bridge.process(&[], &mut [&mut [0.0]], events, &[]);
        resume.send(()).unwrap();
        let state = bridge.save_opaque_state().unwrap();
        assert!(
            result.is_err(),
            "lost MIDI reported as success, held note + attacks: {state:?}"
        );
        assert_eq!(state, [0, 1], "still sounding or accepted a partial batch");
        assert_eq!(bridge.dropped_events(), events.len() as u64);

        let mut out = [0.0; 16];
        bridge.process(&[], &mut [&mut out], &[ON], &[]).unwrap();
        assert_eq!(out, [0.0; 16], "queued audio leaked after the panic");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while bridge.save_opaque_state().unwrap() != [1, 2] {
            assert!(
                std::time::Instant::now() < deadline,
                "new note was not accepted"
            );
            thread::yield_now();
        }
        bridge.process(&[], &mut [&mut out], &[OFF], &[]).unwrap();
        assert_eq!(out, [1.0; 16], "next note did not play after recovery");
    }

    #[test]
    fn full_queue_cannot_drop_release_and_leave_a_voice_sounding() {
        let (mut bridge, resume) = held_bridge();
        for _ in 0..=BRIDGE_RING_CAP {
            bridge.process(&[], &mut [&mut [0.0]], &[], &[]).unwrap();
        }
        check_rejected(bridge, resume, &[OFF]);
    }

    #[test]
    fn dropping_only_audio_keeps_the_held_voice_and_no_midi_fault() {
        let (mut bridge, resume) = held_bridge();
        for _ in 0..=BRIDGE_RING_CAP {
            bridge.process(&[], &mut [&mut [0.0]], &[], &[]).unwrap();
        }
        resume.send(()).unwrap();
        assert_eq!(bridge.save_opaque_state().unwrap(), [1, 1]);
        assert_eq!(bridge.dropped_events(), 0);
    }

    #[test]
    fn out_of_block_raw_release_also_clears_the_active_instrument() {
        let (bridge, resume) = held_bridge();
        let late = Event {
            sample_offset: 1,
            kind: EventKind::Midi {
                port_index: 0,
                data: [0x8f, 60, 0],
            },
            ..EMPTY_EVENT
        };
        check_rejected(bridge, resume, &[late]);
    }

    #[test]
    fn oversized_batch_cannot_accept_attacks_and_drop_the_final_panic() {
        let (bridge, resume) = held_bridge();
        let mut events = [ON; BRIDGE_MAX_EVENTS + 1];
        events[BRIDGE_MAX_EVENTS].kind = EventKind::AllSoundOff;
        check_rejected(bridge, resume, &events);
    }
}

#[cfg(test)]
mod n3a_state_reader {
    use super::*;
    use std::time::Instant;

    const WAIT: Duration = Duration::from_secs(5);

    #[derive(PartialEq)]
    enum Hold {
        Process,
        Save,
        Load,
        Refuse,
        Tail,
    }

    struct Probe {
        hold: Hold,
        entered: Option<Sender<()>>,
        resume: Receiver<()>,
        saves: Arc<AtomicUsize>,
        value: u8,
    }

    impl Probe {
        fn pause(&mut self, op: Hold) {
            if self.hold == op {
                if let Some(entered) = self.entered.take() {
                    entered.send(()).unwrap();
                    self.resume.recv_timeout(WAIT).unwrap();
                }
            }
        }
    }

    impl PluginInstance for Probe {
        fn latency_frames(&self) -> u32 {
            0
        }
        fn process(
            &mut self,
            _: &[&[f32]],
            out: &mut [&mut [f32]],
            _: &[Event],
            _: &[ParamModEvent],
        ) -> Result<(), PluginError> {
            self.pause(Hold::Process);
            if self.hold == Hold::Tail && self.value == 55 {
                out[0][0] = 0.00001;
            }
            self.value += 1;
            Ok(())
        }
        fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
            self.saves.fetch_add(1, Ordering::Relaxed);
            if self.hold == Hold::Refuse {
                return Err(PluginError::StateSaveFailed(
                    WorkerStateReader::AUDIO_PENDING.into(),
                ));
            }
            self.pause(Hold::Save);
            Ok(vec![self.value])
        }
        fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
            self.pause(Hold::Load);
            self.value = bytes[0];
            Ok(())
        }
        fn open_editor(&mut self, _: RawWindowHandle, _: f32) -> Result<(), PluginError> {
            unreachable!()
        }
        fn close_editor(&mut self) {}
    }

    struct Gate {
        entered: Receiver<()>,
        resume: Sender<()>,
        saves: Arc<AtomicUsize>,
    }

    fn paused(hold: Hold) -> (WorkerBridgeInstance, Gate) {
        paused_with_frames(hold, 16)
    }

    fn paused_with_frames(hold: Hold, frames: u32) -> (WorkerBridgeInstance, Gate) {
        let (entered, started) = mpsc::channel();
        let (resume, released) = mpsc::channel();
        let saves = Arc::new(AtomicUsize::new(0));
        let instance = Probe {
            hold,
            entered: Some(entered),
            resume: released,
            saves: saves.clone(),
            value: 0,
        };
        let bridge = WorkerBridgeInstance::from_instance(
            Box::new(instance),
            WorkerGeneration(4),
            frames,
            BypassOnFaultPolicy::Silence,
        )
        .unwrap();
        (
            bridge,
            Gate {
                entered: started,
                resume,
                saves,
            },
        )
    }

    fn settled(reader: &crate::WorkerStateReader) -> Vec<u8> {
        let deadline = Instant::now() + WAIT;
        loop {
            match reader.snapshot(WAIT) {
                Err(PluginError::StateSaveFailed(_)) if Instant::now() < deadline => {
                    thread::yield_now()
                }
                result => return result.unwrap(),
            }
        }
    }

    #[test]
    fn plugin_refusal_never_looks_like_retryable_queued_audio() {
        let (bridge, gate) = paused(Hold::Refuse);
        let err = bridge.state_reader().snapshot(WAIT).unwrap_err();
        assert!(matches!(err, PluginError::StateSaveFailed(_)));
        assert!(!WorkerStateReader::is_busy(&err));
        assert_eq!(gate.saves.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn neither_popped_nor_queued_audio_can_appear_idle() {
        let (mut bridge, gate) = paused(Hold::Process);
        let reader = bridge.state_reader();
        bridge.process(&[], &mut [&mut [0.0]], &[], &[]).unwrap();
        gate.entered.recv_timeout(WAIT).unwrap();
        assert!(WorkerStateReader::is_busy(
            &reader.snapshot(WAIT).unwrap_err()
        ));
        bridge.process(&[], &mut [&mut [0.0]], &[], &[]).unwrap();
        assert!(WorkerStateReader::is_busy(
            &reader.snapshot(WAIT).unwrap_err()
        ));
        gate.resume.send(()).unwrap();
        assert_eq!(settled(&reader), [2]);
        assert_eq!(gate.saves.load(Ordering::Relaxed), 1);
    }

    fn quiet_host() -> (WorkerBridgeInstance, Gate) {
        warm_host(Hold::Save)
    }

    fn warm_host(hold: Hold) -> (WorkerBridgeInstance, Gate) {
        let (mut bridge, gate) = paused_with_frames(hold, 1024);
        let deadline = Instant::now() + WAIT;
        for _ in 0..56 {
            bridge
                .process(&[&[0.0; 1024]], &mut [&mut [0.0; 1024]], &[], &[])
                .unwrap();
            let submitted = bridge.shared.req_ring.head.load(Ordering::Acquire);
            while bridge.shared.processed.load(Ordering::Acquire) != submitted {
                assert!(Instant::now() < deadline, "silent warm-up stalled");
                thread::yield_now();
            }
        }
        (bridge, gate)
    }

    #[test]
    fn n3p_requires_a_full_second_plus_latency_without_any_wet_tail() {
        let mut rest = RestHistory {
            silent: 48_000 + 1024 + 256 - 1,
            next_frame: 0,
            unchanged_since: None,
        };
        assert!(!rest.may_hold(48_000, 1024, 256).unwrap());
        rest.silent += 1;
        assert!(rest.may_hold(48_000, 1024, 256).unwrap());
        assert!(!rest.may_hold(u32::MAX, usize::MAX, u32::MAX).unwrap());
        let (bridge, gate) = warm_host(Hold::Tail);
        let err = bridge.state_reader().snapshot_at_rest(WAIT).unwrap_err();
        assert!(WorkerStateReader::is_busy(&err));
        assert_eq!(gate.saves.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn n3p_stopped_silent_callbacks_do_not_starve_a_slow_snapshot() {
        let (mut bridge, gate) = quiet_host();
        let reader = bridge.state_reader();
        let ticket = reader.clone();
        let request = thread::spawn(move || ticket.snapshot_at_rest(WAIT));
        gate.entered.recv_timeout(WAIT).unwrap();
        let start = bridge.next_frame;
        for _ in 0..32 {
            let mut out = [1.0; 64];
            bridge
                .process(&[&[0.0; 64]], &mut [&mut out], &[], &[])
                .unwrap();
            assert_eq!(out, [0.0; 64]);
        }
        gate.resume.send(()).unwrap();
        assert_eq!(request.join().unwrap().unwrap(), [56]);
        assert_eq!(bridge.next_frame, start + 32 * 64);
        assert_eq!(gate.saves.load(Ordering::Relaxed), 1);
        bridge
            .process(&[], &mut [&mut [0.0; 64]], &[], &[])
            .unwrap();
        assert_eq!(settled(&reader), [57]);
    }

    #[test]
    fn n3p_input_note_automation_modulation_or_delayed_output_revokes_rest() {
        for kind in ["input", "note", "automation", "mod", "delayed"] {
            let (mut bridge, gate) = quiet_host();
            let reader = bridge.state_reader();
            let ticket = reader.clone();
            let request = thread::spawn(move || ticket.snapshot_at_rest(WAIT));
            gate.entered.recv_timeout(WAIT).unwrap();
            for _ in 0..8 {
                bridge
                    .process(&[], &mut [&mut [0.0; 64]], &[], &[])
                    .unwrap();
            }
            let mut input = [0.0; 64];
            let mut out = [0.0; 64];
            let mut event = EMPTY_EVENT;
            if kind == "input" {
                input[63] = -0.001;
            }
            if kind == "delayed" {
                let at = (bridge.next_frame as usize + 47) % bridge.output.len();
                bridge.output[at][0] = 0.25;
            }
            if kind == "note" {
                event.kind = EventKind::NoteOn {
                    channel: 0,
                    key: 66,
                    note_id: -1,
                    velocity: 0.8,
                };
            }
            if kind == "automation" {
                event.kind = EventKind::ParamValue {
                    param_id: 7,
                    value: 0.25,
                    cookie: 0,
                    note_id: -1,
                    port_index: -1,
                    channel: -1,
                    key: -1,
                };
            }
            let events = if matches!(kind, "note" | "automation") {
                std::slice::from_ref(&event)
            } else {
                &[]
            };
            let mods = if kind == "mod" {
                std::slice::from_ref(&EMPTY_PARAM_MOD)
            } else {
                &[]
            };
            let processed = bridge.process(&[&input], &mut [&mut out], events, mods);
            gate.resume.send(()).unwrap();
            assert!(processed.is_ok(), "{kind}: {processed:?}");
            assert!(
                matches!(
                    request.join().unwrap(),
                    Err(PluginError::StateSaveFailed(_))
                ),
                "{kind}"
            );
            if kind == "delayed" {
                assert_eq!(out[47], 0.25);
            }
            assert_eq!(settled(&reader), [57], "{kind}");
            assert_eq!(bridge.dropped_events(), 0);
            assert_eq!(bridge.dropped_param_mods(), 0);
        }
    }

    #[test]
    fn racing_audio_never_waits_for_or_accepts_the_snapshot() {
        let (mut bridge, gate) = paused(Hold::Save);
        let reader = bridge.state_reader();
        let other = reader.clone();
        let request = thread::spawn(move || other.snapshot(WAIT));
        gate.entered.recv_timeout(WAIT).unwrap();
        bridge.process(&[], &mut [&mut [0.0]], &[], &[]).unwrap();
        gate.resume.send(()).unwrap();
        assert!(matches!(
            request.join().unwrap(),
            Err(ref err @ PluginError::StateSaveFailed(_)) if !WorkerStateReader::is_busy(err)
        ));
        assert_eq!(settled(&reader), [1]);
        assert_eq!(gate.saves.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn timeout_does_not_reopen_a_busy_reader_or_queue_another_save() {
        let (bridge, gate) = paused(Hold::Save);
        let reader = bridge.state_reader();
        let other = reader.clone();
        let first = thread::spawn(move || other.snapshot(Duration::from_millis(500)));
        gate.entered.recv_timeout(WAIT).unwrap();
        assert!(matches!(
            reader.snapshot(WAIT),
            Err(ref err @ PluginError::StateSaveFailed(_)) if !WorkerStateReader::is_busy(err)
        ));
        assert_eq!(
            first.join().unwrap(),
            Err(PluginError::WorkerTimedOut {
                generation: WorkerGeneration(4)
            })
        );
        assert!(matches!(
            bridge.state_reader().snapshot(WAIT),
            Err(PluginError::StateSaveFailed(_))
        ));
        gate.resume.send(()).unwrap();
        assert_eq!(settled(&reader), [0]);
        assert_eq!(gate.saves.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn restoration_and_respawn_fence_the_same_reader() {
        let (mut bridge, gate) = paused(Hold::Load);
        let reader = bridge.state_reader();
        assert_eq!(reader.generation(), WorkerGeneration(4));
        let owner = thread::spawn(move || {
            bridge.load_opaque_state(&[73]).unwrap();
            bridge
        });
        gate.entered.recv_timeout(WAIT).unwrap();
        assert!(matches!(
            reader.snapshot(WAIT),
            Err(ref err @ PluginError::StateSaveFailed(_)) if !WorkerStateReader::is_busy(err)
        ));
        gate.resume.send(()).unwrap();
        let mut bridge = owner.join().unwrap();
        assert_eq!(reader.snapshot(WAIT).unwrap(), [73]);
        let generation = bridge.respawn().unwrap();
        assert_eq!(
            reader.snapshot(WAIT),
            Err(PluginError::StaleGeneration {
                expected: generation,
                got: WorkerGeneration(4),
            })
        );
        let current = bridge.state_reader();
        assert_eq!(current.generation(), generation);
        drop(bridge);
        assert!(current.snapshot(WAIT).is_err());
        assert_eq!(gate.saves.load(Ordering::Relaxed), 1);
    }
}
