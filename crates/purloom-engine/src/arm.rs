use purloom_devices::{Event, EventKind};

mod keys;

use crate::live::LiveEvent;
use crate::plan::PlanBus;

pub const LIVE_NOTE_BIT: u64 = 1 << 63;

pub(crate) struct Arm {
    bus: Option<u64>,
    pub(super) keys: keys::Keys,
    serial: u64,
    wait: bool,
}

impl Arm {
    pub(crate) fn new() -> Self {
        Self {
            bus: None,
            keys: keys::Keys::new(),
            serial: 0,
            wait: false,
        }
    }

    pub(crate) fn bus(&self) -> Option<u64> {
        self.bus
    }

    pub(crate) fn set(&mut self, bus: Option<u64>) {
        self.bus = bus;
        self.keys.sustain(false);
        self.keys.reset();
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
                let Some(previous) = self.keys.open(channel, pitch, next) else {
                    return;
                };
                self.serial = next & !LIVE_NOTE_BIT;
                if previous != 0 {
                    end(&mut self.wait, bus, previous, pitch);
                }
                let value = f32::from(velocity.min(127)) / 127.0;
                push(bus, EventKind::NoteOn, next, pitch, value, 0);
            }
            LiveEvent::NoteOff { channel, pitch } => {
                if let Some(id) = self.keys.close(channel, pitch) {
                    end(&mut self.wait, bus, id, pitch);
                }
            }
            LiveEvent::Sustain { down, .. } => {
                self.keys.sustain(down);
                let value = if down { 1.0 } else { 0.0 };
                push(bus, EventKind::Sustain, 0, 0, value, 0);
            }
            LiveEvent::AllNotesOff { .. } => self.all_off(bus, EventKind::AllNotesOff),
            LiveEvent::AllSoundOff => self.all_off(bus, EventKind::AllSoundOff),
        }
    }

    // Real-time: visit at most one pressed bit per input key, with no allocation.
    pub(crate) fn release(&mut self, bus: &mut PlanBus) {
        push(bus, EventKind::Sustain, 0, 0, 0.0, 0);
        self.keys
            .release(|id, pitch| end(&mut self.wait, bus, id, pitch));
    }

    fn all_off(&mut self, bus: &mut PlanBus, kind: EventKind) {
        // The graph ranks panic/release before attacks at a coincident frame.
        // Suppress earlier live attacks so a panic cannot resurrect them; attacks
        // played *after* the panic will be staged normally. Do not touch arranger notes.
        bus.staged.retain(|e| {
            !(e.note & LIVE_NOTE_BIT != 0
                && matches!(
                    e.kind,
                    EventKind::NoteOn
                        | EventKind::PitchBend
                        | EventKind::Pressure
                        | EventKind::Timbre
                ))
        });
        self.keys.clear_notes();
        push(bus, kind, 0, 0, 0.0, 0);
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

// Reserve both the arrangement and live gates before emitting controller fanout.
pub(crate) fn expression_room(staged: &[Event], capacity: usize, arranged: usize) -> usize {
    let due = staged.iter().filter(|event| event.frame == 0).count();
    capacity.saturating_sub(arranged).saturating_sub(due)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crowded_arrangement_has_priority_over_live_control_fanout() {
        let gate = |frame| Event {
            frame,
            kind: EventKind::NoteOff,
            note: 42,
            key: 69,
            value: 0.,
        };
        let staged = [gate(0), gate(1), gate(0)];
        assert_eq!(expression_room(&staged, 512, 507), 3);
        assert_eq!(expression_room(&staged, 512, 509), 1);
        assert_eq!(expression_room(&staged, 512, 8192), 0);
    }
}
