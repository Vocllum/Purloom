mod sim;
mod workbench_common;

use purloom_app::{
    format_status_line, parse_play_args, run_play, BackendError, BackendEvent, DeviceSelector,
    PlayArgs, PlayLimits, SessionCounters, SessionState, SessionStatus, Snapshot, PLAY_USAGE,
};
use sim::{parts, Rig, SECOND};
use std::path::PathBuf;
use std::process::Command;

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn parsed(items: &[&str]) -> PlayArgs {
    parse_play_args(&args(items)).unwrap()
}

fn refused(items: &[&str]) -> String {
    parse_play_args(&args(items)).unwrap_err()
}

#[test]
fn a_project_alone_plays_on_the_default_device_unmuted_until_the_arrangement_ends() {
    assert_eq!(
        parsed(&["song.purloom"]),
        PlayArgs {
            project: PathBuf::from("song.purloom"),
            device: DeviceSelector::Default,
            mute: false,
            seconds: None,
        }
    );
}

#[test]
fn every_option_is_read_wherever_it_stands() {
    let expected = PlayArgs {
        project: PathBuf::from("a b.purloom"),
        device: DeviceSelector::Id("alsa:hw:CARD=X,DEV=0".to_owned()),
        mute: true,
        seconds: Some(2.5),
    };
    assert_eq!(
        parsed(&[
            "--mute",
            "--device",
            "alsa:hw:CARD=X,DEV=0",
            "a b.purloom",
            "--seconds",
            "2.5"
        ]),
        expected
    );
    assert_eq!(
        parsed(&[
            "a b.purloom",
            "--seconds",
            "2.5",
            "--device",
            "alsa:hw:CARD=X,DEV=0",
            "--mute"
        ]),
        expected
    );
    assert_eq!(
        parsed(&["p", "--device", "default"]).device,
        DeviceSelector::Default
    );
}

#[test]
fn seconds_must_be_above_zero_and_at_most_a_day() {
    assert_eq!(parsed(&["p", "--seconds", "86400"]).seconds, Some(86_400.0));
    assert_eq!(parsed(&["p", "--seconds", "0.001"]).seconds, Some(0.001));
    for bad in ["0", "-1", "nan", "inf", "abc", "86400.5", "", "1s"] {
        let message = refused(&["p", "--seconds", bad]);
        assert!(
            message.starts_with(&format!("--seconds: {bad:?} is not a number of seconds")),
            "{bad:?}: {message}"
        );
    }
}

#[test]
fn bad_command_lines_are_refused_with_a_reason() {
    assert_eq!(refused(&[]), "expected exactly <project>");
    assert_eq!(refused(&["a", "b"]), "expected exactly <project>");
    assert_eq!(refused(&["--mute"]), "expected exactly <project>");
    assert_eq!(refused(&["p", "--bogus"]), "unknown option --bogus");
    assert_eq!(refused(&["p", "--device"]), "--device needs a value");
    assert_eq!(refused(&["p", "--seconds"]), "--seconds needs a value");
    assert_eq!(
        refused(&["p", "--device", "default", "--device", "default"]),
        "--device is given twice"
    );
    assert_eq!(
        refused(&["p", "--seconds", "1", "--seconds", "2"]),
        "--seconds is given twice"
    );
    assert_eq!(refused(&["p", "--mute", "--mute"]), "--mute is given twice");
    let message = refused(&["p", "--device", "hw:0"]);
    assert!(
        message.starts_with("--device: \"hw:0\" is not a device id"),
        "{message}"
    );
    assert_eq!(
        refused(&["p", "--device", ""]),
        "--device: the device selector is empty"
    );
}

fn status(state: SessionState, rate: Option<u32>) -> SessionStatus {
    SessionStatus {
        state,
        rate,
        buffer_frames: rate.map(|_| 512),
        pdc_latency_frames: 0,
        device: "alsa:default".to_owned(),
        muted: false,
        plan_version: 1,
        compiling: false,
        snapshot: Snapshot {
            position: 72_000,
            playing: true,
            callbacks: 140,
            frames: 72_000,
            clipped: 3,
            deadline_misses: 3,
            ..Snapshot::default()
        },
        counters: SessionCounters {
            driver_xruns: 2,
            ..SessionCounters::default()
        },
        midi_ports: Vec::new(),
        notices: Vec::new(),
        notices_total: 0,
    }
}

#[test]
fn the_status_line_names_rate_device_playhead_callbacks_xruns_clipping_and_peak() {
    let running = status(SessionState::Running, Some(48_000));
    assert_eq!(
        format_status_line(&running, [0.25, 0.5]),
        "48000 Hz | alsa:default | 1.500 s | callbacks 140 | xruns 5 | clipped 3 | peak -6.02 dBFS"
    );
    assert_eq!(
        format_status_line(&running, [0.0, 0.0]),
        "48000 Hz | alsa:default | 1.500 s | callbacks 140 | xruns 5 | clipped 3 | peak silent"
    );
    let muted = SessionStatus {
        muted: true,
        ..running
    };
    assert_eq!(
        format_status_line(&muted, [1.0, 0.0]),
        "48000 Hz | alsa:default | 1.500 s | callbacks 140 | xruns 5 | clipped 3 | peak 0.00 dBFS | muted"
    );
}

#[test]
fn a_session_that_is_not_running_is_shown_by_its_state() {
    for (state, text) in [
        (SessionState::Starting, "starting | alsa:default"),
        (SessionState::Rebuilding, "rebuilding | alsa:default"),
        (SessionState::Silent, "silent | alsa:default"),
        (SessionState::Faulted, "faulted | alsa:default"),
        (SessionState::Failed, "failed | alsa:default"),
    ] {
        assert_eq!(format_status_line(&status(state, None), [0.5, 0.5]), text);
    }
}

fn never(_: u32) -> Option<i64> {
    None
}

#[test]
fn a_timed_run_prints_a_line_a_second_and_stops_when_the_time_is_up() {
    let Rig {
        session,
        clock,
        sim,
        ..
    } = parts(48_000, true).start(DeviceSelector::Default);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let limits = PlayLimits {
        seconds: Some(2.0),
        end_frame: &never,
    };
    let code = run_play(session, &*clock, &limits, &mut out, &mut err, &mut || {
        clock.advance(SECOND / 10);
        drop(sim.render(4_800));
    });
    assert_eq!(code, 0);
    assert_eq!(String::from_utf8(err).unwrap(), "");
    let out = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert_eq!(
        lines[0],
        "48000 Hz | default | 0.000 s | callbacks 0 | xruns 0 | clipped 0 | peak silent"
    );
    assert_eq!(
        lines[1],
        "48000 Hz | default | 1.000 s | callbacks 10 | xruns 0 | clipped 0 | peak -12.13 dBFS"
    );
    assert_eq!(
        lines[2],
        "48000 Hz | default | 2.000 s | callbacks 20 | xruns 0 | clipped 0 | peak -12.13 dBFS"
    );
    assert_eq!(lines[3], "stopped");
    assert_eq!(sim.live_streams(), 0);
}

#[test]
fn without_a_time_limit_the_run_ends_at_the_end_frame_of_the_arrangement() {
    let Rig {
        session,
        clock,
        sim,
        ..
    } = parts(48_000, true).start(DeviceSelector::Default);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let end = |rate: u32| Some(i64::from(rate));
    let limits = PlayLimits {
        seconds: None,
        end_frame: &end,
    };
    let code = run_play(session, &*clock, &limits, &mut out, &mut err, &mut || {
        clock.advance(SECOND / 10);
        drop(sim.render(4_800));
    });
    assert_eq!(code, 0);
    let out = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[1].starts_with("48000 Hz | default | 1.000 s | callbacks 10 |"));
    assert_eq!(lines[2], "stopped");
}

#[test]
fn a_session_that_cannot_open_the_device_says_why_once_and_exits_one() {
    let setup = parts(48_000, true);
    setup.sim.fail_opens(vec![BackendError::Busy; 4]);
    let Rig { session, clock, .. } = setup.start(DeviceSelector::Default);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let limits = PlayLimits {
        seconds: Some(5.0),
        end_frame: &never,
    };
    let code = run_play(session, &*clock, &limits, &mut out, &mut err, &mut || {});
    assert_eq!(code, 1);
    assert_eq!(String::from_utf8(out).unwrap(), "");
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "notice: attempt 1 failed: the output device is busy\n\
         notice: attempt 2 failed: the output device is busy\n\
         notice: attempt 3 failed: the output device is busy\n\
         notice: giving up after 4 attempts: the output device is busy\n\
         play failed\n"
    );
}

#[test]
fn an_audible_compile_error_is_printed_and_nothing_is_played() {
    let setup = parts(48_000, true);
    setup
        .probe
        .fail_next("clip #3 on track #1: the file is missing");
    let Rig {
        session,
        clock,
        sim,
        ..
    } = setup.start(DeviceSelector::Default);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let limits = PlayLimits {
        seconds: None,
        end_frame: &never,
    };
    let code = run_play(session, &*clock, &limits, &mut out, &mut err, &mut || {});
    assert_eq!(code, 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "notice: clip #3 on track #1: the file is missing\nplay failed\n"
    );
    assert!(sim.opens().is_empty());
}

#[test]
fn a_missing_drum_sample_is_reported_while_the_other_pad_plays_and_exports() {
    use purloom_app::{export_command, play_project};
    use purloom_audio_io::{encode_wav, Dither, OutputFormat, WavReader};
    use purloom_core::{
        hash_file, save_atomic, Command as Edit, ModuleKind, NewNote, Project, Tick, SUITE_KIND,
    };

    let folder = workbench_common::Scratch::new("sampler-play");
    std::fs::create_dir(folder.path()).unwrap();
    let snare_path = folder.path().join("snare.wav");
    let audio = encode_wav(&[0.25; 128], 1, 48_000, OutputFormat::Float32, Dither::None).unwrap();
    std::fs::write(&snare_path, audio).unwrap();
    let mut project = Project::new();
    let track = project.add_track("Drums").unwrap();
    let kick = project
        .add_asset("kick.wav", "0".repeat(64), 1, 48_000, 128)
        .unwrap();
    let snare = project
        .add_asset("snare.wav", hash_file(&snare_path).unwrap(), 1, 48_000, 128)
        .unwrap();
    project
        .apply(Edit::AddSuiteDevice {
            track,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: 1,
            params: Default::default(),
            inner: purloom_engine::drum_kit(kick, snare).unwrap(),
        })
        .unwrap();
    let clip = purloom_core::ClipId(project.next_id());
    project
        .apply(Edit::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(100),
        })
        .unwrap();
    project
        .apply(Edit::AddNotes {
            clip,
            notes: [(20, 36), (60, 38)]
                .into_iter()
                .map(|(start, key)| NewNote {
                    start: Tick(start),
                    length: Tick(4),
                    key,
                    velocity: 127,
                })
                .collect(),
        })
        .unwrap();
    let path = folder.path().join("project.purloom");
    save_atomic(&project, &path).unwrap();

    let setup = parts(48_000, true);
    let args = PlayArgs {
        project: path,
        device: DeviceSelector::Default,
        mute: false,
        seconds: None,
    };
    let (mut out, mut err, mut samples) = (Vec::new(), Vec::new(), Vec::new());
    let deadline = std::time::Instant::now() + workbench_common::PATIENCE;
    let result = play_project(
        &args,
        setup.sim.backend(),
        None,
        setup.clock.clone(),
        &mut out,
        &mut err,
        &mut || {
            assert!(std::time::Instant::now() < deadline);
            if let Some(chunk) = setup.sim.render(128) {
                setup.clock.advance(SECOND * 128 / 48_000);
                samples.extend(chunk);
            } else {
                std::thread::yield_now();
            }
        },
    );
    assert_eq!(result, 0, "{}", String::from_utf8_lossy(&err));
    let notices = String::from_utf8(err).unwrap();
    let missing = format!(
        "slot \"sample\", asset #{} (\"kick.wav\"): the audio file is missing",
        kick.0
    );
    assert!(notices.contains(&missing), "{notices}");
    assert!(samples.iter().any(|sample| *sample > 0.1));

    let output = folder.path().join("partial.wav");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let inputs = [
        args.project.to_str().unwrap(),
        output.to_str().unwrap(),
        "--allow-unavailable",
    ];
    assert_eq!(
        export_command(&inputs.map(str::to_owned), &mut stdout, &mut stderr),
        0
    );
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    assert!(String::from_utf8_lossy(&stdout).contains(&missing));
    let wav = std::fs::read(output).unwrap();
    let mut reader = WavReader::new(wav.as_slice()).unwrap();
    let mut rendered = vec![0.0; reader.spec().frames as usize * 2];
    assert!(reader.read_frames(&mut rendered).unwrap() > 0);
    assert!(rendered.iter().any(|sample| *sample > 0.1));
}

#[test]
fn a_lost_chosen_device_ends_the_run_with_the_reason_and_exit_one() {
    let device = DeviceSelector::Id("alsa:hw:CARD=X,DEV=0".to_owned());
    let Rig {
        session,
        clock,
        sim,
        ..
    } = parts(48_000, true).start(device);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let limits = PlayLimits {
        seconds: Some(60.0),
        end_frame: &never,
    };
    let mut pauses = 0_u32;
    let code = run_play(session, &*clock, &limits, &mut out, &mut err, &mut || {
        clock.advance(SECOND / 10);
        if sim.render(4_800).is_some() {
            pauses += 1;
            if pauses == 15 {
                sim.emit(BackendEvent::Lost);
            }
        }
    });
    assert_eq!(code, 1);
    let out = String::from_utf8(out).unwrap();
    assert_eq!(out.lines().count(), 2, "{out}");
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "notice: the output device alsa:hw:CARD=X,DEV=0 was lost; staying silent\nplay silent\n"
    );
}

fn run_binary(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_purloom"))
        .args(arguments)
        .output()
        .unwrap()
}

#[test]
fn the_binary_refuses_a_bad_command_line_with_the_usage_and_exit_two() {
    for arguments in [
        vec!["play"],
        vec!["play", "a.purloom", "b.purloom"],
        vec!["play", "a.purloom", "--bogus"],
        vec!["play", "a.purloom", "--device", "hw:0"],
        vec!["play", "a.purloom", "--seconds", "0"],
    ] {
        let output = run_binary(&arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.ends_with(&format!("{PLAY_USAGE}\n")), "{stderr}");
    }
}

#[test]
fn the_top_level_usage_names_the_play_command() {
    let output = run_binary(&["nonsense"]);
    assert_eq!(output.status.code(), Some(2));
    let usage = String::from_utf8_lossy(&output.stderr);
    assert!(usage.contains("| play <project> [options] |"), "{usage}");
}

#[cfg(not(any(windows, target_os = "macos", feature = "linux-audio")))]
#[test]
fn a_build_without_an_audio_backend_says_so_and_exits_one_before_reading_the_project() {
    let output = run_binary(&["play", "does-not-exist.purloom"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!("{}\n", purloom_app::NOT_BUILT_MESSAGE)
    );
}
