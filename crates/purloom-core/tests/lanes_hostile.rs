mod common;
mod lanes_common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use lanes_common::*;
use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};

const V0_BASIC: &str = include_str!("golden/v0_basic.purloom");
const V2_LANES: &str = include_str!("golden/v2_lanes.purloom");
const GAIN: &str = "{\"gain\":1}";
const PER_LANE: &str = "LimitExceeded(\"points per lane\")";

fn golden() -> Value {
    serde_json::from_str(V2_LANES).unwrap()
}

fn load_text(text: &str) -> String {
    open_from_string(text).map_or_else(
        |error| format!("{error:?}"),
        |project| {
            validate_project(&project).unwrap();
            "ok".to_owned()
        },
    )
}

fn lane_json(id: u64, target: &str, rows: &str) -> String {
    format!("{{\"id\":{id},\"target\":{target},\"points\":[{rows}]}}")
}

fn rows(count: usize) -> String {
    (0..count)
        .map(|tick| format!("[{tick},0.5,0]"))
        .collect::<Vec<_>>()
        .join(",")
}

fn lanes_text(lanes: &[String], next_id: u64) -> String {
    let head = &V2_LANES[..V2_LANES.find("  \"lanes\": [").unwrap()];
    let head = head.replace("\"next_id\": 8", &format!("\"next_id\": {next_id}"));
    format!("{head}  \"lanes\": [{}]\n}}\n", lanes.join(","))
}

#[test]
fn hostile_rows_targets_ids_and_values_give_the_documented_error_and_never_panic() {
    let json_error = "InvalidJson";
    let (shape, tick, order) = (
        "InvariantViolation(LaneShape)",
        "InvariantViolation(LaneTick)",
        "InvariantViolation(LaneOrder)",
    );
    let (param_value, param_key) = (
        "InvariantViolation(ParamValue)",
        "InvariantViolation(ParamKey)",
    );
    let (gain, pan) = ("InvariantViolation(MixGain)", "InvariantViolation(MixPan)");
    let cases: Vec<(&str, Vec<Value>, &str)> = vec![
        (
            "/lanes/0/points/0",
            vec![json!([0, 0.25]), json!([]), json!(5), json!({ "tick": 0 })],
            json_error,
        ),
        ("/lanes/0/points/0/2", vec![json!(2), json!(255)], shape),
        (
            "/lanes/0/points/0/2",
            vec![
                json!(256),
                json!(-1),
                json!(0.5),
                json!("hold"),
                json!(null),
            ],
            json_error,
        ),
        (
            "/lanes/0/points/0/0",
            vec![json!(-1), json!(9_007_199_254_740_993_i64), json!(i64::MAX)],
            tick,
        ),
        (
            "/lanes/0/points/0/0",
            vec![json!(9_223_372_036_854_775_808_u64), json!(1.5), json!("0")],
            json_error,
        ),
        ("/lanes/0/points/0/0", vec![json!(480)], order),
        ("/lanes/0/points/1/0", vec![json!(0)], order),
        ("/lanes/0/points/3/0", vec![json!(100)], order),
        (
            "/lanes/0/points/0/1",
            vec![json!(1.5), json!(-0.0), json!(1e308)],
            param_value,
        ),
        (
            "/lanes/0/points/0/1",
            vec![json!(null), json!("0.5"), json!(true)],
            json_error,
        ),
        (
            "/lanes/1/points/0/1",
            vec![json!(4.5), json!(-0.5), json!(-0.0), json!(4.000_000_000_1)],
            gain,
        ),
        (
            "/lanes/2/points/0/1",
            vec![
                json!(1.5),
                json!(-1.5),
                json!(-0.0),
                json!(1.000_000_000_1),
                json!(-1.000_000_000_1),
            ],
            pan,
        ),
        ("/lanes/1/id", vec![json!(5)], "DuplicateId { id: 5 }"),
        ("/lanes/1/id", vec![json!(1)], "DuplicateId { id: 1 }"),
        ("/lanes/1/id", vec![json!(3)], "DuplicateId { id: 3 }"),
        ("/lanes/1/id", vec![json!(4)], "DuplicateId { id: 4 }"),
        (
            "/lanes/1/id",
            vec![json!(8)],
            "IdNotBelowNextId { id: 8, next_id: 8 }",
        ),
        ("/lanes/1/id", vec![json!(u64::MAX)], "IdNotBelowNextId"),
        ("/lanes/1/id", vec![json!(-1), json!("6")], json_error),
        (
            "/lanes/0/target",
            vec![
                json!({ "send": 3 }),
                json!({ "gain": 1, "pan": 2 }),
                json!({}),
                json!({ "param": { "device": 3 } }),
            ],
            json_error,
        ),
        (
            "/lanes/0/target",
            vec![
                json!({ "gain": -1 }),
                json!({ "gain": "1" }),
                json!(5),
                json!(null),
            ],
            json_error,
        ),
        (
            "/lanes/0/target",
            vec![
                json!({ "param": { "device": 3, "key": "bad key!" } }),
                json!({ "param": { "device": 3, "key": "" } }),
            ],
            param_key,
        ),
        (
            "/lanes",
            vec![json!({}), json!([null]), json!(5)],
            json_error,
        ),
        ("/lanes/0/points", vec![json!(null), json!({})], json_error),
        (
            "/lanes/0/points",
            vec![json!([[-1, 0.5, 0], [5, 1.5, 0]])],
            tick,
        ),
        (
            "/lanes/0/points",
            vec![
                json!([[-1, 1.5, 0]]),
                json!([[5, 0.5, 0], [-1, 0.5, 0]]),
                json!([[5, 0.5, 0], [-1, 1.5, 0]]),
            ],
            tick,
        ),
        (
            "/lanes/0/points",
            vec![json!([[5, 0.5, 0], [3, 1.5, 0]])],
            param_value,
        ),
        ("/lanes/1/target", vec![json!({ "gain": 99 })], "ok"),
        (
            "/lanes/0/target",
            vec![json!({ "param": { "device": 99, "key": "x" } })],
            "ok",
        ),
        ("/lanes/0/points", vec![json!([])], "ok"),
    ];
    for (pointer, replacements, expected) in cases {
        for replacement in replacements {
            let mut value = golden();
            *value.pointer_mut(pointer).unwrap() = replacement.clone();
            let got = load_text(&serde_json::to_string(&value).unwrap());
            assert!(
                got.starts_with(expected),
                "{pointer} = {replacement}: {got}"
            );
        }
    }
    for key in ["id", "target", "points"] {
        let mut value = golden();
        value["lanes"][0].as_object_mut().unwrap().remove(key);
        let got = load_text(&serde_json::to_string(&value).unwrap());
        assert!(got.starts_with(json_error), "missing {key}: {got}");
    }
}

#[test]
fn numbers_beyond_the_double_range_are_refused_before_anything_is_built() {
    assert_eq!(V2_LANES.matches("0.25").count(), 1);
    for token in [
        "1e999",
        "-1e999",
        "1E400",
        "1e99999999999",
        "0.5e9999",
        "NaN",
        "Infinity",
        "-Infinity",
        "nan",
        "+1",
    ] {
        let got = load_text(&V2_LANES.replacen("0.25", token, 1));
        assert!(got.starts_with("InvalidJson"), "{token}: {got}");
    }
}

#[test]
fn an_exhausted_id_allocator_refuses_add_lane_and_changes_nothing() {
    let load = |next_id: u64| {
        let mut value = golden();
        value["next_id"] = json!(next_id);
        open_from_string(&serde_json::to_string(&value).unwrap()).unwrap()
    };
    let command = || add(Target::Gain(TrackId(1)), &[lin(0, 1.0)]);
    let mut project = load(u64::MAX);
    let before = project.snapshot();
    assert_eq!(
        format!("{:?}", project.apply(command()).unwrap_err()),
        "IdExhausted"
    );
    assert!(project == before && project.next_id() == u64::MAX);
    let mut project = load(u64::MAX - 1);
    project.apply(command()).unwrap();
    assert_eq!(project.next_id(), u64::MAX);
    assert_eq!(
        format!("{:?}", project.apply(command()).unwrap_err()),
        "IdExhausted"
    );
}

fn padded_newer_file(total: usize) -> String {
    let mut value = golden();
    value["lanes"][0]["points"][0]
        .as_array_mut()
        .unwrap()
        .push(json!(0));
    let mut text = serde_json::to_string(&value).unwrap();
    text.push_str(&" ".repeat(total - text.len()));
    text
}

#[test]
fn a_newer_file_that_needs_pruning_is_pruned_only_up_to_32_mib() {
    let limit = 32 * 1024 * 1024;
    assert_eq!(load_text(&padded_newer_file(limit)), "ok");
    let refused = load_text(&padded_newer_file(limit + 1));
    assert!(refused.starts_with("InvalidJson"), "{refused}");
}

fn padded_old_file(total: usize) -> String {
    let mut text = V0_BASIC.to_owned();
    text.push_str(&" ".repeat(total - text.len()));
    text
}

#[test]
fn a_version_0_file_is_migrated_only_up_to_32_mib() {
    let limit = 32 * 1024 * 1024;
    assert_eq!(load_text(&padded_old_file(limit)), "ok");
    let refused = load_text(&padded_old_file(limit + 1));
    assert!(refused.starts_with("Migration { from: 0,"), "{refused}");
}

#[test]
fn the_point_counts_are_checked_over_every_lane_before_any_row_is_checked() {
    let load = |lanes: &[String]| load_text(&lanes_text(lanes, 200));
    assert_eq!(
        load(&[lane_json(10, GAIN, &rows(MAX_POINTS_PER_LANE))]),
        "ok"
    );
    for count in [MAX_POINTS_PER_LANE + 1, 1_000_000] {
        assert_eq!(
            load(&[lane_json(10, GAIN, &rows(count))]),
            PER_LANE,
            "{count}"
        );
    }
    let broken = lane_json(10, GAIN, &rows(1_000_000))
        .replace("[1,0.5,0],[2,0.5,0]", "[2,0.5,0],[1,0.5,0]")
        .replace("[999999,0.5,0]", "[999999,0.5,9]");
    assert_eq!(load(&[broken]), PER_LANE);
    let small = lane_json(10, GAIN, &rows(1));
    let over = lane_json(
        11,
        GAIN,
        &format!("{},[9999999,0.5,9]", rows(MAX_POINTS_PER_LANE + 1)),
    );
    assert_eq!(load(&[small.clone(), over.clone()]), PER_LANE);
    assert_eq!(load(&[over, small]), PER_LANE);
    let full = vec!["[1,0,0]"; MAX_POINTS_PER_LANE].join(",");
    let lanes: Vec<String> = (10..72).map(|id| lane_json(id, GAIN, &full)).collect();
    assert_eq!(load(&lanes), "LimitExceeded(\"points per project\")");
}

#[test]
fn the_lane_count_cap_is_exact_in_the_loader_and_in_the_command() {
    let build = |count: u64, last: &str| {
        let mut lanes: Vec<String> = (100..99 + count)
            .map(|id| lane_json(id, GAIN, ""))
            .collect();
        lanes.push(lane_json(99 + count, last, ""));
        lanes_text(&lanes, 105 + count)
    };
    let (max, cap) = (MAX_LANES as u64, "LimitExceeded(\"lanes\")");
    let bad_key = "{\"param\":{\"device\":3,\"key\":\"bad key!\"}}";
    assert_eq!(load_text(&build(max + 1, bad_key)), cap);
    let mut project = open_from_string(&build(max, GAIN)).unwrap();
    assert_eq!(project.lanes().len(), MAX_LANES);
    validate_project(&project).unwrap();
    let before = project.next_id();
    assert_eq!(
        format!(
            "{:?}",
            project
                .apply(add(Target::Gain(TrackId(1)), &[]))
                .unwrap_err()
        ),
        cap
    );
    assert_eq!(project.next_id(), before);
    let removal = project.apply(remove(100)).unwrap();
    project.apply(add(Target::Gain(TrackId(1)), &[])).unwrap();
    let full = project.snapshot();
    assert_eq!(
        format!("{:?}", removal.undo(&mut project).unwrap_err()),
        cap
    );
    assert!(project == full);
}

#[test]
fn every_truncation_of_the_golden_is_an_error_except_dropping_the_final_newline() {
    for end in (0..V2_LANES.len()).filter(|&end| V2_LANES.is_char_boundary(end)) {
        let got = load_text(&V2_LANES[..end]);
        assert_eq!(got == "ok", end == V2_LANES.len() - 1, "truncated at {end}");
    }
}

#[test]
fn seeded_mutations_of_the_golden_never_panic_and_a_loaded_result_always_validates() {
    let mut random = SplitMix64(0xB1A5_0001);
    let alphabet = b"0123456789-+.eE[]{}\",: nulltrfas";
    let (mut loaded, mut refused) = (0, 0);
    for _ in 0..3_000 {
        let mut mutated = V2_LANES.as_bytes().to_vec();
        for _ in 0..1 + random.below(3) {
            let at = random.below(mutated.len());
            match random.below(4) {
                0 => mutated[at] = alphabet[random.below(alphabet.len())],
                1 => _ = mutated.remove(at),
                2 => mutated.insert(at, alphabet[random.below(alphabet.len())]),
                _ => drop(mutated.splice(
                    at..at,
                    mutated[at..(at + random.below(40)).min(mutated.len())].to_vec(),
                )),
            }
        }
        match load_text(&String::from_utf8_lossy(&mutated)).as_str() {
            "ok" => loaded += 1,
            _ => refused += 1,
        }
    }
    assert!(loaded > 50 && refused > 1_000, "{loaded} {refused}");
}
