use purloom_gfx::{Point, Rect};
use purloom_ui::{Event, Icon, Modifiers, TextField, TextSystem, Ui, WidgetId};

const FIELD: WidgetId = WidgetId::new("field");
const KEEPING: WidgetId = WidgetId::new("keeping");
const PLAIN: WidgetId = WidgetId::new("plain");
const FIELD_AT: Rect = Rect::new(0.0, 0.0, 100.0, 24.0);
const KEEPING_AT: Rect = Rect::new(120.0, 0.0, 24.0, 24.0);
const PLAIN_AT: Rect = Rect::new(160.0, 0.0, 24.0, 24.0);

struct Rig {
    ui: Ui,
    field: TextField,
    now: f64,
    keeping: bool,
    clicks: [u32; 2],
}

impl Rig {
    fn new() -> Self {
        let mut rig = Self {
            ui: Ui::new(TextSystem::bundled()),
            field: TextField::default(),
            now: 0.0,
            keeping: true,
            clicks: [0; 2],
        };
        rig.frame(&[]);
        rig
    }

    fn frame(&mut self, events: &[Event]) {
        self.now += 1.0;
        self.ui.begin_frame(200, 60, self.now, events);
        self.ui.text_field(FIELD, FIELD_AT, &mut self.field);
        if self.keeping
            && self
                .ui
                .icon_toggle_keeping_focus(KEEPING, KEEPING_AT, Icon::Play, false)
                .clicked
        {
            self.clicks[0] += 1;
        }
        if self.ui.icon_button(PLAIN, PLAIN_AT, Icon::Play).clicked {
            self.clicks[1] += 1;
        }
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
}

#[test]
fn pressing_a_focus_keeping_button_leaves_the_focused_field_alone_and_still_clicks() {
    let mut rig = Rig::new();
    rig.click(FIELD_AT.center());
    assert!(rig.ui.has_focus(FIELD));

    rig.click(KEEPING_AT.center());
    assert_eq!(rig.clicks, [1, 0]);
    assert!(rig.ui.has_focus(FIELD));
    assert!(rig.ui.wants_keyboard());
    rig.frame(&[Event::Text("x".to_owned())]);
    assert_eq!(rig.field.edit.text(), "x");
}

#[test]
fn an_ordinary_button_still_takes_the_focus_away() {
    let mut rig = Rig::new();
    rig.click(FIELD_AT.center());
    assert!(rig.ui.has_focus(FIELD));

    rig.click(PLAIN_AT.center());
    assert_eq!(rig.clicks, [0, 1]);
    assert_eq!(rig.ui.focused(), None);
    assert!(!rig.ui.wants_keyboard());
}

#[test]
fn a_focus_keeping_button_does_not_take_the_focus_either() {
    let mut rig = Rig::new();
    rig.click(KEEPING_AT.center());
    assert_eq!(rig.clicks, [1, 0]);
    assert_eq!(rig.ui.focused(), None);
}

#[test]
fn only_the_button_it_registered_in_the_last_frame_keeps_the_focus() {
    let mut rig = Rig::new();
    assert!(rig.ui.keeps_focus_at(KEEPING_AT.center()));
    assert!(!rig.ui.keeps_focus_at(FIELD_AT.center()));
    assert!(!rig.ui.keeps_focus_at(PLAIN_AT.center()));
    assert!(!rig.ui.keeps_focus_at(Point::new(190.0, 50.0)));

    rig.keeping = false;
    rig.frame(&[]);
    assert!(!rig.ui.keeps_focus_at(KEEPING_AT.center()));
    rig.click(FIELD_AT.center());
    rig.click(KEEPING_AT.center());
    assert_eq!(rig.clicks, [0, 0]);
    assert_eq!(rig.ui.focused(), None);
}
