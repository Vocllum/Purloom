mod editor_common;
mod keys_common;
mod workbench_common;

use editor_common::{project, Rig, ALT, CTRL, NONE, SHIFT};
use keys_common::{click_track, gain, hold, solo, turn, Keys};
use purloom_app::{AppAction as A, Applied};
use purloom_core::{Command, History, TrackId, TrackMix, MAX_GAIN};
use purloom_ui::views::{ArrangementAction as Act, ControlPhase::*};

const NAN: f32 = f32::NAN;

#[rustfmt::skip]
const MIXES: [TrackMix; 3] = [
    TrackMix { gain: 0.5, pan: -0.5, mute: false, solo: false },
    TrackMix { gain: 2.0, pan: 0.25, mute: true, solo: false },
    TrackMix { gain: 1.0, pan: 1.0, mute: false, solo: true },
];

fn mixed(solos: [bool; 3]) -> Rig {
    let (mut project, _, ids) = project(48_000, 480_000, 3);
    for (row, id) in ids.into_iter().enumerate() {
        let mix = with(MIXES[row], |m| m.solo = solos[row]);
        History::new()
            .do_(&mut project, Command::SetTrackMix { id, mix })
            .unwrap();
    }
    Rig::new(project)
}

fn with(base: TrackMix, edit: impl FnOnce(&mut TrackMix)) -> TrackMix {
    let mut mix = base;
    edit(&mut mix);
    mix
}

fn mixes(rig: &Rig) -> [TrackMix; 3] {
    [0, 1, 2].map(|row| rig.mix(row))
}

fn level(rig: &Rig, row: usize) -> f32 {
    rig.mix(row).gain
}

fn refused(applied: &Applied) -> bool {
    !applied.changed && applied.message.is_some()
}

#[test]
fn mute_and_plain_solo_flip_only_the_clicked_track_in_one_undo_step_each() {
    let mut rig = mixed([false, false, true]);
    let before = rig.project.snapshot();
    rig.act(click_track(0, NONE));
    let applied = rig.act(Act::ToggleMute { track: 1 });
    assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
    assert_eq!(
        mixes(&rig),
        [MIXES[0], with(MIXES[1], |m| m.mute = false), MIXES[2]]
    );
    assert_eq!(rig.selected_rows(), [0]);
    for (row, modifiers) in [(0, NONE), (2, CTRL), (1, ALT)] {
        rig.act(solo(row, modifiers));
    }
    assert_eq!(mixes(&rig).map(|m| m.solo), [true, true, false]);
    assert_eq!(rig.undo_len(), 4);
    for _ in 0..4 {
        rig.undo();
    }
    assert!(rig.project == before);
    for action in [
        Act::ToggleMute { track: 3 },
        solo(9, SHIFT),
        solo(usize::MAX, NONE),
    ] {
        assert!(!rig.act(action).changed);
    }
    assert_eq!(rig.undo_len(), 0);
}

#[test]
fn shift_solo_is_exclusive_from_every_starting_state_and_ignores_the_selection() {
    for bits in 0..8_u8 {
        let start = [bits & 1 != 0, bits & 2 != 0, bits & 4 != 0];
        for track in 0..3 {
            let mut rig = mixed(start);
            let before = rig.project.snapshot();
            rig.act(click_track(0, NONE));
            assert!(rig.act(solo(track, SHIFT)).changed && rig.undo_len() == 1);
            let now = mixes(&rig);
            let only_one = start[track] && start.iter().filter(|s| **s).count() == 1;
            let want = [0, 1, 2].map(|row| row == track && !only_one);
            assert_eq!(now.map(|m| m.solo), want, "{start:?} {track}");
            for row in 0..3 {
                assert_eq!(now[row], with(MIXES[row], |m| m.solo = want[row]));
            }
            assert!(rig.undo().changed && rig.project == before && rig.selected_rows() == [0]);
            assert!(rig.redo().changed && mixes(&rig) == now);
        }
    }
}

#[test]
fn a_drag_is_one_undo_step_clamps_and_undo_restores_the_exact_starting_mix() {
    let mut rig = mixed([false; 3]);
    let before = rig.project.snapshot();
    assert!(!hold(&mut rig, 1, &[(Begin, 2.0)]).changed && rig.undo_len() == 0);
    for (value, want) in [(0.9, 0.9), (2.5, 2.5), (5.0, MAX_GAIN), (-1.0, 0.0)] {
        assert!(hold(&mut rig, 1, &[(Update, value)]).changed);
        assert_eq!((level(&rig, 1), rig.undo_len()), (want, 1));
    }
    assert!(hold(&mut rig, 1, &[(End, 1.5)]).changed);
    assert_eq!(rig.mix(1), with(MIXES[1], |m| m.gain = 1.5));
    assert!(rig.undo().changed && rig.project == before);
    assert!(rig.redo().changed && level(&rig, 1) == 1.5);
    turn(&mut rig, 2, &[(Begin, 1.0)]);
    for (value, want) in [(0.3, 0.3), (-4.0, -1.0), (7.0, 1.0), (-0.0, 0.0)] {
        turn(&mut rig, 2, &[(Update, value)]);
        assert_eq!(rig.mix(2).pan, want);
    }
    turn(&mut rig, 2, &[(End, -0.25)]);
    assert_eq!(
        rig.mix(2),
        with(MIXES[2], |m| (m.pan, m.solo) = (-0.25, false))
    );
    assert_eq!(rig.undo_len(), 2);
}

#[test]
fn a_folded_begin_and_end_applies_the_end_value_and_values_that_are_not_numbers_are_ignored() {
    let mut rig = mixed([false; 3]);
    assert!(hold(&mut rig, 0, &[(Begin, 0.5), (End, 3.0)]).changed);
    assert_eq!((level(&rig, 0), rig.undo_len()), (3.0, 1));
    assert!(hold(&mut rig, 0, &[(Instant, 1.0)]).changed);
    assert!(!hold(&mut rig, 0, &[(Instant, 1.0)]).changed);
    assert!(hold(&mut rig, 0, &[(Instant, 9.0)]).changed && level(&rig, 0) == MAX_GAIN);
    for bad in [NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(!hold(&mut rig, 0, &[(Instant, bad)]).changed);
        assert!(!turn(&mut rig, 0, &[(Instant, bad)]).changed);
    }
    hold(&mut rig, 0, &[(Begin, 0.5), (Update, 0.6)]);
    for bad in [NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let applied = hold(&mut rig, 0, &[(Update, bad)]);
        assert!(!applied.changed && applied.message.is_none() && level(&rig, 0) == 0.6);
    }
    hold(&mut rig, 0, &[(Update, 0.7)]);
    assert!(!hold(&mut rig, 0, &[(End, NAN)]).changed);
    assert_eq!((level(&rig, 0), rig.undo_len()), (0.7, 4));
    assert!(rig.perform(A::AddAudioTrack).changed && rig.undo_len() == 5);
}

fn earlier_edit() -> Rig {
    let mut rig = mixed([false; 3]);
    let id = rig.rows()[1];
    rig.commit(rename_cmd(id, "earlier"));
    rig
}

fn rename_cmd(id: TrackId, name: &str) -> Command {
    Command::RenameTrack {
        id,
        name: name.to_owned(),
    }
}

#[test]
fn cancel_returns_to_the_start_and_an_empty_gesture_leaves_the_earlier_edit_undoable() {
    let mut rig = mixed([false; 3]);
    let before = rig.project.snapshot();
    let steps = [(Begin, 0.5), (Update, 0.8), (Update, 1.4), (Cancel, 1.4)];
    assert!(hold(&mut rig, 0, &steps).changed);
    assert!(rig.project == before && rig.undo_len() == 0 && rig.undo().message.is_none());
    let unchanged = [(Begin, 0.5), (Update, 0.5), (Cancel, 0.5)];
    assert!(!hold(&mut mixed([false; 3]), 0, &unchanged).changed);
    let ways: [&dyn Fn(&mut Rig); 5] = [
        &|rig| drop(hold(rig, 0, &unchanged)),
        &|rig| drop(hold(rig, 0, &[(Begin, 0.5), (Cancel, 0.5)])),
        &|rig| drop(hold(rig, 0, &[(Begin, 0.5), (Update, NAN), (Cancel, 0.5)])),
        &|rig| drop((turn(rig, 0, &[(Begin, -0.5)]), rig.perform(A::Escape))),
        &|rig| drop(hold(rig, 2, &[(Begin, 1.0), (End, 1.0)])),
    ];
    for way in ways {
        let mut rig = earlier_edit();
        let before = rig.project.snapshot();
        way(&mut rig);
        assert!(rig.project == before && rig.undo_len() == 1 && rig.names()[1] == "earlier");
        assert!(rig.undo().changed && rig.names()[1] == "T1");
    }
}

#[test]
fn a_cancelled_drag_leaves_no_redo_step_and_keeps_the_redo_of_an_earlier_undo() {
    let steps = [(Begin, 0.5), (Update, 0.8), (Update, 1.4), (Cancel, 1.4)];
    let mut rig = earlier_edit();
    rig.undo();
    hold(&mut rig, 0, &steps);
    assert_eq!((rig.undo_len(), rig.history.redo_len()), (0, 1));
    assert!(rig.redo().changed && rig.names()[1] == "earlier" && level(&rig, 0) == 0.5);
    assert!(!rig.redo().changed);
    let mut rig = mixed([false; 3]);
    let before = rig.project.snapshot();
    hold(&mut rig, 0, &steps);
    turn(&mut rig, 2, &[(Begin, 0.0), (Update, 0.4)]);
    rig.perform(A::Escape);
    assert_eq!((rig.undo_len(), rig.history.redo_len()), (0, 0));
    assert!(!rig.redo().changed && rig.project == before);
}

#[test]
fn undo_redo_and_foreign_commands_are_refused_while_a_group_is_open_and_allowed_after() {
    let mut rig = earlier_edit();
    rig.act(click_track(2, NONE));
    hold(&mut rig, 0, &[(Begin, 0.5), (Update, 0.9)]);
    let before = rig.project.snapshot();
    let (id, other) = (rig.rows()[0], rig.rows()[1]);
    let all = [
        rig.undo(),
        rig.redo(),
        rig.perform(A::Undo),
        rig.perform(A::AddAudioTrack),
        rig.perform(A::DeleteSelection),
        rig.perform(A::MoveTrackUp),
        rig.commit(Command::SetLoopRange(None)),
        rig.commit(rename_cmd(id, "x")),
        rig.commit(Command::SetTrackMix {
            id: other,
            mix: with(MIXES[1], |m| m.gain = 1.1),
        }),
        rig.act(gain(1, 1.0, Instant)),
    ];
    assert!(all.iter().all(refused) && rig.project == before && rig.undo_len() == 2);
    let mix = with(MIXES[0], |m| m.gain = 1.1);
    assert!(rig.commit(Command::SetTrackMix { id, mix }).changed && level(&rig, 0) == 1.1);
    hold(&mut rig, 0, &[(End, 1.3)]);
    assert!(rig.undo_len() == 2 && rig.perform(A::MoveTrackUp).changed);
    assert!((0..3).all(|_| rig.undo().changed) && level(&rig, 0) == 0.5);
}

#[test]
fn a_second_begin_a_pointer_action_or_escape_cancels_and_stray_phases_do_nothing() {
    let mut rig = mixed([false; 3]);
    for phase in [Update, End, Cancel] {
        assert!(!hold(&mut rig, 0, &[(phase, 0.1)]).changed);
    }
    hold(&mut rig, 7, &[(Begin, 0.5)]);
    assert!(rig.perform(A::AddAudioTrack).changed);
    rig.undo();
    let before = rig.project.snapshot();
    hold(&mut rig, 0, &[(Begin, 0.5), (Update, 0.9)]);
    for phase in [Update, End] {
        assert!(
            !hold(&mut rig, 1, &[(phase, 0.1)]).changed && refused(&rig.perform(A::AddAudioTrack))
        );
    }
    turn(&mut rig, 1, &[(Begin, 0.25)]);
    assert!(rig.project == before && rig.undo_len() == 0);
    turn(&mut rig, 1, &[(Update, -1.0)]);
    assert!(rig.act(Act::ToggleMute { track: 0 }).changed && rig.mix(1).pan == MIXES[1].pan);
    assert_eq!(rig.undo_len(), 1);
}

#[test]
fn a_track_that_vanishes_mid_gesture_turns_the_next_phase_into_a_cancel() {
    let mut rig = mixed([false; 3]);
    for phase in [Update, End] {
        hold(&mut rig, 0, &[(Begin, 0.5), (Update, 0.9)]);
        let gone = rig.rows()[0];
        rig.history
            .do_(&mut rig.project, Command::RemoveTrack { id: gone })
            .unwrap();
        assert!(hold(&mut rig, 0, &[(phase, 0.2)]).changed);
        assert_eq!((rig.rows().len(), rig.mix(0)), (3, MIXES[0]));
        assert!(rig.act(Act::ToggleMute { track: 0 }).changed);
        rig.undo();
    }
}

#[test]
fn zooming_and_scrolling_leave_an_open_control_drag_and_a_pending_rename_alone() {
    let views = [
        Act::Zoom {
            anchor_px: 10.0,
            factor: 1.5,
        },
        Act::ScrollTimeline { left_ticks: 5.0 },
        Act::ScrollRows { top_px: 7.0 },
    ];
    let mut rig = mixed([false; 3]);
    hold(&mut rig, 0, &[(Begin, 0.5), (Update, 0.9)]);
    assert!(refused(&rig.perform(A::DeleteSelection)));
    for action in views {
        assert!(!rig.act(action).changed && level(&rig, 0) == 0.9);
        assert!(rig.editor.message().is_some());
    }
    assert!(hold(&mut rig, 0, &[(End, 1.2)]).changed && rig.undo_len() == 1);
    for action in views {
        rig.act(Act::RenameTrack { track: 1 });
        rig.act(action);
        assert!(rig.editor.renaming().is_some(), "{action:?}");
    }
}
