mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{
    open_project, Addr, Command, DeviceId, LanePoint, ParamKey, Shape, Target, Tick, TrackId,
};
use purloom_gfx::Point;
use purloom_ui::Key;
use window_rig::{path_in, primary, Window};

fn automation_window(tag: &str) -> (Window, TrackId) {
    let mut window = Window::new(tag);
    window.create_project("Auto");
    let track = window.add_track("Synth");
    window.add_synth(track);
    window.frame(&[]);
    window.open_automation();
    (window, track)
}

fn steps(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

fn pick(window: &mut Window, name: &str) -> usize {
    let targets = window.wb().automation_targets();
    let index = targets
        .iter()
        .position(|(label, _, _)| label.contains(name))
        .unwrap_or_else(|| panic!("no target {name} in {targets:?}"));
    let point = window.automation_target_point(index);
    window.click(point);
    assert!(window.wb().automation_targets()[index].2, "{name} selected");
    index
}

fn lane_ids(window: &mut Window, track: TrackId) -> Vec<purloom_core::LaneId> {
    let found: std::collections::BTreeSet<_> = window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .flat_map(|entry| entry.lanes.clone())
        .collect();
    found.into_iter().collect()
}

fn lane_points(window: &mut Window, track: TrackId) -> usize {
    let ids = lane_ids(window, track);
    let project = window.wb().project();
    ids.iter()
        .filter_map(|id| project.lane(*id))
        .map(|lane| lane.points().len())
        .sum()
}

#[test]
fn the_tab_lists_the_volume_pan_and_device_parameters_of_the_track() {
    let (mut window, _) = automation_window("auto-list");
    let targets = window.wb().automation_targets();
    let names: Vec<&str> = targets.iter().map(|(name, _, _)| name.as_str()).collect();
    assert!(
        names.iter().any(|name| name.contains("Cutoff")),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name.to_lowercase().contains("pan")),
        "{names:?}"
    );
    assert!(targets.iter().all(|(_, automated, _)| !automated));
}

#[test]
fn taps_add_points_a_drag_moves_one_in_one_step_and_a_double_tap_removes_it() {
    let (mut window, track) = automation_window("auto-edit");
    pick(&mut window, "Cutoff");
    let canvas = window.automation_rects().canvas;
    let start = steps(&mut window);

    let first = Point::new(canvas.x + 120.0, canvas.center().y);
    window.click(first);
    assert_eq!(lane_points(&mut window, track), 1);
    assert_eq!(steps(&mut window), start + 1);
    let second = Point::new(canvas.x + 320.0, canvas.center().y - 40.0);
    window.click(second);
    assert_eq!(lane_points(&mut window, track), 2);
    assert_eq!(steps(&mut window), start + 2);

    let points = window.wb().automation_points();
    assert_eq!(points.len(), 2);
    let before = points[1];
    let at = window.automation_point_at(before.0, before.1);
    window.drag(at, Point::new(at.x + 60.0, at.y + 30.0));
    let moved = window.wb().automation_points()[1];
    assert!(moved.0 > before.0, "{moved:?} vs {before:?}");
    assert!(moved.1 < before.1, "{moved:?} vs {before:?}");
    assert_eq!(steps(&mut window), start + 3);
    assert!(window.wb().undo().changed);
    assert_eq!(window.wb().automation_points()[1], before);

    let again = window.automation_point_at(before.0, before.1);
    window.double_click(again);
    assert_eq!(lane_points(&mut window, track), 1);
}

#[test]
fn escape_cancels_a_point_drag_and_delete_removes_the_selected_point() {
    let (mut window, track) = automation_window("auto-keys");
    pick(&mut window, "Cutoff");
    let canvas = window.automation_rects().canvas;
    window.click(Point::new(canvas.x + 140.0, canvas.center().y));
    let start = steps(&mut window);
    let before = window.wb().automation_points()[0];
    let at = window.automation_point_at(before.0, before.1);

    window.press_at(at);
    window.move_to(Point::new(at.x + 40.0, at.y - 40.0));
    window.move_to(Point::new(at.x + 80.0, at.y - 60.0));
    window.plain(Key::Escape);
    window.release_at(Point::new(at.x + 80.0, at.y - 60.0));
    assert_eq!(window.wb().automation_points()[0], before);
    assert_eq!(steps(&mut window), start);

    window.wait(2.0);
    window.click(at);
    window.plain(Key::Delete);
    assert_eq!(lane_points(&mut window, track), 0);
    assert_eq!(steps(&mut window), start + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(lane_points(&mut window, track), 1);
}

#[test]
fn clear_lane_removes_the_lane_and_undo_restores_it_and_save_and_reopen_keep_it() {
    let (mut window, track) = automation_window("auto-save");
    pick(&mut window, "Cutoff");
    let canvas = window.automation_rects().canvas;
    window.click(Point::new(canvas.x + 120.0, canvas.center().y));
    window.click(Point::new(canvas.x + 300.0, canvas.center().y - 50.0));
    assert_eq!(lane_points(&mut window, track), 2);

    window.key(Key::S, primary());
    window.settle();
    let file = path_in(&window, "Auto/project.purloom");
    let saved = open_project(&file)
        .expect("the saved project opens")
        .project;
    let ids = lane_ids(&mut window, track);
    let saved_points: usize = ids
        .iter()
        .filter_map(|id| saved.lane(*id))
        .map(|lane| lane.points().len())
        .sum();
    assert_eq!(saved_points, 2);

    let clear = window.automation_rects().clear;
    window.click(Point::new(clear.center().x, clear.center().y));
    assert_eq!(lane_points(&mut window, track), 0);
    assert!(window.wb().undo().changed);
    assert_eq!(lane_points(&mut window, track), 2);
}

fn cutoff_target(device: DeviceId) -> Target {
    Target::Param(Addr {
        device,
        key: ParamKey::new("cutoff").unwrap(),
    })
}

fn point(tick: i64, value: f64) -> LanePoint {
    LanePoint {
        tick: Tick(tick),
        value,
        shape: Shape::Linear,
    }
}

fn late_lane(window: &mut Window, device: DeviceId, ticks: &[i64]) {
    let points = ticks.iter().map(|tick| point(*tick, 0.5)).collect();
    let applied = window.edit(Command::AddLane {
        target: cutoff_target(device),
        points,
    });
    assert!(applied.changed, "{applied:?}");
}

fn project_window(tag: &str) -> (Window, TrackId, DeviceId) {
    let mut window = Window::new(tag);
    window.create_project("Late");
    let track = window.add_track("Synth");
    let device = window.add_synth(track);
    window.frame(&[]);
    (window, track, device)
}

#[test]
fn a_late_lane_point_in_a_reopened_project_stays_in_range_and_editable() {
    let (mut window, track, device) = project_window("auto-late");
    let far = 900_000;
    late_lane(&mut window, device, &[far]);
    window.key(Key::S, primary());
    window.settle();
    let folder = path_in(&window, "Late");

    let mut reopened = Window::new("auto-late-reopen");
    reopened.frame(&[purloom_ui::Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    reopened.open_automation();
    pick(&mut reopened, "Cutoff");
    assert!(reopened.wb().automation_content() > far as f64);
    let points = reopened.wb().automation_points();
    assert_eq!(points.len(), 1);
    assert_eq!(points[0].0, far);
    let canvas = reopened.automation_rects().canvas;
    let at = reopened.automation_point_at(far, points[0].1);
    assert!(canvas.contains(at), "{at:?} outside {canvas:?}");

    let start = steps(&mut reopened);
    reopened.drag(at, Point::new(at.x, at.y - 40.0));
    let moved = reopened.wb().automation_points()[0];
    assert!(moved.1 > points[0].1, "{moved:?}");
    assert_eq!(steps(&mut reopened), start + 1);
    assert_eq!(lane_points(&mut reopened, track), 1);
}

fn two_point_window(tag: &str) -> (Window, TrackId, Point, (i64, f32)) {
    let (mut window, track) = automation_window(tag);
    pick(&mut window, "Cutoff");
    let canvas = window.automation_rects().canvas;
    window.click(Point::new(canvas.x + 120.0, canvas.center().y));
    window.click(Point::new(canvas.x + 260.0, canvas.center().y - 30.0));
    window.click(Point::new(canvas.x + 400.0, canvas.center().y + 30.0));
    assert_eq!(lane_points(&mut window, track), 3);
    let grabbed = window.wb().automation_points()[1];
    let at = window.automation_point_at(grabbed.0, grabbed.1);
    (window, track, at, grabbed)
}

fn begin(window: &mut Window, at: Point) {
    window.press_at(at);
    window.move_to(Point::new(at.x + 30.0, at.y - 30.0));
    window.move_to(Point::new(at.x + 60.0, at.y - 40.0));
}

#[test]
fn a_release_after_an_undo_a_target_switch_or_a_hidden_dock_commits_nothing() {
    let (mut window, _, _, _) = two_point_window("auto-stale-undo");
    let last = window.wb().automation_points()[2];
    let at = window.automation_point_at(last.0, last.1);
    begin(&mut window, at);
    assert!(window.wb().undo().changed);
    assert_eq!(window.wb().automation_points().len(), 2);
    let start = steps(&mut window);
    let points = window.wb().automation_points();
    window.release_at(Point::new(at.x + 60.0, at.y - 40.0));
    assert_eq!(steps(&mut window), start);
    assert_eq!(window.wb().automation_points(), points);

    let (mut window, _, at, _) = two_point_window("auto-stale-target");
    begin(&mut window, at);
    let other = window
        .wb()
        .automation_targets()
        .iter()
        .position(|(name, _, selected)| !selected && !name.contains("Cutoff"))
        .expect("another target");
    window.wb().automation_pick(other);
    window.frame(&[]);
    let start = steps(&mut window);
    window.release_at(Point::new(at.x + 60.0, at.y - 40.0));
    assert_eq!(steps(&mut window), start);

    let (mut window, _, at, grabbed) = two_point_window("auto-stale-hidden");
    begin(&mut window, at);
    window.frame_in((800, 200), &[]);
    window.frame(&[]);
    let start = steps(&mut window);
    window.release_at(Point::new(at.x + 60.0, at.y - 40.0));
    assert_eq!(steps(&mut window), start);
    assert_eq!(window.wb().automation_points()[1], grabbed);
}

#[test]
fn a_shifted_index_never_moves_a_different_point() {
    let (mut window, track, at, grabbed) = two_point_window("auto-stale-index");
    begin(&mut window, at);
    let lane = window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .flat_map(|entry| entry.lanes.clone())
        .next()
        .expect("a lane");
    window.edit(Command::EditLane {
        id: lane,
        remove: 0..1,
        insert: Vec::new(),
    });
    let before = window.wb().automation_points();
    assert_eq!(before.len(), 2);
    assert_ne!(before[1].0, grabbed.0, "the index now names another point");
    let start = steps(&mut window);
    window.release_at(Point::new(at.x + 60.0, at.y - 40.0));
    assert_eq!(steps(&mut window), start);
    assert_eq!(window.wb().automation_points(), before);
    assert!(!window.wb().studio().editor().busy());

    let again = window.automation_point_at(before[0].0, before[0].1);
    window.drag(again, Point::new(again.x + 50.0, again.y - 20.0));
    assert_eq!(steps(&mut window), start + 1);
}
