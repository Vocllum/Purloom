use std::fs;
use std::path::PathBuf;
use std::process::Command;

use purloom_core::{save_atomic, Command as ProjectCommand, History, Project, Tick};
use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "purloom-r2-cli-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_devices_json_and_usage_errors_preserve_contracts() {
    let bin = env!("CARGO_BIN_EXE_purloom");

    let json_out = Command::new(bin)
        .args(["devices", "--json"])
        .output()
        .unwrap();
    assert_eq!(json_out.status.code(), Some(0));
    let parsed: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert!(matches!(
        parsed["status"].as_str(),
        Some("not_built" | "unavailable" | "ok")
    ));
    assert!(parsed["devices"].is_array());

    let bad = Command::new(bin)
        .args(["devices", "--json", "extra"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(stderr.contains("| devices |"), "{stderr}");
}

#[test]
fn cli_inspect_and_export_json_work_on_sample_project() {
    let dir = TempDir::new("inspect-export");
    let bin = env!("CARGO_BIN_EXE_purloom");
    let sample_dir = dir.0.join("sample");

    let sample = Command::new(bin)
        .args(["sample-project", sample_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        sample.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&sample.stderr)
    );
    let project_file = sample_dir.join("project.purloom");
    assert!(project_file.is_file());

    // inspect --json --compile
    let inspect = Command::new(bin)
        .args([
            "inspect",
            project_file.to_str().unwrap(),
            "--json",
            "--compile",
        ])
        .output()
        .unwrap();
    assert_eq!(
        inspect.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let inspect_json: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(inspect_json["status"], "ok");
    assert_eq!(inspect_json["index_check"]["ok"], true);
    assert_eq!(inspect_json["topological_mix_order"]["ok"], true);
    assert_eq!(inspect_json["compile"]["ok"], true);
    assert!(inspect_json["compile"]["content_end"].as_i64().unwrap() > 0);

    // inspect human mode
    let inspect_human = Command::new(bin)
        .args(["inspect", project_file.to_str().unwrap(), "--compile"])
        .output()
        .unwrap();
    assert_eq!(inspect_human.status.code(), Some(0));
    let human_stdout = String::from_utf8_lossy(&inspect_human.stdout);
    assert!(human_stdout.contains("index check: ok"));
    assert!(human_stdout.contains("compile: ok"));

    // export --json
    let out_wav = dir.0.join("render.wav");
    let export = Command::new(bin)
        .args([
            "export",
            project_file.to_str().unwrap(),
            out_wav.to_str().unwrap(),
            "--format",
            "16",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        export.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&export.stderr)
    );
    assert!(out_wav.is_file());
    let export_json: Value = serde_json::from_slice(&export.stdout).unwrap();
    assert_eq!(export_json["status"], "ok");
    assert_eq!(export_json["exit_code"], 0);
    assert!(export_json["summary"]["frames"].as_u64().unwrap() > 0);
    assert!(export_json["summary"]["peak_db"].is_number());
}

#[test]
fn cli_inspect_and_export_json_report_errors_cleanly() {
    let dir = TempDir::new("errors");
    let bin = env!("CARGO_BIN_EXE_purloom");

    // Missing project -> exit 1 + valid JSON
    let missing = dir.0.join("missing.purloom");
    let inspect_missing = Command::new(bin)
        .args(["inspect", missing.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(inspect_missing.status.code(), Some(1));
    let inspect_json: Value = serde_json::from_slice(&inspect_missing.stdout).unwrap();
    assert_eq!(inspect_json["status"], "error");

    // Bad export JSON args -> exit 2
    let bad_export = Command::new(bin)
        .args(["export", "only-one", "--json"])
        .output()
        .unwrap();
    assert_eq!(bad_export.status.code(), Some(2));
    let bad_export_json: Value = serde_json::from_slice(&bad_export.stdout).unwrap();
    assert_eq!(bad_export_json["status"], "error");
    assert_eq!(bad_export_json["kind"], "usage");

    // Empty project export -> exit 1 + failed JSON
    let empty_proj = dir.0.join("empty.purloom");
    let mut project = Project::new();
    let mut history = History::new();
    history
        .do_(
            &mut project,
            ProjectCommand::AddTrack {
                name: "Silent".into(),
            },
        )
        .unwrap();
    let track = project.tracks()[0].id;
    history
        .do_(
            &mut project,
            ProjectCommand::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(960),
            },
        )
        .unwrap();
    save_atomic(&project, &empty_proj).unwrap();

    let silent_wav = dir.0.join("silent.wav");
    let failed_export = Command::new(bin)
        .args([
            "export",
            empty_proj.to_str().unwrap(),
            silent_wav.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(failed_export.status.code(), Some(1));
    let failed_json: Value = serde_json::from_slice(&failed_export.stdout).unwrap();
    assert_eq!(failed_json["status"], "failed");
    assert_eq!(failed_json["exit_code"], 1);
    assert!(!failed_json["errors"].as_array().unwrap().is_empty());

    // Verify no legacy codename / proprietary string leaks in CLI outputs
    let combined = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&inspect_missing.stdout),
        String::from_utf8_lossy(&bad_export.stderr),
        String::from_utf8_lossy(&failed_export.stdout),
    );
    for forbidden in [
        "Pluto",
        concat!("Bit", "wig"),
        concat!("0x", "140"),
        "Ableton",
    ] {
        assert!(!combined.contains(forbidden), "leaked {forbidden:?}");
    }
}
