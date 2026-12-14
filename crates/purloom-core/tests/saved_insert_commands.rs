mod common;
#[path = "common/open.rs"]
mod open;

use std::sync::Arc;

use open::open_from_string;
use purloom_core::{
    required_reader, save_to_string, validate_project, Command, History, Project, SavedInsert,
    SavedInsertFormat, TrackId, MAX_PROJECT_INSERT_BYTES, MAX_SAVED_INSERT_BYTES,
    SAVED_INSERT_READER_VERSION,
};
use serde_json::{json, Value};

fn record(slot_id: u64, state: Arc<[u8]>) -> SavedInsert {
    SavedInsert {
        slot_id,
        format: SavedInsertFormat::Clap,
        stable_id: "org.example.keys".into(),
        name: "Keys".into(),
        version: "1.3.1".into(),
        binary_hash: [37; 32],
        state_hash: *blake3::hash(&state).as_bytes(),
        state,
    }
}

fn set(track: TrackId, insert: Option<SavedInsert>) -> Command {
    Command::SetSavedInsert { track, insert }
}

#[test]
fn a_slot_has_its_own_identity_and_a_captured_empty_state_is_not_removal() {
    let mut project = Project::new();
    let track = project.add_track("Keys").unwrap();
    let before = save_to_string(&project);
    let mut history = History::new();
    let empty = record(track.0, Arc::from([]));
    let changes = history
        .do_changes(&mut project, set(track, Some(empty.clone())))
        .unwrap();
    assert_eq!(changes.tracks.into_iter().collect::<Vec<_>>(), [track]);
    assert!(changes.created.is_empty());
    assert_eq!(required_reader(&project), SAVED_INSERT_READER_VERSION);
    assert_eq!(
        open_from_string(&save_to_string(&project))
            .unwrap()
            .saved_insert(track),
        Some(&empty)
    );
    assert!(history
        .commit_changes(&mut project, set(track, Some(empty)))
        .unwrap()
        .is_none());
    assert_eq!(history.undo_len(), 1);
    history.do_(&mut project, set(track, None)).unwrap();
    assert_eq!(save_to_string(&project), before);
    assert!(history.undo(&mut project).unwrap());
    assert!(project.saved_insert(track).unwrap().state.is_empty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), before);
}

#[test]
fn history_budgets_payloads_and_restores_the_source_slot_on_track_undo() {
    let mut project = Project::new();
    let track = project.add_track("Keys").unwrap();
    let mut history = History::new();
    let initial = record(180, vec![5; 65_536].into());
    history
        .do_(&mut project, set(track, Some(initial.clone())))
        .unwrap();
    assert!(history.approx_bytes() >= initial.state.len());
    let snapshot = project.snapshot();
    assert!(Arc::ptr_eq(
        &snapshot.saved_insert(track).unwrap().state,
        &initial.state
    ));
    let replacement = record(321, vec![8; 1024].into());
    history
        .do_(&mut project, set(track, Some(replacement.clone())))
        .unwrap();
    assert!(history.approx_bytes() >= 2 * initial.state.len() + replacement.state.len());
    history
        .do_(&mut project, Command::RemoveTrack { id: track })
        .unwrap();
    assert!(project.saved_inserts().is_empty());
    validate_project(&project).unwrap();
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.saved_insert(track), Some(&replacement));
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.saved_insert(track), Some(&initial));
    assert!(history.redo(&mut project).unwrap());
    assert!(history.redo(&mut project).unwrap());
    assert!(project.saved_inserts().is_empty());
    assert!(project.track(track).is_none());
}

#[test]
fn bad_identity_corrupt_state_or_mismatched_track_never_partly_apply() {
    let mut project = Project::new();
    let first = project.add_track("Keys").unwrap();
    let other = project.add_track("Lead").unwrap();
    let initial = record(63, Arc::from([9, 8, 7]));
    project.apply(set(first, Some(initial.clone()))).unwrap();
    let before = save_to_string(&project);
    let mut bad = record(64, Arc::from([1, 2]));
    bad.state_hash[13] ^= 1;
    for cmd in [
        set(other, Some(initial.clone())),
        set(TrackId(999), None),
        set(first, Some(bad.clone())),
        set(
            first,
            Some(SavedInsert {
                stable_id: "../other.clap".into(),
                ..initial.clone()
            }),
        ),
        set(
            first,
            Some(SavedInsert {
                name: "x\u{202e}y".into(),
                ..initial.clone()
            }),
        ),
        set(
            first,
            Some(SavedInsert {
                version: "v".repeat(513),
                ..initial.clone()
            }),
        ),
        set(
            first,
            Some(record(64, vec![0; MAX_SAVED_INSERT_BYTES + 1].into())),
        ),
        Command::Batch(vec![
            Command::RemoveTrack { id: first },
            set(other, Some(bad)),
        ]),
    ] {
        assert!(project.apply(cmd).is_err());
        assert_eq!(save_to_string(&project), before);
    }
    let mut duplicate: Value = serde_json::from_str(&before).unwrap();
    let mut row = duplicate["saved_inserts"][0].clone();
    row["track"] = json!(other.0);
    duplicate["saved_inserts"].as_array_mut().unwrap().push(row);
    assert!(open_from_string(&duplicate.to_string()).is_err());
}

#[test]
fn the_file_and_edit_limits_count_decoded_bytes_and_allow_replacement_at_the_ceiling() {
    assert_eq!(
        (MAX_SAVED_INSERT_BYTES, MAX_PROJECT_INSERT_BYTES),
        (1 << 20, 8 << 20)
    );
    let mut project = Project::new();
    let tracks: Vec<_> = (1..=9)
        .map(|i| project.add_track(format!("T{i}")).unwrap())
        .collect();
    let block: Arc<[u8]> = vec![0x9f; MAX_SAVED_INSERT_BYTES].into();
    for (slot, &track) in tracks[..8].iter().enumerate().rev() {
        project
            .apply(set(track, Some(record(101 + slot as u64, block.clone()))))
            .unwrap();
    }
    project
        .apply(set(tracks[3], Some(record(555, block))))
        .unwrap();
    assert!(project
        .apply(set(tracks[8], Some(record(999, Arc::from([1])))))
        .is_err());
    let bytes = save_to_string(&project);
    let reopened = open_from_string(&bytes).unwrap();
    assert_eq!(reopened.saved_inserts(), project.saved_inserts());
    let mut file: Value = serde_json::from_str(&bytes).unwrap();
    let rows = file["saved_inserts"].as_array_mut().unwrap();
    assert_eq!(rows[0]["track"], tracks[0].0);
    assert_eq!(
        rows[0]["state"].as_str().unwrap().len(),
        2 * MAX_SAVED_INSERT_BYTES
    );
    let mut extra = rows[0].clone();
    extra["track"] = json!(tracks[8].0);
    extra["slot_id"] = json!(999);
    extra["state"] = json!("01");
    extra["state_hash"] = json!(blake3::hash(&[1]).to_hex().to_string());
    rows.push(extra);
    assert!(open_from_string(&file.to_string()).is_err());
    file["saved_inserts"].as_array_mut().unwrap().truncate(1);
    file["saved_inserts"][0]["state"] = json!("00".repeat(MAX_SAVED_INSERT_BYTES + 1));
    file["saved_inserts"][0]["state_hash"] =
        json!(blake3::hash(&vec![0; MAX_SAVED_INSERT_BYTES + 1])
            .to_hex()
            .to_string());
    assert!(open_from_string(&file.to_string()).is_err());
}
