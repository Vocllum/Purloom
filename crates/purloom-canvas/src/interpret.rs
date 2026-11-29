use purloom_core::{Tick, PPQ};

use crate::{Brush, Gesture, GestureSample, Harmony, NoteEvent, Stroke};

const MIN_VELOCITY: f32 = 0.15;
const REATTACK_PRESSURE: f32 = 0.15;
const LEGATO_BEATS_PER_SECOND: f32 = 2.0;
const STACCATO_BEATS_PER_SECOND: f32 = 16.0;
const STACCATO_GATE: f32 = 0.35;
const CHORD_VELOCITY: f32 = 0.8;
const OFFBEAT_VELOCITY: f32 = 0.7;
const SCATTER_SLOTS_PER_BEAT: i64 = 4;

pub(crate) fn interpret(stroke: &Stroke, harmony: Harmony) -> Vec<NoteEvent> {
    let gesture = stroke.gesture();
    let mut notes = match stroke.brush() {
        Brush::Melody { step, gate } => melody(gesture, harmony, step, gate),
        Brush::Chord { step, voices } => chords(gesture, harmony, step, voices),
        Brush::Scatter { density, spread } => {
            scatter(gesture, harmony, density, spread, stroke.id().0)
        }
        Brush::Pulse { step, accent_every } => pulse(gesture, harmony, step, accent_every),
    };
    notes.sort_by_key(|note| (note.start, note.pitch));
    notes
}

fn snap_tick_safe(tick: Tick, step: Tick) -> Tick {
    let step128 = i128::from(step.0);
    let snapped = (i128::from(tick.0) + step128 / 2).div_euclid(step128) * step128;
    if snapped > i128::from(i64::MAX) {
        Tick((i128::from(tick.0).div_euclid(step128) * step128) as i64)
    } else {
        Tick(snapped as i64)
    }
}

fn grid_steps(gesture: &Gesture, step: Tick) -> impl Iterator<Item = Tick> {
    let first = snap_tick_safe(gesture.start(), step);
    let last = gesture.end();
    let count = if first > last {
        1_i128
    } else {
        (i128::from(last.0) - i128::from(first.0)) / i128::from(step.0) + 1
    };
    let step128 = i128::from(step.0);
    let first128 = i128::from(first.0);
    (0..count).filter_map(move |index| {
        let tick = first128 + index * step128;
        i64::try_from(tick).ok().map(Tick)
    })
}

fn velocity(pressure: f32) -> f32 {
    MIN_VELOCITY + (1.0 - MIN_VELOCITY) * pressure
}

fn articulation(beats_per_second: Option<f32>) -> f32 {
    let Some(speed) = beats_per_second else {
        return 1.0;
    };
    if !speed.is_finite() {
        return 1.0;
    }
    let t = ((speed - LEGATO_BEATS_PER_SECOND)
        / (STACCATO_BEATS_PER_SECOND - LEGATO_BEATS_PER_SECOND))
        .clamp(0.0, 1.0);
    let eased = t * t * (3.0 - 2.0 * t);
    1.0 + (STACCATO_GATE - 1.0) * eased
}

fn gate_length(step: Tick, gate: f32, sample: &GestureSample) -> Tick {
    let raw = (step.0 as f64 * f64::from(gate) * f64::from(articulation(sample.beats_per_second)))
        .round();
    let length = if raw.is_finite() {
        raw.clamp(1.0, i64::MAX as f64) as i64
    } else {
        step.0.max(1)
    };
    Tick(length.max(step.0 / 8).max(1))
}

fn melody(gesture: &Gesture, harmony: Harmony, step: Tick, gate: f32) -> Vec<NoteEvent> {
    let mut notes: Vec<NoteEvent> = Vec::new();
    let mut previous_pressure = None;
    for time in grid_steps(gesture, step) {
        let sample = gesture.sample(time);
        let pitch = harmony.snap(sample.pitch);
        let length = gate_length(step, gate, &sample);
        let reattack = previous_pressure
            .is_some_and(|previous: f32| sample.pressure - previous >= REATTACK_PRESSURE);
        previous_pressure = Some(sample.pressure);
        match notes.last_mut() {
            Some(held) if held.pitch == pitch && !reattack => {
                held.length = Tick(
                    time.0
                        .saturating_sub(held.start.0)
                        .saturating_add(length.0)
                        .max(1),
                );
            }
            _ => notes.push(NoteEvent {
                start: time,
                length,
                pitch,
                velocity: velocity(sample.pressure),
            }),
        }
    }
    notes
}

struct ChordRun {
    start: Tick,
    end: Tick,
    root: u8,
    velocity: f32,
}

fn chords(gesture: &Gesture, harmony: Harmony, step: Tick, voices: u8) -> Vec<NoteEvent> {
    let mut runs: Vec<ChordRun> = Vec::new();
    for time in grid_steps(gesture, step) {
        let sample = gesture.sample(time);
        let root = harmony.snap(sample.pitch);
        let next_end = Tick(time.0.saturating_add(step.0));
        match runs.last_mut() {
            Some(run) if run.root == root => run.end = next_end,
            _ => runs.push(ChordRun {
                start: time,
                end: next_end,
                root,
                velocity: velocity(sample.pressure) * CHORD_VELOCITY,
            }),
        }
    }
    runs.iter()
        .flat_map(|run| {
            let length = Tick(run.end.0.saturating_sub(run.start.0).max(1));
            harmony
                .chord(run.root, voices)
                .into_iter()
                .map(move |pitch| NoteEvent {
                    start: run.start,
                    length,
                    pitch,
                    velocity: run.velocity,
                })
        })
        .collect()
}

fn scatter(
    gesture: &Gesture,
    harmony: Harmony,
    density: f32,
    spread: f32,
    seed: u64,
) -> Vec<NoteEvent> {
    let slot = Tick(PPQ / SCATTER_SLOTS_PER_BEAT);
    let mut random = SplitMix64(seed);
    let mut notes = Vec::new();
    let mut time = gesture.start().floor_to(slot);
    while time <= gesture.end() {
        let sample = gesture.sample(time);
        let chance = random.unit();
        let offset = random.unit() * 2.0 - 1.0;
        let accent = random.unit();
        let probability = (density / SCATTER_SLOTS_PER_BEAT as f32 * sample.pressure).min(1.0);
        if chance < probability {
            notes.push(NoteEvent {
                start: time,
                length: slot,
                pitch: harmony.snap(sample.pitch + offset * spread),
                velocity: velocity(sample.pressure * (0.6 + 0.4 * accent)),
            });
        }
        let Some(next) = time.0.checked_add(slot.0) else {
            break;
        };
        time = Tick(next);
    }
    notes
}

fn pulse(gesture: &Gesture, harmony: Harmony, step: Tick, accent_every: u8) -> Vec<NoteEvent> {
    let length = Tick((step.0 / 2).max(1));
    grid_steps(gesture, step)
        .map(|time| {
            let sample = gesture.sample(time);
            let accented = (time.0 / step.0) % i64::from(accent_every) == 0;
            let weight = if accented { 1.0 } else { OFFBEAT_VELOCITY };
            NoteEvent {
                start: time,
                length,
                pitch: harmony.snap(sample.pitch),
                velocity: velocity(sample.pressure) * weight,
            }
        })
        .collect()
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1_u64 << 24) as f32
    }
}
