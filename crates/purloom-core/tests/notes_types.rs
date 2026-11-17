mod notes_common;

use notes_common::*;
use purloom_core::*;

#[test]
fn notes_in_matches_a_naive_filter_and_clips_are_found_by_id_and_by_track_in_id_order() {
    let mut w = World::new(2);
    let clip = w.clip(1, 480, 100_000);
    let other = w.clip(2, 0, 10);
    let later = w.clip(1, 20, 10);
    let items: Vec<(i64, i64, u8, u8)> = (0..500)
        .map(|i| {
            let (start, length) = ((i * 7_919 + 13) % 3_000, 1 + i % 50);
            (start, length, (i % 128) as u8, (i * 5 % 128) as u8)
        })
        .collect();
    w.add(clip, &items);
    let all = w.project.note_clips()[&clip].notes().to_vec();
    let edges = [i64::MIN, 0, 1, 3_000, i64::MAX];
    for from in (-100..3_200).step_by(53).chain(edges) {
        for to in (-100..3_200).step_by(61).chain(edges) {
            let expected: Vec<Note> = all
                .iter()
                .copied()
                .filter(|note| from <= note.start.0 && note.start.0 < to)
                .collect();
            let found = w.project.notes_in(clip, Tick(from), Tick(to));
            assert_eq!(found, expected.as_slice(), "[{from}, {to})");
        }
    }
    let missing = w.project.notes_in(ClipId(999), Tick(0), Tick(10));
    assert!(missing.is_empty());
    let on = |track| -> Vec<ClipId> {
        let clips = w.project.track_note_clips(TrackId(track));
        clips.map(|clip| clip.id).collect()
    };
    assert_eq!(
        (on(1), on(2), on(99)),
        (vec![clip, later], vec![other], vec![])
    );
    let found = |id| {
        w.project
            .note_clip(id)
            .map(|c| (c.track, c.start, c.length))
    };
    assert_eq!(found(other), Some((TrackId(2), Tick(0), Tick(10))));
    assert_eq!(found(later), Some((TrackId(1), Tick(20), Tick(10))));
    assert_eq!((found(ClipId(1)), found(ClipId(999))), (None, None));
}

#[test]
#[rustfmt::skip]
fn notes_may_overlap_repeat_a_key_pass_the_clip_end_and_keep_a_zero_velocity() {
    let mut w = World::new(1);
    let clip = w.clip(1, 0, 100);
    w.add(clip, &[(0, 50, 60, 100), (0, 50, 60, 100), (10, 500, 60, 0), (5000, 10, 61, 64)]);
    let expected = [(3, 0, 50, 60, 100), (4, 0, 50, 60, 100), (5, 10, 500, 60, 0), (6, 5000, 10, 61, 64)];
    assert_eq!(rows(&w.project, clip), expected);
    w.roundtrip(resize(2, 20), changes(&[2], &[]));
    assert_eq!(rows(&w.project, clip), expected);
}

#[test]
fn a_group_is_one_undo_step_and_moves_of_a_note_clip_merge_in_it_but_resizes_do_not() {
    let mut w = World::new(1);
    let before = w.project.snapshot();
    w.history.begin_group().unwrap();
    let clip = w.clip(1, 0, 100);
    w.add(clip, &[(0, 10, 60, 100), (10, 10, 62, 100)]);
    w.run(mv(2, 480));
    w.run(remove(2, &[3]));
    w.history.end_group().unwrap();
    let after = w.project.snapshot();
    w.history.undo(&mut w.project).unwrap();
    assert!(same_modulo_next_id(&w.project, &before));
    w.history.redo(&mut w.project).unwrap();
    assert!(w.project == after);

    let drag = |by_resize: bool, count: i64| {
        let mut w = World::new(1);
        let id = w.clip(1, 0, 1000).0;
        w.history.begin_group().unwrap();
        for step in 1..=count {
            let command = if by_resize {
                resize(id, 100 + step)
            } else {
                mv(id, 10 * step)
            };
            w.history.do_(&mut w.project, command).unwrap();
        }
        w.history.end_group().unwrap();
        let bytes = w.history.approx_bytes();
        w.history.undo(&mut w.project).unwrap();
        let clip = &w.project.note_clips()[&ClipId(id)];
        assert_eq!((clip.start, clip.length), (Tick(0), Tick(1000)));
        bytes
    };
    assert_eq!(drag(false, 1), drag(false, 3));
    assert!(drag(true, 3) > drag(true, 1));
}

#[test]
fn a_group_merges_the_moves_of_one_note_clip_only_and_undoes_and_redoes_every_command() {
    let drags = vec![mv(2, 10), mv(3, 510), mv(2, 20), mv(3, 520)];
    let rewrites = vec![set(2, &[(0, 10, 60, 100)]), mv(2, 30)];
    for commands in [drags, rewrites] {
        let mut w = World::new(1);
        w.clip(1, 0, 100);
        w.clip(1, 500, 100);
        let before = w.project.snapshot();
        w.history.begin_group().unwrap();
        for command in commands {
            w.run(command);
        }
        w.history.end_group().unwrap();
        let after = w.project.snapshot();
        w.history.undo(&mut w.project).unwrap();
        assert!(same_modulo_next_id(&w.project, &before));
        w.history.redo(&mut w.project).unwrap();
        assert!(w.project == after);
    }
}

#[test]
fn the_history_byte_budget_counts_the_rows_of_a_set_a_removal_and_a_removed_clip() {
    let items: Vec<(i64, i64, u8, u8)> = (0..10_000).map(|index| (index, 1, 60, 100)).collect();
    let (row_bytes, id_bytes) = (10_000 * size_of::<Note>(), 10_000 * size_of::<NoteId>());
    let mut w = World::new(1);
    let clip = w.clip(1, 0, 100_000);
    let held = w.add(clip, &items);
    let mut bytes = |command| {
        let mut history = History::new();
        history.do_(&mut w.project, command).unwrap();
        let bytes = history.approx_bytes();
        history.undo(&mut w.project).unwrap();
        bytes
    };
    assert!(bytes(set(clip.0, &items)) >= 2 * row_bytes);
    assert!(bytes(Command::RemoveNotes { clip, ids: held }) >= row_bytes + id_bytes);
    assert!(bytes(drop_clip(clip.0)) >= row_bytes);
}
