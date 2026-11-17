use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use purloom_audio_io::{AssetStore, Dither, OutputFormat, DEFAULT_BUDGET_BYTES};
use purloom_core::{open_project, Project};
use purloom_engine::{
    audible_errors, compile, export_project, prepare_assets, Diagnostic, DiagnosticKind,
    ExportError, ExportRate, ExportReport, ExportSettings, GraphDiag, ModuleRegistry, Severity,
    Subject, EXPORT_RATES,
};

pub const EXPORT_USAGE: &str = "usage: purloom export <project> <out.wav> [--rate N] [--format 16|24|f32] [--dither none|tpdf] [--allow-unavailable]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportArgs {
    pub project: PathBuf,
    pub output: PathBuf,
    pub rate: ExportRate,
    pub format: OutputFormat,
    pub dither: Option<Dither>,
    pub allow_unavailable: bool,
}

pub fn parse_export_args(args: &[String]) -> Result<ExportArgs, String> {
    let mut positional = Vec::new();
    let mut rate = None;
    let mut format = None;
    let mut dither = None;
    let mut allow_unavailable = false;
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "--allow-unavailable" => allow_unavailable = true,
            "--rate" | "--format" | "--dither" => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{token} needs a value"))?;
                let taken = match token.as_str() {
                    "--rate" => rate.replace(parse_rate(value)?).is_some(),
                    "--format" => format.replace(parse_format(value)?).is_some(),
                    _ => dither.replace(parse_dither(value)?).is_some(),
                };
                if taken {
                    return Err(format!("{token} is given twice"));
                }
            }
            option if option.starts_with("--") => return Err(format!("unknown option {option}")),
            _ => positional.push(token),
        }
    }
    let [project, output] = positional.as_slice() else {
        return Err("expected exactly <project> and <out.wav>".to_owned());
    };
    Ok(ExportArgs {
        project: PathBuf::from(project),
        output: PathBuf::from(output),
        rate: rate.map_or(ExportRate::Current, ExportRate::Hz),
        format: format.unwrap_or(ExportSettings::default().format),
        dither,
        allow_unavailable,
    })
}

fn parse_rate(value: &str) -> Result<u32, String> {
    let hz: u32 = value
        .parse()
        .map_err(|_| format!("--rate: {value:?} is not a whole number of hertz"))?;
    if EXPORT_RATES.contains(&hz) {
        Ok(hz)
    } else {
        Err(format!(
            "--rate: {hz} Hz is not an export rate; choose one of {EXPORT_RATES:?}"
        ))
    }
}

fn parse_format(value: &str) -> Result<OutputFormat, String> {
    match value {
        "16" => Ok(OutputFormat::Pcm16),
        "24" => Ok(OutputFormat::Pcm24),
        "f32" => Ok(OutputFormat::Float32),
        _ => Err(format!("--format: {value:?} is not 16, 24 or f32")),
    }
}

fn parse_dither(value: &str) -> Result<Dither, String> {
    match value {
        "none" => Ok(Dither::None),
        "tpdf" => Ok(Dither::Tpdf),
        _ => Err(format!("--dither: {value:?} is not none or tpdf")),
    }
}

enum Failure {
    Usage(String),
    Run(String),
}

/// Runs `purloom export`; returns the process exit code: 0 done, 1 failed or audible errors, 2 usage.
pub fn export_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let parsed = match parse_export_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{EXPORT_USAGE}");
            return 2;
        }
    };
    match export_to_file(&parsed, stdout, stderr) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(Failure::Usage(message)) => {
            let _ = writeln!(stderr, "{message}\n{EXPORT_USAGE}");
            2
        }
        Err(Failure::Run(message)) => {
            let _ = writeln!(stderr, "export failed: {message}");
            1
        }
    }
}

fn export_to_file(
    args: &ExportArgs,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<bool, Failure> {
    let opened = open_project(&args.project).map_err(|error| {
        Failure::Run(format!("cannot open {}: {error}", args.project.display()))
    })?;
    let project = opened.project;
    let media_root = args
        .project
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    refuse_to_replace(args, media_root, &project)?;
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root.to_path_buf(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        rate: args.rate,
        format: args.format,
        dither: args.dither,
        ..ExportSettings::default()
    };
    let engine_rate = project.preferred_sample_rate();
    let mut pending = PendingFile::create(&args.output).map_err(|error| {
        Failure::Run(format!("cannot create {}: {error}", args.output.display()))
    })?;
    let exported = export_project(
        &project,
        &mut store,
        &registry,
        engine_rate,
        &settings,
        pending.writer(),
    );
    let report = match exported {
        Ok(report) => report,
        Err(ExportError::NothingToExport) => {
            let rate = match args.rate {
                ExportRate::Hz(hz) => hz,
                ExportRate::Current => engine_rate,
            };
            let reasons = explain_silence(&project, &mut store, &registry, rate);
            for line in &reasons {
                let _ = writeln!(stderr, "{line}");
            }
            return Err(Failure::Run(ExportError::NothingToExport.to_string()));
        }
        Err(error) => return Err(Failure::Run(error.to_string())),
    };
    pending.commit().map_err(|error| {
        Failure::Run(format!("cannot write {}: {error}", args.output.display()))
    })?;
    let blocking = audible_errors(&project, &report.diagnostics).len();
    write_summary(stdout, args, &project, &report)
        .map_err(|error| Failure::Run(error.to_string()))?;
    if blocking > 0 && !args.allow_unavailable {
        let _ = writeln!(
            stderr,
            "{blocking} audible error(s) above; {} was written anyway, pass --allow-unavailable to accept them",
            args.output.display()
        );
        return Ok(false);
    }
    Ok(true)
}

fn refuse_to_replace(
    args: &ExportArgs,
    media_root: &Path,
    project: &Project,
) -> Result<(), Failure> {
    let same = |other: &Path| match (fs::canonicalize(&args.output), fs::canonicalize(other)) {
        (Ok(output), Ok(other)) => output == other,
        _ => false,
    };
    if same(&args.project) {
        return Err(Failure::Usage(format!(
            "{} is the project file; choose another output",
            args.output.display()
        )));
    }
    if let Some(asset) = project
        .assets()
        .values()
        .find(|asset| same(&media_root.join(&asset.rel_path)))
    {
        return Err(Failure::Usage(format!(
            "{} is the audio file of asset #{} ({:?}); choose another output",
            args.output.display(),
            asset.id.0,
            asset.rel_path
        )));
    }
    Ok(())
}

fn explain_silence(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
) -> Vec<String> {
    if prepare_assets(project, store, rate).is_err() {
        return Vec::new();
    }
    match compile(project, store, registry, rate) {
        Ok(compiled) => compiled
            .diagnostics
            .iter()
            .map(|diagnostic| describe(project, diagnostic))
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn write_summary(
    out: &mut dyn Write,
    args: &ExportArgs,
    project: &Project,
    report: &ExportReport,
) -> io::Result<()> {
    let seconds = report.frames as f64 / f64::from(report.rate);
    let format = match args.format {
        OutputFormat::Pcm16 => "16-bit",
        OutputFormat::Pcm24 => "24-bit",
        OutputFormat::Float32 => "32-bit float",
    };
    let peak = if report.peak > 0.0 {
        format!("{:.2} dBFS", 20.0 * f64::from(report.peak).log10())
    } else {
        "silent".to_owned()
    };
    writeln!(out, "exported {}", args.output.display())?;
    writeln!(
        out,
        "{} Hz, stereo, {format}, {} frames ({seconds:.3} s)",
        report.rate, report.frames
    )?;
    writeln!(
        out,
        "peak {peak}, clipped {}, non-finite samples silenced {}",
        report.clipped, report.sanitized
    )?;
    let heard = audible_errors(project, &report.diagnostics);
    for diagnostic in &report.diagnostics {
        let silent = diagnostic.severity == Severity::Error
            && !heard.iter().any(|found| std::ptr::eq(*found, diagnostic));
        writeln!(
            out,
            "{}: {}{}",
            match diagnostic.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            },
            describe(project, diagnostic),
            if silent { " (not audible)" } else { "" }
        )?;
    }
    Ok(())
}

pub(crate) fn describe(project: &Project, diagnostic: &Diagnostic) -> String {
    let subject = match diagnostic.subject {
        Subject::Track(id) => match project.tracks().iter().find(|track| track.id == id) {
            Some(track) => format!("track {:?}", track.name),
            None => format!("track #{}", id.0),
        },
        Subject::Clip(id) => match project.clips().get(&id) {
            Some(clip) => format!("clip #{} on track #{}", id.0, clip.track.0),
            None => format!("clip #{}", id.0),
        },
        Subject::Asset(id) => match project.assets().get(&id) {
            Some(asset) => format!("asset #{} ({:?})", id.0, asset.rel_path),
            None => format!("asset #{}", id.0),
        },
        Subject::Device(id) => match project.device(id) {
            Some(device) => format!("device #{} ({})", id.0, device.kind),
            None => format!("device #{}", id.0),
        },
    };
    let problem = match &diagnostic.kind {
        DiagnosticKind::AssetUnavailable(failure) => failure.to_string(),
        DiagnosticKind::ChannelsDropped => "only the first two channels are used".to_owned(),
        DiagnosticKind::ClipTooShort => {
            "the clip is shorter than one frame at this rate".to_owned()
        }
        DiagnosticKind::ClipOutOfRange => "the clip lies outside the usable timeline".to_owned(),
        DiagnosticKind::OverlapDepthExceeded => "too many clips overlap on the track".to_owned(),
        DiagnosticKind::UnknownModule => "unknown device module or version, bypassed".to_owned(),
        DiagnosticKind::UnknownParam(key) => format!("unknown parameter {key:?} ignored"),
        DiagnosticKind::Graph(diag) => graph_problem(diag),
        DiagnosticKind::TooDeep => {
            "devices are nested too deeply, the inner ones are skipped".to_owned()
        }
        DiagnosticKind::DanglingTarget => {
            "a parameter that a panel, preset or lane points at no longer exists".to_owned()
        }
        DiagnosticKind::LaneConflict => {
            "two automation lanes drive one parameter, the lower id wins".to_owned()
        }
        DiagnosticKind::LaneNotLive => {
            "an automation lane points at a parameter that cannot change while playing, it is not applied"
                .to_owned()
        }
    };
    format!("{subject}: {problem}")
}

fn graph_problem(diag: &GraphDiag) -> String {
    match diag {
        GraphDiag::UnknownModule(node) => format!("node #{node} is an unknown module, skipped"),
        GraphDiag::UnknownKey { node, key } => {
            format!("node #{node} has no port or parameter {key:?}")
        }
        GraphDiag::BadWire { wire, error } => format!("wire #{wire} cannot connect: {error:?}"),
        GraphDiag::UnitMismatch { wire } => format!("wire #{wire} joins different units"),
        GraphDiag::VoiceIntoGlobal { wire } => {
            format!("wire #{wire} leaves a voice region except through a voice sum, skipped")
        }
        GraphDiag::RegionConflict { node } => {
            format!("node #{node} would join two voice regions, skipped")
        }
        GraphDiag::Cycle(nodes) => format!("nodes {nodes:?} form a cycle, skipped"),
        GraphDiag::FanIn { node, key } => {
            format!("too many wires into {key:?} of node #{node}, the first ones are kept")
        }
        GraphDiag::TooLarge("events") => {
            "the track holds too many notes, the latest ones are left out".to_owned()
        }
        GraphDiag::TooLarge(reason) => {
            format!("the device graph is too large ({reason}), bypassed")
        }
    }
}

struct PendingFile {
    path: PathBuf,
    target: PathBuf,
    writer: Option<BufWriter<File>>,
}

impl PendingFile {
    fn create(target: &Path) -> io::Result<Self> {
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file name"))?
            .to_string_lossy()
            .into_owned();
        for attempt in 0..1_000_u32 {
            let path =
                target.with_file_name(format!(".{name}.{}.{attempt}.partial", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        target: target.to_path_buf(),
                        writer: Some(BufWriter::new(file)),
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free temporary name",
        ))
    }

    fn writer(&mut self) -> &mut BufWriter<File> {
        self.writer
            .as_mut()
            .expect("the writer is present until commit")
    }

    fn commit(mut self) -> io::Result<()> {
        let file = self
            .writer
            .take()
            .expect("the writer is present until commit")
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&self.path, &self.target)?;
        self.path = PathBuf::new();
        Ok(())
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        self.writer.take();
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use purloom_core::{Project, TrackId};
    use purloom_engine::{Diagnostic, DiagnosticKind, GraphDiag, Subject};

    use super::describe;

    fn said(kind: DiagnosticKind) -> String {
        let diagnostic = Diagnostic::new(Subject::Track(TrackId(7)), kind);
        describe(&Project::new(), &diagnostic)
    }

    #[test]
    fn the_graph_diagnostics_are_told_in_words() {
        let key = || "freq".to_owned();
        let graph = DiagnosticKind::Graph;
        let cases = [
            (
                DiagnosticKind::TooDeep,
                "devices are nested too deeply, the inner ones are skipped",
            ),
            (
                DiagnosticKind::DanglingTarget,
                "a parameter that a panel, preset or lane points at no longer exists",
            ),
            (
                DiagnosticKind::LaneConflict,
                "two automation lanes drive one parameter, the lower id wins",
            ),
            (
                graph(GraphDiag::UnknownModule(3)),
                "node #3 is an unknown module, skipped",
            ),
            (
                graph(GraphDiag::UnknownKey {
                    node: 3,
                    key: key(),
                }),
                "node #3 has no port or parameter \"freq\"",
            ),
            (
                graph(GraphDiag::UnitMismatch { wire: 4 }),
                "wire #4 joins different units",
            ),
            (
                graph(GraphDiag::VoiceIntoGlobal { wire: 4 }),
                "wire #4 leaves a voice region except through a voice sum, skipped",
            ),
            (
                graph(GraphDiag::RegionConflict { node: 3 }),
                "node #3 would join two voice regions, skipped",
            ),
            (
                graph(GraphDiag::Cycle(vec![3, 4])),
                "nodes [3, 4] form a cycle, skipped",
            ),
            (
                graph(GraphDiag::FanIn {
                    node: 3,
                    key: key(),
                }),
                "too many wires into \"freq\" of node #3, the first ones are kept",
            ),
            (
                graph(GraphDiag::TooLarge("project")),
                "the device graph is too large (project), bypassed",
            ),
        ];
        for (kind, text) in cases {
            assert_eq!(said(kind), format!("track #7: {text}"));
        }
    }

    #[test]
    fn a_cut_note_table_is_not_called_a_bypassed_graph() {
        let text = said(DiagnosticKind::Graph(GraphDiag::TooLarge("events")));
        assert!(
            text.contains("too many notes") && !text.contains("bypassed"),
            "{text}"
        );
    }

    #[test]
    fn a_lane_that_is_not_live_is_described() {
        let text = said(DiagnosticKind::LaneNotLive);
        assert!(
            text.starts_with("track #7: ") && text.contains("automation lane"),
            "{text}"
        );
    }
}
