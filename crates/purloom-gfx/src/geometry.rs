/// Straight-alpha color with components from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn mix(self, other: Self, amount: f32) -> Self {
        let blend = |from: f32, to: f32| from + (to - from) * amount;
        Self {
            r: blend(self.r, other.r),
            g: blend(self.g, other.g),
            b: blend(self.b, other.b),
            a: blend(self.a, other.a),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0, 0.0);

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn is_empty(self) -> bool {
        !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
    }

    pub fn area(self) -> f32 {
        if self.is_empty() {
            0.0
        } else {
            self.width * self.height
        }
    }

    /// Half-open: the left and top edges are inside, the right and bottom edges are not.
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    /// Overlap of both rectangles; zero-sized at the nearest corner when they do not overlap.
    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right()).max(x);
        let bottom = self.bottom().min(other.bottom()).max(y);
        Self::new(x, y, right - x, bottom - y)
    }

    pub fn intersects(self, other: Self) -> bool {
        !self.is_empty() && !other.is_empty() && !self.intersect(other).is_empty()
    }

    /// True when two non-empty rectangles overlap or share an edge/corner.
    pub fn overlaps_or_touches(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        self.x <= other.right()
            && other.x <= self.right()
            && self.y <= other.bottom()
            && other.y <= self.bottom()
    }

    /// Minimal axis-aligned rectangle containing both non-empty rectangles.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return if other.is_empty() { Self::ZERO } else { other };
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self::new(x, y, right - x, bottom - y)
    }

    /// Expands outward by `delta` on all four sides (negative values inset and clamp to zero size).
    pub fn inflate(self, delta: f32) -> Self {
        self.inflate_xy(delta, delta)
    }

    pub fn inflate_xy(self, dx: f32, dy: f32) -> Self {
        if self.is_empty() || !dx.is_finite() || !dy.is_finite() {
            return Self::ZERO;
        }
        let width = (self.width + dx * 2.0).max(0.0);
        let height = (self.height + dy * 2.0).max(0.0);
        Self::new(self.x - dx, self.y - dy, width, height)
    }

    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    /// Clamps `self` to `bounds`; returns `Rect::ZERO` when either is empty or disjoint.
    pub fn clamp_to(self, bounds: Self) -> Self {
        if self.is_empty() || bounds.is_empty() {
            return Self::ZERO;
        }
        let clipped = self.intersect(bounds);
        if clipped.is_empty() {
            Self::ZERO
        } else {
            clipped
        }
    }

    /// Projects logical coordinates to outward-rounded integer device pixels.
    pub fn to_device(self, scale: f32) -> IRect {
        if self.is_empty() || !scale.is_finite() || scale <= 0.0 {
            return IRect::ZERO;
        }
        let scale = f64::from(scale);
        let left = (f64::from(self.x) * scale).floor();
        let top = (f64::from(self.y) * scale).floor();
        let right = (f64::from(self.right()) * scale).ceil();
        let bottom = (f64::from(self.bottom()) * scale).ceil();
        if !left.is_finite() || !top.is_finite() || !right.is_finite() || !bottom.is_finite() {
            return IRect::ZERO;
        }
        let x0 = left.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let y0 = top.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let x1 = right.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let y1 = bottom.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        IRect::from_ltrb(x0, y0, x1, y1)
    }
}

/// Device-pixel integer rectangle with half-open bounds `[x, x + width) x [y, y + height)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl IRect {
    pub const ZERO: Self = Self {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    };

    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        if right <= left || bottom <= top {
            return Self::ZERO;
        }
        let width = u32::try_from(i64::from(right) - i64::from(left)).unwrap_or(u32::MAX);
        let height = u32::try_from(i64::from(bottom) - i64::from(top)).unwrap_or(u32::MAX);
        Self::new(left, top, width, height)
    }

    pub fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    pub fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn area(self) -> u64 {
        (self.width as u64) * (self.height as u64)
    }

    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return Self::ZERO;
        }
        let x0 = i64::from(self.x).max(i64::from(other.x));
        let y0 = i64::from(self.y).max(i64::from(other.y));
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 <= x0 || y1 <= y0 {
            return Self::ZERO;
        }
        let x = i32::try_from(x0).unwrap_or(i32::MAX);
        let y = i32::try_from(y0).unwrap_or(i32::MAX);
        let width = u32::try_from(x1 - x0).unwrap_or(u32::MAX);
        let height = u32::try_from(y1 - y0).unwrap_or(u32::MAX);
        Self::new(x, y, width, height)
    }

    pub fn overlaps_or_touches(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        i64::from(self.x) <= other.right()
            && i64::from(other.x) <= self.right()
            && i64::from(self.y) <= other.bottom()
            && i64::from(other.y) <= self.bottom()
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = i64::from(self.x).min(i64::from(other.x));
        let y0 = i64::from(self.y).min(i64::from(other.y));
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        let x = i32::try_from(x0).unwrap_or(i32::MIN);
        let y = i32::try_from(y0).unwrap_or(i32::MIN);
        let width = u32::try_from(x1 - x0).unwrap_or(u32::MAX);
        let height = u32::try_from(y1 - y0).unwrap_or(u32::MAX);
        Self::new(x, y, width, height)
    }

    pub fn clamp_to_size(self, width: u32, height: u32) -> Self {
        if width == 0 || height == 0 {
            return Self::ZERO;
        }
        self.intersect(Self::new(0, 0, width, height))
    }
}
