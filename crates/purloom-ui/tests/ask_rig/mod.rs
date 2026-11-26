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

pub fn visible_masks(scene: &Scene, color: Color) -> Vec<(i32, i32, &Mask, bool)> {
    let window = Rect::new(0.0, 0.0, scene.width() as f32, scene.height() as f32);
    let scale = scene.scale();
    let mut clips = Vec::new();
    let mut masks = Vec::new();
    for command in scene.commands() {
        let clip = clips.last().copied().unwrap_or(window);
        match command {
            Command::PushClip(rect) => clips.push(clip.intersect(Rect::new(
                rect.x * scale,
                rect.y * scale,
                rect.width * scale,
                rect.height * scale,
            ))),
            Command::PopClip => {
                clips.pop();
            }
            Command::Mask {
                x,
                y,
                mask,
                color: ink,
            } if *ink == color => {
                let bounds = Rect::new(
                    *x as f32,
                    *y as f32,
                    mask.width() as f32,
                    mask.height() as f32,
                );
                let visible = clip.intersect(bounds);
                if visible.width > 0.0 && visible.height > 0.0 {
                    masks.push((*x, *y, mask.as_ref(), visible == bounds));
                }
            }
            _ => {}
        }
    }
    masks
}

pub fn text_at(
    scene: &Scene,
    fonts: &mut TextSystem,
    text: &str,
    style: TextStyle,
    color: Color,
    wrap: Option<f32>,
) -> Option<Point> {
    let scale = scene.scale();
    let mut expected = Scene::with_scale(scene.width(), scene.height(), scale, SHELL_BASE);
    let layout = fonts.layout(text, style, wrap);
    fonts.draw(&mut expected, &layout, Point::new(0.0, 0.0), color);
    let wanted: Vec<_> = expected
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Mask { x, y, mask, .. } => Some((*x, *y, mask.as_ref())),
            _ => None,
        })
        .collect();
    let actual = visible_masks(scene, color);
    let &(left, top, _) = wanted.first()?;
    actual.windows(wanted.len()).find_map(|window| {
        let (x, y, _, _) = window[0];
        window
            .iter()
            .zip(&wanted)
            .all(|(&(ax, ay, a, whole), &(bx, by, b))| {
                whole && (ax - x, ay - y, a) == (bx - left, by - top, b)
            })
            .then_some(Point::new(
                (x - left) as f32 / scale,
                (y - top) as f32 / scale,
            ))
    })
}
