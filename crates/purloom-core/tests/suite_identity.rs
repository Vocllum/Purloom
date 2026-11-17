mod suite_common;

use std::collections::BTreeSet;

use purloom_core::*;
use suite_common::*;

fn chain(project: &Project, top: DeviceId) -> Vec<DeviceId> {
    let mut ids = vec![top];
    let mut device = project.device(top).unwrap();
    while let Some(inner) = device.inner.as_deref() {
        device = &inner.nodes[0];
        ids.push(device.id);
    }
    ids
}

#[test]
fn resolve_follows_exposed_aliases_through_one_two_three_and_four_levels() {
    for levels in 1..=4 {
        let mut project = Project::new();
        let track = project.add_track("T").unwrap();
        project.apply(add_suite(track, 0, nested(levels))).unwrap();
        let top = project.tracks()[0].devices[0].id;
        let devices = chain(&project, top);
        let leaf = devices.last().unwrap().0;
        assert_eq!(devices.len(), levels + 1);
        for (index, suite) in devices[..levels].iter().enumerate() {
            let found = project.resolve(&addr(suite.0, &format!("k{}", index + 1)));
            assert_eq!(found, Some(addr(leaf, "p")), "{levels} {index}");
        }
        validate_project(&project).unwrap();
    }
}

#[test]
fn resolve_returns_leaves_and_ports_as_they_are_and_nothing_for_unknown_addresses() {
    let (mut project, mut history, _, _) = project_with_synth();
    assert_eq!(project.resolve(&addr(2, "cutoff")), Some(addr(4, "cutoff")));
    assert_eq!(project.resolve(&addr(2, "level")), Some(addr(5, "gain")));
    assert_eq!(
        project.resolve(&addr(2, "audio_out")),
        Some(addr(2, "audio_out"))
    );
    assert_eq!(
        project.resolve(&addr(4, "anything")),
        Some(addr(4, "anything"))
    );
    assert_eq!(project.resolve(&addr(2, "nope")), None);
    assert_eq!(project.resolve(&addr(99, "cutoff")), None);
    assert_eq!(project.resolve(&addr(6, "cutoff")), None);

    history.do_(&mut project, remove_node(4)).unwrap();
    assert_eq!(project.resolve(&addr(2, "cutoff")), None);
    assert_eq!(project.resolve(&addr(2, "level")), Some(addr(5, "gain")));
}

#[test]
fn a_fifth_suite_level_is_refused_everywhere_and_leaves_next_id_alone() {
    let nesting = "LimitExceeded(\"suite nesting\")";
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let next = project.next_id();
    let error = project.apply(add_suite(track, 0, nested(5))).unwrap_err();
    assert_eq!(debug(error), nesting);
    assert_eq!(project.next_id(), next);

    project.apply(add_suite(track, 0, nested(4))).unwrap();
    let top = project.tracks()[0].devices[0].id;
    let devices = chain(&project, top);
    let command = |owner: DeviceId| Command::AddNode {
        owner,
        kind: kind(SUITE_KIND),
        module_version: 1,
        params: Default::default(),
        inner: Some(SuiteInit(Suite::default())),
    };
    let next = project.next_id();
    let error = project.apply(command(devices[3])).unwrap_err();
    assert_eq!(debug(error), nesting);
    assert_eq!(project.next_id(), next);
    project.apply(command(devices[2])).unwrap();
    project.apply(add_leaf(devices[3], "osc", &[])).unwrap();
    validate_project(&project).unwrap();
}

#[test]
fn a_parameter_set_through_an_alias_lands_on_the_leaf_and_undo_survives_retargeting() {
    let (mut project, mut history, _, top) = project_with_synth();
    let start = project.snapshot();
    let changes = history
        .do_changes(&mut project, set_param(2, "cutoff", 0.875))
        .unwrap();
    assert_eq!(
        changes.params,
        vec![(Target::Param(addr(4, "cutoff")), 0.875)]
    );
    assert!(changes.tracks.is_empty() && !changes.global);
    assert_eq!(param(&project, 4, "cutoff"), 0.875);
    assert!(project.device(top).unwrap().params.is_empty());
    let after_set = project.snapshot();

    let mut retargeted = suite_of(&project, top).exposed.clone();
    retargeted[0] = exposed("cutoff", 5, "gain");
    history
        .do_(&mut project, set_exposed(top, retargeted))
        .unwrap();
    let changes = history
        .do_changes(&mut project, set_param(2, "cutoff", 0.125))
        .unwrap();
    assert_eq!(
        changes.params,
        vec![(Target::Param(addr(5, "gain")), 0.125)]
    );
    assert_eq!(param(&project, 4, "cutoff"), 0.875);
    assert_eq!(param(&project, 5, "gain"), 0.125);
    let end = project.snapshot();

    let undone = history.undo_changes(&mut project).unwrap().unwrap();
    assert_eq!(undone.params, vec![(Target::Param(addr(5, "gain")), 0.75)]);
    assert_eq!(param(&project, 4, "cutoff"), 0.875);
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert!(project == start);
    history.redo(&mut project).unwrap();
    assert!(project == after_set);
    history.redo(&mut project).unwrap();
    history.redo(&mut project).unwrap();
    assert!(project == end);
}

#[test]
fn setting_a_key_that_does_not_resolve_is_an_error_and_changes_nothing() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    for (id, name) in [(2, "nope"), (2, "audio_out"), (99, "cutoff")] {
        let command = set_param(id, name, 0.5);
        assert!(history.do_(&mut project, command).is_err(), "{name}");
    }
    assert!(project == before);
    assert_eq!(history.undo_len(), 1);
}

#[test]
fn removing_a_node_keeps_the_entries_that_lose_their_target_and_lists_them() {
    let (mut project, mut history, _, top) = project_with_synth();
    assert!(project.dangling().is_empty());
    let before = project.snapshot();
    history.do_(&mut project, remove_node(4)).unwrap();

    let suite = suite_of(&project, top);
    assert_eq!(suite.exposed, synth_exposed());
    assert_eq!(suite.panels.len(), 1);
    assert_eq!(suite.panels[0].bindings.len(), 2);
    assert_eq!(suite.presets[0].values.len(), 2);
    assert_eq!(ids(&suite.wires, |wire| wire.id.0), [8, 9]);
    let binding = DanglingItem::Binding {
        panel: PanelId(10),
        control: "knob1".to_owned(),
    };
    let value = DanglingItem::PresetValue {
        preset: PresetId(11),
        key: key("cutoff"),
    };
    let expected = vec![
        dangling(2, DanglingItem::Exposed(key("cutoff"))),
        dangling(2, binding),
        dangling(2, value),
    ];
    assert_eq!(project.dangling(), expected);
    validate_project(&project).unwrap();

    history.undo(&mut project).unwrap();
    assert!(project.dangling().is_empty());
    assert!(project == before);
}

fn synth_exposed() -> Vec<Exposed> {
    vec![exposed("cutoff", 4, "cutoff"), exposed("level", 5, "gain")]
}

fn template() -> Suite {
    let mut inner = Suite {
        name: "inner".to_owned(),
        nodes: vec![leaf(30, "osc", &[])],
        wires: vec![wire(31, end(Some(30), "out"), end(None, "o"), 1.0)],
        ports: vec![port("o", PortDomain::Audio, PortDir::Out, 1)],
        panels: vec![panel(32, "p", &[], serde_json::Value::Null)],
        presets: vec![preset(33, "q", &[])],
        ..Suite::default()
    };
    inner.nodes[0].def = 7;
    Suite {
        name: "outer".to_owned(),
        nodes: vec![leaf(10, "gain", &[]), suite_node(20, inner)],
        wires: vec![wire(40, end(Some(10), "out"), end(Some(20), "in"), 0.5)],
        exposed: vec![exposed("x", 20, "y")],
        panels: vec![panel(50, "p", &[], serde_json::Value::Null)],
        presets: vec![preset(60, "q", &[])],
        ..Suite::default()
    }
}

#[test]
fn instantiate_renumbers_nodes_wires_panels_and_presets_in_preorder() {
    let original = template();
    let (suite, map) = original
        .instantiate(&mut counter(100), IdMode::Template)
        .unwrap();
    #[rustfmt::skip]
    let expected: Vec<(u64, u64)> = vec![(10, 100), (20, 101), (30, 102), (31, 103), (32, 104), (33, 105), (40, 106), (50, 107), (60, 108)];
    assert_eq!(
        map.0
            .iter()
            .map(|(old, new)| (*old, *new))
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(suite.nodes[0].id, DeviceId(100));
    assert_eq!(suite.nodes[1].id, DeviceId(101));
    let inner = suite.nodes[1].inner.as_deref().unwrap();
    assert_eq!(inner.nodes[0].id, DeviceId(102));
    assert_eq!(inner.wires[0].id, WireId(103));
    assert_eq!(inner.wires[0].from.node, Some(DeviceId(102)));
    assert_eq!(inner.wires[0].to.node, None);
    assert_eq!(inner.panels[0].id, PanelId(104));
    assert_eq!(inner.presets[0].id, PresetId(105));
    assert_eq!(suite.wires[0].id, WireId(106));
    assert_eq!(suite.wires[0].from.node, Some(DeviceId(100)));
    assert_eq!(suite.wires[0].to.node, Some(DeviceId(101)));
    assert_eq!(suite.exposed[0].node, DeviceId(101));
    assert_eq!(suite.panels[0].id, PanelId(107));
    assert_eq!(suite.presets[0].id, PresetId(108));
    assert_eq!(original, template());

    let new_ids: BTreeSet<u64> = map.0.values().copied().collect();
    assert_eq!(new_ids.len(), map.0.len());
}

#[test]
fn template_mode_records_the_local_id_as_def_and_copy_mode_keeps_def() {
    let (suite, _) = template()
        .instantiate(&mut counter(100), IdMode::Template)
        .unwrap();
    let inner = suite.nodes[1].inner.as_deref().unwrap();
    assert_eq!((suite.nodes[0].def, suite.nodes[1].def), (10, 20));
    assert_eq!(inner.nodes[0].def, 7);

    let (copy, _) = template()
        .instantiate(&mut counter(500), IdMode::Copy)
        .unwrap();
    let inner = copy.nodes[1].inner.as_deref().unwrap();
    assert_eq!((copy.nodes[0].def, copy.nodes[1].def), (0, 0));
    assert_eq!(inner.nodes[0].def, 7);
    assert_eq!(copy.nodes[0].id, DeviceId(500));
}

#[test]
fn instantiate_refuses_repeated_local_ids_too_deep_suites_and_allocator_failures() {
    let mut repeated = template();
    repeated.wires[0].id = WireId(10);
    let error = repeated
        .instantiate(&mut counter(100), IdMode::Copy)
        .unwrap_err();
    assert_eq!(debug(error), "DuplicateId { id: 10 }");

    let error = nested(5)
        .instantiate(&mut counter(100), IdMode::Copy)
        .unwrap_err();
    assert_eq!(debug(error), "LimitExceeded(\"suite nesting\")");
    nested(4)
        .instantiate(&mut counter(100), IdMode::Copy)
        .unwrap();

    let mut calls = 0;
    let mut failing = || {
        calls += 1;
        if calls > 3 {
            Err(Error::IdExhausted)
        } else {
            Ok(calls)
        }
    };
    let error = template()
        .instantiate(&mut failing, IdMode::Copy)
        .unwrap_err();
    assert_eq!(debug(error), "IdExhausted");
}

#[test]
fn a_preset_becomes_one_batch_of_parameter_sets_on_the_leaves_in_key_order() {
    let (mut project, mut history, _, top) = project_with_synth();
    let command = project.preset_commands(top, PresetId(11)).unwrap();
    let both = vec![set_param(4, "cutoff", 0.25), set_param(5, "gain", 0.5)];
    assert_eq!(command, Command::Batch(both));

    let start = project.snapshot();
    let changes = history.do_changes(&mut project, command).unwrap();
    let applied = vec![
        (Target::Param(addr(4, "cutoff")), 0.25),
        (Target::Param(addr(5, "gain")), 0.5),
    ];
    assert_eq!(changes.params, applied);
    assert_eq!(param(&project, 4, "cutoff"), 0.25);
    assert_eq!(param(&project, 5, "gain"), 0.5);
    history.undo(&mut project).unwrap();
    assert!(project == start);
}

fn refused(project: &Project, device: u64, preset: u64) -> String {
    let command = project.preset_commands(DeviceId(device), PresetId(preset));
    debug(command.unwrap_err())
}

#[test]
fn preset_commands_skip_dangling_keys_and_report_missing_things() {
    let (mut project, mut history, _, top) = project_with_synth();
    assert_eq!(refused(&project, 2, 99), "MissingPreset(PresetId(99))");
    assert_eq!(refused(&project, 4, 11), "InvariantViolation(NotASuite)");
    assert_eq!(refused(&project, 99, 11), "MissingDevice(DeviceId(99))");

    history.do_(&mut project, remove_node(4)).unwrap();
    let command = project.preset_commands(top, PresetId(11)).unwrap();
    assert_eq!(command, Command::Batch(vec![set_param(5, "gain", 0.5)]));

    history.do_(&mut project, remove_node(5)).unwrap();
    assert_eq!(refused(&project, 2, 11), "InvariantViolation(EmptyBatch)");
}

#[test]
fn an_exposed_key_resolves_only_through_a_direct_child_of_its_own_suite() {
    let mut project = graph_project();
    let mut history = History::new();
    let mut list = suite_of(&project, DeviceId(2)).exposed.clone();
    list.push(exposed("deep", 5, "cutoff"));
    list.push(exposed("other", 15, "level"));
    history
        .do_(&mut project, set_exposed(DeviceId(2), list))
        .unwrap();
    assert_eq!(project.resolve(&addr(2, "cutoff")), Some(addr(5, "cutoff")));
    for name in ["deep", "other"] {
        assert_eq!(project.resolve(&addr(2, name)), None, "{name}");
    }
    let lost = |name: &str| dangling(2, DanglingItem::Exposed(key(name)));
    assert_eq!(project.dangling(), vec![lost("deep"), lost("other")]);
    assert!(history
        .do_(&mut project, set_param(2, "deep", 0.5))
        .is_err());
    validate_project(&project).unwrap();
}
