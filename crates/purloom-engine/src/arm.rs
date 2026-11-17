use purloom_devices::{Event, EventKind};

use crate::live::{LiveEvent, MIDI_CHANNELS};
use crate::plan::PlanBus;

pub const LIVE_NOTE_BIT: u64 = 1 << 63;
const PITCHES: usize = 128;

pub(crate) struct Arm {
    bus: Option<u64>,
    held: Box<[u64]>,
    serial: u64,
    wait: bool,
}

impl Arm {
    pub(crate) fn new() -> Self {
        Self {
            bus: None,
            held: vec![0; MIDI_CHANNELS * PITCHES].into_boxed_slice(),
            serial: 0,
            wait: false,
        }
    }

    pub(crate) fn bus(&self) -> Option<u64> {
        self.bus
    }

    pub(crate) fn set(&mut self, bus: Option<u64>) {
        self.bus = bus;
        self.held.fill(0);
    }

    pub(crate) fn take_wait(&mut self) -> bool {
        std::mem::take(&mut self.wait)
    }

    // Real-time: audio thread. Stages at most two events in the preallocated list of the bus; no allocation.
    pub(crate) fn stage(&mut self, bus: &mut PlanBus, event: LiveEvent) {
        match event {
            LiveEvent::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                let next = LIVE_NOTE_BIT | ((self.serial + 1) & !LIVE_NOTE_BIT);
                let Some(held) = self.slot(channel, pitch) else {
                    return;
                };
                let previous = std::mem::replace(held, next);
                self.serial = next & !LIVE_NOTE_BIT;
                if previous != 0 {
                    end(&mut self.wait, bus, previous, pitch);
                }
                let value = f32::from(velocity.min(127)) / 127.0;
                push(bus, EventKind::NoteOn, next, pitch, value, 0);
            }
            LiveEvent::NoteOff { channel, pitch } => {
                if let Some(held) = self.slot(channel, pitch) {
                    let id = std::mem::take(held);
                    if id != 0 {
                        end(&mut self.wait, bus, id, pitch);
                    }
                }
            }
            LiveEvent::Sustain { down, .. } => {
                let value = if down { 1.0 } else { 0.0 };
                push(bus, EventKind::Sustain, 0, 0, value, 0);
            }
            LiveEvent::AllNotesOff { .. } => self.all_off(bus, EventKind::AllNotesOff),
            LiveEvent::AllSoundOff => self.all_off(bus, EventKind::AllSoundOff),
        }
    }

    // Real-time: audio thread. Walks the 2,048 held slots once; no allocation.
    pub(crate) fn release(&mut self, bus: &mut PlanBus) {
        push(bus, EventKind::Sustain, 0, 0, 0.0, 0);
        let Self { held, wait, .. } = self;
        for (slot, id) in held.iter_mut().enumerate() {
            let id = std::mem::take(id);
            if id != 0 {
                end(wait, bus, id, (slot % PITCHES) as u8);
            }
        }
    }

    fn all_off(&mut self, bus: &mut PlanBus, kind: EventKind) {
        self.held.fill(0);
        push(bus, kind, 0, 0, 0.0, 0);
    }

    fn slot(&mut self, channel: u8, pitch: u8) -> Option<&mut u64> {
        let (channel, pitch) = (usize::from(channel), usize::from(pitch));
        if channel >= MIDI_CHANNELS || pitch >= PITCHES {
            return None;
        }
        self.held.get_mut(channel * PITCHES + pitch)
    }
}

pub(crate) fn all_notes_off(bus: &mut PlanBus) {
    push(bus, EventKind::AllNotesOff, 0, 0, 0.0, 0);
}

fn end(wait: &mut bool, bus: &mut PlanBus, note: u64, key: u8) {
    let started_here = bus
        .staged
        .iter()
        .any(|event| event.kind == EventKind::NoteOn && event.note == note);
    *wait |= started_here;
    push(
        bus,
        EventKind::NoteOff,
        note,
        key,
        0.0,
        i64::from(started_here),
    );
}

fn push(bus: &mut PlanBus, kind: EventKind, note: u64, key: u8, value: f32, delay: i64) {
    let event = Event {
        frame: delay,
        kind,
        note,
        key,
        value,
    };
    if !stage(&mut bus.staged, event) {
        if let Some(graph) = bus.graph.as_deref_mut() {
            graph.count_dropped(1);
        }
    }
}

// Real-time: audio thread. Pushes into the preallocated list and never grows it.
pub(crate) fn stage(staged: &mut Vec<Event>, event: Event) -> bool {
    let capacity = staged.capacity();
    let reserve = match event.kind {
        EventKind::NoteOn => capacity / 4,
        EventKind::NoteOff => capacity / 8,
        _ => 0,
    };
    let fits = staged.len() + reserve < capacity;
    if fits {
        staged.push(event);
    }
    fits
}
