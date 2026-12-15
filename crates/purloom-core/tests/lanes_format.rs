mod common;
#[path = "common/full.rs"]
mod full;
mod lanes_common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use std::fs;

use common::TestDirectory;
use full::full_project;
use lanes_common::*;
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::{add_suite, exposed, leaf};

const V1_FULL: &str = include_str!("golden/v1_full.purloom");
const V2_LANES: &str = include_str!("golden/v2_lanes.purloom");

fn golden_project() -> Project {
    let mut project = Project::new();
    for name in ["Lead", "Bass"] {
        project
            .apply(Command::AddTrack {
                name: name.to_owned(),
            })
            .unwrap();
    }
    let nodes = vec![leaf(1, "lowpass", &[("cutoff", 0.5)])];
    let filter = Suite {
        name: "Filter".to_owned(),
        nodes,
        exposed: vec![exposed("cutoff", 1, "cutoff")],
        ..Suite::default()
    };
    project.apply(add_suite(TrackId(1), 0, filter)).unwrap();
    let lanes = [
        (
            param(DeviceId(3), "cutoff"),
            vec![
                lin(0, 0.25),
                lin(480, 0.75),
                hold(960, 0.5),
                lin(1_920, 0.0),
            ],
        ),
        (Target::Gain(TrackId(1)), vec![lin(0, 1.0), lin(1_920, 0.5)]),
        (
            Target::Pan(TrackId(2)),
            vec![hold(0, -1.0), hold(960, 0.0), hold(1_920, 1.0)],
        ),
    ];
    for (target, points) in lanes {
        project.apply(add(target, &points)).unwrap();
    }
    project
}

fn reader_of(text: &str) -> u64 {
    serde_json::from_str::<Value>(text).unwrap()["min_reader"]
        .as_u64()
        .unwrap()
}

fn versioned(version: u64, min_reader: u64, change: impl Fn(&mut Value)) -> String {
    let mut value: Value = serde_json::from_str(V2_LANES).unwrap();
    (value["version"], value["min_reader"]) = (json!(version), json!(min_reader));
    change(&mut value);
    serde_json::to_string_pretty(&value).unwrap()
}

fn extra_columns(value: &mut Value) {
    let rows = value["lanes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|lane| lane["points"].as_array_mut().unwrap());
    rows.for_each(|row| {
        row.as_array_mut()
            .unwrap()
            .extend([json!("future"), json!(7)])
    });
}

fn extra_keys(value: &mut Value) {
    for lane in value["lanes"].as_array_mut().unwrap() {
        lane["zz_future"] = json!(1);
        lane["target"]["zz_future"] = json!(1);
        if let Some(param) = lane["target"].get_mut("param") {
            param["zz_future"] = json!(1);
        }
    }
}

#[test]
fn the_golden_is_the_exact_output_for_the_hand_built_project_and_loads_back_unchanged() {
    assert_eq!(save_to_string(&golden_project()), V2_LANES);
    let loaded = open_from_string(V2_LANES).unwrap();
    assert!(loaded == golden_project());
    assert_eq!(save_to_string(&loaded), V2_LANES);
    validate_project(&loaded).unwrap();
    assert_eq!(
        lane_table(&loaded).keys().copied().collect::<Vec<_>>(),
        [5, 6, 7]
    );
    assert!(loaded.dangling_lanes().is_empty());
    assert_eq!(
        loaded.lane_leaf(LaneId(5)),
        Some(param(DeviceId(4), "cutoff"))
    );
}

#[test]
fn seeded_lanes_survive_a_save_and_a_load_and_a_second_save_is_byte_equal() {
    let mut random = SplitMix64(0xF0A7_5EED);
    let mut world = World::new();
    for _ in 0..150 {
        let (target, low, high) = [
            (cutoff(), 0.0, 1.0),
            (Target::Gain(world.lead()), 0.0, 4.0),
            (Target::Pan(world.bass()), -1.0, 1.0),
        ][random.below(3)]
        .clone();
        let mut tick = random.below(5) as i64;
        let points: Vec<LanePoint> = (0..random.below(40))
            .map(|_| {
                tick += 1 + random.below(100_000) as i64;
                pt(
                    tick,
                    low + (high - low) * unit(&mut random),
                    [Shape::Linear, Shape::Hold][random.below(2)],
                )
            })
            .collect();
        world.lane(target, &points);
    }
    world.lane(
        cutoff(),
        &[lin(0, 0.1 + 0.2), lin(1, 5e-324), hold(MAX_TIME, 1.0 / 3.0)],
    );
    let text = save_to_string(&world.project);
    let loaded = open_from_string(&text).unwrap();
    assert!(loaded == world.project && same_modulo_next_id(&loaded, &world.project));
    assert_eq!(save_to_string(&loaded), text);
    assert_eq!(lane_table(&loaded), lane_table(&world.project));
    validate_project(&loaded).unwrap();
}

#[test]
fn the_reader_version_is_two_exactly_when_the_project_holds_a_lane() {
    assert_eq!(
        [Project::new(), full_project(), golden_project()].map(|project| required_reader(&project)),
        [1, 1, 2]
    );
    assert!(
        V2_LANES.contains("\"version\": 2,\n  \"min_reader\": 2,")
            && reader_of(V2_LANES) == 2
            && reader_of(V1_FULL) <= 1
    );
    let mut project = full_project();
    let (plain, track, mut history) = (
        save_to_string(&project),
        project.tracks()[0].id,
        History::new(),
    );
    history
        .do_(&mut project, add(Target::Gain(track), &[]))
        .unwrap();
    let written = save_to_string(&project);
    assert!(
        required_reader(&project) == 2
            && reader_of(&written) == 2
            && written.contains("\"points\": []")
    );
    history.undo(&mut project).unwrap();
    assert_eq!(required_reader(&project), 1);
    let without_next_id = |text: String| {
        text.lines()
            .filter(|line| !line.contains("\"next_id\""))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        without_next_id(save_to_string(&project)),
        without_next_id(plain)
    );
}

#[test]
fn a_newer_file_with_extra_columns_or_keys_loads_pruned_and_a_version_one_file_refuses_them() {
    for change in [extra_columns, extra_keys] {
        for version in [2, 3] {
            let loaded = open_from_string(&versioned(version, 2, change)).unwrap();
            assert!(loaded == golden_project(), "version {version}");
        }
        let strict = open_from_string(&versioned(1, 1, change));
        assert!(matches!(strict, Err(Error::InvalidJson(_))), "{strict:?}");
    }
    let reader = purloom_core::CLIP_MUTE_READER_VERSION + 1;
    let beyond = open_from_string(&versioned(reader, reader, extra_columns));
    assert!(
        matches!(beyond, Err(Error::UnsupportedVersion { version }) if version == reader),
        "{beyond:?}"
    );
    let loaded = open_from_string(&versioned(1, 1, |_| {})).unwrap();
    assert!(loaded == golden_project());
    assert_eq!(save_to_string(&loaded), V2_LANES);
}

#[test]
fn saving_over_a_lanes_file_works_and_a_file_with_extra_columns_is_protected() {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    let mut project = golden_project();
    save_atomic(&project, &path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), V2_LANES);
    History::new()
        .do_(&mut project, edit(5, 0..1, &[lin(0, 0.125)]))
        .unwrap();
    save_atomic(&project, &path).unwrap();
    assert!(open_project(&path).unwrap().project == project);
    assert!(directory.path().join("project.purloom.bak").exists());
    fs::write(&path, versioned(2, 2, extra_columns)).unwrap();
    let refused = save_atomic(&project, &path).unwrap_err();
    assert!(
        matches!(refused, Error::FileIsNewer { version: 2 }),
        "{refused:?}"
    );
}

#[test]
fn an_unknown_key_or_column_at_any_level_is_refused_when_current_and_protected_when_newer() {
    let levels: [fn(&mut Value); 4] = [
        |value| value["lanes"][0]["zz_future"] = json!(1),
        |value| value["lanes"][0]["target"]["zz_future"] = json!(1),
        |value| value["lanes"][0]["target"]["param"]["zz_future"] = json!(1),
        |value| {
            value["lanes"][0]["points"][0]
                .as_array_mut()
                .unwrap()
                .push(json!(1))
        },
    ];
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    for change in levels {
        let strict = open_from_string(&versioned(1, 1, change));
        assert!(matches!(strict, Err(Error::InvalidJson(_))), "{strict:?}");
        assert!(open_from_string(&versioned(2, 2, change)).unwrap() == golden_project());
        fs::write(&path, versioned(2, 2, change)).unwrap();
        let refused = save_atomic(&golden_project(), &path).unwrap_err();
        assert!(
            matches!(refused, Error::FileIsNewer { version: 2 }),
            "{refused:?}"
        );
    }
}
