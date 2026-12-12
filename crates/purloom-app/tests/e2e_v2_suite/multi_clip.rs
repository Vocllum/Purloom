use std::collections::BTreeSet;

use purloom_features::{arranger, topbar, ClipKindVm, V2Action};
use purloom_gfx::Point;
use purloom_ui_core::{Key, Modifiers};

use crate::harness::{click_arrange_actions_tile, SilentE2eApp};

pub(crate) struct KickSelection {
    pub(crate) selected: Vec<u64>,
    pub(crate) untouched: u64,
}

pub(crate) fn clip_ids(app: &SilentE2eApp) -> BTreeSet<u64> {
    let project = app.studio().project();
    project
        .clips()
        .keys()
        .chain(project.note_clips().keys())
        .map(|id| id.0)
        .collect()
}

pub(crate) fn sorted(mut ids: Vec<u64>) -> Vec<u64> {
    ids.sort_unstable();
    ids
}

pub(crate) fn kick_clips_in_time_order(app: &SilentE2eApp) -> Vec<(u64, f64, f64)> {
    let kick = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .expect("Kick Audio track")
        .id;
    let mut clips: Vec<(u64, f64, f64)> = app
        .vm()
        .clips
        .iter()
        .filter(|c| c.track_id == kick)
        .map(|c| (c.id, c.start_tick, c.start_tick + c.length_ticks))
        .collect();
    clips.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert!(clips.len() >= 4, "the starter project has four Kick clips");
    clips
}

pub(crate) fn range_select_first_three_kick_clips(app: &mut SilentE2eApp) -> KickSelection {
    let clips = kick_clips_in_time_order(app);
    let kick = app
        .vm()
        .clips
        .iter()
        .find(|c| c.id == clips[0].0)
        .map(|c| c.track_id)
        .expect("first Kick clip");
    app.click_widget(arranger::ID_TOOL_RANGE);
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let lane = layout
        .rows
        .iter()
        .find(|r| r.track_id == kick && !r.is_auto_lane)
        .expect("Kick Audio lane")
        .lane;
    let from_tick = clips[0].1 + 1.0;
    let to_tick = (clips[2].2 + clips[3].1) * 0.5;
    let from = Point::new(layout.viewport.tick_to_x(from_tick), lane.center().y);
    let to = Point::new(layout.viewport.tick_to_x(to_tick), lane.center().y);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();

    let selected: Vec<u64> = clips[..3].iter().map(|c| c.0).collect();
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        sorted(selected.clone()),
        "the range drag selects the first three Kick clips"
    );
    assert!(app.workbench().arranger_range.is_some());
    KickSelection {
        selected,
        untouched: clips[3].0,
    }
}

pub(crate) fn multi_select_first_three_kick_clips(app: &mut SilentE2eApp) -> KickSelection {
    let selection = range_select_first_three_kick_clips(app);
    app.press_key(Key::Escape, Modifiers::default());
    assert!(app.workbench().arranger_range.is_none());
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        sorted(selection.selected.clone()),
        "Escape ends the range and keeps the three clips selected"
    );
    selection
}

pub(crate) fn assert_one_undo_restores(app: &mut SilentE2eApp, before: &BTreeSet<u64>) {
    let after = clip_ids(app);
    app.click_widget(topbar::ID_UNDO);
    assert_eq!(&clip_ids(app), before, "one Undo restores every clip");
    app.click_widget(topbar::ID_REDO);
    assert_eq!(
        clip_ids(app).len(),
        after.len(),
        "one Redo applies the whole operation again"
    );
}

fn delete_removes_every_selected_clip(app: &mut SilentE2eApp, selection: &KickSelection) {
    let before = clip_ids(app);
    assert_eq!(before.len(), 8);
    let edits = app.studio().edits();

    app.click_widget(arranger::ID_DEL_CLIP);

    let after = clip_ids(app);
    assert_eq!(after.len(), 5, "Delete removes all three selected clips");
    for id in &selection.selected {
        assert!(!after.contains(id), "clip {id} is gone");
    }
    assert!(after.contains(&selection.untouched));
    assert_eq!(app.studio().edits(), edits + 1, "one editor operation");
    assert_one_undo_restores(app, &before);
}

fn duplicate_copies_every_selected_clip(app: &mut SilentE2eApp, selection: &KickSelection) {
    let before = clip_ids(app);
    assert_eq!(before.len(), 8);
    let edits = app.studio().edits();

    app.click_widget(arranger::ID_DUP);

    let after = clip_ids(app);
    assert_eq!(after.len(), 11, "Duplicate copies all three selected clips");
    for id in &selection.selected {
        assert!(after.contains(id), "original {id} stays");
    }
    assert_eq!(app.studio().edits(), edits + 1, "one editor operation");

    app.tick();
    let copies: Vec<u64> = after.difference(&before).copied().collect();
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        copies,
        "the copies are the selection afterwards"
    );
    assert_one_undo_restores(app, &before);
}

#[test]
fn range_selection_delete_removes_every_selected_clip_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = range_select_first_three_kick_clips(&mut app);
    delete_removes_every_selected_clip(&mut app, &selection);
}

#[test]
fn range_selection_duplicate_copies_every_selected_clip_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = range_select_first_three_kick_clips(&mut app);
    duplicate_copies_every_selected_clip(&mut app, &selection);
}

#[test]
fn multi_selection_delete_removes_every_selected_clip_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = multi_select_first_three_kick_clips(&mut app);
    delete_removes_every_selected_clip(&mut app, &selection);
}

#[test]
fn multi_selection_duplicate_copies_every_selected_clip_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = multi_select_first_three_kick_clips(&mut app);
    duplicate_copies_every_selected_clip(&mut app, &selection);
}

#[test]
fn actions_menu_duplicate_copies_every_selected_clip_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = multi_select_first_three_kick_clips(&mut app);
    let before = clip_ids(&app);

    click_arrange_actions_tile(&mut app, "duplicate");

    let after = clip_ids(&app);
    assert_eq!(after.len(), 11);
    for id in &selection.selected {
        assert!(after.contains(id), "original {id} stays");
    }
    let copies: Vec<u64> = after.difference(&before).copied().collect();
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        copies,
        "the copies are the selection afterwards"
    );
    assert_one_undo_restores(&mut app, &before);
}

#[test]
fn delete_key_removes_every_selected_clip_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = multi_select_first_three_kick_clips(&mut app);
    let before = clip_ids(&app);

    app.press_key(Key::Delete, Modifiers::default());

    let after = clip_ids(&app);
    assert_eq!(after.len(), 5);
    assert!(after.contains(&selection.untouched));
    assert_one_undo_restores(&mut app, &before);
}

#[test]
fn split_cuts_the_selected_clip_under_the_playhead_even_when_it_is_not_the_first() {
    let mut app = SilentE2eApp::new();
    let selection = multi_select_first_three_kick_clips(&mut app);
    let before = clip_ids(&app);
    let second = selection.selected[1];
    let (start, end) = app
        .vm()
        .clips
        .iter()
        .find(|c| c.id == second)
        .map(|c| (c.start_tick, c.start_tick + c.length_ticks))
        .expect("second Kick clip");
    app.dispatch(&[V2Action::SetPlayheadTick((start + end) * 0.5)]);
    let edits = app.studio().edits();

    app.click_widget(arranger::ID_SPLIT);

    let after = clip_ids(&app);
    assert_eq!(after.len(), 9, "the clip under the playhead is cut in two");
    assert!(after.contains(&second));
    assert_eq!(app.studio().edits(), edits + 1, "one editor operation");
    assert_one_undo_restores(&mut app, &before);
}

#[test]
fn selection_across_audio_and_midi_tracks_is_deleted_and_copied_whole() {
    for (delete, expected) in [(true, 5usize), (false, 11)] {
        let mut app = SilentE2eApp::new();
        let audio = app
            .vm()
            .clips
            .iter()
            .find(|c| c.kind == ClipKindVm::Audio)
            .map(|c| c.id)
            .expect("an audio clip");
        let midi: Vec<u64> = app
            .vm()
            .clips
            .iter()
            .filter(|c| c.kind == ClipKindVm::Midi)
            .map(|c| c.id)
            .take(2)
            .collect();
        let picked: Vec<u64> = std::iter::once(audio).chain(midi).collect();
        {
            let vm = &mut app.workbench_mut().vm;
            vm.selected_clip_id = picked[0];
            vm.selected_clip_ids = picked.clone();
            vm.refresh_multi_select_summary();
        }
        app.tick();
        assert_eq!(
            sorted(app.vm().effective_selected_clip_ids()),
            sorted(picked.clone())
        );
        let before = clip_ids(&app);

        app.click_widget(if delete {
            arranger::ID_DEL_CLIP
        } else {
            arranger::ID_DUP
        });

        assert_eq!(clip_ids(&app).len(), expected, "delete: {delete}");
        assert_one_undo_restores(&mut app, &before);
    }
}

#[test]
fn clicking_one_clip_ends_the_multi_selection() {
    let mut app = SilentE2eApp::new();
    let selection = range_select_first_three_kick_clips(&mut app);
    let before = clip_ids(&app);
    app.click_widget(arranger::ID_TOOL_PTR);
    let second = selection.selected[1];

    app.click_widget(arranger::ID_CLIP_BASE.child(second));
    assert!(
        app.workbench().arranger_range.is_none(),
        "the range highlight ends with the selection it showed"
    );
    app.click_widget(arranger::ID_DUP);

    assert_eq!(clip_ids(&app).len(), before.len() + 1);
}

#[test]
fn partial_range_keeps_both_outside_edges_and_copies_only_the_inside() {
    for kind in [ClipKindVm::Audio, ClipKindVm::Midi] {
        for operation in [
            V2Action::SplitSelectedClip,
            V2Action::DeleteSelectedClip,
            V2Action::DuplicateSelectedClip,
        ] {
            let mut app = SilentE2eApp::new();
            let clip = app
                .vm()
                .clips
                .iter()
                .find(|c| c.kind == kind && c.length_ticks >= 24.0)
                .unwrap();
            let (id, track, begin, end) = (
                clip.id,
                clip.track_id,
                clip.start_tick.round() as i64,
                (clip.start_tick + clip.length_ticks).round() as i64,
            );
            let (lo, hi) = (begin + (end - begin) / 4, begin + (end - begin) / 2);
            let original = app.studio().project().snapshot();
            let before = clip_ids(&app);
            let edits = app.studio().edits();
            app.workbench_mut().arranger_range = Some((track, hi as f64, lo as f64));
            app.dispatch(std::slice::from_ref(&operation));
            app.tick();
            let mut pieces: Vec<_> = app
                .vm()
                .clips
                .iter()
                .filter(|c| c.id == id || !before.contains(&c.id))
                .map(|c| {
                    (
                        c.start_tick.round() as i64,
                        (c.start_tick + c.length_ticks).round() as i64,
                    )
                })
                .collect();
            pieces.sort();
            let expected = match operation {
                V2Action::SplitSelectedClip => vec![(begin, lo), (lo, hi), (hi, end)],
                V2Action::DeleteSelectedClip => vec![(begin, lo), (hi, end)],
                _ => vec![(begin, end), (hi, hi + hi - lo)],
            };
            assert_eq!(pieces, expected, "{kind:?} {operation:?}");
            assert_eq!(app.studio().edits(), edits + 1);
            let edited = app.studio().project().snapshot();
            app.dispatch(&[V2Action::Undo]);
            let restored = app.studio().project();
            assert_eq!(restored.clips(), original.clips());
            assert_eq!(restored.note_clips(), original.note_clips());
            app.dispatch(&[V2Action::Redo]);
            assert_eq!(app.studio().project().clips(), edited.clips());
            assert_eq!(app.studio().project().note_clips(), edited.note_clips());
        }
    }
}

#[test]
fn dragged_range_delete_keeps_the_ends_outside_two_different_clips() {
    let mut app = SilentE2eApp::new();
    let clips = kick_clips_in_time_order(&app);
    let track = app
        .vm()
        .clips
        .iter()
        .find(|c| c.id == clips[0].0)
        .unwrap()
        .track_id;
    app.click_widget(arranger::ID_TOOL_RANGE);
    app.workbench_mut().vm.arr_snap_enabled = false;
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let y = layout
        .rows
        .iter()
        .find(|row| row.track_id == track && !row.is_auto_lane)
        .unwrap()
        .lane
        .center()
        .y;
    let at = |index: usize| {
        Point::new(
            layout
                .viewport
                .tick_to_x((clips[index].1 + clips[index].2) * 0.5),
            y,
        )
    };
    app.drag_from_to(at(0), at(2), Modifiers::default());
    let (_, lo, hi) = app.workbench().arranger_range.unwrap();
    assert!(clips[0].1 < lo && lo < clips[0].2 && clips[2].1 < hi && hi < clips[2].2);
    let before = app.studio().project().snapshot();
    app.click_widget(arranger::ID_DEL_CLIP);
    let after = kick_extents(&app, track);
    assert_eq!(
        after,
        vec![
            (clips[0].1 as i64, lo.round() as i64),
            (hi.round() as i64, clips[2].2 as i64),
            (clips[3].1 as i64, clips[3].2 as i64)
        ]
    );
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips(), before.clips());
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(kick_extents(&app, track), after);
}

fn kick_extents(app: &SilentE2eApp, track: u64) -> Vec<(i64, i64)> {
    let mut spans: Vec<_> = app
        .vm()
        .clips
        .iter()
        .filter(|c| c.track_id == track)
        .map(|c| {
            (
                c.start_tick.round() as i64,
                (c.start_tick + c.length_ticks).round() as i64,
            )
        })
        .collect();
    spans.sort();
    spans
}
