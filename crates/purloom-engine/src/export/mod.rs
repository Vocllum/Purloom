use std::fmt;
use std::io::{self, Write};
use std::ops::Range;

use purloom_audio_io::{
    AssetStore, Dither, Error as WavError, OutputFormat, WavWriter, MAX_SAMPLE_RATE,
    MIN_SAMPLE_RATE,
};
use purloom_core::{Project, Tick};
use purloom_devices::ModuleRegistry;

use crate::plan::MAX_PLAN_FRAMES;
use crate::{
    compile_with_edge_fade, compile_with_project_fades, prepare_assets, render_blocks,
    CompileError, Compiled, Diagnostic, EngineConfig, RenderError,
};

mod heard;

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
    export(
        project,
        store,
        registry,
        engine_rate,
        settings,
        None,
        dag_workers,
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
        out,
    )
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
    out: W,
) -> Result<ExportReport, ExportError> {
    let rate = export_rate(settings.rate, engine_rate)?;
    prepare_assets(project, store, rate)?;
    let compiled = match edge_fade_ms {
        Some(ms) => compile_with_edge_fade(project, store, registry, rate, ms),
        None => compile_with_project_fades(project, store, registry, rate),
    }?;
    let span = export_span(project, &compiled, settings, rate)?;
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
        span.start,
        span.frames,
        EXPORT_BLOCK_FRAMES,
        |block| writer.write_frames(block),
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

fn export_rate(rate: ExportRate, engine_rate: u32) -> Result<u32, ExportError> {
    match rate {
        ExportRate::Hz(hz) if EXPORT_RATES.contains(&hz) => Ok(hz),
        ExportRate::Current if (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&engine_rate) => {
            Ok(engine_rate)
        }
        ExportRate::Hz(hz) => Err(ExportError::Rate(hz)),
        ExportRate::Current => Err(ExportError::Rate(engine_rate)),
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
