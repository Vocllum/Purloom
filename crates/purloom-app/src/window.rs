use std::io::Write;

use crate::shell::run_window;

pub const WINDOW_USAGE: &str = "usage: purloom window [--device-chain] [--frames N] [--exit]";
const PROJECT_FOLDER: &str =
    "a project folder is not supported yet: the window shows only the device chain view";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowArgs {
    pub frames: Option<u32>,
    pub exit: bool,
}

fn once(flag: &mut bool, token: &str) -> Result<(), String> {
    if std::mem::replace(flag, true) {
        return Err(format!("{token} is given twice"));
    }
    Ok(())
}

fn parse_frames(value: &str) -> Result<u32, String> {
    match value.parse::<u32>() {
        Ok(frames) if frames > 0 => Ok(frames),
        _ => Err(format!(
            "--frames: {value:?} is not a whole number from 1 to {}",
            u32::MAX
        )),
    }
}

pub fn parse_window_args(args: &[String]) -> Result<WindowArgs, String> {
    let (mut frames, mut exit, mut device_chain) = (None, false, false);
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "--device-chain" => once(&mut device_chain, token)?,
            "--exit" => once(&mut exit, token)?,
            "--frames" => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{token} needs a value"))?;
                if frames.replace(parse_frames(value)?).is_some() {
                    return Err(format!("{token} is given twice"));
                }
            }
            option if option.starts_with("--") => return Err(format!("unknown option {option}")),
            _ => return Err(PROJECT_FOLDER.to_owned()),
        }
    }
    if exit && frames.is_none() {
        return Err("--exit needs --frames".to_owned());
    }
    Ok(WindowArgs { frames, exit })
}

/// Runs `purloom window`; returns the process exit code: 0 closed, 1 could not open or draw, 2 usage.
pub fn window_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let parsed = match parse_window_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{WINDOW_USAGE}");
            return 2;
        }
    };
    match run_window(&parsed) {
        Ok(frames) => {
            if parsed.frames.is_some() {
                let _ = writeln!(stdout, "frames rendered: {frames}");
            }
            0
        }
        Err(error) => {
            let _ = writeln!(stderr, "window failed: {error}");
            1
        }
    }
}
