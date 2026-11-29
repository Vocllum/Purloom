mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{open_project, Command, LaneId, LanePoint, Shape, Target, Tick, TrackId};
use purloom_gfx::{Color, Command as Paint, Point, Rect, Scene};
use purloom_ui::theme::{ACCENT_SELECTION, RAISED_BOTTOM, SURFACE_PANEL};
use purloom_ui::{Event, Key, Modifiers};
use window_rig::{note, path_in, primary, read_wav, Window, SIZE};

const LINEAR: [Shape; 3] = [Shape::Linear, Shape::Linear, Shape::Linear];
const STEPPED: [Shape; 3] = [Shape::Linear, Shape::Hold, Shape::Linear];

fn automation_window(tag: &str) -> (Window, TrackId) {
    let mut window = Window::new(tag);
    window.create_project("Auto");
    let track = window.add_track("Synth");
    window.add_synth(track);
    window.frame(&[]);
    window.open_automation();
    (window, track)
}

fn pick(window: &mut Window, name: &str) {
    let targets = window.wb().automation_targets();
    let index = targets
        .iter()
        .position(|(label, _, _)| label.contains(name))
        .unwrap_or_else(|| panic!("no target {name} in {targets:?}"));
    let point = window.automation_target_point(index);
    window.click(point);
    assert!(window.wb().automation_targets()[index].2, "{name} selected");
}

fn steps(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

fn cutoff_lane(window: &mut Window, track: TrackId) -> LaneId {
    window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .find(|entry| entry.name.contains("Cutoff"))
        .and_then(|entry| entry.lanes.first().copied())
        .expect("a cutoff lane")
}

fn pan_row(window: &mut Window, track: TrackId) -> usize {
    window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .position(|entry| entry.target == Target::Pan(track))
        .expect("a pan row")
}

fn pan_lane(window: &mut Window, track: TrackId) -> LaneId {
    window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .find(|entry| entry.target == Target::Pan(track))
        .and_then(|entry| entry.lanes.first().copied())
        .expect("a pan lane")
}

fn points_of(window: &mut Window, lane: LaneId) -> Vec<LanePoint> {
    window
        .wb()
        .project()
        .lane(lane)
        .expect("the lane")
        .points()
        .to_vec()
}

fn shapes(window: &mut Window, lane: LaneId) -> Vec<Shape> {
    points_of(window, lane)
        .iter()
        .map(|point| point.shape)
        .collect()
}

fn value_at(window: &mut Window, lane: LaneId, tick: Tick) -> f64 {
    window
        .wb()
        .project()
        .lane(lane)
        .and_then(|found| found.value_at(tick))
        .expect("a value")
}

fn middle(left: LanePoint, right: LanePoint) -> Tick {
    Tick((left.tick.0 + right.tick.0) / 2)
}

fn hold_button(window: &mut Window) -> Point {
    window.automation_rects().hold.center()
}

fn scene_now(window: &mut Window) -> Scene {
    window.now += 1.0 / 60.0;
    window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, &[])
}

fn hold_look(scene: &Scene, hold: Rect) -> (Option<Color>, bool) {
    let fill = scene.commands().iter().find_map(|command| match command {
        Paint::Rect { rect, color, .. }
            if rect.width <= hold.width + 1.0
                && rect.height <= hold.height + 1.0
                && rect.height > 2.0
                && rect.contains(hold.center()) =>
        {
            Some(*color)
        }
        Paint::Gradient { rect, bottom, .. }
            if rect.width <= hold.width + 1.0
                && rect.height <= hold.height + 1.0
                && rect.contains(hold.center()) =>
        {
            Some(*bottom)
        }
        _ => None,
    });
    let selected = fill == Some(ACCENT_SELECTION);
    (fill, selected)
}

fn rested_look(window: &mut Window) -> (Option<Color>, bool) {
    let hold = window.automation_rects().hold;
    window.move_to(Point::new(2.0, 2.0));
    window.wait(1.0);
    window.wait(1.0);
    let scene = scene_now(window);
    hold_look(&scene, hold)
}

fn press_hold(window: &mut Window) {
    let at = hold_button(window);
    window.click(at);
}

fn three_points(tag: &str) -> (Window, TrackId, LaneId) {
    let (mut window, track) = automation_window(tag);
    pick(&mut window, "Cutoff");
    let canvas = window.automation_rects().canvas;
    window.click(Point::new(canvas.x + 120.0, canvas.center().y));
    window.click(Point::new(canvas.x + 260.0, canvas.center().y - 30.0));
    window.click(Point::new(canvas.x + 400.0, canvas.center().y + 30.0));
    let lane = cutoff_lane(&mut window, track);
    assert_eq!(shapes(&mut window, lane), LINEAR);
    (window, track, lane)
}

fn select(window: &mut Window, index: usize) {
    let (tick, unit) = window.wb().automation_points()[index];
    let at = window.automation_point_at(tick, unit);
    window.wait(2.0);
    window.click(at);
}

#[test]
fn hold_turns_the_segment_after_the_selected_point_into_a_step_and_undo_and_redo_walk_it_one_step_at_a_time(
) {
    let (mut window, _, lane) = three_points("hold-toggle");
    let before = points_of(&mut window, lane);
    let (early, late) = (middle(before[0], before[1]), middle(before[1], before[2]));
    let ramp = value_at(&mut window, lane, late);
    let rise = value_at(&mut window, lane, early);
    assert!(ramp > before[1].value.min(before[2].value), "{ramp}");
    assert!(ramp < before[1].value.max(before[2].value), "{ramp}");

    select(&mut window, 1);
    let start = steps(&mut window);
    press_hold(&mut window);
    assert_eq!(shapes(&mut window, lane), STEPPED);
    assert_eq!(steps(&mut window), start + 1);
    let held = points_of(&mut window, lane);
    assert_eq!(held[0], before[0]);
    assert_eq!(
        held[1],
        LanePoint {
            shape: Shape::Hold,
            ..before[1]
        }
    );
    assert_eq!(held[2], before[2]);
    assert_eq!(value_at(&mut window, lane, late), before[1].value);
    assert_eq!(value_at(&mut window, lane, early), rise);

    assert!(window.wb().undo().changed);
    assert_eq!(shapes(&mut window, lane), LINEAR);
    assert_eq!(steps(&mut window), start);
    assert_eq!(value_at(&mut window, lane, late), ramp);
    assert!(window.wb().redo().changed);
    assert_eq!(shapes(&mut window, lane), STEPPED);
    assert_eq!(value_at(&mut window, lane, late), before[1].value);

    press_hold(&mut window);
    assert_eq!(shapes(&mut window, lane), LINEAR);
    assert_eq!(steps(&mut window), start + 2);
    assert_eq!(value_at(&mut window, lane, late), ramp);
    assert_eq!(points_of(&mut window, lane), before);
    assert!(window.wb().undo().changed);
    assert_eq!(shapes(&mut window, lane), STEPPED);
    assert_eq!(steps(&mut window), start + 1);
}

#[test]
fn a_step_survives_save_and_reopen_and_can_be_turned_back_into_a_ramp() {
    let (mut window, _, lane) = three_points("hold-save");
    select(&mut window, 1);
    press_hold(&mut window);
    assert_eq!(shapes(&mut window, lane), STEPPED);

    window.key(Key::S, primary());
    window.settle();
    let file = path_in(&window, "Auto/project.purloom");
    let saved = open_project(&file)
        .expect("the saved project opens")
        .project;
    let on_disk: Vec<Shape> = saved
        .lane(lane)
        .expect("the saved lane")
        .points()
        .iter()
        .map(|point| point.shape)
        .collect();
    assert_eq!(on_disk, STEPPED);

    let folder = path_in(&window, "Auto");
    let mut reopened = Window::new("hold-save-reopen");
    reopened.frame(&[Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    assert_eq!(shapes(&mut reopened, lane), STEPPED);

    reopened.open_automation();
    pick(&mut reopened, "Cutoff");
    select(&mut reopened, 1);
    let start = steps(&mut reopened);
    press_hold(&mut reopened);
    assert_eq!(shapes(&mut reopened, lane), LINEAR);
    assert_eq!(steps(&mut reopened), start + 1);
}

#[test]
fn dragging_a_stepped_point_keeps_it_stepped() {
    let (mut window, _, lane) = three_points("hold-drag");
    select(&mut window, 1);
    press_hold(&mut window);
    let before = points_of(&mut window, lane);
    let start = steps(&mut window);

    let (tick, unit) = window.wb().automation_points()[1];
    let at = window.automation_point_at(tick, unit);
    window.drag(at, Point::new(at.x + 40.0, at.y - 30.0));

    let after = points_of(&mut window, lane);
    assert_eq!(steps(&mut window), start + 1);
    assert_ne!(
        (after[1].tick, after[1].value),
        (before[1].tick, before[1].value)
    );
    assert_eq!(after[1].shape, Shape::Hold);
    assert_eq!(shapes(&mut window, lane), STEPPED);
}

#[test]
fn a_point_added_on_the_canvas_after_a_step_is_a_ramp_and_leaves_the_step_unchanged() {
    for (name, after_last) in [
        ("between the step and the next point", false),
        ("after the last point", true),
    ] {
        let (mut window, _, lane) = three_points("hold-add");
        select(&mut window, 1);
        press_hold(&mut window);
        let before = points_of(&mut window, lane);
        assert_eq!(shapes(&mut window, lane), STEPPED, "{name}");
        let start = steps(&mut window);

        let shown = window.wb().automation_points();
        let step_at = window.automation_point_at(shown[1].0, shown[1].1);
        let next_at = window.automation_point_at(shown[2].0, shown[2].1);
        let canvas = window.automation_rects().canvas;
        let x = if after_last {
            (next_at.x + canvas.right()) / 2.0
        } else {
            (step_at.x + next_at.x) / 2.0
        };
        let click = Point::new(x, canvas.center().y);
        assert!(
            (click.x - step_at.x).abs() >= 40.0 && (click.x - next_at.x).abs() >= 40.0,
            "{name}: {click:?} is well clear of the points at {step_at:?} and {next_at:?}"
        );
        window.click(click);

        let after = points_of(&mut window, lane);
        assert_eq!(
            after.len(),
            before.len() + 1,
            "{name}: a point was added, not selected"
        );
        let added = after[if after_last { 3 } else { 2 }];
        assert!(!before.contains(&added), "{name}: {after:?}");
        assert_eq!(
            added.shape,
            Shape::Linear,
            "{name}: the new point is a ramp"
        );
        assert_eq!(before[1].shape, Shape::Hold, "{name}");
        assert!(
            before.iter().all(|point| after.contains(point)),
            "{name}: the stepped point and its neighbours keep their tick, value and shape: {after:?}"
        );
        assert_eq!(steps(&mut window), start + 1, "{name}");
    }
}

#[test]
fn the_button_does_nothing_without_a_lane_a_selected_point_or_when_the_last_point_is_selected() {
    let (mut window, track) = automation_window("hold-disabled");
    pick(&mut window, "Cutoff");
    let start = steps(&mut window);
    press_hold(&mut window);
    assert_eq!(steps(&mut window), start);
    assert!(window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .all(|entry| entry.lanes.is_empty()));

    let canvas = window.automation_rects().canvas;
    window.click(Point::new(canvas.x + 120.0, canvas.center().y));
    window.click(Point::new(canvas.x + 260.0, canvas.center().y - 30.0));
    window.click(Point::new(canvas.x + 400.0, canvas.center().y + 30.0));
    let lane = cutoff_lane(&mut window, track);
    let start = steps(&mut window);
    press_hold(&mut window);
    assert_eq!(shapes(&mut window, lane), LINEAR);
    assert_eq!(steps(&mut window), start);

    pick(&mut window, "Pan");
    pick(&mut window, "Cutoff");
    press_hold(&mut window);
    assert_eq!(shapes(&mut window, lane), LINEAR);
    assert_eq!(steps(&mut window), start);
    assert!(!window.wb().redo().changed);

    select(&mut window, 0);
    press_hold(&mut window);
    assert_eq!(
        shapes(&mut window, lane),
        [Shape::Hold, Shape::Linear, Shape::Linear]
    );
}

#[test]
fn a_shifted_index_after_an_edit_turns_the_selected_point_and_never_its_neighbour() {
    let (mut window, _, lane) = three_points("hold-stale-index");
    select(&mut window, 1);
    let at = hold_button(&mut window);
    window.press_at(at);
    window.edit(Command::EditLane {
        id: lane,
        remove: 0..1,
        insert: Vec::new(),
    });
    let start = steps(&mut window);
    window.release_at(at);
    assert_eq!(
        shapes(&mut window, lane),
        [Shape::Hold, Shape::Linear],
        "the point that was selected is now first and is the one that turned"
    );
    assert_eq!(steps(&mut window), start + 1);
}

#[test]
fn an_undo_that_makes_the_selected_point_the_last_one_leaves_the_press_with_nothing_to_do() {
    let (mut window, _, lane) = three_points("hold-stale-undo");
    select(&mut window, 1);
    let at = hold_button(&mut window);
    window.press_at(at);
    assert!(window.wb().undo().changed);
    assert_eq!(points_of(&mut window, lane).len(), 2);
    let start = steps(&mut window);
    window.release_at(at);
    assert_eq!(shapes(&mut window, lane), [Shape::Linear, Shape::Linear]);
    assert_eq!(steps(&mut window), start);
    assert!(window.wb().redo().changed, "nothing new was recorded");
}

fn two_lanes(tag: &str) -> (Window, TrackId, LaneId, LaneId, usize) {
    let (mut window, track, cutoff) = three_points(tag);
    let points = points_of(&mut window, cutoff)
        .iter()
        .enumerate()
        .map(|(index, point)| LanePoint {
            tick: point.tick,
            value: 0.25 * index as f64,
            shape: Shape::Linear,
        })
        .collect();
    window.edit(Command::AddLane {
        target: Target::Pan(track),
        points,
    });
    let pan = pan_lane(&mut window, track);
    let row = pan_row(&mut window, track);
    select(&mut window, 1);
    (window, track, cutoff, pan, row)
}

fn two_clicks(window: &mut Window, row: usize) -> [Event; 4] {
    let target = window.automation_target_point(row);
    let hold = hold_button(window);
    let modifiers = Modifiers::default();
    [
        Event::PointerPressed {
            at: target,
            modifiers,
        },
        Event::PointerReleased { at: target },
        Event::PointerPressed {
            at: hold,
            modifiers,
        },
        Event::PointerReleased { at: hold },
    ]
}

#[test]
fn a_target_switch_and_a_hold_click_in_one_batch_turn_nothing_on_the_new_lane() {
    let (mut window, _, cutoff, pan, row) = two_lanes("hold-target-batch");
    let start = steps(&mut window);
    let events = two_clicks(&mut window, row);
    window.frame(&events);
    window.frame(&[]);
    assert!(window.wb().automation_targets()[row].2, "Pan is now chosen");
    assert_eq!(shapes(&mut window, pan), LINEAR);
    assert_eq!(shapes(&mut window, cutoff), LINEAR);
    assert_eq!(steps(&mut window), start);
}

#[test]
fn a_hold_click_that_reaches_the_workbench_after_a_target_switch_in_the_same_frame_turns_nothing() {
    let (mut window, _, cutoff, pan, row) = two_lanes("hold-target-frame");
    let start = steps(&mut window);
    let events = two_clicks(&mut window, row);
    window.frame_whole(&events);
    window.frame(&[]);
    assert!(window.wb().automation_targets()[row].2, "Pan is now chosen");
    assert_eq!(shapes(&mut window, pan), LINEAR);
    assert_eq!(shapes(&mut window, cutoff), LINEAR);
    assert_eq!(steps(&mut window), start);
}

#[test]
fn the_button_looks_pressed_while_the_selected_point_is_a_step_and_normal_while_it_is_a_ramp() {
    let (mut window, _, _) = three_points("hold-look");
    select(&mut window, 1);
    assert_eq!(rested_look(&mut window), (Some(RAISED_BOTTOM), false));

    press_hold(&mut window);
    assert_eq!(rested_look(&mut window), (Some(ACCENT_SELECTION), true));

    press_hold(&mut window);
    assert_eq!(rested_look(&mut window), (Some(RAISED_BOTTOM), false));

    select(&mut window, 2);
    assert_eq!(
        rested_look(&mut window),
        (Some(SURFACE_PANEL), false),
        "the last point has no segment after it"
    );
}

#[test]
fn the_button_is_grey_while_a_point_is_dragged_and_normal_again_after_the_release() {
    let (mut window, _, lane) = three_points("hold-drag-grey");
    select(&mut window, 1);
    let (tick, unit) = window.wb().automation_points()[1];
    let at = window.automation_point_at(tick, unit);
    let end = Point::new(at.x + 60.0, at.y - 40.0);
    window.press_at(at);
    window.move_to(Point::new(at.x + 30.0, at.y - 30.0));
    window.move_to(end);
    let hold = window.automation_rects().hold;
    let scene = scene_now(&mut window);
    assert_eq!(hold_look(&scene, hold), (Some(SURFACE_PANEL), false));
    let start = steps(&mut window);

    window.release_at(end);
    assert_eq!(steps(&mut window), start + 1);
    assert_eq!(shapes(&mut window, lane), LINEAR);
    assert_eq!(rested_look(&mut window), (Some(RAISED_BOTTOM), false));
}

#[test]
fn at_the_smallest_window_hold_and_clear_lane_keep_apart_and_clear_keeps_its_width() {
    let (mut window, _) = automation_window("hold-small");
    let wide = window.automation_rects();
    window.frame_in((640, 400), &[]);
    window.frame_in((640, 400), &[]);
    let small = window.automation_rects();
    assert_eq!(small.clear.width, wide.clear.width);
    assert!(small.hold.width >= 52.0, "{:?}", small.hold);
    assert!(small.hold.right() + 4.0 <= small.clear.x, "{small:?}");
    assert!(small.hold.x >= small.ruler.x, "{small:?}");
}

const BAR: i64 = 3_840;
const FRAMES_PER_TICK: usize = 25;
const SAMPLE_RATE: u32 = 48_000;
const SECOND_POINT_FRAME: usize = BAR as usize * FRAMES_PER_TICK;
const CONTROL_MARGIN_FRAMES: usize = 64;

fn export_to(window: &mut Window, name: &str) -> Vec<f32> {
    assert_eq!(
        window.export_through_the_file_menu(),
        purloom_app::Dialog::Export
    );
    let (title, lines) = window.finish_export();
    assert_eq!(title, "Export finished", "{lines:?}");
    window.plain(Key::Escape);
    let from = path_in(window, "Heard/mixdown.wav");
    let to = path_in(window, &format!("Heard/{name}.wav"));
    std::fs::rename(&from, &to).expect("the mixdown was written");
    let file = std::fs::File::open(&to).expect("the mixdown opens");
    let spec = purloom_audio_io::WavReader::new(file)
        .expect("the mixdown is a wav file")
        .spec();
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.format),
        (2, SAMPLE_RATE, purloom_audio_io::SampleFormat::Int24),
        "the {name} mixdown is stereo, 24-bit, at the engine rate"
    );
    read_wav(&to)
}

fn peak_in_frames(samples: &[f32], channel: usize, from: usize, to: usize) -> f32 {
    samples
        .chunks_exact(2)
        .skip(from)
        .take(to - from)
        .fold(0.0_f32, |peak, frame| peak.max(frame[channel].abs()))
}

fn peak_between(samples: &[f32], channel: usize, from_tick: i64, to_tick: i64) -> f32 {
    let frame_of = |tick: i64| tick as usize * FRAMES_PER_TICK;
    peak_in_frames(samples, channel, frame_of(from_tick), frame_of(to_tick))
}

#[test]
fn the_offline_export_holds_the_value_of_a_stepped_point_until_the_next_one() {
    let mut window = Window::new("hold-export");
    window.create_project("Heard");
    let track = window.add_track("Synth");
    window.add_synth(track);
    window.add_phrase(track, 0, 4 * BAR, vec![note(0, 9_000, 60)]);
    let points = [(960, -1.0), (3_840, 1.0), (6_720, -1.0)]
        .iter()
        .map(|&(tick, value)| LanePoint {
            tick: Tick(tick),
            value,
            shape: Shape::Linear,
        })
        .collect();
    window.edit(Command::AddLane {
        target: Target::Pan(track),
        points,
    });
    window.frame(&[]);
    window.open_automation();
    let row = pan_row(&mut window, track);
    let target = window.automation_target_point(row);
    window.click(target);
    assert!(window.wb().automation_targets()[row].2, "Pan is chosen");
    window.audio_ready();

    let ramp = export_to(&mut window, "ramp");
    assert!(
        peak_between(&ramp, 0, 1_440, 3_360) > 0.05,
        "the note is heard"
    );
    assert!(
        peak_between(&ramp, 1, 2_400, 3_360) > 0.05,
        "a ramp from hard left to hard right is heard on the right before it arrives"
    );

    select(&mut window, 0);
    press_hold(&mut window);
    let lane = pan_lane(&mut window, track);
    assert_eq!(
        shapes(&mut window, lane),
        [Shape::Hold, Shape::Linear, Shape::Linear]
    );
    let step = export_to(&mut window, "step");
    let settled = (SECOND_POINT_FRAME + CONTROL_MARGIN_FRAMES) * 2;
    assert_eq!(step.len(), ramp.len(), "both mixdowns are the same length");
    assert!(
        step.len() > settled,
        "the mixdown reaches past the second point"
    );
    assert!(peak_between(&step, 0, 1_440, 3_360) > 0.05);
    assert_eq!(
        peak_in_frames(&step, 1, 0, SECOND_POINT_FRAME - CONTROL_MARGIN_FRAMES),
        0.0,
        "the held hard-left pan keeps the right channel silent until the next point"
    );
    assert!(
        peak_between(&step, 0, 4_800, 5_760) > 0.05,
        "the segment that stayed linear is heard on the left as the sweep passes the middle"
    );
    assert!(
        peak_between(&step, 1, 4_800, 5_760) > 0.05,
        "the segment that stayed linear still sweeps across"
    );
    let first_difference = step[settled..]
        .iter()
        .zip(&ramp[settled..])
        .position(|(held, swept)| held != swept);
    assert_eq!(
        first_difference, None,
        "after the next point the stepped mixdown is the plain ramp sample for sample"
    );
}
