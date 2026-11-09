use crate::{
    dynamics::{finite, flush_tiny},
    DelayLine,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Comb {
    line: DelayLine,
    filtered: f32,
    feedback: f32,
    damping: f32,
    delay: f32,
}

impl Comb {
    pub fn new(max_delay_samples: usize) -> Self {
        Self {
            line: DelayLine::new(max_delay_samples),
            filtered: 0.0,
            feedback: 0.0,
            damping: 0.0,
            delay: 1.0,
        }
    }
    /// Delay in samples (minimum one); damping is the one-pole coefficient, feedback is clamped below unity.
    pub fn set(&mut self, delay_samples: f32, feedback: f32, damping: f32) {
        self.delay = finite(delay_samples, 1.0).clamp(1.0, self.line.max_delay());
        self.feedback = finite(feedback, 0.0).clamp(-0.999, 0.999);
        self.damping = finite(damping, 0.0).clamp(0.0, 0.999);
    }
    pub fn reset(&mut self) {
        self.line.clear();
        self.filtered = 0.0;
    }
    pub fn process(&mut self, input: f32) -> f32 {
        let delayed = finite(self.line.read(self.delay - 1.0), 0.0);
        self.filtered = flush_tiny(finite(
            delayed + (self.filtered - delayed) * self.damping,
            0.0,
        ));
        self.line.push(flush_tiny(finite(
            finite(input, 0.0) + self.filtered * self.feedback,
            0.0,
        )));
        delayed
    }
}
