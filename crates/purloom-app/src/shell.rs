use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use purloom_core::TrackId;
use purloom_gfx::{
    hash_commands, BackendStats, Color, Command as GfxCommand, CpuSkiaBackend, DeviceDamage,
    FrameScene, GpuContext, GpuFrameTimings, GpuRenderer, GpuSurface, HighFreqOverlay, IRect,
    Image, OverlayScene, Point, Rect, RetainedLayer, Scene, WgpuPowerPreference, WgpuPresentMode,
};
use purloom_ui::{CursorIcon, Event, RegisteredSlot, TelemetrySlotKind, TextSystem, Ui};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::content::{open_content_with, Content};
use crate::ime_sync::{ImeCall, ImeSync};
use crate::lifecycle::Generation;
use crate::preferences::Preferences;
use crate::shell_events::{
    blit_image_dirty, blit_image_full, cursor_icon, logical_size, pace, poll_instant, xrgb,
    ExtendedEvent, InputQueue, KeyInput, NavButton, Translator,
};
use crate::studio::{Polled, Services};
use crate::window::WindowArgs;
use crate::ActionRegistry;

const WINDOW_WIDTH: u32 = 1_280;
const WINDOW_HEIGHT: u32 = 720;
const MIN_WIDTH: u32 = 640;
const MIN_HEIGHT: u32 = 400;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug)]
pub struct ShellError(String);

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ShellError {}

fn failure(error: impl fmt::Display) -> ShellError {
    ShellError(error.to_string())
}

#[derive(Clone, Copy, Debug)]
enum UserEvent {
    Wake,
}

fn apply_ime(window: &Window, call: ImeCall) {
    match call {
        ImeCall::Allow(allowed) => window.set_ime_allowed(allowed),
        ImeCall::Area { x, y, w, h } => {
            window.set_ime_cursor_area(PhysicalPosition::new(x, y), PhysicalSize::new(w, h));
        }
    }
}

fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else if value.is_nan() {
        f32::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

struct Fnv64(u64);

impl Fnv64 {
    const fn new() -> Self {
        Self(FNV_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_f32(&mut self, value: f32) {
        self.write_u32(canonical_f32_bits(value));
    }

    fn write_rect(&mut self, rect: Rect) {
        self.write_f32(rect.x);
        self.write_f32(rect.y);
        self.write_f32(rect.width);
        self.write_f32(rect.height);
    }

    fn write_color(&mut self, color: Color) {
        self.write_f32(color.r);
        self.write_f32(color.g);
        self.write_f32(color.b);
        self.write_f32(color.a);
    }

    const fn finish(self) -> u64 {
        self.0
    }
}

fn compute_scene_signature(base_hash: u64, layers: &[RetainedLayer]) -> u64 {
    let mut h = Fnv64::new();
    h.write_u64(base_hash);
    h.write_u64(layers.len() as u64);
    for layer in layers {
        h.write_u64(layer.id.raw());
        h.write_u64(layer.content_hash);
        h.write_rect(layer.bounds);
    }
    h.finish()
}

fn hash_high_freq_overlay(overlay: &HighFreqOverlay, playhead_color: Color) -> u64 {
    let mut h = Fnv64::new();
    h.write_u64(overlay.playheads.len() as u64);
    for &rect in &overlay.playheads {
        h.write_rect(rect);
        h.write_color(playhead_color);
    }
    h.write_u64(overlay.meter_bars.len() as u64);
    for &(rect, color) in &overlay.meter_bars {
        h.write_rect(rect);
        h.write_color(color);
    }
    h.write_u64(hash_commands(&overlay.drag_ghosts));
    h.finish()
}

fn hash_overlay_scene(overlay: &OverlayScene) -> u64 {
    let mut h = Fnv64::new();
    h.write_u64(overlay.playheads.len() as u64);
    for &(rect, color) in &overlay.playheads {
        h.write_rect(rect);
        h.write_color(color);
    }
    h.write_u64(overlay.meter_bars.len() as u64);
    for &(rect, color) in &overlay.meter_bars {
        h.write_rect(rect);
        h.write_color(color);
    }
    h.write_u64(hash_commands(&overlay.commands));
    h.finish()
}

const METER_FLOOR_DB: f32 = -60.0;

fn meter_level_fraction(db: f32) -> f32 {
    if !db.is_finite() || db <= METER_FLOOR_DB {
        0.0
    } else {
        ((db.clamp(METER_FLOOR_DB, 0.0) - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
    }
}

fn meter_level_color(db: f32, ui: &Ui) -> Color {
    let c = ui.theme().components;
    if db > 0.0 {
        c.meter_clip
    } else if db > -6.0 {
        c.meter_high
    } else if db > -18.0 {
        c.meter_mid
    } else {
        c.meter_low
    }
}

fn telemetry_slot_levels(slot: &RegisteredSlot, host: &StudioHost) -> Option<[f32; 2]> {
    let Content::Workbench(workbench) = host.content() else {
        return None;
    };
    if slot.id.0 == u64::MAX {
        workbench.master_meter_levels()
    } else {
        workbench.track_meter_levels(TrackId(slot.id.0))
    }
}

fn telemetry_slot_mod_value(slot: &RegisteredSlot, host: &StudioHost) -> Option<f32> {
    let Content::Workbench(workbench) = host.content() else {
        return None;
    };
    workbench.mod_telemetry_value(slot.id.0)
}

/// Projects `Ui::telemetry_slots()` + live `StudioHost` meter/playhead/modulator readings into a
/// `HighFreqOverlay` so `CpuSkiaBackend` composites high-frequency playheads, meters, and
/// modulator indicators cleanly on top of retained static frames.
fn build_telemetry_overlay(
    slots: &[RegisteredSlot],
    host: &StudioHost,
    ui: &Ui,
) -> HighFreqOverlay {
    let mut overlay = HighFreqOverlay::new();
    for slot in slots {
        let rect = slot.rect;
        if !(rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite())
            || rect.width <= 0.0
            || rect.height <= 0.0
        {
            continue;
        }
        match slot.kind {
            TelemetrySlotKind::Playhead => {
                overlay.push_playhead(rect);
            }
            TelemetrySlotKind::MeterVertical => {
                let Some([left_db, right_db]) = telemetry_slot_levels(slot, host) else {
                    continue;
                };
                let left_frac = meter_level_fraction(left_db);
                let right_frac = meter_level_fraction(right_db);
                if left_frac <= 0.0 && right_frac <= 0.0 {
                    continue;
                }
                if rect.width >= 4.0 {
                    let gap = 1.0_f32;
                    let col_w = ((rect.width - gap) * 0.5).max(1.0);
                    if left_frac > 0.0 {
                        let h = (rect.height * left_frac).max(1.0);
                        overlay.push_meter_bar(
                            Rect::new(rect.x, rect.bottom() - h, col_w, h),
                            meter_level_color(left_db, ui),
                        );
                    }
                    if right_frac > 0.0 {
                        let h = (rect.height * right_frac).max(1.0);
                        overlay.push_meter_bar(
                            Rect::new(rect.x + col_w + gap, rect.bottom() - h, col_w, h),
                            meter_level_color(right_db, ui),
                        );
                    }
                } else {
                    let peak_db = left_db.max(right_db);
                    let frac = left_frac.max(right_frac);
                    let h = (rect.height * frac).max(1.0);
                    overlay.push_meter_bar(
                        Rect::new(rect.x, rect.bottom() - h, rect.width, h),
                        meter_level_color(peak_db, ui),
                    );
                }
            }
            TelemetrySlotKind::MeterHorizontal => {
                if let Some(norm) = telemetry_slot_mod_value(slot, host) {
                    if norm > 0.0 {
                        let w = (rect.width * norm.clamp(0.0, 1.0)).max(1.0);
                        overlay.push_meter_bar(
                            Rect::new(rect.x, rect.y, w, rect.height),
                            ui.theme().palette.accent_modulation,
                        );
                    }
                    continue;
                }
                let Some([left_db, right_db]) = telemetry_slot_levels(slot, host) else {
                    continue;
                };
                let peak_db = left_db.max(right_db);
                let frac = meter_level_fraction(peak_db);
                if frac > 0.0 {
                    let w = (rect.width * frac).max(1.0);
                    overlay.push_meter_bar(
                        Rect::new(rect.x, rect.y, w, rect.height),
                        meter_level_color(peak_db, ui),
                    );
                }
            }
            TelemetrySlotKind::ModDot => {
                let Some(norm) = telemetry_slot_mod_value(slot, host) else {
                    continue;
                };
                let radius = (rect.width.min(rect.height) * 0.5 - 4.0).max(2.0);
                let angle = purloom_ui::dial_angle(norm);
                let c = rect.center();
                let dot = Point::new(c.x + angle.cos() * radius, c.y + angle.sin() * radius);
                overlay.push_ghost(GfxCommand::Circle {
                    center: dot,
                    radius: 2.5,
                    color: ui.theme().palette.accent_modulation,
                });
            }
            TelemetrySlotKind::ProgressRing | TelemetrySlotKind::Readout => {}
        }
    }
    overlay
}

enum SurfaceTarget {
    Gpu {
        surface: GpuSurface,
        renderer: GpuRenderer,
        last_overlay: HighFreqOverlay,
        last_playhead_color: Color,
        last_scale: f32,
        has_frame: bool,
    },
    Software {
        _context: softbuffer::Context<Arc<Window>>,
        target: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    },
}

struct Surface {
    window: Arc<Window>,
    target: SurfaceTarget,
}

struct Geometry {
    physical: PhysicalSize<u32>,
    scale: f64,
    logical: (u32, u32),
}

impl Surface {
    fn geometry(&self) -> Option<Geometry> {
        let physical = self.window.inner_size();
        let scale = self.window.scale_factor();
        let logical = logical_size((physical.width, physical.height), scale);
        (logical.0 > 0 && logical.1 > 0).then_some(Geometry {
            physical,
            scale,
            logical,
        })
    }
}

/// Counters tracking retained compositor execution and surface presentation strategy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresenterStats {
    pub rasterized_frames: u64,
    pub skipped_frames: u64,
    pub partial_presents: u64,
    pub full_presents: u64,
    pub empty_presents: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PresentPlan {
    Full,
    Partial(Vec<IRect>),
    RepaintCached,
    Empty,
}

impl PresentPlan {
    const fn mode_name(&self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Partial(_) => "partial",
            Self::RepaintCached => "repaint_cached",
            Self::Empty => "empty",
        }
    }
}

/// Persistent retained GFX compositor and damage-aware surface presenter backed by
/// `purloom_gfx::CpuSkiaBackend`.
pub(crate) struct FramePresenter {
    backend: CpuSkiaBackend,
    fill: u32,
    image_size: (u32, u32),
    last_scene_sig: Option<u64>,
    last_overlay_sig: Option<u64>,
    last_overlay: HighFreqOverlay,
    last_theme_epoch: u64,
    last_size: (u32, u32),
    last_scale_bits: u32,
    pending_damage: DeviceDamage,
    surface_needs_full_copy: bool,
    stats: PresenterStats,
}

impl Default for FramePresenter {
    fn default() -> Self {
        Self::new()
    }
}

impl FramePresenter {
    pub(crate) fn new() -> Self {
        Self {
            backend: CpuSkiaBackend::new(),
            fill: 0,
            image_size: (0, 0),
            last_scene_sig: None,
            last_overlay_sig: None,
            last_overlay: HighFreqOverlay::default(),
            last_theme_epoch: 0,
            last_size: (0, 0),
            last_scale_bits: canonical_f32_bits(1.0),
            pending_damage: DeviceDamage::new(),
            surface_needs_full_copy: true,
            stats: PresenterStats::default(),
        }
    }

    pub(crate) fn mark_surface_dirty(&mut self) {
        self.surface_needs_full_copy = true;
    }

    pub(crate) fn image(&self) -> Option<&Image> {
        self.backend.image()
    }

    pub(crate) fn last_overlay(&self) -> &HighFreqOverlay {
        &self.last_overlay
    }

    pub(crate) fn stats(&self) -> PresenterStats {
        self.stats
    }

    pub(crate) fn backend_stats(&self) -> BackendStats {
        self.backend.stats()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn submit_scene(
        &mut self,
        scene: Scene,
        theme_epoch: u64,
    ) -> Result<bool, ShellError> {
        let playhead_color = self.backend.compositor().playhead_color();
        self.submit_scene_with_overlay(
            scene,
            HighFreqOverlay::default(),
            playhead_color,
            theme_epoch,
        )
    }

    pub(crate) fn submit_scene_with_overlay(
        &mut self,
        scene: Scene,
        overlay: HighFreqOverlay,
        playhead_color: Color,
        theme_epoch: u64,
    ) -> Result<bool, ShellError> {
        let size = (scene.width(), scene.height());
        let scale_bits = canonical_f32_bits(scene.scale());
        let fill = xrgb(scene.background());
        let scene_sig = compute_scene_signature(scene.content_hash(), &[]);
        let overlay_sig = hash_high_freq_overlay(&overlay, playhead_color);
        let static_matches = self.backend.image().is_some()
            && self.last_size == size
            && self.last_scale_bits == scale_bits
            && self.last_theme_epoch == theme_epoch
            && self.fill == fill
            && self.last_scene_sig == Some(scene_sig);
        if static_matches && self.last_overlay_sig == Some(overlay_sig) {
            self.stats.skipped_frames = self.stats.skipped_frames.saturating_add(1);
            return Ok(false);
        }
        self.backend.set_playhead_color(playhead_color);
        if static_matches {
            let overlay_scene = OverlayScene::from_high_freq(&overlay, playhead_color);
            let damage = self
                .backend
                .present_overlay(&overlay_scene)
                .map_err(failure)?;
            self.last_overlay_sig = Some(overlay_sig);
            self.last_overlay = overlay;
            self.accumulate_damage(&damage);
            self.stats.rasterized_frames = self.stats.rasterized_frames.saturating_add(1);
            return Ok(true);
        }
        let mut frame = FrameScene::new(scene);
        frame.overlay = overlay;
        let rasterized =
            self.submit_frame_with_sigs(&frame, theme_epoch, scene_sig, overlay_sig)?;
        if rasterized {
            self.last_overlay = frame.overlay;
        }
        Ok(rasterized)
    }

    pub(crate) fn submit_frame(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
    ) -> Result<bool, ShellError> {
        let scene_sig = compute_scene_signature(frame.base.content_hash(), &frame.layers);
        let overlay_sig =
            hash_high_freq_overlay(&frame.overlay, self.backend.compositor().playhead_color());
        self.submit_frame_with_sigs(frame, theme_epoch, scene_sig, overlay_sig)
    }

    fn submit_frame_with_sigs(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
        scene_sig: u64,
        overlay_sig: u64,
    ) -> Result<bool, ShellError> {
        let size = (frame.width(), frame.height());
        let scale = frame.scale();
        let scale_bits = canonical_f32_bits(scale);
        let fill = xrgb(frame.base.background());
        if self.backend.image().is_some()
            && frame.dirty_rects.is_empty()
            && self.last_size == size
            && self.last_scale_bits == scale_bits
            && self.last_theme_epoch == theme_epoch
            && self.fill == fill
            && self.last_scene_sig == Some(scene_sig)
            && self.last_overlay_sig == Some(overlay_sig)
        {
            self.stats.skipped_frames = self.stats.skipped_frames.saturating_add(1);
            return Ok(false);
        }
        let size_or_scale_changed = self.last_size != size || self.last_scale_bits != scale_bits;
        if size_or_scale_changed || self.fill != fill {
            self.surface_needs_full_copy = true;
        }
        if size_or_scale_changed && size.0 > 0 && size.1 > 0 {
            self.backend.resize(size.0, size.1, scale);
        }
        self.backend.set_theme_id(theme_epoch);
        let damage = self.backend.render(frame).map_err(failure)?;
        self.fill = fill;
        self.image_size = self
            .backend
            .image()
            .map_or((0, 0), |image| (image.width(), image.height()));
        self.last_scene_sig = Some(scene_sig);
        self.last_overlay_sig = Some(overlay_sig);
        self.last_theme_epoch = theme_epoch;
        self.last_size = size;
        self.last_scale_bits = scale_bits;
        self.accumulate_damage(&damage);
        self.stats.rasterized_frames = self.stats.rasterized_frames.saturating_add(1);
        Ok(true)
    }

    pub(crate) fn submit_overlay(&mut self, overlay: &OverlayScene) -> Result<bool, ShellError> {
        let overlay_sig = hash_overlay_scene(overlay);
        if self.backend.image().is_some() && self.last_overlay_sig == Some(overlay_sig) {
            self.stats.skipped_frames = self.stats.skipped_frames.saturating_add(1);
            return Ok(false);
        }
        let damage = self.backend.present_overlay(overlay).map_err(failure)?;
        self.last_overlay_sig = Some(overlay_sig);
        self.accumulate_damage(&damage);
        self.stats.rasterized_frames = self.stats.rasterized_frames.saturating_add(1);
        Ok(true)
    }

    fn accumulate_damage(&mut self, damage: &DeviceDamage) {
        if damage.is_full(self.image_size) {
            self.pending_damage.mark_full(self.image_size);
        } else {
            for &rect in damage.rects() {
                self.pending_damage.add(rect);
            }
        }
    }

    /// Writes either the full retained framebuffer (on `buffer_age != 1`, resize, background change,
    /// or full damage) or only the coalesced dirty rectangles (`write_xrgb_dirty`) directly into
    /// `dst`. Returns the chosen presentation plan and softbuffer damage rectangle list.
    fn present_into_buffer(
        &mut self,
        dst: &mut [u32],
        physical: (u32, u32),
        buffer_age: u8,
        force_present_all: bool,
    ) -> (PresentPlan, Vec<softbuffer::Rect>) {
        if physical.0 == 0 || physical.1 == 0 {
            self.pending_damage.clear();
            return (PresentPlan::Empty, Vec::new());
        }
        let Some(image) = self.backend.image() else {
            dst.fill(self.fill);
            self.pending_damage.clear();
            self.surface_needs_full_copy = false;
            self.stats.full_presents = self.stats.full_presents.saturating_add(1);
            return (PresentPlan::Full, Vec::new());
        };
        let img_size = (image.width(), image.height());
        let full_copy = buffer_age != 1
            || self.surface_needs_full_copy
            || self.pending_damage.is_full(img_size)
            || self.pending_damage.is_full(physical);
        if full_copy {
            blit_image_full(image, dst, physical, self.fill);
            self.pending_damage.clear();
            self.surface_needs_full_copy = false;
            self.stats.full_presents = self.stats.full_presents.saturating_add(1);
            return (PresentPlan::Full, Vec::new());
        }
        if !self.pending_damage.is_empty() {
            let sb_rects = blit_image_dirty(image, &self.pending_damage, dst, physical);
            self.pending_damage.clear();
            if sb_rects.is_empty() {
                if force_present_all {
                    self.stats.full_presents = self.stats.full_presents.saturating_add(1);
                    return (PresentPlan::RepaintCached, Vec::new());
                }
                self.stats.empty_presents = self.stats.empty_presents.saturating_add(1);
                return (PresentPlan::Empty, Vec::new());
            }
            let irects = sb_rects
                .iter()
                .map(|rect| {
                    IRect::new(
                        rect.x as i32,
                        rect.y as i32,
                        rect.width.get(),
                        rect.height.get(),
                    )
                })
                .collect();
            self.stats.partial_presents = self.stats.partial_presents.saturating_add(1);
            return (PresentPlan::Partial(irects), sb_rects);
        }
        if force_present_all {
            self.stats.full_presents = self.stats.full_presents.saturating_add(1);
            (PresentPlan::RepaintCached, Vec::new())
        } else {
            self.stats.empty_presents = self.stats.empty_presents.saturating_add(1);
            (PresentPlan::Empty, Vec::new())
        }
    }
}

/// Shared single-thread studio host owned behind `Rc<RefCell<StudioHost>>` across all windows on
/// the winit UI thread (per `fe-shell-blueprint.md` §5 & G5).
pub struct StudioHost {
    content: Content,
    started: Instant,
}

impl StudioHost {
    pub fn new(content: Content) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            content,
            started: Instant::now(),
        }))
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    pub fn content_mut(&mut self) -> &mut Content {
        &mut self.content
    }

    pub fn title(&self) -> String {
        self.content.title()
    }

    pub fn wants_frame(&self) -> bool {
        self.content.wants_frame()
    }

    fn project_generation(&self) -> Option<Generation> {
        match &self.content {
            Content::Workbench(workbench) => Some(workbench.studio().generation()),
            Content::DeviceChain(_) => None,
        }
    }

    fn poll(&mut self) -> Polled {
        self.content.poll(self.started.elapsed().as_secs_f64())
    }

    fn close_requested(&mut self) -> bool {
        self.content.close_requested()
    }

    fn discard_shell_input(&mut self, events: &mut Vec<Event>) {
        if let Content::Workbench(workbench) = &mut self.content {
            workbench.discard_shell_input(events);
        }
    }

    fn dispatch_extended(&mut self, events: &[ExtendedEvent]) {
        let Content::Workbench(workbench) = &mut self.content else {
            return;
        };
        for event in events {
            if let ExtendedEvent::NavButton {
                button,
                pressed: true,
                ..
            } = event
            {
                if workbench.dialog() == crate::Dialog::None && !workbench.command_bar_open() {
                    let action_id = match button {
                        NavButton::Back => "page_back",
                        NavButton::Forward => "page_forward",
                    };
                    let _ = workbench.run_action_id(action_id);
                }
            }
        }
    }

    fn compose(&mut self, ui: &mut Ui, geometry: &Geometry, events: &[Event]) -> Scene {
        let now = self.started.elapsed().as_secs_f64();
        self.content
            .frame(ui, geometry.logical, geometry.scale as f32, now, events)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowRole {
    Primary,
    Secondary,
}

struct WindowShell {
    role: WindowRole,
    surface: Option<Surface>,
    ui: Ui,
    translator: Translator,
    ime: ImeSync,
    presenter: FramePresenter,
    events: Vec<Event>,
    extended_events: Vec<ExtendedEvent>,
    buffer_size: (u32, u32),
    cursor: CursorIcon,
    title: String,
    dirty: bool,
    next_frame: Instant,
    frames_left: u32,
    drawn: u32,
    exit_when_done: bool,
}

impl WindowShell {
    fn new(role: WindowRole, ui: Ui, args: &WindowArgs) -> Self {
        let (frames_left, exit_when_done) = match role {
            WindowRole::Primary => (args.frames.unwrap_or(0), args.exit),
            WindowRole::Secondary => (0, false),
        };
        Self {
            role,
            surface: None,
            ui,
            translator: Translator::new(),
            ime: ImeSync::default(),
            presenter: FramePresenter::new(),
            events: Vec::new(),
            extended_events: Vec::new(),
            buffer_size: (0, 0),
            cursor: CursorIcon::Default,
            title: String::new(),
            dirty: true,
            next_frame: Instant::now(),
            frames_left,
            drawn: 0,
            exit_when_done,
        }
    }

    fn pull_input(&mut self) {
        let queued_events = self.events.len();
        let queued_extended = self.extended_events.len();
        self.translator.flush(&mut self.events);
        self.translator.flush_extended(&mut self.extended_events);
        if self.events.len() > queued_events || self.extended_events.len() > queued_extended {
            self.dirty = true;
        }
    }

    fn wants_frame_with(&self, host_wants: bool) -> bool {
        self.dirty || self.frames_left > 0 || self.ui.needs_frame() || host_wants
    }

    fn wants_frame(&self, host: &StudioHost) -> bool {
        self.wants_frame_with(host.wants_frame())
    }

    fn compose_and_sync_ui(
        &mut self,
        geometry: &Geometry,
        host: &Rc<RefCell<StudioHost>>,
    ) -> (Scene, HighFreqOverlay, Color, u64) {
        let events = std::mem::take(&mut self.events);
        let extended = std::mem::take(&mut self.extended_events);
        let scene = {
            let mut host_mut = host.borrow_mut();
            if !extended.is_empty() {
                host_mut.dispatch_extended(&extended);
            }
            host_mut.compose(&mut self.ui, geometry, &events)
        };
        let calls = self.ime.step(self.ui.ime_request(), geometry.scale);
        if let Some(surface) = &self.surface {
            calls
                .into_iter()
                .for_each(|call| apply_ime(&surface.window, call));
        }
        let overlay = build_telemetry_overlay(self.ui.telemetry_slots(), &host.borrow(), &self.ui);
        let playhead_color = self.ui.theme().palette.accent_playhead;
        let theme_epoch = self.ui.theme_epoch();
        self.dirty = false;
        let icon = self.ui.cursor();
        if icon != self.cursor {
            if let Some(surface) = &self.surface {
                surface.window.set_cursor(cursor_icon(icon));
            }
            self.cursor = icon;
        }
        (scene, overlay, playhead_color, theme_epoch)
    }

    fn render(
        &mut self,
        geometry: &Geometry,
        host: &Rc<RefCell<StudioHost>>,
    ) -> Result<bool, ShellError> {
        let (scene, overlay, playhead_color, theme_epoch) =
            self.compose_and_sync_ui(geometry, host);
        self.presenter
            .submit_scene_with_overlay(scene, overlay, playhead_color, theme_epoch)
    }

    fn redraw(&mut self, host: &Rc<RefCell<StudioHost>>) -> Result<(), ShellError> {
        self.pull_input();
        let Some(geometry) = self.surface.as_ref().and_then(Surface::geometry) else {
            return Ok(());
        };
        let physical = (geometry.physical.width, geometry.physical.height);
        let (Some(width), Some(height)) =
            (NonZeroU32::new(physical.0), NonZeroU32::new(physical.1))
        else {
            return Ok(());
        };
        let is_gpu = self
            .surface
            .as_ref()
            .is_some_and(|s| matches!(s.target, SurfaceTarget::Gpu { .. }));
        if is_gpu {
            let wants = self.wants_frame(&host.borrow());
            let frame_start = Instant::now();
            if wants {
                let compose_start = Instant::now();
                let (scene, overlay, playhead_color, theme_epoch) =
                    self.compose_and_sync_ui(&geometry, host);
                let compose_us = compose_start.elapsed().as_micros() as u64;
                let mut frame = FrameScene::new(scene);
                frame.overlay = overlay.clone();
                if let Some(Surface {
                    target:
                        SurfaceTarget::Gpu {
                            surface: gpu_surface,
                            renderer,
                            last_overlay,
                            last_playhead_color,
                            last_scale,
                            has_frame,
                        },
                    ..
                }) = self.surface.as_mut()
                {
                    let timings = renderer
                        .render_to_surface(gpu_surface, &frame, theme_epoch, playhead_color)
                        .map_err(failure)?;
                    *last_overlay = overlay;
                    *last_playhead_color = playhead_color;
                    *last_scale = geometry.scale as f32;
                    *has_frame = true;
                    self.buffer_size = physical;
                    log_gpu_frame_csv(
                        self.drawn,
                        compose_us,
                        timings,
                        frame_start.elapsed().as_micros() as u64,
                    );
                }
            } else if let Some(Surface {
                target:
                    SurfaceTarget::Gpu {
                        surface: gpu_surface,
                        renderer,
                        last_overlay,
                        last_playhead_color,
                        last_scale,
                        has_frame,
                    },
                ..
            }) = self.surface.as_mut()
            {
                if *has_frame {
                    let ov = OverlayScene::from_high_freq(last_overlay, *last_playhead_color);
                    let _ = renderer
                        .render_overlay_to_surface(gpu_surface, &ov, *last_scale)
                        .map_err(failure)?;
                }
            }
            self.drawn = self.drawn.saturating_add(1);
            self.frames_left = self.frames_left.saturating_sub(1);
            return Ok(());
        }

        let rendered_this_redraw = if self.wants_frame(&host.borrow()) {
            let _ = self.render(&geometry, host)?;
            true
        } else {
            false
        };
        let Some(Surface {
            target: SurfaceTarget::Software { target, .. },
            ..
        }) = self.surface.as_mut()
        else {
            return Ok(());
        };
        if self.buffer_size != physical {
            target.resize(width, height).map_err(failure)?;
            self.buffer_size = physical;
            self.presenter.mark_surface_dirty();
        }
        let mut buffer = target.buffer_mut().map_err(failure)?;
        let age = buffer.age();
        let (plan, sb_damage) =
            self.presenter
                .present_into_buffer(&mut buffer, physical, age, !rendered_this_redraw);
        match plan {
            PresentPlan::Full | PresentPlan::RepaintCached => {
                buffer.present().map_err(failure)?;
            }
            PresentPlan::Partial(_) => {
                buffer.present_with_damage(&sb_damage).map_err(failure)?;
            }
            PresentPlan::Empty => {
                buffer.present_with_damage(&[]).map_err(failure)?;
            }
        }
        self.drawn = self.drawn.saturating_add(1);
        self.frames_left = self.frames_left.saturating_sub(1);
        Ok(())
    }
}

fn log_gpu_frame_csv(frame_idx: u32, compose_us: u64, t: GpuFrameTimings, wall_us: u64) {
    let Ok(path) = std::env::var("PURLOOM_FRAME_CSV") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    use std::io::Write;
    let exists = std::path::Path::new(&path).exists();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        if !exists {
            let _ = writeln!(
                file,
                "frame,backend,compose_us,encode_us,submit_us,gpu_total_us,wall_us,draw_calls,sdf_instances,atlas_instances,path_vertices,blur_passes,atlas_uploads,static_hit"
            );
        }
        let _ = writeln!(
            file,
            "{frame_idx},wgpu,{compose_us},{},{},{},{wall_us},{},{},{},{},{},{},{}",
            t.encode_us,
            t.submit_us,
            t.total_us,
            t.draw_calls,
            t.sdf_instances,
            t.atlas_instances,
            t.path_vertices,
            t.blur_passes,
            t.atlas_uploads,
            u8::from(t.static_cache_hit),
        );
    }
}

/// Multi-window-ready winit `ApplicationHandler` holding one shared `Rc<RefCell<StudioHost>>` and
/// a `WindowId`-keyed map of independent `WindowShell` instances.
struct ShellApp {
    host: Rc<RefCell<StudioHost>>,
    gpu_ctx: Option<Arc<GpuContext>>,
    windows: HashMap<WindowId, WindowShell>,
    primary_window: Option<WindowId>,
    pending_primary: Option<WindowShell>,
    primary_drawn: u32,
    error: Option<ShellError>,
}

impl ShellApp {
    fn new(content: Content, ui: Ui, args: &WindowArgs) -> Self {
        let host = StudioHost::new(content);
        let primary = WindowShell::new(WindowRole::Primary, ui, args);
        Self {
            host,
            gpu_ctx: None,
            windows: HashMap::new(),
            primary_window: None,
            pending_primary: Some(primary),
            primary_drawn: 0,
            error: None,
        }
    }

    fn create_surface(
        &mut self,
        event_loop: &ActiveEventLoop,
        title: String,
    ) -> Result<(WindowId, Surface), ShellError> {
        let attributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT));
        let window = event_loop.create_window(attributes).map_err(failure)?;
        let window_id = window.id();
        let window = Arc::new(window);
        let force_cpu = std::env::var("PURLOOM_CPU_RENDER")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if !force_cpu {
            if self.gpu_ctx.is_none() {
                if let Ok(ctx) = GpuContext::new(WgpuPowerPreference::HighPerformance)
                    .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
                {
                    self.gpu_ctx = Some(Arc::new(ctx));
                }
            }
            if let Some(ctx) = self.gpu_ctx.clone() {
                let sz = window.inner_size();
                let present_mode = if std::env::var("PURLOOM_PRESENT_IMMEDIATE")
                    .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                {
                    WgpuPresentMode::Immediate
                } else {
                    WgpuPresentMode::Mailbox
                };
                if let Ok(gpu_surface) =
                    ctx.create_surface(window.clone(), sz.width, sz.height, present_mode)
                {
                    let renderer = GpuRenderer::new(ctx);
                    return Ok((
                        window_id,
                        Surface {
                            window,
                            target: SurfaceTarget::Gpu {
                                surface: gpu_surface,
                                renderer,
                                last_overlay: HighFreqOverlay::default(),
                                last_playhead_color: HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR,
                                last_scale: 1.0,
                                has_frame: false,
                            },
                        },
                    ));
                }
            }
        }
        let context = softbuffer::Context::new(window.clone()).map_err(failure)?;
        let target = softbuffer::Surface::new(&context, window.clone()).map_err(failure)?;
        Ok((
            window_id,
            Surface {
                window,
                target: SurfaceTarget::Software {
                    _context: context,
                    target,
                },
            },
        ))
    }

    #[allow(dead_code)]
    fn open_secondary_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        ui: Ui,
    ) -> Result<WindowId, ShellError> {
        let title = self.host.borrow().title();
        let (window_id, surface) = self.create_surface(event_loop, title.clone())?;
        let args = WindowArgs {
            folder: None,
            device_chain: false,
            frames: None,
            exit: false,
        };
        let mut window = WindowShell::new(WindowRole::Secondary, ui, &args);
        window.title = title;
        window.translator.set_scale(surface.window.scale_factor());
        surface.window.request_redraw();
        window.surface = Some(surface);
        self.windows.insert(window_id, window);
        Ok(window_id)
    }

    fn pull_all_input(&mut self) {
        for window in self.windows.values_mut() {
            window.pull_input();
        }
    }

    fn discard_replaced_input_all(&mut self, previous: Option<Generation>) {
        if self.host.borrow().project_generation() == previous {
            return;
        }
        self.pull_all_input();
        let mut host = self.host.borrow_mut();
        for window in self.windows.values_mut() {
            host.discard_shell_input(&mut window.events);
            InputQueue::Shell.discard_extended_after_replacement(&mut window.extended_events);
            window.dirty = true;
        }
    }

    fn poll_content(&mut self) -> Polled {
        self.pull_all_input();
        let generation = self.host.borrow().project_generation();
        let polled = self.host.borrow_mut().poll();
        self.discard_replaced_input_all(generation);
        polled
    }

    fn close_window(&mut self, window_id: WindowId) -> bool {
        let Some(role) = self.windows.get(&window_id).map(|window| window.role) else {
            return false;
        };
        match role {
            WindowRole::Secondary => {
                if let Some(mut removed) = self.windows.remove(&window_id) {
                    if let (Some(surface), Some(call)) = (&removed.surface, removed.ime.reset()) {
                        apply_ime(&surface.window, call);
                    }
                }
                false
            }
            WindowRole::Primary => {
                let generation = self.host.borrow().project_generation();
                let exit = self.host.borrow_mut().close_requested();
                self.discard_replaced_input_all(generation);
                if let Some(window) = self.windows.get_mut(&window_id) {
                    window.dirty = true;
                }
                exit
            }
        }
    }
}

impl ApplicationHandler<UserEvent> for ShellApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.primary_window.is_some() {
            return;
        }
        let Some(mut primary) = self.pending_primary.take() else {
            return;
        };
        let title = self.host.borrow().title();
        primary.title.clone_from(&title);
        match self.create_surface(event_loop, title) {
            Ok((window_id, surface)) => {
                primary.translator.set_scale(surface.window.scale_factor());
                surface.window.request_redraw();
                primary.surface = Some(surface);
                self.primary_window = Some(window_id);
                self.windows.insert(window_id, primary);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake => {
                for window in self.windows.values_mut() {
                    window.dirty = true;
                    if let Some(surface) = &window.surface {
                        surface.window.request_redraw();
                    }
                }
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        match &event {
            WindowEvent::CloseRequested => {
                if self.close_window(window_id) {
                    event_loop.exit();
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(window) = self.windows.get_mut(&window_id) else {
                    return;
                };
                match window.redraw(&self.host) {
                    Ok(()) => {
                        if window.role == WindowRole::Primary {
                            self.primary_drawn = window.drawn;
                            if window.exit_when_done && window.frames_left == 0 {
                                event_loop.exit();
                            }
                        }
                    }
                    Err(error) => {
                        self.error = Some(error);
                        event_loop.exit();
                    }
                }
            }
            WindowEvent::Resized(_) => {
                if let Some(window) = self.windows.get_mut(&window_id) {
                    window.dirty = true;
                    window.presenter.mark_surface_dirty();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(window) = self.windows.get_mut(&window_id) {
                    window.translator.set_scale(*scale_factor);
                    window.dirty = true;
                    window.presenter.mark_surface_dirty();
                }
            }
            WindowEvent::Focused(false) => {
                if let Some(window) = self.windows.get_mut(&window_id) {
                    if let (Some(surface), Some(call)) = (&window.surface, window.ime.reset()) {
                        apply_ime(&surface.window, call);
                    }
                    window.translator.window_event(&event);
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if let Some(window) = self.windows.get_mut(&window_id) {
                    window.translator.key(&KeyInput::from(event), *is_synthetic);
                }
            }
            other => {
                if let Some(window) = self.windows.get_mut(&window_id) {
                    window.translator.window_event(other);
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let polled = self.poll_content();
        if polled.exit {
            event_loop.exit();
            return;
        }
        let (title, started, host_wants) = {
            let host = self.host.borrow();
            (host.title(), host.started, host.wants_frame())
        };
        let polling = poll_instant(started, polled.wake_at);
        let now = Instant::now();
        let mut earliest_wake = polling;
        for window in self.windows.values_mut() {
            if title != window.title {
                if let Some(surface) = &window.surface {
                    surface.window.set_title(&title);
                }
                window.title.clone_from(&title);
                window.dirty = true;
            }
            let usable = window
                .surface
                .as_ref()
                .is_some_and(|surface| surface.geometry().is_some());
            let wanted = window.wants_frame_with(host_wants);
            let pacing = pace(now, window.next_frame, wanted, usable, polling);
            window.next_frame = pacing.next_frame;
            if let Some(surface) = window.surface.as_ref().filter(|_| pacing.redraw) {
                surface.window.request_redraw();
            }
            if let Some(wake) = pacing.wake_at {
                earliest_wake = Some(earliest_wake.map_or(wake, |current| current.min(wake)));
            }
        }
        event_loop
            .set_control_flow(earliest_wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

/// Summary of one headless frame compose/render/present pass executed by `HeadlessShellHost`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessPresentReport {
    pub rendered: bool,
    pub rasterized: bool,
    pub present_mode: &'static str,
    pub damage_rects: Vec<IRect>,
    pub presenter_stats: PresenterStats,
    pub backend_stats: BackendStats,
}

/// Headless driver wrapping the exact same `Rc<RefCell<StudioHost>>`, `WindowId`-keyed
/// `WindowShell` table, `CpuSkiaBackend`, and damage-aware surface presenter as `run_window`.
pub struct HeadlessShellHost {
    app: ShellApp,
}

impl HeadlessShellHost {
    pub(crate) fn new(content: Content, ui: Ui, args: &WindowArgs) -> Self {
        let mut app = ShellApp::new(content, ui, args);
        let primary_id = WindowId::from(1_u64);
        if let Some(mut primary) = app.pending_primary.take() {
            primary.title = app.host.borrow().title();
            app.primary_window = Some(primary_id);
            app.windows.insert(primary_id, primary);
        }
        Self { app }
    }

    pub fn host(&self) -> &Rc<RefCell<StudioHost>> {
        &self.app.host
    }

    pub fn host_strong_count(&self) -> usize {
        Rc::strong_count(&self.app.host)
    }

    pub fn primary_window_id(&self) -> WindowId {
        self.app
            .primary_window
            .expect("headless host always registers a primary window")
    }

    pub fn open_secondary_window(&mut self, id: WindowId, ui: Ui) -> bool {
        if self.app.windows.contains_key(&id) {
            return false;
        }
        let args = WindowArgs {
            folder: None,
            device_chain: false,
            frames: None,
            exit: false,
        };
        let mut window = WindowShell::new(WindowRole::Secondary, ui, &args);
        window.title = self.app.host.borrow().title();
        self.app.windows.insert(id, window);
        true
    }

    pub fn window_count(&self) -> usize {
        self.app.windows.len()
    }

    pub fn has_window(&self, id: WindowId) -> bool {
        self.app.windows.contains_key(&id)
    }

    pub fn close_window(&mut self, id: WindowId) -> bool {
        self.app.close_window(id)
    }

    pub fn set_window_scale(&mut self, id: WindowId, scale: f64) {
        if let Some(window) = self.app.windows.get_mut(&id) {
            window.translator.set_scale(scale);
            window.dirty = true;
            window.presenter.mark_surface_dirty();
        }
    }

    pub fn mark_window_resized(&mut self, id: WindowId) {
        if let Some(window) = self.app.windows.get_mut(&id) {
            window.dirty = true;
            window.presenter.mark_surface_dirty();
        }
    }

    pub fn mark_window_dirty(&mut self, id: WindowId) {
        if let Some(window) = self.app.windows.get_mut(&id) {
            window.dirty = true;
        }
    }

    pub fn push_window_event(&mut self, id: WindowId, event: &WindowEvent) {
        if let Some(window) = self.app.windows.get_mut(&id) {
            match event {
                WindowEvent::Resized(_) => {
                    window.dirty = true;
                    window.presenter.mark_surface_dirty();
                }
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                    window.translator.set_scale(*scale_factor);
                    window.dirty = true;
                    window.presenter.mark_surface_dirty();
                }
                WindowEvent::Focused(false) => {
                    let _ = window.ime.reset();
                    window.translator.window_event(event);
                }
                other => window.translator.window_event(other),
            }
        }
    }

    pub fn push_key_input(&mut self, id: WindowId, input: &KeyInput, is_synthetic: bool) {
        if let Some(window) = self.app.windows.get_mut(&id) {
            window.translator.key(input, is_synthetic);
        }
    }

    pub fn take_window_extended_events(&mut self, id: WindowId) -> Vec<ExtendedEvent> {
        let Some(window) = self.app.windows.get_mut(&id) else {
            return Vec::new();
        };
        window.pull_input();
        std::mem::take(&mut window.extended_events)
    }

    pub fn window_wants_frame(&mut self, id: WindowId) -> bool {
        let Some(window) = self.app.windows.get_mut(&id) else {
            return false;
        };
        window.pull_input();
        window.wants_frame(&self.app.host.borrow())
    }

    pub fn poll_host(&mut self) -> Polled {
        self.app.poll_content()
    }

    /// Runs one full redraw pass (`pull_input` -> `wants_frame` -> `render` -> `present_into_buffer`)
    /// into a caller-supplied pixel buffer with simulated softbuffer `buffer_age`.
    pub fn redraw_window(
        &mut self,
        id: WindowId,
        physical: (u32, u32),
        scale: f64,
        dst: &mut [u32],
        buffer_age: u8,
    ) -> Result<HeadlessPresentReport, ShellError> {
        let window = self
            .app
            .windows
            .get_mut(&id)
            .ok_or_else(|| failure("unknown window id"))?;
        window.pull_input();
        let logical = logical_size(physical, scale);
        let geometry = Geometry {
            physical: PhysicalSize::new(physical.0, physical.1),
            scale,
            logical,
        };
        let (rendered, rasterized) = if window.wants_frame(&self.app.host.borrow()) {
            let rasterized = window.render(&geometry, &self.app.host)?;
            (true, rasterized)
        } else {
            (false, false)
        };
        if window.buffer_size != physical {
            window.buffer_size = physical;
            window.presenter.mark_surface_dirty();
        }
        let (plan, _) = window
            .presenter
            .present_into_buffer(dst, physical, buffer_age, !rendered);
        window.drawn = window.drawn.saturating_add(1);
        window.frames_left = window.frames_left.saturating_sub(1);
        if window.role == WindowRole::Primary {
            self.app.primary_drawn = window.drawn;
        }
        let present_mode = plan.mode_name();
        let damage_rects = match plan {
            PresentPlan::Partial(rects) => rects,
            _ => Vec::new(),
        };
        Ok(HeadlessPresentReport {
            rendered,
            rasterized,
            present_mode,
            damage_rects,
            presenter_stats: window.presenter.stats(),
            backend_stats: window.presenter.backend_stats(),
        })
    }

    /// Submits a layered `FrameScene` directly through `WindowShell`'s `FramePresenter` and blits
    /// into `dst` according to `buffer_age`.
    pub fn present_frame_scene(
        &mut self,
        id: WindowId,
        frame: &FrameScene,
        dst: &mut [u32],
        physical: (u32, u32),
        buffer_age: u8,
    ) -> Result<HeadlessPresentReport, ShellError> {
        let window = self
            .app
            .windows
            .get_mut(&id)
            .ok_or_else(|| failure("unknown window id"))?;
        let theme_epoch = window.ui.theme_epoch();
        let rasterized = window.presenter.submit_frame(frame, theme_epoch)?;
        if window.buffer_size != physical {
            window.buffer_size = physical;
            window.presenter.mark_surface_dirty();
        }
        let (plan, _) = window
            .presenter
            .present_into_buffer(dst, physical, buffer_age, false);
        let present_mode = plan.mode_name();
        let damage_rects = match plan {
            PresentPlan::Partial(rects) => rects,
            _ => Vec::new(),
        };
        Ok(HeadlessPresentReport {
            rendered: true,
            rasterized,
            present_mode,
            damage_rects,
            presenter_stats: window.presenter.stats(),
            backend_stats: window.presenter.backend_stats(),
        })
    }

    /// Submits a high-frequency `OverlayScene` (playhead/meters) through `WindowShell`'s
    /// `FramePresenter` without rebuilding static layers, then blits dirty rects into `dst`.
    pub fn present_overlay(
        &mut self,
        id: WindowId,
        overlay: &OverlayScene,
        dst: &mut [u32],
        physical: (u32, u32),
        buffer_age: u8,
    ) -> Result<HeadlessPresentReport, ShellError> {
        let window = self
            .app
            .windows
            .get_mut(&id)
            .ok_or_else(|| failure("unknown window id"))?;
        let rasterized = window.presenter.submit_overlay(overlay)?;
        if window.buffer_size != physical {
            window.buffer_size = physical;
            window.presenter.mark_surface_dirty();
        }
        let (plan, _) = window
            .presenter
            .present_into_buffer(dst, physical, buffer_age, false);
        let present_mode = plan.mode_name();
        let damage_rects = match plan {
            PresentPlan::Partial(rects) => rects,
            _ => Vec::new(),
        };
        Ok(HeadlessPresentReport {
            rendered: true,
            rasterized,
            present_mode,
            damage_rects,
            presenter_stats: window.presenter.stats(),
            backend_stats: window.presenter.backend_stats(),
        })
    }

    pub fn window_image(&self, id: WindowId) -> Option<&Image> {
        self.app.windows.get(&id)?.presenter.image()
    }

    pub fn window_last_overlay(&self, id: WindowId) -> Option<&HighFreqOverlay> {
        Some(self.app.windows.get(&id)?.presenter.last_overlay())
    }

    pub fn window_telemetry_slot_count(&self, id: WindowId) -> usize {
        self.app
            .windows
            .get(&id)
            .map_or(0, |window| window.ui.telemetry_slots().len())
    }

    pub fn window_presenter_stats(&self, id: WindowId) -> Option<PresenterStats> {
        Some(self.app.windows.get(&id)?.presenter.stats())
    }

    pub fn window_backend_stats(&self, id: WindowId) -> Option<BackendStats> {
        Some(self.app.windows.get(&id)?.presenter.backend_stats())
    }

    pub fn window_ime_allowed(&self, id: WindowId) -> bool {
        self.app
            .windows
            .get(&id)
            .is_some_and(|window| window.ime.is_allowed())
    }

    pub fn window_drawn(&self, id: WindowId) -> u32 {
        self.app.windows.get(&id).map_or(0, |window| window.drawn)
    }
}

fn create_event_loop() -> Result<EventLoop<UserEvent>, ShellError> {
    let build = || EventLoop::<UserEvent>::with_user_event().build();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(build))
        .map_err(|_| failure("the window system could not be started"))?
        .map_err(failure)
}

fn wake_of(event_loop: &EventLoop<UserEvent>) -> Arc<dyn Fn() + Send + Sync> {
    let proxy = Mutex::new(event_loop.create_proxy());
    Arc::new(move || {
        if let Ok(proxy) = proxy.lock() {
            let _ = proxy.send_event(UserEvent::Wake);
        }
    })
}

pub(crate) fn run_window(
    args: &WindowArgs,
    registry: ActionRegistry,
    shortcuts_file: Option<PathBuf>,
    preferences_file: Option<PathBuf>,
    preferences: Preferences,
    notices: Vec<String>,
) -> Result<u32, ShellError> {
    let looped = create_event_loop();
    let services = || match &looped {
        Ok(event_loop) => Services::real(wake_of(event_loop)),
        Err(_) => Services::headless(),
    };
    let mut content = open_content_with(args, services).map_err(failure)?;
    if let Content::Workbench(workbench) = &mut content {
        workbench.set_shortcuts_file(shortcuts_file);
        workbench.apply_registry(registry);
        workbench.set_preferences(preferences_file, preferences, notices);
    }
    let event_loop = looped?;
    let mut app = ShellApp::new(content, Ui::new(TextSystem::with_system_fonts()), args);
    event_loop.run_app(&mut app).map_err(failure)?;
    app.error.map_or(Ok(app.primary_drawn), Err)
}

#[cfg(test)]
struct Shell {
    ui: Ui,
    content: Content,
    translator: Translator,
    ime: ImeSync,
    presenter: FramePresenter,
    events: Vec<Event>,
    extended_events: Vec<ExtendedEvent>,
    dirty: bool,
    started: Instant,
    frames_left: u32,
}

#[cfg(test)]
impl Shell {
    fn new(content: Content, ui: Ui, args: &WindowArgs) -> Self {
        Self {
            ui,
            content,
            translator: Translator::new(),
            ime: ImeSync::default(),
            presenter: FramePresenter::new(),
            events: Vec::new(),
            extended_events: Vec::new(),
            dirty: true,
            started: Instant::now(),
            frames_left: args.frames.unwrap_or(0),
        }
    }

    fn pull_input(&mut self) {
        let queued = self.events.len();
        let queued_ext = self.extended_events.len();
        self.translator.flush(&mut self.events);
        self.translator.flush_extended(&mut self.extended_events);
        if self.events.len() > queued || self.extended_events.len() > queued_ext {
            self.dirty = true;
        }
    }

    fn poll_content(&mut self) -> Polled {
        self.pull_input();
        let generation = self.project_generation();
        let polled = self.content.poll(self.started.elapsed().as_secs_f64());
        self.discard_replaced_input(generation);
        polled
    }

    fn close_content(&mut self) -> bool {
        let generation = self.project_generation();
        let exit = self.content.close_requested();
        self.discard_replaced_input(generation);
        exit
    }

    fn project_generation(&self) -> Option<Generation> {
        match &self.content {
            Content::Workbench(workbench) => Some(workbench.studio().generation()),
            Content::DeviceChain(_) => None,
        }
    }

    fn discard_replaced_input(&mut self, previous: Option<Generation>) {
        if self.project_generation() == previous {
            return;
        }
        self.pull_input();
        if let Content::Workbench(workbench) = &mut self.content {
            workbench.discard_shell_input(&mut self.events);
        }
        InputQueue::Shell.discard_extended_after_replacement(&mut self.extended_events);
        self.dirty = true;
    }

    #[allow(dead_code)]
    fn wants_frame(&self) -> bool {
        self.dirty || self.frames_left > 0 || self.ui.needs_frame() || self.content.wants_frame()
    }

    fn compose(&mut self, geometry: &Geometry) -> Scene {
        let events = std::mem::take(&mut self.events);
        self.extended_events.clear();
        let now = self.started.elapsed().as_secs_f64();
        self.content.frame(
            &mut self.ui,
            geometry.logical,
            geometry.scale as f32,
            now,
            &events,
        )
    }

    fn render(&mut self, geometry: &Geometry) -> Result<(), ShellError> {
        let scene = self.compose(geometry);
        let _ = self.ime.step(self.ui.ime_request(), geometry.scale);
        let _ = self.presenter.submit_scene(scene, self.ui.theme_epoch())?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/shell_input_buffer/mod.rs"]
mod tests;
