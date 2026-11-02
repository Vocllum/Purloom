mod common;
#[path = "common/open.rs"]
mod open;

use open::open_from_string;

use purloom_core::{save_to_string, Error, InvariantViolation, Project};
use serde_json::{json, Value};

const INVALID_PATHS: &[&str] = &[
    "",
    "/etc/passwd",
    "C:\\x",
    "C:/x",
    "C:x",
    "z:relative.wav",
    "\\\\server\\share\\a.wav",
    "\\a.wav",
    "audio\\a.wav",
    ".",
    "..",
    "./a.wav",
    "../a.wav",
    "audio/./a.wav",
    "audio/../a.wav",
    "audio/.",
    "audio/..",
    "a//b",
    "audio/",
    "audio/a\0.wav",
];

#[test]
fn add_rejects_unsafe_asset_paths_without_mutation() {
    let mut project = Project::new();
    project.add_track("Existing").unwrap();
    let before = project.clone();
    for path in INVALID_PATHS {
        assert!(
            matches!(
                project.add_asset(*path, "a".repeat(64), 1, 100),
                Err(Error::InvariantViolation(InvariantViolation::AssetPath))
            ),
            "accepted {path:?}"
        );
        assert_eq!(project, before);
    }
}

#[test]
fn load_rejects_unsafe_asset_paths_without_mutating_source_project() {
    let mut project = Project::new();
    project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 100)
        .unwrap();
    let before = project.clone();
    let saved = save_to_string(&project);
    let mut value: Value = serde_json::from_str(&saved).unwrap();
    for path in INVALID_PATHS {
        value["assets"][0]["rel_path"] = json!(path);
        assert!(
            matches!(
                open_from_string(&serde_json::to_string(&value).unwrap()),
                Err(Error::InvariantViolation(InvariantViolation::AssetPath))
            ),
            "accepted {path:?}"
        );
        assert_eq!(project, before);
        assert_eq!(save_to_string(&project), saved);
    }
}

#[test]
fn valid_relative_paths_round_trip() {
    for path in [
        "a.wav",
        "audio/takes/a.wav",
        "音频/录音.wav",
        "audio/take:one.wav",
    ] {
        let mut project = Project::new();
        let id = project.add_asset(path, "a".repeat(64), 1, 100).unwrap();
        let loaded = open_from_string(&save_to_string(&project)).unwrap();
        assert_eq!(loaded.assets()[&id].rel_path, path);
        assert_eq!(loaded, project);
    }
}
