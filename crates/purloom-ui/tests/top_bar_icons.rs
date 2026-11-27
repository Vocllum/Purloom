use purloom_gfx::{Command, Point, Rect};
use purloom_ui::theme::{TEXT_DISABLED, TEXT_PRIMARY};
use purloom_ui::Icon::{self, *};
use purloom_ui::WidgetId;

mod widget_rig;
use widget_rig::Rig;

const ID: WidgetId = WidgetId::new("icon");
const NEW: [Icon; 7] = [More, Pin, PinFilled, Save, Import, AddTrack, ZoomFit];

fn ink_of(rig: &Rig) -> Vec<Command> {
    let face = rig
        .commands
        .iter()
        .position(|command| matches!(command, Command::Outline { .. }))
        .map_or(0, |border| border + 1);
    rig.commands[face..].to_vec()
}

fn button_ink(area: Rect, icon: Icon) -> Vec<Command> {
    let mut rig = Rig::new(|x| Point::new(x, 0.0));
    rig.play("", |ui| ui.icon_button(ID, area, icon));
    ink_of(&rig)
}

fn disabled_ink(area: Rect, icon: Icon) -> Vec<Command> {
    let mut rig = Rig::new(|x| Point::new(x, 0.0));
    rig.play("", |ui| ui.icon_disabled(area, icon));
    ink_of(&rig)
}

fn bounds(command: &Command) -> Option<Rect> {
    match command {
        Command::Rect { rect, .. } | Command::Outline { rect, .. } => Some(*rect),
        Command::Polygon { points, .. } => {
            let left = points.iter().map(|p| p.x).fold(f32::MAX, f32::min);
            let top = points.iter().map(|p| p.y).fold(f32::MAX, f32::min);
            let right = points.iter().map(|p| p.x).fold(f32::MIN, f32::max);
            let bottom = points.iter().map(|p| p.y).fold(f32::MIN, f32::max);
            Some(Rect::new(left, top, right - left, bottom - top))
        }
        Command::Line {
            from, to, width, ..
        } => Some(Rect::new(
            from.x.min(to.x) - width / 2.0,
            from.y.min(to.y) - width / 2.0,
            (from.x - to.x).abs() + width,
            (from.y - to.y).abs() + width,
        )),
        _ => None,
    }
}

fn polygon_area(points: &[Point]) -> f32 {
    let twice: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    twice.abs() / 2.0
}

fn painted_area(commands: &[Command]) -> f32 {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Rect { rect, .. } => Some(rect.width * rect.height),
            Command::Polygon { points, .. } => Some(polygon_area(points)),
            _ => None,
        })
        .sum()
}

#[test]
fn every_new_icon_draws_in_the_text_colour_at_12_and_24_pixels() {
    for icon in NEW {
        for side in [12.0, 24.0] {
            let ink = button_ink(Rect::new(10.0, 10.0, side, side), icon);
            assert!(!ink.is_empty(), "{icon:?} at {side}");
            for command in &ink {
                match command {
                    Command::Rect { color, .. }
                    | Command::Outline { color, .. }
                    | Command::Polygon { color, .. }
                    | Command::Mask { color, .. } => {
                        assert_eq!(*color, TEXT_PRIMARY, "{icon:?} at {side}")
                    }
                    Command::Line { color, .. } if matches!(icon, Pin | PinFilled) => {
                        assert_eq!(*color, TEXT_PRIMARY, "{icon:?} at {side}")
                    }
                    other => panic!("{icon:?} at {side}: {other:?}"),
                }
            }
        }
    }
}

#[test]
fn an_icon_in_a_24_pixel_button_is_the_12_pixel_icon_centred() {
    for icon in NEW {
        let small = button_ink(Rect::new(16.0, 16.0, 12.0, 12.0), icon);
        let large = button_ink(Rect::new(10.0, 10.0, 24.0, 24.0), icon);
        assert_eq!(small, large, "{icon:?}");
    }
}

#[test]
fn a_12_pixel_icon_stays_in_its_square_and_puts_its_blocks_on_whole_pixels() {
    let square = Rect::new(16.0, 16.0, 12.0, 12.0);
    for icon in NEW.into_iter().filter(|&icon| icon != More) {
        for command in button_ink(Rect::new(16.0, 16.0, 12.0, 12.0), icon) {
            let seen = bounds(&command).unwrap_or_else(|| panic!("{icon:?}: {command:?}"));
            assert!(
                seen.x >= square.x
                    && seen.y >= square.y
                    && seen.right() <= square.right()
                    && seen.bottom() <= square.bottom(),
                "{icon:?}: {seen:?}"
            );
            if let Command::Rect { rect, .. } | Command::Outline { rect, .. } = command {
                for side in [rect.x, rect.y, rect.width, rect.height] {
                    assert_eq!(side, side.round(), "{icon:?}: {rect:?}");
                }
            }
        }
    }
}

#[test]
fn the_new_icons_are_all_different_and_the_filled_pin_paints_more_than_the_hollow_one() {
    let area = Rect::new(16.0, 16.0, 12.0, 12.0);
    let drawn: Vec<_> = NEW.iter().map(|&icon| button_ink(area, icon)).collect();
    for (a, first) in drawn.iter().enumerate() {
        for (b, second) in drawn.iter().enumerate().skip(a + 1) {
            assert_ne!(first, second, "{:?} against {:?}", NEW[a], NEW[b]);
        }
    }
    assert!(painted_area(&drawn[2]) > painted_area(&drawn[1]));
}

#[test]
fn a_disabled_button_draws_each_new_icon_in_the_disabled_colour() {
    for icon in NEW {
        let ink = disabled_ink(Rect::new(10.0, 10.0, 24.0, 24.0), icon);
        assert!(!ink.is_empty(), "{icon:?}");
        let tinted = ink.iter().all(|command| match command {
            Command::Rect { color, .. }
            | Command::Outline { color, .. }
            | Command::Polygon { color, .. }
            | Command::Mask { color, .. } => *color == TEXT_DISABLED,
            Command::Line { color, .. } if matches!(icon, Pin | PinFilled) => {
                *color == TEXT_DISABLED
            }
            _ => false,
        });
        assert!(tinted, "{icon:?}: {ink:?}");
    }
}

#[test]
fn the_new_icons_survive_hostile_button_sizes_and_origins() {
    let sizes = [0.0, 0.5, 1.0, 3.0, 11.0, 12.0, 13.0, 24.0, 25.5, 200.0];
    for icon in NEW {
        for (x, y) in [(10.0, 10.0), (10.5, 10.5), (-20.0, -20.0)] {
            for &width in &sizes {
                for &height in &sizes {
                    let area = Rect::new(x, y, width, height);
                    for ink in [button_ink(area, icon), disabled_ink(area, icon)] {
                        let finite = |command: &Command| match command {
                            Command::Mask { color, .. } => format!("{color:?}"),
                            other => format!("{other:?}"),
                        };
                        for command in &ink {
                            let text = finite(command);
                            assert!(!text.contains("NaN") && !text.contains("inf"), "{icon:?}");
                        }
                    }
                }
            }
        }
    }
}
