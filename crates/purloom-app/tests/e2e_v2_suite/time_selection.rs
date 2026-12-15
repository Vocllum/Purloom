use purloom_features::{arranger, inspector, ClipKindVm, V2Action};
use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{Key, Modifiers};

use crate::harness::SilentE2eApp;
use crate::multi_clip::range_select_first_three_kick_clips;

fn visible_kick(app: &mut SilentE2eApp) -> crate::multi_clip::KickSelection {
    let kick = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let lane = layout
        .rows
        .iter()
        .find(|r| !r.is_auto_lane && r.track_id == kick)
        .unwrap()
        .lane;
    if !layout.timeline_rect.contains(lane.center()) {
        app.workbench_mut().vm.arranger_scroll_y = (lane.y - layout.timeline_rect.y - 8.).max(0.);
        app.tick();
    }
    range_select_first_three_kick_clips(app)
}

fn start_elsewhere(app: &mut SilentE2eApp) -> u64 {
    let clip = app
        .vm()
        .clips
        .iter()
        .find(|clip| clip.kind == ClipKindVm::Midi)
        .unwrap();
    let (track, id) = (clip.track_id, clip.id);
    app.dispatch(&[V2Action::SelectTrack(track), V2Action::SelectClip(id)]);
    app.tick();
    track
}

#[test]
fn crossing_to_a_different_track_changes_the_inspected_track_without_moving_playback() {
    for (w, h) in [(960, 600), (1280, 720), (1920, 1080)] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(w, h, 1.);
        let original = start_elsewhere(&mut app);
        let edits = app.studio().edits();
        let pos = app.vm().playhead_tick;
        visible_kick(&mut app);
        let (active, _, _) = app.workbench().arranger_range.unwrap();
        assert_ne!(active, original);
        for _ in 0..2 {
            app.tick();
            assert_eq!(app.vm().selected_track_id, active);
            assert_eq!(app.vm().effective_selected_track_ids(), [active]);
            assert_eq!(app.vm().selected_track().unwrap().name, "Kick Audio");
            assert_eq!(app.studio().edits(), edits);
            assert_eq!(app.vm().playhead_tick, pos);
        }
    }
}

#[test]
fn range_does_not_offer_controls_that_would_modify_an_entire_clip_or_the_project() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.);
    let pick = visible_kick(&mut app);
    for id in [
        inspector::ID_INSP_CLIP_LOOP,
        inspector::ID_INSP_CLIP_GAIN,
        inspector::ID_INSP_CLIP_TRANSPOSE,
        inspector::ID_INSP_QUANTIZE,
        inspector::ID_INSP_GROOVE,
        inspector::ID_CLIP_SWATCH,
    ] {
        assert!(app.hit_rect(id).is_none(), "{id:?}");
    }
    app.click_widget(inspector::ID_TAB_TRACK);
    assert!(app.hit_rect(inspector::ID_CLIP_SWATCH).is_some());
    app.click_widget(inspector::ID_TAB_INSPECTOR);
    assert!(app.workbench().arranger_range.is_some());
    assert!(app.hit_rect(inspector::ID_INSP_CLIP_GAIN).is_none());
    app.press_key(Key::Escape, Modifiers::default());
    app.tick();
    assert_eq!(app.vm().effective_selected_clip_ids(), pick.selected);
    assert!(app.hit_rect(inspector::ID_INSP_CLIP_GAIN).is_some());
    assert!(app.hit_rect(inspector::ID_INSP_GROOVE).is_some());
}

#[test]
fn single_track_range_highlight_is_bounded_by_that_track_in_both_directions() {
    for reversed in [false, true] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(960, 600, 1.);
        visible_kick(&mut app);
        let (active, a, b) = app.workbench().arranger_range.unwrap();
        if reversed {
            app.workbench_mut().arranger_range = Some((active, b, a));
        }
        let scene = app.tick();
        let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
        let lane = layout
            .rows
            .iter()
            .find(|r| !r.is_auto_lane && r.track_id == active)
            .unwrap()
            .lane
            .intersect(layout.timeline_rect);
        let x = layout.viewport.tick_to_x(a).max(lane.x);
        let end = layout.viewport.tick_to_x(b).min(lane.right());
        let expected = Rect::new(x, lane.y, end - x, lane.height);
        let bounds: Vec<_> = scene
            .frame
            .frame
            .base
            .commands()
            .iter()
            .filter_map(|cmd| match cmd {
                Command::Outline { rect, .. }
                    if (rect.x - x).abs() < 0.01 && (rect.right() - end).abs() < 0.01 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert!(
            bounds
                .iter()
                .any(|r| r.y == expected.y && r.height == expected.height),
            "{bounds:?}, wanted {expected:?}"
        );
        assert!(!bounds.iter().any(|r| r.height > lane.height));
    }
}

#[test]
fn empty_time_still_has_a_track_but_cancel_never_steals_it() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.);
    let original = start_elsewhere(&mut app);
    app.click_widget(arranger::ID_ZOOM_OUT);
    app.click_widget(arranger::ID_ZOOM_OUT);
    app.click_widget(arranger::ID_TOOL_RANGE);
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let track = layout
        .rows
        .iter()
        .find(|r| !r.is_auto_lane && r.track_id != original && r.lane.height > 24.)
        .unwrap();
    let at = |pos: f64| Point::new(layout.viewport.tick_to_x(pos), track.lane.center().y);
    let from = at(15. * app.vm().bar_ticks());
    let to = at(11. * app.vm().bar_ticks());
    let history = app.studio().edits();
    app.drag_hold_from_to(from, to, Modifiers::default());
    assert!(app.workbench().arranger_range.is_some());
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    app.tick();
    assert!(app.workbench().arranger_range.is_none());
    assert_eq!(app.vm().selected_track_id, original);
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    assert_eq!(app.workbench().arranger_range_clip_ids(), Some(vec![]));
    assert_eq!(app.vm().selected_track_id, track.track_id);
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    assert_eq!(app.studio().edits(), history);
}
