use purloom_devices::{Event, EventKind};

use crate::live::MIDI_CHANNELS;
use crate::midi::Expression;

const PITCHES: usize = 128;
const LANES: [EventKind; 3] = [EventKind::PitchBend, EventKind::Timbre, EventKind::Pressure];

#[derive(Clone)]
struct Channel {
    ids: [u64; PITCHES],
    down: u128,
    sustained: u128,
    closing: u128,
    values: [f32; LANES.len()],
    overrides: u128,
    pressure: [u8; PITCHES],
    changes: [u128; LANES.len()],
}

impl Channel {
    const EMPTY: Self = Self {
        ids: [0; PITCHES],
        down: 0,
        sustained: 0,
        closing: 0,
        values: [0.0; LANES.len()],
        overrides: 0,
        pressure: [0; PITCHES],
        changes: [0; LANES.len()],
    };

    fn reset(&mut self) {
        self.clear_notes();
        self.values = [0.0; LANES.len()];
    }

    fn clear_notes(&mut self) {
        self.closing = 0;
        self.down = 0;
        self.sustained = 0;
        self.overrides = 0;
        self.changes = [0; LANES.len()];
    }

    fn change(&mut self, change: Expression) -> bool {
        let sounding = self.down | self.sustained;
        let (lane, value) = match change {
            Expression::Pitch(cents) => (0, cents),
            Expression::Timbre(value) => (1, unit(value)),
            Expression::Pressure(value) => {
                self.overrides = 0;
                (2, unit(value))
            }
            Expression::PolyPressure { pitch, value } => {
                let Some(mask) = 1_u128.checked_shl(u32::from(pitch)) else {
                    return false;
                };
                if sounding & mask == 0 {
                    return false;
                }
                self.overrides |= mask;
                self.pressure[usize::from(pitch)] = value;
                self.changes[2] |= mask;
                return true;
            }
        };
        self.values[lane] = value;
        self.changes[lane] |= sounding;
        sounding != 0
    }
}

fn unit(value: u8) -> f32 {
    f32::from(value.min(127)) / 127.0
}

pub(crate) struct Keys {
    channels: Box<[Channel]>,
    pedal: bool,
    changed: u16,
}

impl Keys {
    pub(super) fn new() -> Self {
        Self {
            channels: vec![Channel::EMPTY; MIDI_CHANNELS].into_boxed_slice(),
            pedal: false,
            changed: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        for channel in self.channels.iter_mut() {
            channel.reset();
        }
        self.changed = 0;
    }

    pub(super) fn clear_notes(&mut self) {
        for channel in self.channels.iter_mut() {
            channel.clear_notes();
        }
        self.changed = 0;
    }

    pub(crate) fn clear_expression(&mut self) {
        for channel in self.channels.iter_mut() {
            channel.overrides = 0;
            channel.values = [0.0; LANES.len()];
            channel.changes = [0; LANES.len()];
        }
        self.changed = 0;
    }

    pub(super) fn sustain(&mut self, down: bool) {
        if std::mem::replace(&mut self.pedal, down) && !down {
            for channel in self.channels.iter_mut() {
                channel.sustained = 0;
            }
        }
    }

    pub(super) fn open(&mut self, channel: u8, pitch: u8, note: u64) -> Option<u64> {
        let mask = 1_u128.checked_shl(u32::from(pitch))?;
        let ch = self.channels.get_mut(usize::from(channel))?;
        let previous = std::mem::replace(&mut ch.ids[usize::from(pitch)], note);
        let retrigger = ch.down & mask != 0;
        ch.down |= mask;
        ch.sustained &= !mask;
        ch.closing &= !mask;
        ch.overrides &= !mask;
        for (lane, &value) in ch.changes.iter_mut().zip(&ch.values) {
            if value != 0.0 {
                *lane |= mask;
                self.changed |= 1 << channel;
            } else {
                *lane &= !mask;
            }
        }
        Some(if retrigger { previous } else { 0 })
    }

    pub(super) fn close(&mut self, channel: u8, pitch: u8) -> Option<u64> {
        let mask = 1_u128.checked_shl(u32::from(pitch))?;
        let ch = self.channels.get_mut(usize::from(channel))?;
        if ch.down & mask == 0 {
            return None;
        }
        ch.down &= !mask;
        if self.pedal {
            ch.sustained |= mask;
        } else if ch.changes.iter().any(|bits| bits & mask != 0) {
            // A down+up in this slice still renders a one-frame attack. Deliver
            // its pending shape with that attack, but do not retry a dead note.
            ch.closing |= mask;
        }
        Some(ch.ids[usize::from(pitch)])
    }

    pub(super) fn release(&mut self, mut end: impl FnMut(u64, u8)) {
        self.sustain(false);
        for channel in self.channels.iter_mut() {
            let mut keys = channel.down;
            while keys != 0 {
                let key = keys.trailing_zeros() as usize;
                end(channel.ids[key], key as u8);
                keys &= keys - 1;
            }
        }
        self.reset();
    }

    pub(crate) fn change(&mut self, channel: u8, value: Expression) {
        if self
            .channels
            .get_mut(usize::from(channel))
            .is_some_and(|ch| ch.change(value))
        {
            self.changed |= 1 << channel;
        }
    }

    pub(crate) fn pending(&self) -> bool {
        self.changed != 0
    }

    // RT: retain the latest control for live notes when this slice's event feed
    // is full. A single lost centre-wheel message would otherwise detune it forever.
    pub(crate) fn flush(&mut self, staged: &mut Vec<Event>, room: usize) -> u64 {
        let limit = staged.capacity().min(staged.len().saturating_add(room));
        let mut lost = 0;
        let mut channels = std::mem::take(&mut self.changed);
        while channels != 0 {
            let index = channels.trailing_zeros();
            let channel = &mut self.channels[index as usize];
            channels &= channels - 1;
            let live = channel.down | channel.sustained;
            let sounding = live | std::mem::take(&mut channel.closing);
            for (i, kind) in LANES.into_iter().enumerate() {
                let mut keys = std::mem::take(&mut channel.changes[i]) & sounding;
                while keys != 0 {
                    if staged.len() == limit {
                        lost += u64::from((keys & !live).count_ones());
                        channel.changes[i] = keys & live;
                        if channel.changes[i] != 0 {
                            self.changed |= 1 << index;
                        }
                        break;
                    }
                    let key = keys.trailing_zeros() as usize;
                    keys &= keys - 1;
                    let value =
                        if kind == EventKind::Pressure && channel.overrides & (1 << key) != 0 {
                            unit(channel.pressure[key])
                        } else {
                            channel.values[i]
                        };
                    staged.push(Event {
                        frame: 0,
                        kind,
                        note: channel.ids[key],
                        key: key as u8,
                        value,
                    });
                }
            }
        }
        lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_channel_and_key_keep_only_the_last_change_for_each_lane() {
        let mut keys = Keys::new();
        let mut staged = Vec::with_capacity(12);
        keys.change(0, Expression::Pitch(125.));
        keys.change(0, Expression::Timbre(41));
        keys.change(
            0,
            Expression::PolyPressure {
                pitch: 50,
                value: 63,
            },
        );
        assert_eq!(keys.open(0, 50, 12), Some(0));
        assert_eq!(keys.open(0, 56, 13), Some(0));
        assert_eq!(keys.open(1, 50, 21), Some(0));
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert_eq!(staged.len(), 4);
        assert_eq!(
            (staged[0].kind, staged[0].note, staged[0].value),
            (EventKind::PitchBend, 12, 125.)
        );
        assert_eq!(
            (staged[3].kind, staged[3].note, staged[3].value),
            (EventKind::Timbre, 13, unit(41))
        );
        staged.clear();
        for v in 0..128 {
            keys.change(0, Expression::Pressure(v));
        }
        keys.change(
            0,
            Expression::PolyPressure {
                pitch: 50,
                value: 48,
            },
        );
        keys.change(1, Expression::Pressure(88));
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert_eq!(staged.len(), 3);
        assert_eq!(
            (staged[0].kind, staged[0].note, staged[0].value),
            (EventKind::Pressure, 12, unit(48))
        );
        assert_eq!((staged[1].note, staged[1].value), (13, 1.0));
        assert_eq!((staged[2].note, staged[2].value), (21, unit(88)));
        staged.clear();
        keys.change(
            0,
            Expression::PolyPressure {
                pitch: 56,
                value: 17,
            },
        );
        keys.change(0, Expression::Pressure(54));
        keys.change(0, Expression::Pitch(0.));
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert_eq!(staged.len(), 4);
        assert_eq!(
            (staged[0].kind, staged[0].value),
            (EventKind::PitchBend, 0.0)
        );
        assert_eq!((staged[2].value, staged[3].value), (unit(54), unit(54)));
    }

    #[test]
    fn pedal_notes_accept_bends_until_up_retrigger_or_disarm() {
        let mut keys = Keys::new();
        let mut staged = Vec::with_capacity(8);
        keys.open(1, 72, 9);
        keys.sustain(true);
        assert_eq!(keys.close(1, 72), Some(9));
        assert_eq!(keys.close(1, 72), None);
        keys.change(1, Expression::Pitch(-200.));
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert_eq!(
            (staged.len(), staged[0].note, staged[0].value),
            (1, 9, -200.)
        );
        staged.clear();
        assert_eq!(keys.open(1, 72, 14), Some(0));
        assert_eq!(keys.open(1, 72, 16), Some(14));
        keys.close(1, 72);
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert_eq!((staged.len(), staged[0].note), (1, 16));
        staged.clear();
        keys.sustain(false);
        keys.change(1, Expression::Pitch(200.));
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert!(staged.is_empty());
        keys.open(2, 65, 93);
        keys.open(0, 58, 85);
        let mut released = vec![];
        keys.release(|id, key| released.push((id, key)));
        assert_eq!(released, [(85, 58), (93, 65)]);
        keys.open(1, 72, 20);
        assert!(!keys.pending());
    }

    #[test]
    fn dense_controls_defer_expression_without_displacing_gates() {
        let mut keys = Keys::new();
        let mut staged = Vec::with_capacity(16);
        let gate = Event {
            frame: 0,
            kind: EventKind::NoteOff,
            note: 17,
            key: 67,
            value: 0.0,
        };
        staged.push(gate);
        for ch in 0..16 {
            for pitch in 0..128 {
                keys.open(ch, pitch, 1 + 128 * u64::from(ch) + u64::from(pitch));
            }
            keys.change(ch, Expression::Pitch(50.));
            keys.change(ch, Expression::Pressure(48));
            keys.change(ch, Expression::Timbre(51));
        }
        assert_eq!(keys.flush(&mut staged, usize::MAX), 0);
        assert_eq!(staged.len(), 16);
        assert_eq!((staged[0].kind, staged[0].note), (EventKind::NoteOff, 17));
        assert!(keys.pending());
        let mut sent = staged.len() - 1;
        while keys.pending() {
            staged.clear();
            keys.flush(&mut staged, usize::MAX);
            assert!(!staged.is_empty());
            sent += staged.len();
        }
        assert_eq!(sent, 16 * 128 * 3);
        assert_eq!(keys.open(16, 0, 5), None);
        assert_eq!(keys.close(0, 128), None);
    }
    #[test]
    fn unavailable_shape_for_a_one_frame_tap_is_not_replayed_on_another_note() {
        let mut keys = Keys::new();
        let mut staged = Vec::with_capacity(4);
        keys.change(0, Expression::Pitch(125.));
        keys.open(0, 69, 12);
        keys.close(0, 69);
        assert_eq!(keys.flush(&mut staged, 0), 1);
        assert!(!keys.pending());
        assert_eq!(keys.flush(&mut staged, 4), 0);
        assert!(staged.is_empty());
    }
}
