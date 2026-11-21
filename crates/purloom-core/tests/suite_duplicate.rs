mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;
mod suite_data;

use std::collections::BTreeMap;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;
use suite_data::*;

const RICH: u64 = 3;

fn duplicate(id: u64, track: TrackId, position: usize, with_lanes: bool) -> Command {
    Command::DuplicateDevice {
        id: DeviceId(id),
        track,
        position,
        with_lanes,
    }
}

fn rich() -> Suite {
    let inner = Suite {
        name: "Inner".to_owned(),
        nodes: vec![Device {
            module_version: 4,
            ..leaf(5, "delay", &[("time", 0.25)])
        }],
        node_positions: [(DeviceId(5), NodePosition::new(64.0, 72.5).unwrap())].into(),
        wires: vec![wire(6, end(None, "in"), end(Some(5), "in"), 0.5)],
        ports: vec![port("in", PortDomain::Audio, PortDir::In, 1)],
        exposed: vec![exposed("time", 5, "time")],
        panels: vec![Panel {
            schema: 2,
            ..panel(7, "In", &[("t", "time")], json!({ "a": [1, 2] }))
        }],
        presets: vec![preset(8, "Short", &[("time", 0.125)])],
        origin: None,
    };
    let middle = Suite {
        name: "Middle".to_owned(),
        nodes: vec![
            Device {
                enabled: false,
                module_version: 3,
                ..leaf(3, "osc", &[("tune", 0.5)])
            },
            Device {
                enabled: false,
                module_version: 2,
                ..suite_node(4, inner)
            },
        ],
        wires: vec![wire(9, end(Some(3), "out"), end(Some(4), "in"), 1.0)],
        exposed: vec![exposed("echo", 4, "time")],
        panels: vec![panel(10, "Mid", &[("e", "echo")], json!(null))],
        presets: vec![preset(11, "Wet", &[("echo", 0.75)])],
        origin: Some(SuiteRef {
            kind: kind("purloom.middle"),
            version: 3,
        }),
        ..Suite::default()
    };
    Suite {
        name: "Rich".to_owned(),
        node_positions: [
            (DeviceId(1), NodePosition::new(200.0, -32.0).unwrap()),
            (DeviceId(2), NodePosition::new(406.0, 48.0).unwrap()),
        ]
        .into(),
        nodes: vec![
            Device {
                def: 40,
                ..leaf(1, "gain", &[])
            },
            suite_node(2, middle),
        ],
        wires: vec![wire(12, end(Some(1), "out"), end(Some(2), "in"), 0.25)],
        exposed: vec![exposed("amount", 1, "level"), exposed("echo", 2, "echo")],
        panels: vec![panel(
            13,
            "Top",
            &[("a", "amount")],
            json!({ "x": { "y": [true, null] } }),
        )],
        presets: vec![preset(14, "Init", &[("amount", 0.5), ("echo", 0.25)])],
        origin: Some(SuiteRef {
            kind: kind("purloom.rich"),
            version: 2,
        }),
        ..Suite::default()
    }
}

fn rich_project() -> (Project, History, TrackId) {
    let mut project = Project::new();
    let track = project.add_track("Lead").unwrap();
    let other = project.add_track("Bass").unwrap();
    let mut history = History::new();
    let commands = [
        add_suite(track, 0, rich()),
        add_suite(other, 0, synth()),
        add_leaf(DeviceId(RICH), "user", &[("p", 0.5)]),
    ];
    for command in commands {
        history.do_(&mut project, command).unwrap();
    }
    (project, history, track)
}

fn flags(device: &Device, out: &mut Vec<(bool, u32)>) {
    out.push((device.enabled, device.module_version));
    for node in device.inner.iter().flat_map(|inner| &inner.nodes) {
        flags(node, out);
    }
}

fn unique(project: &Project) {
    let mut all = all_ids(project);
    let count = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), count);
}

#[test]
fn a_rich_suite_is_copied_with_fresh_ids_in_preorder_and_everything_else_equal() {
    let (mut project, mut history, track) = rich_project();
    let source = project.device(DeviceId(RICH)).unwrap().clone();
    assert_eq!(project.next_id(), 29);
    let mut varied = Vec::new();
    flags(&source, &mut varied);
    let all = [
        (true, 1),
        (true, 1),
        (true, 1),
        (false, 3),
        (false, 2),
        (true, 4),
        (true, 1),
    ];
    assert_eq!(varied, all);
    let deepest = &suite_of(&project, DeviceId(RICH)).nodes[1];
    let panels = &deepest.inner.as_deref().unwrap().nodes[1]
        .inner
        .as_deref()
        .unwrap()
        .panels;
    assert_eq!(panels[0].schema, 2);
    let before = project.snapshot();
    let (expected, created) = expected_copy(&source, project.next_id());
    let done = history
        .do_changes(&mut project, duplicate(RICH, track, 1, false))
        .unwrap();
    assert_eq!(project.tracks()[0].devices[1], expected);
    assert_eq!(project.tracks()[0].devices[0], source);
    assert_eq!(project.next_id(), before.next_id() + created.len() as u64);
    assert_eq!(done.tracks, [track].into());
    assert_eq!(done.created, created);
    unique(&project);
    assert_index(&project);
    validate_project(&project).unwrap();
    let after = project.snapshot();
    let undone = history.undo_changes(&mut project).unwrap().unwrap();
    assert_eq!(undone.tracks, [track].into());
    assert!(undone.created.is_empty() && !undone.global);
    assert!(same_modulo_next_id(&project, &before));
    assert_eq!(project.next_id(), after.next_id());
    assert_index(&project);
    let redone = history.redo_changes(&mut project).unwrap().unwrap();
    assert_eq!(redone.created, created);
    assert!(project == after);
    assert_index(&project);
}

#[test]
fn the_copy_is_independent_of_the_source() {
    let (mut project, mut history, track) = rich_project();
    history
        .do_(&mut project, duplicate(RICH, track, 0, false))
        .unwrap();
    let copy = project.tracks()[0].devices[0].clone();
    let source = project.tracks()[0].devices[1].clone();
    let copy_leaf = copy.inner.as_deref().unwrap().nodes[0].id;
    let tune = Command::SetDeviceParam {
        id: copy_leaf,
        key: key("level"),
        value: 0.875,
    };
    history.do_(&mut project, tune).unwrap();
    let position = NodePosition::new(330.0, 64.0).unwrap();
    history
        .do_(
            &mut project,
            Command::SetNodePosition {
                owner: copy.id,
                node: copy_leaf,
                position: Some(position),
            },
        )
        .unwrap();
    assert_eq!(project.tracks()[0].devices[1], source);
    assert_eq!(
        project.node_position(copy.id, copy_leaf).unwrap(),
        Some(position)
    );
    assert_eq!(
        project.device(copy_leaf).unwrap().params[&key("level")],
        0.875
    );
}

#[test]
fn a_leaf_is_copied_with_its_params_flag_and_version_and_a_copy_can_be_copied() {
    let (mut project, mut history, track) = rich_project();
    let add = Command::AddDevice {
        track,
        position: 1,
        kind: kind("gain"),
        module_version: 3,
        enabled: false,
        params: [(key("level"), 0.5)].into(),
    };
    history.do_(&mut project, add).unwrap();
    let source = project.tracks()[0].devices[1].clone();
    let next = project.next_id();
    history
        .do_(&mut project, duplicate(source.id.0, track, 2, true))
        .unwrap();
    let copy = project.tracks()[0].devices[2].clone();
    assert_eq!(
        copy,
        Device {
            id: DeviceId(next),
            ..source
        }
    );
    assert_eq!(project.next_id(), next + 1);
    history
        .do_(&mut project, duplicate(next, track, 0, false))
        .unwrap();
    assert_eq!(
        project.tracks()[0].devices[0],
        Device {
            id: DeviceId(next + 1),
            ..copy
        }
    );
    unique(&project);
    assert_index(&project);
}

#[test]
fn positions_and_tracks_are_honoured_and_bad_ones_change_nothing() {
    let (mut project, mut history, track) = rich_project();
    let bass = project.tracks()[1].id;
    for (target, position, at) in [(bass, 0, 0), (bass, 1, 1), (track, 0, 0), (track, 1, 1)] {
        let count = project
            .tracks()
            .iter()
            .find(|t| t.id == target)
            .unwrap()
            .devices
            .len();
        assert!(position <= count);
        let copy = DeviceId(project.next_id());
        history
            .do_(&mut project, duplicate(RICH, target, position, false))
            .unwrap();
        let devices = &project
            .tracks()
            .iter()
            .find(|t| t.id == target)
            .unwrap()
            .devices;
        assert_eq!(devices.len(), count + 1);
        assert_eq!(devices[at].kind, kind(SUITE_KIND));
        assert_eq!(devices[at].id, copy);
    }
    let nested = project
        .device(DeviceId(RICH))
        .unwrap()
        .inner
        .as_deref()
        .unwrap()
        .nodes[1]
        .id
        .0;
    let before = project.snapshot();
    let entries = history.undo_len();
    let cases = [
        (
            "past the end",
            duplicate(RICH, track, 99, false),
            "InvariantViolation(DevicePosition)",
        ),
        (
            "missing track",
            duplicate(RICH, TrackId(99), 0, false),
            "MissingTrack(TrackId(99))",
        ),
        (
            "missing device",
            duplicate(99, track, 0, false),
            "MissingDevice(DeviceId(99))",
        ),
        (
            "a nested node",
            duplicate(nested, track, 0, false),
            "MissingDevice(DeviceId(5))",
        ),
        (
            "a wire id",
            duplicate(9, track, 0, false),
            "MissingDevice(DeviceId(9))",
        ),
    ];
    for (name, command, expected) in cases {
        let error = history.do_(&mut project, command).unwrap_err();
        assert_eq!(format!("{error:?}"), expected, "{name}");
        assert!(project == before, "{name}");
        assert_eq!(history.undo_len(), entries, "{name}");
    }
    assert_index(&project);
}

#[test]
fn lanes_are_accepted_but_a_project_without_lanes_gets_the_same_copy() {
    let run = |with_lanes| {
        let (mut project, mut history, track) = rich_project();
        let done = history
            .do_changes(&mut project, duplicate(RICH, track, 1, with_lanes))
            .unwrap();
        (project, done)
    };
    let (plain, plain_changes) = run(false);
    let (lanes, lane_changes) = run(true);
    assert!(plain == lanes);
    assert_eq!(plain_changes, lane_changes);
}

fn crowded_track(devices: usize) -> (Project, History, TrackId) {
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    for position in 0..devices {
        let add = Command::AddDevice {
            track,
            position,
            kind: kind("gain"),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
        };
        history.do_(&mut project, add).unwrap();
    }
    (project, history, track)
}

#[test]
fn the_device_count_limit_refuses_the_257th_and_takes_the_256th() {
    let (mut project, mut history, track) = crowded_track(255);
    let first = project.tracks()[0].devices[0].id.0;
    history
        .do_(&mut project, duplicate(first, track, 0, false))
        .unwrap();
    let before = project.snapshot();
    let error = history
        .do_(&mut project, duplicate(first, track, 0, false))
        .unwrap_err();
    assert!(matches!(
        error,
        Error::InvariantViolation(InvariantViolation::DeviceCount)
    ));
    assert!(project == before);
}

#[test]
fn the_project_node_limit_is_exact() {
    let block = |id: u64| suite_node(id, flat(&(id + 1..=id + 128).collect::<Vec<_>>()));
    let two_blocks = Suite {
        nodes: vec![block(1), block(130)],
        ..Suite::default()
    };
    let wide = |count: u64| flat(&(1..=count).collect::<Vec<_>>());
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    let mut add = |project: &mut Project, suite: Suite| {
        history.do_(project, add_suite(track, 0, suite)).unwrap();
        project.tracks()[0].devices[0].id.0
    };
    let blocks = add(&mut project, two_blocks);
    let one = add(&mut project, wide(1));
    let nested = 258 + 1;
    let full_devices = (8191 - nested) / 128;
    for _ in 0..full_devices {
        add(&mut project, wide(128));
    }
    add(&mut project, wide(8191 - nested - full_devices * 128));
    validate_project(&project).unwrap();
    let copy = |id: u64, project: &mut Project| {
        let mut history = History::new();
        history.do_(project, duplicate(id, track, 0, false))
    };
    let before = project.snapshot();
    let error = copy(blocks, &mut project).unwrap_err();
    assert!(matches!(error, Error::LimitExceeded("nodes per project")));
    assert!(project == before);
    assert_index(&project);
    copy(one, &mut project).unwrap();
    let full = project.snapshot();
    let error = copy(one, &mut project).unwrap_err();
    assert!(matches!(error, Error::LimitExceeded("nodes per project")));
    assert!(project == full);
    assert_index(&project);
}

#[test]
fn a_device_with_the_full_leaf_budget_is_copied() {
    let block = |id: u64| suite_node(id, flat(&(id + 1..=id + 128).collect::<Vec<_>>()));
    let init = Suite {
        nodes: vec![block(1), block(130)],
        ..Suite::default()
    };
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, init))
        .unwrap();
    let source = project.tracks()[0].devices[0].clone();
    let (expected, _) = expected_copy(&source, project.next_id());
    history
        .do_(&mut project, duplicate(source.id.0, track, 1, false))
        .unwrap();
    assert_eq!(project.tracks()[0].devices[1], expected);
    validate_project(&project).unwrap();
}

#[test]
fn running_out_of_ids_midway_leaves_the_project_and_the_next_id_untouched() {
    let (project, _, track) = rich_project();
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["next_id"] = json!(u64::MAX - 4);
    let mut project = open_from_string(&value.to_string()).unwrap();
    let before = project.snapshot();
    let mut history = History::new();
    let error = history
        .do_(&mut project, duplicate(RICH, track, 0, false))
        .unwrap_err();
    assert!(matches!(error, Error::IdExhausted));
    assert!(project == before);
    assert_eq!(project.next_id(), u64::MAX - 4);
}

#[test]
#[rustfmt::skip]
fn duplicates_inside_a_batch_and_a_group_are_one_undo_step_and_a_failure_rolls_back_all() {
    let (mut project, mut history, track) = rich_project();
    let before = project.snapshot();
    let entries = history.undo_len();
    let batch = Command::Batch(vec![duplicate(RICH, track, 0, false), duplicate(RICH, track, 0, true)]);
    history.do_(&mut project, batch).unwrap();
    assert_eq!(project.tracks()[0].devices.len(), 3);
    assert_eq!(history.undo_len(), entries + 1);
    unique(&project);
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &before));
    let failing = Command::Batch(vec![duplicate(RICH, track, 0, false), duplicate(RICH, track, 9, false)]);
    let fresh = project.snapshot();
    assert!(history.do_(&mut project, failing).is_err());
    assert!(project == fresh);
    history.begin_group().unwrap();
    history.do_(&mut project, duplicate(RICH, track, 0, false)).unwrap();
    history.do_(&mut project, duplicate(RICH, track, 0, false)).unwrap();
    history.end_group().unwrap();
    let after = project.snapshot();
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &before));
    history.redo(&mut project).unwrap();
    assert!(project == after);
    assert_index(&project);
}

#[test]
fn undo_and_redo_of_a_copy_onto_another_track_report_the_destination_track_only() {
    let (mut project, mut history, track) = rich_project();
    let bass = project.tracks()[1].id;
    assert_ne!(bass, track);
    let done = history
        .do_changes(&mut project, duplicate(RICH, bass, 0, false))
        .unwrap();
    assert_eq!(done.tracks, [bass].into());
    let undone = history.undo_changes(&mut project).unwrap().unwrap();
    assert_eq!(undone.tracks, [bass].into());
    assert!(undone.created.is_empty() && !undone.global);
    let redone = history.redo_changes(&mut project).unwrap().unwrap();
    assert_eq!(redone.tracks, [bass].into());
    assert_eq!(created_ids(redone.created), created_ids(done.created));
}
