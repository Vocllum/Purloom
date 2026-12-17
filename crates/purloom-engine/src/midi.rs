use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::live::{LiveEvent, MIDI_CHANNELS};
use crate::{Clock, Telemetry};

pub(crate) mod retrospective;
use retrospective::{CaptureWriter, Gate, QueuedMidi};

pub const MAX_MIDI_PORTS: usize = 8;
pub const MIDI_QUEUE_EVENTS: usize = 1024;
pub const MAX_MIDI_EVENTS_PER_CALLBACK: usize = 256;

const NANOS_PER_SECOND: u128 = 1_000_000_000;
pub const CONTROL_MOD_WHEEL: u8 = 1;
pub const CONTROL_SUSTAIN: u8 = 64;
pub const CONTROL_SLIDE: u8 = 74;
pub const CONTROL_ALL_SOUND_OFF: u8 = 120;
pub const CONTROL_ALL_NOTES_OFF: u8 = 123;
const PEDAL_DOWN_FROM: u8 = 64;
const PITCH_BEND_CENTER: i16 = 8192;

/// A kept channel voice message with the clock reading taken when it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiEvent {
    pub time_ns: u64,
    pub status: u8,
    pub data: [u8; 2],
}

impl MidiEvent {
    /// Keyboard gate event. Armed instrument graphs also accept expression separately.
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
    /// Decodes the stored channel voice bytes back into a structured `MidiParse`.
    pub fn parse(&self) -> MidiParse {
        MidiParse::from_event(*self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MidiParse {
    Event {
        status: u8,
        data: [u8; 2],
    },
    PitchBend {
        channel: u8,
        raw: i16,
        normalized: f32,
    },
    ChannelAftertouch {
        channel: u8,
        pressure: u8,
    },
    PolyAftertouch {
        channel: u8,
        pitch: u8,
        pressure: u8,
    },
    ControlChange {
        channel: u8,
        control: u8,
        value: u8,
    },
    Unsupported,
    Invalid,
}

impl MidiParse {
    /// Two-semitone pitch-wheel range shared by armed monitoring and retrospective capture.
    pub fn default_bend_cents(self) -> Option<f32> {
        match self {
            Self::PitchBend { raw, .. } => Some(normalized_bend(raw) * 200.0),
            _ => None,
        }
    }

    /// Reconstructs raw `(status, [data0, data1])` bytes for accepted channel voice messages.
    pub fn raw_bytes(&self) -> Option<(u8, [u8; 2])> {
        match *self {
            Self::Event { status, data } => Some((status, data)),
            Self::PitchBend { channel, raw, .. } => {
                let u14 = (raw + PITCH_BEND_CENTER).clamp(0, 16_383) as u16;
                let lsb = (u14 & 0x7F) as u8;
                let msb = ((u14 >> 7) & 0x7F) as u8;
                Some((0xE0 | (channel & 0x0F), [lsb, msb]))
            }
            Self::ChannelAftertouch { channel, pressure } => {
                Some((0xD0 | (channel & 0x0F), [pressure & 0x7F, 0]))
            }
            Self::PolyAftertouch {
                channel,
                pitch,
                pressure,
            } => Some((0xA0 | (channel & 0x0F), [pitch & 0x7F, pressure & 0x7F])),
            Self::ControlChange {
                channel,
                control,
                value,
            } => Some((0xB0 | (channel & 0x0F), [control & 0x7F, value & 0x7F])),
            Self::Unsupported | Self::Invalid => None,
        }
    }

    /// Channel (`0..=15`) for any accepted channel voice message.
    pub fn channel(&self) -> Option<u8> {
        match *self {
            Self::Event { status, .. } => Some(status & 0x0F),
            Self::PitchBend { channel, .. }
            | Self::ChannelAftertouch { channel, .. }
            | Self::PolyAftertouch { channel, .. }
            | Self::ControlChange { channel, .. } => Some(channel & 0x0F),
            Self::Unsupported | Self::Invalid => None,
        }
    }

    /// Normalized value (`-1.0..=1.0` for PitchBend, `0.0..=1.0` for pressure/CC/velocity).
    pub fn normalized_value(&self) -> Option<f32> {
        match *self {
            Self::PitchBend { normalized, .. } => Some(normalized),
            Self::ChannelAftertouch { pressure, .. } | Self::PolyAftertouch { pressure, .. } => {
                Some(f32::from(pressure) / 127.0)
            }
            Self::ControlChange { value, .. } => Some(f32::from(value) / 127.0),
            Self::Event { status, data } => match status & 0xF0 {
                0x90 => Some(f32::from(data[1]) / 127.0),
                0x80 => Some(0.0),
                0xB0 if data[0] == CONTROL_SUSTAIN => {
                    Some(if data[1] >= PEDAL_DOWN_FROM { 1.0 } else { 0.0 })
                }
                _ => None,
            },
            Self::Unsupported | Self::Invalid => None,
        }
    }

    pub fn is_mod_wheel(&self) -> bool {
        matches!(
            *self,
            Self::ControlChange {
                control: CONTROL_MOD_WHEEL,
                ..
            }
        )
    }

    pub fn is_mpe_slide(&self) -> bool {
        matches!(
            *self,
            Self::ControlChange {
                control: CONTROL_SLIDE,
                ..
            }
        )
    }

    pub fn from_event(event: MidiEvent) -> Self {
        match event.status & 0xF0 {
            0xC0 | 0xD0 => parse_midi(&[event.status, event.data[0]]),
            _ => parse_midi(&[event.status, event.data[0], event.data[1]]),
        }
    }
}

fn decode_pitch_bend(lsb: u8, msb: u8) -> (i16, f32) {
    let raw_u14 = u16::from(lsb) | (u16::from(msb) << 7);
    let raw = raw_u14 as i16 - PITCH_BEND_CENTER;
    (raw, normalized_bend(raw))
}

fn normalized_bend(raw: i16) -> f32 {
    if raw < 0 {
        f32::from(raw.max(-8192)) / 8192.0
    } else {
        f32::from(raw.min(8191)) / 8191.0
    }
}

/// Classifies one raw message: kept channel/expression event, well formed but not played (including every system message), or malformed.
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
    let channel = status & 0x0F;
    let data = [bytes[1], bytes.get(2).copied().unwrap_or(0)];
    match status & 0xF0 {
        0x80 | 0x90 => MidiParse::Event { status, data },
        0xA0 => MidiParse::PolyAftertouch {
            channel,
            pitch: data[0],
            pressure: data[1],
        },
        0xB0 if matches!(
            data[0],
            CONTROL_SUSTAIN | CONTROL_ALL_SOUND_OFF | CONTROL_ALL_NOTES_OFF
        ) =>
        {
            MidiParse::Event { status, data }
        }
        0xB0 if matches!(data[0], CONTROL_MOD_WHEEL | CONTROL_SLIDE) => MidiParse::ControlChange {
            channel,
            control: data[0],
            value: data[1],
        },
        0xD0 => MidiParse::ChannelAftertouch {
            channel,
            pressure: data[0],
        },
        0xE0 => {
            let (raw, normalized) = decode_pitch_bend(data[0], data[1]);
            MidiParse::PitchBend {
                channel,
                raw,
                normalized,
            }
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

// Keep the retrospective record compact: only the input queue needs the monitor
// route token. MIDI ports share timestamps, not queue ordering or capture epochs.
struct Ingress {
    message: QueuedMidi,
    route: u64,
}

pub struct MidiSender {
    producer: Producer<Ingress>,
    capture: Option<Arc<Gate>>,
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
        let parsed = parse_midi(bytes);
        if let Some((status, data)) = parsed.raw_bytes() {
            let epoch = self.capture.as_ref().map_or(0, |gate| gate.epoch());
            let time_ns = self.clock.now_ns();
            self.enqueue(
                MidiEvent {
                    time_ns,
                    status,
                    data,
                },
                epoch,
                false,
            );
        } else {
            match parsed {
                MidiParse::Unsupported => {
                    self.telemetry
                        .midi_unsupported
                        .fetch_add(1, Ordering::Relaxed);
                }
                MidiParse::Invalid => {
                    self.telemetry.midi_invalid.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            }
        }
    }

    /// Queues All Notes Off for the 16 channels; true when all of them fit, else the pump is asked for All Sound Off.
    pub fn all_notes_off(&mut self) -> bool {
        let time_ns = self.clock.now_ns();
        let mut all_queued = true;
        for channel in 0..MIDI_CHANNELS as u8 {
            all_queued &= self.enqueue(
                MidiEvent {
                    time_ns,
                    status: 0xB0 | channel,
                    data: [CONTROL_ALL_NOTES_OFF, 0],
                },
                0,
                true,
            );
        }
        if !all_queued {
            self.sound_off
                .fetch_max(time_ns.saturating_add(1), Ordering::Release);
        }
        all_queued
    }

    fn enqueue(&mut self, event: MidiEvent, epoch: u32, disconnect: bool) -> bool {
        let route = self.telemetry.monitor_route.load(Ordering::Acquire);
        match self.producer.push(Ingress {
            message: QueuedMidi::new(event, epoch, disconnect),
            route,
        }) {
            Ok(()) => {
                self.telemetry.midi_accepted.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(PushError::Full(_)) => {
                if let Some(gate) = &self.capture {
                    gate.overflow(epoch);
                }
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
    queues: Box<[Consumer<Ingress>]>,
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
                capture: None,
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

#[derive(Clone, Copy)]
pub(crate) enum Expression {
    Pitch(f32),
    Timbre(u8),
    Pressure(u8),
    PolyPressure { pitch: u8, value: u8 },
}

#[derive(Clone, Copy)]
pub(crate) enum MonitorEvent {
    Gate(LiveEvent),
    RoutedGate {
        gate: LiveEvent,
        route: u64,
        disconnect: bool,
    },
    Shape {
        channel: u8,
        change: Expression,
        route: u64,
    },
    EmergencyOff,
}

impl From<LiveEvent> for MonitorEvent {
    fn from(gate: LiveEvent) -> Self {
        Self::Gate(gate)
    }
}

impl MonitorEvent {
    fn expression(event: MidiEvent, route: u64) -> Option<Self> {
        let msg = event.parse();
        let (channel, change) = match msg {
            MidiParse::PitchBend { channel, .. } => {
                (channel, Expression::Pitch(msg.default_bend_cents()?))
            }
            MidiParse::ChannelAftertouch { channel, pressure } => {
                (channel, Expression::Pressure(pressure))
            }
            MidiParse::PolyAftertouch {
                channel,
                pitch,
                pressure,
            } => (
                channel,
                Expression::PolyPressure {
                    pitch,
                    value: pressure,
                },
            ),
            MidiParse::ControlChange {
                channel,
                control: CONTROL_SLIDE,
                value,
            } => (channel, Expression::Timbre(value)),
            _ => return None,
        };
        Some(Self::Shape {
            channel,
            change,
            route,
        })
    }
}

pub(crate) struct MidiIntake {
    expression: bool,
    queues: Box<[Consumer<Ingress>]>,
    sound_off: Arc<AtomicU64>,
    staged: Box<[(usize, MonitorEvent)]>,
    capture: Option<CaptureWriter>,
    count: usize,
}

impl MidiIntake {
    pub(crate) fn new(consumers: MidiConsumers) -> Self {
        Self {
            queues: consumers.queues,
            sound_off: consumers.sound_off,
            capture: None,
            expression: false,
            staged: vec![
                (0, MonitorEvent::Gate(LiveEvent::AllSoundOff));
                MAX_MIDI_EVENTS_PER_CALLBACK
            ]
            .into_boxed_slice(),
            count: 0,
        }
    }

    pub(crate) fn staged(&mut self) -> &mut [(usize, MonitorEvent)] {
        &mut self.staged[..self.count]
    }

    pub(crate) fn has_expression(&self) -> bool {
        self.expression
    }

    pub(crate) fn retain_gates(&mut self) {
        let mut n = 0;
        for i in 0..self.count {
            if !matches!(self.staged[i].1, MonitorEvent::Shape { .. }) {
                self.staged[n] = self.staged[i];
                n += 1;
            }
        }
        self.count = n;
        self.expression = false;
    }

    pub(crate) fn collect(&mut self, window: &Window, telemetry: &Telemetry) {
        // Real-time: one peek per port per iteration, even when a message isn't staged.
        self.count = 0;
        self.expression = false;
        let (origin, origin_frames) = window.previous.unwrap_or((window.now_ns, 0));
        for _ in 0..MAX_MIDI_EVENTS_PER_CALLBACK {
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
                // Queue overflow lost individual route tags: preserve the global
                // emergency silence rather than leaving an unknown voice stuck.
                self.staged[self.count] = (offset, MonitorEvent::EmergencyOff);
                self.count += 1;
                continue;
            }
            let Some((port, _)) = queued else {
                break;
            };
            let Ok(event) = self.queues[port].pop() else {
                break;
            };
            let Ingress {
                message: event,
                route,
            } = event;
            if let Some(capture) = self.capture.as_mut() {
                capture.stage(event);
            }
            let disconnect = event.disconnect;
            let event = event.event();
            let input = if let Some(gate) = event.live() {
                if window.previous.is_some()
                    && is_late(event.time_ns, origin, origin_frames, window.sample_rate)
                {
                    telemetry.midi_late.fetch_add(1, Ordering::Relaxed);
                }
                MonitorEvent::RoutedGate {
                    gate,
                    route,
                    disconnect,
                }
            } else if let Some(expression) = MonitorEvent::expression(event, route) {
                self.expression = true;
                expression
            } else {
                continue;
            };
            let offset = offset_in_block(event.time_ns, origin, window.frames, window.sample_rate);
            self.staged[self.count] = (offset, input);
            self.count += 1;
        }
    }

    fn earliest(&self, now_ns: u64) -> Option<(usize, u64)> {
        let mut best: Option<(usize, u64)> = None;
        for (port, queue) in self.queues.iter().enumerate() {
            let Ok(event) = queue.peek() else {
                continue;
            };
            if event.message.time_ns <= now_ns
                && best.is_none_or(|(_, time)| event.message.time_ns < time)
            {
                best = Some((port, event.message.time_ns));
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
    events: &'a mut [(usize, MonitorEvent)],
    taken: &mut usize,
    done: usize,
    piece: usize,
) -> &'a mut [(usize, MonitorEvent)] {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ManualClock;

    #[test]
    fn parses_pitch_bend_14bit_across_extremes_and_channels() {
        for ch in 0..16_u8 {
            let min = parse_midi(&[0xE0 | ch, 0x00, 0x00]);
            assert_eq!(
                min,
                MidiParse::PitchBend {
                    channel: ch,
                    raw: -8192,
                    normalized: -1.0,
                }
            );
            assert_eq!(min.raw_bytes(), Some((0xE0 | ch, [0x00, 0x00])));
            assert_eq!(min.channel(), Some(ch));
            assert_eq!(min.normalized_value(), Some(-1.0));

            let center = parse_midi(&[0xE0 | ch, 0x00, 0x40]);
            assert_eq!(
                center,
                MidiParse::PitchBend {
                    channel: ch,
                    raw: 0,
                    normalized: 0.0,
                }
            );
            assert_eq!(center.raw_bytes(), Some((0xE0 | ch, [0x00, 0x40])));

            let max = parse_midi(&[0xE0 | ch, 0x7F, 0x7F]);
            assert_eq!(
                max,
                MidiParse::PitchBend {
                    channel: ch,
                    raw: 8191,
                    normalized: 1.0,
                }
            );
            assert_eq!(max.raw_bytes(), Some((0xE0 | ch, [0x7F, 0x7F])));

            // Asymmetric LSB + MSB round-trip: raw = (0x55 << 7) | 0x2A - 8192 = 2730
            let mid = parse_midi(&[0xE0 | ch, 0x2A, 0x55]);
            match mid {
                MidiParse::PitchBend {
                    channel,
                    raw,
                    normalized,
                } => {
                    assert_eq!(channel, ch);
                    assert_eq!(raw, ((0x55_i16 << 7) | 0x2A) - 8192);
                    assert!((normalized - (f32::from(raw) / 8191.0)).abs() < 1e-6);
                }
                other => panic!("expected PitchBend, got {other:?}"),
            }
            assert_eq!(mid.raw_bytes(), Some((0xE0 | ch, [0x2A, 0x55])));
        }
    }

    #[test]
    fn parses_channel_and_poly_aftertouch() {
        for ch in 0..16_u8 {
            let ch_at = parse_midi(&[0xD0 | ch, 96]);
            assert_eq!(
                ch_at,
                MidiParse::ChannelAftertouch {
                    channel: ch,
                    pressure: 96,
                }
            );
            assert_eq!(ch_at.raw_bytes(), Some((0xD0 | ch, [96, 0])));
            assert_eq!(ch_at.normalized_value(), Some(96.0 / 127.0));

            let poly_at = parse_midi(&[0xA0 | ch, 64, 127]);
            assert_eq!(
                poly_at,
                MidiParse::PolyAftertouch {
                    channel: ch,
                    pitch: 64,
                    pressure: 127,
                }
            );
            assert_eq!(poly_at.raw_bytes(), Some((0xA0 | ch, [64, 127])));
            assert_eq!(poly_at.normalized_value(), Some(1.0));
        }
    }

    #[test]
    fn parses_mod_wheel_cc1_and_mpe_slide_cc74_alongside_note_and_sustain() {
        let cc1 = parse_midi(&[0xB3, 1, 64]);
        assert_eq!(
            cc1,
            MidiParse::ControlChange {
                channel: 3,
                control: 1,
                value: 64,
            }
        );
        assert!(cc1.is_mod_wheel());
        assert!(!cc1.is_mpe_slide());
        assert_eq!(cc1.raw_bytes(), Some((0xB3, [1, 64])));

        let cc74 = parse_midi(&[0xB7, 74, 127]);
        assert_eq!(
            cc74,
            MidiParse::ControlChange {
                channel: 7,
                control: 74,
                value: 127,
            }
        );
        assert!(cc74.is_mpe_slide());
        assert!(!cc74.is_mod_wheel());
        assert_eq!(cc74.normalized_value(), Some(1.0));

        // Existing NoteOn/NoteOff/CC64/CC120/CC123 remain MidiParse::Event
        assert_eq!(
            parse_midi(&[0x90, 60, 100]),
            MidiParse::Event {
                status: 0x90,
                data: [60, 100],
            }
        );
        assert_eq!(
            parse_midi(&[0x80, 60, 0]),
            MidiParse::Event {
                status: 0x80,
                data: [60, 0],
            }
        );
        assert_eq!(
            parse_midi(&[0xB0, 64, 127]),
            MidiParse::Event {
                status: 0xB0,
                data: [64, 127],
            }
        );
        assert_eq!(
            parse_midi(&[0xB0, 120, 0]),
            MidiParse::Event {
                status: 0xB0,
                data: [120, 0],
            }
        );
        assert_eq!(
            parse_midi(&[0xB0, 123, 0]),
            MidiParse::Event {
                status: 0xB0,
                data: [123, 0],
            }
        );

        // Unhandled CCs remain Unsupported
        assert_eq!(parse_midi(&[0xB0, 7, 100]), MidiParse::Unsupported);
        assert_eq!(parse_midi(&[0xC0, 5]), MidiParse::Unsupported);
        assert_eq!(parse_midi(&[0xF8]), MidiParse::Unsupported);
    }

    #[test]
    fn rejects_malformed_lengths_and_out_of_range_data_bytes_as_invalid() {
        let invalid_inputs: [&[u8]; 18] = [
            &[],
            &[0x00],
            &[0x7F, 60, 100],
            &[0x90, 60],
            &[0x90, 60, 100, 1],
            &[0x90, 0x80, 100],
            &[0x90, 60, 0x80],
            &[0xA0, 60],
            &[0xA0, 0x80, 50],
            &[0xA0, 60, 0xFF],
            &[0xB0, 1],
            &[0xB0, 1, 0x80],
            &[0xB0, 0x81, 74],
            &[0xD0],
            &[0xD0, 64, 0],
            &[0xD0, 0x80],
            &[0xE0, 0x00],
            &[0xE0, 0x00, 0x80],
        ];
        for bytes in invalid_inputs {
            assert_eq!(parse_midi(bytes), MidiParse::Invalid, "{bytes:02X?}");
        }
    }

    #[test]
    fn midi_sender_accepts_expression_messages_and_round_trips_via_event() {
        let clock = Arc::new(ManualClock::new(1_234));
        let telemetry = Arc::new(Telemetry::new());
        let (mut ports, mut consumers) = MidiPorts::new(clock, Arc::clone(&telemetry));
        let mut sender = ports.take_sender(0).unwrap();

        sender.push_raw(&[0xE1, 0x00, 0x40]);
        sender.push_raw(&[0xD2, 88]);
        sender.push_raw(&[0xA3, 60, 101]);
        sender.push_raw(&[0xB4, 1, 42]);
        sender.push_raw(&[0xB5, 74, 111]);
        sender.push_raw(&[0xB0, 10, 64]); // unsupported CC10
        sender.push_raw(&[0xE0, 0x80, 0x40]); // invalid

        assert_eq!(telemetry.midi_accepted(), 5);
        assert_eq!(telemetry.midi_unsupported(), 1);
        assert_eq!(telemetry.midi_invalid(), 1);

        let e0 = consumers.queues[0].pop().unwrap().message.event();
        assert_eq!(
            e0.parse(),
            MidiParse::PitchBend {
                channel: 1,
                raw: 0,
                normalized: 0.0,
            }
        );
        assert_eq!(e0.live(), None);

        let e1 = consumers.queues[0].pop().unwrap().message.event();
        assert_eq!(
            e1.parse(),
            MidiParse::ChannelAftertouch {
                channel: 2,
                pressure: 88,
            }
        );

        let e2 = consumers.queues[0].pop().unwrap().message.event();
        assert_eq!(
            e2.parse(),
            MidiParse::PolyAftertouch {
                channel: 3,
                pitch: 60,
                pressure: 101,
            }
        );

        let e3 = consumers.queues[0].pop().unwrap().message.event();
        assert_eq!(
            e3.parse(),
            MidiParse::ControlChange {
                channel: 4,
                control: 1,
                value: 42,
            }
        );

        let e4 = consumers.queues[0].pop().unwrap().message.event();
        assert_eq!(
            e4.parse(),
            MidiParse::ControlChange {
                channel: 5,
                control: 74,
                value: 111,
            }
        );
    }
}
