mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use std::fs;

use common::TestDirectory;
use open::open_from_string;
use purloom_core::{
    load_suite, load_suite_from_str, open_project, required_reader, save_atomic, save_suite,
    save_to_string, validate_project, ChangeSet, Command, DeviceId, Error, History,
    InvariantViolation, NodePosition,
};
use serde_json::{json, Value};
use suite_common::{project_with_synth, suite_of};

const OLD_PROJECT: &str = include_str!("golden/v2_graph.purloom");
const OLD_SUITE: &str = include_str!("golden_suite/suite_v1.json");

fn position(x: f32, y: f32) -> NodePosition {
    NodePosition::new(x, y).unwrap()
}

fn set(owner: DeviceId, node: DeviceId, position: Option<NodePosition>) -> Command {
    Command::SetNodePosition {
        owner,
        node,
        position,
    }
}

fn presentation() -> ChangeSet {
    ChangeSet {
        presentation: true,
        ..ChangeSet::default()
    }
}

#[test]
fn a_position_has_finite_signed_axes_and_canonical_zero() {
    let limit = NodePosition::MAX_ABS;
    let point = position(limit, -limit);
    assert_eq!((point.x(), point.y()), (limit, -limit));
    assert_eq!(position(-0.0, -0.0).x().to_bits(), 0);
    assert_eq!(position(-0.0, -0.0).y().to_bits(), 0);
    for invalid in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        limit + 1.0,
        -limit - 1.0,
    ] {
        for (x, y) in [(invalid, 0.0), (0.0, invalid)] {
            assert!(matches!(
                NodePosition::new(x, y),
                Err(Error::InvariantViolation(InvariantViolation::NodePosition))
            ));
        }
    }
}

#[test]
fn move_reset_and_remove_use_one_history_and_only_remove_touches_topology() {
    let (mut project, _, _, owner) = project_with_synth();
    let node = suite_of(&project, owner).nodes[0].id;
    let mut history = History::new();
    let before = project.snapshot();
    let point = position(50.25, -80.5);
    let here = Some(point);
    assert_eq!(project.node_position(owner, node).unwrap(), None);
    assert_eq!(
        history
            .do_changes(&mut project, set(owner, node, None))
            .unwrap(),
        ChangeSet::default()
    );
    assert_eq!(history.undo_len(), 0);
    assert!(!history.is_dirty());

    assert_eq!(
        history
            .do_changes(&mut project, set(owner, node, here))
            .unwrap(),
        presentation()
    );
    assert_eq!(suite_of(&project, owner).node_position(node), here);
    let mut expected = suite_of(&before, owner).clone();
    expected.node_positions.insert(node, point);
    assert_eq!(suite_of(&project, owner), &expected);
    assert_eq!(project.next_id(), before.next_id());
    assert_eq!(
        history
            .do_changes(&mut project, set(owner, node, here))
            .unwrap(),
        ChangeSet::default()
    );
    assert_eq!(history.undo_len(), 1);

    assert_eq!(
        history
            .do_changes(&mut project, set(owner, node, None))
            .unwrap(),
        presentation()
    );
    assert_eq!(project, before);
    assert_eq!(
        history.undo_changes(&mut project).unwrap(),
        Some(presentation())
    );
    assert_eq!(project.node_position(owner, node).unwrap(), here);
    assert_eq!(
        history.redo_changes(&mut project).unwrap(),
        Some(presentation())
    );
    assert_eq!(project.node_position(owner, node).unwrap(), None);
    assert_eq!(
        history.undo_changes(&mut project).unwrap(),
        Some(presentation())
    );

    let removed = history
        .do_changes(&mut project, Command::RemoveNode { id: node })
        .unwrap();
    assert!(!removed.tracks.is_empty() && !removed.presentation);
    assert!(project.node_position(owner, node).is_err());
    assert_eq!(suite_of(&project, owner).node_position(node), None);
    assert_eq!(required_reader(&project), 2);
    validate_project(&project).unwrap();
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(suite_of(&project, owner), &expected);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(suite_of(&project, owner).node_position(node), None);
}

#[test]
fn stale_owners_and_nodes_leave_the_project_and_history_unchanged() {
    let (mut project, _, _, owner) = project_with_synth();
    let node = suite_of(&project, owner).nodes[0].id;
    let missing = DeviceId(project.next_id());
    let mut history = History::new();
    let before = project.snapshot();
    let manual = Some(position(64.0, 48.0));
    for (target, child) in [
        (missing, node),
        (node, owner),
        (owner, owner),
        (owner, missing),
    ] {
        for placement in [None, manual] {
            let bad = set(target, child, placement);
            assert!(history.do_changes(&mut project, bad.clone()).is_err());
            assert!(history
                .do_changes(
                    &mut project,
                    Command::Batch(vec![set(owner, node, manual), bad])
                )
                .is_err());
            assert_eq!(project, before);
            assert!(!history.is_dirty());
            assert_eq!(history.undo_len(), 0);
        }
    }
}

fn assert_header(text: &str, format: &str, wanted: u64, old_reader: u64) {
    let header: Value = serde_json::from_str(text).unwrap();
    assert_eq!(header["format"], format);
    assert_eq!(header["version"], wanted);
    let required = header["min_reader"].as_u64().unwrap();
    assert_eq!(required, wanted);
    assert!(required > old_reader);
}

#[test]
fn old_goldens_stay_automatic_and_only_manual_positions_require_new_readers() {
    let dir = TestDirectory::new();
    let project_path = dir.path().join("position.purloom");
    let suite_path = dir.path().join("position.purloom-suite");
    let mut project = open_from_string(OLD_PROJECT).unwrap();
    let old_suite = load_suite_from_str(OLD_SUITE).unwrap();
    let owner = project.tracks()[0].devices[0].id;
    let nested = suite_of(&project, owner)
        .nodes
        .iter()
        .find(|node| node.inner.is_some())
        .unwrap()
        .id;
    let node = suite_of(&project, nested).nodes[0].id;
    assert_eq!(project.node_position(nested, node).unwrap(), None);
    assert!(
        matches!(project.node_position(owner, node), Err(Error::MissingDevice(id)) if id == node)
    );
    assert!(old_suite.suite.0.node_positions.is_empty());
    assert_eq!(save_to_string(&project), OLD_PROJECT);
    save_suite(&old_suite, &suite_path).unwrap();
    assert_eq!(fs::read_to_string(&suite_path).unwrap(), OLD_SUITE);

    let manual = Some(position(-32.125, 75.5));
    project.apply(set(nested, node, manual)).unwrap();
    assert_eq!(required_reader(&project), 5);
    save_atomic(&project, &project_path).unwrap();
    let project_text = fs::read_to_string(&project_path).unwrap();
    assert_header(&project_text, "purloom-project", 5, 4);
    let mut low_project: Value = serde_json::from_str(&project_text).unwrap();
    low_project["min_reader"] = json!(4);
    assert!(matches!(
        open_from_string(&low_project.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));
    assert_eq!(open_project(&project_path).unwrap().project, project);
    save_atomic(&project, &project_path).unwrap();
    assert_eq!(fs::read_to_string(&project_path).unwrap(), project_text);

    let suite = project.capture_suite(owner).unwrap();
    save_suite(&suite, &suite_path).unwrap();
    let suite_text = fs::read_to_string(&suite_path).unwrap();
    assert_header(&suite_text, "purloom-suite", 2, 1);
    let mut low_suite: Value = serde_json::from_str(&suite_text).unwrap();
    low_suite["min_reader"] = json!(1);
    assert!(matches!(
        load_suite_from_str(&low_suite.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));
    assert_eq!(load_suite(&suite_path).unwrap(), suite);
    save_suite(&suite, &suite_path).unwrap();
    assert_eq!(fs::read_to_string(&suite_path).unwrap(), suite_text);

    project.apply(set(nested, node, None)).unwrap();
    save_atomic(&project, &project_path).unwrap();
    assert_eq!(fs::read_to_string(&project_path).unwrap(), OLD_PROJECT);
    save_suite(&old_suite, &suite_path).unwrap();
    assert_eq!(fs::read_to_string(&suite_path).unwrap(), OLD_SUITE);
}

#[test]
fn malformed_positions_fail_and_unknown_fields_follow_the_overwrite_guard() {
    let (mut project, _, _, owner) = project_with_synth();
    let node = suite_of(&project, owner).nodes[0].id;
    project
        .apply(set(owner, node, Some(position(80.0, 140.0))))
        .unwrap();
    let dir = TestDirectory::new();
    let project_path = dir.path().join("future.purloom");
    let suite_path = dir.path().join("future.purloom-suite");
    let suite = project.capture_suite(owner).unwrap();
    save_suite(&suite, &suite_path).unwrap();
    let project_json: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    let suite_json: Value =
        serde_json::from_str(&fs::read_to_string(&suite_path).unwrap()).unwrap();
    let path = "/tracks/0/devices/0/inner/node_positions";
    assert_header(&project_json.to_string(), "purloom-project", 5, 4);
    assert_header(&suite_json.to_string(), "purloom-suite", 2, 1);
    let mut low_project = project_json.clone();
    low_project["version"] = json!(4);
    low_project["min_reader"] = json!(4);
    assert!(matches!(
        open_from_string(&low_project.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));
    let mut low_suite = suite_json.clone();
    low_suite["version"] = json!(1);
    low_suite["min_reader"] = json!(1);
    assert!(matches!(
        load_suite_from_str(&low_suite.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));

    for rows in [
        json!([{ "node": node.0, "x": 1_048_576.01, "y": 0 }]),
        json!([{ "node": node.0, "x": 5, "y": "NaN" }]),
        json!([{ "node": owner.0, "x": 5, "y": 0 }]),
        json!([{ "node": node.0, "x": 5, "y": 0 }, { "node": node.0, "x": 10, "y": 0 }]),
    ] {
        let mut malformed_project = project_json.clone();
        *malformed_project.pointer_mut(path).unwrap() = rows.clone();
        assert!(open_from_string(&malformed_project.to_string()).is_err());
        let mut malformed_suite = suite_json.clone();
        malformed_suite["suite"]["node_positions"] = rows;
        assert!(load_suite_from_str(&malformed_suite.to_string()).is_err());
    }

    let mut future_project = project_json;
    future_project.pointer_mut(path).unwrap()[0]["future"] = json!([1]);
    let text = future_project.to_string();
    fs::write(&project_path, &text).unwrap();
    assert_eq!(open_project(&project_path).unwrap().project, project);
    assert!(matches!(
        save_atomic(&project, &project_path),
        Err(Error::FileIsNewer { version: 5 })
    ));
    assert_eq!(fs::read_to_string(&project_path).unwrap(), text);

    let mut future_suite = suite_json;
    future_suite["suite"]["node_positions"][0]["future"] = json!([1]);
    let text = future_suite.to_string();
    fs::write(&suite_path, &text).unwrap();
    assert_eq!(load_suite(&suite_path).unwrap(), suite);
    assert!(matches!(
        save_suite(&suite, &suite_path),
        Err(Error::FileIsNewer { version: 2 })
    ));
    assert_eq!(fs::read_to_string(&suite_path).unwrap(), text);
}
