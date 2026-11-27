#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use purloom_app::{arrangement_view, content_of, write_sample_project};
use purloom_app::{PyramidState, ViewState, WaveSource, Workbench};
use purloom_audio_io::{PyramidBuilder, WaveformPyramid};
use purloom_core::{AssetId, AssetStatus, Project, Tick, TrackId};
use purloom_gfx::{Color, Rect};
use purloom_ui::theme::{
    TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_RED, TRACK_TEAL,
    TRACK_TEXTURE, TRACK_VOCAL,
};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{ArrangementOutput, ArrangementView};
use purloom_ui::waveform::ColumnCache;
use purloom_ui::{TextSystem, Ui};

pub const PATIENCE: Duration = Duration::from_secs(20);
pub const WIDTH: f64 = 1_208.0;
pub const CONTENT: f64 = 31_392.0;
pub const FIT: f64 = WIDTH / CONTENT;

pub fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0e-9 * a.abs().max(b.abs()).max(1.0)
}

pub fn palette() -> [Color; 8] {
    [
        TRACK_DRUMS,
        TRACK_INSTRUMENTS,
        TRACK_GUITAR,
        TRACK_VOCAL,
        TRACK_TEXTURE,
        TRACK_TEAL,
        TRACK_GREEN,
        TRACK_RED,
    ]
}

pub fn draw_workbench(workbench: &mut Workbench) -> ArrangementOutput {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    let output = workbench.draw(&mut ui, Rect::new(0.0, 0.0, 1_440.0, 800.0), &[]);
    let _ = ui.end_frame();
    output
}

pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("purloom-wb-{}-{number}-{tag}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        Self(dir)
    }

    pub fn sample(tag: &str) -> Self {
        let scratch = Self::new(tag);
        write_sample_project(&scratch.0).unwrap();
        scratch
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Doubles {
    pub states: HashMap<AssetId, PyramidState>,
    pub cache: ColumnCache,
}

impl Doubles {
    pub fn new() -> Self {
        let (states, cache) = (HashMap::new(), ColumnCache::new(1 << 16));
        Self { states, cache }
    }

    pub fn ready(&mut self, asset: AssetId, pyramid: WaveformPyramid) {
        let state = PyramidState::Ready(Arc::new(pyramid));
        self.states.insert(asset, state);
    }
}

impl WaveSource for Doubles {
    fn state(&self, asset: AssetId) -> Option<PyramidState> {
        self.states.get(&asset).cloned()
    }

    fn cache(&mut self) -> &mut ColumnCache {
        &mut self.cache
    }
}

pub fn stepped_pyramid(values: &[f32], step: usize) -> WaveformPyramid {
    let mut builder = PyramidBuilder::new(1);
    let sample = |frame: usize| values[frame / step];
    builder.push(&(0..values.len() * step).map(sample).collect::<Vec<f32>>());
    builder.finish()
}

pub fn constant_pyramid(halves: [f32; 2], frames: usize) -> WaveformPyramid {
    stepped_pyramid(&halves, frames / 2)
}

pub fn new_asset(project: &mut Project, path: &str, rate: u32, frames: i64) -> AssetId {
    let added = project.add_asset(path, "0".repeat(64), 1, rate, frames);
    added.unwrap()
}

pub fn new_clip(project: &mut Project, track: TrackId, asset: AssetId, at: [i64; 3]) -> u64 {
    let added = project.add_clip(track, asset, Tick(at[0]), at[1], at[2]);
    added.unwrap().0
}

pub fn simple(rate: u32, frames: i64, clips: &[[i64; 3]]) -> (Project, AssetId, Vec<u64>) {
    let mut project = Project::new();
    let track = project.add_track("A").unwrap();
    let asset = new_asset(&mut project, "media/a.wav", rate, frames);
    let ids = clips
        .iter()
        .map(|at| new_clip(&mut project, track, asset, *at));
    let ids = ids.collect();
    (project, asset, ids)
}

pub type Statuses = BTreeMap<AssetId, AssetStatus>;

pub fn view_state(
    p: &Project,
    s: &Statuses,
    w: &mut Doubles,
    state: &ViewState,
    width: f64,
) -> ArrangementView {
    arrangement_view(p, s, state, content_of(p), width, w)
}

pub fn view_with(p: &Project, s: &Statuses, w: &mut Doubles, at: [f64; 3]) -> ArrangementView {
    let viewport = Viewport {
        left: at[0],
        scale: at[1],
    };
    let state = ViewState {
        viewport,
        ..ViewState::default()
    };
    view_state(p, s, w, &state, at[2])
}

pub fn view_at(project: &Project, waves: &mut Doubles, at: [f64; 3]) -> ArrangementView {
    let statuses = project.assets().keys().map(|id| (*id, AssetStatus::Ok));
    view_with(project, &statuses.collect(), waves, at)
}
