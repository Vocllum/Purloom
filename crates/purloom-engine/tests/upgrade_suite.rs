mod upgrade_common;

use purloom_core::*;
use purloom_engine::{plan_upgrade_to, Dropped};
use upgrade_common::*;

fn v1() -> Suite {
    let wires = vec![
        wire(5, end(Some(1), "out"), end(Some(2), "audio_in"), 1.0),
        wire(6, end(Some(2), "out"), end(Some(3), "in"), 1.0),
        wire(7, end(Some(3), "out"), end(None, "audio_out"), 1.0),
        wire(8, end(None, "notes"), end(Some(1), "notes"), 0.5),
        wire(9, end(Some(4), "out"), end(Some(2), "audio_in"), 0.5),
    ];
    let ports = vec![
        port("audio_out", PortDomain::Audio, PortDir::Out, 2),
        port("notes", PortDomain::Event, PortDir::In, 1),
        port("aux_in", PortDomain::Control, PortDir::In, 1),
    ];
    Suite {
        name: "Synth".to_owned(),
        nodes: vec![
            leaf(1, "test.osc", 1, &[("tune", 0.5)]),
            leaf(
                2,
                "test.filter",
                1,
                &[("freq", 0.5), ("res", 0.25), ("legacy", 0.75)],
            ),
            leaf(3, "test.amp", 1, &[("gain", 0.75)]),
            leaf(4, "test.noise", 1, &[("gain", 0.25)]),
        ],
        wires,
        ports,
        exposed: vec![exposed("cutoff", 2, "freq"), exposed("level", 3, "gain")],
        panels: vec![panel(10, "Main", &[("knob1", "cutoff")])],
        presets: vec![preset(11, "Init", &[("cutoff", 0.5)])],
        origin: origin("test.synth", 1),
        ..Suite::default()
    }
}

fn edited_instance() -> (Project, History, DeviceId) {
    let (mut project, mut history, top) = project_with(v1());
    let connect = |from: End, to: End, amount: f64| Command::Connect {
        owner: top,
        from,
        to,
        amount,
    };
    let user_pitch = Exposed {
        name: "Pitch".to_owned(),
        ..exposed("pitch", 3, "tune")
    };
    let exposures = vec![
        exposed("cutoff", 4, "freq"),
        exposed("level", 5, "gain"),
        user_pitch,
        exposed("damp", 4, "res"),
        exposed("noise_gain", 6, "gain"),
        exposed("leg", 4, "legacy"),
    ];
    let lfo = |name: &str| end(Some(14), name);
    let edits = [
        set_param(4, "freq", 0.75),
        set_param(5, "gain", 0.5),
        Command::SetDeviceEnabled {
            id: DeviceId(3),
            enabled: false,
        },
        Command::SetWireAmount {
            id: WireId(7),
            amount: 0.6,
        },
        Command::Disconnect { id: WireId(10) },
        add_node(top, "test.lfo", &[("rate", 0.4)]),
        connect(lfo("out"), end(Some(4), "freq"), 0.5),
        connect(lfo("out"), end(Some(4), "res"), -0.25),
        connect(lfo("out"), end(Some(6), "gain"), 1.0),
        connect(lfo("out"), end(None, "audio_out"), 1.0),
        connect(end(None, "aux_in"), lfo("rate"), 0.5),
        connect(lfo("out"), end(Some(4), "legacy"), 0.25),
        Command::SetExposed {
            owner: top,
            exposed: exposures,
        },
    ];
    for edit in edits {
        history.do_(&mut project, edit).unwrap();
    }
    (project, history, top)
}

fn expected_after(freq: f64) -> Suite {
    let mut osc = node(3, "test.osc", 1, &[("tune", 0.5), ("detune", 0.2)], 1);
    osc.enabled = false;
    let wires = vec![
        wire(7, end(Some(3), "out"), end(Some(4), "in"), 0.6),
        wire(22, end(Some(4), "out"), end(Some(21), "in"), 1.0),
        wire(23, end(Some(21), "out"), end(Some(5), "in"), 1.0),
        wire(9, end(Some(5), "out"), end(None, "audio_out"), 1.0),
        wire(24, end(None, "notes"), end(Some(3), "notes"), 0.5),
        wire(15, end(Some(14), "out"), end(Some(4), "freq"), 0.5),
        wire(16, end(Some(14), "out"), end(Some(4), "resonance"), -0.25),
        wire(18, end(Some(14), "out"), end(None, "audio_out"), 1.0),
    ];
    let user_pitch = Exposed {
        name: "Pitch".to_owned(),
        ..exposed("pitch", 3, "tune")
    };
    let filter = [("freq", freq), ("resonance", 0.25)];
    Suite {
        name: "Synth".to_owned(),
        nodes: vec![
            osc,
            node(4, "test.filter", 2, &filter, 2),
            node(5, "test.amp", 1, &[("level", 0.5)], 3),
            node(21, "test.delay", 1, &[("time", 0.3)], 12),
            node(14, "test.lfo", 1, &[("rate", 0.4)], 0),
        ],
        wires,
        ports: v2_def().suite.0.ports,
        exposed: vec![
            exposed("cutoff", 4, "freq"),
            exposed("level", 5, "level"),
            exposed("delay_time", 21, "time"),
            user_pitch,
            exposed("damp", 4, "resonance"),
        ],
        panels: vec![
            panel(12, "Main", &[("knob1", "cutoff"), ("knob2", "level")]),
            panel(25, "Extra", &[]),
        ],
        presets: vec![
            preset(13, "Init", &[("cutoff", 0.5), ("level", 0.75)]),
            preset(26, "Bright", &[("cutoff", 0.9)]),
        ],
        origin: origin("test.synth", 2),
        ..Suite::default()
    }
}

#[test]
fn a_template_upgrade_keeps_surviving_positions_and_rekeys_new_ones() {
    let (mut project, mut history, owner) = edited_instance();
    let placed = NodePosition::new(240.5, -20.0).unwrap();
    let removed = NodePosition::new(830.0, 10.0).unwrap();
    let fresh = NodePosition::new(610.0, 0.0).unwrap();
    for (id, position) in [(4, placed), (6, removed)] {
        history
            .do_(
                &mut project,
                Command::SetNodePosition {
                    owner,
                    node: DeviceId(id),
                    position: Some(position),
                },
            )
            .unwrap();
    }
    let mut replacement = v2_def();
    replacement.suite.0.node_positions = [(DeviceId(2), fresh), (DeviceId(12), fresh)].into();
    let planned = plan_upgrade_to(&project, owner, &replacement, &registry()).unwrap();
    history.do_(&mut project, planned.command).unwrap();
    assert_eq!(
        suite_of(&project, owner).node_positions,
        [(DeviceId(4), placed), (DeviceId(21), fresh)].into()
    );
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(
        suite_of(&project, owner).node_positions,
        [(DeviceId(4), placed), (DeviceId(6), removed)].into()
    );
}

#[test]
fn an_edited_instance_keeps_ids_user_nodes_and_live_wires_and_reports_what_died() {
    let registry = registry();
    let (mut project, mut history, top) = edited_instance();
    assert_eq!(project.next_id(), 21);
    let before = project.snapshot();
    let planned = plan_upgrade_to(&project, top, &v2_def(), &registry).unwrap();
    assert!(project == before);
    let dropped = [
        lost(DeviceId(4), "legacy"),
        Dropped::Node(DeviceId(6)),
        Dropped::Wire(WireId(8)),
        Dropped::Wire(WireId(11)),
        Dropped::Wire(WireId(17)),
        Dropped::Wire(WireId(19)),
        Dropped::Wire(WireId(20)),
        Dropped::Exposed(key("noise_gain")),
        Dropped::Exposed(key("leg")),
    ];
    assert_eq!(planned.dropped, dropped);
    let steps = history.undo_len();
    history.do_(&mut project, planned.command.clone()).unwrap();
    assert_eq!(history.undo_len(), steps + 1);
    let after = project.snapshot();
    let freq = suite_of(&project, top).nodes[1].params[&key("freq")];
    let actual = exp_actual(0.75, 20.0, 20_000.0);
    close(freq, exp_normalized(actual, 10.0, 22_050.0));
    assert_eq!(*suite_of(&project, top), expected_after(freq));
    assert_eq!(project.next_id(), 27);
    assert!(project.dangling().is_empty());
    let again = plan_upgrade_to(&project, top, &v2_def(), &registry);
    assert_eq!(label(&again), "no migration");
    assert!(history.undo(&mut project).unwrap());
    assert!(project.tracks() == before.tracks());
    assert_eq!(project.next_id(), 27);
    assert!(history.redo(&mut project).unwrap());
    assert!(project == after);
    history.undo(&mut project).unwrap();
    let replanned = plan_upgrade_to(&project, top, &v2_def(), &registry).unwrap();
    history.do_(&mut project, replanned.command).unwrap();
    let ids: Vec<u64> = suite_of(&project, top)
        .nodes
        .iter()
        .map(|n| n.id.0)
        .collect();
    assert_eq!((ids, project.next_id()), (vec![3, 4, 5, 27, 14], 33));
}

#[test]
fn renames_apply_ascending_from_the_instance_version_to_below_the_definition_version() {
    let registry = registry();
    let rows = vec![
        rename(3, 3, "level", "top"),
        rename(2, 3, "volume", "level"),
        rename(1, 3, "gain", "volume"),
        rename(2, 4, "gain", "other"),
    ];
    let nodes = vec![leaf(3, "test.amp", 1, &[]), leaf(4, "test.amp", 1, &[])];
    let target = SuiteDef {
        renames: rows,
        ..plain_def(3, nodes)
    };
    for (version, stored, expected) in [
        (1, "gain", "level"),
        (2, "volume", "level"),
        (2, "gain", "gain"),
    ] {
        let old = node(1, "test.amp", 1, &[(stored, 0.4)], 3);
        let (mut project, mut history, top) = project_with(lone(vec![old], version));
        let planned = plan_upgrade_to(&project, top, &target, &registry).unwrap();
        history.do_(&mut project, planned.command).unwrap();
        let params = &suite_of(&project, top).nodes[0].params;
        assert_eq!(
            *params,
            [(key(expected), 0.4)].into(),
            "from {version}: {stored}"
        );
    }
}

#[test]
fn definition_nodes_replace_a_changed_kind_keep_a_matched_suite_and_get_fresh_ids_in_preorder() {
    let registry = registry();
    let inside = |id: u64, tune: f64| Suite {
        nodes: vec![leaf(id, "test.osc", 1, &[("tune", tune)])],
        ..Suite::default()
    };
    let old = vec![
        node(1, "test.osc", 1, &[("tune", 0.3)], 1),
        suite_node(2, 5, inside(3, 0.1)),
    ];
    let (mut project, mut history, top) = project_with(lone(old, 1));
    assert_eq!(project.next_id(), 6);
    let nested = Suite {
        nodes: vec![leaf(11, "test.osc", 1, &[]), leaf(12, "test.amp", 1, &[])],
        wires: vec![wire(13, end(Some(11), "out"), end(Some(12), "in"), 1.0)],
        ..Suite::default()
    };
    let nodes = vec![
        leaf(1, "test.amp", 1, &[("level", 0.9)]),
        suite_node(5, 0, inside(21, 0.7)),
        suite_node(9, 0, nested),
        Device {
            enabled: false,
            ..leaf(7, "test.osc", 1, &[("tune", 0.8)])
        },
    ];
    let planned = plan_upgrade_to(&project, top, &plain_def(2, nodes), &registry).unwrap();
    assert_eq!(planned.dropped, [Dropped::Node(DeviceId(3))]);
    history.do_(&mut project, planned.command).unwrap();
    let nodes = &suite_of(&project, top).nodes;
    let ids: Vec<(u64, u32)> = nodes.iter().map(|n| (n.id.0, n.def)).collect();
    assert_eq!(ids, [(6, 1), (4, 5), (7, 9), (11, 7)]);
    assert_eq!(
        (nodes[0].kind.as_str(), &nodes[0].params),
        ("test.amp", &[(key("level"), 0.9)].into())
    );
    let kept = Suite {
        nodes: vec![node(5, "test.osc", 1, &[("tune", 0.1)], 3)],
        ..Suite::default()
    };
    assert_eq!(nodes[1].inner.as_deref(), Some(&kept));
    let fresh = nodes[2].inner.as_deref().unwrap();
    let inner: Vec<(u64, u32)> = fresh.nodes.iter().map(|n| (n.id.0, n.def)).collect();
    assert_eq!(inner, [(8, 11), (9, 12)]);
    let link = wire(10, end(Some(8), "out"), end(Some(9), "in"), 1.0);
    assert_eq!(fresh.wires, [link]);
    assert_eq!(nodes[3].params, [(key("tune"), 0.8)].into());
    assert!(!nodes[3].enabled);
    assert_eq!(project.next_id(), 12);
}

#[test]
fn a_module_version_change_needs_a_registered_path_and_kind() {
    let registry = registry();
    let cases = [
        ("test.amp", 1, 2, "unknown kind"),
        ("test.gap", 1, 3, "no migration"),
        ("test.chain", 1, 3, "ok"),
        ("test.chain", 3, 2, "no migration"),
    ];
    for (name, from, version, expected) in cases {
        let old = node(1, name, from, &[("a", 0.5)], 1);
        let (project, _, top) = project_with(lone(vec![old], 1));
        let target = plain_def(2, vec![leaf(1, name, version, &[])]);
        let verdict = plan_upgrade_to(&project, top, &target, &registry);
        assert_eq!(label(&verdict), expected, "{name} {from} to {version}");
    }
}

#[test]
fn only_a_newer_definition_of_the_same_template_applies_to_a_suite() {
    let registry = registry();
    let nodes = vec![leaf(1, "test.osc", 1, &[])];
    let plain = Suite {
        nodes: nodes.clone(),
        ..Suite::default()
    };
    let (mut project, mut history, _) = project_with(plain);
    let track = project.tracks()[0].id;
    let stamped = add_suite(track, 1, lone(nodes.clone(), 2));
    history.do_(&mut project, stamped).unwrap();
    let gain = add_device(track, 2, "purloom.gain", 1, &[]);
    history.do_(&mut project, gain).unwrap();
    let ids: Vec<DeviceId> = project.tracks()[0].devices.iter().map(|d| d.id).collect();
    let of =
        |target: &SuiteDef, id: DeviceId| label(&plan_upgrade_to(&project, id, target, &registry));
    let versioned = |version| plain_def(version, nodes.clone());
    let other = SuiteDef {
        kind: "other.synth".to_owned(),
        ..versioned(3)
    };
    assert_eq!(of(&v2_def(), ids[0]), "no migration");
    assert_eq!(of(&v2_def(), ids[2]), "not a suite");
    assert_eq!(of(&v2_def(), DeviceId(999)), "core");
    let for_stamped = [
        of(&versioned(2), ids[1]),
        of(&versioned(1), ids[1]),
        of(&other, ids[1]),
        of(&versioned(3), ids[1]),
    ];
    let refused = "no migration";
    assert_eq!(for_stamped, [refused, refused, refused, "ok"]);
}

#[test]
fn a_suite_at_its_node_limit_upgrades_only_while_the_result_fits() {
    let registry = registry();
    let first = node(1, "test.osc", 1, &[], 1);
    let (mut project, mut history, top) = project_with(lone(vec![first], 1));
    for _ in 1..MAX_SUITE_NODES {
        let add = add_node(top, "test.lfo", &[]);
        history.do_(&mut project, add).unwrap();
    }
    let before = project.snapshot();
    let target = |count: u64| {
        let nodes = (1..=count).map(|id| leaf(id, "test.osc", 1, &[])).collect();
        plain_def(2, nodes)
    };
    let fits = plan_upgrade_to(&project, top, &target(1), &registry);
    assert_eq!(label(&fits), "ok");
    let grows = plan_upgrade_to(&project, top, &target(2), &registry);
    assert!(refusal(&grows).starts_with("LimitExceeded"), "{grows:?}");
    assert!(project == before);
}

#[test]
fn a_hand_built_definition_with_broken_references_is_refused_or_reported_and_never_panics() {
    let registry = registry();
    let old = node(1, "test.osc", 1, &[], 1);
    let (project, _, top) = project_with(lone(vec![old], 1));
    let verdict = |nodes: Vec<Device>, wires: Vec<Wire>, exposed: Vec<Exposed>| {
        let suite = Suite {
            nodes,
            wires,
            exposed,
            ..Suite::default()
        };
        plan_upgrade_to(&project, top, &def(2, suite, Vec::new()), &registry)
    };
    let one = |id: u64| vec![leaf(id, "test.osc", 1, &[])];
    let twice = vec![leaf(1, "test.osc", 1, &[]), node(2, "test.osc", 1, &[], 1)];
    assert_eq!(label(&verdict(twice, vec![], vec![])), "core");
    let stray = vec![wire(5, end(Some(1), "out"), end(Some(9), "in"), 1.0)];
    let wire_end = verdict(one(1), stray, vec![]);
    assert_eq!(refusal(&wire_end), "InvariantViolation(WireEnd)");
    for id in [0, u64::from(u32::MAX) + 1] {
        let outside = refusal(&verdict(one(id), vec![], vec![]));
        assert_eq!(outside, "LimitExceeded(\"template node id\")", "{id}");
    }
    let lost = verdict(one(1), vec![], vec![exposed("gone", 9, "freq")]);
    assert_eq!(lost.unwrap().dropped, [Dropped::Exposed(key("gone"))]);
    let mut clash = plain_def(2, one(1));
    clash.suite.0.ports = vec![port("p", PortDomain::Control, PortDir::In, 1)];
    clash.suite.0.exposed = vec![
        exposed("p", 1, "x"),
        exposed("a", 1, "x"),
        exposed("a", 1, "y"),
    ];
    let planned = plan_upgrade_to(&project, top, &clash, &registry).unwrap();
    let clashes = [Dropped::Exposed(key("p")), Dropped::Exposed(key("a"))];
    assert_eq!(planned.dropped, clashes);
}

#[test]
fn a_user_wire_to_a_boundary_port_survives_only_while_the_port_keeps_its_direction() {
    let registry = registry();
    let io = |x, y| {
        vec![
            port("x", PortDomain::Control, x, 1),
            port("y", PortDomain::Control, y, 1),
        ]
    };
    let old = Suite {
        ports: io(PortDir::In, PortDir::Out),
        ..lone(vec![node(1, "test.osc", 1, &[], 1)], 1)
    };
    let (mut project, mut history, top) = project_with(old);
    let lfo = project.next_id();
    let connect = |from: End, to: End| Command::Connect {
        owner: top,
        from,
        to,
        amount: 0.5,
    };
    let edits = [
        add_node(top, "test.lfo", &[]),
        connect(end(None, "x"), end(Some(lfo), "rate")),
        connect(end(Some(lfo), "out"), end(None, "y")),
        Command::SetExposed {
            owner: top,
            exposed: vec![exposed("fx", lfo, "rate")],
        },
    ];
    for edit in edits {
        history.do_(&mut project, edit).unwrap();
    }
    let cases = [
        (PortDir::In, PortDir::Out, vec![]),
        (PortDir::Out, PortDir::Out, vec![5]),
        (PortDir::In, PortDir::In, vec![6]),
        (PortDir::Out, PortDir::In, vec![5, 6]),
    ];
    for (x, y, lost) in cases {
        let mut target = plain_def(2, vec![leaf(1, "test.osc", 1, &[])]);
        target.suite.0.ports = io(x, y);
        let clashing = port("fx", PortDomain::Control, PortDir::In, 1);
        target.suite.0.ports.push(clashing);
        let planned = plan_upgrade_to(&project, top, &target, &registry).unwrap();
        let mut expected: Vec<Dropped> = lost
            .into_iter()
            .map(|id| Dropped::Wire(WireId(id)))
            .collect();
        expected.push(Dropped::Exposed(key("fx")));
        assert_eq!(planned.dropped, expected, "x {x:?}, y {y:?}");
    }
}

#[test]
fn panels_and_presets_of_one_name_take_the_old_ids_once_and_those_of_the_user_go_unreported() {
    let old = Suite {
        panels: vec![panel(10, "Main", &[]), panel(11, "Mine", &[])],
        presets: vec![preset(12, "Init", &[]), preset(13, "Mine", &[])],
        ..lone(vec![node(1, "test.osc", 1, &[], 1)], 1)
    };
    let (mut project, mut history, top) = project_with(old);
    let before = project.snapshot();
    assert_eq!(project.next_id(), 8);
    let mut wanted = plain_def(2, vec![leaf(1, "test.osc", 1, &[])]);
    wanted.suite.0.panels = vec![panel(41, "Main", &[]), panel(42, "Main", &[])];
    wanted.suite.0.presets = vec![preset(51, "Init", &[]), preset(52, "Init", &[])];
    let planned = plan_upgrade_to(&project, top, &wanted, &registry()).unwrap();
    assert!(planned.dropped.is_empty());
    history.do_(&mut project, planned.command).unwrap();
    let suite = suite_of(&project, top);
    let panels: Vec<u64> = suite.panels.iter().map(|p| p.id.0).collect();
    let presets: Vec<u64> = suite.presets.iter().map(|p| p.id.0).collect();
    assert_eq!((panels, presets), (vec![4, 8], vec![6, 9]));
    assert_eq!(project.next_id(), 10);
    assert!(history.undo(&mut project).unwrap());
    assert!(project.tracks() == before.tracks());
}

#[test]
fn parallel_definition_wires_take_the_old_wires_one_by_one_and_the_rest_are_fresh() {
    let registry = registry();
    let link = |id: u64, amount: f64| wire(id, end(Some(1), "out"), end(Some(2), "in"), amount);
    let nodes = vec![
        node(1, "test.osc", 1, &[], 1),
        node(2, "test.amp", 1, &[], 2),
    ];
    let old = Suite {
        wires: vec![link(3, 0.5)],
        ..lone(nodes, 1)
    };
    let (project, _, top) = project_with(old);
    let before = suite_of(&project, top);
    let (osc, amp, kept) = (before.nodes[0].id, before.nodes[1].id, before.wires[0].id);
    let both = vec![leaf(1, "test.osc", 1, &[]), leaf(2, "test.amp", 1, &[])];
    let mut wanted = plain_def(2, both);
    wanted.suite.0.wires = vec![link(3, 0.25), link(4, 0.75)];
    let planned = plan_upgrade_to(&project, top, &wanted, &registry).unwrap();
    assert!(planned.dropped.is_empty());
    let fresh = project.next_id();
    let after = applied(&project, planned.command);
    let between =
        |id: u64, amount: f64| wire(id, end(Some(osc.0), "out"), end(Some(amp.0), "in"), amount);
    let wires = [between(kept.0, 0.5), between(fresh, 0.75)];
    assert_eq!(suite_of(&after, top).wires, wires);
    assert_eq!(after.next_id(), fresh + 1);
}

#[test]
fn the_module_migration_runs_before_the_renames_rows() {
    let stored = [
        ("freq", exp_normalized(1000.0, 20.0, 20_000.0)),
        ("res", 0.3),
    ];
    let old = node(1, "test.filter", 1, &stored, 2);
    let (mut project, mut history, top) = project_with(lone(vec![old], 1));
    let rows = vec![
        rename(1, 2, "freq", "cutoff"),
        rename(1, 2, "resonance", "q"),
    ];
    let target = SuiteDef {
        renames: rows,
        ..plain_def(2, vec![leaf(2, "test.filter", 2, &[])])
    };
    let planned = plan_upgrade_to(&project, top, &target, &registry()).unwrap();
    history.do_(&mut project, planned.command).unwrap();
    let params = &suite_of(&project, top).nodes[0].params;
    assert_eq!(params.len(), 2);
    close(
        params[&key("cutoff")],
        exp_normalized(1000.0, 10.0, 22_050.0),
    );
    assert_eq!(params[&key("q")], 0.3);
}

#[test]
fn a_second_plan_of_one_state_shares_its_fresh_ids_and_is_refused_once_the_first_has_applied() {
    let nodes = vec![node(1, "test.osc", 1, &[], 1)];
    let (mut project, mut history, first) = project_with(lone(nodes.clone(), 1));
    let track = project.tracks()[0].id;
    history
        .do_(&mut project, add_suite(track, 1, lone(nodes, 1)))
        .unwrap();
    let second = project.tracks()[0].devices[1].id;
    let grown = plain_def(
        2,
        vec![leaf(1, "test.osc", 1, &[]), leaf(2, "test.amp", 1, &[])],
    );
    let plan = |id| plan_upgrade_to(&project, id, &grown, &registry()).unwrap();
    let (one, two) = (plan(first).command, plan(second).command);
    history.do_(&mut project, one).unwrap();
    let after = project.snapshot();
    let refused = history.do_(&mut project, two);
    assert!(
        matches!(refused, Err(Error::DuplicateId { .. })),
        "{refused:?}"
    );
    assert!(project == after);
    let again = plan_upgrade_to(&project, second, &grown, &registry()).unwrap();
    history.do_(&mut project, again.command).unwrap();
    let amps: Vec<u64> = [first, second]
        .map(|id| suite_of(&project, id).nodes[1].id.0)
        .to_vec();
    assert_eq!((amps, project.next_id()), (vec![6, 7], 8));
}

fn exhausted(project: &Project) -> Project {
    let text = save_to_string(project);
    let key = "\"next_id\":";
    let from = text.find(key).unwrap() + key.len();
    let to = from + text[from..].find([',', '\n']).unwrap();
    let patched = format!("{} {}{}", &text[..from], u64::MAX, &text[to..]);
    let name = format!("purloom-upgrade-exhausted-{}", std::process::id());
    let directory = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("project.purloom");
    std::fs::write(&path, patched).unwrap();
    let opened = open_project(&path).unwrap().project;
    std::fs::remove_dir_all(&directory).unwrap();
    opened
}

#[test]
fn an_exhausted_allocator_refuses_only_a_plan_that_needs_a_fresh_id() {
    let (project, _, top) = project_with(lone(vec![node(1, "test.osc", 1, &[], 1)], 1));
    let project = exhausted(&project);
    assert_eq!(project.next_id(), u64::MAX);
    let same = plain_def(2, vec![leaf(1, "test.osc", 1, &[])]);
    assert_eq!(
        label(&plan_upgrade_to(&project, top, &same, &registry())),
        "ok"
    );
    let grown = plain_def(
        2,
        vec![leaf(1, "test.osc", 1, &[]), leaf(2, "test.amp", 1, &[])],
    );
    let refused = plan_upgrade_to(&project, top, &grown, &registry());
    assert_eq!(refusal(&refused), "IdExhausted");
}
