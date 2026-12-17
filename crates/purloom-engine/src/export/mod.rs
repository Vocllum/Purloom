use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Write};
use std::ops::Range;

use purloom_audio_io::{
    AssetStore, Dither, Error as WavError, OutputFormat, WavWriter, MAX_SAMPLE_RATE,
    MIN_SAMPLE_RATE,
};
use purloom_core::{Project, Tick, TrackId};
use purloom_devices::ModuleRegistry;

use crate::plan::{PlanBus, PlanClip, PlanError, MAX_PLAN_FRAMES};
use crate::{
    compile_with_edge_fade, compile_with_insert_layout, compile_with_project_fades, prepare_assets,
    render_blocks, CompileError, Compiled, Diagnostic, DiagnosticKind, EngineConfig, GraphDiag,
    HostedPluginSlot, OfflineLoopEnd, OfflineTakeEnd, PluginStatus, RenderError,
};

mod heard;
mod insert;

use insert::ExportSlots;
pub use insert::{local_insert_hash, RenderInsert};

pub use heard::audible_errors;

pub const EXPORT_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
const EXPORT_BLOCK_FRAMES: usize = 4_096;
const EXPORT_CHANNELS: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportRate {
    Current,
    Hz(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportRange {
    Arrangement,
    Ticks(Range<Tick>),
}

/// Frames rendered after the last audible clip; a tick range never has a tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    Auto,
    Frames(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSettings {
    pub rate: ExportRate,
    pub format: OutputFormat,
    pub dither: Option<Dither>,
    pub range: ExportRange,
    pub tail: Tail,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            rate: ExportRate::Current,
            format: OutputFormat::Pcm24,
            dither: None,
            range: ExportRange::Arrangement,
            tail: Tail::Auto,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportReport {
    pub rate: u32,
    pub frames: u64,
    pub peak: f32,
    pub clipped: u64,
    pub sanitized: u64,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug)]
pub enum ExportError {
    Rate(u32),
    NothingToExport,
    TooLarge,
    Io(io::Error),
    Compile(CompileError),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rate(rate) => write!(
                f,
                "cannot export at {rate} Hz: choose 44100, 48000, 88200, 96000, 176400 or 192000 Hz, or keep an engine rate of 8000 to 192000 Hz"
            ),
            Self::NothingToExport => f.write_str("there is nothing to export: no audible clip, or an empty tick range"),
            Self::TooLarge => f.write_str("the export is too long for a WAV file (4 GiB) or for the engine's timeline (2^40 frames)"),
            Self::Io(error) => write!(f, "cannot write the export: {error}"),
            Self::Compile(error) => write!(f, "cannot compile the project: {error}"),
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Compile(error) => Some(error),
            Self::Rate(_) | Self::NothingToExport | Self::TooLarge => None,
        }
    }
}

impl From<io::Error> for ExportError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<CompileError> for ExportError {
    fn from(error: CompileError) -> Self {
        Self::Compile(error)
    }
}

struct Span {
    start: i64,
    frames: u64,
}

/// Renders the project once, in blocks of 4096 frames, straight into a WAV stream; memory does not grow with the length.
pub fn export_project<W: Write>(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    engine_rate: u32,
    settings: &ExportSettings,
    out: W,
) -> Result<ExportReport, ExportError> {
    export(
        project,
        store,
        registry,
        engine_rate,
        settings,
        None,
        1,
        ExportSlots::Raw(Vec::new()),
        out,
    )
}

pub fn export_project_with_dag_workers<W: Write>(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    engine_rate: u32,
    settings: &ExportSettings,
    dag_workers: usize,
    out: W,
) -> Result<ExportReport, ExportError> {
    export_project_with_inserts(
        project,
        store,
        registry,
        engine_rate,
        settings,
        dag_workers,
        Vec::new(),
        out,
    )
}

/// Raw slots carry no proof of the binary or state loaded for a saved insert.
#[allow(clippy::too_many_arguments)]
pub fn export_project_with_inserts<W: Write>(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    engine_rate: u32,
    settings: &ExportSettings,
    dag_workers: usize,
    inserts: Vec<HostedPluginSlot>,
    out: W,
) -> Result<ExportReport, ExportError> {
    export(
        project,
        store,
        registry,
        engine_rate,
        settings,
        None,
        dag_workers,
        ExportSlots::Raw(inserts),
        out,
    )
}

/// Saved inserts require a freshly instantiated local worker for the same rate and state.
#[allow(clippy::too_many_arguments)]
pub fn export_project_with_render_inserts<W: Write>(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    engine_rate: u32,
    settings: &ExportSettings,
    dag_workers: usize,
    inserts: Vec<RenderInsert>,
    out: W,
) -> Result<ExportReport, ExportError> {
    export(
        project,
        store,
        registry,
        engine_rate,
        settings,
        None,
        dag_workers,
        ExportSlots::Prepared(inserts),
        out,
    )
}

#[doc(hidden)]
pub fn export_project_with_edge_fade<W: Write>(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    engine_rate: u32,
    settings: &ExportSettings,
    edge_fade_ms: f64,
    out: W,
) -> Result<ExportReport, ExportError> {
    export(
        project,
        store,
        registry,
        engine_rate,
        settings,
        Some(edge_fade_ms),
        1,
        ExportSlots::Raw(Vec::new()),
        out,
    )
}

/// Reject dry fallbacks or changing latency before an offline render is published.
#[derive(Default)]
pub struct OfflineInsertGuard {
    priming: u64,
    monitors: Vec<(String, u32, std::sync::Arc<crate::HostedPluginMonitor>)>,
}

impl OfflineInsertGuard {
    pub const fn priming_frames(&self) -> u64 {
        self.priming
    }

    pub fn validate(&self) -> Result<(), WavError> {
        for (id, latency, monitor) in &self.monitors {
            if monitor.status() != PluginStatus::Ready
                || monitor.fault_count() != 0
                || monitor.latency_frames() != *latency
            {
                return Err(WavError::Io(io::Error::other(format!(
                    "插件 {id} 处理失败或延迟已改变，未发布此导出"
                ))));
            }
        }
        Ok(())
    }
}

/// Build an offline plan with fresh insert instances, using the prepared project assets.
pub fn compile_offline_mix(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    inserts: Vec<HostedPluginSlot>,
) -> Result<(Compiled, OfflineInsertGuard), ExportError> {
    compile_offline_mix_with_loop_end(project, store, registry, rate, inserts, None)
}

/// Compile an isolated range print. Stop the designated inputs before effects, not the rendered tail.
pub fn compile_offline_mix_with_loop_end(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    inserts: Vec<HostedPluginSlot>,
    loop_end: Option<OfflineLoopEnd>,
) -> Result<(Compiled, OfflineInsertGuard), ExportError> {
    compile_offline_mix_with_take_context(project, store, registry, rate, inserts, loop_end, None)
}

/// Exclusive input cutoffs for offline printing, before insert tails and delay compensation.
#[derive(Default)]
pub struct OfflineInputStops<'a> {
    pub loops: Option<OfflineLoopEnd>,
    pub takes: Option<OfflineTakeEnd<'a>>,
    pub warp: Option<(TrackId, i64)>,
}

fn stop_range_inputs(
    bus: &mut PlanBus,
    take_end: Option<i64>,
    warp_end: Option<i64>,
) -> Result<(), PlanError> {
    let mut stops = None;
    let mut cut = |index: usize, end: i64| -> Result<(), PlanError> {
        let clip = bus.clips.get(index).ok_or(PlanError::ClipRange)?;
        if clip.end() > end {
            let ends = stops
                .get_or_insert_with(|| bus.clips.iter().map(PlanClip::end).collect::<Vec<_>>());
            ends[index] = ends[index].min(end);
        }
        Ok(())
    };
    if let Some(end) = take_end {
        for index in bus.switches.take_indices() {
            cut(index, end)?;
        }
    }
    if let Some(end) = warp_end {
        for warp in &bus.warps {
            cut(warp.clip_index as usize, end)?;
        }
    }
    if let Some(ends) = stops {
        bus.map = crate::ClipMap::build_with_ends(bus, &ends)?;
    }
    Ok(())
}

/// Keep the original take seam geometry for excluded neighbors without opening their media.
pub fn compile_offline_mix_with_take_context(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    inserts: Vec<HostedPluginSlot>,
    loop_end: Option<OfflineLoopEnd>,
    take_context: Option<OfflineTakeEnd<'_>>,
) -> Result<(Compiled, OfflineInsertGuard), ExportError> {
    compile_offline_mix_with_stops(
        project,
        store,
        registry,
        rate,
        inserts,
        OfflineInputStops {
            loops: loop_end,
            takes: take_context,
            warp: None,
        },
    )
}

/// Preserve the original source clocks and gate only the requested inputs.
pub fn compile_offline_mix_with_stops(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    inserts: Vec<HostedPluginSlot>,
    stops: OfflineInputStops<'_>,
) -> Result<(Compiled, OfflineInsertGuard), ExportError> {
    let OfflineInputStops {
        loops: loop_end,
        takes: take_context,
        warp,
    } = stops;
    if warp.is_some_and(|(id, frame)| {
        project.track(id).is_none() || !(0..=MAX_PLAN_FRAMES).contains(&frame)
    }) {
        return Err(io::Error::other("变速并轨音轨或输入帧数无效。").into());
    }
    if take_context.is_some_and(|end| !(0..=crate::plan::MAX_PLAN_FRAMES).contains(&end.frame)) {
        return Err(io::Error::other("录音并轨范围超出可用帧数。").into());
    }
    if loop_end.as_ref().is_some_and(|end| !end.valid_for(project)) {
        return Err(io::Error::other("只能在未变形的普通循环片段上设置并轨输入范围。").into());
    }
    let mut latencies = BTreeMap::new();
    let mut note_inputs = BTreeSet::new();
    let mut monitors = Vec::with_capacity(inserts.len());
    for slot in &inserts {
        if slot.descriptor().supports_note_input {
            note_inputs.insert(slot.bus_id());
        }
        let latency = slot.latency_samples();
        if latencies.insert(slot.bus_id(), latency).is_some() {
            return Err(io::Error::other("多个外部插件占用同一导出轨道").into());
        }
        monitors.push((slot.descriptor().stable_id.clone(), latency, slot.monitor()));
    }
    let mut compiled = if latencies.is_empty() && loop_end.is_none() && take_context.is_none() {
        compile_with_project_fades(project, store, registry, rate)
    } else {
        compile_with_insert_layout(
            project,
            store,
            registry,
            rate,
            (loop_end, take_context),
            &latencies,
            &note_inputs,
        )
    }?;
    if take_context.is_some() || warp.is_some() {
        for bus in &mut compiled.plan.buses {
            let warp_end = warp
                .filter(|(track, _)| track.0 == bus.id)
                .map(|(_, end)| end);
            stop_range_inputs(bus, take_context.map(|window| window.frame), warp_end)
                .map_err(|_| io::Error::other("无法按指定范围截取并轨输入。"))?;
        }
    }
    if !inserts.is_empty()
        && compiled.diagnostics.iter().any(|d| {
            matches!(
                d.kind,
                DiagnosticKind::Graph(GraphDiag::TooLarge("latency"))
            )
        })
    {
        return Err(io::Error::other("外部插件延迟超过工程补偿上限").into());
    }
    for slot in inserts {
        let bus = slot.bus_id();
        if !compiled.plan.exchange_plugins(bus, &mut vec![slot]) {
            return Err(io::Error::other(format!("导出时找不到插件轨道 {bus}")).into());
        }
    }
    // The mixer aligns parallel paths to the latest bus, not to the requested output frame.
    let priming = if latencies.values().any(|delay| *delay != 0) {
        u64::from(compiled.summary.total_latency_frames)
    } else {
        0
    };
    Ok((compiled, OfflineInsertGuard { priming, monitors }))
}

#[allow(clippy::too_many_arguments)]
fn export<W: Write>(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    engine_rate: u32,
    settings: &ExportSettings,
    edge_fade_ms: Option<f64>,
    dag_workers: usize,
    inserts: ExportSlots,
    out: W,
) -> Result<ExportReport, ExportError> {
    let rate = settings.rate.resolve(engine_rate)?;
    let inserts = inserts.resolve(project, rate)?;
    prepare_assets(project, store, rate)?;
    let (compiled, guard) = match edge_fade_ms {
        Some(ms) => (
            compile_with_edge_fade(project, store, registry, rate, ms)?,
            OfflineInsertGuard::default(),
        ),
        None => compile_offline_mix(project, store, registry, rate, inserts)?,
    };
    let mut priming = guard.priming_frames();
    let mut span = export_span(project, &compiled, settings, rate)?;
    if matches!(settings.range, ExportRange::Arrangement) && matches!(settings.tail, Tail::Auto) {
        span.frames = span
            .frames
            .checked_sub(priming)
            .ok_or(ExportError::TooLarge)?;
    }
    // Recreate any held instrument envelopes before the range, without advancing the WAV dither.
    let start = compiled
        .plan
        .buses
        .iter()
        .filter_map(|bus| {
            bus.hosted_notes
                .as_ref()
                .map(|notes| notes.preroll_start(&bus.events, span.start))
        })
        .min()
        .unwrap_or(span.start);
    priming = priming
        .checked_add((span.start - start) as u64)
        .ok_or(ExportError::TooLarge)?;
    let render_frames = span
        .frames
        .checked_add(priming)
        .ok_or(ExportError::TooLarge)?;
    let dither = settings
        .dither
        .unwrap_or_else(|| settings.format.default_dither());
    let mut writer = WavWriter::new(
        out,
        rate,
        EXPORT_CHANNELS,
        settings.format,
        dither,
        span.frames,
    )
    .map_err(wav_error)?
    .with_dither_origin(span.start as u64);
    let config = EngineConfig {
        voices: 1,
        ..EngineConfig::new(rate).with_dag_workers(dag_workers)
    };
    let stats = render_blocks(
        config,
        compiled.plan,
        start,
        render_frames,
        EXPORT_BLOCK_FRAMES,
        |block| {
            guard.validate()?;
            let discard = priming.min((block.len() / usize::from(EXPORT_CHANNELS)) as u64);
            priming -= discard;
            let published = &block[discard as usize * usize::from(EXPORT_CHANNELS)..];
            if published.is_empty() {
                return Ok(());
            }
            writer.write_frames(published)
        },
    )
    .map_err(|error| match error {
        RenderError::Sink(error) => wav_error(error),
        RenderError::Engine(error) => ExportError::Io(io::Error::other(error.to_string())),
    })?;
    let written = writer.finish().map_err(wav_error)?;
    Ok(ExportReport {
        rate,
        frames: written.frames,
        peak: written.peak,
        clipped: written.clipped,
        sanitized: stats.sanitized.saturating_add(written.sanitized),
        diagnostics: compiled.diagnostics,
    })
}

impl ExportRate {
    pub fn resolve(self, engine_rate: u32) -> Result<u32, ExportError> {
        match self {
            ExportRate::Hz(hz) if EXPORT_RATES.contains(&hz) => Ok(hz),
            ExportRate::Current if (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&engine_rate) => {
                Ok(engine_rate)
            }
            ExportRate::Hz(hz) => Err(ExportError::Rate(hz)),
            ExportRate::Current => Err(ExportError::Rate(engine_rate)),
        }
    }
}

fn export_span(
    project: &Project,
    compiled: &Compiled,
    settings: &ExportSettings,
    rate: u32,
) -> Result<Span, ExportError> {
    match &settings.range {
        ExportRange::Arrangement => {
            if compiled.content_end <= 0 {
                return Err(ExportError::NothingToExport);
            }
            let tail = match settings.tail {
                Tail::Auto => compiled.tail_frames,
                Tail::Frames(frames) => frames,
            };
            Ok(Span {
                start: 0,
                frames: (compiled.content_end as u64).saturating_add(tail),
            })
        }
        ExportRange::Ticks(ticks) => {
            let view = project
                .tempo_map()
                .at_rate(rate)
                .map_err(|_| ExportError::Rate(rate))?;
            let start = view.frame_at(ticks.start).max(0);
            let end = view.frame_at(ticks.end);
            if end <= start {
                return Err(ExportError::NothingToExport);
            }
            if start > MAX_PLAN_FRAMES {
                return Err(ExportError::TooLarge);
            }
            Ok(Span {
                start,
                frames: (end - start) as u64,
            })
        }
    }
}

fn wav_error(error: WavError) -> ExportError {
    match error {
        WavError::TooLarge => ExportError::TooLarge,
        WavError::Io(error) => ExportError::Io(error),
        WavError::UnsupportedSampleRate { sample_rate } => ExportError::Rate(sample_rate),
        other => ExportError::Io(io::Error::other(other.to_string())),
    }
}
