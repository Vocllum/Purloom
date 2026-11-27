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

struct Editor {
    rig: Rig,
    state: NotesState,
}

impl Editor {
    fn new() -> Self {
        let mut editor = Self {
            rig: Rig::sized((900, 360)),
            state: NotesState::default(),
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
                left: 0.0,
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
