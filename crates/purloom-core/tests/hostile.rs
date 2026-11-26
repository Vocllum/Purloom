mod common;
#[path = "common/naive.rs"]
mod naive;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use common::TestDirectory;
use naive::Model;
use purloom_core::{open_project, save_to_string, ClipId, EdgeFades, Error, Project, Tick};
use serde_json::{json, Value};

const V0_BASIC: &str = include_str!("golden/v0_basic.purloom");
const V1_BASIC: &str = include_str!("golden/v1_basic.purloom");
const V1_FULL: &str = include_str!("golden/v1_full.purloom");
const V7_EDGE_FADES: &str = include_str!("golden/v7_edge_fades.purloom");
const SEEDS: [&str; 4] = [V0_BASIC, V1_BASIC, V1_FULL, V7_EDGE_FADES];

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn choose(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }
}

struct Loader {
    _directory: TestDirectory,
    path: PathBuf,
    accepted: usize,
    rejected: usize,
    kinds: BTreeSet<String>,
}

fn kind_of(error: &Error) -> String {
    match error {
        Error::InvariantViolation(violation) => format!("{violation:?}"),
        other => format!("{other:?}")
            .split(['(', ' ', '{'])
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

impl Loader {
    fn new() -> Self {
        let directory = TestDirectory::new();
        let path = directory.path().join("project.purloom");
        Self {
            _directory: directory,
            path,
            accepted: 0,
            rejected: 0,
            kinds: BTreeSet::new(),
        }
    }

    fn load(&self, bytes: &[u8]) -> Result<Project, Error> {
        fs::write(&self.path, bytes)?;
        open_project(&self.path).map(|opened| opened.project)
    }

    fn exercise(&mut self, bytes: &[u8]) -> Option<Project> {
        match self.load(bytes) {
            Ok(project) => {
                self.accepted += 1;
                self.assert_canonical(&project);
                Some(project)
            }
            Err(error) => {
                self.rejected += 1;
                self.kinds.insert(kind_of(&error));
                None
            }
        }
    }

    fn assert_canonical(&self, project: &Project) {
        let saved = save_to_string(project);
        let again = self
            .load(saved.as_bytes())
            .expect("a saved project must load again");
        assert_eq!(&again, project);
        assert_eq!(save_to_string(&again), saved);
        let model = Model::from_project(project);
        if project.edge_fades() == EdgeFades::LEGACY {
            assert_eq!(model.render(), saved);
        }
        for placement in model.placements() {
            assert_eq!(
                project.clip_end(ClipId(placement.id)),
                Some(Tick(placement.end))
            );
        }
        for track in project.tracks() {
            let all: Vec<_> = project
                .visible_clips(track.id, Tick(i64::MIN), Tick(i64::MAX))
                .iter()
                .map(|clip| clip.id)
                .collect();
            let on_track: Vec<_> = project
                .clips_on_track(track.id)
                .map(|clip| clip.id)
                .collect();
            assert_eq!(all, on_track);
        }
    }
}

fn pool() -> Vec<Value> {
    vec![
        json!(null),
        json!(true),
        json!(false),
        json!(0),
        json!(1),
        json!(-1),
        json!(2),
        json!(127),
        json!(128),
        json!(255),
        json!(256),
        json!(65_535),
        json!(65_536),
        json!(2_147_483_647_i64),
        json!(2_147_483_648_i64),
        json!(4_294_967_295_u64),
        json!(4_294_967_296_u64),
        json!((1_i64 << 53) - 1),
        json!(1_i64 << 53),
        json!((1_i64 << 53) + 1),
        json!(i64::MAX),
        json!(i64::MIN),
        json!(u64::MAX),
        json!(0.0),
        json!(-0.0),
        json!(0.5),
        json!(1.0),
        json!(-1.0),
        json!(4.0),
        json!(4.000_000_5),
        json!(1e-320),
        json!(1e308),
        json!(""),
        json!("a"),
        json!("A".repeat(300)),
        json!("é"),
        json!("CON"),
        json!("a/b"),
        json!("../x"),
        json!("a b"),
        json!("f".repeat(64)),
        json!("F".repeat(64)),
        json!("g".repeat(64)),
        json!([]),
        json!({}),
        json!([1, 2, 3]),
        json!({ "k": 1 }),
    ]
}

fn byte_mutation(random: &mut SplitMix64, seed: &str) -> Vec<u8> {
    let mut bytes = seed.as_bytes().to_vec();
    for _ in 0..1 + random.choose(4) {
        if bytes.is_empty() {
            break;
        }
        let at = random.choose(bytes.len());
        match random.choose(9) {
            0 => bytes[at] ^= 1 << random.choose(8),
            1 => bytes[at] = random.next() as u8,
            2 => {
                let end = (at + 1 + random.choose(8)).min(bytes.len());
                bytes.drain(at..end);
            }
            3 => {
                let end = (at + 1 + random.choose(16)).min(bytes.len());
                let copy = bytes[at..end].to_vec();
                bytes.splice(at..at, copy);
            }
            4 => {
                let inserted: Vec<u8> = (0..1 + random.choose(6))
                    .map(|_| random.next() as u8)
                    .collect();
                bytes.splice(at..at, inserted);
            }
            5 => bytes.truncate(at),
            6 => {
                let other = random.choose(bytes.len());
                bytes.swap(at, other);
            }
            7 => {
                let digits: &[u8] = [
                    b"0".as_slice(),
                    b"1",
                    b"-1",
                    b"9007199254740993",
                    b"9223372036854775807",
                    b"18446744073709551616",
                    b"0.5",
                    b"1e999",
                    b"-0.0",
                ][random.choose(9)];
                if let Some(position) = bytes[at..].iter().position(u8::is_ascii_digit) {
                    let start = at + position;
                    let end = start
                        + bytes[start..]
                            .iter()
                            .take_while(|byte| byte.is_ascii_digit())
                            .count();
                    bytes.splice(start..end, digits.iter().copied());
                }
            }
            _ => {
                let punctuation = b"{}[]\",:-.0123456789 \n";
                bytes[at] = punctuation[random.choose(punctuation.len())];
            }
        }
    }
    bytes
}

fn pointers(value: &Value, prefix: &str, output: &mut Vec<String>) {
    output.push(prefix.to_owned());
    match value {
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                pointers(item, &format!("{prefix}/{index}"), output);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                pointers(item, &format!("{prefix}/{key}"), output);
            }
        }
        _ => {}
    }
}

fn structural_mutation(random: &mut SplitMix64, seed: &str, pool: &[Value]) -> Vec<u8> {
    let mut value: Value = serde_json::from_str(seed).unwrap();
    for _ in 0..1 + random.choose(3) {
        let mut all = Vec::new();
        pointers(&value, "", &mut all);
        let pointer = all[random.choose(all.len())].clone();
        let replacement = pool[random.choose(pool.len())].clone();
        let Some((parent, key)) = pointer.rsplit_once('/') else {
            value = replacement;
            continue;
        };
        let operation = random.choose(6);
        let Some(parent) = value.pointer_mut(parent) else {
            continue;
        };
        match (operation, parent) {
            (0..=2, Value::Object(map)) => {
                map.insert(key.to_owned(), replacement);
            }
            (0..=2, Value::Array(items)) => {
                if let Some(slot) = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get_mut(index))
                {
                    *slot = replacement;
                }
            }
            (3, Value::Object(map)) => {
                map.remove(key);
            }
            (3, Value::Array(items)) => {
                if let Ok(index) = key.parse::<usize>() {
                    if index < items.len() {
                        items.remove(index);
                    }
                }
            }
            (4, Value::Array(items)) => {
                if let Some(copy) = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get(index))
                    .cloned()
                {
                    items.push(copy);
                }
            }
            (4, Value::Object(map)) => {
                if let Some(entry) = map.remove(key) {
                    map.insert(format!("{key}_renamed"), entry);
                }
            }
            (_, Value::Array(items)) => {
                items.reverse();
            }
            (_, Value::Object(map)) => {
                map.insert(format!("{key}_extra"), replacement);
            }
            _ => {}
        }
    }
    serde_json::to_vec_pretty(&value).unwrap()
}

#[test]
fn random_garbage_is_rejected_without_panicking() {
    let mut loader = Loader::new();
    let mut random = SplitMix64(0x6a7b_a9e0_0001);
    let alphabet = b"{}[]\",:-.0123456789 \ntruefalsnu\\/abcdefg";
    for _ in 0..3_000 {
        let length = random.choose(300);
        let bytes: Vec<u8> = (0..length)
            .map(|_| {
                if random.choose(3) == 0 {
                    random.next() as u8
                } else {
                    alphabet[random.choose(alphabet.len())]
                }
            })
            .collect();
        assert!(loader.exercise(&bytes).is_none());
    }
    for text in [
        "",
        " ",
        "null",
        "true",
        "0",
        "\"purloom-project\"",
        "[]",
        "{}",
        "{\"format\":\"purloom-project\"}",
        "{\"format\":\"purloom-project\",\"version\":1}",
        "{\"format\":\"purloom-project\",\"version\":1,\"min_reader\":1}",
        "\u{feff}{}",
    ] {
        assert!(loader.exercise(text.as_bytes()).is_none(), "{text:?}");
    }
    for bytes in [
        &[0xff_u8, 0xfe, 0x00][..],
        b"\x80",
        b"{\"format\":\"\xc3\x28\"}",
    ] {
        assert!(matches!(
            loader.load(bytes),
            Err(Error::Io(_) | Error::InvalidJson(_))
        ));
    }
}

#[test]
fn byte_mutations_of_the_golden_files_never_panic_and_accepted_files_are_canonical() {
    let mut loader = Loader::new();
    let mut random = SplitMix64(0xb17e_f11b_0002);
    for round in 0..6_000 {
        let seed = SEEDS[round % SEEDS.len()];
        let bytes = byte_mutation(&mut random, seed);
        loader.exercise(&bytes);
    }
    assert!(loader.accepted >= 60, "accepted {}", loader.accepted);
    assert!(loader.rejected >= 2_000, "rejected {}", loader.rejected);
    assert!(loader.kinds.len() >= 15, "{:?}", loader.kinds);
}

#[test]
fn structural_mutations_of_the_golden_files_never_panic_and_accepted_files_are_canonical() {
    let mut loader = Loader::new();
    let mut random = SplitMix64(0x0005_72c7_0003);
    let pool = pool();
    for round in 0..6_000 {
        let seed = SEEDS[round % SEEDS.len()];
        let bytes = structural_mutation(&mut random, seed, &pool);
        loader.exercise(&bytes);
    }
    assert!(loader.accepted >= 60, "accepted {}", loader.accepted);
    assert!(loader.rejected >= 2_000, "rejected {}", loader.rejected);
    assert!(loader.kinds.len() >= 15, "{:?}", loader.kinds);
}

#[test]
fn every_truncation_of_a_golden_file_is_an_error_except_dropping_the_final_newline() {
    let mut loader = Loader::new();
    for seed in SEEDS {
        let bytes = seed.as_bytes();
        for length in 0..bytes.len() - 1 {
            assert!(
                loader.exercise(&bytes[..length]).is_none(),
                "prefix of {length} bytes of a {}-byte file",
                bytes.len()
            );
        }
        let without_newline = &bytes[..bytes.len() - 1];
        let loaded = loader
            .exercise(without_newline)
            .expect("complete JSON loads");
        assert_eq!(loaded, loader.exercise(bytes).unwrap());
    }
}

#[test]
fn single_byte_deletions_and_substitutions_of_the_golden_files_are_safe() {
    let mut loader = Loader::new();
    for (seed, stride) in [
        (V0_BASIC, 1),
        (V1_BASIC, 1),
        (V1_FULL, 3),
        (V7_EDGE_FADES, 1),
    ] {
        let bytes = seed.as_bytes();
        for at in (0..bytes.len()).step_by(stride) {
            let mut deleted = bytes.to_vec();
            deleted.remove(at);
            loader.exercise(&deleted);
            for replacement in [b'0', b'9', b'-', b'"', b'x'] {
                if bytes[at] != replacement {
                    let mut changed = bytes.to_vec();
                    changed[at] = replacement;
                    loader.exercise(&changed);
                }
            }
        }
    }
    assert!(loader.accepted > 0 && loader.rejected > 0);
}

#[test]
fn deeply_nested_json_is_rejected_without_overflowing_the_stack() {
    let mut loader = Loader::new();
    let depth = 200_000;
    let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(loader.exercise(nested.as_bytes()).is_none());
    for version in [1, 2] {
        let hidden = format!(
            "{{\"format\":\"purloom-project\",\"version\":{version},\"min_reader\":1,\"future\":{nested}}}"
        );
        assert!(
            loader.exercise(hidden.as_bytes()).is_none(),
            "version {version}"
        );
    }
    let objects = format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth));
    assert!(loader.exercise(objects.as_bytes()).is_none());
}

#[test]
fn huge_numbers_and_strings_are_rejected_cheaply() {
    let mut loader = Loader::new();
    let mut value: Value = serde_json::from_str(V1_BASIC).unwrap();
    value["assets"][0]["rel_path"] = json!("a".repeat(5_000_000));
    assert!(loader.exercise(value.to_string().as_bytes()).is_none());
    for number in [
        "1e999",
        "-1e999",
        "123456789012345678901234567890",
        "1e-999999",
    ] {
        let text = V1_BASIC.replace("\"frames\": 96000", &format!("\"frames\": {number}"));
        assert!(loader.exercise(text.as_bytes()).is_none(), "{number}");
    }
    let text = V1_BASIC.replace("\"gain\": 1.0", "\"gain\": 1e999");
    assert!(loader.exercise(text.as_bytes()).is_none());
}
