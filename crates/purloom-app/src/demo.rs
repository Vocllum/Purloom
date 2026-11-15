use std::fmt;
use std::path::{Path, PathBuf};

use purloom_canvas::CanvasError;
use purloom_engine::{render_offline, EngineConfig, EngineError, PlanError};
use purloom_gfx::{rasterize, RasterError};

use crate::workbench::WorkbenchError;
use crate::{compile, demo_sketch, encode_wav, paint};

const PICTURE_WIDTH: u32 = 1_600;
const PICTURE_HEIGHT: u32 = 900;
const TAIL_SECONDS: u32 = 3;
const PEAK: f32 = 0.891;
const SAMPLE_RATE: u32 = 48_000;

#[derive(Debug)]
pub enum DemoError {
    Canvas(CanvasError),
    Model(purloom_core::Error),
    Plan(PlanError),
    Engine(EngineError),
    Raster(RasterError),
    Io(std::io::Error),
    Workbench(WorkbenchError),
}

impl fmt::Display for DemoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Canvas(error) => write!(f, "canvas: {error}"),
            Self::Model(error) => write!(f, "model: {error}"),
            Self::Plan(error) => write!(f, "render plan: {error}"),
            Self::Engine(error) => write!(f, "engine: {error}"),
            Self::Raster(error) => write!(f, "picture: {error}"),
            Self::Io(error) => write!(f, "file: {error}"),
            Self::Workbench(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DemoError {}

macro_rules! from_error {
    ($source:ty, $variant:ident) => {
        impl From<$source> for DemoError {
            fn from(error: $source) -> Self {
                Self::$variant(error)
            }
        }
    };
}

from_error!(CanvasError, Canvas);
from_error!(purloom_core::Error, Model);
from_error!(PlanError, Plan);
from_error!(EngineError, Engine);
from_error!(RasterError, Raster);
from_error!(std::io::Error, Io);

#[derive(Clone, Debug, PartialEq)]
pub struct DemoReport {
    pub audio: PathBuf,
    pub picture: PathBuf,
    pub seconds: f32,
    pub notes_per_layer: Vec<(String, usize)>,
}

impl fmt::Display for DemoReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "audio:   {} ({:.1} s)",
            self.audio.display(),
            self.seconds
        )?;
        writeln!(f, "picture: {}", self.picture.display())?;
        for (name, notes) in &self.notes_per_layer {
            writeln!(f, "layer {name}: {notes} notes")?;
        }
        Ok(())
    }
}

pub fn write_demo(dir: &Path) -> Result<DemoReport, DemoError> {
    let sketch = demo_sketch()?;
    let plan = compile(&sketch, &sketch.tempo.at_rate(SAMPLE_RATE)?)?;
    let notes_per_layer = sketch
        .layers
        .iter()
        .zip(plan.tracks())
        .map(|(layer, track)| (layer.name.clone(), track.notes.len()))
        .collect();
    let frames = plan.end() as usize + (TAIL_SECONDS * SAMPLE_RATE) as usize;
    let mut audio = render_offline(EngineConfig::new(SAMPLE_RATE), plan, frames)?;
    let peak = audio
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    if peak > 0.0 {
        let gain = PEAK / peak;
        for sample in &mut audio {
            *sample *= gain;
        }
    }
    let picture = rasterize(&paint(&sketch, PICTURE_WIDTH, PICTURE_HEIGHT))?.encode_png()?;
    std::fs::create_dir_all(dir)?;
    let audio_path = dir.join("living-canvas.wav");
    let picture_path = dir.join("living-canvas.png");
    std::fs::write(&audio_path, encode_wav(&audio, SAMPLE_RATE))?;
    std::fs::write(&picture_path, picture)?;
    Ok(DemoReport {
        audio: audio_path,
        picture: picture_path,
        seconds: frames as f32 / SAMPLE_RATE as f32,
        notes_per_layer,
    })
}
