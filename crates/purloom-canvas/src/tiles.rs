use std::collections::HashMap;

use purloom_core::Tick;

use crate::viewport::{CanvasRect, CanvasSize, CanvasViewport, DeviceRect};

/// Default logical width/height of a retained canvas tile in logical pixels.
pub const DEFAULT_TILE_SIZE_PX: f64 = 256.0;

/// Minimum allowed logical tile dimension.
pub const MIN_TILE_SIZE_PX: f64 = 32.0;

/// Maximum allowed logical tile dimension.
pub const MAX_TILE_SIZE_PX: f64 = 4_096.0;

/// Default damaged-area fraction above which partial updates promote to a full redraw.
/// Matches `purloom_gfx::DEFAULT_FULL_REDRAW_THRESHOLD`.
pub const DEFAULT_FULL_REDRAW_THRESHOLD: f64 = 0.40;

/// Maximum number of disjoint dirty rectangles retained before collapsing to a bounding union.
/// Matches `purloom_gfx::MAX_DAMAGE_RECTS`.
pub const MAX_DIRTY_RECTS: usize = 16;

/// Default maximum tile entries tracked in `TileCacheTracker`.
pub const DEFAULT_MAX_CACHED_TILES: usize = 512;

const MAX_TILE_INDEX: i64 = 1_000_000_000;
const MAX_VISIBLE_TILES_PER_AXIS: i64 = 4_096;
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Canonical `f32` bit pattern (`-0.0` normalized to `+0.0`, `NaN` canonicalized),
/// matching `purloom_gfx::scene::canonical_f32_bits`.
pub fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else if value.is_nan() {
        f32::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

/// Canonical `f64` bit pattern (`-0.0` normalized to `+0.0`, `NaN` canonicalized).
pub fn canonical_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

/// Integer tile grid coordinate `(col, row)` in zoom-stable world tile space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileCoord {
    pub col: i64,
    pub row: i64,
}

impl TileCoord {
    pub const fn new(col: i64, row: i64) -> Self {
        Self { col, row }
    }
}

/// Half-open rectangular range of tile coordinates `[col_start, col_end) x [row_start, row_end)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VisibleTileRange {
    pub col_start: i64,
    pub col_end: i64,
    pub row_start: i64,
    pub row_end: i64,
}

impl VisibleTileRange {
    pub const EMPTY: Self = Self {
        col_start: 0,
        col_end: 0,
        row_start: 0,
        row_end: 0,
    };

    pub const fn new(col_start: i64, col_end: i64, row_start: i64, row_end: i64) -> Self {
        if col_end <= col_start || row_end <= row_start {
            Self::EMPTY
        } else {
            Self {
                col_start,
                col_end,
                row_start,
                row_end,
            }
        }
    }

    pub const fn is_empty(self) -> bool {
        self.col_end <= self.col_start || self.row_end <= self.row_start
    }

    pub fn cols(self) -> usize {
        if self.is_empty() {
            0
        } else {
            usize::try_from(self.col_end - self.col_start).unwrap_or(0)
        }
    }

    pub fn rows(self) -> usize {
        if self.is_empty() {
            0
        } else {
            usize::try_from(self.row_end - self.row_start).unwrap_or(0)
        }
    }

    pub fn tile_count(self) -> usize {
        self.cols().saturating_mul(self.rows())
    }

    pub const fn contains(self, coord: TileCoord) -> bool {
        !self.is_empty()
            && coord.col >= self.col_start
            && coord.col < self.col_end
            && coord.row >= self.row_start
            && coord.row < self.row_end
    }

    pub fn iter(self) -> impl Iterator<Item = TileCoord> {
        let (r0, r1, c0, c1) = if self.is_empty() {
            (0, 0, 0, 0)
        } else {
            (self.row_start, self.row_end, self.col_start, self.col_end)
        };
        (r0..r1).flat_map(move |row| (c0..c1).map(move |col| TileCoord::new(col, row)))
    }
}

/// Semantic cache key for a retained canvas tile.
///
/// Stays completely invariant across pure panning and high-frequency overlay refreshes
/// (playhead, meters, hover highlights) and invalidates automatically on semantic model edits
/// (`content_revision`), zoom/DPI changes, tile geometry changes, or `Theme` switches (`theme_id`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileKey {
    pub owner_id: u64,
    pub coord: TileCoord,
    pub content_revision: u64,
    pub zoom_x_bits: u32,
    pub zoom_y_bits: u32,
    pub tile_height_px: u32,
    pub dpi_bits: u32,
    pub theme_id: u64,
}

impl TileKey {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        owner_id: u64,
        coord: TileCoord,
        content_revision: u64,
        zoom_x: f32,
        zoom_y: f32,
        tile_height_px: u32,
        dpi_scale: f32,
        theme_id: u64,
    ) -> Self {
        Self {
            owner_id,
            coord,
            content_revision,
            zoom_x_bits: canonical_f32_bits(zoom_x),
            zoom_y_bits: canonical_f32_bits(zoom_y),
            tile_height_px,
            dpi_bits: canonical_f32_bits(dpi_scale),
            theme_id,
        }
    }

    pub fn for_viewport(
        owner_id: u64,
        coord: TileCoord,
        content_revision: u64,
        viewport: &CanvasViewport,
        grid: &TileGrid,
        theme_id: u64,
    ) -> Self {
        let height_px = (grid.tile_height_px() * viewport.dpi().factor())
            .round()
            .clamp(1.0, f64::from(u32::MAX)) as u32;
        Self::new(
            owner_id,
            coord,
            content_revision,
            viewport.zoom_x() as f32,
            viewport.zoom_y() as f32,
            height_px,
            viewport.dpi().factor_f32(),
            theme_id,
        )
    }

    pub fn zoom_x(self) -> f32 {
        f32::from_bits(self.zoom_x_bits)
    }

    pub fn zoom_y(self) -> f32 {
        f32::from_bits(self.zoom_y_bits)
    }

    pub fn dpi_scale(self) -> f32 {
        f32::from_bits(self.dpi_bits)
    }

    /// Produces `(layer_id, content_revision, px_per_tick, height_px, theme_id)` compatible
    /// 1:1 with `purloom_gfx::RetainedLayerKey::new(LayerId(layer_id), ...)`.
    pub fn retained_layer_key_fields(self) -> (u64, u64, f32, u32, u64) {
        let mut h = FNV_OFFSET_BASIS;
        for bytes in [
            self.owner_id.to_le_bytes(),
            self.coord.col.to_le_bytes(),
            self.coord.row.to_le_bytes(),
        ] {
            for b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(FNV_PRIME);
            }
        }
        for bytes in [self.zoom_y_bits.to_le_bytes(), self.dpi_bits.to_le_bytes()] {
            for b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(FNV_PRIME);
            }
        }
        (
            h,
            self.content_revision,
            self.zoom_x(),
            self.tile_height_px,
            self.theme_id,
        )
    }
}

/// Zoom-stable tile grid partitioning a `CanvasViewport` into retained tiles.
///
/// Tile boundaries depend strictly on `(tile_size_px, zoom)` and never on `origin`, so pure
/// scrolling reuses warm tiles without invalidation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileGrid {
    tile_width_px: f64,
    tile_height_px: f64,
    prefetch_tiles: u32,
}

impl Default for TileGrid {
    fn default() -> Self {
        Self::square(DEFAULT_TILE_SIZE_PX)
    }
}

impl TileGrid {
    pub fn new(tile_width_px: f64, tile_height_px: f64) -> Self {
        Self {
            tile_width_px: sanitize_tile_dim(tile_width_px),
            tile_height_px: sanitize_tile_dim(tile_height_px),
            prefetch_tiles: 0,
        }
    }

    pub fn square(size_px: f64) -> Self {
        Self::new(size_px, size_px)
    }

    pub fn with_prefetch(mut self, prefetch_tiles: u32) -> Self {
        self.prefetch_tiles = prefetch_tiles.min(4);
        self
    }

    pub fn tile_width_px(&self) -> f64 {
        self.tile_width_px
    }

    pub fn tile_height_px(&self) -> f64 {
        self.tile_height_px
    }

    pub fn prefetch_tiles(&self) -> u32 {
        self.prefetch_tiles
    }

    pub fn tile_world_size(&self, viewport: &CanvasViewport) -> CanvasSize {
        CanvasSize::new(
            self.tile_width_px / viewport.zoom_x(),
            self.tile_height_px / viewport.zoom_y(),
        )
    }

    /// World-space bounds of `coord` at the viewport's current zoom.
    pub fn tile_world_rect(&self, viewport: &CanvasViewport, coord: TileCoord) -> CanvasRect {
        let world_w = self.tile_width_px / viewport.zoom_x();
        let world_h = self.tile_height_px / viewport.zoom_y();
        if !world_w.is_finite() || !world_h.is_finite() || world_w <= 0.0 || world_h <= 0.0 {
            return CanvasRect::ZERO;
        }
        let x0 = coord.col as f64 * world_w;
        let y0 = coord.row as f64 * world_h;
        CanvasRect::from_ltrb(x0, y0, x0 + world_w, y0 + world_h)
    }

    /// Logical screen-space bounds of `coord`, edge-snapped to HiDPI physical pixels so adjacent
    /// tiles join without subpixel cracks or overlap seams.
    pub fn tile_screen_rect(&self, viewport: &CanvasViewport, coord: TileCoord) -> CanvasRect {
        let world = self.tile_world_rect(viewport, coord);
        viewport.world_rect_to_screen_snapped(world)
    }

    /// Computes all tile coordinates intersecting the visible viewport (plus optional prefetch ring).
    pub fn visible_tiles(&self, viewport: &CanvasViewport) -> VisibleTileRange {
        if viewport.is_empty() {
            return VisibleTileRange::EMPTY;
        }
        let screen = viewport.screen_bounds();
        self.tiles_for_screen_rect_with_margin(viewport, screen, i64::from(self.prefetch_tiles))
    }

    /// Computes all tile coordinates intersecting a world-space rectangle (e.g. a clip/note edit).
    pub fn tiles_for_world_rect(
        &self,
        viewport: &CanvasViewport,
        world_rect: CanvasRect,
    ) -> VisibleTileRange {
        if world_rect.is_empty() {
            return VisibleTileRange::EMPTY;
        }
        let x0 = world_rect.x * viewport.zoom_x() / self.tile_width_px;
        let x1 = world_rect.right() * viewport.zoom_x() / self.tile_width_px;
        let y0 = world_rect.y * viewport.zoom_y() / self.tile_height_px;
        let y1 = world_rect.bottom() * viewport.zoom_y() / self.tile_height_px;
        tile_range_from_scaled(x0, x1, y0, y1, 0)
    }

    /// Computes all tile coordinates intersecting a logical screen-space rectangle.
    pub fn tiles_for_screen_rect(
        &self,
        viewport: &CanvasViewport,
        screen_rect: CanvasRect,
    ) -> VisibleTileRange {
        self.tiles_for_screen_rect_with_margin(viewport, screen_rect, 0)
    }

    fn tiles_for_screen_rect_with_margin(
        &self,
        viewport: &CanvasViewport,
        screen_rect: CanvasRect,
        margin_tiles: i64,
    ) -> VisibleTileRange {
        if screen_rect.is_empty() {
            return VisibleTileRange::EMPTY;
        }
        let origin_px_x = viewport.origin_x() * viewport.zoom_x();
        let origin_px_y = viewport.origin_y() * viewport.zoom_y();
        let x0 = (origin_px_x + screen_rect.x) / self.tile_width_px;
        let x1 = (origin_px_x + screen_rect.right()) / self.tile_width_px;
        let y0 = (origin_px_y + screen_rect.y) / self.tile_height_px;
        let y1 = (origin_px_y + screen_rect.bottom()) / self.tile_height_px;
        tile_range_from_scaled(x0, x1, y0, y1, margin_tiles)
    }
}

/// Hit/miss plan produced for a single frame of retained canvas tiles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TileFramePlan {
    pub hits: Vec<TileKey>,
    pub misses: Vec<TileKey>,
}

/// Telemetry counters for `TileCacheTracker`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub invalidations: u64,
    pub entries: usize,
}

/// Lightweight LRU metadata cache tracker for retained canvas tiles.
///
/// Mirrors `purloom_gfx::RetainedLayerCache` eviction and theme/revision invalidation semantics
/// without owning raster pixel buffers.
#[derive(Clone, Debug)]
pub struct TileCacheTracker {
    entries: HashMap<TileKey, u64>,
    frame: u64,
    max_tiles: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
    invalidations: u64,
}

impl Default for TileCacheTracker {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CACHED_TILES)
    }
}

impl TileCacheTracker {
    pub fn new(max_tiles: usize) -> Self {
        Self {
            entries: HashMap::new(),
            frame: 0,
            max_tiles: max_tiles.max(1),
            hits: 0,
            misses: 0,
            evictions: 0,
            invalidations: 0,
        }
    }

    pub fn begin_frame(&mut self) -> u64 {
        self.frame = self.frame.saturating_add(1);
        self.frame
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &TileKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn stats(&self) -> TileCacheStats {
        TileCacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            invalidations: self.invalidations,
            entries: self.entries.len(),
        }
    }

    /// Touches `key`, returning `true` if already resident (cache hit) or `false` if newly inserted
    /// (cache miss requiring rasterization).
    pub fn request_tile(&mut self, key: TileKey) -> bool {
        if let Some(last_used) = self.entries.get_mut(&key) {
            *last_used = self.frame;
            self.hits = self.hits.saturating_add(1);
            return true;
        }
        self.misses = self.misses.saturating_add(1);
        self.entries.insert(key, self.frame);
        self.evict_over_budget(Some(key));
        false
    }

    /// Plans all visible tiles for a layer on the current frame, separating warm hits from misses.
    pub fn plan_visible_tiles(
        &mut self,
        owner_id: u64,
        content_revision: u64,
        viewport: &CanvasViewport,
        grid: &TileGrid,
        theme_id: u64,
    ) -> TileFramePlan {
        let range = grid.visible_tiles(viewport);
        let mut plan = TileFramePlan::default();
        for coord in range.iter() {
            let key =
                TileKey::for_viewport(owner_id, coord, content_revision, viewport, grid, theme_id);
            if self.request_tile(key) {
                plan.hits.push(key);
            } else {
                plan.misses.push(key);
            }
        }
        plan
    }

    pub fn invalidate_owner(&mut self, owner_id: u64) -> usize {
        self.remove_matching(|k, _| k.owner_id == owner_id)
    }

    pub fn invalidate_coords(&mut self, owner_id: u64, range: VisibleTileRange) -> usize {
        if range.is_empty() {
            return 0;
        }
        self.remove_matching(|k, _| k.owner_id == owner_id && range.contains(k.coord))
    }

    pub fn invalidate_world_rect(
        &mut self,
        owner_id: u64,
        viewport: &CanvasViewport,
        grid: &TileGrid,
        world_rect: CanvasRect,
    ) -> usize {
        let range = grid.tiles_for_world_rect(viewport, world_rect);
        self.invalidate_coords(owner_id, range)
    }

    pub fn invalidate_theme(&mut self, theme_id: u64) -> usize {
        self.remove_matching(|k, _| k.theme_id == theme_id)
    }

    pub fn retain_theme(&mut self, active_theme_id: u64) -> usize {
        self.remove_matching(|k, _| k.theme_id != active_theme_id)
    }

    pub fn evict_outside(&mut self, owner_id: u64, keep_range: VisibleTileRange) -> usize {
        let removed =
            self.remove_matching(|k, _| k.owner_id == owner_id && !keep_range.contains(k.coord));
        // Reclassify spatial pruning from invalidations to evictions.
        self.invalidations = self.invalidations.saturating_sub(removed as u64);
        self.evictions = self.evictions.saturating_add(removed as u64);
        removed
    }

    pub fn clear(&mut self) {
        let count = self.entries.len() as u64;
        self.entries.clear();
        self.invalidations = self.invalidations.saturating_add(count);
    }

    fn remove_matching<F>(&mut self, mut predicate: F) -> usize
    where
        F: FnMut(&TileKey, u64) -> bool,
    {
        let before = self.entries.len();
        self.entries.retain(|k, &mut frame| !predicate(k, frame));
        let removed = before - self.entries.len();
        self.invalidations = self.invalidations.saturating_add(removed as u64);
        removed
    }

    fn evict_over_budget(&mut self, protect: Option<TileKey>) {
        while self.entries.len() > self.max_tiles {
            let victim = self
                .entries
                .iter()
                .filter(|(k, _)| Some(**k) != protect)
                .min_by_key(|(k, &frame)| (frame, **k))
                .map(|(k, _)| *k);
            let Some(key) = victim else {
                break;
            };
            if self.entries.remove(&key).is_some() {
                self.evictions = self.evictions.saturating_add(1);
            }
        }
    }
}

/// Resolved damage outcome for a canvas frame, mirroring `purloom_gfx::DamagePlan`.
#[derive(Clone, Debug, PartialEq)]
pub enum DamageResolution {
    Empty,
    Regions(Vec<CanvasRect>),
    Full(CanvasRect),
}

/// Coalesced canvas dirty-region tracker with world-to-screen projection, HiDPI outward snapping,
/// and full-redraw threshold promotion compatible with `purloom_gfx::DamageRegionSet`.
#[derive(Clone, Debug, PartialEq)]
pub struct DirtyRegionTracker {
    rects: Vec<CanvasRect>,
    full_redraw_threshold: f64,
    force_full: bool,
}

impl Default for DirtyRegionTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl DirtyRegionTracker {
    pub fn new() -> Self {
        Self::with_threshold(DEFAULT_FULL_REDRAW_THRESHOLD)
    }

    pub fn with_threshold(threshold: f64) -> Self {
        Self {
            rects: Vec::new(),
            full_redraw_threshold: sanitize_threshold(threshold),
            force_full: false,
        }
    }

    pub fn threshold(&self) -> f64 {
        self.full_redraw_threshold
    }

    pub fn set_threshold(&mut self, threshold: f64) {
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

    pub fn rects(&self) -> &[CanvasRect] {
        &self.rects
    }

    /// Inserts a logical screen-space dirty rectangle, coalescing overlapping or touching regions
    /// to a pairwise-disjoint fixed point.
    pub fn mark_screen_rect(&mut self, rect: CanvasRect) {
        if self.force_full || rect.is_empty() {
            return;
        }
        let mut candidate = rect.sanitized();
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
        if self.rects.len() > MAX_DIRTY_RECTS {
            if let Some(union) = self.bounds() {
                self.rects.clear();
                self.rects.push(union);
            }
        }
    }

    /// Projects a world-space edit into an outward HiDPI-snapped screen rectangle clipped to the
    /// viewport and merges it into the dirty set.
    pub fn mark_world_rect(&mut self, viewport: &CanvasViewport, world_rect: CanvasRect) {
        if self.force_full || viewport.is_empty() || world_rect.is_empty() {
            return;
        }
        let screen = viewport.world_rect_to_screen(world_rect);
        let snapped = viewport.dpi().snap_rect_outward(screen);
        let clipped = snapped.clamp_to(viewport.screen_bounds());
        if !clipped.is_empty() {
            self.mark_screen_rect(clipped);
        }
    }

    /// Marks a musical tick range `[start, end]` across a vertical screen band `[top_px, top_px + height_px]`.
    pub fn mark_tick_span(
        &mut self,
        viewport: &CanvasViewport,
        start: Tick,
        end: Tick,
        top_px: f64,
        height_px: f64,
    ) {
        if self.force_full || viewport.is_empty() || !top_px.is_finite() || !height_px.is_finite() {
            return;
        }
        if height_px <= 0.0 {
            return;
        }
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let x0 = viewport.tick_to_screen_x(lo);
        let x1 = viewport.tick_to_screen_x(hi);
        let raw = CanvasRect::new(
            x0,
            top_px,
            (x1 - x0).max(1.0 / viewport.dpi().factor()),
            height_px,
        );
        let clipped = viewport
            .dpi()
            .snap_rect_outward(raw)
            .clamp_to(viewport.screen_bounds());
        if !clipped.is_empty() {
            self.mark_screen_rect(clipped);
        }
    }

    /// Marks only the narrow previous and current playhead vertical strips without dirtying the
    /// static retained canvas background.
    pub fn mark_playhead_move(
        &mut self,
        viewport: &CanvasViewport,
        old_tick: Tick,
        new_tick: Tick,
        half_width_px: f64,
    ) {
        if self.force_full || viewport.is_empty() {
            return;
        }
        let pad = if half_width_px.is_finite() && half_width_px > 0.0 {
            half_width_px
        } else {
            1.0
        };
        let height = viewport.size().height;
        let bounds = viewport.screen_bounds();
        for tick in [old_tick, new_tick] {
            let x = viewport.tick_to_screen_x(tick);
            let strip = CanvasRect::new(x - pad, 0.0, pad * 2.0, height);
            let clipped = viewport.dpi().snap_rect_outward(strip).clamp_to(bounds);
            if !clipped.is_empty() {
                self.mark_screen_rect(clipped);
            }
        }
    }

    pub fn bounds(&self) -> Option<CanvasRect> {
        let mut iter = self.rects.iter().copied();
        let first = iter.next()?;
        Some(iter.fold(first, CanvasRect::union))
    }

    pub fn damaged_area(&self, viewport_bounds: CanvasRect) -> f64 {
        if viewport_bounds.is_empty() {
            return 0.0;
        }
        if self.force_full {
            return viewport_bounds.area();
        }
        let sum: f64 = self
            .rects
            .iter()
            .map(|rect| rect.clamp_to(viewport_bounds).area())
            .sum();
        sum.min(viewport_bounds.area())
    }

    pub fn coverage_ratio(&self, viewport_bounds: CanvasRect) -> f64 {
        let total = viewport_bounds.area();
        if total <= 0.0 {
            return 0.0;
        }
        (self.damaged_area(viewport_bounds) / total).clamp(0.0, 1.0)
    }

    pub fn should_promote_full(&self, viewport_bounds: CanvasRect) -> bool {
        if viewport_bounds.is_empty() {
            return false;
        }
        self.force_full || self.coverage_ratio(viewport_bounds) > self.full_redraw_threshold
    }

    pub fn resolve(&self, viewport_bounds: CanvasRect) -> DamageResolution {
        if viewport_bounds.is_empty() || self.is_empty() {
            return DamageResolution::Empty;
        }
        if self.should_promote_full(viewport_bounds) {
            return DamageResolution::Full(viewport_bounds);
        }
        let mut clamped = Self::with_threshold(self.full_redraw_threshold);
        for &rect in &self.rects {
            let clipped = rect.clamp_to(viewport_bounds);
            if !clipped.is_empty() {
                clamped.mark_screen_rect(clipped);
            }
        }
        if clamped.is_empty() {
            DamageResolution::Empty
        } else if clamped.should_promote_full(viewport_bounds) {
            DamageResolution::Full(viewport_bounds)
        } else {
            DamageResolution::Regions(clamped.rects)
        }
    }

    pub fn resolve_for_viewport(&self, viewport: &CanvasViewport) -> DamageResolution {
        self.resolve(viewport.screen_bounds())
    }

    /// Converts resolved logical damage into outward-rounded integer device-pixel rectangles
    /// clamped to `viewport.physical_size()`.
    pub fn to_device_rects(&self, viewport: &CanvasViewport) -> Vec<DeviceRect> {
        let (pw, ph) = viewport.physical_size();
        if pw == 0 || ph == 0 {
            return Vec::new();
        }
        match self.resolve_for_viewport(viewport) {
            DamageResolution::Empty => Vec::new(),
            DamageResolution::Full(_) => vec![DeviceRect::new(0, 0, pw, ph)],
            DamageResolution::Regions(regions) => {
                let mut out: Vec<DeviceRect> = Vec::with_capacity(regions.len());
                for rect in regions {
                    let dev = rect.to_device_rect(viewport.dpi()).clamp_to_size(pw, ph);
                    if !dev.is_empty() {
                        coalesce_device_rect(&mut out, dev);
                    }
                }
                let total = u64::from(pw) * u64::from(ph);
                let area: u64 = out
                    .iter()
                    .fold(0_u64, |acc, r| acc.saturating_add(r.area()));
                if total > 0 && (area as f64 / total as f64) > self.full_redraw_threshold {
                    vec![DeviceRect::new(0, 0, pw, ph)]
                } else {
                    out
                }
            }
        }
    }
}

fn coalesce_device_rect(rects: &mut Vec<DeviceRect>, mut candidate: DeviceRect) {
    loop {
        let mut merged = false;
        let mut index = 0;
        while index < rects.len() {
            if rects[index].overlaps_or_touches(candidate) {
                let existing = rects.remove(index);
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
    rects.push(candidate);
    if rects.len() > MAX_DIRTY_RECTS {
        let union = rects
            .iter()
            .copied()
            .reduce(DeviceRect::union)
            .unwrap_or(DeviceRect::ZERO);
        rects.clear();
        if !union.is_empty() {
            rects.push(union);
        }
    }
}

fn sanitize_tile_dim(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value.clamp(MIN_TILE_SIZE_PX, MAX_TILE_SIZE_PX)
    } else {
        DEFAULT_TILE_SIZE_PX
    }
}

fn sanitize_threshold(threshold: f64) -> f64 {
    if threshold.is_finite() {
        threshold.clamp(f64::EPSILON, 1.0)
    } else {
        DEFAULT_FULL_REDRAW_THRESHOLD
    }
}

fn clamp_tile_index(value: f64) -> Option<i64> {
    if !value.is_finite() {
        return None;
    }
    Some(value.clamp(-MAX_TILE_INDEX as f64, MAX_TILE_INDEX as f64) as i64)
}

fn tile_range_from_scaled(x0: f64, x1: f64, y0: f64, y1: f64, margin: i64) -> VisibleTileRange {
    let (Some(c0), Some(c1), Some(r0), Some(r1)) = (
        clamp_tile_index(x0.floor()),
        clamp_tile_index(x1.ceil()),
        clamp_tile_index(y0.floor()),
        clamp_tile_index(y1.ceil()),
    ) else {
        return VisibleTileRange::EMPTY;
    };
    let col_start = c0.saturating_sub(margin).max(-MAX_TILE_INDEX);
    let mut col_end = c1.saturating_add(margin).min(MAX_TILE_INDEX);
    let row_start = r0.saturating_sub(margin).max(-MAX_TILE_INDEX);
    let mut row_end = r1.saturating_add(margin).min(MAX_TILE_INDEX);
    if col_end - col_start > MAX_VISIBLE_TILES_PER_AXIS {
        col_end = col_start + MAX_VISIBLE_TILES_PER_AXIS;
    }
    if row_end - row_start > MAX_VISIBLE_TILES_PER_AXIS {
        row_end = row_start + MAX_VISIBLE_TILES_PER_AXIS;
    }
    VisibleTileRange::new(col_start, col_end, row_start, row_end)
}
