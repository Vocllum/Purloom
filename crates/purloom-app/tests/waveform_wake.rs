use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use purloom_app::{PyramidRequest, PyramidState, PyramidWorker};
use purloom_audio_io::{PyramidBuilder, WaveformPyramid};
use purloom_core::AssetId;

const PATIENCE: Duration = Duration::from_secs(20);

fn tiny() -> WaveformPyramid {
    let mut builder = PyramidBuilder::new(1);
    builder.push(&[0.5; 600]);
    builder.finish()
}

fn requests(count: u64) -> Vec<PyramidRequest> {
    (1..=count)
        .map(|asset| PyramidRequest {
            asset: AssetId(asset),
            path: PathBuf::from(format!("/nowhere/purloom-{asset}.wav")),
        })
        .collect()
}

#[test]
fn a_poll_right_after_a_wake_finds_the_result_that_woke_it() {
    let (wake_sender, wake_receiver) = mpsc::channel();
    let (ack_sender, ack_receiver) = mpsc::channel::<()>();
    let wake = move || {
        let _ = wake_sender.send(());
        let _ = ack_receiver.recv_timeout(PATIENCE);
    };
    let mut worker = PyramidWorker::with_builder_and_wake(|_: &Path| Ok(tiny()), wake);
    let ack = ack_sender;
    worker.open(requests(3));
    assert_eq!(worker.pending(), 3);
    for finished in 1..=3 {
        wake_receiver.recv_timeout(PATIENCE).unwrap();
        worker.poll();
        assert_eq!(worker.pending(), 3 - finished);
        let state = worker.state(AssetId(finished as u64));
        assert!(matches!(state, Some(PyramidState::Ready(_))));
        ack.send(()).unwrap();
    }
    drop(worker);
    assert!(wake_receiver.try_recv().is_err());
}

#[test]
fn every_result_of_the_real_builder_wakes_once() {
    let (wake_sender, wake_receiver) = mpsc::channel();
    let mut worker = PyramidWorker::start_with_wake(move || {
        let _ = wake_sender.send(());
    });
    worker.open(requests(4));
    worker.wait();
    for asset in 1..=4 {
        let state = worker.state(AssetId(asset));
        assert!(matches!(state, Some(PyramidState::Failed(_))), "{asset}");
    }
    drop(worker);
    assert_eq!(wake_receiver.iter().count(), 4);
}

#[test]
fn a_wake_that_panics_does_not_end_the_worker() {
    let wake = || panic!("the frontend wake failed");
    let mut worker = PyramidWorker::with_builder_and_wake(|_: &Path| Ok(tiny()), wake);
    worker.open(requests(3));
    worker.wait();
    assert_eq!(worker.pending(), 0);
    for asset in 1..=3 {
        let state = worker.state(AssetId(asset));
        assert!(matches!(state, Some(PyramidState::Ready(_))), "{asset}");
    }
}
