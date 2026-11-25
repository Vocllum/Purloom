mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_SELECTION, RAISED_BOTTOM, SURFACE_ACTIVE, SURFACE_PANEL, TEXT_12, TRACK_INSTRUMENTS,
};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    automation_layout, automation_point, AutomationAction, AutomationLayout, AutomationState,
    AutomationView, LaneLook, PointView, TargetView,
};
use purloom_ui::{Event, Modifiers};

const HEIGHT: f32 = 240.0;
const VIEWPORT: Viewport = Viewport {
    left: 0.0,
    scale: 0.05,
};

fn point(tick: i64, hold: bool, selected: bool) -> PointView {
    PointView {
        tick,
        unit: 0.5,
        hold,
        selected,
        text: String::new(),
    }
}

fn three(selected: usize, hold: bool) -> Vec<PointView> {
    (0..3)
        .map(|index| {
            let tick = 960 * (index as i64 + 1);
            point(tick, hold && index == selected, index == selected)
        })
        .collect()
}

fn toggle(point: usize, origin: i64) -> Vec<AutomationAction> {
    vec![AutomationAction::ToggleHold { point, origin }]
}

struct Data {
    points: Vec<PointView>,
    lane: bool,
    targets: Vec<TargetView>,
    meters: Vec<MeterEntry>,
    area: Rect,
}

impl Data {
    fn view(&self) -> AutomationView<'_> {
        AutomationView {
            targets: &self.targets,
            lane: self.lane.then_some(LaneLook {
                points: &self.points,
                base_unit: 0.5,
                base_text: "Cutoff",
                top: "1.0",
                bottom: "0.0",
            }),
            viewport: VIEWPORT,
            content_ticks: 20_000.0,
            meters: &self.meters,
            grid_step: 240,
            playhead: None,
            color: TRACK_INSTRUMENTS,
        }
    }
}

struct Look {
    fill: Option<Color>,
    bar: bool,
}

struct Editor {
    rig: Rig,
    state: AutomationState,
    data: Data,
}

impl Editor {
    fn new(width: f32, points: Vec<PointView>) -> Self {
        let mut editor = Self {
            rig: Rig::sized((width as u32, HEIGHT as u32)),
            state: AutomationState::default(),
            data: Data {
                points,
                lane: true,
                targets: vec![
                    TargetView {
                        name: "Cutoff".to_owned(),
                        automated: true,
                        selected: true,
                    },
                    TargetView {
                        name: "Pan".to_owned(),
                        automated: false,
                        selected: false,
                    },
                ],
                meters: vec![MeterEntry {
                    start: 0,
                    beats_per_bar: 4,
                    beat_ticks: 960,
                }],
                area: Rect::new(0.0, 0.0, width, HEIGHT),
            },
        };
        editor.frame(&[]);
        editor.frame(&[]);
        editor
    }

    fn layout(&self) -> AutomationLayout {
        automation_layout(self.data.area)
    }

    fn frame(&mut self, events: &[Event]) -> (Vec<AutomationAction>, Scene) {
        let Self { rig, state, data } = self;
        let view = data.view();
        rig.frame(events, |ui| ui.automation_editor(data.area, &view, state))
    }

    fn click(&mut self, at: Point) -> Vec<AutomationAction> {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        let press = [
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ];
        self.frame(&press).0
    }

    fn look(&mut self) -> Look {
        let hold = self.layout().hold;
        self.frame(&[Event::PointerMoved(at(1.0, HEIGHT - 1.0))]);
        for _ in 0..30 {
            self.frame(&[]);
        }
        let (_, scene) = self.frame(&[]);
        let inside = |rect: &Rect| {
            rect.width <= hold.width + 1.0
                && rect.height <= hold.height + 1.0
                && rect.contains(hold.center())
        };
        let fill = scene.commands().iter().find_map(|command| match command {
            Command::Rect { rect, color, .. } if inside(rect) => Some(*color),
            _ => None,
        });
        let bar = scene.commands().iter().any(|command| {
            matches!(command, Command::Rect { rect, color, .. }
                if *color == ACCENT_SELECTION && hold.contains(rect.center()) && rect.width < 4.0)
        });
        Look { fill, bar }
    }
}

#[test]
fn hold_never_overlaps_clear_lane_and_keeps_room_for_its_label_at_every_dock_width() {
    let mut rig = Rig::new();
    let label = rig.ui.text().layout("Hold", TEXT_12.medium(), None).width();
    let mut shown = 0;
    for width in 0..=1_600 {
        let area = Rect::new(0.0, 0.0, width as f32, HEIGHT);
        let l = automation_layout(area);
        assert_eq!(l.clear.width, 92.0_f32.min(l.ruler.width), "{width}");
        assert_eq!(l.clear.right(), l.ruler.right(), "{width}");
        assert!(l.hold.x >= l.ruler.x, "{width}");
        assert!(l.hold.right() <= l.clear.x.max(l.ruler.x), "{width}");
        assert_eq!(l.hold.intersect(l.clear).width, 0.0, "{width}");
        assert_eq!((l.hold.y, l.hold.height), (l.clear.y, l.clear.height));
        assert!(l.hold.bottom() <= l.canvas.y, "{width}: {l:?}");
        assert_eq!(l.hold.width > 0.0, l.ruler.width >= 148.0, "{width}");
        if l.hold.width > 0.0 {
            shown += 1;
            assert!(l.hold.right() + 4.0 <= l.clear.x, "{width}: {l:?}");
            assert!(label + 24.0 <= l.hold.width, "{width}: {label}");
        }
    }
    assert!(shown > 1_000);
    let wide = automation_layout(Rect::new(0.0, 0.0, 1_280.0, HEIGHT));
    assert_eq!(wide.hold.width, 64.0);
}

#[test]
fn clear_lane_keeps_the_width_its_label_needs() {
    let mut rig = Rig::new();
    let text = rig.ui.text();
    let label = text.layout("Clear lane", TEXT_12.medium(), None).width();
    let wide = automation_layout(Rect::new(0.0, 0.0, 1_280.0, HEIGHT));
    assert!(
        label + 20.0 <= wide.clear.width,
        "{label}: {:?}",
        wide.clear
    );
}

#[test]
fn in_a_narrow_dock_each_button_answers_only_inside_its_own_rectangle() {
    for width in [240.0, 300.0, 460.0] {
        let mut editor = Editor::new(width, three(1, false));
        let l = editor.layout();
        assert!(l.hold.width > 0.0, "{width}");
        let row = l.hold.center().y;
        assert_eq!(editor.click(l.hold.center()), toggle(1, 1_920), "{width}");
        let left = at(l.hold.x + 1.0, row);
        assert_eq!(editor.click(left), toggle(1, 1_920), "{width}");
        let right = at(l.hold.right() - 1.0, row);
        assert_eq!(editor.click(right), toggle(1, 1_920), "{width}");
        let clear = vec![AutomationAction::Clear];
        assert_eq!(editor.click(l.clear.center()), clear, "{width}");
        assert_eq!(editor.click(at(l.clear.x + 1.0, row)), clear, "{width}");
        let gap = at((l.hold.right() + l.clear.x) / 2.0, row);
        assert_eq!(editor.click(gap), Vec::new(), "{width}");
    }
}

#[test]
fn a_dock_too_narrow_for_both_labels_drops_hold_and_keeps_clear_lane() {
    let mut editor = Editor::new(180.0, three(1, false));
    let l = editor.layout();
    assert_eq!(l.hold.width, 0.0);
    let clear = vec![AutomationAction::Clear];
    assert_eq!(editor.click(l.clear.center()), clear);
}

#[test]
fn the_button_is_grey_and_silent_without_a_lane_a_selection_a_segment_or_a_second_point() {
    let cases: [(&str, Vec<PointView>, bool); 5] = [
        ("no lane", three(1, false), false),
        ("nothing selected", vec![point(960, false, false); 3], true),
        ("the last point", three(2, false), true),
        ("one point only", vec![point(960, false, true)], true),
        ("no points", Vec::new(), true),
    ];
    for (name, points, lane) in cases {
        let mut editor = Editor::new(460.0, points);
        editor.data.lane = lane;
        let hold = editor.layout().hold;
        let look = editor.look();
        assert_eq!(look.fill, Some(SURFACE_PANEL), "{name}");
        assert!(!look.bar, "{name}");
        assert_eq!(editor.click(hold.center()), Vec::new(), "{name}");
    }
}

#[test]
fn the_button_is_lit_for_a_step_and_plain_for_a_ramp() {
    let mut ramp = Editor::new(460.0, three(1, false));
    let hold = ramp.layout().hold;
    let look = ramp.look();
    assert_eq!(look.fill, Some(RAISED_BOTTOM));
    assert!(!look.bar);
    assert_eq!(ramp.click(hold.center()), toggle(1, 1_920));

    let mut step = Editor::new(460.0, three(1, true));
    let look = step.look();
    assert_eq!(look.fill, Some(SURFACE_ACTIVE));
    assert!(
        look.bar,
        "a stepped point shows the accent bar of an active toggle"
    );
    assert_eq!(step.click(hold.center()), toggle(1, 1_920));
}

#[test]
fn the_button_is_grey_while_a_point_is_being_dragged_and_back_after_the_release() {
    let mut editor = Editor::new(460.0, three(1, false));
    let canvas = editor.layout().canvas;
    let from = automation_point(canvas, VIEWPORT, 1_920, 0.5);
    let modifiers = Modifiers::default();
    editor.frame(&[Event::PointerMoved(from)]);
    editor.frame(&[Event::PointerPressed {
        at: from,
        modifiers,
    }]);
    editor.frame(&[Event::PointerMoved(at(from.x + 15.0, from.y - 15.0))]);
    let to = at(from.x + 30.0, from.y - 30.0);
    editor.frame(&[Event::PointerMoved(to)]);
    assert!(editor.state.holding());
    let look = editor.look();
    assert_eq!(look.fill, Some(SURFACE_PANEL));
    assert!(!look.bar);

    editor.frame(&[Event::PointerReleased { at: to }]);
    editor.frame(&[]);
    assert!(!editor.state.holding());
    assert_eq!(editor.look().fill, Some(RAISED_BOTTOM));
}

#[test]
fn two_clicks_in_one_frame_give_both_actions_in_the_order_of_the_widgets() {
    let mut editor = Editor::new(460.0, three(1, false));
    let hold = editor.layout().hold.center();
    let row = at(60.0, 13.0 + 26.0);
    let modifiers = Modifiers::default();
    let (actions, _) = editor.frame(&[
        Event::PointerPressed { at: row, modifiers },
        Event::PointerReleased { at: row },
        Event::PointerPressed {
            at: hold,
            modifiers,
        },
        Event::PointerReleased { at: hold },
    ]);
    assert_eq!(
        actions,
        vec![
            AutomationAction::Target(1),
            AutomationAction::ToggleHold {
                point: 1,
                origin: 1_920
            }
        ]
    );
}
