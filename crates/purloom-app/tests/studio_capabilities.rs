mod editor_common;
mod studio_stream;
mod workbench_common;

use std::collections::BTreeSet;

use purloom_app::studio::{Services, Studio};
use purloom_app::{AppAction as A, ViewContext};
use purloom_core::{Command, Project};
use purloom_ui::views::{ArrangementAction as Act, ControlPhase, DragPhase, LoopGrab};
use purloom_ui::Modifiers;
use studio_stream::{arrangement, click, context, drag, first_clip, hostile, open, random_project};
use studio_stream::{studio, Dice, ACTIONS, SEEDS};

const VIEW: [A; 5] = [
    A::ZoomIn,
    A::ZoomOut,
    A::GridFiner,
    A::GridCoarser,
    A::ToggleAdaptiveGrid,
];
const LIFECYCLE: [A; 2] = [A::NewProject, A::OpenProject];
const OPEN: [A; 4] = [
    A::SaveProject,
    A::ToggleLoop,
    A::ToggleSnap,
    A::AddAudioTrack,
];
const NAVIGATE: [A; 7] = [
    A::SelectAll,
    A::SelectClipPrev { extend: false },
    A::SelectClipPrev { extend: true },
    A::SelectClipNext { extend: false },
    A::SelectClipNext { extend: true },
    A::SelectTrackAbove,
    A::SelectTrackBelow,
];
const CLIPS_SELECTED: [A; 7] = [
    A::Escape,
    A::DeleteSelection,
    A::DuplicateSelection,
    A::NudgeLeft { fine: false },
    A::NudgeLeft { fine: true },
    A::NudgeRight { fine: false },
    A::NudgeRight { fine: true },
];
const BUSY: [A; 4] = [A::SaveProject, A::ToggleLoop, A::ToggleSnap, A::Escape];

fn expect(label: &str, studio: &Studio, groups: &[&[A]]) {
    let allowed = groups.concat();
    for action in ACTIONS {
        assert_eq!(
            studio.can(action),
            allowed.contains(&action),
            "{label}: {action:?}"
        );
    }
}

fn plain() -> Vec<&'static [A]> {
    vec![&VIEW, &LIFECYCLE, &OPEN, &NAVIGATE]
}

fn expect_plain_and(label: &str, studio: &Studio, extra: A) {
    let (one, mut groups) = ([extra], plain());
    groups.push(&one);
    expect(label, studio, &groups);
}

#[test]
fn what_can_be_done_in_an_empty_studio_and_in_a_plain_project() {
    expect(
        "closed",
        &Studio::empty(Services::headless()),
        &[&VIEW, &LIFECYCLE],
    );
    expect("tracks only", &studio(false), &[&VIEW, &LIFECYCLE, &OPEN]);
    expect("clips", &studio(true), &plain());
    let bare = open(Project::new());
    expect("no tracks", &bare, &[&VIEW, &LIFECYCLE, &OPEN]);
}

#[test]
fn a_selection_of_two_clips_can_be_split_where_either_holds_the_play_start() {
    let (mut studio, ctx) = (studio(true), context());
    studio.perform(A::SelectAll, ctx);
    assert_eq!(studio.editor().selection().clips.len(), 2);
    let ticks = [
        (100.0, false),
        (1_440.0, true),
        (2_000.0, true),
        (2_600.0, false),
    ];
    for (tick, splittable) in ticks {
        studio.set_play_start(tick);
        assert_eq!(studio.can(A::SplitAtPlayStart), splittable, "{tick}");
    }
}

#[test]
fn selections_open_the_actions_that_need_them() {
    let mut studio = studio(true);
    let ctx = context();
    studio.apply(click(first_clip(&studio)), ctx);
    let mut groups = plain();
    groups.push(&CLIPS_SELECTED);
    expect("a clip at the play start", &studio, &groups);
    studio.set_play_start(1_440.0);
    groups.push(&[A::SplitAtPlayStart]);
    expect("a clip split at its middle", &studio, &groups);
    let (none, shift) = (
        Modifiers::default(),
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    let scenarios = [
        (vec![(0, none)], A::MoveTrackDown),
        (vec![(1, none)], A::MoveTrackUp),
        (vec![(0, none), (1, shift)], A::MoveTrackDown),
    ];
    for (clicks, move_to) in scenarios {
        for (track, modifiers) in clicks {
            studio.apply(Act::ClickTrack { track, modifiers }, ctx);
        }
        let (moves, mut groups) = ([move_to], plain());
        groups.extend([&[A::Escape, A::DeleteSelection][..], &moves]);
        expect("a track", &studio, &groups);
    }
    assert!(studio.perform(A::MoveTrackDown, ctx).changed);
}

#[test]
fn undo_and_redo_follow_the_history() {
    let mut studio = studio(true);
    studio.commit(Command::AddTrack { name: "C".into() });
    expect_plain_and("after an edit", &studio, A::Undo);
    studio.undo();
    expect_plain_and("after an undo", &studio, A::Redo);
    studio.redo();
    expect_plain_and("after a redo", &studio, A::Undo);
}

#[test]
fn an_open_gesture_locks_every_edit_even_undo() {
    let busy: [&[A]; 4] = [&VIEW, &LIFECYCLE, &NAVIGATE, &BUSY];
    for n in 0..3 {
        let (mut studio, ctx) = (studio(true), context());
        studio.commit(Command::AddTrack { name: "C".into() });
        let clip = first_clip(&studio);
        let (grab, phase, modifiers) = (LoopGrab::New, DragPhase::Begin, Modifiers::default());
        let opening = match n {
            0 => drag(clip, phase, 480.0),
            1 => Act::SetGain {
                track: 0,
                gain: 2.0,
                phase: ControlPhase::Begin,
            },
            _ => Act::Loop {
                grab,
                phase,
                from_tick: 100.0,
                to_tick: 900.0,
                modifiers,
            },
        };
        studio.apply(opening, ctx);
        studio.set_play_start(1_440.0);
        expect(&format!("busy {n}"), &studio, &busy);
        studio.perform(A::Escape, ctx);
        assert!(studio.can(A::Undo), "escape ends the gesture {n}");
    }
}

#[test]
fn project_settings_need_an_open_project_and_ignore_a_gesture_that_the_commit_refuses_later() {
    let closed = Studio::empty(Services::headless());
    assert!(!closed.can(A::ProjectSettings));
    assert_eq!(
        closed.project_settings_blocked(),
        Some("Open a project before changing project settings.")
    );
    let bare = open(Project::new());
    assert!(bare.can(A::ProjectSettings));
    assert_eq!(bare.project_settings_blocked(), None);
    let (mut studio, ctx) = (studio(true), context());
    assert_eq!(studio.project_settings_blocked(), None);
    let clip = first_clip(&studio);
    studio.apply(drag(clip, DragPhase::Begin, 480.0), ctx);
    assert!(studio.editor().busy());
    assert!(studio.can(A::ProjectSettings));
    assert_eq!(studio.project_settings_blocked(), None);
}

#[test]
fn a_loop_gesture_locks_redo_and_track_moves_that_a_selection_would_allow() {
    let (mut studio, ctx) = (studio(true), context());
    studio.commit(Command::AddTrack { name: "C".into() });
    studio.commit(Command::AddTrack { name: "D".into() });
    studio.undo();
    let modifiers = Modifiers::default();
    studio.apply(
        Act::ClickTrack {
            track: 1,
            modifiers,
        },
        ctx,
    );
    let unlocked = [A::Redo, A::MoveTrackUp, A::MoveTrackDown];
    assert!(unlocked.iter().all(|action| studio.can(*action)));
    let (grab, phase) = (LoopGrab::New, DragPhase::Begin);
    let (from_tick, to_tick) = (100.0, 900.0);
    let opening = Act::Loop {
        grab,
        phase,
        from_tick,
        to_tick,
        modifiers,
    };
    studio.apply(opening, ctx);
    assert!(!studio.can(A::AddAudioTrack));
    assert!(unlocked.iter().all(|action| !studio.can(*action)));
}

#[test]
fn select_all_takes_a_track_selection_in_a_project_without_clips() {
    let (mut studio, ctx) = (studio(false), context());
    assert!(!studio.can(A::SelectAll));
    let modifiers = Modifiers::default();
    studio.apply(
        Act::ClickTrack {
            track: 0,
            modifiers,
        },
        ctx,
    );
    assert!(studio.can(A::SelectAll));
    studio.perform(A::SelectAll, ctx);
    let selected = studio.editor().selection().tracks.len();
    assert_eq!(selected, studio.project().tracks().len());
}

fn fingerprint(studio: &Studio) -> impl PartialEq + std::fmt::Debug {
    let (history, editor) = (studio.history(), studio.editor());
    let flags = (
        editor.loop_enabled(),
        editor.snap.enabled,
        studio.is_dirty(),
    );
    let marks = (history.undo_len(), history.redo_len(), editor.play_start());
    (
        studio.project().snapshot(),
        editor.selection().clone(),
        marks,
        flags,
        studio.edits(),
    )
}

fn checked_perform(studio: &mut Studio, action: A, ctx: ViewContext) -> bool {
    let (can, before) = (studio.can(action), fingerprint(studio));
    let applied = studio.perform(action, ctx);
    if !can {
        assert!(!applied.changed, "{action:?}");
        assert_eq!(fingerprint(studio), before, "{action:?}");
        let editor = studio.editor();
        assert_eq!(editor.renaming(), None, "{action:?}");
        let answered_by_the_studio = matches!(action, A::PlayStop | A::StopOrHome);
        if !answered_by_the_studio {
            assert_eq!(editor.message(), applied.message.as_deref(), "{action:?}");
        }
    }
    can
}

fn refusals_change_nothing(next: fn(&mut Dice, &Project) -> Vec<Act>) {
    let ctx = context();
    let (mut refused, mut allowed) = (BTreeSet::new(), BTreeSet::new());
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let mut studio = open(random_project(&mut dice));
        for _ in 0..250 {
            if dice.chance(55) {
                for act in next(&mut dice, studio.project()) {
                    studio.apply(act, ctx);
                }
                continue;
            }
            let action = dice.pick(&ACTIONS);
            let can = checked_perform(&mut studio, action, ctx);
            let set = if can { &mut allowed } else { &mut refused };
            set.insert(format!("{action:?}"));
        }
    }
    assert!(refused.len() >= 12 && allowed.len() >= 20);
}

#[test]
fn an_action_that_cannot_be_done_in_a_project_without_tracks_changes_nothing() {
    let (ctx, track, modifiers) = (context(), 0, Modifiers::default());
    for action in ACTIONS {
        checked_perform(&mut open(Project::new()), action, ctx);
        let mut emptied = studio(false);
        emptied.apply(Act::ClickTrack { track, modifiers }, ctx);
        emptied.perform(A::SelectAll, ctx);
        emptied.perform(A::DeleteSelection, ctx);
        assert!(emptied.project().tracks().is_empty() && emptied.can(A::Undo));
        checked_perform(&mut emptied, action, ctx);
    }
}

#[test]
fn an_action_that_cannot_be_done_changes_nothing() {
    refusals_change_nothing(|dice, project| vec![arrangement(dice, project)]);
}

#[test]
fn an_action_that_cannot_be_done_changes_nothing_after_hostile_pointer_input() {
    refusals_change_nothing(hostile);
}
