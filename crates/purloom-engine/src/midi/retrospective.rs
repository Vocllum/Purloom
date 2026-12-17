use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, RingBuffer};

use super::{MidiEvent, MidiIntake, MidiPorts, MAX_MIDI_EVENTS_PER_CALLBACK, NANOS_PER_SECOND};
use crate::{CapturedMidiEvent, MidiCaptureRing, DEFAULT_MIDI_CAPTURE_CAPACITY};

#[derive(Clone, Copy, Default)]
pub(super) struct QueuedMidi {
    pub(super) time_ns: u64,
    epoch: u32,
    status: u8,
    data: [u8; 2],
    pub(super) disconnect: bool,
}

const _: () = assert!(std::mem::size_of::<QueuedMidi>() == 16);

impl QueuedMidi {
    pub(super) fn new(event: MidiEvent, epoch: u32, disconnect: bool) -> Self {
        Self {
            disconnect,
            time_ns: event.time_ns,
            epoch,
            status: event.status,
            data: event.data,
        }
    }

    pub(super) fn event(self) -> MidiEvent {
        MidiEvent {
            time_ns: self.time_ns,
            status: self.status,
            data: self.data,
        }
    }
}

#[derive(Default, Debug)]
pub(super) struct Gate {
    active: AtomicU32,
    bus: AtomicU64,
    lost: AtomicU32,
}

impl Gate {
    pub(super) fn epoch(&self) -> u32 {
        self.active.load(Ordering::Acquire)
    }

    pub(super) fn overflow(&self, epoch: u32) {
        if epoch != 0 {
            self.lost.fetch_max(epoch, Ordering::Release);
        }
    }
}

type Routed = (u64, QueuedMidi);

pub(super) struct CaptureWriter {
    gate: Arc<Gate>,
    tx: Producer<Routed>,
    staged: Box<[QueuedMidi]>,
    count: usize,
}

impl CaptureWriter {
    pub(super) fn stage(&mut self, message: QueuedMidi) {
        if message.epoch != 0 {
            self.staged[self.count] = message;
            self.count += 1;
        }
    }
}

impl MidiIntake {
    pub(crate) fn enable_capture(
        &mut self,
        ports: &mut MidiPorts,
        rate: u32,
        telemetry: Arc<crate::Telemetry>,
    ) -> Option<ArmedMidiCapture> {
        if self.capture.is_some()
            || ports.senders.iter().any(|sender| {
                sender.as_ref().is_none_or(|sender| {
                    sender.capture.is_some() || !Arc::ptr_eq(&self.sound_off, &sender.sound_off)
                })
            })
        {
            return None;
        }
        let gate = Arc::new(Gate::default());
        let (tx, rx) = RingBuffer::new(DEFAULT_MIDI_CAPTURE_CAPACITY);
        for sender in ports.senders.iter_mut().flatten() {
            sender.capture = Some(Arc::clone(&gate));
        }
        self.capture = Some(CaptureWriter {
            gate: Arc::clone(&gate),
            tx,
            staged: vec![QueuedMidi::default(); MAX_MIDI_EVENTS_PER_CALLBACK].into_boxed_slice(),
            count: 0,
        });
        Some(ArmedMidiCapture {
            gate,
            rx,
            rate,
            telemetry,
            epoch: 0,
            track: None,
            retained: MidiCaptureRing::with_default_capacity(),
            received: 0,
            consumed: 0,
        })
    }

    pub(crate) fn has_performance(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(|capture| capture.count != 0)
    }

    pub(crate) fn publish_performance(&mut self, track: Option<u64>) {
        // RT: the one bounded MIDI merge stages each raw input at most once; a full tap never blocks playback.
        let Some(capture) = self.capture.as_mut() else {
            return;
        };
        let count = std::mem::take(&mut capture.count);
        let epoch = capture.gate.epoch();
        let bus = capture.gate.bus.load(Ordering::Relaxed);
        if epoch == 0 || track != Some(bus) {
            return;
        }
        for &message in &capture.staged[..count] {
            if message.epoch == epoch && capture.tx.push((bus, message)).is_err() {
                capture.gate.overflow(epoch);
                break;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiCaptureError {
    Unavailable,
    Overflow,
}

#[derive(Debug)]
pub struct RecentMidi {
    pub rate: u32,
    pub events: Vec<CapturedMidiEvent>,
    pub truncated: bool,
    owner: Arc<Gate>,
    epoch: u32,
    through: u64,
}

pub struct ArmedMidiCapture {
    gate: Arc<Gate>,
    rx: Consumer<Routed>,
    rate: u32,
    telemetry: Arc<crate::Telemetry>,
    epoch: u32,
    track: Option<u64>,
    retained: MidiCaptureRing,
    received: u64,
    consumed: u64,
}

impl ArmedMidiCapture {
    pub fn arm(&mut self, track: Option<u64>) {
        if self.track == track {
            return;
        }
        self.gate.active.store(0, Ordering::Release);
        self.track = None;
        self.retained.clear();
        self.received = 0;
        self.consumed = 0;
        self.poll();
        if let (Some(bus), Some(epoch)) = (track, self.epoch.checked_add(1)) {
            self.epoch = epoch;
            self.track = Some(bus);
            self.gate.bus.store(bus, Ordering::Relaxed);
            self.gate.active.store(epoch, Ordering::Release);
        }
    }

    pub fn poll(&mut self) {
        for _ in 0..self.rx.slots() {
            let Ok((bus, message)) = self.rx.pop() else {
                break;
            };
            if message.epoch == self.epoch && self.track == Some(bus) {
                let frame = u128::from(message.time_ns) * u128::from(self.rate) / NANOS_PER_SECOND;
                self.retained.push(CapturedMidiEvent {
                    sample_pos: frame as u64,
                    tick_hint: 0,
                    msg: message.event().parse(),
                });
                self.received += 1;
            }
        }
    }

    pub fn snapshot(&mut self, track: u64) -> Result<Option<RecentMidi>, MidiCaptureError> {
        if self.telemetry.recording_cutoff_ns().is_some() {
            self.arm(None);
        }
        if self.track != Some(track) {
            return Err(MidiCaptureError::Unavailable);
        }
        self.poll();
        if self.gate.lost.load(Ordering::Acquire) == self.epoch {
            self.arm(None);
            self.arm(Some(track));
            return Err(MidiCaptureError::Overflow);
        }
        if self.retained.is_empty() {
            return Ok(None);
        }
        let mut events = Vec::new();
        self.retained.snapshot_into(&mut events);
        Ok(Some(RecentMidi {
            rate: self.rate,
            truncated: self.received - self.consumed > events.len() as u64,
            events,
            owner: Arc::clone(&self.gate),
            epoch: self.epoch,
            through: self.received,
        }))
    }

    /// Discard only the events included in a successful project edit.
    pub fn consume(&mut self, recent: &RecentMidi) {
        if self.track.is_some()
            && Arc::ptr_eq(&recent.owner, &self.gate)
            && recent.epoch == self.epoch
            && recent.through > self.consumed
        {
            let oldest = self.received - self.retained.len() as u64;
            self.retained
                .discard(recent.through.saturating_sub(oldest) as usize);
            self.consumed = recent.through;
        }
    }
}

impl Drop for ArmedMidiCapture {
    fn drop(&mut self) {
        self.gate.active.store(0, Ordering::Release);
    }
}
