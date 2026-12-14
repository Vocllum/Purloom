use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::{Color, DamageRegionSet, Image, Point, RasterError, Rect};

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
/// Default stroke miter limit matching `tiny_skia::Stroke::default().miter_limit`.
pub(crate) const DEFAULT_MITER_LIMIT: f32 = 4.0;
static NEXT_MASK_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_BITMAP_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RibbonPoint {
    pub at: Point,
    pub width: f32,
}

#[inline]
pub(crate) fn apply_ceramic_warmth(highlight: Color, warmth: f32) -> Color {
    let w = if warmth.is_finite() {
        warmth.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if w > 0.0 {
        highlight
            .mix(Color::rgb(0xFF, 0xFB, 0xEE), w * 0.28)
            .with_alpha(highlight.a)
    } else if w < 0.0 {
        highlight
            .mix(Color::rgb(0xDC, 0xE8, 0xFF), (-w) * 0.28)
            .with_alpha(highlight.a)
    } else {
        highlight
    }
}

/// Coverage bitmap, one byte per pixel, row-major.
#[derive(Clone, Debug)]
pub struct Mask {
    id: u64,
    coverage_hash: u64,
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

impl Mask {
    pub fn new(width: u32, height: u32, coverage: Vec<u8>) -> Option<Self> {
        let expected = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
        if width == 0 || height == 0 || coverage.len() != expected {
            return None;
        }
        let mut h = FnvHasher::new();
        h.write_bytes(&coverage);
        let coverage_hash = h.finish();
        Some(Self {
            id: NEXT_MASK_ID.fetch_add(1, Ordering::Relaxed),
            coverage_hash,
            width,
            height,
            coverage,
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn coverage_hash(&self) -> u64 {
        self.coverage_hash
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

impl PartialEq for Mask {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.coverage_hash == other.coverage_hash
            && self.coverage == other.coverage
    }
}

impl Eq for Mask {}

/// Premultiplied RGBA8 bitmap for `Command::Image` and `Command::ImageStyled`.
#[derive(Clone, Debug)]
pub struct Bitmap {
    id: u64,
    rgba_hash: u64,
    width: u32,
    height: u32,
    rgba_premul: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32, rgba_premul: Vec<u8>) -> Option<Self> {
        let expected = usize::try_from(u64::from(width) * u64::from(height) * 4).ok()?;
        if width == 0 || height == 0 || rgba_premul.len() != expected {
            return None;
        }
        let mut h = FnvHasher::new();
        h.write_bytes(&rgba_premul);
        let rgba_hash = h.finish();
        Some(Self {
            id: NEXT_BITMAP_ID.fetch_add(1, Ordering::Relaxed),
            rgba_hash,
            width,
            height,
            rgba_premul,
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn rgba_hash(&self) -> u64 {
        self.rgba_hash
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgba_premul(&self) -> &[u8] {
        &self.rgba_premul
    }
}

impl PartialEq for Bitmap {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.rgba_hash == other.rgba_hash
            && self.rgba_premul == other.rgba_premul
    }
}

impl Eq for Bitmap {}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ImageFit {
    #[default]
    Stretch,
    Cover,
    Contain,
    Tile {
        tile_w: f32,
        tile_h: f32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImageFilter {
    Nearest,
    #[default]
    Bilinear,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathVerb {
    MoveTo(Point),
    LineTo(Point),
    QuadTo(Point, Point),
    CubicTo(Point, Point, Point),
    Close,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PathData {
    verbs: Vec<PathVerb>,
}

impl PathData {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, point: Point) -> &mut Self {
        self.verbs.push(PathVerb::MoveTo(point));
        self
    }

    pub fn line_to(&mut self, point: Point) -> &mut Self {
        self.verbs.push(PathVerb::LineTo(point));
        self
    }

    pub fn quad_to(&mut self, control: Point, to: Point) -> &mut Self {
        self.verbs.push(PathVerb::QuadTo(control, to));
        self
    }

    pub fn cubic_to(&mut self, control1: Point, control2: Point, to: Point) -> &mut Self {
        self.verbs.push(PathVerb::CubicTo(control1, control2, to));
        self
    }

    pub fn close(&mut self) -> &mut Self {
        self.verbs.push(PathVerb::Close);
        self
    }

    pub fn verbs(&self) -> &[PathVerb] {
        &self.verbs
    }

    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }

    /// Conservative axis-aligned bounding box over all control and anchor points.
    pub fn bounds(&self) -> Option<Rect> {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut include = |p: Point| {
            if p.x.is_finite() && p.y.is_finite() {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
        };
        for &verb in &self.verbs {
            match verb {
                PathVerb::MoveTo(p) | PathVerb::LineTo(p) => include(p),
                PathVerb::QuadTo(c, p) => {
                    include(c);
                    include(p);
                }
                PathVerb::CubicTo(c1, c2, p) => {
                    include(c1);
                    include(c2);
                    include(p);
                }
                PathVerb::Close => {}
            }
        }
        if min_x.is_finite() && max_x.is_finite() {
            Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineCapStyle {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineJoinStyle {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrokeStyle {
    pub width: f32,
    pub cap: LineCapStyle,
    pub join: LineJoinStyle,
    pub dash: Option<Arc<[f32]>>,
    pub color: Color,
}

impl StrokeStyle {
    pub fn new(width: f32, color: Color) -> Self {
        Self {
            width,
            cap: LineCapStyle::Butt,
            join: LineJoinStyle::Miter,
            dash: None,
            color,
        }
    }
}

/// Optional backdrop effect applied beneath a pushed compositing layer (D29).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backdrop {
    Blur { radius: f32 },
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
    Tile {
        rect: Rect,
        mask: Arc<Mask>,
        color: Color,
    },
    /// Restricts later commands to the intersection of all pushed rectangles.
    PushClip(Rect),
    PopClip,
    /// Soft analytic shadow cast around a rounded rectangle.
    Shadow {
        rect: Rect,
        radius: f32,
        blur: f32,
        spread: f32,
        offset: Point,
        color: Color,
    },
    /// Arbitrary-axis multi-stop linear gradient inside a rounded rectangle.
    LinearGradient {
        rect: Rect,
        radius: f32,
        from: Point,
        to: Point,
        stops: Arc<[(f32, Color)]>,
    },
    /// General vector path (lines, quadratic/cubic Béziers) with optional fill and dashed stroke.
    Path {
        path: Arc<PathData>,
        fill: Option<Color>,
        stroke: Option<StrokeStyle>,
    },
    /// Premultiplied RGBA bitmap scaled to `rect`.
    Image {
        rect: Rect,
        image: Arc<Bitmap>,
        filter: ImageFilter,
    },
    /// Premultiplied RGBA bitmap with `ImageFit`, per-corner radii clipping, and RGBA tint.
    ImageStyled {
        rect: Rect,
        image: Arc<Bitmap>,
        fit: ImageFit,
        radii: [f32; 4],
        tint: Color,
    },
    /// Restricts later commands to the intersection of all clips, with rounded corners.
    PushRoundedClip {
        rect: Rect,
        radius: f32,
    },
    /// Starts an isolated compositing group with optional opacity and D29 backdrop blur.
    PushLayer {
        bounds: Rect,
        opacity: f32,
        backdrop: Option<Backdrop>,
    },
    PopLayer,
    /// Analytic inner shadow or crisp inner highlight (Figma `I1 Well` and `E1/E2/E4` top sheen).
    InnerShadow {
        rect: Rect,
        radius: f32,
        blur: f32,
        spread: f32,
        offset: Point,
        color: Color,
    },
    /// Per-corner rounded rectangle (`radii = [tl, tr, br, bl]`) with optional inset border.
    RoundedRect {
        rect: Rect,
        radii: [f32; 4],
        fill: Color,
        border_width: f32,
        border_color: Color,
    },
    /// GPU procedural atmosphere backdrop (`0=Day`, `1=Night`, `2=Meadow`, `3=Tide Ocean`).
    BackdropShader {
        rect: Rect,
        radius: f32,
        variant: u32,
        time_sec: f32,
        primary: Color,
        secondary: Color,
    },
    /// Anodized brushed-metal panel with anisotropic grain and 1 px top/bottom chamfers.
    BrushedMetal {
        rect: Rect,
        radius: [f32; 4],
        base: Color,
        tint: Color,
        chamfer_light: Color,
        chamfer_shade: Color,
        grain_strength: f32,
    },
    /// Tactile glazed ceramic cap with radial dome lighting and 1 px top/bottom catchlights.
    CeramicCap {
        rect: Rect,
        radii: [f32; 4],
        base: Color,
        highlight: Color,
        rim_light: Color,
        rim_shade: Color,
        gloss: f32,
        warmth: f32,
    },
    /// Sunlit silica sand clip header (`[r, r, 0, 0]`) with dual-scale grain and shoreline seam.
    ClipSandHeader {
        rect: Rect,
        radii: [f32; 4],
        base_sand: Color,
        track_color: Color,
        grain_strength: f32,
        shoreline_foam: f32,
    },
    /// Single-pass translucent sea-glass clip body with diagonal sheen, caustic shimmer, and rim.
    ClipSeaGlassBody {
        rect: Rect,
        radii: [f32; 4],
        track_color: Color,
        glass_tint: Color,
        body_opacity: f32,
        rim_alpha: f32,
    },
}

impl Command {
    /// Conservative logical bounding rectangle of this command for culling and damage tracking.
    ///
    /// Returns `None` for clip/layer stack control markers and degenerate empty primitives.
    pub fn bounds(&self, scale: f32) -> Option<Rect> {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        match self {
            Self::Rect { rect, .. }
            | Self::Outline { rect, .. }
            | Self::Gradient { rect, .. }
            | Self::LinearGradient { rect, .. }
            | Self::Tile { rect, .. }
            | Self::Image { rect, .. }
            | Self::ImageStyled { rect, .. }
            | Self::InnerShadow { rect, .. }
            | Self::RoundedRect { rect, .. }
            | Self::BackdropShader { rect, .. }
            | Self::BrushedMetal { rect, .. }
            | Self::CeramicCap { rect, .. }
            | Self::ClipSandHeader { rect, .. }
            | Self::ClipSeaGlassBody { rect, .. } => (!rect.is_empty()).then_some(*rect),
            Self::Line {
                from, to, width, ..
            } => {
                if !from.x.is_finite()
                    || !from.y.is_finite()
                    || !to.x.is_finite()
                    || !to.y.is_finite()
                    || !width.is_finite()
                    || *width <= 0.0
                {
                    return None;
                }
                let pad = *width * 0.5;
                let min_x = from.x.min(to.x) - pad;
                let min_y = from.y.min(to.y) - pad;
                let max_x = from.x.max(to.x) + pad;
                let max_y = from.y.max(to.y) + pad;
                Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
            }
            Self::Circle { center, radius, .. } => {
                if !center.x.is_finite()
                    || !center.y.is_finite()
                    || !radius.is_finite()
                    || *radius <= 0.0
                {
                    return None;
                }
                Some(Rect::new(
                    center.x - *radius,
                    center.y - *radius,
                    *radius * 2.0,
                    *radius * 2.0,
                ))
            }
            Self::Arc {
                center,
                radius,
                width,
                sweep,
                ..
            } => {
                if !center.x.is_finite()
                    || !center.y.is_finite()
                    || !radius.is_finite()
                    || *radius <= 0.0
                    || !width.is_finite()
                    || *width <= 0.0
                    || !sweep.is_finite()
                    || *sweep == 0.0
                {
                    return None;
                }
                let outer = *radius + *width * 0.5;
                Some(Rect::new(
                    center.x - outer,
                    center.y - outer,
                    outer * 2.0,
                    outer * 2.0,
                ))
            }
            Self::Ribbon { points, .. } => {
                let mut bounds: Option<Rect> = None;
                for point in points {
                    if !point.at.x.is_finite()
                        || !point.at.y.is_finite()
                        || !point.width.is_finite()
                    {
                        continue;
                    }
                    let half = point.width.max(0.0) * 0.5;
                    let rect = Rect::new(
                        point.at.x - half,
                        point.at.y - half,
                        (half * 2.0).max(f32::EPSILON),
                        (half * 2.0).max(f32::EPSILON),
                    );
                    bounds = Some(match bounds {
                        Some(acc) => acc.union(rect),
                        None => rect,
                    });
                }
                bounds
            }
            Self::Polygon { points, .. } => {
                if points.len() < 3
                    || points
                        .iter()
                        .any(|point| !point.x.is_finite() || !point.y.is_finite())
                {
                    return None;
                }
                let mut min_x = f32::INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for point in points {
                    min_x = min_x.min(point.x);
                    min_y = min_y.min(point.y);
                    max_x = max_x.max(point.x);
                    max_y = max_y.max(point.y);
                }
                let rect = Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
                (!rect.is_empty()).then_some(rect)
            }
            Self::Mask { x, y, mask, .. } => Some(Rect::new(
                *x as f32 / scale,
                *y as f32 / scale,
                mask.width() as f32 / scale,
                mask.height() as f32 / scale,
            )),
            Self::Shadow {
                rect,
                blur,
                spread,
                offset,
                ..
            } => {
                if rect.is_empty()
                    || !offset.x.is_finite()
                    || !offset.y.is_finite()
                    || !blur.is_finite()
                    || !spread.is_finite()
                {
                    return None;
                }
                let margin = spread.max(0.0) + blur.max(0.0) * 3.0;
                let shifted = rect.translate(offset.x, offset.y).inflate(margin);
                (!shifted.is_empty()).then_some(shifted)
            }
            Self::Path { path, fill, stroke } => {
                if fill.is_none() && stroke.is_none() {
                    return None;
                }
                let raw = path.bounds()?;
                let pad = stroke
                    .as_ref()
                    .filter(|style| style.width.is_finite() && style.width > 0.0)
                    .map_or(0.0, |style| {
                        let join_factor = match style.join {
                            LineJoinStyle::Miter => DEFAULT_MITER_LIMIT,
                            LineJoinStyle::Round | LineJoinStyle::Bevel => 1.0,
                        };
                        let cap_factor = match style.cap {
                            LineCapStyle::Square => std::f32::consts::SQRT_2,
                            LineCapStyle::Butt | LineCapStyle::Round => 1.0,
                        };
                        style.width * 0.5 * join_factor.max(cap_factor)
                    });
                let padded = Rect::new(
                    raw.x - pad,
                    raw.y - pad,
                    (raw.width + pad * 2.0).max(f32::EPSILON),
                    (raw.height + pad * 2.0).max(f32::EPSILON),
                );
                (!padded.is_empty()).then_some(padded)
            }
            Self::PushLayer { bounds, .. } => (!bounds.is_empty()).then_some(*bounds),
            Self::PushClip(_) | Self::PushRoundedClip { .. } | Self::PopClip | Self::PopLayer => {
                None
            }
        }
    }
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

    pub fn from_commands(
        width: u32,
        height: u32,
        scale: f32,
        background: Color,
        commands: Vec<Command>,
    ) -> Self {
        Self {
            commands,
            ..Self::with_scale(width, height, scale, background)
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

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn extend(&mut self, commands: impl IntoIterator<Item = Command>) {
        self.commands.extend(commands);
    }

    pub fn clear(&mut self) {
        self.commands.clear();
    }

    /// Logical viewport bounds `(0, 0, width / scale, height / scale)`.
    pub fn logical_bounds(&self) -> Rect {
        Rect::new(
            0.0,
            0.0,
            self.width as f32 / self.scale,
            self.height as f32 / self.scale,
        )
    }

    /// Deterministic canonical 64-bit hash of scene metadata and all commands.
    pub fn content_hash(&self) -> u64 {
        hash_scene(self)
    }
}

/// Stable identifier for a retained visual layer (track lane, ruler, waveform tile, chrome band).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub u64);

impl LayerId {
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Deterministically derives a collision-resistant layer ID from a namespace and stable key.
    pub fn keyed(namespace: u64, key: u64) -> Self {
        let mut h = FnvHasher::new();
        h.write_u64(namespace);
        h.write_u64(key);
        Self(h.finish())
    }
}

/// Caller-supplied validity revision key for a retained layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerKey(pub u64);

impl LayerKey {
    pub const fn new(key: u64) -> Self {
        Self(key)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }

    pub fn mix(self, extra: u64) -> Self {
        let mut h = FnvHasher::new();
        h.write_u64(self.0);
        h.write_u64(extra);
        Self(h.finish())
    }
}

/// Explicit z-order band for layered UI composition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ZBand {
    #[default]
    Base,
    Content,
    Chrome,
    Overlay,
    Popup,
    Modal,
    Tooltip,
}

/// Cached static/semi-static vector layer composited onto the base framebuffer.
#[derive(Clone, Debug, PartialEq)]
pub struct RetainedLayer {
    pub id: LayerId,
    pub bounds: Rect,
    pub content_hash: u64,
    pub commands: Vec<Command>,
}

impl RetainedLayer {
    pub fn new(id: LayerId, bounds: Rect, content_hash: u64, commands: Vec<Command>) -> Self {
        Self {
            id,
            bounds,
            content_hash,
            commands,
        }
    }

    /// Constructs a retained layer and derives a deterministic `content_hash` from `commands`.
    pub fn from_commands(id: LayerId, bounds: Rect, commands: Vec<Command>) -> Self {
        let content_hash = hash_commands(&commands);
        Self {
            id,
            bounds,
            content_hash,
            commands,
        }
    }

    pub fn empty(id: LayerId, bounds: Rect) -> Self {
        Self {
            id,
            bounds,
            content_hash: hash_commands(&[]),
            commands: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn recompute_hash(&mut self) -> u64 {
        self.content_hash = hash_commands(&self.commands);
        self.content_hash
    }
}

/// High-frequency transient overlay channel (playheads, peak meters, drag ghosts) decoupled from
/// static layout and retained layer rasterization.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HighFreqOverlay {
    pub playheads: Vec<Rect>,
    pub meter_bars: Vec<(Rect, Color)>,
    /// Live readouts are refreshed independently of drag previews retained across input dispatch.
    pub telemetry: Vec<Command>,
    pub drag_ghosts: Vec<Command>,
}

impl HighFreqOverlay {
    /// Default playhead accent matching Purloom's Day theme (`ACCENT_PLAYHEAD`).
    pub const DEFAULT_PLAYHEAD_COLOR: Color = Color::rgb(0xA0, 0x7A, 0x2A);

    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.playheads.is_empty()
            && self.meter_bars.is_empty()
            && self.telemetry.is_empty()
            && self.drag_ghosts.is_empty()
    }

    pub fn clear(&mut self) {
        self.playheads.clear();
        self.meter_bars.clear();
        self.telemetry.clear();
        self.drag_ghosts.clear();
    }

    pub fn push_playhead(&mut self, rect: Rect) {
        self.playheads.push(rect);
    }

    pub fn push_meter_bar(&mut self, rect: Rect, color: Color) {
        self.meter_bars.push((rect, color));
    }

    pub fn push_ghost(&mut self, command: Command) {
        self.drag_ghosts.push(command);
    }

    pub fn extend_ghosts(&mut self, commands: impl IntoIterator<Item = Command>) {
        self.drag_ghosts.extend(commands);
    }

    /// Appends a clockwise progress or live-modulation ring arc into the overlay ghost channel.
    pub fn push_ring(&mut self, rect: Rect, fraction: f32, width: f32, color: Color) {
        if rect.is_empty() || !fraction.is_finite() || !width.is_finite() || width <= 0.0 {
            return;
        }
        let clamped = fraction.clamp(0.0, 1.0);
        if clamped <= 0.0 {
            return;
        }
        let radius = (rect.width.min(rect.height) - width) * 0.5;
        if radius <= 0.0 {
            return;
        }
        self.drag_ghosts.push(Command::Arc {
            center: rect.center(),
            radius,
            start: -FRAC_PI_2,
            sweep: clamped * TAU,
            width,
            color,
        });
    }

    /// Appends a hover or selection highlight rectangle into the overlay channel.
    pub fn push_highlight(&mut self, rect: Rect, radius: f32, color: Color) {
        if !rect.is_empty() {
            self.drag_ghosts.push(Command::Rect {
                rect,
                radius,
                color,
            });
        }
    }

    pub fn to_commands(&self, playhead_color: Color) -> Vec<Command> {
        let mut out = Vec::with_capacity(
            self.playheads.len()
                + self.meter_bars.len()
                + self.telemetry.len()
                + self.drag_ghosts.len(),
        );
        for &rect in &self.playheads {
            out.push(Command::Rect {
                rect,
                radius: 0.0,
                color: playhead_color,
            });
        }
        for &(rect, color) in &self.meter_bars {
            out.push(Command::Rect {
                rect,
                radius: 0.0,
                color,
            });
        }
        out.extend(self.telemetry.iter().cloned());
        out.extend(self.drag_ghosts.iter().cloned());
        out
    }

    pub fn to_overlay_scene(&self, playhead_color: Color) -> OverlayScene {
        OverlayScene::from_high_freq(self, playhead_color)
    }

    /// Returns a copy of this overlay with all playheads, meter bars, and dynamic commands
    /// subtracted or clipped against `occluders` in logical coordinates.
    pub fn occluded(&self, occluders: &[Rect], scale: f32) -> Self {
        if occluders.iter().all(|r| r.is_empty()) {
            return self.clone();
        }
        let mut playheads = Vec::with_capacity(self.playheads.len());
        for &rect in &self.playheads {
            if rect.is_empty() {
                continue;
            }
            if !occluders
                .iter()
                .any(|o| !o.is_empty() && rect.intersects(*o))
            {
                playheads.push(rect);
            } else {
                playheads.extend(subtract_occluders_from_rect(rect, occluders));
            }
        }
        let mut meter_bars = Vec::with_capacity(self.meter_bars.len());
        for &(rect, color) in &self.meter_bars {
            if rect.is_empty() {
                continue;
            }
            if !occluders
                .iter()
                .any(|o| !o.is_empty() && rect.intersects(*o))
            {
                meter_bars.push((rect, color));
            } else {
                for piece in subtract_occluders_from_rect(rect, occluders) {
                    meter_bars.push((piece, color));
                }
            }
        }
        let mut telemetry = Vec::with_capacity(self.telemetry.len());
        append_occluded_commands(&self.telemetry, occluders, scale, &mut telemetry);
        let mut drag_ghosts = Vec::with_capacity(self.drag_ghosts.len());
        append_occluded_commands(&self.drag_ghosts, occluders, scale, &mut drag_ghosts);
        Self {
            playheads,
            meter_bars,
            telemetry,
            drag_ghosts,
        }
    }

    /// Computes a conservative logical damage set covering all overlay primitives.
    pub fn damage_region(&self, scale: f32) -> DamageRegionSet {
        self.to_overlay_scene(Self::DEFAULT_PLAYHEAD_COLOR)
            .damage_region(scale)
    }
}

/// Standalone high-frequency overlay scene for playheads, real-time telemetry meters, drag ghosts,
/// modulation rings, hover highlights, and spring-animated presentation overlays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayScene {
    pub playheads: Vec<(Rect, Color)>,
    pub meter_bars: Vec<(Rect, Color)>,
    pub commands: Vec<Command>,
}

impl OverlayScene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_high_freq(overlay: &HighFreqOverlay, playhead_color: Color) -> Self {
        Self {
            playheads: overlay
                .playheads
                .iter()
                .copied()
                .map(|rect| (rect, playhead_color))
                .collect(),
            meter_bars: overlay.meter_bars.clone(),
            commands: overlay
                .telemetry
                .iter()
                .chain(&overlay.drag_ghosts)
                .cloned()
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.playheads.is_empty() && self.meter_bars.is_empty() && self.commands.is_empty()
    }

    pub fn clear(&mut self) {
        self.playheads.clear();
        self.meter_bars.clear();
        self.commands.clear();
    }

    pub fn push_playhead(&mut self, rect: Rect, color: Color) {
        self.playheads.push((rect, color));
    }

    pub fn push_meter_bar(&mut self, rect: Rect, color: Color) {
        self.meter_bars.push((rect, color));
    }

    pub fn push_ring(&mut self, rect: Rect, fraction: f32, width: f32, color: Color) {
        if rect.is_empty() || !fraction.is_finite() || !width.is_finite() || width <= 0.0 {
            return;
        }
        let clamped = fraction.clamp(0.0, 1.0);
        if clamped <= 0.0 {
            return;
        }
        let radius = (rect.width.min(rect.height) - width) * 0.5;
        if radius <= 0.0 {
            return;
        }
        self.commands.push(Command::Arc {
            center: rect.center(),
            radius,
            start: -FRAC_PI_2,
            sweep: clamped * TAU,
            width,
            color,
        });
    }

    pub fn push_highlight(&mut self, rect: Rect, radius: f32, color: Color) {
        if !rect.is_empty() {
            self.commands.push(Command::Rect {
                rect,
                radius,
                color,
            });
        }
    }

    pub fn push_command(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn extend_commands(&mut self, commands: impl IntoIterator<Item = Command>) {
        self.commands.extend(commands);
    }

    pub fn to_commands(&self) -> Vec<Command> {
        let mut out =
            Vec::with_capacity(self.playheads.len() + self.meter_bars.len() + self.commands.len());
        for &(rect, color) in &self.playheads {
            out.push(Command::Rect {
                rect,
                radius: 0.0,
                color,
            });
        }
        for &(rect, color) in &self.meter_bars {
            out.push(Command::Rect {
                rect,
                radius: 0.0,
                color,
            });
        }
        out.extend(self.commands.iter().cloned());
        out
    }

    /// Conservative logical damage covering every overlay primitive (including anti-aliasing margin).
    ///
    /// Keeps semantically distinct overlay channels (playheads, meter banks, modulation/ghost
    /// commands) spatially clustered so high-density overlays (e.g. 64 stereo meters + 16 mod
    /// rings + moving playhead) stay bounded below `MAX_DAMAGE_RECTS` without collapsing across
    /// unrelated viewport panes.
    pub fn damage_region(&self, scale: f32) -> DamageRegionSet {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let aa_pad = 1.5 / scale.max(1e-6);

        let mut playhead_rects = Vec::with_capacity(self.playheads.len());
        for &(rect, _) in &self.playheads {
            if !rect.is_empty() {
                playhead_rects.push(rect.inflate(aa_pad));
            }
        }

        let mut meter_rects = Vec::with_capacity(self.meter_bars.len());
        for &(rect, _) in &self.meter_bars {
            if !rect.is_empty() {
                meter_rects.push(rect.inflate(aa_pad));
            }
        }

        let mut cmd_rects = Vec::with_capacity(self.commands.len());
        let mut clip_stack: Vec<Rect> = Vec::new();
        for command in &self.commands {
            match command {
                Command::PushClip(rect) | Command::PushRoundedClip { rect, .. } => {
                    let next = clip_stack
                        .last()
                        .map_or(*rect, |outer| outer.intersect(*rect));
                    clip_stack.push(next);
                }
                Command::PopClip => {
                    clip_stack.pop();
                }
                Command::PopLayer => {}
                other => {
                    if let Some(mut bounds) = other.bounds(scale) {
                        bounds = bounds.inflate(aa_pad);
                        if let Some(&clip) = clip_stack.last() {
                            bounds = bounds.clamp_to(clip.inflate(aa_pad));
                        }
                        if !bounds.is_empty() {
                            cmd_rects.push(bounds);
                        }
                    }
                }
            }
        }

        coalesce_touching_rects(&mut playhead_rects);
        coalesce_touching_rects(&mut meter_rects);
        coalesce_touching_rects(&mut cmd_rects);

        // Keep total overlay rects <= MAX_DAMAGE_RECTS / 2 (8) so combining previous and current
        // frame overlay damage in Compositor::compose_overlay_fast never exceeds MAX_DAMAGE_RECTS.
        let total = playhead_rects.len() + meter_rects.len() + cmd_rects.len();
        if total > 8 {
            compact_channel_rects(&mut playhead_rects, 2);
            compact_channel_rects(&mut meter_rects, 2);
            compact_channel_rects(&mut cmd_rects, 4);
        }

        let mut damage = DamageRegionSet::new();
        damage.extend(playhead_rects);
        damage.extend(meter_rects);
        damage.extend(cmd_rects);
        damage
    }

    /// Composites this overlay directly onto a static `Image` without rebuilding static layers.
    pub fn composite_onto(&self, static_image: &Image, scale: f32) -> Result<Image, RasterError> {
        let commands = self.to_commands();
        crate::raster::composite_commands_onto(static_image, scale, &commands)
    }

    /// Returns a copy of this overlay with all playheads, meter bars, and dynamic commands
    /// subtracted or clipped against `occluders` in logical coordinates.
    pub fn occluded(&self, occluders: &[Rect], scale: f32) -> Self {
        if occluders.iter().all(|r| r.is_empty()) {
            return self.clone();
        }
        let mut playheads = Vec::with_capacity(self.playheads.len());
        for &(rect, color) in &self.playheads {
            if rect.is_empty() {
                continue;
            }
            if !occluders
                .iter()
                .any(|o| !o.is_empty() && rect.intersects(*o))
            {
                playheads.push((rect, color));
            } else {
                for piece in subtract_occluders_from_rect(rect, occluders) {
                    playheads.push((piece, color));
                }
            }
        }
        let mut meter_bars = Vec::with_capacity(self.meter_bars.len());
        for &(rect, color) in &self.meter_bars {
            if rect.is_empty() {
                continue;
            }
            if !occluders
                .iter()
                .any(|o| !o.is_empty() && rect.intersects(*o))
            {
                meter_bars.push((rect, color));
            } else {
                for piece in subtract_occluders_from_rect(rect, occluders) {
                    meter_bars.push((piece, color));
                }
            }
        }
        let mut commands = Vec::with_capacity(self.commands.len());
        append_occluded_commands(&self.commands, occluders, scale, &mut commands);
        Self {
            playheads,
            meter_bars,
            commands,
        }
    }
}

impl From<&HighFreqOverlay> for OverlayScene {
    fn from(overlay: &HighFreqOverlay) -> Self {
        Self::from_high_freq(overlay, HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR)
    }
}

fn coalesce_touching_rects(rects: &mut Vec<Rect>) {
    if rects.len() <= 1 {
        rects.retain(|r| !r.is_empty());
        return;
    }
    let mut out: Vec<Rect> = Vec::with_capacity(rects.len().min(64));
    for rect in rects.drain(..) {
        if rect.is_empty() {
            continue;
        }
        let mut candidate = rect;
        loop {
            let mut merged = false;
            let mut idx = 0;
            while idx < out.len() {
                if out[idx].overlaps_or_touches(candidate) {
                    let existing = out.swap_remove(idx);
                    candidate = candidate.union(existing);
                    merged = true;
                } else {
                    idx += 1;
                }
            }
            if !merged {
                break;
            }
        }
        out.push(candidate);
    }
    *rects = out;
}

fn compact_channel_rects(rects: &mut Vec<Rect>, max_rects: usize) {
    let cap = max_rects.max(1);
    if rects.len() <= cap {
        return;
    }

    // For large banks (e.g. 64 stereo meters), sort along the dominant layout axis and merge
    // cheapest adjacent pairs first to keep compaction bounded and O(N log N).
    const PAIRWISE_LIMIT: usize = 32;
    if rects.len() > PAIRWISE_LIMIT {
        let bbox = rects.iter().copied().fold(Rect::ZERO, Rect::union);
        let horizontal = bbox.width >= bbox.height;
        let band = if horizontal {
            let avg_h = rects.iter().map(|r| r.height).sum::<f32>() / rects.len() as f32;
            (avg_h * 2.0).max(1.0)
        } else {
            let avg_w = rects.iter().map(|r| r.width).sum::<f32>() / rects.len() as f32;
            (avg_w * 2.0).max(1.0)
        };
        rects.sort_by(|a, b| {
            let key = |r: &Rect| {
                let c = r.center();
                if horizontal {
                    ((c.y / band).floor() as i64, r.x, r.y)
                } else {
                    ((c.x / band).floor() as i64, r.y, r.x)
                }
            };
            let ka = key(a);
            let kb = key(b);
            ka.0.cmp(&kb.0)
                .then_with(|| ka.1.total_cmp(&kb.1))
                .then_with(|| ka.2.total_cmp(&kb.2))
        });
        while rects.len() > PAIRWISE_LIMIT {
            let mut best_idx = 0usize;
            let mut best_cost = (f32::INFINITY, f32::INFINITY);
            for i in 0..rects.len() - 1 {
                let u = rects[i].union(rects[i + 1]);
                let waste = (u.area() - rects[i].area() - rects[i + 1].area()).max(0.0);
                let cost = (waste, u.area());
                if cost.0 < best_cost.0 || (cost.0 == best_cost.0 && cost.1 < best_cost.1) {
                    best_cost = cost;
                    best_idx = i;
                }
            }
            rects[best_idx] = rects[best_idx].union(rects[best_idx + 1]);
            rects.remove(best_idx + 1);
        }
    }

    // Exact minimum-waste pairwise merge down to `cap`.
    while rects.len() > cap {
        let mut best_pair = (0usize, 1usize);
        let mut best_cost = (f32::INFINITY, f32::INFINITY);
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let u = rects[i].union(rects[j]);
                let waste = (u.area() - rects[i].area() - rects[j].area()).max(0.0);
                let cost = (waste, u.area());
                if cost.0 < best_cost.0 || (cost.0 == best_cost.0 && cost.1 < best_cost.1) {
                    best_cost = cost;
                    best_pair = (i, j);
                }
            }
        }
        let (i, j) = best_pair;
        let mut target = i;
        rects[target] = rects[i].union(rects[j]);
        rects.swap_remove(j);
        if target == rects.len() {
            target = j;
        }
        // Absorb any remaining rects now overlapping the merged union.
        let mut k = 0;
        while k < rects.len() {
            if k != target && rects[k].overlaps_or_touches(rects[target]) {
                let other = rects.swap_remove(k);
                if target == rects.len() {
                    target = k;
                }
                rects[target] = rects[target].union(other);
                k = 0;
            } else {
                k += 1;
            }
        }
    }
}

/// Complete layered frame submitted to a `GfxBackend` or `Compositor`.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameScene {
    pub base: Scene,
    pub layers: Vec<RetainedLayer>,
    pub dirty_rects: Vec<Rect>,
    pub overlay: HighFreqOverlay,
    /// Logical-coordinate occluder rectangles (active E4Float Peek/Popover/Modal/Toast)
    /// subtracted/clipped from `overlay` so playheads and meters never draw over floats.
    pub overlay_occluders: Vec<Rect>,
    pub backdrop_time_sec: Option<f32>,
    /// Optional masks to populate on static rebuild, without emitting draw commands.
    pub overlay_warmup: Option<Arc<[Arc<Mask>]>>,
}

impl FrameScene {
    pub fn new(base: Scene) -> Self {
        Self {
            base,
            layers: Vec::new(),
            dirty_rects: Vec::new(),
            overlay: HighFreqOverlay::default(),
            overlay_occluders: Vec::new(),
            backdrop_time_sec: None,
            overlay_warmup: None,
        }
    }

    pub fn width(&self) -> u32 {
        self.base.width()
    }

    pub fn height(&self) -> u32 {
        self.base.height()
    }

    pub fn scale(&self) -> f32 {
        self.base.scale()
    }

    pub fn push_layer(&mut self, layer: RetainedLayer) {
        self.layers.push(layer);
    }

    pub fn mark_dirty(&mut self, rect: Rect) {
        if !rect.is_empty() {
            self.dirty_rects.push(rect);
        }
    }

    /// Flattens `base`, clipped `layers`, and `overlay` into a single `Scene` for reference
    /// rasterization, CI golden PNGs, and `purloom-mcp` snapshots.
    pub fn flatten(&self, playhead_color: Color) -> Scene {
        let mut flat = Scene::with_scale(
            self.base.width(),
            self.base.height(),
            self.base.scale(),
            self.base.background(),
        );
        let backdrop_override = self.backdrop_time_sec.filter(|t| t.is_finite());
        push_balanced(&mut flat, self.base.commands(), backdrop_override);
        for layer in &self.layers {
            if layer.bounds.is_empty() {
                continue;
            }
            flat.push(Command::PushClip(layer.bounds));
            push_balanced(&mut flat, &layer.commands, backdrop_override);
            flat.push(Command::PopClip);
        }
        let overlay_cmds = if self.overlay_occluders.iter().all(|r| r.is_empty()) {
            self.overlay.to_commands(playhead_color)
        } else {
            self.overlay
                .occluded(&self.overlay_occluders, self.base.scale())
                .to_commands(playhead_color)
        };
        push_balanced(&mut flat, &overlay_cmds, None);
        flat
    }
}

impl From<Scene> for FrameScene {
    fn from(base: Scene) -> Self {
        Self::new(base)
    }
}

fn push_balanced(scene: &mut Scene, commands: &[Command], backdrop_override: Option<f32>) {
    let mut clip_depth = 0usize;
    let mut layer_depth = 0usize;
    for command in commands {
        match command {
            Command::PushClip(_) | Command::PushRoundedClip { .. } => clip_depth += 1,
            Command::PopClip => {
                if clip_depth == 0 {
                    continue;
                }
                clip_depth -= 1;
            }
            Command::PushLayer { .. } => layer_depth += 1,
            Command::PopLayer => {
                if layer_depth == 0 {
                    continue;
                }
                layer_depth -= 1;
            }
            _ => {}
        }
        if let (
            Some(override_t),
            Command::BackdropShader {
                rect,
                radius,
                variant,
                primary,
                secondary,
                ..
            },
        ) = (backdrop_override, command)
        {
            scene.push(Command::BackdropShader {
                rect: *rect,
                radius: *radius,
                variant: *variant,
                time_sec: override_t,
                primary: *primary,
                secondary: *secondary,
            });
        } else {
            scene.push(command.clone());
        }
    }
    for _ in 0..layer_depth {
        scene.push(Command::PopLayer);
    }
    for _ in 0..clip_depth {
        scene.push(Command::PopClip);
    }
}

/// Deterministic canonical 64-bit hash of a command slice.
pub fn hash_commands(commands: &[Command]) -> u64 {
    let mut h = FnvHasher::new();
    h.write_u64(commands.len() as u64);
    for command in commands {
        hash_command(&mut h, command, false);
    }
    h.finish()
}

/// Deterministic canonical 64-bit hash of a `Scene`.
pub fn hash_scene(scene: &Scene) -> u64 {
    hash_scene_static(scene, false)
}

pub(crate) fn hash_scene_static(scene: &Scene, ignore_backdrop_time: bool) -> u64 {
    let mut h = FnvHasher::new();
    h.write_u32(scene.width());
    h.write_u32(scene.height());
    h.write_f32(scene.scale());
    hash_color(&mut h, scene.background());
    h.write_u64(scene.commands().len() as u64);
    for command in scene.commands() {
        hash_command(&mut h, command, ignore_backdrop_time);
    }
    h.finish()
}

pub(crate) fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else if value.is_nan() {
        f32::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

pub(crate) struct FnvHasher(u64);

impl FnvHasher {
    pub(crate) const fn new() -> Self {
        Self(FNV_OFFSET_BASIS)
    }

    pub(crate) fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    pub(crate) fn write_u8(&mut self, value: u8) {
        self.write_bytes(&[value]);
    }

    pub(crate) fn write_u32(&mut self, value: u32) {
        self.write_bytes(&value.to_le_bytes());
    }

    pub(crate) fn write_i32(&mut self, value: i32) {
        self.write_bytes(&value.to_le_bytes());
    }

    pub(crate) fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    pub(crate) fn write_f32(&mut self, value: f32) {
        self.write_u32(canonical_f32_bits(value));
    }

    pub(crate) const fn finish(self) -> u64 {
        self.0
    }
}

fn hash_color(h: &mut FnvHasher, color: Color) {
    h.write_f32(color.r);
    h.write_f32(color.g);
    h.write_f32(color.b);
    h.write_f32(color.a);
}

fn hash_point(h: &mut FnvHasher, point: Point) {
    h.write_f32(point.x);
    h.write_f32(point.y);
}

pub(crate) fn hash_rect(h: &mut FnvHasher, rect: Rect) {
    h.write_f32(rect.x);
    h.write_f32(rect.y);
    h.write_f32(rect.width);
    h.write_f32(rect.height);
}

fn hash_command(h: &mut FnvHasher, command: &Command, ignore_backdrop_time: bool) {
    match command {
        Command::Rect {
            rect,
            radius,
            color,
        } => {
            h.write_u8(1);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            hash_color(h, *color);
        }
        Command::Outline {
            rect,
            radius,
            width,
            color,
        } => {
            h.write_u8(2);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            h.write_f32(*width);
            hash_color(h, *color);
        }
        Command::Gradient {
            rect,
            radius,
            top,
            bottom,
        } => {
            h.write_u8(3);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            hash_color(h, *top);
            hash_color(h, *bottom);
        }
        Command::Line {
            from,
            to,
            width,
            color,
        } => {
            h.write_u8(4);
            hash_point(h, *from);
            hash_point(h, *to);
            h.write_f32(*width);
            hash_color(h, *color);
        }
        Command::Circle {
            center,
            radius,
            color,
        } => {
            h.write_u8(5);
            hash_point(h, *center);
            h.write_f32(*radius);
            hash_color(h, *color);
        }
        Command::Arc {
            center,
            radius,
            start,
            sweep,
            width,
            color,
        } => {
            h.write_u8(6);
            hash_point(h, *center);
            h.write_f32(*radius);
            h.write_f32(*start);
            h.write_f32(*sweep);
            h.write_f32(*width);
            hash_color(h, *color);
        }
        Command::Ribbon { points, color } => {
            h.write_u8(7);
            h.write_u64(points.len() as u64);
            for point in points {
                hash_point(h, point.at);
                h.write_f32(point.width);
            }
            hash_color(h, *color);
        }
        Command::Polygon { points, color } => {
            h.write_u8(8);
            h.write_u64(points.len() as u64);
            for &point in points {
                hash_point(h, point);
            }
            hash_color(h, *color);
        }
        Command::Mask { x, y, mask, color } => {
            h.write_u8(9);
            h.write_i32(*x);
            h.write_i32(*y);
            h.write_u32(mask.width());
            h.write_u32(mask.height());
            h.write_u64(mask.coverage_hash());
            hash_color(h, *color);
        }
        Command::Tile { rect, mask, color } => {
            h.write_u8(10);
            hash_rect(h, *rect);
            h.write_u32(mask.width());
            h.write_u32(mask.height());
            h.write_u64(mask.coverage_hash());
            hash_color(h, *color);
        }
        Command::PushClip(rect) => {
            h.write_u8(11);
            hash_rect(h, *rect);
        }
        Command::PopClip => {
            h.write_u8(12);
        }
        Command::Shadow {
            rect,
            radius,
            blur,
            spread,
            offset,
            color,
        } => {
            h.write_u8(13);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            h.write_f32(*blur);
            h.write_f32(*spread);
            hash_point(h, *offset);
            hash_color(h, *color);
        }
        Command::LinearGradient {
            rect,
            radius,
            from,
            to,
            stops,
        } => {
            h.write_u8(14);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            hash_point(h, *from);
            hash_point(h, *to);
            h.write_u64(stops.len() as u64);
            for &(pos, color) in stops.iter() {
                h.write_f32(pos);
                hash_color(h, color);
            }
        }
        Command::Path { path, fill, stroke } => {
            h.write_u8(15);
            h.write_u64(path.verbs().len() as u64);
            for &verb in path.verbs() {
                match verb {
                    PathVerb::MoveTo(p) => {
                        h.write_u8(1);
                        hash_point(h, p);
                    }
                    PathVerb::LineTo(p) => {
                        h.write_u8(2);
                        hash_point(h, p);
                    }
                    PathVerb::QuadTo(c, p) => {
                        h.write_u8(3);
                        hash_point(h, c);
                        hash_point(h, p);
                    }
                    PathVerb::CubicTo(c1, c2, p) => {
                        h.write_u8(4);
                        hash_point(h, c1);
                        hash_point(h, c2);
                        hash_point(h, p);
                    }
                    PathVerb::Close => h.write_u8(5),
                }
            }
            match fill {
                Some(color) => {
                    h.write_u8(1);
                    hash_color(h, *color);
                }
                None => h.write_u8(0),
            }
            match stroke {
                Some(style) => {
                    h.write_u8(1);
                    h.write_f32(style.width);
                    h.write_u8(style.cap as u8);
                    h.write_u8(style.join as u8);
                    match &style.dash {
                        Some(dash) => {
                            h.write_u8(1);
                            h.write_u64(dash.len() as u64);
                            for &seg in dash.iter() {
                                h.write_f32(seg);
                            }
                        }
                        None => h.write_u8(0),
                    }
                    hash_color(h, style.color);
                }
                None => h.write_u8(0),
            }
        }
        Command::Image {
            rect,
            image,
            filter,
        } => {
            h.write_u8(16);
            hash_rect(h, *rect);
            h.write_u64(image.id());
            h.write_u32(image.width());
            h.write_u32(image.height());
            h.write_u64(image.rgba_hash());
            h.write_u8(*filter as u8);
        }
        Command::PushRoundedClip { rect, radius } => {
            h.write_u8(17);
            hash_rect(h, *rect);
            h.write_f32(*radius);
        }
        Command::PushLayer {
            bounds,
            opacity,
            backdrop,
        } => {
            h.write_u8(18);
            hash_rect(h, *bounds);
            h.write_f32(*opacity);
            match backdrop {
                Some(Backdrop::Blur { radius }) => {
                    h.write_u8(1);
                    h.write_f32(*radius);
                }
                None => h.write_u8(0),
            }
        }
        Command::PopLayer => {
            h.write_u8(19);
        }
        Command::InnerShadow {
            rect,
            radius,
            blur,
            spread,
            offset,
            color,
        } => {
            h.write_u8(20);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            h.write_f32(*blur);
            h.write_f32(*spread);
            hash_point(h, *offset);
            hash_color(h, *color);
        }
        Command::RoundedRect {
            rect,
            radii,
            fill,
            border_width,
            border_color,
        } => {
            h.write_u8(21);
            hash_rect(h, *rect);
            for &r in radii {
                h.write_f32(r);
            }
            hash_color(h, *fill);
            h.write_f32(*border_width);
            hash_color(h, *border_color);
        }
        Command::BackdropShader {
            rect,
            radius,
            variant,
            time_sec,
            primary,
            secondary,
        } => {
            h.write_u8(22);
            hash_rect(h, *rect);
            h.write_f32(*radius);
            h.write_u32(*variant);
            if !ignore_backdrop_time {
                h.write_f32(*time_sec);
            }
            hash_color(h, *primary);
            hash_color(h, *secondary);
        }
        Command::BrushedMetal {
            rect,
            radius,
            base,
            tint,
            chamfer_light,
            chamfer_shade,
            grain_strength,
        } => {
            h.write_u8(23);
            hash_rect(h, *rect);
            for &r in radius {
                h.write_f32(r);
            }
            hash_color(h, *base);
            hash_color(h, *tint);
            hash_color(h, *chamfer_light);
            hash_color(h, *chamfer_shade);
            h.write_f32(*grain_strength);
        }
        Command::CeramicCap {
            rect,
            radii,
            base,
            highlight,
            rim_light,
            rim_shade,
            gloss,
            warmth,
        } => {
            h.write_u8(24);
            hash_rect(h, *rect);
            for &r in radii {
                h.write_f32(r);
            }
            hash_color(h, *base);
            hash_color(h, *highlight);
            hash_color(h, *rim_light);
            hash_color(h, *rim_shade);
            h.write_f32(*gloss);
            h.write_f32(*warmth);
        }
        Command::ImageStyled {
            rect,
            image,
            fit,
            radii,
            tint,
        } => {
            h.write_u8(25);
            hash_rect(h, *rect);
            h.write_u64(image.id());
            h.write_u32(image.width());
            h.write_u32(image.height());
            h.write_u64(image.rgba_hash());
            match fit {
                ImageFit::Stretch => h.write_u8(0),
                ImageFit::Cover => h.write_u8(1),
                ImageFit::Contain => h.write_u8(2),
                ImageFit::Tile { tile_w, tile_h } => {
                    h.write_u8(3);
                    h.write_f32(*tile_w);
                    h.write_f32(*tile_h);
                }
            }
            for &r in radii {
                h.write_f32(r);
            }
            hash_color(h, *tint);
        }
        Command::ClipSandHeader {
            rect,
            radii,
            base_sand,
            track_color,
            grain_strength,
            shoreline_foam,
        } => {
            h.write_u8(26);
            hash_rect(h, *rect);
            for &r in radii {
                h.write_f32(r);
            }
            hash_color(h, *base_sand);
            hash_color(h, *track_color);
            h.write_f32(*grain_strength);
            h.write_f32(*shoreline_foam);
        }
        Command::ClipSeaGlassBody {
            rect,
            radii,
            track_color,
            glass_tint,
            body_opacity,
            rim_alpha,
        } => {
            h.write_u8(27);
            hash_rect(h, *rect);
            for &r in radii {
                h.write_f32(r);
            }
            hash_color(h, *track_color);
            hash_color(h, *glass_tint);
            h.write_f32(*body_opacity);
            h.write_f32(*rim_alpha);
        }
    }
}

fn subtract_rect(rect: Rect, occluder: Rect, out: &mut Vec<Rect>) {
    if rect.is_empty() {
        return;
    }
    if occluder.is_empty() || !rect.intersects(occluder) {
        out.push(rect);
        return;
    }
    let rx0 = rect.x;
    let ry0 = rect.y;
    let rx1 = rect.right();
    let ry1 = rect.bottom();
    let ox0 = occluder.x.max(rx0);
    let oy0 = occluder.y.max(ry0);
    let ox1 = occluder.right().min(rx1);
    let oy1 = occluder.bottom().min(ry1);

    if ox1 <= ox0 || oy1 <= oy0 {
        out.push(rect);
        return;
    }

    if oy0 > ry0 {
        let top = Rect::new(rx0, ry0, rx1 - rx0, oy0 - ry0);
        if !top.is_empty() {
            out.push(top);
        }
    }
    if ry1 > oy1 {
        let bot = Rect::new(rx0, oy1, rx1 - rx0, ry1 - oy1);
        if !bot.is_empty() {
            out.push(bot);
        }
    }
    if ox0 > rx0 {
        let left = Rect::new(rx0, oy0, ox0 - rx0, oy1 - oy0);
        if !left.is_empty() {
            out.push(left);
        }
    }
    if rx1 > ox1 {
        let right = Rect::new(ox1, oy0, rx1 - ox1, oy1 - oy0);
        if !right.is_empty() {
            out.push(right);
        }
    }
}

fn subtract_occluders_from_rect(rect: Rect, occluders: &[Rect]) -> Vec<Rect> {
    if rect.is_empty() {
        return Vec::new();
    }
    let mut current = vec![rect];
    let mut next = Vec::new();
    for &occ in occluders {
        if occ.is_empty() {
            continue;
        }
        next.clear();
        let mut any_hit = false;
        for &piece in &current {
            if piece.intersects(occ) {
                any_hit = true;
                subtract_rect(piece, occ, &mut next);
            } else {
                next.push(piece);
            }
        }
        if any_hit {
            std::mem::swap(&mut current, &mut next);
            if current.is_empty() {
                break;
            }
        }
    }
    current
}

fn append_occluded_commands(
    commands: &[Command],
    occluders: &[Rect],
    scale: f32,
    out: &mut Vec<Command>,
) {
    if occluders.iter().all(|o| o.is_empty()) {
        out.extend(commands.iter().cloned());
        return;
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let aa_pad = 1.5 / scale.max(1.0);
    for cmd in commands {
        match cmd {
            Command::PushClip(_)
            | Command::PushRoundedClip { .. }
            | Command::PopClip
            | Command::PushLayer { .. }
            | Command::PopLayer => {
                out.push(cmd.clone());
            }
            Command::Rect {
                rect,
                radius,
                color,
            } if *radius <= 0.0 => {
                if rect.is_empty() {
                    continue;
                }
                if !occluders
                    .iter()
                    .any(|o| !o.is_empty() && rect.intersects(*o))
                {
                    out.push(cmd.clone());
                } else {
                    for piece in subtract_occluders_from_rect(*rect, occluders) {
                        out.push(Command::Rect {
                            rect: piece,
                            radius: 0.0,
                            color: *color,
                        });
                    }
                }
            }
            other => {
                let Some(bounds) = other.bounds(scale) else {
                    continue;
                };
                if !occluders
                    .iter()
                    .any(|o| !o.is_empty() && bounds.intersects(*o))
                {
                    out.push(other.clone());
                } else if !subtract_occluders_from_rect(bounds, occluders).is_empty() {
                    for piece in subtract_occluders_from_rect(bounds.inflate(aa_pad), occluders) {
                        out.push(Command::PushClip(piece));
                        out.push(other.clone());
                        out.push(Command::PopClip);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rasterize;

    #[test]
    fn frame_scene_defaults_overlay_occluders_empty() {
        let scene = Scene::new(100, 100, Color::rgb(0x10, 0x10, 0x10));
        let frame = FrameScene::new(scene.clone());
        assert!(frame.overlay_occluders.is_empty());
        assert!(FrameScene::from(scene).overlay_occluders.is_empty());
    }

    #[test]
    fn flatten_subtracts_playhead_and_meters_against_overlay_occluders() {
        let peek = Rect::new(40.0, 40.0, 120.0, 80.0);
        let toast = Rect::new(170.0, 60.0, 24.0, 40.0);
        let peek_col = Color::rgb(0x28, 0x32, 0x40);
        let toast_col = Color::rgb(0x36, 0x42, 0x52);
        let playhead_col = Color::rgb(0xE0, 0xA0, 0x30);
        let meter_col = Color::rgb(0x40, 0xC8, 0x70);

        let mut base = Scene::with_scale(220, 160, 1.0, Color::rgb(0x12, 0x14, 0x18));
        base.push(Command::Rect {
            rect: peek,
            radius: 0.0,
            color: peek_col,
        });
        base.push(Command::Rect {
            rect: toast,
            radius: 0.0,
            color: toast_col,
        });

        let mut frame = FrameScene::new(base);
        frame
            .overlay
            .push_playhead(Rect::new(100.0, 10.0, 2.0, 140.0));
        frame
            .overlay
            .push_meter_bar(Rect::new(176.0, 20.0, 8.0, 120.0), meter_col);
        frame.overlay.push_ring(
            Rect::new(148.0, 64.0, 28.0, 28.0),
            0.75,
            3.0,
            Color::rgb(0x50, 0x90, 0xE0),
        );
        frame.overlay_occluders = vec![peek, toast];

        let img = rasterize(&frame.flatten(playhead_col)).expect("cpu rasterize");

        // Above & below Peek: playhead is drawn
        assert_eq!(img.pixel(101, 20), Some([0xE0, 0xA0, 0x30, 0xFF]));
        assert_eq!(img.pixel(101, 135), Some([0xE0, 0xA0, 0x30, 0xFF]));
        // Inside Peek: playhead must NOT draw over Peek
        assert_eq!(img.pixel(101, 80), Some([0x28, 0x32, 0x40, 0xFF]));

        // Above & below Toast: meter bar is drawn
        assert_eq!(img.pixel(180, 30), Some([0x40, 0xC8, 0x70, 0xFF]));
        assert_eq!(img.pixel(180, 120), Some([0x40, 0xC8, 0x70, 0xFF]));
        // Inside Toast: meter bar must NOT draw over Toast
        assert_eq!(img.pixel(180, 80), Some([0x36, 0x42, 0x52, 0xFF]));

        // Inside Peek where mod ring overlaps: ring must NOT draw over Peek
        assert_eq!(img.pixel(155, 78), Some([0x28, 0x32, 0x40, 0xFF]));
    }
}
