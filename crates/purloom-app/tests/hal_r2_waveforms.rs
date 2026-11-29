use std::path::PathBuf;
use std::sync::{mpsc, Arc};

use purloom_app::{AssetPeaks, PyramidRequest, PyramidState, PyramidWorker};
use purloom_audio_io::{PyramidBuilder, PyramidError};
use purloom_core::AssetId;
use purloom_ui::waveform::PeakSource;

fn sine_peaks(channels: u16, frames: usize) -> AssetPeaks {
    let mut builder = PyramidBuilder::new(channels);
    let samples: Vec<f32> = (0..frames * usize::from(channels))
        .map(|i| ((i as f32) * 0.037).sin() * 0.9)
        .collect();
    builder.push(&samples);
    AssetPeaks(Arc::new(builder.finish()))
}

#[test]
fn peak_source_and_queries_sanitize_non_finite_samples_and_bound_columns() {
    let mut builder = PyramidBuilder::new(1);
    let mut samples = vec![f32::INFINITY, f32::NEG_INFINITY, 0.25, -0.5];
    samples.resize(300, 0.1);
    builder.push(&samples);
    let peaks = AssetPeaks(Arc::new(builder.finish()));

    let (min, max) = peaks.peak(0, 0, 0);
    assert!(min.is_finite() && max.is_finite() && min <= max);

    let cols = peaks.sample_columns(0, 300, 1e12);
    assert_eq!(cols.len(), AssetPeaks::MAX_QUERY_COLUMNS);
    assert!(cols
        .iter()
        .flatten()
        .all(|&(lo, hi)| lo.is_finite() && hi.is_finite() && lo <= hi));
}

#[test]
fn edge_case_queries_cover_empty_negative_inverted_sub_bucket_and_extreme_zoom() {
    let empty = AssetPeaks(Arc::new(PyramidBuilder::new(2).finish()));
    assert_eq!(empty.query_range(0, 1_000), None);
    assert_eq!(empty.query_level(0, 0, 1_000), None);
    assert_eq!(empty.sample_columns(0, 1_000, 32.0), vec![None; 32]);

    let peaks = sine_peaks(2, 4_096);
    assert_eq!(peaks.query_range(100, 100), None);
    assert_eq!(peaks.query_range(500, 100), None);
    assert_eq!(peaks.query_range(-200, 0), None);
    assert_eq!(peaks.query_range(4_096, 8_192), None);
    assert!(peaks.query_range(i64::MIN, i64::MAX).is_some());
    assert!(peaks.query_range(12, 18).is_some());

    // Extreme zoom-in: 4 frames across 512 columns.
    let zoomed_in = peaks.sample_columns(100, 104, 512.0);
    assert_eq!(zoomed_in.len(), 512);
    assert!(zoomed_in.iter().all(|c| c.is_some()));

    // Extreme zoom-out & non-finite widths.
    assert!(peaks.sample_columns(0, 4_096, f64::NAN).is_empty());
    assert!(peaks.sample_columns(0, 4_096, -10.0).is_empty());
    assert_eq!(
        peaks.sample_columns(0, 4_096, f64::INFINITY).len(),
        AssetPeaks::MAX_QUERY_COLUMNS
    );
}

#[test]
fn worker_insert_survives_in_flight_failure_in_same_generation() {
    let (started, log) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut worker = PyramidWorker::with_builder(move |_| {
        started.send(()).unwrap();
        gate.recv().unwrap();
        Err(PyramidError::Empty)
    });
    worker.open(vec![PyramidRequest {
        asset: AssetId(7),
        path: PathBuf::from("delayed.wav"),
    }]);
    log.recv().unwrap();

    let ready = PyramidBuilder::new(1).finish();
    worker.insert(AssetId(7), ready);
    release.send(()).unwrap();
    worker.wait();

    assert!(matches!(
        worker.state(AssetId(7)),
        Some(PyramidState::Ready(_))
    ));
}

#[test]
fn query_level_bounds_bucket_scans_above_max_buckets_per_query() {
    // 5_000 leaf buckets at level 0 (> MAX_BUCKETS_PER_QUERY = 4_096).
    let frames = 256 * 5_000;
    let peaks = sine_peaks(1, frames);
    assert_eq!(peaks.buckets(0), 5_000);
    let range = peaks.query_level(0, 0, frames as i64).unwrap();
    assert!(range.0.is_finite() && range.1.is_finite() && range.0 < 0.0 && range.1 > 0.0);
}

#[test]
fn sample_columns_from_i64_min_matches_query_range_in_final_column() {
    let peaks = sine_peaks(1, 1_000);
    let expected = peaks.query_range(i64::MIN, 100);
    assert!(expected.is_some());

    let cols = peaks.sample_columns(i64::MIN, 100, 10.0);
    assert_eq!(cols.len(), 10);
    assert_eq!(cols[9], expected);
}
