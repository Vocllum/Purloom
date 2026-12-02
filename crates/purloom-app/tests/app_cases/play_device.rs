// moved attr: [cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
use std::fs;
use std::process::Command;

use purloom_core::{Command as Edit, History, Project};

fn opted_in() -> bool {
    std::env::var("PURLOOM_AUDIO_TESTS").as_deref() == Ok("1")
}

#[test]
#[ignore = "opens an output device and writes digital silence; set PURLOOM_AUDIO_TESTS=1, optionally PURLOOM_AUDIO_DEVICE=<id>"]
fn a_muted_play_of_an_empty_project_runs_the_real_stream_and_prints_only_silence() {
    if !opted_in() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("purloom-play-device-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut project = Project::new();
    let mut history = History::new();
    history
        .do_(
            &mut project,
            Edit::AddTrack {
                name: "silence".to_owned(),
            },
        )
        .unwrap();
    let path = dir.join("silence.purloom");
    project.save_atomic(&path).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_purloom"));
    command
        .arg("play")
        .arg(&path)
        .args(["--mute", "--seconds", "1"]);
    if let Ok(device) = std::env::var("PURLOOM_AUDIO_DEVICE") {
        command.args(["--device", &device]);
    }
    let output = command.output().unwrap();
    let _ = fs::remove_dir_all(&dir);

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    if output.status.code() == Some(1) && stderr.contains("no such output device") {
        return;
    }
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.last(), Some(&"stopped"), "{stdout}");
    for line in &lines[..lines.len() - 1] {
        assert!(
            line.ends_with("peak silent | muted"),
            "a muted run printed a level: {line}"
        );
    }
}
