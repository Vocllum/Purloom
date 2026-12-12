use crate::sim;

use std::process::{Command, Output};
use std::sync::Arc;

use purloom_app::DeviceSelector;
use sim::{parts, Rig};

const PREFIX: &str = "purloom: audio callback panicked at ";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn child_rig(two_bombs: bool) -> Rig {
    let mut parts = parts(48_000, true);
    let (compile, probe) = if two_bombs {
        sim::fake_compile_two_bombs(Arc::clone(&parts.pcm))
    } else {
        sim::fake_compile_bomb(Arc::clone(&parts.pcm), 1)
    };
    parts.compile = compile;
    parts.probe = probe;
    let mut rig = parts.start(DeviceSelector::Default);
    if two_bombs {
        rig.session.set_dag_workers(2);
    }
    rig.running();
    rig.session.play().unwrap();
    rig
}

/// Polls of a pump with no new panic must stay silent.
fn polled_again(rig: &mut Rig) {
    for _ in 0..3 {
        rig.session.tick();
    }
}

fn print_notices(rig: &Rig) {
    for notice in rig.session.status().notices {
        println!("NOTICE={notice}");
    }
}

/// The child of the process tests below: this very binary is started with `--exact … --nocapture`, so that the
/// standard error holds exactly what the session and the panic hooks print.
#[test]
fn child_entry() {
    let Ok(mode) = std::env::var("A6_CHILD") else {
        return;
    };
    println!();
    purloom_engine::install_audio_panic_hook();
    match mode.as_str() {
        "rebuild" => {
            let mut rig = child_rig(false);
            for _ in 0..4 {
                rig.sim.render(480);
            }
            rig.session.tick();
            rig.running();
            polled_again(&mut rig);
            print_notices(&rig);
        }
        "swallowed" => {
            let mut rig = child_rig(true);
            for _ in 0..200 {
                rig.sim.render(480);
                if rig.sim.telemetry().panic_count() > 0 {
                    break;
                }
            }
            rig.session.tick();
            polled_again(&mut rig);
            print_notices(&rig);
        }
        other => panic!("unknown mode {other}"),
    }
}

fn child(mode: &str) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "a6_panic_stderr::child_entry",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("A6_CHILD", mode)
        .output()
        .unwrap()
}

fn notice_with(stdout: &str, words: &str) -> String {
    stdout
        .lines()
        .find(|line| line.starts_with("NOTICE=") && line.contains(words))
        .unwrap_or_else(|| panic!("no notice with {words}:\n{stdout}"))
        .to_owned()
}

#[test]
fn a_panic_that_faults_the_pump_is_written_to_the_standard_error_with_its_message() {
    let out = child("rebuild");
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(
        out.status.success(),
        "the child failed:\n{stderr}\n{stdout}"
    );
    assert!(stdout.contains("1 passed"), "{stdout}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "the standard error holds the one line of the session and nothing of the default hook:\n{stderr}"
    );
    assert!(lines[0].starts_with(PREFIX), "{}", lines[0]);
    assert!(lines[0].contains("sim/mod.rs:"), "{}", lines[0]);
    assert!(
        lines[0].ends_with(": the bomb in the plan went off"),
        "{}",
        lines[0]
    );

    let notice = notice_with(&stdout, "正在重建音频输出");
    assert!(notice.contains("（mod.rs:"), "{notice}");
    assert!(!notice.contains("sim/"), "{notice}");
    assert!(
        !notice.contains("the bomb in the plan went off"),
        "{notice}"
    );
}

#[test]
fn a_panic_the_scheduler_caught_is_written_to_the_standard_error_too() {
    let out = child("swallowed");
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(
        out.status.success(),
        "the child failed:\n{stderr}\n{stdout}"
    );
    assert!(stdout.contains("1 passed"), "{stdout}");
    let ours: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with(PREFIX))
        .collect();
    assert_eq!(
        ours.len(),
        1,
        "the session writes one line for the panics it saw, and none for the polls after:\n{stderr}"
    );
    assert!(
        ours.iter()
            .all(|line| line.ends_with(": a node of the plan failed")),
        "{ours:?}"
    );

    let notice = notice_with(&stdout, "调度器接住了");
    assert!(!notice.contains("a node of the plan failed"), "{notice}");
}
