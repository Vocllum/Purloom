use purloom_core::{ClipId, NoteClip, Project, RateMap, Tick, TrackId};
use purloom_devices::EventKind;

use crate::arm::LIVE_NOTE_BIT;
use crate::plan::{EventTable, PlanNoteEvent, MAX_PLAN_FRAMES};

pub(super) const MAX_TABLE_EVENTS: usize = 4_000_000;

struct Gate {
    on: i64,
    off: i64,
    note: u64,
    key: u8,
    velocity: f32,
}

pub fn compile_events(project: &Project, rates: &RateMap, track: TrackId) -> EventTable {
    compile_events_within(project, rates, track, MAX_TABLE_EVENTS).0
}

/// The table and whether the latest notes were left out because it would hold more than `limit` events.
#[doc(hidden)]
pub fn compile_events_within(
    project: &Project,
    rates: &RateMap,
    track: TrackId,
    limit: usize,
) -> (EventTable, bool) {
    let take_ranges: Vec<(Tick, Tick, ClipId)> = project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track)
        .flat_map(|lane| lane.active_ranges.iter().copied())
        .collect();
    let mut gates = Vec::new();
    for clip in project.track_note_clips(track) {
        if take_ranges.iter().any(|&(_, _, id)| id == clip.id) {
            for &(r_start, r_end, r_clip) in &take_ranges {
                if r_clip == clip.id && r_end > r_start {
                    extend_gates_range(&mut gates, rates, clip, r_start, r_end);
                }
            }
        } else {
            extend_gates(&mut gates, rates, clip);
        }
    }
    event_table(gates, limit)
}

pub(super) fn compile_launcher_notes(
    clip: &NoteClip,
    rates: &RateMap,
    limit: usize,
) -> (EventTable, bool) {
    let mut gates = Vec::with_capacity(clip.notes().len());
    extend_gates(&mut gates, rates, clip);
    event_table(gates, limit)
}

fn event_table(mut gates: Vec<Gate>, limit: usize) -> (EventTable, bool) {
    let cut = gates.len() > limit / 2;
    if cut {
        gates.sort_unstable_by_key(|gate| (gate.on, gate.note));
        gates.truncate(limit / 2);
    }
    let mut events = Vec::with_capacity(gates.len() * 2);
    for gate in &gates {
        let (key, velocity) = (gate.key, gate.velocity);
        events.push(PlanNoteEvent {
            frame: gate.on,
            kind: EventKind::NoteOn,
            note: gate.note,
            key,
            velocity,
        });
        events.push(PlanNoteEvent {
            frame: gate.off,
            kind: EventKind::NoteOff,
            note: gate.note,
            key,
            velocity: 0.0,
        });
    }
    events.sort_unstable_by_key(|event| (event.frame, event.kind == EventKind::NoteOn, event.note));
    let mut offs: Vec<(u64, i64)> = gates.iter().map(|gate| (gate.note, gate.off)).collect();
    offs.sort_unstable();
    let table = EventTable {
        events: events.into_boxed_slice(),
        offs: offs.into_boxed_slice(),
    };
    (table, cut)
}

fn extend_gates(gates: &mut Vec<Gate>, rates: &RateMap, clip: &NoteClip) {
    let clip_end = clip.start.0.saturating_add(clip.length.0);
    extend_gates_range(gates, rates, clip, clip.start, Tick(clip_end));
}

fn extend_gates_range(
    gates: &mut Vec<Gate>,
    rates: &RateMap,
    clip: &NoteClip,
    window_start: Tick,
    window_end: Tick,
) {
    let clip_end = clip.start.0.saturating_add(clip.length.0).min(window_end.0);
    let inside = clip
        .notes()
        .iter()
        .take_while(|note| note.start.0 < clip.length.0);
    for note in inside.filter(|note| note.id.0 & LIVE_NOTE_BIT == 0) {
        let start = clip.start.0.saturating_add(note.start.0);
        let stop = start.saturating_add(note.length.0).min(clip_end);
        let start = start.max(window_start.0);
        if stop <= start {
            continue;
        }
        let on = rates.frame_at(Tick(start));
        if on >= MAX_PLAN_FRAMES {
            continue;
        }
        let off = rates.frame_at(Tick(stop)).clamp(on + 1, MAX_PLAN_FRAMES);
        gates.push(Gate {
            on,
            off,
            note: note.id.0,
            key: note.key,
            velocity: f32::from(note.velocity) / 127.0,
        });
    }
}
