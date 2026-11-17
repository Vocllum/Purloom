use std::fs;
use std::path::{Path, PathBuf};

use super::{corpus, payload, MIB};
use crate::tree_cost::{check, check_blob_trees, estimate, estimate_blobs};
use crate::Error;

#[test]
#[rustfmt::skip]
fn the_blob_estimate_counts_only_what_sits_under_a_blob_key() {
    let cases: [(&str, u64); 15] = [
        ("{\"a\":[1,2,3,4,5]}", 0),
        ("{\"blob\":[1]}", 128),
        ("{\"blob\":{\"x\":1}}", 633),
        ("{\"blob\":\"abc\"}", 3),
        ("{\"blob\":7,\"a\":[1]}", 0),
        ("{ \"blob\" \n:\t[1] }", 128),
        ("{\"bl\\u006fb\":[1]}", 128 + 18),
        ("{\"a\\nb\":[1]}", 128 + 8),
        ("[\"blob\",[1]]", 0),
        ("{\"blobs\":[1],\"Blob\":[1],\"blo\":[1]}", 0),
        ("{\"blob\":{\"blob\":[1]}}", 632 + 4 + 128),
        ("[{\"blob\":[1]},{\"blob\":[1,2,3,4,5]}]", 128 + 256),
        ("{\"blob\":[[1],[", 128 + 128),
        ("{\"blob\":[1.5]}", 128 + 4_096),
        ("{\"a\":1.5}", 4_096),
    ];
    for (text, expected) in cases {
        assert_eq!(estimate_blobs(text), expected, "{text}");
    }
}

#[test]
fn the_blob_estimate_of_a_wrapped_text_is_the_file_estimate_of_the_text() {
    for (name, text, _) in corpus() {
        let wrapped = format!("{{\"blob\":{text}}}");
        assert_eq!(estimate_blobs(&wrapped), estimate(&text), "{name}");
    }
}

fn is_value_field(line: &str) -> bool {
    line.ends_with(',')
        && line.contains(": ")
        && !line.contains(['(', '|', '=', '&'])
        && line
            .split(|character: char| !character.is_alphanumeric() && character != '_')
            .any(|word| word == "Value")
}

fn value_fields(dir: &Path) -> Vec<(String, String)> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    let mut fields = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if path.is_dir() && name != "tests" {
            fields.extend(value_fields(&path));
        } else if path.is_file() && name.ends_with(".rs") && name != "tests.rs" {
            let source = fs::read_to_string(&path).unwrap();
            let lines = source.lines().map(str::trim);
            fields.extend(
                lines
                    .filter(|line| is_value_field(line))
                    .map(|line| (name.clone(), line.to_owned())),
            );
        }
    }
    fields
}

#[test]
fn the_panel_blob_is_the_only_field_of_any_source_file_that_holds_a_value() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let expected = [
        ("suite.rs", "pub blob: Value,"),
        ("suite_dto.rs", "blob: Value,"),
    ];
    let found = value_fields(&source);
    let found: Vec<(&str, &str)> = found
        .iter()
        .map(|(file, line)| (file.as_str(), line.as_str()))
        .collect();
    assert_eq!(found, expected);
}

struct TempTree(PathBuf);

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_value_field_guard_reads_new_files_in_any_subdirectory_and_skips_unit_tests() {
    let name = format!("purloom-value-fields-{}", std::process::id());
    let tree = TempTree(std::env::temp_dir().join(name));
    let nested = tree.0.join("a").join("b");
    let tests = tree.0.join("tests");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&tests).unwrap();
    let files = [
        (tree.0.join("tests.rs"), "extra: Value,\n"),
        (tests.join("helper.rs"), "extra: Value,\n"),
        (tree.0.join("flat.rs"), "kind: ParamValue,\n    Value,\n"),
        (nested.join("new_dto.rs"), "    pub extra: Option<Value>,\n"),
        (nested.join("notes.txt"), "extra: Value,\n"),
    ];
    for (path, text) in files {
        fs::write(path, text).unwrap();
    }
    let found = value_fields(&tree.0);
    assert_eq!(
        found,
        [(
            "new_dto.rs".to_owned(),
            "pub extra: Option<Value>,".to_owned()
        )]
    );
}

#[test]
fn the_blob_check_refuses_oversized_trees_under_a_blob_key_only() {
    let nested = payload("{\"\":{\"\":0}}", 12 * MIB);
    let elsewhere = format!("{{\"data\":{nested}}}");
    assert!(check_blob_trees(&elsewhere).is_ok());
    assert!(check(&elsewhere).is_err());
    for key in ["blob", "bl\\u006fb"] {
        let error = check_blob_trees(&format!("{{\"{key}\":{nested}}}")).unwrap_err();
        assert!(
            matches!(error, Error::LimitExceeded("file tree")),
            "{key}: {error:?}"
        );
    }
}
