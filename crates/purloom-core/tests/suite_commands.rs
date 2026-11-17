mod suite_common;

use std::collections::BTreeSet;

use purloom_core::*;
use serde_json::json;
use suite_common::*;

fn roundtrip(command: Command, expect: fn(&ChangeSet) -> bool) -> Run {
    let (project, history, _, _) = project_with_synth();
    roundtrip_in((project, history), command, expect)
}

#[test]
fn adding_a_leaf_node_appends_it_and_undo_redo_are_exact() {
    let run = roundtrip(add_leaf(TOP, "chorus", &[("depth", 0.5)]), structural);
    let suite = suite_of(&run.after, TOP);
    assert_eq!(suite.nodes.len(), 4);
    assert_eq!(suite.nodes[3], leaf(12, "chorus", &[("depth", 0.5)]));
    assert_eq!(run.after.next_id(), 13);
    assert_eq!(run.done.created, [12]);
    assert_eq!(run.after.owner_track(DeviceId(12)), Some(TRACK));
}

#[test]
fn adding_a_suite_node_instantiates_its_template_with_ids_from_the_allocator() {
    let run = roundtrip(add_node(SUITE_KIND, &[], Some(nested(1))), structural);
    let node = &suite_of(&run.after, TOP).nodes[3];
    let inner = Suite {
        name: "s1".to_owned(),
        nodes: vec![with_def(leaf(13, "osc", &[("p", 0.5)]), 11)],
        exposed: vec![exposed("k1", 13, "p")],
        ..Suite::default()
    };
    assert_eq!(node, &suite_node(12, inner));
    assert_eq!(run.done.created, [12, 13]);
    assert_eq!(run.after.next_id(), 14);
    assert_eq!(run.after.resolve(&addr(12, "k1")), Some(addr(13, "p")));
}

#[test]
fn removing_a_node_removes_only_its_wires_and_undo_restores_them_in_place() {
    let run = roundtrip(remove_node(4), structural);
    let suite = suite_of(&run.after, TOP);
    assert_eq!(ids(&suite.nodes, |node| node.id.0), [3, 5]);
    assert_eq!(ids(&suite.wires, |wire| wire.id.0), [8, 9]);
    assert_eq!(suite.exposed.len(), 2);
    assert!(run.done.created.is_empty());

    let run = roundtrip(remove_node(3), structural);
    let suite = suite_of(&run.after, TOP);
    assert_eq!(ids(&suite.wires, |wire| wire.id.0), [7, 8]);
}

#[test]
fn connect_appends_a_wire_and_disconnect_restores_its_place() {
    let (from, to) = (end(Some(3), "out"), end(Some(5), "in"));
    let run = roundtrip(connect(from.clone(), to.clone(), -0.25), structural);
    assert_eq!(
        suite_of(&run.after, TOP).wires[4],
        wire(12, from, to, -0.25)
    );
    assert_eq!(run.done.created, [12]);

    let through = connect(end(None, "notes"), end(None, "audio_out"), 1.0);
    roundtrip(through, structural);

    let run = roundtrip(disconnect(7), structural);
    let wires = &suite_of(&run.after, TOP).wires;
    assert_eq!(ids(wires, |wire| wire.id.0), [6, 8, 9]);
    assert!(run.done.created.is_empty());
}

#[test]
fn a_wire_amount_changes_in_place_and_is_a_structural_edit() {
    let run = roundtrip(set_amount(6, 0.25), structural);
    let suite = suite_of(&run.after, TOP);
    assert_eq!(suite.wires[0].amount, 0.25);
    assert_eq!(suite.wires[1].amount, 1.0);
    assert!(run.done.created.is_empty());
}

#[test]
fn ports_exposed_keys_and_presets_are_replaced_as_whole_lists() {
    let ports = vec![
        port("audio_out", PortDomain::Audio, PortDir::Out, 2),
        port("notes", PortDomain::Event, PortDir::In, 1),
        port("gate", PortDomain::Control, PortDir::In, 1),
    ];
    let run = roundtrip(set_ports(TOP, ports.clone()), structural);
    assert_eq!(suite_of(&run.after, TOP).ports, ports);

    let list = vec![exposed("cutoff", 4, "res")];
    let run = roundtrip(set_exposed(TOP, list.clone()), structural);
    assert_eq!(suite_of(&run.after, TOP).exposed, list);
    assert_eq!(run.after.resolve(&addr(2, "cutoff")), Some(addr(4, "res")));

    let presets = vec![
        preset(11, "Init2", &[("cutoff", 0.75)]),
        preset(0, "Fresh", &[("level", 0.125)]),
    ];
    let run = roundtrip(set_presets(TOP, presets), structural);
    let expected = vec![
        preset(11, "Init2", &[("cutoff", 0.75)]),
        preset(12, "Fresh", &[("level", 0.125)]),
    ];
    assert_eq!(suite_of(&run.after, TOP).presets, expected);
    assert_eq!(run.done.created, [12]);
    assert_eq!(run.after.next_id(), 13);
}

#[test]
fn panels_are_presentation_edits_and_new_panels_get_fresh_ids() {
    let blob = json!({ "a": [1, 2, { "b": null }] });
    let created = set_panel(TOP, panel(0, "Second", &[("k", "level")], blob.clone()));
    let run = roundtrip(created, presentation);
    let panels = &suite_of(&run.after, TOP).panels;
    assert_eq!(ids(panels, |panel| panel.id.0), [10, 12]);
    assert_eq!(panels[1], panel(12, "Second", &[("k", "level")], blob));
    assert_eq!(run.done.created, [12]);

    let replaced = set_panel(TOP, panel(10, "Main2", &[], json!(7)));
    let run = roundtrip(replaced, presentation);
    let panels = &suite_of(&run.after, TOP).panels;
    assert_eq!(panels, &vec![panel(10, "Main2", &[], json!(7))]);
    assert!(run.done.created.is_empty());

    let run = roundtrip(remove_panel(TOP, 10), presentation);
    assert!(suite_of(&run.after, TOP).panels.is_empty());
}

#[test]
fn a_second_suite_device_is_added_and_removed_with_its_whole_suite() {
    let run = roundtrip(add_suite(TRACK, 1, synth()), structural);
    assert_eq!(run.done.created, (12..=21).collect::<Vec<u64>>());
    assert_eq!(run.after.next_id(), 22);
    assert_eq!(run.after.tracks()[0].devices.len(), 2);

    let run = roundtrip(Command::RemoveDevice { id: TOP }, structural);
    assert!(run.after.tracks()[0].devices.is_empty());
    assert!(run.after.device(DeviceId(4)).is_none());
}

#[test]
fn existing_device_commands_reach_nested_nodes_where_that_makes_sense() {
    let disable = Command::SetDeviceEnabled {
        id: DeviceId(4),
        enabled: false,
    };
    let run = roundtrip(disable, structural);
    assert!(!run.after.device(DeviceId(4)).unwrap().enabled);

    let run = roundtrip(set_param(4, "res", 0.5), anything);
    assert_eq!(run.done.params.len(), 1);
    let before_value = 0.125;
    assert_eq!(run.undone.params[0].1, before_value);

    let remove = Command::RemoveDevice { id: DeviceId(4) };
    let moved = Command::MoveDevice {
        id: DeviceId(4),
        track: TRACK,
        position: 0,
    };
    for command in [remove, moved] {
        assert_eq!(debug(fails(command)), "MissingDevice(DeviceId(4))");
    }
    let on_suite = set_param(2, "audio_out", 0.5);
    assert_eq!(debug(fails(on_suite)), "InvariantViolation(SuiteDevice)");
}

#[test]
fn commands_compose_in_a_batch_and_a_failing_member_rolls_the_whole_batch_back() {
    let (mut project, mut history, _, _) = project_with_synth();
    let start = project.snapshot();
    let batch = Command::Batch(vec![
        add_node("chorus", &[], None),
        connect(end(Some(5), "out"), end(Some(12), "in"), 0.5),
        set_amount(13, 0.25),
        set_panel(TOP, panel(0, "New", &[], json!(null))),
    ]);
    let changes = history.do_changes(&mut project, batch).unwrap();
    assert_eq!(changes.created, [12, 13, 14]);
    assert!(changes.tracks == BTreeSet::from([TRACK]) && changes.presentation);
    assert_eq!(suite_of(&project, TOP).wires[4].amount, 0.25);
    let after = project.snapshot();
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &start));
    history.redo(&mut project).unwrap();
    assert!(project == after);

    let bad = Command::Batch(vec![
        add_node("flanger", &[], None),
        connect(end(Some(5), "out"), end(Some(99), "in"), 0.5),
    ]);
    let before = project.snapshot();
    let error = history.do_(&mut project, bad).unwrap_err();
    assert_eq!(debug(error), "InvariantViolation(WireEnd)");
    assert!(project == before);
    validate_project(&project).unwrap();
}

#[test]
fn a_group_of_structural_edits_is_one_undo_step() {
    let (mut project, mut history, _, _) = project_with_synth();
    let start = project.snapshot();
    history.begin_group().unwrap();
    history
        .do_(&mut project, add_node("chorus", &[], None))
        .unwrap();
    let wire = connect(end(Some(5), "out"), end(Some(12), "in"), 1.0);
    history.do_(&mut project, wire).unwrap();
    history.do_(&mut project, remove_node(4)).unwrap();
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 2);
    let after = project.snapshot();
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &start));
    history.redo(&mut project).unwrap();
    assert!(project == after);
    validate_project(&project).unwrap();
}

#[test]
fn consecutive_amount_edits_of_one_wire_merge_in_a_group_and_stay_exact() {
    let (mut project, mut history, _, _) = project_with_synth();
    let start = project.snapshot();
    history.begin_group().unwrap();
    history.do_(&mut project, set_amount(6, 0.75)).unwrap();
    let one = history.approx_bytes();
    history.do_(&mut project, set_amount(6, 0.5)).unwrap();
    history.do_(&mut project, set_amount(6, 0.25)).unwrap();
    assert_eq!(history.approx_bytes(), one);
    history.do_(&mut project, set_amount(7, 0.5)).unwrap();
    assert!(history.approx_bytes() > one);
    history.do_(&mut project, set_amount(6, 0.125)).unwrap();
    history.end_group().unwrap();
    let amounts = |project: &Project| {
        ids(&suite_of(project, TOP).wires[..2], |wire| {
            wire.amount.to_bits()
        })
    };
    assert_eq!(amounts(&project), [0.125_f64.to_bits(), 0.5_f64.to_bits()]);
    history.undo(&mut project).unwrap();
    assert!(project == start);
    history.redo(&mut project).unwrap();
    assert_eq!(amounts(&project), [0.125_f64.to_bits(), 0.5_f64.to_bits()]);
}

#[test]
fn edits_that_change_nothing_give_an_empty_change_set() {
    let (mut project, mut history, _, _) = project_with_synth();
    let same = suite_of(&project, TOP).clone();
    let commands = [
        set_amount(6, 1.0),
        set_ports(TOP, same.ports.clone()),
        set_exposed(TOP, same.exposed.clone()),
        set_presets(TOP, same.presets.clone()),
        set_panel(TOP, same.panels[0].clone()),
    ];
    for command in commands {
        let changes = history.do_changes(&mut project, command).unwrap();
        assert!(changes.is_empty(), "{changes:?}");
    }
    assert_eq!(suite_of(&project, TOP), &same);
}

#[test]
fn a_panel_or_preset_id_that_is_not_in_the_list_is_replaced_by_a_fresh_one_even_if_it_once_was() {
    let (mut project, mut history, _, _) = project_with_synth();
    let panel_with = |id| set_panel(TOP, panel(id, "p", &[], json!(1)));
    let presets_with = |id| {
        let presets = vec![preset(11, "Init", &[]), preset(id, "p", &[])];
        set_presets(TOP, presets)
    };
    history.do_(&mut project, panel_with(0)).unwrap();
    history.undo(&mut project).unwrap();
    history.do_(&mut project, presets_with(0)).unwrap();
    history.undo(&mut project).unwrap();
    let before = project.snapshot();
    for (round, id) in [12, 13, 3, 777].into_iter().enumerate() {
        let fresh = 14 + 2 * round as u64;
        let changes = history.do_changes(&mut project, panel_with(id)).unwrap();
        assert_eq!(changes.created, [fresh]);
        let changes = history.do_changes(&mut project, presets_with(id)).unwrap();
        assert_eq!(changes.created, [fresh + 1]);
        let held = suite_of(&project, TOP);
        assert_eq!(ids(&held.panels, |panel| panel.id.0), [10, fresh]);
        assert_eq!(ids(&held.presets, |preset| preset.id.0), [11, fresh + 1]);
        history.undo(&mut project).unwrap();
        history.undo(&mut project).unwrap();
        assert!(same_modulo_next_id(&project, &before));
    }
}
