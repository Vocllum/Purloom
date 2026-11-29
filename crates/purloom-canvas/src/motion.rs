use std::f64::consts::TAU;

use crate::viewport::{
    sanitize_coord, BoundsClampPolicy, CanvasPoint, CanvasSize, CanvasViewport, HiDpiScale,
    COORDINATE_LIMIT,
};

/// Upper clamp for a single interactive frame step (`1 / 30` s per R2 `X5` §4.4,
/// matching `purloom_gfx::MAX_SPRING_DT`).
pub const MAX_MOTION_DT: f64 = 1.0 / 30.0;

const MIN_RESPONSE_SECONDS: f64 = 1.0e-4;
const CRITICAL_DAMPING_EPSILON: f64 = 1.0e-5;
const DEFAULT_REST_POSITION_EPSILON: f64 = 1.0e-3;
const DEFAULT_REST_VELOCITY_EPSILON: f64 = 1.0e-3;
const ZOOM_REST_EPSILON: f64 = 1.0e-4;

/// Accessibility and user-preference motion policy matching `purloom_gfx::MotionPolicy` (R2 `X5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CanvasMotionPolicy {
    /// Analytical closed-form damped harmonic oscillator with `C^1` retarget continuity.
    #[default]
    Spring,
    /// Monotonic, zero-overshoot exponential crossfade synchronized with OS Reduce Motion.
    ReducedCrossfade,
    /// Immediate snap to target in a single step.
    Instant,
}

/// Damping regime of the analytical second-order differential equation matching `purloom_gfx::DampingRegime`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CanvasDampingRegime {
    Underdamped,
    CriticallyDamped,
    Overdamped,
}

/// Analytical `X5` damped harmonic oscillator parameters:
/// `x''(t) + 2 * zeta * omega_0 * x'(t) + omega_0^2 * (x(t) - x_target) = 0`,
/// where `omega_0 = 2 * pi / response_seconds`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InertialSpringSpec {
    pub response_seconds: f64,
    pub damping_ratio: f64,
    pub rest_position_epsilon: f64,
    pub rest_velocity_epsilon: f64,
}

impl Default for InertialSpringSpec {
    fn default() -> Self {
        Self::scroll_inertia()
    }
}

impl InertialSpringSpec {
    pub fn new(response_seconds: f64, damping_ratio: f64) -> Self {
        Self {
            response_seconds: sanitize_response(response_seconds),
            damping_ratio: sanitize_damping(damping_ratio),
            rest_position_epsilon: DEFAULT_REST_POSITION_EPSILON,
            rest_velocity_epsilon: DEFAULT_REST_VELOCITY_EPSILON,
        }
    }

    pub fn with_rest_epsilons(
        mut self,
        rest_position_epsilon: f64,
        rest_velocity_epsilon: f64,
    ) -> Self {
        if rest_position_epsilon.is_finite() && rest_position_epsilon > 0.0 {
            self.rest_position_epsilon = rest_position_epsilon;
        }
        if rest_velocity_epsilon.is_finite() && rest_velocity_epsilon > 0.0 {
            self.rest_velocity_epsilon = rest_velocity_epsilon;
        }
        self
    }

    /// Critically damped scroll / kinetic inertia preset (`zeta = 1.0`, zero overshoot).
    pub fn scroll_inertia() -> Self {
        Self::new(0.28, 1.0)
    }

    /// Critically damped smooth cursor-anchored zoom settle preset (`zeta = 1.0`).
    pub fn zoom_settle() -> Self {
        Self::new(0.20, 1.0).with_rest_epsilons(ZOOM_REST_EPSILON, ZOOM_REST_EPSILON)
    }

    /// Snappy canvas pan / jump preset (`zeta = 0.92`, responsive with negligible overshoot).
    pub fn snappy_pan() -> Self {
        Self::new(0.18, 0.92)
    }

    /// Precision overdamped snap preset (`zeta = 1.05`, zero overshoot).
    pub fn precision_snap() -> Self {
        Self::new(0.15, 1.05)
    }

    pub fn angular_frequency(&self) -> f64 {
        TAU / sanitize_response(self.response_seconds)
    }

    pub fn regime(&self) -> CanvasDampingRegime {
        let zeta = sanitize_damping(self.damping_ratio);
        if zeta < 1.0 - CRITICAL_DAMPING_EPSILON {
            CanvasDampingRegime::Underdamped
        } else if zeta > 1.0 + CRITICAL_DAMPING_EPSILON {
            CanvasDampingRegime::Overdamped
        } else {
            CanvasDampingRegime::CriticallyDamped
        }
    }

    /// Exact closed-form analytical solution for displacement `y(t) = x(t) - x_target` and
    /// velocity `v(t) = x'(t)` from `(y0, v0)` over elapsed time `dt >= 0`.
    ///
    /// Unconditionally stable for all `dt >= 0`, `omega_0 > 0`, and `zeta >= 0`.
    pub fn evaluate(&self, y0: f64, v0: f64, dt: f64) -> (f64, f64) {
        if !y0.is_finite() || !v0.is_finite() || !dt.is_finite() || dt <= 0.0 {
            return (y0, v0);
        }
        let omega = self.angular_frequency();
        let zeta = sanitize_damping(self.damping_ratio);
        match self.regime() {
            CanvasDampingRegime::Underdamped => {
                let omega_d = omega * (1.0 - zeta * zeta).sqrt();
                let decay = (-zeta * omega * dt).exp();
                let (sin_t, cos_t) = (omega_d * dt).sin_cos();
                let y = decay * (y0 * cos_t + ((v0 + zeta * omega * y0) / omega_d) * sin_t);
                let v = decay
                    * (v0 * cos_t - ((zeta * omega * v0 + omega * omega * y0) / omega_d) * sin_t);
                (y, v)
            }
            CanvasDampingRegime::CriticallyDamped => {
                let decay = (-omega * dt).exp();
                let c = v0 + omega * y0;
                let y = decay * (y0 + c * dt);
                let v = decay * (v0 - omega * c * dt);
                (y, v)
            }
            CanvasDampingRegime::Overdamped => {
                let gamma = omega * (zeta * zeta - 1.0).sqrt();
                let r1 = -omega * zeta + gamma;
                let r2 = -omega * zeta - gamma;
                let c1 = (v0 - r2 * y0) / (2.0 * gamma);
                let c2 = y0 - c1;
                let e1 = (r1 * dt).exp();
                let e2 = (r2 * dt).exp();
                let y = c1 * e1 + c2 * e2;
                let v = c1 * r1 * e1 + c2 * r2 * e2;
                (y, v)
            }
        }
    }
}

/// 1D analytical inertial oscillator with `C^1` retargeting, kinetic flick coasting, and
/// completion generation fencing (`R2 X5` §4.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InertialAxis {
    spec: InertialSpringSpec,
    position: f64,
    velocity: f64,
    target: f64,
    generation: u64,
    settled: bool,
}

impl InertialAxis {
    pub fn new(spec: InertialSpringSpec, initial: f64) -> Self {
        let initial = sanitize_coord(initial);
        Self {
            spec: sanitize_spec(spec),
            position: initial,
            velocity: 0.0,
            target: initial,
            generation: 0,
            settled: true,
        }
    }

    pub fn with_velocity(
        spec: InertialSpringSpec,
        initial: f64,
        target: f64,
        velocity: f64,
    ) -> Self {
        let mut axis = Self {
            spec: sanitize_spec(spec),
            position: sanitize_coord(initial),
            velocity: sanitize_coord(velocity),
            target: sanitize_coord(target),
            generation: 0,
            settled: false,
        };
        axis.settle_if_within_epsilon();
        axis
    }

    pub fn spec(&self) -> InertialSpringSpec {
        self.spec
    }

    pub fn set_spec(&mut self, spec: InertialSpringSpec) {
        self.spec = sanitize_spec(spec);
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn velocity(&self) -> f64 {
        self.velocity
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// Immediately jumps to `value` with zero velocity and advances the fence generation.
    pub fn snap(&mut self, value: f64) -> u64 {
        let value = sanitize_coord(value);
        self.position = value;
        self.target = value;
        self.velocity = 0.0;
        self.settled = true;
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Retargets mid-flight preserving `position` and `velocity` unchanged (`C^1` continuity)
    /// and advancing `generation`.
    pub fn retarget(&mut self, new_target: f64) -> u64 {
        if !new_target.is_finite() {
            return self.generation;
        }
        self.target = sanitize_coord(new_target);
        self.generation = self.generation.wrapping_add(1);
        self.settled = false;
        self.settle_if_within_epsilon();
        self.generation
    }

    /// Adds a velocity impulse without altering position or target.
    pub fn add_velocity(&mut self, delta_v: f64) {
        if !delta_v.is_finite() || delta_v == 0.0 {
            return;
        }
        self.velocity = sanitize_coord(self.velocity + delta_v);
        self.settled = false;
    }

    /// Initiates a kinetic flick coast with initial velocity `velocity_per_sec` clamped inside
    /// `[min_bound, max_bound]`.
    ///
    /// With a critically damped spec (`zeta = 1.0`), choosing `target = position + v0 / omega_0`
    /// yields pure exponential kinetic deceleration `v(t) = v0 * exp(-omega_0 * t)` with zero
    /// overshoot when away from bounds, and smooth critically damped arrest when hitting bounds.
    pub fn flick(&mut self, velocity_per_sec: f64, min_bound: f64, max_bound: f64) -> u64 {
        if !velocity_per_sec.is_finite() {
            return self.generation;
        }
        let v0 = sanitize_coord(velocity_per_sec);
        let lo = sanitize_coord(min_bound.min(max_bound));
        let hi = sanitize_coord(min_bound.max(max_bound));
        let omega = self.spec.angular_frequency();
        let projected = sanitize_coord(self.position + v0 / omega);
        self.velocity = v0;
        self.target = projected.clamp(lo, hi);
        self.generation = self.generation.wrapping_add(1);
        self.settled = false;
        self.settle_if_within_epsilon();
        self.generation
    }

    /// Advances by `dt_seconds` clamped to `[0, MAX_MOTION_DT]` according to `policy`.
    pub fn step(&mut self, dt_seconds: f64, policy: CanvasMotionPolicy) -> f64 {
        match policy {
            CanvasMotionPolicy::Spring => {
                let dt = clamp_dt(dt_seconds);
                self.step_unclamped(dt)
            }
            CanvasMotionPolicy::Instant => {
                self.position = self.target;
                self.velocity = 0.0;
                self.settled = true;
                self.position
            }
            CanvasMotionPolicy::ReducedCrossfade => {
                if self.settled {
                    return self.position;
                }
                let dt = clamp_dt(dt_seconds);
                if dt <= 0.0 {
                    return self.position;
                }
                let tau = self.spec.response_seconds.max(MIN_RESPONSE_SECONDS) * 0.25;
                let y0 = self.position - self.target;
                let decay = (-dt / tau).exp();
                let y = y0 * decay;
                self.position = sanitize_coord(self.target + y);
                self.velocity = sanitize_coord(-y / tau);
                if y.abs() < self.spec.rest_position_epsilon {
                    self.position = self.target;
                    self.velocity = 0.0;
                    self.settled = true;
                }
                self.position
            }
        }
    }

    /// Advances by unclamped `dt_seconds >= 0` using the exact analytical oscillator solution.
    pub fn step_unclamped(&mut self, dt_seconds: f64) -> f64 {
        if self.settled || !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return self.position;
        }
        let y0 = self.position - self.target;
        let (y, v) = self.spec.evaluate(y0, self.velocity, dt_seconds);
        self.position = sanitize_coord(self.target + y);
        self.velocity = sanitize_coord(v);
        self.settle_if_within_epsilon();
        self.position
    }

    pub fn is_complete_for(&self, expected_generation: u64) -> bool {
        self.settled && self.generation == expected_generation
    }

    pub fn complete_if_fenced<F: FnOnce()>(
        &self,
        expected_generation: u64,
        on_complete: F,
    ) -> bool {
        if self.is_complete_for(expected_generation) {
            on_complete();
            true
        } else {
            false
        }
    }

    fn settle_if_within_epsilon(&mut self) {
        if (self.position - self.target).abs() < self.spec.rest_position_epsilon
            && self.velocity.abs() < self.spec.rest_velocity_epsilon
        {
            self.position = self.target;
            self.velocity = 0.0;
            self.settled = true;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ZoomAnchor {
    screen: CanvasPoint,
    world: CanvasPoint,
}

/// Smooth inertial pan and cursor-anchored zoom controller for `CanvasViewport`.
///
/// Uses analytical `X5` damped harmonic oscillators in world origin space (`pan_x`, `pan_y`) and
/// perceptual logarithmic zoom space (`log_zoom_x`, `log_zoom_y`). During animated cursor-anchored
/// zoom, the world coordinate beneath the cursor stays pixel-locked across every intermediate frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportMotion {
    viewport: CanvasViewport,
    pan_x: InertialAxis,
    pan_y: InertialAxis,
    log_zoom_x: InertialAxis,
    log_zoom_y: InertialAxis,
    zoom_anchor: Option<ZoomAnchor>,
    policy: CanvasMotionPolicy,
    generation: u64,
}

impl ViewportMotion {
    pub fn new(viewport: CanvasViewport, policy: CanvasMotionPolicy) -> Self {
        Self::with_specs(
            viewport,
            InertialSpringSpec::scroll_inertia(),
            InertialSpringSpec::zoom_settle(),
            policy,
        )
    }

    pub fn with_specs(
        viewport: CanvasViewport,
        pan_spec: InertialSpringSpec,
        zoom_spec: InertialSpringSpec,
        policy: CanvasMotionPolicy,
    ) -> Self {
        let viewport = viewport.clamped();
        Self {
            viewport,
            pan_x: InertialAxis::new(pan_spec, viewport.origin_x()),
            pan_y: InertialAxis::new(pan_spec, viewport.origin_y()),
            log_zoom_x: InertialAxis::new(zoom_spec, viewport.zoom_x().ln()),
            log_zoom_y: InertialAxis::new(zoom_spec, viewport.zoom_y().ln()),
            zoom_anchor: None,
            policy,
            generation: 0,
        }
    }

    pub fn viewport(&self) -> &CanvasViewport {
        &self.viewport
    }

    pub fn policy(&self) -> CanvasMotionPolicy {
        self.policy
    }

    pub fn set_policy(&mut self, policy: CanvasMotionPolicy) {
        self.policy = policy;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_animating(&self) -> bool {
        !self.pan_x.is_settled()
            || !self.pan_y.is_settled()
            || !self.log_zoom_x.is_settled()
            || !self.log_zoom_y.is_settled()
    }

    pub fn is_complete_for(&self, expected_generation: u64) -> bool {
        !self.is_animating() && self.generation == expected_generation
    }

    pub fn pan_velocity_world(&self) -> CanvasPoint {
        CanvasPoint::new(self.pan_x.velocity(), self.pan_y.velocity())
    }

    pub fn zoom_velocity_log(&self) -> CanvasPoint {
        CanvasPoint::new(self.log_zoom_x.velocity(), self.log_zoom_y.velocity())
    }

    /// Computes the final clamped `CanvasViewport` this motion controller is converging toward.
    pub fn target_viewport(&self) -> CanvasViewport {
        let target_zx = self.log_zoom_x.target().exp();
        let target_zy = self.log_zoom_y.target().exp();
        let target_origin = if let Some(anchor) = self.zoom_anchor {
            CanvasPoint::new(
                anchor.world.x - anchor.screen.x / target_zx,
                anchor.world.y - anchor.screen.y / target_zy,
            )
        } else {
            CanvasPoint::new(self.pan_x.target(), self.pan_y.target())
        };
        CanvasViewport::new(
            target_origin,
            target_zx,
            target_zy,
            self.viewport.size(),
            self.viewport.dpi(),
            self.viewport.limits(),
        )
    }

    /// Updates viewport dimensions and HiDPI scale mid-flight without resetting velocities or
    /// breaking active cursor-anchored zooms (`X5` resize continuity).
    pub fn set_viewport_size(&mut self, size: CanvasSize, dpi: HiDpiScale) {
        self.viewport = self.viewport.with_size(size).with_dpi(dpi);
        if self.zoom_anchor.is_none() {
            let (min_x, max_x, min_y, max_y) = origin_bounds(&self.viewport);
            let clamped_tx = self.pan_x.target().clamp(min_x, max_x);
            let clamped_ty = self.pan_y.target().clamp(min_y, max_y);
            if (clamped_tx - self.pan_x.target()).abs() > 0.0 {
                self.pan_x.retarget(clamped_tx);
            }
            if (clamped_ty - self.pan_y.target()).abs() > 0.0 {
                self.pan_y.retarget(clamped_ty);
            }
        }
    }

    /// Immediately jumps to `viewport` with zero velocity and advances generation.
    pub fn snap_to(&mut self, viewport: CanvasViewport) -> u64 {
        let viewport = viewport.clamped();
        self.viewport = viewport;
        self.pan_x.snap(viewport.origin_x());
        self.pan_y.snap(viewport.origin_y());
        self.log_zoom_x.snap(viewport.zoom_x().ln());
        self.log_zoom_y.snap(viewport.zoom_y().ln());
        self.zoom_anchor = None;
        self.advance_generation()
    }

    /// Smoothly animates toward `target`, preserving all in-flight velocities (`C^1` continuity).
    pub fn animate_to(&mut self, target: CanvasViewport) -> u64 {
        let target = target
            .with_size(self.viewport.size())
            .with_dpi(self.viewport.dpi())
            .with_limits(self.viewport.limits())
            .clamped();
        self.zoom_anchor = None;
        self.pan_x.retarget(target.origin_x());
        self.pan_y.retarget(target.origin_y());
        self.log_zoom_x.retarget(target.zoom_x().ln());
        self.log_zoom_y.retarget(target.zoom_y().ln());
        self.advance_generation()
    }

    /// Smoothly pans the target viewport by logical screen-pixel deltas `(dx_px, dy_px)`.
    pub fn pan_by_screen(&mut self, dx_px: f64, dy_px: f64) -> u64 {
        let dx = if dx_px.is_finite() { dx_px } else { 0.0 };
        let dy = if dy_px.is_finite() { dy_px } else { 0.0 };
        if dx == 0.0 && dy == 0.0 {
            return self.generation;
        }
        let target = self.target_viewport().pan_screen(dx, dy);
        self.zoom_anchor = None;
        self.pan_x.retarget(target.origin_x());
        self.pan_y.retarget(target.origin_y());
        self.advance_generation()
    }

    /// Launches a smooth kinetic coast from screen-space flick velocity `(vx_px_per_sec, vy_px_per_sec)`.
    pub fn flick_screen(&mut self, vx_px_per_sec: f64, vy_px_per_sec: f64) -> u64 {
        let vx = if vx_px_per_sec.is_finite() {
            vx_px_per_sec
        } else {
            0.0
        };
        let vy = if vy_px_per_sec.is_finite() {
            vy_px_per_sec
        } else {
            0.0
        };
        if vx == 0.0 && vy == 0.0 {
            return self.generation;
        }
        self.zoom_anchor = None;
        let world_vx = sanitize_coord(vx / self.viewport.zoom_x());
        let world_vy = sanitize_coord(vy / self.viewport.zoom_y());
        let (min_x, max_x, min_y, max_y) = origin_bounds(&self.viewport);
        self.pan_x.flick(world_vx, min_x, max_x);
        self.pan_y.flick(world_vy, min_y, max_y);
        self.advance_generation()
    }

    /// Smoothly zooms around `anchor_screen` by `(factor_x, factor_y)`, keeping the anchored world
    /// point pixel-locked across every intermediate frame and preserving `C^1` zoom velocity across
    /// rapid repeated wheel events.
    pub fn zoom_at_screen(
        &mut self,
        anchor_screen: CanvasPoint,
        factor_x: f64,
        factor_y: f64,
    ) -> u64 {
        if !anchor_screen.is_finite() {
            return self.generation;
        }
        let anchor_screen = anchor_screen.sanitized();
        let limits = self.viewport.limits();
        let cur_target_zx = self.log_zoom_x.target().exp();
        let cur_target_zy = self.log_zoom_y.target().exp();
        let next_zx = if factor_x.is_finite() && factor_x > 0.0 {
            (cur_target_zx * factor_x).clamp(limits.min_zoom_x, limits.max_zoom_x)
        } else {
            cur_target_zx
        };
        let next_zy = if factor_y.is_finite() && factor_y > 0.0 {
            (cur_target_zy * factor_y).clamp(limits.min_zoom_y, limits.max_zoom_y)
        } else {
            cur_target_zy
        };

        let same_anchor = self.zoom_anchor.is_some_and(|existing| {
            (existing.screen.x - anchor_screen.x).abs() <= 1.0e-6
                && (existing.screen.y - anchor_screen.y).abs() <= 1.0e-6
        });
        let anchor = if same_anchor {
            self.zoom_anchor.unwrap()
        } else {
            ZoomAnchor {
                screen: anchor_screen,
                world: self.viewport.screen_to_world(anchor_screen),
            }
        };
        self.zoom_anchor = Some(anchor);
        self.log_zoom_x.retarget(next_zx.ln());
        self.log_zoom_y.retarget(next_zy.ln());

        let final_view = CanvasViewport::new(
            CanvasPoint::new(
                anchor.world.x - anchor.screen.x / next_zx,
                anchor.world.y - anchor.screen.y / next_zy,
            ),
            next_zx,
            next_zy,
            self.viewport.size(),
            self.viewport.dpi(),
            limits,
        );
        self.pan_x.retarget(final_view.origin_x());
        self.pan_y.retarget(final_view.origin_y());
        self.advance_generation()
    }

    /// Advances active motion by `dt_seconds` (clamped to `MAX_MOTION_DT`) and returns the updated
    /// `CanvasViewport`.
    pub fn step(&mut self, dt_seconds: f64) -> &CanvasViewport {
        if !self.is_animating() {
            return &self.viewport;
        }
        let log_zx = self.log_zoom_x.step(dt_seconds, self.policy);
        let log_zy = self.log_zoom_y.step(dt_seconds, self.policy);
        let zx = log_zx.exp();
        let zy = log_zy.exp();

        if let Some(anchor) = self.zoom_anchor {
            let anchored = CanvasViewport::new(
                CanvasPoint::new(
                    anchor.world.x - anchor.screen.x / zx,
                    anchor.world.y - anchor.screen.y / zy,
                ),
                zx,
                zy,
                self.viewport.size(),
                self.viewport.dpi(),
                self.viewport.limits(),
            );
            self.viewport = anchored;
            if self.log_zoom_x.is_settled() && self.log_zoom_y.is_settled() {
                self.pan_x.snap(anchored.origin_x());
                self.pan_y.snap(anchored.origin_y());
                self.zoom_anchor = None;
            } else {
                // Keep pan positions synchronized with the anchored origin without clobbering generation.
                self.pan_x.position = anchored.origin_x();
                self.pan_y.position = anchored.origin_y();
            }
        } else {
            let ox = self.pan_x.step(dt_seconds, self.policy);
            let oy = self.pan_y.step(dt_seconds, self.policy);
            let next = CanvasViewport::new(
                CanvasPoint::new(ox, oy),
                zx,
                zy,
                self.viewport.size(),
                self.viewport.dpi(),
                self.viewport.limits(),
            );
            self.viewport = next;
            // If world bounds clamped the axis past its edge, arrest outward velocity cleanly.
            if (next.origin_x() - ox).abs() > 0.0 {
                self.pan_x.position = next.origin_x();
                if (next.origin_x() - self.pan_x.target()).abs()
                    < self.pan_x.spec.rest_position_epsilon
                {
                    self.pan_x.velocity = 0.0;
                    self.pan_x.settled = true;
                }
            }
            if (next.origin_y() - oy).abs() > 0.0 {
                self.pan_y.position = next.origin_y();
                if (next.origin_y() - self.pan_y.target()).abs()
                    < self.pan_y.spec.rest_position_epsilon
                {
                    self.pan_y.velocity = 0.0;
                    self.pan_y.settled = true;
                }
            }
        }
        &self.viewport
    }

    fn advance_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
}

fn origin_bounds(viewport: &CanvasViewport) -> (f64, f64, f64, f64) {
    let Some(bounds) = viewport.limits().world_bounds else {
        return (
            -COORDINATE_LIMIT,
            COORDINATE_LIMIT,
            -COORDINATE_LIMIT,
            COORDINATE_LIMIT,
        );
    };
    match viewport.limits().clamp_policy {
        BoundsClampPolicy::Contain => {
            let vis = viewport.visible_world_rect();
            let max_x = (bounds.right() - vis.width).max(bounds.x);
            let max_y = (bounds.bottom() - vis.height).max(bounds.y);
            (bounds.x, max_x, bounds.y, max_y)
        }
        BoundsClampPolicy::AllowTailOverscroll => {
            (bounds.x, bounds.right(), bounds.y, bounds.bottom())
        }
    }
}

fn clamp_dt(dt_seconds: f64) -> f64 {
    if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
        0.0
    } else {
        dt_seconds.min(MAX_MOTION_DT)
    }
}

fn sanitize_response(response_seconds: f64) -> f64 {
    if response_seconds.is_finite() && response_seconds > MIN_RESPONSE_SECONDS {
        response_seconds
    } else {
        MIN_RESPONSE_SECONDS
    }
}

fn sanitize_damping(damping_ratio: f64) -> f64 {
    if damping_ratio.is_finite() && damping_ratio >= 0.0 {
        damping_ratio
    } else {
        1.0
    }
}

fn sanitize_spec(spec: InertialSpringSpec) -> InertialSpringSpec {
    InertialSpringSpec {
        response_seconds: sanitize_response(spec.response_seconds),
        damping_ratio: sanitize_damping(spec.damping_ratio),
        rest_position_epsilon: if spec.rest_position_epsilon.is_finite()
            && spec.rest_position_epsilon > 0.0
        {
            spec.rest_position_epsilon
        } else {
            DEFAULT_REST_POSITION_EPSILON
        },
        rest_velocity_epsilon: if spec.rest_velocity_epsilon.is_finite()
            && spec.rest_velocity_epsilon > 0.0
        {
            spec.rest_velocity_epsilon
        } else {
            DEFAULT_REST_VELOCITY_EPSILON
        },
    }
}
