use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};

use purloom_app::{
    source_frame_at, write_sample_project, AssetPeaks, PyramidRequest, PyramidState, PyramidWorker,
};
use purloom_audio_io::{build_pyramid, PyramidBuilder, WaveformPyramid};
use purloom_core::{open_project, AssetId, Project, Tempo, TempoMap, Tick};
use purloom_ui::timeline::Viewport;
use purloom_ui::waveform::{clip_columns, ClipSpan, ColumnCache, PeakSource};

fn sample(name: &str) -> (PathBuf, Project) {
    let tag = format!("purloom-waveforms-{}-{name}", std::process::id());
    let dir = std::env::temp_dir().join(tag);
    let _ = fs::remove_dir_all(&dir);
    write_sample_project(&dir).unwrap();
    let project = open_project(&dir.join("project.purloom")).unwrap().project;
    (dir, project)
}

fn synthetic(channels: u16, frames: usize) -> WaveformPyramid {
    let samples: Vec<f32> = (0..frames * usize::from(channels))
        .map(|i| (i * 7_919 % 2_001) as f32 / 1_000.0 - 1.0)
        .collect();
    let mut builder = PyramidBuilder::new(channels);
    builder.push(&samples);
    builder.finish()
}

fn request(asset: u64, path: impl Into<PathBuf>) -> PyramidRequest {
    PyramidRequest {
        asset: AssetId(asset),
        path: path.into(),
    }
}

fn frames_of(worker: &PyramidWorker, asset: u64) -> Option<u64> {
    match worker.state(AssetId(asset)) {
        Some(PyramidState::Ready(pyramid)) => Some(pyramid.frames()),
        _ => None,
    }
}

#[test]
fn the_adapter_reads_the_pyramid_it_wraps() {
    for (channels, frames) in [(1, 1), (2, 5_000), (3, 70_001)] {
        let built = synthetic(channels, frames);
        let peaks = AssetPeaks(Arc::new(built.clone()));
        let (channels, levels) = (usize::from(channels), built.level_count());
        assert_eq!(peaks.channels(), channels);
        assert_eq!((peaks.frames(), peaks.levels()), (frames as i64, levels));
        for level in 0..levels {
            assert_eq!(peaks.bucket_frames(level), 256 << level);
            assert_eq!(peaks.buckets(level) * channels, built.level(level).len());
            for (index, peak) in built.level(level).iter().enumerate() {
                let got = peaks.peak(level, index / channels, index % channels);
                assert_eq!(got, (peak.min, peak.max));
            }
        }
        let zero = |l, b, c| peaks.peak(l, b, c) == (0.0, 0.0);
        assert!(zero(levels, 0, 0) && zero(0, peaks.buckets(0), 0));
        assert!(zero(0, 0, channels) && zero(0, usize::MAX, 0));
        assert_eq!((peaks.bucket_frames(levels), peaks.buckets(levels)), (0, 0));
    }
}

#[test]
fn the_worker_builds_the_sample_projects_pyramids_and_reports_a_missing_file() {
    let (dir, project) = sample("worker");
    let mut worker = PyramidWorker::start();
    let mut requests = vec![request(100, dir.join("missing.wav"))];
    let assets = project.assets().values();
    requests.extend(assets.map(|a| request(a.id.0, dir.join(&a.rel_path))));
    worker.open(requests);
    assert_eq!(worker.pending(), 7);
    worker.wait();
    assert_eq!(worker.pending(), 0);
    for asset in project.assets().values() {
        let Some(PyramidState::Ready(pyramid)) = worker.state(asset.id) else {
            panic!("{}: {:?}", asset.rel_path, worker.state(asset.id));
        };
        let built = build_pyramid(&dir.join(&asset.rel_path)).unwrap();
        assert_eq!(**pyramid, built);
        assert_eq!(pyramid.frames(), asset.frames as u64);
        assert_eq!(pyramid.channels(), asset.channels);
    }
    let state = worker.state(AssetId(100));
    assert!(matches!(state, Some(PyramidState::Failed(reason)) if !reason.is_empty()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_generation_drops_the_older_results_and_forgets_the_older_states() {
    let (started, log) = mpsc::channel::<String>();
    let (release, gate) = mpsc::channel::<()>();
    let mut worker = PyramidWorker::with_builder(move |path| {
        started.send(path.to_string_lossy().into_owned()).unwrap();
        gate.recv().unwrap();
        let frames = if path == Path::new("old") { 100 } else { 300 };
        Ok(synthetic(1, frames))
    });
    worker.open(vec![request(1, "old"), request(2, "never")]);
    assert_eq!(log.recv().unwrap(), "old");
    worker.open(vec![request(1, "new")]);
    assert_eq!(worker.pending(), 1);
    release.send(()).unwrap();
    assert_eq!(log.recv().unwrap(), "new");
    release.send(()).unwrap();
    worker.wait();
    assert_eq!(frames_of(&worker, 1), Some(300));
    assert_eq!(frames_of(&worker, 2), None);
    assert_eq!(worker.pending(), 0);
    worker.open(Vec::new());
    assert!(worker.state(AssetId(1)).is_none());
}

#[test]
fn poll_applies_finished_builds_without_blocking_and_duplicates_build_once() {
    let (started, log) = mpsc::channel::<()>();
    let (release, gate) = mpsc::channel::<()>();
    let builds = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&builds);
    let mut worker = PyramidWorker::with_builder(move |path| {
        counted.fetch_add(1, Ordering::SeqCst);
        if path == Path::new("slow") {
            started.send(()).unwrap();
            gate.recv().unwrap();
        }
        Ok(synthetic(1, 10))
    });
    worker.open(vec![
        request(1, "fast"),
        request(1, "fast"),
        request(3, "fast"),
        request(2, "slow"),
    ]);
    log.recv().unwrap();
    worker.poll();
    let ready = [1, 3].map(|asset| frames_of(&worker, asset));
    assert_eq!((ready, worker.pending()), ([Some(10), Some(10)], 1));
    release.send(()).unwrap();
    worker.wait();
    assert_eq!((frames_of(&worker, 2), worker.pending()), (Some(10), 0));
    assert_eq!(builds.load(Ordering::SeqCst), 3);
}

#[test]
fn a_build_that_panics_is_a_failure_and_the_worker_goes_on() {
    let mut worker = PyramidWorker::with_builder(|path| match path.to_str() {
        Some("boom") => panic!("a build that panics"),
        _ => Ok(synthetic(1, 5)),
    });
    worker.open(vec![request(1, "boom"), request(2, "fine")]);
    worker.wait();
    let state = worker.state(AssetId(1));
    assert!(matches!(state, Some(PyramidState::Failed(_))));
    assert_eq!(frames_of(&worker, 2), Some(5));
}

#[test]
fn scrolling_one_pixel_over_a_sample_asset_computes_one_or_two_columns() {
    let (dir, project) = sample("scroll");
    let tempo = TempoMap::new(Tempo::from_bpm(120).unwrap(), &[]).unwrap();
    for asset in project.assets().values() {
        let peaks = AssetPeaks(Arc::new(build_pyramid(&dir.join(&asset.rel_path)).unwrap()));
        let native = tempo.at_rate(asset.sample_rate).unwrap();
        let clip = ClipSpan {
            start: 960,
            end: 960 + native.tick_at(asset.frames).0,
            source_offset: 0,
            source_frames: asset.frames,
        };
        let frame = |tick: i64| source_frame_at(&native, Tick(960), 0, Tick(tick));
        for scale in [0.25, 1.0 / 16.0, 0.3] {
            let left = 960.0 + 2.0 / scale;
            let columns = |cache: &mut ColumnCache, left: f64| {
                let view = Viewport { left, scale };
                clip_columns(cache, asset.id.0, &peaks, clip, view, 20.0, &frame).columns
            };
            for step in [1.0, -1.0] {
                let mut cache = ColumnCache::new(10_000);
                let drawn = columns(&mut cache, left);
                assert!(drawn.iter().flatten().any(|&(low, high)| low < high));
                let computed = cache.computed();
                assert_eq!(computed, drawn.len() as u64);
                columns(&mut cache, left + step / scale);
                let new = cache.computed() - computed;
                assert!((1..=2).contains(&new), "{} {scale}", asset.rel_path);
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
