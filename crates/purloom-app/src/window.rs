use std::ffi::OsStr;
use std::io::Write;
use std::path::PathBuf;

use purloom_ui::Ui;

use crate::content::Content;
use crate::preferences::{preferences_path, Preferences};
use crate::shell::{run_window, HeadlessShellHost};
use crate::{shortcut_path, ActionRegistry};

pub const WINDOW_USAGE: &str =
    "usage: purloom window [<project-folder>] [--device-chain] [--frames N] [--exit]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowArgs {
    pub folder: Option<PathBuf>,
    pub device_chain: bool,
    pub frames: Option<u32>,
    pub exit: bool,
}

impl WindowArgs {
    /// Opens a headless multi-window-ready shell host using the same `Rc<RefCell<StudioHost>>`,
    /// `WindowId`-keyed `WindowShell` table, `CpuSkiaBackend` retained compositor, and dirty-rect
    /// surface blitting path as `run_window`.
    pub fn open_headless_host(&self, content: Content, ui: Ui) -> HeadlessShellHost {
        HeadlessShellHost::new(content, ui, self)
    }
}

fn once(flag: &mut bool, token: &str) -> Result<(), String> {
    if std::mem::replace(flag, true) {
        return Err(format!("{token} is given twice"));
    }
    Ok(())
}

fn parse_frames(value: &OsStr) -> Result<u32, String> {
    let value = value.to_string_lossy();
    match value.parse::<u32>() {
        Ok(frames) if frames > 0 => Ok(frames),
        _ => Err(format!(
            "--frames: {value:?} is not a whole number from 1 to {}",
            u32::MAX
        )),
    }
}

pub fn parse_window_args(args: &[impl AsRef<OsStr>]) -> Result<WindowArgs, String> {
    let (mut frames, mut exit, mut device_chain) = (None, false, false);
    let mut folder: Option<PathBuf> = None;
    let mut tokens = args.iter().map(|arg| -> &OsStr { arg.as_ref() });
    while let Some(token) = tokens.next() {
        match token.to_str() {
            Some(flag @ "--device-chain") => once(&mut device_chain, flag)?,
            Some(flag @ "--exit") => once(&mut exit, flag)?,
            Some(flag @ "--frames") => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{flag} needs a value"))?;
                if frames.replace(parse_frames(value)?).is_some() {
                    return Err(format!("{flag} is given twice"));
                }
            }
            Some(option) if option.starts_with('-') => {
                return Err(format!("unknown option {option}"))
            }
            _ => {
                if folder.replace(PathBuf::from(token)).is_some() {
                    return Err("only one project folder".to_owned());
                }
            }
        }
    }
    if device_chain && folder.is_some() {
        return Err("--device-chain and a project folder exclude each other".to_owned());
    }
    if exit && frames.is_none() {
        return Err("--exit needs --frames".to_owned());
    }
    Ok(WindowArgs {
        folder,
        device_chain,
        frames,
        exit,
    })
}

/// Runs `purloom window`; returns the process exit code: 0 closed, 1 could not open or draw, 2 usage.
pub fn window_command(
    args: &[impl AsRef<OsStr>],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let parsed = match parse_window_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{WINDOW_USAGE}");
            return 2;
        }
    };
    let legacy_ui = std::env::var("PURLOOM_LEGACY_UI")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if !legacy_ui && !parsed.device_chain {
        return match crate::v2_app::run_v2_window(&parsed) {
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
        };
    }

    let mut registry = ActionRegistry::builtins();
    let shortcuts_file = shortcut_path().filter(|_| !parsed.device_chain);
    if let Some(path) = shortcuts_file.as_deref() {
        match ActionRegistry::load_shortcuts(path) {
            Ok(loaded) => registry = loaded,
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "Could not read shortcuts at {}: {error}. Using defaults.",
                    path.display()
                );
            }
        }
    }
    let preferences_file = preferences_path().filter(|_| !parsed.device_chain);
    let (preferences, notices) = preferences_file
        .as_deref()
        .map_or_else(|| (Preferences::default(), Vec::new()), Preferences::load);
    match run_window(
        &parsed,
        registry,
        shortcuts_file,
        preferences_file,
        preferences,
        notices,
    ) {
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
