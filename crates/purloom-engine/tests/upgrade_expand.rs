mod upgrade_common;

use purloom_core::*;
use purloom_engine::{plan_expand, plan_upgrade_report, Dropped, UpgradeError};
use upgrade_common::*;

fn between_peqs(name: &str, params: &[(&str, f64)]) -> (Project, History, DeviceId) {
    let peq = ("purloom.peq", 1, NONE);
    let (mut project, mut history, ids) = on_track(&[peq, (name, 1, params), peq]);
    let id = ids[1];
    let off = Command::SetDeviceEnabled { id, enabled: false };
    history.do_(&mut project, off).unwrap();
    (project, history, id)
}

#[test]
fn a_gain_expands_into_a_suite_around_one_node_with_every_parameter_exposed() {
    let (mut project, mut history, id) =
        between_peqs("purloom.gain", &[("gain_db", 0.8), ("extra", 0.4)]);
    assert_eq!((id.0, project.next_id()), (3, 5));
    let before = project.snapshot();
    let command = plan_expand(&project, id, &registry()).unwrap();
    assert!(project == before);
    history.do_(&mut project, command).unwrap();
    let gain = Exposed {
        name: "Gain".to_owned(),
        ..exposed("gain_db", 5, "gain_db")
    };
    let expected = Device {
        id,
        enabled: false,
        inner: Some(Box::new(Suite {
            name: "purloom.gain".to_owned(),
            nodes: vec![leaf(
                5,
                "purloom.gain",
                1,
                &[("gain_db", 0.8), ("extra", 0.4)],
            )],
            wires: vec![
                wire(6, end(None, "in"), end(Some(5), "in"), 1.0),
                wire(7, end(Some(5), "out"), end(None, "out"), 1.0),
            ],
            ports: vec![
                port("in", PortDomain::Audio, PortDir::In, 2),
                port("out", PortDomain::Audio, PortDir::Out, 2),
            ],
            exposed: vec![gain],
            ..Suite::default()
        })),
        ..node(0, SUITE_KIND, 1, &[], 0)
    };
    assert_eq!(project.tracks()[0].devices[1], expected);
    let (now, was) = (&project.tracks()[0].devices, &before.tracks()[0].devices);
    assert!(now[0] == was[0] && now[2] == was[2]);
    assert_eq!(project.next_id(), 8);
    let through = project.resolve(&addr(3, "gain_db"));
    assert_eq!(through, Some(addr(5, "gain_db")));
    assert_eq!(project.resolve(&addr(3, "extra")), None);
    assert!(project.dangling().is_empty());
    let set = set_param(3, "gain_db", 0.25);
    history.do_(&mut project, set).unwrap();
    let inner = project.device(DeviceId(5)).unwrap();
    assert_eq!(inner.params[&key("gain_db")], 0.25);
    for _ in 0..2 {
        assert!(history.undo(&mut project).unwrap());
    }
    assert!(project.tracks() == before.tracks());
    assert_eq!(project.next_id(), 8);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.tracks()[0].devices[1], expected);
}

#[test]
fn parameters_are_exposed_in_description_order_and_every_port_but_a_fallback_is_mirrored() {
    let (mut project, mut history, id) = between_peqs("purloom.peq", &[("freq", 0.2)]);
    let command = plan_expand(&project, id, &registry()).unwrap();
    history.do_(&mut project, command).unwrap();
    let names: Vec<(&str, &str)> = suite_of(&project, id)
        .exposed
        .iter()
        .map(|e| (e.key.as_str(), e.name.as_str()))
        .collect();
    let wanted = [("freq", "Frequency"), ("q", "Q"), ("gain_db", "Gain")];
    assert_eq!(names, wanted);
    for name in ["freq", "q", "gain_db"] {
        assert_eq!(project.resolve(&addr(3, name)), Some(addr(5, name)));
    }
    let (mut project, mut history, id) = between_peqs("test.synth", &[("cutoff", 0.4)]);
    let command = plan_expand(&project, id, &registry()).unwrap();
    history.do_(&mut project, command).unwrap();
    let suite = suite_of(&project, id);
    let ports: Vec<_> = suite
        .ports
        .iter()
        .map(|p| (p.key.as_str(), p.domain, p.dir, p.channels))
        .collect();
    let expected = [
        ("notes", PortDomain::Event, PortDir::In, 1),
        ("cv", PortDomain::Control, PortDir::In, 1),
        ("out", PortDomain::Audio, PortDir::Out, 1),
    ];
    assert_eq!(ports, expected);
    let wires = [
        wire(6, end(None, "notes"), end(Some(5), "notes"), 1.0),
        wire(7, end(None, "cv"), end(Some(5), "cv"), 1.0),
        wire(8, end(Some(5), "out"), end(None, "out"), 1.0),
    ];
    assert_eq!(suite.wires, wires);
    let keys: Vec<&str> = suite.exposed.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, ["cutoff", "level"]);
    assert_eq!(project.resolve(&addr(3, "cutoff")), Some(addr(5, "cutoff")));
    assert_eq!(project.resolve(&addr(3, "cv")), Some(addr(3, "cv")));
}

#[test]
fn only_a_registered_described_leaf_can_be_expanded_and_it_keeps_its_module_version() {
    let registry = registry();
    let kinds = [
        ("absent", 1),
        ("test.old", 1),
        ("test.mixed", 1),
        ("purloom.gain", 7),
        ("test.mixed", 2),
        ("purloom.gain", 1),
    ];
    let devices: Vec<Spec<'_>> = kinds
        .iter()
        .map(|(name, version)| (*name, *version, NONE))
        .collect();
    let (mut project, mut history, ids) = on_track(&devices);
    let labels: Vec<&str> = ids
        .iter()
        .map(|id| label(&plan_expand(&project, *id, &registry)))
        .collect();
    let unknown = "unknown kind";
    assert_eq!(labels, [unknown, unknown, unknown, unknown, "ok", "ok"]);
    for id in &ids[4..] {
        let command = plan_expand(&project, *id, &registry).unwrap();
        history.do_(&mut project, command).unwrap();
    }
    assert_eq!(suite_of(&project, ids[4]).nodes[0].module_version, 2);
    let again = plan_expand(&project, ids[5], &registry);
    assert_eq!(label(&again), "not a suite");
    let missing = plan_expand(&project, DeviceId(999), &registry);
    assert_eq!(refusal(&missing), "MissingDevice(DeviceId(999))");
}

#[test]
fn a_node_can_be_expanded_again_until_the_nesting_limit_gives_a_core_error() {
    let registry = registry();
    let (mut project, mut history, id) = between_peqs("purloom.gain", &[("gain_db", 0.6)]);
    let (mut innermost, mut levels) = (id, 0);
    loop {
        match plan_expand(&project, innermost, &registry) {
            Ok(command) => {
                history.do_(&mut project, command).unwrap();
                levels += 1;
                innermost = suite_of(&project, innermost).nodes[0].id;
                let reached = project.resolve(&addr(id.0, "gain_db")).unwrap();
                assert_eq!(reached.device, innermost);
            }
            Err(UpgradeError::Core(_)) => break,
            Err(other) => panic!("{other}"),
        }
    }
    assert_eq!(levels, MAX_NESTING);
    assert!(project.dangling().is_empty());
    for _ in 0..levels {
        history.undo(&mut project).unwrap();
    }
    assert!(project.device(id).unwrap().inner.is_none());
}

#[test]
fn upgrading_the_node_of_an_expanded_leaf_keeps_the_exposed_keys_of_its_device_resolving() {
    let registry = registry();
    let stored = [("res", 0.3), ("legacy", 0.5)];
    let (mut project, mut history, ids) = on_track(&[("test.filter", 1, &stored)]);
    let id = ids[0];
    let expand = plan_expand(&project, id, &registry).unwrap();
    history.do_(&mut project, expand).unwrap();
    let node = suite_of(&project, id).nodes[0].id;
    let planned = plan_upgrade_report(&project, node, &registry).unwrap();
    let dropped = [lost(node, "legacy"), Dropped::Exposed(key("legacy"))];
    assert_eq!(planned.dropped, dropped);
    history.do_(&mut project, planned.command).unwrap();
    let res = project.resolve(&addr(id.0, "res"));
    assert_eq!(res, Some(addr(node.0, "resonance")));
    assert_eq!(project.resolve(&addr(id.0, "legacy")), None);
    assert_eq!(suite_of(&project, id).wires[0].to, end(Some(node.0), "in"));
    assert!(project.dangling().is_empty());
}
