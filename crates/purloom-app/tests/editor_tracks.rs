mod editor_common;
mod keys_common;
mod workbench_common;

use editor_common::*;
use keys_common::*;
use purloom_app::AppAction as A;
use purloom_core::{Command, Project, TrackId};
use purloom_gfx::Point;
use purloom_ui::views::{ArrangementAction as Act, ContextTarget, ControlPhase};
use purloom_ui::Modifiers;

fn tracks_rig(count: usize) -> Rig {
    Rig::new(project(48_000, 480_000, count).0)
}

fn rename(rig: &mut Rig, name: &str) -> purloom_app::Applied {
    let (project, history) = (&mut rig.project, &mut rig.history);
    rig.editor.commit_rename(project, history, name.to_owned())
}

#[test]
fn audio_tracks_take_the_smallest_unused_number_and_are_appended_selected_and_revealed() {
    #[rustfmt::skip]
    let cases: [(&[&str], &str); 5] = [
        (&[], "Audio 1"), (&["Audio 1"], "Audio 2"), (&["Audio 1", "Audio 3"], "Audio 2"),
        (&["audio 1", "Audio", "Audio 01", "Audio  1"], "Audio 1"),
        (&["Drums", "Audio 2"], "Audio 1"),
    ];
    for (existing, want) in cases {
        let mut project = Project::new();
        for name in existing {
            project.add_track(*name).unwrap();
        }
        let mut rig = Rig::new(project);
        let before = world(&rig.project);
        let applied = rig.perform(A::AddAudioTrack);
        assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
        assert_eq!(rig.names().last().unwrap(), want, "{existing:?}");
        assert_eq!(rig.selected_rows(), [existing.len()]);
        let newest = *rig.rows().last().unwrap();
        assert_eq!(rig.editor.take_reveal(), Some(newest));
        assert_eq!(rig.editor.take_reveal(), None);
        assert!(rig.undo().changed && world(&rig.project) == before);
        assert!(rig.project.next_id() > newest.0);
        assert!(rig.redo().changed && rig.rows().last() == Some(&newest));
    }
}

#[test]
fn moving_swaps_the_first_selected_track_with_its_neighbour_and_stops_at_the_ends() {
    let mut rig = tracks_rig(4);
    let [a, b, c, d]: [TrackId; 4] = rig.rows().try_into().unwrap();
    rig.act(click_track(1, NONE));
    assert!(rig.perform(A::MoveTrackUp).changed);
    assert_eq!(rig.rows(), vec![b, a, c, d]);
    assert_eq!(rig.selected_rows(), vec![0]);
    let top = rig.perform(A::MoveTrackUp);
    assert!(!top.changed && top.message.is_some() && rig.undo_len() == 1);
    assert!(rig.undo().changed && rig.rows() == [a, b, c, d]);
    rig.act(click_track(3, NONE));
    assert!(rig.perform(A::MoveTrackDown).message.is_some() && rig.undo_len() == 0);
    rig.act(click_track(0, NONE));
    rig.act(click_track(2, CTRL));
    assert!(rig.perform(A::MoveTrackDown).changed && rig.rows() == [b, a, c, d]);
    rig.perform(A::Escape);
    assert!(rig.perform(A::MoveTrackUp).message.is_some() && rig.undo_len() == 1);
}

#[test]
fn track_clicks_follow_the_selection_and_anchor_rules_on_both_platforms() {
    for mac in [false, true] {
        let mut rig = tracks_rig(5);
        rig.ctx.mac = mac;
        let (primary, other) = if mac { (META, CTRL) } else { (CTRL, META) };
        let both = Modifiers {
            shift: true,
            ..primary
        };
        #[rustfmt::skip]
        let steps = [
            (1, NONE, vec![1]), (3, SHIFT, vec![1, 2, 3]), (0, SHIFT, vec![0, 1]),
            (4, primary, vec![0, 1, 4]), (2, SHIFT, vec![2, 3, 4]), (4, primary, vec![2, 3]),
            (0, primary, vec![0, 2, 3]), (0, SHIFT, vec![0]), (9, NONE, vec![0]),
            (3, other, vec![3]), (4, both, vec![3, 4]), (4, both, vec![3]), (0, ALT, vec![0]),
        ];
        for (row, modifiers, want) in steps {
            rig.act(click_track(row, modifiers));
            assert_eq!(rig.selected_rows(), want, "mac {mac} {row} {modifiers:?}");
        }
        assert_eq!(rig.undo_len(), 0);
    }
    let (mut rig, [c1, ..]) = scene();
    rig.click(c1, NONE);
    rig.editor.set_play_start(555.0);
    rig.act(click_track(2, NONE));
    assert!(rig.selected().is_empty() && rig.selected_rows() == [2]);
    assert_eq!(rig.editor.play_start().0, 555);
    rig.click(c1, CTRL);
    assert!(rig.selected_rows().is_empty() && rig.selected() == [c1.0]);
    assert_eq!((rig.editor.play_start().0, rig.undo_len()), (960, 0));
    for modifiers in [CTRL, SHIFT] {
        rig.click(c1, NONE);
        rig.editor.set_play_start(555.0);
        rig.act(click_track(1, modifiers));
        assert!(rig.selected().is_empty() && rig.selected_rows() == [1]);
        assert_eq!(rig.editor.play_start().0, 555);
    }
    let mut rig = tracks_rig(4);
    rig.act(click_track(2, SHIFT));
    assert_eq!(rig.selected_rows(), [0, 1, 2]);
    rig.act(click_track(3, NONE));
    let gone = rig.rows()[3];
    rig.commit(Command::RemoveTrack { id: gone });
    rig.act(click_track(1, SHIFT));
    assert_eq!(rig.selected_rows(), [0, 1]);
}

const AT: Point = Point::new(30.0, 40.0);

fn menu_act(target: ContextTarget) -> Act {
    Act::ContextMenu { target, at: AT }
}

fn menu(rig: &mut Rig, target: ContextTarget) {
    rig.act(menu_act(target));
}

fn asked(rig: &mut Rig) -> Option<ContextTarget> {
    rig.editor.take_context_menu().map(|(target, at)| {
        assert_eq!(at, AT);
        target
    })
}

#[test]
fn the_context_menu_selects_an_unselected_target_and_is_consumed_once() {
    let (mut rig, [c1, c2, c3, _]) = scene();
    rig.click(c1, NONE);
    menu(&mut rig, ContextTarget::Clip(c3.0));
    assert_eq!(rig.selected(), [c3.0]);
    assert_eq!(rig.editor.play_start().0, 960);
    assert_eq!(asked(&mut rig), Some(ContextTarget::Clip(c3.0)));
    assert_eq!(asked(&mut rig), None);
    rig.click(c1, NONE);
    rig.click(c2, SHIFT);
    menu(&mut rig, ContextTarget::Clip(c2.0));
    assert_eq!(rig.selected(), [c1.0, c2.0]);
    menu(&mut rig, ContextTarget::Clip(9_999));
    menu(&mut rig, ContextTarget::Track(7));
    assert_eq!(asked(&mut rig), Some(ContextTarget::Clip(c2.0)));
    let mut rig = tracks_rig(4);
    rig.editor.set_play_start(555.0);
    rig.act(click_track(0, NONE));
    rig.act(click_track(2, CTRL));
    menu(&mut rig, ContextTarget::Track(2));
    assert_eq!(rig.selected_rows(), [0, 2]);
    menu(&mut rig, ContextTarget::Track(3));
    assert_eq!(
        (rig.selected_rows(), rig.editor.play_start().0),
        (vec![3], 555)
    );
    let empty = ContextTarget::Empty {
        track: Some(1),
        tick: 5.0,
    };
    menu(&mut rig, empty);
    assert_eq!((rig.selected_rows(), rig.undo_len()), (vec![3], 0));
    assert_eq!(asked(&mut rig), Some(empty));
}

#[test]
fn rename_commits_the_trimmed_name_in_one_step_and_refuses_bad_names_while_pending() {
    let mut rig = tracks_rig(3);
    let id = rig.rows()[1];
    rig.act(Act::RenameTrack { track: 1 });
    assert_eq!(rig.editor.renaming(), Some(id));
    assert_eq!(rig.selected_rows(), vec![1]);
    let long = "x".repeat(129);
    #[rustfmt::skip]
    let bad_names = [
        "", "   ", "\u{3000}\t", "a\nb", "x\u{0}y", "tab\there", "\u{200B}", "a\u{202E}b",
        long.as_str(),
    ];
    for bad in bad_names {
        let applied = rename(&mut rig, bad);
        assert!(
            !applied.changed && applied.message.is_some() && rig.editor.renaming().is_some(),
            "{bad:?}"
        );
        assert_eq!(rig.undo_len(), 0);
        assert_eq!(rig.editor.message(), applied.message.as_deref());
    }
    let before = world(&rig.project);
    let name = "Gitarre \u{df} \u{65e5}\u{672c}\u{8a9e}";
    let applied = rename(&mut rig, &format!("  {name} \u{3000}"));
    assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
    assert_eq!(rig.names()[1], name);
    assert_eq!(rig.editor.renaming(), None);
    assert!(rig.undo().changed && world(&rig.project) == before);
    assert!(rig.redo().changed);
    rig.act(Act::RenameTrack { track: 0 });
    let same = rename(&mut rig, " T0 ");
    assert!(!same.changed && same.message.is_none());
    assert!(rig.editor.renaming().is_none() && rig.undo_len() == 1);
    assert!(!rename(&mut rig, "later").changed);
    rig.act(Act::RenameTrack { track: 2 });
    let widest = "\u{e9}".repeat(128);
    assert!(rename(&mut rig, &format!(" {widest} ")).changed && rig.names()[2] == widest);
}

#[test]
fn another_action_a_second_request_or_a_vanished_track_ends_the_pending_rename() {
    let (mut rig, [c1, ..]) = scene();
    let first = [
        click_track(1, NONE),
        solo(0, NONE),
        Act::ToggleMute { track: 2 },
    ];
    let more = [
        gain(0, 0.5, ControlPhase::Instant),
        Act::SetPlayStart { tick: 5.0 },
    ];
    let last = [
        empty(NONE),
        click(c1, NONE),
        menu_act(ContextTarget::Track(1)),
    ];
    let others = [&first[..], &more[..], &last[..]].concat();
    for action in others {
        rig.act(Act::RenameTrack { track: 0 });
        rig.act(action);
        assert!(rig.editor.renaming().is_none(), "{action:?}");
    }
    rig.act(Act::RenameTrack { track: 0 });
    rig.act(Act::ScrollRows { top_px: 5.0 });
    assert!(rig.editor.renaming().is_some());
    rig.act(Act::RenameTrack { track: 2 });
    assert_eq!(rig.editor.renaming(), Some(rig.rows()[2]));
    rig.perform(A::SelectAll);
    assert!(rig.editor.renaming().is_none());
    rig.act(Act::RenameTrack { track: 1 });
    rig.editor.cancel_rename();
    assert!(rig.editor.renaming().is_none());
    let mut bare = tracks_rig(2);
    bare.act(Act::RenameTrack { track: 1 });
    let id = bare.rows()[1];
    bare.commit(Command::RemoveTrack { id });
    let applied = rename(&mut bare, "x");
    assert!(!applied.changed && applied.message.is_some() && bare.editor.renaming().is_none());
}
