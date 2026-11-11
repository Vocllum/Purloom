use super::{Clock, Phase, Polarity, Rate, Tick};

const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

// SplitMix64: Steele, Lea and Flood, "Fast Splittable Pseudorandom Number Generators", OOPSLA 2014.
fn sequence(seed: u64, index: u64) -> f32 {
    let mut z = seed.wrapping_add(index.wrapping_add(1).wrapping_mul(GAMMA));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RandomMode {
    SampleHold,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RandomSource {
    clock: Clock,
    seed: u64,
    mode: RandomMode,
    polarity: Polarity,
    retrigger: bool,
    output: f32,
}

impl RandomSource {
    /// A sample rate that is not finite and positive counts as 48 kHz.
    pub fn new(sample_rate: f32, seed: u64) -> Self {
        let mut source = Self {
            clock: Clock::new(sample_rate),
            seed,
            mode: RandomMode::SampleHold,
            polarity: Polarity::Bipolar,
            retrigger: true,
            output: 0.0,
        };
        source.refresh();
        source
    }

    pub fn output(&self) -> f32 {
        self.output
    }

    pub fn polarity(&self) -> Polarity {
        self.polarity
    }

    pub fn mode(&self) -> RandomMode {
        self.mode
    }

    pub fn rate(&self) -> Rate {
        self.clock.rate()
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn retrigger(&self) -> bool {
        self.retrigger
    }

    pub fn set_mode(&mut self, mode: RandomMode) {
        self.mode = mode;
        self.refresh();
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

    pub fn set_retrigger(&mut self, retrigger: bool) {
        self.retrigger = retrigger;
    }

    pub fn set_seed(&mut self, seed: u64) {
        self.seed = seed;
        self.refresh();
    }

    pub fn gate_on(&mut self, beats: f64) {
        if self.retrigger {
            self.clock.restart(beats, 0.0);
            self.refresh();
        }
    }

    pub fn advance(&mut self, tick: Tick) -> f32 {
        self.clock.advance(tick);
        self.refresh();
        self.output
    }

    pub fn reset(&mut self) {
        self.clock.reset();
        self.refresh();
    }

    fn refresh(&mut self) {
        self.output = self.value_at(self.clock.phase());
    }

    fn value_at(&self, phase: Phase) -> f32 {
        let next = sequence(self.seed, phase.cycle.wrapping_add(1));
        let bipolar = match self.mode {
            RandomMode::SampleHold => next,
            RandomMode::Smooth => {
                let previous = sequence(self.seed, phase.cycle);
                let t = phase.fraction_f32();
                previous + (next - previous) * (t * t * (3.0 - 2.0 * t))
            }
        };
        self.polarity.from_bipolar(bipolar)
    }
}
