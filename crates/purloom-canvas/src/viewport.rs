use purloom_core::{Tick, MAX_TIME};

/// Maximum finite world or screen coordinate magnitude accepted by canvas math.
pub const COORDINATE_LIMIT: f64 = 1.0e15;

/// Minimum allowed logical-pixel-per-world-unit zoom factor.
pub const MIN_CANVAS_ZOOM: f64 = 1.0e-18;

/// Maximum allowed logical-pixel-per-world-unit zoom factor.
pub const MAX_CANVAS_ZOOM: f64 = 1.0e6;

/// Minimum supported HiDPI backing scale factor.
pub const MIN_HIDPI_SCALE: f64 = 0.25;

/// Maximum supported HiDPI backing scale factor.
pub const MAX_HIDPI_SCALE: f64 = 16.0;

pub(crate) fn sanitize_coord(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(-COORDINATE_LIMIT, COORDINATE_LIMIT)
    } else {
        0.0
    }
}

pub(crate) fn sanitize_extent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, COORDINATE_LIMIT)
    } else {
        0.0
    }
}

/// High-precision 2D point in either world or logical screen space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasPoint {
    pub x: f64,
    pub y: f64,
}

impl CanvasPoint {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn from_f32(x: f32, y: f32) -> Self {
        Self::new(f64::from(x), f64::from(y))
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    pub fn sanitized(self) -> Self {
        Self::new(sanitize_coord(self.x), sanitize_coord(self.y))
    }

    pub fn translate(self, dx: f64, dy: f64) -> Self {
        Self::new(
            sanitize_coord(self.x + sanitize_coord(dx)),
            sanitize_coord(self.y + sanitize_coord(dy)),
        )
    }

    pub fn distance_sq(self, other: Self) -> f64 {
        let a = self.sanitized();
        let b = other.sanitized();
        let dx = a.x - b.x;
        let dy = a.y - b.y;
        dx * dx + dy * dy
    }

    pub fn to_f32_pair(self) -> (f32, f32) {
        let sane = self.sanitized();
        (sane.x as f32, sane.y as f32)
    }
}

/// Logical 2D size with non-negative, finite extents.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasSize {
    pub width: f64,
    pub height: f64,
}

impl CanvasSize {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };

    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width: sanitize_extent(width),
            height: sanitize_extent(height),
        }
    }

    pub fn is_empty(self) -> bool {
        !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
    }

    pub fn sanitized(self) -> Self {
        Self::new(self.width, self.height)
    }

    pub fn area(self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            self.width * self.height
        }
    }
}

/// Axis-aligned rectangle in high-precision logical or world coordinates.
///
/// Half-open containment `[x, x + width) x [y, y + height)` matches `purloom_gfx::Rect`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl CanvasRect {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_ltrb(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        if !left.is_finite() || !top.is_finite() || !right.is_finite() || !bottom.is_finite() {
            return Self::ZERO;
        }
        let x0 = sanitize_coord(left);
        let y0 = sanitize_coord(top);
        let x1 = sanitize_coord(right);
        let y1 = sanitize_coord(bottom);
        if x1 <= x0 || y1 <= y0 {
            return Self::ZERO;
        }
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn from_points(a: CanvasPoint, b: CanvasPoint) -> Self {
        if !a.is_finite() || !b.is_finite() {
            return Self::ZERO;
        }
        let x0 = sanitize_coord(a.x.min(b.x));
        let y0 = sanitize_coord(a.y.min(b.y));
        let x1 = sanitize_coord(a.x.max(b.x));
        let y1 = sanitize_coord(a.y.max(b.y));
        Self::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    pub fn from_f32_tuple((x, y, width, height): (f32, f32, f32, f32)) -> Self {
        Self::new(
            f64::from(x),
            f64::from(y),
            f64::from(width),
            f64::from(height),
        )
    }

    pub fn to_f32_tuple(self) -> (f32, f32, f32, f32) {
        if self.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        (
            self.x as f32,
            self.y as f32,
            self.width as f32,
            self.height as f32,
        )
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    pub fn center(self) -> CanvasPoint {
        if self.is_empty() {
            CanvasPoint::new(sanitize_coord(self.x), sanitize_coord(self.y))
        } else {
            CanvasPoint::new(self.x + self.width * 0.5, self.y + self.height * 0.5)
        }
    }

    pub fn size(self) -> CanvasSize {
        if self.is_empty() {
            CanvasSize::ZERO
        } else {
            CanvasSize::new(self.width, self.height)
        }
    }

    pub fn is_empty(self) -> bool {
        !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
    }

    pub fn sanitized(self) -> Self {
        if self.is_empty() {
            Self::ZERO
        } else {
            Self::new(
                sanitize_coord(self.x),
                sanitize_coord(self.y),
                sanitize_extent(self.width),
                sanitize_extent(self.height),
            )
        }
    }

    pub fn area(self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            self.width * self.height
        }
    }

    /// Half-open containment: `[x, x + width) x [y, y + height)`.
    pub fn contains(self, point: CanvasPoint) -> bool {
        if self.is_empty() || !point.is_finite() {
            return false;
        }
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    /// True if `self` completely contains `other` (inclusive of edges).
    pub fn contains_rect(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return Self::ZERO;
        }
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 <= x0 || y1 <= y0 {
            Self::ZERO
        } else {
            Self::new(x0, y0, x1 - x0, y1 - y0)
        }
    }

    pub fn intersects(self, other: Self) -> bool {
        !self.intersect(other).is_empty()
    }

    /// True when two non-empty rectangles overlap or share an edge or corner.
    pub fn overlaps_or_touches(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        self.x <= other.right()
            && other.x <= self.right()
            && self.y <= other.bottom()
            && other.y <= self.bottom()
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return if other.is_empty() { Self::ZERO } else { other };
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    pub fn inflate(self, delta: f64) -> Self {
        self.inflate_xy(delta, delta)
    }

    pub fn inflate_xy(self, dx: f64, dy: f64) -> Self {
        if self.is_empty() || !dx.is_finite() || !dy.is_finite() {
            return Self::ZERO;
        }
        let width = (self.width + dx * 2.0).max(0.0);
        let height = (self.height + dy * 2.0).max(0.0);
        if width <= 0.0 || height <= 0.0 {
            Self::ZERO
        } else {
            Self::new(self.x - dx, self.y - dy, width, height)
        }
    }

    pub fn translate(self, dx: f64, dy: f64) -> Self {
        if self.is_empty() || !dx.is_finite() || !dy.is_finite() {
            return Self::ZERO;
        }
        Self::new(
            sanitize_coord(self.x + dx),
            sanitize_coord(self.y + dy),
            self.width,
            self.height,
        )
    }

    pub fn clamp_to(self, bounds: Self) -> Self {
        self.intersect(bounds)
    }

    /// Squared Euclidean distance from `point` to the nearest point inside or on `self`.
    pub fn distance_sq_to_point(self, point: CanvasPoint) -> f64 {
        if self.is_empty() || !point.is_finite() {
            return f64::INFINITY;
        }
        let dx = if point.x < self.x {
            self.x - point.x
        } else if point.x > self.right() {
            point.x - self.right()
        } else {
            0.0
        };
        let dy = if point.y < self.y {
            self.y - point.y
        } else if point.y > self.bottom() {
            point.y - self.bottom()
        } else {
            0.0
        };
        dx * dx + dy * dy
    }

    /// Outward-rounded integer device-pixel bounds matching `purloom_gfx::Rect::to_device`.
    pub fn to_device_rect(self, scale: HiDpiScale) -> DeviceRect {
        if self.is_empty() {
            return DeviceRect::ZERO;
        }
        let s = scale.factor();
        let left = (self.x * s).floor();
        let top = (self.y * s).floor();
        let right = (self.right() * s).ceil();
        let bottom = (self.bottom() * s).ceil();
        if !left.is_finite() || !top.is_finite() || !right.is_finite() || !bottom.is_finite() {
            return DeviceRect::ZERO;
        }
        let x0 = left.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let y0 = top.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let x1 = right.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let y1 = bottom.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        DeviceRect::from_ltrb(x0, y0, x1, y1)
    }
}

/// Device-pixel integer rectangle `[x, x + width) x [y, y + height)` mirroring `purloom_gfx::IRect`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DeviceRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl DeviceRect {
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

/// Sanitized HiDPI backing scale factor and crisp physical-pixel snapping utilities.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HiDpiScale(f64);

impl Default for HiDpiScale {
    fn default() -> Self {
        Self::ONE
    }
}

impl HiDpiScale {
    pub const ONE: Self = Self(1.0);

    pub fn new(scale: f64) -> Self {
        if scale.is_finite() && scale > 0.0 {
            Self(scale.clamp(MIN_HIDPI_SCALE, MAX_HIDPI_SCALE))
        } else {
            Self::ONE
        }
    }

    pub fn factor(self) -> f64 {
        self.0
    }

    pub fn factor_f32(self) -> f32 {
        self.0 as f32
    }

    /// Snaps a logical coordinate to the nearest physical pixel boundary.
    pub fn snap_coord(self, logical: f64) -> f64 {
        if !logical.is_finite() {
            return 0.0;
        }
        let coord = sanitize_coord(logical);
        (coord * self.0).round() / self.0
    }

    /// Floors a logical coordinate onto the nearest physical pixel boundary at or below it.
    pub fn snap_floor(self, logical: f64) -> f64 {
        if !logical.is_finite() {
            return 0.0;
        }
        let coord = sanitize_coord(logical);
        (coord * self.0).floor() / self.0
    }

    /// Ceils a logical coordinate onto the nearest physical pixel boundary at or above it.
    pub fn snap_ceil(self, logical: f64) -> f64 {
        if !logical.is_finite() {
            return 0.0;
        }
        let coord = sanitize_coord(logical);
        (coord * self.0).ceil() / self.0
    }

    /// Snaps a stroke centerline so both odd and even physical-pixel stroke widths stay razor sharp.
    pub fn snap_hairline(self, logical_center: f64, logical_stroke_px: f64) -> f64 {
        if !logical_center.is_finite() {
            return 0.0;
        }
        let center = sanitize_coord(logical_center);
        let stroke = if logical_stroke_px.is_finite() && logical_stroke_px > 0.0 {
            logical_stroke_px
        } else {
            1.0 / self.0
        };
        let physical_width = (stroke * self.0).round().max(1.0) as i64;
        if physical_width % 2 == 1 {
            ((center * self.0).floor() + 0.5) / self.0
        } else {
            (center * self.0).round() / self.0
        }
    }

    /// Snaps a stroke width to an integer number of physical pixels (>= 1 physical px).
    pub fn snap_stroke_width(self, logical_stroke_px: f64) -> f64 {
        let stroke = if logical_stroke_px.is_finite() && logical_stroke_px > 0.0 {
            logical_stroke_px
        } else {
            1.0 / self.0
        };
        (stroke * self.0).round().max(1.0) / self.0
    }

    /// Snaps all four edges independently to physical pixels so adjacent shapes share seamless edges.
    pub fn snap_rect_edges(self, rect: CanvasRect) -> CanvasRect {
        if rect.is_empty() {
            return CanvasRect::ZERO;
        }
        let x0 = self.snap_coord(rect.x);
        let y0 = self.snap_coord(rect.y);
        let x1 = self.snap_coord(rect.right());
        let y1 = self.snap_coord(rect.bottom());
        CanvasRect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// Outward-snaps a rectangle onto physical pixel boundaries so it strictly encloses `rect`.
    pub fn snap_rect_outward(self, rect: CanvasRect) -> CanvasRect {
        if rect.is_empty() {
            return CanvasRect::ZERO;
        }
        let x0 = self.snap_floor(rect.x);
        let y0 = self.snap_floor(rect.y);
        let x1 = self.snap_ceil(rect.right());
        let y1 = self.snap_ceil(rect.bottom());
        CanvasRect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// Converts logical viewport size into non-negative physical backing pixel dimensions.
    pub fn physical_size(self, size: CanvasSize) -> (u32, u32) {
        if size.is_empty() {
            return (0, 0);
        }
        let w = (size.width * self.0)
            .round()
            .clamp(0.0, f64::from(u32::MAX)) as u32;
        let h = (size.height * self.0)
            .round()
            .clamp(0.0, f64::from(u32::MAX)) as u32;
        (w, h)
    }
}

/// How viewport panning clamps against optional `world_bounds`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BoundsClampPolicy {
    /// Keeps the visible window inside `world_bounds` (pins to `bounds.x/y` when zoomed out beyond bounds).
    #[default]
    Contain,
    /// Keeps `origin` within `[bounds.x, bounds.right()]` and `[bounds.y, bounds.bottom()]`
    /// so DAW timelines can scroll past the project end for recording/tail space.
    AllowTailOverscroll,
}

/// Zoom and world-bound limits enforced by `CanvasViewport`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportLimits {
    pub min_zoom_x: f64,
    pub max_zoom_x: f64,
    pub min_zoom_y: f64,
    pub max_zoom_y: f64,
    pub world_bounds: Option<CanvasRect>,
    pub clamp_policy: BoundsClampPolicy,
}

impl Default for ViewportLimits {
    fn default() -> Self {
        Self {
            min_zoom_x: MIN_CANVAS_ZOOM,
            max_zoom_x: MAX_CANVAS_ZOOM,
            min_zoom_y: MIN_CANVAS_ZOOM,
            max_zoom_y: MAX_CANVAS_ZOOM,
            world_bounds: None,
            clamp_policy: BoundsClampPolicy::Contain,
        }
    }
}

impl ViewportLimits {
    /// Preset tailored for commercial DAW timelines (ticks on X, logical rows/pixels on Y).
    pub fn timeline(content_ticks: f64, max_height_px: f64) -> Self {
        let content_x = if content_ticks.is_finite() && content_ticks > 0.0 {
            content_ticks.clamp(1.0, MAX_TIME as f64)
        } else {
            MAX_TIME as f64
        };
        let content_y = if max_height_px.is_finite() && max_height_px > 0.0 {
            sanitize_extent(max_height_px)
        } else {
            COORDINATE_LIMIT
        };
        Self {
            min_zoom_x: MIN_CANVAS_ZOOM,
            max_zoom_x: 4.0,
            min_zoom_y: 0.25,
            max_zoom_y: 64.0,
            world_bounds: Some(CanvasRect::new(0.0, 0.0, content_x, content_y)),
            clamp_policy: BoundsClampPolicy::AllowTailOverscroll,
        }
    }

    pub fn sanitized(self) -> Self {
        let sanitize_pair = |min_z: f64, max_z: f64| -> (f64, f64) {
            let lo = if min_z.is_finite() && min_z > 0.0 {
                min_z.clamp(MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM)
            } else {
                MIN_CANVAS_ZOOM
            };
            let hi = if max_z.is_finite() && max_z > 0.0 {
                max_z.clamp(MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM)
            } else {
                MAX_CANVAS_ZOOM
            };
            if lo <= hi {
                (lo, hi)
            } else {
                (hi, lo)
            }
        };
        let (min_zoom_x, max_zoom_x) = sanitize_pair(self.min_zoom_x, self.max_zoom_x);
        let (min_zoom_y, max_zoom_y) = sanitize_pair(self.min_zoom_y, self.max_zoom_y);
        let world_bounds = self
            .world_bounds
            .and_then(|rect| (!rect.is_empty()).then(|| rect.sanitized()));
        Self {
            min_zoom_x,
            max_zoom_x,
            min_zoom_y,
            max_zoom_y,
            world_bounds,
            clamp_policy: self.clamp_policy,
        }
    }
}

/// Hardened 2D DAW canvas viewport mapping world coordinates (ticks/pitch/graph) to logical and
/// physical screen pixels with HiDPI snapping and cursor-anchored zoom/pan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasViewport {
    origin_x: f64,
    origin_y: f64,
    zoom_x: f64,
    zoom_y: f64,
    size: CanvasSize,
    dpi: HiDpiScale,
    limits: ViewportLimits,
}

impl Default for CanvasViewport {
    fn default() -> Self {
        Self::new(
            CanvasPoint::ZERO,
            1.0,
            1.0,
            CanvasSize::new(1280.0, 720.0),
            HiDpiScale::ONE,
            ViewportLimits::default(),
        )
    }
}

impl CanvasViewport {
    pub fn new(
        origin: CanvasPoint,
        zoom_x: f64,
        zoom_y: f64,
        size: CanvasSize,
        dpi: HiDpiScale,
        limits: ViewportLimits,
    ) -> Self {
        let limits = limits.sanitized();
        let zoom_x = sanitize_zoom(zoom_x, limits.min_zoom_x, limits.max_zoom_x);
        let zoom_y = sanitize_zoom(zoom_y, limits.min_zoom_y, limits.max_zoom_y);
        let viewport = Self {
            origin_x: sanitize_coord(origin.x),
            origin_y: sanitize_coord(origin.y),
            zoom_x,
            zoom_y,
            size: size.sanitized(),
            dpi: HiDpiScale::new(dpi.factor()),
            limits,
        };
        viewport.clamped()
    }

    pub fn origin(&self) -> CanvasPoint {
        CanvasPoint::new(self.origin_x, self.origin_y)
    }

    pub fn origin_x(&self) -> f64 {
        self.origin_x
    }

    pub fn origin_y(&self) -> f64 {
        self.origin_y
    }

    pub fn zoom_x(&self) -> f64 {
        self.zoom_x
    }

    pub fn zoom_y(&self) -> f64 {
        self.zoom_y
    }

    pub fn size(&self) -> CanvasSize {
        self.size
    }

    pub fn dpi(&self) -> HiDpiScale {
        self.dpi
    }

    pub fn limits(&self) -> ViewportLimits {
        self.limits
    }

    pub fn is_empty(&self) -> bool {
        self.size.is_empty()
    }

    pub fn screen_bounds(&self) -> CanvasRect {
        if self.size.is_empty() {
            CanvasRect::ZERO
        } else {
            CanvasRect::new(0.0, 0.0, self.size.width, self.size.height)
        }
    }

    pub fn physical_size(&self) -> (u32, u32) {
        self.dpi.physical_size(self.size)
    }

    pub fn with_size(mut self, size: CanvasSize) -> Self {
        self.size = size.sanitized();
        self.clamped()
    }

    pub fn with_dpi(mut self, dpi: HiDpiScale) -> Self {
        self.dpi = HiDpiScale::new(dpi.factor());
        self
    }

    pub fn with_limits(mut self, limits: ViewportLimits) -> Self {
        self.limits = limits.sanitized();
        self.zoom_x = sanitize_zoom(self.zoom_x, self.limits.min_zoom_x, self.limits.max_zoom_x);
        self.zoom_y = sanitize_zoom(self.zoom_y, self.limits.min_zoom_y, self.limits.max_zoom_y);
        self.clamped()
    }

    pub fn clamped(mut self) -> Self {
        self.limits = self.limits.sanitized();
        self.size = self.size.sanitized();
        self.dpi = HiDpiScale::new(self.dpi.factor());
        self.zoom_x = sanitize_zoom(self.zoom_x, self.limits.min_zoom_x, self.limits.max_zoom_x);
        self.zoom_y = sanitize_zoom(self.zoom_y, self.limits.min_zoom_y, self.limits.max_zoom_y);
        self.origin_x = sanitize_coord(self.origin_x);
        self.origin_y = sanitize_coord(self.origin_y);

        if let Some(bounds) = self.limits.world_bounds {
            let (max_x, max_y) = match self.limits.clamp_policy {
                BoundsClampPolicy::Contain => {
                    let vis_w = if self.size.width > 0.0 {
                        (self.size.width / self.zoom_x).min(COORDINATE_LIMIT)
                    } else {
                        0.0
                    };
                    let vis_h = if self.size.height > 0.0 {
                        (self.size.height / self.zoom_y).min(COORDINATE_LIMIT)
                    } else {
                        0.0
                    };
                    (
                        (bounds.right() - vis_w).max(bounds.x),
                        (bounds.bottom() - vis_h).max(bounds.y),
                    )
                }
                BoundsClampPolicy::AllowTailOverscroll => (bounds.right(), bounds.bottom()),
            };
            self.origin_x = self.origin_x.clamp(bounds.x, max_x);
            self.origin_y = self.origin_y.clamp(bounds.y, max_y);
        }
        self
    }

    /// World-space rectangle currently visible inside the viewport (`CanvasRect::ZERO` if zero-sized).
    pub fn visible_world_rect(&self) -> CanvasRect {
        if self.size.is_empty() {
            return CanvasRect::ZERO;
        }
        let width = sanitize_extent(self.size.width / self.zoom_x);
        let height = sanitize_extent(self.size.height / self.zoom_y);
        CanvasRect::new(self.origin_x, self.origin_y, width, height)
    }

    /// Visible tick range `[start, end]` clamped to `[0, MAX_TIME]`.
    pub fn visible_tick_range(&self) -> (Tick, Tick) {
        let vis = self.visible_world_rect();
        if vis.is_empty() {
            let at = world_x_to_tick(self.origin_x);
            return (at, at);
        }
        let start = world_x_to_tick(vis.x.floor());
        let end = world_x_to_tick(vis.right().ceil());
        if start <= end {
            (start, end)
        } else {
            (end, start)
        }
    }

    pub fn world_to_screen(&self, point: CanvasPoint) -> CanvasPoint {
        let p = point.sanitized();
        CanvasPoint::new(
            sanitize_coord((p.x - self.origin_x) * self.zoom_x),
            sanitize_coord((p.y - self.origin_y) * self.zoom_y),
        )
    }

    pub fn screen_to_world(&self, point: CanvasPoint) -> CanvasPoint {
        let p = point.sanitized();
        CanvasPoint::new(
            sanitize_coord(self.origin_x + p.x / self.zoom_x),
            sanitize_coord(self.origin_y + p.y / self.zoom_y),
        )
    }

    pub fn world_to_screen_snapped(&self, point: CanvasPoint) -> CanvasPoint {
        let screen = self.world_to_screen(point);
        CanvasPoint::new(self.dpi.snap_coord(screen.x), self.dpi.snap_coord(screen.y))
    }

    pub fn tick_to_screen_x(&self, tick: Tick) -> f64 {
        sanitize_coord((tick.0 as f64 - self.origin_x) * self.zoom_x)
    }

    pub fn screen_x_to_tick(&self, screen_x: f64) -> Tick {
        let world_x = self.origin_x + sanitize_coord(screen_x) / self.zoom_x;
        world_x_to_tick(world_x.round())
    }

    pub fn world_rect_to_screen(&self, rect: CanvasRect) -> CanvasRect {
        if rect.is_empty() {
            return CanvasRect::ZERO;
        }
        let x0 = sanitize_coord((rect.x - self.origin_x) * self.zoom_x);
        let y0 = sanitize_coord((rect.y - self.origin_y) * self.zoom_y);
        let x1 = sanitize_coord((rect.right() - self.origin_x) * self.zoom_x);
        let y1 = sanitize_coord((rect.bottom() - self.origin_y) * self.zoom_y);
        CanvasRect::from_ltrb(x0, y0, x1, y1)
    }

    pub fn world_rect_to_screen_snapped(&self, rect: CanvasRect) -> CanvasRect {
        self.dpi.snap_rect_edges(self.world_rect_to_screen(rect))
    }

    pub fn screen_rect_to_world(&self, rect: CanvasRect) -> CanvasRect {
        if rect.is_empty() {
            return CanvasRect::ZERO;
        }
        let x0 = sanitize_coord(self.origin_x + rect.x / self.zoom_x);
        let y0 = sanitize_coord(self.origin_y + rect.y / self.zoom_y);
        let x1 = sanitize_coord(self.origin_x + rect.right() / self.zoom_x);
        let y1 = sanitize_coord(self.origin_y + rect.bottom() / self.zoom_y);
        CanvasRect::from_ltrb(x0, y0, x1, y1)
    }

    /// Translates the viewport by logical screen-pixel deltas `(dx_px, dy_px)`.
    ///
    /// Positive `dx_px` scrolls the viewport right (increasing `origin_x`), matching scrollbar deltas.
    pub fn pan_screen(mut self, dx_px: f64, dy_px: f64) -> Self {
        let dx = if dx_px.is_finite() {
            sanitize_coord(dx_px)
        } else {
            0.0
        };
        let dy = if dy_px.is_finite() {
            sanitize_coord(dy_px)
        } else {
            0.0
        };
        self.origin_x = sanitize_coord(self.origin_x + dx / self.zoom_x);
        self.origin_y = sanitize_coord(self.origin_y + dy / self.zoom_y);
        self.clamped()
    }

    /// Translates the viewport directly in world units.
    pub fn pan_world(mut self, dx_world: f64, dy_world: f64) -> Self {
        let dx = if dx_world.is_finite() {
            sanitize_coord(dx_world)
        } else {
            0.0
        };
        let dy = if dy_world.is_finite() {
            sanitize_coord(dy_world)
        } else {
            0.0
        };
        self.origin_x = sanitize_coord(self.origin_x + dx);
        self.origin_y = sanitize_coord(self.origin_y + dy);
        self.clamped()
    }

    /// Cursor-anchored zoom: scales `zoom_x` and `zoom_y` while keeping the world point under
    /// `anchor_screen` pinned at `anchor_screen` even when hitting zoom limits.
    pub fn zoom_at_screen(
        mut self,
        anchor_screen: CanvasPoint,
        factor_x: f64,
        factor_y: f64,
    ) -> Self {
        if !anchor_screen.is_finite() {
            return self.clamped();
        }
        let anchor = anchor_screen.sanitized();
        let next_zoom_x = if factor_x.is_finite() && factor_x > 0.0 {
            sanitize_zoom(
                self.zoom_x * factor_x,
                self.limits.min_zoom_x,
                self.limits.max_zoom_x,
            )
        } else {
            self.zoom_x
        };
        let next_zoom_y = if factor_y.is_finite() && factor_y > 0.0 {
            sanitize_zoom(
                self.zoom_y * factor_y,
                self.limits.min_zoom_y,
                self.limits.max_zoom_y,
            )
        } else {
            self.zoom_y
        };
        let anchor_world_x = self.origin_x + anchor.x / self.zoom_x;
        let anchor_world_y = self.origin_y + anchor.y / self.zoom_y;
        self.zoom_x = next_zoom_x;
        self.zoom_y = next_zoom_y;
        self.origin_x = sanitize_coord(anchor_world_x - anchor.x / self.zoom_x);
        self.origin_y = sanitize_coord(anchor_world_y - anchor.y / self.zoom_y);
        self.clamped()
    }

    pub fn zoom_x_at(self, anchor_screen_x: f64, factor_x: f64) -> Self {
        self.zoom_at_screen(CanvasPoint::new(anchor_screen_x, 0.0), factor_x, 1.0)
    }

    pub fn zoom_y_at(self, anchor_screen_y: f64, factor_y: f64) -> Self {
        self.zoom_at_screen(CanvasPoint::new(0.0, anchor_screen_y), 1.0, factor_y)
    }

    pub fn zoom_uniform_at(self, anchor_screen: CanvasPoint, factor: f64) -> Self {
        self.zoom_at_screen(anchor_screen, factor, factor)
    }

    /// Fits `target` world bounds inside the viewport with logical `padding_px` margin.
    pub fn fit_world_rect(
        mut self,
        target: CanvasRect,
        padding_px: f64,
        preserve_aspect: bool,
    ) -> Self {
        if self.size.is_empty() || target.is_empty() {
            return self.clamped();
        }
        let pad = if padding_px.is_finite() && padding_px > 0.0 {
            padding_px
        } else {
            0.0
        };
        let avail_w = (self.size.width - 2.0 * pad).max(1.0);
        let avail_h = (self.size.height - 2.0 * pad).max(1.0);
        let mut zx = sanitize_zoom(
            avail_w / target.width,
            self.limits.min_zoom_x,
            self.limits.max_zoom_x,
        );
        let mut zy = sanitize_zoom(
            avail_h / target.height,
            self.limits.min_zoom_y,
            self.limits.max_zoom_y,
        );
        if preserve_aspect {
            let uniform = zx.min(zy);
            zx = sanitize_zoom(uniform, self.limits.min_zoom_x, self.limits.max_zoom_x);
            zy = sanitize_zoom(uniform, self.limits.min_zoom_y, self.limits.max_zoom_y);
        }
        self.zoom_x = zx;
        self.zoom_y = zy;
        let center = target.center();
        self.origin_x = sanitize_coord(center.x - (self.size.width * 0.5) / self.zoom_x);
        self.origin_y = sanitize_coord(center.y - (self.size.height * 0.5) / self.zoom_y);
        self.clamped()
    }

    /// Keeps `target_x` (e.g. live playhead) inside the visible horizontal window with lead margin.
    pub fn follow_world_x(mut self, target_x: f64, left_margin_ratio: f64) -> Self {
        if self.size.is_empty() || !target_x.is_finite() {
            return self.clamped();
        }
        let target = sanitize_coord(target_x);
        let vis = self.visible_world_rect();
        if target >= vis.x && target < vis.right() {
            return self;
        }
        let margin = if left_margin_ratio.is_finite() {
            left_margin_ratio.clamp(0.0, 0.5)
        } else {
            0.125
        };
        self.origin_x = sanitize_coord(target - (self.size.width * margin) / self.zoom_x);
        self.clamped()
    }

    /// Maps semantic logical canvas coordinates into presentation space during drawer/Peek motion
    /// (R2 §4.4 semantic vs presentation coordinate split).
    pub fn semantic_to_presentation(
        screen_point: CanvasPoint,
        presentation_offset: CanvasPoint,
    ) -> CanvasPoint {
        screen_point.translate(presentation_offset.x, presentation_offset.y)
    }

    /// Inverse of `semantic_to_presentation` for consistent hit-testing during animated layout motion.
    pub fn presentation_to_semantic(
        presentation_point: CanvasPoint,
        presentation_offset: CanvasPoint,
    ) -> CanvasPoint {
        let offset = presentation_offset.sanitized();
        presentation_point.translate(-offset.x, -offset.y)
    }
}

fn sanitize_zoom(zoom: f64, min_zoom: f64, max_zoom: f64) -> f64 {
    if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(min_zoom, max_zoom)
    } else {
        1.0_f64.clamp(min_zoom, max_zoom)
    }
}

fn world_x_to_tick(world_x: f64) -> Tick {
    if !world_x.is_finite() {
        return Tick::ZERO;
    }
    Tick(world_x.clamp(0.0, MAX_TIME as f64) as i64)
}
