mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;

const V1_FULL: &str = include_str!("golden/v1_full.purloom");

fn counted(count: u64) -> Vec<Device> {
    (1..=count).map(|id| leaf(id, "osc", &[])).collect()
}

#[test]
fn preset_commands_skip_keys_that_resolve_to_a_suite_port() {
    let (mut project, mut history, _, top) = project_with_synth();
    let presets = vec![preset(11, "Init", &[("audio_out", 0.5), ("cutoff", 0.25)])];
    history
        .do_(&mut project, set_presets(top, presets))
        .unwrap();
    assert!(project.dangling().is_empty());
    let batch = project.preset_commands(top, PresetId(11)).unwrap();
    assert_eq!(batch, Command::Batch(vec![set_param(4, "cutoff", 0.25)]));
    history.do_(&mut project, batch).unwrap();
}

#[test]
fn dangling_entries_inside_nested_suites_follow_the_outer_ones() {
    let mut project = graph_project();
    let mut history = History::new();
    history.do_(&mut project, remove_node(5)).unwrap();
    let binding = DanglingItem::Binding {
        panel: PanelId(13),
        control: "knob1".to_owned(),
    };
    let value = DanglingItem::PresetValue {
        preset: PresetId(14),
        key: key("cutoff"),
    };
    let expected = vec![
        dangling(2, DanglingItem::Exposed(key("cutoff"))),
        dangling(2, binding),
        dangling(2, value),
        dangling(4, DanglingItem::Exposed(key("cutoff"))),
    ];
    assert_eq!(project.dangling(), expected);
    validate_project(&project).unwrap();
    history.undo(&mut project).unwrap();
    assert!(project.dangling().is_empty());
}

#[test]
fn a_plain_top_level_device_with_a_def_needs_the_version_two_reader() {
    let mut value: Value = serde_json::from_str(V1_FULL).unwrap();
    value["tracks"][0]["devices"][0]["def"] = json!(3);
    let loaded = open_from_string(&serde_json::to_string(&value).unwrap()).unwrap();
    assert_eq!(loaded.tracks()[0].devices[0].def, 3);
    assert_eq!(required_reader(&loaded), 2);
    let text = save_to_string(&loaded);
    assert!(text.contains("\"version\": 2,\n  \"min_reader\": 2,"));
    assert!(text.contains("\"def\": 3"));
    assert!(open_from_string(&text).unwrap() == loaded);
}

#[test]
fn the_deepest_leaf_of_four_suite_levels_has_an_owner_and_takes_edits() {
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, nested(4)))
        .unwrap();
    let start = project.snapshot();
    let top = project.tracks()[0].devices[0].id;
    let leaf = leaf_of(&project, top);
    assert_eq!(project.owner_track(leaf), Some(track));
    history
        .do_(&mut project, set_param(leaf.0, "p", 0.25))
        .unwrap();
    history
        .do_(&mut project, set_param(top.0, "k1", 0.75))
        .unwrap();
    let enabled = Command::SetDeviceEnabled {
        id: leaf,
        enabled: false,
    };
    history.do_(&mut project, enabled).unwrap();
    let device = project.device(leaf).unwrap();
    assert_eq!((device.params[&key("p")], device.enabled), (0.75, false));
    for _ in 0..3 {
        history.undo(&mut project).unwrap();
    }
    assert!(project == start);
}

#[test]
fn the_project_node_limit_admits_exactly_8192_nested_nodes() {
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    for _ in 0..64 {
        let full = Suite {
            nodes: counted(128),
            ..Suite::default()
        };
        history
            .do_(&mut project, add_suite(track, 0, full))
            .unwrap();
    }
    validate_project(&project).unwrap();
    let reloaded = open_from_string(&save_to_string(&project)).unwrap();
    assert!(reloaded == project);

    let one = Suite {
        nodes: counted(1),
        ..Suite::default()
    };
    let error = history
        .do_(&mut project, add_suite(track, 0, one))
        .unwrap_err();
    assert_eq!(debug(error), "LimitExceeded(\"nodes per project\")");
    history
        .do_(&mut project, add_suite(track, 0, Suite::default()))
        .unwrap();
    let empty = project.tracks()[0].devices[0].id;
    let error = history
        .do_(&mut project, add_leaf(empty, "osc", &[]))
        .unwrap_err();
    assert_eq!(debug(error), "LimitExceeded(\"nodes per project\")");
    validate_project(&project).unwrap();
}

#[test]
fn panel_blobs_count_against_the_history_byte_budget() {
    let (mut project, _, _, top) = project_with_synth();
    let mut history = History::with_byte_budget(1_000, 150_000);
    let set = || set_panel(top, panel(10, "p", &[], json!("a".repeat(100_000))));
    history.do_(&mut project, set()).unwrap();
    assert!(history.approx_bytes() >= 100_000);
    assert_eq!(history.undo_len(), 1);
    history.do_(&mut project, set()).unwrap();
    assert_eq!(history.undo_len(), 1);
}

#[test]
fn replacing_a_panel_keeps_its_place_among_the_others() {
    let (mut project, mut history, _, top) = project_with_synth();
    let second = set_panel(top, panel(0, "Second", &[], json!(1)));
    history.do_(&mut project, second).unwrap();
    let replace = set_panel(top, panel(10, "Main2", &[], json!(2)));
    history.do_(&mut project, replace).unwrap();
    let names = |project: &Project| {
        let panels = &suite_of(project, top).panels;
        let held = panels.iter();
        held.map(|panel| (panel.id.0, panel.name.clone()))
            .collect::<Vec<_>>()
    };
    let named = |id: u64, name: &str| (id, name.to_owned());
    assert_eq!(names(&project), [named(10, "Main2"), named(12, "Second")]);
    history.undo(&mut project).unwrap();
    assert_eq!(names(&project), [named(10, "Main"), named(12, "Second")]);
}

#[test]
fn every_kind_of_name_takes_128_bytes_and_refuses_one_more_or_a_hidden_character() {
    type SetName = fn(&mut Suite, String);
    let fields: [(&str, SetName); 5] = [
        ("suite", |suite, name| suite.name = name),
        ("exposed", |suite, name| suite.exposed[0].name = name),
        ("panel", |suite, name| suite.panels[0].name = name),
        ("control", |suite, name| {
            suite.panels[0].bindings[0].control = name
        }),
        ("preset", |suite, name| suite.presets[0].name = name),
    ];
    let hidden = [
        '\u{061C}', '\u{200B}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}',
        '\u{FEFF}',
    ];
    let accepted = ["n".repeat(128), "é".repeat(64), "a b é".to_owned()];
    let mut refused = vec!["n".repeat(129), "é".repeat(65)];
    refused.extend(hidden.map(|character| format!("a{character}b")));
    for (field, set) in fields {
        for name in &accepted {
            let mut init = synth();
            set(&mut init, name.clone());
            let mut project = Project::new();
            let track = project.add_track("T").unwrap();
            project.apply(add_suite(track, 0, init)).unwrap();
            validate_project(&project).unwrap();
        }
        for name in &refused {
            let mut init = synth();
            set(&mut init, name.clone());
            let error = fails(add_suite(TRACK, 0, init));
            let expected = "InvariantViolation(SuiteName)";
            assert_eq!(debug(error), expected, "{field} {name:?}");
        }
    }
}

#[test]
fn replaying_an_added_node_on_a_project_that_has_not_allocated_its_id_is_refused() {
    let (mut project, _, _, top) = project_with_synth();
    let mut stale = project.snapshot();
    let applied = project.apply(add_leaf(top, "chorus", &[])).unwrap();
    assert_eq!(project.next_id(), 13);
    let error = applied.redo(&mut stale).unwrap_err();
    assert_eq!(debug(error), "IdNotBelowNextId { id: 12, next_id: 12 }");
    validate_project(&stale).unwrap();
    assert_eq!(suite_of(&stale, top).nodes.len(), 3);
}

#[test]
fn a_template_node_id_that_cannot_be_a_def_is_a_limit_error() {
    let template = |id: u64| Suite {
        nodes: vec![leaf(id, "osc", &[])],
        ..Suite::default()
    };
    for unusable in [0, u64::from(u32::MAX) + 1] {
        let error = fails(add_suite(TRACK, 0, template(unusable)));
        assert_eq!(debug(error), "LimitExceeded(\"template node id\")");
    }
    let (mut project, _, track, _) = project_with_synth();
    let largest = u64::from(u32::MAX);
    project
        .apply(add_suite(track, 1, template(largest)))
        .unwrap();
    let device = &project.tracks()[0].devices[1];
    assert_eq!(device.inner.as_ref().unwrap().nodes[0].def, u32::MAX);
    validate_project(&project).unwrap();
}
