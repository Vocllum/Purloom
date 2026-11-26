use purloom_gfx::{Color, Command, Point, Rect};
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
        Command::Rect { color, .. }
        | Command::Polygon { color, .. }
        | Command::Arc { color, .. }
        | Command::Line { color, .. } => *color,
        other => panic!("{other:?}"),
    }
}

fn reach(command: &Command) -> Rect {
    let around = |center: Point, half: f32| {
        Rect::new(center.x - half, center.y - half, 2.0 * half, 2.0 * half)
    };
    match command {
        Command::Rect { rect, .. } => *rect,
        Command::Polygon { points, .. } => {
            let left = points.iter().map(|point| point.x).fold(f32::MAX, f32::min);
            let top = points.iter().map(|point| point.y).fold(f32::MAX, f32::min);
            let right = points.iter().map(|point| point.x).fold(f32::MIN, f32::max);
            let bottom = points.iter().map(|point| point.y).fold(f32::MIN, f32::max);
            Rect::new(left, top, right - left, bottom - top)
        }
        Command::Arc {
            center,
            radius,
            width,
            ..
        } => around(*center, radius + width / 2.0),
        Command::Line {
            from, to, width, ..
        } => Rect::new(
            from.x.min(to.x) - width / 2.0,
            from.y.min(to.y) - width / 2.0,
            (to.x - from.x).abs() + width,
            (to.y - from.y).abs() + width,
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_speaker_is_a_body_and_a_cone_with_two_waves_and_the_muted_one_has_a_cross_instead() {
    let (_, plain) = show(AREA, Icon::Speaker);
    let (_, muted) = show(AREA, Icon::SpeakerMuted);
    assert!(matches!(
        plain.as_slice(),
        [
            Command::Rect { .. },
            Command::Polygon { .. },
            Command::Arc { .. },
            Command::Arc { .. }
        ]
    ));
    let [Command::Rect { .. }, Command::Polygon { .. }, Command::Line {
        from: top_left,
        to: bottom_right,
        ..
    }, Command::Line {
        from: bottom_left,
        to: top_right,
        ..
    }] = muted.as_slice()
    else {
        panic!("expected a speaker with two crossing lines: {muted:?}");
    };
    assert!(top_left.x < bottom_right.x && top_left.y < bottom_right.y);
    assert_eq!(*bottom_left, Point::new(top_left.x, bottom_right.y));
    assert_eq!(*top_right, Point::new(bottom_right.x, top_left.y));
    assert_eq!(plain[..2], muted[..2]);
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
                for shape in shapes {
                    let ink = reach(&shape);
                    let inside = ink.x >= button.x - 1.0e-3
                        && ink.y >= button.y - 1.0e-3
                        && ink.right() <= button.right() + 1.0e-3
                        && ink.bottom() <= button.bottom() + 1.0e-3;
                    assert!(inside, "{icon:?} in {button:?}: {ink:?}");
                }
            }
        }
    }
}
