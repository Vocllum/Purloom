mod notes_common;

use notes_common::*;
use purloom_core::*;

fn track_project() -> Project {
    let mut project = Project::new();
    let name = "t".into();
    project.apply(Command::AddTrack { name }).unwrap();
    project
}

fn new_clip(project: &mut Project, start: i64) -> u64 {
    let id = project.next_id();
    project.apply(clip_on(1, start, 1)).unwrap();
    id
}

fn many(count: usize) -> Vec<Item> {
    let item = |index: usize| ((index % 1000) as i64, 1, (index % 128) as u8, 100);
    (0..count).map(item).collect()
}

fn first_note(project: &Project, clip: u64) -> u64 {
    project.note_clips()[&ClipId(clip)].notes()[0].id.0
}

fn refused(project: &mut Project, command: Command, what: &str) {
    let next_id = project.next_id();
    let error = project.apply(command).unwrap_err();
    assert_eq!(format!("{error:?}"), format!("LimitExceeded({what:?})"));
    assert_eq!(project.next_id(), next_id);
}

fn undo_refused(step: &Applied, project: &mut Project, what: &str) {
    let before = project.snapshot();
    let error = step.undo(project).unwrap_err();
    assert_eq!(format!("{error:?}"), format!("LimitExceeded({what:?})"));
    assert!(*project == before);
}

#[test]
fn a_project_takes_65536_note_clips_and_refuses_the_next_until_one_is_removed() {
    let mut project = track_project();
    for _ in 0..MAX_NOTE_CLIPS {
        project.apply(clip_on(1, 0, 1)).unwrap();
    }
    refused(&mut project, clip_on(1, 0, 1), "note clips");
    let removed = project.apply(drop_clip(2)).unwrap();
    project.apply(clip_on(1, 0, 1)).unwrap();
    undo_refused(&removed, &mut project, "note clips");
}

#[test]
fn a_clip_takes_200000_notes_and_refuses_one_more_in_every_way() {
    let mut project = track_project();
    let clip = new_clip(&mut project, 0);
    project.apply(add(clip, &many(MAX_NOTES_PER_CLIP))).unwrap();
    refused(&mut project, add(clip, &many(1)), "notes per clip");
    let too_many = set(clip, &many(MAX_NOTES_PER_CLIP + 1));
    refused(&mut project, too_many, "notes per clip");
    project.apply(set(clip, &many(MAX_NOTES_PER_CLIP))).unwrap();
    let first = first_note(&project, clip);
    let removed = project.apply(remove(clip, &[first])).unwrap();
    project.apply(add(clip, &many(1))).unwrap();
    undo_refused(&removed, &mut project, "notes per clip");
}

#[test]
fn a_project_takes_four_million_notes_and_refuses_one_more_in_every_way() {
    let mut project = track_project();
    let all = many(MAX_NOTES_PER_CLIP);
    let clips: Vec<u64> = (0..MAX_NOTES_PER_PROJECT / MAX_NOTES_PER_CLIP)
        .map(|index| new_clip(&mut project, index as i64))
        .collect();
    for &clip in &clips {
        project.apply(add(clip, &all)).unwrap();
    }
    let empty = new_clip(&mut project, 99);
    refused(&mut project, add(empty, &many(1)), "notes per project");
    refused(&mut project, set(empty, &many(1)), "notes per project");
    project.apply(set(clips[0], &all)).unwrap();

    let removed = project.apply(drop_clip(clips[1])).unwrap();
    project.apply(add(empty, &all)).unwrap();
    undo_refused(&removed, &mut project, "notes per project");

    let first = first_note(&project, clips[2]);
    let taken = project.apply(remove(clips[2], &[first])).unwrap();
    let spare = new_clip(&mut project, 98);
    project.apply(add(spare, &many(1))).unwrap();
    undo_refused(&taken, &mut project, "notes per project");

    let shrunk = project.apply(set(clips[3], &many(1))).unwrap();
    let rest = add(spare, &many(MAX_NOTES_PER_CLIP - 1));
    project.apply(rest).unwrap();
    undo_refused(&shrunk, &mut project, "notes per project");
}
