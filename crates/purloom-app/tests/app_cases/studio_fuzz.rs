use crate::lifecycle_support;
use crate::playback_sim;
use crate::studio_e2e_support;
use crate::studio_fuzz_support;

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use purloom_app::lifecycle::run_guarded;
use purloom_app::studio::{NoticeKind, Request, StudioEvent};
use purloom_app::{banner, Applied, PlaybackState, PlaybackStatus};
use purloom_app::{PyramidRequest, PyramidState, PyramidWorker};
use purloom_core::{AssetId, Tick};
use studio_e2e_support::WATCHDOG;
use studio_fuzz_support::checks::{fuzz, panicked};
use studio_fuzz_support::run::{Op, Run, Tally};

const OPERATIONS: usize = 2_000;

fn reported_panic() -> String {
    run_guarded(|| -> Result<(), String> { panic!("boom") }).unwrap_err()
}

fn checked(event: StudioEvent) {
    let mut run = Run::new(1);
    let before = run.seen();
    let applied = Applied::default();
    run.check(&Op::Poll(0.0), before, &applied, vec![event], false);
}

#[test]
#[should_panic(expected = "internal error: boom")]
fn a_worker_panic_reported_as_a_notice_fails_the_run() {
    let text = reported_panic();
    checked(StudioEvent::Notice {
        kind: NoticeKind::Warning,
        text,
    });
}

#[test]
#[should_panic(expected = "internal error: boom")]
fn a_render_panic_reported_as_an_export_failure_fails_the_run() {
    checked(StudioEvent::ExportFailed(vec![reported_panic()]));
}

fn reported_waveform_panic() -> String {
    let asset = AssetId(1);
    let path = PathBuf::from("boom.wav");
    let mut worker = PyramidWorker::with_builder(|_| panic!("boom"));
    worker.open(vec![PyramidRequest { asset, path }]);
    worker.wait();
    match worker.state(asset) {
        Some(PyramidState::Failed(reason)) => reason.clone(),
        other => panic!("a build that panics left {other:?}"),
    }
}

fn silent_with(shown: Option<String>) -> PlaybackStatus {
    PlaybackStatus {
        state: PlaybackState::Silent,
        rate: None,
        buffer_frames: None,
        muted: false,
        cpu_pct: 0.0,
        latency_ms: 0.0,
        playing: false,
        position: Tick(0),
        compiling: false,
        deadline_misses: 0,
        late_callbacks: 0,
        max_callback_ns: 0,
        notices: Vec::new(),
        banner: shown,
    }
}

#[test]
#[should_panic(expected = "a worker panicked")]
fn a_waveform_that_failed_by_a_panic_fails_the_run() {
    let failed = PyramidState::Failed(reported_waveform_panic());
    Run::new(1).no_panic_in(&[&failed], None);
}

#[test]
#[should_panic(expected = "a worker panicked")]
fn an_audio_banner_with_a_panic_text_fails_the_run() {
    let newest = reported_panic();
    let shown = banner(PlaybackState::Silent, Some(newest.as_str()));
    Run::new(1).no_panic_in(&[], Some(&silent_with(shown)));
}

fn streaming() -> Run {
    let mut run = Run::new(1);
    let folder = run.pool.folders[0].clone();
    run.step(Op::Request(Request::Open { folder }));
    run.quiesce();
    let deadline = Instant::now() + WATCHDOG;
    while run.session.device().sim.live_streams() == 0 {
        run.now += 1.0;
        run.step(Op::Poll(run.now));
        if Instant::now() > deadline {
            run.stall("the audio stream opens");
        }
        thread::yield_now();
    }
    run
}

#[test]
#[should_panic(expected = "the audio callback panicked")]
fn a_faulted_audio_callback_fails_the_run() {
    let mut run = streaming();
    run.session.device().sim.render_wrong_sample_type();
    run.now += 1.0;
    run.step(Op::Poll(run.now));
}

#[test]
fn a_random_new_can_replace_a_running_export_after_the_folder_pool_fills_up() {
    use studio_fuzz_support::{generate, Dice};

    let mut run = Run::new(2);
    run.warm_up();
    run.pool.folders.truncate(1);
    let output = run.pool.outputs.join("ongoing.wav");
    let request = generate::export_request(&mut Dice(2), output);
    assert!(run.step(Op::Export(request)).message.is_none());
    assert!(run.session.studio.jobs().export.is_some());

    run.dice = Dice(2);
    let op = run.choose();
    run.step(op);
    assert_eq!(run.tally.replaced_while_exporting, 1);
    assert_eq!(run.tally.finished + run.tally.stopped, 1);
    run.finish();
}

#[test]
fn the_scripted_bursts_of_a_run_are_not_counted() {
    let mut run = Run::new(5);
    for _ in 0..30 {
        run.burst();
    }
    assert_eq!(run.finish(), Tally::default());
}

#[test]
fn the_panic_texts_of_every_worker_are_recognised_and_plain_failures_are_not() {
    let reported = [
        reported_panic(),
        "compile failed: the compile step panicked".to_owned(),
        reported_waveform_panic(),
    ];
    assert!(reported.iter().all(|text| panicked(text)));
    for plain in [
        "cannot read the audio file: No such file or directory (os error 2)",
        "another project operation is in progress",
        "",
    ] {
        assert!(!panicked(plain), "{plain}");
    }
}

static STREAMS: Mutex<Vec<Tally>> = Mutex::new(Vec::new());

type Count = fn(&Tally) -> usize;

fn floors(streams: &[Tally]) {
    let table: [(&str, usize, Count); 11] = [
        ("opens", 60, |tally| tally.opened),
        ("saves", 20, |tally| tally.saved),
        ("imports", 120, |tally| tally.imported),
        ("export ends", 30, |tally| tally.finished + tally.stopped),
        ("exits", 60, |tally| tally.exits),
        ("floods", 100, |tally| tally.floods),
        ("refusals", 3_000, |tally| tally.refused),
        ("answers", 80, |tally| tally.answered),
        ("edits during a save", 250, |tally| {
            tally.edited_while_saving
        }),
        ("replacements during an export", 1, |tally| {
            tally.replaced_while_exporting
        }),
        ("replacements during an import", 5, |tally| {
            tally.replaced_while_importing
        }),
    ];
    for (what, floor, count) in table {
        let reached: usize = streams.iter().map(count).sum();
        assert!(
            reached >= floor,
            "{} random streams made {reached} {what}, below {floor}: {streams:?}",
            streams.len()
        );
    }
}

fn reached(tally: Tally) {
    let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
    streams.push(tally);
    if streams.len() == SEEDS {
        floors(&streams);
    }
}

#[test]
fn a_stall_report_names_the_seed_and_the_last_operations() {
    let mut run = Run::new(99);
    run.step(Op::Poll(1.5));
    let report = run.stall_report("the fuzzed studio quiesces");
    for part in ["quiesces", "seed 99", "Poll(1.5)"] {
        assert!(report.contains(part), "{part}: {report}");
    }
}

#[test]
fn the_warm_up_the_probe_and_the_close_down_of_a_run_are_not_counted() {
    let tally = fuzz(1, 0);
    let counted = (
        tally.opened,
        tally.saved,
        tally.imported,
        tally.finished,
        tally.stopped,
        tally.exits,
    );
    assert_eq!(counted, (0, 0, 0, 0, 0, 0), "{tally:?}");
}

macro_rules! seeded {
    ($($name:ident: $seed:expr,)*) => {
        const SEEDS: usize = <[u64]>::len(&[$($seed),*]);

        $(
            #[test]
            fn $name() {
                reached(fuzz($seed, OPERATIONS));
            }
        )*
    };
}

seeded! {
    seed_01: 1,
    seed_02: 7,
    seed_03: 42,
    seed_04: 99,
    seed_05: 2_024,
    seed_06: 31_337,
    seed_07: 1_000_003,
    seed_08: 0xDEAD_BEEF,
    seed_09: 0x0123_4567_89AB_CDEF,
    seed_10: 777,
    seed_11: 65_537,
    seed_12: 0xC0FF_EE00,
    seed_13: 4_096,
    seed_14: 123_456_789,
    seed_15: 0xFEED_FACE,
    seed_16: 20_261_117,
}
