use purloom_gfx::{rasterize, Color, Point, Rect};
use purloom_ui::{
    db_to_fader_unit, dial_angle, fader_unit_to_db, meter_fraction, AutoState, Event, FaderSpec,
    KnobSpec, ModRoute, Modifiers, Response, TextSystem, Ui, WidgetId, FINE_WHEEL_STEP,
    KNOB_DRAG_PIXELS, WHEEL_STEP,
};

const BUTTON: Rect = Rect::new(10.0, 10.0, 80.0, 28.0);
const KNOB: Rect = Rect::new(10.0, 10.0, 56.0, 86.0);
const KNOB_CENTER: Point = Point::new(38.0, 38.0);
const COLOR: Color = Color::rgb(0x8E, 0x9B, 0x88);

fn press(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn release(at: Point) -> Event {
    Event::PointerReleased { at }
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::default()
    }
}

struct Harness {
    ui: Ui,
    now: f64,
}

impl Harness {
    fn new() -> Self {
        Self {
            ui: Ui::new(TextSystem::bundled()),
            now: 0.0,
        }
    }

    fn frame<T>(&mut self, events: &[Event], draw: impl FnOnce(&mut Ui) -> T) -> T {
        self.now += 0.1;
        self.ui.begin_frame(200, 120, self.now, events);
        let result = draw(&mut self.ui);
        self.ui.end_frame();
        result
    }

    fn button(&mut self, events: &[Event]) -> Response {
        self.frame(events, |ui| {
            ui.button(WidgetId::new("play"), BUTTON, "Play")
        })
    }

    fn knob(&mut self, value: f32, events: &[Event]) -> Response {
        self.frame(events, |ui| {
            let response = ui.knob(
                WidgetId::new("cutoff"),
                KNOB,
                &KnobSpec {
                    label: "Cutoff",
                    value,
                    default: 0.25,
                    bipolar: false,
                    routes: &[],
                    effective_value: None,
                    telemetry_slot: None,
                    automation: AutoState::None,
                    display: "1.20 kHz",
                    color: COLOR,
                    hint: None,
                },
            );
            Response {
                changed: response.value,
                ..response.base
            }
        })
    }
}

#[test]
fn a_press_and_release_inside_a_button_is_a_click() {
    let mut h = Harness::new();
    let center = BUTTON.center();
    assert_eq!(h.button(&[]), Response::default());
    let pressed = h.button(&[press(center)]);
    assert!(pressed.drag_started && pressed.active && pressed.hovered);
    assert!(!pressed.clicked);
    let held = h.button(&[]);
    assert!(held.active && !held.drag_started);
    let released = h.button(&[release(center)]);
    assert!(released.clicked && released.drag_ended && !released.active);
    let idle = h.button(&[]);
    assert!(idle.hovered && !idle.clicked && !idle.drag_ended);
}

#[test]
fn press_and_release_in_one_frame_still_clicks() {
    let mut h = Harness::new();
    h.button(&[]);
    let response = h.button(&[press(BUTTON.center()), release(BUTTON.center())]);
    assert!(response.drag_started && response.clicked && response.drag_ended);
}

#[test]
fn releasing_outside_ends_the_drag_without_a_click() {
    let mut h = Harness::new();
    h.button(&[]);
    h.button(&[press(BUTTON.center())]);
    let response = h.button(&[release(Point::new(150.0, 100.0))]);
    assert!(response.drag_ended && !response.clicked);
    assert!(!h.button(&[]).hovered);
}

#[test]
fn events_before_a_widget_was_shown_do_nothing() {
    let mut h = Harness::new();
    let response = h.button(&[press(BUTTON.center()), release(BUTTON.center())]);
    assert_eq!(response, Response::default());
    assert!(!h.ui.is_dragging());
}

#[test]
fn the_widget_drawn_last_receives_presses_where_widgets_overlap() {
    let mut h = Harness::new();
    let lower = WidgetId::new("lower");
    let upper = WidgetId::new("upper");
    let draw = |ui: &mut Ui| {
        (
            ui.button(lower, Rect::new(0.0, 0.0, 60.0, 30.0), "A"),
            ui.button(upper, Rect::new(40.0, 0.0, 60.0, 30.0), "B"),
        )
    };
    h.frame(&[], draw);
    let (a, b) = h.frame(&[press(Point::new(50.0, 10.0))], draw);
    assert!(b.drag_started && !a.drag_started && !a.hovered);
    let (a, _) = h.frame(
        &[
            release(Point::new(50.0, 10.0)),
            press(Point::new(20.0, 10.0)),
        ],
        draw,
    );
    assert!(a.drag_started);
}

#[test]
fn dragging_a_knob_up_raises_its_value_and_shift_refines_it() {
    let mut h = Harness::new();
    h.knob(0.25, &[]);
    let started = h.knob(0.25, &[press(KNOB_CENTER)]);
    assert!(started.drag_started);
    assert_eq!(started.changed, None);
    let up = h.knob(0.25, &[Event::PointerMoved(Point::new(38.0, 38.0 - 100.0))]);
    assert_eq!(up.changed, Some(0.25 + 100.0 / KNOB_DRAG_PIXELS));
    let fine = h.knob(
        0.75,
        &[
            Event::ModifiersChanged(shift()),
            Event::PointerMoved(Point::new(38.0, -62.0 + 100.0)),
        ],
    );
    let expected = 0.75 - 0.1 * 100.0 / KNOB_DRAG_PIXELS;
    assert!((fine.changed.unwrap() - expected).abs() < 1e-6, "{fine:?}");
    let clamped = h.knob(
        0.9,
        &[
            Event::ModifiersChanged(Modifiers::default()),
            Event::PointerMoved(Point::new(38.0, -500.0)),
        ],
    );
    assert_eq!(clamped.changed, Some(1.0));
    let unchanged = h.knob(1.0, &[Event::PointerMoved(Point::new(38.0, -600.0))]);
    assert_eq!(unchanged.changed, None);
    assert!(unchanged.active && unchanged.hovered);
    let ended = h.knob(1.0, &[release(Point::new(150.0, -600.0))]);
    assert!(ended.drag_ended);
}

#[test]
fn double_clicking_a_knob_resets_it_to_its_default() {
    let mut h = Harness::new();
    h.knob(0.8, &[]);
    let first = h.knob(0.8, &[press(KNOB_CENTER), release(KNOB_CENTER)]);
    assert_eq!(first.changed, None);
    let second = h.knob(0.8, &[press(KNOB_CENTER)]);
    assert_eq!(second.changed, Some(0.25));
    h.knob(0.25, &[release(KNOB_CENTER)]);
    let third = h.knob(0.8, &[press(KNOB_CENTER), release(KNOB_CENTER)]);
    assert_eq!(third.changed, None);
    for _ in 0..5 {
        h.knob(0.8, &[]);
    }
    let late = h.knob(0.8, &[press(KNOB_CENTER), release(KNOB_CENTER)]);
    assert_eq!(late.changed, None);
}

#[test]
fn presses_far_apart_are_not_a_double_click() {
    let mut h = Harness::new();
    h.knob(0.8, &[]);
    h.knob(0.8, &[press(KNOB_CENTER), release(KNOB_CENTER)]);
    let moved = Point::new(KNOB_CENTER.x + 6.0, KNOB_CENTER.y);
    let second = h.knob(0.8, &[press(moved), release(moved)]);
    assert_eq!(second.changed, None);
}

#[test]
fn the_wheel_steps_the_hovered_knob_and_shift_steps_finely() {
    let mut h = Harness::new();
    h.knob(0.5, &[]);
    let coarse = h.knob(
        0.5,
        &[Event::Wheel {
            at: KNOB_CENTER,
            dx: 0.0,
            dy: 2.0,
            modifiers: Modifiers::default(),
        }],
    );
    assert!((coarse.changed.unwrap() - (0.5 + 2.0 * WHEEL_STEP)).abs() < 1e-6);
    assert!(!coarse.drag_started);
    let fine = h.knob(
        0.5,
        &[Event::Wheel {
            at: KNOB_CENTER,
            dx: 0.0,
            dy: -1.0,
            modifiers: shift(),
        }],
    );
    assert!((fine.changed.unwrap() - (0.5 - FINE_WHEEL_STEP)).abs() < 1e-6);
    let elsewhere = h.knob(
        0.5,
        &[Event::Wheel {
            at: Point::new(150.0, 100.0),
            dx: 0.0,
            dy: 3.0,
            modifiers: Modifiers::default(),
        }],
    );
    assert_eq!(elsewhere.changed, None);
}

#[test]
fn a_drag_keeps_the_pointer_when_it_leaves_the_window() {
    let mut h = Harness::new();
    h.knob(0.5, &[]);
    h.knob(0.5, &[press(KNOB_CENTER)]);
    let left = h.knob(
        0.5,
        &[
            Event::PointerLeft,
            Event::PointerMoved(Point::new(38.0, 18.0)),
        ],
    );
    assert_eq!(left.changed, Some(0.5 + 20.0 / KNOB_DRAG_PIXELS));
    h.knob(0.5, &[release(KNOB_CENTER)]);
    let gone = h.knob(0.5, &[Event::PointerLeft]);
    assert!(!gone.hovered);
}

#[test]
fn faders_move_by_the_track_length_and_reset_on_double_click() {
    let mut h = Harness::new();
    let rect = Rect::new(0.0, 0.0, 40.0, 140.0);
    let fader = |value: f32| FaderSpec {
        default_db: fader_unit_to_db(0.75),
        ..FaderSpec::new(fader_unit_to_db(value), COLOR)
    };
    let id = WidgetId::new("volume");
    h.frame(&[], |ui| ui.fader(id, rect, &fader(0.2)));
    let track = 140.0 - (11.0 + 4.0 + 4.0) - 12.0;
    let moved = h.frame(
        &[
            press(Point::new(20.0, 100.0)),
            Event::PointerMoved(Point::new(20.0, 100.0 - track / 2.0)),
        ],
        |ui| ui.fader(id, rect, &fader(0.2)),
    );
    let moved_unit = db_to_fader_unit(moved.changed_db.unwrap());
    assert!((moved_unit - 0.7).abs() < 1e-5, "{moved:?}");
    let tap = Point::new(20.0, 60.0);
    let current = Point::new(20.0, 100.0 - track / 2.0);
    let first = h.frame(&[release(current), press(tap), release(tap)], |ui| {
        ui.fader(id, rect, &fader(0.7))
    });
    assert_eq!(first.changed_db, None);
    let reset = h.frame(&[press(tap)], |ui| ui.fader(id, rect, &fader(0.7)));
    let reset_unit = db_to_fader_unit(reset.changed_db.unwrap());
    assert!((reset_unit - 0.75).abs() < 1e-5, "{reset:?}");
}

#[test]
fn eased_values_start_at_their_target_and_move_linearly() {
    let mut ui = Ui::new(TextSystem::bundled());
    let id = WidgetId::new("fade");
    ui.begin_frame(10, 10, 1.0, &[]);
    assert_eq!(ui.ease(id, 0, 0.0, 0.12), 0.0);
    assert_eq!(ui.ease(id, 2, 0.7, 0.12), 0.7);
    ui.end_frame();
    ui.begin_frame(10, 10, 1.06, &[]);
    assert!((ui.ease(id, 0, 1.0, 0.12) - 0.5).abs() < 1e-3);
    ui.end_frame();
    ui.begin_frame(10, 10, 1.5, &[]);
    assert_eq!(ui.ease(id, 0, 1.0, 0.12), 1.0);
    ui.end_frame();
    ui.begin_frame(10, 10, 1.4, &[]);
    assert_eq!(ui.ease(id, 0, 0.0, 0.12), 1.0);
    ui.end_frame();
    ui.begin_frame(10, 10, 1.5, &[]);
    assert_eq!(ui.ease(id, 1, 0.3, 0.0), 0.3);
    assert_eq!(ui.ease(id, 1, 0.9, 0.0), 0.9);
}

#[test]
fn widget_ids_are_stable_and_children_are_distinct() {
    assert_eq!(WidgetId::new("cutoff"), WidgetId::new("cutoff"));
    assert_ne!(WidgetId::new("cutoff"), WidgetId::new("resonance"));
    let parent = WidgetId::new("track");
    assert_eq!(parent.child(3), parent.child(3));
    assert_ne!(parent.child(3), parent.child(4));
    assert_ne!(parent.child(0), parent);
}

#[test]
fn dial_and_meter_mappings_cover_their_ranges() {
    let pi = std::f32::consts::PI;
    assert_eq!(dial_angle(0.0), 0.75 * pi);
    assert_eq!(dial_angle(1.0), 2.25 * pi);
    assert_eq!(dial_angle(0.5), 1.5 * pi);
    assert_eq!(dial_angle(-1.0), dial_angle(0.0));
    assert_eq!(meter_fraction(-60.0), 0.0);
    assert_eq!(meter_fraction(6.0), 1.0);
    assert_eq!(meter_fraction(-27.0), 0.5);
    assert_eq!(meter_fraction(-200.0), 0.0);
    assert_eq!(meter_fraction(f32::NAN), 0.0);
}

#[test]
fn a_modulated_knob_draws_its_range_outside_the_value_ring() {
    let render = |routes: &[ModRoute]| {
        let mut ui = Ui::new(TextSystem::bundled());
        ui.begin_frame(80, 100, 0.0, &[]);
        ui.knob(
            WidgetId::new("k"),
            KNOB,
            &KnobSpec {
                label: "Cutoff",
                value: 0.5,
                default: 0.5,
                bipolar: false,
                routes,
                effective_value: None,
                telemetry_slot: None,
                automation: AutoState::None,
                display: "1.20 kHz",
                color: Color::rgb(255, 0, 0),
                hint: None,
            },
        );
        rasterize(&ui.end_frame()).unwrap()
    };
    let plain = render(&[]);
    let routes = [ModRoute {
        id: 1,
        depth: 0.4,
        bipolar: false,
        enabled: true,
        selected: false,
        color: Color::rgb(255, 0, 0),
    }];
    let modulated = render(&routes);
    let radius = 28.0 - 7.5 + 3.0;
    let angle = dial_angle(0.8);
    let x = (KNOB_CENTER.x + angle.cos() * radius) as u32;
    let y = (KNOB_CENTER.y + angle.sin() * radius) as u32;
    let [r, g, _, _] = modulated.pixel(x, y).unwrap();
    assert!(r > g + 60, "modulated pixel {:?}", modulated.pixel(x, y));
    let [r, g, _, _] = plain.pixel(x, y).unwrap();
    assert!(r < g + 10, "plain pixel {:?}", plain.pixel(x, y));
    let value_angle = dial_angle(0.25);
    let plain_radius = 28.0 - 4.0;
    let vx = (KNOB_CENTER.x + value_angle.cos() * plain_radius) as u32;
    let vy = (KNOB_CENTER.y + value_angle.sin() * plain_radius) as u32;
    let [r, g, _, _] = plain.pixel(vx, vy).unwrap();
    assert!(r > 200 && g < 60, "value arc {:?}", plain.pixel(vx, vy));
}

#[test]
fn scaled_frames_are_device_sized_while_events_stay_logical() {
    let mut h = Harness::new();
    h.ui.set_scale(1.5);
    h.ui.set_scale(0.0);
    h.now += 0.1;
    h.ui.begin_frame(200, 120, h.now, &[]);
    h.ui.button(WidgetId::new("play"), BUTTON, "Play");
    let scene = h.ui.end_frame();
    assert_eq!(
        (scene.width(), scene.height(), scene.scale()),
        (300, 180, 1.5)
    );
    let response = h.button(&[press(BUTTON.center()), release(BUTTON.center())]);
    assert!(response.clicked);
}
