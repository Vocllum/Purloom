use std::path::PathBuf;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::{
    db_to_fader_unit, fader_unit_to_db, AutoState, Button, CursorIcon, Event, FaderSpec, ImeEvent,
    Interaction, Key, KnobSpec, Modifiers, Response, TextSystem, Ui, WidgetId, WHEEL_STEP,
};

mod common;
use common::SplitMix64;

const TRACK: Rect = Rect::new(0.0, 0.0, 40.0, 140.0);
const KNOB: Rect = Rect::new(100.0, 10.0, 56.0, 86.0);
const CLIP: Rect = Rect::new(0.0, 0.0, 100.0, 40.0);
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

fn pressed(button: Button, at: Point) -> Event {
    Event::ButtonPressed {
        button,
        at,
        modifiers: Modifiers::default(),
    }
}

fn released(button: Button, at: Point) -> Event {
    Event::ButtonReleased { button, at }
}

fn scroll(at: Point, dx: f32, dy: f32) -> Event {
    Event::Wheel {
        at,
        dx,
        dy,
        modifiers: Modifiers::default(),
    }
}

fn only_hovered() -> Response {
    Response {
        hovered: true,
        ..Response::default()
    }
}

fn fader(ui: &mut Ui, value: f32) -> Response {
    let fader = FaderSpec {
        default_db: fader_unit_to_db(0.75),
        ..FaderSpec::new(fader_unit_to_db(value), Color::rgb(0x8E, 0x9B, 0x88))
    };
    let response = ui.fader(WidgetId::new("volume"), TRACK, &fader);
    Response {
        changed: response.changed_db.map(db_to_fader_unit),
        ..response.base
    }
}

fn steady(ui: &mut Ui) -> Response {
    fader(ui, 0.2)
}

fn knob_with(ui: &mut Ui, value: f32, default: f32) -> Response {
    let knob = KnobSpec {
        label: "Cutoff",
        value,
        default,
        bipolar: false,
        routes: &[],
        effective_value: None,
        telemetry_slot: None,
        automation: AutoState::None,
        display: "1.2 kHz",
        color: Color::rgb(0x8E, 0x9B, 0x88),
        hint: None,
    };
    let response = ui.knob(WidgetId::new("cutoff"), KNOB, &knob);
    Response {
        changed: response.value,
        ..response.base
    }
}

fn knob(ui: &mut Ui) -> Response {
    knob_with(ui, 0.5, 0.5)
}

#[test]
fn a_widget_half_outside_its_clip_is_hit_through_the_visible_half_only() {
    let mut rig = Rig::new();
    let id = WidgetId::new("clipped");
    let draw = |ui: &mut Ui| {
        ui.push_clip(Rect::new(0.0, 0.0, 100.0, 100.0));
        let hit = ui.interact(id, Rect::new(50.0, 10.0, 100.0, 20.0));
        ui.pop_clip();
        hit
    };
    rig.frame(&[], draw);
    let mut hovered_at = |x: f32| rig.frame(&[moved(x, 20.0)], draw).hovered;
    assert!(hovered_at(75.0) && hovered_at(99.5));
    assert!(!hovered_at(100.0) && !hovered_at(125.0));
    let hidden = rig.frame(&[press(at(125.0, 20.0))], draw);
    assert!(!hidden.pressed && !hidden.active);
    let visible = rig.frame(&[press(at(75.0, 20.0))], draw);
    assert!(visible.pressed && visible.active);
}

#[test]
fn nested_clips_intersect_popping_restores_and_an_empty_clip_hides_everything() {
    let mut rig = Rig::new();
    let ids = [0, 1, 2, 3, 4].map(|index| WidgetId::new("row").child(index));
    let draw = |ui: &mut Ui| {
        let row = |ui: &mut Ui, index: usize| {
            let rect = Rect::new(0.0, 28.0 * index as f32, 200.0, 20.0);
            ui.interact(ids[index], rect).hovered
        };
        ui.push_clip(Rect::new(0.0, 0.0, 100.0, 140.0));
        ui.push_clip(Rect::new(60.0, 0.0, 100.0, 140.0));
        let inner = row(ui, 0);
        ui.pop_clip();
        let outer = row(ui, 1);
        ui.pop_clip();
        let free = row(ui, 2);
        ui.push_clip(Rect::new(10.0, 84.0, 0.0, 0.0));
        let zero = row(ui, 3);
        ui.pop_clip();
        ui.push_clip(Rect::new(10.0, 112.0, -20.0, 20.0));
        let negative = row(ui, 4);
        ui.pop_clip();
        [inner, outer, free, zero, negative]
    };
    rig.frame(&[], draw);
    let mut hovered_at = |x: f32, y: f32| rig.frame(&[moved(x, y)], draw);
    assert_eq!(hovered_at(30.0, 10.0), [false; 5]);
    assert_eq!(hovered_at(80.0, 10.0), [true, false, false, false, false]);
    assert_eq!(hovered_at(120.0, 10.0), [false; 5]);
    assert_eq!(hovered_at(30.0, 38.0), [false, true, false, false, false]);
    assert_eq!(hovered_at(120.0, 38.0), [false; 5]);
    assert_eq!(hovered_at(190.0, 66.0), [false, false, true, false, false]);
    assert_eq!(hovered_at(10.0, 90.0), [false; 5]);
    assert_eq!(hovered_at(5.0, 120.0), [false; 5]);
}

#[test]
fn clips_reach_the_scene_and_never_outlive_their_frame() {
    let mut rig = Rig::new();
    let clip = Rect::new(1.0, 2.0, 30.0, 40.0);
    rig.ui.begin_frame(200, 140, 0.0, &[]);
    rig.ui.pop_clip();
    rig.ui.push_clip(clip);
    rig.ui.pop_clip();
    let scene = rig.ui.end_frame();
    assert_eq!(
        scene.commands(),
        [Command::PushClip(clip), Command::PopClip]
    );
    let id = WidgetId::new("late");
    let draw = |ui: &mut Ui| ui.interact(id, Rect::new(50.0, 50.0, 10.0, 10.0));
    rig.frame(&[], |ui| ui.push_clip(Rect::new(0.0, 0.0, 1.0, 1.0)));
    rig.frame(&[], draw);
    assert!(rig.frame(&[moved(55.0, 55.0)], draw).hovered);
}

#[test]
fn losing_focus_cancels_a_fader_drag_and_the_late_release_does_nothing() {
    let mut rig = Rig::new();
    rig.frame(&[], |ui| fader(ui, 0.2));
    let events = [press(at(20.0, 100.0)), moved(20.0, 70.0)];
    let dragged = rig.frame(&events, |ui| fader(ui, 0.2));
    let value = dragged.changed.expect("the move changes the value");
    assert!(dragged.drag_started && !dragged.drag_cancelled);
    let events = [moved(20.0, 40.0), Event::Focus(false)];
    let lost = rig.frame(&events, |ui| fader(ui, value));
    assert!(lost.drag_cancelled && !lost.drag_ended && !lost.clicked && !lost.active);
    assert_eq!(lost.changed, None);
    assert!(!rig.ui.is_dragging());
    let events = [moved(20.0, 10.0), release(at(20.0, 10.0))];
    assert_eq!(rig.frame(&events, |ui| fader(ui, value)), only_hovered());
    let again = rig.frame(&[press(at(20.0, 10.0))], |ui| fader(ui, value));
    assert!(again.drag_started && again.active && !again.drag_cancelled);
}

#[test]
fn a_press_and_the_loss_in_one_frame_report_both_and_an_idle_loss_reports_nothing() {
    let mut rig = Rig::new();
    rig.frame(&[], |ui| fader(ui, 0.2));
    let events = [press(at(20.0, 100.0)), Event::Focus(false)];
    let both = rig.frame(&events, |ui| fader(ui, 0.2));
    assert!(both.drag_started && both.drag_cancelled && !both.active);
    assert_eq!(both.changed, None);
    rig.ui.capture_lost();
    assert!(!rig.frame(&[], |ui| fader(ui, 0.2)).drag_cancelled);
    rig.frame(&[press(at(20.0, 100.0))], |ui| fader(ui, 0.2));
    rig.ui.capture_lost();
    assert!(rig.ui.needs_frame());
    let next = rig.frame(&[], |ui| fader(ui, 0.2));
    assert!(next.drag_cancelled && !next.active);
    assert!(!rig.frame(&[], |ui| fader(ui, 0.2)).drag_cancelled);
}

#[test]
fn a_capture_loss_requested_before_the_frame_that_applies_a_press_still_cancels_it() {
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    rig.ui.capture_lost();
    let seen = rig.frame(&[press(GRIP)], steady);
    assert!(seen.drag_started && seen.drag_cancelled && !seen.active);
    assert_eq!(seen.changed, None);
    assert!(!rig.ui.needs_frame());
    assert_eq!(rig.frame(&[release(GRIP)], steady), only_hovered());
    let again = rig.frame(&[press(GRIP)], steady);
    assert!(again.drag_started && again.active && !again.drag_cancelled);
}

#[test]
fn a_pending_capture_loss_needs_a_frame_but_is_not_a_drag() {
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
    rig.ui.capture_lost();
    assert!(rig.ui.needs_frame() && !rig.ui.is_dragging());
    assert!(!rig.frame(&[], steady).drag_cancelled);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
    rig.frame(&[press(GRIP)], steady);
    assert!(rig.ui.needs_frame() && rig.ui.is_dragging());
    rig.ui.capture_lost();
    assert!(rig.ui.needs_frame() && rig.ui.is_dragging());
    assert!(rig.frame(&[], steady).drag_cancelled);
    assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
}

fn lose_capture(
    earlier: &[Event],
    events: &[Event],
    by_event: bool,
) -> (Response, bool, Response, Response) {
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    rig.frame(earlier, steady);
    let seen = if by_event {
        let events: Vec<Event> = events
            .iter()
            .cloned()
            .chain([Event::Focus(false)])
            .collect();
        rig.frame(&events, steady)
    } else {
        rig.ui.capture_lost();
        rig.frame(events, steady)
    };
    let pending = rig.ui.needs_frame();
    let late = rig.frame(&[release(GRIP)], steady);
    let next = rig.frame(&[press(GRIP)], steady);
    (seen, pending, late, next)
}

#[test]
fn a_capture_loss_call_acts_like_a_focus_loss_event_after_the_events_of_the_next_frame() {
    let cases = [
        ("nothing to lose", vec![], vec![], false),
        (
            "a press from an earlier frame",
            vec![press(GRIP)],
            vec![moved(20.0, 60.0)],
            true,
        ),
        (
            "a press waiting in the queue",
            vec![],
            vec![press(GRIP)],
            true,
        ),
        (
            "a release waiting behind an earlier press",
            vec![press(GRIP)],
            vec![release(GRIP)],
            false,
        ),
        (
            "a whole click waiting in the queue",
            vec![],
            vec![press(GRIP), release(GRIP)],
            false,
        ),
        (
            "a loss event already in the queue",
            vec![press(GRIP)],
            vec![Event::Focus(false)],
            true,
        ),
    ];
    for (name, earlier, events, cancelled) in cases {
        let by_event = lose_capture(&earlier, &events, true);
        assert_eq!(by_event.0.drag_cancelled, cancelled, "{name}");
        assert_eq!(by_event, lose_capture(&earlier, &events, false), "{name}");
    }
}

#[test]
fn every_press_lost_within_one_frame_is_reported_cancelled() {
    let (first, second) = (WidgetId::new("first"), WidgetId::new("second"));
    let draw = |ui: &mut Ui| {
        [
            ui.interact(first, Rect::new(0.0, 0.0, 40.0, 40.0)),
            ui.interact(second, Rect::new(50.0, 0.0, 40.0, 40.0)),
        ]
    };
    let (on_first, on_second) = (at(20.0, 20.0), at(70.0, 20.0));
    let lost = Event::Focus(false);
    let by_event = [
        press(on_first),
        lost.clone(),
        press(on_second),
        lost.clone(),
    ];
    let by_call = [press(on_first), lost, press(on_second)];
    for (events, call) in [(&by_event[..], false), (&by_call[..], true)] {
        let mut rig = Rig::new();
        rig.frame(&[], draw);
        if call {
            rig.ui.capture_lost();
        }
        let [seen_first, seen_second] = rig.frame(events, draw);
        assert!(seen_first.pressed && seen_first.cancelled && !seen_first.active);
        assert!(seen_second.pressed && seen_second.cancelled && !seen_second.active);
        assert!(!rig.ui.needs_frame());
    }
}

#[test]
fn a_second_press_of_the_held_button_cancels_the_first_exactly_once_and_starts_the_new_one() {
    let (first, second) = (WidgetId::new("first"), WidgetId::new("second"));
    let (on_first, on_second) = (at(20.0, 20.0), at(70.0, 20.0));
    for button in [Button::Primary, Button::Secondary, Button::Middle] {
        let draw = |ui: &mut Ui| {
            [
                ui.interact_button(first, Rect::new(0.0, 0.0, 40.0, 40.0), button),
                ui.interact_button(second, Rect::new(50.0, 0.0, 40.0, 40.0), button),
            ]
        };
        let mut rig = Rig::new();
        rig.frame(&[], draw);
        let events = [pressed(button, on_first), pressed(button, on_second)];
        let [stale, fresh] = rig.frame(&events, draw);
        assert!(
            stale.pressed && stale.cancelled && !stale.active,
            "{button:?}"
        );
        assert_eq!(stale.drag, Point::default(), "{button:?}");
        assert!(
            fresh.pressed && fresh.active && !fresh.cancelled,
            "{button:?}"
        );

        let mut rig = Rig::new();
        rig.frame(&[], draw);
        let [held, _] = rig.frame(&[pressed(button, on_first)], draw);
        assert!(held.pressed && held.active && !held.cancelled, "{button:?}");
        let [stale, fresh] = rig.frame(&[pressed(button, on_second)], draw);
        assert!(
            stale.cancelled && !stale.pressed && !stale.active,
            "{button:?}"
        );
        assert!(
            fresh.pressed && fresh.active && !fresh.cancelled,
            "{button:?}"
        );
        let [stale, fresh] = rig.frame(&[moved(80.0, 20.0)], draw);
        assert!(!stale.cancelled && !stale.active, "{button:?}");
        assert_eq!(stale.drag, Point::default(), "{button:?}");
        assert!(fresh.active && fresh.drag.x == 10.0, "{button:?}");
        let [stale, fresh] = rig.frame(&[released(button, at(80.0, 20.0))], draw);
        assert!(!stale.released && !stale.cancelled, "{button:?}");
        assert!(
            fresh.released && fresh.clicked && !fresh.active,
            "{button:?}"
        );
        assert!(!rig.ui.needs_frame(), "{button:?}");
    }
}

#[test]
fn a_press_on_a_widget_cancelled_earlier_in_the_frame_is_ignored_so_cancelled_never_means_active() {
    let sequences = [
        (
            "a loss, then a press",
            vec![Event::Focus(false), press(GRIP)],
        ),
        ("a second press", vec![press(GRIP)]),
    ];
    for (name, events) in sequences {
        let mut rig = Rig::new();
        rig.frame(&[], steady);
        rig.frame(&[press(GRIP)], steady);
        let seen = rig.frame(&events, steady);
        assert!(seen.drag_cancelled && !seen.active, "{name}");
        assert!(
            !seen.drag_started && !seen.drag_ended && !seen.clicked,
            "{name}"
        );
        assert_eq!(seen.changed, None, "{name}");
        assert!(!rig.ui.needs_frame(), "{name}");
        assert_eq!(
            rig.frame(&[release(GRIP)], steady),
            only_hovered(),
            "{name}"
        );
        let again = rig.frame(&[press(GRIP)], steady);
        assert!(
            again.drag_started && again.active && !again.drag_cancelled,
            "{name}"
        );
    }
}

#[test]
fn the_ignored_press_is_the_one_of_the_cancelled_widget_and_button_only() {
    let id = WidgetId::new("clip");
    let draw = |ui: &mut Ui| {
        [
            ui.interact(id, CLIP),
            ui.interact_button(id, CLIP, Button::Secondary),
        ]
    };
    let inside = at(50.0, 20.0);
    let mut rig = Rig::new();
    rig.frame(&[], draw);
    rig.frame(&[press(inside)], draw);
    let events = [Event::Focus(false), pressed(Button::Secondary, inside)];
    let [primary, secondary] = rig.frame(&events, draw);
    assert!(primary.cancelled && !primary.active);
    assert!(secondary.pressed && secondary.active && !secondary.cancelled);
}

#[test]
fn a_loss_overwrites_the_earlier_flags_of_the_same_frame_on_the_widget_it_cancels() {
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    rig.frame(&[press(GRIP)], steady);
    let events = [release(GRIP), press(GRIP), Event::Focus(false)];
    let seen = rig.frame(&events, steady);
    assert!(seen.drag_started && seen.drag_cancelled);
    assert!(!seen.drag_ended && !seen.clicked && !seen.active);
    assert_eq!(seen.changed, None);
    assert!(!rig.ui.needs_frame());
}

#[test]
fn a_cancelled_press_changes_no_value_not_even_through_the_wheel() {
    let turn = scroll(GRIP, 0.0, 3.0);
    let lost = Event::Focus(false);
    let before_the_loss = [press(GRIP), turn.clone(), lost.clone()];
    let after_the_loss = [press(GRIP), lost, turn.clone()];
    for events in [before_the_loss, after_the_loss] {
        let mut rig = Rig::new();
        rig.frame(&[], steady);
        let seen = rig.frame(&events, steady);
        assert!(seen.drag_started && seen.drag_cancelled && !seen.active);
        assert_eq!(seen.changed, None, "{events:?}");
    }
    let mut rig = Rig::new();
    rig.frame(&[], steady);
    rig.ui.capture_lost();
    let seen = rig.frame(&[press(GRIP), turn], steady);
    assert!(seen.drag_cancelled);
    assert_eq!(seen.changed, None);
}

#[test]
fn a_loss_drops_the_wheel_of_the_lost_widget_but_not_of_another_one() {
    let mut rig = Rig::new();
    let draw = |ui: &mut Ui| (steady(ui), knob(ui));
    rig.frame(&[], draw);
    let events = [
        press(GRIP),
        Event::Focus(false),
        scroll(KNOB.center(), 0.0, 3.0),
    ];
    let (lost, other) = rig.frame(&events, draw);
    assert!(lost.drag_cancelled && lost.changed.is_none());
    assert!(other.changed.is_some_and(|value| value > 0.5 + WHEEL_STEP));
}

#[test]
fn secondary_and_middle_gestures_are_seen_only_through_their_own_button() {
    let mut rig = Rig::new();
    let id = WidgetId::new("clip");
    let draw = |ui: &mut Ui| {
        [
            ui.interact(id, CLIP),
            ui.interact_button(id, CLIP, Button::Secondary),
            ui.interact_button(id, CLIP, Button::Middle),
        ]
    };
    let inside = at(50.0, 20.0);
    rig.frame(&[], draw);
    let events = [
        pressed(Button::Secondary, inside),
        released(Button::Secondary, inside),
    ];
    let [primary, secondary, middle] = rig.frame(&events, draw);
    assert!(secondary.pressed && secondary.released && secondary.clicked);
    assert!(!primary.pressed && !primary.clicked && !middle.pressed && !middle.clicked);
    assert!(primary.hovered && secondary.hovered && middle.hovered);
    let events = [pressed(Button::Middle, inside), moved(80.0, 20.0)];
    let [primary, _, middle] = rig.frame(&events, draw);
    assert!(middle.active && middle.drag.x == 30.0);
    assert!(!primary.active && primary.drag == Point::default());
    let [.., middle] = rig.frame(&[released(Button::Middle, at(80.0, 20.0))], draw);
    assert!(middle.released && middle.clicked && !middle.active);
}

#[test]
fn a_lost_secondary_or_middle_press_is_cancelled_through_its_own_button() {
    let id = WidgetId::new("clip");
    let draw = |ui: &mut Ui| {
        [
            ui.interact(id, CLIP),
            ui.interact_button(id, CLIP, Button::Secondary),
            ui.interact_button(id, CLIP, Button::Middle),
        ]
    };
    let inside = at(50.0, 20.0);
    for (slot, button) in [(1, Button::Secondary), (2, Button::Middle)] {
        let mut rig = Rig::new();
        rig.frame(&[], draw);
        let seen = rig.frame(&[pressed(button, inside), Event::Focus(false)], draw);
        for (index, interaction) in seen.iter().enumerate() {
            let own = index == slot;
            assert_eq!(interaction.pressed, own, "{button:?} pressed, slot {index}");
            assert_eq!(
                interaction.cancelled, own,
                "{button:?} cancelled, slot {index}"
            );
            assert!(!interaction.active && !interaction.released && !interaction.clicked);
        }
        assert!(!rig.ui.needs_frame());
        let late = rig.frame(&[released(button, inside)], draw);
        assert!(late.iter().all(|seen| !seen.released && !seen.cancelled));
    }
}

#[test]
fn another_button_can_neither_steal_nor_end_a_press() {
    let inside = at(50.0, 20.0);
    let id = WidgetId::new("clip");
    let mut rig = Rig::new();
    let draw = |ui: &mut Ui| {
        [
            ui.interact(id, CLIP),
            ui.interact_button(id, CLIP, Button::Secondary),
        ]
    };
    rig.frame(&[], draw);
    let events = [press(inside), pressed(Button::Secondary, inside)];
    let [primary, secondary] = rig.frame(&events, draw);
    assert!(primary.pressed && primary.active);
    assert!(!secondary.pressed && !secondary.active);
    let [primary, secondary] = rig.frame(&[released(Button::Secondary, inside)], draw);
    assert!(rig.ui.is_dragging());
    assert!(primary.active && !primary.released && !primary.clicked);
    assert!(!secondary.pressed && !secondary.released && !secondary.clicked);
    let [primary, secondary] = rig.frame(&[release(inside)], draw);
    assert!(primary.clicked && primary.released && !primary.active);
    assert!(!secondary.pressed && !secondary.released && !secondary.clicked);
    assert!(!rig.ui.is_dragging());
}

#[test]
fn a_primary_button_event_equals_its_shorthand() {
    let inside = at(50.0, 20.0);
    let outside = at(150.0, 90.0);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let id = WidgetId::new("clip");
    let run = |events: &[Event]| {
        let mut rig = Rig::new();
        let draw = |ui: &mut Ui| {
            [
                ui.interact(id, CLIP),
                ui.interact_button(id, CLIP, Button::Secondary),
            ]
        };
        rig.frame(&[], draw);
        rig.frame(events, draw)
    };
    let gestures = [
        (Modifiers::default(), inside, true),
        (shift, inside, true),
        (Modifiers::default(), outside, false),
    ];
    for (modifiers, up_at, clicked) in gestures {
        let downs = [
            Event::PointerPressed {
                at: inside,
                modifiers,
            },
            Event::ButtonPressed {
                button: Button::Primary,
                at: inside,
                modifiers,
            },
        ];
        let ups = [
            Event::PointerReleased { at: up_at },
            Event::ButtonReleased {
                button: Button::Primary,
                at: up_at,
            },
        ];
        let shorthand = run(&[downs[0].clone(), ups[0].clone()]);
        assert!(shorthand[0].clicked == clicked && shorthand[0].modifiers == modifiers);
        for (down, up) in downs
            .iter()
            .flat_map(|down| ups.iter().map(move |up| (down, up)))
        {
            let seen = run(&[down.clone(), up.clone()]);
            assert_eq!(seen, shorthand, "{down:?} then {up:?}");
        }
    }
}

#[test]
fn a_double_click_needs_the_same_button_twice() {
    let id = WidgetId::new("cutoff");
    let center = KNOB.center();
    let mut rig = Rig::new();
    let draw = |ui: &mut Ui| {
        let primary = ui.interact(id, KNOB);
        let secondary = ui.interact_button(id, KNOB, Button::Secondary);
        let knob = KnobSpec {
            label: "Cutoff",
            value: 0.8,
            default: 0.25,
            bipolar: false,
            routes: &[],
            effective_value: None,
            telemetry_slot: None,
            automation: AutoState::None,
            display: "1.2 kHz",
            color: Color::rgb(0x8E, 0x9B, 0x88),
            hint: None,
        };
        let response = ui.knob(id, KNOB, &knob);
        (
            primary,
            secondary,
            Response {
                changed: response.value,
                ..response.base
            },
        )
    };
    rig.frame(&[], draw);
    let right_click = [
        pressed(Button::Secondary, center),
        released(Button::Secondary, center),
    ];
    let (_, secondary, _) = rig.frame(&right_click, draw);
    assert!(secondary.clicked && !secondary.double_clicked);
    let (primary, _, response) = rig.frame(&[press(center)], draw);
    assert!(primary.pressed && !primary.double_clicked);
    assert_eq!(response.changed, None);
    rig.frame(&[release(center)], draw);
    let (_, secondary, _) = rig.frame(&[pressed(Button::Secondary, center)], draw);
    assert!(secondary.pressed && !secondary.double_clicked);
    rig.frame(&[released(Button::Secondary, center)], draw);
    let (_, secondary, _) = rig.frame(&[pressed(Button::Secondary, center)], draw);
    assert!(secondary.pressed && secondary.double_clicked);
}

#[test]
fn a_press_after_a_press_on_another_target_or_on_nothing_is_not_a_double_click() {
    let (left, right) = (WidgetId::new("left"), WidgetId::new("right"));
    let draw = |ui: &mut Ui| {
        [
            ui.interact(left, Rect::new(0.0, 0.0, 50.0, 40.0)),
            ui.interact(right, Rect::new(50.0, 0.0, 50.0, 40.0)),
        ]
    };
    let mut rig = Rig::new();
    rig.frame(&[], draw);
    rig.frame(&[press(at(49.0, 20.0)), release(at(49.0, 20.0))], draw);
    let [_, next] = rig.frame(&[press(at(51.0, 20.0))], draw);
    assert!(next.pressed && !next.double_clicked);
    let mut rig = Rig::new();
    rig.frame(&[], draw);
    rig.frame(&[press(at(101.0, 20.0)), release(at(101.0, 20.0))], draw);
    let [_, edge] = rig.frame(&[press(at(99.0, 20.0))], draw);
    assert!(edge.pressed && !edge.double_clicked);
}

#[test]
fn a_cancelled_press_seeds_no_double_click_and_a_loss_that_cancels_nothing_keeps_one() {
    let center = KNOB.center();
    let resettable = |ui: &mut Ui| {
        (
            ui.interact(WidgetId::new("cutoff"), KNOB),
            knob_with(ui, 0.8, 0.25),
        )
    };
    for by_event in [true, false] {
        let mut rig = Rig::new();
        rig.frame(&[], resettable);
        rig.frame(&[press(center)], resettable);
        if by_event {
            rig.frame(&[Event::Focus(false)], resettable);
        } else {
            rig.ui.capture_lost();
            rig.frame(&[], resettable);
        }
        let (second, response) = rig.frame(&[press(center)], resettable);
        assert!(second.pressed && !second.cancelled, "{by_event}");
        assert!(!second.double_clicked, "{by_event}");
        assert_eq!(response.changed, None, "{by_event}");
    }
    let mut rig = Rig::new();
    rig.frame(&[], resettable);
    rig.frame(&[press(center), release(center)], resettable);
    rig.frame(&[Event::Focus(false)], resettable);
    let (second, response) = rig.frame(&[press(center)], resettable);
    assert!(second.double_clicked);
    assert_eq!(response.changed, Some(0.25));
}

#[test]
fn built_in_widgets_ignore_the_secondary_and_middle_buttons() {
    let mut rig = Rig::new();
    let play = Rect::new(10.0, 10.0, 80.0, 28.0);
    let draw = |ui: &mut Ui| (ui.button(WidgetId::new("play"), play, "Play"), knob(ui));
    rig.frame(&[], draw);
    let events = [
        pressed(Button::Secondary, play.center()),
        released(Button::Secondary, play.center()),
    ];
    assert_eq!(rig.frame(&events, draw).0, only_hovered());
    let center = KNOB.center();
    let events = [
        pressed(Button::Middle, center),
        moved(center.x, center.y - 50.0),
    ];
    assert_eq!(rig.frame(&events, draw).1, only_hovered());
}

#[test]
fn one_wheel_event_carries_both_axes_and_the_horizontal_one_changes_no_knob() {
    let mut rig = Rig::new();
    let center = KNOB.center();
    rig.frame(&[], knob);
    let events = [scroll(center, 2.0, -1.0), scroll(center, 0.5, 0.0)];
    let seen = rig.frame(&events, |ui| ui.interact(WidgetId::new("cutoff"), KNOB));
    assert_eq!((seen.wheel_x, seen.wheel), (2.5, -1.0));
    assert_eq!(rig.frame(&[scroll(center, 3.0, 0.0)], knob).changed, None);
    assert!(rig
        .frame(&[scroll(center, 0.0, 3.0)], knob)
        .changed
        .is_some());
}

#[test]
fn text_ime_file_and_focus_events_leave_a_press_alone_and_keys_refresh_the_modifiers() {
    let mut rig = Rig::new();
    let id = WidgetId::new("clip");
    let inside = at(50.0, 20.0);
    rig.frame(&[], |ui| ui.interact(id, CLIP));
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let events = [
        press(inside),
        Event::Key {
            key: Key::Other(7),
            pressed: true,
            repeat: false,
            modifiers: shift,
        },
        Event::Text("a".to_owned()),
        Event::Ime(ImeEvent::Preedit {
            text: "ni".to_owned(),
            cursor: Some((0, 2)),
        }),
        Event::Ime(ImeEvent::Commit("你".to_owned())),
        Event::Focus(true),
        Event::FilesHovered(vec![PathBuf::from("a.wav"), PathBuf::from("b.wav")]),
        Event::FilesDropped(vec![PathBuf::from("a.wav"), PathBuf::from("b.wav")]),
        Event::FilesCancelled,
        release(inside),
    ];
    let seen = rig.frame(&events, |ui| ui.interact(id, CLIP));
    assert!(seen.pressed && seen.clicked && !seen.cancelled);
    assert!(seen.modifiers.shift);
}

#[test]
fn the_primary_modifier_is_control_off_macos_and_meta_on_it() {
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    assert!(control.primary_for(false) && !control.primary_for(true));
    assert!(meta.primary_for(true) && !meta.primary_for(false));
    assert!(!Modifiers::default().primary_for(true) && !Modifiers::default().primary_for(false));
    assert_eq!(control.primary(), !cfg!(target_os = "macos"));
    assert_eq!(meta.primary(), cfg!(target_os = "macos"));
}

const REGIONS: [Rect; 2] = [
    Rect::new(0.0, 0.0, 50.0, 40.0),
    Rect::new(50.0, 0.0, 50.0, 40.0),
];
const SPOTS: [Point; 5] = [
    Point::new(20.0, 20.0),
    Point::new(70.0, 20.0),
    Point::new(49.0, 20.0),
    Point::new(51.0, 20.0),
    Point::new(150.0, 100.0),
];
const BUTTONS: [Button; 3] = [Button::Primary, Button::Secondary, Button::Middle];

fn every_button(ui: &mut Ui) -> [Interaction; 6] {
    let mut seen = [Interaction::default(); 6];
    for (index, rect) in REGIONS.into_iter().enumerate() {
        let id = WidgetId::new("region").child(index as u64);
        for (slot, button) in BUTTONS.into_iter().enumerate() {
            seen[3 * index + slot] = ui.interact_button(id, rect, button);
        }
    }
    seen
}

fn random_event(random: &mut SplitMix64) -> Event {
    let spot = SPOTS[random.below(SPOTS.len())];
    let button = BUTTONS[random.below(BUTTONS.len())];
    match random.below(10) {
        0 => Event::PointerMoved(spot),
        1..=3 => pressed(button, spot),
        4..=6 => released(button, spot),
        7 => scroll(spot, 0.0, 1.0),
        8 => Event::Focus(false),
        _ => Event::PointerLeft,
    }
}

fn random_events(random: &mut SplitMix64, most: usize) -> Vec<Event> {
    let count = random.below(most + 1);
    (0..count).map(|_| random_event(random)).collect()
}

fn violation(was: &Interaction, now: &Interaction) -> Option<&'static str> {
    let effect = now.active
        || now.released
        || now.clicked
        || now.double_clicked
        || now.drag != Point::default()
        || now.wheel != 0.0
        || now.wheel_x != 0.0;
    let closed = now.released || now.cancelled;
    let began = was.active || now.pressed;
    if now.cancelled && effect {
        Some("a cancelled press that is active or changes a value")
    } else if began && !now.active && !closed {
        Some("a press that is neither active nor closed")
    } else if now.active && !was.active && !now.pressed {
        Some("active without a press")
    } else if now.active && now.released && !now.pressed {
        Some("released but still active")
    } else if closed && !began {
        Some("closed without a press")
    } else {
        None
    }
}

struct Watched {
    rig: Rig,
    last: [Interaction; 6],
}

impl Watched {
    fn new() -> Self {
        Self {
            rig: Rig::new(),
            last: [Interaction::default(); 6],
        }
    }

    fn frame(&mut self, events: &[Event]) -> [Interaction; 6] {
        let seen = self.rig.frame(events, every_button);
        for (was, now) in self.last.iter().zip(&seen) {
            assert_eq!(
                violation(was, now),
                None,
                "{events:?}: {was:?} then {now:?}"
            );
        }
        self.last = seen;
        seen
    }

    fn holds_a_press(&self) -> bool {
        self.last.iter().any(|seen| seen.active)
    }
}

#[test]
fn random_sequences_close_every_press_and_a_loss_call_equals_a_loss_event() {
    let mut random = SplitMix64(0x1055);
    for case in 0..3000 {
        let (mut by_call, mut by_event) = (Watched::new(), Watched::new());
        for _ in 0..random.below(4) {
            let events = random_events(&mut random, 4);
            assert_eq!(
                by_call.frame(&events),
                by_event.frame(&events),
                "case {case}"
            );
        }
        let queued = random_events(&mut random, 5);
        let with_loss: Vec<Event> = queued
            .iter()
            .cloned()
            .chain([Event::Focus(false)])
            .collect();
        let holding = by_call.holds_a_press();
        by_call.rig.ui.capture_lost();
        assert!(by_call.rig.ui.needs_frame(), "case {case}");
        assert_eq!(by_call.rig.ui.is_dragging(), holding, "case {case}");
        let lost = by_call.frame(&queued);
        assert_eq!(lost, by_event.frame(&with_loss), "case {case}: {queued:?}");
        assert!(
            lost.iter().all(|seen| !seen.active),
            "case {case}: {queued:?}"
        );
        assert!(!by_call.rig.ui.needs_frame() && !by_call.rig.ui.is_dragging());
        assert!(!by_event.rig.ui.needs_frame() && !by_event.rig.ui.is_dragging());
        let later = random_events(&mut random, 4);
        assert_eq!(by_call.frame(&later), by_event.frame(&later), "case {case}");
    }
}

#[test]
fn the_last_cursor_request_of_a_frame_wins_and_every_frame_starts_over() {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(10, 10, 0.0, &[]);
    assert_eq!(ui.cursor(), CursorIcon::Default);
    ui.request_cursor(CursorIcon::Text);
    ui.request_cursor(CursorIcon::ResizeHorizontal);
    ui.end_frame();
    assert_eq!(ui.cursor(), CursorIcon::ResizeHorizontal);
    ui.begin_frame(10, 10, 0.1, &[]);
    assert_eq!(ui.cursor(), CursorIcon::Default);
}
