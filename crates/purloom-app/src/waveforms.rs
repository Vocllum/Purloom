use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use purloom_audio_io::{build_pyramid, Peak, PyramidError, WaveformPyramid};
use purloom_core::AssetId;
use purloom_ui::waveform::PeakSource;

#[derive(Clone, Debug)]
pub struct AssetPeaks(pub Arc<WaveformPyramid>);

impl AssetPeaks {
    fn level(&self, level: usize) -> &[Peak] {
        (level < self.0.level_count())
            .then(|| self.0.level(level))
            .unwrap_or_default()
    }
}

impl PeakSource for AssetPeaks {
    fn channels(&self) -> usize {
        usize::from(self.0.channels())
    }

    fn frames(&self) -> i64 {
        i64::try_from(self.0.frames()).unwrap_or(i64::MAX)
    }

    fn levels(&self) -> usize {
        self.0.level_count()
    }

    fn bucket_frames(&self, level: usize) -> i64 {
        let size = (level < self.0.level_count()).then(|| self.0.bucket_frames(level));
        size.and_then(|size| i64::try_from(size).ok()).unwrap_or(0)
    }

    fn buckets(&self, level: usize) -> usize {
        self.level(level).len() / self.channels().max(1)
    }

    fn peak(&self, level: usize, bucket: usize, channel: usize) -> (f32, f32) {
        let channels = self.channels();
        let index = bucket
            .checked_mul(channels)
            .and_then(|b| b.checked_add(channel));
        let peak = index.filter(|_| channel < channels);
        let peak = peak.and_then(|index| self.level(level).get(index));
        peak.map_or((0.0, 0.0), |peak| (peak.min, peak.max))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyramidRequest {
    pub asset: AssetId,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub enum PyramidState {
    Loading,
    Ready(Arc<WaveformPyramid>),
    Failed(String),
}

struct Job {
    generation: u64,
    asset: AssetId,
    path: PathBuf,
}

struct Done {
    generation: u64,
    asset: AssetId,
    outcome: Result<WaveformPyramid, PyramidError>,
}

pub struct PyramidWorker {
    jobs: Option<Sender<Job>>,
    results: Receiver<Done>,
    handle: Option<JoinHandle<()>>,
    newest: Arc<AtomicU64>,
    generation: u64,
    states: HashMap<AssetId, PyramidState>,
}

fn run(
    jobs: Receiver<Job>,
    results: Sender<Done>,
    newest: Arc<AtomicU64>,
    mut build: impl FnMut(&Path) -> Result<WaveformPyramid, PyramidError>,
    wake: impl Fn(),
) {
    while let Ok(job) = jobs.recv() {
        if job.generation < newest.load(Ordering::SeqCst) {
            continue;
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| build(&job.path))).unwrap_or_else(|_| {
            Err(PyramidError::Unreadable(
                "building the waveform panicked".to_owned(),
            ))
        });
        let done = Done {
            generation: job.generation,
            asset: job.asset,
            outcome,
        };
        if results.send(done).is_err() {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(&wake));
    }
}

impl PyramidWorker {
    pub fn start() -> Self {
        Self::start_with_wake(|| {})
    }

    pub fn start_with_wake(wake: impl Fn() + Send + 'static) -> Self {
        Self::with_builder_and_wake(build_pyramid, wake)
    }

    pub fn with_builder(
        build: impl FnMut(&Path) -> Result<WaveformPyramid, PyramidError> + Send + 'static,
    ) -> Self {
        Self::with_builder_and_wake(build, || {})
    }

    pub fn with_builder_and_wake(
        build: impl FnMut(&Path) -> Result<WaveformPyramid, PyramidError> + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (jobs, job_receiver) = mpsc::channel();
        let (result_sender, results) = mpsc::channel();
        let newest = Arc::new(AtomicU64::new(0));
        let shared = Arc::clone(&newest);
        let handle = thread::Builder::new()
            .name("purloom-waveforms".to_owned())
            .spawn(move || run(job_receiver, result_sender, shared, build, wake))
            .ok();
        Self {
            jobs: Some(jobs),
            results,
            handle,
            newest,
            generation: 0,
            states: HashMap::new(),
        }
    }

    pub fn open(&mut self, requests: Vec<PyramidRequest>) {
        self.generation += 1;
        self.newest.store(self.generation, Ordering::SeqCst);
        self.states.clear();
        for PyramidRequest { asset, path } in requests {
            if self.states.contains_key(&asset) {
                continue;
            }
            let job = Job {
                generation: self.generation,
                asset,
                path,
            };
            let state = match self.jobs.as_ref().map(|jobs| jobs.send(job)) {
                Some(Ok(())) => PyramidState::Loading,
                _ => PyramidState::Failed("the waveform thread is not running".to_owned()),
            };
            self.states.insert(asset, state);
        }
    }

    pub fn poll(&mut self) {
        while let Ok(done) = self.results.try_recv() {
            self.apply(done);
        }
    }

    pub fn wait(&mut self) {
        while self.pending() > 0 {
            let Ok(done) = self.results.recv() else {
                return;
            };
            self.apply(done);
        }
    }

    pub fn state(&self, asset: AssetId) -> Option<&PyramidState> {
        self.states.get(&asset)
    }

    pub fn insert(&mut self, asset: AssetId, pyramid: WaveformPyramid) {
        self.states
            .insert(asset, PyramidState::Ready(Arc::new(pyramid)));
    }

    pub fn pending(&self) -> usize {
        let loading = |state: &&PyramidState| matches!(state, PyramidState::Loading);
        self.states.values().filter(loading).count()
    }

    fn apply(&mut self, done: Done) {
        if done.generation != self.generation {
            return;
        }
        let state = match done.outcome {
            Ok(pyramid) => PyramidState::Ready(Arc::new(pyramid)),
            Err(error) => PyramidState::Failed(error.to_string()),
        };
        if let Some(slot) = self.states.get_mut(&done.asset) {
            *slot = state;
        }
    }
}

impl Drop for PyramidWorker {
    fn drop(&mut self) {
        self.newest.store(u64::MAX, Ordering::SeqCst);
        drop(self.jobs.take());
        if let Some(handle) = self.handle.take() {
            drop(handle.join());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(asset: u64) -> PyramidRequest {
        PyramidRequest {
            asset: AssetId(asset),
            path: PathBuf::new(),
        }
    }

    #[test]
    fn a_request_fails_when_the_thread_is_gone() {
        let mut worker = PyramidWorker::with_builder(|_| Err(PyramidError::Empty));
        worker.jobs = Some(mpsc::channel().0);
        worker.open(vec![request(1), request(1)]);
        assert_eq!(worker.pending(), 0);
        let state = worker.state(AssetId(1));
        assert!(matches!(state, Some(PyramidState::Failed(reason)) if !reason.is_empty()));
    }

    #[test]
    fn dropping_the_worker_skips_the_jobs_queued_behind_a_held_build() {
        let (started, log) = mpsc::channel();
        let (hold, gate) = mpsc::channel();
        let mut worker = PyramidWorker::with_builder(move |_| {
            started.send(()).unwrap();
            drop(gate.recv());
            Err(PyramidError::Empty)
        });
        worker.open((1..=3).map(request).collect());
        worker.jobs = Some(hold);
        log.recv().unwrap();
        drop(worker);
        assert_eq!(log.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
