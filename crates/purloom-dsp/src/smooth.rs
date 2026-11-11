/// Linear move to a target over a fixed number of samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ramp {
    current: f32,
    target: f32,
    step: f32,
    remaining: u32,
}

impl Ramp {
    pub fn new(value: f32) -> Self {
        Self {
            current: value,
            target: value,
            step: 0.0,
            remaining: 0,
        }
    }

    pub fn set_target(&mut self, target: f32, frames: u32) {
        if frames == 0 {
            self.jump(target);
            return;
        }
        self.target = target;
        self.step = (target - self.current) / frames as f32;
        self.remaining = frames;
    }

    pub fn jump(&mut self, value: f32) {
        *self = Self::new(value);
    }

    pub fn value(&self) -> f32 {
        self.current
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn next_value(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 {
                self.target
            } else {
                self.current + self.step
            };
        }
        self.current
    }
}

/// One-pole low-pass smoother; reaches about 63 % of a step after `time` seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnePole {
    state: f32,
    coefficient: f32,
}

impl OnePole {
    pub fn new(time: f32, sample_rate: f32, initial: f32) -> Self {
        let sample_rate = crate::sample_rate::validated(sample_rate);
        let samples = time * sample_rate;
        let coefficient = if samples > 0.0 {
            (-1.0 / samples).exp()
        } else {
            0.0
        };
        Self {
            state: initial,
            coefficient,
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        self.state = input + (self.state - input) * self.coefficient;
        self.state
    }

    pub fn value(&self) -> f32 {
        self.state
    }
}
