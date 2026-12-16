use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinearSlope {
    pub from: f32,
    pub to: f32,
}

pub fn render_slope(slope: LinearSlope, offset: u32, length: u32, out: &mut [f32]) {
    let from = f64::from(finite(slope.from, 0.0));
    let to = f64::from(finite(slope.to, 0.0));
    let len = u64::from(length.max(1));
    let span = to - from;
    for (i, slot) in out.iter_mut().enumerate() {
        let step = u64::from(offset)
            .saturating_add(i as u64)
            .saturating_add(1)
            .min(len);
        let value = from + span * (step as f64 / len as f64);
        *slot = flush_tiny(finite(value as f32, 0.0));
    }
}

/// Per-sample linear ramp with f64 accumulation and denormal sanitization.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioRateRamp {
    current: f64,
    target: f64,
    step: f64,
    remaining: u32,
}

impl Default for AudioRateRamp {
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl AudioRateRamp {
    pub fn new(initial: f32) -> Self {
        let clean = f64::from(flush_tiny(finite(initial, 0.0)));
        Self {
            current: clean,
            target: clean,
            step: 0.0,
            remaining: 0,
        }
    }

    pub fn set_target(&mut self, target: f32, frames: u32) {
        let clean_target = f64::from(flush_tiny(finite(target, 0.0)));
        if frames == 0 {
            self.target = clean_target;
            self.current = clean_target;
            self.step = 0.0;
            self.remaining = 0;
            return;
        }
        self.target = clean_target;
        self.step = (clean_target - self.current) / f64::from(frames);
        self.remaining = frames;
    }

    pub fn jump(&mut self, value: f32) {
        *self = Self::new(value);
    }

    pub fn value(&self) -> f32 {
        flush_tiny(finite(self.current as f32, 0.0))
    }

    pub fn target(&self) -> f32 {
        flush_tiny(finite(self.target as f32, 0.0))
    }

    pub fn is_active(&self) -> bool {
        self.remaining > 0
    }

    pub fn next_sample(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 {
                self.target
            } else {
                self.current + self.step
            };
        }
        if !self.current.is_finite() || self.current.abs() < 1.0e-30 {
            self.current = 0.0;
        }
        flush_tiny(finite(self.current as f32, 0.0))
    }

    pub fn process_block(&mut self, out: &mut [f32]) {
        if self.remaining == 0 {
            out.fill(self.value());
            return;
        }
        for slot in out.iter_mut() {
            *slot = self.next_sample();
        }
    }
}

/// Zero-allocation one-pole exponential audio-rate smoother with denormal flush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioRateSmoother {
    state: f64,
    coeff: f64,
    time_seconds: f32,
    sample_rate: f32,
}

impl AudioRateSmoother {
    pub fn new(time_seconds: f32, sample_rate: f32, initial: f32) -> Self {
        let mut smoother = Self {
            state: f64::from(flush_tiny(finite(initial, 0.0))),
            coeff: 0.0,
            time_seconds: 0.0,
            sample_rate: 48_000.0,
        };
        smoother.set_time(time_seconds, sample_rate);
        smoother
    }

    pub fn set_time(&mut self, time_seconds: f32, sample_rate: f32) {
        let rate = validated(sample_rate);
        let time = finite(time_seconds, 0.0).max(0.0);
        self.time_seconds = time;
        self.sample_rate = rate;
        let samples = f64::from(time) * f64::from(rate);
        self.coeff = if samples > 0.0 {
            (-1.0 / samples).exp()
        } else {
            0.0
        };
    }

    pub fn reset(&mut self, value: f32) {
        self.state = f64::from(flush_tiny(finite(value, 0.0)));
    }

    pub fn value(&self) -> f32 {
        flush_tiny(finite(self.state as f32, 0.0))
    }

    #[inline]
    pub(crate) fn holds(&self, target: f32) -> bool {
        let mut probe = *self;
        let sample = probe.process_sample(target);
        probe.state.to_bits() == self.state.to_bits() && sample.to_bits() == target.to_bits()
    }

    #[cfg(test)]
    pub(crate) fn state_bits(&self) -> [u64; 4] {
        [
            self.state.to_bits(),
            self.coeff.to_bits(),
            u64::from(self.time_seconds.to_bits()),
            u64::from(self.sample_rate.to_bits()),
        ]
    }

    pub fn process_sample(&mut self, target: f32) -> f32 {
        let x = f64::from(finite(target, 0.0));
        self.state = x + (self.state - x) * self.coeff;
        if !self.state.is_finite() || self.state.abs() < 1.0e-30 {
            self.state = 0.0;
        }
        flush_tiny(finite(self.state as f32, 0.0))
    }

    pub fn process_block(&mut self, target: f32, out: &mut [f32]) {
        for slot in out.iter_mut() {
            *slot = self.process_sample(target);
        }
    }

    pub fn process_modulated(&mut self, targets: &[f32], out: &mut [f32]) {
        let frames = targets.len().min(out.len());
        for (&target, slot) in targets[..frames].iter().zip(out[..frames].iter_mut()) {
            *slot = self.process_sample(target);
        }
    }
}

pub fn cubic_hermite(y1: f32, y2: f32, m1: f32, m2: f32, t: f32) -> f32 {
    let t = f64::from(finite(t, 0.0).clamp(0.0, 1.0));
    let y1 = f64::from(finite(y1, 0.0));
    let y2 = f64::from(finite(y2, 0.0));
    let m1 = f64::from(finite(m1, 0.0));
    let m2 = f64::from(finite(m2, 0.0));
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    let value = h00 * y1 + h10 * m1 + h01 * y2 + h11 * m2;
    flush_tiny(finite(value as f32, 0.0))
}

// Catmull-Rom 4-point C1 cubic spline in Horner form.
pub fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    catmull_finite(
        finite(y0, 0.0),
        finite(y1, 0.0),
        finite(y2, 0.0),
        finite(y3, 0.0),
        finite(t, 0.0).clamp(0.0, 1.0),
    )
}

/// All four taps must be finite and t must already be in [0, 1].
#[inline]
pub(crate) fn catmull_finite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    debug_assert!(
        y0.is_finite()
            && y1.is_finite()
            && y2.is_finite()
            && y3.is_finite()
            && (0.0..=1.0).contains(&t)
    );
    let [y0, y1, y2, y3, t] = [y0, y1, y2, y3, t].map(f64::from);
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    let value = ((c3 * t + c2) * t + c1) * t + c0;
    flush_tiny(finite(value as f32, 0.0))
}

/// Streaming 4-point Catmull-Rom interpolator from block-rate control points to audio rate.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioRateCubic {
    history: [f32; 4],
}

impl AudioRateCubic {
    pub fn new(initial: f32) -> Self {
        let clean = flush_tiny(finite(initial, 0.0));
        Self {
            history: [clean; 4],
        }
    }

    pub fn reset(&mut self, value: f32) {
        let clean = flush_tiny(finite(value, 0.0));
        self.history = [clean; 4];
    }

    pub fn push_control(&mut self, next: f32) {
        let clean = flush_tiny(finite(next, 0.0));
        self.history = [self.history[1], self.history[2], self.history[3], clean];
    }

    pub fn sample_at(&self, t: f32) -> f32 {
        catmull_rom(
            self.history[0],
            self.history[1],
            self.history[2],
            self.history[3],
            t,
        )
    }

    pub fn render_slice(&self, offset: u32, length: u32, out: &mut [f32]) {
        let len = u64::from(length.max(1));
        for (i, slot) in out.iter_mut().enumerate() {
            let step = u64::from(offset)
                .saturating_add(i as u64)
                .saturating_add(1)
                .min(len);
            let t = (step as f64 / len as f64) as f32;
            *slot = self.sample_at(t);
        }
    }

    pub fn render_block(&mut self, next_control: f32, out: &mut [f32]) {
        if out.is_empty() {
            return;
        }
        self.push_control(next_control);
        self.render_slice(0, out.len() as u32, out);
    }
}
