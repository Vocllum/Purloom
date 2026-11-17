use serde_json::{json, Value};

use super::{payload, peak_during, MIB, V2_LANES};
use crate::{load_from_str, load_suite_from_str, save_atomic, Error, Project};

const V0_BASIC: &str = include_str!("../../../tests/golden/v0_basic.purloom");
const V2_GRAPH: &str = include_str!("../../../tests/golden/v2_graph.purloom");
const PROJECT_BLOB: &str = "/tracks/0/devices/0/inner/panels/0/blob";
const SUITE: &str = include_str!("../../../tests/golden_suite/suite_v1.json");

fn with_future(text: &str, member: &str) -> String {
    let body = text.trim_end().strip_suffix('}').unwrap();
    format!("{body},\"future\":{member}}}")
}

fn newer_project() -> String {
    let mut value: Value = serde_json::from_str(V2_LANES).unwrap();
    value["lanes"][0]["points"][0]
        .as_array_mut()
        .unwrap()
        .push(json!(0));
    value.to_string()
}

fn newer_suite() -> String {
    let mut value: Value = serde_json::from_str(SUITE).unwrap();
    value["version"] = json!(2);
    value.to_string()
}

fn with_blob(golden: &str, pointer: &str, blob: &str) -> String {
    let mut value: Value = serde_json::from_str(golden).unwrap();
    *value.pointer_mut(pointer).unwrap() = json!("@blob@");
    value.to_string().replace("\"@blob@\"", blob)
}

#[test]
fn the_sites_refuse_an_oversized_tree_before_building_any_of_it() {
    let nested = |bytes| payload("{\"\":{\"\":0}}", bytes);
    let project_blob = |bytes| with_blob(V2_GRAPH, PROJECT_BLOB, &nested(bytes));
    let projects = [
        (
            "newer project",
            with_future(&newer_project(), &nested(12 * MIB)),
        ),
        (
            "version 0 project",
            with_future(V0_BASIC, &nested(12 * MIB)),
        ),
        ("project blob", project_blob(12 * MIB)),
        ("project blob over 32 MiB", project_blob(33 * MIB)),
    ];
    let suites = [
        (
            "newer suite",
            with_future(&newer_suite(), &nested(12 * MIB)),
        ),
        (
            "suite blob",
            with_blob(SUITE, "/suite/panels/0/blob", &nested(12 * MIB)),
        ),
    ];
    let check = |name: &str, (peak, refused): (u64, bool)| {
        assert!(
            refused && peak < 4 * MIB as u64,
            "{name}: refused {refused}, peak {peak}"
        );
    };
    for (name, text) in &projects {
        check(name, peak_during(|| load_from_str(text).is_err()));
    }
    for (name, text) in &suites {
        check(name, peak_during(|| load_suite_from_str(text).is_err()));
    }
}

struct TempFile(std::path::PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn saving_over_a_target_with_an_oversized_blob_tree_refuses_it_before_the_strict_parse_builds_it() {
    let text = with_blob(
        V2_GRAPH,
        PROJECT_BLOB,
        &payload("{\"\":{\"\":0}}", 12 * MIB),
    );
    let name = format!("purloom-tree-cost-{}.purloom", std::process::id());
    let target = TempFile(std::env::temp_dir().join(name));
    std::fs::write(&target.0, &text).unwrap();
    let project = Project::new();
    let (peak, result) = peak_during(|| save_atomic(&project, &target.0));
    assert!(
        matches!(result, Err(Error::FileIsNewer { version: 2 })),
        "{result:?}"
    );
    assert!(peak < 2 * text.len() as u64, "peak {peak}");
}
