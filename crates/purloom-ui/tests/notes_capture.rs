mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    notes_layout, NoteAction, NotesState, NotesTool, NotesToolSet, NotesTools, NotesView,
    KEY_COUNT, KEY_ROW,
};
use purloom_ui::{thumb_span, Button, Event, Modifiers, WidgetId};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 360.0);
const OVER: WidgetId = WidgetId::new("test.over-the-grid");
const SCALE: f64 = 0.1;
const CONTENT_TICKS: f64 = 20_000.0;
const SCROLLED_ROWS: f32 = 400.0;
const SCROLLED_TICKS: f64 = 5_000.0;
const BUTTONS: [Button; 3] = [Button::Primary, Button::Secondary, Button::Middle];

struct Editor {
    rig: Rig,
    state: NotesState,
    left: f64,
}

impl Editor {
    fn new() -> Self {
        let mut editor = Self {
            rig: Rig::sized((900, 360)),
            state: NotesState::default(),
            left: 0.0,
        };
        editor.frame(&[]);
        editor
    }

    fn over(&self) -> Rect {
        let grid = notes_layout(AREA).grid;
        Rect::new(grid.x + 20.0, grid.y + 20.0, 60.0, 24.0)
    }

    fn frame(&mut self, events: &[Event]) -> Vec<NoteAction> {
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = NotesView {
            notes: &[],
            clip: (0, 3_840),
            viewport: Viewport {
                left: self.left,
                scale: SCALE,
            },
            content_ticks: CONTENT_TICKS,
            meters: &meters,
            grid_step: 240,
            playhead: None,
            color: purloom_ui::theme::TRACK_INSTRUMENTS,
            hint: None,
            tools: NotesTools {
                tool: NotesTool::Select,
                snap_enabled: true,
                default_length: None,
                shown: NotesToolSet::ALL,
            },
            tool_keys: &[],
        };
        let over = self.over();
        let state = &mut self.state;
        let (output, _) = self.rig.frame(events, |ui| {
            let output = ui.notes_editor(AREA, &view, state);
            ui.begin_overlay();
            ui.interact(OVER, over);
            ui.end_overlay();
            output
        });
        output.actions
    }

    fn holds(&self) -> bool {
        self.rig.ui.notes_grid_or_lane_has_capture()
    }

    fn dock_holds(&self) -> bool {
        self.rig.ui.notes_dock_has_capture()
    }

    fn scrolled(&mut self) {
        self.state.scroll.offset = SCROLLED_ROWS;
        self.left = SCROLLED_TICKS;
        self.frame(&[]);
    }
}

fn down(button: Button, point: Point) -> Event {
    Event::ButtonPressed {
        button,
        at: point,
        modifiers: Modifiers::default(),
    }
}

fn up(button: Button, point: Point) -> Event {
    Event::ButtonReleased { button, at: point }
}

fn vertical_thumb() -> Point {
    let layout = notes_layout(AREA);
    let rows = KEY_COUNT as f32 * KEY_ROW;
    let (start, length) = thumb_span(rows, layout.grid.height, 0.0, layout.vbar.height);
    at(layout.vbar.center().x, layout.vbar.y + start + length / 2.0)
}

fn horizontal_thumb() -> Point {
    let layout = notes_layout(AREA);
    let content = (CONTENT_TICKS * SCALE) as f32;
    let (start, length) = thumb_span(content, layout.grid.width, 0.0, layout.hbar.width);
    at(layout.hbar.x + start + length / 2.0, layout.hbar.center().y)
}

fn scrolls(actions: &[NoteAction]) -> bool {
    actions
        .iter()
        .any(|action| matches!(action, NoteAction::ScrollTimeline { .. }))
}

#[test]
fn the_grid_and_the_lane_hold_the_capture_of_any_button_until_it_ends() {
    let mut editor = Editor::new();
    let layout = notes_layout(AREA);
    assert!(!editor.holds());
    for surface in [layout.grid, layout.lane] {
        let point = at(surface.x + 200.0, surface.y + 20.0);
        for button in [Button::Primary, Button::Secondary, Button::Middle] {
            editor.frame(&[down(button, point)]);
            assert!(editor.rig.ui.is_dragging() && editor.holds());
            editor.frame(&[up(button, point)]);
            assert!(!editor.rig.ui.is_dragging() && !editor.holds());
        }
    }
}

#[test]
fn a_capture_over_the_grid_that_belongs_to_another_widget_is_not_the_notes() {
    let mut editor = Editor::new();
    let layout = notes_layout(AREA);
    for point in [editor.over().center(), layout.vbar.center()] {
        editor.frame(&[down(Button::Primary, point)]);
        assert!(editor.rig.ui.is_dragging());
        assert!(!editor.holds());
        editor.frame(&[up(Button::Primary, point)]);
        assert!(!editor.rig.ui.is_dragging());
    }
}

#[test]
fn the_thumb_of_the_vertical_scrollbar_holds_a_capture_that_is_not_the_notes() {
    let mut editor = Editor::new();
    let grab = vertical_thumb();
    editor.frame(&[down(Button::Primary, grab)]);
    assert!(editor.rig.ui.is_dragging() && !editor.holds());
    assert_eq!(editor.state.scroll.offset, 0.0);
    let to = at(grab.x, grab.y + 40.0);
    editor.frame(&[Event::PointerMoved(to)]);
    assert!(editor.state.scroll.offset > 0.0);
    assert!(editor.rig.ui.is_dragging() && !editor.holds());
    editor.frame(&[up(Button::Primary, to)]);
    assert!(!editor.rig.ui.is_dragging());
}

#[test]
fn the_thumb_of_the_horizontal_scrollbar_holds_a_capture_that_is_not_the_notes() {
    let mut editor = Editor::new();
    let grab = horizontal_thumb();
    let pressed = editor.frame(&[down(Button::Primary, grab)]);
    assert!(editor.rig.ui.is_dragging() && !editor.holds());
    assert!(!scrolls(&pressed));
    let to = at(grab.x + 40.0, grab.y);
    let moved = editor.frame(&[Event::PointerMoved(to)]);
    assert!(scrolls(&moved));
    assert!(editor.rig.ui.is_dragging() && !editor.holds());
    editor.frame(&[up(Button::Primary, to)]);
    assert!(!editor.rig.ui.is_dragging());
}

#[test]
fn a_press_that_hits_no_region_holds_nothing_and_a_cancel_takes_effect_with_the_next_frame() {
    let mut editor = Editor::new();
    let layout = notes_layout(AREA);
    let blank = layout.ruler.center();
    editor.frame(&[down(Button::Primary, blank)]);
    assert!(!editor.rig.ui.is_dragging() && !editor.holds());
    editor.frame(&[up(Button::Primary, blank)]);

    let on_grid = at(layout.grid.x + 200.0, layout.grid.y + 100.0);
    editor.frame(&[down(Button::Primary, on_grid)]);
    assert!(editor.holds());
    editor.rig.ui.cancel_capture();
    assert!(editor.holds());
    editor.frame(&[]);
    assert!(!editor.holds() && !editor.rig.ui.is_dragging());
}

fn vertical_parts(offset: f32) -> [Point; 3] {
    let layout = notes_layout(AREA);
    let rows = KEY_COUNT as f32 * KEY_ROW;
    let (start, length) = thumb_span(rows, layout.grid.height, offset, layout.vbar.height);
    let end = start + length;
    let (x, top) = (layout.vbar.center().x, layout.vbar.y);
    [
        at(x, top + start / 2.0),
        at(x, top + start + length / 2.0),
        at(x, top + end + (layout.vbar.height - end) / 2.0),
    ]
}

fn horizontal_parts(ticks: f64) -> [Point; 3] {
    let layout = notes_layout(AREA);
    let content = (CONTENT_TICKS * SCALE) as f32;
    let offset = (ticks * SCALE) as f32;
    let (start, length) = thumb_span(content, layout.grid.width, offset, layout.hbar.width);
    let end = start + length;
    let (left, y) = (layout.hbar.x, layout.hbar.center().y);
    [
        at(left + start / 2.0, y),
        at(left + start + length / 2.0, y),
        at(left + end + (layout.hbar.width - end) / 2.0, y),
    ]
}

fn scrollbar_parts() -> Vec<(&'static str, Point)> {
    let names = ["before the thumb", "the thumb", "after the thumb"];
    let vertical = vertical_parts(SCROLLED_ROWS).into_iter().zip(names);
    let horizontal = horizontal_parts(SCROLLED_TICKS).into_iter().zip(names);
    vertical
        .map(|(point, name)| (name, point))
        .chain(horizontal.map(|(point, name)| (name, point)))
        .collect()
}

#[test]
fn the_grid_and_the_lane_are_also_the_capture_of_the_dock() {
    let mut editor = Editor::new();
    let layout = notes_layout(AREA);
    assert!(!editor.dock_holds());
    for surface in [layout.grid, layout.lane] {
        let point = at(surface.x + 200.0, surface.y + 20.0);
        for button in BUTTONS {
            editor.frame(&[down(button, point)]);
            assert!(editor.dock_holds() && editor.holds(), "{button:?}");
            editor.frame(&[up(button, point)]);
            assert!(!editor.dock_holds() && !editor.holds(), "{button:?}");
        }
    }
}

#[test]
fn the_thumb_and_both_page_zones_of_each_scrollbar_hold_the_dock_capture_of_any_button() {
    let mut editor = Editor::new();
    for (name, point) in scrollbar_parts() {
        for button in BUTTONS {
            editor.scrolled();
            assert!(!editor.dock_holds(), "{name} {point:?}");
            editor.frame(&[down(button, point)]);
            assert!(editor.rig.ui.is_dragging(), "{name} {point:?} {button:?}");
            assert!(editor.dock_holds(), "{name} {point:?} {button:?}");
            assert!(!editor.holds(), "{name} {point:?} {button:?}");
            editor.frame(&[up(button, point)]);
            assert!(!editor.rig.ui.is_dragging(), "{name} {point:?} {button:?}");
            assert!(!editor.dock_holds(), "{name} {point:?} {button:?}");
        }
    }
}

#[test]
fn a_capture_of_a_widget_over_the_grid_or_of_no_region_is_not_the_dock_capture() {
    let mut editor = Editor::new();
    let layout = notes_layout(AREA);
    for button in BUTTONS {
        let over = editor.over().center();
        editor.frame(&[down(button, over)]);
        assert!(editor.rig.ui.is_dragging());
        assert!(!editor.dock_holds() && !editor.holds(), "{button:?}");
        editor.frame(&[up(button, over)]);

        let blank = layout.ruler.center();
        editor.frame(&[down(button, blank)]);
        assert!(!editor.rig.ui.is_dragging());
        assert!(!editor.dock_holds() && !editor.holds(), "{button:?}");
        editor.frame(&[up(button, blank)]);
    }
}

#[test]
fn a_cancelled_dock_capture_ends_with_the_next_frame_whichever_control_holds_it() {
    let mut editor = Editor::new();
    let layout = notes_layout(AREA);
    let pads = [
        ("the grid", at(layout.grid.x + 200.0, layout.grid.y + 100.0)),
        ("the lane", at(layout.lane.x + 200.0, layout.lane.y + 20.0)),
    ];
    for (name, point) in pads.into_iter().chain(scrollbar_parts()) {
        editor.scrolled();
        editor.frame(&[down(Button::Primary, point)]);
        assert!(editor.dock_holds(), "{name}");
        editor.rig.ui.cancel_capture();
        assert!(editor.dock_holds(), "{name}");
        editor.frame(&[]);
        assert!(
            !editor.dock_holds() && !editor.holds() && !editor.rig.ui.is_dragging(),
            "{name}"
        );
    }
}

#[test]
fn a_dock_capture_outlives_the_editor_that_stopped_being_drawn_until_it_is_cancelled() {
    let mut editor = Editor::new();
    editor.scrolled();
    let [_, thumb, _] = vertical_parts(SCROLLED_ROWS);
    editor.frame(&[down(Button::Primary, thumb)]);
    assert!(editor.dock_holds());
    for _ in 0..3 {
        editor.rig.frame(&[], |_| {});
        assert!(editor.dock_holds() && editor.rig.ui.is_dragging());
    }
    editor.rig.ui.cancel_capture();
    editor.rig.frame(&[], |_| {});
    assert!(!editor.dock_holds() && !editor.rig.ui.is_dragging());
}
