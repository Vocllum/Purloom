use purloom_gfx::{Color, Command, Mask, Point, Rect, Scene};
use purloom_ui::theme::SHELL_BASE;
use purloom_ui::{Event, Modifiers, TextStyle, TextSystem};

pub fn tap(at: Point) -> [Event; 2] {
    [
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at },
    ]
}

pub fn solid(scene: &Scene, color: Color) -> Vec<Rect> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Rect {
                rect, color: ink, ..
            } if *ink == color => Some(*rect),
            _ => None,
        })
        .collect()
}

fn masks(scene: &Scene, color: Color) -> Vec<(i32, i32, &Mask)> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Mask {
                x,
                y,
                mask,
                color: ink,
            } if *ink == color => Some((*x, *y, mask.as_ref())),
            _ => None,
        })
        .collect()
}

pub fn text_at(
    scene: &Scene,
    fonts: &mut TextSystem,
    text: &str,
    style: TextStyle,
    color: Color,
    wrap: Option<f32>,
) -> Option<Point> {
    let mut expected = Scene::new(640, 400, SHELL_BASE);
    let layout = fonts.layout(text, style, wrap);
    fonts.draw(&mut expected, &layout, Point::new(0.0, 0.0), color);
    let wanted = masks(&expected, color);
    let actual = masks(scene, color);
    let &(left, top, _) = wanted.first()?;
    actual.windows(wanted.len()).find_map(|window| {
        let (x, y, _) = window[0];
        window
            .iter()
            .zip(&wanted)
            .all(|(&(ax, ay, a), &(bx, by, b))| (ax - x, ay - y, a) == (bx - left, by - top, b))
            .then_some(Point::new((x - left) as f32, (y - top) as f32))
    })
}
