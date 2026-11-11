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

fn grid_steps(gesture: &Gesture, step: Tick) -> impl Iterator<Item = Tick> {
    let first = gesture.start().snap(step);
    let last = gesture.end();
    let count = if first > last {
        1
    } else {
        (last.0 - first.0) / step.0 + 1
    };
    (0..count).map(move |index| Tick(first.0 + index * step.0))
}

fn velocity(pressure: f32) -> f32 {
    MIN_VELOCITY + (1.0 - MIN_VELOCITY) * pressure
}

fn articulation(beats_per_second: Option<f32>) -> f32 {
    let Some(speed) = beats_per_second else {
        return 1.0;
    };
    let t = ((speed - LEGATO_BEATS_PER_SECOND)
        / (STACCATO_BEATS_PER_SECOND - LEGATO_BEATS_PER_SECOND))
        .clamp(0.0, 1.0);
    let eased = t * t * (3.0 - 2.0 * t);
    1.0 + (STACCATO_GATE - 1.0) * eased
}

fn gate_length(step: Tick, gate: f32, sample: &GestureSample) -> Tick {
    let length = (step.0 as f32 * gate * articulation(sample.beats_per_second)).round() as i64;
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
                held.length = time - held.start + length;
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
        match runs.last_mut() {
            Some(run) if run.root == root => run.end = time + step,
            _ => runs.push(ChordRun {
                start: time,
                end: time + step,
                root,
                velocity: velocity(sample.pressure) * CHORD_VELOCITY,
            }),
        }
    }
    runs.iter()
        .flat_map(|run| {
            harmony
                .chord(run.root, voices)
                .into_iter()
                .map(move |pitch| NoteEvent {
                    start: run.start,
                    length: run.end - run.start,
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
        time = time + slot;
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
