mod graph_common;
mod graph_voices_common;

use graph_common::SplitMix64;
use graph_voices_common::{
    all_notes_off, all_sound_off, host, instrument, logged, logging, off, on, pedal, poly,
    render_mono, trigger,
};
use purloom_devices::{Event, EventKind};

#[derive(Clone, Copy, PartialEq)]
enum St {
    Free,
    Held,
    Released,
    Stealing,
}

#[derive(Clone, Copy)]
struct V {
    st: St,
    note: u64,
    serial: u64,
    sustained: bool,
    pending: Option<(u64, u8)>,
    since: i64,
    gate: bool,
    level: f32,
    env: f32,
}

struct Model {
    voices: Vec<V>,
    pedal: bool,
    serial: u64,
    release: f32,
    tail: i64,
    accepted: u32,
    steals: u64,
    dropped: u64,
}

impl Model {
    fn new(voices: usize, release: f32, tail: i64) -> Self {
        let idle = V {
            st: St::Free,
            note: 0,
            serial: 0,
            sustained: false,
            pending: None,
            since: 0,
            gate: false,
            level: 0.0,
            env: 0.0,
        };
        Self {
            voices: vec![idle; voices],
            pedal: false,
            serial: 0,
            release,
            tail,
            accepted: 0,
            steals: 0,
            dropped: 0,
        }
    }

    fn start(&mut self, at: usize, note: u64, key: u8, now: i64) {
        let v = &mut self.voices[at];
        v.st = St::Held;
        (v.note, v.sustained, v.pending, v.since) = (note, false, None, now);
        (v.gate, v.level, v.env) = (true, f32::from(key) * 0.01, 0.0);
    }

    fn release(&mut self, at: usize, now: i64) {
        let v = &mut self.voices[at];
        (v.st, v.sustained, v.since, v.gate) = (St::Released, false, now, false);
    }

    fn note_on(&mut self, note: u64, key: u8, now: i64) {
        if self.accepted >= 256 {
            self.dropped += 1;
            return;
        }
        self.accepted += 1;
        let duplicate = |v: &V| match v.st {
            St::Held => v.note == note,
            St::Stealing => v.pending.is_some_and(|p| p.0 == note),
            _ => false,
        };
        if self.voices.iter().any(duplicate) {
            return;
        }
        self.serial += 1;
        let serial = self.serial;
        let oldest = |m: &Model, st: St| {
            let of = m.voices.iter().enumerate().filter(|(_, v)| v.st == st);
            of.min_by_key(|(_, v)| v.serial).map(|(i, _)| i)
        };
        let free = self.voices.iter().position(|v| v.st == St::Free);
        if let Some(at) = free {
            self.start(at, note, key, now);
            self.voices[at].serial = serial;
        } else if let Some(at) = oldest(self, St::Released).or_else(|| oldest(self, St::Held)) {
            let v = &mut self.voices[at];
            (v.st, v.pending, v.serial, v.sustained, v.since) =
                (St::Stealing, Some((note, key)), serial, false, now);
            self.steals += 1;
        } else if let Some(at) = oldest(self, St::Stealing) {
            let replaced = self.voices[at].pending.replace((note, key)).is_some();
            (self.voices[at].serial, self.voices[at].sustained) = (serial, false);
            self.dropped += u64::from(replaced);
        }
    }

    fn apply(&mut self, e: &Event, now: i64) {
        match e.kind {
            EventKind::NoteOff => {
                let held = |v: &V| match v.st {
                    St::Held => v.note == e.note,
                    St::Stealing => v.pending.is_some_and(|p| p.0 == e.note),
                    _ => false,
                };
                let Some(at) = self.voices.iter().position(held) else {
                    return;
                };
                if self.pedal {
                    self.voices[at].sustained = true;
                } else if self.voices[at].st == St::Stealing {
                    self.voices[at].pending = None;
                } else {
                    self.release(at, now);
                }
            }
            EventKind::Sustain => {
                self.pedal = e.value >= 0.5;
                for at in 0..self.voices.len() {
                    if self.pedal || !self.voices[at].sustained {
                        continue;
                    }
                    if self.voices[at].st == St::Stealing {
                        (self.voices[at].pending, self.voices[at].sustained) = (None, false);
                    } else {
                        self.release(at, now);
                    }
                }
            }
            EventKind::AllNotesOff => {
                for at in 0..self.voices.len() {
                    match self.voices[at].st {
                        St::Held => self.release(at, now),
                        St::Stealing => {
                            (self.voices[at].pending, self.voices[at].sustained) = (None, false);
                        }
                        _ => {}
                    }
                }
            }
            EventKind::AllSoundOff => {
                for v in &mut self.voices {
                    (v.pending, v.sustained) = (None, false);
                    if matches!(v.st, St::Held | St::Released) {
                        (v.st, v.since) = (St::Stealing, now);
                    }
                }
            }
            _ => {}
        }
    }

    fn run(&mut self, events: &[Event], frames: usize, block: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for t in 0..frames as i64 {
            if t % block as i64 == 0 {
                self.accepted = 0;
            }
            for at in 0..self.voices.len() {
                let v = self.voices[at];
                if v.st == St::Stealing && t >= v.since + 64 {
                    match v.pending {
                        Some((note, key)) => {
                            self.start(at, note, key, t);
                            self.voices[at].sustained = v.sustained;
                        }
                        None => self.voices[at].st = St::Free,
                    }
                }
            }
            for v in self.voices.iter_mut() {
                let idle = v.env <= 1e-3 || t - v.since >= self.tail;
                if t % 32 == 0 && v.st == St::Released && idle {
                    v.st = St::Free;
                }
            }
            let now: Vec<&Event> = events.iter().filter(|e| e.frame == t).collect();
            let follows_its_start = |i: usize| {
                let earlier = &now[..i];
                let start = |p: &&&Event| p.kind == EventKind::NoteOn && p.note == now[i].note;
                now[i].kind == EventKind::NoteOff && earlier.iter().any(|p| start(&p))
            };
            for (i, e) in now.iter().enumerate() {
                if e.kind != EventKind::NoteOn && !follows_its_start(i) {
                    self.apply(e, t);
                }
            }
            for (i, e) in now.iter().enumerate() {
                if e.kind == EventKind::NoteOn {
                    self.note_on(e.note, e.key, t);
                } else if follows_its_start(i) {
                    self.apply(e, t);
                }
            }
            let mut sum = 0.0f32;
            for v in self.voices.iter_mut().filter(|v| v.st != St::Free) {
                v.env = if v.gate { 1.0 } else { v.env * self.release };
                let sample = v.level * v.env;
                if v.st == St::Stealing {
                    let gain = (63 - (t - v.since).clamp(-1, 64)) as f32 / 64.0;
                    sum += sample * 1.0 * gain.max(0.0);
                } else {
                    sum += sample * 1.0;
                }
            }
            out.push(if sum.abs() < 1e-30 { 0.0 } else { sum });
        }
        out
    }
}

type Shape = (f64, f64);

fn check(voices: u32, shape: Shape, events: &[Event], run: (usize, usize)) -> (Model, Vec<f32>) {
    let ((release, tail), (frames, block)) = (shape, run);
    let graph = instrument(poly(1, voices), release, tail);
    let mut host = host(&graph, 48_000);
    let heard = render_mono(&mut host, events, frames, block);
    let mut model = Model::new(voices as usize, release as f32, tail as i64);
    let expected = model.run(events, frames, block);
    let bad = heard
        .iter()
        .zip(&expected)
        .position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(bad, None, "first mismatch at {bad:?}");
    assert!(heard.iter().any(|x| *x != 0.0));
    let stats = host.plan.stats();
    assert_eq!(
        (stats.steals, stats.dropped_events),
        (model.steals, model.dropped)
    );
    (model, heard)
}

#[test]
fn the_voice_assignment_follows_lowest_free_then_oldest_released_then_oldest_held() {
    let graph = instrument(logging(101, 3), 1.0, 100_000.0);
    let mut host = host(&graph, 48_000);
    let events = [
        on(10, 1, 60),
        on(20, 2, 62),
        on(30, 3, 64),
        off(40, 2),
        off(41, 1),
        on(100, 4, 65),
        on(110, 5, 67),
        on(120, 6, 69),
    ];
    render_mono(&mut host, &events, 400, 400);
    let mut rows: Vec<(u16, &str, i64, f64)> = (logged(101).iter())
        .filter(|r| r.2 != "other")
        .map(|r| (r.1, r.2, r.3, r.4))
        .collect();
    let table = [
        (0, "on", 10, 1.0),
        (1, "on", 20, 2.0),
        (2, "on", 30, 3.0),
        (1, "off", 40, 2.0),
        (0, "off", 41, 1.0),
        (0, "on", 164, 4.0),
        (1, "on", 174, 5.0),
        (2, "on", 184, 6.0),
    ];
    rows.sort_by_key(|r| (r.2, r.0));
    assert_eq!(rows, table);
}

#[test]
fn a_steal_fades_the_old_note_over_64_frames_then_starts_the_new_one() {
    let events = [on(10, 1, 50), on(100, 2, 70)];
    let (model, heard) = check(1, (0.9, 0.0), &events, (400, 400));
    assert_eq!(model.steals, 1);
    assert!((heard[99] - 0.5).abs() < 1e-6);
    assert!((heard[100] - 0.5 * 63.0 / 64.0).abs() < 1e-6);
    assert!((heard[163] - 0.0).abs() < 1e-6);
    assert!((heard[164] - 0.7).abs() < 1e-6);
}

#[test]
fn sustain_pedal_all_notes_off_and_all_sound_off_follow_the_model() {
    let events = [
        pedal(5, true),
        on(10, 1, 50),
        on(12, 2, 52),
        off(30, 2),
        off(40, 1),
        off(300, 2),
        pedal(500, false),
        on(600, 3, 55),
        on(610, 4, 57),
        pedal(650, true),
        off(660, 3),
        all_notes_off(700),
        on(800, 5, 60),
        on(805, 6, 62),
        all_sound_off(900),
    ];
    for voices in [1, 2] {
        check(voices, (0.99, 400.0), &events, (1200, 1200));
    }
    let (_, heard) = check(3, (0.99, 400.0), &events, (1200, 1200));
    assert!((heard[100] - 1.02).abs() < 1e-5);
    assert!(heard[510] < heard[499] && heard[499] > 0.5);
    assert_eq!(heard[1000], 0.0);
}

#[test]
fn duplicate_unknown_simultaneous_and_reused_key_events_follow_the_model() {
    let events = [
        on(10, 1, 60),
        on(11, 1, 60),
        off(20, 9),
        on(30, 2, 60),
        off(60, 1),
        on(60, 3, 61),
        off(60, 3),
        on(200, 4, 62),
        off(201, 4),
        off(202, 4),
        on(300, 5, 64),
        on(310, 6, 66),
        on(320, 7, 68),
        off(321, 7),
        on(560, 8, 70),
        on(600, 8, 70),
        off(600, 8),
    ];
    for voices in [1, 2, 4] {
        check(voices, (0.9, 50.0), &events, (700, 700));
    }
}

#[test]
fn polyphony_one_eight_and_sixty_four_follow_the_model_on_seeded_sequences() {
    for (seed, voices, notes) in [
        (7u64, 1u32, 120u64),
        (11, 8, 120),
        (13, 64, 600),
        (17, 3, 120),
    ] {
        let mut rng = SplitMix64(seed);
        let mut events = Vec::new();
        for id in 1..=notes {
            let frame = rng.below(6_000) as i64;
            events.push(on(frame, id, 30 + rng.below(60) as u8));
            if rng.below(4) != 0 {
                events.push(off(frame + 1 + rng.below(900) as i64, id));
            }
        }
        let down = rng.below(3_000) as i64;
        events.push(pedal(down, true));
        events.push(pedal(down + 1 + rng.below(1_500) as i64, false));
        events.push(all_notes_off(5_500));
        events.sort_by_key(|e| e.frame);
        let (model, _) = check(voices, (0.995, 600.0), &events, (7_000, 700));
        assert!(voices != 64 || model.steals > 0, "seed {seed}");
    }
}

#[test]
fn a_flood_of_a_thousand_note_ons_in_one_block_accepts_at_most_256() {
    let events: Vec<Event> = (0..1000)
        .map(|i| on(5 + i / 100, 1 + i as u64, 40 + (i % 50) as u8))
        .collect();
    let (model, _) = check(8, (0.9, 0.0), &events, (1000, 1000));
    assert_eq!((model.steals, model.dropped), (8, 744 + 240));
}

#[test]
fn the_note_on_cap_never_drops_a_note_off_a_sustain_or_an_all_notes_off() {
    let flood: Vec<Event> = (0..300)
        .map(|i| on(10, 1 + i as u64, 40 + (i % 50) as u8))
        .collect();
    let tails = [
        vec![off(300, 250)],
        vec![pedal(100, true), off(150, 250), pedal(200, false)],
        vec![all_notes_off(300)],
    ];
    for tail in tails {
        let events = [flood.clone(), tail].concat();
        let (model, _) = check(8, (0.9, 50.0), &events, (500, 500));
        assert_eq!(model.dropped, 44 + 240);
    }
}

#[test]
fn a_cancelled_note_that_the_pedal_held_leaves_no_mark_on_the_freed_voice() {
    let events = [
        pedal(5, true),
        on(10, 1, 50),
        on(20, 2, 52),
        off(30, 2),
        all_notes_off(40),
        pedal(100, false),
        on(150, 3, 60),
    ];
    let (model, heard) = check(1, (0.9, 0.0), &events, (400, 400));
    assert_eq!(model.steals, 1);
    assert!((heard[200] - 0.6).abs() < 1e-6);
}

#[test]
fn a_trigger_after_a_note_on_flood_still_reaches_every_voice() {
    let graph = instrument(logging(951, 8), 0.9, 0.0);
    let mut events: Vec<Event> = (0..300).map(|i| on(10, 1 + i as u64, 60)).collect();
    events.push(trigger(300));
    render_mono(&mut host(&graph, 48_000), &events, 500, 500);
    assert_eq!(logged(951).iter().filter(|r| r.2 == "other").count(), 8);
}

#[test]
fn duplicates_count_toward_the_note_on_cap() {
    let mut repeats: Vec<Event> = (0..256).map(|_| on(10, 1, 60)).collect();
    repeats.push(on(10, 2, 62));
    let (model, heard) = check(4, (0.9, 0.0), &repeats, (200, 200));
    assert_eq!((model.dropped, model.steals), (1, 0));
    assert!((heard[100] - 0.6).abs() < 1e-6);
}

#[test]
fn the_voice_sum_adds_in_voice_order_in_f32() {
    let keys = [97u8, 3, 61, 29, 83, 11, 47, 71];
    let graph = instrument(poly(1, 8), 0.9, 0.0);
    let mut host = host(&graph, 48_000);
    let events: Vec<Event> = keys.iter().zip(1..).map(|(k, id)| on(0, id, *k)).collect();
    let heard = render_mono(&mut host, &events, 32, 32);
    let levels: Vec<f32> = keys.iter().map(|k| f32::from(*k) * 0.01).collect();
    let forward = levels.iter().fold(0.0f32, |sum, x| sum + x);
    let backward = levels.iter().rev().fold(0.0f32, |sum, x| sum + x);
    let exact: f64 = levels.iter().map(|x| f64::from(*x)).sum();
    assert_ne!(forward.to_bits(), backward.to_bits());
    assert_eq!(heard[0].to_bits(), forward.to_bits());
    assert!((f64::from(heard[0]) - exact).abs() < 1e-6);
}

#[test]
fn a_note_on_at_a_period_start_takes_the_voice_that_period_start_frees() {
    let (model, heard) = check(
        1,
        (0.5, 0.0),
        &[on(0, 1, 60), off(10, 1), on(64, 2, 70)],
        (200, 200),
    );
    assert_eq!(model.steals, 0);
    assert!((heard[64] - 0.7).abs() < 1e-6);
}

#[test]
fn the_note_on_cap_applies_to_every_run_call() {
    let flood = |start: i64, first: u64, key: u8| {
        (0..300).map(move |i| on(start, first + i, key + (i % 40) as u8))
    };
    let events: Vec<Event> = flood(10, 1, 40).chain(flood(70, 1_000, 80)).collect();
    let (model, _) = check(8, (0.9, 50.0), &events, (200, 64));
    assert!(model.dropped >= 88);
}

#[test]
fn all_sound_off_cancels_a_pending_note_on_and_the_voice_fades_to_silence() {
    let events = [on(10, 1, 50), on(100, 2, 70), all_sound_off(120)];
    let (_, heard) = check(1, (0.9, 0.0), &events, (400, 400));
    assert!(heard[100] > 0.4 && heard[300] == 0.0);
}
