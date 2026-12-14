use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use purloom_audio_io::{AssetFailure, AssetStore, Dither, OutputFormat, DEFAULT_BUDGET_BYTES};
use purloom_core::{open_project, Project, MAX_TIME};
use purloom_engine::{
    audible_errors, compile, export_project_with_render_inserts, prepare_assets, Diagnostic,
    DiagnosticKind, ExportError, ExportRange, ExportRate, ExportReport, ExportSettings, GraphDiag,
    HostedPluginSlot, ModuleRegistry, PluginDescriptor, PluginOpaqueState, RenderInsert, Severity,
    Subject, SupervisorConfig, WorkerPluginSpec, EXPORT_RATES, MAX_DAG_WORKERS,
};

use crate::lifecycle::{project_folder, resolve_input_project_file};

pub const EXPORT_USAGE: &str = "usage: purloom export <project> <out.wav> [--rate N] [--format 16|24|f32] [--dither none|tpdf] [--budget BYTES] [--allow-unavailable]";
pub(crate) const REWRITTEN_WAV_EXISTS: &str =
    "Only WAV export is available, and the .wav file already exists. Choose another name.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportArgs {
    pub project: PathBuf,
    pub output: PathBuf,
    pub rate: ExportRate,
    pub format: OutputFormat,
    pub dither: Option<Dither>,
    pub asset_budget_bytes: u64,
    pub allow_unavailable: bool,
}

pub fn parse_export_args(args: &[String]) -> Result<ExportArgs, String> {
    let mut positional = Vec::new();
    let mut rate = None;
    let mut format = None;
    let mut dither = None;
    let mut budget = None;
    let mut allow_unavailable = false;
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "--allow-unavailable" => allow_unavailable = true,
            "--rate" | "--format" | "--dither" | "--budget" => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{token} needs a value"))?;
                let taken = match token.as_str() {
                    "--rate" => rate.replace(parse_rate(value)?).is_some(),
                    "--format" => format.replace(parse_format(value)?).is_some(),
                    "--dither" => dither.replace(parse_dither(value)?).is_some(),
                    _ => budget.replace(parse_budget(value)?).is_some(),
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
        asset_budget_bytes: budget.unwrap_or(DEFAULT_BUDGET_BYTES),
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

fn parse_budget(value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("--budget: {value:?} is not a nonnegative whole number of bytes"))
}

#[derive(Debug)]
pub(crate) enum Failure {
    Usage(String),
    Run(String),
    Nothing(Vec<String>),
    AssetBudget(Vec<String>),
    Cancelled,
}

impl Failure {
    pub(crate) fn into_lines(self) -> Vec<String> {
        match self {
            Self::Usage(message) | Self::Run(message) => vec![message],
            Self::Nothing(reasons) => {
                let mut lines = vec![ExportError::NothingToExport.to_string()];
                lines.extend(reasons);
                lines
            }
            Self::AssetBudget(reasons) => {
                let mut lines = vec!["the export asset budget is too small".to_owned()];
                lines.extend(reasons);
                lines
            }
            Self::Cancelled => vec![Cancelled.to_string()],
        }
    }
}

pub(crate) struct Rendered {
    pub(crate) report: ExportReport,
    pub(crate) audible_errors: usize,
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
        Err(Failure::Nothing(reasons)) => {
            for line in &reasons {
                let _ = writeln!(stderr, "{line}");
            }
            let _ = writeln!(stderr, "export failed: {}", ExportError::NothingToExport);
            1
        }
        Err(failure @ Failure::AssetBudget(_)) => {
            for line in failure.into_lines() {
                let _ = writeln!(stderr, "{line}");
            }
            let _ = writeln!(stderr, "increase --budget or pass --allow-unavailable");
            1
        }
        Err(Failure::Cancelled) => {
            let _ = writeln!(stderr, "export failed: {Cancelled}");
            1
        }
    }
}

fn export_to_file(
    args: &ExportArgs,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<bool, Failure> {
    let project_file = resolve_input_project_file(&args.project);
    let opened = open_project(&project_file).map_err(|error| {
        Failure::Run(format!("cannot open {}: {error}", project_file.display()))
    })?;
    let project = opened.project;
    let pending = begin(&args.output, &project_file, &project)?;
    let settings = settings_for(
        args.rate,
        args.format,
        args.dither,
        ExportRange::Arrangement,
    );
    let media_root = project_folder(&project_file);
    let pace = Pace {
        gauge: &Gauge::default(),
        wake: &|| {},
    };
    let engine_rate = project.preferred_sample_rate();
    let assets = ExportAssets {
        budget_bytes: args.asset_budget_bytes,
        allow_unavailable: args.allow_unavailable,
        mix: ExportMix::new(1),
    };
    let rendered = run_export(
        &project,
        media_root,
        engine_rate,
        &settings,
        assets,
        pending,
        pace,
    )?;
    write_summary(stdout, args, &project, &rendered.report)
        .map_err(|error| Failure::Run(error.to_string()))?;
    if rendered.audible_errors > 0 && !args.allow_unavailable {
        let _ = writeln!(
            stderr,
            "{} audible error(s) above; {} was written anyway, pass --allow-unavailable to accept them",
            rendered.audible_errors,
            args.output.display()
        );
        return Ok(false);
    }
    Ok(true)
}

pub(crate) fn settings_for(
    rate: ExportRate,
    format: OutputFormat,
    dither: Option<Dither>,
    range: ExportRange,
) -> ExportSettings {
    ExportSettings {
        rate,
        format,
        dither,
        range,
        ..ExportSettings::default()
    }
}

pub(crate) fn check_range(range: &ExportRange) -> Result<(), Failure> {
    match range {
        ExportRange::Ticks(ticks)
            if ticks.start.0 < 0 || ticks.end <= ticks.start || ticks.end.0 > MAX_TIME =>
        {
            Err(Failure::Usage(
                "the export range must start at tick 0 or later and end after it".to_owned(),
            ))
        }
        _ => Ok(()),
    }
}

pub(crate) fn begin(
    output: &Path,
    project_file: &Path,
    project: &Project,
) -> Result<PendingFile, Failure> {
    begin_with_publication(output, project_file, project, ExportPublication::Replace)
}

pub(crate) fn begin_with_publication(
    output: &Path,
    project_file: &Path,
    project: &Project,
    publication: ExportPublication,
) -> Result<PendingFile, Failure> {
    let cannot_create = |error| {
        Failure::Run(format!(
            "cannot create file: {error} ({})",
            output.display()
        ))
    };
    if publication == ExportPublication::CreateNew {
        match fs::symlink_metadata(output) {
            Ok(_) => return Err(Failure::Run(REWRITTEN_WAV_EXISTS.to_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(cannot_create(error)),
        }
    }
    refuse_to_replace(output, project_file, project)?;
    PendingFile::create(output, publication).map_err(cannot_create)
}

#[derive(Clone, Copy)]
pub(crate) struct Pace<'a> {
    pub(crate) gauge: &'a Gauge,
    pub(crate) wake: &'a (dyn Fn() + Send + Sync),
}

impl Pace<'_> {
    pub(crate) fn ring(&self) {
        let _ = catch_unwind(AssertUnwindSafe(|| (self.wake)()));
    }
}

#[derive(Clone)]
pub(crate) struct ExportInsert {
    pub(crate) config: SupervisorConfig,
    pub(crate) spec: WorkerPluginSpec,
    pub(crate) state: Option<PluginOpaqueState>,
    /// Pinned by an explicit local scan and activation, never populated from a project.
    pub(crate) verified_binary_hash: Option<[u8; 32]>,
}

pub(crate) use purloom_engine::local_insert_hash;

pub(crate) fn matches_saved_insert(
    saved: &purloom_core::SavedInsert,
    slot_id: u64,
    desc: &PluginDescriptor,
    insert: &ExportInsert,
) -> bool {
    RenderInsert::matches_recipe(
        saved,
        slot_id,
        desc,
        &insert.spec,
        insert.verified_binary_hash,
        insert.state.as_ref(),
    )
}

pub(crate) struct MixInsert {
    pub(crate) slot_id: u64,
    pub(crate) bus_id: u64,
    pub(crate) descriptor: PluginDescriptor,
    pub(crate) insert: ExportInsert,
}

impl MixInsert {
    pub(crate) fn instantiate(&self, rate: u32) -> Result<HostedPluginSlot, Failure> {
        self.instantiate_for_render(rate)
            .map(RenderInsert::into_slot)
    }

    fn instantiate_for_render(&self, rate: u32) -> Result<RenderInsert, Failure> {
        RenderInsert::instantiate(
            self.slot_id,
            self.bus_id,
            &self.descriptor,
            rate,
            &self.insert.config,
            &self.insert.spec,
            self.insert.state.as_ref(),
            self.insert.verified_binary_hash,
        )
        .map_err(|reason| {
            Failure::Run(format!(
                "无法离线渲染插件 {}：{reason}",
                self.descriptor.stable_id
            ))
        })
    }
}

pub(crate) struct ExportMix {
    dag_workers: usize,
    pub(crate) inserts: Vec<MixInsert>,
}

impl ExportMix {
    /// A saved insert is part of the sound, not a missing sample that can be waived.
    pub(crate) fn require_saved_inserts(
        &self,
        project: &Project,
        only_track: Option<purloom_core::TrackId>,
    ) -> Result<(), String> {
        if project.saved_inserts().is_empty() {
            return Ok(());
        }
        let mut linked = std::collections::BTreeMap::new();
        for slot in &self.inserts {
            if linked
                .insert(purloom_core::TrackId(slot.bus_id), slot)
                .is_some()
            {
                return Err(format!("轨道 {} 有重复的外部插件连接。", slot.bus_id));
            }
        }
        for (&track, saved) in project.saved_inserts() {
            if only_track.is_some_and(|id| id != track) {
                continue;
            }
            if !linked.get(&track).is_some_and(|slot| {
                matches_saved_insert(saved, slot.slot_id, &slot.descriptor, &slot.insert)
            }) {
                return Err(format!(
    "轨道 {} 的已保存外部插件槽 {} 未连接或状态不匹配，请先在本机重新连接后再导出。",
    track.0, saved.slot_id
));
            }
        }
        Ok(())
    }

    pub(crate) fn new(workers: usize) -> Self {
        Self {
            dag_workers: workers.clamp(1, MAX_DAG_WORKERS),
            inserts: Vec::new(),
        }
    }
}

pub(crate) struct ExportAssets {
    pub(crate) budget_bytes: u64,
    pub(crate) allow_unavailable: bool,
    pub(crate) mix: ExportMix,
}

pub(crate) fn run_export(
    project: &Project,
    media_root: &Path,
    engine_rate: u32,
    settings: &ExportSettings,
    assets: ExportAssets,
    mut pending: PendingFile,
    pace: Pace<'_>,
) -> Result<Rendered, Failure> {
    let report = render_into(
        project,
        media_root,
        engine_rate,
        settings,
        &assets,
        pending.writer(),
        pace,
    )?;
    finish_render(project, assets, pending, pace, report)
}

fn finish_render(
    project: &Project,
    assets: ExportAssets,
    pending: PendingFile,
    pace: Pace<'_>,
    report: ExportReport,
) -> Result<Rendered, Failure> {
    if pace.gauge.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let heard = audible_errors(project, &report.diagnostics);
    if !assets.allow_unavailable {
        let reasons: Vec<_> = heard
            .iter()
            .filter(|diagnostic| {
                matches!(
                    diagnostic.kind,
                    DiagnosticKind::AssetUnavailable(AssetFailure::TooLarge { .. })
                        | DiagnosticKind::SampleUnavailable {
                            failure: AssetFailure::TooLarge { .. },
                            ..
                        }
                )
            })
            .map(|diagnostic| describe(project, diagnostic))
            .collect();
        if !reasons.is_empty() {
            return Err(Failure::AssetBudget(reasons));
        }
    }
    let target = pending.target.clone();
    pending
        .commit()
        .map_err(|error| Failure::Run(format!("cannot write {}: {error}", target.display())))?;
    Ok(Rendered {
        audible_errors: heard.len(),
        report,
    })
}

fn render_into<W: Write>(
    project: &Project,
    media_root: &Path,
    engine_rate: u32,
    settings: &ExportSettings,
    assets: &ExportAssets,
    out: W,
    pace: Pace<'_>,
) -> Result<ExportReport, Failure> {
    if pace.gauge.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    assets
        .mix
        .require_saved_inserts(project, None)
        .map_err(Failure::Run)?;
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root.to_path_buf(), assets.budget_bytes);
    let rate = settings
        .rate
        .resolve(engine_rate)
        .map_err(|e| Failure::Run(e.to_string()))?;
    let mut inserts = Vec::with_capacity(assets.mix.inserts.len());
    for insert in &assets.mix.inserts {
        if pace.gauge.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        inserts.push(insert.instantiate_for_render(rate)?);
    }
    let exported = export_project_with_render_inserts(
        project,
        &mut store,
        &registry,
        engine_rate,
        settings,
        assets.mix.dag_workers,
        inserts,
        ProgressWriter::new(out, pace),
    );
    match exported {
        Ok(report) => Ok(report),
        Err(ExportError::NothingToExport) => {
            let rate = match settings.rate {
                ExportRate::Hz(hz) => hz,
                ExportRate::Current => engine_rate,
            };
            Err(Failure::Nothing(explain_silence(
                project, &mut store, &registry, rate,
            )))
        }
        Err(ExportError::Io(error)) if Cancelled::is_in(&error) => Err(Failure::Cancelled),
        Err(error) => Err(Failure::Run(error.to_string())),
    }
}

fn refuse_to_replace(output: &Path, project_file: &Path, project: &Project) -> Result<(), Failure> {
    let destination = fs::canonicalize(output).ok();
    let parent = fs::canonicalize(project_folder(output)).ok();
    let same = |other: &Path| {
        if output == other {
            return true;
        }
        if destination
            .as_ref()
            .is_some_and(|path| fs::canonicalize(other).is_ok_and(|resolved| resolved == *path))
        {
            return true;
        }
        let (Some(name), Some(leaf), Some(parent)) =
            (output.file_name(), other.file_name(), parent.as_ref())
        else {
            return false;
        };
        let same_name = name == leaf || (cfg!(windows) && name.eq_ignore_ascii_case(leaf));
        same_name && fs::canonicalize(project_folder(other)).is_ok_and(|path| path == *parent)
    };
    if same(project_file) {
        return Err(Failure::Usage(format!(
            "{} is the project file; choose another output",
            output.display()
        )));
    }
    let media_root = project_folder(project_file);
    if let Some(asset) = project
        .assets()
        .values()
        .find(|asset| same(&media_root.join(&asset.rel_path)))
    {
        return Err(Failure::Usage(format!(
            "{} is the audio file of asset #{} ({:?}); choose another output",
            output.display(),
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
        Subject::Clip(id) => match project.audio_clip(id) {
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
        DiagnosticKind::SampleUnavailable { slot, asset, failure } => {
            let id = asset.0;
            let path = project.assets().get(asset).map_or(String::new(), |asset| format!(" ({:?})", asset.rel_path));
            format!("slot {slot:?}, asset #{id}{path}: {failure}")
        }
        DiagnosticKind::SampleChannelsDropped { slot, asset } => {
            format!("slot {slot:?}, asset #{}: only the first two channels are used", asset.0)
        }
        DiagnosticKind::UnknownAssetSlot(slot) => format!("unknown asset slot {slot:?} ignored"),
        DiagnosticKind::ChannelsDropped => "only the first two channels are used".to_owned(),
        DiagnosticKind::ClipTooShort => {
            "the clip is shorter than one frame at this rate".to_owned()
        }
        DiagnosticKind::ClipOutOfRange => "the clip lies outside the usable timeline".to_owned(),
        DiagnosticKind::Stretch(failure) => failure.to_string(),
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

pub(crate) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportPublication {
    Replace,
    CreateNew,
}

pub(crate) struct PendingFile {
    path: PathBuf,
    target: PathBuf,
    writer: Option<BufWriter<File>>,
    publication: ExportPublication,
}

impl PendingFile {
    fn create(target: &Path, publication: ExportPublication) -> io::Result<Self> {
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
                        publication,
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

    pub(crate) fn pin(&mut self) {
        self.path = absolute(&self.path);
        self.target = absolute(&self.target);
    }

    pub(crate) fn write_new(target: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut pending = Self::create(target, ExportPublication::CreateNew)?;
        pending.writer().write_all(bytes)?;
        pending.commit()
    }

    pub(crate) fn writer(&mut self) -> &mut BufWriter<File> {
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
        match self.publication {
            ExportPublication::Replace => {
                fs::rename(&self.path, &self.target)?;
                self.path = PathBuf::new();
            }
            ExportPublication::CreateNew => fs::hard_link(&self.path, &self.target)?,
        }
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

#[derive(Debug, Default)]
pub(crate) struct Gauge {
    written: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
}

impl Gauge {
    pub(crate) fn written(&self) -> u64 {
        self.written.load(Ordering::Acquire)
    }

    pub(crate) fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::Acquire)).filter(|total| *total > 0)
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

#[derive(Debug)]
struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

impl Cancelled {
    fn error() -> io::Error {
        io::Error::other(Self)
    }

    fn is_in(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|inner| inner.is::<Cancelled>())
    }
}

const HEADER_LIMIT: usize = 256;
const WAKE_STEPS: u64 = 64;

enum Header {
    Total(u64),
    Incomplete,
    Malformed,
}

fn stream_length(head: &[u8]) -> Header {
    if head.len() >= 4 && &head[..4] != b"RIFF" {
        return Header::Malformed;
    }
    if head.len() >= 12 && &head[8..12] != b"WAVE" {
        return Header::Malformed;
    }
    let mut at: u64 = 12;
    loop {
        let chunk = usize::try_from(at)
            .ok()
            .and_then(|start| head.get(start..start.checked_add(8)?));
        let Some(chunk) = chunk else {
            return Header::Incomplete;
        };
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let padded = size + (size & 1);
        if &chunk[..4] == b"data" {
            return Header::Total(at + 8 + padded);
        }
        at += 8 + padded;
    }
}

pub(crate) struct ProgressWriter<'a, W: Write> {
    inner: W,
    pace: Pace<'a>,
    head: Vec<u8>,
    sniffing: bool,
    steps: u64,
}

impl<'a, W: Write> ProgressWriter<'a, W> {
    pub(crate) fn new(inner: W, pace: Pace<'a>) -> Self {
        Self {
            inner,
            pace,
            head: Vec::new(),
            sniffing: true,
            steps: 0,
        }
    }

    fn observe(&mut self, bytes: &[u8]) {
        if self.sniffing {
            self.sniff(bytes);
        }
        let gauge = self.pace.gauge;
        let count = bytes.len() as u64;
        let written = gauge.written.fetch_add(count, Ordering::AcqRel) + count;
        let Some(total) = gauge.total() else {
            return;
        };
        let step = u128::from(written.min(total)) * u128::from(WAKE_STEPS) / u128::from(total);
        let step = step as u64;
        if step > self.steps {
            self.steps = step;
            self.pace.ring();
        }
    }

    fn sniff(&mut self, bytes: &[u8]) {
        let room = HEADER_LIMIT - self.head.len();
        self.head.extend_from_slice(&bytes[..bytes.len().min(room)]);
        match stream_length(&self.head) {
            Header::Total(total) => {
                self.pace.gauge.total.store(total, Ordering::Release);
                self.sniffing = false;
            }
            Header::Incomplete if self.head.len() < HEADER_LIMIT => {}
            Header::Incomplete | Header::Malformed => self.sniffing = false,
        }
        if !self.sniffing {
            self.head = Vec::new();
        }
    }
}

impl<W: Write> Write for ProgressWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.pace.gauge.is_cancelled() {
            return Err(Cancelled::error());
        }
        let accepted = self.inner.write(buf)?;
        self.observe(&buf[..accepted]);
        Ok(accepted)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::AtomicUsize;

    use purloom_audio_io::{encode_wav, import_wav};
    use purloom_core::{AssetId, Command, History, Tick, TrackId};

    use super::*;

    pub(crate) struct Dir(pub(crate) PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FullAfter(usize);

    impl Write for FullAfter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::other("disk full"));
            }
            let taken = buf.len().min(self.0);
            self.0 -= taken;
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub(crate) fn audible_project(dir: &Path) -> Project {
        let source = dir.join("source.wav");
        let samples = vec![0.5_f32; 2 * 9_000];
        let bytes = encode_wav(&samples, 2, 48_000, OutputFormat::Float32, Dither::None);
        fs::write(&source, bytes.unwrap()).unwrap();
        let imported = import_wav(dir, &source).unwrap();
        let mut project = Project::new();
        let mut history = History::new();
        let asset = AssetId(project.next_id());
        history.do_(&mut project, imported.add_asset()).unwrap();
        let track = TrackId(project.next_id());
        let name = "track".to_owned();
        history
            .do_(&mut project, Command::AddTrack { name })
            .unwrap();
        let clip = Command::AddClip {
            track,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: 9_000,
        };
        history.do_(&mut project, clip).unwrap();
        project
    }

    fn local_fixture(
        path: PathBuf,
        format: purloom_engine::PluginFormat,
        track: TrackId,
        bytes: Vec<u8>,
    ) -> (purloom_core::SavedInsert, MixInsert) {
        use purloom_core::{SavedInsert, SavedInsertFormat};
        use purloom_engine::{make_mock_descriptor, PluginFormat};
        let mut descriptor = make_mock_descriptor(98, "test.verified", format, 0);
        descriptor.path = path.clone();
        let stable_id = descriptor.stable_id.clone();
        let state = PluginOpaqueState::new(format, &stable_id, &descriptor.version, bytes, 3);
        let binary_hash = *purloom_audio_io::ContentDigest::from_bytes(b"local binary").as_bytes();
        let (kind, spec) = match format {
            PluginFormat::Clap => (
                SavedInsertFormat::Clap,
                WorkerPluginSpec::Clap { path, stable_id },
            ),
            PluginFormat::Vst3 => (
                SavedInsertFormat::Vst3,
                WorkerPluginSpec::Vst3 { path, stable_id },
            ),
        };
        let saved = SavedInsert {
            slot_id: 98,
            format: kind,
            stable_id: descriptor.stable_id.clone(),
            name: descriptor.name.clone(),
            version: descriptor.version.clone(),
            binary_hash,
            state: state.blob.clone(),
            state_hash: state.blake3_hash,
        };
        let insert = ExportInsert {
            config: SupervisorConfig::default()
                .with_worker_binary(descriptor.path.with_extension("no-worker")),
            spec,
            state: Some(state),
            verified_binary_hash: Some(binary_hash),
        };
        (
            saved,
            MixInsert {
                slot_id: 98,
                bus_id: track.0,
                descriptor,
                insert,
            },
        )
    }

    #[test]
    fn saved_insert_requires_local_native_identity_and_exact_verified_state_even_when_empty() {
        use purloom_engine::PluginFormat;
        for format in [PluginFormat::Clap, PluginFormat::Vst3] {
            let path = absolute(&std::env::temp_dir()).join("unopened local plug-in");
            let (saved, slot) = local_fixture(path, format, TrackId(8), vec![]);
            let desc = &slot.descriptor;
            let live = &slot.insert;
            assert!(matches_saved_insert(&saved, 98, desc, live));
            assert!(!matches_saved_insert(&saved, 99, desc, live));
            let mut newer = desc.clone();
            newer.version.push('2');
            assert!(!matches_saved_insert(&saved, 98, &newer, live));
            let mut other = desc.clone();
            other.path.set_file_name("unverified alias");
            assert!(!matches_saved_insert(&saved, 98, &other, live));
            let mut replaced = live.clone();
            replaced.spec = WorkerPluginSpec::Gain(1.0);
            assert!(!matches_saved_insert(&saved, 98, desc, &replaced));
            let mut unverified = live.clone();
            unverified.verified_binary_hash = None;
            assert!(!matches_saved_insert(&saved, 98, desc, &unverified));
            unverified.verified_binary_hash = Some([0; 32]);
            assert!(!matches_saved_insert(&saved, 98, desc, &unverified));
            let mut wrong_version = live.clone();
            wrong_version.state.as_mut().unwrap().version.push('2');
            assert!(!matches_saved_insert(&saved, 98, desc, &wrong_version));
            let mut absent = live.clone();
            absent.state = None;
            assert!(!matches_saved_insert(&saved, 98, desc, &absent));
            let mut corrupt = saved.clone();
            corrupt.state = vec![9].into();
            assert!(!matches_saved_insert(&corrupt, 98, desc, live));
            let mut forged = live.clone();
            forged.state.as_mut().unwrap().blob = corrupt.state.clone();
            // Equal bytes and equal stored hashes still don't prove the bytes are valid.
            assert!(!matches_saved_insert(&corrupt, 98, desc, &forged));
        }
    }

    #[test]
    fn saved_insert_job_rechecks_the_actual_binary_before_starting_a_worker() {
        use crate::{ExportEnd, ExportJob, ExportRequest};
        use purloom_engine::PluginFormat;
        let dir = absolute(&std::env::temp_dir())
            .join(format!("purloom-export-binary-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = Dir(dir);
        let mut project = audible_project(&dir.0);
        let track = project.tracks()[0].id;
        let path = dir.0.join("source.clap");
        fs::write(&path, b"local binary").unwrap();
        let (saved, slot) = local_fixture(path.clone(), PluginFormat::Clap, track, vec![1, 2, 3]);
        assert_eq!(
            local_insert_hash(&slot.descriptor, &slot.insert.spec).unwrap(),
            saved.binary_hash
        );
        project
            .apply(Command::SetSavedInsert {
                track,
                insert: Some(saved),
            })
            .unwrap();
        let mut mix = ExportMix::new(1);
        mix.inserts.push(slot);
        mix.inserts[0].bus_id += 1;
        assert!(mix.require_saved_inserts(&project, None).is_err());
        mix.inserts[0].bus_id = track.0;
        mix.require_saved_inserts(&project, None).unwrap();

        // The project and scan still agree in memory, but a same-size replacement is now on disk.
        fs::write(&path, b"other binary").unwrap();
        let output = dir.0.join("approved.wav");
        fs::write(&output, b"approved").unwrap();
        let request = ExportRequest {
            output: output.clone(),
            engine_rate: 48_000,
            rate: ExportRate::Current,
            format: OutputFormat::Float32,
            dither: None,
            range: ExportRange::Arrangement,
        };
        let mut job = ExportJob::start_with_mix(
            project,
            dir.0.join("song.purloom"),
            request,
            std::sync::Arc::new(|| {}),
            DEFAULT_BUDGET_BYTES,
            ExportPublication::Replace,
            mix,
        )
        .unwrap();
        let result = job.wait();
        assert!(
            matches!(&result, Some(ExportEnd::Failed(lines)) if lines.iter().any(|line|
                line.contains("二进制已变更") && line.contains("test.verified")
            )),
            "{result:?}"
        );
        assert_eq!(fs::read(output).unwrap(), b"approved");
        assert!(!fs::read_dir(&dir.0).unwrap().any(|f| f
            .unwrap()
            .path()
            .extension()
            .is_some_and(|s| s == "partial")));
    }

    #[test]
    fn only_a_forward_tick_pair_inside_the_timeline_is_a_range_and_the_arrangement_always_is() {
        let ticks = |start: i64, end: i64| ExportRange::Ticks(Tick(start)..Tick(end));
        assert!(check_range(&ExportRange::Arrangement).is_ok());
        assert!(check_range(&ticks(0, 1)).is_ok());
        assert!(check_range(&ticks(960, MAX_TIME)).is_ok());
        for (start, end) in [
            (960, 960),
            (1_920, 960),
            (-1, 960),
            (-960, -1),
            (0, MAX_TIME + 1),
            (MAX_TIME, MAX_TIME),
            (i64::MIN, i64::MAX),
        ] {
            let refused = check_range(&ticks(start, end)).expect_err("a refused range");
            assert!(
                refused.into_lines()[0].contains("export range"),
                "{start}..{end}"
            );
        }
    }

    #[test]
    fn only_the_writers_own_refusal_is_a_cancel_and_any_other_write_error_is_a_failure() {
        let path =
            std::env::temp_dir().join(format!("purloom-export-render-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let dir = Dir(path);
        let project = audible_project(&dir.0);
        let settings = settings_for(
            ExportRate::Hz(48_000),
            OutputFormat::Pcm24,
            None,
            ExportRange::Arrangement,
        );

        let gauge = Gauge::default();
        let pace = Pace {
            gauge: &gauge,
            wake: &|| {},
        };
        let failure = render_into(
            &project,
            &dir.0,
            48_000,
            &settings,
            &ExportAssets {
                budget_bytes: DEFAULT_BUDGET_BYTES,
                allow_unavailable: false,
                mix: ExportMix::new(1),
            },
            FullAfter(100),
            pace,
        );
        assert!(
            matches!(&failure, Err(Failure::Run(text)) if text.contains("disk full")),
            "{failure:?}"
        );

        let gauge = Gauge::default();
        let wake = || gauge.cancel();
        let pace = Pace {
            gauge: &gauge,
            wake: &wake,
        };
        let failure = render_into(
            &project,
            &dir.0,
            48_000,
            &settings,
            &ExportAssets {
                budget_bytes: DEFAULT_BUDGET_BYTES,
                allow_unavailable: false,
                mix: ExportMix::new(1),
            },
            Vec::new(),
            pace,
        );
        assert!(matches!(failure, Err(Failure::Cancelled)), "{failure:?}");
    }

    #[test]
    fn a_target_that_appears_after_export_starts_is_preserved_at_publication() {
        let dir =
            std::env::temp_dir().join(format!("purloom-export-publish-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = Dir(dir);
        let target = dir.0.join("mix.wav");
        let mut pending = begin_with_publication(
            &target,
            &dir.0.join("song.purloom"),
            &Project::new(),
            ExportPublication::CreateNew,
        )
        .unwrap();
        let partial = pending.path.clone();
        pending.writer().write_all(b"rendered data").unwrap();
        assert!(partial.is_file());
        fs::write(&target, b"late file").unwrap();

        let error = pending.commit().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(target).unwrap(), b"late file");
        assert!(!partial.exists());
    }

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(body);
        if body.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    fn head(chunks: &[Vec<u8>], data_len: u32) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        for chunk in chunks {
            bytes.extend_from_slice(chunk);
        }
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes
    }

    fn feed(parts: &[&[u8]]) -> (Gauge, usize, Vec<u8>) {
        let gauge = Gauge::default();
        let wakes = AtomicUsize::new(0);
        let wake = || {
            wakes.fetch_add(1, Ordering::Relaxed);
        };
        let mut sink = Vec::new();
        let mut writer = ProgressWriter::new(
            &mut sink,
            Pace {
                gauge: &gauge,
                wake: &wake,
            },
        );
        for part in parts {
            writer.write_all(part).unwrap();
        }
        drop(writer);
        (gauge, wakes.into_inner(), sink)
    }

    fn fmt16() -> Vec<u8> {
        chunk(b"fmt ", &[0; 16])
    }

    #[test]
    fn the_total_is_the_header_plus_the_declared_data_and_its_pad_byte() {
        let (gauge, _, sink) = feed(&[&head(&[fmt16()], 400)]);
        assert_eq!((gauge.written(), gauge.total()), (44, Some(444)));
        assert_eq!(sink.len(), 44);
        let (gauge, ..) = feed(&[&head(&[fmt16()], 7)]);
        assert_eq!(gauge.total(), Some(52));
        let list = chunk(b"LIST", b"abcde");
        let (gauge, ..) = feed(&[&head(&[fmt16(), list], 100)]);
        assert_eq!(gauge.total(), Some(158));
    }

    #[test]
    fn a_header_split_into_single_bytes_is_found_after_its_last_size_byte() {
        let bytes = head(&[fmt16()], 400);
        let gauge = Gauge::default();
        let mut writer = ProgressWriter::new(
            Vec::new(),
            Pace {
                gauge: &gauge,
                wake: &|| {},
            },
        );
        for (index, byte) in bytes.iter().enumerate() {
            assert_eq!(gauge.total(), None, "byte {index}");
            writer.write_all(&[*byte]).unwrap();
        }
        assert_eq!(gauge.total(), Some(444));
    }

    #[test]
    fn a_malformed_header_leaves_the_total_unknown_but_still_counts_and_never_wakes() {
        let audio = [7_u8; 1_000];
        let mut huge_skip = head(&[], 0)[..12].to_vec();
        huge_skip.extend_from_slice(b"junk");
        huge_skip.extend_from_slice(&u32::MAX.to_le_bytes());
        let cases: [(&str, Vec<u8>); 5] = [
            ("empty", Vec::new()),
            ("not riff", b"RIFX\0\0\0\0WAVEdata\0\0\0\0".to_vec()),
            ("not wave", b"RIFF\0\0\0\0AVI data\0\0\0\0".to_vec()),
            (
                "no data chunk",
                [b"RIFF\0\0\0\0WAVE".to_vec(), vec![0; 300]].concat(),
            ),
            ("chunk larger than the limit", huge_skip),
        ];
        for (name, bytes) in cases {
            let (gauge, wakes, _) = feed(&[&bytes, &audio]);
            assert_eq!(gauge.total(), None, "{name}");
            assert_eq!(
                gauge.written(),
                (bytes.len() + audio.len()) as u64,
                "{name}"
            );
            assert_eq!(wakes, 0, "{name}");
        }
    }

    #[test]
    fn wakes_come_once_per_sixty_fourth_of_the_stream_and_coalesce_inside_one_write() {
        let start = head(&[fmt16()], 6_400);
        let audio = [1_u8; 6_400];
        let mut parts: Vec<&[u8]> = vec![&start];
        parts.extend(audio.chunks(64));
        let (gauge, wakes, _) = feed(&parts);
        assert_eq!((gauge.written(), gauge.total()), (6_444, Some(6_444)));
        assert_eq!(wakes, 64);
        let whole = [start.clone(), audio.to_vec()].concat();
        let (_, wakes, _) = feed(&[&whole]);
        assert_eq!(wakes, 1);
    }

    #[test]
    fn a_cancelled_writer_refuses_with_an_error_that_write_all_does_not_retry() {
        let gauge = Gauge::default();
        let mut sink = Vec::new();
        let mut writer = ProgressWriter::new(
            &mut sink,
            Pace {
                gauge: &gauge,
                wake: &|| {},
            },
        );
        writer.write_all(b"RIFF").unwrap();
        gauge.cancel();
        let error = writer.write(b"more").unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::Interrupted);
        assert!(Cancelled::is_in(&error));
        assert!(writer.write_all(b"more").is_err());
        assert!(!Cancelled::is_in(&io::Error::from(
            io::ErrorKind::Interrupted
        )));
        drop(writer);
        assert_eq!((gauge.written(), sink.as_slice()), (4, b"RIFF".as_slice()));
    }

    #[test]
    fn a_stream_that_outgrows_its_header_still_wakes_at_most_sixty_four_times() {
        let start = head(&[fmt16()], 6_400);
        let audio = [1_u8; 9_600];
        let mut parts: Vec<&[u8]> = vec![&start];
        parts.extend(audio.chunks(64));
        let (gauge, wakes, _) = feed(&parts);
        assert_eq!((gauge.written(), gauge.total()), (9_644, Some(6_444)));
        assert_eq!(wakes, 64);
    }

    #[test]
    fn a_write_that_crosses_many_steps_wakes_once_and_small_writes_inside_the_same_step_do_not() {
        let start = head(&[fmt16()], 6_400);
        let audio = [1_u8; 6_400];
        let mut parts: Vec<&[u8]> = vec![&start, &audio[..3_200]];
        parts.extend(audio[3_200..3_220].chunks(10));
        let (gauge, wakes, _) = feed(&parts);
        assert_eq!((gauge.written(), gauge.total()), (3_264, Some(6_444)));
        assert_eq!(wakes, 1);
    }

    #[test]
    fn the_data_header_is_found_when_it_ends_at_byte_256_and_missed_when_it_ends_later() {
        for (body, total) in [(204, Some(656)), (206, None)] {
            let bytes = head(&[fmt16(), chunk(b"LIST", &vec![0; body])], 400);
            let (gauge, ..) = feed(&[&bytes]);
            assert_eq!(gauge.total(), total, "a LIST chunk of {body} bytes");
        }
    }

    struct Trickle(Vec<u8>);

    impl Write for Trickle {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let taken = buf.len().min(3);
            self.0.extend_from_slice(&buf[..taken]);
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn only_the_bytes_the_sink_accepted_are_counted() {
        let gauge = Gauge::default();
        let mut sink = Trickle(Vec::new());
        let mut writer = ProgressWriter::new(
            &mut sink,
            Pace {
                gauge: &gauge,
                wake: &|| {},
            },
        );
        writer.write_all(&head(&[fmt16()], 400)).unwrap();
        writer.write_all(&[1_u8; 400]).unwrap();
        drop(writer);
        assert_eq!((gauge.written(), gauge.total()), (444, Some(444)));
        assert_eq!(sink.0.len(), 444);
    }
}

#[cfg(test)]
mod describe_tests {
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
