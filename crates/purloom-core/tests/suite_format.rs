mod common;
#[path = "common/full.rs"]
mod full;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use std::fs;

use common::TestDirectory;
use full::full_project;
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;

const V1_FULL: &str = include_str!("golden/v1_full.purloom");

fn v1_reader_accepts(text: &str) -> bool {
    let header: Value = serde_json::from_str(text).unwrap();
    header["min_reader"].as_u64().unwrap() <= 1
}

fn without_next_id(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("\"next_id\""))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_graph_project_saves_exactly_the_checked_in_golden_bytes() {
    assert_eq!(
        save_to_string(&graph_project()).as_bytes(),
        V2_GRAPH.as_bytes()
    );
}

#[test]
fn the_golden_loads_to_the_graph_project_and_saves_back_unchanged() {
    let loaded = open_from_string(V2_GRAPH).unwrap();
    assert!(loaded == graph_project());
    assert_eq!(save_to_string(&loaded).as_bytes(), V2_GRAPH.as_bytes());
    validate_project(&loaded).unwrap();
    assert_eq!(loaded.check_index(), Ok(()));
    assert_eq!(loaded.owner_track(DeviceId(5)), Some(TrackId(1)));
    assert_eq!(
        loaded.resolve(&Addr {
            device: DeviceId(2),
            key: key("cutoff")
        }),
        Some(Addr {
            device: DeviceId(5),
            key: key("cutoff")
        })
    );
    assert!(loaded.dangling().is_empty());
}

#[test]
fn a_loaded_project_edits_undoes_and_redoes_like_a_built_one() {
    let mut loaded = open_from_string(V2_GRAPH).unwrap();
    let mut built = graph_project();
    let mut loaded_history = History::new();
    let mut built_history = History::new();
    let commands = [
        set_amount(9, 0.25),
        add_suite(TrackId(1), 2, nested(2)),
        remove_node(4),
        set_panel(DeviceId(2), panel(0, "Second", &[], json!([1, 2]))),
    ];
    for command in commands {
        let a = loaded_history
            .do_changes(&mut loaded, command.clone())
            .unwrap();
        let b = built_history.do_changes(&mut built, command).unwrap();
        assert_eq!(a, b);
        assert!(loaded == built);
    }
    assert_eq!(loaded.next_id(), 20);
    for _ in 0..4 {
        loaded_history.undo(&mut loaded).unwrap();
    }
    assert!(same_modulo_next_id(&loaded, &graph_project()));
    for _ in 0..4 {
        loaded_history.redo(&mut loaded).unwrap();
    }
    assert!(loaded == built);
    validate_project(&loaded).unwrap();
}

#[test]
fn the_reader_version_is_two_exactly_when_a_device_holds_a_suite() {
    assert_eq!(required_reader(&Project::new()), 1);
    assert_eq!(required_reader(&full_project()), 1);
    assert_eq!(required_reader(&graph_project()), 2);
    assert!(V2_GRAPH.contains("\"version\": 2,\n  \"min_reader\": 2,"));
    assert!(!v1_reader_accepts(V2_GRAPH));
    assert!(v1_reader_accepts(V1_FULL));

    let mut project = full_project();
    let plain = save_to_string(&project);
    assert_eq!(plain.as_bytes(), V1_FULL.as_bytes());
    let track = project.tracks()[0].id;
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, synth()))
        .unwrap();
    assert_eq!(required_reader(&project), 2);
    assert!(!v1_reader_accepts(&save_to_string(&project)));
    history.undo(&mut project).unwrap();
    assert_eq!(required_reader(&project), 1);
    let again = save_to_string(&project);
    assert!(again.contains("\"version\": 1,\n  \"min_reader\": 1,"));
    assert!(!again.contains("\"inner\"") && !again.contains("\"def\""));
    assert_eq!(without_next_id(&again), without_next_id(&plain));
}

fn key_objects(value: &Value, path: String, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            out.push(path.clone());
            for (name, child) in map {
                if !matches!(name.as_str(), "params" | "values" | "blob") {
                    key_objects(child, format!("{path}/{name}"), out);
                }
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                key_objects(child, format!("{path}/{index}"), out);
            }
        }
        _ => {}
    }
}

fn with_unknown_key(pointer: &str, version: u64) -> String {
    let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
    value["version"] = json!(version);
    value["min_reader"] = json!(version);
    value
        .pointer_mut(pointer)
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("zz_future".to_owned(), json!(1));
    serde_json::to_string_pretty(&value).unwrap()
}

#[test]
fn unknown_keys_are_pruned_in_newer_files_and_refused_in_version_one_files_at_every_object() {
    let golden: Value = serde_json::from_str(V2_GRAPH).unwrap();
    let mut pointers = Vec::new();
    key_objects(&golden, String::new(), &mut pointers);
    assert_eq!(pointers.len(), 43);
    for suffix in [
        "/inner",
        "/inner/nodes/1/inner",
        "/inner/wires/0/from",
        "/inner/panels/0/bindings/0",
        "/inner/origin",
    ] {
        assert!(
            pointers.iter().any(|pointer| pointer.ends_with(suffix)),
            "{suffix}"
        );
    }
    for pointer in &pointers {
        let newer = open_from_string(&with_unknown_key(pointer, 2)).unwrap();
        assert!(newer == graph_project(), "{pointer}");
        let strict = open_from_string(&with_unknown_key(pointer, 1));
        assert!(
            matches!(strict, Err(Error::InvalidJson(_))),
            "{pointer}: {strict:?}"
        );
    }
}

#[test]
fn panel_blobs_are_opaque_data_and_survive_pruning_with_their_unknown_looking_keys() {
    let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
    let blob = value
        .pointer_mut("/tracks/0/devices/0/inner/panels/0/blob")
        .unwrap();
    blob["zz_future"] = json!({ "kept": [1, { "deep": true }] });
    let loaded = open_from_string(&serde_json::to_string_pretty(&value).unwrap()).unwrap();
    let panel = &suite_of(&loaded, DeviceId(2)).panels[0];
    assert_eq!(
        panel.blob["zz_future"],
        json!({ "kept": [1, { "deep": true }] })
    );
    let again = open_from_string(&save_to_string(&loaded)).unwrap();
    assert!(again == loaded);
}

#[test]
fn a_suite_may_omit_its_lists_and_names_and_keeps_the_rest_as_written() {
    let mut value: Value = serde_json::from_str(V1_FULL).unwrap();
    value["version"] = json!(2);
    value["min_reader"] = json!(2);
    let next = value["next_id"].as_u64().unwrap();
    value["next_id"] = json!(next + 10);
    let devices = value["tracks"][0]["devices"].as_array_mut().unwrap();
    devices.push(json!({
        "id": next + 1, "kind": SUITE_KIND, "module_version": 1, "enabled": true, "params": {},
        "inner": { "nodes": [{ "id": next + 2, "kind": "osc", "module_version": 1, "enabled": true, "params": {}, "def": 4 }] }
    }));
    let loaded = open_from_string(&serde_json::to_string(&value).unwrap()).unwrap();
    let suite = suite_of(&loaded, DeviceId(next + 1));
    assert_eq!(suite.nodes.len(), 1);
    assert_eq!(suite.nodes[0].def, 4);
    assert!(suite.name.is_empty() && suite.wires.is_empty() && suite.origin.is_none());
    validate_project(&loaded).unwrap();
    assert_eq!(required_reader(&loaded), 2);
}

#[test]
fn saving_over_a_suite_file_of_this_build_works_and_a_foreign_newer_file_is_still_refused() {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    let mut project = graph_project();
    save_atomic(&project, &path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), V2_GRAPH);
    let mut history = History::new();
    history.do_(&mut project, set_amount(9, 0.5)).unwrap();
    save_atomic(&project, &path).unwrap();
    assert!(open_project(&path).unwrap().project == project);
    assert!(fs::read_to_string(directory.path().join("project.purloom.bak")).is_ok());

    let mut foreign: Value = serde_json::from_str(V2_GRAPH).unwrap();
    foreign["zz_future"] = json!(true);
    fs::write(&path, serde_json::to_string_pretty(&foreign).unwrap()).unwrap();
    let refused = save_atomic(&project, &path).unwrap_err();
    assert!(
        matches!(refused, Error::FileIsNewer { version: 2 }),
        "{refused:?}"
    );
}

fn first_unsupported_reader() -> u64 {
    (2..=64)
        .find(|&reader| {
            let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
            value["version"] = json!(reader);
            value["min_reader"] = json!(reader);
            matches!(
                open_from_string(&serde_json::to_string(&value).unwrap()),
                Err(Error::UnsupportedVersion { .. })
            )
        })
        .expect("this build refuses some reader version")
}

#[test]
fn a_file_that_needs_a_newer_reader_is_never_overwritten_even_when_every_key_is_known() {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    let project = graph_project();
    let future = first_unsupported_reader();
    let with_versions = |version: u64, min_reader: u64| {
        let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
        value["version"] = json!(version);
        value["min_reader"] = json!(min_reader);
        serde_json::to_string_pretty(&value).unwrap()
    };
    for (version, min_reader) in [(future, future), (future, 1), (2, future)] {
        let text = with_versions(version, min_reader);
        fs::write(&path, &text).unwrap();
        let refused = save_atomic(&project, &path).unwrap_err();
        assert!(
            matches!(refused, Error::FileIsNewer { version } if version == future),
            "{version} {min_reader} {future}: {refused:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    for (version, min_reader) in [(2, 2), (2, 1)] {
        fs::write(&path, with_versions(version, min_reader)).unwrap();
        save_atomic(&project, &path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), V2_GRAPH);
    }
}

#[test]
fn a_version_one_file_that_holds_suites_loads_and_is_written_back_as_version_two() {
    let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
    value["version"] = json!(1);
    value["min_reader"] = json!(1);
    let loaded = open_from_string(&serde_json::to_string(&value).unwrap()).unwrap();
    assert!(loaded == graph_project());
    assert_eq!(save_to_string(&loaded).as_bytes(), V2_GRAPH.as_bytes());
}
