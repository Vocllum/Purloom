use std::path::Path;

fn squeezed(line: &str) -> String {
    line.chars().filter(|c| !c.is_whitespace()).collect()
}

fn aborts(line: &str) -> bool {
    let text = squeezed(line);
    text.contains("panic=\"abort\"")
        || text.contains("panic='abort'")
        || text.contains("panic=abort")
        || text.contains("panic=\\\"abort\\\"")
}

#[test]
fn no_manifest_or_cargo_config_turns_a_panic_into_an_abort() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![
        root.join("Cargo.toml"),
        root.join(".cargo/config.toml"),
        root.join(".cargo/config"),
    ];
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        files.push(entry.unwrap().path().join("Cargo.toml"));
    }
    let mut read = 0;
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        read += 1;
        for (index, line) in text.lines().enumerate() {
            assert!(
                !aborts(line),
                "{}:{}: {line} (the recovery of a panic in the audio callback needs unwinding)",
                file.display(),
                index + 1
            );
        }
    }
    assert!(
        read >= 2,
        "found only {read} manifests under {}",
        root.display()
    );
}

#[test]
fn the_scan_does_see_an_abort_when_there_is_one() {
    assert!(aborts("[profile.release]\npanic = \"abort\""));
    assert!(aborts("panic = \"abort\""));
    assert!(aborts("rustflags = [\"-C\", \"panic=abort\"]"));
    assert!(!aborts("panic = \"unwind\""));
    assert!(!aborts("opt-level = 2"));
}
