#![allow(dead_code)]

use crate::timeline::{fit_scale, Viewport, MAX_SCALE, MIN_SCALE};
use crate::{Modifiers, SCROLL_LINE_PIXELS};

/// Exponential inertial coasting time constant (Blueprint §3.7).
pub const INERTIA_TAU_SECONDS: f64 = 0.325;
/// Velocity threshold below which inertial coasting snaps cleanly to rest.
pub const INERTIA_STOP_SPEED_PX: f64 = 5.0;
/// Log-zoom velocity threshold below which inertial zoom snaps to rest.
pub const INERTIA_STOP_ZOOM_VEL: f64 = 0.01;
/// Smooth per-notch cursor-anchored wheel zoom factor (Blueprint §1.6: ×1.12).
pub const WHEEL_ZOOM_FACTOR: f64 = 1.12;
/// Keyboard `+` / `-` zoom factor at playhead.
pub const PLAYHEAD_ZOOM_STEP: f64 = 1.25;
/// Track height zoom factor per `Alt+wheel` notch.
pub const TRACK_HEIGHT_ZOOM_STEP: f32 = 1.12;
/// Maximum integration timestep (clamped to 1/30 s per M2 §4.4).
pub const MAX_STEP_DT: f64 = 1.0 / 30.0;
const ZOOM_LOG_LIMIT: f64 = 20.0;

/// Distinguishes discrete mouse-wheel notches from precision trackpad pixel deltas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WheelSource {
    #[default]
    Line,
    Pixel,
}

/// Accessibility-aligned motion policy (`X5`, M2 §4.4.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MotionPolicy {
    #[default]
    Spring,
    ReducedCrossfade,
    Instant,
}

/// Semantic navigation intent classified from a wheel event + modifiers (Blueprint §3.7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelNavIntent {
    None,
    ScrollRows { dy_px: f64 },
    PanHorizontal { dx_px: f64 },
    ZoomAtCursor { log_factor: f64 },
    TrackHeightZoom { factor: f32, all_tracks: bool },
}

/// Per-frame integrated inertial displacement emitted by `NavMotion::step`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavStep {
    pub dx_px: f64,
    pub dy_px: f64,
    pub zoom_factor: f64,
    pub zoom_anchor_px: f32,
}

impl NavStep {
    pub fn is_zero(&self) -> bool {
        self.dx_px == 0.0 && self.dy_px == 0.0 && (self.zoom_factor - 1.0).abs() <= 1.0e-9
    }
}

/// Inertial navigation state for pixel-precise trackpad panning and cursor-anchored zoom.
///
/// Decays exponentially with `tau = 0.325 s`, snapping to rest below `5.0 px/s`.
/// Discrete `WheelSource::Line` ticks never inject coasting velocity; `MotionPolicy::Instant`
/// disables inertia completely.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavMotion {
    pub vel_x: f64,
    pub vel_y: f64,
    pub zoom_vel: f64,
    pub zoom_anchor_px: f32,
    pub policy: MotionPolicy,
    pub follow_playhead: bool,
    pub follow_paused_by_user: bool,
}

impl NavMotion {
    pub fn new(policy: MotionPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub fn is_active(&self) -> bool {
        if self.policy == MotionPolicy::Instant {
            return false;
        }
        self.vel_x.abs() >= INERTIA_STOP_SPEED_PX
            || self.vel_y.abs() >= INERTIA_STOP_SPEED_PX
            || self.zoom_vel.abs() >= INERTIA_STOP_ZOOM_VEL
    }

    pub fn stop(&mut self) {
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        self.zoom_vel = 0.0;
    }

    /// Resumes follow-playhead on transport start (Blueprint §3.7).
    pub fn on_transport_start(&mut self) {
        self.follow_paused_by_user = false;
    }

    pub fn should_follow_playhead(&self) -> bool {
        self.follow_playhead && !self.follow_paused_by_user
    }

    /// Injects pan/scroll impulse. Only pixel-precise sources feed inertial coasting velocity.
    pub fn impulse_pan(&mut self, dx_px: f64, dy_px: f64, dt_secs: f64, source: WheelSource) {
        let dx = clean_f64(dx_px);
        let dy = clean_f64(dy_px);
        if dx != 0.0 {
            self.follow_paused_by_user = true;
        }
        if source != WheelSource::Pixel || self.policy == MotionPolicy::Instant {
            return;
        }
        let dt = sanitize_dt(dt_secs).max(1.0 / 120.0);
        if dx != 0.0 {
            self.vel_x = (dx / dt).clamp(-20_000.0, 20_000.0);
        }
        if dy != 0.0 {
            self.vel_y = (dy / dt).clamp(-20_000.0, 20_000.0);
        }
    }

    /// Injects zoom impulse anchored at `anchor_px`.
    pub fn impulse_zoom(
        &mut self,
        log_delta: f64,
        anchor_px: f32,
        dt_secs: f64,
        source: WheelSource,
    ) {
        let delta = clean_f64(log_delta).clamp(-ZOOM_LOG_LIMIT, ZOOM_LOG_LIMIT);
        if delta != 0.0 {
            self.follow_paused_by_user = true;
        }
        if anchor_px.is_finite() {
            self.zoom_anchor_px = anchor_px;
        }
        if source != WheelSource::Pixel || self.policy == MotionPolicy::Instant {
            return;
        }
        let dt = sanitize_dt(dt_secs).max(1.0 / 120.0);
        if delta != 0.0 {
            self.zoom_vel = (delta / dt).clamp(-30.0, 30.0);
        }
    }

    /// Advances inertial velocities analytically over `dt_secs` using exact exponential decay:
    /// `x(dt) = v0 * tau * (1 - exp(-dt / tau))`, `v(dt) = v0 * exp(-dt / tau)`.
    pub fn step(&mut self, dt_secs: f64) -> NavStep {
        if self.policy == MotionPolicy::Instant {
            self.stop();
            return NavStep {
                dx_px: 0.0,
                dy_px: 0.0,
                zoom_factor: 1.0,
                zoom_anchor_px: self.zoom_anchor_px,
            };
        }
        let dt = sanitize_dt(dt_secs);
        if dt <= 0.0 || !self.is_active() {
            if !self.is_active() {
                self.stop();
            }
            return NavStep {
                dx_px: 0.0,
                dy_px: 0.0,
                zoom_factor: 1.0,
                zoom_anchor_px: self.zoom_anchor_px,
            };
        }

        let decay = (-dt / INERTIA_TAU_SECONDS).exp();
        let integral = INERTIA_TAU_SECONDS * (1.0 - decay);

        let dx_px = if self.vel_x.abs() >= INERTIA_STOP_SPEED_PX {
            let d = self.vel_x * integral;
            self.vel_x *= decay;
            if self.vel_x.abs() < INERTIA_STOP_SPEED_PX {
                self.vel_x = 0.0;
            }
            d
        } else {
            self.vel_x = 0.0;
            0.0
        };

        let dy_px = if self.vel_y.abs() >= INERTIA_STOP_SPEED_PX {
            let d = self.vel_y * integral;
            self.vel_y *= decay;
            if self.vel_y.abs() < INERTIA_STOP_SPEED_PX {
                self.vel_y = 0.0;
            }
            d
        } else {
            self.vel_y = 0.0;
            0.0
        };

        let zoom_factor = if self.zoom_vel.abs() >= INERTIA_STOP_ZOOM_VEL {
            let log_step = (self.zoom_vel * integral).clamp(-ZOOM_LOG_LIMIT, ZOOM_LOG_LIMIT);
            self.zoom_vel *= decay;
            if self.zoom_vel.abs() < INERTIA_STOP_ZOOM_VEL {
                self.zoom_vel = 0.0;
            }
            log_step.exp()
        } else {
            self.zoom_vel = 0.0;
            1.0
        };

        NavStep {
            dx_px,
            dy_px,
            zoom_factor,
            zoom_anchor_px: self.zoom_anchor_px,
        }
    }
}

/// Classifies a wheel gesture into commercial DAW navigation actions (Blueprint §3.7):
/// - `Ctrl/Cmd+wheel` (or legacy `Ctrl+Alt+wheel`) → cursor-anchored timeline zoom
/// - `Alt+wheel` (`+Shift` for all bands) → vertical track-height zoom
/// - `Shift+wheel` or horizontal `dx` → timeline pan
/// - plain wheel → vertical track-row scroll
pub fn classify_wheel_nav(
    dx: f32,
    dy: f32,
    mods: Modifiers,
    mac: bool,
    source: WheelSource,
) -> WheelNavIntent {
    let unit = match source {
        WheelSource::Line => f64::from(SCROLL_LINE_PIXELS),
        WheelSource::Pixel => 1.0,
    };
    let dx = clean_f64(f64::from(dx));
    let dy = clean_f64(f64::from(dy));

    let primary_zoom = mods.primary_for(mac) || (mods.control && mods.alt);
    if primary_zoom && dy != 0.0 {
        let log_factor = (dy * WHEEL_ZOOM_FACTOR.ln()).clamp(-ZOOM_LOG_LIMIT, ZOOM_LOG_LIMIT);
        return WheelNavIntent::ZoomAtCursor { log_factor };
    }

    if mods.alt && !mods.control && !mods.meta && dy != 0.0 {
        let notches = if source == WheelSource::Line {
            dy
        } else {
            dy / f64::from(SCROLL_LINE_PIXELS)
        };
        let factor = f64::from(TRACK_HEIGHT_ZOOM_STEP).powf(notches.clamp(-12.0, 12.0)) as f32;
        return WheelNavIntent::TrackHeightZoom {
            factor,
            all_tracks: mods.shift,
        };
    }

    let pan_px = -dx * unit + if mods.shift { -dy * unit } else { 0.0 };
    if pan_px != 0.0 {
        return WheelNavIntent::PanHorizontal { dx_px: pan_px };
    }

    if dy != 0.0 {
        return WheelNavIntent::ScrollRows { dy_px: -dy * unit };
    }

    WheelNavIntent::None
}

/// Cursor-anchored zoom keeping the musical tick under `anchor_px` fixed.
pub fn cursor_anchored_zoom(
    viewport: Viewport,
    anchor_px: f64,
    factor: f64,
    content_ticks: f64,
    width_px: f64,
) -> Viewport {
    viewport.zoom_at(anchor_px, factor, content_ticks, width_px)
}

/// Zooms the viewport cleanly to frame `[start_tick, end_tick]` with `margin_frac` padding on each side (`Z`).
pub fn zoom_to_selection(
    start_tick: i64,
    end_tick: i64,
    content_ticks: f64,
    width_px: f64,
    margin_frac: f64,
) -> Viewport {
    let width = clean_f64(width_px).max(1.0);
    let lo = start_tick.min(end_tick) as f64;
    let hi = start_tick.max(end_tick) as f64;
    let span = (hi - lo).max(1.0);
    let margin = clean_f64(margin_frac).clamp(0.0, 0.4);
    let usable_px = width * (1.0 - 2.0 * margin);
    let scale = (usable_px / span).clamp(MIN_SCALE, MAX_SCALE);
    let left = (lo - (width * margin) / scale).max(0.0);
    Viewport { left, scale }.clamped(content_ticks, width)
}

/// Fits the entire project content `[0, content_ticks]` cleanly inside `width_px` (`Shift+Z`).
pub fn fit_project(content_ticks: f64, width_px: f64) -> Viewport {
    let width = clean_f64(width_px).max(1.0);
    let scale = fit_scale(content_ticks, width);
    Viewport { left: 0.0, scale }.clamped(content_ticks, width)
}

/// Zooms around `playhead_tick` (`+` / `-` keys).
pub fn zoom_at_playhead(
    viewport: Viewport,
    playhead_tick: i64,
    factor: f64,
    content_ticks: f64,
    width_px: f64,
) -> Viewport {
    let anchor = f64::from(viewport.tick_to_px(playhead_tick as f64));
    viewport.zoom_at(anchor, factor, content_ticks, width_px)
}

fn sanitize_dt(dt_secs: f64) -> f64 {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        0.0
    } else {
        dt_secs.min(MAX_STEP_DT)
    }
}

fn clean_f64(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}
