use std::sync::Arc;

use crate::{Color, Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RibbonPoint {
    pub at: Point,
    pub width: f32,
}

/// Coverage bitmap, one byte per pixel, row-major.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

impl Mask {
    pub fn new(width: u32, height: u32, coverage: Vec<u8>) -> Option<Self> {
        let expected = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
        (width > 0 && height > 0 && coverage.len() == expected).then_some(Self {
            width,
            height,
            coverage,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn coverage(&self) -> &[u8] {
        &self.coverage
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Rect {
        rect: Rect,
        radius: f32,
        color: Color,
    },
    /// Border drawn inside `rect`.
    Outline {
        rect: Rect,
        radius: f32,
        width: f32,
        color: Color,
    },
    /// Vertical gradient from `top` to `bottom`.
    Gradient {
        rect: Rect,
        radius: f32,
        top: Color,
        bottom: Color,
    },
    Line {
        from: Point,
        to: Point,
        width: f32,
        color: Color,
    },
    Circle {
        center: Point,
        radius: f32,
        color: Color,
    },
    /// Butt-capped arc; angles in radians from +x, positive sweep turns clockwise on screen.
    Arc {
        center: Point,
        radius: f32,
        start: f32,
        sweep: f32,
        width: f32,
        color: Color,
    },
    Ribbon {
        points: Vec<RibbonPoint>,
        color: Color,
    },
    /// Filled polygon through `points` in order; fewer than three points draw nothing.
    Polygon {
        points: Vec<Point>,
        color: Color,
    },
    /// Coverage mask tinted with `color`; position and size are device pixels, unaffected by scale.
    Mask {
        x: i32,
        y: i32,
        mask: Arc<Mask>,
        color: Color,
    },
    /// Restricts later commands to the intersection of all pushed rectangles.
    PushClip(Rect),
    PopClip,
}

/// Drawing commands in logical pixels, painted in order over the background.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    width: u32,
    height: u32,
    scale: f32,
    background: Color,
    commands: Vec<Command>,
}

impl Scene {
    pub fn new(width: u32, height: u32, background: Color) -> Self {
        Self::with_scale(width, height, 1.0, background)
    }

    /// `width` and `height` are device pixels; logical coordinates are multiplied by `scale`.
    pub fn with_scale(width: u32, height: u32, scale: f32, background: Color) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        Self {
            width,
            height,
            scale,
            background,
            commands: Vec::new(),
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn background(&self) -> Color {
        self.background
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }
}
