mod common;
#[path = "common/open.rs"]
mod open;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};

const V0_BASIC: &str = include_str!("golden/v0_basic.purloom");
const V2_LANES: &str = include_str!("golden/v2_lanes.purloom");
const V2_GRAPH: &str = include_str!("golden/v2_graph.purloom");
const SUITE: &str = include_str!("golden_suite/suite_v1.json");
const MIB: usize = 1 << 20;
const SUITE_BLOB: &str = "/suite/panels/0/blob";
const PROJECT_BLOB: &str = "/tracks/0/devices/0/inner/panels/0/blob";
const NESTED: &str = "{\"\":{\"\":0}}";
const ROW: &str = "[1,2,3,4,5]";
const TREE: &str = "LimitExceeded(\"file tree\")";
const SUITE_BYTES: &str = "LimitExceeded(\"suite file bytes\")";
const OVER_32_MIB: &str = "Migration { from: 0, reason: \"the file is over 32 MiB\" }";
const TOO_LARGE: &str = "Migration { from: 0, reason: \"the file tree would be too large\" }";

fn payload(unit: &str, bytes: usize) -> String {
    let mut text = String::with_capacity(bytes);
    text.push('[');
    while text.len() + unit.len() + 2 <= bytes {
        text.push_str(unit);
        text.push(',');
    }
    text.push_str(unit);
    text.push(']');
    text
}

fn with_future(text: &str, member: &str) -> String {
    let body = text.trim_end().strip_suffix('}').unwrap();
    format!("{body},\"future\":{member}}}")
}

fn newer_project(member: &str) -> String {
    let mut value: Value = serde_json::from_str(V2_LANES).unwrap();
    value["lanes"][0]["points"][0]
        .as_array_mut()
        .unwrap()
        .push(json!(0));
    with_future(&value.to_string(), member)
}

fn newer_suite(member: &str) -> String {
    let mut value: Value = serde_json::from_str(SUITE).unwrap();
    value["version"] = json!(2);
    with_future(&value.to_string(), member)
}

fn project_outcome(text: &str) -> String {
    open_from_string(text).map_or_else(|error| format!("{error:?}"), |_| "ok".to_owned())
}

fn suite_outcome(text: &str) -> String {
    load_suite_from_str(text).map_or_else(|error| format!("{error:?}"), |_| "ok".to_owned())
}

#[test]
fn nested_objects_under_the_byte_bounds_are_refused_by_the_estimate_at_all_three_sites() {
    let nested = payload(NESTED, 12 * MIB);
    let (project, suite) = (newer_project(&nested), newer_suite(&nested));
    assert!(project.len() < 32 * MIB && suite.len() < 16 * MIB);
    assert_eq!(project_outcome(&project), TREE);
    assert_eq!(project_outcome(&with_future(V0_BASIC, &nested)), TOO_LARGE);
    assert_eq!(suite_outcome(&suite), TREE);
}

#[test]
fn ordinary_rows_of_numbers_near_the_byte_bounds_still_load_and_prune() {
    let project = newer_project(&payload(ROW, 30 * MIB));
    assert!(project.len() > 29 * MIB && project.len() <= 32 * MIB);
    let pruned = open_from_string(&project).unwrap();
    assert!(pruned == open_from_string(V2_LANES).unwrap());
    let suite = newer_suite(&payload(ROW, 15 * MIB));
    assert!(suite.len() > 14 * MIB && suite.len() <= 16 * MIB);
    let pruned = load_suite_from_str(&suite).unwrap();
    assert_eq!(pruned, load_suite_from_str(SUITE).unwrap());
}

fn v0_with_clips(count: usize) -> String {
    let clips: Vec<String> = (0..count)
        .map(|index| {
            format!(
                "{{\"id\":{},\"track\":2,\"asset\":1,\"start\":{},\"src_offset\":12000,\"length\":500}}",
                index + 3,
                index * 1000
            )
        })
        .collect();
    format!(
        "{{\"format\":\"purloom-project\",\"version\":0,\"sample_rate\":48000,\"next_id\":{},\"assets\":[{{\"id\":1,\"rel_path\":\"audio/basic.wav\",\"content_hash\":\"{}\",\"channels\":2,\"frames\":1000000000000}}],\"tracks\":[{{\"id\":2,\"name\":\"Main\",\"order\":0}}],\"clips\":[{}]}}",
        count + 10,
        "a".repeat(64),
        clips.join(",")
    )
}

#[test]
fn an_ordinary_version_0_file_near_the_byte_bound_still_migrates() {
    let text = v0_with_clips(400_000);
    assert!(text.len() > 31 * MIB && text.len() <= 32 * MIB);
    assert_eq!(project_outcome(&text), "ok");
}

#[test]
fn the_byte_bounds_decide_before_the_scan_and_keep_their_own_errors() {
    let pad = |text: &str, total: usize| format!("{text}{}", " ".repeat(total - text.len()));
    assert_eq!(project_outcome(&pad(V0_BASIC, 32 * MIB)), "ok");
    assert_eq!(project_outcome(&pad(V0_BASIC, 32 * MIB + 1)), OVER_32_MIB);
    let nested = payload(NESTED, 33 * MIB);
    assert_eq!(
        project_outcome(&with_future(V0_BASIC, &nested)),
        OVER_32_MIB
    );
    assert!(project_outcome(&newer_project(&nested)).starts_with("InvalidJson"));
    let suite = newer_suite(&payload(NESTED, 17 * MIB));
    assert_eq!(suite_outcome(&suite), SUITE_BYTES);
}

fn with_blob(golden: &str, pointer: &str, edit: impl FnOnce(&mut Value), blob: &str) -> String {
    let mut value: Value = serde_json::from_str(golden).unwrap();
    edit(&mut value);
    *value.pointer_mut(pointer).unwrap() = json!("@blob@");
    value.to_string().replace("\"@blob@\"", blob)
}

#[test]
fn nested_objects_in_a_panel_blob_are_refused_by_the_estimate_before_the_strict_parse_builds_them()
{
    let nested = payload(NESTED, 12 * MIB);
    let version = |version: u64| move |value: &mut Value| value["version"] = json!(version);
    let project = |version: u64| {
        move |value: &mut Value| {
            value["version"] = json!(version);
            value["min_reader"] = json!(version);
        }
    };
    let suites = [
        with_blob(SUITE, SUITE_BLOB, version(1), &nested),
        with_blob(SUITE, SUITE_BLOB, version(2), &nested),
    ];
    let projects = [
        with_blob(V2_GRAPH, PROJECT_BLOB, project(1), &nested),
        with_blob(V2_GRAPH, PROJECT_BLOB, project(2), &nested),
    ];
    for text in &suites {
        assert!(text.len() < 16 * MIB);
        assert_eq!(suite_outcome(text), TREE);
    }
    for text in &projects {
        assert!(text.len() < 32 * MIB);
        assert_eq!(project_outcome(text), TREE);
    }
}

#[test]
fn a_target_with_an_oversized_blob_tree_is_not_readable_without_loss() {
    let text = with_blob(V2_GRAPH, PROJECT_BLOB, |_| {}, &payload(NESTED, 12 * MIB));
    let directory = common::TestDirectory::new();
    let path = directory.path().join("project.purloom");
    std::fs::write(&path, &text).unwrap();
    let error = save_atomic(&Project::new(), &path).unwrap_err();
    assert!(
        matches!(error, Error::FileIsNewer { version: 2 }),
        "{error:?}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn ordinary_panel_blobs_still_load_and_oversized_ones_keep_their_own_errors() {
    let rows = payload(ROW, 200 * 1024);
    let loaded = with_blob(SUITE, SUITE_BLOB, |_| {}, &rows);
    assert_eq!(suite_outcome(&loaded), "ok");
    let big = with_blob(SUITE, SUITE_BLOB, |_| {}, &payload(ROW, 300 * 1024));
    assert_eq!(suite_outcome(&big), "LimitExceeded(\"panel blob bytes\")");
    let deep = with_blob(
        V2_GRAPH,
        PROJECT_BLOB,
        |_| {},
        &format!("{}0{}", "[".repeat(33), "]".repeat(33)),
    );
    assert_eq!(
        project_outcome(&deep),
        "LimitExceeded(\"panel blob depth\")"
    );
}
