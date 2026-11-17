mod upgrade_common;

use std::collections::BTreeMap;
use std::error::Error as _;

use purloom_core::*;
use purloom_engine::{plan_upgrade, plan_upgrade_report, Dropped, Planned, UpgradeError};
use upgrade_common::*;

const FILTER: &str = "test.filter";

fn upgraded(planned: &Planned) -> (u32, BTreeMap<String, f64>) {
    let Command::ReplaceInstance {
        module_version,
        params,
        inner: None,
        ..
    } = &planned.command
    else {
        panic!("not a leaf replacement: {:?}", planned.command);
    };
    let params = params
        .iter()
        .map(|(key, value)| (key.as_str().to_owned(), *value));
    (*module_version, params.collect())
}

#[test]
fn a_leaf_is_renamed_dropped_and_keeps_its_actual_hertz_and_seconds_in_one_undo_step() {
    let stored = [
        ("freq", exp_normalized(1000.0, 20.0, 20_000.0)),
        ("res", 0.3),
        ("time", lin_normalized(0.5, 0.0, 2.0)),
        ("legacy", 0.75),
        ("extra", 0.5),
    ];
    let gain = ("purloom.gain", 1, &[("gain_db", 0.5)][..]);
    let (mut project, mut history, ids) =
        on_track(&[gain, (FILTER, 1, &stored), ("purloom.peq", 1, NONE)]);
    let id = ids[1];
    let off = Command::SetDeviceEnabled { id, enabled: false };
    history.do_(&mut project, off).unwrap();
    let before = project.snapshot();
    let planned = plan_upgrade_report(&project, id, &registry()).unwrap();
    assert!(project == before);
    let (version, params) = upgraded(&planned);
    assert_eq!(version, 2);
    let names: Vec<&str> = params.keys().map(String::as_str).collect();
    assert_eq!(names, ["extra", "freq", "resonance", "time"]);
    assert_eq!((params["resonance"], params["extra"]), (0.3, 0.5));
    close(params["freq"], exp_normalized(1000.0, 10.0, 22_050.0));
    assert!((exp_actual(params["freq"], 10.0, 22_050.0) - 1000.0).abs() < 0.01);
    close(params["time"], exp_normalized(0.5, 0.001, 2.0));
    assert!((exp_actual(params["time"], 0.001, 2.0) - 0.5).abs() < 1e-5);
    assert_eq!(planned.dropped, [lost(id, "legacy")]);
    let steps = history.undo_len();
    history.do_(&mut project, planned.command).unwrap();
    let after = project.snapshot();
    let device = &project.tracks()[0].devices[1];
    let state = (device.id, device.enabled, device.module_version);
    assert_eq!(state, (id, false, 2));
    assert_eq!(history.undo_len(), steps + 1);
    assert!(history.undo(&mut project).unwrap());
    assert!(project == before);
    assert!(history.redo(&mut project).unwrap());
    assert!(project == after);
}

#[test]
fn a_changed_range_or_curve_keeps_the_actual_value_and_a_clamp_is_reported_under_the_new_key() {
    let registry = registry();
    let decibels = [-6.0, -12.0, 12.0, 18.0, -24.0].map(|actual| {
        let stored = lin_normalized(actual, -24.0, 24.0);
        let kept = lin_normalized(actual, -12.0, 12.0).clamp(0.0, 1.0);
        let clamped = !(-12.0..=12.0).contains(&actual);
        (FILTER, "gain_db", "gain_db", stored, kept, clamped)
    });
    let exponential = exp_normalized(10_010.0, 20.0, 20_000.0);
    let loud = lin_normalized(18.0, -24.0, 24.0);
    let others = [
        ("test.curve", "p", "p", 0.5, exponential, false),
        ("test.steps", "p", "p", 0.3, 0.5, false),
        ("test.renamed", "loud", "gain", loud, 1.0, true),
    ];
    for (name, from, to, stored, expected, clamped) in decibels.into_iter().chain(others) {
        let (project, _, ids) = on_track(&[(name, 1, &[(from, stored)])]);
        let planned = plan_upgrade_report(&project, ids[0], &registry).unwrap();
        close(upgraded(&planned).1[to], expected);
        let reported = Dropped::Clamped {
            node: ids[0],
            key: key(to),
        };
        let dropped = if clamped { vec![reported] } else { vec![] };
        assert_eq!(planned.dropped, dropped, "{name} {from} {stored}");
    }
}

#[test]
fn migrations_chain_hop_by_hop_unless_a_direct_row_exists() {
    let registry = registry();
    let cases = [
        ("test.chain", 1, "a", "c", 0.05),
        ("test.chain", 2, "b", "c", 0.05),
        ("test.direct", 1, "a", "z", 0.5),
        ("test.direct", 2, "b", "c", 0.05),
    ];
    for (name, version, from, to, value) in cases {
        let (project, _, ids) = on_track(&[(name, version, &[(from, 0.5)])]);
        let planned = plan_upgrade_report(&project, ids[0], &registry).unwrap();
        let (newest, params) = upgraded(&planned);
        assert_eq!(newest, 3);
        assert_eq!(params.keys().map(String::as_str).collect::<Vec<_>>(), [to]);
        close(params[to], value);
        assert!(planned.dropped.is_empty());
    }
}

#[test]
fn the_legacy_table_alone_upgrades_and_the_versions_of_both_tables_are_listed_once() {
    let registry = registry();
    let stored = lin_normalized(-12.0, -60.0, 0.0);
    let (project, _, ids) = on_track(&[("test.old", 1, &[("level", stored)])]);
    let (version, params) = upgraded(&plan_upgrade_report(&project, ids[0], &registry).unwrap());
    assert_eq!(version, 2);
    close(params["level"], lin_normalized(-12.0, -30.0, 0.0));
    assert_eq!(registry.registered_versions("test.mixed"), [1, 2]);
    assert_eq!(registry.registered_versions("test.chain"), [1, 2, 3]);
    assert!(registry.registered_versions("absent").is_empty());
}

#[test]
fn nothing_to_upgrade_is_no_migration_an_unknown_pair_unknown_kind_and_a_missing_id_core() {
    let registry = registry();
    let cases = [
        ("purloom.gain", 1, "no migration"),
        (FILTER, 2, "no migration"),
        ("test.gap", 1, "no migration"),
        ("test.mixed", 1, "no migration"),
        ("absent", 1, "unknown kind"),
        (FILTER, 9, "unknown kind"),
        (FILTER, 0, "unknown kind"),
    ];
    let devices: Vec<Spec<'_>> = cases
        .iter()
        .map(|(name, version, _)| (*name, *version, NONE))
        .collect();
    let (project, _, ids) = on_track(&devices);
    for (id, (name, version, expected)) in ids.iter().zip(cases) {
        let verdict = label(&plan_upgrade(&project, *id, &registry));
        assert_eq!(verdict, expected, "{name}@{version}");
    }
    let missing = plan_upgrade(&project, DeviceId(999), &registry);
    assert_eq!(refusal(&missing), "MissingDevice(DeviceId(999))");
}

#[test]
fn a_nested_leaf_upgrade_rewrites_the_wire_ends_and_exposed_targets_of_the_suite_that_holds_it() {
    let held = Suite {
        nodes: vec![
            leaf(1, "test.osc", 1, &[("tune", 0.5)]),
            leaf(2, FILTER, 1, &[("res", 0.3), ("legacy", 0.5)]),
        ],
        wires: vec![
            wire(3, end(None, "in"), end(Some(2), "audio_in"), 1.0),
            wire(4, end(Some(1), "out"), end(Some(2), "legacy"), 0.5),
            wire(5, end(Some(2), "out"), end(None, "out"), 1.0),
        ],
        ports: vec![
            port("in", PortDomain::Audio, PortDir::In, 2),
            port("out", PortDomain::Audio, PortDir::Out, 2),
        ],
        exposed: vec![
            exposed("damp", 2, "res"),
            exposed("leg", 2, "legacy"),
            exposed("pitch", 1, "tune"),
        ],
        presets: vec![preset(6, "Init", &[("damp", 0.3), ("leg", 0.5)])],
        ..Suite::default()
    };
    let wrapped = Suite {
        nodes: vec![suite_node(7, 0, held.clone())],
        ..Suite::default()
    };
    for (depth, outer) in [(0, held), (1, wrapped)] {
        let (mut project, mut history, top) = project_with(outer);
        let before = project.snapshot();
        let holder = match depth {
            0 => top,
            _ => suite_of(&before, top).nodes[0].id,
        };
        let held = suite_of(&before, holder);
        let (osc, filter) = (held.nodes[0].id.0, held.nodes[1].id.0);
        let wires: Vec<u64> = held.wires.iter().map(|wire| wire.id.0).collect();
        let planned = plan_upgrade_report(&project, DeviceId(filter), &registry()).unwrap();
        let dropped = [
            lost(DeviceId(filter), "legacy"),
            Dropped::Wire(WireId(wires[1])),
            Dropped::Exposed(key("leg")),
        ];
        assert_eq!(planned.dropped, dropped, "depth {depth}");
        history.do_(&mut project, planned.command).unwrap();
        let moved = Suite {
            nodes: vec![
                node(osc, "test.osc", 1, &[("tune", 0.5)], held.nodes[0].def),
                node(filter, FILTER, 2, &[("resonance", 0.3)], held.nodes[1].def),
            ],
            wires: vec![
                wire(wires[0], end(None, "in"), end(Some(filter), "in"), 1.0),
                wire(wires[2], end(Some(filter), "out"), end(None, "out"), 1.0),
            ],
            exposed: vec![
                exposed("damp", filter, "resonance"),
                exposed("pitch", osc, "tune"),
            ],
            ..held.clone()
        };
        assert_eq!(*suite_of(&project, holder), moved, "depth {depth}");
        let items: Vec<DanglingItem> = project.dangling().into_iter().map(|d| d.item).collect();
        let value = DanglingItem::PresetValue {
            preset: held.presets[0].id,
            key: key("leg"),
        };
        assert_eq!(items, [value], "depth {depth}");
        assert!(history.undo(&mut project).unwrap());
        assert!(project == before, "depth {depth}");
    }
}

#[test]
fn the_renames_of_every_hop_apply_in_turn_to_the_exposed_target_of_a_nested_leaf() {
    let inside = Suite {
        nodes: vec![leaf(1, "test.chain", 1, &[("a", 0.5)])],
        exposed: vec![exposed("p", 1, "a")],
        ..Suite::default()
    };
    let (mut project, mut history, top) = project_with(inside);
    let chain = suite_of(&project, top).nodes[0].id;
    let planned = plan_upgrade_report(&project, chain, &registry()).unwrap();
    assert!(planned.dropped.is_empty());
    history.do_(&mut project, planned.command).unwrap();
    let resolved = project.resolve(&addr(top.0, "p"));
    assert_eq!(resolved, Some(addr(chain.0, "c")));
}

#[test]
fn the_error_has_fixed_texts_a_source_and_converts_from_a_core_error() {
    let fixed = [
        UpgradeError::NotASuite,
        UpgradeError::UnknownKind,
        UpgradeError::NoMigration,
    ];
    let texts: std::collections::BTreeSet<String> = fixed.iter().map(ToString::to_string).collect();
    assert_eq!(texts.len(), 3);
    assert!(fixed.iter().all(|error| error.source().is_none()));
    let core = UpgradeError::from(Error::MissingDevice(DeviceId(7)));
    assert!(core.to_string().contains("missing device: 7"));
    assert!(core.source().is_some());
}
