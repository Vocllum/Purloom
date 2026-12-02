use crate::lifecycle_support;
use crate::studio_exec_support;

use std::cell::RefCell;
use std::panic::panic_any;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use lifecycle_support::{expected_new_project, Temp};
use purloom_app::lifecycle::Choice;
use purloom_app::studio::{Jobs, Request, Studio, StudioEvent};
use purloom_app::{Applied, PyramidState};
use purloom_core::Command;
use studio_exec_support::{notices, on_disk, project_in, sources, Rig, BUSY, OPEN_CHANGED};

fn track(name: &str) -> Command {
    let name = name.to_owned();
    Command::AddTrack { name }
}

fn opened(folder: &Path) -> StudioEvent {
    let folder = folder.to_path_buf();
    StudioEvent::Opened { folder }
}

#[test]
fn an_edit_between_the_snapshot_and_its_result_keeps_the_project_dirty() {
    let temp = Temp::new("edit");
    let home = project_in(&temp, "home");
    let mut rig = Rig::open(&home);
    rig.studio.commit(track("a"));
    rig.studio.request(Request::Save);
    rig.studio.commit(track("b"));
    rig.idle();
    assert!(rig.studio.is_dirty() && !rig.studio.take_events().contains(&StudioEvent::Saved));
    assert_eq!(on_disk(&home).tracks().len(), 1);
    rig.studio.request(Request::Save);
    rig.idle();
    assert!(!rig.studio.is_dirty());
    assert_eq!(on_disk(&home).tracks().len(), 2);
    assert_eq!(rig.studio.take_events(), [StudioEvent::Saved]);
}

#[test]
fn a_second_open_behind_the_first_is_refused_and_the_next_one_works() {
    let temp = Temp::new("opens");
    let home = project_in(&temp, "home");
    let (a, b) = (project_in(&temp, "a"), project_in(&temp, "b"));
    let mut rig = Rig::open(&home);
    let first = rig.studio.request(Request::Open { folder: a.clone() });
    assert_eq!(first, Applied::default());
    assert!(rig.studio.jobs().opening);
    let second = rig.studio.request(Request::Open { folder: b.clone() });
    assert_eq!(second.message.as_deref(), Some(BUSY));
    rig.idle();
    assert_eq!(rig.studio.folder(), Some(a.as_path()));
    let events = rig.studio.take_events();
    assert_eq!(
        (notices(&events), events.last()),
        ([BUSY].to_vec(), Some(&opened(&a)))
    );
    rig.studio.request(Request::Open { folder: b.clone() });
    rig.idle();
    assert_eq!(rig.studio.folder(), Some(b.as_path()));
}

#[test]
fn an_import_that_finishes_after_the_project_was_replaced_is_dropped() {
    let temp = Temp::new("stale");
    let home = project_in(&temp, "home");
    let mut rig = Rig::open(&home);
    rig.studio.request(Request::Import {
        files: sources(&temp.join("in")),
    });
    assert_eq!(rig.studio.jobs().importing, 1);
    let fresh = temp.join("fresh");
    let folder = fresh.clone();
    rig.studio.request(Request::New { folder });
    assert_eq!(rig.studio.jobs().importing, 0);
    rig.delivered(1);
    assert_eq!(rig.studio.project(), &expected_new_project());
    assert!(!rig.studio.is_dirty() && rig.studio.history().undo_len() == 0);
    assert_eq!(rig.studio.take_events(), [opened(&fresh)]);
    assert_eq!(on_disk(&fresh), expected_new_project());
}

#[test]
fn an_open_behind_a_running_import_is_dropped_because_the_import_changed_the_document() {
    let temp = Temp::new("behind");
    let (home, other) = (project_in(&temp, "home"), project_in(&temp, "other"));
    let mut rig = Rig::open(&home);
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import { files });
    rig.studio.request(Request::Open {
        folder: other.clone(),
    });
    let jobs = rig.studio.jobs();
    assert!(jobs.opening && jobs.importing == 1 && !jobs.saving);
    rig.idle();
    let events = rig.studio.take_events();
    let finished = StudioEvent::ImportFinished {
        added: 3,
        skipped: 0,
    };
    assert_eq!(events[0], finished);
    assert_eq!((notices(&events), events.len()), (vec![OPEN_CHANGED], 2));
    assert_eq!(rig.studio.folder(), Some(home.as_path()));
    assert!(rig.studio.is_dirty() && rig.studio.jobs() == Jobs::default());
    assert_eq!(rig.studio.project().clips().len(), 3);
}

#[test]
fn an_edit_between_a_clean_open_request_and_its_result_drops_the_open_with_a_notice() {
    let temp = Temp::new("editopen");
    let (home, other) = (project_in(&temp, "home"), project_in(&temp, "other"));
    let mut rig = Rig::open(&home);
    let requested = rig.studio.request(Request::Open {
        folder: other.clone(),
    });
    assert_eq!(requested, Applied::default());
    assert!(rig.studio.commit(track("kept")).changed);
    rig.idle();
    let events = rig.studio.take_events();
    assert_eq!((notices(&events), events.len()), (vec![OPEN_CHANGED], 1));
    assert_eq!(rig.studio.folder(), Some(home.as_path()));
    assert!(rig.studio.is_dirty() && rig.studio.jobs() == Jobs::default());
    assert_eq!(rig.studio.project().tracks().len(), 1);
    rig.studio.request(Request::Open {
        folder: other.clone(),
    });
    assert!(rig.studio.question().is_some());
    rig.studio.answer(Choice::Discard);
    rig.idle();
    assert_eq!(rig.studio.folder(), Some(other.as_path()));
    assert_eq!(rig.studio.project(), &expected_new_project());
}

#[test]
fn a_worker_result_after_exit_changes_nothing() {
    let temp = Temp::new("exit");
    let home = project_in(&temp, "home");
    let mut rig = Rig::open(&home);
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import { files });
    rig.studio.request(Request::Close);
    rig.delivered(1);
    assert!(rig.studio.poll(0.0).exit && rig.studio.jobs() == Jobs::default());
    assert!(rig.studio.take_events().is_empty());
    assert_eq!(rig.studio.project(), &expected_new_project());
    assert_eq!(rig.studio.request(Request::Save), Applied::default());
}

#[test]
fn every_result_wakes_the_frontend_exactly_once() {
    let temp = Temp::new("wakes");
    let home = project_in(&temp, "home");
    let mut rig = Rig::open(&home);
    let missing = temp.join("missing.wav");
    let both = vec![missing.clone(), missing.clone()];
    let requests = [
        Request::Save,
        Request::Import {
            files: vec![missing],
        },
        Request::Open { folder: home },
        Request::Import { files: both },
    ];
    for (done, request) in requests.into_iter().enumerate() {
        rig.studio.request(request);
        rig.delivered(done + 1);
        rig.idle();
        assert_eq!(rig.count.load(Ordering::SeqCst), done + 1);
    }
}

struct Bomb;

impl Drop for Bomb {
    fn drop(&mut self) {
        if !thread::panicking() {
            panic!("the wake payload was dropped");
        }
    }
}

struct Exit(Arc<AtomicBool>);

impl Drop for Exit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

thread_local! {
    static EXIT: RefCell<Option<Exit>> = const { RefCell::new(None) };
}

fn bombed(home: &Path) -> (Rig, Arc<AtomicBool>, Arc<AtomicBool>) {
    let armed = Arc::new(AtomicBool::new(true));
    let gone = Arc::new(AtomicBool::new(false));
    let (flag, exit) = (Arc::clone(&armed), Arc::clone(&gone));
    let rig = Rig::new(|mut services| {
        let inner = Arc::clone(&services.wake);
        services.wake = Arc::new(move || {
            inner();
            if flag.swap(false, Ordering::SeqCst) {
                EXIT.set(Some(Exit(Arc::clone(&exit))));
                panic_any(Bomb);
            }
        });
        Studio::open_folder(home, services).unwrap()
    });
    (rig, armed, gone)
}

#[test]
fn a_worker_that_died_fails_the_jobs_it_never_ran_and_the_next_request_starts_a_fresh_one() {
    let stopped = "the project worker is not running";
    for second in 0..3 {
        let temp = Temp::new("dead");
        let (home, other) = (project_in(&temp, "home"), project_in(&temp, "other"));
        let (mut rig, armed, _) = bombed(&home);
        let files = sources(&temp.join("in"));
        rig.studio.request(Request::Import { files });
        let (request, text) = vec![
            (
                Request::Import {
                    files: vec![temp.join("gone.wav")],
                },
                format!("gone.wav: cannot be imported ({stopped})"),
            ),
            (Request::Save, format!("cannot save: {stopped}")),
            (
                Request::Open { folder: other },
                format!("cannot open: {stopped}"),
            ),
        ]
        .swap_remove(second);
        rig.studio.request(request);
        rig.spin(|studio| studio.jobs() == Jobs::default());
        let events = rig.studio.take_events();
        assert!(
            notices(&events).contains(&text.as_str()),
            "{second} {events:?}"
        );
        assert!(events.contains(&StudioEvent::ImportFinished {
            added: 3,
            skipped: 0
        }));
        assert_eq!(rig.studio.folder(), Some(home.as_path()));
        assert!(rig.studio.is_dirty() && !armed.load(Ordering::SeqCst));
        rig.studio.request(Request::Save);
        rig.idle();
        assert!(!rig.studio.is_dirty());
        assert_eq!(on_disk(&home).tracks().len(), 3);
    }
}

#[test]
fn a_request_that_finds_the_worker_gone_fails_the_lost_jobs_and_runs_on_a_fresh_worker() {
    let temp = Temp::new("stopped");
    let home = project_in(&temp, "home");
    let (mut rig, _, _) = bombed(&home);
    let files = vec![temp.join("missing.wav")];
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        rig.studio.request(Request::Import {
            files: files.clone(),
        });
        let events = rig.studio.take_events();
        if events
            .iter()
            .any(|event| matches!(event, StudioEvent::ImportFinished { .. }))
        {
            break;
        }
        assert!(Instant::now() < deadline, "the worker never stopped");
        thread::yield_now();
    }
    rig.studio.commit(track("a"));
    assert_eq!(rig.studio.request(Request::Save), Applied::default());
    rig.idle();
    assert!(!rig.studio.is_dirty());
    assert_eq!(on_disk(&home).tracks().len(), 1);
}

#[test]
fn a_request_that_finds_the_worker_gone_runs_on_a_fresh_worker_and_is_not_failed() {
    let temp = Temp::new("revive");
    let (mut rig, _, gone) = bombed(&project_in(&temp, "home"));
    let files = vec![temp.join("missing.wav")];
    rig.studio.request(Request::Import {
        files: files.clone(),
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    while !gone.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the worker never stopped");
        thread::yield_now();
    }
    rig.studio.request(Request::Import { files });
    assert_eq!(rig.studio.jobs().importing, 1);
    rig.idle();
    let events = rig.studio.take_events();
    let finished = events
        .iter()
        .filter(|event| matches!(event, StudioEvent::ImportFinished { .. }));
    let found = notices(&events);
    assert_eq!((finished.count(), found.len()), (2, 2));
    assert_eq!(found[0], found[1]);
}

#[test]
fn a_poll_with_a_non_finite_clock_still_lands_the_results_of_both_workers() {
    let temp = Temp::new("nonfinite");
    let (home, other) = (project_in(&temp, "home"), project_in(&temp, "other"));
    let mut seed = Rig::open(&other);
    let files = sources(&temp.join("in"));
    seed.studio.request(Request::Import { files });
    seed.idle();
    seed.studio.request(Request::Save);
    seed.idle();
    for now in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut rig = Rig::open(&home);
        rig.clock = now;
        rig.studio.request(Request::Open {
            folder: other.clone(),
        });
        rig.spin(|studio| {
            let landed = studio.folder() == Some(other.as_path());
            landed && studio.jobs() == Jobs::default() && studio.pending_waveforms() == 0
        });
        let assets = rig.studio.project().assets().keys();
        let states: Vec<_> = assets.map(|id| rig.studio.waveform_state(*id)).collect();
        assert_eq!(states.len(), 3);
        assert!(states
            .iter()
            .all(|state| matches!(state, Some(PyramidState::Ready(_)))));
    }
}
