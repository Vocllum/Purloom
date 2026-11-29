use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::scene::canonical_f32_bits;
use crate::{Command, IRect, Image, LayerId, RasterError, Rect, RetainedLayer};

/// Default maximum number of cached retained layers before LRU eviction.
pub const DEFAULT_CACHE_MAX_ENTRIES: usize = 512;

/// Default maximum pixel memory budget (64 MiB) for cached retained layers.
pub const DEFAULT_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Composite semantic key for retained static layers and pre-rasterized waveform/note tiles.
///
/// Keyed by `(owner_id, content_revision, px_per_tick, height_px, theme_id)` so layers stay warm
/// across high-frequency overlay refreshes and invalidate only on semantic edits, zoom/scale
/// changes, height changes, or theme switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RetainedLayerKey {
    pub owner_id: LayerId,
    pub content_revision: u64,
    pub px_per_tick_bits: u32,
    pub height_px: u32,
    pub theme_id: u64,
}

impl RetainedLayerKey {
    pub fn new(
        owner_id: LayerId,
        content_revision: u64,
        px_per_tick: f32,
        height_px: u32,
        theme_id: u64,
    ) -> Self {
        Self {
            owner_id,
            content_revision,
            px_per_tick_bits: canonical_f32_bits(px_per_tick),
            height_px,
            theme_id,
        }
    }

    pub fn from_layer(layer: &RetainedLayer, scale: f32, height_px: u32, theme_id: u64) -> Self {
        Self::new(layer.id, layer.content_hash, scale, height_px, theme_id)
    }

    pub fn px_per_tick(self) -> f32 {
        f32::from_bits(self.px_per_tick_bits)
    }
}

/// Cached rasterized surface for a single retained layer.
#[derive(Clone)]
pub struct CachedLayer {
    key: RetainedLayerKey,
    bounds: Rect,
    scale: f32,
    dev_rect: IRect,
    image: Arc<Image>,
    last_used_frame: u64,
    byte_size: usize,
}

impl CachedLayer {
    pub fn new(
        key: RetainedLayerKey,
        bounds: Rect,
        scale: f32,
        dev_rect: IRect,
        image: Image,
        frame: u64,
    ) -> Self {
        let byte_size = (image.width() as usize)
            .saturating_mul(image.height() as usize)
            .saturating_mul(4);
        Self {
            key,
            bounds,
            scale,
            dev_rect,
            image: Arc::new(image),
            last_used_frame: frame,
            byte_size,
        }
    }

    pub fn key(&self) -> RetainedLayerKey {
        self.key
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn dev_rect(&self) -> IRect {
        self.dev_rect
    }

    pub fn image(&self) -> &Image {
        &self.image
    }

    pub(crate) fn image_arc(&self) -> Arc<Image> {
        Arc::clone(&self.image)
    }

    pub fn last_used_frame(&self) -> u64 {
        self.last_used_frame
    }

    pub fn byte_size(&self) -> usize {
        self.byte_size
    }

    fn matches_geometry(&self, bounds: Rect, scale: f32, dev_rect: IRect) -> bool {
        self.bounds == bounds
            && canonical_f32_bits(self.scale) == canonical_f32_bits(scale)
            && self.dev_rect == dev_rect
            && self.image.width() == dev_rect.width
            && self.image.height() == dev_rect.height
    }
}

impl fmt::Debug for CachedLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedLayer")
            .field("key", &self.key)
            .field("bounds", &self.bounds)
            .field("scale", &self.scale)
            .field("dev_rect", &self.dev_rect)
            .field("last_used_frame", &self.last_used_frame)
            .field("byte_size", &self.byte_size)
            .finish()
    }
}

/// Telemetry counters for `RetainedLayerCache`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub invalidations: u64,
    pub entries: usize,
    pub total_bytes: usize,
}

/// Keyed LRU raster cache for retained UI chrome, track lanes, rulers, and waveform/note tiles.
pub struct RetainedLayerCache {
    entries: HashMap<RetainedLayerKey, CachedLayer>,
    frame_counter: u64,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
    invalidations: u64,
}

impl Default for RetainedLayerCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RetainedLayerCache {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_CACHE_MAX_ENTRIES, DEFAULT_CACHE_MAX_BYTES)
    }

    pub fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            frame_counter: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1024),
            total_bytes: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
            invalidations: 0,
        }
    }

    pub fn begin_frame(&mut self) -> u64 {
        self.frame_counter = self.frame_counter.saturating_add(1);
        self.frame_counter
    }

    pub fn frame_counter(&self) -> u64 {
        self.frame_counter
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            invalidations: self.invalidations,
            entries: self.entries.len(),
            total_bytes: self.total_bytes,
        }
    }

    pub fn peek(&self, key: &RetainedLayerKey) -> Option<&CachedLayer> {
        self.entries.get(key)
    }

    pub fn get(&mut self, key: &RetainedLayerKey) -> Option<&CachedLayer> {
        let frame = self.frame_counter;
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_used_frame = frame;
            self.hits = self.hits.saturating_add(1);
            Some(entry)
        } else {
            None
        }
    }

    pub fn insert(&mut self, key: RetainedLayerKey, mut layer: CachedLayer) {
        layer.key = key;
        layer.last_used_frame = self.frame_counter;
        if let Some(previous) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.byte_size);
        }
        self.total_bytes = self.total_bytes.saturating_add(layer.byte_size);
        self.entries.insert(key, layer);
        self.evict_over_budget(Some(key));
    }

    /// Looks up or rasterizes a retained layer under an explicit `RetainedLayerKey`.
    ///
    /// Returns `Ok(None)` if `bounds` projects outside `viewport` to an empty device rect.
    /// Otherwise returns `Ok(Some((entry, cache_hit)))`.
    pub fn get_or_rasterize(
        &mut self,
        key: RetainedLayerKey,
        bounds: Rect,
        scale: f32,
        viewport: (u32, u32),
        commands: &[Command],
        backdrop_blur_enabled: bool,
    ) -> Result<Option<(&CachedLayer, bool)>, RasterError> {
        let dev_rect = bounds
            .to_device(scale)
            .clamp_to_size(viewport.0, viewport.1);
        if dev_rect.is_empty() {
            return Ok(None);
        }
        let is_hit = self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.matches_geometry(bounds, scale, dev_rect));
        if is_hit {
            let frame = self.frame_counter;
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.last_used_frame = frame;
                self.hits = self.hits.saturating_add(1);
            }
            return Ok(self.entries.get(&key).map(|entry| (entry, true)));
        }

        let recycled = self.take_stale_for_owner_and_theme(
            key.owner_id,
            key.theme_id,
            Some(key),
            (dev_rect.width, dev_rect.height),
        );
        let image = crate::raster::rasterize_layer_commands(
            bounds,
            dev_rect,
            scale,
            commands,
            backdrop_blur_enabled,
            recycled,
        )?;
        let cached = CachedLayer::new(key, bounds, scale, dev_rect, image, self.frame_counter);
        self.misses = self.misses.saturating_add(1);
        self.insert(key, cached);
        Ok(self.entries.get(&key).map(|entry| (entry, false)))
    }

    /// Looks up or rasterizes a `RetainedLayer` from a `FrameScene`.
    pub fn get_or_rasterize_retained(
        &mut self,
        layer: &RetainedLayer,
        scale: f32,
        viewport: (u32, u32),
        theme_id: u64,
        backdrop_blur_enabled: bool,
    ) -> Result<Option<(&CachedLayer, bool)>, RasterError> {
        let dev_rect = layer
            .bounds
            .to_device(scale)
            .clamp_to_size(viewport.0, viewport.1);
        if dev_rect.is_empty() {
            return Ok(None);
        }
        let key = RetainedLayerKey::from_layer(layer, scale, dev_rect.height, theme_id);
        self.get_or_rasterize(
            key,
            layer.bounds,
            scale,
            viewport,
            &layer.commands,
            backdrop_blur_enabled,
        )
    }

    /// Removes all cached entries belonging to `id`.
    pub fn invalidate_layer(&mut self, id: LayerId) -> usize {
        self.remove_matching(|key, _| key.owner_id == id)
    }

    /// Removes cached entries for `id` whose `content_revision` differs from `current_revision`.
    pub fn invalidate_stale_revisions(&mut self, id: LayerId, current_revision: u64) -> usize {
        self.remove_matching(|key, _| {
            key.owner_id == id && key.content_revision != current_revision
        })
    }

    /// Removes all cached entries generated under `theme_id`.
    pub fn invalidate_theme(&mut self, theme_id: u64) -> usize {
        self.remove_matching(|key, _| key.theme_id == theme_id)
    }

    /// Keeps only entries matching `active_theme_id`, invalidating all other themes.
    pub fn retain_theme(&mut self, active_theme_id: u64) -> usize {
        self.remove_matching(|key, _| key.theme_id != active_theme_id)
    }

    /// Prunes entries that have not been accessed within `max_age_frames` frames.
    pub fn prune_older_than(&mut self, max_age_frames: u64) -> usize {
        let cutoff = self.frame_counter.saturating_sub(max_age_frames);
        let removed = self.remove_matching(|_, entry| entry.last_used_frame < cutoff);
        self.evictions = self.evictions.saturating_add(removed as u64);
        removed
    }

    pub fn clear(&mut self) {
        let count = self.entries.len() as u64;
        self.entries.clear();
        self.total_bytes = 0;
        self.invalidations = self.invalidations.saturating_add(count);
    }

    fn remove_matching<F>(&mut self, mut predicate: F) -> usize
    where
        F: FnMut(&RetainedLayerKey, &CachedLayer) -> bool,
    {
        let keys: Vec<RetainedLayerKey> = self
            .entries
            .iter()
            .filter(|(k, v)| predicate(k, v))
            .map(|(k, _)| *k)
            .collect();
        for key in &keys {
            if let Some(removed) = self.entries.remove(key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size);
                self.invalidations = self.invalidations.saturating_add(1);
            }
        }
        keys.len()
    }

    fn take_stale_for_owner_and_theme(
        &mut self,
        owner: LayerId,
        theme_id: u64,
        keep_key: Option<RetainedLayerKey>,
        wanted_size: (u32, u32),
    ) -> Option<Image> {
        let stale: Vec<RetainedLayerKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| k.owner_id == owner && k.theme_id == theme_id && Some(*k) != keep_key)
            .collect();
        let mut recycled = None;
        for key in stale {
            if let Some(removed) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size);
                self.invalidations = self.invalidations.saturating_add(1);
                if recycled.is_none()
                    && (removed.image.width(), removed.image.height()) == wanted_size
                {
                    recycled = Arc::try_unwrap(removed.image).ok();
                }
            }
        }
        recycled
    }

    fn evict_over_budget(&mut self, protect: Option<RetainedLayerKey>) {
        while self.entries.len() > self.max_entries
            || (self.total_bytes > self.max_bytes && self.entries.len() > 1)
        {
            let victim = self
                .entries
                .iter()
                .filter(|(k, _)| Some(**k) != protect)
                .min_by_key(|(k, v)| (v.last_used_frame, **k))
                .map(|(k, _)| *k);
            let Some(victim_key) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size);
                self.evictions = self.evictions.saturating_add(1);
            }
        }
    }
}

/// Explicit four-stage frame lifecycle state (R2 §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameState {
    Captured,
    Submitted,
    Presented,
    Retired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTicket {
    pub frame_id: u64,
    pub state: FrameState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameLifecycleError {
    FrameMismatch { expected: Option<u64>, actual: u64 },
    InvalidTransition { from: FrameState, to: FrameState },
}

impl fmt::Display for FrameLifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameMismatch { expected, actual } => {
                write!(f, "frame id mismatch: expected {expected:?}, got {actual}")
            }
            Self::InvalidTransition { from, to } => {
                write!(f, "invalid frame lifecycle transition: {from:?} -> {to:?}")
            }
        }
    }
}

impl std::error::Error for FrameLifecycleError {}

/// Tracks frame transitions through `Captured -> Submitted -> Presented -> Retired`.
#[derive(Clone, Debug, Default)]
pub struct FrameLifecycle {
    next_id: u64,
    current: Option<FrameTicket>,
    retired_count: u64,
}

impl FrameLifecycle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Option<FrameTicket> {
        self.current
    }

    pub fn retired_count(&self) -> u64 {
        self.retired_count
    }

    pub fn capture(&mut self) -> FrameTicket {
        self.next_id = self.next_id.saturating_add(1);
        let ticket = FrameTicket {
            frame_id: self.next_id,
            state: FrameState::Captured,
        };
        self.current = Some(ticket);
        ticket
    }

    pub fn submit(&mut self, frame_id: u64) -> Result<FrameTicket, FrameLifecycleError> {
        self.transition(frame_id, FrameState::Captured, FrameState::Submitted)
    }

    pub fn present(&mut self, frame_id: u64) -> Result<FrameTicket, FrameLifecycleError> {
        self.transition(frame_id, FrameState::Submitted, FrameState::Presented)
    }

    pub fn retire(&mut self, frame_id: u64) -> Result<FrameTicket, FrameLifecycleError> {
        let ticket = self.transition(frame_id, FrameState::Presented, FrameState::Retired)?;
        self.retired_count = self.retired_count.saturating_add(1);
        Ok(ticket)
    }

    fn transition(
        &mut self,
        frame_id: u64,
        expected_state: FrameState,
        next_state: FrameState,
    ) -> Result<FrameTicket, FrameLifecycleError> {
        let Some(current) = self.current else {
            return Err(FrameLifecycleError::FrameMismatch {
                expected: None,
                actual: frame_id,
            });
        };
        if current.frame_id != frame_id {
            return Err(FrameLifecycleError::FrameMismatch {
                expected: Some(current.frame_id),
                actual: frame_id,
            });
        }
        if current.state != expected_state {
            return Err(FrameLifecycleError::InvalidTransition {
                from: current.state,
                to: next_state,
            });
        }
        let ticket = FrameTicket {
            frame_id,
            state: next_state,
        };
        self.current = Some(ticket);
        Ok(ticket)
    }
}
