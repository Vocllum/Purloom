//! Motion helpers from Apple's fluid-interface playbook: spring presets, a keyed spring clock
//! that always retargets from the presentation value, rubber-banding, momentum projection.

use std::collections::HashMap;

use purloom_gfx::{MotionPolicy, Spring, SpringSpec};

/// House spring presets (damping ratio, response seconds).
pub mod springs {
    use purloom_gfx::SpringSpec;

    /// Default UI: critically damped, no overshoot.
    pub fn ui() -> SpringSpec {
        SpringSpec::new(0.32, 1.0)
    }

    /// Press feedback (scale 0.97 / darken), instant but continuous.
    pub fn press() -> SpringSpec {
        SpringSpec::new(0.1, 1.0)
    }

    /// Dock / panel open-close: Figma "panel settles with 220 ms spring".
    pub fn panel() -> SpringSpec {
        SpringSpec::new(0.22, 0.92)
    }

    /// Only after a flick/throw carried momentum.
    pub fn momentum() -> SpringSpec {
        SpringSpec::new(0.35, 0.8)
    }

    /// Peek card grow-from-clip.
    pub fn peek() -> SpringSpec {
        SpringSpec::new(0.3, 0.88)
    }
}

/// Key for one animated scalar (e.g. `WidgetId.0 ^ PROPERTY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnimKey(pub u64);

/// All live UI springs. `tick` once per frame; request redraw while it returns `true`.
#[derive(Debug, Default)]
pub struct SpringClock {
    springs: HashMap<AnimKey, Spring>,
    pub policy: MotionPolicy,
}

impl SpringClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current presentation value, creating the spring at `initial` if new.
    pub fn value(&mut self, key: AnimKey, initial: f32) -> f32 {
        self.springs
            .entry(key)
            .or_insert_with(|| Spring::new(springs::ui(), initial))
            .position()
    }

    pub fn get(&self, key: AnimKey) -> Option<f32> {
        self.springs.get(&key).map(Spring::position)
    }

    /// Retargets (from the live value and velocity, never a jump). Returns the live value.
    pub fn animate_to(&mut self, key: AnimKey, target: f32, spec: SpringSpec) -> f32 {
        let spring = self
            .springs
            .entry(key)
            .or_insert_with(|| Spring::new(spec, target));
        if spring.spec() != spec {
            spring.set_spec(spec);
        }
        if spring.target() != target {
            spring.retarget(target);
        }
        spring.position()
    }

    /// Release hand-off: continue from `from` at the gesture's `velocity` toward `target`.
    pub fn fling(&mut self, key: AnimKey, from: f32, target: f32, velocity: f32, spec: SpringSpec) {
        self.springs
            .insert(key, Spring::with_velocity(spec, from, target, velocity));
    }

    /// 1:1 tracking during a drag: snap without animation.
    pub fn set(&mut self, key: AnimKey, value: f32) {
        self.springs
            .entry(key)
            .or_insert_with(|| Spring::new(springs::ui(), value))
            .snap(value);
    }

    pub fn remove(&mut self, key: AnimKey) {
        self.springs.remove(&key);
    }

    pub fn is_animating(&self) -> bool {
        self.springs.values().any(|s| !s.is_settled())
    }

    /// Advances every spring; returns whether any is still moving.
    pub fn tick(&mut self, dt: f32) -> bool {
        let policy = self.policy;
        let mut active = false;
        for spring in self.springs.values_mut() {
            if !spring.is_settled() {
                spring.step_with_policy(dt, policy);
                active |= !spring.is_settled();
            }
        }
        active
    }
}

/// Apple rubber band: progressive resistance past a boundary.
pub fn rubber_band(overshoot: f32, dimension: f32, constant: f32) -> f32 {
    if dimension <= 0.0 {
        return 0.0;
    }
    (overshoot * dimension * constant) / (dimension + constant * overshoot.abs())
}

/// Clamps `value` into `[min, max]` with rubber-banded overflow.
pub fn rubber_band_clamp(value: f32, min: f32, max: f32, dimension: f32) -> f32 {
    if value < min {
        min + rubber_band(value - min, dimension, 0.55)
    } else if value > max {
        max + rubber_band(value - max, dimension, 0.55)
    } else {
        value
    }
}

/// Momentum projection (px) for a release velocity in px/s. `rate` ≈ 0.998 normal, 0.99 snappy.
pub fn project(velocity: f32, rate: f32) -> f32 {
    (velocity / 1000.0) * rate / (1.0 - rate)
}

/// Snap point nearest to `value` (e.g. the projected endpoint of a flick).
pub fn nearest_snap(value: f32, points: &[f32]) -> Option<f32> {
    points
        .iter()
        .copied()
        .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_clock_retargets_from_presentation_value() {
        let mut clock = SpringClock::new();
        let k = AnimKey(1);
        clock.set(k, 0.0);
        clock.animate_to(k, 100.0, springs::panel());
        for _ in 0..5 {
            clock.tick(1.0 / 60.0);
        }
        let mid = clock.get(k).unwrap();
        assert!(mid > 0.0 && mid < 100.0);
        clock.animate_to(k, 0.0, springs::panel());
        assert_eq!(clock.get(k).unwrap(), mid, "retarget must not jump");
        for _ in 0..240 {
            clock.tick(1.0 / 60.0);
        }
        assert!(!clock.is_animating());
        assert!(clock.get(k).unwrap().abs() < 0.01);
    }

    #[test]
    fn rubber_band_resists_and_projection_matches_apple() {
        assert!(rubber_band_clamp(150.0, 0.0, 100.0, 300.0) < 150.0);
        assert!(rubber_band_clamp(150.0, 0.0, 100.0, 300.0) > 100.0);
        assert_eq!(rubber_band_clamp(50.0, 0.0, 100.0, 300.0), 50.0);
        assert!((project(1000.0, 0.998) - 499.0).abs() < 0.5);
        assert_eq!(nearest_snap(330.0, &[0.0, 272.0, 420.0]), Some(272.0));
    }
}
