mod common;
#[path = "common/full.rs"]
mod full;
#[path = "common/open.rs"]
mod open;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use common::TestDirectory;
use full::full_project;
use open::open_from_string;
use purloom_core::{
    open_project, required_reader, save_atomic, save_atomic_overwriting_newer, save_to_string,
    Error, InvariantViolation, Project,
};
use serde_json::{json, Value};

const V1_FULL: &str = include_str!("golden/v1_full.purloom");
const V0_BASIC: &str = include_str!("golden/v0_basic.purloom");

const LEVELS: [&str; 10] = [
    "",
    "/tempo_map",
    "/tempo_map/changes/0",
    "/meter_map/0",
    "/loop_range",
    "/assets/0",
    "/tracks/0",
    "/tracks/0/mix",
    "/tracks/0/devices/0",
    "/clips/0",
];

fn full_json() -> Value {
    serde_json::from_str(V1_FULL).unwrap()
}

fn future(version: u64, min_reader: u64) -> Value {
    let mut value = full_json();
    value["version"] = json!(version);
    value["min_reader"] = json!(min_reader);
    value
}

fn load(value: &Value) -> Result<Project, Error> {
    open_from_string(&value.to_string())
}

fn with_unknown_fields(mut value: Value) -> Value {
    let extras = [
        json!("text"),
        json!(1),
        json!({ "nested": [1, { "deeper": null }] }),
        json!([true, "x"]),
        Value::Null,
    ];
    for level in LEVELS {
        let object = value.pointer_mut(level).unwrap().as_object_mut().unwrap();
        for (index, extra) in extras.iter().enumerate() {
            object.insert(format!("future_field_{index}"), extra.clone());
        }
    }
    value
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn directory_entries(path: &Path) -> Vec<OsString> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    entries
}

#[test]
fn a_newer_file_with_a_compatible_min_reader_loads_like_its_version_one_form() {
    let expected = open_from_string(V1_FULL).unwrap();
    for (version, min_reader) in [(2, 1), (3, 1), (17, 1), (u64::MAX, 1), (2, 2), (9, 2)] {
        let plain = load(&future(version, min_reader)).unwrap();
        assert_eq!(plain, expected, "version {version}");
        let extended = load(&with_unknown_fields(future(version, min_reader))).unwrap();
        assert_eq!(extended, expected, "version {version} with unknown fields");
        assert_eq!(save_to_string(&extended), V1_FULL);
    }
    let written: Value = serde_json::from_str(&save_to_string(&expected)).unwrap();
    assert_eq!(written["version"], required_reader(&expected));
    assert_eq!(written["min_reader"], required_reader(&expected));
}

#[test]
fn unknown_fields_are_ignored_one_level_at_a_time() {
    let expected = open_from_string(V1_FULL).unwrap();
    for level in LEVELS {
        let mut value = future(2, 1);
        value
            .pointer_mut(level)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("added_later".into(), json!({ "any": ["shape", 1, null] }));
        assert_eq!(load(&value).unwrap(), expected, "level {level:?}");
    }
}

#[test]
fn free_form_parameter_keys_are_data_and_survive_in_a_newer_file() {
    let mut value = future(2, 1);
    value["tracks"][0]["devices"][0]["params"]["from_the_future"] = json!(0.625);
    let loaded = load(&value).unwrap();
    let params = &loaded.tracks()[0].devices[0].params;
    assert_eq!(params.len(), 2);
    let kept = params
        .iter()
        .find(|(key, _)| key.as_str() == "from_the_future")
        .unwrap();
    assert_eq!(*kept.1, 0.625);
    assert!(save_to_string(&loaded).contains("\"from_the_future\": 0.625"));
}

#[test]
fn a_newer_file_must_still_satisfy_every_rule_this_reader_knows() {
    for pointer in [
        "/preferred_sample_rate",
        "/next_id",
        "/tempo_map",
        "/tempo_map/initial_milli_bpm",
        "/tempo_map/changes",
        "/meter_map",
        "/assets",
        "/tracks",
        "/clips",
        "/assets/0/sample_rate",
        "/tracks/0/mix",
        "/tracks/0/mix/gain",
        "/tracks/0/devices",
        "/tracks/0/devices/0/kind",
        "/tracks/0/devices/0/params",
        "/clips/0/source_frames",
        "/loop_range/start",
        "/loop_range/end",
    ] {
        let mut value = future(2, 1);
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        value
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(
            matches!(load(&value), Err(Error::InvalidJson(_))),
            "missing {pointer}"
        );
    }
    let mut value = future(2, 1);
    value["clips"][0]["start"] = json!("soon");
    assert!(matches!(load(&value), Err(Error::InvalidJson(_))));

    let mut value = future(2, 1);
    value["assets"][0]["sample_rate"] = json!(7_999);
    assert!(matches!(
        load(&value),
        Err(Error::InvariantViolation(InvariantViolation::SampleRate))
    ));
    let mut value = future(2, 1);
    value["clips"][1]["id"] = json!(5);
    assert!(matches!(load(&value), Err(Error::DuplicateId { id: 5 })));
    let mut value = future(2, 1);
    value["clips"][0]["source_frames"] = json!(88_201);
    assert!(matches!(
        load(&value),
        Err(Error::InvariantViolation(InvariantViolation::SourceRange))
    ));
    let mut value = future(2, 1);
    value["loop_range"]["end"] = value["loop_range"]["start"].clone();
    assert!(matches!(
        load(&value),
        Err(Error::InvariantViolation(InvariantViolation::LoopRange))
    ));
}

#[test]
fn min_reader_is_required_for_a_newer_file_and_may_not_be_zero() {
    let mut value = future(2, 1);
    value.as_object_mut().unwrap().remove("min_reader");
    assert!(matches!(load(&value), Err(Error::InvalidJson(_))));
    for (version, min_reader) in [(1, 0), (2, 0), (9, 0), (1, 2)] {
        assert!(matches!(
            load(&future(version, min_reader)),
            Err(Error::InvariantViolation(InvariantViolation::MinReader))
        ));
    }
    let mut value = full_json();
    value.as_object_mut().unwrap().remove("min_reader");
    assert!(matches!(load(&value), Err(Error::InvalidJson(_))));
}

#[test]
fn a_file_needing_a_newer_reader_is_refused_before_its_structure_is_looked_at() {
    let too_new = purloom_core::SAVED_INSERT_READER_VERSION + 1;
    for (version, min_reader) in [
        (too_new + 1, too_new),
        (too_new, too_new),
        (1, too_new),
        (2, too_new + 1),
        (u64::MAX, u64::MAX),
    ] {
        let mut value = future(version, min_reader);
        value["assets"] = json!("not even a list any more");
        value["clips"] = Value::Null;
        assert!(
            matches!(
                load(&value),
                Err(Error::UnsupportedVersion { version: found }) if found == version.max(min_reader)
            ),
            "version {version}, min_reader {min_reader}"
        );
    }
}

#[test]
fn version_one_rejects_unknown_fields_at_every_level() {
    assert!(load(&full_json()).is_ok());
    for level in LEVELS {
        let mut value = full_json();
        value
            .pointer_mut(level)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("surprise".into(), json!(1));
        assert!(
            matches!(load(&value), Err(Error::InvalidJson(_))),
            "level {level:?}"
        );
    }
}

#[test]
fn the_format_name_is_checked_before_any_version_logic() {
    for (version, min_reader) in [(1, 1), (2, 1), (99, 99), (0, 0)] {
        let mut value = future(version, min_reader);
        value["format"] = json!("other-project");
        assert!(
            matches!(load(&value), Err(Error::InvalidFormat { found }) if found == "other-project")
        );
    }
    let mut value = full_json();
    value.as_object_mut().unwrap().remove("format");
    assert!(matches!(load(&value), Err(Error::InvalidJson(_))));
}

#[test]
fn version_and_min_reader_must_be_unsigned_integers() {
    for field in ["version", "min_reader"] {
        for invalid in [
            json!("1"),
            json!(1.5),
            json!(-1),
            json!(null),
            json!(true),
            json!([1]),
        ] {
            let mut value = full_json();
            value[field] = invalid.clone();
            assert!(
                matches!(load(&value), Err(Error::InvalidJson(_))),
                "{field} = {invalid}"
            );
        }
    }
}

fn newer_file_text() -> String {
    serde_json::to_string_pretty(&with_unknown_fields(future(2, 1))).unwrap()
}

#[test]
fn save_atomic_refuses_to_replace_a_file_from_a_newer_version() {
    for (version, min_reader, required) in
        [(2, 1, 2), (2, 2, 2), (11, 11, 11), (12, 12, 12), (3, 5, 5)]
    {
        let directory = TestDirectory::new();
        let path = directory.path().join("project.purloom");
        let mut value = with_unknown_fields(future(version, min_reader));
        value["extra_state"] = json!({ "precious": true });
        let newer = serde_json::to_string_pretty(&value).unwrap();
        fs::write(&path, &newer).unwrap();

        assert!(matches!(
            save_atomic(&full_project(), &path),
            Err(Error::FileIsNewer { version: found }) if found == required
        ));

        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
        assert_eq!(
            directory_entries(directory.path()),
            [OsString::from("project.purloom")]
        );
    }
}

#[test]
fn saving_over_a_newer_file_succeeds_only_when_explicitly_allowed_and_keeps_a_backup() {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    let newer = newer_file_text();
    fs::write(&path, &newer).unwrap();

    save_atomic_overwriting_newer(&full_project(), &path).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), V1_FULL);
    assert_eq!(fs::read_to_string(suffixed(&path, ".bak")).unwrap(), newer);
    assert_eq!(open_project(&path).unwrap().project, full_project());
}

#[test]
fn save_atomic_replaces_files_that_are_not_newer() {
    let older = serde_json::to_string_pretty(&json!({
        "format": "other-tool",
        "version": 99,
        "min_reader": 99
    }))
    .unwrap();
    let contents = [
        V0_BASIC.to_owned(),
        V1_FULL.replace("\"min_reader\": 1", "\"min_reader\": 1 "),
        String::new(),
        "not json at all".to_owned(),
        "[1, 2, 3]".to_owned(),
        "{\"format\": \"purloom-project\"}".to_owned(),
        older,
    ];
    for (index, existing) in contents.into_iter().enumerate() {
        let directory = TestDirectory::new();
        let path = directory.path().join("project.purloom");
        fs::write(&path, &existing).unwrap();
        save_atomic(&full_project(), &path).unwrap_or_else(|error| panic!("case {index}: {error}"));
        assert_eq!(fs::read_to_string(&path).unwrap(), V1_FULL, "case {index}");
        assert_eq!(
            fs::read_to_string(suffixed(&path, ".bak")).unwrap(),
            existing,
            "case {index}"
        );
    }
}

#[test]
fn saving_to_a_new_path_needs_no_previous_file() {
    let directory = TestDirectory::new();
    let path = directory.path().join("fresh.purloom");
    save_atomic(&full_project(), &path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), V1_FULL);
    assert_eq!(
        directory_entries(directory.path()),
        [OsString::from("fresh.purloom")]
    );
}
