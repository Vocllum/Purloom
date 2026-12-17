mod notes_common;

use notes_common::*;
use purloom_core::*;

#[rustfmt::skip]
const S0: [Row; 6] = [(4, 0, 480, 60, 90), (8, 0, 10, 72, 3), (7, 240, 10, 71, 2), (3, 480, 240, 64, 100), (5, 480, 120, 62, 80), (6, 480, 10, 70, 1)];

fn seeded() -> (World, ClipId) {
    let mut world = World::new(1);
    let clip = world.clip(1, 0, 1920);
    let first = [(480, 240, 64, 100), (0, 480, 60, 90), (480, 120, 62, 80)];
    world.add(clip, &first);
    world.add(clip, &[(480, 10, 70, 1), (240, 10, 71, 2), (0, 10, 72, 3)]);
    assert_eq!((clip, rows(&world.project, clip)), (ClipId(2), S0.to_vec()));
    assert_eq!(world.project.next_id(), 9);
    (world, clip)
}

fn shape(project: &Project, clip: u64) -> (u64, i64, i64, usize) {
    let c = &project.note_clips()[&ClipId(clip)];
    (c.track.0, c.start.0, c.length.0, c.notes().len())
}

#[test]
fn a_note_clip_is_added_moved_resized_and_removed_with_exact_inverses() {
    let mut w = World::new(2);
    w.roundtrip(clip_on(2, 480, 1920), changes(&[3], &[3]));
    assert_eq!(shape(&w.project, 3), (2, 480, 1920, 0));
    w.roundtrip(mv(3, 0), changes(&[3], &[]));
    assert_eq!(shape(&w.project, 3), (2, 0, 1920, 0));
    w.roundtrip(mv(3, 0), ChangeSet::default());
    w.roundtrip(resize(3, 960), changes(&[3], &[]));
    assert_eq!(shape(&w.project, 3), (2, 0, 960, 0));
    w.roundtrip(resize(3, 960), ChangeSet::default());
    w.add(ClipId(3), &[(0, 480, 60, 100), (480, 480, 62, 90)]);
    let before = w.project.snapshot();
    w.roundtrip(drop_clip(3), changes(&[3], &[]));
    assert!(w.project.note_clips().is_empty());
    w.history.undo(&mut w.project).unwrap();
    assert!(w.project == before);
    let expected = [(4, 0, 480, 60, 100), (5, 480, 480, 62, 90)];
    assert_eq!(rows(&w.project, ClipId(3)), expected);
}

#[test]
fn notes_are_removed_and_set_keeping_or_renewing_ids_and_empty_lists_do_nothing() {
    let (mut w, clip) = seeded();
    w.roundtrip(remove(2, &[6, 4]), changes(&[2], &[]));
    assert_eq!(rows(&w.project, clip), [S0[1], S0[2], S0[3], S0[4]]);
    w.history.undo(&mut w.project).unwrap();
    w.roundtrip(add(2, &[]), ChangeSet::default());
    w.roundtrip(remove(2, &[]), ChangeSet::default());
    assert_eq!(rows(&w.project, clip), S0);
    w.roundtrip(remove(2, &[8, 3, 7, 4, 5, 6]), changes(&[2], &[]));
    assert!(rows(&w.project, clip).is_empty());
    w.history.undo(&mut w.project).unwrap();
    let set_two = set(2, &[(960, 100, 61, 50), (0, 100, 62, 60)]);
    w.roundtrip(set_two, changes(&[2], &[9, 10]));
    assert_eq!(
        rows(&w.project, clip),
        [(10, 0, 100, 62, 60), (9, 960, 100, 61, 50)]
    );
    w.history.undo(&mut w.project).unwrap();
    assert_eq!(
        (rows(&w.project, clip), w.project.next_id()),
        (S0.to_vec(), 11)
    );
    w.roundtrip(set(2, &[]), changes(&[2], &[]));
}

#[test]
fn a_batch_unions_clips_and_lists_created_ids_in_order_and_rolls_back_whole() {
    let (mut w, _) = seeded();
    let one = [(0, 1, 1, 1)];
    let batch = Command::Batch(vec![add(2, &one), clip_on(1, 0, 10), add(10, &one)]);
    w.roundtrip(batch, changes(&[2, 10], &[9, 10, 11]));
    let broken = Command::Batch(vec![add(2, &one), remove(2, &[999])]);
    assert_eq!(w.fails(broken), "MissingNote(NoteId(999))");
    let missing = Command::Batch(vec![clip_on(1, 0, 10), add(99, &one)]);
    assert_eq!(w.fails(missing), "MissingNoteClip(ClipId(99))");
}

#[test]
fn cross_track_moves_and_legacy_moves_share_one_grouped_inverse() {
    let (mut w, clip) = seeded();
    let track = w.project.add_track("Destination").unwrap();
    let before = w.project.snapshot();
    let move_to = Command::MoveNoteClipTo {
        id: clip,
        track,
        start: Tick(120),
    };
    let expected = changes(&[clip.0], &[]);
    w.roundtrip(move_to, expected.clone());
    assert_eq!(shape(&w.project, clip.0), (track.0, 120, 1920, S0.len()));
    assert_eq!(rows(&w.project, clip), S0);
    w.history.undo(&mut w.project).unwrap();

    w.history.begin_group().unwrap();
    assert_eq!(
        w.run(Command::MoveNoteClipTo {
            id: clip,
            track,
            start: Tick(0),
        }),
        expected
    );
    assert_eq!(w.run(mv(clip.0, 480)), expected);
    assert!(w.run(mv(clip.0, 480)).is_empty());
    w.history.end_group().unwrap();
    let after = w.project.snapshot();
    assert_eq!(shape(&after, clip.0), (track.0, 480, 1920, S0.len()));
    assert_eq!(
        w.history.undo_changes(&mut w.project).unwrap(),
        Some(expected.clone())
    );
    assert_eq!(w.project, before);
    assert_eq!(
        w.history.redo_changes(&mut w.project).unwrap(),
        Some(expected)
    );
    assert_eq!(w.project, after);
}

#[test]
fn a_duplicate_preserves_all_rows_and_can_be_edited_independently() {
    let (mut w, id) = seeded();
    w.run(resize(id.0, 400));
    let source = w.project.note_clip(id).unwrap().clone();
    let copy = ClipId(9);
    w.roundtrip(
        Command::DuplicateNoteClip {
            id,
            track: source.track,
            start: Tick(960),
        },
        changes(&[copy.0], &[copy.0]),
    );
    assert_eq!(shape(&w.project, copy.0), (1, 960, 400, S0.len()));
    let expected = S0
        .into_iter()
        .enumerate()
        .map(|(index, (_, start, length, key, velocity))| {
            (10 + index as u64, start, length, key, velocity)
        })
        .collect::<Vec<_>>();
    assert_eq!(rows(&w.project, copy), expected);
    assert_eq!(w.project.note_clip(id), Some(&source));
    assert_eq!(w.project.next_id(), 16);

    w.run(remove(copy.0, &[10, 11]));
    assert_eq!(rows(&w.project, copy), expected[2..]);
    assert_eq!(w.project.note_clip(id), Some(&source));
}

#[test]
fn mixed_batches_report_audio_and_cross_track_note_clip_ids_in_either_order() {
    for audio_first in [true, false] {
        let (mut w, id) = seeded();
        let track = w.project.add_track("Destination").unwrap();
        let asset = w
            .project
            .add_asset("audio/source.wav", "a".repeat(64), 1, 48_000, 1_000)
            .unwrap();
        let audio = Command::AddClip {
            track: TrackId(1),
            asset,
            start: Tick(480),
            source_offset: 100,
            source_frames: 600,
        };
        let notes = Command::DuplicateNoteClip {
            id,
            track,
            start: Tick(960),
        };
        let first = w.project.next_id();
        let (commands, audio_id, note_id) = if audio_first {
            (vec![audio, notes], first, first + 1)
        } else {
            let audio_id = first + 1 + S0.len() as u64;
            (vec![notes, audio], audio_id, first)
        };
        let expected = ChangeSet {
            tracks: [TrackId(1)].into(),
            ..changes(&[note_id], &[first, audio_id.max(note_id)])
        };
        w.roundtrip(Command::Batch(commands), expected);
        assert_eq!(w.project.clips()[&ClipId(audio_id)].asset, asset);
        assert_eq!(shape(&w.project, note_id), (track.0, 960, 1_920, S0.len()));
        assert_eq!(rows(&w.project, id), S0);
    }
}

#[test]
fn editing_selected_rows_preserves_ids_and_reorders_by_start_and_id() {
    let (mut w, clip) = seeded();
    let notes = vec![
        Note {
            id: NoteId(7),
            start: Tick(1_920),
            length: Tick(20),
            key: 80,
            velocity: 0,
        },
        Note {
            id: NoteId(5),
            start: Tick(0),
            length: Tick(50),
            key: 127,
            velocity: 127,
        },
    ];
    let command = Command::EditNotes { clip, notes };
    w.roundtrip(command.clone(), changes(&[clip.0], &[]));
    let expected = [
        S0[0],
        (5, 0, 50, 127, 127),
        S0[1],
        S0[3],
        S0[5],
        (7, 1_920, 20, 80, 0),
    ];
    assert_eq!(rows(&w.project, clip), expected);
    assert_eq!(w.project.next_id(), 9);
    w.roundtrip(command, ChangeSet::default());
    w.roundtrip(
        Command::EditNotes {
            clip,
            notes: Vec::new(),
        },
        ChangeSet::default(),
    );
}

#[test]
fn splitting_a_note_clip_partitions_notes_preserves_expressions_and_roundtrips() {
    let mut w = World::new(1);
    let clip = w.clip(1, 480, 1_920);
    // Notes: before (0..240), spanning (240..1440 across rel=960), at/after (960..1440, 1440..1680)
    let ids = w.add(
        clip,
        &[
            (0, 240, 60, 90),
            (240, 1_200, 62, 100),
            (960, 480, 64, 110),
            (1_440, 240, 67, 80),
        ],
    );
    let expr = NoteExpression {
        release_velocity: 64,
        pitch_bend_cents: 25.0,
        chance: 0.8,
        ..Default::default()
    };
    w.run(Command::SetNoteExpression {
        note: ids[2],
        expression: Some(expr.clone()),
    });

    // Out-of-bounds split points must fail cleanly without mutating project
    let before_err = w.project.snapshot();
    assert!(w
        .history
        .do_changes(
            &mut w.project,
            Command::SplitNoteClip {
                id: clip,
                at: Tick(480),
            }
        )
        .is_err());
    assert!(w
        .history
        .do_changes(
            &mut w.project,
            Command::SplitNoteClip {
                id: clip,
                at: Tick(2_400),
            }
        )
        .is_err());
    assert!(w.project == before_err);

    // Split at absolute tick 1440 (rel = 960)
    let split_changes = w.run(Command::SplitNoteClip {
        id: clip,
        at: Tick(1_440),
    });
    assert_eq!(split_changes.created.len(), 1);
    let right = ClipId(split_changes.created[0]);

    // Left clip keeps before + truncated spanning note
    assert_eq!(shape(&w.project, clip.0), (1, 480, 960, 2));
    assert_eq!(
        rows(&w.project, clip),
        vec![(ids[0].0, 0, 240, 60, 90), (ids[1].0, 240, 720, 62, 100)]
    );

    // Right clip gets spanning continuation + shifted right notes keeping their IDs & expressions
    assert_eq!(shape(&w.project, right.0), (1, 1_440, 960, 3));
    let right_rows = rows(&w.project, right);
    assert_eq!(right_rows[0], (ids[2].0, 0, 480, 64, 110));
    assert_eq!(right_rows[1].1, 0);
    assert_eq!(right_rows[1].2, 480);
    assert_eq!(right_rows[1].3, 62);
    assert_ne!(right_rows[1].0, ids[1].0);
    assert_eq!(right_rows[2], (ids[3].0, 480, 240, 67, 80));
    assert_eq!(w.project.note_expression(ids[2]), Some(&expr));

    // Undo and redo round-trip
    let after_split = save_to_string(&w.project);
    w.history.undo(&mut w.project).unwrap();
    validate_project(&w.project).unwrap();
    assert_eq!(w.project.note_clips().len(), 1);
    assert_eq!(shape(&w.project, clip.0), (1, 480, 1_920, 4));
    assert_eq!(w.project.note_expression(ids[2]), Some(&expr));

    w.history.redo(&mut w.project).unwrap();
    validate_project(&w.project).unwrap();
    assert_eq!(save_to_string(&w.project), after_split);
}

#[test]
fn splitting_linked_and_contained_note_clip_unlinks_and_updates_container() {
    let mut w = World::new(1);
    let clip = w.clip(1, 0, 1_920);
    w.add(clip, &[(0, 480, 60, 100), (960, 480, 64, 100)]);

    // Link a duplicate sibling
    let link_changes = w.run(Command::DuplicateClipLinked {
        id: clip,
        track: TrackId(1),
        start: Tick(1_920),
    });
    let linked_sibling = ClipId(link_changes.created[0]);
    assert!(matches!(w.project.share_mode(clip), ShareMode::Linked(_)));

    // Nest primary clip into a container
    let nest_changes = w.run(Command::NestClipsToContainer {
        track: TrackId(1),
        children: vec![clip],
    });
    let container_id = ContainerId(nest_changes.created[0]);

    // Split primary clip at 960
    let split_changes = w.run(Command::SplitNoteClip {
        id: clip,
        at: Tick(960),
    });
    let right = ClipId(split_changes.created[0]);

    // Primary unlinked, sibling intact, container contains both clip and right
    assert_eq!(w.project.share_mode(clip), ShareMode::Independent);
    assert_eq!(
        w.project.note_clip(linked_sibling).unwrap().notes().len(),
        2
    );
    let container = &w.project.containers()[&container_id];
    assert!(container.children.contains(&clip));
    assert!(container.children.contains(&right));

    // Undo / Redo round-trip
    let saved = save_to_string(&w.project);
    w.history.undo(&mut w.project).unwrap();
    validate_project(&w.project).unwrap();
    assert!(!w.project.containers()[&container_id]
        .children
        .contains(&right));
    w.history.redo(&mut w.project).unwrap();
    validate_project(&w.project).unwrap();
    assert_eq!(save_to_string(&w.project), saved);
}

#[test]
fn split_expression_rebases_held_and_future_points_across_two_cuts() {
    let mut w = World::new(1);
    let clip = w.clip(1, 120, 1_080);
    let note = w.add(clip, &[(120, 960, 64, 96)])[0];
    let held = |offset, value| ExprBreakpoint {
        curve: SegmentCurve::Hold,
        ..ExprBreakpoint::new(Tick(offset), value)
    };
    let expression = NoteExpression {
        pitch_envelope: vec![held(0, -30.0), held(120, 120.0), held(480, 240.0)],
        pressure_envelope: vec![ExprBreakpoint::new(Tick(600), 0.625)],
        timbre: 0.375,
        ..Default::default()
    };
    w.run(Command::SetNoteExpression {
        note,
        expression: Some(expression.clone()),
    });
    let reader = required_reader(&w.project);
    let cut = |id, at| Command::SplitNoteClip { id, at: Tick(at) };
    let right = ClipId(w.run(cut(clip, 480)).created[0]);
    let middle = w.project.note_clip(right).unwrap().notes()[0].id;
    let mut left = expression.clone();
    left.pressure_envelope.clear();
    assert_eq!(w.project.note_expression(note), Some(&left));
    let mut expected = expression.clone();
    expected.pitch_envelope = vec![held(0, 120.0), held(240, 240.0)];
    expected.pressure_envelope = vec![ExprBreakpoint::new(Tick(360), 0.625)];
    assert_eq!(w.project.note_expression(middle), Some(&expected));

    let tail = ClipId(w.run(cut(right, 960)).created[0]);
    let end = w.project.note_clip(tail).unwrap().notes()[0].id;
    let mut right_after = expected;
    right_after.pitch_envelope = vec![held(0, 240.0)];
    right_after.pressure_envelope = vec![ExprBreakpoint::new(Tick(0), 0.625)];
    assert_eq!(w.project.note_expression(end), Some(&right_after));
    assert_eq!(required_reader(&w.project), reader);
    let saved = save_to_string(&w.project);
    assert!(w.history.undo(&mut w.project).unwrap());
    assert!(w.history.undo(&mut w.project).unwrap());
    assert_eq!(w.project.note_expression(note), Some(&expression));
    assert!(w.project.note_expression(middle).is_none());
    assert!(w.project.note_expression(end).is_none());
    assert!(w.history.redo(&mut w.project).unwrap());
    assert!(w.history.redo(&mut w.project).unwrap());
    assert_eq!(save_to_string(&w.project), saved);
}

#[test]
fn split_expression_does_not_rewrite_one_axis_when_another_is_not_representable() {
    let mut w = World::new(1);
    let clip = w.clip(1, 120, 1080);
    let note = w.add(clip, &[(120, 960, 64, 96)])[0];
    let expression = NoteExpression {
        pitch_envelope: vec![
            ExprBreakpoint {
                curve: SegmentCurve::SCurve { tension: 0.8 },
                ..ExprBreakpoint::new(Tick(0), 0.0)
            },
            ExprBreakpoint::new(Tick(480), 123.0),
        ],
        timbre_envelope: vec![ExprBreakpoint::new(Tick(720), 0.75)],
        ..Default::default()
    };
    w.run(Command::SetNoteExpression {
        note,
        expression: Some(expression.clone()),
    });
    let right = ClipId(
        w.run(Command::SplitNoteClip {
            id: clip,
            at: Tick(480),
        })
        .created[0],
    );
    let new = w.project.note_clip(right).unwrap().notes()[0].id;
    assert_eq!(w.project.note_expression(note), Some(&expression));
    assert_eq!(w.project.note_expression(new), Some(&expression));
}
