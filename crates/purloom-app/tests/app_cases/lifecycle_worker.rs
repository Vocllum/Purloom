use crate::lifecycle_support;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use lifecycle_support::{expected_new_project, open_job as open, save_job as save, Harness, Temp};
use purloom_app::lifecycle::PROJECT_FILE;
use purloom_app::lifecycle::{create_project, project_file, run_guarded, should_mark_saved};
use purloom_app::lifecycle::{AssetNotice, Done, Generation as G, Opened, ProjectWorker};
use purloom_core::{hash_file, AssetStatus, Command, History, Project};

const WAIT: Duration = Duration::from_secs(60);

fn busy_project() -> Project {
    let mut project = Project::new();
    for name in ["drums", "bass", "lead"] {
        project.add_track(name).unwrap();
    }
    project
}

fn saved(done: Done) -> (G, u64, Result<(), String>) {
    let Done::Saved {
        generation,
        edits,
        result,
    } = done
    else {
        panic!("{done:?}")
    };
    (generation, edits, result)
}

fn opened(done: Done) -> Result<Opened, String> {
    let Done::Opened { result, .. } = done else {
        panic!("{done:?}")
    };
    result
}

#[test]
fn a_save_writes_the_snapshot_and_the_project_opens_equal() {
    let temp = Temp::new("save-open");
    let harness = Harness::new();
    let mut project = busy_project();
    let job = save(4, 3, &project, temp.path());
    project.add_track("after the snapshot").unwrap();
    harness.submit(job);
    assert_eq!(saved(harness.one()), (G(4), 3, Ok(())));
    harness.submit(open(5, temp.path()));
    let reopened = opened(harness.one()).unwrap();
    assert_eq!(reopened.project, busy_project());
    assert_eq!(
        (reopened.folder.as_path(), reopened.statuses.is_empty()),
        (temp.path(), true)
    );
}

#[test]
fn a_save_is_clean_only_when_no_edit_happened_since_its_snapshot() {
    let table = [
        (5, 5, true, true),
        (6, 5, true, false),
        (4, 5, true, false),
        (5, 5, false, false),
        (6, 5, false, false),
    ];
    for (now, edits, ok, expected) in table {
        assert_eq!(
            should_mark_saved(now, edits, ok),
            expected,
            "{now} {edits} {ok}"
        );
    }
    assert!(should_mark_saved(u64::MAX, u64::MAX, true) && !should_mark_saved(u64::MAX, 0, true));

    let temp = Temp::new("owner");
    let harness = Harness::new();
    let (mut project, mut history, mut counter) = (Project::new(), History::new(), 0);
    for edit_during_the_save in [false, true] {
        let command = Command::AddTrack {
            name: "t".to_owned(),
        };
        history.do_(&mut project, command.clone()).unwrap();
        counter += 1;
        harness.submit(save(1, counter, &project, temp.path()));
        if edit_during_the_save {
            history.do_(&mut project, command).unwrap();
            counter += 1;
        }
        let (_, edits, result) = saved(harness.one());
        if should_mark_saved(counter, edits, result.is_ok()) {
            history.mark_saved();
        }
        assert!(result.is_ok());
        assert_eq!(history.is_dirty(), edit_during_the_save);
    }
}

#[test]
fn a_failed_save_says_why_leaves_the_project_dirty_and_never_replaces_a_newer_file() {
    let temp = Temp::new("failed-save");
    let harness = Harness::new();
    let project = busy_project();
    harness.submit(save(1, 3, &project, &temp.join("gone")));
    let (_, edits, result) = saved(harness.one());
    let text = result.unwrap_err();
    assert!(
        text.starts_with("cannot save \"gone\": the project folder is missing"),
        "{text}"
    );
    assert!(!should_mark_saved(3, edits, false));

    let future = br#"{"format":"purloom-project","version":2,"min_reader":2}"#;
    fs::write(project_file(temp.path()), future).unwrap();
    harness.submit(save(2, 0, &project, temp.path()));
    let name = temp
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let newer = "the project file has newer format version 2; saving would discard data";
    assert_eq!(
        saved(harness.one()).2.unwrap_err(),
        format!("cannot save \"{name}\": {newer}")
    );
    assert_eq!(fs::read(project_file(temp.path())).unwrap(), future);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn a_save_to_an_empty_path_is_refused_instead_of_writing_into_the_current_folder() {
    let harness = Harness::new();
    harness.submit(save(1, 0, &busy_project(), Path::new("")));
    let result = saved(harness.one()).2;
    let leaked = Path::new(PROJECT_FILE).exists();
    if leaked {
        fs::remove_file(PROJECT_FILE).unwrap();
    }
    assert!(
        !leaked,
        "a project file was written into the current folder"
    );
    let text = "cannot save \"\": the project folder is missing";
    assert_eq!(result, Err(text.to_owned()));
}

#[cfg(unix)]
#[test]
fn a_fifo_named_like_the_project_file_is_refused_and_a_link_to_a_file_is_followed() {
    let temp = Temp::new("special");
    let (piped, real, linked) = (temp.join("piped"), temp.join("real"), temp.join("linked"));
    create_project(&real).unwrap();
    fs::create_dir(&piped).unwrap();
    fs::create_dir(&linked).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(project_file(&piped))
        .status();
    assert!(made.unwrap().success());
    std::os::unix::fs::symlink(project_file(&real), project_file(&linked)).unwrap();
    let harness = Harness::new();
    harness.submit(open(1, &piped));
    let refusal = "project.purloom: not a file";
    assert_eq!(opened(harness.one()).unwrap_err(), refusal);
    harness.submit(save(2, 0, &Project::new(), &piped));
    assert_eq!(saved(harness.one()).2.unwrap_err(), refusal);
    harness.submit(open(3, &linked));
    assert!(opened(harness.one()).is_ok());
    harness.submit(save(4, 0, &busy_project(), &linked));
    assert_eq!(saved(harness.one()).2, Ok(()));
}

#[test]
fn opening_a_good_a_corrupt_and_a_missing_project_and_listing_the_assets_that_are_not_ok() {
    let temp = Temp::new("open");
    let harness = Harness::new();
    let good = temp.join("good");
    create_project(&good).unwrap();
    harness.submit(open(1, &good));
    let first = opened(harness.one()).unwrap();
    assert_eq!(
        (first.project, first.folder, first.statuses),
        (expected_new_project(), good, Vec::new())
    );

    let broken = temp.join("broken");
    fs::create_dir(&broken).unwrap();
    fs::write(project_file(&broken), "{ not json").unwrap();
    harness.submit(open(2, &broken));
    let text = opened(harness.one()).unwrap_err();
    assert!(text.starts_with("cannot open \"broken\": the project file is not valid JSON ("));
    harness.submit(open(3, &temp.join("absent")));
    let missing = "cannot open \"absent\": the project file is missing";
    assert_eq!(opened(harness.one()).unwrap_err(), missing);

    let media = temp.join("media");
    fs::create_dir_all(&media).unwrap();
    fs::write(media.join("fine.wav"), b"fine").unwrap();
    fs::write(media.join("changed.wav"), b"changed").unwrap();
    let mut project = Project::new();
    let fine = hash_file(&media.join("fine.wav")).unwrap();
    project
        .add_asset("media/fine.wav", fine, 1, 48_000, 10)
        .unwrap();
    let gone = project
        .add_asset("media/gone.wav", "0".repeat(64), 1, 48_000, 10)
        .unwrap();
    let changed = project
        .add_asset("media/changed.wav", "1".repeat(64), 1, 48_000, 10)
        .unwrap();
    project.save_atomic(project_file(temp.path())).unwrap();
    harness.submit(open(4, temp.path()));
    let listed = opened(harness.one()).unwrap();
    assert_eq!(listed.project, project);
    let notices = [
        (gone, AssetStatus::Missing),
        (changed, AssetStatus::HashMismatch),
    ];
    let expected: Vec<AssetNotice> = notices
        .map(|(id, status)| AssetNotice { id, status })
        .into();
    assert_eq!(listed.statuses, expected);
}

#[test]
fn results_come_in_order_with_their_generation_and_one_wake_each_after_the_send() {
    let temp = Temp::new("order");
    let (saves, project_folder) = (temp.join("saves"), temp.join("p"));
    fs::create_dir(&saves).unwrap();
    create_project(&project_folder).unwrap();
    let harness = Harness::new();
    let project = busy_project();
    for generation in 0..40 {
        let job = match generation % 3 {
            0 => save(generation, generation, &project, &saves),
            _ => open(generation, &project_folder),
        };
        harness.submit(job);
    }
    let mut tags = Vec::new();
    for wakes in 1..=40 {
        harness.woke.recv_timeout(WAIT).expect("the worker stalled");
        tags.extend(harness.worker.poll().iter().map(Done::generation));
        assert!(tags.len() >= wakes, "wake {wakes} came before its result");
    }
    assert_eq!(tags, (0..40).map(G).collect::<Vec<_>>());
    let Harness { worker, woke } = harness;
    drop(worker);
    assert!(woke.try_recv().is_err(), "a result woke the owner twice");
    assert_eq!((G(7).next(), G(u64::MAX).next()), (G(8), G(u64::MAX)));
    assert!(G(7) < G(7).next());
}

#[test]
fn a_result_can_be_polled_while_its_wake_is_still_running() {
    let temp = Temp::new("wake-order");
    let (entered, entered_receiver) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel::<()>();
    let release_receiver = Mutex::new(release_receiver);
    let worker = ProjectWorker::start(Arc::new(move || {
        let _ = entered.send(());
        let _ = release_receiver.lock().unwrap().recv_timeout(WAIT);
    }))
    .unwrap();
    worker.submit(open(1, temp.path())).unwrap();
    entered_receiver.recv_timeout(WAIT).unwrap();
    let tags: Vec<G> = worker.poll().iter().map(Done::generation).collect();
    drop(release);
    assert_eq!(tags, [G(1)]);
}

#[test]
fn shutdown_joins_the_named_thread_and_runs_the_queued_jobs() {
    let temp = Temp::new("shutdown");
    let (started, started_receiver) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel::<()>();
    let release_receiver = Mutex::new(release_receiver);
    let worker = ProjectWorker::start(Arc::new(move || {
        let _ = started.send(thread::current().name().map(str::to_owned));
        let _ = release_receiver.lock().unwrap().recv_timeout(WAIT);
    }))
    .unwrap();
    let project = busy_project();
    let (first, second) = (temp.join("first"), temp.join("second"));
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    worker.submit(save(1, 0, &project, &first)).unwrap();
    worker.submit(save(2, 0, &project, &second)).unwrap();
    let name = started_receiver.recv_timeout(WAIT).unwrap();
    let during = (
        project_file(&first).is_file(),
        project_file(&second).exists(),
    );
    let dropper = thread::spawn(move || drop(worker));
    drop(release);
    dropper.join().unwrap();
    assert_eq!(name.as_deref(), Some("purloom-project"));
    assert_eq!(during, (true, false));
    assert!(project_file(&second).is_file());
}

#[test]
fn panics_become_error_texts_and_a_panicking_wake_does_not_kill_the_worker() {
    assert_eq!(run_guarded(|| Ok::<_, String>(5)), Ok(5));
    assert_eq!(
        run_guarded(|| Err::<u8, _>("plain".to_owned())),
        Err("plain".to_owned())
    );
    let text = |panic: fn() -> u8| run_guarded(move || Ok(panic())).unwrap_err();
    assert_eq!(text(|| panic!("boom")), "internal error: boom");
    assert_eq!(text(|| panic!("{} apples", 7)), "internal error: 7 apples");
    assert_eq!(text(|| std::panic::panic_any(7_u8)), "internal error");
    assert_eq!(
        text(|| panic!("two\nlines")),
        "internal error: two\u{FFFD}lines"
    );
    assert_eq!(
        text(|| panic!("{}", "x".repeat(1_000))).chars().count(),
        200
    );

    let temp = Temp::new("wake-panic");
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let (sender, signals) = mpsc::channel();
    let worker = ProjectWorker::start(Arc::new(move || {
        let first = counter.fetch_add(1, Ordering::SeqCst) == 0;
        let _ = sender.send(());
        assert!(!first, "the first wake explodes");
    }))
    .unwrap();
    worker.submit(open(1, temp.path())).unwrap();
    worker.submit(open(2, temp.path())).unwrap();
    for _ in 0..2 {
        signals.recv_timeout(WAIT).expect("the worker died");
    }
    let tags: Vec<G> = worker.poll().iter().map(Done::generation).collect();
    assert_eq!((tags, calls.load(Ordering::SeqCst)), (vec![G(1), G(2)], 2));
}
