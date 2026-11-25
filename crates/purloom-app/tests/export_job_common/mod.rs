#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use purloom_app::{ExportEnd, ExportJob, ExportProgress, ExportRequest};
use purloom_audio_io::{
    encode_wav, import_wav, AssetStore, Dither, OutputFormat, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{AssetId, Command, History, Project, Tick, TrackId, TrackMix};
use purloom_engine::{
    export_project, ExportRange, ExportRate, ExportReport, ExportSettings, ModuleRegistry,
};

pub const WATCHDOG: Duration = Duration::from_secs(120);

static NEXT_SCENE: AtomicUsize = AtomicUsize::new(0);

pub struct Scene {
    pub dir: PathBuf,
    pub project: Project,
    history: History,
}

impl Scene {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "purloom-export-job-{}-{name}-{}",
            std::process::id(),
            NEXT_SCENE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            project: Project::new(),
            history: History::new(),
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    pub fn wav(&mut self, file: &str, seed: usize, frames: usize, rate: u32) -> (AssetId, String) {
        let samples: Vec<f32> = (0..frames * 2)
            .map(|index| (((index + seed * 7) * 37 % 200) as f32 - 100.0) / 400.0)
            .collect();
        self.wav_samples(file, &samples, rate)
    }

    pub fn wav_samples(&mut self, file: &str, samples: &[f32], rate: u32) -> (AssetId, String) {
        let sources = self.dir.join("sources");
        fs::create_dir_all(&sources).unwrap();
        let source = sources.join(file);
        let bytes = encode_wav(samples, 2, rate, OutputFormat::Float32, Dither::None);
        fs::write(&source, bytes.unwrap()).unwrap();
        let imported = import_wav(&self.dir, &source).unwrap();
        let id = AssetId(self.project.next_id());
        self.run(imported.add_asset());
        (id, imported.rel_path)
    }

    pub fn track(&mut self) -> TrackId {
        let id = TrackId(self.project.next_id());
        self.run(Command::AddTrack {
            name: format!("track {}", id.0),
        });
        id
    }

    pub fn clip(&mut self, track: TrackId, asset: AssetId, frames: i64) {
        self.run(Command::AddClip {
            track,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: frames,
        });
    }

    pub fn mute(&mut self, track: TrackId) {
        self.run(Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                mute: true,
                ..TrackMix::default()
            },
        });
    }

    pub fn save(&self) -> PathBuf {
        let path = self.path("song.purloom");
        self.project.save_atomic(&path).unwrap();
        path
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    pub fn library(&self, request: &ExportRequest) -> (Vec<u8>, ExportReport) {
        let mut store = AssetStore::new(self.dir.clone(), DEFAULT_BUDGET_BYTES);
        let mut bytes = Vec::new();
        let report = export_project(
            &self.project,
            &mut store,
            &ModuleRegistry::builtin(),
            request.engine_rate,
            &ExportSettings {
                rate: request.rate,
                format: request.format,
                dither: request.dither,
                range: request.range.clone(),
                ..ExportSettings::default()
            },
            &mut bytes,
        )
        .unwrap();
        (bytes, report)
    }

    pub fn start(
        &self,
        request: ExportRequest,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<ExportJob, String> {
        ExportJob::start(
            self.project.snapshot(),
            self.path("song.purloom"),
            request,
            wake,
        )
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn three_rates(name: &str, millis: u64) -> Scene {
    let mut scene = Scene::new(name);
    for (index, rate) in [44_100_u32, 48_000, 96_000].into_iter().enumerate() {
        let frames = (u64::from(rate) * millis / 1_000) as usize;
        let (asset, _) = scene.wav(&format!("clip{index}.wav"), index + 1, frames, rate);
        let track = scene.track();
        scene.clip(track, asset, frames as i64);
    }
    scene.save();
    scene
}

pub fn request(output: PathBuf) -> ExportRequest {
    ExportRequest {
        output,
        engine_rate: 48_000,
        rate: ExportRate::Hz(44_100),
        format: OutputFormat::Pcm24,
        dither: None,
        range: ExportRange::Arrangement,
    }
}

pub fn wakes_of_a_full_run() -> usize {
    static WAKES: OnceLock<usize> = OnceLock::new();
    *WAKES.get_or_init(|| {
        let scene = three_rates("wakes", 6_000);
        let probe = Probe::new(None);
        let mut job = scene
            .start(request(scene.path("out.wav")), probe.wake())
            .unwrap();
        let (end, _) = probe.watch(&mut job);
        assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
        drop(job);
        probe.wakes()
    })
}

pub fn partials(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".partial"))
        .collect()
}

pub struct Probe {
    wake: Arc<dyn Fn() + Send + Sync>,
    calls: Arc<AtomicUsize>,
    woken: Receiver<usize>,
    release: Sender<()>,
}

impl Probe {
    pub fn new(pause_at: Option<usize>) -> Self {
        Self::build(pause_at, false)
    }

    pub fn panicking() -> Self {
        Self::build(None, true)
    }

    fn build(pause_at: Option<usize>, panics: bool) -> Self {
        let (woken_sender, woken) = mpsc::channel();
        let (release, release_receiver) = mpsc::channel::<()>();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let held = Mutex::new(release_receiver);
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let number = counted.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = woken_sender.send(number);
            if Some(number) == pause_at {
                let _ = held.lock().unwrap().recv_timeout(WATCHDOG);
            }
            if panics {
                panic!("wake exploded");
            }
        });
        Self {
            wake,
            calls,
            woken,
            release,
        }
    }

    pub fn wake(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::clone(&self.wake)
    }

    pub fn holders(&self) -> usize {
        Arc::strong_count(&self.wake)
    }

    pub fn wakes(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn reach(&self, number: usize) {
        loop {
            let seen = self
                .woken
                .recv_timeout(WATCHDOG)
                .expect("the job woke the test");
            if seen >= number {
                return;
            }
        }
    }

    pub fn release(&self) {
        let _ = self.release.send(());
    }

    pub fn watch(&self, job: &mut ExportJob) -> (ExportEnd, Vec<ExportProgress>) {
        let mut samples = Vec::new();
        loop {
            samples.push(job.progress());
            if let Some(end) = job.poll() {
                return (end, samples);
            }
            self.woken
                .recv_timeout(WATCHDOG)
                .expect("the job woke the test before it ended");
        }
    }
}
