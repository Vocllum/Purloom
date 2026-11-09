use purloom_dsp::sample_rate::validated;
use purloom_dsp::{Adsr, AdsrStage};

use super::{Polarity, Tick};

const MAX_SECONDS: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdsrSource {
    sample_rate: f32,
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    envelope: Adsr,
    output: f32,
}

fn seconds(value: f32) -> Option<f32> {
    (!value.is_nan()).then(|| value.clamp(0.0, MAX_SECONDS))
}

impl AdsrSource {
    /// A sample rate that is not finite and positive counts as 48 kHz.
    pub fn new(sample_rate: f32) -> Self {
        let mut source = Self {
            sample_rate: validated(sample_rate),
            attack: 0.005,
            decay: 0.1,
            sustain: 0.7,
            release: 0.2,
            envelope: Adsr::default(),
            output: 0.0,
        };
        source.apply();
        source
    }

    pub fn attack(&self) -> f32 {
        self.attack
    }

    pub fn decay(&self) -> f32 {
        self.decay
    }

    pub fn sustain(&self) -> f32 {
        self.sustain
    }

    pub fn release(&self) -> f32 {
        self.release
    }

    pub fn set_attack(&mut self, value: f32) {
        if let Some(value) = seconds(value) {
            self.attack = value;
            self.apply();
        }
    }

    pub fn set_decay(&mut self, value: f32) {
        if let Some(value) = seconds(value) {
            self.decay = value;
            self.apply();
        }
    }

    pub fn set_sustain(&mut self, level: f32) {
        if !level.is_nan() {
            self.sustain = level.clamp(0.0, 1.0);
            self.apply();
        }
    }

    pub fn set_release(&mut self, value: f32) {
        if let Some(value) = seconds(value) {
            self.release = value;
            self.apply();
        }
    }

    pub fn gate_on(&mut self) {
        self.envelope.gate_on();
    }

    pub fn gate_off(&mut self) {
        self.envelope.gate_off();
    }

    pub fn stage(&self) -> AdsrStage {
        self.envelope.stage()
    }

    pub fn is_active(&self) -> bool {
        self.envelope.is_active()
    }

    pub fn polarity(&self) -> Polarity {
        Polarity::Unipolar
    }

    pub fn output(&self) -> f32 {
        self.output
    }

    pub fn reset(&mut self) {
        self.envelope.reset();
        self.output = 0.0;
    }

    pub fn advance(&mut self, tick: Tick) -> f32 {
        // Real-time: stops at the first sample that leaves the envelope state unchanged, so work is bounded by the stage lengths.
        for _ in 0..tick.frames {
            let before = self.envelope;
            self.envelope.next_level();
            if self.envelope == before {
                break;
            }
        }
        self.output = Polarity::Unipolar.clamp(self.envelope.level());
        self.output
    }

    fn apply(&mut self) {
        self.envelope.set(
            self.attack,
            self.decay,
            self.sustain,
            self.release,
            self.sample_rate,
        );
    }
}
