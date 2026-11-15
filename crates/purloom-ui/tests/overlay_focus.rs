use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::theme::SHELL_BASE;
use purloom_ui::{
    Button, CursorIcon, Event, ImeEvent, Interaction, Key, Modifiers, TextSystem, Ui, WidgetId,
};

mod common;
use common::SplitMix64;

const A_ID: WidgetId = WidgetId::new("a");
const B_ID: WidgetId = WidgetId::new("b");
const A: Rect = Rect::new(0.0, 0.0, 60.0, 60.0);
const B: Rect = Rect::new(100.0, 0.0, 60.0, 60.0);
const IN_A: Point = Point::new(20.0, 20.0);
const IN_B: Point = Point::new(120.0, 20.0);
const EMPTY: Point = Point::new(180.0, 120.0);
const CLOSE: Command = Command::PopClip;

struct Rig {
    ui: Ui,
    now: f64,
    commands: Vec<Command>,
}

impl Rig {
    fn new() -> Self {
        Self {
            ui: Ui::new(TextSystem::bundled()),
            now: 0.0,
            commands: Vec::new(),
        }
    }

    fn frame<T>(&mut self, events: &[Event], draw: impl FnOnce(&mut Ui) -> T) -> T {
        self.now += 1.0;
        self.ui.begin_frame(200, 140, self.now, events);
        let result = draw(&mut self.ui);
        self.commands = self.ui.end_frame().commands().to_vec();
        result
    }
}

fn settle<T>(draw: impl Fn(&mut Ui) -> T, events: &[Event]) -> (T, Rig) {
    let mut rig = Rig::new();
    rig.frame(&[], &draw);
    (rig.frame(events, &draw), rig)
}

fn moved(at: Point) -> Event {
    Event::PointerMoved(at)
}

fn press(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn press_with(button: Button, at: Point) -> Event {
    Event::ButtonPressed {
        button,
        at,
        modifiers: Modifiers::default(),
    }
}

fn release(at: Point) -> Event {
    Event::PointerReleased { at }
}

fn wheel(at: Point, dy: f32) -> Event {
    Event::Wheel {
        at,
        dx: 0.0,
        dy,
        modifiers: Modifiers::default(),
    }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn mark(shade: u8) -> Command {
    Command::Rect {
        rect: Rect::new(0.0, 0.0, 1.0, 1.0),
        radius: 0.0,
        color: Color::rgb(shade, 0, 0),
    }
}

fn paint(ui: &mut Ui, shade: u8) {
    ui.scene().push(mark(shade));
}

fn passive(ui: &mut Ui) {
    ui.interact(A_ID, A);
    ui.interact(B_ID, B);
}

fn claiming(ui: &mut Ui) {
    for (id, rect) in [(B_ID, B), (A_ID, A)] {
        if ui.interact(id, rect).pressed {
            ui.focus(id);
        }
    }
}

#[test]
fn events_are_the_slice_then_the_pending_loss_and_each_frame_replaces_them() {
    let mut rig = Rig::new();
    assert!(rig.ui.events().is_empty());
    let text = Event::Text("é".into());
    let first = [moved(IN_A), key(Key::A), text, Event::Focus(true)];
    rig.frame(&first, |_| ());
    assert_eq!(rig.ui.events(), first);
    rig.ui.capture_lost();
    assert_eq!(rig.ui.events(), first);
    rig.frame(&first[..2], |_| ());
    let lost = [moved(IN_A), key(Key::A), Event::Focus(false)];
    assert_eq!(rig.ui.events(), lost);
    rig.frame(&[], |_| ());
    assert!(rig.ui.events().is_empty());
    rig.ui.capture_lost();
    rig.frame(&[], |_| ());
    assert_eq!(rig.ui.events(), [Event::Focus(false)]);
}

#[test]
fn a_press_clears_the_focus_unless_it_lands_on_the_focused_widget_and_the_last_press_decides() {
    let check = |name: &str, held: Option<WidgetId>, claim: bool, events: &[Event], want| {
        let draw = if claim { claiming } else { passive };
        let (mut folded, mut spread) = (Rig::new(), Rig::new());
        for rig in [&mut folded, &mut spread] {
            rig.frame(&[], passive);
            if let Some(id) = held {
                rig.ui.focus(id);
            }
        }
        folded.frame(events, draw);
        for event in events {
            spread.frame(std::slice::from_ref(event), draw);
        }
        for (rig, how) in [(&mut folded, "folded"), (&mut spread, "spread")] {
            assert_eq!(rig.ui.focused(), want, "{name}, {how}");
            assert_eq!(rig.ui.wants_keyboard(), want.is_some(), "{name}, {how}");
            rig.ui.focus(A_ID);
            assert!(rig.ui.has_focus(A_ID), "{name}, {how}, between frames");
        }
    };
    let (a, b) = (Some(A_ID), Some(B_ID));
    let secondary = press_with(Button::Secondary, IN_B);
    let own_secondary = press_with(Button::Secondary, IN_A);
    let middle = press_with(Button::Middle, EMPTY);
    let click_a_middle = [press(IN_A), release(IN_A), middle.clone()];
    let ime = Event::Ime(ImeEvent::Enabled);
    let keys = [Key::A, Key::Tab, Key::Escape].map(key);
    let typing = [&keys[..], &[Event::Text("a".into()), ime]].concat();
    let elsewhere = [moved(EMPTY), release(EMPTY), wheel(EMPTY, 1.0)];
    let cancelled = [press(IN_A), Event::Focus(false)];
    check("claims", None, true, &[press(IN_A)], a);
    check("claim after clear", b, true, &[press(IN_A)], a);
    check("press on B", a, false, &[press(IN_B)], None);
    check("press on empty", a, false, &[press(EMPTY)], None);
    check("press on itself", a, false, &[press(IN_A)], a);
    check("secondary on B", a, false, &[secondary], None);
    check("middle on empty", a, false, &[middle], None);
    check("secondary on itself", a, false, &[own_secondary], a);
    check("focus lost", a, false, &[Event::Focus(false)], a);
    check("focus gained", a, false, &[Event::Focus(true)], a);
    check("A, Tab, Escape, text, IME", a, false, &typing, a);
    check("move, release, wheel", a, false, &elsewhere, a);
    check("cancelled press", None, true, &cancelled, a);
    let click_a_empty = [press(IN_A), release(IN_A), press(EMPTY)];
    let click_a_b = [press(IN_A), release(IN_A), press(IN_B)];
    let hold_a_b = [press(IN_A), press(IN_B)];
    let click_empty_a = [press(EMPTY), release(EMPTY), press(IN_A)];
    let click_a_b_a = [click_a_b.as_slice(), &[release(IN_B), press(IN_A)]].concat();
    let hold_a_secondary_b = [press(IN_A), press_with(Button::Secondary, IN_B)];
    let hold_a_lose_empty = [press(IN_A), Event::Focus(false), press(EMPTY)];
    check("click A, then empty", None, true, &click_a_empty, None);
    check("A held, click A, empty", a, true, &click_a_empty, None);
    check("click A, then B", None, true, &click_a_b, b);
    check("press A, press B", None, true, &hold_a_b, b);
    check("click empty, then A", b, true, &click_empty_a, a);
    check("click A, B, A", None, true, &click_a_b_a, a);
    check("click A, middle empty", None, true, &click_a_middle, None);
    check("press A, secondary B", None, true, &hold_a_secondary_b, a);
    check("press A, lose, empty", None, true, &hold_a_lose_empty, None);
}

#[test]
fn focus_is_visible_to_later_widgets_and_survives_capture_loss_and_frames_without_the_widget() {
    let mut rig = Rig::new();
    assert!(!rig.ui.wants_keyboard() && rig.ui.focused().is_none());
    rig.frame(&[], claiming);
    rig.frame(&[press(IN_A)], claiming);
    assert!(rig.ui.is_dragging() && rig.ui.has_focus(A_ID));
    rig.ui.capture_lost();
    rig.frame(&[], |_| ());
    assert!(!rig.ui.is_dragging() && rig.ui.has_focus(A_ID));
    rig.frame(&[], popup_then_base);
    assert!(rig.ui.has_focus(A_ID));
    rig.frame(&[], |_| ());
    assert!(rig.ui.has_focus(A_ID));
    let seen = rig.frame(&[], |ui| {
        ui.focus(B_ID);
        (ui.has_focus(A_ID), ui.has_focus(B_ID), ui.wants_keyboard())
    });
    assert_eq!(seen, (false, true, true));
    rig.ui.blur();
    assert!(rig.ui.focused().is_none() && !rig.ui.wants_keyboard());
}

#[test]
fn a_press_that_ui_drops_leaves_the_focus_alone_and_overtakes_nothing() {
    let mut rig = Rig::new();
    rig.frame(&[], passive);
    rig.ui.focus(A_ID);
    let secondary = press_with(Button::Secondary, EMPTY);
    rig.frame(&[press(IN_A), secondary], passive);
    assert_eq!(rig.ui.focused(), Some(A_ID));

    let mut rig = Rig::new();
    rig.frame(&[], passive);
    rig.frame(&[press(IN_A)], |ui| {
        passive(ui);
        ui.focus(B_ID);
    });
    rig.frame(&[Event::Focus(false), press(IN_A)], passive);
    assert_eq!(rig.ui.focused(), Some(B_ID));

    let mut rig = Rig::new();
    rig.frame(&[], claiming);
    rig.frame(&[press(IN_B), press(IN_A), press(IN_B)], claiming);
    assert_eq!(rig.ui.focused(), Some(A_ID));
}

#[test]
fn focus_is_refused_only_to_a_widget_pressed_and_overtaken_in_the_same_frame() {
    let mut rig = Rig::new();
    rig.frame(&[], passive);
    rig.frame(&[press(IN_A)], passive);
    rig.frame(&[release(IN_A), press(IN_B)], |ui| {
        passive(ui);
        ui.focus(A_ID);
    });
    assert!(rig.ui.has_focus(A_ID));
}

const BASE_ID: WidgetId = WidgetId::new("base");
const POP_ID: WidgetId = WidgetId::new("pop");
const BASE: Rect = Rect::new(0.0, 0.0, 120.0, 100.0);
const POP: Rect = Rect::new(60.0, 40.0, 100.0, 80.0);
const WINDOW: Rect = Rect::new(0.0, 0.0, 200.0, 140.0);
const MID: Point = Point::new(50.0, 50.0);
const BOTH: Point = Point::new(80.0, 60.0);

fn open(rect: Rect) -> Command {
    Command::PushClip(rect)
}

fn hovered<const N: usize>(hits: [Interaction; N]) -> [bool; N] {
    hits.map(|hit| hit.hovered)
}

fn popup_then_base(ui: &mut Ui) -> [Interaction; 2] {
    ui.begin_overlay();
    paint(ui, 1);
    let popup = ui.interact(POP_ID, POP);
    ui.end_overlay();
    paint(ui, 2);
    let base = ui.interact(BASE_ID, BASE);
    for (hit, icon) in [(popup, CursorIcon::Grab), (base, CursorIcon::Text)] {
        if hit.hovered {
            ui.request_cursor(icon);
        }
    }
    [popup, base]
}

fn widget(ui: &mut Ui, shade: u8) -> Interaction {
    paint(ui, shade);
    let id = WidgetId::new("shade").child(u64::from(shade));
    ui.interact(id, Rect::new(0.0, 0.0, 100.0, 100.0))
}

#[test]
fn overlay_regions_beat_base_widgets_drawn_later_for_hover_press_wheel_and_cursor() {
    let pop_only = Point::new(140.0, 110.0);
    let cases = [
        ("both", BOTH, [true, false], CursorIcon::Grab),
        ("base only", IN_A, [false, true], CursorIcon::Text),
        ("pop only", pop_only, [true, false], CursorIcon::Grab),
        ("neither", EMPTY, [false, false], CursorIcon::Default),
    ];
    for (name, p, won, cursor) in cases {
        let (hits, rig) = settle(popup_then_base, &[moved(p)]);
        assert_eq!(hovered(hits), won, "{name} hover");
        assert_eq!(rig.ui.cursor(), cursor, "{name} cursor");
        let (hits, _) = settle(popup_then_base, &[press(p)]);
        assert_eq!(hits.map(|hit| hit.pressed), won, "{name} press");
        let (hits, _) = settle(popup_then_base, &[release(p), wheel(p, 2.0)]);
        let lines = won.map(|won| if won { 2.0 } else { 0.0 });
        assert_eq!(hits.map(|hit| hit.wheel), lines, "{name} wheel");
    }
}

#[test]
fn the_overlay_scene_matches_the_base_scene_and_built_in_widgets_draw_into_it() {
    let mut rig = Rig::new();
    rig.ui.set_scale(1.5);
    let read = |ui: &mut Ui| {
        let s = ui.scene();
        (s.width(), s.height(), s.scale(), s.background())
    };
    let (base, overlay) = rig.frame(&[], |ui| {
        let base = read(ui);
        ui.begin_overlay();
        let overlay = read(ui);
        ui.button(POP_ID, POP, "Open");
        ui.end_overlay();
        paint(ui, 9);
        (base, overlay)
    });
    assert_eq!(base, (300, 210, 1.5, SHELL_BASE));
    assert_eq!(overlay, base);
    assert_eq!(rig.commands[0], mark(9));
    assert!(rig.commands.len() > 1);
}

#[test]
fn an_overlay_is_not_cut_by_base_clips_which_return_after_it_and_an_open_clip_is_closed() {
    let base_clip = Rect::new(0.0, 0.0, 50.0, 50.0);
    let corner = Rect::new(150.0, 0.0, 20.0, 20.0);
    let draw = |ui: &mut Ui| {
        ui.push_clip(base_clip);
        ui.begin_overlay();
        let right = ui.interact(POP_ID, Rect::new(100.0, 0.0, 100.0, 140.0));
        ui.push_clip(corner);
        let inner = ui.interact(A_ID, WINDOW);
        ui.end_overlay();
        let base = ui.interact(BASE_ID, WINDOW);
        ui.pop_clip();
        [right, inner, base]
    };
    let cases = [
        (IN_A, [false, false, true]),
        (Point::new(80.0, 20.0), [false, false, false]),
        (Point::new(160.0, 10.0), [false, true, false]),
        (Point::new(190.0, 10.0), [true, false, false]),
    ];
    for (p, want) in cases {
        assert_eq!(hovered(settle(draw, &[moved(p)]).0), want, "{p:?}");
    }
    let (_, rig) = settle(draw, &[]);
    assert_eq!(rig.commands, [open(base_clip), CLOSE, open(corner), CLOSE]);
}

#[test]
fn overlays_nest_and_stack_in_call_order_and_an_unmatched_end_overlay_does_nothing() {
    let draw = |ui: &mut Ui| {
        ui.end_overlay();
        let first = widget(ui, 1);
        ui.begin_overlay();
        ui.begin_overlay();
        let second = widget(ui, 2);
        ui.end_overlay();
        let third = widget(ui, 3);
        ui.end_overlay();
        let fourth = widget(ui, 4);
        ui.end_overlay();
        let fifth = widget(ui, 5);
        ui.begin_overlay();
        let sixth = widget(ui, 6);
        ui.end_overlay();
        [first, second, third, fourth, fifth, sixth]
    };
    let (hits, rig) = settle(draw, &[moved(MID)]);
    assert_eq!(hovered(hits), [false, false, false, false, false, true]);
    assert_eq!(rig.commands, [1, 4, 5, 2, 3, 6].map(mark));
}

#[test]
fn deep_nesting_unwinds_one_level_per_end_overlay_and_a_frame_may_end_inside_it() {
    let draw = |ui: &mut Ui| {
        for _ in 0..3 {
            ui.begin_overlay();
        }
        let deep = widget(ui, 1);
        ui.end_overlay();
        let middle = widget(ui, 2);
        ui.end_overlay();
        let outer = widget(ui, 3);
        ui.end_overlay();
        let base = widget(ui, 4);
        ui.begin_overlay();
        ui.begin_overlay();
        let open = widget(ui, 5);
        [deep, middle, outer, base, open]
    };
    let (hits, rig) = settle(draw, &[moved(MID)]);
    assert_eq!(hovered(hits), [false, false, false, false, true]);
    assert_eq!(rig.commands, [4, 1, 2, 3, 5].map(mark));
}

#[test]
fn clips_and_an_overlay_left_open_at_end_frame_are_closed_appended_and_not_carried_over() {
    let outer = Rect::new(0.0, 0.0, 150.0, 150.0);
    let clip = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut rig = Rig::new();
    rig.frame(&[], |ui| {
        ui.push_clip(outer);
        paint(ui, 2);
        ui.begin_overlay();
        ui.push_clip(clip);
        paint(ui, 1);
        ui.interact(POP_ID, POP);
    });
    let expected = [open(outer), mark(2), CLOSE, open(clip), mark(1), CLOSE];
    assert_eq!(rig.commands, expected);
    let hits = rig.frame(&[moved(BOTH)], popup_then_base);
    assert_eq!(rig.commands, [mark(2), mark(1)]);
    assert_eq!(hovered(hits), [true, false]);
}

#[test]
fn an_overlay_opened_outside_a_frame_stays_open_into_the_next_frame() {
    for after_a_frame in [false, true] {
        let mut rig = Rig::new();
        if after_a_frame {
            rig.frame(&[], |_| ());
        }
        rig.ui.end_overlay();
        rig.ui.begin_overlay();
        rig.frame(&[], |ui| {
            paint(ui, 1);
            ui.interact(POP_ID, POP);
            ui.end_overlay();
            paint(ui, 2);
            ui.interact(BASE_ID, BASE);
        });
        assert_eq!(rig.commands, [mark(2), mark(1)], "{after_a_frame}");
        let hits = rig.frame(&[moved(BOTH)], popup_then_base);
        assert_eq!(hovered(hits), [true, false], "{after_a_frame}");
    }
}

#[test]
fn wild_rectangles_and_positions_inside_an_overlay_do_not_panic() {
    let wild = [f32::NAN, f32::INFINITY, f32::MIN, f32::MAX, 0.0];
    let rects = wild
        .into_iter()
        .flat_map(|x| wild.map(|w| Rect::new(x, w, w, x)));
    let draw = |ui: &mut Ui| {
        ui.begin_overlay();
        for (index, rect) in rects.clone().enumerate() {
            ui.push_clip(rect);
            ui.interact(WidgetId::new("wild").child(index as u64), rect);
        }
    };
    let points = wild
        .into_iter()
        .flat_map(|x| wild.map(|y| Point::new(x, y)));
    let events: Vec<Event> = points
        .flat_map(|p| [moved(p), press(p), release(p), wheel(p, p.x)])
        .collect();
    let mut rig = Rig::new();
    for events in [&[][..], &events, &[]] {
        rig.frame(events, draw);
    }
    rig.frame(&[], popup_then_base);
    let hits = rig.frame(&[moved(BOTH)], popup_then_base);
    assert_eq!(hovered(hits), [true, false]);
    assert!(!rig.ui.is_dragging());
}

#[test]
fn a_scrim_then_a_dialog_in_an_overlay_blocks_the_base_and_the_dialog_wins_over_the_scrim() {
    let ids = ["early", "scrim", "dialog", "late"].map(WidgetId::new);
    let draw = |ui: &mut Ui| {
        let early = ui.interact(ids[0], A);
        ui.begin_overlay();
        let scrim = ui.interact(ids[1], WINDOW);
        let dialog = ui.interact(ids[2], Rect::new(50.0, 30.0, 100.0, 80.0));
        ui.end_overlay();
        [early, scrim, dialog, ui.interact(ids[3], WINDOW)]
    };
    let in_dialog = Point::new(100.0, 70.0);
    let cases = [
        ("before", IN_A, [false, true, false, false]),
        ("after", EMPTY, [false, true, false, false]),
        ("dialog", in_dialog, [false, false, true, false]),
    ];
    for (name, p, want) in cases {
        let (hits, _) = settle(draw, &[press(p)]);
        assert_eq!(hits.map(|hit| hit.pressed), want, "{name} press");
        let (hits, _) = settle(draw, &[release(p), wheel(p, 3.0)]);
        let lines = want.map(|won| if won { 3.0 } else { 0.0 });
        assert_eq!(hits.map(|hit| hit.wheel), lines, "{name} wheel");
    }
}

fn random_point(rng: &mut SplitMix64) -> Point {
    Point::new(rng.below(200) as f32, rng.below(140) as f32)
}

fn random_rect(rng: &mut SplitMix64) -> Rect {
    let (x, y) = (rng.below(160) as f32, rng.below(100) as f32);
    let (width, height) = (20.0 + rng.below(120) as f32, 20.0 + rng.below(80) as f32);
    Rect::new(x, y, width, height)
}

#[test]
fn a_seeded_replay_of_overlay_calls_and_events_matches_a_naive_ordering_model() {
    let mut rng = SplitMix64(0x0F0C_A5E5_2026_1115);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut shown: Vec<(usize, Rect)> = Vec::new();
    let mut pointer = None;
    for frame in 0..300 {
        let moved_to = (rng.below(3) == 0).then(|| random_point(&mut rng));
        let clicked = (rng.below(2) == 0).then(|| random_point(&mut rng));
        let turned = (rng.below(2) == 0).then(|| random_point(&mut rng));
        let mut events: Vec<Event> = moved_to.map(moved).into_iter().collect();
        events.extend(clicked.into_iter().flat_map(|p| [press(p), release(p)]));
        events.extend(turned.map(|p| wheel(p, 2.0)));
        pointer = turned.or(clicked).or(moved_to).or(pointer);
        let topmost = |p: Point| {
            let found = shown.iter().rev().find(|(_, rect)| rect.contains(p));
            found.map(|(index, _)| *index)
        };
        let (hover, pressed, wheeled) = (
            pointer.and_then(topmost),
            clicked.and_then(topmost),
            turned.and_then(topmost),
        );

        ui.begin_frame(200, 140, f64::from(frame), &events);
        let (mut layers, mut depth, mut hits) = ([Vec::new(), Vec::new()], 0_usize, Vec::new());
        for _ in 0..8 {
            match rng.below(10) {
                0 | 1 => {
                    ui.begin_overlay();
                    depth += 1;
                }
                2 | 3 => {
                    ui.end_overlay();
                    depth = depth.saturating_sub(1);
                }
                _ => {
                    let (index, rect) = (hits.len(), random_rect(&mut rng));
                    paint(&mut ui, index as u8 + 1);
                    hits.push(ui.interact(WidgetId::new("replay").child(index as u64), rect));
                    layers[usize::from(depth > 0)].push((index, rect));
                }
            }
        }
        let commands = ui.end_frame().commands().to_vec();
        let [base, overlay]: [Vec<(usize, Rect)>; 2] = layers;
        shown = base.into_iter().chain(overlay).collect();
        let order: Vec<Command> = shown
            .iter()
            .map(|(index, _)| mark(*index as u8 + 1))
            .collect();
        assert_eq!(commands, order, "frame {frame} order");
        for (index, hit) in hits.iter().enumerate() {
            let tag = format!("frame {frame} widget {index}");
            assert_eq!(hit.hovered, hover == Some(index), "{tag} hover");
            let flags = [hit.pressed, hit.released, hit.clicked];
            assert_eq!(flags, [pressed == Some(index); 3], "{tag} press");
            let lines = if wheeled == Some(index) { 2.0 } else { 0.0 };
            assert_eq!(hit.wheel, lines, "{tag} wheel");
        }
    }
}

#[test]
fn a_widget_reads_the_events_of_its_own_frame_while_drawing() {
    let mut rig = Rig::new();
    rig.ui.capture_lost();
    let seen = rig.frame(&[key(Key::A)], |ui| ui.events().to_vec());
    assert_eq!(seen, [key(Key::A), Event::Focus(false)]);
}

#[test]
fn an_overlay_opened_between_frames_inherits_no_regions_or_clips_of_earlier_frames() {
    let ghost = Rect::new(150.0, 100.0, 40.0, 30.0);
    let at_ghost = Point::new(170.0, 115.0);
    let mut rig = Rig::new();
    rig.frame(&[], |ui| {
        ui.interact(A_ID, ghost);
    });
    rig.frame(&[], |ui| {
        ui.interact(B_ID, B);
    });
    rig.ui.push_clip(A);
    rig.ui.begin_overlay();
    rig.frame(&[], |ui| {
        ui.end_overlay();
        paint(ui, 1);
        ui.interact(BASE_ID, BASE);
    });
    assert_eq!(rig.commands, [mark(1)]);
    let events = [
        press(at_ghost),
        release(at_ghost),
        moved(Point::new(100.0, 80.0)),
    ];
    let (ghost_hit, base_hit) = rig.frame(&events, |ui| {
        (ui.interact(A_ID, A), ui.interact(BASE_ID, BASE))
    });
    assert_eq!((ghost_hit.pressed, base_hit.hovered), (false, true));
}

#[test]
fn nested_overlays_share_one_clip_stack_and_every_clip_left_open_is_closed() {
    let wide = Rect::new(0.0, 0.0, 190.0, 100.0);
    let corner = Rect::new(150.0, 0.0, 40.0, 20.0);
    let draw = |ui: &mut Ui| {
        ui.push_clip(wide);
        ui.push_clip(corner);
        ui.begin_overlay();
        ui.push_clip(wide);
        ui.begin_overlay();
        ui.push_clip(corner);
        ui.end_overlay();
        let inner = ui.interact(POP_ID, WINDOW);
        ui.end_overlay();
        inner
    };
    for (p, want) in [
        (Point::new(100.0, 50.0), false),
        (Point::new(160.0, 10.0), true),
    ] {
        assert_eq!(settle(draw, &[moved(p)]).0.hovered, want, "{p:?}");
    }
    let layer = vec![open(wide), open(corner), CLOSE, CLOSE];
    let (_, rig) = settle(draw, &[]);
    assert_eq!(rig.commands, [layer.clone(), layer].concat());
}

fn balanced(commands: &[Command]) -> bool {
    let mut open = 0_u32;
    for command in commands {
        match command {
            Command::PushClip(_) => open += 1,
            Command::PopClip => match open.checked_sub(1) {
                Some(rest) => open = rest,
                None => return false,
            },
            _ => {}
        }
    }
    open == 0
}

fn any_f32(rng: &mut SplitMix64) -> f32 {
    [f32::NAN, f32::INFINITY, f32::MIN, -1.0, 0.0, 70.0][rng.below(6)]
}

#[test]
fn any_order_of_calls_returns_balanced_scenes_and_never_panics() {
    let mut rng = SplitMix64(0xBAD0_CA11_2026_1115);
    let mut ui = Ui::new(TextSystem::bundled());
    for step in 0..6000_u32 {
        let rect = Rect::new(
            any_f32(&mut rng),
            any_f32(&mut rng),
            any_f32(&mut rng),
            any_f32(&mut rng),
        );
        let at = Point::new(any_f32(&mut rng), any_f32(&mut rng));
        match rng.below(12) {
            0 => {
                let events = [moved(at), press(at), release(at), wheel(at, at.x)];
                ui.begin_frame(200, 140, f64::from(step), &events);
            }
            1 | 2 => assert!(balanced(ui.end_frame().commands()), "step {step}"),
            3 => ui.begin_overlay(),
            4 => ui.end_overlay(),
            5 => ui.push_clip(rect),
            6 => ui.pop_clip(),
            7 => {
                ui.interact(WidgetId::new("fuzz").child(u64::from(step % 4)), rect);
            }
            8 => ui.focus(A_ID),
            9 => ui.blur(),
            10 => ui.capture_lost(),
            _ => paint(&mut ui, 1),
        }
    }
}
