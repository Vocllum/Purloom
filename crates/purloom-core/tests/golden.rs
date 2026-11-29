mod common;
#[path = "common/full.rs"]
mod full;
#[path = "common/naive.rs"]
mod naive;
#[path = "common/open.rs"]
mod open;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use full::full_project;
use naive::Model;
use open::open_from_string;
use purloom_core::{required_reader, save_to_string, ClipId, EdgeFadeMode, EdgeFades, Tick};
use serde_json::Value;

const V1_FULL: &str = include_str!("golden/v1_full.purloom");
const V7_EDGE_FADES: &str = include_str!("golden/v7_edge_fades.purloom");
const V8_SHARING: &str = include_str!("golden/v8_clip_sharing_containers.purloom");
const V9_HIERARCHY: &str = include_str!("golden/v9_mixing_hierarchy.purloom");

#[test]
fn the_full_project_saves_exactly_the_checked_in_golden_bytes() {
    assert_eq!(
        save_to_string(&full_project()).as_bytes(),
        V1_FULL.as_bytes()
    );
}

#[test]
fn a_snapshot_of_the_full_project_equals_it_and_saves_the_golden_bytes() {
    let project = full_project();
    let snapshot = project.snapshot();
    assert!(snapshot == project);
    assert_eq!(save_to_string(&snapshot).as_bytes(), V1_FULL.as_bytes());
}

#[test]
fn the_independent_writer_produces_the_same_golden_bytes() {
    assert_eq!(
        Model::from_project(&full_project()).render().as_bytes(),
        V1_FULL.as_bytes()
    );
}

#[test]
fn the_full_golden_loads_to_the_full_project_and_saves_back_unchanged() {
    let loaded = open_from_string(V1_FULL).unwrap();
    assert_eq!(loaded, full_project());
    assert_eq!(save_to_string(&loaded).as_bytes(), V1_FULL.as_bytes());
}

#[test]
fn the_edge_fades_golden_requires_reader_seven_and_saves_back_unchanged() {
    let loaded = open_from_string(V7_EDGE_FADES).unwrap();
    assert_eq!(
        loaded.edge_fades(),
        EdgeFades {
            length_us: 2_000,
            mode: EdgeFadeMode::OnDemand,
        }
    );
    assert_eq!(required_reader(&loaded), 7);
    assert_eq!(
        save_to_string(&loaded.snapshot()).as_bytes(),
        V7_EDGE_FADES.as_bytes()
    );
}

#[test]
fn derived_ends_of_the_full_golden_cross_tempo_changes_as_computed_by_hand() {
    let loaded = open_from_string(V1_FULL).unwrap();
    for (clip, end) in [(5, 2_048), (6, 1_984), (7, 3_930)] {
        assert_eq!(
            loaded.clip_end(ClipId(clip)),
            Some(Tick(end)),
            "clip {clip}"
        );
    }
}

#[test]
fn every_released_version_keeps_a_golden_file_that_names_its_own_version_and_loads() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut versions = BTreeSet::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let source = fs::read_to_string(&path).unwrap();
        let header: Value = serde_json::from_str(&source).unwrap();
        let from_name: u64 = name
            .strip_prefix('v')
            .and_then(|rest| rest.split('_').next())
            .and_then(|digits| digits.parse().ok())
            .unwrap_or_else(|| panic!("golden file {name} must be named v<version>_<what>"));
        assert_eq!(header["version"].as_u64(), Some(from_name), "{name}");
        assert!(source.ends_with("}\n"), "{name}");
        open_from_string(&source).unwrap_or_else(|error| panic!("{name}: {error}"));
        versions.insert(from_name);
    }
    assert!(
        [0, 1, 7, 8, 9]
            .iter()
            .all(|version| versions.contains(version)),
        "{versions:?}"
    );
}

#[test]
fn the_v8_and_v9_goldens_require_their_readers_and_roundtrip_unchanged() {
    let loaded_v8 = open_from_string(V8_SHARING).unwrap();
    assert_eq!(required_reader(&loaded_v8), 8);
    assert_eq!(
        save_to_string(&loaded_v8.snapshot()).as_bytes(),
        V8_SHARING.as_bytes()
    );

    let loaded_v9 = open_from_string(V9_HIERARCHY).unwrap();
    assert_eq!(required_reader(&loaded_v9), 9);
    assert_eq!(
        save_to_string(&loaded_v9.snapshot()).as_bytes(),
        V9_HIERARCHY.as_bytes()
    );
}
