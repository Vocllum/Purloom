use crate::{
    dynamics::{finite, flush_tiny},
    DelayLine,
};

/// Schroeder allpass: H(z) = (z^-D - g) / (1 - g z^-D).
#[derive(Clone, Debug, PartialEq)]
pub struct Allpass {
    line: DelayLine,
    feedback: f32,
    delay: usize,
}

impl Allpass {
    pub fn new(max_delay_samples: usize) -> Self {
        Self {
            line: DelayLine::new(max_delay_samples),
            feedback: 0.0,
            delay: 1,
        }
    }
    /// Integer delay in samples (minimum one); feedback is clamped to -0.999..=0.999.
    pub fn set(&mut self, delay_samples: usize, feedback: f32) {
        self.delay = delay_samples.clamp(1, self.line.max_delay() as usize);
        self.feedback = finite(feedback, 0.0).clamp(-0.999, 0.999);
    }
    pub fn reset(&mut self) {
        self.line.clear();
    }
    pub fn process(&mut self, input: f32) -> f32 {
        let input = finite(input, 0.0);
        let delayed = self.line.read(self.delay as f32 - 1.0);
        let output = finite(delayed - self.feedback * input, 0.0);
        self.line
            .push(flush_tiny(finite(input + self.feedback * output, 0.0)));
        output
    }
}
