#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use purloom_app::lifecycle::{project_file, Done, Generation, Job, ProjectWorker};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{Command, EdgeFadeMode, EdgeFades, Project};

pub fn expected_new_project() -> Project {
    let mut project = Project::new();
    project
        .apply(Command::SetEdgeFades(EdgeFades {
            length_us: 2_000,
            mode: EdgeFadeMode::OnDemand,
        }))
        .unwrap();
    project
}

pub struct Temp(PathBuf);

impl Temp {
    pub fn new(name: &str) -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("purloom-lc-{pid}-{name}-{serial}"));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn wav(frames: usize, channels: u16, rate: u32, format: OutputFormat, seed: u64) -> Vec<u8> {
    let mut state = seed;
    let mut samples = Vec::new();
    for _ in 0..frames * usize::from(channels) {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        samples.push((state >> 40) as f32 / (1u64 << 24) as f32 - 0.5);
    }
    encode_wav(&samples, channels, rate, format, Dither::None).unwrap()
}

pub fn pcm16(frames: usize, rate: u32, seed: u64) -> Vec<u8> {
    wav(frames, 1, rate, OutputFormat::Pcm16, seed)
}

pub struct Harness {
    pub worker: ProjectWorker,
    pub woke: Receiver<()>,
}

impl Harness {
    pub fn new() -> Self {
        let (sender, woke) = mpsc::channel();
        let wake = Arc::new(move || {
            let _ = sender.send(());
        });
        Self {
            worker: ProjectWorker::start(wake).unwrap(),
            woke,
        }
    }

    pub fn submit(&self, job: Job) {
        self.worker.submit(job).unwrap();
    }

    pub fn finish(&self, count: usize) -> Vec<Done> {
        let mut results = Vec::new();
        while results.len() < count {
            if self.woke.recv_timeout(Duration::from_secs(60)).is_err() {
                let _ = writeln!(std::io::stderr(), "the project worker stalled");
                std::process::exit(101);
            }
            results.extend(self.worker.poll());
        }
        results
    }

    pub fn one(&self) -> Done {
        self.finish(1).remove(0)
    }
}

pub fn names(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten() {
        found.push(entry.unwrap().file_name().to_string_lossy().into_owned());
    }
    found.sort();
    found
}

pub fn save_job(generation: u64, edits: u64, project: &Project, folder: &Path) -> Job {
    let (snapshot, folder) = (project.snapshot(), folder.to_path_buf());
    Job::Save {
        generation: Generation(generation),
        edits,
        snapshot,
        folder,
    }
}

pub fn open_job(generation: u64, folder: &Path) -> Job {
    Job::Open {
        generation: Generation(generation),
        file: project_file(folder),
    }
}

pub fn import_job(folder: &Path, files: &[PathBuf], project: &Project) -> Job {
    let (folder, snapshot) = (folder.to_path_buf(), project.snapshot());
    Job::Import {
        destination: Default::default(),
        generation: Generation(7),
        folder,
        files: files.to_vec(),
        snapshot,
    }
}
