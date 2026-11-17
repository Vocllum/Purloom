mod compile_common;
mod instrument_common;

use std::collections::BTreeSet;

use compile_common::SplitMix;
use instrument_common::{gate_events, sorted};
use purloom_core::NoteId;
use purloom_devices::{Event, EventKind};
use purloom_engine::{
    fill_feed, BeatMap, EventTable, PlanNoteEvent, RunAt, EVENT_CAP_GLOBAL, LIVE_NOTE_BIT,
};

struct Case {
    events: Vec<PlanNoteEvent>,
    staged: Vec<Event>,
    timeline: i64,
    grid: i64,
    frames: usize,
    playing: bool,
    capacity: usize,
}

fn random_case(rng: &mut SplitMix, timeline: i64) -> Case {
    let frames = rng.between(1, 300) as usize;
    let hot = [
        timeline,
        timeline.saturating_add(rng.between(0, frames as i64 - 1)),
        timeline.saturating_add(rng.between(0, frames as i64 - 1)),
    ];
    let mut events = Vec::new();
    for note in 0..rng.pick(&[0_u64, 3, 40, 200, 600, 2_000]) {
        let on = if rng.chance(1, 2) {
            rng.pick(&hot)
        } else {
            timeline.saturating_add(rng.between(-40, frames as i64 + 40))
        };
        let off = on.saturating_add(rng.between(1, 60));
        let key = rng.below(128) as u8;
        events.extend(gate_events(NoteId(note), (key, 100), on, off));
    }
    let kinds = [
        EventKind::NoteOn,
        EventKind::NoteOff,
        EventKind::Sustain,
        EventKind::AllNotesOff,
    ];
    let staged = (0..rng.pick(&[0, 1, 3, 12]))
        .map(|serial| Event {
            frame: rng.pick(&[0, 0, 0, 1, 2]),
            kind: rng.pick(&kinds),
            note: LIVE_NOTE_BIT | serial,
            key: rng.below(128) as u8,
            value: 0.5,
        })
        .collect();
    Case {
        events: sorted(events),
        staged,
        timeline,
        grid: rng.between(0, 100_000),
        frames,
        playing: rng.chance(7, 8),
        capacity: rng.pick(&[1, 2, 7, 16, 64, 512]),
    }
}

fn grid(case: &Case, frame: i64) -> i64 {
    case.grid
        .saturating_add(frame.saturating_sub(case.timeline))
}

fn rank(event: &Event) -> (i64, bool) {
    (event.frame, event.kind == EventKind::NoteOn)
}

fn expected(case: &Case, limit: usize) -> (Vec<Event>, u64, usize) {
    let until = case.timeline.saturating_add(case.frames as i64);
    let inside = |event: &&PlanNoteEvent| event.frame >= case.timeline && event.frame < until;
    let window: Vec<&PlanNoteEvent> = case.events.iter().filter(inside).collect();
    let clip: Vec<Event> = if case.playing {
        window
            .iter()
            .map(|event| Event {
                frame: grid(case, event.frame),
                kind: event.kind,
                note: event.note,
                key: event.key,
                value: event.velocity,
            })
            .collect()
    } else {
        Vec::new()
    };
    let live: Vec<Event> = case
        .staged
        .iter()
        .filter(|event| event.frame == 0)
        .map(|event| Event {
            frame: case.grid,
            ..*event
        })
        .collect();
    let mut merged = Vec::new();
    let (mut from_clip, mut from_live) = (clip.iter().peekable(), live.iter().peekable());
    while let Some(next) = match (from_clip.peek(), from_live.peek()) {
        (Some(c), Some(l)) if rank(c) <= rank(l) => from_clip.next(),
        (Some(_), None) => from_clip.next(),
        (_, Some(_)) => from_live.next(),
        (None, None) => None,
    } {
        merged.push(*next);
    }
    let ends = merged
        .iter()
        .filter(|event| event.kind != EventKind::NoteOn)
        .count();
    let (mut ends_left, mut starts_left) = (ends.min(limit), limit.saturating_sub(ends));
    let mut fed = Vec::new();
    for event in &merged {
        let room = if event.kind == EventKind::NoteOn {
            &mut starts_left
        } else {
            &mut ends_left
        };
        if *room > 0 {
            *room -= 1;
            fed.push(*event);
        }
    }
    let frames_held = if case.playing {
        window
            .iter()
            .map(|event| event.frame)
            .collect::<BTreeSet<_>>()
            .len()
    } else {
        0
    };
    let lost = (merged.len() - fed.len()) as u64;
    (fed, lost, frames_held)
}

#[test]
fn the_feed_keeps_every_end_and_gives_the_starts_the_rest_in_frame_order() {
    let mut rng = SplitMix(0x5EED_FEED);
    let beats = BeatMap::new(Vec::new());
    let (mut overflowed, mut tied) = (0, 0);
    for round in 0..900 {
        let timeline = match round % 5 {
            0 => i64::MAX - 100,
            1 => i64::MIN + 100,
            _ => rng.between(0, 5_000),
        };
        let case = random_case(&mut rng, timeline);
        let table = EventTable {
            events: case.events.clone().into_boxed_slice(),
            offs: Box::default(),
        };
        let at = RunAt {
            frame: case.grid,
            timeline: case.timeline,
            playing: case.playing,
            restart: false,
            anchor_end: i64::MAX,
            beats: &beats,
        };
        let mut feed: Vec<Event> = Vec::with_capacity(case.capacity);
        let capacity = feed.capacity();
        let limit = capacity.min(EVENT_CAP_GLOBAL);
        let mut staged = case.staged.clone();
        let mut steps = 0;
        let dropped = fill_feed(&table, &mut feed, &mut staged, &at, case.frames, &mut steps);
        let (fed, lost, frames_held) = expected(&case, limit);
        assert_eq!((&feed, dropped), (&fed, lost), "round {round}");
        assert_eq!(feed.capacity(), capacity, "round {round}");
        let later: Vec<Event> = case
            .staged
            .iter()
            .filter(|event| event.frame > 0)
            .map(|event| Event {
                frame: event.frame - 1,
                ..*event
            })
            .collect();
        assert_eq!(staged, later, "round {round}");
        let due = case.staged.iter().filter(|event| event.frame == 0).count();
        let bound = (limit + 3 * frames_held + due) as u64;
        assert!(steps <= bound, "round {round}: {steps} steps over {bound}");
        overflowed += usize::from(lost > 0);
        tied += usize::from(due > 0 && frames_held > 0 && fed.len() > 1);
    }
    assert!(overflowed > 150 && tied > 150, "{overflowed} {tied}");
}
