mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::timeline::{snap, MeterEntry, SnapSettings, Viewport};
use purloom_ui::views::{
    key_name, notes_layout, ClipEdge, ControlPhase, DragPhase, NoteAction, NoteLook, NotePlacement,
    NotesLayout, NotesState, NotesTool, NotesToolSet, NotesTools, NotesView, KEY_ROW,
};
use purloom_ui::{Button, Event, Modifiers};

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
    tools: NotesTools,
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
            tools: NotesTools {
                tool: NotesTool::Select,
                snap_enabled: true,
                default_length: None,
                shown: NotesToolSet::ALL,
            },
        };
        editor.state.scroll.offset = 56.0 * KEY_ROW;
        editor.draw(&[]);
        editor
    }

    fn layout(&self) -> NotesLayout {
        notes_layout(AREA)
    }

    fn draw(&mut self, events: &[Event]) -> Vec<NoteAction> {
        self.frame(events).0
    }

    fn frame(&mut self, events: &[Event]) -> (Vec<NoteAction>, Scene) {
        let Self {
            rig,
            state,
            notes,
            viewport,
            clip,
            meters,
            tools,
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
            tools: *tools,
            tool_keys: &[],
        };
        let (output, scene) = rig.frame(events, |ui| ui.notes_editor(AREA, &view, state));
        (output.actions, scene)
    }

    fn at_tick_key(&self, tick: f64, key: u8) -> Point {
        let layout = self.layout();
        let x = layout.grid.x + ((tick - self.viewport.left) * self.viewport.scale) as f32;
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

fn placement(start: i64, length: i64, key: u8, phase: ControlPhase) -> NoteAction {
    NoteAction::Draw {
        phase,
        placement: Some(NotePlacement {
            start,
            length,
            key,
            velocity: 100,
        }),
    }
}

fn ghost(scene: &Scene) -> Option<(Rect, purloom_gfx::Color)> {
    let mut clips: Vec<Rect> = Vec::new();
    for command in scene.commands() {
        match command {
            Command::PushClip(rect) => {
                clips.push(clips.last().map_or(*rect, |clip| clip.intersect(*rect)))
            }
            Command::PopClip => {
                clips.pop();
            }
            Command::Rect { rect, color, .. }
                if rect.height == KEY_ROW - 2.0 && color.a > 0.0 && color.a < 1.0 =>
            {
                let visible = clips.last().map_or(*rect, |clip| clip.intersect(*rect));
                if visible.width > 0.0 && visible.height > 0.0 {
                    return Some((visible, *color));
                }
            }
            _ => {}
        }
    }
    None
}

#[test]
fn draw_repeated_click_selects_the_note_created_at_the_effective_placement() {
    for (tick, snapped) in [(1_550, 1_440), (1_630, 1_680)] {
        for (snap_enabled, shift) in [(true, false), (false, true), (true, true)] {
            let mut editor = Editor::new(vec![note(7, 480, 960, 60, 80)]);
            editor.tools.tool = NotesTool::default();
            editor.tools.default_length = Some(360);
            editor.tools.snap_enabled = snap_enabled;
            let at = editor.at_tick_key(tick as f64, 64);
            let modifiers = Modifiers {
                shift,
                ..Modifiers::default()
            };
            let press = Event::PointerPressed { at, modifiers };
            let release = Event::PointerReleased { at };
            let start = if snap_enabled != shift { snapped } else { tick };
            assert!(editor.draw(std::slice::from_ref(&press)).is_empty());
            assert_eq!(
                editor.draw(std::slice::from_ref(&release)),
                [placement(start, 360, 64, ControlPhase::Instant)]
            );

            editor.notes.push(note(8, start, start + 360, 64, 100));
            assert_eq!(
                editor.draw(&[press, release]),
                [NoteAction::Tap {
                    note: Some(8),
                    modifiers,
                }],
                "tick {tick}, snap {snap_enabled}, Shift {shift}"
            );
        }
    }
}

#[test]
fn draw_click_after_selecting_an_old_note_or_ignoring_a_primary_tap_still_creates() {
    for ignored in [false, true] {
        let mut editor = Editor::new(vec![
            note(7, 1_600, 1_620, 64, 80),
            note(9, 1_680, 1_920, 64, 100),
        ]);
        editor.tools.tool = NotesTool::Draw;
        let empty = editor.at_tick_key(1_630.0, 64);
        let (at, modifiers) = if ignored {
            (empty, primary(false))
        } else {
            (editor.at_tick_key(1_610.0, 64), Modifiers::default())
        };
        let first = editor.draw(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        if ignored {
            assert!(first.is_empty());
        } else {
            assert_eq!(
                first,
                [NoteAction::Tap {
                    note: Some(7),
                    modifiers,
                }]
            );
        }

        let click = [
            Event::PointerPressed {
                at: empty,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: empty },
        ];
        assert_eq!(
            editor.draw(&click),
            [placement(1_680, 240, 64, ControlPhase::Instant)]
        );
        editor.notes.insert(0, note(8, 1_680, 1_920, 64, 100));
        assert_eq!(
            editor.draw(&click),
            [NoteAction::Tap {
                note: Some(8),
                modifiers: Modifiers::default(),
            }]
        );
    }
}

#[test]
fn draw_direct_hit_uses_the_current_projection_even_outside_double_click_distance() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    editor.tools.default_length = Some(360);
    let empty = editor.at_tick_key(1_630.0, 64);
    assert!(editor.press(empty).is_empty());
    assert_eq!(
        editor.release(empty),
        [placement(1_680, 360, 64, ControlPhase::Instant)]
    );

    editor.notes.push(note(8, 1_680, 2_040, 64, 100));
    let body = editor.at_tick_key(1_800.0, 64);
    assert_eq!(
        editor.draw(&[
            Event::PointerPressed {
                at: body,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: body },
        ]),
        [NoteAction::Tap {
            note: Some(8),
            modifiers: Modifiers::default(),
        }]
    );
}

#[test]
fn draw_repeat_selection_requires_a_nearby_press_in_time_and_the_same_grid_cell() {
    for (first, start, second, next_start, wait_frames) in [
        (1_630.0, 1_680, 1_630.0, 1_680, 26),
        (1_630.0, 1_680, 1_580.0, 1_680, 0),
        (1_550.0, 1_440, 1_570.0, 1_680, 0),
    ] {
        let mut editor = Editor::new(vec![]);
        editor.tools.tool = NotesTool::Draw;
        editor.tools.default_length = Some(30);
        let first = editor.at_tick_key(first, 64);
        assert_eq!(
            editor.tap(first),
            [placement(start, 30, 64, ControlPhase::Instant)]
        );
        editor.notes.push(note(8, start, start + 30, 64, 100));
        for _ in 0..wait_frames {
            editor.draw(&[]);
        }
        let second = editor.at_tick_key(second, 64);
        assert_eq!(
            editor.tap(second),
            [placement(next_start, 30, 64, ControlPhase::Instant)]
        );
    }
}

#[test]
fn draw_repeat_selection_resets_when_focus_is_lost_or_another_control_is_pressed() {
    for lose_focus in [true, false] {
        let mut editor = Editor::new(vec![]);
        editor.tools.tool = NotesTool::Draw;
        let point = editor.at_tick_key(1_630.0, 64);
        let request = [placement(1_680, 240, 64, ControlPhase::Instant)];
        assert_eq!(editor.tap(point), request);
        editor.notes.push(note(8, 1_680, 1_920, 64, 100));
        if lose_focus {
            assert!(editor.draw(&[Event::Focus(false)]).is_empty());
        } else {
            let lane = at(point.x, editor.layout().lane.y + 6.0);
            assert!(editor.tap(lane).is_empty());
        }
        assert_eq!(editor.tap(point), request);
    }
}

#[test]
fn draw_without_a_default_length_uses_one_grid_step() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    let point = editor.at_tick_key(2_030.0, 65);
    assert_eq!(
        editor.tap(point),
        [placement(1_920, 240, 65, ControlPhase::Instant)]
    );
}

#[test]
fn draw_repeated_click_requires_a_real_note_at_the_snapped_tick_and_pitch() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    let point = editor.at_tick_key(1_630.0, 64);
    let request = [placement(1_680, 240, 64, ControlPhase::Instant)];
    assert_eq!(editor.tap(point), request);

    let mut preview = note(9, 1_680, 1_920, 64, 100);
    preview.ghost = true;
    editor.notes.extend([
        note(7, 1_660, 1_680, 64, 80),
        note(8, 1_680, 1_920, 65, 80),
        preview,
        note(10, 1_680, 2_040, 64, 100),
    ]);
    assert_eq!(editor.tap(point), request);
}

#[test]
fn draw_repeated_click_does_not_claim_a_preexisting_note_when_creation_was_not_projected() {
    let mut editor = Editor::new(vec![note(9, 1_680, 1_920, 64, 100)]);
    editor.tools.tool = NotesTool::Draw;
    let point = editor.at_tick_key(1_630.0, 64);
    for _ in 0..2 {
        assert_eq!(
            editor.tap(point),
            [placement(1_680, 240, 64, ControlPhase::Instant)]
        );
    }
}

#[test]
fn draw_hover_and_press_show_the_same_ghost_and_the_clip_boundary_blocks_placement() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    editor.tools.default_length = Some(600);
    let point = editor.at_tick_key(3_699.0, 62);
    let (_, hovered) = editor.frame(&[Event::PointerMoved(point)]);
    let (rect, color) = ghost(&hovered).expect("a translucent note inside the clip");
    assert_eq!(rect.x, editor.at_tick_key(3_600.0, 62).x);
    assert_eq!(rect.width, 24.0);
    let (actions, pressed) = editor.frame(&[Event::PointerPressed {
        at: point,
        modifiers: Modifiers::default(),
    }]);
    assert!(actions.is_empty());
    assert_eq!(ghost(&pressed), Some((rect, color)));
    assert_eq!(
        editor.release(point),
        vec![placement(3_600, 240, 62, ControlPhase::Instant)]
    );

    editor.clip.1 = 3_850;
    let outside = editor.at_tick_key(3_900.0, 62);
    let (_, hovered) = editor.frame(&[Event::PointerMoved(outside)]);
    let (rect, blocked) = ghost(&hovered).expect("a translucent blocked note outside the clip");
    assert_eq!(rect.x, editor.at_tick_key(3_840.0, 62).x);
    assert_ne!(blocked, color);
    assert_eq!(
        editor.tap(outside),
        vec![NoteAction::Draw {
            phase: ControlPhase::Instant,
            placement: None
        }]
    );
    assert!(ghost(&editor.frame(&[Event::PointerLeft]).1).is_none());
}

#[test]
fn the_draw_drag_starts_at_the_threshold_and_moves_the_pending_note_before_release() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    let from = editor.at_tick_key(495.0, 65);
    let start = editor.at_tick_key(570.0, 65);
    let moved = editor.at_tick_key(1_020.0, 62);
    assert!(editor.press(from).is_empty());
    assert!(editor
        .draw(&[Event::PointerMoved(at(from.x + 1.0, from.y))])
        .is_empty());
    let (begin, _) = editor.frame(&[Event::PointerMoved(start)]);
    assert_eq!(
        begin,
        vec![
            placement(480, 240, 65, ControlPhase::Begin),
            placement(480, 240, 65, ControlPhase::Update)
        ]
    );
    let (update, scene) = editor.frame(&[Event::PointerMoved(moved)]);
    assert_eq!(update, vec![placement(960, 240, 62, ControlPhase::Update)]);
    assert_eq!(ghost(&scene).unwrap().0.x, editor.at_tick_key(960.0, 62).x);
    assert_eq!(
        editor.release(moved),
        vec![placement(960, 240, 62, ControlPhase::End)]
    );

    editor.press(from);
    editor.draw(&[Event::PointerMoved(start)]);
    let (cancel, scene) = editor.frame(&[Event::Focus(false), Event::PointerLeft]);
    assert_eq!(
        cancel,
        vec![NoteAction::Draw {
            phase: ControlPhase::Cancel,
            placement: None
        }]
    );
    assert!(ghost(&scene).is_none());
    assert!(editor.release(start).is_empty());
}

fn primary(shift: bool) -> Modifiers {
    Modifiers {
        meta: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        shift,
        ..Modifiers::default()
    }
}

#[test]
fn draw_marquee_latches_primary_at_the_threshold_and_only_shift_adds() {
    let mut editor = Editor::new(vec![note(7, 480, 960, 60, 100)]);
    editor.tools.tool = NotesTool::Draw;
    let from = editor.at_tick_key(240.0, 66);
    let to = editor.at_tick_key(1_200.0, 58);
    for (press_modifiers, additive) in [(primary(false), false), (Modifiers::default(), true)] {
        let begin = editor.draw(&[
            Event::PointerPressed {
                at: from,
                modifiers: press_modifiers,
            },
            Event::ModifiersChanged(primary(!additive)),
            Event::PointerMoved(to),
            Event::ModifiersChanged(Modifiers {
                shift: additive,
                ..Modifiers::default()
            }),
        ]);
        assert!(begin.is_empty(), "{begin:?}");
        let actions = editor.release(to);
        assert!(
            matches!(actions.as_slice(), [NoteAction::DrawMarquee {
            tick_from, tick_to, key_from: 58, key_to: 66, additive: actual,
        }] if (*tick_from - 240.0).abs() < 1.0 && (*tick_to - 1_200.0).abs() < 1.0 && *actual == additive),
            "{actions:?}"
        );
    }
}

#[test]
fn draw_tap_uses_the_modifiers_at_release_and_ignores_later_changes() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    let at = editor.at_tick_key(1_030.0, 65);
    assert!(editor.press(at).is_empty());
    assert!(editor
        .draw(&[
            Event::ModifiersChanged(primary(false)),
            Event::PointerReleased { at },
            Event::ModifiersChanged(Modifiers::default()),
        ])
        .is_empty());
    editor.draw(&[Event::PointerPressed {
        at,
        modifiers: primary(false),
    }]);
    assert_eq!(
        editor.draw(&[
            Event::ModifiersChanged(Modifiers::default()),
            Event::PointerReleased { at },
            Event::ModifiersChanged(primary(false)),
        ]),
        vec![placement(960, 240, 65, ControlPhase::Instant)]
    );
}

fn erase(phase: ControlPhase, note: Option<u64>) -> NoteAction {
    NoteAction::Erase { phase, note }
}

#[test]
fn draw_and_erase_right_click_delete_only_the_note_that_was_pressed() {
    let mut editor = Editor::new(vec![
        note(7, 480, 960, 60, 100),
        note(8, 1_200, 1_680, 60, 80),
    ]);
    let hit = editor.at_tick_key(700.0, 60);
    let other = editor.at_tick_key(1_300.0, 60);
    let empty = editor.at_tick_key(1_300.0, 61);
    for tool in [NotesTool::Select, NotesTool::Draw, NotesTool::Erase] {
        editor.tools.tool = tool;
        let press = |at| Event::ButtonPressed {
            button: Button::Secondary,
            at,
            modifiers: Modifiers::default(),
        };
        let release = |at| Event::ButtonReleased {
            button: Button::Secondary,
            at,
        };
        let action = editor.draw(&[press(hit), Event::PointerMoved(other)]);
        if tool == NotesTool::Select {
            assert!(action.is_empty());
        } else {
            assert_eq!(action, vec![erase(ControlPhase::Instant, Some(7))]);
        }
        assert!(editor
            .draw(&[Event::PointerMoved(other), release(other)])
            .is_empty());
        assert!(editor.draw(&[press(empty), release(empty)]).is_empty());
    }
}

#[test]
fn erase_click_hits_a_note_and_a_held_stroke_erases_every_crossed_note_once() {
    let mut editor = Editor::new(vec![
        note(7, 480, 600, 60, 100),
        note(8, 1_200, 1_320, 60, 100),
        note(9, 1_800, 1_920, 62, 100),
    ]);
    editor.tools.tool = NotesTool::Erase;
    let hit = editor.at_tick_key(540.0, 60);
    assert_eq!(editor.tap(hit), vec![erase(ControlPhase::Instant, Some(7))]);
    let from = editor.at_tick_key(120.0, 60);
    let middle = editor.at_tick_key(900.0, 60);
    let end = editor.at_tick_key(2_000.0, 60);
    let above = editor.at_tick_key(2_000.0, 63);
    assert!(editor.press(from).is_empty());
    let wiped = editor.draw(&[
        Event::PointerMoved(middle),
        Event::PointerMoved(end),
        Event::PointerMoved(above),
    ]);
    assert_eq!(
        wiped,
        vec![
            erase(ControlPhase::Begin, None),
            erase(ControlPhase::Update, Some(7)),
            erase(ControlPhase::Update, Some(8))
        ]
    );
    assert!(editor
        .draw(&[Event::PointerMoved(end), Event::PointerMoved(from)])
        .is_empty());
    assert_eq!(editor.release(from), vec![erase(ControlPhase::End, None)]);

    editor.press(from);
    editor.draw(&[Event::PointerMoved(middle)]);
    assert_eq!(
        editor.draw(&[Event::Focus(false)]),
        vec![erase(ControlPhase::Cancel, None)]
    );
    assert!(editor.release(middle).is_empty());
}

#[test]
fn draw_uses_project_grid_lines_inside_a_non_aligned_clip() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    editor.clip.0 = 120;
    let point = editor.at_tick_key(650.0, 62);
    let (_, scene) = editor.frame(&[Event::PointerMoved(point)]);
    let (preview, _) = ghost(&scene).expect("the snapped ghost");
    assert_eq!(preview.x, editor.at_tick_key(720.0, 62).x);
    assert_eq!(
        editor.tap(point),
        [placement(720, 240, 62, ControlPhase::Instant)]
    );
}

#[test]
fn the_ghost_follows_a_pressed_pointer_across_a_grid_boundary_before_dragging() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    let from = editor.at_tick_key(590.0, 63);
    let to = editor.at_tick_key(610.0, 63);
    let (actions, scene) = editor.frame(&[Event::PointerPressed {
        at: from,
        modifiers: Modifiers::default(),
    }]);
    assert!(actions.is_empty());
    assert_eq!(ghost(&scene).unwrap().0.x, editor.at_tick_key(480.0, 63).x);
    let (actions, scene) = editor.frame(&[Event::PointerMoved(to)]);
    assert!(actions.is_empty());
    assert_eq!(ghost(&scene).unwrap().0.x, editor.at_tick_key(720.0, 63).x);
    assert_eq!(
        editor.release(to),
        [placement(720, 240, 63, ControlPhase::Instant)]
    );
}

#[test]
fn short_draw_ghosts_stay_visible_at_the_left_edge_without_changing_placement() {
    let mut editor = Editor::new(vec![]);
    editor.tools.tool = NotesTool::Draw;
    editor.tools.default_length = Some(30);
    editor.clip.1 = 3_850;
    let mut colours = Vec::new();
    for (left, tick, expected) in [
        (
            1_000.0,
            1_030.0,
            placement(960, 30, 62, ControlPhase::Instant),
        ),
        (
            3_890.0,
            3_900.0,
            NoteAction::Draw {
                phase: ControlPhase::Instant,
                placement: None,
            },
        ),
    ] {
        editor.viewport.left = left;
        let point = editor.at_tick_key(tick, 62);
        let (_, scene) = editor.frame(&[Event::PointerMoved(point)]);
        let (visible, color) = ghost(&scene).expect("the ghost is inside the effective clip");
        assert_eq!(visible.x, editor.layout().grid.x);
        assert_eq!(visible.width, 3.0);
        let (actions, scene) = editor.frame(&[Event::PointerPressed {
            at: point,
            modifiers: Modifiers::default(),
        }]);
        assert!(actions.is_empty());
        assert_eq!(ghost(&scene), Some((visible, color)));
        assert_eq!(editor.release(point), [expected]);
        colours.push(color);
    }
    assert_ne!(colours[0], colours[1]);
}

#[test]
fn a_fresh_grid_click_is_distinct_from_the_previous_drag_with_or_without_cancellation() {
    for tool in [NotesTool::Draw, NotesTool::Erase] {
        for cancel in [true, false] {
            let notes = if tool == NotesTool::Erase {
                vec![note(7, 1_200, 1_440, 62, 100)]
            } else {
                vec![]
            };
            let mut editor = Editor::new(notes);
            editor.tools.tool = tool;
            let from = editor.at_tick_key(360.0, 62);
            let old_release = editor.at_tick_key(800.0, 62);
            let next_click = editor.at_tick_key(1_290.0, 62);
            editor.press(from);
            assert!(!editor.draw(&[Event::PointerMoved(old_release)]).is_empty());
            if cancel {
                editor.rig.ui.cancel_capture();
            }
            let actions = editor.draw(&[
                Event::PointerReleased { at: old_release },
                Event::PointerPressed {
                    at: next_click,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: next_click },
            ]);
            let (closed, tapped) = match (tool, cancel) {
                (NotesTool::Draw, true) => (
                    NoteAction::Draw {
                        phase: ControlPhase::Cancel,
                        placement: None,
                    },
                    placement(1_200, 240, 62, ControlPhase::Instant),
                ),
                (NotesTool::Draw, false) => (
                    placement(720, 240, 62, ControlPhase::End),
                    placement(1_200, 240, 62, ControlPhase::Instant),
                ),
                (_, true) => (
                    erase(ControlPhase::Cancel, None),
                    erase(ControlPhase::Instant, Some(7)),
                ),
                (_, false) => (
                    erase(ControlPhase::End, None),
                    erase(ControlPhase::Instant, Some(7)),
                ),
            };
            assert_eq!(actions, [closed, tapped], "{tool:?}, cancellation {cancel}");
        }
    }
}

#[test]
fn erase_replays_a_turn_before_the_drag_threshold_when_it_begins() {
    for crosses_on_release in [false, true] {
        let mut editor = Editor::new(vec![note(7, 480, 600, 60, 100)]);
        editor.tools.tool = NotesTool::Erase;
        let from = editor.at_tick_key(460.0, 60);
        let shallow_hit = at(from.x + 3.0, from.y);
        let below = at(from.x, from.y + 6.0);
        assert!(editor.press(from).is_empty());
        assert!(editor.draw(&[Event::PointerMoved(shallow_hit)]).is_empty());
        if crosses_on_release {
            assert!(editor.draw(&[Event::PointerMoved(from)]).is_empty());
        }
        let mut actions = if crosses_on_release {
            Vec::new()
        } else {
            editor.draw(&[Event::PointerMoved(below)])
        };
        actions.extend(editor.release(below));
        assert_eq!(
            actions,
            [
                erase(ControlPhase::Begin, None),
                erase(ControlPhase::Update, Some(7)),
                erase(ControlPhase::End, None)
            ]
        );
    }
}

#[test]
fn erase_checks_the_open_and_closed_edges_of_note_hit_boxes() {
    let mut editor = Editor::new(vec![note(7, 480, 600, 60, 100)]);
    editor.tools.tool = NotesTool::Erase;
    let center = editor.at_tick_key(540.0, 60);
    let right = editor.at_tick_key(600.0, 60);
    let edge_y = center.y + (KEY_ROW - 2.0) / 2.0;
    let bottom = at(center.x, edge_y);
    for (from, to) in [
        (right, at(right.x + 8.0, right.y)),
        (at(right.x + 8.0, right.y), right),
        (bottom, at(bottom.x, bottom.y + 6.0)),
    ] {
        assert_eq!(
            editor.drag(from, to),
            [
                erase(ControlPhase::Begin, None),
                erase(ControlPhase::End, None)
            ]
        );
    }
    let left = editor.at_tick_key(480.0, 60);
    let top_left = at(left.x, center.y - (KEY_ROW - 2.0) / 2.0);
    assert_eq!(
        editor.drag(at(top_left.x - 8.0, top_left.y), top_left),
        [
            erase(ControlPhase::Begin, None),
            erase(ControlPhase::Update, Some(7)),
            erase(ControlPhase::End, None)
        ]
    );
}

fn begin_select_velocity_drag(editor: &mut Editor) {
    let stem = at(
        editor.at_tick_key(480.0, 60).x + 3.0,
        editor.layout().lane.y + 6.0,
    );
    assert!(editor.press(stem).is_empty());
    assert_eq!(
        editor.draw(&[Event::PointerMoved(at(stem.x, stem.y + 10.0))]),
        [
            NoteAction::Velocity {
                note: 7,
                velocity: 85,
                phase: ControlPhase::Begin,
            },
            NoteAction::Velocity {
                note: 7,
                velocity: 85,
                phase: ControlPhase::Update,
            },
        ]
    );
}

#[test]
fn select_only_cancels_the_old_velocity_when_the_lane_still_owns_the_drag() {
    let mut editor = Editor::new(vec![note(7, 480, 1_440, 60, 100)]);
    begin_select_velocity_drag(&mut editor);
    assert_eq!(
        editor.draw(&[Event::Focus(false)]),
        [NoteAction::Velocity {
            note: 7,
            velocity: 64,
            phase: ControlPhase::Cancel,
        }]
    );
    let stem = at(
        editor.at_tick_key(480.0, 60).x + 3.0,
        editor.layout().lane.y + 16.0,
    );
    assert!(editor.release(stem).is_empty());
}

#[test]
fn select_same_frame_velocity_loss_and_grid_press_keep_the_original_move_sequence() {
    let mut editor = Editor::new(vec![note(7, 480, 1_440, 60, 100)]);
    begin_select_velocity_drag(&mut editor);
    let from = editor.at_tick_key(960.0, 60);
    let to = editor.at_tick_key(1_200.0, 61);
    let modifiers = Modifiers::default();
    let actions = editor.draw(&[
        Event::Focus(false),
        Event::PointerPressed {
            at: from,
            modifiers,
        },
        Event::PointerMoved(to),
    ]);
    assert_eq!(
        actions,
        [DragPhase::Begin, DragPhase::Update].map(|phase| NoteAction::Move {
            note: 7,
            phase,
            delta_ticks: 240.0,
            delta_keys: 1,
            modifiers,
        })
    );
    assert!(editor.release(to).is_empty());
}

#[test]
fn shift_inverts_draw_placement_and_reaches_both_existing_note_drag_actions() {
    let mut editor = Editor::new(vec![note(7, 480, 1_440, 60, 100)]);
    for enabled in [true, false] {
        for shift in [false, true] {
            let settings = SnapSettings {
                enabled,
                to_edges: false,
            };
            let modifiers = Modifiers {
                shift,
                ..Modifiers::default()
            };
            editor.tools.snap_enabled = enabled;
            editor.tools.tool = NotesTool::Draw;
            let at = editor.at_tick_key(1_030.0, 63);
            let clicked = editor.draw(&[
                Event::PointerPressed { at, modifiers },
                Event::PointerReleased { at },
            ]);
            let expected_start = if enabled != shift { 960 } else { 1_030 };
            assert_eq!(
                clicked,
                vec![placement(expected_start, 240, 63, ControlPhase::Instant)]
            );

            for tool in [NotesTool::Select, NotesTool::Draw] {
                editor.tools.tool = tool;
                let body = editor.at_tick_key(960.0, 60);
                let edge = editor.at_tick_key(1_420.0, 60);
                let to = editor.at_tick_key(1_510.0, 60);
                let mut drag = |from, at| {
                    editor.draw(&[Event::PointerPressed {
                        at: from,
                        modifiers,
                    }]);
                    editor.draw(&[Event::PointerMoved(at)]);
                    editor.release(at)
                };
                let moved = drag(body, to);
                let [NoteAction::Move {
                    note: 7,
                    phase: DragPhase::End,
                    delta_ticks,
                    modifiers: held,
                    ..
                }] = moved.as_slice()
                else {
                    panic!("a completed move: {moved:?}");
                };
                assert_eq!(*held, modifiers);
                assert_eq!(
                    snap(
                        480 + delta_ticks.round() as i64,
                        240,
                        &[],
                        settings,
                        held.shift
                    ),
                    if enabled != shift { 960 } else { 1_030 }
                );

                let sized = drag(edge, to);
                let [NoteAction::Resize {
                    note: 7,
                    phase: DragPhase::End,
                    tick,
                    modifiers: held,
                    ..
                }] = sized.as_slice()
                else {
                    panic!("a completed resize: {sized:?}");
                };
                assert_eq!(*held, modifiers);
                assert_eq!(
                    snap(tick.round() as i64, 240, &[], settings, held.shift),
                    if enabled != shift { 1_440 } else { 1_510 }
                );
            }
        }
    }
}
