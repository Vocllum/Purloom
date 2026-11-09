use purloom_dsp::sample_rate::validated;

use super::Tick;

const TURN: f64 = 4_294_967_296.0;
const LOW_MASK: u64 = 0xFFFF_FFFF;
const MAX_POSITION: f64 = 4_503_599_627_370_496.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rate {
    Hz(f32),
    Beats(f32),
}

impl Rate {
    pub fn is_nan(self) -> bool {
        let (Self::Hz(value) | Self::Beats(value)) = self;
        value.is_nan()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phase {
    pub cycle: u64,
    pub fraction: f64,
}

impl Phase {
    pub fn fraction_f32(self) -> f32 {
        (self.fraction as f32).min(f32::from_bits(1.0f32.to_bits() - 1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    sample_rate: f32,
    rate: Rate,
    increment: u64,
    turns: u64,
    origin: f64,
    phase: Phase,
}

impl Clock {
    /// A sample rate that is not finite and positive counts as 48 kHz.
    pub fn new(sample_rate: f32) -> Self {
        let mut clock = Self {
            sample_rate: validated(sample_rate),
            rate: Rate::Hz(0.0),
            increment: 0,
            turns: 0,
            origin: 0.0,
            phase: Phase {
                cycle: 0,
                fraction: 0.0,
            },
        };
        clock.set_rate(Rate::Hz(1.0));
        clock
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn rate(&self) -> Rate {
        self.rate
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn set_rate(&mut self, rate: Rate) {
        self.increment = match rate {
            Rate::Hz(hz) if hz.is_finite() && hz > 0.0 => {
                ((f64::from(hz) / f64::from(self.sample_rate)).min(0.5) * TURN).round() as u64
            }
            _ => 0,
        };
        self.rate = rate;
    }

    pub fn reset(&mut self) {
        self.turns = 0;
        self.origin = 0.0;
        self.phase = Phase {
            cycle: 0,
            fraction: 0.0,
        };
    }

    pub fn restart(&mut self, beats: f64, start: f64) {
        let start = if start.is_finite() {
            start.rem_euclid(1.0)
        } else {
            0.0
        };
        self.turns = ((start * TURN).round() as u64).min(LOW_MASK);
        let beats = if beats.is_finite() { beats } else { 0.0 };
        self.origin = match self.rate {
            Rate::Beats(period) if period.is_finite() && period > 0.0 => {
                beats - start * f64::from(period)
            }
            _ => 0.0,
        };
        self.phase = match self.rate {
            Rate::Beats(period) if period.is_finite() && period > 0.0 => {
                self.locate(beats, f64::from(period))
            }
            _ => self.free_phase(),
        };
    }

    pub fn advance(&mut self, tick: Tick) -> Phase {
        match self.rate {
            Rate::Hz(_) => {
                // Real-time: integer arithmetic keeps the work constant for every frame count.
                self.turns = self
                    .turns
                    .wrapping_add(u64::from(tick.frames) * self.increment);
                self.phase = self.free_phase();
            }
            Rate::Beats(period) if period.is_finite() && period > 0.0 => {
                self.phase = self.locate(tick.beats, f64::from(period));
            }
            Rate::Beats(_) => {}
        }
        self.phase
    }

    fn free_phase(&self) -> Phase {
        Phase {
            cycle: self.turns >> 32,
            fraction: (self.turns & LOW_MASK) as f64 / TURN,
        }
    }

    fn locate(&self, beats: f64, period: f64) -> Phase {
        let beats = if beats.is_finite() { beats } else { 0.0 };
        let position = ((beats - self.origin) / period).clamp(-MAX_POSITION, MAX_POSITION);
        let whole = position.floor();
        let mut fraction = position - whole;
        let mut cycle = whole as i64;
        if fraction >= 1.0 {
            fraction = 0.0;
            cycle += 1;
        }
        Phase {
            cycle: cycle as u64,
            fraction,
        }
    }
}
