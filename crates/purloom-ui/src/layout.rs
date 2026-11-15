use purloom_gfx::Rect;

const LIMIT: f32 = 1.0e12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Fixed(f32),
    /// Share of the space left after fixed sizes and gaps, by weight.
    Fill(f32),
}

pub(crate) fn coordinate(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-LIMIT, LIMIT)
    }
}

pub(crate) fn extent(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, LIMIT)
    }
}

pub(crate) fn tidy(rect: Rect) -> Rect {
    Rect::new(
        coordinate(rect.x),
        coordinate(rect.y),
        extent(rect.width),
        extent(rect.height),
    )
}

fn take(amount: f32, available: f32) -> f32 {
    if amount.is_nan() {
        0.0
    } else {
        amount.clamp(0.0, available)
    }
}

pub fn inset(rect: Rect, horizontal: f32, vertical: f32) -> Rect {
    let rect = tidy(rect);
    let (horizontal, vertical) = (coordinate(horizontal), coordinate(vertical));
    let width = (rect.width - 2.0 * horizontal).max(0.0);
    let height = (rect.height - 2.0 * vertical).max(0.0);
    Rect::new(
        rect.x + (rect.width - width) / 2.0,
        rect.y + (rect.height - height) / 2.0,
        width,
        height,
    )
}

pub fn split_left(rect: Rect, width: f32) -> (Rect, Rect) {
    let rect = tidy(rect);
    let width = take(width, rect.width);
    (
        Rect::new(rect.x, rect.y, width, rect.height),
        Rect::new(rect.x + width, rect.y, rect.width - width, rect.height),
    )
}

pub fn split_right(rect: Rect, width: f32) -> (Rect, Rect) {
    let rect = tidy(rect);
    let (rest, right) = split_left(rect, rect.width - take(width, rect.width));
    (right, rest)
}

pub fn split_top(rect: Rect, height: f32) -> (Rect, Rect) {
    let rect = tidy(rect);
    let height = take(height, rect.height);
    (
        Rect::new(rect.x, rect.y, rect.width, height),
        Rect::new(rect.x, rect.y + height, rect.width, rect.height - height),
    )
}

pub fn split_bottom(rect: Rect, height: f32) -> (Rect, Rect) {
    let rect = tidy(rect);
    let (rest, bottom) = split_top(rect, rect.height - take(height, rect.height));
    (bottom, rest)
}

/// Left-to-right cells; edges land on whole pixels when the container does.
pub fn row(rect: Rect, sizes: &[Size], gap: f32) -> Vec<Rect> {
    let rect = tidy(rect);
    distribute(rect.x, rect.width, sizes, gap)
        .into_iter()
        .map(|(x, width)| Rect::new(x, rect.y, width, rect.height))
        .collect()
}

/// Top-to-bottom cells; edges land on whole pixels when the container does.
pub fn column(rect: Rect, sizes: &[Size], gap: f32) -> Vec<Rect> {
    let rect = tidy(rect);
    distribute(rect.y, rect.height, sizes, gap)
        .into_iter()
        .map(|(y, height)| Rect::new(rect.x, y, rect.width, height))
        .collect()
}

fn distribute(start: f32, length: f32, sizes: &[Size], gap: f32) -> Vec<(f32, f32)> {
    let gap = extent(gap);
    let gaps = gap * sizes.len().saturating_sub(1) as f32;
    let (fixed, weights) = sizes
        .iter()
        .fold((0.0, 0.0), |(fixed, weights), size| match size {
            Size::Fixed(value) => (fixed + extent(*value), weights),
            Size::Fill(weight) => (fixed, weights + extent(*weight)),
        });
    let free = (length - gaps - fixed).max(0.0);
    let mut cursor = start;
    sizes
        .iter()
        .map(|size| {
            let cell = match *size {
                Size::Fixed(value) => extent(value),
                Size::Fill(weight) if weights > 0.0 => free * extent(weight) / weights,
                Size::Fill(_) => 0.0,
            };
            let (from, to) = (cursor.round(), (cursor + cell).round());
            cursor += cell + gap;
            (from, to - from)
        })
        .collect()
}
