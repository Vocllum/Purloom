mod editor_common;
mod keys_common;
mod workbench_common;

use editor_common::{clip_at, project, scene, Rig, CTRL, NONE, SHIFT};
use keys_common::{add_device, click_track, gain, pan, pull, walk, world, Keys};
use purloom_app::AppAction as A;
use purloom_core::{Clip, ClipId, Command, LoopRange, Tick, MAX_TIME};
use purloom_ui::views::ArrangementAction as Act;
use purloom_ui::views::DragPhase::{Begin, End, Update};
use purloom_ui::views::{ClipEdge, ControlPhase, LoopGrab};

const NEXT: A = A::SelectClipNext { extend: false };
const PREV: A = A::SelectClipPrev { extend: false };
const NEXT_MORE: A = A::SelectClipNext { extend: true };
const PREV_MORE: A = A::SelectClipPrev { extend: true };

fn span(start: i64, ticks: i64) -> [i64; 3] {
    [start, 0, ticks * 25]
}

#[test]
fn escape_clears_clips_and_tracks_and_cancels_a_clip_drag_first() {
    let (mut rig, [c0, c1, ..]) = scene();
    rig.click(c0, NONE);
    rig.click(c1, SHIFT);
    let applied = rig.perform(A::Escape);
    assert!(!applied.changed && applied.message.is_none() && rig.selected().is_empty());
    rig.act(click_track(0, NONE));
    rig.act(click_track(2, CTRL));
    rig.perform(A::Escape);
    assert!(rig.selected_rows().is_empty() && rig.undo_len() == 0);
    let before = rig.project.snapshot();
    rig.click(c0, NONE);
    rig.drag(c0, Begin, (300.0, 1), NONE);
    rig.drag(c0, Update, (400.0, 1), NONE);
    assert!(!rig.view().ghosts.is_empty());
    rig.perform(A::Escape);
    assert!(rig.view().ghosts.is_empty() && rig.selected() == [c0.0]);
    assert!(!rig.drag(c0, End, (400.0, 1), NONE).changed && rig.project == before);
    rig.perform(A::Escape);
    assert!(rig.selected().is_empty());
}

#[test]
fn select_all_takes_every_clip_or_every_track_and_the_play_start_follows_a_single_clip() {
    let (mut rig, ids) = scene();
    walk(&mut rig, &[(A::SelectAll, &ids), (A::SelectAll, &ids)]);
    assert_eq!(rig.editor.play_start().0, 0);
    rig.act(click_track(1, NONE));
    rig.perform(A::SelectAll);
    assert!(rig.selected().is_empty() && rig.selected_rows() == [0, 1, 2]);
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    let only = clip_at(&mut p, t[1], asset, [777, 0, 2_500]);
    let mut rig = Rig::new(p);
    walk(&mut rig, &[(A::SelectAll, &[only])]);
    assert_eq!(rig.editor.play_start().0, 777);
}

fn tied_track() -> (Rig, [ClipId; 5]) {
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    let a = clip_at(&mut p, t[0], asset, [500, 0, 2_500]);
    let b = clip_at(&mut p, t[0], asset, [100, 0, 2_500]);
    let c = clip_at(&mut p, t[0], asset, [100, 0, 5_000]);
    let d = clip_at(&mut p, t[0], asset, [9_000, 0, 2_500]);
    let e = clip_at(&mut p, t[1], asset, [300, 0, 2_500]);
    (Rig::new(p), [a, b, c, d, e])
}

#[test]
fn neighbours_run_by_start_then_id_stop_at_the_ends_and_extend_from_the_anchor() {
    let (mut rig, [a, b, c, d, _]) = tied_track();
    rig.click(b, NONE);
    #[rustfmt::skip]
    walk(&mut rig, &[(NEXT, &[c]), (NEXT, &[a]), (NEXT, &[d]), (NEXT, &[d])]);
    assert_eq!(rig.editor.play_start().0, 9_000);
    assert_eq!(rig.editor.message(), None);
    #[rustfmt::skip]
    walk(&mut rig, &[(PREV, &[a]), (PREV, &[c]), (PREV, &[b]), (PREV, &[b])]);
    assert_eq!((rig.editor.play_start().0, rig.undo_len()), (100, 0));
    #[rustfmt::skip]
    walk(&mut rig, &[
        (NEXT_MORE, &[b, c]), (NEXT_MORE, &[a, b, c]), (NEXT_MORE, &[a, b, c, d]),
        (NEXT_MORE, &[a, b, c, d]),
    ]);
    #[rustfmt::skip]
    walk(&mut rig, &[(PREV, &[a]), (PREV_MORE, &[a, c]), (PREV_MORE, &[a, b, c])]);
    assert_eq!(rig.editor.play_start().0, 500);
}

#[test]
fn a_neighbour_follows_the_last_clip_the_selection_grew_by_and_without_one_the_ends_win() {
    let (mut rig, [c0, c1, c2, _]) = scene();
    rig.click(c0, NONE);
    rig.click(c2, SHIFT);
    walk(&mut rig, &[(NEXT, &[c0, c2])]);
    rig.click(c2, CTRL);
    walk(&mut rig, &[(NEXT, &[c0]), (NEXT, &[c1])]);
    rig.act(editor_common::marquee((0.0, 9_000.0), (0, 0), NONE));
    walk(&mut rig, &[(PREV, &[c0])]);
    rig.perform(A::Escape);
    walk(&mut rig, &[(PREV, &[c1])]);
    rig.act(click_track(2, NONE));
    walk(&mut rig, &[(NEXT_MORE, &[c0])]);
    assert!(rig.selected_rows().is_empty());
    let (mut p, asset, t) = project(48_000, 480_000, 3);
    let late = clip_at(&mut p, t[2], asset, [4_000, 0, 2_500]);
    let early = clip_at(&mut p, t[2], asset, [10, 0, 2_500]);
    let mut rig = Rig::new(p);
    walk(&mut rig, &[(NEXT, &[early])]);
    rig.perform(A::Escape);
    walk(&mut rig, &[(PREV, &[late])]);
}

#[test]
fn a_drag_press_and_a_split_leave_the_anchor_on_the_clip_they_added_to_the_selection() {
    let (mut rig, [c0, c1, ..]) = scene();
    rig.drag(c1, Begin, (0.0, 0), NONE);
    rig.drag(c1, End, (0.0, 0), NONE);
    walk(&mut rig, &[(PREV, &[c0])]);
    let (mut rig, [c0, c1, ..]) = scene();
    rig.click(c0, NONE);
    rig.editor.set_play_start(1_200.0);
    assert!(rig.perform(A::SplitAtPlayStart).changed);
    walk(&mut rig, &[(NEXT, &[c1])]);
}

#[test]
fn a_duplicate_and_a_copy_anchor_on_their_last_clip_and_a_press_on_a_selected_one_keeps_it() {
    let (mut rig, [c0, c1, ..]) = scene();
    rig.click(c0, NONE);
    rig.click(c1, SHIFT);
    rig.drag(c0, Begin, (0.0, 0), NONE);
    rig.drag(c0, End, (0.0, 0), NONE);
    walk(&mut rig, &[(PREV, &[c0])]);
    let (mut rig, [c0, c1, ..]) = scene();
    rig.click(c0, NONE);
    assert!(rig.perform(A::DuplicateSelection).changed);
    walk(&mut rig, &[(NEXT, &[c1])]);
    let (mut rig, [c0, c1, ..]) = scene();
    assert!(rig.whole_drag(c0, (960.0, 0), CTRL).changed);
    walk(&mut rig, &[(NEXT, &[c1])]);
}

fn crossing() -> (Rig, [ClipId; 6]) {
    let (mut p, asset, t) = project(48_000, 480_000, 4);
    let mut put = |track: usize, at: [i64; 3]| clip_at(&mut p, t[track], asset, at);
    let anchor = put(0, span(1_000, 2_000));
    let before = put(1, span(0, 1_500));
    let most = put(1, span(1_500, 1_400));
    put(1, span(2_000, 2_000));
    let first = put(2, span(1_000, 600));
    put(2, span(2_800, 700));
    let far = put(3, span(9_000, 100));
    (Rig::new(p), [anchor, before, most, first, far, ClipId(0)])
}

#[test]
fn another_track_gives_the_clip_with_most_overlap_then_earlier_start_then_nearest_start() {
    let (mut rig, [anchor, before, most, first, far, _]) = crossing();
    let (up, down) = (A::SelectTrackAbove, A::SelectTrackBelow);
    rig.click(anchor, NONE);
    #[rustfmt::skip]
    walk(&mut rig, &[
        (down, &[most]), (down, &[first]), (up, &[before]), (up, &[anchor]), (up, &[anchor]),
    ]);
    assert_eq!(rig.undo_len(), 0);
    rig.click(most, NONE);
    assert_eq!(rig.editor.play_start().0, 1_500);
    walk(&mut rig, &[(down, &[first])]);
    assert_eq!(rig.editor.play_start().0, 1_000);
    walk(&mut rig, &[(down, &[far])]);
    assert_eq!(rig.editor.play_start().0, 9_000);
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    let anchor = clip_at(&mut p, t[0], asset, span(5_000, 100));
    let early = clip_at(&mut p, t[1], asset, span(4_000, 100));
    clip_at(&mut p, t[1], asset, span(6_000, 100));
    let mut rig = Rig::new(p);
    rig.click(anchor, NONE);
    walk(&mut rig, &[(down, &[early])]);
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    let anchor = clip_at(&mut p, t[0], asset, span(1_000, 960));
    let left = clip_at(&mut p, t[1], asset, span(1_000, 480));
    clip_at(&mut p, t[1], asset, span(1_480, 480));
    let mut rig = Rig::new(p);
    rig.click(anchor, NONE);
    walk(&mut rig, &[(down, &[left])]);
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    let anchor = clip_at(&mut p, t[0], asset, span(5_000, 100));
    clip_at(&mut p, t[1], asset, span(100, 100));
    let near = clip_at(&mut p, t[1], asset, span(5_500, 100));
    let mut rig = Rig::new(p);
    rig.click(anchor, NONE);
    walk(&mut rig, &[(down, &[near])]);
}

#[test]
fn track_keys_without_an_anchor_start_at_the_first_or_last_track_with_clips() {
    let (mut rig, [c0, _, _, c3]) = scene();
    walk(&mut rig, &[(A::SelectTrackBelow, &[c0])]);
    rig.perform(A::Escape);
    walk(&mut rig, &[(A::SelectTrackAbove, &[c3])]);
}

#[test]
fn deleting_clips_is_one_undo_step_and_undo_restores_the_exact_project() {
    let (mut rig, [c0, c1, c2, c3]) = scene();
    let before = rig.project.snapshot();
    rig.click(c0, NONE);
    rig.click(c2, SHIFT);
    let applied = rig.perform(A::DeleteSelection);
    assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
    assert_eq!(
        rig.project.clips().keys().copied().collect::<Vec<_>>(),
        [c1, c3]
    );
    assert!(rig.selected().is_empty());
    let after = rig.project.snapshot();
    assert!(rig.undo().changed && rig.project == before);
    assert!(rig.redo().changed && rig.project == after);
    let nothing = rig.perform(A::DeleteSelection);
    assert!(!nothing.changed && nothing.message.is_some() && rig.undo_len() == 1);
}

#[test]
fn deleting_tracks_removes_their_clips_and_devices_in_one_undo_step() {
    let (mut p, asset, t) = project(48_000, 480_000, 4);
    clip_at(&mut p, t[0], asset, [100, 0, 2_500]);
    clip_at(&mut p, t[0], asset, [900, 0, 2_500]);
    let keep = clip_at(&mut p, t[1], asset, [500, 0, 2_500]);
    clip_at(&mut p, t[2], asset, [700, 0, 2_500]);
    add_device(&mut p, t[2]);
    add_device(&mut p, t[3]);
    let mut rig = Rig::new(p);
    let before = rig.project.snapshot();
    for (row, modifiers) in [(0, NONE), (2, CTRL), (3, CTRL)] {
        rig.act(click_track(row, modifiers));
    }
    assert!(rig.perform(A::DeleteSelection).changed && rig.undo_len() == 1);
    assert_eq!(rig.rows(), [t[1]]);
    assert_eq!(
        rig.project.clips().keys().copied().collect::<Vec<_>>(),
        [keep]
    );
    assert!(rig.selected_rows().is_empty() && rig.selected().is_empty());
    let after = rig.project.snapshot();
    assert!(rig.undo().changed && rig.project == before);
    assert!(rig.project.tracks()[2].devices.len() == 1 && rig.project.clips().len() == 4);
    assert!(rig.redo().changed && rig.project == after);
}

fn copy_of(of: Clip, id: u64, shift: i64) -> Clip {
    Clip {
        id: ClipId(id),
        start: Tick(of.start.0 + shift),
        ..of
    }
}

#[test]
fn duplicating_places_copies_directly_after_the_selection_keeping_the_layout() {
    let (mut rig, [c0, c1, c2, _]) = scene();
    rig.click(c0, NONE);
    rig.click(c2, SHIFT);
    let (before, next) = (world(&rig.project), rig.project.next_id());
    let applied = rig.perform(A::DuplicateSelection);
    assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
    let mut want = before.clips.clone();
    want.insert(ClipId(next), copy_of(rig.clip(c0), next, 1_440));
    want.insert(ClipId(next + 1), copy_of(rig.clip(c2), next + 1, 1_440));
    assert_eq!(world(&rig.project).clips, want);
    let copies = [ClipId(next), ClipId(next + 1)];
    assert_eq!(rig.selected_clips(), copies.into());
    assert_eq!(rig.editor.play_start().0, 960);
    let after = world(&rig.project);
    assert!(rig.undo().changed && world(&rig.project) == before);
    assert_eq!(rig.project.next_id(), next + 2);
    assert!(rig.redo().changed && world(&rig.project) == after);
    rig.click(c1, NONE);
    let next = rig.project.next_id();
    rig.perform(A::DuplicateSelection);
    assert_eq!(rig.clip(ClipId(next)), copy_of(rig.clip(c1), next, 960));
    assert_eq!(rig.selected(), [next]);
    rig.perform(A::DuplicateSelection);
    assert_eq!(rig.clip(ClipId(next + 1)).start.0, 3_840 + 2 * 960);
}

#[test]
fn duplicates_that_newly_overlap_say_so_once_and_refusals_make_no_step() {
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    for start in [0, 960, 1_920] {
        clip_at(&mut p, t[0], asset, [start, 0, 24_000]);
    }
    let mut rig = Rig::new(p);
    rig.perform(NEXT);
    rig.perform(NEXT_MORE);
    let applied = rig.perform(A::DuplicateSelection);
    assert_eq!(
        applied.message.as_deref(),
        Some("Clips overlap on T0: the engine plays both")
    );
    assert_eq!(rig.editor.message(), applied.message.as_deref());
    let again = rig.perform(A::DuplicateSelection);
    assert!(again.changed && again.message.is_none() && rig.editor.message().is_none());
    let steps = rig.undo_len();
    rig.act(click_track(0, NONE));
    let refused = |rig: &mut Rig| {
        let applied = rig.perform(A::DuplicateSelection);
        !applied.changed && applied.message.is_some_and(|m| !m.contains('\n'))
    };
    assert!(refused(&mut rig));
    assert!(rig.editor.message().is_some_and(|m| m.contains("tracks")));
    rig.perform(A::Escape);
    assert!(refused(&mut rig) && rig.undo_len() == steps);
    assert!(rig.editor.message().is_some_and(|m| !m.contains("tracks")));
    let (mut p, asset, t) = project(48_000, 480_000, 1);
    let late = p
        .add_clip(t[0], asset, Tick(MAX_TIME - 150), 0, 2_500)
        .unwrap();
    let mut rig = Rig::new(p);
    rig.click(late, NONE);
    let before = rig.project.snapshot();
    assert!(refused(&mut rig) && rig.project == before && rig.undo_len() == 0);
    assert_eq!(rig.selected(), [late.0]);
}

#[test]
fn the_play_start_is_rounded_and_limited_and_is_no_edit_and_leaves_the_selection_alone() {
    let (mut rig, [c0, ..]) = scene();
    rig.click(c0, NONE);
    let before = world(&rig.project);
    let (inf, top) = (f64::INFINITY, MAX_TIME);
    #[rustfmt::skip]
    let cases = [
        (1_200.4, 1_200), (1_200.5, 1_201), (-30.0, 0), (f64::NAN, 0),
        (inf, top), (1e30, top), (-inf, 0),
    ];
    for (tick, want) in cases {
        let applied = rig.act(Act::SetPlayStart { tick });
        assert!(!applied.changed && applied.message.is_none());
        assert_eq!(rig.editor.play_start().0, want, "{tick}");
    }
    assert!(world(&rig.project) == before && rig.undo_len() == 0 && rig.selected() == [c0.0]);
}

#[test]
fn the_duplicate_shift_is_the_largest_end_minus_the_smallest_start_whatever_the_ids() {
    let (mut p, asset, t) = project(48_000, 480_000, 3);
    let wide = clip_at(&mut p, t[0], asset, span(1_200, 4_000));
    let late = clip_at(&mut p, t[1], asset, span(3_000, 200));
    let early = clip_at(&mut p, t[2], asset, span(1_000, 500));
    let mut rig = Rig::new(p);
    rig.perform(A::SelectAll);
    let (before, next) = (world(&rig.project), rig.project.next_id());
    assert!(rig.perform(A::DuplicateSelection).changed);
    let mut want = before.clips.clone();
    for (offset, of) in [wide, late, early].into_iter().enumerate() {
        let id = next + offset as u64;
        want.insert(ClipId(id), copy_of(rig.clip(of), id, 4_200));
    }
    assert_eq!(world(&rig.project).clips, want);
}

fn shut_out(rig: &mut Rig) {
    let (before, steps, selected) = (world(&rig.project), rig.undo_len(), rig.selected_clips());
    let range = LoopRange {
        start: Tick(100),
        end: Tick(200),
    };
    let attempts = [
        rig.perform(A::DeleteSelection),
        rig.perform(A::DuplicateSelection),
        rig.perform(A::SplitAtPlayStart),
        rig.perform(A::NudgeRight { fine: false }),
        rig.perform(A::AddAudioTrack),
        rig.commit(Command::SetLoopRange(Some(range))),
        rig.act(Act::ToggleMute { track: 0 }),
        rig.act(gain(0, 0.5, ControlPhase::Instant)),
        rig.act(pan(0, 0.5, ControlPhase::Instant)),
    ];
    assert!(attempts.iter().all(|a| !a.changed && a.message.is_some()));
    assert!(world(&rig.project) == before && rig.undo_len() == steps);
    assert_eq!(rig.selected_clips(), selected);
}

#[test]
fn edits_are_refused_while_a_clip_trim_or_loop_gesture_is_open_and_the_release_stays_whole() {
    let (mut rig, [c0, c1, ..]) = scene();
    rig.click(c0, NONE);
    rig.editor.set_play_start(1_200.0);
    rig.drag(c0, Begin, (300.0, 0), CTRL);
    shut_out(&mut rig);
    assert!(rig.drag(c0, End, (300.0, 0), CTRL).changed && rig.undo_len() == 1);
    let copy = rig.project.clips().keys().last().copied().unwrap();
    assert_eq!(rig.project.clips().len(), 5);
    assert_eq!((rig.clip(c0).start.0, rig.clip(copy).start.0), (960, 1_260));
    rig.click(c1, NONE);
    rig.trim(c1, ClipEdge::End, Begin, 4_000.0);
    shut_out(&mut rig);
    let trimmed = rig.trim(c1, ClipEdge::End, End, 4_200.0);
    assert!(trimmed.changed && rig.undo_len() == 2 && rig.clip(c1).source_frames == 9_000);
    rig.act(pull(LoopGrab::New, Begin, (100.0, 300.0), NONE));
    shut_out(&mut rig);
    rig.act(pull(LoopGrab::New, End, (100.0, 300.0), NONE));
    assert_eq!(
        rig.project.loop_range().map(|r| (r.start.0, r.end.0)),
        Some((105, 300))
    );
    assert_eq!(rig.undo_len(), 3);
    assert!(rig.perform(A::DeleteSelection).changed);
}

#[test]
fn transport_and_project_actions_are_deferred_and_undo_and_redo_run_through_perform() {
    let (mut rig, [c0, ..]) = scene();
    rig.click(c0, NONE);
    let (before, play) = (rig.project.snapshot(), rig.editor.play_start());
    for action in [
        A::PlayStop,
        A::StopOrHome,
        A::NewProject,
        A::OpenProject,
        A::SaveProject,
    ] {
        let applied = rig.perform(action);
        assert_eq!(
            (applied.deferred, applied.changed, applied.message),
            (Some(action), false, None)
        );
    }
    assert!(rig.project == before && rig.undo_len() == 0 && rig.selected() == [c0.0]);
    assert_eq!(rig.editor.play_start(), play);
    rig.perform(A::DeleteSelection);
    assert!(rig.perform(A::Undo).changed && rig.project == before && !rig.perform(A::Undo).changed);
    assert!(rig.perform(A::Redo).changed && rig.project.clips().len() == 3);
    assert!(!rig.perform(A::Redo).changed);
}
