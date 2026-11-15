mod workbench_common;

use std::fs;
use std::path::Path;

use purloom_app::{open_workbench, Workbench, WorkbenchError};
use purloom_core::{AssetStatus, Error};
use workbench_common::Scratch;

fn failure(folder: &Path) -> WorkbenchError {
    open_workbench(folder).err().expect("must not open")
}

fn say(path: &Path, reason: &str) -> String {
    format!("cannot open {}: {reason}", path.display())
}

fn project_with(scratch: &Scratch, body: &str) -> WorkbenchError {
    fs::create_dir_all(scratch.path()).unwrap();
    fs::write(scratch.path().join("project.purloom"), body).unwrap();
    failure(scratch.path())
}

fn source_of(error: &WorkbenchError) -> &Error {
    match error {
        WorkbenchError::Open { source, .. } => source,
        other => panic!("expected a core error, got {other:?}"),
    }
}

fn status_of(workbench: &Workbench, name: &str) -> AssetStatus {
    let path = format!("media/{name}.wav");
    let mut assets = workbench.project().assets().values();
    let asset = assets.find(|asset| asset.rel_path == path);
    workbench.statuses()[&asset.unwrap().id].clone()
}

#[test]
fn a_path_that_is_no_project_folder_is_named_in_a_one_line_error() {
    let scratch = Scratch::new("none");
    let path = scratch.path();
    let error = failure(path);
    assert!(matches!(error, WorkbenchError::NoFolder(_)));
    assert_eq!(error.to_string(), say(path, "no such folder"));
    fs::create_dir_all(path).unwrap();
    let error = failure(path);
    assert!(matches!(error, WorkbenchError::NoProject(_)));
    let none = "no project.purloom in the folder";
    assert_eq!(error.to_string(), say(path, none));
    fs::create_dir(path.join("project.purloom")).unwrap();
    assert!(matches!(failure(path), WorkbenchError::NoProject(_)));
    let file = path.join("song.purloom");
    fs::write(&file, b"{}").unwrap();
    let error = failure(&file);
    assert!(matches!(error, WorkbenchError::NotAFolder(_)));
    assert_eq!(error.to_string(), say(&file, "not a folder"));
    let hostile = failure(Path::new("no\nsuch\u{202e}folder"));
    assert!(hostile
        .to_string()
        .ends_with("no\u{FFFD}such\u{FFFD}folder: no such folder"));
}

#[test]
fn a_broken_project_file_is_a_core_error_and_its_text_cannot_break_the_line() {
    let garbage = Scratch::new("garbage");
    let error = project_with(&garbage, "this is not json");
    assert!(matches!(source_of(&error), Error::InvalidJson(_)));
    let head = say(garbage.path(), "invalid project JSON: ");
    assert!(error.to_string().starts_with(&head));
    assert_eq!(error.to_string().lines().count(), 1);

    let hostile = Scratch::new("hostile");
    let body = r#"{"format":"first\nsecond\u202eevil\u001b[2J","version":1}"#;
    let error = project_with(&hostile, body);
    assert!(matches!(source_of(&error), Error::InvalidFormat { .. }));
    let text = error.to_string();
    assert!(text.ends_with("invalid project format: first\u{FFFD}second\u{FFFD}evil\u{FFFD}[2J"));
    assert!(text.chars().all(|c| !c.is_control()), "{text:?}");
}

#[test]
fn the_sample_folder_opens_and_bad_media_keeps_its_status() {
    let scratch = Scratch::sample("sample");
    let workbench = open_workbench(scratch.path()).unwrap();
    let tracks = workbench.project().tracks().iter();
    let names: Vec<_> = tracks.map(|track| track.name.as_str()).collect();
    assert_eq!(names, ["Drums", "Bass", "Lead"]);
    assert_eq!(workbench.folder(), scratch.path());
    let statuses = workbench.statuses();
    assert!(statuses.values().all(|status| *status == AssetStatus::Ok));
    assert_eq!((statuses.len(), workbench.pending_waveforms()), (6, 0));
    assert!(!workbench.view_state().fitted);

    let media = scratch.path().join("media");
    fs::remove_file(media.join("kick.wav")).unwrap();
    fs::write(media.join("bass-a.wav"), b"changed").unwrap();
    fs::remove_file(media.join("lead-e.wav")).unwrap();
    fs::create_dir(media.join("lead-e.wav")).unwrap();
    let workbench = open_workbench(scratch.path()).unwrap();
    assert_eq!(status_of(&workbench, "kick"), AssetStatus::Missing);
    assert_eq!(status_of(&workbench, "bass-a"), AssetStatus::HashMismatch);
    let directory = status_of(&workbench, "lead-e");
    assert!(matches!(directory, AssetStatus::Unreadable(_)));
    assert_eq!(status_of(&workbench, "lead-g"), AssetStatus::Ok);
}
