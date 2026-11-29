use std::sync::Arc;

use tiny_skia::Pixmap;

use crate::raster::{
    composite_layer_pixmap_clipped, copy_device_rect, fill_device_rect, paint_commands_into_pixmap,
    skia_color,
};
use crate::scene::{canonical_f32_bits, hash_rect, hash_scene, FnvHasher};
use crate::{
    Backdrop, Color, Command, DamageRegionSet, DeviceDamage, FrameLifecycle, FrameScene,
    FrameState, HighFreqOverlay, IRect, Image, LayerId, OverlayScene, RasterError, Rect,
    RetainedLayer, RetainedLayerCache, RetainedLayerKey, DEFAULT_FULL_REDRAW_THRESHOLD,
};

/// Performance and cache counters recorded by `Compositor` / `GfxBackend`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackendStats {
    pub frames_presented: u64,
    pub base_rebuilds: u64,
    pub layer_cache_hits: u64,
    pub layer_cache_misses: u64,
    pub overlay_only_frames: u64,
    pub full_promotions: u64,
    pub partial_updates: u64,
}

/// Abstract frame presentation backend (R2 §3.4).
pub trait GfxBackend {
    fn present(&mut self, frame: &FrameScene) -> Result<(), RasterError>;
}

/// Persistent CPU compositor backing `CpuSkiaBackend`.
///
/// Reuses `base`, `static`, and `present` pixel buffers across frames, caches `RetainedLayer`
/// surfaces in `RetainedLayerCache`, tracks dirty regions via `DamageRegionSet`, and composites
/// high-frequency playheads/meters/ghosts (`HighFreqOverlay` / `OverlayScene`) without rebuilding
/// cached static layers.
pub struct Compositor {
    base_pixmap: Option<Pixmap>,
    static_pixmap: Option<Pixmap>,
    present_image: Option<Image>,
    cache: RetainedLayerCache,
    viewport_size: (u32, u32),
    viewport_scale: f32,
    viewport_bg: Option<Color>,
    prev_base_hash: Option<u64>,
    prev_static_sig: Option<u64>,
    prev_layers: Vec<(LayerId, u64, Rect)>,
    prev_overlay_damage: DamageRegionSet,
    last_damage: DamageRegionSet,
    last_device_damage: DeviceDamage,
    damage_threshold: f32,
    playhead_color: Color,
    theme_id: u64,
    backdrop_blur_enabled: bool,
    lifecycle: FrameLifecycle,
    stats: BackendStats,
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}

impl Compositor {
    pub fn new() -> Self {
        Self::with_cache(RetainedLayerCache::new())
    }

    pub fn with_cache(cache: RetainedLayerCache) -> Self {
        Self {
            base_pixmap: None,
            static_pixmap: None,
            present_image: None,
            cache,
            viewport_size: (0, 0),
            viewport_scale: 1.0,
            viewport_bg: None,
            prev_base_hash: None,
            prev_static_sig: None,
            prev_layers: Vec::new(),
            prev_overlay_damage: DamageRegionSet::new(),
            last_damage: DamageRegionSet::new(),
            last_device_damage: DeviceDamage::new(),
            damage_threshold: DEFAULT_FULL_REDRAW_THRESHOLD,
            playhead_color: HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR,
            theme_id: 0,
            backdrop_blur_enabled: true,
            lifecycle: FrameLifecycle::new(),
            stats: BackendStats::default(),
        }
    }

    pub fn playhead_color(&self) -> Color {
        self.playhead_color
    }

    pub fn set_playhead_color(&mut self, color: Color) {
        self.playhead_color = color;
    }

    pub fn theme_id(&self) -> u64 {
        self.theme_id
    }

    /// Switches active theme ID, invalidating cached layers produced under other themes.
    pub fn set_theme_id(&mut self, theme_id: u64) {
        if self.theme_id != theme_id {
            self.theme_id = theme_id;
            self.cache.retain_theme(theme_id);
            self.prev_static_sig = None;
        }
    }

    pub fn set_damage_threshold(&mut self, threshold: f32) {
        self.damage_threshold = if threshold.is_finite() {
            threshold.clamp(f32::EPSILON, 1.0)
        } else {
            DEFAULT_FULL_REDRAW_THRESHOLD
        };
    }

    pub fn backdrop_blur_enabled(&self) -> bool {
        self.backdrop_blur_enabled
    }

    /// Toggles D29 backdrop blur execution (e.g. disabled behind Settings/Preferences overlays).
    pub fn set_backdrop_blur_enabled(&mut self, enabled: bool) {
        if self.backdrop_blur_enabled != enabled {
            self.backdrop_blur_enabled = enabled;
            self.invalidate_all();
        }
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if self.viewport_size != (width, height)
            || canonical_f32_bits(self.viewport_scale) != canonical_f32_bits(scale)
        {
            self.viewport_size = (width, height);
            self.viewport_scale = scale;
            self.base_pixmap = None;
            self.static_pixmap = None;
            self.present_image = None;
            self.invalidate_all();
        }
    }

    pub fn invalidate_all(&mut self) {
        self.cache.clear();
        self.prev_base_hash = None;
        self.prev_static_sig = None;
        self.prev_layers.clear();
        self.prev_overlay_damage.clear();
        self.last_damage.clear();
        self.last_device_damage.clear();
    }

    pub fn cache(&self) -> &RetainedLayerCache {
        &self.cache
    }

    pub fn cache_mut(&mut self) -> &mut RetainedLayerCache {
        &mut self.cache
    }

    pub fn image(&self) -> Option<&Image> {
        self.present_image.as_ref()
    }

    pub fn last_damage(&self) -> &DamageRegionSet {
        &self.last_damage
    }

    pub fn last_device_damage(&self) -> &DeviceDamage {
        &self.last_device_damage
    }

    pub fn lifecycle(&self) -> &FrameLifecycle {
        &self.lifecycle
    }

    pub fn stats(&self) -> BackendStats {
        self.stats
    }

    pub fn write_xrgb(&self, out: &mut [u32]) {
        if let Some(image) = &self.present_image {
            image.write_xrgb(out);
        }
    }

    pub fn write_xrgb_dirty(&self, damage: &DeviceDamage, out: &mut [u32], stride: usize) {
        if let Some(image) = &self.present_image {
            image.write_xrgb_dirty(damage, out, stride);
        }
    }

    /// Renders a full layered `FrameScene`, reusing persistent surfaces and cached static layers,
    /// and returns the coalesced device-pixel damage for downstream surface blits.
    pub fn render(&mut self, frame: &FrameScene) -> Result<DeviceDamage, RasterError> {
        let width = frame.width();
        let height = frame.height();
        if width == 0 || height == 0 {
            return Err(RasterError::Size);
        }
        let scale = frame.scale();
        let viewport_logical = Rect::new(0.0, 0.0, width as f32 / scale, height as f32 / scale);

        self.retire_previous_frame();
        let ticket = self.lifecycle.capture();
        let _ = self.lifecycle.submit(ticket.frame_id);

        self.cache.begin_frame();

        let size_changed = self.viewport_size != (width, height);
        let scale_changed = canonical_f32_bits(self.viewport_scale) != canonical_f32_bits(scale);
        let bg_changed = self.viewport_bg != Some(frame.base.background());
        let viewport_changed = size_changed
            || scale_changed
            || bg_changed
            || self.base_pixmap.is_none()
            || self.static_pixmap.is_none()
            || self.present_image.is_none();

        if size_changed || self.base_pixmap.is_none() {
            self.base_pixmap = Some(Pixmap::new(width, height).ok_or(RasterError::Size)?);
            self.static_pixmap = Some(Pixmap::new(width, height).ok_or(RasterError::Size)?);
            self.present_image = Some(Image::from_pixmap(
                Pixmap::new(width, height).ok_or(RasterError::Size)?,
            ));
        }
        if viewport_changed {
            self.prev_base_hash = None;
            self.prev_static_sig = None;
            self.prev_layers.clear();
            self.prev_overlay_damage.clear();
        }

        let base_hash = hash_scene(&frame.base);
        let static_sig = compute_static_signature(
            base_hash,
            &frame.layers,
            self.theme_id,
            self.backdrop_blur_enabled,
        );
        let base_changed = viewport_changed || self.prev_base_hash != Some(base_hash);
        let static_unchanged = !base_changed && self.prev_static_sig == Some(static_sig);

        let overlay_scene = OverlayScene::from_high_freq(&frame.overlay, self.playhead_color);

        if static_unchanged {
            self.touch_active_layers(&frame.layers, scale, (width, height));
            let dev_damage = self.compose_overlay_fast(
                &overlay_scene,
                &frame.dirty_rects,
                (width, height),
                scale,
                viewport_logical,
            );
            self.stats.overlay_only_frames = self.stats.overlay_only_frames.saturating_add(1);
            self.stats.frames_presented = self.stats.frames_presented.saturating_add(1);
            let _ = self.lifecycle.present(ticket.frame_id);
            return Ok(dev_damage);
        }

        let mut frame_damage = DamageRegionSet::with_threshold(self.damage_threshold);

        // 1. Update base pixmap (full or partial dirty-rect repaint).
        if viewport_changed || (base_changed && frame.dirty_rects.is_empty()) {
            let mut base_px = self.base_pixmap.take().ok_or(RasterError::Size)?;
            base_px.fill(skia_color(frame.base.background()));
            base_px = paint_commands_into_pixmap(
                base_px,
                scale,
                frame.base.commands(),
                None,
                self.backdrop_blur_enabled,
            );
            self.base_pixmap = Some(base_px);
            frame_damage.mark_full();
            self.stats.base_rebuilds = self.stats.base_rebuilds.saturating_add(1);
        } else if base_changed {
            let mut base_dirty = DamageRegionSet::with_threshold(self.damage_threshold);
            base_dirty.extend(frame.dirty_rects.iter().copied());
            base_dirty.clamp_to(viewport_logical);
            let mut dev_dirty = base_dirty.to_device((width, height), scale);
            if self.backdrop_blur_enabled && !dev_dirty.is_full((width, height)) {
                let blur_regions =
                    collect_backdrop_blur_regions(frame.base.commands(), scale, (width, height));
                if !blur_regions.is_empty() {
                    let mut expanded_region = vec![false; blur_regions.len()];
                    loop {
                        let mut changed = false;
                        for (idx, &(logical_bounds, dev_bounds)) in blur_regions.iter().enumerate()
                        {
                            if expanded_region[idx] {
                                continue;
                            }
                            let overlaps = dev_dirty
                                .rects()
                                .iter()
                                .any(|&dr| !dr.intersect(dev_bounds).is_empty());
                            if overlaps {
                                expanded_region[idx] = true;
                                let covered = dev_dirty.rects().iter().any(|&dr| {
                                    dr.x <= dev_bounds.x
                                        && dr.y <= dev_bounds.y
                                        && dr.right() >= dev_bounds.right()
                                        && dr.bottom() >= dev_bounds.bottom()
                                });
                                if !covered {
                                    base_dirty.add(logical_bounds);
                                    changed = true;
                                }
                            }
                        }
                        if !changed {
                            break;
                        }
                        base_dirty.clamp_to(viewport_logical);
                        dev_dirty = base_dirty.to_device((width, height), scale);
                        if dev_dirty.is_full((width, height)) {
                            break;
                        }
                    }
                    if !dev_dirty.is_full((width, height)) {
                        for (idx, &(_, dev_bounds)) in blur_regions.iter().enumerate() {
                            if expanded_region[idx] {
                                dev_dirty.add(dev_bounds);
                            }
                        }
                        if dev_dirty.coverage_ratio((width, height))
                            > f64::from(self.damage_threshold)
                        {
                            dev_dirty.mark_full((width, height));
                        }
                    }
                }
            }
            let mut base_px = self.base_pixmap.take().ok_or(RasterError::Size)?;
            if dev_dirty.is_full((width, height)) {
                base_px.fill(skia_color(frame.base.background()));
                base_px = paint_commands_into_pixmap(
                    base_px,
                    scale,
                    frame.base.commands(),
                    None,
                    self.backdrop_blur_enabled,
                );
                frame_damage.mark_full();
            } else {
                for &dr in dev_dirty.rects() {
                    fill_device_rect(&mut base_px, dr, frame.base.background());
                    base_px = paint_commands_into_pixmap(
                        base_px,
                        scale,
                        frame.base.commands(),
                        Some(dr),
                        self.backdrop_blur_enabled,
                    );
                }
                frame_damage.merge_from(&base_dirty);
            }
            self.base_pixmap = Some(base_px);
            self.stats.base_rebuilds = self.stats.base_rebuilds.saturating_add(1);
        } else {
            frame_damage.extend(frame.dirty_rects.iter().copied());
        }

        // 2. Resolve retained layers through cache and accumulate structural layer damage.
        let aa_pad = 1.5 / scale.max(1e-6);
        if !frame_damage.is_full() {
            accumulate_layer_diff_damage(
                &self.prev_layers,
                &frame.layers,
                aa_pad,
                &mut frame_damage,
            );
        }

        let mut active_layers: Vec<(Arc<Image>, IRect)> = Vec::with_capacity(frame.layers.len());
        for layer in &frame.layers {
            if let Some((entry, hit)) = self.cache.get_or_rasterize_retained(
                layer,
                scale,
                (width, height),
                self.theme_id,
                self.backdrop_blur_enabled,
            )? {
                if hit {
                    self.stats.layer_cache_hits = self.stats.layer_cache_hits.saturating_add(1);
                } else {
                    self.stats.layer_cache_misses = self.stats.layer_cache_misses.saturating_add(1);
                    frame_damage.add(layer.bounds.inflate(aa_pad));
                }
                active_layers.push((entry.image_arc(), entry.dev_rect()));
            }
        }

        // 3. Composite base + cached retained layers into static_pixmap.
        let static_dev_damage = frame_damage.to_device((width, height), scale);
        {
            let base_px = self.base_pixmap.as_ref().ok_or(RasterError::Size)?;
            let static_px = self.static_pixmap.as_mut().ok_or(RasterError::Size)?;
            let full_rect = IRect::new(0, 0, width, height);
            if viewport_changed || static_dev_damage.is_full((width, height)) {
                static_px.data_mut().copy_from_slice(base_px.data());
                for (image, dev_rect) in &active_layers {
                    composite_layer_pixmap_clipped(image.pixmap(), *dev_rect, static_px, full_rect);
                }
            } else {
                for &dr in static_dev_damage.rects() {
                    copy_device_rect(base_px, static_px, dr);
                    for (image, dev_rect) in &active_layers {
                        if dev_rect.intersect(dr).is_empty() {
                            continue;
                        }
                        composite_layer_pixmap_clipped(image.pixmap(), *dev_rect, static_px, dr);
                    }
                }
            }
        }

        // 4. Copy damaged regions static_pixmap -> present_image and paint high-frequency overlay.
        let new_overlay_damage = overlay_scene.damage_region(scale);
        frame_damage.merge_from(&self.prev_overlay_damage);
        frame_damage.merge_from(&new_overlay_damage);
        frame_damage.clamp_to(viewport_logical);
        let final_dev_damage = frame_damage.to_device((width, height), scale);
        self.apply_present_pass(
            &overlay_scene,
            &final_dev_damage,
            (width, height),
            scale,
            viewport_changed,
        )?;

        self.viewport_size = (width, height);
        self.viewport_scale = scale;
        self.viewport_bg = Some(frame.base.background());
        self.prev_base_hash = Some(base_hash);
        self.prev_static_sig = Some(static_sig);
        self.prev_layers = frame
            .layers
            .iter()
            .map(|layer| (layer.id, layer.content_hash, layer.bounds))
            .collect();
        self.prev_overlay_damage = new_overlay_damage;
        self.last_damage = frame_damage;
        self.last_device_damage = final_dev_damage.clone();
        self.stats.frames_presented = self.stats.frames_presented.saturating_add(1);
        let _ = self.lifecycle.present(ticket.frame_id);
        Ok(final_dev_damage)
    }

    /// Updates ONLY the high-frequency overlay channel atop the last static framebuffer without
    /// rebuilding `base` or any `RetainedLayer`.
    pub fn render_overlay(&mut self, overlay: &OverlayScene) -> Result<DeviceDamage, RasterError> {
        let (width, height) = self.viewport_size;
        if width == 0 || height == 0 || self.static_pixmap.is_none() || self.present_image.is_none()
        {
            return Err(RasterError::Backend(
                "cannot render overlay before a base frame has been presented".to_owned(),
            ));
        }
        let scale = self.viewport_scale;
        let viewport_logical = Rect::new(0.0, 0.0, width as f32 / scale, height as f32 / scale);

        self.retire_previous_frame();
        let ticket = self.lifecycle.capture();
        let _ = self.lifecycle.submit(ticket.frame_id);

        let dev_damage =
            self.compose_overlay_fast(overlay, &[], (width, height), scale, viewport_logical);
        self.stats.overlay_only_frames = self.stats.overlay_only_frames.saturating_add(1);
        self.stats.frames_presented = self.stats.frames_presented.saturating_add(1);
        let _ = self.lifecycle.present(ticket.frame_id);
        Ok(dev_damage)
    }

    fn compose_overlay_fast(
        &mut self,
        overlay: &OverlayScene,
        extra_dirty: &[Rect],
        size: (u32, u32),
        scale: f32,
        viewport_logical: Rect,
    ) -> DeviceDamage {
        let new_overlay_damage = overlay.damage_region(scale);
        let mut restore_damage = DamageRegionSet::with_threshold(self.damage_threshold);
        restore_damage.merge_from(&self.prev_overlay_damage);
        restore_damage.merge_from(&new_overlay_damage);
        restore_damage.extend(extra_dirty.iter().copied());
        restore_damage.clamp_to(viewport_logical);
        let dev_damage = restore_damage.to_device(size, scale);
        let _ = self.apply_present_pass(overlay, &dev_damage, size, scale, false);
        self.prev_overlay_damage = new_overlay_damage;
        self.last_damage = restore_damage;
        self.last_device_damage = dev_damage.clone();
        dev_damage
    }

    fn apply_present_pass(
        &mut self,
        overlay: &OverlayScene,
        dev_damage: &DeviceDamage,
        size: (u32, u32),
        scale: f32,
        force_full_copy: bool,
    ) -> Result<(), RasterError> {
        let static_px = self.static_pixmap.as_ref().ok_or(RasterError::Size)?;
        let mut present_img = self.present_image.take().ok_or(RasterError::Size)?;
        if force_full_copy || dev_damage.is_full(size) {
            present_img
                .pixmap_mut()
                .data_mut()
                .copy_from_slice(static_px.data());
            self.stats.full_promotions = self.stats.full_promotions.saturating_add(1);
        } else if !dev_damage.is_empty() {
            for &dr in dev_damage.rects() {
                copy_device_rect(static_px, present_img.pixmap_mut(), dr);
            }
            self.stats.partial_updates = self.stats.partial_updates.saturating_add(1);
        }
        if !overlay.is_empty() {
            let commands = overlay.to_commands();
            let pixmap = paint_commands_into_pixmap(
                present_img.into_pixmap(),
                scale,
                &commands,
                None,
                self.backdrop_blur_enabled,
            );
            present_img = Image::from_pixmap(pixmap);
        }
        self.present_image = Some(present_img);
        Ok(())
    }

    fn touch_active_layers(&mut self, layers: &[RetainedLayer], scale: f32, size: (u32, u32)) {
        for layer in layers {
            let dev_rect = layer.bounds.to_device(scale).clamp_to_size(size.0, size.1);
            if dev_rect.is_empty() {
                continue;
            }
            let key = RetainedLayerKey::from_layer(layer, scale, dev_rect.height, self.theme_id);
            if self.cache.get(&key).is_some() {
                self.stats.layer_cache_hits = self.stats.layer_cache_hits.saturating_add(1);
            }
        }
    }

    fn retire_previous_frame(&mut self) {
        if let Some(current) = self.lifecycle.current() {
            if current.state == FrameState::Presented {
                let _ = self.lifecycle.retire(current.frame_id);
            }
        }
    }
}

/// Primary deterministic CPU graphics backend built atop `tiny-skia` and `Compositor`.
pub struct CpuSkiaBackend {
    compositor: Compositor,
}

impl Default for CpuSkiaBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuSkiaBackend {
    pub fn new() -> Self {
        Self {
            compositor: Compositor::new(),
        }
    }

    pub fn with_cache_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            compositor: Compositor::with_cache(RetainedLayerCache::with_limits(
                max_entries,
                max_bytes,
            )),
        }
    }

    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    pub fn render(&mut self, frame: &FrameScene) -> Result<DeviceDamage, RasterError> {
        self.compositor.render(frame)
    }

    pub fn present_overlay(&mut self, overlay: &OverlayScene) -> Result<DeviceDamage, RasterError> {
        self.compositor.render_overlay(overlay)
    }

    pub fn image(&self) -> Option<&Image> {
        self.compositor.image()
    }

    pub fn write_xrgb(&self, out: &mut [u32]) {
        self.compositor.write_xrgb(out);
    }

    pub fn write_xrgb_dirty(&self, damage: &DeviceDamage, out: &mut [u32], stride: usize) {
        self.compositor.write_xrgb_dirty(damage, out, stride);
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
        self.compositor.resize(width, height, scale);
    }

    pub fn invalidate_all(&mut self) {
        self.compositor.invalidate_all();
    }

    pub fn set_playhead_color(&mut self, color: Color) {
        self.compositor.set_playhead_color(color);
    }

    pub fn set_theme_id(&mut self, theme_id: u64) {
        self.compositor.set_theme_id(theme_id);
    }

    pub fn set_damage_threshold(&mut self, threshold: f32) {
        self.compositor.set_damage_threshold(threshold);
    }

    pub fn set_backdrop_blur_enabled(&mut self, enabled: bool) {
        self.compositor.set_backdrop_blur_enabled(enabled);
    }

    pub fn cache(&self) -> &RetainedLayerCache {
        self.compositor.cache()
    }

    pub fn cache_mut(&mut self) -> &mut RetainedLayerCache {
        self.compositor.cache_mut()
    }

    pub fn last_damage(&self) -> &DamageRegionSet {
        self.compositor.last_damage()
    }

    pub fn last_device_damage(&self) -> &DeviceDamage {
        self.compositor.last_device_damage()
    }

    pub fn lifecycle(&self) -> &FrameLifecycle {
        self.compositor.lifecycle()
    }

    pub fn stats(&self) -> BackendStats {
        self.compositor.stats()
    }
}

impl GfxBackend for CpuSkiaBackend {
    fn present(&mut self, frame: &FrameScene) -> Result<(), RasterError> {
        self.compositor.render(frame).map(|_| ())
    }
}

fn collect_backdrop_blur_regions(
    commands: &[Command],
    scale: f32,
    viewport: (u32, u32),
) -> Vec<(Rect, IRect)> {
    let mut regions = Vec::new();
    let mut discard_depth = 0usize;
    let mut discarded_stack: Vec<bool> = Vec::new();
    for command in commands {
        match command {
            Command::PushLayer {
                bounds,
                opacity,
                backdrop,
            } => {
                if discard_depth > 0 {
                    discard_depth += 1;
                    discarded_stack.push(true);
                    continue;
                }
                let eff_opacity = if opacity.is_finite() {
                    opacity.clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if eff_opacity <= 0.0 {
                    discard_depth += 1;
                    discarded_stack.push(true);
                    continue;
                }
                let dev_rect = bounds
                    .to_device(scale)
                    .clamp_to_size(viewport.0, viewport.1);
                if let Some(Backdrop::Blur { radius }) = backdrop {
                    if radius.is_finite()
                        && *radius > 0.0
                        && (*radius * scale) >= 0.5
                        && !dev_rect.is_empty()
                    {
                        regions.push((*bounds, dev_rect));
                    }
                }
                if eff_opacity < 1.0 && dev_rect.is_empty() {
                    discard_depth += 1;
                    discarded_stack.push(true);
                } else {
                    discarded_stack.push(false);
                }
            }
            Command::PopLayer => {
                if discarded_stack.pop() == Some(true) {
                    discard_depth = discard_depth.saturating_sub(1);
                }
            }
            _ => {}
        }
    }
    regions
}

fn compute_static_signature(
    base_hash: u64,
    layers: &[RetainedLayer],
    theme_id: u64,
    backdrop_blur_enabled: bool,
) -> u64 {
    let mut h = FnvHasher::new();
    h.write_u64(base_hash);
    h.write_u64(theme_id);
    h.write_u8(u8::from(backdrop_blur_enabled));
    h.write_u64(layers.len() as u64);
    for layer in layers {
        h.write_u64(layer.id.raw());
        h.write_u64(layer.content_hash);
        hash_rect(&mut h, layer.bounds);
    }
    h.finish()
}

fn accumulate_layer_diff_damage(
    prev: &[(LayerId, u64, Rect)],
    curr: &[RetainedLayer],
    aa_pad: f32,
    damage: &mut DamageRegionSet,
) {
    // Removed, reordered, moved, or hash-changed layers invalidate both previous and current bounds.
    for (idx, &(old_id, old_hash, old_bounds)) in prev.iter().enumerate() {
        let same_in_place = curr.get(idx).is_some_and(|layer| {
            layer.id == old_id && layer.content_hash == old_hash && layer.bounds == old_bounds
        });
        if !same_in_place {
            damage.add(old_bounds.inflate(aa_pad));
        }
    }
    for (idx, layer) in curr.iter().enumerate() {
        let same_in_place = prev
            .get(idx)
            .is_some_and(|&(old_id, old_hash, old_bounds)| {
                old_id == layer.id && old_hash == layer.content_hash && old_bounds == layer.bounds
            });
        if !same_in_place {
            damage.add(layer.bounds.inflate(aa_pad));
        }
    }
}

#[cfg(feature = "wgpu")]
pub mod wgpu_scaffold {
    use super::{BackendStats, CpuSkiaBackend, GfxBackend};
    use crate::{
        DeviceDamage, FrameLifecycle, FrameScene, FrameState, Image, LayerId, RasterError,
    };

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub enum WgpuPresentMode {
        #[default]
        Fifo,
        Mailbox,
        Immediate,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub enum WgpuPowerPreference {
        #[default]
        LowPower,
        HighPerformance,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct WgpuBackendConfig {
        pub present_mode: WgpuPresentMode,
        pub power_preference: WgpuPowerPreference,
        pub msaa_samples: u32,
        pub damage_threshold: f32,
        pub max_cache_entries: usize,
        pub max_cache_bytes: usize,
    }

    impl Default for WgpuBackendConfig {
        fn default() -> Self {
            Self {
                present_mode: WgpuPresentMode::Fifo,
                power_preference: WgpuPowerPreference::LowPower,
                msaa_samples: 1,
                damage_threshold: crate::DEFAULT_FULL_REDRAW_THRESHOLD,
                max_cache_entries: crate::DEFAULT_CACHE_MAX_ENTRIES,
                max_cache_bytes: crate::DEFAULT_CACHE_MAX_BYTES,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum WgpuSurfaceState {
        Unattached,
        SoftwareStaged,
    }

    /// Describes the retained-layer texture uploads and damaged screen regions planned for a frame.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct WgpuUploadPlan {
        pub viewport: (u32, u32),
        pub uploaded_layers: Vec<(LayerId, u64)>,
        pub damage: DeviceDamage,
    }

    /// Feature-gated `wgpu` backend scaffold (`--features wgpu`).
    ///
    /// Respects offline `Cargo.lock` constraints without pulling external GPU crates into default
    /// builds. In unattached mode, `present` validates the frame, computes the texture upload plan,
    /// and honestly returns `RasterError::Backend` until a hardware adapter is bound. With
    /// `WgpuBackend::with_software_staging`, it executes the full upload-planning pass atop
    /// `CpuSkiaBackend` for headless verification.
    pub struct WgpuBackend {
        config: WgpuBackendConfig,
        surface_state: WgpuSurfaceState,
        staging: Option<CpuSkiaBackend>,
        last_upload_plan: WgpuUploadPlan,
        lifecycle: FrameLifecycle,
    }

    impl WgpuBackend {
        pub fn new(config: WgpuBackendConfig) -> Self {
            Self {
                config,
                surface_state: WgpuSurfaceState::Unattached,
                staging: None,
                last_upload_plan: WgpuUploadPlan::default(),
                lifecycle: FrameLifecycle::new(),
            }
        }

        pub fn with_software_staging(config: WgpuBackendConfig) -> Self {
            let mut staging =
                CpuSkiaBackend::with_cache_limits(config.max_cache_entries, config.max_cache_bytes);
            staging.set_damage_threshold(config.damage_threshold);
            Self {
                config,
                surface_state: WgpuSurfaceState::SoftwareStaged,
                staging: Some(staging),
                last_upload_plan: WgpuUploadPlan::default(),
                lifecycle: FrameLifecycle::new(),
            }
        }

        pub fn config(&self) -> WgpuBackendConfig {
            self.config
        }

        pub fn surface_state(&self) -> WgpuSurfaceState {
            self.surface_state
        }

        pub fn last_upload_plan(&self) -> &WgpuUploadPlan {
            &self.last_upload_plan
        }

        pub fn staged_image(&self) -> Option<&Image> {
            self.staging.as_ref().and_then(CpuSkiaBackend::image)
        }

        pub fn lifecycle(&self) -> &FrameLifecycle {
            self.staging
                .as_ref()
                .map_or(&self.lifecycle, CpuSkiaBackend::lifecycle)
        }

        pub fn stats(&self) -> BackendStats {
            self.staging
                .as_ref()
                .map_or_else(BackendStats::default, CpuSkiaBackend::stats)
        }
    }

    impl GfxBackend for WgpuBackend {
        fn present(&mut self, frame: &FrameScene) -> Result<(), RasterError> {
            if frame.width() == 0 || frame.height() == 0 {
                return Err(RasterError::Size);
            }
            let uploaded_layers: Vec<(LayerId, u64)> = frame
                .layers
                .iter()
                .map(|layer| (layer.id, layer.content_hash))
                .collect();
            if let Some(staging) = self.staging.as_mut() {
                let damage = staging.render(frame)?;
                self.last_upload_plan = WgpuUploadPlan {
                    viewport: (frame.width(), frame.height()),
                    uploaded_layers,
                    damage,
                };
                Ok(())
            } else {
                if let Some(current) = self.lifecycle.current() {
                    if current.state == FrameState::Presented {
                        let _ = self.lifecycle.retire(current.frame_id);
                    }
                }
                let ticket = self.lifecycle.capture();
                let _ = self.lifecycle.submit(ticket.frame_id);
                let mut damage = DeviceDamage::new();
                damage.mark_full((frame.width(), frame.height()));
                self.last_upload_plan = WgpuUploadPlan {
                    viewport: (frame.width(), frame.height()),
                    uploaded_layers,
                    damage,
                };
                Err(RasterError::Backend(
                    "wgpu hardware adapter is not attached; use CpuSkiaBackend or WgpuBackend::with_software_staging"
                        .to_owned(),
                ))
            }
        }
    }
}
