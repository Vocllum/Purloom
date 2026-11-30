mod chrome_rig;

use chrome_rig::{at, press, Rig};
use purloom_gfx::{Color, Command, PathVerb, Rect};
use purloom_ui::theme::{ACCENT_PRIMARY, ACCENT_SELECTION, TEXT_13, TEXT_ON_PRIMARY, TEXT_PRIMARY};
use purloom_ui::{
    frame_chunks, ButtonKind, Event, Icon, Key, Modifiers, TextField, TextSystem, Ui, WidgetId,
};

const ID: WidgetId = WidgetId::new("widget");

fn tap(x: f32, y: f32) -> [Event; 2] {
    [
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: at(x, y) },
    ]
}

fn release(x: f32, y: f32) -> Event {
    Event::PointerReleased { at: at(x, y) }
}

#[test]
fn a_batch_splits_after_every_key_press_and_pointer_release() {
    let moved = Event::PointerMoved(at(1.0, 1.0));
    let events = [
        moved.clone(),
        press(Key::A),
        moved.clone(),
        release(1.0, 1.0),
        moved.clone(),
    ];
    let (chunks, rest) = frame_chunks(&events, 16);
    let lengths: Vec<usize> = chunks.iter().map(|chunk| chunk.len()).collect();
    assert_eq!(lengths, vec![2, 2, 1]);
    assert!(rest.is_empty());
    let (empty, none) = frame_chunks(&[], 16);
    assert_eq!((empty.len(), empty[0].len(), none.len()), (1, 0, 0));
    let pair = [moved.clone(), moved.clone()];
    let (single, _) = frame_chunks(&pair, 16);
    assert_eq!(single.len(), 1);
    let released_key = Event::Key {
        key: Key::A,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    let lone = [released_key];
    let (kept, _) = frame_chunks(&lone, 16);
    assert_eq!(kept.len(), 1);
    let other = Event::ButtonReleased {
        button: purloom_ui::Button::Secondary,
        at: at(0.0, 0.0),
    };
    let mixed = [moved.clone(), other, moved];
    let (parts, _) = frame_chunks(&mixed, 16);
    assert_eq!(parts.len(), 2);
}

#[test]
fn events_past_the_limit_come_back_in_order_as_the_remainder() {
    let events: Vec<Event> = (0..20).map(|_| press(Key::Q)).collect();
    let (chunks, rest) = frame_chunks(&events, 16);
    assert_eq!(chunks.len(), 16);
    assert!(chunks.iter().all(|chunk| chunk.len() == 1));
    assert_eq!(rest.len(), 4);
    let (one, rest) = frame_chunks(&events, 0);
    assert_eq!((one.len(), rest.len()), (1, 19));
}

#[test]
fn chunks_and_remainder_always_rebuild_the_batch() {
    let mut state = 0x2545_f491_u64;
    for round in 0..200 {
        let mut events = Vec::new();
        for _ in 0..(round % 40) {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            events.push(match (state >> 33) % 5 {
                0 => press(Key::Z),
                1 => release(2.0, 3.0),
                2 => Event::PointerMoved(at(4.0, 5.0)),
                3 => Event::Text("x".to_owned()),
                _ => Event::Focus(true),
            });
        }
        let limit = 1 + (round % 7);
        let (chunks, rest) = frame_chunks(&events, limit);
        let rebuilt: Vec<Event> = chunks
            .iter()
            .flat_map(|chunk| chunk.iter())
            .chain(rest.iter())
            .cloned()
            .collect();
        assert_eq!(rebuilt, events, "round {round}");
        assert!(chunks.len() <= limit);
        for chunk in &chunks[..chunks.len().saturating_sub(1)] {
            let last = chunk.last().unwrap();
            let closes = matches!(
                last,
                Event::Key { pressed: true, .. } | Event::PointerReleased { .. }
            );
            assert!(closes, "round {round}");
        }
    }
}

fn field_frame(rig: &mut Rig, field: &mut TextField, events: &[Event]) {
    rig.frame(events, |ui| {
        ui.text_field(ID, Rect::new(10.0, 10.0, 200.0, 28.0), field);
    });
}

#[test]
fn a_key_belongs_to_whoever_held_the_focus_when_it_arrived() {
    let mut rig = Rig::new();
    let mut field = TextField::new("abc");
    field_frame(&mut rig, &mut field, &[]);
    let batch = [
        press(Key::Delete),
        Event::PointerMoved(at(40.0, 20.0)),
        Event::PointerPressed {
            at: at(40.0, 20.0),
            modifiers: Modifiers::default(),
        },
        press(Key::Delete),
    ];
    field_frame(&mut rig, &mut field, &batch);
    assert!(rig.ui.keyboard_free_at(0));
    assert!(!rig.ui.keyboard_free_at(3));
    assert_eq!(rig.ui.focused(), Some(ID));
    let held = [
        press(Key::Delete),
        Event::PointerMoved(at(600.0, 400.0)),
        Event::PointerPressed {
            at: at(600.0, 400.0),
            modifiers: Modifiers::default(),
        },
        press(Key::Delete),
    ];
    field_frame(&mut rig, &mut field, &held);
    assert!(!rig.ui.keyboard_free_at(0));
    assert!(rig.ui.keyboard_free_at(3));
    assert_eq!(rig.ui.focused(), None);
}

#[test]
fn a_widget_that_drops_the_focus_in_a_frame_still_owns_the_keys_of_that_frame() {
    let mut rig = Rig::new();
    rig.ui.focus(ID);
    rig.frame(&[press(Key::Escape)], |ui| ui.blur());
    assert!(!rig.ui.keyboard_free_at(0));
    rig.frame(&[press(Key::Escape)], |_| {});
    assert!(rig.ui.keyboard_free_at(0));
    rig.ui.focus(ID);
    rig.frame(&[press(Key::Escape)], |_| {});
    assert!(!rig.ui.keyboard_free_at(0));
}

#[test]
fn a_segmented_control_reports_a_click_on_another_segment_once() {
    let mut rig = Rig::new();
    let rect = Rect::new(100.0, 100.0, 300.0, 28.0);
    let labels = ["16-bit", "24-bit", "32-bit float"];
    let mut draw = |ui: &mut Ui| ui.segmented(ID, rect, &labels, 1);
    rig.idle(&mut draw);
    assert_eq!(rig.click(at(150.0, 114.0), &mut draw), Some(0));
    assert_eq!(rig.click(at(250.0, 114.0), &mut draw), None);
    assert_eq!(rig.click(at(350.0, 114.0), &mut draw), Some(2));
    let nothing = rig.idle(|ui| ui.segmented(ID, rect, &[], 0));
    assert_eq!(nothing, None);
}

#[test]
fn a_disabled_action_button_cannot_be_pressed_and_a_primary_one_is_lit() {
    let mut rig = Rig::new();
    let rect = Rect::new(50.0, 50.0, 120.0, 32.0);
    let enabled = |ui: &mut Ui| ui.action_button(ID, rect, "Export", ButtonKind::Primary, true);
    rig.idle(enabled);
    assert!(rig.click(at(100.0, 66.0), enabled).clicked);
    let disabled = |ui: &mut Ui| ui.action_button(ID, rect, "Export", ButtonKind::Primary, false);
    rig.idle(disabled);
    assert!(!rig.click(at(100.0, 66.0), disabled).clicked);
    let (_, lit) = rig.frame(&[], enabled);
    let (_, plain) = rig.frame(&[], |ui| {
        ui.action_button(ID, rect, "Export", ButtonKind::Plain, true)
    });
    let gradient = |scene: &purloom_gfx::Scene| {
        scene.commands().iter().find_map(|command| match command {
            Command::Gradient { top, bottom, .. } => Some((*top, *bottom)),
            _ => None,
        })
    };
    let luma = |color: Color| 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    let ((lit_top, lit_bottom), (plain_top, _)) =
        (gradient(&lit).unwrap(), gradient(&plain).unwrap());
    assert_ne!(lit_top, plain_top);
    let near = |a: f32, b: f32| (a - b).abs() < 0.2;
    assert!(
        near(lit_bottom.r, ACCENT_PRIMARY.r)
            && near(lit_bottom.g, ACCENT_PRIMARY.g)
            && near(lit_bottom.b, ACCENT_PRIMARY.b)
    );
    assert!(
        near(lit_top.r, ACCENT_PRIMARY.r)
            && near(lit_top.g, ACCENT_PRIMARY.g)
            && near(lit_top.b, ACCENT_PRIMARY.b)
    );
    assert!((luma(plain_top) - luma(lit_top)).abs() > 0.5);
    assert!(lit.commands().iter().any(
        |command| matches!(command, Command::Mask { color, .. } if *color == TEXT_ON_PRIMARY)
    ));
    assert!(plain
        .commands()
        .iter()
        .any(|command| matches!(command, Command::Mask { color, .. } if *color == TEXT_PRIMARY)));
}

#[test]
fn a_selected_button_takes_the_selection_colour_and_a_primary_one_the_primary_colour() {
    let mut rig = Rig::new();
    let rect = Rect::new(50.0, 50.0, 120.0, 32.0);
    let mut gradient_of = |kind: ButtonKind| {
        let (_, scene) = rig.frame(&[], |ui| ui.action_button(ID, rect, "Tab", kind, true));
        scene
            .commands()
            .iter()
            .find_map(|command| match command {
                Command::Gradient { top, bottom, .. } => Some((*top, *bottom)),
                _ => None,
            })
            .unwrap()
    };
    let ((primary_top, primary_bottom), (selected_top, selected_bottom)) = (
        gradient_of(ButtonKind::Primary),
        gradient_of(ButtonKind::Selected),
    );
    let near = |a: f32, b: f32| (a - b).abs() < 0.2;
    assert_eq!(primary_bottom, ACCENT_PRIMARY);
    assert_eq!(selected_bottom, ACCENT_SELECTION);
    assert!(
        near(primary_top.r, ACCENT_PRIMARY.r)
            && near(primary_top.g, ACCENT_PRIMARY.g)
            && near(primary_top.b, ACCENT_PRIMARY.b)
    );
    assert!(
        near(selected_top.r, ACCENT_SELECTION.r)
            && near(selected_top.g, ACCENT_SELECTION.g)
            && near(selected_top.b, ACCENT_SELECTION.b)
    );
    assert_ne!(primary_top, selected_top);
    assert!(selected_top.b > selected_top.r + 0.4);
    assert!(primary_top.b < selected_top.b - 0.5);
}

#[test]
fn a_progress_bar_fills_from_the_left_and_a_sweep_moves_with_the_clock() {
    let mut rig = Rig::new();
    let track = Rect::new(10.0, 10.0, 200.0, 6.0);
    let fills = |rig: &mut Rig, fraction: Option<f32>| {
        let (_, scene) = rig.frame(&[], |ui| ui.progress_bar(track, fraction));
        let rects: Vec<Rect> = scene
            .commands()
            .iter()
            .filter_map(|command| match command {
                Command::Rect { rect, .. } | Command::Gradient { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        rects
    };
    let half = fills(&mut rig, Some(0.5));
    assert_eq!(half[1].width, 100.0);
    assert_eq!(fills(&mut rig, Some(2.0))[1].width, 200.0);
    assert_eq!(fills(&mut rig, Some(-1.0)).len(), 1);
    assert_eq!(fills(&mut rig, Some(f32::NAN)).len(), 1);
    let first = fills(&mut rig, None);
    let mut later = first.clone();
    for _ in 0..30 {
        later = fills(&mut rig, None);
        if later != first {
            break;
        }
    }
    assert_ne!(first, later);
    for rect in later {
        assert!(rect.x >= track.x && rect.right() <= track.right() + 0.01);
    }
    assert!(fills(&mut rig, Some(0.5)).len() == 2);
    rig.frame(&[], |ui| {
        ui.progress_bar(Rect::new(0.0, 0.0, 0.0, 0.0), None)
    });
}

#[test]
fn a_horizontal_meter_stays_inside_its_rectangle_for_any_level() {
    let mut rig = Rig::new();
    let area = Rect::new(20.0, 20.0, 120.0, 12.0);
    for levels in [
        [-90.0, -90.0],
        [-6.0, 0.0],
        [3.0, 6.0],
        [f32::NAN, f32::INFINITY],
        [f32::NEG_INFINITY, 40.0],
    ] {
        let (_, scene) = rig.frame(&[], |ui| ui.hmeter(area, levels));
        for command in scene.commands() {
            if let Command::Rect { rect, .. } = command {
                assert!(
                    rect.x >= area.x - 0.01 && rect.right() <= area.right() + 0.01,
                    "{levels:?}"
                );
                assert!(rect.y >= area.y - 0.01 && rect.bottom() <= area.bottom() + 0.01);
            }
        }
    }
}

#[test]
fn a_paragraph_wraps_to_its_width_and_reports_the_height_it_needs() {
    let mut system = TextSystem::bundled();
    let mut rig = Rig::new();
    let short = rig.idle(|ui| ui.paragraph_height(300.0, "Short", TEXT_13));
    assert_eq!(short, TEXT_13.line_height);
    let long =
        "This sentence is long enough that it has to wrap onto a second line in a narrow box.";
    let wrapped = rig.idle(|ui| ui.paragraph_height(120.0, long, TEXT_13));
    assert!(wrapped >= 2.0 * TEXT_13.line_height);
    let lines = rig.idle(|ui| ui.paragraph_height(300.0, "one\ntwo\nthree", TEXT_13));
    assert_eq!(lines, 3.0 * TEXT_13.line_height);
    assert!(system.layout("x", TEXT_13, None).width() > 0.0);
    rig.frame(&[], |ui| {
        ui.paragraph(
            Rect::new(0.0, 0.0, 0.0, 10.0),
            long,
            TEXT_13,
            ACCENT_SELECTION,
        );
        ui.paragraph(
            Rect::new(0.0, 0.0, 100.0, f32::NAN),
            long,
            TEXT_13,
            ACCENT_SELECTION,
        );
        ui.paragraph_height(f32::NAN, long, TEXT_13);
    });
}

#[test]
fn a_lit_icon_button_differs_from_a_plain_one_and_a_disabled_tile_takes_no_clicks() {
    let mut rig = Rig::new();
    let rect = Rect::new(30.0, 30.0, 36.0, 36.0);
    let gradient = |scene: &purloom_gfx::Scene| {
        scene.commands().iter().find_map(|command| match command {
            Command::Gradient { top, bottom, .. } => Some((*top, *bottom)),
            _ => None,
        })
    };
    let (_, on) = rig.frame(&[], |ui| {
        ui.icon_toggle(ID, rect, Icon::Loop, true);
    });
    let (_, off) = rig.frame(&[], |ui| {
        ui.icon_toggle(ID, rect, Icon::Loop, false);
    });
    assert_ne!(gradient(&on), gradient(&off));
    let mut drawn = Vec::new();
    for icon in [Icon::Undo, Icon::Redo, Icon::Loop] {
        let (_, scene) = rig.frame(&[], |ui| {
            ui.icon_button(ID, rect, icon);
        });
        let paths: Vec<_> = scene
            .commands()
            .iter()
            .filter(|c| matches!(c, Command::Path { .. }))
            .cloned()
            .collect();
        let [Command::Path {
            path,
            fill: None,
            stroke: Some(style),
        }] = paths.as_slice()
        else {
            panic!("{icon:?}: expected a stroked vector path, got {paths:?}");
        };
        assert_eq!(style.color, TEXT_PRIMARY, "{icon:?}");
        let bounds = paths[0].bounds(1.0).expect("icon path bounds");
        assert!(
            bounds.x >= rect.x
                && bounds.y >= rect.y
                && bounds.right() <= rect.right()
                && bounds.bottom() <= rect.bottom(),
            "{icon:?}: {bounds:?} outside {rect:?}"
        );
        let curves = path
            .verbs()
            .iter()
            .filter(|verb| matches!(verb, PathVerb::QuadTo(..) | PathVerb::CubicTo(..)))
            .count();
        let segments = path
            .verbs()
            .iter()
            .filter(|verb| matches!(verb, PathVerb::LineTo(..)))
            .count();
        assert!(
            curves >= 1 && segments >= 2,
            "{icon:?}: ({curves}, {segments})"
        );
        assert!(!drawn.contains(&paths), "{icon:?} duplicates another icon");
        drawn.push(paths);
    }
    let draw = |ui: &mut Ui| ui.icon_disabled(rect, Icon::Play);
    rig.idle(draw);
    rig.frame(&tap(48.0, 48.0), draw);
    assert_eq!(rig.ui.focused(), None);
}
