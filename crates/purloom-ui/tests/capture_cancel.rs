use purloom_gfx::{Color, Point, Rect};
use purloom_ui::{Event, FaderSpec, Modifiers, Response, TextSystem, Ui, WidgetId};

const TRACK: Rect = Rect::new(0.0, 0.0, 40.0, 140.0);
const GRIP: Point = Point::new(20.0, 100.0);

struct Rig {
    ui: Ui,
    now: f64,
}

impl Rig {
    fn new() -> Self {
        Self {
            ui: Ui::new(TextSystem::bundled()),
            now: 0.0,
        }
    }

    fn frame<T>(&mut self, events: &[Event], draw: impl FnOnce(&mut Ui) -> T) -> T {
        self.now += 0.1;
        self.ui.begin_frame(200, 140, self.now, events);
        let result = draw(&mut self.ui);
        self.ui.end_frame();
        result
    }
}

fn at(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

fn moved(x: f32, y: f32) -> Event {
    Event::PointerMoved(at(x, y))
}

fn press(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn release(at: Point) -> Event {
    Event::PointerReleased { at }
}

fn steady(ui: &mut Ui) -> Response {
    let fader = FaderSpec::new(-24.0, Color::rgb(0x8E, 0x9B, 0x88));
    let response = ui.fader(WidgetId::new("volume"), TRACK, &fader);
    Response {
        changed: response.changed_db,
        ..response.base
    }
}

fn held_fader() -> Rig {
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    rig.frame(&[press(GRIP)], steady);
    let moving = rig.frame(&[moved(20.0, 70.0)], steady);
    assert!(moving.active && moving.changed.is_some());
    rig
}

#[test]
fn a_cancelled_capture_ends_before_the_events_of_the_next_frame() {
    let mut rig = held_fader();
    rig.ui.cancel_capture();
    let seen = rig.frame(&[moved(20.0, 10.0), release(at(20.0, 10.0))], steady);
    assert!(seen.drag_cancelled && !seen.drag_ended && !seen.clicked && !seen.active);
    assert_eq!(seen.changed, None);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
    let again = rig.frame(&[press(GRIP)], steady);
    assert!(again.drag_started && again.active && !again.drag_cancelled);
}

#[test]
fn a_press_on_the_cancelled_widget_after_the_old_release_starts_a_new_drag() {
    let mut rig = held_fader();
    rig.ui.cancel_capture();
    let began = rig.frame(&[release(GRIP), press(GRIP)], steady);
    assert!(began.drag_started && began.active && !began.drag_cancelled && !began.drag_ended);
    let moving = rig.frame(&[moved(20.0, 60.0)], steady);
    assert!(moving.active && moving.changed.is_some() && !moving.drag_cancelled);
    let ended = rig.frame(&[release(at(20.0, 60.0))], steady);
    assert!(ended.drag_ended && !ended.drag_cancelled && !ended.active);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
}

#[test]
fn a_whole_click_on_the_cancelled_widget_in_the_next_frame_is_a_click_not_a_cancel() {
    let mut rig = held_fader();
    rig.ui.cancel_capture();
    let seen = rig.frame(&[release(GRIP), press(GRIP), release(GRIP)], steady);
    assert!(seen.drag_started && seen.drag_ended && !seen.drag_cancelled && !seen.active);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
}

#[test]
fn a_press_after_cancelling_capture_is_not_a_double_click() {
    let mut rig = Rig::new();
    let target = WidgetId::new("press-target");
    let draw = |ui: &mut Ui| ui.interact(target, TRACK);
    rig.frame(&[], draw);
    let first = rig.frame(&[press(GRIP)], draw);
    assert!(first.pressed && first.active && !first.double_clicked);

    rig.ui.cancel_capture();
    let next = rig.frame(&[press(GRIP)], draw);
    assert!(next.pressed && next.active && !next.double_clicked && !next.cancelled);
    let final_release = rig.frame(&[release(GRIP)], draw);
    assert!(final_release.clicked && !final_release.active);
}

#[test]
fn a_capture_loss_still_waits_behind_the_events_of_the_next_frame() {
    let mut rig = held_fader();
    rig.ui.capture_lost();
    let seen = rig.frame(&[moved(20.0, 10.0), release(at(20.0, 10.0))], steady);
    assert!(seen.drag_ended && !seen.drag_cancelled && seen.changed.is_some());
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
}

#[test]
fn a_pending_cancel_needs_a_frame_but_is_not_a_drag() {
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    rig.ui.cancel_capture();
    assert!(rig.ui.needs_frame() && !rig.ui.is_dragging());
    assert!(!rig.frame(&[], steady).drag_cancelled);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
    rig.frame(&[press(GRIP)], steady);
    rig.ui.cancel_capture();
    assert!(rig.ui.needs_frame() && rig.ui.is_dragging());
    assert!(rig.frame(&[], steady).drag_cancelled);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
}

#[test]
fn a_press_on_another_widget_after_a_cancel_is_a_new_pointer_sequence() {
    let (first, second) = (WidgetId::new("first"), WidgetId::new("second"));
    let draw = |ui: &mut Ui| {
        [
            ui.interact(first, Rect::new(0.0, 0.0, 40.0, 40.0)),
            ui.interact(second, Rect::new(50.0, 0.0, 40.0, 40.0)),
        ]
    };
    let (on_first, on_second) = (at(20.0, 20.0), at(70.0, 20.0));
    for cancelled_by_app in [true, false] {
        let mut rig = Rig::new();
        rig.frame(&[], draw);
        rig.frame(&[press(on_first)], draw);
        if cancelled_by_app {
            rig.ui.cancel_capture();
        } else {
            rig.ui.capture_lost();
        }
        let [stale, fresh] = rig.frame(&[press(on_second)], draw);
        assert!(stale.cancelled && !stale.active, "{cancelled_by_app}");
        assert_eq!(
            fresh.active && !fresh.cancelled,
            cancelled_by_app,
            "{cancelled_by_app}"
        );
    }
}
