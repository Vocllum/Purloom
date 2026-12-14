mod compile_common;
mod instrument_common;

use compile_common::{SplitMix, Studio, BUDGET};
use instrument_common::{
    add_notes, frame_of, gate_events, hand_synth, note_clip, registry, set_tempo, sorted, table_of,
    Gate, RATE,
};
use purloom_core::{Command, Note, NoteId, Project, Tick, TrackId};
use purloom_devices::EventKind;
use purloom_engine::{
    compile_events, compile_events_within, compile_with_event_limit, Diagnostic, DiagnosticKind,
    GraphDiag, PlanNoteEvent, Subject, LIVE_NOTE_BIT,
};

const NOTES: [Gate; 5] = [
    (0, 480, 60, 100),
    (480, 240, 62, 64),
    (960, 1920, 64, 127),
    (1919, 960, 67, 1),
    (1920, 10, 69, 50),
];
const A: usize = 0;
const E: usize = 1;
const B: usize = 2;
const D: usize = 3;

struct Fixture {
    studio: Studio,
    track: TrackId,
    ids: Vec<NoteId>,
}

fn fixture(tempos: &[(i64, u32)]) -> Fixture {
    let mut studio = Studio::new();
    let track = studio.track();
    if let Some((&(_, initial), changes)) = tempos.split_first() {
        let changes: Vec<(i64, u32)> = changes.to_vec();
        set_tempo(&mut studio, initial, &changes);
    }
    let clip = note_clip(&mut studio, track, 960, 1920);
    let ids = add_notes(&mut studio, clip, &NOTES);
    Fixture { studio, track, ids }
}

fn expect(fixture: &Fixture, rows: &[(i64, bool, usize)]) -> Vec<PlanNoteEvent> {
    rows.iter()
        .map(|&(frame, on, index)| {
            let [start, end] = gate_events(
                fixture.ids[index],
                (NOTES[index].2, NOTES[index].3),
                frame,
                frame,
            );
            if on {
                start
            } else {
                end
            }
        })
        .collect()
}

fn check(tempos: &[(i64, u32)], rate: u32, rows: &[(i64, bool, usize)]) {
    let fixture = fixture(tempos);
    let table = table_of(&fixture.studio.project, fixture.track, rate);
    assert_eq!(table.events.to_vec(), expect(&fixture, rows), "rate {rate}");
    let mut offs: Vec<(u64, i64)> = rows
        .iter()
        .filter(|row| !row.1)
        .map(|&(frame, _, index)| (fixture.ids[index].0, frame))
        .collect();
    offs.sort_unstable();
    assert_eq!(table.offs.to_vec(), offs, "rate {rate}");
}

#[test]
fn hand_tables_at_three_rates() {
    let constant = [(0, 120_000)];
    check(
        &constant,
        44_100,
        &[
            (22_050, true, A),
            (33_075, false, A),
            (33_075, true, E),
            (38_587, false, E),
            (44_100, true, B),
            (66_127, true, D),
            (66_150, false, B),
            (66_150, false, D),
        ],
    );
    check(
        &constant,
        48_000,
        &[
            (24_000, true, A),
            (36_000, false, A),
            (36_000, true, E),
            (42_000, false, E),
            (48_000, true, B),
            (71_975, true, D),
            (72_000, false, B),
            (72_000, false, D),
        ],
    );
    check(
        &constant,
        96_000,
        &[
            (48_000, true, A),
            (72_000, false, A),
            (72_000, true, E),
            (84_000, false, E),
            (96_000, true, B),
            (143_950, true, D),
            (144_000, false, B),
            (144_000, false, D),
        ],
    );
}

#[test]
fn a_tempo_change_inside_the_clip_bends_the_later_frames() {
    let changed = [(0, 120_000), (1920, 60_000)];
    check(
        &changed,
        48_000,
        &[
            (24_000, true, A),
            (36_000, false, A),
            (36_000, true, E),
            (42_000, false, E),
            (48_000, true, B),
            (95_950, true, D),
            (96_000, false, B),
            (96_000, false, D),
        ],
    );
    check(
        &changed,
        44_100,
        &[
            (22_050, true, A),
            (33_075, false, A),
            (33_075, true, E),
            (38_587, false, E),
            (44_100, true, B),
            (88_154, true, D),
            (88_200, false, B),
            (88_200, false, D),
        ],
    );
}

#[test]
fn a_note_that_starts_at_the_clip_end_is_dropped_and_ids_ascend() {
    let fixture = fixture(&[(0, 120_000)]);
    assert!(fixture.ids.windows(2).all(|pair| pair[0] < pair[1]));
    let table = table_of(&fixture.studio.project, fixture.track, 48_000);
    assert_eq!(table.events.len(), 8);
    assert!(table.events.iter().all(|event| event.key != 69));
}

#[test]
fn a_note_whose_id_has_the_live_bit_is_left_out() {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 960);
    let gates = [(0, 480, 60, 100), (480, 480, 62, 100)];
    let ids = add_notes(&mut studio, clip, &gates);
    let saved: String = purloom_core::save_to_string(&studio.project)
        .split_whitespace()
        .collect();
    let live = ids[1].0 | LIVE_NOTE_BIT;
    let row = |id: u64| format!("[{id},480,480,62,100]");
    let next = |id: u64| format!("\"next_id\":{id},");
    let hostile = saved
        .replace(&row(ids[1].0), &row(live))
        .replace(&next(studio.project.next_id()), &next(u64::MAX));
    let path = studio.dir.path().join("hostile.purloom");
    std::fs::write(&path, hostile).unwrap();
    let project = purloom_core::open_project(&path).unwrap().project;
    assert_eq!(project.note_clip(clip).unwrap().notes()[1].id.0, live);
    let table = table_of(&project, track, 48_000);
    assert_eq!(
        table.events.to_vec(),
        gate_events(ids[0], (60, 100), 0, 12_000)
    );
}

#[test]
fn a_gate_is_never_narrower_than_one_frame() {
    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 999_000, &[]);
    let clip = note_clip(&mut studio, track, 0, 100);
    let ids = add_notes(&mut studio, clip, &[(0, 1, 60, 127), (2, 1, 61, 127)]);
    let tempos = [(0, 999_000)];
    assert_eq!(frame_of(1, 8_000, &tempos), 0);
    let table = table_of(&studio.project, track, 8_000);
    let rows: Vec<(i64, EventKind, u64)> = table
        .events
        .iter()
        .map(|event| (event.frame, event.kind, event.note))
        .collect();
    let (first, second) = (ids[0].0, ids[1].0);
    assert_eq!(
        rows,
        [
            (0, EventKind::NoteOn, first),
            (1, EventKind::NoteOff, first),
            (1, EventKind::NoteOn, second),
            (2, EventKind::NoteOff, second),
        ]
    );
}

#[test]
fn overlapping_clips_both_play_and_other_tracks_stay_apart() {
    let mut studio = Studio::new();
    let (track, other) = (studio.track(), studio.track());
    let first = note_clip(&mut studio, track, 0, 1920);
    let second = note_clip(&mut studio, track, 480, 1920);
    let third = note_clip(&mut studio, other, 0, 960);
    let x = add_notes(&mut studio, first, &[(0, 960, 60, 100)])[0];
    let y = add_notes(&mut studio, second, &[(0, 960, 60, 100)])[0];
    let z = add_notes(&mut studio, third, &[(0, 960, 72, 10)])[0];
    let table = table_of(&studio.project, track, 48_000);
    let mut expected = Vec::new();
    expected.extend(gate_events(x, (60, 100), 0, 24_000));
    expected.extend(gate_events(y, (60, 100), 12_000, 36_000));
    assert_eq!(table.events.to_vec(), sorted(expected));
    assert_eq!(table.offs.to_vec(), [(x.0, 24_000), (y.0, 36_000)]);
    let table = table_of(&studio.project, other, 48_000);
    assert_eq!(table.events.to_vec(), gate_events(z, (72, 10), 0, 24_000));
}

#[test]
fn moved_clips_and_edited_rows_compile_on_the_new_track_with_the_same_ids() {
    let mut studio = Studio::new();
    let (source, destination) = (studio.track(), studio.track());
    let clip = note_clip(&mut studio, source, 0, 480);
    let source_clip = note_clip(&mut studio, source, 0, 480);
    let destination_clip = note_clip(&mut studio, destination, 0, 480);
    let ids = add_notes(&mut studio, clip, &[(0, 120, 60, 100), (240, 120, 62, 90)]);
    let kept = add_notes(&mut studio, clip, &[(120, 120, 64, 80)])[0];
    let left = add_notes(&mut studio, source_clip, &[(0, 120, 65, 80)])[0];
    let right = add_notes(&mut studio, destination_clip, &[(0, 120, 67, 80)])[0];

    studio.run(Command::MoveNoteClipTo {
        id: clip,
        track: destination,
        start: Tick(960),
    });
    studio.run(Command::EditNotes {
        clip,
        notes: vec![
            Note {
                id: ids[0],
                start: Tick(360),
                length: Tick(240),
                key: 72,
                velocity: 127,
            },
            Note {
                id: ids[1],
                start: Tick(480),
                length: Tick(120),
                key: 74,
                velocity: 64,
            },
        ],
    });
    let table = |track| table_of(&studio.project, track, RATE);
    assert_eq!(
        table(source).events.as_ref(),
        &gate_events(left, (65, 80), 0, 3_000)
    );
    let expected = [
        gate_events(right, (67, 80), 0, 3_000),
        gate_events(kept, (64, 80), 27_000, 30_000),
        gate_events(ids[0], (72, 127), 33_000, 36_000),
    ]
    .concat();
    assert_eq!(table(destination).events.as_ref(), &expected);
    assert!(studio
        .project
        .note_clip(clip)
        .unwrap()
        .notes()
        .iter()
        .any(|row| row.id == ids[1]));
}

#[test]
fn a_project_without_notes_gives_empty_tables() {
    let mut studio = Studio::new();
    let track = studio.track();
    assert!(table_of(&studio.project, track, 44_100).events.is_empty());
    note_clip(&mut studio, track, 0, 960);
    let table = table_of(&studio.project, track, 44_100);
    assert!(table.events.is_empty() && table.offs.is_empty());
}

#[test]
fn frames_past_the_plan_limit_are_dropped_and_the_last_gate_is_clamped() {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 1 << 53);
    let last = (1 << 40) - 1;
    let (inside, outside) = (43_980_465_111, 43_980_465_112);
    let gates = [(0, 1, 60, 1), (inside, 10, 61, 2), (outside, 10, 62, 3)];
    let ids = add_notes(&mut studio, clip, &gates);
    let table = table_of(&studio.project, track, 48_000);
    let mut expected = Vec::new();
    expected.extend(gate_events(ids[0], (60, 1), 0, 25));
    expected.extend(gate_events(ids[1], (61, 2), last, last + 1));
    assert_eq!(table.events.to_vec(), expected);
}

#[test]
fn a_note_that_starts_exactly_at_the_plan_limit_is_dropped_without_a_panic() {
    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 187_500, &[]);
    let clip = note_clip(&mut studio, track, 0, 1 << 53);
    let (below, exact) = ((1_i64 << 36) - 1, 1_i64 << 36);
    let ids = add_notes(&mut studio, clip, &[(below, 10, 61, 2), (exact, 10, 62, 3)]);
    let tempos = [(0, 187_500)];
    let (first, limit) = (frame_of(below, 48_000, &tempos), 1_i64 << 40);
    assert_eq!(frame_of(exact, 48_000, &tempos), limit);
    let table = table_of(&studio.project, track, 48_000);
    assert_eq!(
        table.events.to_vec(),
        gate_events(ids[0], (61, 2), first, limit)
    );
}

#[test]
fn extreme_ticks_and_the_slowest_tempo_never_panic() {
    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 10_000, &[(1 << 52, 999_000)]);
    let clip = note_clip(&mut studio, track, 0, 1 << 53);
    let max = 1_i64 << 53;
    let gates = [(0, 1, 0, 1), (1 << 45, 1, 127, 127), (max - 10, 10, 5, 5)];
    let ids = add_notes(&mut studio, clip, &gates);
    let table = table_of(&studio.project, track, 384_000);
    assert_eq!(table.events.to_vec(), gate_events(ids[0], (0, 1), 0, 2_400));
}

#[test]
fn a_hundred_thousand_notes_compile_to_sorted_exact_tables() {
    let mut rng = SplitMix(0x6d36_6101);
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 2_000_000);
    let gates: Vec<Gate> = (0..100_000_i64)
        .map(|_| {
            let start = rng.between(0, 1_900_000);
            let length = rng.between(1, 2_000);
            (start, length, rng.below(128) as u8, rng.below(128) as u8)
        })
        .collect();
    let ids = add_notes(&mut studio, clip, &gates);
    let table = table_of(&studio.project, track, 44_100);
    assert_eq!(table.events.len(), 200_000);
    assert_eq!(table.offs.len(), 100_000);
    let tempos = [(0, 120_000)];
    let mut expected = Vec::new();
    for (id, &(start, length, key, velocity)) in ids.iter().zip(&gates) {
        let (on, off) = (
            frame_of(start, 44_100, &tempos),
            frame_of(start + length, 44_100, &tempos),
        );
        expected.extend(gate_events(*id, (key, velocity), on, off.max(on + 1)));
    }
    assert_eq!(table.events.to_vec(), sorted(expected));
    assert!(table.offs.windows(2).all(|pair| pair[0].0 < pair[1].0));
}

#[test]
fn seeded_projects_match_an_independent_computation() {
    let mut rng = SplitMix(0x6d36_6102);
    for round in 0..40 {
        let rate = [44_100_u32, 48_000, 96_000][rng.below(3) as usize];
        let mut tempos = vec![(0_i64, rng.between(30_000, 300_000) as u32)];
        let mut at = 0;
        for _ in 0..rng.below(4) {
            at += rng.between(1, 4_000);
            tempos.push((at, rng.between(30_000, 300_000) as u32));
        }
        let mut studio = Studio::new();
        let track = studio.track();
        set_tempo(&mut studio, tempos[0].1, &tempos[1..]);
        let mut expected = Vec::new();
        for _ in 0..rng.between(1, 4) {
            let (start, length) = (rng.between(0, 6_000), rng.between(1, 6_000));
            let clip = note_clip(&mut studio, track, start, length);
            let gates: Vec<Gate> = (0..rng.between(0, 25))
                .map(|_| {
                    let note = (rng.between(0, 7_000), rng.between(1, 3_000));
                    (note.0, note.1, rng.below(128) as u8, rng.below(128) as u8)
                })
                .collect();
            let ids = add_notes(&mut studio, clip, &gates);
            for (id, &(from, long, key, velocity)) in ids.iter().zip(&gates) {
                if from >= length {
                    continue;
                }
                let end = (start + from + long).min(start + length);
                let on = frame_of(start + from, rate, &tempos);
                let off = frame_of(end, rate, &tempos).max(on + 1);
                expected.extend(gate_events(*id, (key, velocity), on, off));
            }
        }
        let table = table_of(&studio.project, track, rate);
        assert_eq!(table.events.to_vec(), sorted(expected), "round {round}");
    }
}

#[test]
fn a_table_over_the_limit_keeps_the_earliest_whole_notes() {
    let fixture = fixture(&[(0, 120_000)]);
    let project: &Project = &fixture.studio.project;
    let rates = project.tempo_map().at_rate(48_000).unwrap();
    let full = compile_events(project, &rates, fixture.track);
    let (same, cut) = compile_events_within(project, &rates, fixture.track, 8);
    assert!(!cut && same == full);
    for limit in [6, 7] {
        let (table, cut) = compile_events_within(project, &rates, fixture.track, limit);
        assert!(cut);
        let kept = [A, E, B];
        let expected: Vec<PlanNoteEvent> = full
            .events
            .iter()
            .filter(|event| kept.iter().any(|&index| fixture.ids[index].0 == event.note))
            .copied()
            .collect();
        assert_eq!(table.events.to_vec(), expected, "limit {limit}");
        assert_eq!(table.offs.len(), 3);
    }
    let (empty, cut) = compile_events_within(project, &rates, fixture.track, 0);
    assert!(cut && empty.events.is_empty() && empty.offs.is_empty());
}

#[test]
fn a_cut_table_drops_the_notes_that_start_last_even_when_they_end_first() {
    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 120_000, &[]);
    let clip = note_clip(&mut studio, track, 0, 4_000);
    let gates = [(0, 3_000, 60, 100), (100, 10, 61, 90), (200, 10, 62, 80)];
    let ids = add_notes(&mut studio, clip, &gates);
    let rates = studio.project.tempo_map().at_rate(48_000).unwrap();
    let (table, cut) = compile_events_within(&studio.project, &rates, track, 4);
    let at = |tick: i64| frame_of(tick, 48_000, &[(0, 120_000)]);
    let mut expected = Vec::new();
    expected.extend(gate_events(ids[0], (60, 100), at(0), at(3_000)));
    expected.extend(gate_events(ids[1], (61, 90), at(100), at(110)));
    assert!(cut);
    assert_eq!(table.events.to_vec(), sorted(expected));
    let offs = [(ids[0].0, at(3_000)), (ids[1].0, at(110))];
    assert_eq!(table.offs.to_vec(), offs);
}

#[test]
fn compile_reports_a_cut_table_once_for_the_graph_track_that_lost_notes() {
    let mut studio = Studio::new();
    let (played, plain) = (studio.track(), studio.track());
    hand_synth(&mut studio, played, 4.0, 0.0, true);
    for track in [played, plain] {
        let clip = note_clip(&mut studio, track, 0, 3_840);
        add_notes(&mut studio, clip, &NOTES);
    }
    let build = |limit| {
        let store = studio.store(BUDGET);
        compile_with_event_limit(&studio.project, &store, &registry(), RATE, limit).unwrap()
    };
    let kind = DiagnosticKind::Graph(GraphDiag::TooLarge("events"));
    let too_large = Diagnostic::new(Subject::Track(played), kind);
    let cut = build(8);
    let reports = |built: &purloom_engine::Compiled| {
        let found = |found: &&Diagnostic| {
            matches!(found.kind, DiagnosticKind::Graph(GraphDiag::TooLarge(_)))
        };
        built
            .diagnostics
            .iter()
            .filter(found)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(reports(&cut), [too_large]);
    assert_eq!(cut.plan.buses()[0].events.events.len(), 8);
    assert!(cut.plan.buses()[1].events.events.is_empty());
    let whole = build(10);
    assert!(reports(&whole).is_empty());
    assert_eq!(whole.plan.buses()[0].events.events.len(), 10);
}

#[test]
fn note_expression_compiles_gain_chance_release_velocity_and_mpe_envelopes() {
    use purloom_core::{ExprBreakpoint, NoteExpression};

    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 120_000, &[]);
    let clip = note_clip(&mut studio, track, 0, 3_840);
    let ids = add_notes(&mut studio, clip, &[(0, 960, 60, 64), (960, 960, 64, 100)]);

    // Note 0: deterministic gain_db, release_velocity, static timbre/pressure, and curved pitch envelope.
    studio.run(Command::SetNoteExpression {
        note: ids[0],
        expression: Some(NoteExpression {
            release_velocity: 95,
            pitch_bend_cents: 0.0,
            timbre: 0.4,
            pressure: 0.75,
            pan: 0.0,
            gain_db: 6.0206,
            chance: 1.0,
            pitch_envelope: vec![
                ExprBreakpoint::new(Tick(0), 0.0),
                ExprBreakpoint::new(Tick(960), 200.0),
            ],
            pressure_envelope: Vec::new(),
            timbre_envelope: Vec::new(),
        }),
    });
    // Note 1: chance == 0.0 must be gated out deterministically.
    studio.run(Command::SetNoteExpression {
        note: ids[1],
        expression: Some(NoteExpression {
            chance: 0.0,
            ..Default::default()
        }),
    });

    let rates = studio.project.tempo_map().at_rate(RATE).unwrap();
    let table = compile_events(&studio.project, &rates, track);
    assert!(table.events.iter().all(|e| e.note == ids[0].0));

    let note_on = table
        .events
        .iter()
        .find(|e| e.kind == EventKind::NoteOn)
        .unwrap();
    assert!((note_on.velocity - (64.0 / 127.0) * 2.0).abs() < 1e-2);

    let note_off = table
        .events
        .iter()
        .find(|e| e.kind == EventKind::NoteOff)
        .unwrap();
    assert!((note_off.velocity - 95.0 / 127.0).abs() < 1e-6);

    assert!(table
        .events
        .iter()
        .any(|e| e.kind == EventKind::Timbre && (e.velocity - 0.4).abs() < 1e-6));
    assert!(table
        .events
        .iter()
        .any(|e| e.kind == EventKind::Pressure && (e.velocity - 0.75).abs() < 1e-6));
    let pitch_points: Vec<f32> = table
        .events
        .iter()
        .filter(|e| e.kind == EventKind::PitchBend)
        .map(|e| e.velocity)
        .collect();
    assert!(
        pitch_points.len() >= 4 && pitch_points.last().copied().unwrap_or(0.0) > 150.0,
        "expected sampled pitch bend envelope breakpoints, got {pitch_points:?}"
    );
}

fn midi_take_lane(
    studio: &mut Studio,
    track: TrackId,
    clip: purloom_core::ClipId,
) -> purloom_core::LaneId {
    let id = purloom_core::LaneId(studio.project.next_id());
    studio.run(Command::AddTakeLane {
        track,
        name: format!("Take {}", id.0),
    });
    studio.run(Command::SetTakeLaneSourceClip {
        id,
        source_clip: Some(clip),
    });
    id
}

#[test]
fn midi_take_unselected_passes_do_not_spend_event_budget_or_mute_the_arrangement() {
    let mut studio = Studio::new();
    let track = studio.track();
    for key in [48, 52] {
        let clip = note_clip(&mut studio, track, 0, 960);
        let note = add_notes(&mut studio, clip, &[(0, 960, key, 100)])[0];
        studio.run(Command::SetNoteExpression {
            note,
            expression: Some(purloom_core::NoteExpression {
                pressure: 0.5,
                ..Default::default()
            }),
        });
        midi_take_lane(&mut studio, track, clip);
    }
    let ordinary = note_clip(&mut studio, track, 0, 960);
    let melody = add_notes(&mut studio, ordinary, &[(240, 480, 72, 89)])[0];
    let expected = gate_events(melody, (72, 89), 6000, 18000);
    let rates = studio.project.tempo_map().at_rate(RATE).unwrap();
    let full = compile_events(&studio.project, &rates, track);
    assert_eq!(full.events.as_ref(), &expected);
    assert_eq!(full.offs.as_ref(), &[(melody.0, 18000)]);
    let (limited, cut) = compile_events_within(&studio.project, &rates, track, 2);
    assert!(!cut);
    assert_eq!(limited.events, full.events);
}

#[test]
fn midi_take_comp_clips_both_edges_and_keeps_non_take_notes() {
    let mut studio = Studio::new();
    let track = studio.track();
    let old = note_clip(&mut studio, track, 240, 960);
    add_notes(&mut studio, old, &[(0, 960, 48, 100)]);
    midi_take_lane(&mut studio, track, old);
    let last = note_clip(&mut studio, track, 240, 960);
    let hit = add_notes(
        &mut studio,
        last,
        &[(0, 240, 60, 100), (120, 600, 64, 96), (480, 240, 70, 112)],
    )[1];
    let lane = midi_take_lane(&mut studio, track, last);
    studio.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![(Tick(480), Tick(720), last)],
    });
    let ordinary = note_clip(&mut studio, track, 240, 960);
    let melody = add_notes(&mut studio, ordinary, &[(0, 960, 72, 90)])[0];
    let mut expected = gate_events(melody, (72, 90), 6000, 30000).to_vec();
    expected.extend(gate_events(hit, (64, 96), 12000, 18000));
    let table = table_of(&studio.project, track, RATE);
    assert_eq!(table.events.to_vec(), sorted(expected));
    assert_eq!(table.offs.as_ref(), &[(hit.0, 18000), (melody.0, 30000)]);
}

#[test]
fn midi_take_clearing_the_last_region_stays_silent_until_source_is_unlinked() {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 960);
    let note = add_notes(&mut studio, clip, &[(0, 960, 60, 100)])[0];
    let lane = midi_take_lane(&mut studio, track, clip);
    studio.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![(Tick(0), Tick(480), clip)],
    });
    assert_eq!(
        table_of(&studio.project, track, RATE).events.as_ref(),
        &gate_events(note, (60, 100), 0, 12000)
    );
    studio.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: Vec::new(),
    });
    let muted = table_of(&studio.project, track, RATE);
    assert!(
        muted.events.is_empty() && muted.offs.is_empty(),
        "{:?}",
        muted.events
    );
    studio.run(Command::SetTakeLaneSourceClip {
        id: lane,
        source_clip: None,
    });
    assert_eq!(
        table_of(&studio.project, track, RATE).events.as_ref(),
        &gate_events(note, (60, 100), 0, 24000)
    );
}

#[test]
fn midi_take_contiguous_windows_of_one_source_do_not_retrigger_a_sustain() {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 960);
    let note = add_notes(&mut studio, clip, &[(0, 960, 60, 100)])[0];
    let lane = midi_take_lane(&mut studio, track, clip);
    studio.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![
            (Tick(0), Tick(240), clip),
            (Tick(240), Tick(480), clip),
            (Tick(720), Tick(960), clip),
        ],
    });
    let table = table_of(&studio.project, track, RATE);
    let mut expected = gate_events(note, (60, 100), 0, 12000).to_vec();
    expected.extend(gate_events(note, (60, 100), 18000, 24000));
    assert_eq!(table.events.to_vec(), expected);
    assert_eq!(table.offs.as_ref(), &[(note.0, 12000), (note.0, 24000)]);
}

#[test]
fn midi_take_ranges_on_multiple_lanes_can_bridge_without_merging_other_sources() {
    let mut studio = Studio::new();
    let track = studio.track();
    let held = note_clip(&mut studio, track, 0, 960);
    let first = add_notes(&mut studio, held, &[(0, 960, 64, 100)])[0];
    let other = note_clip(&mut studio, track, 0, 960);
    let second = add_notes(&mut studio, other, &[(0, 960, 67, 80)])[0];
    let a = midi_take_lane(&mut studio, track, held);
    let b = midi_take_lane(&mut studio, track, other);
    studio.run(Command::SetCompRegion {
        take_lane: a,
        active_ranges: vec![(Tick(0), Tick(240), held), (Tick(480), Tick(720), held)],
    });
    studio.run(Command::SetCompRegion {
        take_lane: b,
        active_ranges: vec![
            (Tick(120), Tick(360), held),
            (Tick(360), Tick(480), held),
            (Tick(720), Tick(960), other),
        ],
    });
    let table = table_of(&studio.project, track, RATE);
    let mut expected = gate_events(first, (64, 100), 0, 18000).to_vec();
    expected.extend(gate_events(second, (67, 80), 18000, 24000));
    assert_eq!(table.events.to_vec(), expected);
    assert_eq!(table.offs.as_ref(), &[(first.0, 18000), (second.0, 24000)]);
}
