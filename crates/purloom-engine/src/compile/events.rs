use std::collections::BTreeMap;

use purloom_core::{
    eval_curve_segment, ClipId, ExprBreakpoint, NoteClip, NoteExpression, Project, RateMap,
    SegmentCurve, Tick, TrackId,
};
use purloom_devices::modulator::CONTROL_FRAMES;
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
    release_velocity: f32,
}

fn deterministic_chance(note_id: u64, clip_id: u64) -> f32 {
    let mut x = note_id.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ clip_id;
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    ((x >> 40) as f32) / ((1u64 << 24) as f32)
}

fn selected_by_chance(note: u64, clip: ClipId, expression: Option<&NoteExpression>) -> bool {
    !expression.is_some_and(|expr| {
        expr.chance <= 0.0
            || (expr.chance < 1.0 && deterministic_chance(note, clip.0) >= expr.chance)
    })
}

fn note_take_windows(project: &Project, track: TrackId) -> BTreeMap<ClipId, Vec<(Tick, Tick)>> {
    let mut windows = BTreeMap::<ClipId, Vec<(Tick, Tick)>>::new();
    for lane in project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track)
    {
        if let Some(source) = lane
            .source_clip
            .filter(|&id| project.note_clip(id).is_some())
        {
            windows.entry(source).or_default();
        }
        for &(start, end, source) in &lane.active_ranges {
            if start < end && project.note_clip(source).is_some() {
                windows.entry(source).or_default().push((start, end));
            }
        }
    }
    for ranges in windows.values_mut() {
        ranges.sort_unstable();
        ranges.dedup_by(|next, previous| {
            if next.0 > previous.1 {
                return false;
            }
            previous.1 = previous.1.max(next.1);
            true
        });
    }
    windows
}

/// Omitted clips are ordinary; a present clip with no span is an unused take.
pub fn note_take_spans(
    project: &Project,
    rates: &RateMap,
    track: TrackId,
) -> BTreeMap<ClipId, Option<(Tick, Tick)>> {
    let windows = note_take_windows(project, track);
    if windows.is_empty() {
        return BTreeMap::new();
    }
    let limit = rates.ceil_tick_at(MAX_PLAN_FRAMES);
    let mut spans = BTreeMap::new();
    for (id, ranges) in windows {
        let Some(clip) = project.note_clip(id) else {
            continue;
        };
        let clip_end = (clip.start + clip.length).min(limit);
        let mut start = clip_end;
        let mut end = clip.start;
        let mut last_on = clip.start;
        for note in clip.notes() {
            let on = clip.start + note.start;
            if on >= clip_end || ranges.is_empty() {
                break;
            }
            let off = (on + note.length).min(clip_end);
            let first = ranges.partition_point(|&(_, stop)| stop <= on);
            let after = ranges.partition_point(|&(at, _)| at < off);
            if first >= after
                || note.id.0 & LIVE_NOTE_BIT != 0
                || !selected_by_chance(note.id.0, id, project.note_expression(note.id))
            {
                continue;
            }
            let (from, to) = ranges[after - 1];
            start = start.min(ranges[first].0.max(clip.start));
            end = end.max(to.min(clip_end));
            last_on = last_on.max(from.max(on));
        }
        if end > start && rates.frame_at(last_on) == rates.frame_at(end) {
            end = rates.ceil_tick_at(rates.frame_at(last_on) + 1);
        }
        spans.insert(id, (end > start).then_some((start, end)));
    }
    spans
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
    let take_windows = note_take_windows(project, track);
    let mut gates = Vec::new();
    let mut mpe = Vec::new();
    for clip in project.track_note_clips(track) {
        if let Some(windows) = take_windows.get(&clip.id) {
            for &(start, end) in windows {
                extend_gates_range(project, &mut gates, &mut mpe, rates, clip, start, end);
            }
        } else {
            extend_gates(project, &mut gates, &mut mpe, rates, clip);
        }
    }
    event_table(gates, mpe, limit)
}

pub(super) fn compile_launcher_notes(
    project: &Project,
    clip: &NoteClip,
    rates: &RateMap,
    limit: usize,
) -> (EventTable, bool) {
    let mut gates = Vec::with_capacity(clip.notes().len());
    let mut mpe = Vec::new();
    extend_gates(project, &mut gates, &mut mpe, rates, clip);
    event_table(gates, mpe, limit)
}

fn event_table(
    mut gates: Vec<Gate>,
    mut mpe: Vec<PlanNoteEvent>,
    limit: usize,
) -> (EventTable, bool) {
    let mut cut = gates.len() > limit / 2;
    if cut {
        gates.sort_unstable_by_key(|gate| (gate.on, gate.note));
        gates.truncate(limit / 2);
    }
    let gate_events = gates.len() * 2;
    let mpe_budget = limit.saturating_sub(gate_events);
    if mpe.len() > mpe_budget {
        mpe.sort_unstable_by_key(|event| (event.frame, event.note, event.kind as u8));
        mpe.truncate(mpe_budget);
        cut = true;
    }
    let mut events = Vec::with_capacity(gate_events + mpe.len());
    for gate in &gates {
        events.push(PlanNoteEvent {
            frame: gate.on,
            kind: EventKind::NoteOn,
            note: gate.note,
            key: gate.key,
            velocity: gate.velocity,
        });
        events.push(PlanNoteEvent {
            frame: gate.off,
            kind: EventKind::NoteOff,
            note: gate.note,
            key: gate.key,
            velocity: gate.release_velocity,
        });
    }
    events.extend(mpe);
    events.sort_unstable_by_key(|event| (event.frame, event.kind == EventKind::NoteOn, event.note));
    let mut offs: Vec<(u64, i64)> = gates.iter().map(|gate| (gate.note, gate.off)).collect();
    offs.sort_unstable();
    let table = EventTable {
        events: events.into_boxed_slice(),
        offs: offs.into_boxed_slice(),
    };
    (table, cut)
}

fn extend_gates(
    project: &Project,
    gates: &mut Vec<Gate>,
    mpe: &mut Vec<PlanNoteEvent>,
    rates: &RateMap,
    clip: &NoteClip,
) {
    let clip_end = clip.start.0.saturating_add(clip.length.0);
    extend_gates_range(project, gates, mpe, rates, clip, clip.start, Tick(clip_end));
}

fn sample_envelope(
    out: &mut Vec<PlanNoteEvent>,
    kind: EventKind,
    gate: &Gate,
    note_start_tick: i64,
    trim_end: Option<Tick>,
    rates: &RateMap,
    points: &[ExprBreakpoint],
) {
    let Gate {
        on,
        off,
        note: note_id,
        key,
        ..
    } = *gate;
    if points.is_empty() || on >= off {
        return;
    }
    let frame_of = |offset: Tick| rates.frame_at(Tick(note_start_tick.saturating_add(offset.0)));
    let in_window = |point: &ExprBreakpoint| trim_end.is_none_or(|end| point.offset_ticks < end);
    // Quantization can expand a sub-sample gate to one frame. Its exclusive end
    // tick must still be excluded, even if both ticks land on the same sample.
    let points = if trim_end.is_some() {
        if !in_window(&points[0]) || frame_of(points[0].offset_ticks) >= off {
            return;
        }
        let next =
            points.partition_point(|point| in_window(point) && frame_of(point.offset_ticks) <= on);
        &points[next.saturating_sub(1)..]
    } else {
        points
    };
    if points.len() == 1 {
        let f = frame_of(points[0].offset_ticks).clamp(on, off - 1);
        out.push(PlanNoteEvent {
            frame: f,
            kind,
            note: note_id,
            key,
            velocity: points[0].value,
        });
        return;
    }
    for pair in points.windows(2) {
        let p0 = pair[0];
        let p1 = pair[1];
        let raw_f0 = frame_of(p0.offset_ticks);
        let raw_f1 = frame_of(p1.offset_ticks);
        let f0 = raw_f0.max(on);
        let f1 = raw_f1.min(off);
        if f0 >= off || !in_window(&p0) {
            break;
        }
        if f1 <= f0 || p0.curve == SegmentCurve::Hold || (p0.value - p1.value).abs() <= f32::EPSILON
        {
            out.push(PlanNoteEvent {
                frame: f0,
                kind,
                note: note_id,
                key,
                velocity: p0.value,
            });
            continue;
        }
        let raw_span = (raw_f1 - raw_f0).max(1);
        let active_span = f1 - f0;
        let step = (active_span / 256).max(i64::from(CONTROL_FRAMES));
        let mut frame = f0;
        while frame < f1 {
            let t = (frame - raw_f0) as f64 / raw_span as f64;
            let value =
                eval_curve_segment(t, f64::from(p0.value), f64::from(p1.value), p0.curve) as f32;
            out.push(PlanNoteEvent {
                frame,
                kind,
                note: note_id,
                key,
                velocity: value,
            });
            frame = frame.saturating_add(step);
        }
    }
    if let Some(last) = points.last() {
        let last_f = frame_of(last.offset_ticks);
        if in_window(last) && (on..off).contains(&last_f) {
            out.push(PlanNoteEvent {
                frame: last_f,
                kind,
                note: note_id,
                key,
                velocity: last.value,
            });
        }
    }
}

fn extend_gates_range(
    project: &Project,
    gates: &mut Vec<Gate>,
    mpe: &mut Vec<PlanNoteEvent>,
    rates: &RateMap,
    clip: &NoteClip,
    window_start: Tick,
    window_end: Tick,
) {
    let clip_end = clip.start.0.saturating_add(clip.length.0);
    let inside = clip
        .notes()
        .iter()
        .take_while(|note| note.start.0 < clip.length.0);
    for note in inside.filter(|note| note.id.0 & LIVE_NOTE_BIT == 0) {
        let note_abs_start = clip.start.0.saturating_add(note.start.0);
        let note_end = note_abs_start.saturating_add(note.length.0);
        let stop = note_end.min(clip_end).min(window_end.0);
        let start = note_abs_start.max(window_start.0);
        if stop <= start {
            continue;
        }
        let expr = project.note_expression(note.id);
        if !selected_by_chance(note.id.0, clip.id, expr) {
            continue;
        }
        let on = rates.frame_at(Tick(start));
        if on >= MAX_PLAN_FRAMES {
            continue;
        }
        let off = rates.frame_at(Tick(stop)).clamp(on + 1, MAX_PLAN_FRAMES);
        let base_vel = f32::from(note.velocity) / 127.0;
        let (velocity, release_velocity) = match expr {
            Some(expr) => {
                let gain = if expr.gain_db == 0.0 {
                    1.0
                } else {
                    10.0_f32.powf(expr.gain_db / 20.0)
                };
                (
                    (base_vel * gain).clamp(0.0, 16.0),
                    f32::from(expr.release_velocity) / 127.0,
                )
            }
            None => (base_vel, 0.0),
        };
        let gate = Gate {
            on,
            off,
            note: note.id.0,
            key: note.key,
            velocity,
            release_velocity,
        };
        if let Some(expr) = expr {
            let trim_end =
                (start > note_abs_start || stop < note_end).then_some(Tick(stop - note_abs_start));
            for (kind, points, value) in [
                (
                    EventKind::PitchBend,
                    &expr.pitch_envelope,
                    expr.pitch_bend_cents,
                ),
                (EventKind::Timbre, &expr.timbre_envelope, expr.timbre),
                (EventKind::Pressure, &expr.pressure_envelope, expr.pressure),
            ] {
                if !points.is_empty() {
                    sample_envelope(mpe, kind, &gate, note_abs_start, trim_end, rates, points);
                } else if value != 0.0 {
                    mpe.push(PlanNoteEvent {
                        frame: on,
                        kind,
                        note: note.id.0,
                        key: note.key,
                        velocity: value,
                    });
                }
            }
        }
        gates.push(gate);
    }
}
