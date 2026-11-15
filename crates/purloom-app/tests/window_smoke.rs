use std::process::Command;

#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_window_command_prints_one_line_and_exits_one() {
    let output = Command::new(env!("CARGO_BIN_EXE_purloom"))
        .args(["window", "--frames", "1", "--exit"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.starts_with("window failed: "), "{stderr}");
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
