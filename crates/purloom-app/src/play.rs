use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{open_project, Project};
use purloom_engine::{
    audible_errors, compile, prepare_assets, Clock, Compiled, DiagnosticKind, ModuleRegistry,
    MonotonicClock, Preference,
};

use crate::audio::{
    tick_position, Backend, CompileFn, DeviceSelector, Session, SessionInputs, SessionState,
    SessionStatus,
};
use crate::export::describe;
use crate::lifecycle::{project_folder, resolve_input_project_file};
use crate::midi_inputs::MidiBackend;

pub const PLAY_USAGE: &str = "usage: purloom play <project> [--device ID] [--mute] [--seconds N]";
pub const NOTHING_TO_PLAY: &str =
    "there is nothing to play: no audible clip (pass --seconds to run the engine anyway)";

const MAX_SECONDS: f64 = 86_400.0;
const PAUSE: Duration = Duration::from_millis(100);
const LINE_INTERVAL_NS: u64 = 1_000_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct PlayArgs {
    pub project: PathBuf,
    pub device: DeviceSelector,
    pub mute: bool,
    pub seconds: Option<f64>,
}

pub fn parse_play_args(args: &[String]) -> Result<PlayArgs, String> {
    let mut positional = Vec::new();
    let mut device = None;
    let mut seconds = None;
    let mut mute = false;
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "--mute" => {
                if std::mem::replace(&mut mute, true) {
                    return Err("--mute is given twice".to_owned());
                }
            }
            "--device" | "--seconds" => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{token} needs a value"))?;
                let taken = if token == "--device" {
                    device.replace(parse_device(value)?).is_some()
                } else {
                    seconds.replace(parse_seconds(value)?).is_some()
                };
                if taken {
                    return Err(format!("{token} is given twice"));
                }
            }
            option if option.starts_with("--") => return Err(format!("unknown option {option}")),
            _ => positional.push(token),
        }
    }
    let [project] = positional.as_slice() else {
        return Err("expected exactly <project>".to_owned());
    };
    Ok(PlayArgs {
        project: PathBuf::from(project),
        device: device.unwrap_or(DeviceSelector::Default),
        mute,
        seconds,
    })
}

fn parse_device(value: &str) -> Result<DeviceSelector, String> {
    value.parse().map_err(|error| format!("--device: {error}"))
}

fn parse_seconds(value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(seconds) if seconds > 0.0 && seconds <= MAX_SECONDS => Ok(seconds),
        _ => Err(format!(
            "--seconds: {value:?} is not a number of seconds above 0 and up to {MAX_SECONDS}"
        )),
    }
}

/// One status line: rate, device, playhead, callbacks, xruns (driver reports plus missed deadlines), clipped samples and the peak since the last line.
pub fn format_status_line(status: &SessionStatus, peaks: [f32; 2]) -> String {
    let SessionStatus {
        state,
        rate,
        device,
        muted,
        snapshot,
        counters,
        ..
    } = status;
    let Some(rate) = rate.filter(|_| *state == SessionState::Running) else {
        return format!("{state} | {device}");
    };
    let seconds = snapshot.position as f64 / f64::from(rate);
    let peak = peaks[0].max(peaks[1]);
    let peak = if peak > 0.0 {
        format!("{:.2} dBFS", 20.0 * f64::from(peak).log10())
    } else {
        "silent".to_owned()
    };
    let xruns = counters.driver_xruns + snapshot.deadline_misses;
    let muted = if *muted { " | muted" } else { "" };
    format!(
        "{rate} Hz | {device} | {seconds:.3} s | callbacks {} | xruns {xruns} | clipped {} | peak {peak}{muted}",
        snapshot.callbacks, snapshot.clipped
    )
}

pub struct PlayLimits<'a> {
    pub seconds: Option<f64>,
    pub end_frame: &'a dyn Fn(u32) -> Option<i64>,
}

/// Plays until the limit is reached (exit 0) or the session cannot play any more (exit 1).
pub fn run_play(
    session: Session,
    clock: &dyn Clock,
    limits: &PlayLimits<'_>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    pause: &mut dyn FnMut(),
) -> u8 {
    run_play_with_notices(session, clock, limits, out, err, pause, Vec::new)
}

fn run_play_with_notices(
    mut session: Session,
    clock: &dyn Clock,
    limits: &PlayLimits<'_>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    pause: &mut dyn FnMut(),
    mut compile_notices: impl FnMut() -> Vec<String>,
) -> u8 {
    let _ = session.play();
    let mut printed = 0_u64;
    let mut running_since = None;
    let mut last_line: Option<u64> = None;
    loop {
        session.tick();
        let status = session.status();
        let fresh = usize::try_from(status.notices_total - printed)
            .unwrap_or(usize::MAX)
            .min(status.notices.len());
        for notice in &status.notices[status.notices.len() - fresh..] {
            let _ = writeln!(err, "notice: {notice}");
        }
        for notice in compile_notices() {
            let _ = writeln!(err, "notice: {notice}");
        }
        printed = status.notices_total;
        match status.state {
            SessionState::Failed | SessionState::Silent | SessionState::Faulted => {
                let _ = writeln!(err, "play {}", status.state);
                session.shutdown();
                return 1;
            }
            SessionState::Running => {
                let now = clock.now_ns();
                let since = *running_since.get_or_insert(now);
                if last_line.is_none_or(|at| now - at >= LINE_INTERVAL_NS) {
                    let line = format_status_line(&status, session.take_peaks());
                    let _ = writeln!(out, "{line}");
                    last_line = Some(now);
                }
                if finished(&status, now - since, limits) {
                    session.shutdown();
                    let _ = writeln!(out, "stopped");
                    return 0;
                }
            }
            SessionState::Starting | SessionState::Rebuilding => {}
        }
        pause();
    }
}

fn finished(status: &SessionStatus, elapsed_ns: u64, limits: &PlayLimits<'_>) -> bool {
    match limits.seconds {
        Some(seconds) => elapsed_ns as f64 >= seconds * 1e9,
        None => status
            .rate
            .and_then(limits.end_frame)
            .is_some_and(|end| status.snapshot.position >= end),
    }
}

struct Extent {
    rate: u32,
    frames: i64,
    notices: Vec<String>,
}

fn compile_audio(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
) -> Result<Compiled, String> {
    prepare_assets(project, store, rate).map_err(|error| error.to_string())?;
    compile(project, store, registry, rate).map_err(|error| error.to_string())
}

fn play_compile(
    project: Project,
    media_root: PathBuf,
    needs_content: bool,
    extent: Arc<Mutex<Option<Extent>>>,
) -> CompileFn {
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root, DEFAULT_BUDGET_BYTES);
    Box::new(move |rate| {
        let compiled = compile_audio(&project, &mut store, &registry, rate)?;
        let (mut errors, mut notices) = (Vec::new(), Vec::new());
        for diagnostic in audible_errors(&project, &compiled.diagnostics) {
            let message = describe(&project, diagnostic);
            if matches!(diagnostic.kind, DiagnosticKind::SampleUnavailable { .. }) {
                notices.push(message);
            } else {
                errors.push(message);
            }
        }
        if !errors.is_empty() {
            errors.extend(notices);
            return Err(errors.join("; "));
        }
        if needs_content && compiled.content_end <= 0 {
            return Err(NOTHING_TO_PLAY.to_owned());
        }
        let tail = i64::try_from(compiled.tail_frames).unwrap_or(i64::MAX);
        *extent.lock().unwrap_or_else(PoisonError::into_inner) = Some(Extent {
            rate,
            frames: compiled.content_end.saturating_add(tail),
            notices,
        });
        Ok(compiled.plan.into())
    })
}

#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub(crate) fn real_backend() -> Result<Box<dyn Backend>, String> {
    crate::audio::CpalBackend::new()
        .map(|backend| Box::new(backend) as Box<dyn Backend>)
        .map_err(|error| error.to_string())
}

#[cfg(not(any(windows, target_os = "macos", feature = "linux-audio")))]
pub(crate) fn real_backend() -> Result<Box<dyn Backend>, String> {
    Err(crate::audio::NOT_BUILT_MESSAGE.to_owned())
}

#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub(crate) fn real_midi() -> (Option<Box<dyn MidiBackend>>, Option<String>) {
    match crate::midir_backend::MidirBackend::new() {
        Ok(backend) => (Some(Box::new(backend)), None),
        Err(error) => (None, Some(format!("MIDI input is unavailable: {error}"))),
    }
}

#[cfg(not(any(windows, target_os = "macos", feature = "linux-audio")))]
pub(crate) fn real_midi() -> (Option<Box<dyn MidiBackend>>, Option<String>) {
    (None, None)
}

/// Runs `purloom play`; returns the process exit code: 0 stopped as asked, 1 could not play, 2 usage.
pub fn play_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let parsed = match parse_play_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{PLAY_USAGE}");
            return 2;
        }
    };
    play_project_with(
        &parsed,
        real_backend,
        real_midi,
        Arc::new(MonotonicClock::new()),
        stdout,
        stderr,
        &mut || thread::sleep(PAUSE),
    )
}

/// Opens the project and plays it through the given backends; the caller supplies the clock and what to do between two ticks.
pub fn play_project(
    args: &PlayArgs,
    backend: Box<dyn Backend>,
    midi: Option<Box<dyn MidiBackend>>,
    clock: Arc<dyn Clock>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    pause: &mut dyn FnMut(),
) -> u8 {
    play_project_with(
        args,
        || Ok(backend),
        || (midi, None),
        clock,
        out,
        err,
        pause,
    )
}

fn play_project_with(
    args: &PlayArgs,
    open_backend: impl FnOnce() -> Result<Box<dyn Backend>, String>,
    open_midi: impl FnOnce() -> (Option<Box<dyn MidiBackend>>, Option<String>),
    clock: Arc<dyn Clock>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    pause: &mut dyn FnMut(),
) -> u8 {
    let project_file = resolve_input_project_file(&args.project);
    let opened = match open_project(&project_file) {
        Ok(opened) => opened,
        Err(error) => {
            let _ = writeln!(
                err,
                "play failed: cannot open {}: {error}",
                project_file.display()
            );
            return 1;
        }
    };
    let project = opened.project;
    if let Some((track, insert)) = project.saved_inserts().first_key_value() {
        let _ = writeln!(
            err,
            "play failed: track {} has a saved external plugin slot {} that is not connected. Open the project in Studio and reconnect the plugin to play it there.",
            track.0, insert.slot_id
        );
        return 1;
    }
    let backend = match open_backend() {
        Ok(backend) => backend,
        Err(message) => {
            let _ = writeln!(err, "{message}");
            return 1;
        }
    };
    let (midi, midi_notice) = open_midi();
    if let Some(notice) = midi_notice {
        let _ = writeln!(err, "notice: {notice}");
    }
    let media_root = project_folder(&project_file).to_path_buf();
    let tempo = project.tempo_map().clone();
    let extent: Arc<Mutex<Option<Extent>>> = Arc::default();
    let compile = play_compile(
        project,
        media_root,
        args.seconds.is_none(),
        Arc::clone(&extent),
    );
    let session = Session::start(SessionInputs {
        backend,
        clock: Arc::clone(&clock),
        selector: args.device.clone(),
        preference: Preference::default(),
        midi,
        compile,
        position: tick_position(tempo),
        muted: args.mute,
    });
    let end_frame = |rate: u32| {
        extent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|known| known.rate == rate)
            .map(|known| known.frames)
    };
    let limits = PlayLimits {
        seconds: args.seconds,
        end_frame: &end_frame,
    };
    let notices = || {
        extent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .map_or_else(Vec::new, |known| std::mem::take(&mut known.notices))
    };
    run_play_with_notices(session, &*clock, &limits, out, err, pause, notices)
}
