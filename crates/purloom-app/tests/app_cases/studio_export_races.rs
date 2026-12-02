use crate::export_job_common;
use crate::lifecycle_support;
use crate::studio_export_support;

use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::lifecycle::{Choice, Intent, MEDIA_DIR};
use purloom_app::studio::{Question, Request, StudioEvent};
use purloom_app::{AppAction as A, Applied};

use studio_export_support::{bytes_of, ends, Rig, BUSY, RUNNING};

fn replacement_events(rig: &Rig, events: &[StudioEvent], folder: &Path, output: &Path) {
    let opened = StudioEvent::Opened {
        folder: folder.to_path_buf(),
    };
    assert_eq!(events, [StudioEvent::ExportCancelled, opened]);
    assert!(!output.exists() && rig.stray().is_empty());
    assert!(rig.studio.export_progress().is_none() && rig.studio.jobs().export.is_none());
    assert!(rig.studio.can(A::ExportAudio));
    assert_eq!(rig.studio.folder(), Some(folder));
}

#[test]
fn a_new_project_cancels_a_running_export_instead_of_waiting_for_its_end() {
    let mut rig = Rig::heavy("new-free");
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    let folder = rig.temp.join("fresh");
    let request = Request::New {
        folder: folder.clone(),
    };
    assert_eq!(rig.studio.request(request), Applied::default());
    let events = rig.studio.take_events();
    replacement_events(&rig, &events, &folder, &output);
    assert!(rig
        .studio
        .start_export(rig.request("again.wav"))
        .message
        .is_none());
    let events = rig.settle();
    let [StudioEvent::ExportFailed(lines)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(
        lines[0].starts_with("there is nothing to export"),
        "{lines:?}"
    );
}

#[test]
fn an_open_that_succeeds_cancels_a_running_export_instead_of_waiting_for_its_end() {
    let mut rig = Rig::heavy("open-free");
    let other = rig.another_project("other");
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    let request = Request::Open {
        folder: other.clone(),
    };
    assert_eq!(rig.studio.request(request), Applied::default());
    let target = other.clone();
    let events = rig.until(|studio| studio.folder() == Some(target.as_path()));
    replacement_events(&rig, &events, &other, &output);
}

#[test]
fn a_replacement_of_a_cancelled_export_reports_the_cancel_exactly_once_and_first() {
    for open in [false, true] {
        let mut rig = Rig::new("cancelled", Some(1));
        let other = rig.another_project("other");
        let output = rig.start("mix.wav");
        rig.probe.reach(1);
        rig.studio.cancel_export();
        rig.probe.release();
        let folder = if open { other } else { rig.temp.join("fresh") };
        let request = if open {
            Request::Open {
                folder: folder.clone(),
            }
        } else {
            Request::New {
                folder: folder.clone(),
            }
        };
        assert_eq!(rig.studio.request(request), Applied::default());
        let target = folder.clone();
        let events = rig.until(|studio| studio.folder() == Some(target.as_path()));
        let opened = StudioEvent::Opened { folder };
        assert_eq!(
            events,
            [StudioEvent::ExportCancelled, opened],
            "open {open}"
        );
        assert!(!output.exists() && rig.stray().is_empty());
        assert!(rig.studio.export_progress().is_none());
    }
}

#[test]
fn a_failed_open_or_new_leaves_a_running_export_alone() {
    let mut rig = Rig::new("failed-open", Some(1));
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    let folder = rig.temp.join("missing");
    let request = Request::Open {
        folder: folder.clone(),
    };
    assert_eq!(rig.studio.request(request), Applied::default());
    let events = rig.until(|studio| !studio.jobs().opening);
    assert!(ends(&events).is_empty() && !events.is_empty(), "{events:?}");
    assert!(rig.studio.export_progress().is_some());
    let taken = Request::New {
        folder: rig.folder.clone(),
    };
    assert!(rig.studio.request(taken).message.is_some());
    assert!(ends(&rig.studio.take_events()).is_empty());
    assert!(rig.studio.export_progress().is_some());
    assert_eq!(rig.studio.folder(), Some(rig.folder.as_path()));
    rig.probe.release();
    let events = rig.settle();
    assert!(matches!(
        events.as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert!(output.is_file() && rig.stray().is_empty());
}

#[test]
fn a_close_with_unsaved_changes_asks_first_and_the_export_runs_until_the_answer_is_applied() {
    let mut rig = Rig::new("close", Some(1));
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    rig.edit("late");
    assert_eq!(rig.studio.request(Request::Close), Applied::default());
    let question = Question::SaveChanges {
        then: Intent::Close,
    };
    assert_eq!(rig.studio.question(), Some(question));
    assert!(rig.studio.jobs().asking && rig.studio.jobs().export.is_some());
    assert!(rig.studio.take_events().is_empty() && !rig.studio.poll(1.0).exit);
    let refused = rig.studio.start_export(rig.request("other.wav"));
    assert_eq!(refused.message.as_deref(), Some(RUNNING));
    rig.studio.answer(Choice::Cancel);
    assert!(rig.studio.question().is_none() && rig.studio.export_progress().is_some());
    assert!(rig.studio.take_events().is_empty());
    rig.probe.release();
    let events = rig.settle();
    assert!(matches!(
        events.as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert!(output.is_file() && rig.studio.is_open() && rig.studio.is_dirty());
}

#[test]
fn a_discard_exits_through_the_poll_after_the_running_export_was_cancelled() {
    let mut rig = Rig::new("discard", Some(1));
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    rig.edit("late");
    rig.studio.request(Request::Close);
    rig.studio.cancel_export();
    rig.probe.release();
    assert!(rig.studio.export_progress().is_some());
    assert_eq!(rig.studio.answer(Choice::Discard), Applied::default());
    assert!(rig.studio.export_progress().is_none() && rig.stray().is_empty());
    assert_eq!(rig.studio.take_events(), [StudioEvent::ExportCancelled]);
    let polled = rig.studio.poll(1.0);
    assert!(polled.exit && !polled.wants_frame && !rig.studio.is_open());
    assert!(rig.studio.take_events().is_empty() && !output.exists());
    let late = rig.studio.start_export(rig.request("late.wav"));
    assert_eq!(late.message.as_deref(), Some("no project is open"));
}

#[test]
fn a_close_cancels_a_running_export_instead_of_waiting_for_its_end() {
    let mut rig = Rig::heavy("close-free");
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    assert_eq!(rig.studio.request(Request::Close), Applied::default());
    assert_eq!(rig.studio.take_events(), [StudioEvent::ExportCancelled]);
    assert!(rig.studio.export_progress().is_none() && rig.stray().is_empty());
    assert!(!output.exists());
    let polled = rig.studio.poll(1.0);
    assert!(polled.exit && !polled.wants_frame && rig.studio.take_events().is_empty());
}

#[test]
fn an_export_is_refused_while_the_document_is_about_to_be_replaced_or_closed() {
    let mut rig = Rig::new("leaving", None);
    let other = rig.another_project("other");
    let refused = |rig: &mut Rig| {
        let applied = rig.studio.start_export(rig.request("mix.wav"));
        assert_eq!(applied.message.as_deref(), Some(BUSY));
        assert!(!applied.changed && rig.studio.export_progress().is_none());
        assert!(rig.studio.can(A::ExportAudio));
    };
    rig.edit("unsaved");
    let open = Request::Open {
        folder: other.clone(),
    };
    rig.studio.request(open);
    assert!(rig.studio.question().is_some());
    refused(&mut rig);
    rig.studio.answer(Choice::Save);
    assert!(rig.studio.jobs().saving && rig.studio.question().is_none());
    refused(&mut rig);
    rig.until(|studio| !studio.jobs().saving);
    assert!(rig.studio.jobs().opening);
    refused(&mut rig);
    rig.until(|studio| studio.folder() == Some(other.as_path()));
    assert!(rig
        .studio
        .start_export(rig.request("mix.wav"))
        .message
        .is_none());
    assert!(ends(&rig.settle()).len() == 1 && rig.stray().is_empty());
}

fn lose_the_audio(rig: &Rig) {
    for entry in fs::read_dir(rig.folder.join(MEDIA_DIR)).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
}

fn rings_of_a_full_run(name: &str, prepare: fn(&Rig)) -> usize {
    let mut counted = Rig::new(name, None);
    prepare(&counted);
    counted.start("mix.wav");
    counted.settle();
    counted.probe.wakes()
}

#[test]
fn an_end_published_before_the_replacement_is_reported_as_it_happened() {
    let rings = rings_of_a_full_run("count", |_| {});
    let mut rig = Rig::new("published", Some(rings));
    let (expected, _) = rig.library(&rig.request("mix.wav"));
    let output = rig.start("mix.wav");
    rig.probe.reach(rings);
    assert!(rig.studio.wants_frame() && rig.studio.export_progress().is_some());
    rig.probe.release();
    let folder = rig.temp.join("fresh");
    let request = Request::New {
        folder: folder.clone(),
    };
    assert_eq!(rig.studio.request(request), Applied::default());
    let events = rig.studio.take_events();
    let [StudioEvent::ExportFinished(summary), StudioEvent::Opened { folder: opened }] =
        events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!((&summary.path, opened), (&output, &folder));
    assert!(bytes_of(&output).unwrap() == expected);
    assert!(rig.studio.export_progress().is_none() && rig.stray().is_empty());
}

#[test]
fn a_cancel_that_loses_to_the_commit_still_ends_as_finished() {
    let rings = rings_of_a_full_run("count-late", |_| {});
    let mut rig = Rig::new("late-cancel", Some(rings));
    let (expected, _) = rig.library(&rig.request("mix.wav"));
    let output = rig.start("mix.wav");
    rig.probe.reach(rings);
    rig.studio.cancel_export();
    rig.probe.release();
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.path, output);
    assert!(bytes_of(&output).unwrap() == expected);
    assert!(rig.stray().is_empty() && rig.studio.export_progress().is_none());
}

#[test]
fn a_failed_end_published_before_the_replacement_is_reported_as_it_happened() {
    let rings = rings_of_a_full_run("count-failed", lose_the_audio);
    assert!(rings >= 1);
    let mut rig = Rig::new("published-failed", Some(rings));
    lose_the_audio(&rig);
    rig.start("mix.wav");
    rig.probe.reach(rings);
    rig.probe.release();
    let folder = rig.temp.join("fresh");
    let request = Request::New {
        folder: folder.clone(),
    };
    assert_eq!(rig.studio.request(request), Applied::default());
    let events = rig.studio.take_events();
    let [StudioEvent::ExportFailed(lines), StudioEvent::Opened { folder: opened }] =
        events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert!(
        lines[0].starts_with("there is nothing to export"),
        "{lines:?}"
    );
    assert_eq!(opened, &folder);
    assert!(rig.studio.export_progress().is_none() && rig.stray().is_empty());
}

#[test]
fn the_answer_save_leaves_a_running_export_alone_until_the_close_after_the_save() {
    let mut rig = Rig::new("answer-save", Some(1));
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    rig.edit("late");
    assert_eq!(rig.studio.request(Request::Close), Applied::default());
    rig.studio.cancel_export();
    rig.probe.release();
    assert_eq!(rig.studio.answer(Choice::Save), Applied::default());
    assert!(rig.studio.jobs().saving && rig.studio.export_progress().is_some());
    assert!(rig.studio.take_events().is_empty());
    let events = rig.until(|studio| !studio.is_open());
    let saved = events.iter().filter(|event| **event == StudioEvent::Saved);
    assert_eq!(saved.count(), 1, "{events:?}");
    assert_eq!(ends(&events), [&StudioEvent::ExportCancelled]);
    assert!(rig.studio.export_progress().is_none() && rig.stray().is_empty());
    assert!(!output.exists() && rig.studio.poll(1.0).exit);
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

const SEEDS: [u64; 8] = [1, 2, 3, 8, 13, 21, 34, 55];

fn tally(events: &[StudioEvent], kinds: &mut [usize; 3], finished: &mut Vec<PathBuf>) {
    for end in ends(events) {
        match end {
            StudioEvent::ExportFinished(summary) => {
                kinds[0] += 1;
                finished.push(summary.path.clone());
            }
            StudioEvent::ExportCancelled => kinds[1] += 1,
            StudioEvent::ExportFailed(_) => kinds[2] += 1,
            other => panic!("{other:?}"),
        }
    }
}

fn stream(seed: u64) -> [usize; 3] {
    let mut dice = SplitMix64(seed);
    let mut rig = Rig::quick("stream");
    let other = rig.another_project("other");
    let (mut started, mut kinds) = (0_usize, [0_usize; 3]);
    let mut finished = Vec::new();
    for step in 0..48_u32 {
        let running = rig.studio.export_progress().is_some();
        let jobs = rig.studio.jobs();
        let blocked = rig.studio.question().is_some() || jobs.opening;
        let mut events = Vec::new();
        match dice.below(20) {
            0..=7 => {
                let applied = rig
                    .studio
                    .start_export(rig.request(&format!("mix{step}.wav")));
                match applied.message.as_deref() {
                    None => {
                        assert!(!running && !blocked, "step {step}");
                        started += 1;
                    }
                    Some(RUNNING) => assert!(running, "step {step}"),
                    Some(BUSY) => assert!(!running && (blocked || jobs.saving), "step {step}"),
                    Some(text) => panic!("step {step}: {text}"),
                }
            }
            8..=10 => rig.studio.cancel_export(),
            11 | 12 => rig.edit(&format!("track {step}")),
            13 | 14 => {
                rig.studio.request(Request::Save);
            }
            15 | 16 => {
                let folder = if dice.below(2) == 0 {
                    other.clone()
                } else {
                    rig.folder.clone()
                };
                let fresh = rig.temp.join(format!("fresh{step}"));
                let request = match dice.below(2) {
                    0 => Request::Open { folder },
                    _ => Request::New { folder: fresh },
                };
                rig.studio.request(request);
                if dice.below(2) == 0 {
                    events.extend(rig.until(|studio| !studio.jobs().opening));
                }
            }
            17 => events.extend(rig.until(|studio| studio.export_progress().is_none())),
            18 if dice.below(4) == 0 => {
                rig.studio.request(Request::Close);
            }
            19 => events.extend(rig.until(|studio| !studio.wants_frame())),
            _ => {}
        }
        let choice = [Choice::Discard, Choice::Cancel, Choice::Save][dice.below(3) as usize];
        if rig.studio.question().is_some() {
            rig.studio.answer(choice);
        }
        events.extend(rig.until(|_| true));
        tally(&events, &mut kinds, &mut finished);
        let live = usize::from(rig.studio.export_progress().is_some());
        assert_eq!(
            started,
            kinds.iter().sum::<usize>() + live,
            "seed {seed} step {step}"
        );
        if !rig.studio.is_open() {
            break;
        }
    }
    if rig.studio.question().is_some() {
        rig.studio.answer(Choice::Cancel);
    }
    tally(&rig.settle(), &mut kinds, &mut finished);
    assert!(
        started > 0 && started == kinds.iter().sum::<usize>(),
        "seed {seed}"
    );
    assert!(finished.iter().all(|path| path.is_file()), "seed {seed}");
    assert!(rig.stray().is_empty() && rig.studio.dropped_events() == 0);
    let Rig { studio, probe, .. } = rig;
    drop(studio);
    assert_eq!(probe.holders(), 1, "seed {seed}");
    kinds
}

#[test]
fn a_seeded_stream_of_exports_cancels_edits_saves_and_replaces_keeps_every_rule() {
    let mut totals = [0_usize; 3];
    for seed in SEEDS {
        let kinds = stream(seed);
        totals
            .iter_mut()
            .zip(kinds)
            .for_each(|(sum, count)| *sum += count);
    }
    assert!(totals.iter().all(|sum| *sum > 0), "{totals:?}");
}
