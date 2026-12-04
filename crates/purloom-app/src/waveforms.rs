use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::legacy_domain::waveform::PeakSource;
use purloom_audio_io::{build_pyramid, Peak, PyramidError, WaveformPyramid};
use purloom_core::AssetId;

#[derive(Clone, Debug)]
pub struct AssetPeaks(pub Arc<WaveformPyramid>);

impl AssetPeaks {
    pub const MAX_QUERY_COLUMNS: usize = 65_536;
    pub const MAX_BUCKETS_PER_QUERY: usize = 4_096;

    fn level(&self, level: usize) -> &[Peak] {
        (level < self.0.level_count())
            .then(|| self.0.level(level))
            .unwrap_or_default()
    }

    pub fn level_for(&self, frames_per_pixel: f64) -> usize {
        let levels = self.levels();
        if levels == 0 || frames_per_pixel.is_nan() || frames_per_pixel <= 0.0 {
            return 0;
        }
        if frames_per_pixel == f64::INFINITY {
            return levels - 1;
        }
        (0..levels)
            .rev()
            .find(|&level| {
                let bf = self.bucket_frames(level);
                bf > 0 && (bf as f64) <= frames_per_pixel
            })
            .unwrap_or(0)
    }

    pub fn query_level(&self, level: usize, from_frame: i64, to_frame: i64) -> Option<(f32, f32)> {
        let total_frames = self.frames();
        let channels = self.channels();
        if total_frames <= 0 || channels == 0 || level >= self.levels() {
            return None;
        }
        let low = from_frame.max(0);
        let high = to_frame.min(total_frames);
        if low >= high {
            return None;
        }
        let bucket_frames = self.bucket_frames(level);
        if bucket_frames <= 0 {
            return None;
        }
        let max_bucket = self.buckets(level).checked_sub(1)?;
        let first = usize::try_from(low / bucket_frames).ok()?.min(max_bucket);
        let last = usize::try_from((high - 1) / bucket_frames)
            .ok()?
            .min(max_bucket);
        if first > last {
            return None;
        }

        let span = last - first + 1;
        let step = span.div_ceil(Self::MAX_BUCKETS_PER_QUERY).max(1);
        let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
        let mut bucket = first;
        loop {
            for channel in 0..channels {
                let (pmin, pmax) = self.peak(level, bucket, channel);
                min = min.min(pmin);
                max = max.max(pmax);
            }
            if bucket == last {
                break;
            }
            bucket = bucket.saturating_add(step).min(last);
        }
        Some((min.clamp(-1.0, 1.0), max.clamp(-1.0, 1.0)))
    }

    pub fn query_range(&self, from_frame: i64, to_frame: i64) -> Option<(f32, f32)> {
        if from_frame >= to_frame {
            return None;
        }
        let low = from_frame.max(0);
        let high = to_frame.min(self.frames());
        if low >= high {
            return None;
        }
        let span = (high as f64) - (low as f64);
        let level = self.level_for(span);
        self.query_level(level, low, high)
    }

    pub fn sample_columns(
        &self,
        from_frame: i64,
        to_frame: i64,
        width_px: f64,
    ) -> Vec<Option<(f32, f32)>> {
        if width_px.is_nan() || width_px <= 0.0 {
            return Vec::new();
        }
        let cols = (width_px.min(Self::MAX_QUERY_COLUMNS as f64).ceil() as usize)
            .min(Self::MAX_QUERY_COLUMNS);
        if cols == 0 {
            return Vec::new();
        }
        if from_frame >= to_frame
            || self.frames() <= 0
            || self.channels() == 0
            || self.levels() == 0
        {
            return vec![None; cols];
        }
        let from_i128 = i128::from(from_frame);
        let to_i128 = i128::from(to_frame);
        let span = to_i128 - from_i128;
        let cols_i128 = cols as i128;
        let min_i64 = i128::from(i64::MIN);
        let max_i64 = i128::from(i64::MAX);
        let mut columns = Vec::with_capacity(cols);
        for col in 0..cols {
            let col_i128 = col as i128;
            let c_from = (from_i128 + (span * col_i128) / cols_i128).clamp(min_i64, max_i64) as i64;
            let num = span * (col_i128 + 1);
            let c_to_i128 = from_i128 + (num + cols_i128 - 1) / cols_i128;
            let mut c_to = c_to_i128.clamp(min_i64, max_i64) as i64;
            if c_from < to_frame && c_to <= c_from {
                c_to = c_from.saturating_add(1);
            }
            columns.push(self.query_range(c_from, c_to));
        }
        columns
    }
}

fn sanitize_peak(peak: Peak) -> (f32, f32) {
    let min = if peak.min.is_finite() { peak.min } else { 0.0 };
    let max = if peak.max.is_finite() { peak.max } else { 0.0 };
    (min.min(max), min.max(max))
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
        peak.map_or((0.0, 0.0), |peak| sanitize_peak(*peak))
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
            if matches!(slot, PyramidState::Loading) {
                *slot = state;
            }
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
    use purloom_audio_io::PyramidBuilder;

    use super::*;

    fn request(asset: u64) -> PyramidRequest {
        PyramidRequest {
            asset: AssetId(asset),
            path: PathBuf::new(),
        }
    }

    fn build_sine_pyramid(channels: u16, frames: usize) -> AssetPeaks {
        let mut builder = PyramidBuilder::new(channels);
        let samples: Vec<f32> = (0..frames * usize::from(channels))
            .map(|i| ((i as f32) * 0.05).sin() * 0.8)
            .collect();
        builder.push(&samples);
        AssetPeaks(Arc::new(builder.finish()))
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

    #[test]
    fn sanitize_peak_fixes_non_finite_and_inverted_bounds() {
        assert_eq!(
            sanitize_peak(Peak {
                min: f32::NAN,
                max: 0.4
            }),
            (0.0, 0.4)
        );
        assert_eq!(
            sanitize_peak(Peak {
                min: f32::NEG_INFINITY,
                max: f32::INFINITY
            }),
            (0.0, 0.0)
        );
        assert_eq!(
            sanitize_peak(Peak {
                min: 0.5,
                max: -0.25
            }),
            (-0.25, 0.5)
        );
    }

    #[test]
    fn zero_length_and_invalid_ranges_are_non_blocking_and_bounded() {
        let empty = AssetPeaks(Arc::new(PyramidBuilder::new(2).finish()));
        assert_eq!(empty.frames(), 0);
        assert_eq!(empty.levels(), 0);
        assert_eq!(empty.level_for(1000.0), 0);
        assert_eq!(empty.query_range(0, 100), None);
        assert_eq!(empty.sample_columns(0, 100, 10.0), vec![None; 10]);

        let peaks = build_sine_pyramid(2, 10_000);
        assert_eq!(peaks.query_range(500, 500), None);
        assert_eq!(peaks.query_range(600, 500), None);
        assert_eq!(peaks.query_range(-500, 0), None);
        assert_eq!(peaks.query_range(10_000, 20_000), None);
        assert!(peaks.query_range(i64::MIN, i64::MAX).is_some());
        assert!(peaks.query_range(10, 20).is_some());
        assert!(peaks.sample_columns(0, 10_000, f64::NAN).is_empty());
        assert!(peaks.sample_columns(0, 10_000, -5.0).is_empty());
        assert_eq!(
            peaks.sample_columns(0, 10_000, 1e9).len(),
            AssetPeaks::MAX_QUERY_COLUMNS
        );
    }

    #[test]
    fn sub_bucket_and_extreme_zoom_in_columns_remain_populated() {
        let peaks = build_sine_pyramid(1, 200);
        let cols = peaks.sample_columns(10, 20, 1_000.0);
        assert_eq!(cols.len(), 1_000);
        assert!(cols.iter().all(|c| c.is_some()));
        assert_eq!(peaks.level_for(f64::NAN), 0);
        assert_eq!(peaks.level_for(f64::NEG_INFINITY), 0);
        assert_eq!(peaks.level_for(f64::INFINITY), peaks.levels() - 1);
    }

    #[test]
    fn inserted_ready_pyramid_is_not_overwritten_by_stale_in_flight_completion() {
        let (started, log) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut worker = PyramidWorker::with_builder(move |_| {
            started.send(()).unwrap();
            gate.recv().unwrap();
            Err(PyramidError::Empty)
        });
        worker.open(vec![request(1)]);
        log.recv().unwrap();
        worker.insert(AssetId(1), PyramidBuilder::new(1).finish());
        release.send(()).unwrap();
        worker.wait();
        assert!(matches!(
            worker.state(AssetId(1)),
            Some(PyramidState::Ready(_))
        ));
    }

    #[test]
    fn sample_columns_preserves_exact_bounds_from_i64_min() {
        let peaks = build_sine_pyramid(1, 1_000);
        let expected = peaks.query_range(i64::MIN, 100);
        assert!(expected.is_some());
        let cols = peaks.sample_columns(i64::MIN, 100, 10.0);
        assert_eq!(cols.len(), 10);
        assert_eq!(cols.last().copied().flatten(), expected);
    }
}
