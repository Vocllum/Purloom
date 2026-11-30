//! Same-frame hit testing.
//!
//! Frame order: layout → widgets register [`HitRegion`]s into [`HitStack`] → queued input is
//! resolved against *this* frame's stack → paint. Nothing is ever hit-tested against last
//! frame's geometry, so a panel that just moved is clickable where it is drawn.

use purloom_gfx::{Point, Rect};

use crate::overlay::ZLayer;

/// Stable widget identity (hash of a path, a project-entity ID, etc.).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId(pub u64);

impl WidgetId {
    /// FNV-1a of a static name, e.g. `WidgetId::named("transport.play")`.
    pub const fn named(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut i = 0;
        while i < bytes.len() {
            h ^= bytes[i] as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
            i += 1;
        }
        Self(h)
    }

    /// Derives a child id (list rows, knobs in a device) deterministically.
    pub const fn child(self, index: u64) -> Self {
        Self((self.0 ^ index.wrapping_mul(0x9E37_79B9_7F4A_7C15)).rotate_left(17))
    }
}

/// What a region responds to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Sense(u8);

impl Sense {
    pub const HOVER: Self = Self(1);
    pub const CLICK: Self = Self(2 | 1);
    pub const DRAG: Self = Self(4 | 1);
    pub const SCROLL: Self = Self(8);
    pub const FOCUS: Self = Self(16);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Sense {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorIcon {
    #[default]
    Default,
    Pointer,
    Grab,
    Grabbing,
    ResizeEw,
    ResizeNs,
    Text,
    Crosshair,
    Move,
    NotAllowed,
}

/// Canonical Fitts slop margin applied to small 12-18 px targets.
pub const SMALL_TARGET_SLOP: f32 = 6.0;
/// Maximum shortest-side size (logical px) considered a small Fitts target.
pub const SMALL_TARGET_MAX_PX: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitRegion {
    pub id: WidgetId,
    pub rect: Rect,
    pub layer: ZLayer,
    pub sense: Sense,
    pub cursor: CursorIcon,
    /// Extra invisible hit margin for small targets (knob caps, 12 px M/S buttons). Exact hits
    /// always win; slop only resolves a miss to the nearest small target.
    pub slop: f32,
}

impl HitRegion {
    pub fn new(id: WidgetId, rect: Rect, sense: Sense) -> Self {
        Self {
            id,
            rect,
            layer: ZLayer::Base,
            sense,
            cursor: CursorIcon::Default,
            slop: 0.0,
        }
    }

    /// Convenience builder for small 12-18 px targets with [`SMALL_TARGET_SLOP`] (6.0 px).
    pub fn small_target(id: WidgetId, rect: Rect, sense: Sense) -> Self {
        Self::new(id, rect, sense).slop(SMALL_TARGET_SLOP)
    }

    pub fn layer(mut self, layer: ZLayer) -> Self {
        self.layer = layer;
        self
    }

    pub fn cursor(mut self, cursor: CursorIcon) -> Self {
        self.cursor = cursor;
        self
    }

    pub fn slop(mut self, slop: f32) -> Self {
        self.slop = slop.max(0.0);
        self
    }

    /// Applies at least [`SMALL_TARGET_SLOP`] when either dimension is `<= SMALL_TARGET_MAX_PX`.
    pub fn auto_slop(mut self) -> Self {
        if self.rect.width.min(self.rect.height) <= SMALL_TARGET_MAX_PX {
            self.slop = self.slop.max(SMALL_TARGET_SLOP);
        }
        self
    }
}

/// Z-ordered hit regions for the current frame.
#[derive(Clone, Debug, Default)]
pub struct HitStack {
    regions: Vec<HitRegion>,
    clips: Vec<Rect>,
    floor: Option<ZLayer>,
}

impl HitStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.regions.clear();
        self.clips.clear();
        self.floor = None;
    }

    /// Regions added while a clip is pushed are clipped to it (scroll views, panels).
    pub fn push_clip(&mut self, rect: Rect) {
        let clipped = self.clips.last().map_or(rect, |c| c.intersect(rect));
        self.clips.push(clipped);
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    /// Blocks every layer below `layer` (a modal is open).
    pub fn set_floor(&mut self, layer: ZLayer) {
        self.floor = Some(self.floor.map_or(layer, |f| f.max(layer)));
    }

    pub fn add(&mut self, mut region: HitRegion) {
        if let Some(clip) = self.clips.last() {
            region.rect = region.rect.intersect(*clip);
        }
        if !region.rect.is_empty() {
            self.regions.push(region);
        }
    }

    pub fn regions(&self) -> &[HitRegion] {
        &self.regions
    }

    pub fn get(&self, id: WidgetId) -> Option<&HitRegion> {
        self.regions.iter().rev().find(|r| r.id == id)
    }

    fn eligible(&self, r: &HitRegion, sense: Sense) -> bool {
        r.sense.contains(sense) && self.floor.is_none_or(|f| r.layer >= f)
    }

    /// Topmost region under `p` that senses `sense`: highest layer, then last added.
    pub fn hit(&self, p: Point, sense: Sense) -> Option<&HitRegion> {
        let exact = self
            .regions
            .iter()
            .enumerate()
            .filter(|(_, r)| self.eligible(r, sense) && r.rect.contains(p))
            .max_by_key(|(i, r)| (r.layer, *i));
        if let Some((_, r)) = exact {
            return Some(r);
        }
        // Fitts slop pass: nearest small target whose inflated rect contains p.
        self.regions
            .iter()
            .filter(|r| {
                r.slop > 0.0 && self.eligible(r, sense) && r.rect.inflate(r.slop).contains(p)
            })
            .min_by(|a, b| {
                let da = dist2(a.rect.center(), p);
                let db = dist2(b.rect.center(), p);
                da.total_cmp(&db)
            })
    }

    /// Focusable regions in registration (reading) order: the Tab traversal order.
    pub fn focus_order(&self) -> impl Iterator<Item = WidgetId> + '_ {
        self.regions
            .iter()
            .filter(|r| r.sense.contains(Sense::FOCUS) && self.floor.is_none_or(|f| r.layer >= f))
            .map(|r| r.id)
    }
}

pub(crate) fn dist2(a: Point, b: Point) -> f32 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}
