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
    phase: u32,
    increment: u32,
    seed: u64,
    state: u64,
    previous: f32,
    current: f32,
}

const PHASE_SCALE: f64 = 4_294_967_296.0;
const RANDOM_STEP: u64 = 0x9E37_79B9_7F4A_7C15;

// SplitMix64: Steele, Lea and Flood, "Fast Splittable Pseudorandom Number Generators", OOPSLA 2014.
fn split_mix(state: &mut u64) -> f32 {
    *state = state.wrapping_add(RANDOM_STEP);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
}

impl Lfo {
    pub fn new(seed: u64) -> Self {
        let mut lfo = Self {
            phase: 0,
            increment: 0,
            seed,
            state: seed,
            previous: 0.0,
            current: 0.0,
        };
        lfo.retrigger(0.0);
        lfo
    }

    /// Invalid rates stop the oscillator; finite positive rates are limited to half the sample rate.
    pub fn set_rate(&mut self, hz: f32, sample_rate: f32) {
        self.increment =
            if hz.is_finite() && sample_rate.is_finite() && hz > 0.0 && sample_rate > 0.0 {
                ((f64::from(hz) / f64::from(sample_rate)).min(0.5) * PHASE_SCALE).round() as u32
            } else {
                0
            };
    }

    /// Wraps finite phases, resets non-finite phases to zero, and replays the seeded random sequence.
    pub fn retrigger(&mut self, phase: f32) {
        self.phase = if phase.is_finite() {
            (f64::from(phase).rem_euclid(1.0) * PHASE_SCALE).round() as u64 as u32
        } else {
            0
        };
        self.state = self.seed;
        self.previous = split_mix(&mut self.state);
        self.current = split_mix(&mut self.state);
    }

    pub fn phase(&self) -> f32 {
        ((f64::from(self.phase) / PHASE_SCALE) as f32).min(f32::from_bits(1.0f32.to_bits() - 1))
    }

    /// Value at the current phase without advancing.
    pub fn value(&self, shape: LfoShape) -> f32 {
        let t = self.phase();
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
        // Real-time: integer phase and SplitMix64 state jumps keep work constant for every frame count.
        let advanced = u64::from(self.phase) + u64::from(self.increment) * u64::from(frames);
        self.phase = advanced as u32;
        let cycles = advanced >> 32;
        if cycles > 0 {
            if cycles == 1 {
                self.previous = self.current;
            } else {
                self.state = self
                    .state
                    .wrapping_add(RANDOM_STEP.wrapping_mul(cycles - 2));
                self.previous = split_mix(&mut self.state);
            }
            self.current = split_mix(&mut self.state);
        }
        self.value(shape)
    }
}
