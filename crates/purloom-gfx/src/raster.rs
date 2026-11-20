use std::fmt;

use tiny_skia::{
    FillRule, FilterQuality, GradientStop, LineCap, LinearGradient, Mask as ClipMask, Paint, Path,
    PathBuilder, Pattern, Pixmap, PixmapPaint, PremultipliedColorU8, SpreadMode, Stroke, Transform,
};

use crate::{Color, Command, Mask, Point, Rect, RibbonPoint, Scene};

const QUARTER_CIRCLE_HANDLE: f32 = 0.552_284_8;
const MAX_DECODED_PIXELS: u64 = 1 << 24;

fn claimed_pixels(png: &[u8]) -> Option<u64> {
    let be = |at: usize| -> Option<u32> {
        let field: [u8; 4] = png.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(field))
    };
    Some(u64::from(be(16)?) * u64::from(be(20)?))
}

#[derive(Debug)]
pub enum RasterError {
    Size,
    Encode(String),
    Decode(String),
}

impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size => f.write_str("image width and height must be positive"),
            Self::Encode(reason) => write!(f, "PNG encoding failed: {reason}"),
            Self::Decode(reason) => write!(f, "PNG decoding failed: {reason}"),
        }
    }
}

impl std::error::Error for RasterError {}

pub struct Image {
    pixmap: Pixmap,
}

impl Image {
    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    /// Straight-alpha RGBA, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let color = self.pixmap.pixel(x, y)?.demultiply();
        Some([color.red(), color.green(), color.blue(), color.alpha()])
    }

    /// Writes `0x00RRGGBB` words row by row, the layout window surfaces such as softbuffer expect.
    pub fn write_xrgb(&self, out: &mut [u32]) {
        for (word, pixel) in out.iter_mut().zip(self.pixmap.pixels()) {
            let color = pixel.demultiply();
            *word = (u32::from(color.red()) << 16)
                | (u32::from(color.green()) << 8)
                | u32::from(color.blue());
        }
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, RasterError> {
        self.pixmap
            .encode_png()
            .map_err(|error| RasterError::Encode(error.to_string()))
    }

    /// 8-bit PNG of at most 2^24 pixels; opaque pixels round-trip exactly, translucent ones within premultiplication rounding.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, RasterError> {
        if claimed_pixels(bytes).is_some_and(|pixels| pixels > MAX_DECODED_PIXELS) {
            return Err(RasterError::Decode(
                "the header claims more than 16777216 pixels".to_owned(),
            ));
        }
        Pixmap::decode_png(bytes)
            .map(|pixmap| Self { pixmap })
            .map_err(|error| RasterError::Decode(error.to_string()))
    }
}

pub fn rasterize(scene: &Scene) -> Result<Image, RasterError> {
    let mut pixmap = Pixmap::new(scene.width(), scene.height()).ok_or(RasterError::Size)?;
    pixmap.fill(skia_color(scene.background()));
    let mut painter = Painter {
        pixmap,
        transform: Transform::from_scale(scene.scale(), scene.scale()),
        clips: Vec::new(),
        clip_mask: None,
    };
    for command in scene.commands() {
        painter.draw(command);
    }
    Ok(Image {
        pixmap: painter.pixmap,
    })
}

struct Painter {
    pixmap: Pixmap,
    transform: Transform,
    clips: Vec<Rect>,
    clip_mask: Option<ClipMask>,
}

impl Painter {
    fn draw(&mut self, command: &Command) {
        match command {
            Command::Rect {
                rect,
                radius,
                color,
            } => self.fill(rounded_rect(*rect, *radius), &paint(*color)),
            Command::Outline {
                rect,
                radius,
                width,
                color,
            } => self.outline(*rect, *radius, *width, *color),
            Command::Gradient {
                rect,
                radius,
                top,
                bottom,
            } => self.gradient(*rect, *radius, *top, *bottom),
            Command::Line {
                from,
                to,
                width,
                color,
            } => {
                let mut builder = PathBuilder::new();
                builder.move_to(from.x, from.y);
                builder.line_to(to.x, to.y);
                self.stroke(builder.finish(), *width, LineCap::Round, *color);
            }
            Command::Circle {
                center,
                radius,
                color,
            } => {
                let mut builder = PathBuilder::new();
                push_circle(&mut builder, *center, *radius);
                self.fill(builder.finish(), &paint(*color));
            }
            Command::Arc {
                center,
                radius,
                start,
                sweep,
                width,
                color,
            } => self.stroke(
                arc(*center, *radius, *start, *sweep),
                *width,
                LineCap::Butt,
                *color,
            ),
            Command::Ribbon { points, color } => self.fill(ribbon(points), &paint(*color)),
            Command::Polygon { points, color } => self.fill(polygon(points), &paint(*color)),
            Command::Mask { x, y, mask, color } => self.mask(*x, *y, mask, *color),
            Command::Tile { rect, mask, color } => self.tile(*rect, mask, *color),
            Command::PushClip(rect) => {
                let clip = match self.clips.last() {
                    Some(outer) => outer.intersect(*rect),
                    None => *rect,
                };
                self.clips.push(clip);
                self.update_clip_mask();
            }
            Command::PopClip => {
                if self.clips.pop().is_some() {
                    self.update_clip_mask();
                }
            }
        }
    }

    fn update_clip_mask(&mut self) {
        self.clip_mask = self.clips.last().and_then(|clip| {
            let mut mask = ClipMask::new(self.pixmap.width(), self.pixmap.height())?;
            if let Some(path) = rounded_rect(*clip, 0.0) {
                mask.fill_path(&path, FillRule::Winding, true, self.transform);
            }
            Some(mask)
        });
    }

    fn fill(&mut self, path: Option<Path>, paint: &Paint) {
        if let Some(path) = path {
            self.pixmap.fill_path(
                &path,
                paint,
                FillRule::Winding,
                self.transform,
                self.clip_mask.as_ref(),
            );
        }
    }

    fn stroke(&mut self, path: Option<Path>, width: f32, line_cap: LineCap, color: Color) {
        if let (Some(path), true) = (path, positive(width)) {
            let stroke = Stroke {
                width,
                line_cap,
                ..Stroke::default()
            };
            self.pixmap.stroke_path(
                &path,
                &paint(color),
                &stroke,
                self.transform,
                self.clip_mask.as_ref(),
            );
        }
    }

    fn outline(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        if !positive(width) {
            return;
        }
        let width = width.min(rect.width / 2.0).min(rect.height / 2.0);
        let half = width / 2.0;
        let inner = Rect::new(
            rect.x + half,
            rect.y + half,
            rect.width - width,
            rect.height - width,
        );
        let path = if positive(inner.width) && positive(inner.height) {
            rounded_rect(inner, (radius - half).max(0.0))
        } else {
            None
        };
        match path {
            Some(path) => self.stroke(Some(path), width, LineCap::Butt, color),
            None => self.fill(rounded_rect(rect, radius), &paint(color)),
        }
    }

    fn gradient(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        let shader = LinearGradient::new(
            tiny_skia::Point::from_xy(rect.x, rect.y),
            tiny_skia::Point::from_xy(rect.x, rect.y + rect.height),
            vec![
                GradientStop::new(0.0, skia_color(top)),
                GradientStop::new(1.0, skia_color(bottom)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        );
        let Some(shader) = shader else {
            return self.fill(rounded_rect(rect, radius), &paint(top));
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        self.fill(rounded_rect(rect, radius), &paint);
    }

    fn tinted(mask: &Mask, color: Color) -> Option<Pixmap> {
        let mut tinted = Pixmap::new(mask.width(), mask.height())?;
        let color = skia_color(color);
        for (pixel, &coverage) in tinted.pixels_mut().iter_mut().zip(mask.coverage()) {
            let alpha = color.alpha() * f32::from(coverage) / 255.0;
            let channel = |value: f32| (value * alpha * 255.0).round() as u8;
            if let Some(premultiplied) = PremultipliedColorU8::from_rgba(
                channel(color.red()),
                channel(color.green()),
                channel(color.blue()),
                (alpha * 255.0).round() as u8,
            ) {
                *pixel = premultiplied;
            }
        }
        Some(tinted)
    }

    fn tile(&mut self, rect: Rect, mask: &Mask, color: Color) {
        let scale = self.transform.sx;
        let (left, top) = ((rect.x * scale).round(), (rect.y * scale).round());
        let (right, bottom) = (
            ((rect.x + rect.width) * scale).round(),
            ((rect.y + rect.height) * scale).round(),
        );
        if right <= left || bottom <= top {
            return;
        }
        let Some(area) = tiny_skia::Rect::from_ltrb(left, top, right, bottom) else {
            return;
        };
        let Some(tinted) = Self::tinted(mask, color) else {
            return;
        };
        let paint = Paint {
            shader: Pattern::new(
                tinted.as_ref(),
                SpreadMode::Repeat,
                FilterQuality::Nearest,
                1.0,
                Transform::from_translate(left, top),
            ),
            anti_alias: false,
            ..Paint::default()
        };
        self.pixmap
            .fill_rect(area, &paint, Transform::identity(), self.clip_mask.as_ref());
    }

    fn mask(&mut self, x: i32, y: i32, mask: &Mask, color: Color) {
        let Some(tinted) = Self::tinted(mask, color) else {
            return;
        };
        self.pixmap.draw_pixmap(
            x,
            y,
            tinted.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            self.clip_mask.as_ref(),
        );
    }
}

fn skia_color(color: Color) -> tiny_skia::Color {
    let unit = |value: f32| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, 1.0)
        }
    };
    tiny_skia::Color::from_rgba(unit(color.r), unit(color.g), unit(color.b), unit(color.a))
        .unwrap_or(tiny_skia::Color::TRANSPARENT)
}

fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(skia_color(color));
    paint
}

fn positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn rounded_rect(rect: Rect, radius: f32) -> Option<Path> {
    if !positive(rect.width) || !positive(rect.height) {
        return None;
    }
    let radius = if radius.is_finite() {
        radius.clamp(0.0, rect.width.min(rect.height) / 2.0)
    } else {
        0.0
    };
    let handle = radius * (1.0 - QUARTER_CIRCLE_HANDLE);
    let (left, top) = (rect.x, rect.y);
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let mut builder = PathBuilder::new();
    builder.move_to(left + radius, top);
    builder.line_to(right - radius, top);
    builder.cubic_to(
        right - handle,
        top,
        right,
        top + handle,
        right,
        top + radius,
    );
    builder.line_to(right, bottom - radius);
    builder.cubic_to(
        right,
        bottom - handle,
        right - handle,
        bottom,
        right - radius,
        bottom,
    );
    builder.line_to(left + radius, bottom);
    builder.cubic_to(
        left + handle,
        bottom,
        left,
        bottom - handle,
        left,
        bottom - radius,
    );
    builder.line_to(left, top + radius);
    builder.cubic_to(left, top + handle, left + handle, top, left + radius, top);
    builder.close();
    builder.finish()
}

fn push_circle(builder: &mut PathBuilder, center: Point, radius: f32) {
    if !positive(radius) {
        return;
    }
    let (x, y, r) = (center.x, center.y, radius);
    let k = r * QUARTER_CIRCLE_HANDLE;
    builder.move_to(x + r, y);
    builder.cubic_to(x + r, y + k, x + k, y + r, x, y + r);
    builder.cubic_to(x - k, y + r, x - r, y + k, x - r, y);
    builder.cubic_to(x - r, y - k, x - k, y - r, x, y - r);
    builder.cubic_to(x + k, y - r, x + r, y - k, x + r, y);
    builder.close();
}

fn push_quad(builder: &mut PathBuilder, mut corners: [Point; 4]) {
    let doubled_area: f32 = (0..4)
        .map(|index| {
            let (from, to) = (corners[index], corners[(index + 1) % 4]);
            from.x * to.y - to.x * from.y
        })
        .sum();
    if doubled_area < 0.0 {
        corners.reverse();
    }
    builder.move_to(corners[0].x, corners[0].y);
    for corner in &corners[1..] {
        builder.line_to(corner.x, corner.y);
    }
    builder.close();
}

fn ribbon(points: &[RibbonPoint]) -> Option<Path> {
    let mut builder = PathBuilder::new();
    for point in points {
        push_circle(&mut builder, point.at, point.width / 2.0);
    }
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let (dx, dy) = (to.at.x - from.at.x, to.at.y - from.at.y);
        let length = dx.hypot(dy);
        if !positive(length) {
            continue;
        }
        let (nx, ny) = (-dy / length, dx / length);
        let (from_half, to_half) = (from.width.max(0.0) / 2.0, to.width.max(0.0) / 2.0);
        push_quad(
            &mut builder,
            [
                Point::new(from.at.x + nx * from_half, from.at.y + ny * from_half),
                Point::new(to.at.x + nx * to_half, to.at.y + ny * to_half),
                Point::new(to.at.x - nx * to_half, to.at.y - ny * to_half),
                Point::new(from.at.x - nx * from_half, from.at.y - ny * from_half),
            ],
        );
    }
    builder.finish()
}

fn polygon(points: &[Point]) -> Option<Path> {
    if points.len() < 3
        || points
            .iter()
            .any(|at| !at.x.is_finite() || !at.y.is_finite())
    {
        return None;
    }
    let mut builder = PathBuilder::new();
    builder.move_to(points[0].x, points[0].y);
    for at in &points[1..] {
        builder.line_to(at.x, at.y);
    }
    builder.close();
    builder.finish()
}

fn arc(center: Point, radius: f32, start: f32, sweep: f32) -> Option<Path> {
    if !positive(radius) || !start.is_finite() || !sweep.is_finite() || sweep == 0.0 {
        return None;
    }
    let sweep = sweep.clamp(-std::f32::consts::TAU, std::f32::consts::TAU);
    let segments = (sweep.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0);
    let step = sweep / segments;
    let handle = 4.0 / 3.0 * (step / 4.0).tan() * radius;
    let at = |angle: f32| {
        Point::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        )
    };
    let mut builder = PathBuilder::new();
    let first = at(start);
    builder.move_to(first.x, first.y);
    for index in 0..segments as usize {
        let from = start + step * index as f32;
        let to = from + step;
        let (p0, p3) = (at(from), at(to));
        builder.cubic_to(
            p0.x - handle * from.sin(),
            p0.y + handle * from.cos(),
            p3.x + handle * to.sin(),
            p3.y - handle * to.cos(),
            p3.x,
            p3.y,
        );
    }
    builder.finish()
}
