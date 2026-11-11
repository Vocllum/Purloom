#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape {
    Sine,
    Triangle,
    SawUp,
    SawDown,
    Square,
    SampleHold,
    SmoothRandom,
}

/// Bipolar low-frequency oscillator; random shapes are reproducible from the seed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lfo {
    phase: f32,
    increment: f32,
    seed: u64,
    state: u64,
    previous: f32,
    current: f32,
}

// SplitMix64: Steele, Lea and Flood, "Fast Splittable Pseudorandom Number Generators", OOPSLA 2014.
fn split_mix(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
}

impl Lfo {
    pub fn new(seed: u64) -> Self {
        let mut lfo = Self {
            phase: 0.0,
            increment: 0.0,
            seed,
            state: seed,
            previous: 0.0,
            current: 0.0,
        };
        lfo.retrigger(0.0);
        lfo
    }

    /// A non-finite or non-positive `hz` stops the oscillator; an invalid `sample_rate` counts as 48 kHz.
    pub fn set_rate(&mut self, hz: f32, sample_rate: f32) {
        let sample_rate = crate::sample_rate::validated(sample_rate);
        self.increment = if hz.is_finite() && hz > 0.0 {
            (hz / sample_rate).min(0.5)
        } else {
            0.0
        };
    }

    /// Restarts at `phase` and replays the same random sequence.
    pub fn retrigger(&mut self, phase: f32) {
        self.phase = phase.rem_euclid(1.0);
        self.state = self.seed;
        self.previous = split_mix(&mut self.state);
        self.current = split_mix(&mut self.state);
    }

    pub fn phase(&self) -> f32 {
        self.phase
    }

    /// Value at the current phase without advancing.
    pub fn value(&self, shape: LfoShape) -> f32 {
        let t = self.phase;
        match shape {
            LfoShape::Sine => (t * std::f32::consts::TAU).sin(),
            LfoShape::Triangle => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
            LfoShape::SawUp => 2.0 * t - 1.0,
            LfoShape::SawDown => 1.0 - 2.0 * t,
            LfoShape::Square => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::SampleHold => self.current,
            LfoShape::SmoothRandom => {
                let eased = t * t * (3.0 - 2.0 * t);
                self.previous + (self.current - self.previous) * eased
            }
        }
    }

    /// Advances by `frames` samples and returns the value at the new phase.
    pub fn advance(&mut self, frames: u32, shape: LfoShape) -> f32 {
        self.phase += self.increment * frames as f32;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.previous = self.current;
            self.current = split_mix(&mut self.state);
        }
        self.value(shape)
    }
}
