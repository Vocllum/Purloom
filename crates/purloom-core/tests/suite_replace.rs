mod suite_common;
mod suite_data;

use purloom_core::*;
use serde_json::json;
use suite_common::*;
use suite_data::*;

fn upgraded() -> Suite {
    Suite {
        name: "Synth 2".to_owned(),
        nodes: vec![
            Device {
                def: 1,
                ..leaf(3, "osc", &[("tune", 0.5)])
            },
            Device {
                def: 2,
                ..leaf(12, "svf", &[("cutoff", 0.5)])
            },
            Device {
                def: 3,
                ..leaf(5, "vca", &[("gain", 0.75)])
            },
        ],
        wires: vec![
            wire(6, end(Some(3), "out"), end(Some(12), "in"), 1.0),
            wire(7, end(Some(12), "out"), end(Some(5), "in"), 1.0),
            wire(8, end(Some(5), "out"), end(None, "audio_out"), 1.0),
            wire(13, end(None, "notes"), end(Some(3), "notes"), 0.25),
        ],
        ports: synth().ports,
        exposed: vec![exposed("cutoff", 12, "cutoff"), exposed("level", 5, "gain")],
        panels: vec![
            panel(
                10,
                "Main",
                &[("knob1", "cutoff")],
                json!({ "layout": [[1]] }),
            ),
            panel(14, "Extra", &[], json!(null)),
        ],
        presets: vec![
            preset(11, "Init", &[("cutoff", 0.5)]),
            preset(15, "Bright", &[("cutoff", 0.875)]),
        ],
        origin: Some(SuiteRef {
            kind: kind("purloom.basic-synth"),
            version: 2,
        }),
        ..Suite::default()
    }
}

#[test]
fn a_leaf_changes_kind_version_and_params_and_keeps_its_place_and_flag() {
    let mut project = Project::new();
    let track = project.add_track("A").unwrap();
    let mut history = History::new();
    for position in 0..3 {
        let command = Command::AddDevice {
            track,
            position,
            kind: kind("gain"),
            module_version: 1,
            enabled: true,
            params: [(key("level"), 0.5)].into(),
        };
        history.do_(&mut project, command).unwrap();
    }
    let middle = project.tracks()[0].devices[1].id;
    let off = Command::SetDeviceEnabled {
        id: middle,
        enabled: false,
    };
    history.do_(&mut project, off).unwrap();
    let before = project.snapshot();
    let command = replace(
        middle.0,
        "compressor",
        3,
        &[("ratio", 0.25), ("mix", 1.0)],
        None,
    );
    let done = history.do_changes(&mut project, command).unwrap();
    let devices = &project.tracks()[0].devices;
    let expected = Device {
        id: middle,
        kind: kind("compressor"),
        module_version: 3,
        enabled: false,
        assets: Default::default(),
        params: [(key("mix"), 1.0), (key("ratio"), 0.25)].into(),
        def: 0,
        inner: None,
    };
    assert_eq!(devices[1], expected);
    assert_eq!(devices[0], before.tracks()[0].devices[0]);
    assert_eq!(devices[2], before.tracks()[0].devices[2]);
    assert_eq!(project.next_id(), before.next_id());
    assert_eq!(done.tracks, [track].into());
    assert!(done.created.is_empty() && done.params.is_empty() && !done.global);
    history.undo(&mut project).unwrap();
    assert!(project == before);
    history.redo(&mut project).unwrap();
    assert_eq!(project.tracks()[0].devices[1], expected);
    assert_index(&project);
}

#[test]
fn a_suite_keeps_some_ids_adds_fresh_ones_and_drops_the_rest() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let done = history
        .do_changes(&mut project, replace_suite(2, upgraded()))
        .unwrap();
    let expected = Device {
        module_version: 2,
        ..suite_node(2, upgraded())
    };
    assert_eq!(project.device(TOP), Some(&expected));
    assert_eq!(project.next_id(), 16);
    assert_eq!(created_ids(done.created.clone()), [12, 13, 14, 15]);
    assert_eq!(done.tracks, [TRACK].into());
    assert_index(&project);
    validate_project(&project).unwrap();
    let after = project.snapshot();
    let undone = history.undo_changes(&mut project).unwrap().unwrap();
    assert_eq!(undone.tracks, [TRACK].into());
    assert!(undone.created.is_empty() && !undone.global && !undone.presentation);
    assert!(same_modulo_next_id(&project, &before));
    assert_eq!(project.next_id(), 16);
    assert_index(&project);
    let redone = history.redo_changes(&mut project).unwrap().unwrap();
    assert_eq!(redone.tracks, [TRACK].into());
    assert_eq!(created_ids(redone.created), [12, 13, 14, 15]);
    assert!(project == after);
    assert_index(&project);
}

#[test]
fn redo_repeats_ids_that_a_new_command_would_be_refused() {
    let (mut project, mut history, _, _) = project_with_synth();
    history
        .do_(&mut project, replace_suite(2, upgraded()))
        .unwrap();
    history.undo(&mut project).unwrap();
    let again = history.do_(&mut project, replace_suite(2, upgraded()));
    assert!(matches!(
        again,
        Err(Error::IdNotFresh {
            id: 12,
            next_id: 16
        })
    ));
    assert_eq!(history.redo_len(), 1);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(suite_of(&project, TOP), &upgraded());
    assert_eq!(project.next_id(), 16);
}

fn crowded() -> (Project, History) {
    let (mut project, mut history, track, _) = project_with_synth();
    let second = add_suite(track, 1, synth());
    history.do_(&mut project, second).unwrap();
    history
        .do_(&mut project, add_leaf(TOP, "osc", &[]))
        .unwrap();
    let removal = Command::RemoveNode { id: DeviceId(22) };
    history.do_(&mut project, removal).unwrap();
    assert_eq!(project.next_id(), 23);
    (project, history)
}

#[test]
#[rustfmt::skip]
fn refused_replacements_change_nothing_and_name_the_failure() {
    let with_wire = Suite {
        wires: vec![wire(1, end(Some(23), "out"), end(None, "audio_out"), 1.0)],
        ports: vec![port("audio_out", PortDomain::Audio, PortDir::Out, 1)],
        ..flat(&[23])
    };
    let with_panel = |blob| Suite {
        panels: vec![panel(24, "p", &[], blob)],
        ..flat(&[23])
    };
    let twin_wire = Suite {
        wires: vec![wire(23, end(Some(23), "out"), end(Some(24), "in"), 1.0)],
        ..flat(&[23, 24])
    };
    let many: Vec<u64> = (23..152).collect();
    let cases = [
        ("another instance's node", replace_suite(2, flat(&[13])), "DuplicateId { id: 13 }"),
        ("another instance's id", replace_suite(2, flat(&[12])), "DuplicateId { id: 12 }"),
        ("a track id as a wire id", replace_suite(2, with_wire), "DuplicateId { id: 1 }"),
        ("its own id", replace_suite(2, flat(&[2])), "DuplicateId { id: 2 }"),
        ("a recycled id", replace_suite(2, flat(&[22])), "IdNotFresh { id: 22, next_id: 23 }"),
        ("a repeated node id", replace_suite(2, flat(&[23, 23])), "DuplicateId { id: 23 }"),
        ("a node and a wire id", replace_suite(2, twin_wire), "DuplicateId { id: 23 }"),
        ("a gap past the new ids", replace_suite(2, flat(&[23, 25])), "LimitExceeded(\"replacement id span\")"),
        ("nesting five", replace_suite(2, chain(5, 23)), "LimitExceeded(\"suite nesting\")"),
        ("129 nodes", replace_suite(2, flat(&many)), "LimitExceeded(\"suite nodes\")"),
        ("suite kind without inner", replace(2, SUITE_KIND, 1, &[], None), "InvariantViolation(SuiteDevice)"),
        ("leaf kind with inner", replace(2, "osc", 1, &[], Some(Suite::default())), "InvariantViolation(SuiteDevice)"),
        ("suite with params", replace(2, SUITE_KIND, 1, &[("x", 0.5)], Some(Suite::default())), "InvariantViolation(SuiteDevice)"),
        ("a param over one", replace(2, "osc", 1, &[("p", 1.5)], None), "InvariantViolation(ParamValue)"),
        ("a NaN param", replace(2, "osc", 1, &[("p", f64::NAN)], None), "InvariantViolation(ParamValue)"),
        ("an unknown id", replace(99, "osc", 1, &[], None), "MissingDevice(DeviceId(99))"),
        ("a wire id", replace(6, "osc", 1, &[], None), "MissingDevice(DeviceId(6))"),
        ("a track id", replace(1, "osc", 1, &[], None), "MissingDevice(DeviceId(1))"),
        ("a deep blob", replace_suite(2, with_panel(blob_of_depth(33))), "LimitExceeded(\"panel blob depth\")"),
        ("a big blob", replace_suite(2, with_panel(json!("a".repeat(262_144)))), "LimitExceeded(\"panel blob bytes\")"),
    ];
    for (name, command, expected) in cases {
        let (mut project, _) = crowded();
        let before = project.snapshot();
        let mut history = History::new();
        let error = history.do_(&mut project, command).unwrap_err();
        assert_eq!(format!("{error:?}"), expected, "{name}");
        assert!(project == before, "{name}");
        assert_eq!(history.undo_len(), 0, "{name}");
        assert_index(&project);
        validate_project(&project).unwrap();
    }
}

#[test]
fn limits_are_inclusive_for_nodes_and_blobs() {
    let accepted = [
        replace_suite(2, flat(&(23..151).collect::<Vec<_>>())),
        replace_suite(
            2,
            Suite {
                panels: vec![panel(24, "p", &[], blob_of_depth(32))],
                ..flat(&[23])
            },
        ),
    ];
    for command in accepted {
        let (mut project, mut history) = crowded();
        history.do_(&mut project, command).unwrap();
        validate_project(&project).unwrap();
        assert_index(&project);
    }
}

#[test]
fn an_id_the_old_instance_owns_may_change_its_role() {
    let (mut project, mut history, _, _) = project_with_synth();
    let swapped = Suite {
        nodes: vec![leaf(9, "osc", &[])],
        ..Suite::default()
    };
    history
        .do_(&mut project, replace_suite(2, swapped.clone()))
        .unwrap();
    assert_eq!(suite_of(&project, TOP), &swapped);
    assert_eq!(project.next_id(), 12);
    assert_index(&project);
    history.undo(&mut project).unwrap();
    assert_eq!(suite_of(&project, TOP), &synth_instantiated());
}

fn synth_instantiated() -> Suite {
    let (project, _, _, _) = project_with_synth();
    suite_of(&project, TOP).clone()
}

#[test]
fn a_replacement_that_drops_targets_leaves_wires_and_reports_exposed_bindings_and_preset_values() {
    let mut project = graph_project();
    let mut history = History::new();
    assert!(project.dangling().is_empty());
    let fresh = project.next_id();
    let wires = suite_of(&project, TOP).wires.clone();
    let bank = Suite {
        name: "Bank 2".to_owned(),
        nodes: vec![leaf(fresh, "svf", &[])],
        exposed: vec![exposed("freq", fresh, "freq")],
        ..Suite::default()
    };
    history.do_(&mut project, replace_suite(4, bank)).unwrap();
    let lost = vec![
        Dangling {
            owner: TOP,
            item: DanglingItem::Exposed(key("cutoff")),
        },
        Dangling {
            owner: TOP,
            item: DanglingItem::Binding {
                panel: PanelId(13),
                control: "knob1".to_owned(),
            },
        },
        Dangling {
            owner: TOP,
            item: DanglingItem::PresetValue {
                preset: PresetId(14),
                key: key("cutoff"),
            },
        },
    ];
    assert_eq!(project.dangling(), lost);
    let voice = suite_of(&project, TOP);
    assert_eq!(voice.wires, wires);
    assert_eq!(voice.exposed.len(), 2);
    assert_eq!(voice.panels[0].bindings.len(), 2);
    assert_eq!(voice.presets[0].values.len(), 2);
    history.undo(&mut project).unwrap();
    assert!(project.dangling().is_empty());
    history.redo(&mut project).unwrap();
    assert_eq!(project.dangling(), lost);
}

#[test]
fn a_nested_node_keeps_its_def_flag_position_and_wires() {
    let (mut project, mut history, _, _) = project_with_synth();
    let off = Command::SetDeviceEnabled {
        id: DeviceId(4),
        enabled: false,
    };
    history.do_(&mut project, off).unwrap();
    let before = project.snapshot();
    let command = replace(4, "svf", 7, &[("cutoff", 0.25)], None);
    let done = history.do_changes(&mut project, command).unwrap();
    let node = &suite_of(&project, TOP).nodes[1];
    let expected = Device {
        id: DeviceId(4),
        kind: kind("svf"),
        module_version: 7,
        enabled: false,
        assets: Default::default(),
        params: [(key("cutoff"), 0.25)].into(),
        def: 2,
        inner: None,
    };
    assert_eq!(node, &expected);
    assert_eq!(suite_of(&project, TOP).wires, suite_of(&before, TOP).wires);
    assert_eq!(done.tracks, [TRACK].into());
    assert!(done.created.is_empty() && !done.presentation);
    history.undo(&mut project).unwrap();
    assert!(project == before);
}

#[test]
fn a_leaf_becomes_a_suite_and_a_suite_becomes_a_leaf() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    history
        .do_(&mut project, replace_suite(4, chain(2, 12)))
        .unwrap();
    assert_eq!(project.owner_track(DeviceId(13)), Some(TRACK));
    let tune = Command::SetDeviceParam {
        id: DeviceId(13),
        key: key("p"),
        value: 0.5,
    };
    history.do_(&mut project, tune.clone()).unwrap();
    history
        .do_(&mut project, replace(4, "svf", 1, &[], None))
        .unwrap();
    assert_index(&project);
    assert!(matches!(
        history.do_(&mut project, tune),
        Err(Error::MissingDevice(DeviceId(13)))
    ));
    for _ in 0..3 {
        assert!(history.undo(&mut project).unwrap());
        assert_index(&project);
    }
    assert!(same_modulo_next_id(&project, &before));
    assert_eq!(project.next_id(), 14);
}

#[test]
fn a_batch_with_a_replacement_rolls_back_whole_and_restores_the_next_id() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let tune = |value| Command::SetDeviceParam {
        id: DeviceId(12),
        key: key("cutoff"),
        value,
    };
    let bad = Command::Batch(vec![replace_suite(2, upgraded()), tune(2.0)]);
    assert!(history.do_(&mut project, bad).is_err());
    assert!(project == before);
    assert_index(&project);
    let good = Command::Batch(vec![replace_suite(2, upgraded()), tune(0.25)]);
    let entries = history.undo_len();
    history.do_(&mut project, good).unwrap();
    assert_eq!(history.undo_len(), entries + 1);
    assert_eq!(
        project.device(DeviceId(12)).unwrap().params[&key("cutoff")],
        0.25
    );
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &before));
    assert_eq!(project.next_id(), 16);
}

#[test]
fn fresh_ids_come_in_any_order_and_the_next_id_follows_the_largest_leaving_the_gap_unused() {
    let (mut project, mut history, _, _) = project_with_synth();
    history
        .do_(&mut project, replace_suite(2, flat(&[14, 3, 12])))
        .unwrap();
    assert_eq!(project.next_id(), 15);
    assert_index(&project);
    validate_project(&project).unwrap();
    history.undo(&mut project).unwrap();
    history.redo(&mut project).unwrap();
    assert_eq!(project.next_id(), 15);
    history
        .do_(&mut project, add_leaf(TOP, "osc", &[]))
        .unwrap();
    assert_eq!(
        suite_of(&project, TOP).nodes.last().unwrap().id,
        DeviceId(15)
    );
    assert_index(&project);
}

#[test]
fn a_replacement_that_changes_nothing_gives_an_empty_change_set_and_is_still_one_step() {
    let (mut project, mut history, _, _) = project_with_synth();
    let same = suite_of(&project, TOP).clone();
    let before = project.snapshot();
    let entries = history.undo_len();
    let done = history
        .do_changes(&mut project, replace(2, SUITE_KIND, 1, &[], Some(same)))
        .unwrap();
    assert!(done.is_empty());
    assert!(project == before);
    assert_eq!(history.undo_len(), entries + 1);
}

#[test]
fn the_history_byte_budget_counts_the_instances_of_a_replacement() {
    let (mut project, _, _, _) = project_with_synth();
    let mut history = History::with_byte_budget(100, 100_000);
    let off = Command::SetDeviceEnabled {
        id: DeviceId(3),
        enabled: false,
    };
    history.do_(&mut project, off).unwrap();
    let big = Suite {
        panels: vec![panel(12, "p", &[], json!("a".repeat(200_000)))],
        ..Suite::default()
    };
    history.do_(&mut project, replace_suite(2, big)).unwrap();
    assert_eq!(history.undo_len(), 1);
    assert!(history.approx_bytes() >= 200_000);
}

#[test]
fn a_negative_zero_param_is_stored_as_positive_zero_and_undone_exactly() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let command = replace(4, "svf", 1, &[("cutoff", -0.0)], None);
    history.do_(&mut project, command).unwrap();
    let stored = project.device(DeviceId(4)).unwrap().params[&key("cutoff")];
    assert_eq!(stored.to_bits(), 0.0_f64.to_bits());
    validate_project(&project).unwrap();
    history.undo(&mut project).unwrap();
    assert!(project == before);
}
