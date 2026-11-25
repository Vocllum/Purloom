#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::lifecycle::{create_project, PROJECT_FILE};
use purloom_app::studio::{Services, Studio, StudioEvent};
use purloom_app::{write_sample_project, ExportRequest};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::Command;
use purloom_engine::{export_project, ExportReport, ExportSettings, ModuleRegistry};

use crate::export_job_common::{partials, request, three_rates, Probe, Scene};
use crate::lifecycle_support::Temp;

pub const NO_PROJECT: &str = "no project is open";
pub const RUNNING: &str = "an export is already running";
pub const BUSY: &str = "another project operation is in progress";

pub struct Rig {
    pub probe: Probe,
    pub studio: Studio,
    pub temp: Temp,
    pub folder: PathBuf,
    pub out: PathBuf,
    clock: f64,
    other: Maker,
}

type Maker = fn(&Path);

const HEAVY_TRACKS: usize = 400;
const HEAVY_FRAMES: usize = 220_500;

fn sample(folder: &Path) {
    write_sample_project(folder).unwrap();
}

fn quick(folder: &Path) {
    let scene = three_rates("quick", 120);
    fs::rename(&scene.dir, folder).unwrap();
    fs::rename(folder.join("song.purloom"), folder.join(PROJECT_FILE)).unwrap();
}

fn empty(folder: &Path) {
    create_project(folder).unwrap();
}

fn heavy(folder: &Path) {
    let mut scene = Scene::new("heavy");
    let (asset, _) = scene.wav("heavy.wav", 1, HEAVY_FRAMES, 44_100);
    for _ in 0..HEAVY_TRACKS {
        let track = scene.track();
        scene.clip(track, asset, HEAVY_FRAMES as i64);
    }
    scene.save();
    fs::rename(&scene.dir, folder).unwrap();
    fs::rename(folder.join("song.purloom"), folder.join(PROJECT_FILE)).unwrap();
}

impl Rig {
    pub fn new(name: &str, pause_at: Option<usize>) -> Self {
        Self::with(name, pause_at, sample, sample)
    }

    pub fn silent(name: &str) -> Self {
        Self::with(name, None, empty, empty)
    }

    pub fn quick(name: &str) -> Self {
        Self::with(name, None, quick, quick)
    }

    pub fn heavy(name: &str) -> Self {
        Self::with(name, None, heavy, sample)
    }

    fn with(name: &str, pause_at: Option<usize>, make: Maker, other: Maker) -> Self {
        let temp = Temp::new(name);
        let folder = temp.join("song");
        make(&folder);
        let out = temp.join("out");
        fs::create_dir(&out).unwrap();
        let probe = Probe::new(pause_at);
        let mut services = Services::headless();
        services.wake = probe.wake();
        let studio = Studio::open_folder(&folder, services).unwrap();
        Self {
            probe,
            studio,
            temp,
            folder,
            out,
            clock: 0.0,
            other,
        }
    }

    pub fn another_project(&self, name: &str) -> PathBuf {
        let folder = self.temp.join(name);
        (self.other)(&folder);
        folder
    }

    pub fn request(&self, file: &str) -> ExportRequest {
        request(self.out.join(file))
    }

    pub fn start(&mut self, file: &str) -> PathBuf {
        let request = self.request(file);
        let output = request.output.clone();
        let applied = self.studio.start_export(request);
        assert!(applied.message.is_none() && !applied.changed, "{applied:?}");
        output
    }

    pub fn edit(&mut self, name: &str) {
        let name = name.to_owned();
        assert!(self.studio.commit(Command::AddTrack { name }).changed);
    }

    pub fn until(&mut self, mut done: impl FnMut(&Studio) -> bool) -> Vec<StudioEvent> {
        let mut events = Vec::new();
        loop {
            let seen = self.probe.wakes();
            self.clock += 1.0;
            self.studio.poll(self.clock);
            events.extend(self.studio.take_events());
            if done(&self.studio) {
                return events;
            }
            self.probe.reach(seen + 1);
        }
    }

    pub fn settle(&mut self) -> Vec<StudioEvent> {
        self.until(|studio| !studio.wants_frame())
    }

    pub fn library(&self, request: &ExportRequest) -> (Vec<u8>, ExportReport) {
        let mut store = AssetStore::new(self.folder.clone(), DEFAULT_BUDGET_BYTES);
        let settings = ExportSettings {
            rate: request.rate,
            format: request.format,
            dither: request.dither,
            range: request.range.clone(),
            ..ExportSettings::default()
        };
        let mut bytes = Vec::new();
        let report = export_project(
            self.studio.project(),
            &mut store,
            &ModuleRegistry::builtin(),
            request.engine_rate,
            &settings,
            &mut bytes,
        )
        .unwrap();
        (bytes, report)
    }

    pub fn stray(&self) -> Vec<String> {
        partials(&self.out)
    }
}

pub fn ends(events: &[StudioEvent]) -> Vec<&StudioEvent> {
    let ended = |event: &&StudioEvent| {
        matches!(
            event,
            StudioEvent::ExportFinished(_)
                | StudioEvent::ExportCancelled
                | StudioEvent::ExportFailed(_)
        )
    };
    events.iter().filter(ended).collect()
}

pub fn bytes_of(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}
