mod common;
mod notes_common;
#[path = "common/open.rs"]
mod open;

use notes_common::{add, changes, clip_on, set, World};
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};

const V2_NOTES: &str = include_str!("golden/v2_notes.purloom");
const MAX: i64 = MAX_TIME;

fn golden() -> Value {
    serde_json::from_str(V2_NOTES).unwrap()
}

fn load(value: &Value) -> Result<Project> {
    open_from_string(&serde_json::to_string(value).unwrap())
}

fn mutated(edits: &[(&str, Value)]) -> String {
    let mut value = golden();
    for (pointer, new) in edits {
        *value.pointer_mut(pointer).unwrap() = new.clone();
    }
    match load(&value) {
        Ok(_) => "accepted".to_owned(),
        Err(error) => format!("{error:?}"),
    }
}

#[test]
#[rustfmt::skip]
fn damaged_rows_clips_ids_and_shapes_give_the_documented_error() {
    let cases: Vec<(Vec<(&str, Value)>, &str)> = vec![
        (vec![("/note_clips/0/notes/0/1", json!(-1))], "LimitExceeded(\"note start\")"),
        (vec![("/note_clips/0/notes/0/2", json!(0))], "LimitExceeded(\"note length\")"),
        (vec![("/note_clips/0/notes/5/1", json!(MAX))], "LimitExceeded(\"note end\")"),
        (vec![("/note_clips/0/notes/0/3", json!(128))], "LimitExceeded(\"note key\")"),
        (vec![("/note_clips/0/notes/0/4", json!(128))], "LimitExceeded(\"note velocity\")"),
        (vec![("/note_clips/0/length", json!(0))], "LimitExceeded(\"clip length\")"),
        (vec![("/note_clips/0/start", json!(-1))], "LimitExceeded(\"clip start\")"),
        (vec![("/note_clips/0/start", json!(MAX)), ("/note_clips/0/length", json!(1))], "LimitExceeded(\"clip end\")"),
        (vec![("/note_clips/0/track", json!(99))], "MissingTrack(TrackId(99))"),
        (vec![("/note_clips/1/track", json!(3))], "MissingTrack(TrackId(3))"),
        (vec![("/note_clips/0/notes/1/0", json!(6))], "DuplicateId { id: 6 }"),
        (vec![("/note_clips/1/notes/0/0", json!(6))], "DuplicateId { id: 6 }"),
        (vec![("/note_clips/1/id", json!(3))], "DuplicateId { id: 3 }"),
        (vec![("/note_clips/0/notes/0/0", json!(4))], "DuplicateId { id: 4 }"),
        (vec![("/note_clips/0/notes/0/0", json!(1))], "DuplicateId { id: 1 }"),
        (vec![("/note_clips/0/notes/0/0", json!(15))], "IdNotBelowNextId { id: 15, next_id: 15 }"),
        (vec![("/note_clips/1/id", json!(99))], "IdNotBelowNextId { id: 99, next_id: 15 }"),
        (vec![("/next_id", json!(14))], "IdNotBelowNextId { id: 14, next_id: 14 }"),
        (vec![("/note_clips/0/notes/0", json!([7, 240, 480, 60, 80])), ("/note_clips/0/notes/1", json!([6, 0, 960, 60, 90]))], "InvariantViolation(NoteOrder)"),
        (vec![("/note_clips/0/notes/2", json!([8, 480, 480, 67, 100])), ("/note_clips/0/notes/3", json!([5, 480, 480, 64, 100]))], "InvariantViolation(NoteOrder)"),
        (vec![("/note_clips/0/notes/0", json!([6, 0, 960, 60]))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0", json!([]))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0", json!(null))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0", json!({"id": 6}))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0/0", json!("6"))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0/0", json!(-6))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0/1", json!(1.5))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0/3", json!(256))], "InvalidJson"),
        (vec![("/note_clips/0/notes/0/4", json!(true))], "InvalidJson"),
        (vec![("/note_clips/0/notes", json!({}))], "InvalidJson"),
        (vec![("/note_clips/0/id", json!("3"))], "InvalidJson"),
        (vec![("/note_clips/0", json!([]))], "InvalidJson"),
        (vec![("/note_clips", json!(null))], "InvalidJson"),
        (vec![("/note_clips", json!(5))], "InvalidJson"),
    ];
    for (edits, expected) in cases {
        let found = mutated(&edits);
        assert!(found.starts_with(expected) && (expected == "InvalidJson" || found == expected), "{edits:?}: {found}");
    }
}

fn big_file(clips: usize, rows: usize) -> String {
    let mut value = golden();
    value.as_object_mut().unwrap().remove("note_clips");
    value["next_id"] = json!(3 + clips + clips * rows);
    let mut text = serde_json::to_string(&value).unwrap();
    text.pop();
    text.push_str(",\"note_clips\":[");
    for clip in 0..clips {
        let (id, comma) = (3 + clip, if clip > 0 { "," } else { "" });
        let head =
            format!("{comma}{{\"id\":{id},\"track\":1,\"start\":0,\"length\":10,\"notes\":[");
        text.push_str(&head);
        for row in 0..rows {
            let (id, comma) = (
                3 + clips + clip * rows + row,
                if row > 0 { "," } else { "" },
            );
            text.push_str(&format!("{comma}[{id},0,1,60,100]"));
        }
        text.push_str("]}");
    }
    text.push_str("]}");
    text
}

#[test]
fn the_size_limits_hold_at_the_edge_when_a_file_is_loaded() {
    let wide = open_from_string(&big_file(1, MAX_NOTES_PER_CLIP)).unwrap();
    let many = open_from_string(&big_file(21, 10_000)).unwrap();
    let clips = open_from_string(&big_file(MAX_NOTE_CLIPS, 0)).unwrap();
    assert_eq!(
        wide.note_clips()[&ClipId(3)].notes().len(),
        MAX_NOTES_PER_CLIP
    );
    assert_eq!(many.note_clips().len(), 21);
    assert_eq!(clips.note_clips().len(), MAX_NOTE_CLIPS);
    let over = big_file(1, MAX_NOTES_PER_CLIP + 1);
    let cases = [
        (over.replacen("[4,0,", "[3,0,", 1), "notes per clip"),
        (over, "notes per clip"),
        (big_file(MAX_NOTE_CLIPS + 1, 0), "note clips"),
    ];
    for (text, what) in cases {
        let error = open_from_string(&text).unwrap_err();
        assert_eq!(format!("{error:?}"), format!("LimitExceeded({what:?})"));
    }
}

fn padded_newer_file(total: usize) -> String {
    let mut value = golden();
    let row = value["note_clips"][0]["notes"][0].as_array_mut().unwrap();
    row.push(json!(0));
    let mut text = serde_json::to_string(&value).unwrap();
    text.push_str(&" ".repeat(total - text.len()));
    text
}

#[test]
fn a_newer_file_that_needs_pruning_is_pruned_only_up_to_32_mib() {
    let limit = 32 * 1024 * 1024;
    assert!(open_from_string(&padded_newer_file(limit)).is_ok());
    let refused = open_from_string(&padded_newer_file(limit + 1));
    assert!(matches!(refused, Err(Error::InvalidJson(_))), "{refused:?}");
}

#[test]
#[rustfmt::skip]
fn every_cell_replaced_by_a_hostile_value_never_panics_and_accepted_files_are_valid() {
    let pool = [json!(-1), json!(0), json!(127), json!(128), json!(256), json!(MAX), json!(MAX + 1), json!(u64::MAX), json!(i64::MIN), json!(1.5), json!("x"), json!(null)];
    let mut cells = Vec::new();
    for (clip, value) in golden()["note_clips"].as_array().unwrap().iter().enumerate() {
        cells.extend(["id", "track", "start", "length"].map(|field| format!("/note_clips/{clip}/{field}")));
        let rows = value["notes"].as_array().unwrap().len();
        cells.extend((0..5 * rows).map(|cell| format!("/note_clips/{clip}/notes/{}/{}", cell / 5, cell % 5)));
    }
    for cell in &cells {
        for hostile in &pool {
            let mut value = golden();
            *value.pointer_mut(cell).unwrap() = hostile.clone();
            if let Ok(project) = load(&value) {
                validate_project(&project).unwrap();
            }
        }
    }
}

#[test]
fn an_exhausted_id_allocator_refuses_note_commands_and_changes_nothing() {
    let (one, two) = ([(0, 1, 60, 100)], [(0, 1, 60, 100), (1, 1, 60, 100)]);
    let cases = [
        (u64::MAX, clip_on(1, 0, 1)),
        (u64::MAX, add(3, &one)),
        (u64::MAX, set(3, &one)),
        (u64::MAX - 1, add(3, &two)),
    ];
    for (next_id, command) in cases {
        let mut value = golden();
        value["next_id"] = json!(next_id);
        let mut project = load(&value).unwrap();
        let before = project.snapshot();
        let error = project.apply(command).unwrap_err();
        assert_eq!(format!("{error:?}"), "IdExhausted");
        assert!(project == before);
    }
}

#[test]
fn near_exhaustion_a_mixed_batch_keeps_project_and_history_in_both_orders() {
    let mut project = load(&golden()).unwrap();
    let asset = project
        .add_asset("audio/source.wav", "a".repeat(64), 1, 48_000, 1_000)
        .unwrap();
    let id = ClipId(3);
    let track = TrackId(2);
    let rows = project.note_clip(id).unwrap().notes().len() as u64;
    let next_id = u64::MAX - (1 + rows);
    let mut saved: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    saved["next_id"] = json!(next_id);
    let mut w = World {
        project: load(&saved).unwrap(),
        history: History::new(),
    };
    w.run(Command::RenameTrack {
        id: track,
        name: "Renamed".into(),
    });
    assert!(w.history.undo(&mut w.project).unwrap());
    w.history.mark_saved();

    let duplicate = Command::DuplicateNoteClip {
        id,
        track,
        start: Tick(960),
    };
    let audio = Command::AddClip {
        track,
        asset,
        start: Tick(0),
        source_offset: 0,
        source_frames: 1_000,
    };
    for commands in [
        vec![audio.clone(), duplicate.clone()],
        vec![duplicate.clone(), audio],
    ] {
        assert_eq!(w.fails(Command::Batch(commands)), "IdExhausted");
        assert!(!w.history.is_dirty());
    }
    assert!(w.history.redo(&mut w.project).unwrap());
    assert_eq!(w.project.tracks()[1].name, "Renamed");

    w.roundtrip(duplicate.clone(), changes(&[next_id], &[next_id]));
    assert_eq!(w.project.next_id(), u64::MAX);
    assert_eq!(w.fails(duplicate), "IdExhausted");
    let written = save_to_string(&w.project);
    assert_eq!(required_reader(&w.project), 2);
    assert_eq!(open_from_string(&written).unwrap(), w.project);
}
