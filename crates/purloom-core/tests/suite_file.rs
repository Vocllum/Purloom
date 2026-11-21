mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;
mod suite_data;

use std::fs;

use common::TestDirectory;
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;
use suite_data::*;

#[rustfmt::skip]
fn minimal(id: &str) -> String {
    format!(
        r#"{{"format":"purloom-suite","version":1,"min_reader":1,"kind":"k","suite_version":1,"name":"n",
        "suite":{{"nodes":[{{"id":{id},"kind":"osc","module_version":1,"enabled":true,"params":{{}}}}]}},"renames":[]}}"#
    )
}

#[rustfmt::skip]
fn nest(levels: usize) -> Value {
    let node = |id: usize, inner: Option<Value>| {
        let mut node = json!({ "id": id, "kind": "osc", "module_version": 1, "enabled": true, "params": {} });
        if let Some(inner) = inner {
            node["kind"] = json!(SUITE_KIND);
            node["inner"] = inner;
        }
        node
    };
    (1..=levels).rev().fold(None, |inner, level| Some(json!({ "nodes": [node(level, inner)] }))).unwrap()
}

fn with_suite(suite: Value) -> Value {
    let mut value = suite_golden();
    value["suite"] = suite;
    value
}

#[test]
fn a_suite_saves_loads_equal_and_saves_the_same_bytes_again() {
    let directory = TestDirectory::new();
    let path = directory.path().join("synth.json");
    save_suite(&def(), &path).unwrap();
    let first = fs::read(&path).unwrap();
    let loaded = load_suite(&path).unwrap();
    assert_eq!(loaded, def());
    save_suite(&loaded, &path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), first);
    let mut backup = path.clone().into_os_string();
    backup.push(".bak");
    assert_eq!(fs::read(backup).unwrap(), first);
}

#[test]
fn the_golden_is_what_a_save_writes_and_what_a_load_reads() {
    let directory = TestDirectory::new();
    let path = directory.path().join("golden.json");
    save_suite(&def(), &path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), GOLDEN.as_bytes());
    assert_eq!(load_suite_from_str(GOLDEN).unwrap(), def());
}

#[test]
fn a_loaded_suite_is_accepted_by_add_suite_device_and_loading_rewrites_nothing() {
    let directory = TestDirectory::new();
    let path = directory.path().join("synth.json");
    fs::write(&path, GOLDEN).unwrap();
    let before = entries(directory.path());
    let loaded = load_suite(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), GOLDEN);
    assert_eq!(entries(directory.path()), before);
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    History::new()
        .do_(&mut project, add_suite(track, 0, loaded.suite.0))
        .unwrap();
    validate_project(&project).unwrap();
}

#[test]
fn a_newer_file_loses_unknown_keys_at_every_level_and_a_same_version_file_is_refused() {
    let mut value = suite_golden();
    value["version"] = json!(2);
    value["future"] = json!({ "deep": [1, 2] });
    value["renames"][0]["note"] = json!("x");
    value["suite"]["extra"] = json!(null);
    value["suite"]["nodes"][1]["inner"]["gizmo"] = json!(1);
    value["suite"]["wires"][0]["from"]["side"] = json!(0);
    value["suite"]["panels"][0]["blob"]["future"] = json!([1]);
    value["suite"]["panels"][0]["bindings"][0]["extra"] = json!(true);
    let mut expected = def();
    expected.suite.0.panels[0].blob["future"] = json!([1]);
    assert_eq!(load(&value).unwrap(), expected);
    value["version"] = json!(1);
    assert!(failure(load(&value)).starts_with("InvalidJson("));
}

#[test]
fn a_missing_renames_key_means_none_and_an_old_reader_is_refused() {
    let mut value = suite_golden();
    value.as_object_mut().unwrap().remove("renames");
    assert_eq!(load(&value).unwrap().renames, []);
    let cases = [
        (
            "min_reader above this reader",
            3,
            3,
            "UnsupportedVersion { version: 3 }",
        ),
        (
            "min_reader above version one",
            1,
            2,
            "UnsupportedVersion { version: 2 }",
        ),
        ("version zero", 0, 1, "UnsupportedVersion { version: 0 }"),
        ("min_reader zero", 1, 0, "InvariantViolation(MinReader)"),
    ];
    for (name, version, min_reader, expected) in cases {
        let mut value = suite_golden();
        value["version"] = json!(version);
        value["min_reader"] = json!(min_reader);
        assert_eq!(failure(load(&value)), expected, "{name}");
    }
}

#[test]
#[rustfmt::skip]
fn files_of_the_other_kind_are_refused_with_the_format_they_carry() {
    let project = save_to_string(&Project::new());
    assert_eq!(failure(load_suite_from_str(&project)), "InvalidFormat { found: \"purloom-project\" }");
    assert!(matches!(
        open_from_string(GOLDEN),
        Err(Error::InvalidFormat { found }) if found == "purloom-suite"
    ));
}

#[test]
#[rustfmt::skip]
fn hostile_files_are_refused_with_the_documented_error() {
    let blob = |value: Value| {
        let mut file = suite_golden();
        file["suite"]["panels"][0]["blob"] = value;
        file
    };
    let edit = |change: &dyn Fn(&mut Value)| {
        let mut file = suite_golden();
        change(&mut file);
        file
    };
    let cases: Vec<(&str, Value, &str)> = vec![
        ("wire to a missing node", edit(&|v| v["suite"]["wires"][0]["to"]["node"] = json!(99)), "InvariantViolation(WireEnd)"),
        ("repeated node id", edit(&|v| {
            let mut twin = v["suite"]["nodes"][0].clone();
            twin.as_object_mut().unwrap().remove("def");
            v["suite"]["nodes"].as_array_mut().unwrap().push(twin);
        }), "DuplicateId { id: 1 }"),
        ("panel and preset share an id", edit(&|v| v["suite"]["panels"][0]["id"] = json!(6)), "DuplicateId { id: 6 }"),
        ("node and wire share an id", edit(&|v| v["suite"]["wires"][0]["id"] = json!(1)), "DuplicateId { id: 1 }"),
        ("def collides with an assigned def", edit(&|v| v["suite"]["nodes"][0]["def"] = json!(2)), "InvariantViolation(DefDuplicate)"),
        ("repeated explicit def", edit(&|v| v["suite"]["nodes"][1]["def"] = json!(7)), "InvariantViolation(DefDuplicate)"),
        ("nesting five", with_suite(nest(5)), "LimitExceeded(\"suite nesting\")"),
        ("blob depth 33", blob(blob_of_depth(33)), "LimitExceeded(\"panel blob depth\")"),
        ("blob over 256 KiB", blob(json!("a".repeat(262_144))), "LimitExceeded(\"panel blob bytes\")"),
        ("a million-element blob", blob(json!(vec![0; 1_000_000])), "LimitExceeded(\"panel blob bytes\")"),
        ("renames over the cap", edit(&|v| v["renames"] = json!(vec![v["renames"][0].clone(); 1025])), "LimitExceeded(\"suite renames\")"),
        ("a huge renames array", edit(&|v| v["renames"] = json!(vec![v["renames"][0].clone(); 100_000])), "LimitExceeded(\"suite renames\")"),
        ("kind with a space", edit(&|v| v["kind"] = json!("bad kind")), "InvariantViolation(ModuleKind)"),
        ("name with a control character", edit(&|v| v["name"] = json!("a\u{7}")), "InvariantViolation(SuiteName)"),
        ("name of 129 bytes", edit(&|v| v["name"] = json!("n".repeat(129))), "InvariantViolation(SuiteName)"),
        ("empty rename source", edit(&|v| v["renames"][0]["from"] = json!("")), "InvariantViolation(ParamKey)"),
        ("rename target with a space", edit(&|v| v["renames"][0]["to"] = json!("a b")), "InvariantViolation(ParamKey)"),
        ("wire amount two", edit(&|v| v["suite"]["wires"][0]["amount"] = json!(2.0)), "InvariantViolation(WireAmount)"),
        ("two event channels", edit(&|v| v["suite"]["ports"][0]["channels"] = json!(2)), "InvariantViolation(PortChannels)"),
        ("257 nodes in one suite", with_suite(json!({ "nodes": (1..=257).map(|id| json!({ "id": id, "kind": "osc", "module_version": 1, "enabled": true, "params": {} })).collect::<Vec<_>>() })), "LimitExceeded(\"suite nodes\")"),
    ];
    for (name, value, expected) in cases {
        assert_eq!(failure(load(&value)), expected, "{name}");
    }
}

#[test]
#[rustfmt::skip]
fn wrong_types_huge_numbers_and_broken_text_are_invalid_json_and_never_panic() {
    let edit = |from: &str, to: &str| GOLDEN.replacen(from, to, 1);
    let texts = [
        edit("\"suite_version\": 2", "\"suite_version\": \"2\""),
        edit("\"suite_version\": 2", "\"suite_version\": 4294967296"),
        edit("\"suite_version\": 2", "\"suite_version\": -1"),
        edit("\"renames\": [", "\"renames\": {}, \"x\": ["),
        edit("\"def\": 7,\n      \"from\"", "\"def\": 1.5,\n      \"from\""),
        edit("\"kind\": \"purloom.basic-synth\",\n  \"suite_version\"", "\"kind\": 5,\n  \"suite_version\""),
        edit("\"amount\": 0.5", "\"amount\": 1e999"),
        edit("\"id\": 3,", "\"id\": 18446744073709551616,"),
        edit("\"channels\": 1", "\"channels\": 256"),
        edit("\"version\": 1,", "\"version\": 18446744073709551616,"),
        GOLDEN[..GOLDEN.len() / 2].to_owned(),
        String::new(),
        "null".to_owned(),
        "[]".to_owned(),
        "\"purloom-suite\"".to_owned(),
        format!("\u{feff}{GOLDEN}"),
        "[".repeat(100_000),
        format!("{{\"format\":\"purloom-suite\",\"version\":1,\"min_reader\":1,\"x\":{}}}", "[".repeat(100_000)),
    ];
    for text in texts {
        let error = load_suite_from_str(&text).unwrap_err();
        assert!(matches!(error, Error::InvalidJson(_)), "{error:?}");
    }
}

#[test]
#[rustfmt::skip]
fn template_ids_are_limited_and_limits_are_inclusive() {
    assert!(load_suite_from_str(&minimal("4294967295")).is_ok());
    assert_eq!(
        failure(load_suite_from_str(&minimal("4294967296"))),
        "LimitExceeded(\"template node id\")"
    );
    assert!(load(&with_suite(nest(4))).is_ok());
    let mut file = suite_golden();
    file["renames"] = json!(vec![file["renames"][0].clone(); 1024]);
    assert_eq!(load(&file).unwrap().renames.len(), 1024);
    let block = |first: u64| {
        let leaves: Vec<Value> = (first + 1..=first + 128)
            .map(|id| json!({ "id": id, "kind": "osc", "module_version": 1, "enabled": true, "params": {} }))
            .collect();
        json!({ "id": first, "kind": SUITE_KIND, "module_version": 1, "enabled": true, "params": {}, "inner": { "nodes": leaves } })
    };
    let mut nodes = vec![block(1), block(130)];
    assert!(load(&with_suite(json!({ "nodes": nodes.clone() }))).is_ok());
    nodes.push(json!({ "id": 300, "kind": "osc", "module_version": 1, "enabled": true, "params": {} }));
    assert_eq!(
        failure(load(&with_suite(json!({ "nodes": nodes })))),
        "LimitExceeded(\"leaf nodes per device\")"
    );
    let many: Vec<Value> = (0..129).map(|_| block(1)).collect();
    assert_eq!(
        failure(load(&with_suite(json!({ "nodes": many })))),
        "LimitExceeded(\"suite nodes\")"
    );
}

#[test]
fn a_directory_and_a_missing_file_are_io_errors() {
    let directory = TestDirectory::new();
    assert!(matches!(load_suite(directory.path()), Err(Error::Io(_))));
    assert!(matches!(
        load_suite(&directory.path().join("absent.json")),
        Err(Error::Io(_))
    ));
}

#[test]
fn saving_refuses_an_invalid_suite_before_any_file_changes() {
    let directory = TestDirectory::new();
    let path = directory.path().join("synth.json");
    fs::write(&path, "existing target bytes").unwrap();
    let before = entries(directory.path());
    let mut renames = def();
    renames.renames = vec![renames.renames[0].clone(); 1025];
    let mut kind = def();
    kind.kind = "bad kind".to_owned();
    let mut ids = def();
    ids.suite.0.nodes.push(Device {
        def: 0,
        ..ids.suite.0.nodes[0].clone()
    });
    let mut deep = def();
    deep.suite = SuiteInit(Suite::default());
    deep.suite.0.panels = vec![panel(1, "p", &[], blob_of_depth(33))];
    let mut wide = def();
    wide.suite.0.nodes = (1..=129).map(|id| leaf(id, "osc", &[])).collect();
    for (name, invalid, expected) in [
        ("renames", renames, "LimitExceeded(\"suite renames\")"),
        ("kind", kind, "InvariantViolation(ModuleKind)"),
        ("ids", ids, "DuplicateId { id: 1 }"),
        ("blob", deep, "LimitExceeded(\"panel blob depth\")"),
        ("nodes", wide, "LimitExceeded(\"suite nodes\")"),
    ] {
        let error = save_suite(&invalid, &path).unwrap_err();
        assert_eq!(format!("{error:?}"), expected, "{name}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "existing target bytes");
        assert_eq!(entries(directory.path()), before);
    }
}

#[test]
fn a_failed_write_keeps_the_old_file_and_leaves_nothing_behind() {
    let directory = TestDirectory::new();
    let path = directory.path().join("synth.json");
    fs::write(&path, "existing target bytes").unwrap();
    let mut backup = path.clone().into_os_string();
    backup.push(".bak");
    fs::create_dir(&backup).unwrap();
    let before = entries(directory.path());
    assert!(matches!(save_suite(&def(), &path), Err(Error::Io(_))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "existing target bytes");
    assert_eq!(entries(directory.path()), before);
    let absent = directory.path().join("absent/synth.json");
    assert!(matches!(save_suite(&def(), &absent), Err(Error::Io(_))));
}

fn suite_json(id: u64, inner: Value) -> Value {
    json!({ "id": id, "kind": SUITE_KIND, "module_version": 1, "enabled": true, "params": {}, "inner": inner })
}

fn container(first: u64, children: u64) -> Value {
    let nodes: Vec<Value> = (first + 1..=first + children)
        .map(|id| suite_json(id, json!({})))
        .collect();
    suite_json(first, json!({ "nodes": nodes }))
}

fn crowd(last_children: u64) -> Value {
    let mut nodes: Vec<Value> = (0..63).map(|n| container(1 + n * 129, 128)).collect();
    nodes.push(container(1 + 63 * 129, last_children));
    json!({ "nodes": nodes })
}

#[test]
fn the_node_cap_of_a_project_is_inclusive_for_a_suite_file_on_load_and_on_save() {
    let at_cap = load(&with_suite(crowd(64))).unwrap();
    let over = with_suite(crowd(65));
    assert_eq!(failure(load(&over)), "LimitExceeded(\"nodes per project\")");
    let mut too_many = at_cap.clone();
    let inner = too_many.suite.0.nodes[63].inner.as_deref_mut().unwrap();
    inner.nodes.push(suite_node(8_193, Suite::default()));
    let directory = TestDirectory::new();
    let path = directory.path().join("crowd.json");
    let error = save_suite(&too_many, &path).unwrap_err();
    assert_eq!(format!("{error:?}"), "LimitExceeded(\"nodes per project\")");
    assert!(!path.exists());
    save_suite(&at_cap, &path).unwrap();
    assert_eq!(load_suite(&path).unwrap(), at_cap);
}
