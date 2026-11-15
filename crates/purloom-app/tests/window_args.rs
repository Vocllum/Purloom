use std::path::PathBuf;
use std::process::Command;

use purloom_app::{parse_window_args, window_command, WindowArgs, WINDOW_USAGE};

const ONE_FOLDER: &str = "only one project folder";
const EXCLUDE: &str = "--device-chain and a project folder exclude each other";

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn parsed(frames: Option<u32>, exit: bool) -> Result<WindowArgs, String> {
    Ok(WindowArgs {
        folder: None,
        device_chain: false,
        frames,
        exit,
    })
}

#[test]
fn the_accepted_command_lines_parse_in_any_order() {
    let rows = [
        (vec![], parsed(None, false)),
        (vec!["--frames", "5"], parsed(Some(5), false)),
        (vec!["--frames", "5", "--exit"], parsed(Some(5), true)),
        (vec!["--exit", "--frames", "5"], parsed(Some(5), true)),
        (
            vec!["--frames", "4294967295"],
            parsed(Some(u32::MAX), false),
        ),
    ];
    for (args, expected) in rows {
        assert_eq!(parse_window_args(&strings(&args)), expected, "{args:?}");
    }
}

#[test]
fn one_positional_token_is_the_project_folder_and_the_device_chain_flag_is_stored() {
    let parse = |args: &[&str]| parse_window_args(&strings(args)).unwrap();
    let args = parse(&["song", "--exit", "--frames", "2"]);
    assert_eq!(
        (args.folder, args.frames, args.exit),
        (Some("song".into()), Some(2), true)
    );
    for token in ["./a b/c", ""] {
        assert_eq!(
            parse(&["--frames", "2", token]).folder,
            Some(PathBuf::from(token))
        );
    }
    let args = parse(&["--device-chain", "--frames", "1", "--exit"]);
    assert_eq!(
        (args.device_chain, args.folder, args.frames),
        (true, None, Some(1))
    );
}

#[cfg(unix)]
#[test]
fn a_token_that_is_not_utf8_is_a_folder_or_a_bad_frame_count() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let raw = OsString::from_vec(b"song-\xff".to_vec());
    let args = parse_window_args(&[raw.clone()]).unwrap();
    assert_eq!(args.folder, Some(PathBuf::from(&raw)));
    let range = "a whole number from 1 to 4294967295";
    let message = format!("--frames: \"song-\u{FFFD}\" is not {range}");
    let frames = [OsString::from("--frames"), raw];
    assert_eq!(parse_window_args(&frames), Err(message));
}

#[test]
fn every_bad_command_line_gets_its_own_message() {
    let range = "a whole number from 1 to 4294967295";
    let bad = |value: &str| format!("--frames: {value:?} is not {range}");
    let rows = [
        (vec!["--exit"], "--exit needs --frames".to_owned()),
        (vec!["--frames"], "--frames needs a value".to_owned()),
        (vec!["--frames", "0"], bad("0")),
        (vec!["--frames", "-1"], bad("-1")),
        (vec!["--frames", "2.5"], bad("2.5")),
        (vec!["--frames", "many"], bad("many")),
        (vec!["--frames", "4294967296"], bad("4294967296")),
        (vec!["--frames", "--exit"], bad("--exit")),
        (
            vec!["--frames", "1", "--frames", "2"],
            "--frames is given twice".to_owned(),
        ),
        (vec!["--exit", "--exit"], "--exit is given twice".to_owned()),
        (
            vec!["--device-chain", "--device-chain"],
            "--device-chain is given twice".to_owned(),
        ),
        (vec!["--bogus"], "unknown option --bogus".to_owned()),
        (vec!["--frames=5"], "unknown option --frames=5".to_owned()),
        (vec!["-x"], "unknown option -x".to_owned()),
        (vec!["song", "other"], ONE_FOLDER.to_owned()),
        (vec!["--device-chain", "song"], EXCLUDE.to_owned()),
        (vec!["song", "--device-chain"], EXCLUDE.to_owned()),
    ];
    for (args, message) in rows {
        assert_eq!(parse_window_args(&strings(&args)), Err(message), "{args:?}");
    }
}

#[test]
fn the_command_reports_a_usage_error_with_exit_two_before_it_opens_anything() {
    for args in [
        vec!["--exit"],
        vec!["song", "other"],
        vec!["--device-chain", "song"],
        vec!["--frames", "0"],
        vec!["--bogus"],
    ] {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(
            window_command(&strings(&args), &mut out, &mut err),
            2,
            "{args:?}"
        );
        assert!(out.is_empty());
        let message = parse_window_args(&strings(&args)).unwrap_err();
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("{message}\n{WINDOW_USAGE}\n")
        );
    }
}

#[test]
fn the_binary_keeps_every_older_usage_line_and_refuses_a_bad_window_command_with_exit_two() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_purloom"))
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&["nonsense"]);
    assert_eq!(output.status.code(), Some(2));
    let usage = String::from_utf8(output.stderr).unwrap();
    let lines = [
        "demo <output-dir>",
        "| ui-snapshot <output-dir> [--project <folder>] |",
        "export <project> <out.wav>",
        "| play <project> [options] |",
        "| devices |",
        "sample-project <dir>",
        "| window [<project-folder>] [--device-chain] [--frames N] [--exit]]",
    ];
    for line in lines {
        assert!(usage.contains(line), "{line} missing from {usage}");
    }
    let output = run(&["window", "--exit"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr, format!("--exit needs --frames\n{WINDOW_USAGE}\n"));
}
