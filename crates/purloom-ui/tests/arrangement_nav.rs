use purloom_ui::views::ArrangementAction::{self, ScrollRows, ScrollTimeline, Zoom};
use purloom_ui::views::{ArrangementOutput, ZOOM_STEP};
use purloom_ui::{CursorIcon, Event, Modifiers, SCROLL_LINE_PIXELS};

mod arrangement_rig;
use arrangement_rig::*;

const ROW: (f32, f32) = (500.0, 300.0);
const RULER: (f32, f32) = (500.0, 14.0);
const LOOP: (f32, f32) = (500.0, 33.0);
const HEADER: (f32, f32) = (2.0, 300.0);

fn navigation() -> Harness {
    let mut data = view(20, Vec::new());
    data.viewport.left = 1000.0;
    data.viewport.scale = 0.5;
    data.content_ticks = 100_000.0;
    Harness::new(data)
}

fn spin(at: (f32, f32), dx: f32, dy: f32, modifiers: Modifiers) -> Event {
    wheel(at.0, at.1, dx, dy, modifiers)
}

fn lines(at: (f32, f32), dy: f32) -> Event {
    spin(at, 0.0, dy, PLAIN)
}

fn top(output: &ArrangementOutput) -> f32 {
    let (index, rect) = output.headers[0];
    output.layout.rows.y + index as f32 * 72.0 - rect.y
}

fn to_left(left_ticks: f64) -> ArrangementAction {
    ScrollTimeline { left_ticks }
}

fn to_top(top_px: f32) -> ArrangementAction {
    ScrollRows { top_px }
}

fn zoom(anchor_px: f32, factor: f64) -> ArrangementAction {
    Zoom { anchor_px, factor }
}

fn same(actions: &[ArrangementAction], wanted: &[ArrangementAction]) {
    assert_eq!(format!("{actions:.6?}"), format!("{wanted:.6?}"));
}

fn expect(harness: &mut Harness, events: &[Event], wanted: &[ArrangementAction]) {
    same(&harness.frame(events).actions, wanted);
}

fn near(a: f64, b: f64) -> bool {
    (a / b - 1.0).abs() <= 1.0e-4
}

#[test]
fn the_wheel_scrolls_the_rows_by_lines_of_forty_pixels_over_every_part() {
    assert_eq!(SCROLL_LINE_PIXELS, 40.0);
    let steps = [
        (1.0, vec![to_top(80.0)]),
        (-1000.0, vec![to_top(770.0)]),
        (-1.0, vec![]),
        (1000.0, vec![to_top(0.0)]),
        (1.0, vec![]),
    ];
    for point in [ROW, RULER, LOOP, HEADER] {
        let mut harness = navigation();
        let output = harness.frame(&[lines(point, -3.0)]);
        same(&output.actions, &[to_top(120.0)]);
        assert_eq!(top(&output), 120.0);
        for (dy, wanted) in &steps {
            expect(&mut harness, &[lines(point, *dy)], wanted);
        }
    }
}

#[test]
fn shift_wheel_and_the_horizontal_wheel_scroll_the_timeline() {
    let mut harness = navigation();
    let mut check = |left: f64, event: Event, wanted: &[ArrangementAction]| {
        harness.view.viewport.left = left;
        expect(&mut harness, &[event], wanted);
    };
    check(1000.0, spin(ROW, 0.0, -2.0, SHIFT), &[to_left(1160.0)]);
    check(1000.0, spin(ROW, -1.0, 0.0, PLAIN), &[to_left(1080.0)]);
    check(1000.0, spin(RULER, -1.0, -1.0, SHIFT), &[to_left(1160.0)]);
    check(1000.0, spin(ROW, 0.0, 1000.0, SHIFT), &[to_left(0.0)]);
    check(0.0, spin(ROW, 1.0, 0.0, PLAIN), &[]);
    let far = spin(LOOP, -1.0, -1000.0, SHIFT);
    check(99_000.0, far, &[to_left(100_000.0)]);
}

#[test]
fn ctrl_alt_wheel_zooms_by_the_zoom_step_at_the_pointer_over_rows_ruler_and_loop_bar() {
    assert_eq!(ZOOM_STEP, 1.2);
    let cases = [
        (320.0, 2.0, 100.0, 1.44),
        (1000.0, -1.0, 780.0, 1.0 / 1.2),
        (320.0, 1000.0, 100.0, 20.0_f64.exp()),
        (320.0, -1000.0, 100.0, (-20.0_f64).exp()),
    ];
    for point in [ROW, RULER, LOOP] {
        for (x, dy, anchor, factor) in cases {
            let output = navigation().frame(&[spin((x, point.1), 0.0, dy, ZOOM)]);
            same(&output.actions, &[zoom(anchor, factor)]);
        }
    }
    let mut harness = navigation();
    harness.view.viewport.scale = 4.0;
    expect(&mut harness, &[spin(ROW, 0.0, 1.0, ZOOM)], &[]);
    harness.view.viewport.scale = 1048.0 / 100_000.0;
    harness.view.viewport.left = 0.0;
    expect(&mut harness, &[spin(ROW, 0.0, -1.0, ZOOM)], &[]);
}

#[test]
fn a_ruler_drag_pans_left_and_right_and_zooms_up_and_down() {
    let mut harness = navigation();
    let output = harness.frame(&[press(RULER.0, RULER.1), moved(470.0, 4.0)]);
    let wanted = [to_left(1060.0), zoom(250.0, 0.1_f64.exp())];
    same(&output.actions, &wanted);
    expect(&mut harness, &[], &[]);
    assert_eq!(harness.ui.cursor(), CursorIcon::Grabbing);
    expect(
        &mut harness,
        &[moved(470.0, 24.0)],
        &[zoom(250.0, (-0.2_f64).exp())],
    );
    harness.frame(&[release(470.0, 24.0)]);
    assert_ne!(harness.ui.cursor(), CursorIcon::Grabbing);
    let at = at(RULER.0, RULER.1);
    let fine = Event::PointerPressed {
        at,
        modifiers: SHIFT,
    };
    let wanted = [to_left(1006.0), zoom(250.0, 0.01_f64.exp())];
    expect(&mut harness, &[fine, moved(470.0, 4.0)], &wanted);
}

#[test]
fn a_middle_drag_pans_both_ways_and_the_content_follows_the_pointer() {
    let mut harness = navigation();
    expect(&mut harness, &[lines(ROW, -2.5)], &[to_top(100.0)]);
    let output = harness.frame(&[middle_press(ROW.0, ROW.1), moved(520.0, 330.0)]);
    same(&output.actions, &[to_left(960.0), to_top(70.0)]);
    assert_eq!(top(&output), 70.0);
    assert_eq!(harness.ui.cursor(), CursorIcon::Grabbing);
    harness.frame(&[middle_release(520.0, 330.0)]);
    let output = harness.frame(&[middle_press(RULER.0, RULER.1), moved(480.0, 24.0)]);
    same(&output.actions, &[to_left(1040.0), to_top(60.0)]);
    harness.frame(&[middle_release(480.0, 24.0)]);
    assert_ne!(harness.ui.cursor(), CursorIcon::Grabbing);
    expect(
        &mut harness,
        &[press(ROW.0, ROW.1), moved(540.0, 340.0)],
        &[],
    );
}

fn thumb(content: f64, viewport: f64, offset: f64, track: f64) -> (f64, f64) {
    let length = (track * viewport / content).clamp(24.0_f64.min(track), track);
    let range = content - viewport;
    ((track - length) * offset.clamp(0.0, range) / range, length)
}

fn dragged(content: f64, viewport: f64, offset: f64, track: f64, by: f64) -> f64 {
    let (start, length) = thumb(content, viewport, offset, track);
    (content - viewport) * (start + by) / (track - length)
}

#[test]
fn the_scrollbars_drag_and_page_and_their_value_replaces_a_gesture_of_the_same_kind() {
    let mut harness = navigation();
    let layout = harness.frame(&[]).layout;
    let (bar, (start, length)) = (layout.hbar, thumb(50_000.0, 1048.0, 500.0, 1048.0));
    let grip = (bar.x + (start + length / 2.0) as f32, bar.y + 6.0);
    let output = harness.frame(&[press(grip.0, grip.1), moved(grip.0 + 100.0, grip.1)]);
    let wanted = dragged(50_000.0, 1048.0, 500.0, 1048.0, 100.0) / 0.5;
    let [ScrollTimeline { left_ticks }] = output.actions[..] else {
        panic!("{:?}", output.actions);
    };
    assert!(near(left_ticks, wanted), "{left_ticks} {wanted}");
    harness.frame(&[release(grip.0 + 100.0, grip.1)]);
    let paged = |at: (f32, f32), turn: Event| [press(at.0, at.1), release(at.0, at.1), turn];
    for (x, left) in [(bar.right() - 5.0, 3096.0), (bar.x + 2.0, 0.0)] {
        harness.view.viewport.left = 1000.0;
        harness.frame(&[]);
        expect(
            &mut harness,
            &paged((x, grip.1), spin(ROW, 0.0, -1.0, SHIFT)),
            &[to_left(left)],
        );
    }
    let bar = layout.vbar;
    let low = (bar.x + 6.0, bar.bottom() - 5.0);
    let high = (bar.x + 6.0, bar.y + 2.0);
    let mut harness = navigation();
    for (at, wanted) in [(low, 710.0), (low, 770.0), (high, 100.0)] {
        let output = harness.frame(&paged(at, lines(ROW, -1.0)));
        same(&output.actions, &[to_top(wanted)]);
        assert_eq!(top(&output), wanted);
    }
    harness.frame(&[]);
    let (start, length) = thumb(1440.0, 670.0, 100.0, 670.0);
    let grip = (bar.x + 6.0, bar.y + (start + length / 2.0) as f32);
    let output = harness.frame(&[press(grip.0, grip.1), moved(grip.0, grip.1 + 50.0)]);
    let wanted = dragged(1440.0, 670.0, 100.0, 670.0, 50.0);
    let [ScrollRows { top_px }] = output.actions[..] else {
        panic!("{:?}", output.actions);
    };
    assert!(near(f64::from(top_px), wanted), "{top_px} {wanted}");
    assert_eq!(top(&output), top_px.round());
}

#[test]
fn a_frame_holds_one_action_of_each_kind_in_a_fixed_order() {
    let mut events = vec![press(RULER.0, RULER.1), moved(470.0, 4.0)];
    events.extend((0..3).map(|_| lines((470.0, 4.0), -1.0)));
    let wanted = [to_left(1060.0), zoom(250.0, 0.1_f64.exp()), to_top(120.0)];
    expect(&mut navigation(), &events, &wanted);
}

#[test]
fn nothing_is_reported_when_nothing_can_change() {
    let mut harness = navigation();
    harness.view.viewport.left = 150_000.0;
    expect(&mut harness, &[], &[]);
    harness.view.viewport.scale = 0.001;
    expect(&mut harness, &[], &[]);
    expect(&mut Harness::new(view(2, vec![])), &[lines(ROW, -5.0)], &[]);
    let mut scrolled = navigation();
    scrolled.frame(&[lines(ROW, -1000.0)]);
    scrolled.view.tracks.truncate(5);
    assert_eq!(top(&scrolled.frame(&[])), 0.0);
}
