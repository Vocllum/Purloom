mod suite_common;

use purloom_core::*;
use serde_json::json;
use suite_common::*;

const INNER: DeviceId = DeviceId(3);

fn nested_project() -> (Project, History) {
    let outer = Suite {
        name: "Outer".to_owned(),
        nodes: vec![suite_node(10, synth()), leaf(11, "osc", &[("p", 0.5)])],
        ..Suite::default()
    };
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, outer))
        .unwrap();
    (project, history)
}

fn roundtrip(command: Command, expect: fn(&ChangeSet) -> bool) -> Run {
    roundtrip_in(nested_project(), command, expect)
}

#[test]
fn wires_are_connected_disconnected_and_weighed_inside_a_nested_suite() {
    let (from, to) = (end(Some(4), "out"), end(Some(6), "in"));
    let run = roundtrip(
        connect_at(INNER, from.clone(), to.clone(), 0.25),
        structural,
    );
    let suite = suite_of(&run.after, INNER);
    assert_eq!(ids(&suite.wires, |wire| wire.id.0), [7, 8, 9, 10, 14]);
    assert_eq!(suite.wires[4], wire(14, from, to, 0.25));
    assert_eq!(run.done.created, [14]);
    assert!(suite_of(&run.after, TOP).wires.is_empty());

    let run = roundtrip(disconnect(8), structural);
    let wires = &suite_of(&run.after, INNER).wires;
    assert_eq!(ids(wires, |wire| wire.id.0), [7, 9, 10]);

    let run = roundtrip(set_amount(9, 0.125), structural);
    let amounts = ids(&suite_of(&run.after, INNER).wires, |wire| {
        wire.amount.to_bits()
    });
    let kept = |amount: f64| amount.to_bits();
    assert_eq!(amounts, [kept(1.0), kept(1.0), kept(0.125), kept(0.5)]);
}

#[test]
fn ports_exposed_keys_and_presets_are_replaced_inside_a_nested_suite() {
    let mut ports = synth().ports;
    ports.push(port("gate", PortDomain::Control, PortDir::In, 1));
    let run = roundtrip(set_ports(INNER, ports.clone()), structural);
    assert_eq!(suite_of(&run.after, INNER).ports, ports);

    let list = vec![exposed("cut", 5, "cutoff")];
    let run = roundtrip(set_exposed(INNER, list.clone()), structural);
    assert_eq!(suite_of(&run.after, INNER).exposed, list);
    assert_eq!(run.after.resolve(&addr(3, "cut")), Some(addr(5, "cutoff")));

    let fresh = vec![preset(0, "Fresh", &[("cutoff", 0.75)])];
    let run = roundtrip(set_presets(INNER, fresh), structural);
    let expected = vec![preset(14, "Fresh", &[("cutoff", 0.75)])];
    assert_eq!(suite_of(&run.after, INNER).presets, expected);
    assert_eq!(run.done.created, [14]);
}

#[test]
fn panels_are_added_replaced_and_removed_inside_a_nested_suite() {
    let added = set_panel(
        INNER,
        panel(0, "Second", &[("k", "level")], json!([1, { "a": 2 }])),
    );
    let run = roundtrip(added, presentation);
    let panels = &suite_of(&run.after, INNER).panels;
    assert_eq!(ids(panels, |panel| panel.id.0), [11, 14]);
    assert_eq!(run.done.created, [14]);

    let replaced = set_panel(INNER, panel(11, "Main2", &[], json!(7)));
    let run = roundtrip(replaced, presentation);
    let expected = vec![panel(11, "Main2", &[], json!(7))];
    assert_eq!(suite_of(&run.after, INNER).panels, expected);
    assert!(run.done.created.is_empty());

    let run = roundtrip(remove_panel(INNER, 11), presentation);
    assert!(suite_of(&run.after, INNER).panels.is_empty());
    assert!(suite_of(&run.after, TOP).panels.is_empty());
}

#[test]
fn nodes_are_added_and_removed_inside_a_nested_suite() {
    let run = roundtrip(add_leaf(INNER, "chorus", &[("depth", 0.5)]), structural);
    let nodes = &suite_of(&run.after, INNER).nodes;
    assert_eq!(ids(nodes, |node| node.id.0), [4, 5, 6, 14]);
    assert_eq!(run.after.owner_track(DeviceId(14)), Some(TRACK));
    assert_eq!(run.done.created, [14]);

    let run = roundtrip(remove_node(5), structural);
    let suite = suite_of(&run.after, INNER);
    assert_eq!(ids(&suite.nodes, |node| node.id.0), [4, 6]);
    assert_eq!(ids(&suite.wires, |wire| wire.id.0), [9, 10]);
    assert_eq!(suite.exposed.len(), 2);

    let run = roundtrip(remove_node(3), structural);
    let nodes = &suite_of(&run.after, TOP).nodes;
    assert_eq!(ids(nodes, |node| node.id.0), [13]);
    assert!(run.after.device(DeviceId(5)).is_none());
}

#[test]
#[rustfmt::skip]
fn refused_commands_on_a_nested_suite_change_nothing() {
    let too_deep = deep(33);
    let cases: Vec<(&str, Command, &str)> = vec![
        ("connect to a node of the outer suite", connect_at(INNER, end(Some(4), "out"), end(Some(13), "in"), 0.5), "InvariantViolation(WireEnd)"),
        ("connect to an undeclared port", connect_at(INNER, end(Some(4), "out"), end(None, "nowhere"), 0.5), "InvariantViolation(WireEnd)"),
        ("amount 2", set_amount(9, 2.0), "InvariantViolation(WireAmount)"),
        ("disconnect a missing wire", disconnect(999), "MissingWire(WireId(999))"),
        ("ports under wires removed", set_ports(INNER, Vec::new()), "InvariantViolation(WireEnd)"),
        ("exposed name with a control character", set_exposed(INNER, vec![Exposed { name: "a\tb".to_owned(), ..exposed("a", 5, "x") }]), "InvariantViolation(SuiteName)"),
        ("preset value 1.5", set_presets(INNER, vec![preset(0, "p", &[("cutoff", 1.5)])]), "InvariantViolation(ParamValue)"),
        ("panel blob too deep", set_panel(INNER, panel(0, "p", &[], too_deep)), "LimitExceeded(\"panel blob depth\")"),
        ("remove a missing panel", remove_panel(INNER, 99), "MissingPanel(PanelId(99))"),
        ("remove a node of another suite", remove_node(2), "MissingDevice(DeviceId(2))"),
        ("owner is a leaf", add_leaf(DeviceId(4), "x", &[]), "InvariantViolation(NotASuite)"),
    ];
    for (label, command, expected) in cases {
        let (mut project, mut history) = nested_project();
        let before = project.snapshot();
        let error = history.do_(&mut project, command).unwrap_err();
        assert_eq!(debug(error), expected, "{label}");
        assert!(project == before, "{label}");
        assert_eq!(project.next_id(), before.next_id(), "{label}");
        validate_project(&project).unwrap();
    }
}
