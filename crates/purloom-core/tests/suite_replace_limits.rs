mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;
mod suite_data;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;
use suite_data::*;

fn deep(levels: u64, first: u64) -> Suite {
    let mut suite = flat(&[first]);
    for id in first + 1..first + levels {
        suite = Suite {
            nodes: vec![suite_node(id, suite)],
            ..Suite::default()
        };
    }
    suite
}

#[test]
fn fresh_ids_stay_within_as_many_ids_above_next_id_as_the_new_suite_holds() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let first = project.next_id();
    for far in [first + 2, first + 4_096, u64::MAX - 1] {
        let error = history
            .do_(&mut project, replace_suite(2, flat(&[first, far])))
            .unwrap_err();
        assert!(matches!(error, Error::LimitExceeded("replacement id span")));
        assert!(project == before);
        assert_eq!(project.next_id(), first);
    }
    let kept = Suite {
        nodes: vec![
            leaf(3, "osc", &[]),
            leaf(4, "osc", &[]),
            leaf(first + 2, "osc", &[]),
        ],
        ..Suite::default()
    };
    history.do_(&mut project, replace_suite(2, kept)).unwrap();
    assert_eq!(project.next_id(), first + 3);
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "B".to_owned(),
            },
        )
        .unwrap();
}

#[test]
fn a_replacement_nested_far_beyond_the_limit_is_refused_without_recursing_over_it() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let first = project.next_id();
    for levels in [5, 3_000] {
        let command = replace_suite(2, deep(levels, first));
        let error = history.do_(&mut project, command).unwrap_err();
        assert!(matches!(error, Error::LimitExceeded("suite nesting")));
        assert!(project == before);
        assert_eq!(history.undo_len(), 1);
    }
    let top = replace_suite(2, deep(4, first));
    history.do_(&mut project, top).unwrap();
    assert_eq!(project.next_id(), first + 4);
}

#[test]
fn ids_of_clips_and_assets_are_in_use_and_refused() {
    let (mut project, mut history, track, _) = project_with_synth();
    let asset = Command::AddAsset {
        rel_path: "a.wav".to_owned(),
        content_hash: "a".repeat(64),
        channels: 1,
        sample_rate: 48_000,
        frames: 1_000,
    };
    history.do_(&mut project, asset).unwrap();
    let asset = *project.assets().keys().next().unwrap();
    let clip = Command::AddClip {
        track,
        asset,
        start: Tick(0),
        source_offset: 0,
        source_frames: 10,
    };
    history.do_(&mut project, clip).unwrap();
    let clip = *project.clips().keys().next().unwrap();
    let before = project.snapshot();
    for id in [asset.0, clip.0] {
        let error = history
            .do_(&mut project, replace_suite(2, flat(&[id])))
            .unwrap_err();
        assert!(matches!(error, Error::DuplicateId { id: found } if found == id));
        assert!(project == before);
    }
}

#[test]
fn naming_the_last_id_of_an_exhausted_allocator_fails_and_changes_nothing() {
    let (project, _, _, _) = project_with_synth();
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["next_id"] = json!(u64::MAX);
    let mut project = open_from_string(&value.to_string()).unwrap();
    let before = project.snapshot();
    let mut history = History::new();
    let command = replace_suite(2, flat(&[u64::MAX]));
    let error = history.do_(&mut project, command).unwrap_err();
    assert!(matches!(error, Error::IdExhausted));
    assert!(project == before);
}

#[test]
fn a_nested_replacement_counts_the_leaves_of_the_whole_top_device() {
    let block = |first: u64, count: u64| {
        let leaves: Vec<u64> = (first + 1..=first + count).collect();
        suite_node(first, flat(&leaves))
    };
    let init = Suite {
        nodes: vec![block(1, 100), block(102, 100), block(203, 1)],
        ..Suite::default()
    };
    let new_suite = |project: &Project, leaves: u64| {
        let fresh = project.next_id();
        flat(&(fresh..fresh + leaves).collect::<Vec<_>>())
    };
    let mut project = Project::new();
    let track = project.add_track("A").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, init))
        .unwrap();
    let last = suite_of(&project, TOP).nodes[2].id.0;
    let before = project.snapshot();
    let refused = replace_suite(last, new_suite(&project, 57));
    let error = history.do_(&mut project, refused).unwrap_err();
    assert!(matches!(
        error,
        Error::LimitExceeded("leaf nodes per device")
    ));
    assert!(project == before);
    assert_index(&project);
    let taken = replace_suite(last, new_suite(&project, 56));
    history.do_(&mut project, taken).unwrap();
    validate_project(&project).unwrap();
}

#[test]
fn the_project_node_limit_is_exact_for_replacements_and_a_refusal_keeps_the_old_index() {
    let wide = |count: u64| flat(&(1..=count).collect::<Vec<_>>());
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    let mut history = History::new();
    for _ in 0..64 {
        history
            .do_(&mut project, add_suite(track, 0, wide(128)))
            .unwrap();
    }
    let leaf_device = Command::AddDevice {
        track,
        position: 0,
        kind: kind("gain"),
        module_version: 1,
        enabled: true,
        params: Default::default(),
    };
    history.do_(&mut project, leaf_device).unwrap();
    let leaf_id = project.tracks()[0].devices[0].id.0;
    let wide_id = project.tracks()[0].devices[1].id.0;
    let fresh = |project: &Project, count: u64| {
        let first = project.next_id();
        flat(&(first..first + count).collect::<Vec<_>>())
    };
    let first = project.next_id();
    let leaves: Vec<u64> = (first + 1..=first + 128).collect();
    let boxed = Suite {
        nodes: vec![suite_node(first, flat(&leaves))],
        ..Suite::default()
    };
    let before = project.snapshot();
    for over in [
        replace_suite(wide_id, boxed),
        replace_suite(leaf_id, fresh(&project, 1)),
    ] {
        let error = history.do_(&mut project, over).unwrap_err();
        assert!(matches!(error, Error::LimitExceeded("nodes per project")));
        assert!(project == before);
        assert_index(&project);
        validate_project(&project).unwrap();
    }
    let shrink = replace_suite(wide_id, fresh(&project, 127));
    history.do_(&mut project, shrink).unwrap();
    let exact = replace_suite(leaf_id, fresh(&project, 1));
    history.do_(&mut project, exact).unwrap();
    validate_project(&project).unwrap();
    let again = replace_suite(wide_id, fresh(&project, 128));
    assert!(history.do_(&mut project, again).is_err());
}

#[test]
fn a_nested_node_replaced_by_a_suite_of_depth_four_is_refused_and_depth_three_is_taken() {
    let mut project = graph_project();
    let fresh = project.next_id();
    let before = project.snapshot();
    let mut history = History::new();
    let too_deep = replace_suite(4, chain(4, fresh));
    let error = history.do_(&mut project, too_deep).unwrap_err();
    assert!(matches!(error, Error::LimitExceeded("suite nesting")));
    assert!(project == before);
    assert_index(&project);
    history
        .do_(&mut project, replace_suite(4, chain(3, fresh)))
        .unwrap();
    assert_eq!(project.next_id(), fresh + 3);
    assert_eq!(project.owner_track(DeviceId(fresh + 2)), Some(TRACK));
    assert_index(&project);
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &before));
    assert_index(&project);
}

#[test]
fn the_nesting_of_a_replacement_is_refused_before_any_of_its_ids_is_looked_at() {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let far = project.next_id() + 100;
    for payload in [deep(5, 1), deep(5, far)] {
        let command = replace_suite(2, payload);
        let error = history.do_(&mut project, command).unwrap_err();
        assert!(
            matches!(error, Error::LimitExceeded("suite nesting")),
            "{error:?}"
        );
        assert!(project == before);
    }
}
