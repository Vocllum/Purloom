mod graph_common;

use graph_common::{fixed, flat, node, wire, with, Host, ROOT};
use purloom_devices::{Event, EventKind, ModuleRegistry};
use purloom_engine::{GraphPlan, ROOT_AUDIO_OUT, ROOT_NOTES, STEAL_FADE_FRAMES};

const RATE: u32 = 48_000;
const STEAL: i64 = 256;
const HANDOFF: i64 = STEAL + STEAL_FADE_FRAMES as i64;
const WINDOW: usize = RATE as usize / 10;
const FRAMES: usize = RATE as usize / 5;

fn note(kind: EventKind, frame: i64, note: u64, key: u8, value: f32) -> Event {
    Event {
        kind,
        frame,
        note,
        key,
        value,
    }
}

fn on(frame: i64, id: u64, key: u8) -> Event {
    note(EventKind::NoteOn, frame, id, key, 0.8)
}

fn bend(frame: i64, id: u64, key: u8, cents: f32) -> Event {
    note(EventKind::PitchBend, frame, id, key, cents)
}

fn render(events: &[Event], block: usize) -> Vec<f32> {
    let graph = flat(
        vec![
            with(node(1, "purloom.note"), "voices", 0.0),
            with(node(2, "purloom.osc"), "wave", 0.0),
            node(3, "purloom.vca"),
            node(4, "purloom.voice-sum"),
        ],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "events"), 1.0),
            wire(2, (Some(1), "pitch"), (Some(2), "pitch"), 1.0),
            wire(3, (Some(2), "out"), (Some(3), "in"), 1.0),
            wire(4, (Some(1), "gate"), (Some(3), "gain"), 1.0),
            wire(5, (Some(3), "out"), (Some(4), "in"), 1.0),
            wire(6, (Some(4), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &ModuleRegistry::builtin(), RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    let mut host = Host::new(built.plan, RATE);
    let pcm = host.render(&vec![[0.0; 2]; FRAMES], events, &fixed(block, FRAMES));
    let stats = host.plan.stats();
    assert_eq!(
        (stats.steals, stats.max_active_voices, stats.sanitized),
        (1, 1, 0)
    );
    pcm.into_iter().map(|s| s[0]).collect()
}

fn audible_hz(pcm: &[f32], after: i64) -> usize {
    let start = after as usize + 128;
    let samples = &pcm[start..start + WINDOW];
    assert!(samples.iter().any(|x| *x > 0.1) && samples.iter().any(|x| *x < -0.1));
    let rises = samples
        .windows(2)
        .filter(|p| p[0] < 0.0 && p[1] >= 0.0)
        .count();
    rises * 10
}

fn delta(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

#[test]
fn the_stolen_note_starts_at_its_latest_pending_bend_without_bending_the_old_voice() {
    let old = on(0, 1, 57);
    let new = on(STEAL, 2, 69);
    for block in [13, 257] {
        let unbent = render(&[old, new], block);
        let octave = render(&[old, on(STEAL, 2, 81)], block);
        assert!(audible_hz(&unbent, HANDOFF).abs_diff(440) <= 10);
        assert!(audible_hz(&octave, HANDOFF).abs_diff(880) <= 10);

        for updates_during_fade in [false, true] {
            let initial = if updates_during_fade { 700.0 } else { 1200.0 };
            let mut events = vec![old, bend(STEAL, 2, 69, initial), new];
            if updates_during_fade {
                events.push(bend(STEAL + 13, 2, 69, 1200.0));
            }
            let heard = render(&events, block);
            let fade_end = HANDOFF as usize;
            assert!(
                delta(&heard[..fade_end], &unbent[..fade_end]) < 1e-6,
                "the outgoing voice was bent"
            );
            let hz = audible_hz(&heard, HANDOFF);
            assert!(
                hz.abs_diff(880) <= 10,
                "pending bend lost: got {hz} Hz with block {block}, extra update {updates_during_fade}"
            );
            assert!(
                delta(&heard[fade_end..], &octave[fade_end..]) < 1e-5,
                "bend did not take effect at voice start"
            );
        }
    }
}

#[test]
fn the_last_bend_on_the_handoff_frame_determines_the_first_sample_of_the_new_voice() {
    let old = on(0, 1, 57);
    let mut events = vec![
        old,
        on(STEAL, 2, 69),
        bend(STEAL, 2, 69, 100.0),
        note(EventKind::Timbre, STEAL, 2, 69, 0.5),
        note(EventKind::Pressure, STEAL, 2, 69, 0.25),
    ];
    for value in [200., 300., 400., 700., 1200.] {
        events.push(bend(HANDOFF, 2, 69, value));
    }
    for block in [13, 257] {
        let actual = render(&events, block);
        let expected = render(&[old, on(STEAL, 2, 81)], block);
        let hz = audible_hz(&actual, HANDOFF);
        assert!(hz.abs_diff(880) <= 10, "late bend lost: got {hz} Hz");
        assert!(delta(&actual, &expected) < 1e-5);
    }
}

#[test]
fn a_handoff_with_triggers_and_two_initial_lanes_keeps_the_first_attack_bend() {
    let old = on(0, 1, 57);
    let mut events = vec![
        old,
        on(STEAL, 2, 69),
        note(EventKind::Timbre, STEAL, 2, 69, 0.5),
        note(EventKind::Pressure, STEAL, 2, 69, 0.25),
    ];
    events.extend([note(EventKind::Trigger, HANDOFF, 0, 0, 1.0); 5]);
    events.push(bend(HANDOFF, 2, 69, 1200.0));
    for block in [13, 257] {
        let actual = render(&events, block);
        let expected = render(&[old, on(STEAL, 2, 81)], block);
        let hz = audible_hz(&actual, HANDOFF);
        assert!(
            hz.abs_diff(880) <= 10,
            "first bend lost at full load: {hz} Hz"
        );
        assert!(delta(&actual, &expected) < 1e-5);
    }
}

#[test]
fn a_cancelled_or_replaced_pending_bend_does_not_change_the_successor() {
    for block in [13, 257] {
        for cancel in [false, true] {
            let mut events = vec![
                on(0, 1, 57),
                on(STEAL, 2, 76),
                bend(STEAL + 5, 2, 76, 1200.0),
            ];
            let successor = if cancel {
                events.push(note(EventKind::NoteOff, STEAL + 15, 2, 76, 0.0));
                HANDOFF + 80
            } else {
                STEAL + 23
            };
            events.push(on(successor, 3, 69));
            events.push(bend(successor + 7, 2, 76, -1200.0));
            let clean: Vec<_> = events
                .iter()
                .copied()
                .filter(|event| event.kind != EventKind::PitchBend)
                .collect();
            let (heard, expected) = (render(&events, block), render(&clean, block));
            assert!(
                delta(&heard, &expected) < 1e-6,
                "abandoned bend leaked: cancel={cancel}, block={block}"
            );
            if cancel {
                assert!(heard[HANDOFF as usize..successor as usize]
                    .iter()
                    .all(|s| *s == 0.0));
            }
            assert!(audible_hz(&heard, successor.max(HANDOFF)).abs_diff(440) <= 10);
        }
    }
}
