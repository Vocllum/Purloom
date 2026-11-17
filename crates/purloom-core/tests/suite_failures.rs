mod suite_common;

use purloom_core::*;
use serde_json::json;
use suite_common::*;

fn synth_with(change: impl FnOnce(&mut Suite)) -> Command {
    let mut init = synth();
    change(&mut init);
    add_suite(TRACK, 0, init)
}

#[test]
#[rustfmt::skip]
fn every_failing_command_names_its_error_and_changes_nothing() {
    let long = "n".repeat(129);
    let mut ports = synth().ports;
    let mut flipped = synth().ports;
    flipped[0].dir = PortDir::In;
    let mut clash = synth().ports;
    clash.push(port("cutoff", PortDomain::Control, PortDir::In, 1));
    let bad_channels = |domain, channels| vec![port("x", domain, PortDir::In, channels)];
    let twice = vec![port("x", PortDomain::Audio, PortDir::In, 1), port("x", PortDomain::Audio, PortDir::Out, 1)];
    ports.pop();
    let cases: Vec<(&str, Command, &str)> = vec![
        ("node, missing owner", add_leaf(DeviceId(99), "x", &[]), "MissingDevice(DeviceId(99))"),
        ("node, leaf owner", add_leaf(DeviceId(4), "x", &[]), "InvariantViolation(NotASuite)"),
        ("node, bad param", add_node("x", &[("p", 1.5)], None), "InvariantViolation(ParamValue)"),
        ("node, suite kind alone", add_node(SUITE_KIND, &[], None), "InvariantViolation(SuiteDevice)"),
        ("node, leaf kind with suite", add_node("x", &[], Some(Suite::default())), "InvariantViolation(SuiteDevice)"),
        ("node, suite with params", add_node(SUITE_KIND, &[("p", 0.5)], Some(Suite::default())), "InvariantViolation(SuiteDevice)"),
        ("remove node, missing", Command::RemoveNode { id: DeviceId(99) }, "MissingDevice(DeviceId(99))"),
        ("remove node, top device", Command::RemoveNode { id: TOP }, "MissingDevice(DeviceId(2))"),
        ("remove node, wire id", Command::RemoveNode { id: DeviceId(6) }, "MissingDevice(DeviceId(6))"),
        ("connect, missing owner", Command::Connect { owner: DeviceId(99), from: end(Some(3), "a"), to: end(Some(4), "b"), amount: 1.0 }, "MissingDevice(DeviceId(99))"),
        ("connect, unknown node", connect(end(Some(99), "o"), end(Some(5), "in"), 1.0), "InvariantViolation(WireEnd)"),
        ("connect, undeclared port", connect(end(None, "nope"), end(Some(5), "in"), 1.0), "InvariantViolation(WireEnd)"),
        ("connect, input port as sink", connect(end(Some(3), "o"), end(None, "notes"), 1.0), "InvariantViolation(WireEnd)"),
        ("connect, output port as source", connect(end(None, "audio_out"), end(Some(3), "in"), 1.0), "InvariantViolation(WireEnd)"),
        ("connect, NaN", connect(end(Some(3), "o"), end(Some(4), "in"), f64::NAN), "InvariantViolation(WireAmount)"),
        ("connect, 2.0", connect(end(Some(3), "o"), end(Some(4), "in"), 2.0), "InvariantViolation(WireAmount)"),
        ("connect, infinity", connect(end(Some(3), "o"), end(Some(4), "in"), f64::NEG_INFINITY), "InvariantViolation(WireAmount)"),
        ("disconnect, missing", Command::Disconnect { id: WireId(99) }, "MissingWire(WireId(99))"),
        ("disconnect, node id", Command::Disconnect { id: WireId(3) }, "MissingWire(WireId(3))"),
        ("amount, missing", Command::SetWireAmount { id: WireId(99), amount: 0.5 }, "MissingWire(WireId(99))"),
        ("amount, -1.5", Command::SetWireAmount { id: WireId(6), amount: -1.5 }, "InvariantViolation(WireAmount)"),
        ("ports, repeated key", Command::SetSuitePorts { owner: TOP, ports: twice }, "InvariantViolation(SuiteKey)"),
        ("ports, 3 audio channels", Command::SetSuitePorts { owner: TOP, ports: bad_channels(PortDomain::Audio, 3) }, "InvariantViolation(PortChannels)"),
        ("ports, 2 event channels", Command::SetSuitePorts { owner: TOP, ports: bad_channels(PortDomain::Event, 2) }, "InvariantViolation(PortChannels)"),
        ("ports, 0 control channels", Command::SetSuitePorts { owner: TOP, ports: bad_channels(PortDomain::Control, 0) }, "InvariantViolation(PortChannels)"),
        ("ports, port under a wire removed", Command::SetSuitePorts { owner: TOP, ports }, "InvariantViolation(WireEnd)"),
        ("ports, direction flipped under a wire", Command::SetSuitePorts { owner: TOP, ports: flipped }, "InvariantViolation(WireEnd)"),
        ("ports, clash with an exposed key", Command::SetSuitePorts { owner: TOP, ports: clash }, "InvariantViolation(SuiteKey)"),
        ("exposed, repeated key", Command::SetExposed { owner: TOP, exposed: vec![exposed("a", 3, "x"), exposed("a", 4, "y")] }, "InvariantViolation(SuiteKey)"),
        ("exposed, port key", Command::SetExposed { owner: TOP, exposed: vec![exposed("notes", 3, "x")] }, "InvariantViolation(SuiteKey)"),
        ("exposed, control name", Command::SetExposed { owner: TOP, exposed: vec![Exposed { name: "a\tb".to_owned(), ..exposed("a", 3, "x") }] }, "InvariantViolation(SuiteName)"),
        ("presets, 1.5", Command::SetPresets { owner: TOP, presets: vec![preset(11, "p", &[("cutoff", 1.5)])] }, "InvariantViolation(ParamValue)"),
        ("presets, NaN", Command::SetPresets { owner: TOP, presets: vec![preset(11, "p", &[("cutoff", f64::NAN)])] }, "InvariantViolation(ParamValue)"),
        ("presets, repeated id", Command::SetPresets { owner: TOP, presets: vec![preset(11, "a", &[]), preset(11, "b", &[])] }, "DuplicateId { id: 11 }"),
        ("panel, long name", Command::SetPanel { owner: TOP, panel: panel(10, &long, &[], json!(null)) }, "InvariantViolation(SuiteName)"),
        ("panel, control character", Command::SetPanel { owner: TOP, panel: panel(10, "p", &[("a\u{7}", "cutoff")], json!(null)) }, "InvariantViolation(SuiteName)"),
        ("remove panel, missing", Command::RemovePanel { owner: TOP, id: PanelId(99) }, "MissingPanel(PanelId(99))"),
        ("suite device, wrong kind", Command::AddSuiteDevice { track: TRACK, position: 0, kind: kind("gain"), module_version: 1, params: Default::default(), inner: SuiteInit(synth()) }, "InvariantViolation(SuiteDevice)"),
        ("suite device, params", Command::AddSuiteDevice { track: TRACK, position: 0, kind: kind(SUITE_KIND), module_version: 1, params: [(key("p"), 0.5)].into(), inner: SuiteInit(synth()) }, "InvariantViolation(SuiteDevice)"),
        ("suite device, missing track", add_suite(TrackId(99), 0, synth()), "MissingTrack(TrackId(99))"),
        ("suite device, position", add_suite(TRACK, 5, synth()), "InvariantViolation(DevicePosition)"),
        ("suite device, repeated local id", synth_with(|init| init.wires[0].id = WireId(1)), "DuplicateId { id: 1 }"),
        ("suite device, wire to a missing node", synth_with(|init| init.wires[0].to.node = Some(DeviceId(99))), "InvariantViolation(WireEnd)"),
        ("suite device, repeated def", synth_with(|init| { init.nodes[1].def = 3; init.nodes[2].def = 3; }), "InvariantViolation(DefDuplicate)"),
        ("suite device, repeated port key", synth_with(|init| init.ports[1].key = key("audio_out")), "InvariantViolation(SuiteKey)"),
        ("plain device with the suite kind", Command::AddDevice { track: TRACK, position: 0, kind: kind(SUITE_KIND), module_version: 1, enabled: true, params: Default::default() }, "InvariantViolation(SuiteDevice)"),
    ];
    for (label, command, expected) in cases {
        assert_eq!(format!("{:?}", fails(command)), expected, "{label}");
    }
}

fn counted(count: usize, base: u64) -> Vec<Device> {
    (0..count)
        .map(|index| leaf(base + index as u64, "osc", &[]))
        .collect()
}

fn full(init: Suite) -> (Project, History, DeviceId) {
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, init))
        .unwrap();
    let top = project.tracks()[0].devices[0].id;
    (project, history, top)
}

fn refused(project: &mut Project, history: &mut History, command: Command) -> String {
    let before = project.snapshot();
    let error = history.do_(project, command).unwrap_err();
    assert!(*project == before);
    validate_project(project).unwrap();
    format!("{error:?}")
}

#[test]
#[rustfmt::skip]
fn every_per_suite_limit_admits_exactly_its_number_and_refuses_one_more() {
    let top_command = |owner| Command::AddNode {
        owner,
        kind: kind("osc"),
        module_version: 1,
        params: Default::default(),
        inner: None,
    };
    let (mut project, mut history, top) = full(Suite { nodes: counted(128, 1), ..Suite::default() });
    assert_eq!(refused(&mut project, &mut history, top_command(top)), "LimitExceeded(\"suite nodes\")");

    let wires = (0..512).map(|index| wire(10 + index, end(Some(1), "o"), end(Some(2), "i"), 0.5)).collect();
    let init = Suite { nodes: counted(2, 1), wires, ..Suite::default() };
    let (mut project, mut history, top) = full(init);
    let more = Command::Connect { owner: top, from: end(Some(1 + 3), "o"), to: end(Some(5), "i"), amount: 0.5 };
    assert_eq!(refused(&mut project, &mut history, more), "LimitExceeded(\"suite wires\")");

    let list = |count: usize| (0..count).map(|index| exposed(&format!("e{index}"), 1, "p")).collect::<Vec<_>>();
    let init = Suite { nodes: counted(1, 1), exposed: list(256), ..Suite::default() };
    let (mut project, mut history, top) = full(init);
    let command = Command::SetExposed { owner: top, exposed: list(257) };
    assert_eq!(refused(&mut project, &mut history, command), "LimitExceeded(\"suite exposed keys\")");

    let ports = |count: usize| (0..count).map(|index| port(&format!("p{index}"), PortDomain::Control, PortDir::In, 1)).collect::<Vec<_>>();
    let (mut project, mut history, top) = full(Suite { ports: ports(64), ..Suite::default() });
    let command = Command::SetSuitePorts { owner: top, ports: ports(65) };
    assert_eq!(refused(&mut project, &mut history, command), "LimitExceeded(\"suite ports\")");

    let presets = |count: u64| (0..count).map(|index| preset(1 + index, "p", &[])).collect::<Vec<_>>();
    let (mut project, mut history, top) = full(Suite { presets: presets(64), ..Suite::default() });
    let command = Command::SetPresets { owner: top, presets: presets(65) };
    assert_eq!(refused(&mut project, &mut history, command), "LimitExceeded(\"suite presets\")");

    let panels = (0..8).map(|index| panel(1 + index, "p", &[], json!(null))).collect();
    let (mut project, mut history, top) = full(Suite { panels, ..Suite::default() });
    let command = Command::SetPanel { owner: top, panel: panel(0, "ninth", &[], json!(null)) };
    assert_eq!(refused(&mut project, &mut history, command), "LimitExceeded(\"suite panels\")");
}

fn nested_objects(levels: usize) -> serde_json::Value {
    (0..levels).fold(json!(0), |inner, _| json!({ "k": inner }))
}

fn alternating(levels: usize) -> serde_json::Value {
    (0..levels).fold(json!(0), |inner, level| {
        if level % 2 == 0 {
            json!({ "k": inner })
        } else {
            json!([inner])
        }
    })
}

#[test]
#[rustfmt::skip]
fn panel_limits_admit_exactly_their_number_and_refuse_one_more() {
    let (mut project, mut history, top) = full(Suite::default());
    let set = |value: Panel| Command::SetPanel { owner: top, panel: value };
    let bindings = |count: usize| vec![("c", "k"); count];
    history.do_(&mut project, set(panel(0, "ok", &bindings(1_024), json!(null)))).unwrap();
    let id = suite_of(&project, top).panels[0].id.0;
    let refused_binding = refused(&mut project, &mut history, set(panel(id, "p", &bindings(1_025), json!(null))));
    assert_eq!(refused_binding, "LimitExceeded(\"panel bindings\")");

    history.do_(&mut project, set(panel(id, "d32", &[], deep(32)))).unwrap();
    let too_deep = refused(&mut project, &mut history, set(panel(id, "d33", &[], deep(33))));
    assert_eq!(too_deep, "LimitExceeded(\"panel blob depth\")");
    for (name, nest) in [("objects", nested_objects as fn(usize) -> serde_json::Value), ("alternating", alternating)] {
        history.do_(&mut project, set(panel(id, name, &[], nest(32)))).unwrap();
        let too_deep = refused(&mut project, &mut history, set(panel(id, name, &[], nest(33))));
        assert_eq!(too_deep, "LimitExceeded(\"panel blob depth\")", "{name}");
    }

    let text = |len: usize| json!("a".repeat(len));
    history.do_(&mut project, set(panel(id, "max", &[], text(262_142)))).unwrap();
    let too_big = refused(&mut project, &mut history, set(panel(id, "big", &[], text(262_143))));
    assert_eq!(too_big, "LimitExceeded(\"panel blob bytes\")");
}

fn wide_preset(id: u64, count: usize) -> Preset {
    Preset {
        id: PresetId(id),
        name: "wide".to_owned(),
        values: (0..count)
            .map(|index| (key(&format!("k{index}")), 0.5))
            .collect(),
    }
}

#[test]
#[rustfmt::skip]
fn a_preset_admits_exactly_256_values_and_refuses_one_more() {
    let (mut project, mut history, top) = full(Suite::default());
    let set = |count: usize| Command::SetPresets { owner: top, presets: vec![wide_preset(0, count)] };
    history.do_(&mut project, set(256)).unwrap();
    assert_eq!(suite_of(&project, top).presets[0].values.len(), 256);
    assert_eq!(refused(&mut project, &mut history, set(257)), "LimitExceeded(\"preset values\")");
    let template = Suite { presets: vec![wide_preset(1, 257)], ..Suite::default() };
    let over = refused(&mut project, &mut history, add_suite(TRACK, 0, template));
    assert_eq!(over, "LimitExceeded(\"preset values\")");
}

#[test]
#[rustfmt::skip]
fn the_leaf_and_project_node_limits_refuse_the_node_over_the_limit() {
    let block = |first: u64, leaves: usize| suite_node(first, Suite { nodes: counted(leaves, first + 1), ..Suite::default() });
    let device = |offset: u64| Suite {
        nodes: vec![block(offset + 1_000, 86), block(offset + 2_000, 85), block(offset + 3_000, 85)],
        ..Suite::default()
    };
    let (mut project, mut history, top) = full(device(0));
    let inner = suite_of(&project, top).nodes[0].id;
    let command = Command::AddNode { owner: inner, kind: kind("osc"), module_version: 1, params: Default::default(), inner: None };
    assert_eq!(refused(&mut project, &mut history, command), "LimitExceeded(\"leaf nodes per device\")");

    let track = project.tracks()[0].id;
    for _ in 0..30 {
        history.do_(&mut project, add_suite(track, 0, device(0))).unwrap();
    }
    let over = refused(&mut project, &mut history, add_suite(track, 0, device(0)));
    assert_eq!(over, "LimitExceeded(\"nodes per project\")");
    validate_project(&project).unwrap();
}
