use std::f64::consts::TAU;

use crate::{Point, Rect};

/// Upper clamp for a single interactive frame step (`1 / 30` s per R2 `X5` §4.4).
pub const MAX_SPRING_DT: f32 = 1.0 / 30.0;

const MIN_RESPONSE_SECONDS: f32 = 1e-4;
const CRITICAL_DAMPING_EPSILON: f64 = 1e-5;
const DEFAULT_REST_POSITION_EPSILON: f32 = 1e-3;
const DEFAULT_REST_VELOCITY_EPSILON: f32 = 1e-3;

/// Accessibility and user-preference motion policy (R2 `X5` §4.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MotionPolicy {
    /// Analytical damped harmonic oscillator with `C^1` retarget continuity.
    #[default]
    Spring,
    /// Monotonic, zero-overshoot exponential crossfade synchronized with OS Reduce Motion.
    ReducedCrossfade,
    /// Immediate snap to target with zero transition frames.
    Instant,
}

/// Damping regime of the analytical second-order differential equation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DampingRegime {
    Underdamped,
    CriticallyDamped,
    Overdamped,
}

/// Parameters for the analytical `X5` damped harmonic oscillator:
/// `x''(t) + 2 * zeta * omega_0 * x'(t) + omega_0^2 * (x(t) - x_target) = 0`,
/// where `omega_0 = 2 * pi / response_seconds`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringSpec {
    pub response_seconds: f32,
    pub damping_ratio: f32,
    pub rest_position_epsilon: f32,
    pub rest_velocity_epsilon: f32,
}

impl Default for SpringSpec {
    fn default() -> Self {
        Self::snappy_drawer()
    }
}

impl SpringSpec {
    pub fn new(response_seconds: f32, damping_ratio: f32) -> Self {
        Self {
            response_seconds: sanitize_response(response_seconds),
            damping_ratio: sanitize_damping(damping_ratio),
            rest_position_epsilon: DEFAULT_REST_POSITION_EPSILON,
            rest_velocity_epsilon: DEFAULT_REST_VELOCITY_EPSILON,
        }
    }

    pub fn with_rest_epsilons(
        mut self,
        rest_position_epsilon: f32,
        rest_velocity_epsilon: f32,
    ) -> Self {
        if rest_position_epsilon.is_finite() && rest_position_epsilon > 0.0 {
            self.rest_position_epsilon = rest_position_epsilon;
        }
        if rest_velocity_epsilon.is_finite() && rest_velocity_epsilon > 0.0 {
            self.rest_velocity_epsilon = rest_velocity_epsilon;
        }
        self
    }

    /// Derives `response_seconds` and `damping_ratio` from classical unit-mass `(stiffness, damping)`
    /// (`k = omega_0^2`, `c = 2 * zeta * omega_0`).
    pub fn from_stiffness_damping(stiffness: f32, damping: f32) -> Self {
        let k = if stiffness.is_finite() && stiffness > 0.0 {
            f64::from(stiffness)
        } else {
            400.0
        };
        let c = if damping.is_finite() && damping >= 0.0 {
            f64::from(damping)
        } else {
            36.0
        };
        let omega = k.sqrt();
        let response = (TAU / omega) as f32;
        let zeta = (c / (2.0 * omega)) as f32;
        Self::new(response, zeta)
    }

    /// Default snappy drawer / `Peek` preset (`zeta in [0.85, 0.95]`).
    pub fn snappy_drawer() -> Self {
        Self::new(0.22, 0.90)
    }

    /// Precision inspector / splitter preset (`zeta >= 1.0`, zero overshoot).
    pub fn precision_splitter() -> Self {
        Self::new(0.18, 1.0)
    }

    /// Crisp overdamped release ballistics for live meters and readouts.
    pub fn meter_ballistics() -> Self {
        Self::new(0.08, 1.05)
    }

    /// Critically damped scroll / zoom settle preset.
    pub fn scroll_inertia() -> Self {
        Self::new(0.28, 1.0)
    }

    /// Undamped natural angular frequency `omega_0 = 2 * pi / response_seconds` (rad/s).
    pub fn angular_frequency(&self) -> f64 {
        TAU / f64::from(sanitize_response(self.response_seconds))
    }

    pub fn regime(&self) -> DampingRegime {
        let zeta = f64::from(sanitize_damping(self.damping_ratio));
        if zeta < 1.0 - CRITICAL_DAMPING_EPSILON {
            DampingRegime::Underdamped
        } else if zeta > 1.0 + CRITICAL_DAMPING_EPSILON {
            DampingRegime::Overdamped
        } else {
            DampingRegime::CriticallyDamped
        }
    }

    /// Exact closed-form analytical solution for displacement `y(t) = x(t) - x_target` and
    /// velocity `v(t) = x'(t)` from initial state `(y0, v0)` over elapsed time `dt >= 0`.
    ///
    /// Unconditionally stable for all `dt >= 0`, `omega_0 > 0`, and `zeta >= 0`.
    pub fn evaluate(&self, y0: f64, v0: f64, dt: f64) -> (f64, f64) {
        if !y0.is_finite() || !v0.is_finite() || !dt.is_finite() || dt <= 0.0 {
            return (y0, v0);
        }
        let omega = self.angular_frequency();
        let zeta = f64::from(sanitize_damping(self.damping_ratio));
        match self.regime() {
            DampingRegime::Underdamped => {
                let omega_d = omega * (1.0 - zeta * zeta).sqrt();
                let decay = (-zeta * omega * dt).exp();
                let (sin_t, cos_t) = (omega_d * dt).sin_cos();
                let y = decay * (y0 * cos_t + ((v0 + zeta * omega * y0) / omega_d) * sin_t);
                let v = decay
                    * (v0 * cos_t - ((zeta * omega * v0 + omega * omega * y0) / omega_d) * sin_t);
                (y, v)
            }
            DampingRegime::CriticallyDamped => {
                let decay = (-omega * dt).exp();
                let c = v0 + omega * y0;
                let y = decay * (y0 + c * dt);
                let v = decay * (v0 - omega * c * dt);
                (y, v)
            }
            DampingRegime::Overdamped => {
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

/// 1D analytical damped harmonic oscillator with `C^1` retarget continuity and generation fencing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    spec: SpringSpec,
    position: f64,
    velocity: f64,
    target: f64,
    generation: u64,
    settled: bool,
}

impl Spring {
    pub fn new(spec: SpringSpec, initial: f32) -> Self {
        let initial = sanitize_scalar(initial);
        Self {
            spec: sanitize_spec(spec),
            position: f64::from(initial),
            velocity: 0.0,
            target: f64::from(initial),
            generation: 0,
            settled: true,
        }
    }

    pub fn with_velocity(spec: SpringSpec, initial: f32, target: f32, velocity: f32) -> Self {
        let mut spring = Self {
            spec: sanitize_spec(spec),
            position: f64::from(sanitize_scalar(initial)),
            velocity: f64::from(sanitize_scalar(velocity)),
            target: f64::from(sanitize_scalar(target)),
            generation: 0,
            settled: false,
        };
        spring.settle_if_within_epsilon();
        spring
    }

    pub fn spec(&self) -> SpringSpec {
        self.spec
    }

    pub fn set_spec(&mut self, spec: SpringSpec) {
        self.spec = sanitize_spec(spec);
    }

    pub fn position(&self) -> f32 {
        self.position as f32
    }

    pub fn velocity(&self) -> f32 {
        self.velocity as f32
    }

    pub fn target(&self) -> f32 {
        self.target as f32
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// Immediately jumps to `value` with zero velocity and advances the fence generation.
    pub fn snap(&mut self, value: f32) -> u64 {
        let value = sanitize_scalar(value);
        self.position = f64::from(value);
        self.target = f64::from(value);
        self.velocity = 0.0;
        self.settled = true;
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Retargets mid-flight while preserving `position` and `velocity` unchanged (`C^1` continuity)
    /// and advancing `generation` to fence stale completion callbacks.
    pub fn retarget(&mut self, new_target: f32) -> u64 {
        if !new_target.is_finite() {
            return self.generation;
        }
        self.target = f64::from(new_target);
        self.generation = self.generation.wrapping_add(1);
        self.settled = false;
        self.settle_if_within_epsilon();
        self.generation
    }

    /// Injects an impulse into the oscillator velocity (e.g. scroll/drag flick inertia).
    pub fn add_velocity(&mut self, delta_v: f32) {
        if !delta_v.is_finite() || delta_v == 0.0 {
            return;
        }
        self.velocity += f64::from(delta_v);
        self.settled = false;
    }

    /// Advances by `dt_seconds` clamped to `[0, MAX_SPRING_DT]` (`1 / 30` s) using the exact
    /// analytical closed-form solution.
    pub fn step(&mut self, dt_seconds: f32) -> f32 {
        let dt = clamp_frame_dt(dt_seconds);
        self.step_unclamped(dt)
    }

    /// Advances according to the active accessibility `MotionPolicy`.
    pub fn step_with_policy(&mut self, dt_seconds: f32, policy: MotionPolicy) -> f32 {
        match policy {
            MotionPolicy::Spring => self.step(dt_seconds),
            MotionPolicy::Instant => {
                self.position = self.target;
                self.velocity = 0.0;
                self.settled = true;
                self.position()
            }
            MotionPolicy::ReducedCrossfade => {
                if self.settled {
                    return self.position();
                }
                let dt = clamp_frame_dt(dt_seconds);
                if dt <= 0.0 {
                    return self.position();
                }
                let tau = f64::from(self.spec.response_seconds)
                    .max(f64::from(MIN_RESPONSE_SECONDS))
                    * 0.25;
                let y0 = self.position - self.target;
                let decay = (-dt / tau).exp();
                let y = y0 * decay;
                self.position = self.target + y;
                self.velocity = -y / tau;
                if y.abs() < f64::from(self.spec.rest_position_epsilon) {
                    self.position = self.target;
                    self.velocity = 0.0;
                    self.settled = true;
                }
                self.position()
            }
        }
    }

    /// Advances by an unclamped `dt_seconds >= 0` using the exact analytical closed-form solution.
    pub fn step_unclamped(&mut self, dt_seconds: f64) -> f32 {
        if self.settled || !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return self.position();
        }
        let y0 = self.position - self.target;
        let (y, v) = self.spec.evaluate(y0, self.velocity, dt_seconds);
        self.position = self.target + y;
        self.velocity = v;
        self.settle_if_within_epsilon();
        self.position()
    }

    /// True iff the spring has settled AND its generation matches `expected_generation`.
    pub fn is_complete_for(&self, expected_generation: u64) -> bool {
        self.settled && self.generation == expected_generation
    }

    /// Invokes `on_complete` iff the spring settled on `expected_generation`; stale generations no-op.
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
        let eps_x = f64::from(self.spec.rest_position_epsilon);
        let eps_v = f64::from(self.spec.rest_velocity_epsilon);
        if (self.position - self.target).abs() < eps_x && self.velocity.abs() < eps_v {
            self.position = self.target;
            self.velocity = 0.0;
            self.settled = true;
        }
    }
}

/// 2D point spring with shared `C^1` retargeting and completion generation fencing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring2D {
    pub x: Spring,
    pub y: Spring,
    generation: u64,
}

impl Spring2D {
    pub fn new(spec: SpringSpec, initial: Point) -> Self {
        Self {
            x: Spring::new(spec, initial.x),
            y: Spring::new(spec, initial.y),
            generation: 0,
        }
    }

    pub fn position(&self) -> Point {
        Point::new(self.x.position(), self.y.position())
    }

    pub fn velocity(&self) -> Point {
        Point::new(self.x.velocity(), self.y.velocity())
    }

    pub fn target(&self) -> Point {
        Point::new(self.x.target(), self.y.target())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_settled(&self) -> bool {
        self.x.is_settled() && self.y.is_settled()
    }

    pub fn retarget(&mut self, target: Point) -> u64 {
        self.x.retarget(target.x);
        self.y.retarget(target.y);
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub fn snap(&mut self, point: Point) -> u64 {
        self.x.snap(point.x);
        self.y.snap(point.y);
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub fn step(&mut self, dt_seconds: f32) -> Point {
        Point::new(self.x.step(dt_seconds), self.y.step(dt_seconds))
    }

    pub fn step_with_policy(&mut self, dt_seconds: f32, policy: MotionPolicy) -> Point {
        Point::new(
            self.x.step_with_policy(dt_seconds, policy),
            self.y.step_with_policy(dt_seconds, policy),
        )
    }

    pub fn is_complete_for(&self, expected_generation: u64) -> bool {
        self.is_settled() && self.generation == expected_generation
    }
}

/// 4-channel presentation rectangle spring for drawers and `Peek` cards (R2 `X5` §4.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringRect {
    pub x: Spring,
    pub y: Spring,
    pub width: Spring,
    pub height: Spring,
    generation: u64,
}

impl SpringRect {
    pub fn new(spec: SpringSpec, initial: Rect) -> Self {
        Self {
            x: Spring::new(spec, initial.x),
            y: Spring::new(spec, initial.y),
            width: Spring::new(spec, initial.width),
            height: Spring::new(spec, initial.height),
            generation: 0,
        }
    }

    pub fn presentation_rect(&self) -> Rect {
        Rect::new(
            self.x.position(),
            self.y.position(),
            self.width.position().max(0.0),
            self.height.position().max(0.0),
        )
    }

    pub fn target(&self) -> Rect {
        Rect::new(
            self.x.target(),
            self.y.target(),
            self.width.target(),
            self.height.target(),
        )
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_settled(&self) -> bool {
        self.x.is_settled()
            && self.y.is_settled()
            && self.width.is_settled()
            && self.height.is_settled()
    }

    pub fn retarget(&mut self, target: Rect) -> u64 {
        self.x.retarget(target.x);
        self.y.retarget(target.y);
        self.width.retarget(target.width.max(0.0));
        self.height.retarget(target.height.max(0.0));
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub fn snap(&mut self, rect: Rect) -> u64 {
        self.x.snap(rect.x);
        self.y.snap(rect.y);
        self.width.snap(rect.width.max(0.0));
        self.height.snap(rect.height.max(0.0));
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub fn step(&mut self, dt_seconds: f32) -> Rect {
        self.x.step(dt_seconds);
        self.y.step(dt_seconds);
        self.width.step(dt_seconds);
        self.height.step(dt_seconds);
        self.presentation_rect()
    }

    pub fn step_with_policy(&mut self, dt_seconds: f32, policy: MotionPolicy) -> Rect {
        self.x.step_with_policy(dt_seconds, policy);
        self.y.step_with_policy(dt_seconds, policy);
        self.width.step_with_policy(dt_seconds, policy);
        self.height.step_with_policy(dt_seconds, policy);
        self.presentation_rect()
    }

    pub fn is_complete_for(&self, expected_generation: u64) -> bool {
        self.is_settled() && self.generation == expected_generation
    }
}

fn clamp_frame_dt(dt_seconds: f32) -> f64 {
    if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
        0.0
    } else {
        f64::from(dt_seconds.min(MAX_SPRING_DT))
    }
}

fn sanitize_scalar(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

fn sanitize_response(response_seconds: f32) -> f32 {
    if response_seconds.is_finite() && response_seconds > MIN_RESPONSE_SECONDS {
        response_seconds
    } else {
        MIN_RESPONSE_SECONDS
    }
}

fn sanitize_damping(damping_ratio: f32) -> f32 {
    if damping_ratio.is_finite() && damping_ratio >= 0.0 {
        damping_ratio
    } else {
        1.0
    }
}

fn sanitize_spec(spec: SpringSpec) -> SpringSpec {
    SpringSpec {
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
