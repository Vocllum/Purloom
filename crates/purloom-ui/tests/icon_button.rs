use std::sync::Arc;

use purloom_gfx::{Color, Command, Mask, Point, Rect, Scene};
use purloom_ui::theme::{RADIUS_MARK, TEXT_15, TEXT_PRIMARY};
use purloom_ui::Icon::{self, *};
use purloom_ui::{Event, Modifiers, TextSystem, WidgetId};

mod widget_rig;
use widget_rig::Rig;

const AREA: Rect = Rect::new(10.0, 10.0, 28.0, 28.0);
const CENTER: Point = Point::new(24.0, 24.0);
const ID: WidgetId = WidgetId::new("icon");
const GLYPHS: [(Icon, &str); 5] = [
    (Play, "\u{25B6}"),
    (ArrowUp, "\u{2191}"),
    (ArrowDown, "\u{2193}"),
    (ArrowLeft, "\u{2190}"),
    (ArrowRight, "\u{2192}"),
];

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

fn line(from: (f32, f32), to: (f32, f32)) -> Command {
    Command::Line {
        from: Point::new(from.0, from.1),
        to: Point::new(to.0, to.1),
        width: 2.0,
        color: TEXT_PRIMARY,
    }
}

fn square(y: f32) -> Command {
    Command::Rect {
        rect: Rect::new(18.0, y, 12.0, 12.0),
        radius: RADIUS_MARK,
        color: TEXT_PRIMARY,
    }
}

fn shaped(text: &mut TextSystem, glyph: &str) -> Arc<Mask> {
    let layout = text.layout(glyph, TEXT_15, None);
    assert_eq!(layout.missing_glyphs(), 0, "{glyph}");
    let mut scene = Scene::new(40, 40, Color::rgb(0, 0, 0));
    text.draw(&mut scene, &layout, Point::new(0.0, 0.0), TEXT_PRIMARY);
    match scene.commands() {
        [Command::Mask { mask, .. }] => mask.clone(),
        other => panic!("{glyph}: {other:?}"),
    }
}

#[test]
fn the_shapes_are_a_12_pixel_square_and_2_pixel_lines_centred_in_the_text_colour() {
    let across = line((19.0, 24.0), (29.0, 24.0));
    assert_eq!(show(AREA, Minus, false).1, [across.clone()]);
    assert_eq!(
        show(AREA, Plus, false).1,
        [across, line((24.0, 19.0), (24.0, 29.0))]
    );
    assert_eq!(
        show(AREA, Close, false).1,
        [
            line((19.0, 19.0), (29.0, 29.0)),
            line((19.0, 29.0), (29.0, 19.0))
        ]
    );
    assert_eq!(show(AREA, Stop, false).1, [square(18.0)]);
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
                    for shape in shapes {
                        let ink = match shape {
                            Command::Rect { rect, .. } => rect,
                            Command::Line {
                                from, to, width, ..
                            } => Rect::new(
                                from.x.min(to.x) - width / 2.0,
                                from.y.min(to.y) - width / 2.0,
                                (to.x - from.x).abs() + width,
                                (to.y - from.y).abs() + width,
                            ),
                            other => panic!("{icon:?}: {other:?}"),
                        };
                        let inside = ink.x >= button.x
                            && ink.y >= button.y
                            && ink.right() <= button.right()
                            && ink.bottom() <= button.bottom();
                        assert!(inside, "{icon:?} {pressed} in {button:?}: {ink:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn every_glyph_icon_is_its_own_character_of_the_bundled_font_centred_on_the_button() {
    let mut text = TextSystem::bundled();
    let mut shown: Vec<Arc<Mask>> = Vec::new();
    for (icon, glyph) in GLYPHS {
        let expected = shaped(&mut text, glyph);
        let commands = show(AREA, icon, false).1;
        let [Command::Mask { x, y, mask, color }] = commands.as_slice() else {
            panic!("{icon:?}: {commands:?}");
        };
        assert_eq!((mask, *color), (&expected, TEXT_PRIMARY), "{icon:?}");
        let dx = *x as f32 + mask.width() as f32 / 2.0 - CENTER.x;
        let dy = *y as f32 + mask.height() as f32 / 2.0 - CENTER.y;
        assert!(dx.abs() <= 1.5 && dy.abs() <= 1.5, "{icon:?}: {dx} {dy}");
        assert!(!shown.contains(&expected), "{icon:?} looks like another");
        shown.push(expected);
    }
}

#[test]
fn pressing_moves_the_icon_down_by_exactly_one_pixel() {
    assert_eq!(show(AREA, Stop, false).1, [square(18.0)]);
    assert_eq!(show(AREA, Stop, true).1, [square(19.0)]);
    let origin = |pressed| match show(AREA, Play, pressed).1.as_slice() {
        [Command::Mask { x, y, .. }] => (*x, *y),
        other => panic!("{other:?}"),
    };
    let (rest, held) = (origin(false), origin(true));
    assert_eq!(held, (rest.0, rest.1 + 1));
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
