mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    key_name, notes_layout, ClipEdge, ControlPhase, DragPhase, NoteAction, NoteLook, NotesLayout,
    NotesState, NotesView, KEY_ROW,
};
use purloom_ui::{Event, Modifiers};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 360.0);
const SCALE: f64 = 0.1;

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

struct Editor {
    rig: Rig,
    state: NotesState,
    notes: Vec<NoteLook>,
    viewport: Viewport,
    clip: (i64, i64),
    meters: Vec<MeterEntry>,
}

impl Editor {
    fn new(notes: Vec<NoteLook>) -> Self {
        let mut editor = Self {
            rig: Rig::sized((900, 360)),
            state: NotesState::default(),
            notes,
            viewport: Viewport {
                left: 0.0,
                scale: SCALE,
            },
            clip: (0, 3_840),
            meters: vec![MeterEntry {
                start: 0,
                beats_per_bar: 4,
                beat_ticks: 960,
            }],
        };
        editor.state.scroll.offset = 56.0 * KEY_ROW;
        editor.draw(&[]);
        editor
    }

    fn layout(&self) -> NotesLayout {
        notes_layout(AREA)
    }

    fn draw(&mut self, events: &[Event]) -> Vec<NoteAction> {
        let Self {
            rig,
            state,
            notes,
            viewport,
            clip,
            meters,
        } = self;
        let view = NotesView {
            notes,
            clip: *clip,
            viewport: *viewport,
            content_ticks: 20_000.0,
            meters,
            grid_step: 240,
            playhead: Some(480),
            color: purloom_ui::theme::TRACK_INSTRUMENTS,
            hint: None,
        };
        let (output, _) = rig.frame(events, |ui| ui.notes_editor(AREA, &view, state));
        output.actions
    }

    fn at_tick_key(&self, tick: f64, key: u8) -> Point {
        let layout = self.layout();
        let x = layout.grid.x + (tick * SCALE) as f32;
        let y = layout.grid.y + f32::from(127 - key) * KEY_ROW - self.state.scroll.offset
            + KEY_ROW / 2.0;
        at(x, y)
    }

    fn press(&mut self, point: Point) -> Vec<NoteAction> {
        self.draw(&[Event::PointerMoved(point)]);
        let modifiers = Modifiers::default();
        self.draw(&[Event::PointerPressed {
            at: point,
            modifiers,
        }])
    }

    fn release(&mut self, point: Point) -> Vec<NoteAction> {
        self.draw(&[Event::PointerReleased { at: point }])
    }

    fn tap(&mut self, point: Point) -> Vec<NoteAction> {
        let mut all = self.press(point);
        all.extend(self.release(point));
        all.extend(self.draw(&[]));
        all
    }

    fn drag(&mut self, from: Point, to: Point) -> Vec<NoteAction> {
        let mut all = self.press(from);
        let mid = at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        all.extend(self.draw(&[Event::PointerMoved(mid)]));
        all.extend(self.draw(&[Event::PointerMoved(to)]));
        all.extend(self.release(to));
        all.extend(self.draw(&[]));
        all
    }
}

fn phases_of(actions: &[NoteAction]) -> Vec<DragPhase> {
    actions
        .iter()
        .filter_map(|action| match action {
            NoteAction::Move { phase, .. } | NoteAction::Resize { phase, .. } => Some(*phase),
            _ => None,
        })
        .collect()
}

#[test]
fn key_names_use_c3_for_middle_c() {
    assert_eq!(key_name(60), "C3");
    assert_eq!(key_name(0), "C-2");
    assert_eq!(key_name(61), "C#3");
    assert_eq!(key_name(127), "G8");
}

#[test]
fn the_layout_regions_are_clamped_at_any_size() {
    for width in [0.0_f32, 1.0, 50.0, 200.0, 900.0, 4000.0] {
        for height in [0.0_f32, 1.0, 40.0, 100.0, 360.0, 2000.0] {
            let area = Rect::new(0.0, 0.0, width, height);
            let layout = notes_layout(area);
            for rect in [
                layout.corner,
                layout.keys,
                layout.label,
                layout.ruler,
                layout.grid,
                layout.lane,
                layout.vbar,
                layout.hbar,
            ] {
                assert!(rect.width >= 0.0 && rect.height >= 0.0, "{rect:?}");
                assert!(rect.right() <= width + 0.01 && rect.bottom() <= height + 0.01);
            }
        }
    }
    for edge in [f32::NAN, f32::INFINITY, -4.0, 1.0e30] {
        let layout = notes_layout(Rect::new(edge, edge, edge, edge));
        assert!(layout.grid.width.is_finite() && layout.grid.height.is_finite());
    }
}

#[test]
fn a_tap_selects_a_note_and_a_tap_on_empty_grid_clears() {
    let mut editor = Editor::new(vec![note(7, 480, 960, 60, 100)]);
    let on_note = editor.at_tick_key(720.0, 60);
    let hit = editor.tap(on_note);
    assert!(
        matches!(hit.as_slice(), [NoteAction::Tap { note: Some(7), .. }]),
        "{hit:?}"
    );
    let empty = editor.at_tick_key(2_000.0, 64);
    let miss = editor.tap(empty);
    assert!(
        matches!(miss.as_slice(), [NoteAction::Tap { note: None, .. }]),
        "{miss:?}"
    );
}

#[test]
fn a_double_click_on_empty_grid_asks_for_a_note_at_that_tick_and_key() {
    let mut editor = Editor::new(vec![note(7, 480, 960, 60, 100)]);
    let target = editor.at_tick_key(1_500.0, 64);
    editor.draw(&[Event::PointerMoved(target)]);
    let modifiers = Modifiers::default();
    let tap = [
        Event::PointerPressed {
            at: target,
            modifiers,
        },
        Event::PointerReleased { at: target },
    ];
    let mut all = editor.draw(&tap);
    all.extend(editor.draw(&tap));
    let created: Vec<(f64, u8)> = all
        .iter()
        .filter_map(|action| match action {
            NoteAction::Create { tick, key } => Some((*tick, *key)),
            _ => None,
        })
        .collect();
    assert_eq!(created.len(), 1, "{all:?}");
    assert!((created[0].0 - 1_500.0).abs() < 10.0, "{created:?}");
    assert_eq!(created[0].1, 64);
}

#[test]
fn dragging_a_note_body_reports_begin_updates_end_with_ticks_and_keys() {
    let mut editor = Editor::new(vec![note(7, 480, 1_440, 60, 100)]);
    let from = editor.at_tick_key(960.0, 60);
    let to = editor.at_tick_key(1_440.0, 63);
    let actions = editor.drag(from, to);
    let phases = phases_of(&actions);
    assert_eq!(phases.first(), Some(&DragPhase::Begin), "{actions:?}");
    assert_eq!(phases.last(), Some(&DragPhase::End), "{actions:?}");
    let Some(NoteAction::Move {
        note,
        delta_ticks,
        delta_keys,
        ..
    }) = actions.last()
    else {
        panic!("a move came last: {actions:?}");
    };
    assert_eq!(*note, 7);
    assert!((delta_ticks - 480.0).abs() < 12.0, "{delta_ticks}");
    assert_eq!(*delta_keys, 3);
}

#[test]
fn dragging_the_edges_resizes_from_the_matching_side() {
    let mut editor = Editor::new(vec![note(7, 480, 1_920, 60, 100)]);
    let right = editor.at_tick_key(1_918.0, 60);
    let stretched = editor.at_tick_key(2_400.0, 60);
    let actions = editor.drag(right, stretched);
    assert!(
        actions.iter().any(|action| matches!(
            action,
            NoteAction::Resize {
                note: 7,
                edge: ClipEdge::End,
                phase: DragPhase::End,
                ..
            }
        )),
        "{actions:?}"
    );
    let left = editor.at_tick_key(482.0, 60);
    let pulled = editor.at_tick_key(240.0, 60);
    let actions = editor.drag(left, pulled);
    assert!(
        actions.iter().any(|action| matches!(
            action,
            NoteAction::Resize {
                note: 7,
                edge: ClipEdge::Start,
                ..
            }
        )),
        "{actions:?}"
    );
}

#[test]
fn dragging_on_empty_grid_reports_one_marquee_at_the_release() {
    let mut editor = Editor::new(vec![note(7, 480, 960, 60, 100)]);
    let from = editor.at_tick_key(240.0, 66);
    let to = editor.at_tick_key(1_200.0, 58);
    let actions = editor.drag(from, to);
    let marquees: Vec<&NoteAction> = actions
        .iter()
        .filter(|action| matches!(action, NoteAction::Marquee { .. }))
        .collect();
    assert_eq!(marquees.len(), 1, "{actions:?}");
    let NoteAction::Marquee {
        tick_from,
        tick_to,
        key_from,
        key_to,
        ..
    } = marquees[0]
    else {
        unreachable!();
    };
    assert!(*tick_from < *tick_to);
    assert_eq!((*key_from, *key_to), (58, 66));
}

#[test]
fn the_velocity_lane_edits_a_stem_by_tap_and_by_drag() {
    let mut editor = Editor::new(vec![
        note(7, 480, 960, 60, 40),
        note(8, 1_920, 2_400, 62, 90),
    ]);
    let layout = editor.layout();
    let x = layout.grid.x + (480.0 * SCALE) as f32 + 3.0;
    let low = at(x, layout.lane.bottom() - 6.0);
    let high = at(x, layout.lane.y + 6.0);
    let tapped = editor.tap(high);
    let Some(NoteAction::Velocity {
        note,
        velocity,
        phase: ControlPhase::Instant,
    }) = tapped.first().copied()
    else {
        panic!("an instant velocity: {tapped:?}");
    };
    assert_eq!(note, 7);
    assert!(velocity >= 120, "{velocity}");
    let dragged = editor.drag(high, low);
    let phases: Vec<ControlPhase> = dragged
        .iter()
        .filter_map(|action| match action {
            NoteAction::Velocity { phase, .. } => Some(*phase),
            _ => None,
        })
        .collect();
    assert_eq!(phases.first(), Some(&ControlPhase::Begin), "{dragged:?}");
    assert_eq!(phases.last(), Some(&ControlPhase::End), "{dragged:?}");
    let last = dragged
        .iter()
        .rev()
        .find_map(|action| match action {
            NoteAction::Velocity { velocity, .. } => Some(*velocity),
            _ => None,
        })
        .unwrap();
    assert!(last <= 10, "{last}");
}

#[test]
fn the_wheel_scrolls_the_keys_pans_with_shift_and_zooms_with_control_alt() {
    let mut editor = Editor::new(vec![note(7, 480, 960, 60, 100)]);
    let inside = editor.at_tick_key(1_000.0, 60);
    let before = editor.state.scroll.offset;
    let wheel = |dy: f32, modifiers: Modifiers| Event::Wheel {
        at: inside,
        dx: 0.0,
        dy,
        modifiers,
    };
    editor.draw(&[Event::PointerMoved(inside)]);
    editor.draw(&[wheel(1.0, Modifiers::default())]);
    assert!(editor.state.scroll.offset < before);
    let shifted = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let panned = editor.draw(&[wheel(-1.0, shifted)]);
    assert!(panned
        .iter()
        .any(|action| matches!(action, NoteAction::ScrollTimeline { .. })));
    let zooming = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    let zoomed = editor.draw(&[wheel(1.0, zooming)]);
    assert!(zoomed
        .iter()
        .any(|action| matches!(action, NoteAction::Zoom { factor, .. } if *factor > 1.0)));
}

#[test]
fn hostile_data_draws_without_panicking() {
    let mut notes = Vec::new();
    for index in 0..3_000_u64 {
        notes.push(note(
            index,
            i64::MIN / 2 + index as i64,
            i64::MAX / 2,
            (index % 255) as u8,
            (index % 200) as u8,
        ));
    }
    notes.push(note(9_000, 100, 50, 60, 0));
    let mut editor = Editor::new(notes);
    editor.viewport = Viewport {
        left: f64::NAN,
        scale: f64::INFINITY,
    };
    editor.clip = (i64::MAX, i64::MIN);
    for _ in 0..3 {
        editor.draw(&[]);
    }
    editor.viewport = Viewport {
        left: -5.0,
        scale: 0.0,
    };
    editor.draw(&[]);
    editor.state.scroll.offset = f32::NAN;
    editor.draw(&[]);
    editor.state.scroll.offset = 1.0e30;
    editor.draw(&[]);
}
