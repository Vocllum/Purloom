use purloom_gfx::{Color, Point, Rect};
use purloom_ui::{Event, Modifiers, Slider, TextField, TextSystem, Ui, WidgetId};

const FIELD: WidgetId = WidgetId::new("field");
const KEEPING: WidgetId = WidgetId::new("keeping");
const PLAIN: WidgetId = WidgetId::new("plain");
const FIELD_AT: Rect = Rect::new(0.0, 0.0, 100.0, 24.0);
const KEEPING_AT: Rect = Rect::new(120.0, 0.0, 110.0, 24.0);
const PLAIN_AT: Rect = Rect::new(250.0, 0.0, 110.0, 24.0);
const COLOR: Color = Color::rgb(0x8E, 0x9B, 0x88);

struct Rig {
    ui: Ui,
    field: TextField,
    now: f64,
    keeping: bool,
    values: [f32; 2],
}

impl Rig {
    fn new() -> Self {
        let mut rig = Self {
            ui: Ui::new(TextSystem::bundled()),
            field: TextField::default(),
            now: 0.0,
            keeping: true,
            values: [0.5; 2],
        };
        rig.frame(&[]);
        rig
    }

    fn frame(&mut self, events: &[Event]) {
        self.now += 1.0;
        self.ui.begin_frame(400, 60, self.now, events);
        self.ui.text_field(FIELD, FIELD_AT, &mut self.field);
        let slider = |value: f32| Slider {
            value,
            default: 0.5,
            bipolar: false,
            color: COLOR,
        };
        if self.keeping {
            let reply = self
                .ui
                .slider_keeping_focus(KEEPING, KEEPING_AT, &slider(self.values[0]));
            self.values[0] = reply.changed.unwrap_or(self.values[0]);
        }
        let reply = self.ui.slider(PLAIN, PLAIN_AT, &slider(self.values[1]));
        self.values[1] = reply.changed.unwrap_or(self.values[1]);
        self.ui.end_frame();
    }

    fn click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        self.frame(&[
            Event::PointerPressed {
                at,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    fn press(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        self.frame(&[Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        }]);
    }

    fn release(&mut self, at: Point) {
        self.frame(&[Event::PointerReleased { at }]);
        self.frame(&[]);
    }

    fn wheel(&mut self, at: Point, lines: f32) {
        self.frame(&[Event::Wheel {
            at,
            dx: 0.0,
            dy: lines,
            modifiers: Modifiers::default(),
        }]);
    }
}

#[test]
fn pressing_dragging_and_wheeling_a_focus_keeping_slider_leaves_the_focused_field_alone() {
    let mut rig = Rig::new();
    rig.click(FIELD_AT.center());
    assert!(rig.ui.has_focus(FIELD));
    rig.frame(&[Event::Text("ab".to_owned())]);
    let caret = rig.field.edit.cursor();

    let start = KEEPING_AT.center();
    let end = Point::new(start.x + 25.0, start.y);
    rig.press(start);
    assert!(rig.ui.has_focus(FIELD));
    assert!(rig.ui.wants_keyboard());
    rig.frame(&[Event::PointerMoved(end)]);
    assert!(rig.ui.has_focus(FIELD));
    assert!((rig.values[0] - 0.75).abs() < 1.0e-3, "{}", rig.values[0]);
    rig.release(end);
    assert!(rig.ui.has_focus(FIELD));

    rig.wheel(start, 2.0);
    assert!((rig.values[0] - 0.77).abs() < 1.0e-3, "{}", rig.values[0]);
    assert!(rig.ui.has_focus(FIELD));
    assert_eq!(rig.field.edit.text(), "ab");
    assert_eq!(rig.field.edit.cursor(), caret);
    assert_eq!(rig.values[1], 0.5);

    rig.frame(&[Event::Text("c".to_owned())]);
    assert_eq!(rig.field.edit.text(), "abc");
}

#[test]
fn an_ordinary_slider_still_takes_the_focus_away() {
    let mut rig = Rig::new();
    rig.click(FIELD_AT.center());
    assert!(rig.ui.has_focus(FIELD));

    rig.press(PLAIN_AT.center());
    assert_eq!(rig.ui.focused(), None);
    assert!(!rig.ui.wants_keyboard());
    rig.release(PLAIN_AT.center());
    assert_eq!(rig.values, [0.5, 0.5]);
}

#[test]
fn a_focus_keeping_slider_does_not_take_the_focus_either() {
    let mut rig = Rig::new();
    let start = KEEPING_AT.center();
    rig.press(start);
    assert_eq!(rig.ui.focused(), None);
    rig.frame(&[Event::PointerMoved(Point::new(start.x - 10.0, start.y))]);
    assert!((rig.values[0] - 0.4).abs() < 1.0e-3, "{}", rig.values[0]);
    assert_eq!(rig.ui.focused(), None);
    rig.release(start);
}

#[test]
fn only_the_slider_it_registered_in_the_last_frame_keeps_the_focus() {
    let mut rig = Rig::new();
    let inside = [
        KEEPING_AT.center(),
        Point::new(KEEPING_AT.x, 12.0),
        Point::new(KEEPING_AT.right() - 0.5, 12.0),
    ];
    for at in inside {
        assert!(rig.ui.keeps_focus_at(at), "{at:?}");
    }
    let outside = [
        FIELD_AT.center(),
        PLAIN_AT.center(),
        Point::new(KEEPING_AT.right() + 5.0, 12.0),
        Point::new(KEEPING_AT.center().x, 40.0),
    ];
    for at in outside {
        assert!(!rig.ui.keeps_focus_at(at), "{at:?}");
    }

    rig.keeping = false;
    rig.frame(&[]);
    assert!(!rig.ui.keeps_focus_at(KEEPING_AT.center()));
    rig.click(FIELD_AT.center());
    assert!(rig.ui.has_focus(FIELD));
    rig.press(KEEPING_AT.center());
    assert_eq!(rig.ui.focused(), None);
    assert_eq!(rig.values[0], 0.5);
}
