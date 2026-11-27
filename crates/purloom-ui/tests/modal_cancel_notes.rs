mod chrome_rig;
mod modal_cancel_rig;

use chrome_rig::{at, Rig};
use modal_cancel_rig::{beyond, down, frame, moved, up};
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{MARQUEE_FILL, TRACK_INSTRUMENTS};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    notes_layout, ClipEdge, ControlPhase, DragPhase, NoteAction, NoteLook, NotesState, NotesTool,
    NotesToolSet, NotesTools, NotesView, KEY_COUNT, KEY_ROW,
};
use purloom_ui::{thumb_span, Event};

const NOTES_AREA: Rect = Rect::new(0.0, 0.0, 900.0, 360.0);

fn note(id: u64, start: i64, end: i64, key: u8, velocity: u8) -> NoteLook {
    NoteLook {
        id,
        start,
        end,
        key,
        velocity,
        selected: false,
        ghost: false,
    }
}

struct Notes {
    rig: Rig,
    state: NotesState,
    notes: Vec<NoteLook>,
    viewport: Viewport,
    tool: NotesTool,
}

impl Notes {
    fn new(tool: NotesTool, notes: Vec<NoteLook>) -> Self {
        let mut editor = Self {
            rig: Rig::sized((900, 360)),
            state: NotesState::default(),
            notes,
            viewport: Viewport {
                left: 0.0,
                scale: 0.1,
            },
            tool,
        };
        editor.state.scroll.offset = 56.0 * KEY_ROW;
        editor.frame(&[], false);
        editor
    }

    fn frame(&mut self, events: &[Event], open: bool) -> (Vec<NoteAction>, Scene) {
        let Self {
            rig,
            state,
            notes,
            viewport,
            tool,
        } = self;
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = NotesView {
            notes,
            clip: (0, 3_840),
            viewport: *viewport,
            content_ticks: 20_000.0,
            meters: &meters,
            grid_step: 240,
            playhead: None,
            color: TRACK_INSTRUMENTS,
            hint: None,
            tools: NotesTools {
                tool: *tool,
                snap_enabled: true,
                default_length: None,
                shown: NotesToolSet::ALL,
            },
            tool_keys: &[],
        };
        let (output, scene) = frame(rig, events, open, |ui| {
            ui.notes_editor(NOTES_AREA, &view, state)
        });
        for action in &output.actions {
            if let NoteAction::ScrollTimeline { left_ticks } = action {
                viewport.left = *left_ticks;
            }
        }
        (output.actions, scene)
    }

    fn at_tick_key(&self, tick: f64, key: u8) -> Point {
        let grid = notes_layout(NOTES_AREA).grid;
        let x = grid.x + ((tick - self.viewport.left) * self.viewport.scale) as f32;
        let y = grid.y + f32::from(127 - key) * KEY_ROW - self.state.scroll.offset + KEY_ROW / 2.0;
        at(x, y)
    }

    fn stem(&self) -> Point {
        at(
            self.at_tick_key(480.0, 60).x + 3.0,
            notes_layout(NOTES_AREA).lane.y + 6.0,
        )
    }

    fn hold(&mut self, from: Point, to: Point) -> (Vec<NoteAction>, Scene) {
        self.frame(&[moved(from)], false);
        let mut held = self.frame(&[down(from)], false).0;
        let middle = at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        held.extend(self.frame(&[moved(middle)], false).0);
        let (last, scene) = self.frame(&[moved(to)], false);
        held.extend(last);
        assert!(self.rig.ui.is_dragging());
        (held, scene)
    }

    fn click(&mut self, point: Point) -> Vec<NoteAction> {
        self.frame(&[moved(point)], false);
        let mut all = self.frame(&[down(point)], false).0;
        all.extend(self.frame(&[up(point)], false).0);
        all.extend(self.frame(&[], false).0);
        all
    }

    fn cancelled_by_dialog(&mut self, from: Point, to: Point) -> Run {
        let (held, held_scene) = self.hold(from, to);
        self.frame(&[], true);
        assert!(self.rig.ui.is_dragging() && self.rig.ui.needs_frame());
        let far = beyond(to);
        let (cancelled, cancelled_scene) = self.frame(&[moved(far), up(far)], true);
        assert!(!self.rig.ui.is_dragging() && !self.rig.ui.needs_frame());
        let mut later = self.frame(&[moved(to), up(to)], true).0;
        later.extend(self.frame(&[], true).0);
        Run {
            held,
            held_scene,
            cancelled,
            cancelled_scene,
            later,
        }
    }

    fn shut(&mut self) {
        self.frame(&[], false);
        self.frame(&[], false);
    }
}

struct Run {
    held: Vec<NoteAction>,
    held_scene: Scene,
    cancelled: Vec<NoteAction>,
    cancelled_scene: Scene,
    later: Vec<NoteAction>,
}

fn marquee_drawn(scene: &Scene) -> bool {
    scene
        .commands()
        .iter()
        .any(|command| matches!(command, Command::Rect { color, .. } if *color == MARQUEE_FILL))
}

#[derive(Clone, Copy, Debug)]
enum Gesture {
    Move,
    Resize,
    Marquee,
    Draw,
    Erase,
    Velocity,
}

fn cancels(gesture: Gesture, actions: &[NoteAction]) -> bool {
    matches!(
        (gesture, actions),
        (
            Gesture::Move,
            [NoteAction::Move {
                note: 7,
                phase: DragPhase::Cancel,
                ..
            }]
        ) | (
            Gesture::Resize,
            [NoteAction::Resize {
                note: 7,
                edge: ClipEdge::End,
                phase: DragPhase::Cancel,
                ..
            }]
        ) | (Gesture::Marquee, [])
            | (
                Gesture::Draw,
                [NoteAction::Draw {
                    phase: ControlPhase::Cancel,
                    placement: None,
                }]
            )
            | (
                Gesture::Erase,
                [NoteAction::Erase {
                    phase: ControlPhase::Cancel,
                    note: None,
                }]
            )
            | (
                Gesture::Velocity,
                [NoteAction::Velocity {
                    note: 7,
                    phase: ControlPhase::Cancel,
                    ..
                }]
            )
    )
}

fn no_notes() -> Vec<NoteLook> {
    Vec::new()
}

fn short_note() -> Vec<NoteLook> {
    vec![note(7, 480, 1_440, 60, 100)]
}

fn long_note() -> Vec<NoteLook> {
    vec![note(7, 480, 1_920, 60, 100)]
}

fn low_note() -> Vec<NoteLook> {
    vec![note(7, 1_200, 1_440, 62, 100)]
}

fn over_the_body(notes: &Notes) -> (Point, Point) {
    (notes.at_tick_key(960.0, 60), notes.at_tick_key(1_440.0, 63))
}

fn over_the_edge(notes: &Notes) -> (Point, Point) {
    (
        notes.at_tick_key(1_918.0, 60),
        notes.at_tick_key(2_400.0, 60),
    )
}

fn over_empty_cells(notes: &Notes) -> (Point, Point) {
    (
        notes.at_tick_key(2_000.0, 70),
        notes.at_tick_key(2_800.0, 66),
    )
}

fn over_free_row(notes: &Notes) -> (Point, Point) {
    (notes.at_tick_key(360.0, 62), notes.at_tick_key(800.0, 62))
}

fn across_the_note(notes: &Notes) -> (Point, Point) {
    (
        notes.at_tick_key(1_100.0, 62),
        notes.at_tick_key(1_300.0, 62),
    )
}

fn down_the_stem(notes: &Notes) -> (Point, Point) {
    let stem = notes.stem();
    (stem, at(stem.x, stem.y + 10.0))
}

fn assert_cancelled_by_the_dialog(
    name: &str,
    tool: NotesTool,
    notes: Vec<NoteLook>,
    path: fn(&Notes) -> (Point, Point),
    gesture: Gesture,
) {
    let mut editor = Notes::new(tool, notes);
    let (from, to) = path(&editor);
    let run = editor.cancelled_by_dialog(from, to);
    let began = match gesture {
        Gesture::Marquee => marquee_drawn(&run.held_scene),
        _ => !run.held.is_empty(),
    };
    assert!(began, "{name}: {:?}", run.held);
    assert!(
        cancels(gesture, &run.cancelled),
        "{name}: {:?}",
        run.cancelled
    );
    assert!(!marquee_drawn(&run.cancelled_scene), "{name}");
    assert!(run.later.is_empty(), "{name}: {:?}", run.later);
}

macro_rules! gesture_tests {
    ($($name:ident: $tool:ident, $notes:ident, $path:ident, $gesture:ident;)*) => {
        $(
            #[test]
            fn $name() {
                assert_cancelled_by_the_dialog(
                    stringify!($name),
                    NotesTool::$tool,
                    $notes(),
                    $path,
                    Gesture::$gesture,
                );
            }
        )*
    };
}

gesture_tests! {
    a_dialog_cancels_select_moving_a_note: Select, short_note, over_the_body, Move;
    a_dialog_cancels_draw_moving_a_note: Draw, short_note, over_the_body, Move;
    a_dialog_cancels_select_resizing_a_note: Select, long_note, over_the_edge, Resize;
    a_dialog_cancels_draw_resizing_a_note: Draw, long_note, over_the_edge, Resize;
    a_dialog_cancels_a_select_marquee: Select, short_note, over_empty_cells, Marquee;
    a_dialog_cancels_draw_drawing_a_note: Draw, no_notes, over_free_row, Draw;
    a_dialog_cancels_erase_across_a_note: Erase, low_note, across_the_note, Erase;
    a_dialog_cancels_a_velocity_drag_in_select: Select, short_note, down_the_stem, Velocity;
    a_dialog_cancels_a_velocity_drag_in_draw: Draw, short_note, down_the_stem, Velocity;
    a_dialog_cancels_a_velocity_drag_in_erase: Erase, short_note, down_the_stem, Velocity;
}

fn assert_a_press_that_never_began_is_not_a_click(tool: NotesTool) {
    let mut editor = Notes::new(tool, low_note());
    for point in [
        editor.at_tick_key(1_300.0, 62),
        editor.at_tick_key(3_000.0, 70),
        editor.stem(),
    ] {
        editor.frame(&[moved(point)], false);
        editor.frame(&[down(point)], false);
        editor.frame(&[], true);
        let released = editor.frame(&[up(point)], true).0;
        let later = editor.frame(&[], true).0;
        assert!(
            released.is_empty() && later.is_empty(),
            "{tool:?} {released:?} {later:?}"
        );
        assert!(!editor.rig.ui.is_dragging());
        editor.shut();
    }
}

fn assert_the_first_click_after_the_dialog_acts(tool: NotesTool) {
    let mut editor = Notes::new(tool, low_note());
    let from = editor.at_tick_key(360.0, 66);
    let to = editor.at_tick_key(800.0, 66);
    editor.cancelled_by_dialog(from, to);
    editor.shut();
    let on_note = editor.at_tick_key(1_300.0, 62);
    let on_empty = editor.at_tick_key(2_500.0, 70);
    let clicked = match tool {
        NotesTool::Draw => editor.click(on_empty),
        _ => editor.click(on_note),
    };
    let normal = matches!(
        (tool, clicked.as_slice()),
        (NotesTool::Select, [NoteAction::Tap { note: Some(7), .. }])
            | (
                NotesTool::Draw,
                [NoteAction::Draw {
                    phase: ControlPhase::Instant,
                    placement: Some(_),
                }]
            )
            | (
                NotesTool::Erase,
                [NoteAction::Erase {
                    phase: ControlPhase::Instant,
                    note: Some(7),
                }]
            )
    );
    assert!(normal, "{tool:?}: {clicked:?}");
}

macro_rules! tool_tests {
    ($($name:ident: $check:ident, $tool:ident;)*) => {
        $(
            #[test]
            fn $name() {
                $check(NotesTool::$tool);
            }
        )*
    };
}

tool_tests! {
    a_press_that_never_began_in_select_is_not_a_click_under_a_dialog: assert_a_press_that_never_began_is_not_a_click, Select;
    a_press_that_never_began_in_draw_is_not_a_click_under_a_dialog: assert_a_press_that_never_began_is_not_a_click, Draw;
    a_press_that_never_began_in_erase_is_not_a_click_under_a_dialog: assert_a_press_that_never_began_is_not_a_click, Erase;
    the_first_click_after_the_dialog_acts_in_select: assert_the_first_click_after_the_dialog_acts, Select;
    the_first_click_after_the_dialog_acts_in_draw: assert_the_first_click_after_the_dialog_acts, Draw;
    the_first_click_after_the_dialog_acts_in_erase: assert_the_first_click_after_the_dialog_acts, Erase;
}

#[test]
fn a_release_in_the_frame_the_dialog_opens_still_commits_the_draw_stroke() {
    let mut editor = Notes::new(NotesTool::Draw, no_notes());
    let (from, to) = over_free_row(&editor);
    editor.hold(from, to);
    let ended = editor.frame(&[up(to)], true).0;
    assert!(
        matches!(
            ended.as_slice(),
            [NoteAction::Draw {
                phase: ControlPhase::End,
                placement: Some(_),
            }]
        ),
        "{ended:?}"
    );
    assert!(!editor.rig.ui.is_dragging() && !editor.rig.ui.needs_frame());
}

#[test]
fn a_dialog_puts_the_vertical_piano_roll_scrollbar_back_where_its_drag_began() {
    let mut editor = Notes::new(NotesTool::Select, no_notes());
    let layout = notes_layout(NOTES_AREA);
    let start = editor.state.scroll.offset;
    let rows = KEY_COUNT as f32 * KEY_ROW;
    let (along, length) = thumb_span(rows, layout.grid.height, start, layout.vbar.height);
    let grab = at(layout.vbar.center().x, layout.vbar.y + along + length / 2.0);
    let to = at(grab.x, grab.y + 40.0);
    editor.frame(&[moved(grab)], false);
    editor.frame(&[down(grab)], false);
    editor.frame(&[moved(to)], false);
    assert!(editor.state.scroll.offset > start);
    editor.frame(&[], true);
    let far = at(to.x, to.y + 40.0);
    editor.frame(&[moved(far), up(far)], true);
    assert_eq!(editor.state.scroll.offset, start);
    assert!(!editor.rig.ui.is_dragging());
}

#[test]
fn a_dialog_puts_the_horizontal_piano_roll_scrollbar_back_where_its_drag_began() {
    let mut editor = Notes::new(NotesTool::Select, no_notes());
    let layout = notes_layout(NOTES_AREA);
    let start = editor.viewport.left;
    let content = (20_000.0 * editor.viewport.scale) as f32;
    let (along, length) = thumb_span(content, layout.grid.width, 0.0, layout.hbar.width);
    let grab = at(layout.hbar.x + along + length / 2.0, layout.hbar.center().y);
    let to = at(grab.x + 40.0, grab.y);
    editor.frame(&[moved(grab)], false);
    editor.frame(&[down(grab)], false);
    editor.frame(&[moved(to)], false);
    assert!(editor.viewport.left > start);
    editor.frame(&[], true);
    let far = at(to.x + 40.0, to.y);
    editor.frame(&[moved(far), up(far)], true);
    assert_eq!(editor.viewport.left, start);
    assert!(!editor.rig.ui.is_dragging());
}
