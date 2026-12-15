use super::{cancel_drag, held_pan, lane_points, SilentE2eApp, TempDir};
use purloom_core::{LanePoint, Shape, Target, TrackId};
use purloom_features::{arranger, footer, AutoPointVm, V2Action};
use purloom_gfx::Point;
use purloom_ui_core::Modifiers;

fn lane() -> (SilentE2eApp, TrackId, Vec<LanePoint>, Point) {
    let (mut app, tid, before) = held_pan();
    app.click_widget(footer::ID_VIEW_ARRANGE);
    app.tick();
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let r = app.require_hit(arranger::ID_AUTO_LANE_BASE.child(tid.0));
    let center = Point::new(
        layout.viewport.tick_to_x(before[1].tick.0 as f64),
        r.center().y,
    );
    assert!(r.contains(center), "{r:?} {center:?}");
    (app, tid, before, center)
}

#[test]
fn dragging_a_populated_arranger_lane_moves_one_point_not_a_pencil_stroke() {
    let (mut app, tid, before, p) = lane();
    let undo = app.studio().history().undo_len();
    let q = Point::new(p.x + 14., p.y - 16.);
    app.drag_hold_from_to(p, q, Modifiers::default());
    app.tick();
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
    let (track, index, preview) = app.vm().arranger_auto_preview.expect("live preview");
    assert_eq!((track, index), (tid.0, 1));
    assert!(preview.tick > before[1].tick.0 as f64 && preview.value > 0.5);
    app.pointer_up(q);
    app.tick();
    assert!(app.vm().arranger_auto_preview.is_none());
    let after = lane_points(&app, Target::Pan(tid));
    assert_eq!(after.len(), 3, "{after:?}");
    assert_eq!(after[0], before[0]);
    assert_eq!(after[2], before[2]);
    assert_eq!(after[1].shape, Shape::Hold);
    assert!(
        after[1].tick > before[1].tick && after[1].value > 0.5,
        "{after:?}"
    );
    assert_eq!(app.studio().history().undo_len(), undo + 1);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
}

#[test]
fn clicking_or_cancelling_an_arranger_handle_preserves_held_points() {
    let (mut app, tid, before, p) = lane();
    let undo = app.studio().history().undo_len();
    app.click_point(Point::new(p.x + 2., p.y + 1.));
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
    cancel_drag(&mut app, p, Point::new(p.x + 45., p.y + 10.));
    assert!(app.vm().arranger_auto_preview.is_none());
    assert_eq!(app.studio().history().undo_len(), undo);
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
}

#[test]
fn shift_precision_uses_the_visible_lane_scale_and_keeps_shape() {
    let (mut app, tid, before, p) = lane();
    let r = app.require_hit(arranger::ID_AUTO_LANE_BASE.child(tid.0));
    let fine = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    app.drag_from_to(p, Point::new(p.x + 1., p.y - 14.), fine);
    app.tick();
    let after = lane_points(&app, Target::Pan(tid));
    assert_eq!(after.len(), 3);
    assert_eq!(after[1].tick, before[1].tick);
    assert_eq!(after[1].shape, Shape::Hold);
    assert!(
        (after[1].value as f32 - 2. * 1.4 / (r.height - 16.)).abs() < 1e-5,
        "{after:?}"
    );
}

#[test]
fn populated_lanes_collapse_and_reopen_without_touching_events() {
    let (mut app, tid, before, _) = lane();
    let button = arranger::ID_AUTO_BASE.child(tid.0);
    app.click_widget(button);
    app.tick();
    assert!(!app.vm().selected_track().unwrap().auto_open);
    app.click_widget(button);
    app.tick();
    assert!(app.vm().selected_track().unwrap().auto_open);
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
}

#[test]
fn chevron_can_hide_an_imported_lane_with_no_ui_metadata() {
    let (mut app, tid, before, _) = lane();
    app.studio_mut().set_track_automation_target(tid, None);
    app.studio_mut().set_track_automation_open(tid, false);
    app.tick();
    let layout = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let row = layout
        .rows
        .iter()
        .find(|r| r.is_auto_lane && r.track_id == tid.0)
        .unwrap();
    let old_target = app.vm().selected_track().unwrap().auto_target.clone();
    app.click_point(Point::new(row.header.x + 17., row.header.y + 16.));
    app.tick();
    let tr = app.vm().selected_track().unwrap();
    assert!(!tr.auto_open);
    assert_eq!(tr.auto_target, old_target);
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
    assert!(app.studio_mut().undo().changed);
    app.tick();
    assert!(app.vm().selected_track().unwrap().auto_open);
}

#[test]
fn drawing_in_empty_space_still_adds_automation() {
    let (mut app, tid, before, p) = lane();
    let q = Point::new(p.x + 12., p.y + 12.);
    app.click_point(q);
    app.tick();
    let after = lane_points(&app, Target::Pan(tid));
    assert_eq!(after.len(), before.len() + 1);
    assert!(before.iter().all(|pt| after.contains(pt)));
}

#[test]
fn a_drag_stops_one_tick_before_the_neighbor_and_does_not_flatten_the_step() {
    let (mut app, tid, before, p) = lane();
    let r = app.require_hit(arranger::ID_AUTO_LANE_BASE.child(tid.0));
    let q = Point::new(r.right() - 1., p.y);
    app.drag_from_to(p, q, Modifiers::default());
    app.tick();
    let after = lane_points(&app, Target::Pan(tid));
    assert_eq!(after.len(), 3);
    assert_eq!(after[1].tick.0, before[2].tick.0 - 1);
    assert_eq!(after[1].value, before[1].value);
    assert_eq!(after[1].shape, Shape::Hold);
    assert_eq!(after[2], before[2]);
}

#[test]
fn a_hidden_or_stale_lane_cannot_take_a_queued_move() {
    let (mut app, tid, before, _) = lane();
    let from = app.vm().selected_track().unwrap().auto_points[1];
    let change = |value| V2Action::MoveTrackAutoPoint {
        track_id: tid.0,
        target: Target::Pan(tid),
        from,
        to: AutoPointVm { value, ..from },
    };
    let undo = app.studio().history().undo_len();
    app.dispatch(&[change(1.2), change(f32::NAN)]);
    assert_eq!(app.studio().history().undo_len(), undo);
    app.click_widget(arranger::ID_AUTO_CLOSE_BASE.child(tid.0));
    app.tick();
    assert!(!app.vm().selected_track().unwrap().auto_open);
    let undo = app.studio().history().undo_len();
    app.dispatch(&[change(0.5)]);
    assert_eq!(app.studio().history().undo_len(), undo);
    super::auto_target(&mut app, "Volume");
    let undo = app.studio().history().undo_len();
    app.dispatch(&[change(-0.5)]);
    assert_eq!(app.studio().history().undo_len(), undo);
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
}

#[test]
fn hidden_lane_stays_collapsed_on_disk_and_reveals_the_same_events_after_reopening() {
    let (mut app, tid, before, _) = lane();
    app.click_widget(arranger::ID_AUTO_CLOSE_BASE.child(tid.0));
    app.tick();
    let dir = TempDir::new("arranger_automation_fold");
    let path = dir.child("song");
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(path.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(4), |a| !a.vm().is_dirty));
    drop(app);
    let mut app = SilentE2eApp::open_folder(&path).expect("reopen folded arranger lane");
    app.dispatch(&[V2Action::SelectTrack(tid.0)]);
    app.tick();
    let tr = app.vm().selected_track().unwrap();
    assert!(!tr.auto_open);
    assert_eq!(tr.auto_target, Some(Target::Pan(tid)));
    app.click_widget(arranger::ID_AUTO_BASE.child(tid.0));
    app.tick();
    assert!(app.vm().selected_track().unwrap().auto_open);
    assert_eq!(lane_points(&app, Target::Pan(tid)), before);
}
