use purloom_gfx::{Color, Command, PathVerb, Point, Rect};
use purloom_ui::theme::TEXT_PRIMARY;
use purloom_ui::{Icon, WidgetId};

mod widget_rig;
use widget_rig::Rig;

const ID: WidgetId = WidgetId::new("speaker");
const AREA: Rect = Rect::new(10.0, 10.0, 28.0, 28.0);
const CENTER: Point = Point::new(24.0, 24.0);

fn show(area: Rect, icon: Icon) -> (Rect, Vec<Command>) {
    let mut rig = Rig::new(|x| Point::new(x, 0.0));
    rig.play("", |ui| ui.icon_button(ID, area, icon));
    rig.play("", |ui| ui.icon_button(ID, area, icon));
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

fn ink(command: &Command) -> Color {
    match command {
        Command::Path {
            fill: Some(color),
            stroke: None,
            ..
        } => *color,
        Command::Path {
            fill: None,
            stroke: Some(style),
            ..
        } => style.color,
        Command::Path {
            fill: Some(color),
            stroke: Some(style),
            ..
        } => {
            assert_eq!(*color, style.color);
            *color
        }
        other => panic!("{other:?}"),
    }
}

fn reach(command: &Command) -> Rect {
    match command {
        Command::Path { .. } => command.bounds(1.0).expect("non-empty speaker path"),
        other => panic!("{other:?}"),
    }
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1.0e-4 && (a.y - b.y).abs() < 1.0e-4
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x - 1.0e-3
        && inner.y >= outer.y - 1.0e-3
        && inner.right() <= outer.right() + 1.0e-3
        && inner.bottom() <= outer.bottom() + 1.0e-3
}

#[test]
fn the_speaker_is_a_body_and_a_cone_with_two_waves_and_the_muted_one_has_a_cross_instead() {
    let (_, plain) = show(AREA, Icon::Speaker);
    let (_, muted) = show(AREA, Icon::SpeakerMuted);
    assert_ne!(plain, muted);
    let [body_plain, Command::Path {
        path: waves,
        fill: None,
        stroke: Some(_),
    }] = plain.as_slice()
    else {
        panic!("expected a speaker body and two waves: {plain:?}");
    };
    let [body_muted, Command::Path {
        path: cross,
        fill: None,
        stroke: Some(_),
    }] = muted.as_slice()
    else {
        panic!("expected a speaker body and a cross: {muted:?}");
    };
    assert_eq!(body_plain, body_muted);
    let Command::Path {
        path: body_path,
        fill: Some(_),
        stroke: None,
    } = body_plain
    else {
        panic!("expected a filled speaker body and cone: {body_plain:?}");
    };
    assert_eq!(body_path.verbs().last(), Some(&PathVerb::Close));
    assert!(body_path.verbs().len() >= 6);

    let [PathVerb::MoveTo(inner_start), PathVerb::QuadTo(inner_ctrl, inner_end), PathVerb::MoveTo(outer_start), PathVerb::QuadTo(outer_ctrl, outer_end)] =
        waves.verbs()
    else {
        panic!("expected two curved waves: {:?}", waves.verbs());
    };
    assert!(inner_ctrl.x > inner_start.x && outer_ctrl.x > inner_ctrl.x);
    assert!((outer_end.y - outer_start.y).abs() > (inner_end.y - inner_start.y).abs());

    let [PathVerb::MoveTo(top_left), PathVerb::LineTo(bottom_right), PathVerb::MoveTo(top_right), PathVerb::LineTo(bottom_left)] =
        cross.verbs()
    else {
        panic!("expected two crossing lines: {:?}", cross.verbs());
    };
    assert!(top_left.x < bottom_right.x && top_left.y < bottom_right.y);
    assert!(near(*bottom_left, Point::new(top_left.x, bottom_right.y)));
    assert!(near(*top_right, Point::new(bottom_right.x, top_left.y)));
    for command in plain.iter().chain(&muted) {
        assert_eq!(ink(command), TEXT_PRIMARY);
    }
}

#[test]
fn both_speakers_are_centred_on_the_button_within_its_12_pixel_square() {
    for icon in [Icon::Speaker, Icon::SpeakerMuted] {
        let (_, shapes) = show(AREA, icon);
        let boxes: Vec<Rect> = shapes.iter().map(reach).collect();
        let left = boxes.iter().map(|rect| rect.x).fold(f32::MAX, f32::min);
        let right = boxes
            .iter()
            .map(|rect| rect.right())
            .fold(f32::MIN, f32::max);
        let top = boxes.iter().map(|rect| rect.y).fold(f32::MAX, f32::min);
        let bottom = boxes
            .iter()
            .map(|rect| rect.bottom())
            .fold(f32::MIN, f32::max);
        assert!(left >= CENTER.x - 6.0 - 1.0e-3, "{icon:?} {left}");
        assert!(right <= CENTER.x + 6.0 + 1.0e-3, "{icon:?} {right}");
        assert!(top >= CENTER.y - 6.0 - 1.0e-3, "{icon:?} {top}");
        assert!(bottom <= CENTER.y + 6.0 + 1.0e-3, "{icon:?} {bottom}");
        assert!(
            ((left + right) / 2.0 - CENTER.x).abs() <= 1.0,
            "{icon:?} {left} {right}"
        );
        assert!(
            ((top + bottom) / 2.0 - CENTER.y).abs() <= 1.0,
            "{icon:?} {top} {bottom}"
        );
    }
}

#[test]
fn a_speaker_stays_inside_the_button_for_odd_and_even_sizes_and_origins() {
    let sizes = [
        1.0, 2.0, 3.0, 5.0, 6.0, 7.0, 11.0, 12.0, 13.0, 15.0, 27.0, 28.0,
    ];
    for (x, y) in [(10.0, 10.0), (10.5, 10.5), (-20.0, -20.0)] {
        for (width, height) in sizes
            .iter()
            .flat_map(|&w| sizes.iter().map(move |&h| (w, h)))
        {
            for icon in [Icon::Speaker, Icon::SpeakerMuted] {
                let (button, shapes) = show(Rect::new(x, y, width, height), icon);
                assert!(!shapes.is_empty(), "{icon:?} in {button:?}");
                for shape in shapes {
                    let Command::Path { path, fill, .. } = &shape else {
                        panic!("{icon:?}: {shape:?}");
                    };
                    let raw = path.bounds().expect("non-empty speaker path");
                    assert!(
                        inside(raw, button),
                        "{icon:?} raw path in {button:?}: {raw:?}"
                    );
                    if fill.is_some() || (button.width >= 8.0 && button.height >= 8.0) {
                        let ink = reach(&shape);
                        assert!(inside(ink, button), "{icon:?} in {button:?}: {ink:?}");
                    }
                }
            }
        }
    }
}
