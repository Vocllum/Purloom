use crate::{IRect, Rect};

/// Default damaged-area fraction above which partial updates promote to a full redraw.
pub const DEFAULT_FULL_REDRAW_THRESHOLD: f32 = 0.40;

/// Maximum number of disjoint damage rectangles kept before collapsing to a bounding union.
pub const MAX_DAMAGE_RECTS: usize = 16;

/// Resolved damage action for a viewport.
#[derive(Clone, Debug, PartialEq)]
pub enum DamagePlan {
    Empty,
    Regions(Vec<Rect>),
    Full(Rect),
}

/// Coalesced logical-coordinate dirty region set with viewport clamping and full-redraw promotion.
#[derive(Clone, Debug, PartialEq)]
pub struct DamageRegionSet {
    rects: Vec<Rect>,
    full_redraw_threshold: f32,
    force_full: bool,
}

impl Default for DamageRegionSet {
    fn default() -> Self {
        Self::new()
    }
}

impl DamageRegionSet {
    pub fn new() -> Self {
        Self::with_threshold(DEFAULT_FULL_REDRAW_THRESHOLD)
    }

    pub fn with_threshold(threshold: f32) -> Self {
        Self {
            rects: Vec::new(),
            full_redraw_threshold: sanitize_threshold(threshold),
            force_full: false,
        }
    }

    pub fn threshold(&self) -> f32 {
        self.full_redraw_threshold
    }

    pub fn set_threshold(&mut self, threshold: f32) {
        self.full_redraw_threshold = sanitize_threshold(threshold);
    }

    pub fn clear(&mut self) {
        self.rects.clear();
        self.force_full = false;
    }

    pub fn mark_full(&mut self) {
        self.force_full = true;
        self.rects.clear();
    }

    pub fn is_empty(&self) -> bool {
        !self.force_full && self.rects.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.force_full
    }

    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    /// Inserts a dirty rectangle, coalescing overlapping or touching regions to a fixed point.
    pub fn add(&mut self, rect: Rect) {
        if self.force_full || rect.is_empty() {
            return;
        }
        let mut candidate = rect;
        loop {
            let mut merged = false;
            let mut index = 0;
            while index < self.rects.len() {
                if self.rects[index].overlaps_or_touches(candidate) {
                    let existing = self.rects.remove(index);
                    candidate = candidate.union(existing);
                    merged = true;
                } else {
                    index += 1;
                }
            }
            if !merged {
                break;
            }
        }
        self.rects.push(candidate);
        if self.rects.len() > MAX_DAMAGE_RECTS {
            if let Some(union) = self.bounds() {
                self.rects.clear();
                self.rects.push(union);
            }
        }
    }

    pub fn extend(&mut self, rects: impl IntoIterator<Item = Rect>) {
        for rect in rects {
            self.add(rect);
        }
    }

    pub fn merge_from(&mut self, other: &Self) {
        if other.force_full {
            self.mark_full();
            return;
        }
        for &rect in &other.rects {
            self.add(rect);
        }
    }

    /// Clamps all tracked regions to `viewport`, dropping out-of-bounds areas and re-coalescing.
    pub fn clamp_to(&mut self, viewport: Rect) {
        if viewport.is_empty() {
            self.clear();
            return;
        }
        if self.force_full {
            self.rects.clear();
            self.rects.push(viewport);
            return;
        }
        let previous = std::mem::take(&mut self.rects);
        for rect in previous {
            let clipped = rect.clamp_to(viewport);
            if !clipped.is_empty() {
                self.add(clipped);
            }
        }
    }

    /// Bounding union of all tracked rectangles, or `None` if empty.
    pub fn bounds(&self) -> Option<Rect> {
        let mut iter = self.rects.iter().copied();
        let first = iter.next()?;
        Some(iter.fold(first, Rect::union))
    }

    /// Exact damaged area clipped to `viewport` (coalesced regions are pairwise disjoint).
    pub fn damaged_area(&self, viewport: Rect) -> f32 {
        if viewport.is_empty() {
            return 0.0;
        }
        if self.force_full {
            return viewport.area();
        }
        let sum: f32 = self
            .rects
            .iter()
            .map(|rect| rect.clamp_to(viewport).area())
            .sum();
        sum.min(viewport.area())
    }

    /// Fraction of `viewport` covered by damage in `[0.0, 1.0]`.
    pub fn coverage_ratio(&self, viewport: Rect) -> f32 {
        let total = viewport.area();
        if total <= 0.0 {
            return 0.0;
        }
        (self.damaged_area(viewport) / total).clamp(0.0, 1.0)
    }

    /// True when explicitly marked full or when damaged coverage exceeds the configured threshold.
    pub fn should_promote_full(&self, viewport: Rect) -> bool {
        if viewport.is_empty() {
            return false;
        }
        self.force_full || self.coverage_ratio(viewport) > self.full_redraw_threshold
    }

    /// Resolves damage against `viewport` into empty, partial coalesced regions, or full redraw.
    pub fn resolve(&self, viewport: Rect) -> DamagePlan {
        if viewport.is_empty() || self.is_empty() {
            return DamagePlan::Empty;
        }
        if self.should_promote_full(viewport) {
            return DamagePlan::Full(viewport);
        }
        let mut clamped = Self::with_threshold(self.full_redraw_threshold);
        for &rect in &self.rects {
            let clipped = rect.clamp_to(viewport);
            if !clipped.is_empty() {
                clamped.add(clipped);
            }
        }
        if clamped.is_empty() {
            DamagePlan::Empty
        } else if clamped.should_promote_full(viewport) {
            DamagePlan::Full(viewport)
        } else {
            DamagePlan::Regions(clamped.rects)
        }
    }

    /// Converts and clamps logical damage to coalesced integer device-pixel rectangles.
    pub fn to_device(&self, size: (u32, u32), scale: f32) -> DeviceDamage {
        let (width, height) = size;
        if width == 0 || height == 0 {
            return DeviceDamage::new();
        }
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let logical_viewport = Rect::new(0.0, 0.0, width as f32 / scale, height as f32 / scale);
        match self.resolve(logical_viewport) {
            DamagePlan::Empty => DeviceDamage::new(),
            DamagePlan::Full(_) => {
                let mut damage = DeviceDamage::new();
                damage.mark_full(size);
                damage
            }
            DamagePlan::Regions(regions) => {
                let mut damage = DeviceDamage::new();
                for rect in regions {
                    let dev = rect.to_device(scale).clamp_to_size(width, height);
                    damage.add(dev);
                }
                if damage.coverage_ratio(size) > f64::from(self.full_redraw_threshold) {
                    damage.mark_full(size);
                }
                damage
            }
        }
    }
}

/// Coalesced device-pixel dirty rectangles suitable for partial blits and scissor submission.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceDamage {
    rects: Vec<IRect>,
    full: bool,
}

impl DeviceDamage {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.rects.clear();
        self.full = false;
    }

    pub fn mark_full(&mut self, size: (u32, u32)) {
        self.rects.clear();
        if size.0 > 0 && size.1 > 0 {
            self.rects.push(IRect::new(0, 0, size.0, size.1));
            self.full = true;
        } else {
            self.full = false;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn is_full(&self, size: (u32, u32)) -> bool {
        let total = u64::from(size.0) * u64::from(size.1);
        total > 0 && (self.full || self.area() >= total)
    }

    pub fn rects(&self) -> &[IRect] {
        &self.rects
    }

    pub fn add(&mut self, rect: IRect) {
        if rect.is_empty() || self.full {
            return;
        }
        let mut candidate = rect;
        loop {
            let mut merged = false;
            let mut index = 0;
            while index < self.rects.len() {
                if self.rects[index].overlaps_or_touches(candidate) {
                    let existing = self.rects.remove(index);
                    candidate = candidate.union(existing);
                    merged = true;
                } else {
                    index += 1;
                }
            }
            if !merged {
                break;
            }
        }
        self.rects.push(candidate);
        if self.rects.len() > MAX_DAMAGE_RECTS {
            if let Some(union) = self.bounds() {
                self.rects.clear();
                self.rects.push(union);
            }
        }
    }

    pub fn bounds(&self) -> Option<IRect> {
        let mut iter = self.rects.iter().copied();
        let first = iter.next()?;
        Some(iter.fold(first, IRect::union))
    }

    pub fn area(&self) -> u64 {
        self.rects
            .iter()
            .fold(0_u64, |acc, rect| acc.saturating_add(rect.area()))
    }

    pub fn coverage_ratio(&self, size: (u32, u32)) -> f64 {
        let total = u64::from(size.0) * u64::from(size.1);
        if total == 0 {
            return 0.0;
        }
        (self.area() as f64 / total as f64).clamp(0.0, 1.0)
    }
}

fn sanitize_threshold(threshold: f32) -> f32 {
    if threshold.is_finite() {
        threshold.clamp(f32::EPSILON, 1.0)
    } else {
        DEFAULT_FULL_REDRAW_THRESHOLD
    }
}
