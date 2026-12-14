use std::collections::BTreeMap;

use purloom_features::{arranger, selection_bar, sidebar, topbar, TrackKindVm, V2Action};
use purloom_gfx::Point;
use purloom_ui_core::{Key, Modifiers, WidgetId};

use crate::harness::{click_arrange_actions_tile, selection_bar_layout, SilentE2eApp};
use crate::multi_clip::{
    assert_one_undo_restores, clip_ids, kick_clips_in_time_order,
    multi_select_first_three_kick_clips, range_select_first_three_kick_clips, sorted,
    KickSelection,
};

const MENU_SPLIT: usize = 0;
const MENU_BOUNCE: usize = 2;
const MENU_DELETE: usize = 4;

#[derive(Clone, Copy, Debug)]
enum Pick {
    Range,
    Multi,
}

const PICKS: [Pick; 2] = [Pick::Range, Pick::Multi];

fn select_three(app: &mut SilentE2eApp, pick: Pick) -> KickSelection {
    let selection = match pick {
        Pick::Range => range_select_first_three_kick_clips(app),
        Pick::Multi => multi_select_first_three_kick_clips(app),
    };
    app.click_widget(arranger::ID_TOOL_PTR);
    selection
}

fn clip_widget(id: u64) -> WidgetId {
    arranger::ID_CLIP_BASE.child(id)
}

fn alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..Modifiers::default()
    }
}

fn clip_starts(app: &SilentE2eApp) -> BTreeMap<u64, f64> {
    app.vm()
        .clips
        .iter()
        .map(|c| (c.id, c.start_tick))
        .collect()
}

fn overlapping_clip_pair(app: &SilentE2eApp) -> (u64, u64, f64) {
    let clips: Vec<(u64, u64, f64, f64)> = app
        .vm()
        .clips
        .iter()
        .map(|c| {
            (
                c.id,
                c.track_id,
                c.start_tick,
                c.start_tick + c.length_ticks,
            )
        })
        .collect();
    let mut widest: Option<(u64, u64, f64, f64)> = None;
    for a in &clips {
        for b in &clips {
            if a.1 != b.1 && a.0 < b.0 {
                let lo = a.2.max(b.2);
                let hi = a.3.min(b.3);
                if hi - lo > widest.map_or(16.0, |w| w.3 - w.2)
                    && app.hit_rect(clip_widget(a.0)).is_some()
                    && app.hit_rect(clip_widget(b.0)).is_some()
                {
                    widest = Some((a.0, b.0, lo, hi));
                }
            }
        }
    }
    let (a, b, lo, hi) =
        widest.expect("two clips on different tracks overlap in time and are both on screen");
    (a, b, (lo + hi) * 0.5)
}

fn clip_extent(app: &SilentE2eApp, id: u64) -> (f64, f64) {
    app.vm()
        .clips
        .iter()
        .find(|c| c.id == id)
        .map(|c| (c.start_tick, c.length_ticks))
        .unwrap_or_else(|| panic!("clip {id} is gone"))
}

fn select_both(app: &mut SilentE2eApp, a: u64, b: u64) {
    {
        let vm = &mut app.workbench_mut().vm;
        vm.selected_clip_id = a;
        vm.selected_clip_ids = vec![a, b];
        vm.refresh_multi_select_summary();
    }
    app.tick();
}

#[test]
fn the_context_menu_helpers_open_the_menu_of_the_clip_that_was_clicked() {
    let mut app = SilentE2eApp::new();
    let target = kick_clips_in_time_order(&app)[1].0;

    app.right_click_widget(clip_widget(target));

    assert_eq!(app.vm().effective_selected_clip_ids(), vec![target]);
    assert_eq!(
        app.context_menu_item_points().len(),
        5,
        "分割、合并片段、并轨、颜色和删除"
    );
}

#[test]
fn right_click_on_a_selected_clip_keeps_the_whole_selection() {
    for pick in PICKS {
        let mut app = SilentE2eApp::new();
        let selection = select_three(&mut app, pick);
        assert_eq!(
            sorted(app.vm().effective_selected_clip_ids()),
            sorted(selection.selected.clone()),
            "{pick:?}: three clips are selected before the right click"
        );
        let edits = app.studio().edits();
        let range = app.workbench().arranger_range;

        app.right_click_widget(clip_widget(selection.selected[1]));

        assert_eq!(
            sorted(app.vm().effective_selected_clip_ids()),
            sorted(selection.selected.clone()),
            "{pick:?}: the selection survives the right click"
        );
        assert_eq!(
            app.workbench().arranger_range,
            range,
            "{pick:?}: so does the range highlight"
        );
        assert_eq!(
            app.studio().edits(),
            edits,
            "{pick:?}: a right click is not an edit"
        );
    }
}

#[test]
fn right_click_delete_removes_every_selected_clip_in_one_undo() {
    for pick in PICKS {
        let mut app = SilentE2eApp::new();
        let selection = select_three(&mut app, pick);
        let before = clip_ids(&app);

        app.right_click_widget(clip_widget(selection.selected[1]));
        app.click_context_menu_item(MENU_DELETE);

        let after = clip_ids(&app);
        assert_eq!(
            after.len(),
            before.len() - 3,
            "{pick:?}: Delete removes the three selected clips"
        );
        for id in &selection.selected {
            assert!(!after.contains(id), "{pick:?}: clip {id} is gone");
        }
        assert!(after.contains(&selection.untouched));
        assert_one_undo_restores(&mut app, &before);
    }
}

#[test]
fn right_click_split_uses_the_pressed_tick_without_seeking() {
    for snap in [false, true] {
        let mut app = SilentE2eApp::new();
        let (a, b, at) = overlapping_clip_pair(&app);
        select_both(&mut app, a, b);
        app.dispatch(&[V2Action::SetPlayheadTick(27.0)]);
        app.workbench_mut().vm.arr_snap_enabled = snap;
        app.workbench_mut().vm.snap_label = "1/16".into();
        let before = clip_ids(&app);
        let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
        let raw = (at / 240.0).round() * 240.0 + 37.0;
        let target = if snap { raw - 37.0 } else { raw };
        let point = Point::new(
            layout.viewport.tick_to_x(raw),
            app.require_hit(clip_widget(a)).center().y,
        );
        app.right_click_point(point);
        app.click_context_menu_item(MENU_SPLIT);
        let cuts: Vec<_> = app
            .vm()
            .clips
            .iter()
            .filter(|c| !before.contains(&c.id))
            .map(|c| c.start_tick)
            .collect();
        assert_eq!(cuts, vec![target, target]);
        assert_eq!(app.studio().editor().play_start().0, 27);
        assert_one_undo_restores(&mut app, &before);
    }
}

#[test]
fn ctrl_and_command_toggle_whole_clips_across_tracks_and_clear_the_last_one() {
    let mut app = SilentE2eApp::new();
    let (a, b, _) = overlapping_clip_pair(&app);
    let before = clip_ids(&app);
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let cmd = Modifiers {
        meta: true,
        ..Default::default()
    };
    app.click_widget(clip_widget(a));
    app.click_widget_mods(clip_widget(b), ctrl);
    assert_eq!(app.vm().effective_selected_clip_ids(), vec![a, b]);
    assert_eq!(app.vm().selected_clip_id, b);
    app.click_widget_mods(clip_widget(b), cmd);
    assert_eq!(app.vm().effective_selected_clip_ids(), vec![a]);
    assert_eq!(
        app.vm().selected_track_id,
        app.vm().selected_clip().unwrap().track_id
    );
    app.click_widget_mods(clip_widget(a), ctrl);
    app.tick();
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    assert!(app.studio().editor().selection().clips.is_empty());
    assert!(app.studio().editor().selection().note_clips.is_empty());
    app.press_key(Key::Delete, Modifiers::default());
    assert_eq!(clip_ids(&app), before);
}

#[test]
fn context_color_changes_only_the_selected_clips_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let (a, b, _) = overlapping_clip_pair(&app);
    select_both(&mut app, a, b);
    let colors = |app: &SilentE2eApp| {
        app.vm()
            .clips
            .iter()
            .map(|c| (c.id, c.custom_color))
            .collect::<BTreeMap<_, _>>()
    };
    let before = colors(&app);
    app.right_click_widget(clip_widget(a));
    app.click_context_menu_item(3);
    assert!(app.vm().color_picker_open);
    let anchor = app.require_hit(purloom_features::inspector::ID_CLIP_SWATCH);
    let (_, swatches, _, _) = crate::harness::compute_color_picker_rects(anchor, app.win_rect());
    app.click_point(swatches[5].center());
    app.tick();
    let after = colors(&app);
    assert_ne!(after[&a], before[&a]);
    assert_eq!(after[&a], after[&b]);
    for (id, color) in &before {
        if *id != a && *id != b {
            assert_eq!(&after[id], color);
        }
    }
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(colors(&app), before);
}

#[test]
fn right_click_on_a_clip_outside_the_selection_selects_only_that_clip() {
    for pick in PICKS {
        let mut app = SilentE2eApp::new();
        let selection = select_three(&mut app, pick);

        app.right_click_widget(clip_widget(selection.untouched));

        assert_eq!(
            app.vm().effective_selected_clip_ids(),
            vec![selection.untouched],
            "{pick:?}"
        );
    }

    let mut app = SilentE2eApp::new();
    let selection = select_three(&mut app, Pick::Range);
    app.click_widget(arranger::ID_DEL_CLIP);
    app.tick();
    app.right_click_widget(clip_widget(selection.untouched));
    assert_eq!(
        app.vm().effective_selected_clip_ids(),
        vec![selection.untouched],
        "after a batch was deleted"
    );
}

#[test]
fn right_click_outside_the_selection_ends_the_range_highlight() {
    let mut app = SilentE2eApp::new();
    let selection = select_three(&mut app, Pick::Range);

    app.right_click_widget(clip_widget(selection.untouched));

    assert_eq!(
        app.vm().effective_selected_clip_ids(),
        vec![selection.untouched]
    );
    assert!(
        app.workbench().arranger_range.is_none(),
        "the range highlight ends with the selection it showed"
    );
    let bar = selection_bar_layout(&app).expect("the bar of the one clip");
    assert!(
        !matches!(bar.context_badge, "区间" | "多选"),
        "the bar is the one of a single clip, not '{}'",
        bar.context_badge
    );
}

#[test]
fn right_click_delete_outside_the_selection_removes_only_that_clip() {
    for pick in PICKS {
        let mut app = SilentE2eApp::new();
        let selection = select_three(&mut app, pick);
        let before = clip_ids(&app);

        app.right_click_widget(clip_widget(selection.untouched));
        app.click_context_menu_item(MENU_DELETE);

        let after = clip_ids(&app);
        assert_eq!(after.len(), before.len() - 1, "{pick:?}");
        assert!(!after.contains(&selection.untouched), "{pick:?}");
        for id in &selection.selected {
            assert!(after.contains(id), "{pick:?}: clip {id} stays");
        }
        assert_one_undo_restores(&mut app, &before);
    }
}

#[test]
fn alt_dragging_a_selected_clip_copies_the_whole_selection_in_one_undo() {
    let mut app = SilentE2eApp::new();
    let selection = select_three(&mut app, Pick::Range);
    let before = clip_ids(&app);
    let starts_before = clip_starts(&app);
    let from = app.require_hit(clip_widget(selection.selected[1])).center();
    let to = Point::new(from.x + 30.0, from.y);

    app.drag_from_to(from, to, alt());

    let after = clip_ids(&app);
    assert_eq!(
        after.len(),
        before.len() + 3,
        "Alt-dragging one selected clip copies all three"
    );
    let starts_after = clip_starts(&app);
    for id in &before {
        assert_eq!(starts_after[id], starts_before[id], "original {id} stays");
    }
    let mut originals: Vec<(f64, u64)> = selection
        .selected
        .iter()
        .map(|id| (starts_before[id], *id))
        .collect();
    originals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut copies: Vec<(f64, u64)> = after
        .difference(&before)
        .map(|id| (starts_after[id], *id))
        .collect();
    copies.sort_by(|a, b| a.0.total_cmp(&b.0));
    let offsets: Vec<f64> = originals
        .iter()
        .zip(&copies)
        .map(|(o, c)| c.0 - o.0)
        .collect();
    assert!(
        offsets.iter().all(|d| (d - offsets[0]).abs() < 1.0),
        "every copy sits the same distance from its original: {offsets:?}"
    );
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        sorted(copies.iter().map(|c| c.1).collect()),
        "the copies are the selection afterwards"
    );
    assert!(app.workbench().arranger_range.is_none());
    assert_one_undo_restores(&mut app, &before);
}

#[test]
fn alt_dragging_a_clip_outside_the_selection_copies_only_that_clip() {
    for pick in PICKS {
        let mut app = SilentE2eApp::new();
        let selection = select_three(&mut app, pick);
        let before = clip_ids(&app);
        let from = app.require_hit(clip_widget(selection.untouched)).center();

        app.drag_from_to(from, Point::new(from.x + 30.0, from.y), alt());

        let after = clip_ids(&app);
        assert_eq!(after.len(), before.len() + 1, "{pick:?}");
        let copies: Vec<u64> = after.difference(&before).copied().collect();
        assert_eq!(
            sorted(app.vm().effective_selected_clip_ids()),
            copies,
            "{pick:?}: the copy is selected"
        );
        assert_one_undo_restores(&mut app, &before);
    }
}

#[test]
fn escape_cancels_an_alt_drag_without_changing_anything() {
    let mut app = SilentE2eApp::new();
    let selection = select_three(&mut app, Pick::Multi);
    let before = clip_ids(&app);
    let edits = app.studio().edits();
    let from = app.require_hit(clip_widget(selection.selected[1])).center();
    let to = Point::new(from.x + 30.0, from.y);

    app.drag_hold_from_to(from, to, alt());
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);

    assert_eq!(clip_ids(&app), before, "no clip was copied");
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        sorted(selection.selected.clone()),
        "the selection is unchanged"
    );
    assert_eq!(app.studio().edits(), edits, "nothing was committed");
}

#[test]
fn after_deleting_the_selection_nothing_is_selected() {
    let mut app = SilentE2eApp::new();
    let _ = select_three(&mut app, Pick::Range);
    let track = app.vm().selected_track_id;

    app.click_widget(arranger::ID_DEL_CLIP);

    for when in ["right after the click", "after one more frame"] {
        assert_eq!(app.vm().selected_clip_id, 0, "{when}: no primary clip");
        assert!(
            app.vm().effective_selected_clip_ids().is_empty(),
            "{when}: no selected clips"
        );
        let editor = app.studio().editor().selection();
        assert!(
            editor.clips.is_empty() && editor.note_clips.is_empty(),
            "{when}: the editor selects nothing"
        );
        assert!(
            app.workbench().arranger_range.is_none(),
            "{when}: no range highlight"
        );
        assert!(
            selection_bar_layout(&app).is_none(),
            "{when}: the selection bar is gone"
        );
        assert_eq!(app.vm().selected_track_id, track, "{when}: same track");
        app.tick();
    }
}

#[test]
fn pressing_delete_again_removes_nothing() {
    let mut app = SilentE2eApp::new();
    let _ = select_three(&mut app, Pick::Range);
    let before = clip_ids(&app);
    let tracks = app.vm().tracks.len();
    app.click_widget(arranger::ID_DEL_CLIP);
    app.tick();
    let after_first = clip_ids(&app);
    assert_eq!(after_first.len(), before.len() - 3);

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        clip_ids(&app),
        after_first,
        "the second Delete removes no clip"
    );
    assert_eq!(app.vm().tracks.len(), tracks, "and no track");
    app.click_widget(topbar::ID_UNDO);
    assert_eq!(
        clip_ids(&app),
        before,
        "one Undo brings back the three clips the first Delete removed"
    );
}

#[test]
fn duplicating_a_range_selection_ends_the_range_highlight() {
    for via_menu in [false, true] {
        let mut app = SilentE2eApp::new();
        let _ = select_three(&mut app, Pick::Range);
        let before = clip_ids(&app);

        if via_menu {
            click_arrange_actions_tile(&mut app, "duplicate");
        } else {
            app.click_widget(arranger::ID_DUP);
        }
        app.tick();

        let copies: Vec<u64> = clip_ids(&app).difference(&before).copied().collect();
        let at = if via_menu {
            "Actions menu"
        } else {
            "bar button"
        };
        assert_eq!(copies.len(), 3, "{at}");
        assert_eq!(
            sorted(app.vm().effective_selected_clip_ids()),
            copies,
            "{at}: the copies are the selection"
        );
        assert!(
            app.workbench().arranger_range.is_none(),
            "{at}: the range highlight ends"
        );
        let bar = selection_bar_layout(&app).expect("a selection bar");
        assert_eq!(bar.context_badge, "多选", "{at}");
        assert!(
            bar.buttons.iter().any(|b| b.id == arranger::ID_DUP),
            "{at}: the copy key is there"
        );
        assert!(
            !bar.buttons
                .iter()
                .any(|b| b.id == selection_bar::ID_SELBAR_LOOP_RANGE),
            "{at}: the loop key of the range bar is gone"
        );
    }
}

#[test]
fn splitting_two_selected_clips_on_two_tracks_is_one_undo() {
    let mut app = SilentE2eApp::new();
    let (a, b, at) = overlapping_clip_pair(&app);
    select_both(&mut app, a, b);
    app.dispatch(&[V2Action::SetPlayheadTick(at)]);
    let before = clip_ids(&app);

    app.click_widget(arranger::ID_SPLIT);

    assert_eq!(clip_ids(&app).len(), before.len() + 2);
    assert_one_undo_restores(&mut app, &before);
}

#[test]
fn the_slice_gesture_cuts_only_the_clip_it_crosses() {
    let mut app = SilentE2eApp::new();
    let (a, b, at) = overlapping_clip_pair(&app);
    select_both(&mut app, a, b);
    app.click_widget(arranger::ID_TOOL_SLICE);
    let before = clip_ids(&app);
    let b_before = clip_extent(&app, b);
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let y = app.require_hit(clip_widget(a)).center().y;
    let x = layout.viewport.tick_to_x(at);

    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        sorted(vec![a, b])
    );
    app.drag_from_to(
        Point::new(x, y),
        Point::new(x + 12.0, y),
        Modifiers::default(),
    );

    let cut = app.vm().playhead_tick;
    assert!(
        cut > b_before.0 + 1.0 && cut < b_before.0 + b_before.1 - 1.0,
        "the cut at {cut} is also inside the other clip's extent {b_before:?}"
    );

    assert_eq!(
        clip_ids(&app).len(),
        before.len() + 1,
        "only the clip the gesture crosses is cut"
    );
    assert_eq!(
        clip_extent(&app, b),
        b_before,
        "the other selected clip is untouched"
    );
    assert_one_undo_restores(&mut app, &before);
}

#[test]
fn opening_a_project_selects_the_first_clip_of_the_selected_track() {
    let app = SilentE2eApp::new();
    let track = app.vm().selected_track_id;
    let first = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == track)
        .map_or(0, |c| c.id);
    assert_ne!(track, 0, "a track is selected");
    assert_eq!(app.vm().selected_clip_id, first);
}

#[test]
fn delete_with_a_track_header_selected_still_removes_the_track() {
    let mut app = SilentE2eApp::new();
    let track = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .expect("Kick Audio track")
        .id;
    app.click_widget(arranger::ID_TRACK_BASE.child(track));
    let tracks = app.vm().tracks.len();

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(app.vm().tracks.len(), tracks - 1, "the track is removed");
    app.click_widget(topbar::ID_UNDO);
    assert_eq!(app.vm().tracks.len(), tracks, "one Undo brings it back");
}

#[test]
fn delete_with_a_new_empty_track_selected_removes_that_track() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Empty".to_owned()),
    }]);
    let tracks = app.vm().tracks.len();
    assert_eq!(app.vm().selected_clip_id, 0, "the new track has no clip");

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        app.vm().tracks.len(),
        tracks - 1,
        "the new track is removed"
    );
}

#[test]
fn delete_with_a_new_empty_track_selected_after_a_clip_delete_removes_that_track() {
    let mut app = SilentE2eApp::new();
    let _ = select_three(&mut app, Pick::Range);
    app.click_widget(arranger::ID_DEL_CLIP);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Empty".to_owned()),
    }]);
    let tracks = app.vm().tracks.len();
    assert_eq!(app.vm().selected_clip_id, 0, "the new track has no clip");

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        app.vm().tracks.len(),
        tracks - 1,
        "the new track is removed even though clips were deleted before"
    );
}

#[test]
fn delete_with_an_empty_track_picked_in_the_project_list_removes_it_after_a_clip_delete() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Empty".to_owned()),
    }]);
    let empty = app.vm().selected_track_id;
    let _ = select_three(&mut app, Pick::Range);
    app.click_widget(arranger::ID_DEL_CLIP);
    app.click_widget(sidebar::ID_TAB_PROJECT);
    app.click_widget(sidebar::ID_PROJ_TRACK_BASE.child(empty));
    assert_eq!(
        app.vm().selected_track_id,
        empty,
        "the project list picked the empty track"
    );
    assert_eq!(app.vm().selected_clip_id, 0, "the empty track has no clip");
    let tracks = app.vm().tracks.len();

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        app.vm().tracks.len(),
        tracks - 1,
        "the picked track is removed even though clips were deleted before"
    );
}

const MENU_CONSOLIDATE: usize = 1;

fn tracks_and_clips(app: &SilentE2eApp) -> (usize, usize) {
    (app.vm().tracks.len(), clip_ids(app).len())
}

fn track_named(app: &SilentE2eApp, name: &str) -> u64 {
    app.vm()
        .tracks
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("track {name}"))
        .id
}

fn clips_of(app: &SilentE2eApp, track: u64) -> Vec<u64> {
    let mut clips: Vec<(u64, f64)> = app
        .vm()
        .clips
        .iter()
        .filter(|c| c.track_id == track)
        .map(|c| (c.id, c.start_tick))
        .collect();
    clips.sort_by(|a, b| a.1.total_cmp(&b.1));
    clips.into_iter().map(|c| c.0).collect()
}

#[test]
fn delete_right_after_undoing_an_added_track_removes_nothing() {
    let mut app = SilentE2eApp::new();
    let before = tracks_and_clips(&app);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Empty".to_owned()),
    }]);
    app.click_widget(topbar::ID_UNDO);
    assert_eq!(
        tracks_and_clips(&app),
        before,
        "Undo takes the added track away again"
    );

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        tracks_and_clips(&app),
        before,
        "the track Undo left selected was nobody's pick, so Delete leaves every track and clip alone"
    );
}

#[test]
fn delete_after_deleting_a_track_removes_no_second_track() {
    let mut app = SilentE2eApp::new();
    let kick = track_named(&app, "Kick Audio");
    app.click_widget(arranger::ID_TRACK_BASE.child(kick));
    let before = tracks_and_clips(&app);

    app.press_key(Key::Delete, Modifiers::default());
    let after_first = tracks_and_clips(&app);
    assert_eq!(after_first.0, before.0 - 1, "the picked track is removed");

    for press in 2..=3 {
        app.press_key(Key::Delete, Modifiers::default());
        assert_eq!(
            tracks_and_clips(&app),
            after_first,
            "Delete press {press} removes nothing: the track the selection moved to was not picked"
        );
    }
    app.click_widget(topbar::ID_UNDO);
    assert_eq!(
        tracks_and_clips(&app),
        before,
        "one Undo brings the picked track back"
    );
}

#[test]
fn after_deleting_one_clip_pressing_delete_again_removes_nothing() {
    let mut app = SilentE2eApp::new();
    let second = kick_clips_in_time_order(&app)[1].0;
    app.click_widget(clip_widget(second));
    let before = tracks_and_clips(&app);

    app.click_widget(arranger::ID_DEL_CLIP);
    let after_first = tracks_and_clips(&app);
    assert_eq!(
        after_first,
        (before.0, before.1 - 1),
        "the bar button removes the one selected clip"
    );

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        tracks_and_clips(&app),
        after_first,
        "the second Delete removes no clip and no track"
    );
}

#[test]
fn after_the_delete_key_removed_the_selection_pressing_delete_again_removes_nothing() {
    let mut app = SilentE2eApp::new();
    let _ = select_three(&mut app, Pick::Multi);
    let before = tracks_and_clips(&app);

    app.press_key(Key::Delete, Modifiers::default());
    let after_first = tracks_and_clips(&app);
    assert_eq!(
        after_first,
        (before.0, before.1 - 3),
        "the key removes the three selected clips"
    );

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        tracks_and_clips(&app),
        after_first,
        "the second Delete removes no clip and no track"
    );
}

#[test]
fn after_the_menu_delete_pressing_delete_again_removes_nothing() {
    let mut app = SilentE2eApp::new();
    let selection = select_three(&mut app, Pick::Range);
    let before = tracks_and_clips(&app);

    app.right_click_widget(clip_widget(selection.selected[1]));
    app.click_context_menu_item(MENU_DELETE);
    let after_first = tracks_and_clips(&app);
    assert_eq!(
        after_first,
        (before.0, before.1 - 3),
        "the menu removes the three selected clips"
    );

    app.press_key(Key::Delete, Modifiers::default());

    assert_eq!(
        tracks_and_clips(&app),
        after_first,
        "the second Delete removes no clip and no track"
    );
}

#[test]
fn right_click_consolidate_merges_the_selected_clips_and_not_what_the_editor_still_holds() {
    let mut app = SilentE2eApp::new();
    let keys = clips_of(&app, track_named(&app, "Keys"));
    assert_eq!(keys.len(), 2, "the starter project has two Keys clips");
    let drums = clips_of(&app, track_named(&app, "Drums"))[0];
    app.click_widget(clip_widget(drums));
    select_both(&mut app, keys[0], keys[1]);
    let before = clip_ids(&app);

    app.right_click_widget(clip_widget(keys[1]));
    app.click_context_menu_item(MENU_CONSOLIDATE);

    let after = clip_ids(&app);
    assert_eq!(
        after.len(),
        before.len() - 1,
        "the two Keys clips become one"
    );
    assert!(
        !after.contains(&keys[0]) && !after.contains(&keys[1]),
        "both Keys clips are merged away"
    );
    assert!(
        after.contains(&drums),
        "the clip the editor still held is not merged in"
    );
    app.click_widget(topbar::ID_UNDO);
    assert_eq!(clip_ids(&app), before, "one Undo restores both Keys clips");
}

#[test]
fn right_click_on_a_selected_clip_leaves_the_selected_track_alone() {
    let mut app = SilentE2eApp::new();
    let keys_track = track_named(&app, "Keys");
    let keys = clips_of(&app, keys_track);
    let bass = clips_of(&app, track_named(&app, "Bass"))[0];
    app.click_widget(clip_widget(keys[0]));
    select_both(&mut app, keys[0], bass);
    assert_eq!(
        app.vm().selected_track_id,
        keys_track,
        "the user was working on the Keys track"
    );

    app.right_click_widget(clip_widget(bass));

    assert_eq!(
        app.vm().selected_track_id,
        keys_track,
        "the inspector and the device dock stay on the track the user was working on"
    );
    assert_eq!(
        sorted(app.vm().effective_selected_clip_ids()),
        sorted(vec![keys[0], bass]),
        "the selection is unchanged"
    );
}

#[test]
fn dragging_a_selection_uses_the_pointer_delta_for_move_and_copy() {
    for copy in [true, false] {
        let mut app = SilentE2eApp::new();
        let selection = select_three(&mut app, Pick::Multi);
        let before = clip_starts(&app);
        let from = app.require_hit(clip_widget(selection.selected[1])).center();
        let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
        let shift = app.vm().bar_ticks();
        let to = Point::new(
            from.x + (shift * layout.viewport.px_per_tick) as f32,
            from.y,
        );
        app.drag_from_to(
            from,
            to,
            Modifiers {
                alt: copy,
                ..Modifiers::default()
            },
        );
        let after = clip_starts(&app);
        let mut expected: Vec<_> = selection
            .selected
            .iter()
            .map(|id| (before[id] + shift).round() as i64)
            .collect();
        let mut actual: Vec<_> = app
            .vm()
            .effective_selected_clip_ids()
            .iter()
            .map(|id| after[id].round() as i64)
            .collect();
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected, "copy={copy}");
        for (id, start) in &before {
            if copy || !selection.selected.contains(id) {
                assert_eq!(after[id], *start);
            }
        }
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(clip_starts(&app), before);
        app.dispatch(&[V2Action::Redo]);
        assert_eq!(clip_starts(&app), after);
    }
}

#[test]
fn moving_three_clips_previews_every_member_and_escape_commits_nothing() {
    let mut app = SilentE2eApp::new();
    let selection = select_three(&mut app, Pick::Multi);
    let before = clip_starts(&app);
    let edits = app.studio().edits();
    let from = app.require_hit(clip_widget(selection.selected[1])).center();
    let to = Point::new(from.x + 35.0, from.y);
    let held = app.drag_hold_from_to(from, to, Modifiers::default());
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(held.frame.frame.overlay.drag_ghosts.len(), 3);
    assert_eq!(app.tick().frame.frame.overlay.drag_ghosts.len(), 3);
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    assert_eq!(clip_starts(&app), before);
    assert_eq!(app.studio().edits(), edits);
    assert!(app.tick().frame.frame.overlay.drag_ghosts.is_empty());
}

fn mixed_selection(app: &mut SilentE2eApp) -> Vec<purloom_core::ClipId> {
    let p = app.studio().project();
    let mut ids: Vec<_> = p.clips().keys().take(2).copied().collect();
    ids.extend(
        p.note_clips()
            .values()
            .filter(|c| !c.notes().is_empty())
            .take(2)
            .map(|c| c.id),
    );
    assert_eq!(ids.len(), 4);
    app.set_viewport(2400, 1200, 1.0);
    let vm = &mut app.workbench_mut().vm;
    vm.selected_clip_id = ids[2].0;
    vm.selected_clip_ids = ids.iter().map(|c| c.0).collect();
    vm.refresh_multi_select_summary();
    app.tick();
    ids
}

#[test]
fn mixed_selection_bar_and_menu_process_only_matching_clips_in_one_undo() {
    for menu in [true, false] {
        for (key, button) in [
            ("reverse", selection_bar::ID_SELBAR_REVERSE),
            ("normalize", selection_bar::ID_SELBAR_NORMALIZE),
            ("octave_up", selection_bar::ID_SELBAR_OCTAVE_UP),
        ] {
            let mut app = SilentE2eApp::new();
            let ids = mixed_selection(&mut app);
            let before = app.studio().project().snapshot();
            let edits = app.studio().edits();
            if menu {
                click_arrange_actions_tile(&mut app, key);
            } else {
                app.click_widget(button);
            }
            assert_eq!(app.studio().edits(), edits + 1, "{key} menu={menu}");
            for &id in before.clips().keys() {
                let mut expected = before.clip_mix_props(id).copied().unwrap_or_default();
                if ids.contains(&id) {
                    match key {
                        "reverse" => expected.reverse = !expected.reverse,
                        "normalize" => {
                            let peak = app
                                .studio()
                                .clip_peaks(id, 4096)
                                .iter()
                                .map(|(lo, hi)| lo.abs().max(hi.abs()))
                                .fold(0.0f32, f32::max);
                            assert!(peak > 0.0);
                            expected.gain_db = -0.3 - 20.0 * peak.log10();
                        }
                        _ => {}
                    }
                }
                assert_eq!(app.studio().clip_mix_props(id), expected, "{id:?} {key}");
            }
            for (&id, nc) in before.note_clips() {
                let current = app.studio().project().note_clip(id).unwrap();
                let mut notes = nc.notes().to_vec();
                if key == "octave_up" && ids.contains(&id) {
                    for note in &mut notes {
                        note.key = note.key.saturating_add(12).min(127);
                    }
                }
                assert_eq!(current.notes(), notes);
            }
            app.dispatch(&[V2Action::Undo]);
            assert_eq!(app.studio().project().note_clips(), before.note_clips());
            for &id in before.clips().keys() {
                assert_eq!(
                    app.studio().clip_mix_props(id),
                    before.clip_mix_props(id).copied().unwrap_or_default()
                );
            }
        }
    }
}

#[test]
fn track_bounce_header_prints_the_last_hit_but_clip_menu_obeys_the_range() {
    use purloom_core::{ClipId, Tick};

    for header in [false, true] {
        let mut app = SilentE2eApp::new();
        let kick = track_named(&app, "Kick Audio");
        let pick = select_three(&mut app, Pick::Range);
        let (_, a, b) = app.workbench().arranger_range.unwrap();
        let before = app.studio().project().snapshot();
        let last = &before.clips()[&ClipId(pick.untouched)];
        let (start, end) = if header {
            app.right_click_widget(arranger::ID_TRACK_BASE.child(kick));
            (Tick(0), before.clip_end(last.id).unwrap())
        } else {
            app.right_click_widget(clip_widget(pick.selected[1]));
            (Tick(a.min(b).round() as i64), Tick(a.max(b).round() as i64))
        };
        app.click_context_menu_item(MENU_BOUNCE);
        let p = app.studio().project();
        assert_eq!(p.tracks().len(), before.tracks().len() + 1);
        let printed = &p.clips()[&ClipId(app.vm().selected_clip_id)];
        assert!(before.track(printed.track).is_none());
        assert_eq!(printed.track.0, app.vm().selected_track_id);
        assert_eq!(app.vm().effective_selected_clip_ids(), [printed.id.0]);
        assert!(app.workbench().arranger_range.is_none());
        let asset = &p.assets()[&printed.asset];
        let view = before.tempo_map().at_rate(asset.sample_rate).unwrap();
        let frames = view.frame_at(end) - view.frame_at(start);
        let tail = purloom_app::studio::FreezeOptions::default().tail_seconds;
        assert_eq!(printed.start, start);
        assert_eq!(
            printed.source_frames,
            frames + (tail * f64::from(asset.sample_rate)).round() as i64,
            "header={header}"
        );
        let path = app.studio().folder().unwrap().join(&asset.rel_path);
        let mut reader =
            purloom_audio_io::WavReader::new(std::fs::File::open(path).unwrap()).unwrap();
        let last_start = (view.frame_at(last.start) - view.frame_at(start)) as usize;
        let mut buffer = [0.0; 8192];
        let mut pos = 0;
        let mut peak = 0_f32;
        assert_eq!(reader.spec().channels, 2);
        loop {
            let n = reader.read_frames(&mut buffer).unwrap();
            if n == 0 {
                break;
            }
            let from = last_start.saturating_sub(pos).min(n);
            for sample in &buffer[2 * from..2 * n] {
                peak = peak.max(sample.abs());
            }
            pos += n;
        }
        assert_eq!(pos as i64, printed.source_frames);
        assert_eq!(peak > 0.01, header, "last Kick clip, peak {peak}");
        app.click_widget(topbar::ID_UNDO);
        assert_eq!(app.studio().project().tracks(), before.tracks());
        assert_eq!(app.studio().project().clips(), before.clips());
        assert_eq!(app.studio().project().assets(), before.assets());
    }
}

#[test]
fn track_bounce_rejects_groups_returns_and_master_instead_of_printing_drums() {
    use purloom_features::{footer, mixer};

    for kind in [TrackKindVm::Group, TrackKindVm::Return, TrackKindVm::Master] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(1920, 1080, 1.0);
        app.dispatch(&[V2Action::AddTrack {
            kind,
            name: Some("Bus".into()),
        }]);
        let bus = track_named(&app, "Bus");
        let target = if kind == TrackKindVm::Group {
            arranger::ID_TRACK_BASE.child(bus)
        } else {
            app.click_widget(footer::ID_VIEW_MIX);
            mixer::ID_MIX_STRIP_BASE.child(bus)
        };
        app.right_click_widget(target);
        assert_eq!(app.vm().selected_track_id, bus);
        assert_eq!(app.context_menu_item_points().len(), 5);
        let before = app.studio().project().snapshot();
        let edits = app.studio().edits();
        let history = app.studio().history().undo_len();
        let media = app.studio().folder().unwrap().join("media");
        let files = std::fs::read_dir(&media).unwrap().count();
        app.click_context_menu_item(MENU_BOUNCE);
        assert_eq!(
            app.studio().edits(),
            edits,
            "{kind:?}: printed another track"
        );
        assert!(app.app().last_error().is_some());
        app.dispatch(&[V2Action::BounceSelectionOrTrack]);
        assert_eq!(app.studio().project(), &before);
        assert_eq!(app.studio().history().undo_len(), history);
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), files);
    }
}

#[test]
fn track_bounce_virtual_master_cannot_print_the_previously_selected_clip() {
    use purloom_features::{footer, mixer};

    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);
    let clip = kick_clips_in_time_order(&app)[1].0;
    app.click_widget(clip_widget(clip));
    app.click_widget(footer::ID_VIEW_MIX);
    let before = app.studio().project().snapshot();
    let edits = app.studio().edits();
    app.right_click_widget(mixer::ID_MIX_STRIP_BASE.child(u64::MAX));
    app.click_context_menu_item(MENU_BOUNCE);
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(app.studio().project(), &before);
    assert!(app
        .app()
        .last_error()
        .is_some_and(|msg| msg.contains("主输出")));
}

#[test]
fn multi_bounce_creates_one_audio_track_per_source_and_undoes_together() {
    let mut app = SilentE2eApp::new();
    let ids = mixed_selection(&mut app);
    let before = app.studio().project().snapshot();
    let mut sources = std::collections::BTreeSet::new();
    for id in ids {
        sources.insert(
            before
                .audio_clip(id)
                .map(|c| c.track)
                .or_else(|| before.note_clip(id).map(|c| c.track))
                .unwrap(),
        );
    }
    assert!(sources.len() > 1);
    app.click_widget(arranger::ID_BOUNCE);
    let p = app.studio().project();
    assert_eq!(p.tracks().len(), before.tracks().len() + sources.len());
    let copies = app.vm().effective_selected_clip_ids();
    assert_eq!(copies.len(), sources.len());
    for id in copies {
        let ac = p.audio_clip(purloom_core::ClipId(id)).unwrap();
        assert!(before.track(ac.track).is_none());
        let path = app
            .studio()
            .folder()
            .unwrap()
            .join(&p.assets()[&ac.asset].rel_path);
        assert!(std::fs::metadata(path).unwrap().len() > 44);
    }
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().clips(), before.clips());
    assert_eq!(app.studio().project().tracks(), before.tracks());
    assert_eq!(app.studio().project().assets(), before.assets());
}

#[test]
fn loop_selection_keeps_sub_beat_edges_in_both_directions() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(3840, 2160, 1.0);
    app.click_widget(arranger::ID_TOOL_RANGE);
    app.workbench_mut().vm.arr_snap_enabled = false;
    app.workbench_mut().vm.visible_bars = 8;
    app.tick();
    for (a, b) in [(960., 1200.), (1980., 1920.)] {
        let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
        let y = layout
            .rows
            .iter()
            .find(|row| !row.is_auto_lane)
            .unwrap()
            .lane
            .center()
            .y;
        let at = |tick| Point::new(layout.viewport.tick_to_x(tick), y);
        assert!(
            (at(a).x - at(b).x).abs() > 3.0,
            "drag below pointer threshold"
        );
        app.drag_from_to(at(a), at(b), Modifiers::default());
        let (_, lo, hi) = app
            .workbench()
            .arranger_range
            .unwrap_or_else(|| panic!("missing range after drag {a} to {b}"));
        assert_eq!((lo.round(), hi.round()), (a.min(b), a.max(b)));
        app.click_widget(selection_bar::ID_SELBAR_LOOP_RANGE);
        app.tick();
        let range = app.studio().project().loop_range().unwrap();
        assert_eq!(
            (range.start.0, range.end.0),
            (a.min(b) as i64, a.max(b) as i64)
        );
        assert!(app.vm().loop_enabled);
        assert_eq!(
            (app.vm().loop_start_tick, app.vm().loop_end_tick),
            (a.min(b), a.max(b))
        );
    }
}

#[test]
fn loop_selection_rejects_empty_ranges_without_changing_transport() {
    let mut app = SilentE2eApp::new();
    let original = app.studio().project().loop_range();
    let enabled = app.studio().editor().loop_enabled();
    let edits = app.studio().edits();
    for (a, b) in [
        (320., 320.),
        (-20., -10.),
        (f64::MAX, f64::MAX),
        (f64::NAN, 100.),
        (0., f64::INFINITY),
    ] {
        app.dispatch(&[V2Action::LoopSelectedRange {
            start_tick: a,
            end_tick: b,
        }]);
        app.tick();
        assert_eq!(app.studio().project().loop_range(), original);
        assert_eq!(app.vm().loop_enabled, enabled);
        assert_eq!(app.studio().edits(), edits);
    }
}
