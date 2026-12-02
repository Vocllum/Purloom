use crate::export_job_common;
use crate::lifecycle_support;
use crate::studio_export_support;

use std::fs;

use purloom_app::lifecycle::project_file;
use purloom_app::studio::StudioEvent;
use purloom_app::{AppAction as A, Applied, ExportRequest};
use purloom_audio_io::{SampleFormat, WavReader};
use purloom_core::{Tick, MAX_TIME};
use purloom_engine::ExportRange;

use export_job_common::partials;
use studio_export_support::{ends, Rig};

const RATE: u32 = 44_100;
const START: i64 = 3_840;
const END: i64 = 11_520;

fn ranged(rig: &Rig, file: &str, start: i64, end: i64) -> ExportRequest {
    ExportRequest {
        range: ExportRange::Ticks(Tick(start)..Tick(end)),
        ..rig.request(file)
    }
}

fn frames_between(rig: &Rig, start: i64, end: i64) -> u64 {
    let map = rig.studio.project().tempo_map().at_rate(RATE).unwrap();
    (map.frame_at(Tick(end)) - map.frame_at(Tick(start))) as u64
}

fn written(path: &std::path::Path) -> (u32, u16, SampleFormat, u64, u64) {
    let length = fs::metadata(path).unwrap().len();
    let spec = WavReader::new(fs::File::open(path).unwrap())
        .unwrap()
        .spec();
    (
        spec.sample_rate,
        spec.channels,
        spec.format,
        spec.frames,
        length,
    )
}

#[test]
fn a_tick_range_in_the_request_reaches_the_engine_and_writes_exactly_those_frames() {
    let mut rig = Rig::new("range-reaches", None);
    let request = ranged(&rig, "loop.wav", START, END);
    let output = request.output.clone();
    let (expected, report) = rig.library(&request);
    let wanted = frames_between(&rig, START, END);
    assert_eq!(report.frames, wanted);
    let whole = rig.library(&rig.request("whole.wav")).1.frames;
    assert!(wanted < whole, "{wanted} {whole}");

    let applied = rig.studio.start_export(request);
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!((summary.rate, summary.frames), (RATE, wanted));
    assert_eq!(fs::read(&output).unwrap(), expected);
    assert_eq!(
        written(&output),
        (RATE, 2, SampleFormat::Int24, wanted, 44 + 6 * wanted)
    );
    assert!(rig.stray().is_empty());
}

#[test]
fn the_whole_arrangement_request_is_unchanged_next_to_a_ranged_one() {
    let mut rig = Rig::new("range-whole", None);
    let whole = rig.request("whole.wav");
    assert_eq!(whole.range, ExportRange::Arrangement);
    let (expected, report) = rig.library(&whole);
    rig.start("whole.wav");
    assert!(matches!(
        rig.settle().as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert_eq!(fs::read(&whole.output).unwrap(), expected);
    assert_eq!(written(&whole.output).3, report.frames);
    assert!(report.frames > frames_between(&rig, START, END));
}

#[test]
fn a_range_that_is_equal_reversed_negative_or_past_the_timeline_starts_nothing() {
    let mut rig = Rig::new("range-refused", None);
    let project = project_file(&rig.folder);
    let before = fs::read(&project).unwrap();
    let edits = rig.studio.edits();
    let cases = [
        (960, 960),
        (1_920, 960),
        (-1, 960),
        (-960, -1),
        (0, MAX_TIME + 1),
        (MAX_TIME, MAX_TIME),
        (MAX_TIME + 1, MAX_TIME + 2),
    ];
    for (start, end) in cases {
        let request = ranged(&rig, "bad.wav", start, end);
        let applied = rig.studio.start_export(request);
        let message = applied
            .message
            .clone()
            .unwrap_or_else(|| panic!("{start}..{end} started"));
        assert!(message.contains("export range"), "{message}");
        assert!(!applied.changed && applied.deferred.is_none());
        assert!(rig.studio.export_progress().is_none() && !rig.studio.wants_frame());
        assert!(rig.studio.can(A::ExportAudio));
        assert!(rig.studio.take_events().is_empty());
        assert_eq!(fs::read_dir(&rig.out).unwrap().count(), 0, "{start}..{end}");
    }
    assert!(ends(&rig.settle()).is_empty());
    assert_eq!(fs::read(&project).unwrap(), before);
    assert_eq!(rig.studio.edits(), edits);
}

#[test]
fn a_cancelled_ranged_export_keeps_the_old_file_and_the_retry_replaces_it() {
    let mut rig = Rig::new("range-cancel", Some(1));
    let request = ranged(&rig, "mix.wav", START, END);
    let output = request.output.clone();
    fs::write(&output, b"previous mix").unwrap();

    let applied = rig.studio.start_export(request.clone());
    assert_eq!(applied, Applied::default());
    rig.probe.reach(1);
    let running = rig.studio.export_progress().expect("the job runs");
    assert!(running.written > 0);
    rig.studio.cancel_export();
    rig.probe.release();
    assert_eq!(rig.settle(), [StudioEvent::ExportCancelled]);
    assert_eq!(fs::read(&output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty());
    assert!(rig.studio.can(A::ExportAudio) && !rig.studio.wants_frame());

    let applied = rig.studio.start_export(request.clone());
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.frames, frames_between(&rig, START, END));
    let (expected, _) = rig.library(&request);
    assert_eq!(fs::read(&output).unwrap(), expected);
}

#[test]
fn a_failed_ranged_export_keeps_the_old_file_and_the_retry_replaces_it() {
    let mut rig = Rig::quick("range-budget");
    let request = ranged(&rig, "mix.wav", 24, 168);
    let output = request.output.clone();
    fs::write(&output, b"previous mix").unwrap();

    let applied = rig
        .studio
        .start_export_with_asset_budget(request.clone(), 0);
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFailed(lines)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(
        lines.iter().any(|line| line.contains("0-byte asset cache")),
        "{lines:?}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty() && partials(&rig.out).is_empty());

    let applied = rig.studio.start_export(request.clone());
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.frames, frames_between(&rig, 24, 168));
    let (expected, _) = rig.library(&request);
    assert_eq!(fs::read(&output).unwrap(), expected);
}

#[test]
fn ranged_exports_leave_the_project_history_and_its_file_untouched() {
    let mut rig = Rig::new("range-state", None);
    let project = project_file(&rig.folder);
    let before = fs::read(&project).unwrap();
    let state = |rig: &Rig| {
        let studio = &rig.studio;
        (
            studio.edits(),
            studio.is_dirty(),
            studio.history().undo_len(),
            studio.history().redo_len(),
            studio.project().loop_range(),
        )
    };
    let baseline = state(&rig);
    assert!(!baseline.1);

    for (file, start, end) in [("a.wav", START, END), ("b.wav", 0, 960)] {
        let request = ranged(&rig, file, start, end);
        assert_eq!(rig.studio.start_export(request), Applied::default());
        assert!(matches!(
            rig.settle().as_slice(),
            [StudioEvent::ExportFinished(_)]
        ));
        assert_eq!(state(&rig), baseline);
        assert_eq!(fs::read(&project).unwrap(), before);
    }
    let refused = ranged(&rig, "c.wav", 960, 960);
    assert!(rig.studio.start_export(refused).message.is_some());
    assert_eq!(state(&rig), baseline);
    assert_eq!(fs::read(&project).unwrap(), before);
}
