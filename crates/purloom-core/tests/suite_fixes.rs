mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;

fn heap_address(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.as_ptr() as usize,
        Value::Object(map) => map.keys().next().map_or(0, |key| key.as_ptr() as usize),
        Value::String(text) => text.as_ptr() as usize,
        _ => 0,
    }
}

fn blob_addresses(project: &Project) -> Vec<usize> {
    fn walk(suite: &Suite, out: &mut Vec<usize>) {
        out.extend(suite.panels.iter().map(|panel| heap_address(&panel.blob)));
        for inner in suite.nodes.iter().filter_map(|node| node.inner.as_deref()) {
            walk(inner, out);
        }
    }
    let mut out = Vec::new();
    for device in project.tracks().iter().flat_map(|track| &track.devices) {
        if let Some(inner) = device.inner.as_deref() {
            walk(inner, &mut out);
        }
    }
    out
}

fn heavy() -> Suite {
    let mut inner = synth();
    inner.panels = vec![
        panel(30, "A", &[], json!((0..64).collect::<Vec<u32>>())),
        panel(31, "B", &[], json!(["x", "y", { "k": 1 }])),
    ];
    Suite {
        name: "Outer".to_owned(),
        nodes: vec![suite_node(10, inner), leaf(11, "osc", &[("p", 0.5)])],
        panels: vec![panel(32, "C", &[], json!([1, 2, 3]))],
        ..Suite::default()
    }
}

fn project_with(init: Suite) -> (Project, History, DeviceId) {
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, init))
        .unwrap();
    let top = project.tracks()[0].devices[0].id;
    (project, history, top)
}

#[test]
fn edits_neither_copy_nor_rebuild_the_panel_blobs_they_do_not_change() {
    let (mut project, mut history, top) = project_with(heavy());
    let inner = suite_of(&project, top).nodes[0].id;
    let start = blob_addresses(&project);
    assert_eq!(start.len(), 3);
    assert!(start.iter().all(|address| *address != 0));
    let wire = suite_of(&project, inner).wires[0].id;
    let source = suite_of(&project, inner).nodes[0].id.0;
    let leaf_node = suite_of(&project, top).nodes[1].id;
    let ports = vec![port("audio_out", PortDomain::Audio, PortDir::Out, 2)];
    let applied = [
        set_amount(wire.0, 0.25),
        connect_at(inner, end(Some(source), "out"), end(None, "audio_out"), 0.5),
        set_ports(top, ports),
        add_leaf(top, "chorus", &[]),
        remove_node(leaf_node.0),
        set_exposed(inner, Vec::new()),
        set_presets(inner, Vec::new()),
    ];
    for command in applied {
        history.do_(&mut project, command).unwrap();
        assert_eq!(blob_addresses(&project), start);
    }
    let named = |name: &str, id: u64| Exposed {
        name: name.to_owned(),
        ..exposed("a", id, "x")
    };
    let refused = [
        connect_at(inner, end(Some(99_999), "o"), end(None, "audio_out"), 0.5),
        connect_at(top, end(Some(99_999), "o"), end(Some(99_998), "i"), 0.5),
        set_ports(inner, Vec::new()),
        set_exposed(top, vec![named("a\tb", 3)]),
    ];
    let before = project.snapshot();
    for command in refused {
        history.do_(&mut project, command).unwrap_err();
        assert!(project == before);
        assert_eq!(blob_addresses(&project), start);
        validate_project(&project).unwrap();
    }
}

#[test]
fn a_dangling_exposed_entry_of_a_template_stays_dangling_after_instantiation() {
    let template = Suite {
        nodes: vec![leaf(1, "osc", &[("p", 0.5)])],
        exposed: vec![exposed("alias", 3, "p")],
        ..Suite::default()
    };
    let (project, _, top) = project_with(template);
    assert_eq!(top, DeviceId(2));
    assert_eq!(suite_of(&project, top).nodes[0].id, DeviceId(3));
    assert_eq!(project.resolve(&addr(top.0, "alias")), None);
    let lost = dangling(top.0, DanglingItem::Exposed(key("alias")));
    assert_eq!(project.dangling(), vec![lost]);
    validate_project(&project).unwrap();
}

#[test]
fn copying_a_suite_keeps_the_dangling_node_id_it_had() {
    let suite = Suite {
        nodes: vec![leaf(1, "osc", &[("p", 0.5)])],
        exposed: vec![exposed("alias", 7, "p")],
        ..Suite::default()
    };
    let mut alloc = counter(101);
    let (copy, map) = suite.instantiate(&mut alloc, IdMode::Copy).unwrap();
    assert_eq!(copy.exposed[0].node, DeviceId(7));
    assert_eq!(map.0.get(&1), Some(&101));
    assert_eq!(map.0.get(&7), None);
}

fn amounts(project: &Project) -> Vec<u64> {
    let wires = &suite_of(project, TOP).wires;
    wires.iter().map(|wire| wire.amount.to_bits()).collect()
}

#[test]
fn a_wire_amount_of_negative_zero_is_stored_and_saved_as_zero() {
    let zero = 0.0_f64.to_bits();
    let connect_to = |amount| connect(end(Some(3), "out"), end(Some(5), "in"), amount);
    let (mut project, mut history, _, _) = project_with_synth();
    history.do_(&mut project, connect_to(-0.0)).unwrap();
    assert_eq!(amounts(&project)[4], zero);
    let set = |amount| set_amount(6, amount);
    history.do_(&mut project, set(-0.0)).unwrap();
    assert_eq!(amounts(&project)[0], zero);
    for amount in [0.0, -0.0] {
        let changes = history.do_changes(&mut project, set(amount)).unwrap();
        assert!(changes.is_empty(), "{amount:?}: {changes:?}");
    }
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(amounts(&project)[0], 1.0_f64.to_bits());

    let saved = |amount: f64| {
        let (mut project, mut history, _, _) = project_with_synth();
        history.do_(&mut project, connect_to(amount)).unwrap();
        save_to_string(&project)
    };
    assert_eq!(saved(-0.0), saved(0.0));
}

#[test]
fn a_wire_amount_of_negative_zero_in_a_file_or_a_template_is_canonical_or_refused() {
    let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
    let wire = "/tracks/0/devices/0/inner/wires/0/amount";
    *value.pointer_mut(wire).unwrap() = json!(-0.0);
    let loaded = open_from_string(&serde_json::to_string(&value).unwrap()).unwrap();
    assert_eq!(suite_of(&loaded, DeviceId(2)).wires[0].amount.to_bits(), 0);
    validate_project(&loaded).unwrap();
    assert!(save_to_string(&loaded).contains("\"amount\": 0.0"));

    let mut template = synth();
    template.wires[0].amount = -0.0;
    let error = fails(add_suite(TRACK, 0, template));
    assert_eq!(debug(error), "InvariantViolation(WireAmount)");
}

fn refused_file(devices: Vec<Value>) -> String {
    let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
    value["next_id"] = json!(1_000_000);
    value["tracks"][0]["devices"] = Value::Array(devices);
    let text = serde_json::to_string(&value).unwrap();
    format!("{:?}", open_from_string(&text).unwrap_err())
}

#[test]
fn limits_of_a_file_are_checked_at_every_depth_before_any_device_is_built() {
    let broken = leaf_json(11, json!({ "bad key": 0.5 }));
    let with_blob = |levels: u64, blob: Value| {
        let panel = json!({ "id": 20, "name": "p", "schema": 1, "blob": blob });
        let top = suite_json(10, nest(500, levels, json!({ "panels": [panel] })));
        vec![top, broken.clone()]
    };
    for levels in [1, 2, 4] {
        let within = refused_file(with_blob(levels, deep(32)));
        assert!(
            within.starts_with("InvariantViolation(ParamKey)"),
            "{levels}"
        );
        let depth = refused_file(with_blob(levels, deep(33)));
        assert_eq!(depth, "LimitExceeded(\"panel blob depth\")", "{levels}");
        let bytes = refused_file(with_blob(levels, json!("a".repeat(262_143))));
        assert_eq!(bytes, "LimitExceeded(\"panel blob bytes\")", "{levels}");
    }
    let too_deep = vec![broken.clone(), suite_json(10, nest(500, 5, json!({})))];
    assert_eq!(refused_file(too_deep), "LimitExceeded(\"suite nesting\")");

    let wide = |levels: u64, index: u64| {
        let first = 10_001 + 1_000 * index;
        let nodes = (first..first + 128).map(|id| leaf_json(id, json!({})));
        let inner = json!({ "nodes": nodes.collect::<Vec<_>>() });
        suite_json(first - 1, nest(first + 500, levels, inner))
    };
    for levels in [1, 2] {
        let mut devices: Vec<Value> = (0..65).map(|index| wide(levels, index)).collect();
        devices.push(broken.clone());
        let error = refused_file(devices);
        assert_eq!(error, "LimitExceeded(\"nodes per project\")", "{levels}");
    }
}

fn plain_source(next_id: u64) -> Project {
    let mut source = Project::new();
    source.add_track("T").unwrap();
    source
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 1_000)
        .unwrap();
    while source.next_id() < next_id {
        source.add_track("F").unwrap();
    }
    source
}

#[test]
fn restoring_a_track_asset_or_clip_over_an_id_held_inside_a_suite_is_refused() {
    let mut target = plain_source(3);
    let track = target.tracks()[0].id;
    target.apply(add_suite(track, 0, synth())).unwrap();
    let held = all_ids(&target);
    for id in [3, 4, 7, 11, 12] {
        assert!(held.contains(&id), "{id}");
        let clip = Command::AddClip {
            track: TrackId(1),
            asset: AssetId(2),
            start: Tick(0),
            source_offset: 0,
            source_frames: 100,
        };
        let asset = Command::AddAsset {
            rel_path: "audio/b.wav".to_owned(),
            content_hash: "b".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 10,
        };
        let added_track = Command::AddTrack {
            name: "X".to_owned(),
        };
        for (label, command) in [("clip", clip), ("asset", asset), ("track", added_track)] {
            let applied = plain_source(id).apply(command).unwrap();
            let before = target.snapshot();
            let error = applied.redo(&mut target).unwrap_err();
            assert_eq!(
                format!("{error:?}"),
                format!("DuplicateId {{ id: {id} }}"),
                "{label} {id}"
            );
            assert!(target == before);
            validate_project(&target).unwrap();
        }
    }
}

fn odd_template() -> Suite {
    let mut disabled = leaf(1, "osc", &[("tune", 0.25)]);
    disabled.enabled = false;
    disabled.module_version = 7;
    let inside = Suite {
        name: "inner".to_owned(),
        nodes: vec![leaf(3, "vca", &[])],
        ..Suite::default()
    };
    let mut nested = suite_node(2, inside);
    nested.enabled = false;
    nested.module_version = 9;
    let mut shown = panel(4, "P", &[("c", "k")], json!({ "a": 1 }));
    shown.schema = 3;
    Suite {
        name: "Odd".to_owned(),
        nodes: vec![disabled, nested],
        panels: vec![shown],
        origin: Some(SuiteRef {
            kind: kind("purloom.odd"),
            version: 5,
        }),
        ..Suite::default()
    }
}

fn assert_odd(suite: &Suite) {
    assert_eq!(suite.name, "Odd");
    let (first, second) = (&suite.nodes[0], &suite.nodes[1]);
    assert!(!first.enabled && !second.enabled);
    assert_eq!((first.module_version, second.module_version), (7, 9));
    assert_eq!(first.params, leaf(0, "osc", &[("tune", 0.25)]).params);
    assert_eq!(second.inner.as_deref().unwrap().name, "inner");
    assert_eq!(suite.panels[0].schema, 3);
    assert_eq!(suite.panels[0].blob, json!({ "a": 1 }));
    let origin = SuiteRef {
        kind: kind("purloom.odd"),
        version: 5,
    };
    assert_eq!(suite.origin, Some(origin));
}

#[test]
fn instantiation_and_the_file_keep_versions_flags_schemas_and_origins() {
    let mut alloc = counter(101);
    for mode in [IdMode::Template, IdMode::Copy] {
        let (copy, _) = odd_template().instantiate(&mut alloc, mode).unwrap();
        assert_odd(&copy);
    }
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    let device = Command::AddSuiteDevice {
        track,
        position: 0,
        kind: kind(SUITE_KIND),
        module_version: 6,
        params: Default::default(),
        inner: SuiteInit(odd_template()),
    };
    history.do_(&mut project, device).unwrap();
    let top = project.tracks()[0].devices[0].id;
    assert_eq!(project.device(top).unwrap().module_version, 6);
    assert_odd(suite_of(&project, top));
    let node = Command::AddNode {
        owner: top,
        kind: kind(SUITE_KIND),
        module_version: 8,
        params: Default::default(),
        inner: Some(SuiteInit(odd_template())),
    };
    history.do_(&mut project, node).unwrap();
    let added = suite_of(&project, top).nodes.last().unwrap();
    assert_eq!((added.module_version, added.enabled), (8, true));
    assert_odd(added.inner.as_deref().unwrap());
    validate_project(&project).unwrap();

    let text = save_to_string(&project);
    let value: Value = serde_json::from_str(&text).unwrap();
    let at = |pointer: &str| value.pointer(&format!("/tracks/0/devices/0{pointer}"));
    assert_eq!(at("/module_version"), Some(&json!(6)));
    assert_eq!(at("/inner/origin/version"), Some(&json!(5)));
    assert_eq!(at("/inner/panels/0/schema"), Some(&json!(3)));
    assert_eq!(at("/inner/nodes/0/module_version"), Some(&json!(7)));
    assert_eq!(at("/inner/nodes/0/enabled"), Some(&json!(false)));
    assert_eq!(at("/inner/nodes/1/module_version"), Some(&json!(9)));
    assert_eq!(at("/inner/nodes/2/module_version"), Some(&json!(8)));
    let loaded = open_from_string(&text).unwrap();
    assert!(loaded == project);
    assert_eq!(save_to_string(&loaded), text);
}
