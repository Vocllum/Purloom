mod common;
#[path = "common/open.rs"]
mod open;

use common::TestDirectory;
use open::open_from_string;
use purloom_core::{open_project, required_reader, save_atomic, save_to_string, Project};
use serde_json::{json, Value};

fn project_with_insert() -> Value {
    let mut project = Project::new();
    let track = project.add_track("Keys").unwrap();
    let mut file: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    file["version"] = json!(12);
    file["min_reader"] = json!(12);
    file["saved_inserts"] = json!([{
        "track": track.0, "slot_id": 71, "format": "vst3",
        "stable_id": "CAFECAFECAFECAFECAFECAFECAFECAFE",
        "name": "Uninstalled", "version": "",
        "binary_hash": "ab".repeat(32),
        "state": "00ff0120",
        "state_hash": blake3::hash(&[0, 255, 1, 32]).to_hex().to_string()
    }]);
    file
}

#[test]
fn a_native_insert_survives_an_atomic_resave_without_a_plugin_or_path() {
    let file = project_with_insert();
    let project = open_from_string(&file.to_string()).unwrap();
    assert_eq!(required_reader(&project), 12);
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    save_atomic(&project, &path).unwrap();
    let reopened = open_project(&path).unwrap().project;
    save_atomic(&reopened, &path).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved, file);
}

#[test]
fn an_old_reader_floor_cannot_discard_or_misrepresent_an_insert() {
    let mut file = project_with_insert();
    file["min_reader"] = json!(11);
    assert!(open_from_string(&file.to_string()).is_err());
}

#[test]
fn malformed_insert_records_never_get_pruned_as_unknown_future_fields() {
    for (field, value) in [
        ("state", json!("abcd")),
        ("state", json!("012")),
        ("state", json!("00xx")),
        ("state", json!([0, 255, 1, 32])),
        ("binary_hash", json!("ab".repeat(31))),
        ("state_hash", json!("ff".repeat(32))),
        ("format", json!("other")),
        ("track", json!(909)),
        ("slot_id", json!(0)),
        ("path", json!("injected.vst3")),
        ("command", json!("ignored")),
    ] {
        let mut file = project_with_insert();
        file["saved_inserts"][0][field] = value;
        assert!(open_from_string(&file.to_string()).is_err(), "{field}");
    }
    let mut file = project_with_insert();
    let row = file["saved_inserts"][0].clone();
    file["saved_inserts"].as_array_mut().unwrap().push(row);
    assert!(open_from_string(&file.to_string()).is_err());
    let duplicate = project_with_insert()
        .to_string()
        .replace("\"slot_id\":71", "\"slot_id\":72,\"slot_id\":71");
    assert!(open_from_string(&duplicate).is_err());
}
