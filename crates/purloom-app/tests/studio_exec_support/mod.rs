#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use purloom_app::legacy_domain::timeline::{GridMode, Viewport};
use purloom_app::lifecycle::{create_project, project_file};
use purloom_app::studio::{NoticeKind, Services, Studio, StudioEvent};
use purloom_app::ViewContext;
use purloom_audio_io::OutputFormat::{Pcm16, Pcm24};
use purloom_core::{open_project, Asset, AssetId, Clip, ClipId, Project, Track};

use crate::lifecycle_support::{wav, Temp};

pub const BUSY: &str = "another project operation is in progress";
pub const NO_PROJECT: &str = "no project is open";
pub const OPEN_CHANGED: &str = "cannot open: the project changed while it was being opened";

pub struct Rig {
    pub studio: Studio,
    pub wakes: Receiver<()>,
    pub count: Arc<AtomicUsize>,
    pub clock: f64,
}

pub fn services() -> (Services, Receiver<()>, Arc<AtomicUsize>) {
    let (sender, wakes) = mpsc::channel();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let mut services = Services::headless();
    services.wake = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        let _ = sender.send(());
    });
    (services, wakes, count)
}

impl Rig {
    pub fn new(build: impl FnOnce(Services) -> Studio) -> Self {
        let (services, wakes, count) = services();
        let studio = build(services);
        Self {
            studio,
            wakes,
            count,
            clock: 0.0,
        }
    }

    pub fn empty() -> Self {
        Self::new(Studio::empty)
    }

    pub fn open(folder: &Path) -> Self {
        Self::new(|services| Studio::open_folder(folder, services).unwrap())
    }

    pub fn wait(&mut self, until: impl Fn(&Studio) -> bool) {
        loop {
            self.clock += 1.0;
            self.studio.poll(self.clock);
            if until(&self.studio) {
                return;
            }
            if self.wakes.recv_timeout(Duration::from_secs(60)).is_err() {
                let _ = writeln!(std::io::stderr(), "the studio stalled");
                std::process::exit(101);
            }
        }
    }

    pub fn delivered(&mut self, results: usize) {
        let count = Arc::clone(&self.count);
        self.wait(move |_| count.load(Ordering::SeqCst) >= results);
        self.studio.poll(self.clock);
    }

    pub fn spin(&mut self, until: impl Fn(&Studio) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !until(&self.studio) {
            if Instant::now() > deadline {
                let _ = writeln!(std::io::stderr(), "the studio stalled");
                std::process::exit(101);
            }
            self.clock += 1.0;
            self.studio.poll(self.clock);
            std::thread::yield_now();
        }
    }

    pub fn idle(&mut self) {
        self.wait(|studio| {
            let jobs = studio.jobs();
            !jobs.saving && !jobs.opening && jobs.importing == 0 && studio.pending_waveforms() == 0
        });
    }
}

pub fn sources(dir: &Path) -> Vec<PathBuf> {
    fs::create_dir_all(dir).unwrap();
    let specs = [("a.wav", 44_100, Pcm16), ("b.wav", 48_000, Pcm24)];
    let specs = specs.into_iter().chain([("c.wav", 96_000, Pcm16)]);
    let mut paths = Vec::new();
    for (seed, (name, rate, format)) in specs.enumerate() {
        let path = dir.join(name);
        fs::write(&path, wav(8 * rate as usize, 1, rate, format, seed as u64)).unwrap();
        paths.push(path);
    }
    paths
}

pub fn ctx() -> ViewContext {
    let viewport = Viewport {
        left: 0.0,
        scale: 1.0,
    };
    let (width_px, grid, mac) = (1_000.0, GridMode::DEFAULT, false);
    ViewContext {
        viewport,
        width_px,
        grid,
        mac,
    }
}

pub fn project_in(temp: &Temp, name: &str) -> PathBuf {
    let folder = temp.join(name);
    create_project(&folder).unwrap();
    folder
}

pub fn shape(project: &Project) -> (BTreeMap<AssetId, Asset>, Vec<Track>, BTreeMap<ClipId, Clip>) {
    let tracks = project.tracks().to_vec();
    (project.assets().clone(), tracks, project.clips().clone())
}

pub fn on_disk(folder: &Path) -> Project {
    open_project(&project_file(folder)).unwrap().project
}

pub fn notices(events: &[StudioEvent]) -> Vec<&str> {
    let mut found = Vec::new();
    for event in events {
        if let StudioEvent::Notice { kind, text } = event {
            assert_eq!(*kind, NoticeKind::Warning, "{text}");
            found.push(text.as_str());
        }
    }
    found
}
