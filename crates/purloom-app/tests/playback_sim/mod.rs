#![allow(dead_code)]

#[path = "../sim/mod.rs"]
pub mod sim;

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use purloom_app::{live_compile, LiveConfig, LivePlayback, PlaybackPort};
use purloom_app::{PlaybackState, PlaybackStatus};
use purloom_audio_io::{encode_wav, import_wav, Dither, OutputFormat};
use purloom_core::{
    AssetId, ChangeSet, ClipId, Command, History, LoopRange, Project, Tick, TrackId,
};
use purloom_engine::ManualClock;
use sim::{Log, Sim};

pub const MS: u64 = 1_000_000;
pub const SECOND: u64 = 1_000 * MS;
static DIRS: AtomicU64 = AtomicU64::new(0);

pub fn silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| *sample == 0.0)
}

pub fn range(start: i64, end: i64) -> LoopRange {
    let (start, end) = (Tick(start), Tick(end));
    LoopRange { start, end }
}

pub fn first_tick(samples: &[f32]) -> Option<usize> {
    let sounding = |frame: &[f32]| frame.iter().any(|sample| *sample != 0.0);
    samples.chunks(2).position(sounding).map(|frame| frame / 25)
}

pub fn add_clip(track: TrackId, asset: AssetId, start: i64, frames: i64) -> Command {
    let start = Tick(start);
    Command::AddClip {
        track,
        asset,
        start,
        source_offset: 0,
        source_frames: frames,
    }
}

pub struct Scene {
    pub dir: PathBuf,
    pub files: Vec<PathBuf>,
    pub project: Project,
}

impl Scene {
    pub fn new(name: &str) -> Self {
        let (pid, serial) = (std::process::id(), DIRS.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(format!("purloom-pb-{pid}-{name}-{serial}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            files: Vec::new(),
            project: Project::new(),
        }
    }

    pub fn run(&mut self, command: Command) {
        History::new().do_(&mut self.project, command).unwrap();
    }

    pub fn wav(&mut self, name: &str, frames: usize, rate: u32) -> AssetId {
        let salt = self.files.len() * 13;
        let tone = |index: usize| ((index * 37 + salt) % 200) as f32 / 400.0 - 0.25;
        let samples: Vec<f32> = (0..frames * 2).map(tone).collect();
        let source = self.dir.join(format!("{name}.source.wav"));
        let bytes = encode_wav(&samples, 2, rate, OutputFormat::Float32, Dither::None);
        fs::write(&source, bytes.unwrap()).unwrap();
        let imported = import_wav(&self.dir, &source).unwrap();
        let id = AssetId(self.project.next_id());
        self.files.push(self.dir.join(&imported.rel_path));
        self.run(imported.add_asset());
        id
    }

    pub fn audible(&mut self, name: &str, rate: u32) -> (TrackId, ClipId) {
        let asset = self.wav(name, rate as usize / 2, rate);
        let track = TrackId(self.project.next_id());
        let name = name.to_owned();
        self.run(Command::AddTrack { name });
        let clip = ClipId(self.project.next_id());
        self.run(add_clip(track, asset, 0, i64::from(rate / 2)));
        (track, clip)
    }

    pub fn move_clip(&mut self, (track, clip): (TrackId, ClipId), start: i64) {
        self.run(Command::MoveClip {
            id: clip,
            track,
            start: Tick(start),
        });
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub struct SimPlayback {
    pub live: LivePlayback,
    pub clock: Arc<ManualClock>,
    pub sim: Sim,
    pub notices: Vec<String>,
}

pub type Faults = Arc<Mutex<VecDeque<String>>>;

pub fn fail_next(faults: &Faults, message: &str) {
    faults.lock().unwrap().push_back(message.to_owned());
}

impl SimPlayback {
    pub fn new(rate: u32, scene: &Scene) -> Self {
        Self::with(rate, &scene.project, scene, |_| {})
    }

    pub fn with(
        rate: u32,
        project: &Project,
        scene: &Scene,
        configure: impl FnOnce(&mut LiveConfig),
    ) -> Self {
        let clock = Arc::new(ManualClock::new(0));
        let sim = Sim::new(Arc::clone(&clock), Log::default(), rate);
        let device = sim.clone();
        let backend = Box::new(move || Ok(device.backend()));
        let mut config = LiveConfig::new(backend, clock.clone(), scene.dir.clone());
        configure(&mut config);
        let notices = Vec::new();
        Self {
            live: LivePlayback::start(config, project),
            clock,
            sim,
            notices,
        }
    }

    pub fn with_faults(rate: u32, scene: &Scene, first: &[&str]) -> (Self, Faults) {
        let faults: Faults = Arc::new(Mutex::new(first.iter().map(|m| (*m).to_owned()).collect()));
        let (injected, root) = (Arc::clone(&faults), scene.dir.clone());
        let playback = Self::with(rate, &scene.project, scene, |config| {
            config.source = Some(Box::new(move |published, reported| {
                let mut inner = live_compile(published, reported, root.clone());
                let faults = Arc::clone(&injected);
                Box::new(move |rate| match sim::lock(&faults).pop_front() {
                    Some(message) => Err(message),
                    None => inner(rate),
                })
            }));
        });
        (playback, faults)
    }

    pub fn render(&self, frames: usize) -> Vec<f32> {
        self.sim.render(frames).expect("a stream is open")
    }

    pub fn frames(&self) -> i64 {
        self.sim.telemetry().position()
    }

    pub fn advance(&self, ns: u64) {
        self.clock.advance(ns);
    }

    pub fn status(&mut self) -> PlaybackStatus {
        let status = self.live.status();
        self.notices.extend(status.notices.iter().cloned());
        status
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&PlaybackStatus) -> bool) -> PlaybackStatus {
        for _ in 0..2_000_000 {
            self.live.poll();
            let status = self.status();
            if done(&status) {
                return status;
            }
            thread::yield_now();
        }
        panic!("gave up waiting until {what}: {:?}", self.status());
    }

    pub fn running(&mut self) -> PlaybackStatus {
        self.until("playback runs", |s| {
            s.state == PlaybackState::Running && !s.compiling
        })
    }

    pub fn idle(&mut self) -> PlaybackStatus {
        self.until("no compile is pending", |status| !status.compiling)
    }

    pub fn drain(&mut self) -> PlaybackStatus {
        for _ in 0..2_000_000 {
            self.live.poll();
            let status = self.status();
            if !status.compiling {
                return status;
            }
            self.render(64);
            thread::yield_now();
        }
        panic!("gave up waiting until nothing is owed: {:?}", self.status());
    }

    pub fn settle(&mut self) -> PlaybackStatus {
        self.advance(60 * MS);
        self.idle();
        self.render(512);
        self.live.poll();
        self.idle()
    }

    pub fn commit(&mut self, project: &Project) {
        let whole = ChangeSet {
            global: true,
            ..ChangeSet::default()
        };
        self.live.project_changed(project, &whole);
    }
}
