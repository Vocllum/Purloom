mod common;
mod suite_common;
mod suite_data;

use std::fs;

use common::TestDirectory;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;
use suite_data::*;

const CAP: usize = 16 * 1024 * 1024;

fn single(id: u64, def: u64) -> Value {
    let mut node =
        json!({ "id": id, "kind": "osc", "module_version": 1, "enabled": true, "params": {} });
    if def != 0 {
        node["def"] = json!(def);
    }
    let mut value = suite_golden();
    value["suite"] = json!({ "nodes": [node] });
    value["renames"] = json!([]);
    value
}

fn with_nodes(nodes: Vec<Device>) -> SuiteDef {
    SuiteDef {
        suite: SuiteInit(Suite {
            nodes,
            ..Suite::default()
        }),
        ..def()
    }
}

#[test]
fn a_template_node_needs_a_nonzero_def_or_a_nonzero_id() {
    let refused = "LimitExceeded(\"template node id\")";
    assert_eq!(failure(load(&single(0, 0))), refused);
    assert!(load(&single(0, 5)).is_ok());
    assert!(load(&single(1, 0)).is_ok());
    let directory = TestDirectory::new();
    let path = directory.path().join("zero.json");
    let nested = [leaf(0, "osc", &[]), suite_node(1, flat(&[0]))];
    for nodes in [vec![nested[0].clone()], vec![nested[1].clone()]] {
        let error = save_suite(&with_nodes(nodes), &path).unwrap_err();
        assert_eq!(format!("{error:?}"), refused);
        assert!(!path.exists());
    }
}

#[test]
fn saving_over_a_suite_file_of_a_newer_version_is_refused_and_other_targets_are_overwritten() {
    let directory = TestDirectory::new();
    let path = directory.path().join("synth.json");
    for (version, min_reader) in [(2_u64, 1_u64), (1, 2), (7, 7)] {
        let mut newer = suite_golden();
        newer["version"] = json!(version);
        newer["min_reader"] = json!(min_reader);
        newer["future"] = json!([1]);
        let text = newer.to_string();
        fs::write(&path, &text).unwrap();
        let before = entries(directory.path());
        let error = save_suite(&def(), &path).unwrap_err();
        let required = version.max(min_reader);
        assert!(matches!(error, Error::FileIsNewer { version: found } if found == required));
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(entries(directory.path()), before);
    }
    let (with_suite, _, _, _) = project_with_synth();
    assert_eq!(required_reader(&with_suite), 2);
    let others = [
        save_to_string(&Project::new()),
        save_to_string(&with_suite),
        "not json".to_owned(),
        GOLDEN.to_owned(),
        String::new(),
    ];
    for other in &others {
        fs::write(&path, other).unwrap();
        save_suite(&def(), &path).unwrap();
        assert_eq!(load_suite(&path).unwrap(), def());
    }
}

#[test]
fn a_suite_file_is_capped_at_sixteen_mebibytes_when_read_from_text_from_disk_and_written() {
    let size = "LimitExceeded(\"suite file bytes\")";
    let padded = |total: usize| format!("{GOLDEN}{}", " ".repeat(total - GOLDEN.len()));
    assert_eq!(load_suite_from_str(&padded(CAP)).unwrap(), def());
    assert_eq!(failure(load_suite_from_str(&padded(CAP + 1))), size);
    let directory = TestDirectory::new();
    let path = directory.path().join("big.json");
    let file = fs::File::create(&path).unwrap();
    file.set_len(CAP as u64).unwrap();
    assert!(matches!(load_suite(&path), Err(Error::InvalidJson(_))));
    file.set_len(CAP as u64 + 1).unwrap();
    let error = load_suite(&path).unwrap_err();
    assert_eq!(format!("{error:?}"), size);
    let error = save_suite(&def(), &path).unwrap_err();
    assert_eq!(format!("{error:?}"), size);
    assert_eq!(fs::metadata(&path).unwrap().len(), CAP as u64 + 1);
    let panels = |first: u64| {
        (0..8)
            .map(|index| panel(first + index, "p", &[], json!("a".repeat(250_000))))
            .collect::<Vec<_>>()
    };
    let heavy = SuiteDef {
        suite: SuiteInit(Suite {
            nodes: (1..=10)
                .map(|id| {
                    suite_node(
                        id,
                        Suite {
                            panels: panels(100 * id),
                            ..Suite::default()
                        },
                    )
                })
                .collect(),
            ..Suite::default()
        }),
        ..def()
    };
    let target = directory.path().join("heavy.json");
    let error = save_suite(&heavy, &target).unwrap_err();
    assert_eq!(format!("{error:?}"), size);
    assert!(!target.exists());
}

#[test]
fn an_unknown_key_is_refused_at_this_version_and_pruned_in_a_newer_one_at_each_level_alone() {
    let mut root = suite_golden();
    root["future"] = json!({ "deep": [1] });
    let mut row = suite_golden();
    row["renames"][0]["note"] = json!("x");
    for (name, unknown, mut value) in [("root", "future", root), ("rename row", "note", row)] {
        let text = failure(load(&value));
        assert!(text.starts_with("InvalidJson("), "{name}: {text}");
        assert!(
            text.contains(&format!("unknown field `{unknown}`")),
            "{name}: {text}"
        );
        value["version"] = json!(2);
        assert_eq!(load(&value).unwrap(), def(), "{name}");
    }
}

#[test]
fn every_truncation_of_the_golden_is_an_error_except_dropping_the_final_newline() {
    for end in 0..GOLDEN.len() {
        if !GOLDEN.is_char_boundary(end) {
            continue;
        }
        let loaded = load_suite_from_str(&GOLDEN[..end]);
        assert_eq!(loaded.is_ok(), end == GOLDEN.len() - 1, "{end}");
    }
}

#[test]
fn seeded_byte_mutations_of_the_golden_never_panic_and_a_loaded_suite_is_accepted_by_a_project() {
    let mut random = SplitMix64(0x5EED_0002);
    let alphabet = b"0123456789abcxyz{}[]\",:-. \n\\";
    let mut loaded = 0;
    for _ in 0..3_000 {
        let mut mutated = GOLDEN.as_bytes().to_vec();
        for _ in 0..1 + random.below(3) {
            let at = random.below(mutated.len());
            mutated[at] = alphabet[random.below(alphabet.len())];
        }
        let Ok(text) = String::from_utf8(mutated) else {
            continue;
        };
        if let Ok(found) = load_suite_from_str(&text) {
            loaded += 1;
            let mut project = Project::new();
            let track = project.add_track("T").unwrap();
            let command = add_suite(track, 0, found.suite.0);
            History::new().do_(&mut project, command).unwrap();
            validate_project(&project).unwrap();
        }
    }
    assert!(loaded > 0);
}

fn filled(spare: usize) -> SuiteDef {
    let panels = |id: u64| {
        (0..8)
            .map(|index| {
                let length = if id == 1 && index == 0 {
                    spare
                } else {
                    210_000
                };
                panel(100 * id + index, "p", &[], json!("a".repeat(length)))
            })
            .collect::<Vec<_>>()
    };
    let node = |id: u64| {
        let suite = Suite {
            panels: panels(id),
            ..Suite::default()
        };
        suite_node(id, suite)
    };
    SuiteDef {
        suite: SuiteInit(Suite {
            nodes: (1..=10).map(node).collect(),
            ..Suite::default()
        }),
        ..def()
    }
}

#[test]
fn a_suite_file_of_exactly_the_cap_is_written_and_read_back_and_one_byte_more_is_refused() {
    let directory = TestDirectory::new();
    let path = directory.path().join("cap.json");
    save_suite(&filled(0), &path).unwrap();
    let spare = CAP - fs::metadata(&path).unwrap().len() as usize;
    assert!(spare <= 262_142);
    let exact = filled(spare);
    save_suite(&exact, &path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), CAP as u64);
    assert_eq!(load_suite(&path).unwrap(), exact);
    let error = save_suite(&filled(spare + 1), &path).unwrap_err();
    assert_eq!(format!("{error:?}"), "LimitExceeded(\"suite file bytes\")");
    assert_eq!(fs::metadata(&path).unwrap().len(), CAP as u64);
}

#[test]
fn an_oversized_file_is_refused_by_its_length_before_it_is_read_as_text() {
    let directory = TestDirectory::new();
    let path = directory.path().join("binary.json");
    fs::write(&path, vec![0xFF_u8; CAP + 1]).unwrap();
    let error = load_suite(&path).unwrap_err();
    assert_eq!(format!("{error:?}"), "LimitExceeded(\"suite file bytes\")");
    fs::write(&path, vec![0xFF_u8; CAP]).unwrap();
    assert!(matches!(load_suite(&path), Err(Error::Io(_))));
}
