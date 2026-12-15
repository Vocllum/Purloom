mod common;
#[path = "common/full.rs"]
mod full;
mod notes_common;
#[path = "common/open.rs"]
mod open;

use std::fs;

use common::TestDirectory;
use full::full_project;
use notes_common::*;
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};

const V1_FULL: &str = include_str!("golden/v1_full.purloom");
const V2_NOTES: &str = include_str!("golden/v2_notes.purloom");

#[rustfmt::skip]
const LEAD: [Item; 6] = [(480, 480, 64, 100), (0, 960, 60, 90), (240, 480, 60, 80), (480, 480, 67, 100), (1800, 480, 72, 110), (2400, 240, 48, 0)];
#[rustfmt::skip]
const BASS: [Item; 4] = [(0, 120, 36, 127), (0, 120, 36, 127), (60, 120, 36, 100), (120, 240, 38, 64)];

#[rustfmt::skip]
fn golden_project() -> Project {
    let mut project = Project::new();
    for name in ["Lead", "Bass"] { project.apply(Command::AddTrack { name: name.into() }).unwrap(); }
    for command in [clip_on(1, 0, 1920), clip_on(2, 960, 480), add(3, &LEAD), add(4, &BASS)] { project.apply(command).unwrap(); }
    project
}

fn extra_columns(value: &mut Value) {
    for clip in value["note_clips"].as_array_mut().unwrap() {
        for row in clip["notes"].as_array_mut().unwrap() {
            row.as_array_mut().unwrap().push(json!("future"));
        }
    }
}

fn extra_keys(value: &mut Value) {
    for clip in value["note_clips"].as_array_mut().unwrap() {
        clip["zz_future"] = json!(1);
    }
}

fn variant(version: u64, min_reader: u64, edit: fn(&mut Value)) -> String {
    let mut value: Value = serde_json::from_str(V2_NOTES).unwrap();
    value["version"] = json!(version);
    value["min_reader"] = json!(min_reader);
    edit(&mut value);
    serde_json::to_string_pretty(&value).unwrap()
}

#[test]
fn the_notes_project_saves_the_golden_bytes_and_the_golden_loads_back_to_it() {
    assert_eq!(save_to_string(&golden_project()), V2_NOTES);
    let loaded = open_from_string(V2_NOTES).unwrap();
    assert!(loaded == golden_project());
    assert_eq!(save_to_string(&loaded), V2_NOTES);
    assert_eq!(rows(&loaded, ClipId(4))[3], (14, 120, 240, 38, 64));
    assert_eq!(rows(&loaded, ClipId(3))[5], (10, 2400, 240, 48, 0));
}

#[test]
fn the_reader_version_is_two_exactly_when_the_project_holds_a_note_clip() {
    let reader = |text: &str| serde_json::from_str::<Value>(text).unwrap()["min_reader"].as_u64();
    assert_eq!(required_reader(&golden_project()), 2);
    assert_eq!([reader(V2_NOTES), reader(V1_FULL)], [Some(2), Some(1)]);
    let mut project = full_project();
    assert_eq!(save_to_string(&project), V1_FULL);
    let track = project.tracks()[0].id.0;
    let mut history = History::new();
    history.do_(&mut project, clip_on(track, 0, 1)).unwrap();
    let written = save_to_string(&project);
    assert_eq!(required_reader(&project), 2);
    assert!(reader(&written) == Some(2) && written.contains("\"notes\": []"));
    history.undo(&mut project).unwrap();
    let again = save_to_string(&project);
    let kept = |text: &str| -> Vec<String> {
        let lines = text.lines().filter(|line| !line.contains("\"next_id\""));
        lines.map(str::to_owned).collect()
    };
    assert_eq!(required_reader(&project), 1);
    assert!(reader(&again) == Some(1) && kept(&again) == kept(V1_FULL));
}

#[test]
fn a_newer_file_with_extra_columns_or_keys_loads_pruned_and_a_version_one_file_refuses_them() {
    for edit in [extra_columns as fn(&mut Value), extra_keys] {
        for (version, min_reader) in [(2, 2), (3, 2)] {
            let loaded = open_from_string(&variant(version, min_reader, edit)).unwrap();
            assert!(loaded == golden_project());
        }
        let strict = open_from_string(&variant(1, 1, edit));
        assert!(matches!(strict, Err(Error::InvalidJson(_))), "{strict:?}");
    }
    let reader = purloom_core::CLIP_MUTE_READER_VERSION + 1;
    let beyond = open_from_string(&variant(reader, reader, extra_columns));
    assert!(matches!(
        beyond,
        Err(Error::UnsupportedVersion { version }) if version == reader
    ));
}

#[test]
fn a_version_one_file_that_holds_note_clips_loads_and_is_written_back_as_version_two() {
    let loaded = open_from_string(&variant(1, 1, |_| {})).unwrap();
    assert!(loaded == golden_project());
    assert_eq!(save_to_string(&loaded), V2_NOTES);
}

#[test]
fn saving_over_a_notes_file_works_and_a_file_with_extra_columns_is_protected() {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    let mut project = golden_project();
    save_atomic(&project, &path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), V2_NOTES);
    project.apply(mv(3, 480)).unwrap();
    save_atomic(&project, &path).unwrap();
    assert!(open_project(&path).unwrap().project == project);
    assert!(directory.path().join("project.purloom.bak").exists());
    fs::write(&path, variant(2, 2, extra_columns)).unwrap();
    let refused = save_atomic(&project, &path).unwrap_err();
    assert!(
        matches!(refused, Error::FileIsNewer { version: 2 }),
        "{refused:?}"
    );
}
