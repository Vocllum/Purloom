use super::{Clock, ModulatorError, Phase, Polarity, Rate, Tick, MAX_STEPS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepSource {
    clock: Clock,
    heights: [f32; MAX_STEPS],
    length: usize,
    glide: f32,
    polarity: Polarity,
    retrigger: bool,
    output: f32,
}

impl StepSource {
    /// A sample rate that is not finite and positive counts as 48 kHz; a length outside `1..=MAX_STEPS` is an error.
    pub fn new(sample_rate: f32, length: usize) -> Result<Self, ModulatorError> {
        if length == 0 || length > MAX_STEPS {
            return Err(ModulatorError::InvalidStepCount);
        }
        let mut source = Self {
            clock: Clock::new(sample_rate),
            heights: [0.0; MAX_STEPS],
            length,
            glide: 0.0,
            polarity: Polarity::Unipolar,
            retrigger: true,
            output: 0.0,
        };
        source.refresh();
        Ok(source)
    }

    pub fn output(&self) -> f32 {
        self.output
    }

    pub fn polarity(&self) -> Polarity {
        self.polarity
    }

    pub fn rate(&self) -> Rate {
        self.clock.rate()
    }

    pub fn length(&self) -> usize {
        self.length
    }

    pub fn glide(&self) -> f32 {
        self.glide
    }

    pub fn retrigger(&self) -> bool {
        self.retrigger
    }

    pub fn step(&self, index: usize) -> f32 {
        self.heights.get(index).copied().unwrap_or(0.0)
    }

    pub fn set_length(&mut self, length: usize) {
        self.length = length.clamp(1, MAX_STEPS);
        self.refresh();
    }

    pub fn set_step(&mut self, index: usize, height: f32) {
        if height.is_nan() {
            return;
        }
        if let Some(slot) = self.heights.get_mut(index) {
            *slot = height.clamp(0.0, 1.0);
            self.refresh();
        }
    }

    pub fn set_rate(&mut self, rate: Rate) {
        if !rate.is_nan() {
            self.clock.set_rate(rate);
        }
    }

    pub fn set_polarity(&mut self, polarity: Polarity) {
        self.polarity = polarity;
        self.refresh();
    }

    pub fn set_glide(&mut self, glide: f32) {
        if glide.is_nan() {
            return;
        }
        self.glide = glide.clamp(0.0, 1.0);
        self.refresh();
    }

    pub fn set_retrigger(&mut self, retrigger: bool) {
        self.retrigger = retrigger;
    }

    pub fn gate_on(&mut self, beats: f64) {
        if self.retrigger {
            self.clock.restart(beats, 0.0);
            self.refresh();
        }
    }

    pub fn advance(&mut self, tick: Tick) -> f32 {
        let phase = self.clock.advance(tick);
        self.output = self.evaluate(phase);
        self.output
    }

    pub fn reset(&mut self) {
        self.clock.reset();
        self.refresh();
    }

    fn refresh(&mut self) {
        self.output = self.evaluate(self.clock.phase());
    }

    fn evaluate(&self, phase: Phase) -> f32 {
        let current = (phase.cycle as i64).rem_euclid(self.length as i64) as usize;
        let height = if self.glide > 0.0 {
            let previous = (current + self.length - 1) % self.length;
            let ramp = (phase.fraction / f64::from(self.glide)).min(1.0) as f32;
            let from = self.heights[previous];
            from + (self.heights[current] - from) * ramp
        } else {
            self.heights[current]
        };
        self.polarity.from_unit(height)
    }
}
