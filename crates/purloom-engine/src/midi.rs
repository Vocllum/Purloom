use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::live::{LiveEvent, MIDI_CHANNELS};
use crate::{Clock, Telemetry};

pub const MAX_MIDI_PORTS: usize = 8;
pub const MIDI_QUEUE_EVENTS: usize = 1024;
pub const MAX_MIDI_EVENTS_PER_CALLBACK: usize = 256;

const NANOS_PER_SECOND: u128 = 1_000_000_000;
const CONTROL_SUSTAIN: u8 = 64;
const CONTROL_ALL_SOUND_OFF: u8 = 120;
const CONTROL_ALL_NOTES_OFF: u8 = 123;
const PEDAL_DOWN_FROM: u8 = 64;

/// A kept channel voice message with the clock reading taken when it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiEvent {
    pub time_ns: u64,
    pub status: u8,
    pub data: [u8; 2],
}

impl MidiEvent {
    /// The live event this message plays; a note-on with velocity 0 is a note-off.
    pub fn live(&self) -> Option<LiveEvent> {
        let channel = self.status & 0x0F;
        let [first, second] = self.data;
        match self.status & 0xF0 {
            0x80 => Some(LiveEvent::NoteOff {
                channel,
                pitch: first,
            }),
            0x90 if second == 0 => Some(LiveEvent::NoteOff {
                channel,
                pitch: first,
            }),
            0x90 => Some(LiveEvent::NoteOn {
                channel,
                pitch: first,
                velocity: second,
            }),
            0xB0 => match first {
                CONTROL_SUSTAIN => Some(LiveEvent::Sustain {
                    channel,
                    down: second >= PEDAL_DOWN_FROM,
                }),
                CONTROL_ALL_SOUND_OFF => Some(LiveEvent::AllSoundOff),
                CONTROL_ALL_NOTES_OFF => Some(LiveEvent::AllNotesOff { channel }),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiParse {
    Event { status: u8, data: [u8; 2] },
    Unsupported,
    Invalid,
}

/// Classifies one raw message: kept, well formed but not played (including every system message), or malformed.
pub fn parse_midi(bytes: &[u8]) -> MidiParse {
    let Some(&status) = bytes.first() else {
        return MidiParse::Invalid;
    };
    if status < 0x80 {
        return MidiParse::Invalid;
    }
    if status >= 0xF0 {
        return MidiParse::Unsupported;
    }
    let data_bytes = match status & 0xF0 {
        0xC0 | 0xD0 => 1,
        _ => 2,
    };
    if bytes.len() != 1 + data_bytes || bytes[1..].iter().any(|&byte| byte > 0x7F) {
        return MidiParse::Invalid;
    }
    let data = [bytes[1], bytes.get(2).copied().unwrap_or(0)];
    match status & 0xF0 {
        0x80 | 0x90 => MidiParse::Event { status, data },
        0xB0 if matches!(
            data[0],
            CONTROL_SUSTAIN | CONTROL_ALL_SOUND_OFF | CONTROL_ALL_NOTES_OFF
        ) =>
        {
            MidiParse::Event { status, data }
        }
        _ => MidiParse::Unsupported,
    }
}

/// Frame inside the block where an event stamped `time_ns` sounds: its distance from the previous callback's start, floored, at most the last frame.
pub fn offset_in_block(
    time_ns: u64,
    previous_start_ns: u64,
    frames: usize,
    sample_rate: u32,
) -> usize {
    let elapsed = u128::from(time_ns.saturating_sub(previous_start_ns));
    let offset = elapsed * u128::from(sample_rate) / NANOS_PER_SECOND;
    usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(frames.saturating_sub(1))
}

fn is_late(time_ns: u64, previous_start_ns: u64, previous_frames: u64, sample_rate: u32) -> bool {
    u128::from(previous_start_ns.saturating_sub(time_ns)) * u128::from(sample_rate)
        > u128::from(previous_frames) * 2 * NANOS_PER_SECOND
}

pub struct MidiSender {
    producer: Producer<MidiEvent>,
    clock: Arc<dyn Clock>,
    telemetry: Arc<Telemetry>,
    sound_off: Arc<AtomicU64>,
    slot: usize,
}

impl MidiSender {
    pub fn slot(&self) -> usize {
        self.slot
    }

    pub fn push_raw(&mut self, bytes: &[u8]) {
        // Real-time: MIDI thread. No allocation, locks or waiting; a full queue drops the new event.
        match parse_midi(bytes) {
            MidiParse::Event { status, data } => {
                let time_ns = self.clock.now_ns();
                self.enqueue(MidiEvent {
                    time_ns,
                    status,
                    data,
                });
            }
            MidiParse::Unsupported => {
                self.telemetry
                    .midi_unsupported
                    .fetch_add(1, Ordering::Relaxed);
            }
            MidiParse::Invalid => {
                self.telemetry.midi_invalid.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Queues All Notes Off for the 16 channels; true when all of them fit, else the pump is asked for All Sound Off.
    pub fn all_notes_off(&mut self) -> bool {
        let time_ns = self.clock.now_ns();
        let mut all_queued = true;
        for channel in 0..MIDI_CHANNELS as u8 {
            all_queued &= self.enqueue(MidiEvent {
                time_ns,
                status: 0xB0 | channel,
                data: [CONTROL_ALL_NOTES_OFF, 0],
            });
        }
        if !all_queued {
            self.sound_off
                .fetch_max(time_ns.saturating_add(1), Ordering::Release);
        }
        all_queued
    }

    fn enqueue(&mut self, event: MidiEvent) -> bool {
        match self.producer.push(event) {
            Ok(()) => {
                self.telemetry.midi_accepted.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(PushError::Full(_)) => {
                self.telemetry.midi_dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }
}

impl fmt::Debug for MidiSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MidiSender")
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

pub struct MidiConsumers {
    queues: Box<[Consumer<MidiEvent>]>,
    sound_off: Arc<AtomicU64>,
}

pub struct MidiPorts {
    senders: Box<[Option<MidiSender>]>,
}

impl MidiPorts {
    /// `clock` and `telemetry` must be the pump's own, so that events are stamped and counted where the pump reads them.
    pub fn new(clock: Arc<dyn Clock>, telemetry: Arc<Telemetry>) -> (Self, MidiConsumers) {
        let mut senders = Vec::with_capacity(MAX_MIDI_PORTS);
        let mut queues = Vec::with_capacity(MAX_MIDI_PORTS);
        let sound_off = Arc::new(AtomicU64::new(0));
        for slot in 0..MAX_MIDI_PORTS {
            let (producer, consumer) = RingBuffer::new(MIDI_QUEUE_EVENTS);
            senders.push(Some(MidiSender {
                producer,
                clock: Arc::clone(&clock),
                telemetry: Arc::clone(&telemetry),
                sound_off: Arc::clone(&sound_off),
                slot,
            }));
            queues.push(consumer);
        }
        (
            Self {
                senders: senders.into_boxed_slice(),
            },
            MidiConsumers {
                queues: queues.into_boxed_slice(),
                sound_off,
            },
        )
    }

    pub fn take_sender(&mut self, slot: usize) -> Option<MidiSender> {
        self.senders.get_mut(slot)?.take()
    }

    /// Gives `sender` back when `slot` is not its own or is occupied.
    pub fn return_sender(&mut self, slot: usize, sender: MidiSender) -> Result<(), MidiSender> {
        match self.senders.get_mut(slot) {
            Some(cell @ None) if sender.slot == slot => {
                *cell = Some(sender);
                Ok(())
            }
            _ => Err(sender),
        }
    }
}

impl fmt::Debug for MidiPorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MidiPorts")
            .field("available", &self.senders.iter().flatten().count())
            .finish()
    }
}

pub(crate) struct Window {
    pub(crate) now_ns: u64,
    pub(crate) previous: Option<(u64, u64)>,
    pub(crate) frames: usize,
    pub(crate) sample_rate: u32,
}

pub(crate) struct MidiIntake {
    queues: Box<[Consumer<MidiEvent>]>,
    sound_off: Arc<AtomicU64>,
    staged: Box<[(usize, LiveEvent)]>,
    count: usize,
}

impl MidiIntake {
    pub(crate) fn new(consumers: MidiConsumers) -> Self {
        Self {
            queues: consumers.queues,
            sound_off: consumers.sound_off,
            staged: vec![(0, LiveEvent::AllSoundOff); MAX_MIDI_EVENTS_PER_CALLBACK]
                .into_boxed_slice(),
            count: 0,
        }
    }

    pub(crate) fn staged(&mut self) -> &mut [(usize, LiveEvent)] {
        &mut self.staged[..self.count]
    }

    pub(crate) fn collect(&mut self, window: &Window, telemetry: &Telemetry) {
        // Real-time: audio thread. No allocation or locks; at most MAX_MIDI_EVENTS_PER_CALLBACK events,
        // each found with one peek per port.
        self.count = 0;
        let (origin, origin_frames) = window.previous.unwrap_or((window.now_ns, 0));
        while self.count < MAX_MIDI_EVENTS_PER_CALLBACK {
            let requested = self.sound_off.load(Ordering::Acquire);
            let queued = self.earliest(window.now_ns);
            if let Some(time_ns) = due_request(requested, queued, window.now_ns) {
                let _ = self.sound_off.compare_exchange(
                    requested,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                let offset = offset_in_block(time_ns, origin, window.frames, window.sample_rate);
                self.staged[self.count] = (offset, LiveEvent::AllSoundOff);
                self.count += 1;
                continue;
            }
            let Some((port, _)) = queued else {
                break;
            };
            let Ok(event) = self.queues[port].pop() else {
                break;
            };
            let Some(live) = event.live() else {
                continue;
            };
            if window.previous.is_some()
                && is_late(event.time_ns, origin, origin_frames, window.sample_rate)
            {
                telemetry.midi_late.fetch_add(1, Ordering::Relaxed);
            }
            let offset = offset_in_block(event.time_ns, origin, window.frames, window.sample_rate);
            self.staged[self.count] = (offset, live);
            self.count += 1;
        }
    }

    fn earliest(&self, now_ns: u64) -> Option<(usize, u64)> {
        let mut best: Option<(usize, u64)> = None;
        for (port, queue) in self.queues.iter().enumerate() {
            let Ok(event) = queue.peek() else {
                continue;
            };
            if event.time_ns <= now_ns && best.is_none_or(|(_, time)| event.time_ns < time) {
                best = Some((port, event.time_ns));
            }
        }
        best
    }
}

fn due_request(requested: u64, queued: Option<(usize, u64)>, now_ns: u64) -> Option<u64> {
    let time_ns = requested.checked_sub(1)?;
    (time_ns <= now_ns && queued.is_none_or(|(_, head)| time_ns < head)).then_some(time_ns)
}

// Real-time: audio thread. Only slices and rewrites offsets in place; no allocation.
/// Cuts the next events of `events` whose offset lies before `done + piece`, advances `taken` past them and rebases their offsets to start at `done`.
pub(crate) fn take_events<'a>(
    events: &'a mut [(usize, LiveEvent)],
    taken: &mut usize,
    done: usize,
    piece: usize,
) -> &'a mut [(usize, LiveEvent)] {
    let ready = events[*taken..]
        .iter()
        .take_while(|(offset, _)| *offset < done + piece)
        .count();
    let batch = &mut events[*taken..*taken + ready];
    for (offset, _) in batch.iter_mut() {
        *offset = offset.saturating_sub(done);
    }
    *taken += ready;
    batch
}
