use std::f32::consts::TAU;

use super::{Clock, Phase, Polarity, Rate, Tick};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoWave {
    Sine,
    Triangle,
    SawUp,
    SawDown,
    Square,
}

impl LfoWave {
    fn value(self, t: f32) -> f32 {
        match self {
            Self::Sine => (t * TAU).sin(),
            Self::Triangle => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
            Self::SawUp => 2.0 * t - 1.0,
            Self::SawDown => 1.0 - 2.0 * t,
            Self::Square => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LfoSource {
    clock: Clock,
    wave: LfoWave,
    polarity: Polarity,
    offset: f32,
    retrigger: bool,
    output: f32,
}

impl LfoSource {
    /// A sample rate that is not finite and positive counts as 48 kHz.
    pub fn new(sample_rate: f32) -> Self {
        let mut lfo = Self {
            clock: Clock::new(sample_rate),
            wave: LfoWave::Sine,
            polarity: Polarity::Bipolar,
            offset: 0.0,
            retrigger: true,
            output: 0.0,
        };
        lfo.refresh();
        lfo
    }

    pub fn wave(&self) -> LfoWave {
        self.wave
    }

    pub fn rate(&self) -> Rate {
        self.clock.rate()
    }

    pub fn polarity(&self) -> Polarity {
        self.polarity
    }

    pub fn phase_offset(&self) -> f32 {
        self.offset
    }

    pub fn retrigger(&self) -> bool {
        self.retrigger
    }

    pub fn output(&self) -> f32 {
        self.output
    }

    pub fn set_wave(&mut self, wave: LfoWave) {
        self.wave = wave;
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

    pub fn set_phase_offset(&mut self, turns: f32) {
        if turns.is_finite() {
            let wrapped = f64::from(turns).rem_euclid(1.0) as f32;
            self.offset = if wrapped < 1.0 { wrapped } else { 0.0 };
            self.refresh();
        }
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
        self.clock.advance(tick);
        self.refresh();
        self.output
    }

    pub fn reset(&mut self) {
        self.clock.reset();
        self.refresh();
    }

    fn refresh(&mut self) {
        let phase = self.clock.phase();
        let shaped = Phase {
            fraction: (phase.fraction + f64::from(self.offset)).rem_euclid(1.0),
            ..phase
        };
        self.output = self
            .polarity
            .from_bipolar(self.wave.value(shaped.fraction_f32()));
    }
}
