/// Circular delay line with linear interpolation; memory is allocated once at construction.
#[derive(Clone, Debug, PartialEq)]
pub struct DelayLine {
    buffer: Vec<f32>,
    write: usize,
}

impl DelayLine {
    pub fn new(max_delay_samples: usize) -> Self {
        Self {
            buffer: vec![0.0; max_delay_samples.max(1) + 2],
            write: 0,
        }
    }

    pub fn max_delay(&self) -> f32 {
        (self.buffer.len() - 2) as f32
    }

    pub fn clear(&mut self) {
        self.buffer.fill(0.0);
    }

    pub fn push(&mut self, input: f32) {
        self.write = (self.write + 1) % self.buffer.len();
        self.buffer[self.write] = crate::dynamics::finite(input, 0.0);
    }

    /// Sample written `delay` pushes ago, clamped to 0..=max_delay.
    pub fn read(&self, delay: f32) -> f32 {
        let delay = if delay.is_nan() {
            0.0
        } else {
            delay.clamp(0.0, self.max_delay())
        };
        let whole = delay.floor();
        let fraction = delay - whole;
        let len = self.buffer.len();
        let newer = (self.write + len - whole as usize % len) % len;
        let older = (newer + len - 1) % len;
        self.buffer[newer] + (self.buffer[older] - self.buffer[newer]) * fraction
    }
}
