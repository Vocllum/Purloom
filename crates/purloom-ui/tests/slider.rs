use purloom_gfx::{Color, Point, Rect};
use purloom_ui::theme::SHELL_INSET;
use purloom_ui::{Event, Modifiers, Response, Slider, WidgetId};

mod widget_rig;
use widget_rig::Rig;

const AREA: Rect = Rect::new(10.0, 20.0, 130.0, 20.0);
const COLOR: Color = Color::rgb(0x8E, 0x9B, 0x88);
const ID: WidgetId = WidgetId::new("gain");
const NAN: f32 = f32::NAN;

struct Gain {
    rig: Rig,
    slider: Slider,
}

impl Gain {
    fn new(value: f32, default: f32) -> Self {
        let slider = Slider {
            value,
            default,
            bipolar: false,
            color: COLOR,
        };
        let mut gain = Self {
            rig: Rig::new(|x| Point::new(x, 30.0)),
            slider,
        };
        gain.play("");
        gain
    }

    fn play(&mut self, script: &str) -> Response {
        let Self { rig, slider } = self;
        let response = rig.play(script, |ui| ui.slider(ID, AREA, slider));
        slider.value = response.changed.unwrap_or(slider.value);
        response
    }

    fn walk(&mut self, script: &str) -> Vec<f32> {
        let values = script.split('|').map(|frame| {
            self.play(frame);
            (self.slider.value * 1000.0).round() / 1000.0
        });
        values.collect()
    }
}

fn walk(value: f32, default: f32, script: &str) -> Vec<f32> {
    Gain::new(value, default).walk(script)
}

#[test]
fn drags_clamp_shift_refines_the_wheel_steps_and_a_double_click_resets() {
    let drag = walk(
        0.25,
        0.5,
        "down45 | move105 | move135 | move400 | move340 | move-90 | up-90",
    );
    assert_eq!(drag, [0.25, 0.75, 1.0, 1.0, 0.5, 0.0, 0.0]);
    assert_eq!(walk(0.25, 0.5, "shiftdown45 move105"), [0.3]);
    let wheel = walk(
        0.5,
        0.5,
        "wheel45/0/2 | shiftwheel45/0/-1 | wheel45/3/0 | wheel150/0/3",
    );
    assert_eq!(wheel, [0.52, 0.519, 0.519, 0.519]);
    assert_eq!(walk(0.8, 0.25, "down45 up45 | down45"), [0.8, 0.25]);
    assert_eq!(walk(0.8, 0.25, "down45 up45 lose | down45"), [0.8, 0.25]);
    assert_eq!(walk(0.8, 0.25, "down45 | lose | down45"), [0.8, 0.8, 0.8]);
    assert_eq!(
        walk(0.8, 0.25, "down45 | capture | down45"),
        [0.8, 0.8, 0.8]
    );
}

#[test]
fn the_response_reports_a_second_press_in_time_as_a_double_click() {
    let mut gain = Gain::new(0.8, 0.25);
    assert!(!gain.play("down45 up45").double_clicked);
    assert!(gain.play("down45").double_clicked);
    assert!(!gain.play("up45").double_clicked);
    (0..5).for_each(|_| _ = gain.play(""));
    assert!(!gain.play("down45").double_clicked);
}

#[test]
fn a_drag_step_that_is_not_finite_changes_nothing() {
    for jump in ["+inf", "-inf"] {
        let script = format!("down45 | move{jump} | move105 | move115 | up115");
        assert_eq!(walk(0.25, 0.5, &script), [0.25, 0.25, 0.25, 0.333, 0.333]);
    }
}

#[test]
fn the_response_reports_the_gesture_and_a_cancel_changes_nothing() {
    let mut gain = Gain::new(0.25, 0.5);
    let begun = gain.play("down45");
    assert!(begun.drag_started && begun.active && begun.hovered && begun.changed.is_none());
    gain.play("move105");
    let lost = gain.play("lose move135");
    assert!(lost.drag_cancelled && !lost.drag_ended && !lost.clicked && !lost.active);
    assert_eq!((lost.changed, gain.slider.value), (None, 0.75));
    let late = gain.play("move140 up140");
    assert!(!late.drag_ended && !late.drag_cancelled && late.changed.is_none());
    let again = gain.play("down45");
    assert!(again.drag_started && again.active && !again.drag_cancelled);
    assert!(gain.play("up45").drag_ended);
}

#[test]
fn the_thumb_and_the_fill_follow_the_value_over_the_slot_and_odd_values_are_tamed() {
    for (value, x, fill) in [(0.0, 10.0, 0.0), (0.5, 70.0, 60.0), (1.0, 130.0, 120.0)] {
        let gain = Gain::new(value, 0.5);
        assert_eq!(gain.rig.drawn[3].0, Rect::new(x, 20.0, 10.0, 20.0));
        assert_eq!(gain.rig.drawn[1].0, Rect::new(15.0, 28.0, fill, 4.0));
        assert_eq!(
            gain.rig.drawn[0],
            (Rect::new(15.0, 28.0, 120.0, 4.0), SHELL_INSET)
        );
    }
    let mut pan = Gain::new(0.75, 0.5);
    pan.slider.bipolar = true;
    pan.play("");
    assert_eq!(pan.rig.drawn[1].0, Rect::new(75.0, 28.0, 30.0, 4.0));
    pan.slider.value = 0.25;
    pan.play("");
    assert_eq!(pan.rig.drawn[1].0, Rect::new(45.0, 28.0, 30.0, 4.0));
    let mut gain = Gain::new(0.0, 0.5);
    let rest = gain.rig.drawn[3].1;
    gain.walk("move45 | ");
    assert_ne!(gain.rig.drawn[3].1, rest);
    for (given, drawn) in [(1.5, 130.0), (-2.0, 10.0), (NAN, 10.0)] {
        let mut gain = Gain::new(0.5, 0.5);
        gain.slider.value = given;
        assert_eq!(
            (gain.play("").changed, gain.rig.drawn[3].0.x),
            (None, drawn)
        );
    }
}

#[test]
fn hostile_defaults_pointer_positions_and_wheel_turns_never_report_nan() {
    let mut gain = Gain::new(0.5, NAN);
    for frame in [
        "down45 up45",
        "down45",
        "up45",
        "down45 nan",
        "up45",
        "wheel45/0/NaN",
    ] {
        assert!(
            gain.play(frame).changed.is_none_or(f32::is_finite) && gain.slider.value.is_finite()
        );
    }
}

#[test]
fn the_whole_rectangle_grabs_the_slider_and_nothing_outside_it() {
    let probes = [
        (45.0, 19.9, false),
        (45.0, 20.0, true),
        (45.0, 21.0, true),
        (45.0, 27.0, true),
        (45.0, 33.0, true),
        (45.0, 39.9, true),
        (45.0, 40.0, false),
        (9.9, 30.0, false),
        (10.0, 30.0, true),
        (139.9, 30.0, true),
        (140.0, 30.0, false),
    ];
    for (x, y, grabbed) in probes {
        let mut gain = Gain::new(0.25, 0.5);
        let press = Event::PointerPressed {
            at: Point::new(x, y),
            modifiers: Modifiers::default(),
        };
        let response = gain
            .rig
            .play_events(&[press], |ui| ui.slider(ID, AREA, &gain.slider));
        assert_eq!(
            (response.drag_started, response.active),
            (grabbed, grabbed),
            "{x} {y}"
        );
    }
}

#[test]
fn the_fill_and_the_thumb_are_drawn_at_the_new_value_in_the_frame_that_changes_it() {
    let mut gain = Gain::new(0.25, 0.5);
    gain.play("down45 move105");
    assert_eq!(gain.rig.drawn[1].0, Rect::new(15.0, 28.0, 90.0, 4.0));
    assert_eq!(gain.rig.drawn[3].0, Rect::new(100.0, 20.0, 10.0, 20.0));
}

#[test]
fn the_thumb_is_22_pixels_tall_on_a_taller_rectangle_and_centred_with_the_slot() {
    let area = Rect::new(10.0, 20.0, 130.0, 40.0);
    let slider = Slider {
        value: 0.5,
        default: 0.5,
        bipolar: false,
        color: COLOR,
    };
    let mut rig = Rig::new(|x| Point::new(x, 40.0));
    rig.play("", |ui| ui.slider(ID, area, &slider));
    assert_eq!(rig.drawn[0].0, Rect::new(15.0, 38.0, 120.0, 4.0));
    assert_eq!(rig.drawn[3].0, Rect::new(70.0, 29.0, 10.0, 22.0));
}
