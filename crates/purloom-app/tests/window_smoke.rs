#[cfg(target_os = "linux")]
mod workbench_common;

#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::Command;

use purloom_app::write_sample_project;

fn headless() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_purloom"));
    command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    command.env_remove("WAYLAND_SOCKET");
    command
}

#[cfg(unix)]
fn raw_path(parent: &Path, name: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;

    parent.join(std::ffi::OsString::from_vec(name.to_vec()))
}

#[cfg(unix)]
#[test]
fn a_missing_folder_whose_name_is_not_utf8_is_reported_instead_of_crashing() {
    let missing = raw_path(Path::new("/nonexistent"), b"gone-\xfe");
    let out = std::env::temp_dir().join(format!("purloom-raw-{}", std::process::id()));
    let window = headless().arg("window").arg(&missing).output().unwrap();
    let stderr = String::from_utf8(window.stderr).unwrap();
    assert_eq!(window.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("window failed: cannot open /nonexistent/gone-"));
    assert!(stderr.ends_with(": no such folder\n"), "{stderr}");
    let mut snapshot = headless();
    snapshot
        .arg("ui-snapshot")
        .arg(&out)
        .arg("--project")
        .arg(&missing);
    let snapshot = snapshot.output().unwrap();
    let stderr = String::from_utf8(snapshot.stderr).unwrap();
    assert_eq!(snapshot.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("ui snapshot failed: cannot open /nonexistent/gone-"));
    assert!(!out.exists());
    let export = headless()
        .arg("export")
        .arg(&missing)
        .arg("out.wav")
        .output()
        .unwrap();
    assert_eq!(export.status.code(), Some(2));
    let refusal = "purloom: this command takes only arguments in UTF-8\n";
    assert_eq!(String::from_utf8(export.stderr).unwrap(), refusal);
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_whose_name_is_not_utf8_is_found_by_the_window_command() {
    use crate::workbench_common::Scratch;

    let scratch = Scratch::new("raw-window");
    let folder = raw_path(scratch.path(), b"song-\xff");
    std::fs::create_dir_all(&folder).unwrap();
    let output = headless().arg("window").arg(&folder).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let reason = ": no project.purloom in the folder\n";
    assert!(stderr.ends_with(reason), "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_snapshot_reads_and_writes_folders_whose_names_are_not_utf8() {
    use crate::workbench_common::Scratch;

    let scratch = Scratch::new("raw");
    let folder = raw_path(scratch.path(), b"song-\xff");
    write_sample_project(&folder).unwrap();
    let out = raw_path(scratch.path(), b"out-\xfe");
    let output = Command::new(env!("CARGO_BIN_EXE_purloom"))
        .arg("ui-snapshot")
        .arg(&out)
        .arg("--project")
        .arg(&folder)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(out.join("arrangement.png").is_file());
}

#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_window_command_prints_one_line_and_exits_one() {
    let output = headless()
        .args(["window", "--frames", "1", "--exit"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.starts_with("window failed: "), "{stderr}");
}

#[test]
fn a_project_folder_that_cannot_open_ends_the_command_before_any_display_is_needed() {
    let missing = "/nonexistent/purloom-project-folder";
    let output = headless().args(["window", missing]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    let expected = format!("window failed: cannot open {missing}: no such folder\n");
    assert_eq!(stderr, expected);
}

#[test]
#[ignore = "opens a window on a virtual X display and needs xvfb-run"]
fn a_project_folder_renders_five_frames_under_a_virtual_display_and_the_window_closes_itself() {
    if Command::new("xvfb-run").arg("--help").output().is_err() {
        return;
    }
    let folder = std::env::temp_dir().join(format!("purloom-window-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    write_sample_project(&folder).unwrap();
    let output = Command::new("timeout")
        .args(["60", "xvfb-run", "-a", env!("CARGO_BIN_EXE_purloom")])
        .arg("window")
        .arg(&folder)
        .args(["--frames", "5", "--exit"])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "frames rendered: 5\n"
    );
}

#[test]
#[ignore = "opens a window on a virtual X display and needs xvfb-run"]
fn five_frames_render_under_a_virtual_display_and_the_window_closes_itself() {
    if Command::new("xvfb-run").arg("--help").output().is_err() {
        return;
    }
    let output = Command::new("timeout")
        .args(["60", "xvfb-run", "-a", env!("CARGO_BIN_EXE_purloom")])
        .args(["window", "--frames", "5", "--exit"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "frames rendered: 5\n"
    );
}

#[test]
#[ignore = "opens a window on a virtual X display without RANDR and needs xvfb-run"]
fn a_panic_while_the_window_system_starts_ends_with_one_error_line_and_exit_one() {
    if Command::new("xvfb-run").arg("--help").output().is_err() {
        return;
    }
    let output = Command::new("timeout")
        .args([
            "60",
            "xvfb-run",
            "-a",
            "-s",
            "-screen 0 1280x1024x24 -extension RANDR",
        ])
        .arg(env!("CARGO_BIN_EXE_purloom"))
        .args(["window", "--frames", "1", "--exit"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout}{stderr}");
    let failed = |line: &&str| line.starts_with("window failed: ");
    let errors = stdout.lines().chain(stderr.lines()).filter(failed).count();
    assert_eq!(errors, 1, "{stdout}{stderr}");
}

fn stays_open_under_a_virtual_display(arguments: &[&std::ffi::OsStr]) {
    if Command::new("xvfb-run").arg("--help").output().is_err() {
        return;
    }
    let output = Command::new("timeout")
        .args(["6", "xvfb-run", "-a", env!("CARGO_BIN_EXE_purloom")])
        .args(arguments)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(124), "{stderr}");
    assert!(!stderr.contains("window failed"), "{stderr}");
}

#[test]
#[ignore = "opens a window on a virtual X display and needs xvfb-run"]
fn the_bare_command_opens_the_start_page_and_keeps_running_under_a_virtual_display() {
    stays_open_under_a_virtual_display(&[]);
}

#[test]
#[ignore = "opens a window on a virtual X display and needs xvfb-run"]
fn a_lone_project_folder_opens_the_workbench_and_keeps_running_under_a_virtual_display() {
    let folder = std::env::temp_dir().join(format!("purloom-lone-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    write_sample_project(&folder).unwrap();
    stays_open_under_a_virtual_display(&[folder.as_os_str()]);
    let _ = std::fs::remove_dir_all(&folder);
}
