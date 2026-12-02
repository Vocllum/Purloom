use crate::studio_support;

use purloom_app::lifecycle::Choice::{Cancel, Discard, Save};
use purloom_app::lifecycle::{AssetNotice, Generation as G, ImportOutcome, Intent};
use purloom_app::studio::{Act, Input, Lifecycle, Question};
use purloom_core::{AssetId, AssetStatus};
use std::path::PathBuf;
use studio_support::*;

#[test]
fn save_without_a_project_gives_a_fixed_notice() {
    let mut l = Lifecycle::new();
    assert_eq!(l.step(save()), [notice(NO_PROJECT)]);
    assert!(!l.busy());
}

#[test]
fn save_submits_the_generation_and_the_counter_then_marks_saved() {
    let mut l = Lifecycle::with_project();
    l.step(edited());
    l.step(edited());
    assert_eq!(l.step(save()), [submit_save(0, 2, None)]);
    assert!(l.busy());
    assert_eq!(l.step(saved(0, 2, true)), [Act::MarkSaved]);
    assert!(!l.busy());
}

#[test]
fn a_second_save_is_refused_and_never_queued() {
    let mut l = Lifecycle::with_project();
    l.step(save());
    assert_eq!(l.step(save()), [notice(SAVE_RUNNING)]);
    assert_eq!(l.step(saved(0, 0, true)), [Act::MarkSaved]);
    assert!(!l.busy());
    assert_eq!(l.step(save()), [submit_save(0, 0, None)]);
}

#[test]
fn edits_after_the_snapshot_keep_the_project_dirty() {
    for later in 1..=3 {
        let mut l = Lifecycle::with_project();
        l.step(edited());
        l.step(save());
        (0..later).for_each(|_| drop(l.step(edited())));
        assert_eq!(l.step(saved(0, 1, true)), nothing());
        assert!(!l.busy());
        assert_eq!(l.step(save()), [submit_save(0, 1 + later, None)]);
    }
}

#[test]
fn a_failed_save_gives_its_text_and_marks_nothing() {
    let mut l = Lifecycle::with_project();
    l.step(save());
    assert_eq!(l.step(saved(0, 0, false)), [notice(SAVE_FAILED)]);
    assert!(!l.busy());
}

#[test]
fn save_results_nobody_asked_for_are_ignored() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(saved(0, 0, true)), nothing());
    l.step(edited());
    l.step(save());
    let wide = 1 << 32;
    let strays = [(1, 1), (0, 0), (0, 2), (5, 1), (u64::MAX, 1), (wide, 1)];
    for (generation, edits) in strays.into_iter().chain([(0, u64::MAX), (0, wide + 1)]) {
        assert_eq!(l.step(saved(generation, edits, true)), nothing());
        assert!(l.busy());
    }
    assert_eq!(l.step(saved(0, 1, true)), [Act::MarkSaved]);
    assert_eq!(l.step(saved(0, 1, true)), nothing());
}

#[test]
fn every_edit_counts_and_returns_nothing() {
    let mut l = Lifecycle::with_project();
    for count in 1..=5 {
        assert_eq!(l.step(edited()), nothing());
        assert_eq!(l.edits(), count);
    }
    assert!(!l.busy() && l.question().is_none());
}

#[test]
fn the_acts_compare_the_payloads_they_carry() {
    let mut with_track = project_in("p");
    with_track.project.add_track("t").unwrap();
    let mut with_status = project_in("p");
    with_status.statuses.push(AssetNotice {
        id: AssetId(1),
        status: AssetStatus::Missing,
    });
    let mut other_id = project_in("p");
    other_id.statuses[0].id = AssetId(2);
    let mut other_status = project_in("p");
    other_status.statuses[0].status = AssetStatus::HashMismatch;
    assert_eq!(project_in("p"), project_in("p"));
    for other in [project_in("q"), with_track, with_status] {
        assert_ne!(project_in("p"), other);
    }
    assert_ne!(project_in("p"), other_id);
    assert_ne!(project_in("p"), other_status);
    let outcome = |name: &str, text: &str| ImportOutcome {
        source: PathBuf::from(name),
        result: Err(text.to_owned()),
    };
    assert_eq!(outcome("a", "x"), outcome("a", "x"));
    assert_ne!(outcome("a", "x"), outcome("b", "x"));
    assert_ne!(outcome("a", "x"), outcome("a", "y"));
    assert_eq!(wav_outcome("a", "x"), wav_outcome("a", "x"));
    assert_ne!(wav_outcome("a", "x"), wav_outcome("a", "y"));
    assert_ne!(wav_outcome("a", "x"), outcome("a", "x"));
    assert_eq!(commit_import("f", 2), commit_import("f", 2));
    assert_ne!(commit_import("f", 2), commit_import("f", 3));
    assert_ne!(commit_import("f", 2), commit_import("g", 2));
}

const INTENTS: [Intent; 3] = [Intent::New, Intent::Open, Intent::Close];

fn request_of(intent: Intent, dirty: bool) -> Input {
    match intent {
        Intent::New => new_in("new", dirty),
        Intent::Open => open_in("old", dirty),
        Intent::Close => close(dirty),
    }
}

fn started(intent: Intent) -> Act {
    match intent {
        Intent::New => create("new"),
        Intent::Open => submit_open(1, "old"),
        Intent::Close => Act::Exit,
    }
}

fn dirty_asking(intent: Intent) -> Lifecycle {
    let mut l = Lifecycle::with_project();
    l.step(edited());
    l.step(edited());
    assert_eq!(l.step(request_of(intent, true)), [ask(intent)]);
    l
}

#[test]
fn an_intent_runs_at_once_without_a_project_and_on_a_clean_project() {
    for intent in INTENTS {
        let mut none = Lifecycle::new();
        assert_eq!(none.step(request_of(intent, true)), [started(intent)]);
        assert!(none.question().is_none());
        let mut clean = Lifecycle::with_project();
        assert_eq!(clean.step(request_of(intent, false)), [started(intent)]);
        assert!(clean.question().is_none());
    }
}

#[test]
fn a_dirty_project_asks_before_every_intent() {
    for intent in INTENTS {
        let l = dirty_asking(intent);
        assert_eq!(l.question(), Some(Question::SaveChanges { then: intent }));
        assert!(l.busy() && l.is_open());
    }
}

#[test]
fn discard_runs_the_intent() {
    for intent in INTENTS {
        let mut l = dirty_asking(intent);
        assert_eq!(l.step(answer(Discard)), [started(intent)]);
        assert!(l.question().is_none());
    }
}

#[test]
fn cancel_drops_the_request_and_returns_to_idle() {
    for intent in INTENTS {
        let mut l = dirty_asking(intent);
        assert_eq!(l.step(answer(Cancel)), nothing());
        assert!(!l.busy() && l.question().is_none() && l.is_open());
        assert_eq!(l.step(answer(Discard)), nothing());
        assert_eq!(l.step(save()), [submit_save(0, 2, None)]);
    }
}

#[test]
fn save_runs_the_intent_after_the_result() {
    for intent in INTENTS {
        let mut l = dirty_asking(intent);
        assert_eq!(l.step(answer(Save)), [submit_save(0, 2, Some(intent))]);
        assert!(l.busy() && l.question().is_none());
        assert_eq!(l.step(saved(0, 2, true)), [Act::MarkSaved, started(intent)]);
    }
}

#[test]
fn a_failed_save_never_continues_the_request() {
    for intent in INTENTS {
        let mut l = dirty_asking(intent);
        l.step(answer(Save));
        assert_eq!(l.step(saved(0, 2, false)), [notice(SAVE_FAILED)]);
        assert!(!l.busy() && l.question().is_none() && l.is_open());
        assert_eq!(l.step(request_of(intent, true)), [ask(intent)]);
    }
}

#[test]
fn an_edit_during_the_save_keeps_the_project_and_drops_the_request() {
    for intent in INTENTS {
        let mut l = dirty_asking(intent);
        l.step(answer(Save));
        l.step(edited());
        assert_eq!(l.step(saved(0, 2, true)), [notice(CHANGED)]);
        assert!(!l.busy() && l.is_open());
        assert_eq!(l.step(request_of(intent, true)), [ask(intent)]);
    }
}

#[test]
fn answers_without_a_question_do_nothing() {
    for choice in [Save, Discard, Cancel] {
        for mut l in [Lifecycle::new(), Lifecycle::with_project()] {
            assert_eq!(l.step(answer(choice)), nothing());
            assert!(!l.busy() && l.question().is_none());
        }
    }
}

#[test]
fn an_answer_while_the_save_runs_changes_nothing() {
    for choice in [Save, Discard, Cancel] {
        let mut l = dirty_asking(Intent::Close);
        l.step(answer(Save));
        assert_eq!(l.step(answer(choice)), nothing());
        assert_eq!(l.step(saved(0, 2, true)), [Act::MarkSaved, Act::Exit]);
    }
}

#[test]
fn a_stray_save_result_does_not_end_a_guarded_save() {
    let mut l = dirty_asking(Intent::Close);
    l.step(answer(Save));
    assert_eq!(l.step(saved(7, 2, true)), nothing());
    assert!(l.busy());
    assert_eq!(l.step(saved(0, 2, true)), [Act::MarkSaved, Act::Exit]);
}

#[test]
fn every_request_is_refused_while_a_question_is_open() {
    for asked in INTENTS {
        for other in INTENTS {
            let mut l = dirty_asking(asked);
            assert_eq!(l.step(request_of(other, true)), [notice(BUSY)]);
            assert_eq!(l.question(), Some(Question::SaveChanges { then: asked }));
        }
        let mut l = dirty_asking(asked);
        assert_eq!(l.step(save()), [notice(BUSY)]);
    }
}

#[test]
fn new_open_and_close_wait_for_a_running_save() {
    for intent in INTENTS {
        let mut l = Lifecycle::with_project();
        l.step(edited());
        l.step(save());
        assert_eq!(l.step(request_of(intent, true)), [notice(BUSY)]);
        assert_eq!(l.step(saved(0, 1, true)), [Act::MarkSaved]);
        assert_eq!(l.step(request_of(intent, false)), [started(intent)]);
    }
}

#[test]
fn nothing_starts_while_a_project_is_being_opened_or_created() {
    for first in [Intent::New, Intent::Open] {
        for other in INTENTS {
            let mut l = Lifecycle::with_project();
            l.step(request_of(first, false));
            assert_eq!(l.step(request_of(other, false)), [notice(BUSY)]);
            assert!(l.busy());
        }
    }
}

#[test]
fn a_created_project_replaces_the_document_and_restarts_the_counters() {
    let mut l = Lifecycle::with_project();
    l.step(edited());
    assert_eq!(l.step(new_in("new", false)), [create("new")]);
    assert_eq!((l.generation(), l.edits()), (G(0), 1));
    assert_eq!(l.step(created(true)), [replace_created("new")]);
    assert_eq!((l.generation(), l.edits(), l.busy()), (G(1), 0, false));
}

#[test]
fn a_failed_creation_leaves_the_open_project_alone() {
    let mut l = Lifecycle::with_project();
    (0..3).for_each(|_| drop(l.step(edited())));
    l.step(new_in("new", false));
    assert_eq!(l.step(created(false)), [notice(CREATE_FAILED)]);
    assert_eq!((l.generation(), l.edits(), l.busy()), (G(0), 3, false));
    assert_eq!(l.step(new_in("new", false)), [create("new")]);
}

#[test]
fn the_first_project_can_be_created_or_opened() {
    let mut l = Lifecycle::new();
    assert!(!l.is_open());
    l.step(new_in("new", false));
    assert_eq!(l.step(created(true)), [replace_created("new")]);
    assert!(l.is_open() && l.generation() == G(1));
    let mut l = Lifecycle::new();
    l.step(open_in("old", false));
    assert_eq!(l.step(opened(1, "old", true)), [replace_opened("old")]);
    assert!(l.is_open() && l.generation() == G(1) && !l.busy());
}

#[test]
fn an_opened_project_replaces_the_document_and_restarts_the_counters() {
    let mut l = Lifecycle::with_project();
    l.step(edited());
    l.step(edited());
    assert_eq!(l.step(open_in("old", false)), [submit_open(1, "old")]);
    assert_eq!((l.generation(), l.edits(), l.busy()), (G(0), 2, true));
    assert_eq!(l.step(opened(1, "old", true)), [replace_opened("old")]);
    assert_eq!((l.generation(), l.edits(), l.busy()), (G(1), 0, false));
}

#[test]
fn a_failed_open_leaves_the_open_project_alone_and_a_retry_works() {
    let mut l = Lifecycle::with_project();
    l.step(edited());
    l.step(open_in("old", false));
    assert_eq!(l.step(opened(1, "old", false)), [notice(OPEN_FAILED)]);
    assert_eq!((l.generation(), l.edits(), l.busy()), (G(0), 1, false));
    assert_eq!(l.step(open_in("old", false)), [submit_open(1, "old")]);
    assert_eq!(l.step(opened(1, "old", true)), [replace_opened("old")]);
}

#[test]
fn a_second_open_before_the_first_returns_is_refused() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(open_in("a", false)), [submit_open(1, "a")]);
    assert_eq!(l.step(open_in("b", false)), [notice(BUSY)]);
    assert_eq!(l.step(opened(1, "a", true)), [replace_opened("a")]);
    assert!(!l.busy());
}

#[test]
fn results_nobody_asked_for_replace_nothing() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(opened(1, "x", true)), nothing());
    assert_eq!(l.step(created(true)), nothing());
    l.step(open_in("a", false));
    let strays = [0, 7, u64::MAX, (1 << 32) + 1].map(|generation| opened(generation, "x", true));
    for input in strays.into_iter().chain([created(true)]) {
        assert_eq!(l.step(input), nothing());
        assert!(l.busy());
    }
    assert_eq!(l.step(opened(1, "a", true)), [replace_opened("a")]);
    assert_eq!(l.step(opened(1, "a", true)), nothing());
    assert_eq!((l.generation(), l.busy()), (G(1), false));
}

#[test]
fn a_save_result_of_a_replaced_document_is_dropped_even_at_the_same_counter() {
    for ok in [true, false] {
        let mut l = Lifecycle::with_project();
        l.step(edited());
        l.step(edited());
        l.step(open_in("old", false));
        l.step(opened(1, "old", true));
        l.step(edited());
        l.step(edited());
        assert_eq!(l.step(saved(0, 2, ok)), nothing());
        assert_eq!(l.step(save()), [submit_save(1, 2, None)]);
        assert_eq!(l.step(saved(0, 2, ok)), nothing());
        assert!(l.busy());
        assert_eq!(l.step(saved(1, 2, true)), [Act::MarkSaved]);
    }
}

#[test]
fn save_and_import_wait_for_an_open_or_a_create() {
    for first in [Intent::New, Intent::Open] {
        let mut l = Lifecycle::with_project();
        l.step(request_of(first, false));
        assert_eq!(l.step(save()), [notice(BUSY)]);
        assert_eq!(l.step(import(1)), [notice(BUSY)]);
        assert_eq!(l.step(import(0)), nothing());
        l.step(if first == Intent::New {
            created(true)
        } else {
            opened(1, "old", true)
        });
        assert_eq!(l.step(save()), [submit_save(1, 0, None)]);
    }
    let mut l = Lifecycle::new();
    l.step(open_in("old", false));
    assert_eq!(l.step(save()), [notice(NO_PROJECT)]);
    assert_eq!(l.step(import(1)), [notice(NO_PROJECT)]);
}

#[test]
fn save_and_import_do_not_depend_on_the_dirty_flag() {
    for dirty in [false, true] {
        let save = || save_with(dirty);
        let import = |count| import_with(count, dirty);
        let mut l = Lifecycle::new();
        assert_eq!(l.step(save()), [notice(NO_PROJECT)]);
        assert_eq!(l.step(import(0)), [notice(NO_PROJECT)]);
        assert_eq!(l.step(import(2)), [notice(NO_PROJECT)]);
        assert!(!l.busy());
        let mut l = Lifecycle::with_project();
        assert_eq!(l.step(import(0)), nothing());
        assert!(!l.busy());
        assert_eq!(l.step(save()), [submit_save(0, 0, None)]);
        assert_eq!(l.step(save()), [notice(SAVE_RUNNING)]);
        assert_eq!(l.step(import(2)), [submit_import(0, 2)]);
        assert_eq!(l.step(saved(0, 0, true)), [Act::MarkSaved]);
        assert_eq!(l.step(imported(0, "p", 2)), [commit_import("p", 2)]);
        l.step(open_in("o", false));
        assert_eq!(l.step(save()), [notice(BUSY)]);
        assert_eq!(l.step(import(1)), [notice(BUSY)]);
        l.step(opened(1, "o", true));
        assert_eq!(l.step(new_in("n", true)), [ask(Intent::New)]);
        assert_eq!(l.step(save()), [notice(BUSY)]);
        assert_eq!(l.step(import(1)), [submit_import(1, 1)]);
    }
}

#[test]
fn an_import_commits_with_its_folder_and_outcomes() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(import(2)), [submit_import(0, 2)]);
    assert!(l.busy());
    assert_eq!(l.step(imported(0, "proj", 2)), [commit_import("proj", 2)]);
    assert!(!l.busy());
    assert_eq!(l.step(edited()), nothing());
    assert_eq!(l.step(save()), [submit_save(0, 1, None)]);
}

#[test]
fn two_imports_commit_in_order_and_busy_lasts_until_both_return() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(import(1)), [submit_import(0, 1)]);
    assert_eq!(l.step(import(2)), [submit_import(0, 2)]);
    assert_eq!(l.step(imported(0, "proj", 1)), [commit_import("proj", 1)]);
    assert!(l.busy());
    assert_eq!(l.step(imported(0, "proj", 2)), [commit_import("proj", 2)]);
    assert!(!l.busy());
}

#[test]
fn an_import_of_an_older_document_is_dropped_after_new_and_after_open() {
    for intent in [Intent::New, Intent::Open] {
        let mut l = Lifecycle::with_project();
        l.step(import(1));
        l.step(import(1));
        l.step(request_of(intent, false));
        l.step(if intent == Intent::New {
            created(true)
        } else {
            opened(1, "old", true)
        });
        assert!(!l.busy());
        assert_eq!(l.step(imported(0, "proj", 1)), nothing());
        assert_eq!(l.step(imported(0, "proj", 1)), nothing());
        assert!(!l.busy());
        assert_eq!(l.step(import(1)), [submit_import(1, 1)]);
        assert_eq!(l.step(imported(1, "proj", 1)), [commit_import("proj", 1)]);
    }
}

#[test]
fn an_import_that_returns_during_an_open_or_after_a_failed_one_still_commits() {
    let mut l = Lifecycle::with_project();
    l.step(import(1));
    l.step(import(1));
    l.step(open_in("old", false));
    assert_eq!(l.step(imported(0, "proj", 1)), [commit_import("proj", 1)]);
    l.step(opened(1, "old", false));
    assert_eq!(l.step(imported(0, "proj", 1)), [commit_import("proj", 1)]);
    assert!(!l.busy());
}

#[test]
fn an_import_in_flight_when_the_project_closes_commits_nothing() {
    let mut l = Lifecycle::with_project();
    l.step(import(1));
    l.step(edited());
    assert_eq!(l.step(close(true)), [ask(Intent::Close)]);
    assert_eq!(l.step(answer(Discard)), [Act::Exit]);
    assert_eq!(l.step(imported(0, "proj", 1)), nothing());
    assert!(!l.busy());
    let mut clean = Lifecycle::with_project();
    clean.step(import(2));
    assert_eq!(clean.step(close(false)), [Act::Exit]);
    assert_eq!(clean.step(imported(0, "proj", 2)), nothing());
}

#[test]
fn an_import_result_nobody_asked_for_is_ignored() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(imported(0, "proj", 1)), nothing());
    l.step(import(1));
    for generation in [1, u64::MAX, 1 << 32] {
        assert_eq!(l.step(imported(generation, "proj", 1)), nothing());
        assert!(l.busy());
    }
    assert_eq!(l.step(imported(0, "proj", 1)), [commit_import("proj", 1)]);
    assert_eq!(l.step(imported(0, "proj", 1)), nothing());
}

#[test]
fn imports_overlap_a_running_save_and_a_question() {
    let mut l = Lifecycle::with_project();
    l.step(save());
    assert_eq!(l.step(import(1)), [submit_import(0, 1)]);
    assert_eq!(l.step(saved(0, 0, true)), [Act::MarkSaved]);
    assert_eq!(l.step(imported(0, "proj", 1)), [commit_import("proj", 1)]);
    let mut l = dirty_asking(Intent::Close);
    assert_eq!(l.step(import(1)), [submit_import(0, 1)]);
    assert_eq!(
        l.question(),
        Some(Question::SaveChanges {
            then: Intent::Close
        })
    );
}

#[test]
fn closing_ends_the_session_and_everything_after_it_is_ignored() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(close(false)), [Act::Exit]);
    let later = [
        save(),
        import(1),
        new_in("n", false),
        open_in("o", false),
        close(false),
        answer(Save),
        edited(),
        saved(0, 0, true),
        opened(1, "o", true),
        imported(0, "p", 1),
        created(true),
    ];
    for input in later {
        assert_eq!(l.step(input), nothing());
    }
    assert!(!l.busy() && !l.is_open() && l.question().is_none());
}

#[test]
fn successive_replacements_count_the_generations_up() {
    let mut l = Lifecycle::with_project();
    assert_eq!(l.step(open_in("old", false)), [submit_open(1, "old")]);
    assert_eq!(l.step(opened(1, "old", true)), [replace_opened("old")]);
    assert_eq!(l.step(new_in("new", false)), [create("new")]);
    assert_eq!(l.step(created(true)), [replace_created("new")]);
    assert_eq!(l.generation(), G(2));
    assert_eq!(l.step(open_in("old", false)), [submit_open(3, "old")]);
    assert_eq!(l.step(opened(3, "old", true)), [replace_opened("old")]);
    assert_eq!(l.step(save()), [submit_save(3, 0, None)]);
    assert_eq!(l.step(saved(2, 0, true)), nothing());
    assert_eq!(l.step(saved(3, 0, true)), [Act::MarkSaved]);
}

#[test]
fn an_old_import_result_is_dropped_while_an_import_of_the_new_document_runs() {
    for intent in [Intent::New, Intent::Open] {
        let mut l = Lifecycle::with_project();
        l.step(import(1));
        l.step(request_of(intent, false));
        l.step(if intent == Intent::New {
            created(true)
        } else {
            opened(1, "old", true)
        });
        assert_eq!(l.step(import(2)), [submit_import(1, 2)]);
        assert_eq!(l.step(imported(0, "proj", 1)), nothing());
        assert!(l.busy());
        assert_eq!(l.step(imported(1, "proj", 2)), [commit_import("proj", 2)]);
        assert!(!l.busy());
    }
}
