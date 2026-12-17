use purloom_core::{
    ExprBreakpoint, NewNote, NoteExpression, RateMap, SegmentCurve, Tick, MAX_EXPR_BREAKPOINTS,
    MAX_TIME, PPQ,
};
use purloom_engine::{
    CapturedMidiEvent, LiveEvent, MidiEvent, MidiParse, CONTROL_SLIDE,
    DEFAULT_MIDI_CAPTURE_CAPACITY,
};

const CHANNELS: usize = 16;
const KEYS: usize = 128;
const BEND_RANGE_CENTS: f32 = 200.0;
const TIME_LIMIT: &str = "这段演奏超出了工程时间线，请将播放头移到更早的位置。";
const POINT_LIMIT: &str = "单个音符的表情曲线超过 256 点，未写入不完整的演奏。";

type CaptureResult<T> = Result<T, &'static str>;
type CapturedNote = (NewNote, Option<NoteExpression>);

#[derive(Clone, Copy)]
enum Lane {
    Bend = 0,
    Pressure = 1,
    Timbre = 2,
}

#[derive(Clone, Copy)]
enum Target {
    Channel(usize),
    Key(usize),
}

#[derive(Clone, Copy)]
struct Change {
    target: Target,
    lane: Lane,
    value: f32,
}

#[derive(Clone, Copy)]
enum GateControl {
    Pedal { ch: usize, down: bool },
    AllNotesOff(usize),
    Panic,
}

impl GateControl {
    fn close_scope(self, pedal: &mut [bool; CHANNELS]) -> Option<(usize, usize, bool)> {
        match self {
            Self::Pedal { ch, down } => {
                pedal[ch] = down;
                (!down).then_some((ch, ch + 1, true))
            }
            Self::AllNotesOff(ch) => {
                pedal[ch] = false;
                Some((ch, ch + 1, false))
            }
            Self::Panic => {
                pedal.fill(false);
                Some((0, CHANNELS, false))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ActiveGate {
    row: usize,
    deferred_velocity: Option<u8>,
}

#[derive(Clone, Copy)]
enum Message {
    On { slot: usize, velocity: u8 },
    Off { slot: usize, velocity: u8 },
    Gate(GateControl),
    Expression(Change),
}

impl Message {
    fn parse(msg: MidiParse) -> Option<Self> {
        Some(match msg {
            MidiParse::Event { status, data } if data.iter().all(|&value| value < 128) => {
                let index =
                    |channel: u8, pitch: u8| usize::from(channel) * KEYS + usize::from(pitch);
                match (MidiEvent {
                    time_ns: 0,
                    status,
                    data,
                })
                .live()?
                {
                    LiveEvent::NoteOn {
                        channel,
                        pitch,
                        velocity,
                    } => Self::On {
                        slot: index(channel, pitch),
                        velocity,
                    },
                    LiveEvent::NoteOff { channel, pitch } => Self::Off {
                        slot: index(channel, pitch),
                        velocity: data[1],
                    },
                    LiveEvent::Sustain { channel, down } => Self::Gate(GateControl::Pedal {
                        ch: usize::from(channel),
                        down,
                    }),
                    LiveEvent::AllNotesOff { channel } => {
                        Self::Gate(GateControl::AllNotesOff(usize::from(channel)))
                    }
                    LiveEvent::AllSoundOff => Self::Gate(GateControl::Panic),
                }
            }
            MidiParse::PitchBend { channel, raw, .. } if usize::from(channel) < CHANNELS => {
                let value = if raw < 0 {
                    f32::from(raw.max(-8192)) / 8192.0
                } else {
                    f32::from(raw.min(8191)) / 8191.0
                } * BEND_RANGE_CENTS;
                Self::Expression(Change {
                    target: Target::Channel(usize::from(channel)),
                    lane: Lane::Bend,
                    value,
                })
            }
            MidiParse::ChannelAftertouch { channel, pressure }
                if usize::from(channel) < CHANNELS =>
            {
                Self::Expression(Change {
                    target: Target::Channel(usize::from(channel)),
                    lane: Lane::Pressure,
                    value: f32::from(pressure.min(127)) / 127.0,
                })
            }
            MidiParse::PolyAftertouch {
                channel,
                pitch,
                pressure,
            } if usize::from(channel) < CHANNELS && usize::from(pitch) < KEYS => {
                Self::Expression(Change {
                    target: Target::Key(usize::from(channel) * KEYS + usize::from(pitch)),
                    lane: Lane::Pressure,
                    value: f32::from(pressure.min(127)) / 127.0,
                })
            }
            MidiParse::ControlChange {
                channel,
                control: CONTROL_SLIDE,
                value,
            } if usize::from(channel) < CHANNELS => Self::Expression(Change {
                target: Target::Channel(usize::from(channel)),
                lane: Lane::Timbre,
                value: f32::from(value.min(127)) / 127.0,
            }),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy)]
enum Replay {
    Open { slot: usize, row: usize },
    Close { slot: usize },
    Change { change: Change, tick: Option<i64> },
}

struct Draft {
    note: NewNote,
    expr: NoteExpression,
}

impl Draft {
    fn close(&mut self, tick: i64, max_tick: i64, velocity: u8) -> CaptureResult<()> {
        let end = tick.max(self.note.start.0 + 1);
        if end > max_tick {
            return Err(TIME_LIMIT);
        }
        self.note.length = Tick(end - self.note.start.0);
        self.expr.release_velocity = velocity;
        Ok(())
    }

    fn change(&mut self, tick: i64, lane: Lane, value: f32) -> CaptureResult<()> {
        let offset = (tick - self.note.start.0).clamp(0, self.note.length.0 - 1);
        let (base, points) = match lane {
            Lane::Bend => (
                &mut self.expr.pitch_bend_cents,
                &mut self.expr.pitch_envelope,
            ),
            Lane::Pressure => (&mut self.expr.pressure, &mut self.expr.pressure_envelope),
            Lane::Timbre => (&mut self.expr.timbre, &mut self.expr.timbre_envelope),
        };
        if offset == 0 {
            *base = value;
            return Ok(());
        }
        let len = points.len();
        if let Some(last) = points.last_mut() {
            if last.offset_ticks == Tick(offset) {
                last.value = value;
                if points[len - 2].value == value {
                    points.pop();
                    if points.len() == 1 {
                        points.clear();
                    }
                }
                return Ok(());
            }
            if len > MAX_EXPR_BREAKPOINTS {
                return Err(POINT_LIMIT);
            }
            if last.value == value {
                return Ok(());
            }
        } else {
            if *base == value {
                return Ok(());
            }
            points.push(hold(0, *base));
        }
        points.push(hold(offset, value));
        Ok(())
    }
}

fn hold(tick: i64, value: f32) -> ExprBreakpoint {
    ExprBreakpoint {
        offset_ticks: Tick(tick),
        value,
        curve: SegmentCurve::Hold,
    }
}

struct CaptureClock<'a> {
    map: &'a RateMap,
    start: Tick,
    first_sample: u64,
    first_frame: i128,
    last_frame: i128,
}

impl CaptureClock<'_> {
    fn relative_tick(&self, sample: u64) -> CaptureResult<i64> {
        let delta = sample.checked_sub(self.first_sample).ok_or(TIME_LIMIT)?;
        if delta == 0 {
            return Ok(0);
        }
        let frame = self.first_frame + i128::from(delta);
        if frame > self.last_frame {
            return Err(TIME_LIMIT);
        }
        let right = self
            .map
            .ceil_tick_at_wide(frame)
            .clamp(i128::from(self.start.0), i128::from(MAX_TIME)) as i64;
        let left = (right - 1).max(self.start.0);
        let left_distance = frame - self.map.frame_at_wide(left);
        let right_distance = self.map.frame_at_wide(right) - frame;
        Ok(if left_distance < right_distance {
            left
        } else {
            right
        } - self.start.0)
    }
}

/// Clip-relative notes with fallback-engine gate timing, not bus-level pedal or hard Panic tails.
pub(super) fn captured_notes(
    events: &[CapturedMidiEvent],
    map: &RateMap,
    start: Tick,
) -> CaptureResult<Vec<CapturedNote>> {
    if !(0..MAX_TIME).contains(&start.0) {
        return Err(TIME_LIMIT);
    }
    if events.len() > DEFAULT_MIDI_CAPTURE_CAPACITY {
        return Err("这段演奏超出 MIDI 回溯容量。");
    }

    let mut input: Vec<_> = events
        .iter()
        .filter_map(|ev| Some((ev.sample_pos, Message::parse(ev.msg)?)))
        .collect();
    input.sort_by_key(|&(sample, _)| sample);
    let Some(first_sample) = input
        .iter()
        .find_map(|&(sample, msg)| matches!(msg, Message::On { .. }).then_some(sample))
    else {
        return Ok(Vec::new());
    };
    let clock = CaptureClock {
        map,
        start,
        first_sample,
        first_frame: map.frame_at_wide(start.0),
        last_frame: map.frame_at_wide(MAX_TIME),
    };
    let max_tick = MAX_TIME - start.0;
    let no_expression = NoteExpression {
        release_velocity: 0,
        ..NoteExpression::default()
    };
    let mut drafts: Vec<Draft> = Vec::new();
    let mut replay = Vec::with_capacity(input.len());
    let mut active = [None::<ActiveGate>; CHANNELS * KEYS];
    let mut count = [0; CHANNELS];
    let mut pedal = [false; CHANNELS];
    let mut tail = 0;
    for (sample, msg) in input {
        match msg {
            Message::On { slot, velocity } => {
                let tick = clock.relative_tick(sample)?;
                if tick >= max_tick {
                    return Err(TIME_LIMIT);
                }
                let row = drafts.len();
                if let Some(previous) = active[slot].replace(ActiveGate {
                    row,
                    deferred_velocity: None,
                }) {
                    drafts[previous.row].close(
                        tick,
                        max_tick,
                        previous.deferred_velocity.unwrap_or(0),
                    )?;
                } else {
                    count[slot / KEYS] += 1;
                }
                drafts.push(Draft {
                    note: NewNote {
                        start: Tick(tick),
                        length: Tick::ZERO,
                        key: (slot % KEYS) as u8,
                        velocity,
                    },
                    expr: no_expression.clone(),
                });
                tail = tail.max(tick);
                replay.push(Replay::Open { slot, row });
            }
            Message::Off { slot, velocity } => {
                let Some(gate) = active[slot] else { continue };
                if gate.deferred_velocity.is_some() {
                    continue;
                }
                let tick = clock.relative_tick(sample)?;
                tail = tail.max(tick);
                let ch = slot / KEYS;
                if pedal[ch] {
                    active[slot] = Some(ActiveGate {
                        deferred_velocity: Some(velocity),
                        ..gate
                    });
                } else {
                    active[slot] = None;
                    count[ch] -= 1;
                    drafts[gate.row].close(tick, max_tick, velocity)?;
                    replay.push(Replay::Close { slot });
                }
            }
            Message::Gate(control) => {
                let Some((first, end, deferred_only)) = control.close_scope(&mut pedal) else {
                    continue;
                };
                if count[first..end].iter().all(|&n| n == 0) {
                    continue;
                }
                let mut stop = None;
                for (slot, entry) in active
                    .iter_mut()
                    .enumerate()
                    .take(end * KEYS)
                    .skip(first * KEYS)
                {
                    let Some(gate) = *entry else { continue };
                    if deferred_only && gate.deferred_velocity.is_none() {
                        continue;
                    }
                    let tick = if let Some(tick) = stop {
                        tick
                    } else {
                        let tick = clock.relative_tick(sample)?;
                        stop = Some(tick);
                        tail = tail.max(tick);
                        tick
                    };
                    *entry = None;
                    count[slot / KEYS] -= 1;
                    drafts[gate.row].close(tick, max_tick, gate.deferred_velocity.unwrap_or(0))?;
                    replay.push(Replay::Close { slot });
                }
            }
            Message::Expression(change) => {
                let sounds = match change.target {
                    Target::Channel(ch) => count[ch] > 0,
                    Target::Key(slot) => active[slot].is_some(),
                };
                let tick = if sounds {
                    let tick = clock.relative_tick(sample)?;
                    tail = tail.max(tick + 1);
                    Some(tick)
                } else {
                    None
                };
                replay.push(Replay::Change { change, tick });
            }
        }
    }
    for gate in active.iter().flatten().copied() {
        let tick = tail.max(drafts[gate.row].note.start.0 + PPQ / 2);
        drafts[gate.row].close(tick, max_tick, gate.deferred_velocity.unwrap_or(0))?;
    }

    let mut active = [None::<usize>; CHANNELS * KEYS];
    let mut state = [[0.0; 3]; CHANNELS];
    for ev in replay {
        match ev {
            Replay::Open { slot, row } => {
                let [bend, pressure, timbre] = state[slot / KEYS];
                drafts[row].expr.pitch_bend_cents = bend;
                drafts[row].expr.pressure = pressure;
                drafts[row].expr.timbre = timbre;
                active[slot] = Some(row);
            }
            Replay::Close { slot } => active[slot] = None,
            Replay::Change {
                change:
                    Change {
                        target,
                        lane,
                        value,
                    },
                tick,
            } => match target {
                Target::Channel(ch) => {
                    state[ch][lane as usize] = value;
                    if let Some(tick) = tick {
                        for row in active[ch * KEYS..(ch + 1) * KEYS].iter().flatten().copied() {
                            drafts[row].change(tick, lane, value)?;
                        }
                    }
                }
                Target::Key(slot) => {
                    if let (Some(tick), Some(row)) = (tick, active[slot]) {
                        drafts[row].change(tick, lane, value)?;
                    }
                }
            },
        }
    }

    drafts.sort_by_key(|row| (row.note.start, row.note.key));
    drafts
        .into_iter()
        .map(|Draft { note, expr }| {
            if [
                &expr.pitch_envelope,
                &expr.pressure_envelope,
                &expr.timbre_envelope,
            ]
            .into_iter()
            .any(|points| points.len() > MAX_EXPR_BREAKPOINTS)
            {
                return Err(POINT_LIMIT);
            }
            Ok((note, (expr != no_expression).then_some(expr)))
        })
        .collect()
}

#[cfg(test)]
mod tests;
