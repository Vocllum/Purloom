mod suite_common;

use std::collections::BTreeSet;

use purloom_core::*;
use serde_json::json;
use suite_common::*;

fn expected_synth() -> Suite {
    Suite {
        name: "Synth".to_owned(),
        nodes: vec![
            with_def(leaf(3, "osc", &[("tune", 0.5)]), 1),
            with_def(leaf(4, "lowpass", &[("cutoff", 0.5), ("res", 0.125)]), 2),
            with_def(leaf(5, "vca", &[("gain", 0.75)]), 3),
        ],
        wires: vec![
            wire(6, end(Some(3), "out"), end(Some(4), "in"), 1.0),
            wire(7, end(Some(4), "out"), end(Some(5), "in"), 1.0),
            wire(8, end(Some(5), "out"), end(None, "audio_out"), 1.0),
            wire(9, end(None, "notes"), end(Some(3), "notes"), 0.5),
        ],
        ports: synth().ports,
        exposed: vec![exposed("cutoff", 4, "cutoff"), exposed("level", 5, "gain")],
        panels: vec![panel(
            10,
            "Main",
            &[("knob1", "cutoff"), ("knob2", "level")],
            json!({ "layout": [[1, 2], [3]] }),
        )],
        presets: vec![preset(11, "Init", &[("cutoff", 0.25), ("level", 0.5)])],
        origin: synth().origin,
        ..Suite::default()
    }
}

#[test]
fn a_suite_device_gets_every_id_from_the_one_allocator_in_preorder() {
    let mut project = Project::new();
    let track = project.add_track("Lead").unwrap();
    let mut history = History::new();
    let changes = history
        .do_changes(&mut project, add_suite(track, 0, synth()))
        .unwrap();

    assert_eq!(changes.created, (2..=11).collect::<Vec<u64>>());
    assert_eq!(changes.tracks, BTreeSet::from([track]));
    assert_eq!(project.next_id(), 12);
    let device = project.device(DeviceId(2)).unwrap();
    assert_eq!(device.kind.as_str(), SUITE_KIND);
    assert!(device.enabled && device.params.is_empty() && device.def == 0);
    assert_eq!(suite_of(&project, DeviceId(2)), &expected_synth());
    validate_project(&project).unwrap();
}

#[test]
fn device_and_owner_track_find_nested_nodes_and_follow_the_top_device() {
    let (mut project, mut history, track, top) = project_with_synth();
    assert_eq!(top, DeviceId(2));
    for id in [2, 3, 4, 5] {
        assert_eq!(project.device(DeviceId(id)).unwrap().id, DeviceId(id));
        assert_eq!(project.owner_track(DeviceId(id)), Some(track));
    }
    assert_eq!(
        project.device(DeviceId(4)).unwrap().kind.as_str(),
        "lowpass"
    );
    for id in [1, 6, 10, 11, 99, u64::MAX] {
        assert!(project.device(DeviceId(id)).is_none(), "{id}");
        assert_eq!(project.owner_track(DeviceId(id)), None, "{id}");
    }

    let other = project.add_track("Bass").unwrap();
    let command = Command::MoveDevice {
        id: top,
        track: other,
        position: 0,
    };
    history.do_(&mut project, command).unwrap();
    for id in [2, 3, 4, 5] {
        assert_eq!(project.owner_track(DeviceId(id)), Some(other));
    }
    history.undo(&mut project).unwrap();
    for id in [2, 3, 4, 5] {
        assert_eq!(project.owner_track(DeviceId(id)), Some(track));
    }
    validate_project(&project).unwrap();
}

#[test]
fn removing_and_restoring_a_device_or_a_track_removes_and_restores_the_nested_lookups() {
    let (mut project, mut history, track, top) = project_with_synth();
    history
        .do_(&mut project, Command::RemoveDevice { id: top })
        .unwrap();
    for id in [2, 3, 4, 5] {
        assert!(project.device(DeviceId(id)).is_none());
        assert_eq!(project.owner_track(DeviceId(id)), None);
    }
    validate_project(&project).unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(project.owner_track(DeviceId(4)), Some(track));

    history
        .do_(&mut project, Command::RemoveTrack { id: track })
        .unwrap();
    assert!(project.device(DeviceId(4)).is_none());
    validate_project(&project).unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(
        project.device(DeviceId(4)).unwrap().kind.as_str(),
        "lowpass"
    );
    assert_eq!(project.owner_track(DeviceId(5)), Some(track));
    validate_project(&project).unwrap();
}

#[test]
fn every_id_is_unique_project_wide_below_next_id_and_never_reused() {
    let (mut project, mut history, track, top) = project_with_synth();
    history
        .do_(&mut project, Command::RemoveDevice { id: top })
        .unwrap();
    let changes = history
        .do_changes(&mut project, add_suite(track, 0, synth()))
        .unwrap();
    assert_eq!(changes.created, (12..=21).collect::<Vec<u64>>());
    assert_eq!(project.next_id(), 22);

    let ids = all_ids(&project);
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
    assert!(ids.iter().all(|id| *id < project.next_id()));
    assert_eq!(ids.len(), 11);
}

#[test]
fn a_snapshot_is_an_equal_copy_whose_lookups_do_not_follow_the_original() {
    let (mut project, mut history, _, top) = project_with_synth();
    let snapshot = project.snapshot();
    assert!(snapshot == project);
    history.do_(&mut project, remove_node(4)).unwrap();
    assert!(project.device(DeviceId(4)).is_none());
    assert_eq!(
        snapshot.device(DeviceId(4)).unwrap().kind.as_str(),
        "lowpass"
    );
    assert_eq!(snapshot.owner_track(DeviceId(4)), snapshot.owner_track(top));
    validate_project(&snapshot).unwrap();
}
