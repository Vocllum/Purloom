mod common;
mod modsupport;

use modsupport::{build, call, def, note, silent, Case, Rng};
use purloom_devices::modulator::Tick;
use purloom_devices::EventKind::{AllNotesOff, AllSoundOff, NoteOff, NoteOn, Sustain, Trigger};
use purloom_devices::{Event, Frame, ModuleRuntime, PortIn, Rig, Slope};

type Gate<'a> = (&'a [Event], &'a [(usize, usize)]);

#[derive(Default, PartialEq)]
struct Played {
    gate: Vec<f32>,
    pitch: Vec<f32>,
    velocity: Vec<f32>,
}

fn play_on(module: &mut dyn ModuleRuntime, events: &[Event], (from, to): (usize, usize)) -> Played {
    let mut played = Played::default();
    let mut position = from;
    while position < to {
        let next_event = events
            .iter()
            .map(|e| e.frame)
            .filter(|f| *f > position as i64)
            .min();
        let end = (position / 32 * 32 + 32)
            .min(next_event.map_or(usize::MAX, |f| f as usize))
            .min(to);
        let here: Vec<Event> = events
            .iter()
            .filter(|e| e.frame == position as i64)
            .copied()
            .collect();
        let tick = (position % 32 == 0).then(|| Tick::free(32));
        let frame = Frame {
            frames: (end - position) as u32,
            offset: (position % 32) as u32,
            length: 32,
            tick,
            grid: position as i64,
        };
        let ins = [
            PortIn {
                events: &here,
                ..silent()
            },
            silent(),
            silent(),
            silent(),
        ];
        let out = call(module, frame, &ins, &[Slope::default()]);
        played.gate.extend(&out.audio[3]);
        played.pitch.resize(end - from, out.control[1]);
        played.velocity.resize(end - from, out.control[2]);
        position = end;
    }
    played
}

fn play(events: &[Event], frames: usize) -> Played {
    play_on(
        build(&def("purloom.note"), 48_000, &[8.0]).as_mut(),
        events,
        (0, frames),
    )
}

fn naive(events: &[Event], frames: usize) -> Played {
    let (mut key, mut velocity, mut gate) = (0u8, 0.0f32, false);
    let mut played = Played::default();
    for f in 0..frames {
        let (before, mut on) = (gate, false);
        for e in events.iter().filter(|e| e.frame == f as i64) {
            match e.kind {
                NoteOn => (key, velocity, gate, on) = (e.key, e.value.clamp(0.0, 1.0), true, true),
                NoteOff => gate = false,
                _ => {}
            }
        }
        played
            .gate
            .push(f32::from(u8::from(gate && !(on && before))));
        played.pitch.push(f32::from(key));
        played.velocity.push(velocity);
    }
    played
}

#[test]
fn the_gate_is_one_from_the_note_on_frame_to_the_note_off_frame() {
    let on = |frame, key| note(frame, NoteOn, key, 0.5);
    let off = |frame, key| note(frame, NoteOff, key, 0.0);
    let cases: [Gate<'_>; 6] = [
        (&[on(100, 60), off(300, 60)], &[(100, 300)]),
        (&[on(200, 60), off(200, 60)], &[]),
        (&[off(50, 60), on(100, 60)], &[(100, 600)]),
        (&[on(100, 60), on(150, 62)], &[(100, 150), (151, 600)]),
        (
            &[on(40, 60), off(100, 60), on(100, 62)],
            &[(40, 100), (101, 600)],
        ),
        (
            &[on(32, 60), off(33, 60), on(64, 61), off(65, 61)],
            &[(32, 33), (64, 65)],
        ),
    ];
    for (events, spans) in cases {
        let want = |f: usize| f32::from(u8::from(spans.iter().any(|(a, b)| (*a..*b).contains(&f))));
        let gate = play(events, 600).gate;
        assert!(
            gate.iter().enumerate().all(|(f, g)| *g == want(f)),
            "{events:?}"
        );
    }
}

#[test]
fn pitch_and_velocity_hold_the_last_note_on_and_every_other_event_kind_is_ignored() {
    let mut events = vec![
        note(100, NoteOn, 0, 0.0),
        note(200, NoteOff, 0, 0.0),
        note(300, NoteOn, 127, 1.0),
    ];
    for (i, kind) in [Sustain, AllNotesOff, AllSoundOff, Trigger]
        .into_iter()
        .enumerate()
    {
        events.push(note(150 + 40 * i as i64, kind, 99, 1.0));
    }
    events.sort_by_key(|e| e.frame);
    let played = play(&events, 500);
    assert_eq!(
        (
            played.pitch[99],
            played.pitch[250],
            played.pitch[299],
            played.pitch[300]
        ),
        (0.0, 0.0, 0.0, 127.0)
    );
    assert_eq!((played.velocity[250], played.velocity[300]), (0.0, 1.0));
    let want = |f: usize| f32::from(u8::from((100..200).contains(&f) || f >= 300));
    assert!(played.gate.iter().enumerate().all(|(f, g)| *g == want(f)));
    for (value, want) in [
        (f32::NAN, 0.0),
        (-1.0, 0.0),
        (5.0, 1.0),
        (f32::INFINITY, 1.0),
        (0.25, 0.25),
    ] {
        let played = play(&[note(10, NoteOn, 255, value)], 40);
        assert_eq!(
            (played.pitch[20], played.velocity[20]),
            (255.0, want),
            "{value}"
        );
    }
}

#[test]
fn sustain_all_notes_off_all_sound_off_and_trigger_leave_a_held_note_alone() {
    let mut events = vec![note(10, NoteOn, 60, 0.5)];
    for (i, kind) in [Sustain, AllNotesOff, AllSoundOff, Trigger]
        .into_iter()
        .enumerate()
    {
        events.push(note(100 + 40 * i as i64, kind, 99, 1.0));
        events.push(note(300 + 40 * i as i64, kind, 99, 0.0));
    }
    events.sort_by_key(|e| e.frame);
    let played = play(&events, 600);
    let held = |f: usize| f32::from(u8::from(f >= 10));
    assert!(played.gate.iter().enumerate().all(|(f, g)| *g == held(f)));
    assert!(played.pitch[10..].iter().all(|p| *p == 60.0));
    assert!(played.velocity[10..].iter().all(|v| *v == 0.5));
}

#[test]
fn random_event_lists_match_the_frame_by_frame_oracle_at_any_cut() {
    let mut rng = Rng::new(0x4E4F_5445);
    for _ in 0..40 {
        let mut events: Vec<Event> = (0..30)
            .map(|_| {
                let kind = [NoteOn, NoteOff, NoteOff, Sustain, Trigger][rng.below(5)];
                note(
                    rng.below(2000) as i64,
                    kind,
                    rng.below(128) as u8,
                    rng.unit() as f32,
                )
            })
            .collect();
        events.sort_by_key(|e| e.frame);
        assert!(play(&events, 2000) == naive(&events, 2000));
    }
}

#[test]
fn active_follows_the_gate_and_reset_and_adopt_move_the_note_state() {
    let mut module = build(&def("purloom.note"), 48_000, &[8.0]);
    assert!(!module.active() && module.tail_frames() == 0);
    play_on(module.as_mut(), &[note(0, NoteOn, 64, 0.25)], (0, 32));
    assert!(module.active());
    let mut next = build(&def("purloom.note"), 48_000, &[8.0]);
    assert!(next.adopt(&mut *module) && next.active());
    let carried = play_on(next.as_mut(), &[], (32, 64));
    assert_eq!(
        (carried.gate[0], carried.pitch[31], carried.velocity[31]),
        (1.0, 64.0, 0.25)
    );
    next.reset();
    let cleared = play_on(next.as_mut(), &[], (64, 96));
    assert_eq!(
        (
            next.active(),
            cleared.gate[0],
            cleared.pitch[31],
            cleared.velocity[31]
        ),
        (false, 0.0, 0.0, 0.0)
    );
}

#[test]
fn the_note_module_keeps_the_module_contract() {
    let mut events = vec![
        note(100, NoteOn, 60, 0.8),
        note(3000, NoteOff, 60, 0.0),
        note(3200, NoteOn, 72, 0.4),
    ];
    events.extend([note(500, NoteOn, 67, 1.0), note(1000, Sustain, 0, 1.0)]);
    let setup = |rig: &mut Rig| events.iter().for_each(|e| rig.push_event(0, *e));
    let burst = |rig: &mut Rig| {
        rig.push_event(0, note(10, NoteOn, 255, f32::NAN));
        rig.push_event(0, note(20, NoteOn, 1, f32::INFINITY));
    };
    Case::new(def("purloom.note"), 4000, &setup)
        .burst(&burst, 0)
        .stateful()
        .check();
}
