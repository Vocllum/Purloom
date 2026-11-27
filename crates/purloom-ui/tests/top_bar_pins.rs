mod chrome_rig;
mod pin_rig;

use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_PLAYHEAD, MENU_STRIP_HEIGHT, RADIUS_CONTROL, SURFACE_PANEL, TEXT_10, TEXT_12,
    TEXT_DISABLED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use purloom_ui::views::{pin_capacity, PinAction, PinGlyph, ShellAction};
use purloom_ui::{Align, Event, Key, Modifiers, TextSystem, Ui};

use chrome_rig::at;
use pin_rig::{
    cell, center, defaults, faces, masks_in, numbered, pin_actions, strip_area, title_cell,
    titles_right, Bar, CELL, STEP,
};

const LONG: &str = "A project with a very long name that has to be cut with an ellipsis";

fn standalone(width: u32, draw: impl FnOnce(&mut Ui)) -> Vec<Command> {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(width, 400, 0.0, &[]);
    draw(&mut ui);
    ui.end_frame().commands().to_vec()
}

fn tinted(scene: &Scene, area: Rect, color: purloom_gfx::Color) -> Vec<Command> {
    masks_in(scene, area)
        .into_iter()
        .filter(|command| matches!(command, Command::Mask { color: c, .. } if *c == color))
        .collect()
}

fn span(commands: &[Command]) -> Option<(f32, f32)> {
    let edges = commands.iter().filter_map(|command| match command {
        Command::Mask { x, mask, .. } => Some((*x as f32, (*x + mask.width() as i32) as f32)),
        _ => None,
    });
    edges.fold(None, |seen, (left, right)| match seen {
        None => Some((left, right)),
        Some((a, b)) => Some((a.min(left), b.max(right))),
    })
}

#[test]
fn the_capacity_table_of_the_contract_holds() {
    let rows = [
        (1280.0, 195.0, true, 6, 6),
        (640.0, 195.0, true, 6, 6),
        (640.0, 195.0, true, 11, 11),
        (640.0, 195.0, true, 12, 10),
        (640.0, 195.0, false, 14, 14),
        (640.0, 195.0, false, 15, 15),
        (640.0, 195.0, false, 16, 14),
        (658.0, 195.0, true, 12, 10),
        (659.0, 195.0, true, 12, 12),
        (659.0, 196.0, true, 12, 10),
        (634.0, 195.0, false, 16, 13),
        (635.0, 195.0, false, 16, 14),
        (635.0, 196.0, false, 16, 13),
        (1280.0, 195.0, true, 34, 34),
        (1280.0, 195.0, true, 35, 33),
        (640.0, 195.0, true, 0, 0),
        (640.0, 195.0, false, 0, 0),
        (200.0, 195.0, true, 3, 0),
        (f32::NAN, 195.0, true, 3, 0),
        (-1.0e9, 195.0, false, 3, 0),
        (f32::INFINITY, 195.0, true, 24, 24),
    ];
    for (width, titles, project, total, shown) in rows {
        assert_eq!(
            pin_capacity(width, titles, project, total),
            shown,
            "{width} {titles} {project} {total}"
        );
    }
}

#[test]
fn the_capacity_grows_by_one_per_28_pixels_and_never_exceeds_the_total() {
    for project in [false, true] {
        let mut last = 0;
        for width in 300..1500 {
            let shown = pin_capacity(width as f32, 195.0, project, 24);
            assert!(shown <= 24 && shown >= last, "{width} {project}");
            assert!(shown <= last + 2, "{width} {project}");
            last = shown;
        }
        assert_eq!(last, 24);
    }
}

#[test]
fn the_six_defaults_sit_in_a_row_at_both_window_widths() {
    for width in [640.0, 1280.0] {
        let mut bar = Bar::new(width, defaults());
        let scene = bar.idle();
        let seen: Vec<Rect> = faces(&scene).iter().map(|face| face.0).collect();
        let wanted: Vec<Rect> = (0..6).map(|index| cell(width, 6, index)).collect();
        assert_eq!(seen, wanted, "{width}");
        let last = wanted[5];
        assert_eq!(last.right(), width - 12.0, "{width}");
        assert_eq!(wanted[1].x - wanted[0].right(), STEP - CELL);
        assert!(last.bottom() < MENU_STRIP_HEIGHT - 1.0);
    }
}

#[test]
fn the_minimum_window_holds_eleven_buttons_and_ten_beside_more_when_there_are_twelve() {
    let mut bar = Bar::new(640.0, numbered(11));
    let seen = faces(&bar.idle());
    assert_eq!(seen.len(), 11);
    assert_eq!(seen[0].0, cell(640.0, 11, 0));
    let mut crowded = Bar::new(640.0, numbered(12));
    let seen = faces(&crowded.idle());
    assert_eq!(seen.len(), 11);
    assert_eq!(seen[10].0, cell(640.0, 11, 10));
    assert_eq!(
        pin_actions(&crowded.click_cell(11, 9)),
        vec![PinAction::Run(9)]
    );
    assert!(pin_actions(&crowded.click_cell(11, 10)).is_empty());
}

#[test]
fn the_project_name_sits_between_the_titles_and_the_pins_and_touches_neither() {
    let titles = titles_right();
    for width in [640.0, 1280.0] {
        for project in ["Song", LONG] {
            for dirty in [false, true] {
                for total in [1, 6, 11] {
                    let mut bar = Bar::new(width, numbered(total));
                    bar.config.project = project;
                    bar.config.dirty = dirty;
                    let scene = bar.idle();
                    let pins_left = cell(width, total, 0).x;
                    let name = tinted(&scene, strip_area(width), TEXT_SECONDARY);
                    let (left, right) = span(&name).expect("the project name is drawn");
                    let seen = format!("{width} {project} {dirty} {total}");
                    assert!(left >= titles + 12.0, "{seen}: {left}");
                    assert!(right <= pins_left - 12.0, "{seen}: {right}");
                    let dots: Vec<_> = scene
                        .commands()
                        .iter()
                        .filter_map(|command| match command {
                            Command::Circle {
                                center,
                                radius,
                                color,
                            } if *color == ACCENT_PLAYHEAD => Some((center.x, *radius)),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(dots.len(), usize::from(dirty), "{seen}");
                    for (x, radius) in dots {
                        assert!(x - radius >= titles, "{seen}: {x}");
                        assert!(x + radius <= left, "{seen}: {x}");
                    }
                }
            }
        }
    }
}

#[test]
fn without_pins_the_name_keeps_its_old_share_and_inset() {
    for width in [640.0_f32, 1280.0] {
        let mut bar = Bar::new(width, Vec::new());
        bar.config.dirty = true;
        let scene = bar.idle();
        let share = (width * 0.4).floor();
        let area = Rect::new(width - share + 16.0, 0.0, share - 32.0, MENU_STRIP_HEIGHT);
        let expected = standalone(width as u32, |ui| {
            ui.label(area, "Song", TEXT_12.medium(), TEXT_SECONDARY, Align::End)
        });
        let expected: Vec<_> = expected
            .into_iter()
            .filter(|command| matches!(command, Command::Mask { .. }))
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(tinted(&scene, strip_area(width), TEXT_SECONDARY), expected);
        let text = TextSystem::bundled()
            .truncated("Song", TEXT_12.medium(), area.width)
            .width();
        let dot = Command::Circle {
            center: Point::new(area.right() - text - 12.0 + 3.5, 15.0),
            radius: 3.5,
            color: ACCENT_PLAYHEAD,
        };
        assert!(scene.commands().contains(&dot), "{width}");
        assert!(faces(&scene).is_empty());
    }
}

#[test]
fn a_click_on_a_direct_button_reports_run_with_its_index() {
    for width in [640.0, 1280.0] {
        let mut bar = Bar::new(width, defaults());
        for index in 0..6 {
            let actions = bar.click_cell(6, index);
            assert_eq!(
                actions,
                vec![ShellAction::Pin(PinAction::Run(index))],
                "{width} {index}"
            );
        }
    }
}

#[test]
fn a_click_beside_or_between_the_buttons_does_nothing() {
    let mut bar = Bar::new(1280.0, defaults());
    let first = cell(1280.0, 6, 0);
    let last = cell(1280.0, 6, 5);
    for (x, y) in [
        (first.right() + 2.0, 15.0),
        (first.x - 2.0, 15.0),
        (last.right() + 2.0, 15.0),
        (first.x + 5.0, 1.0),
        (first.x + 5.0, 28.0),
    ] {
        assert!(pin_actions(&bar.click(x, y)).is_empty(), "{x} {y}");
    }
}

#[test]
fn a_grey_button_ignores_a_click_and_a_right_click_reports_the_menu_for_every_button() {
    let mut bar = Bar::new(1280.0, defaults());
    bar.config.pins[1].enabled = false;
    bar.config.pins[4].enabled = false;
    bar.idle();
    for index in 0..6 {
        let rect = cell(1280.0, 6, index);
        let (x, y) = center(rect);
        let enabled = bar.config.pins[index].enabled;
        let clicked = pin_actions(&bar.click(x, y));
        let expected = if enabled {
            vec![PinAction::Run(index)]
        } else {
            Vec::new()
        };
        assert_eq!(clicked, expected, "{index}");
        let menu = pin_actions(&bar.right_click(x, y));
        assert_eq!(
            menu,
            vec![PinAction::Menu {
                index,
                anchor: rect
            }],
            "{index}"
        );
    }
}

#[test]
fn a_button_that_has_only_just_appeared_ignores_a_press_in_its_first_frame() {
    let mut bar = Bar::unprimed(1280.0, defaults());
    let (x, y) = center(cell(1280.0, 6, 2));
    let tap = [
        Event::PointerMoved(at(x, y)),
        Event::PointerPressed {
            at: at(x, y),
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: at(x, y) },
    ];
    assert!(pin_actions(&bar.frame(&tap).0.actions).is_empty());
    assert_eq!(
        pin_actions(&bar.click(x, y)),
        vec![PinAction::Run(2)],
        "the second press works"
    );
}

#[test]
fn a_toggle_that_is_on_is_lit_and_one_that_is_off_looks_like_a_plain_button() {
    let mut bar = Bar::new(640.0, numbered(3));
    bar.config.pins[1].on = Some(false);
    bar.config.pins[2].on = Some(true);
    let seen = faces(&bar.idle());
    assert_eq!(seen.len(), 3);
    assert_eq!((seen[0].1, seen[0].2), (seen[1].1, seen[1].2));
    assert_ne!(seen[1].1, seen[2].1);
    assert_ne!(seen[1].2, seen[2].2);
}

#[test]
fn a_text_glyph_draws_its_letters_in_a_raised_face_and_a_grey_one_flat() {
    let rect = cell(640.0, 2, 0);
    let mut bar = Bar::new(640.0, numbered(2));
    bar.config.pins[0].glyph = PinGlyph::Text("Ab");
    bar.config.pins[1].glyph = PinGlyph::Text("Cd");
    bar.config.pins[1].enabled = false;
    let scene = bar.idle();
    let seen = faces(&scene);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, rect);
    let drawn = |rect: Rect, text: &str, color| {
        standalone(640, |ui| {
            ui.label(rect, text, TEXT_10.medium(), color, Align::Center)
        })
        .into_iter()
        .filter(|command| matches!(command, Command::Mask { .. }))
        .collect::<Vec<_>>()
    };
    let wanted = drawn(rect, "Ab", TEXT_PRIMARY);
    assert!(!wanted.is_empty());
    assert_eq!(tinted(&scene, rect, TEXT_PRIMARY), wanted);
    let grey = cell(640.0, 2, 1);
    let wanted = drawn(grey, "Cd", TEXT_DISABLED);
    assert!(!wanted.is_empty());
    assert_eq!(tinted(&scene, grey, TEXT_DISABLED), wanted);
    let flat = Command::Rect {
        rect: grey,
        radius: RADIUS_CONTROL,
        color: SURFACE_PANEL,
    };
    assert!(scene.commands().contains(&flat));
}

#[test]
fn a_grey_icon_button_is_flat_and_in_the_disabled_colour() {
    let mut bar = Bar::new(640.0, defaults());
    bar.config.pins[0].enabled = false;
    let scene = bar.idle();
    let rect = cell(640.0, 6, 0);
    assert_eq!(faces(&scene).len(), 5);
    let flat = Command::Rect {
        rect,
        radius: RADIUS_CONTROL,
        color: SURFACE_PANEL,
    };
    assert!(scene.commands().contains(&flat));
}

#[test]
fn a_press_on_a_pin_takes_the_focus_from_a_text_field_like_any_unkept_control() {
    let mut bar = Bar::new(1280.0, defaults());
    bar.config.transport = true;
    bar.idle();
    let tempo = (450.0, MENU_STRIP_HEIGHT + 26.0);
    bar.hover(tempo.0, tempo.1);
    for _ in 0..2 {
        bar.click(tempo.0, tempo.1);
    }
    assert!(bar.rig.ui.wants_keyboard(), "the tempo field has the focus");
    let actions = bar.click_cell(6, 0);
    assert!(!bar.rig.ui.wants_keyboard());
    assert_eq!(pin_actions(&actions), vec![PinAction::Run(0)]);
}

#[test]
fn the_title_menus_work_beside_the_pins_and_hide_them_while_open() {
    let mut bar = Bar::new(1280.0, defaults());
    let file = (24.0, 15.0);
    assert!(bar.click(file.0, file.1).is_empty());
    assert_eq!(bar.state.strip.open, Some(0));
    let (x, y) = center(cell(1280.0, 6, 0));
    let blocked = bar.click(x, y);
    assert!(pin_actions(&blocked).is_empty());
    assert_eq!(bar.state.strip.open, None);
    bar.click(file.0, file.1);
    let chosen = bar.click(48.0, MENU_STRIP_HEIGHT + 24.0 + 12.0);
    assert_eq!(chosen, vec![ShellAction::Menu { menu: 0, item: 1 }]);
    bar.click(file.0, file.1);
    assert_eq!(bar.state.strip.open, Some(0));
    let edit = title_cell(1);
    bar.frame(&[Event::PointerMoved(at(edit.x + 6.0, edit.y + 15.0))]);
    assert_eq!(bar.state.strip.open, Some(1));
    bar.key(Key::Escape);
    assert_eq!(bar.state.strip.open, None);
}

#[test]
fn hostile_window_widths_draw_finite_commands_and_never_panic() {
    for width in [0.0, 1.0, 59.0, 195.0, 330.0, 639.0, 853.5, 3840.0] {
        for pins in [Vec::new(), defaults(), numbered(24)] {
            let mut bar = Bar::unprimed(width, pins);
            bar.config.dirty = true;
            let scenes = vec![
                bar.frame(&[]).1,
                bar.hover(width - 20.0, 15.0),
                bar.hover(width / 2.0, 15.0),
            ];
            bar.click(width - 20.0, 15.0);
            bar.right_click(width - 20.0, 15.0);
            for scene in scenes {
                for command in scene.commands() {
                    let text = match command {
                        Command::Mask { color, .. } => format!("{color:?}"),
                        other => format!("{other:?}"),
                    };
                    assert!(!text.contains("NaN") && !text.contains("inf"), "{width}");
                }
            }
        }
    }
}
