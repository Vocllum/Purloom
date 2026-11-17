mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;

fn load(value: &Value) -> Result<Project> {
    open_from_string(&serde_json::to_string(value).unwrap())
}

fn edited(change: impl FnOnce(&mut Value)) -> String {
    let mut value = golden();
    change(&mut value);
    match load(&value) {
        Ok(_) => "loaded".to_owned(),
        Err(error) => format!("{error:?}"),
    }
}

fn set(value: &mut Value, pointer: &str, new: Value) {
    let (parent, name) = pointer.rsplit_once('/').unwrap();
    match value.pointer_mut(parent).unwrap() {
        Value::Object(map) => {
            map.insert(name.to_owned(), new);
        }
        Value::Array(items) => items[name.parse::<usize>().unwrap()] = new,
        other => panic!("{other:?}"),
    }
}

const TOP: &str = "/tracks/0/devices/0/inner";

fn file(next_id: u64, devices: Vec<Value>) -> Value {
    let mut value = golden();
    value["next_id"] = json!(next_id);
    value["tracks"][0]["devices"] = Value::Array(devices);
    value
}

fn one_suite(inner: Value) -> Value {
    file(1_000_000, vec![suite_json(10, inner)])
}

fn leaves(first: u64, count: u64) -> Value {
    Value::Array(
        (first..first + count)
            .map(|id| leaf_json(id, json!({})))
            .collect(),
    )
}

#[test]
#[rustfmt::skip]
fn broken_ids_wires_kinds_and_defs_are_named_errors() {
    let wire = |index: usize| format!("{TOP}/wires/{index}");
    let cases: Vec<(&str, String)> = vec![
        ("repeated node id", edited(|v| set(v, &format!("{TOP}/nodes/2/id"), json!(3)))),
        ("node id of another device", edited(|v| set(v, &format!("{TOP}/nodes/2/id"), json!(15)))),
        ("wire id of a node", edited(|v| set(v, &format!("{}/id", wire(0)), json!(3)))),
        ("panel id of a preset", edited(|v| set(v, &format!("{TOP}/panels/0/id"), json!(14)))),
        ("node id at next_id", edited(|v| set(v, &format!("{TOP}/nodes/2/id"), json!(16)))),
        ("wire id at the maximum", edited(|v| set(v, &format!("{}/id", wire(0)), json!(u64::MAX)))),
        ("preset id above next_id", edited(|v| set(v, &format!("{TOP}/presets/0/id"), json!(99)))),
        ("wire from another suite's node", edited(|v| set(v, &format!("{}/from/node", wire(0)), json!(5)))),
        ("wire into a node of the outer suite", edited(|v| set(v, &format!("{TOP}/nodes/1/inner/wires/0/to/node"), json!(3)))),
        ("output port as a source", edited(|v| set(v, &format!("{}/from/key", wire(3)), json!("audio_out")))),
        ("undeclared boundary key", edited(|v| set(v, &format!("{}/to/key", wire(2)), json!("nowhere")))),
        ("amount 2", edited(|v| set(v, &format!("{}/amount", wire(0)), json!(2.0)))),
        ("amount a string", edited(|v| set(v, &format!("{}/amount", wire(0)), json!("0.5")))),
        ("suite kind without a suite", edited(|v| set(v, &format!("{TOP}/nodes/0/kind"), json!(SUITE_KIND)))),
        ("a suite of another kind", edited(|v| set(v, &format!("{TOP}/nodes/1/kind"), json!("gain")))),
        ("a suite with params", edited(|v| set(v, &format!("{TOP}/nodes/1/params"), json!({ "x": 0.5 })))),
        ("def repeated", edited(|v| set(v, &format!("{TOP}/nodes/0/def"), json!(2)))),
        ("bad node kind", edited(|v| set(v, &format!("{TOP}/nodes/0/kind"), json!("bad kind")))),
        ("bad key", edited(|v| set(v, &format!("{TOP}/exposed/0/key"), json!("")))),
        ("port channels over u8", edited(|v| set(v, &format!("{TOP}/ports/0/channels"), json!(300)))),
        ("port channels 3", edited(|v| set(v, &format!("{TOP}/ports/0/channels"), json!(3)))),
        ("unknown domain", edited(|v| set(v, &format!("{TOP}/ports/0/domain"), json!("video")))),
        ("repeated port key", edited(|v| set(v, &format!("{TOP}/ports/1/key"), json!("audio_out")))),
        ("exposed clashing with a port", edited(|v| set(v, &format!("{TOP}/exposed/0/key"), json!("notes")))),
        ("preset value out of range", edited(|v| set(v, &format!("{TOP}/presets/0/values/level"), json!(1.5)))),
        ("name with a control character", edited(|v| set(v, &format!("{TOP}/name"), json!("a\u{7}b")))),
        ("inner a string", edited(|v| set(v, TOP, json!("suite")))),
        ("nodes a number", edited(|v| set(v, &format!("{TOP}/nodes"), json!(5)))),
        ("wires a string", edited(|v| set(v, &format!("{TOP}/wires"), json!("x")))),
        ("negative id", edited(|v| set(v, &format!("{TOP}/nodes/0/id"), json!(-1)))),
        ("def too large", edited(|v| set(v, &format!("{TOP}/nodes/0/def"), json!(1u64 << 33)))),
        ("a plain device with a suite", edited(|v| set(v, "/tracks/0/devices/1/inner", json!({})))),
    ];
    let expected = [
        "DuplicateId { id: 3 }", "DuplicateId { id: 15 }", "DuplicateId { id: 3 }", "DuplicateId { id: 14 }",
        "IdNotBelowNextId { id: 16, next_id: 16 }", "IdNotBelowNextId { id: 18446744073709551615, next_id: 16 }",
        "IdNotBelowNextId { id: 99, next_id: 16 }", "InvariantViolation(WireEnd)", "InvariantViolation(WireEnd)",
        "InvariantViolation(WireEnd)", "InvariantViolation(WireEnd)", "InvariantViolation(WireAmount)",
        "InvalidJson", "InvariantViolation(SuiteDevice)", "InvariantViolation(SuiteDevice)",
        "InvariantViolation(SuiteDevice)", "InvariantViolation(DefDuplicate)", "InvariantViolation(ModuleKind)",
        "InvariantViolation(ParamKey)", "InvalidJson", "InvariantViolation(PortChannels)", "InvalidJson",
        "InvariantViolation(SuiteKey)", "InvariantViolation(SuiteKey)", "InvariantViolation(ParamValue)",
        "InvariantViolation(SuiteName)", "InvalidJson", "InvalidJson", "InvalidJson", "InvalidJson", "InvalidJson",
        "InvariantViolation(SuiteDevice)",
    ];
    assert_eq!(cases.len(), expected.len());
    for ((label, got), want) in cases.iter().zip(expected) {
        assert!(got.starts_with(want), "{label}: {got}");
    }
}

fn nested_json(levels: u64) -> Value {
    one_suite(nest(100, levels, json!({ "nodes": leaves(100, 1) })))
}

#[test]
fn a_fifth_suite_level_in_a_file_is_a_limit_error_and_four_levels_load() {
    load(&nested_json(4)).unwrap();
    let error = load(&nested_json(5)).unwrap_err();
    assert!(
        matches!(error, Error::LimitExceeded("suite nesting")),
        "{error:?}"
    );
    let mut strict = nested_json(5);
    strict["version"] = json!(1);
    strict["min_reader"] = json!(1);
    assert!(matches!(
        load(&strict).unwrap_err(),
        Error::LimitExceeded("suite nesting")
    ));
}

#[test]
fn json_deeper_than_the_parser_allows_is_an_error_not_a_crash() {
    let inner = nest(99, 61, json!({ "nodes": [] }));
    let text = serde_json::to_string(&one_suite(inner)).unwrap();
    for version in [2, 1] {
        let source = text.replacen("\"version\":2", &format!("\"version\":{version}"), 1);
        let error = open_from_string(&source).unwrap_err();
        assert!(matches!(error, Error::InvalidJson(_)), "{error:?}");
    }
    let brackets = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(open_from_string(&brackets).is_err());
}

fn counted_file(inner: Value) -> String {
    format!("{:?}", load(&one_suite(inner)).unwrap_err())
}

#[test]
#[rustfmt::skip]
fn every_per_suite_count_in_a_file_is_limited_at_its_number() {
    let wires = |count: u64| Value::Array((0..count).map(|index| {
        json!({ "id": 10_000 + index, "from": { "node": 100, "key": "o" }, "to": { "node": 101, "key": "i" }, "amount": 0.5 })
    }).collect());
    let exposed = |count: u64| Value::Array((0..count).map(|index| {
        json!({ "key": format!("e{index}"), "name": "n", "node": 100, "target": "p" })
    }).collect());
    let ports = |count: u64| Value::Array((0..count).map(|index| {
        json!({ "key": format!("p{index}"), "domain": "control", "dir": "in", "channels": 1 })
    }).collect());
    let panels = |count: u64| Value::Array((0..count).map(|index| json!({ "id": 20_000 + index, "name": "p", "schema": 1 })).collect());
    let presets = |count: u64| Value::Array((0..count).map(|index| json!({ "id": 30_000 + index, "name": "p", "values": {} })).collect());
    let nodes = || leaves(100, 2);
    let cases: Vec<(Value, Value, &str)> = vec![
        (json!({ "nodes": leaves(100, 128) }), json!({ "nodes": leaves(100, 129) }), "suite nodes"),
        (json!({ "nodes": nodes(), "wires": wires(512) }), json!({ "nodes": nodes(), "wires": wires(513) }), "suite wires"),
        (json!({ "nodes": nodes(), "exposed": exposed(256) }), json!({ "nodes": nodes(), "exposed": exposed(257) }), "suite exposed keys"),
        (json!({ "ports": ports(64) }), json!({ "ports": ports(65) }), "suite ports"),
        (json!({ "panels": panels(8) }), json!({ "panels": panels(9) }), "suite panels"),
        (json!({ "presets": presets(64) }), json!({ "presets": presets(65) }), "suite presets"),
    ];
    for (within, over, what) in cases {
        load(&one_suite(within)).unwrap_or_else(|error| panic!("{what}: {error:?}"));
        assert_eq!(counted_file(over), format!("LimitExceeded({what:?})"));
    }
}

#[test]
#[rustfmt::skip]
fn panel_blobs_over_their_limits_are_refused_before_anything_is_built() {
    let panel = |blob: Value| json!({ "nodes": [], "panels": [{ "id": 20, "name": "p", "schema": 1, "blob": blob }] });
    load(&one_suite(panel(deep(32)))).unwrap();
    assert_eq!(counted_file(panel(deep(33))), "LimitExceeded(\"panel blob depth\")");
    let objects = |levels: usize| (0..levels).fold(json!(0), |inner, _| json!({ "k": inner }));
    load(&one_suite(panel(objects(32)))).unwrap();
    assert_eq!(counted_file(panel(objects(33))), "LimitExceeded(\"panel blob depth\")");
    load(&one_suite(panel(json!("a".repeat(262_142))))).unwrap();
    assert_eq!(counted_file(panel(json!("a".repeat(262_143)))), "LimitExceeded(\"panel blob bytes\")");
    let bindings = |count: usize| vec![json!({ "control": "c", "exposed": "k" }); count];
    let many = json!({ "panels": [{ "id": 20, "name": "p", "schema": 1, "bindings": bindings(1_025) }] });
    assert_eq!(counted_file(many), "LimitExceeded(\"panel bindings\")");
}

#[test]
fn a_preset_of_257_values_in_a_file_is_a_limit_error_and_256_load() {
    let values = |count: usize| {
        let entries = (0..count).map(|index| (format!("k{index}"), json!(0.5)));
        Value::Object(entries.collect())
    };
    let preset =
        |count: usize| json!({ "presets": [{ "id": 20, "name": "p", "values": values(count) }] });
    load(&one_suite(preset(256))).unwrap();
    assert_eq!(
        counted_file(preset(257)),
        "LimitExceeded(\"preset values\")"
    );
}

#[test]
#[rustfmt::skip]
fn the_leaf_and_project_node_limits_hold_for_files() {
    let block = |id: u64, count: u64| suite_json(id, json!({ "nodes": leaves(id + 1, count) }));
    let device = |first: u64, counts: [u64; 3]| {
        let nodes = counts.iter().enumerate().map(|(index, count)| block(first + 200 * index as u64, *count)).collect::<Vec<_>>();
        suite_json(first + 1_000, json!({ "nodes": nodes }))
    };
    load(&file(1_000_000, vec![device(10, [86, 85, 85])])).unwrap();
    let error = load(&file(1_000_000, vec![device(10, [86, 85, 86])])).unwrap_err();
    assert!(matches!(error, Error::LimitExceeded("leaf nodes per device")), "{error:?}");

    let wide = |index: u64| suite_json(10_000 + 1_000 * index, json!({ "nodes": leaves(10_001 + 1_000 * index, 128) }));
    load(&file(1_000_000, (0..63).map(wide).collect())).unwrap();
    let error = load(&file(1_000_000, (0..65).map(wide).collect())).unwrap_err();
    assert!(matches!(error, Error::LimitExceeded("nodes per project")), "{error:?}");
}

#[test]
fn a_million_element_array_is_refused_with_a_limit_error() {
    let element = "{\"id\":7,\"name\":\"\",\"values\":{}}";
    let presets = vec![element; 1_000_000].join(",");
    let text = serde_json::to_string(&one_suite(json!({}))).unwrap();
    let hostile = text.replacen(
        "\"inner\":{}",
        &format!("\"inner\":{{\"presets\":[{presets}]}}"),
        1,
    );
    assert!(hostile.len() > 30_000_000 && hostile.len() < 40_000_000);
    for version in [2, 1] {
        let source = hostile
            .replacen("\"version\":2", &format!("\"version\":{version}"), 1)
            .replacen("\"min_reader\":2", &format!("\"min_reader\":{version}"), 1);
        let error = open_from_string(&source).unwrap_err();
        assert!(
            matches!(error, Error::LimitExceeded("suite presets")),
            "{error:?}"
        );
    }
}

#[test]
fn every_truncation_of_the_suite_golden_is_an_error_except_dropping_the_final_newline() {
    for end in 0..V2_GRAPH.len() {
        if !V2_GRAPH.is_char_boundary(end) {
            continue;
        }
        let loaded = open_from_string(&V2_GRAPH[..end]);
        assert_eq!(loaded.is_ok(), end == V2_GRAPH.len() - 1, "{end}");
    }
}

#[test]
fn seeded_byte_mutations_of_the_suite_golden_never_panic_and_loaded_projects_are_valid() {
    let bytes = V2_GRAPH.as_bytes();
    let mut random = SplitMix64(0x5EED_0001);
    let alphabet = b"0123456789abcxyz{}[]\",:-. \n\\";
    let mut loaded = 0;
    for _ in 0..3_000 {
        let mut mutated = bytes.to_vec();
        for _ in 0..1 + random.below(3) {
            let at = random.below(mutated.len());
            mutated[at] = alphabet[random.below(alphabet.len())];
        }
        let Ok(text) = String::from_utf8(mutated) else {
            continue;
        };
        if let Ok(project) = open_from_string(&text) {
            loaded += 1;
            validate_project(&project).unwrap();
            let again = open_from_string(&save_to_string(&project)).unwrap();
            assert!(again == project);
        }
    }
    assert!(loaded > 0);
}

#[test]
fn replaying_a_stale_edit_on_the_wrong_project_is_an_error_and_changes_nothing() {
    let (mut project, mut history, track, _) = project_with_synth();
    let mut other = project.snapshot();
    let applied = project.apply(add_leaf(DeviceId(2), "chorus", &[])).unwrap();
    assert!(applied.undo(&mut other).is_err());
    assert!(applied.redo(&mut project).is_err());
    validate_project(&project).unwrap();
    applied.undo(&mut project).unwrap();
    assert!(applied.undo(&mut project).is_err());
    assert!(same_modulo_next_id(&project, &other));

    let removed = project
        .apply(Command::RemoveNode { id: DeviceId(4) })
        .unwrap();
    assert!(removed.redo(&mut project).is_err());
    removed.undo(&mut project).unwrap();
    assert!(removed.undo(&mut project).is_err());
    let mut fresh = Project::new();
    fresh.add_track("T").unwrap();
    assert!(removed.redo(&mut fresh).is_err());
    validate_project(&fresh).unwrap();
    history
        .do_(&mut project, add_suite(track, 1, synth()))
        .unwrap();
    validate_project(&project).unwrap();
}

#[test]
fn oversized_in_memory_inputs_are_refused_without_touching_the_allocator() {
    let (mut project, _, track, _) = project_with_synth();
    let before = project.snapshot();
    let huge = Suite {
        nodes: (1..=100_000).map(|id| leaf(id, "osc", &[])).collect(),
        ..Suite::default()
    };
    let error = project.apply(add_suite(track, 0, huge)).unwrap_err();
    assert!(
        matches!(error, Error::LimitExceeded("suite nodes")),
        "{error:?}"
    );
    let long = Suite {
        name: "n".repeat(1_000_000),
        ..Suite::default()
    };
    let error = project.apply(add_suite(track, 0, long)).unwrap_err();
    assert_eq!(format!("{error:?}"), "InvariantViolation(SuiteName)");
    let blob = (0..257).fold(json!(0), |inner, _| json!([inner]));
    let command = Command::SetPanel {
        owner: DeviceId(2),
        panel: panel(0, "p", &[], blob),
    };
    let error = project.apply(command).unwrap_err();
    assert!(
        matches!(error, Error::LimitExceeded("panel blob depth")),
        "{error:?}"
    );
    assert!(project == before);
}
