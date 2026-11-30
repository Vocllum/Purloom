use purloom_gfx::{Command, LineCapStyle, LineJoinStyle, PathVerb, Point, Rect};
use purloom_ui::theme::TEXT_PRIMARY;
use purloom_ui::Icon::{self, *};
use purloom_ui::{Event, Modifiers, WidgetId};

mod widget_rig;
use widget_rig::Rig;

const AREA: Rect = Rect::new(10.0, 10.0, 28.0, 28.0);
const CENTER: Point = Point::new(24.0, 24.0);
const ICON_SQUARE: Rect = Rect::new(18.0, 18.0, 12.0, 12.0);
const ID: WidgetId = WidgetId::new("icon");
const DIRECTIONAL: [Icon; 5] = [Play, ArrowUp, ArrowDown, ArrowLeft, ArrowRight];

fn show(area: Rect, icon: Icon, pressed: bool) -> (Rect, Vec<Command>) {
    let mut rig = Rig::new(|x| Point::new(x, 0.0));
    rig.play("", |ui| ui.icon_button(ID, area, icon));
    let press = Event::PointerPressed {
        at: area.center(),
        modifiers: Modifiers::default(),
    };
    let input = if pressed { vec![press] } else { vec![] };
    rig.play_events(&input, |ui| ui.icon_button(ID, area, icon));
    let at = rig
        .commands
        .iter()
        .position(|command| matches!(command, Command::Gradient { .. }))
        .expect("the raised background");
    let Command::Gradient { rect, .. } = &rig.commands[at] else {
        unreachable!()
    };
    let border = rig.commands[at..]
        .iter()
        .position(|command| matches!(command, Command::Outline { .. }))
        .expect("the hairline border")
        + at;
    (*rect, rig.commands[border + 1..].to_vec())
}

fn union_bounds(commands: &[Command]) -> Rect {
    commands
        .iter()
        .map(|command| command.bounds(1.0).expect("drawable icon command"))
        .reduce(Rect::union)
        .expect("at least one icon command")
}

fn inside(inner: Rect, outer: Rect, tol: f32) -> bool {
    inner.x >= outer.x - tol
        && inner.y >= outer.y - tol
        && inner.right() <= outer.right() + tol
        && inner.bottom() <= outer.bottom() + tol
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1.0e-3
}

fn near_point(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1.0e-4 && (a.y - b.y).abs() < 1.0e-4
}

fn assert_shifted_down_1px(rest: &[Command], held: &[Command], icon: Icon) {
    assert!(!rest.is_empty(), "{icon:?} emitted no commands");
    assert_eq!(rest.len(), held.len(), "{icon:?} command count changed");
    for (before, after) in rest.iter().zip(held) {
        let (
            Command::Path {
                path: p0,
                fill: f0,
                stroke: s0,
            },
            Command::Path {
                path: p1,
                fill: f1,
                stroke: s1,
            },
        ) = (before, after)
        else {
            panic!("{icon:?}: expected vector paths, got {before:?} -> {after:?}");
        };
        assert_eq!(f0, f1, "{icon:?} fill changed");
        assert_eq!(s0, s1, "{icon:?} stroke changed");
        assert_eq!(p0.verbs().len(), p1.verbs().len(), "{icon:?} verb count");
        let shift = |p: Point| Point::new(p.x, p.y + 1.0);
        for (v0, v1) in p0.verbs().iter().zip(p1.verbs()) {
            match (*v0, *v1) {
                (PathVerb::MoveTo(a), PathVerb::MoveTo(b))
                | (PathVerb::LineTo(a), PathVerb::LineTo(b)) => {
                    assert!(near_point(shift(a), b), "{icon:?}: {a:?} -> {b:?}");
                }
                (PathVerb::QuadTo(c0, a), PathVerb::QuadTo(c1, b)) => {
                    assert!(near_point(shift(c0), c1), "{icon:?}: {c0:?} -> {c1:?}");
                    assert!(near_point(shift(a), b), "{icon:?}: {a:?} -> {b:?}");
                }
                (PathVerb::CubicTo(c0, d0, a), PathVerb::CubicTo(c1, d1, b)) => {
                    assert!(near_point(shift(c0), c1), "{icon:?}: {c0:?} -> {c1:?}");
                    assert!(near_point(shift(d0), d1), "{icon:?}: {d0:?} -> {d1:?}");
                    assert!(near_point(shift(a), b), "{icon:?}: {a:?} -> {b:?}");
                }
                (PathVerb::Close, PathVerb::Close) => {}
                other => panic!("{icon:?}: mismatched verbs {other:?}"),
            }
        }
    }
}

#[test]
fn the_shapes_are_a_12_pixel_square_and_2_pixel_lines_centred_in_the_text_colour() {
    let minus = show(AREA, Minus, false).1;
    let [Command::Path {
        path: minus_path,
        fill: None,
        stroke: Some(minus_stroke),
    }] = minus.as_slice()
    else {
        panic!("Minus: {minus:?}");
    };
    assert_eq!(minus_stroke.color, TEXT_PRIMARY);
    assert_eq!(minus_stroke.cap, LineCapStyle::Round);
    assert_eq!(minus_stroke.join, LineJoinStyle::Round);
    assert!(minus_stroke.width >= 1.1);
    let [PathVerb::MoveTo(a), PathVerb::LineTo(b)] = minus_path.verbs() else {
        panic!("Minus verbs: {:?}", minus_path.verbs());
    };
    assert!(near(a.y, CENTER.y) && near(b.y, CENTER.y));
    assert!(near((a.x + b.x) / 2.0, CENTER.x) && (b.x - a.x).abs() > 4.0);
    assert!(inside(union_bounds(&minus), ICON_SQUARE, 1.0e-3));

    let plus = show(AREA, Plus, false).1;
    let [Command::Path {
        path: plus_path,
        fill: None,
        stroke: Some(plus_stroke),
    }] = plus.as_slice()
    else {
        panic!("Plus: {plus:?}");
    };
    assert_eq!(plus_stroke.color, TEXT_PRIMARY);
    assert_eq!(plus_stroke.cap, LineCapStyle::Round);
    assert_eq!(plus_stroke.join, LineJoinStyle::Round);
    let [PathVerb::MoveTo(h0), PathVerb::LineTo(h1), PathVerb::MoveTo(v0), PathVerb::LineTo(v1)] =
        plus_path.verbs()
    else {
        panic!("Plus verbs: {:?}", plus_path.verbs());
    };
    assert!(near(h0.y, CENTER.y) && near(h1.y, CENTER.y));
    assert!(near(v0.x, CENTER.x) && near(v1.x, CENTER.x));
    assert!(near((h0.x + h1.x) / 2.0, CENTER.x) && near((v0.y + v1.y) / 2.0, CENTER.y));
    assert!(near((h1.x - h0.x).abs(), (v1.y - v0.y).abs()));
    assert!(inside(union_bounds(&plus), ICON_SQUARE, 1.0e-3));

    let close = show(AREA, Close, false).1;
    let [Command::Path {
        path: close_path,
        fill: None,
        stroke: Some(close_stroke),
    }] = close.as_slice()
    else {
        panic!("Close: {close:?}");
    };
    assert_eq!(close_stroke.color, TEXT_PRIMARY);
    assert_eq!(close_stroke.cap, LineCapStyle::Round);
    assert_eq!(close_stroke.join, LineJoinStyle::Round);
    let [PathVerb::MoveTo(a0), PathVerb::LineTo(a1), PathVerb::MoveTo(b0), PathVerb::LineTo(b1)] =
        close_path.verbs()
    else {
        panic!("Close verbs: {:?}", close_path.verbs());
    };
    assert!(a0.x < a1.x && a0.y < a1.y);
    assert!(b0.x > b1.x && b0.y < b1.y);
    assert!(near((a0.x + a1.x) / 2.0, CENTER.x) && near((a0.y + a1.y) / 2.0, CENTER.y));
    assert!(near((b0.x + b1.x) / 2.0, CENTER.x) && near((b0.y + b1.y) / 2.0, CENTER.y));
    assert!(inside(union_bounds(&close), ICON_SQUARE, 1.0e-3));

    let stop = show(AREA, Stop, false).1;
    let [Command::Path {
        path: stop_path,
        fill: Some(stop_fill),
        stroke: None,
    }] = stop.as_slice()
    else {
        panic!("Stop: {stop:?}");
    };
    assert_eq!(*stop_fill, TEXT_PRIMARY);
    assert_eq!(stop_path.verbs().last(), Some(&PathVerb::Close));
    let stop_bounds = union_bounds(&stop);
    assert!(inside(stop_bounds, ICON_SQUARE, 1.0e-3));
    assert!(near(stop_bounds.width, stop_bounds.height) && stop_bounds.width > 4.0);
    assert!(near_point(stop_bounds.center(), CENTER));
}

#[test]
fn a_shape_stays_inside_the_button_for_odd_and_even_sizes_origins_and_states() {
    let sizes = [
        1.0, 2.0, 3.0, 5.0, 6.0, 7.0, 8.0, 11.0, 12.0, 13.0, 14.0, 15.0, 27.0, 28.0,
    ];
    for (x, y) in [(10.0, 10.0), (10.5, 10.5), (-20.0, -20.0)] {
        for (width, height) in sizes
            .iter()
            .flat_map(|&w| sizes.iter().map(move |&h| (w, h)))
        {
            for icon in [Stop, Plus, Minus, Close] {
                for pressed in [false, true] {
                    let area = Rect::new(x, y, width, height);
                    let (button, shapes) = show(area, icon, pressed);
                    assert!(!shapes.is_empty(), "{icon:?} {pressed} in {button:?}");
                    for shape in shapes {
                        let Command::Path { path, fill, stroke } = &shape else {
                            panic!("{icon:?}: {shape:?}");
                        };
                        assert!(fill.is_some() || stroke.is_some(), "{icon:?}: {shape:?}");
                        let raw = path.bounds().expect("non-empty icon path");
                        assert!(
                            inside(raw, button, 1.0e-3),
                            "{icon:?} {pressed} raw path in {button:?}: {raw:?}"
                        );
                        if fill.is_some() || (button.width >= 3.0 && button.height >= 3.0) {
                            let ink = shape.bounds(1.0).expect("non-empty icon bounds");
                            assert!(
                                inside(ink, button, 1.0e-3),
                                "{icon:?} {pressed} stroked ink in {button:?}: {ink:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn every_glyph_icon_is_its_own_character_of_the_bundled_font_centred_on_the_button() {
    let mut shown: Vec<Vec<Command>> = Vec::new();
    for icon in DIRECTIONAL {
        let commands = show(AREA, icon, false).1;
        assert!(!commands.is_empty(), "{icon:?}");
        for command in &commands {
            let Command::Path { fill, stroke, .. } = command else {
                panic!("{icon:?}: expected vector path, got {command:?}");
            };
            assert!(fill.is_some() || stroke.is_some(), "{icon:?}: {command:?}");
            if let Some(color) = fill {
                assert_eq!(*color, TEXT_PRIMARY, "{icon:?}");
            }
            if let Some(style) = stroke {
                assert_eq!(style.color, TEXT_PRIMARY, "{icon:?}");
            }
            if icon == Play {
                assert_eq!(*fill, Some(TEXT_PRIMARY), "Play should be filled");
            } else {
                assert!(fill.is_none() && stroke.is_some(), "{icon:?} is stroked");
            }
        }
        let bounds = union_bounds(&commands);
        assert!(
            inside(bounds, ICON_SQUARE, 1.0e-3),
            "{icon:?} leaves 12px icon square: {bounds:?}"
        );
        let dx = bounds.center().x - CENTER.x;
        let dy = bounds.center().y - CENTER.y;
        assert!(dx.abs() <= 1.5 && dy.abs() <= 1.5, "{icon:?}: {dx} {dy}");
        assert!(!shown.contains(&commands), "{icon:?} looks like another");
        shown.push(commands);
    }
}

#[test]
fn pressing_moves_the_icon_down_by_exactly_one_pixel() {
    for icon in [
        Stop, Play, Plus, Minus, Close, ArrowUp, ArrowDown, ArrowLeft, ArrowRight,
    ] {
        let rest = show(AREA, icon, false).1;
        let held = show(AREA, icon, true).1;
        assert_shifted_down_1px(&rest, &held, icon);
    }
}

#[test]
fn an_icon_button_answers_and_looks_like_a_button_under_every_gesture() {
    let (mut buttons, mut icons) = (
        Rig::new(|x| Point::new(x, 24.0)),
        Rig::new(|x| Point::new(x, 24.0)),
    );
    let script = [
        "",
        "move24",
        "",
        "down24",
        "up24",
        "down24 lose",
        "down24 up24",
    ];
    for frame in script {
        let by_button = buttons.play(frame, |ui| ui.button(ID, AREA, ""));
        let by_icon = icons.play(frame, |ui| ui.icon_button(ID, AREA, Plus));
        assert_eq!(by_icon, by_button, "{frame}");
        assert_eq!(icons.commands[..2], buttons.commands[..2], "{frame}");
    }
}
