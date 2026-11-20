mod notes_common;

use notes_common::*;
use purloom_core::*;

const GOOD: Item = (0, 10, 60, 100);

fn world() -> (World, ClipId) {
    let mut world = World::new(1);
    let clip = world.clip(1, 0, 1920);
    let rows = [(0, 480, 60, 90), (480, 480, 62, 80), (960, 480, 64, 70)];
    world.add(clip, &rows);
    (world, clip)
}

#[test]
#[rustfmt::skip]
fn a_failing_command_changes_nothing_and_names_what_is_wrong() {
    let (mut w, _) = world();
    let other = w.clip(1, 0, 100);
    w.add(other, &[GOOD]);
    let max = MAX_TIME;
    let cases: Vec<(Command, &str)> = vec![
        (clip_on(99, 0, 100), "MissingTrack(TrackId(99))"),
        (clip_on(1, 0, 0), "LimitExceeded(\"clip length\")"),
        (clip_on(1, 0, i64::MIN), "LimitExceeded(\"clip length\")"),
        (clip_on(1, -1, 10), "LimitExceeded(\"clip start\")"),
        (clip_on(1, i64::MAX, 1), "LimitExceeded(\"clip start\")"),
        (clip_on(1, max, 1), "LimitExceeded(\"clip end\")"),
        (clip_on(1, 5, i64::MAX), "LimitExceeded(\"clip end\")"),
        (mv(99, 0), "MissingNoteClip(ClipId(99))"),
        (mv(2, -1), "LimitExceeded(\"clip start\")"),
        (mv(2, max - 10), "LimitExceeded(\"clip end\")"),
        (Command::DuplicateNoteClip { id: ClipId(99), track: TrackId(1), start: Tick(0) }, "MissingNoteClip(ClipId(99))"),
        (Command::DuplicateNoteClip { id: ClipId(2), track: TrackId(99), start: Tick(0) }, "MissingTrack(TrackId(99))"),
        (Command::DuplicateNoteClip { id: ClipId(2), track: TrackId(1), start: Tick(-1) }, "LimitExceeded(\"clip start\")"),
        (Command::DuplicateNoteClip { id: ClipId(2), track: TrackId(1), start: Tick(max - 10) }, "LimitExceeded(\"clip end\")"),
        (resize(1, 5), "MissingNoteClip(ClipId(1))"),
        (resize(2, 0), "LimitExceeded(\"clip length\")"),
        (resize(2, max + 1), "LimitExceeded(\"clip end\")"),
        (drop_clip(99), "MissingNoteClip(ClipId(99))"),
        (add(99, &[GOOD]), "MissingNoteClip(ClipId(99))"),
        (add(2, &[GOOD, (0, 10, 128, 100)]), "LimitExceeded(\"note key\")"),
        (add(2, &[GOOD, (0, 10, 60, 128)]), "LimitExceeded(\"note velocity\")"),
        (add(2, &[GOOD, (0, 0, 60, 100)]), "LimitExceeded(\"note length\")"),
        (add(2, &[GOOD, (-1, 10, 60, 100)]), "LimitExceeded(\"note start\")"),
        (add(2, &[GOOD, (max, 1, 60, 100)]), "LimitExceeded(\"note end\")"),
        (add(2, &[GOOD, (0, i64::MAX, 60, 100)]), "LimitExceeded(\"note end\")"),
        (add(2, &[(-1, 0, 200, 200)]), "LimitExceeded(\"note start\")"),
        (add(2, &[(0, 0, 200, 200)]), "LimitExceeded(\"note length\")"),
        (add(2, &[(0, 1, 200, 200)]), "LimitExceeded(\"note key\")"),
        (remove(99, &[3]), "MissingNoteClip(ClipId(99))"),
        (remove(2, &[3, 999]), "MissingNote(NoteId(999))"),
        (remove(2, &[3, 4, 3]), "MissingNote(NoteId(3))"),
        (remove(2, &[999, 3, 3]), "MissingNote(NoteId(999))"),
        (remove(2, &[3, 999, 3]), "MissingNote(NoteId(999))"),
        (remove(6, &[3]), "MissingNote(NoteId(3))"),
        (remove(2, &[7]), "MissingNote(NoteId(7))"),
        (remove(2, &[1]), "MissingNote(NoteId(1))"),
        (set(99, &[GOOD]), "MissingNoteClip(ClipId(99))"),
        (set(2, &[GOOD, (0, 10, 60, 255)]), "LimitExceeded(\"note velocity\")"),
    ];
    for (command, expected) in cases {
        let label = format!("{command:?}");
        assert_eq!(w.fails(command), expected, "{label}");
    }
}

#[test]
fn extremes_at_the_edge_of_the_time_range_are_accepted() {
    let (mut w, clip) = world();
    w.run(mv(2, MAX_TIME - 1920));
    assert_eq!(w.fails(resize(2, 1921)), "LimitExceeded(\"clip end\")");
    w.run(resize(2, 1));
    w.run(add(2, &[(MAX_TIME - 1, 1, 127, 127), (0, MAX_TIME, 0, 0)]));
    let rows = rows(&w.project, clip);
    assert_eq!(rows[1], (7, 0, MAX_TIME, 0, 0));
    assert_eq!(rows[4], (6, MAX_TIME - 1, 1, 127, 127));
    w.run(resize(2, 1920));
}

#[test]
fn a_track_with_a_note_clip_cannot_be_removed_until_the_clip_is_gone() {
    let (mut w, clip) = world();
    let remove_track = Command::RemoveTrack { id: TrackId(1) };
    assert_eq!(w.fails(remove_track.clone()), "TrackInUse(TrackId(1))");
    w.run(drop_clip(clip.0));
    w.run(remove_track);
    w.history.undo(&mut w.project).unwrap();
    w.history.undo(&mut w.project).unwrap();
    assert_eq!(rows(&w.project, clip).len(), 3);
}

#[test]
fn invalid_moves_and_note_updates_are_atomic_even_inside_a_batch() {
    let (mut w, clip) = world();
    let destination = w.project.add_track("Destination").unwrap();
    let other = w.clip(destination.0, 0, 1);
    let foreign = w.add(other, &[GOOD])[0];
    let row = w.project.note_clip(clip).unwrap().notes()[0];
    let row = Note {
        start: Tick(1),
        ..row
    };
    let second = w.project.note_clip(clip).unwrap().notes()[1];
    let move_to = |track, start| Command::MoveNoteClipTo {
        id: clip,
        track,
        start: Tick(start),
    };
    let update = |notes| Command::EditNotes { clip, notes };
    assert_eq!(
        w.fails(move_to(TrackId(99), 1)),
        "MissingTrack(TrackId(99))"
    );
    assert_eq!(
        w.fails(move_to(destination, MAX_TIME)),
        "LimitExceeded(\"clip end\")"
    );
    assert_eq!(w.fails(update(vec![row, row])), "DuplicateId { id: 3 }");
    assert_eq!(
        w.fails(update(vec![
            row,
            Note {
                id: foreign,
                ..second
            }
        ])),
        format!("MissingNote({foreign:?})")
    );
    for (invalid, field) in [
        (
            Note {
                start: Tick(-1),
                ..second
            },
            "start",
        ),
        (
            Note {
                length: Tick(0),
                ..second
            },
            "length",
        ),
        (
            Note {
                length: Tick(i64::MAX),
                ..second
            },
            "end",
        ),
        (Note { key: 128, ..second }, "key"),
        (
            Note {
                velocity: 128,
                ..second
            },
            "velocity",
        ),
    ] {
        assert_eq!(
            w.fails(update(vec![row, invalid])),
            format!("LimitExceeded(\"note {field}\")")
        );
    }
    let broken = Command::Batch(vec![
        move_to(destination, 240),
        update(vec![row]),
        move_to(TrackId(99), 0),
    ]);
    assert_eq!(w.fails(broken), "MissingTrack(TrackId(99))");
}

fn project(commands: &[Command]) -> Project {
    let mut project = Project::new();
    let name = "t".into();
    project.apply(Command::AddTrack { name }).unwrap();
    for command in commands {
        project.apply(command.clone()).unwrap();
    }
    project
}

#[test]
#[rustfmt::skip]
fn a_step_replayed_where_its_ids_are_taken_or_unknown_fails_without_a_change() {
    let (c, g) = (clip_on(1, 0, 100), [GOOD]);
    let track = Command::AddTrack { name: "t".into() };
    let gone = vec![c.clone(), drop_clip(2), Command::RemoveTrack { id: TrackId(1) }];
    type Case = (Vec<Command>, Command, bool, Vec<Command>, &'static str);
    let cases: Vec<Case> = vec![
        (vec![c.clone()], add(2, &g), false, vec![c.clone(), add(2, &g)], "DuplicateId { id: 3 }"),
        (vec![c.clone(), c.clone()], add(2, &g), false, vec![c.clone(), c.clone(), add(3, &g)], "DuplicateId { id: 4 }"),
        (vec![c.clone()], add(2, &g), false, vec![c.clone()], "IdNotBelowNextId { id: 3, next_id: 3 }"),
        (vec![c.clone()], add(2, &g), false, vec![c.clone(), track], "DuplicateId { id: 3 }"),
        (vec![c.clone()], add(2, &g), false, vec![c.clone(), c.clone()], "DuplicateId { id: 3 }"),
        (vec![c.clone(), add(2, &g)], set(2, &g), false, vec![c.clone(), add(2, &g)], "IdNotBelowNextId { id: 4, next_id: 4 }"),
        (vec![c.clone()], drop_clip(2), true, vec![c.clone()], "DuplicateId { id: 2 }"),
        (vec![c.clone()], drop_clip(2), true, gone, "MissingTrack(TrackId(1))"),
        (vec![c.clone(), c.clone(), add(3, &g)], drop_clip(3), true, vec![c.clone(), add(2, &[GOOD, GOOD])], "DuplicateId { id: 4 }"),
    ];
    for (source, step, undo, target, expected) in cases {
        let applied = project(&source).apply(step).unwrap();
        let mut target = project(&target);
        let before = target.snapshot();
        let outcome = if undo { applied.undo(&mut target) } else { applied.redo(&mut target) };
        assert!(target == before);
        validate_project(&target).unwrap();
        assert_eq!(format!("{:?}", outcome.unwrap_err()), expected);
    }
}
