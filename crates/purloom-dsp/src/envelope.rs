const DECAY_RATIO: f32 = 0.001;
const SILENT: f32 = 1e-5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdsrStage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// Linear attack, then exponential decay and release that cover 60 dB in their set times.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adsr {
    stage: AdsrStage,
    level: f32,
    excess: f32,
    // f64: an f32 running sum drifts and then stalls over a long attack (30 s at 384 kHz ran 21 % late).
    attack_position: f64,
    attack_step: f64,
    decay_coefficient: f32,
    sustain: f32,
    release_coefficient: f32,
}

fn coefficient(seconds: f32, sample_rate: f32) -> f32 {
    let samples = seconds * sample_rate;
    if samples >= 1.0 {
        DECAY_RATIO.powf(1.0 / samples)
    } else {
        0.0
    }
}

impl Default for Adsr {
    fn default() -> Self {
        let mut envelope = Self {
            stage: AdsrStage::Idle,
            level: 0.0,
            excess: 0.0,
            attack_position: 0.0,
            attack_step: 1.0,
            decay_coefficient: 0.0,
            sustain: 1.0,
            release_coefficient: 0.0,
        };
        envelope.set(0.005, 0.1, 0.7, 0.2, 48_000.0);
        envelope
    }
}

impl Adsr {
    /// Times in seconds; sustain is a level in 0..=1.
    pub fn set(&mut self, attack: f32, decay: f32, sustain: f32, release: f32, sample_rate: f32) {
        let attack_samples = f64::from(attack.max(0.0)) * f64::from(sample_rate);
        self.attack_step = if attack_samples >= 1.0 {
            1.0 / attack_samples
        } else {
            1.0
        };
        self.decay_coefficient = coefficient(decay, sample_rate);
        let previous = self.sustain;
        self.sustain = sustain.clamp(0.0, 1.0);
        self.release_coefficient = coefficient(release, sample_rate);
        if self.stage == AdsrStage::Decay {
            self.excess += previous - self.sustain;
        }
    }

    /// Starts the attack from the current level, so retriggering does not click.
    pub fn gate_on(&mut self) {
        if self.stage != AdsrStage::Attack {
            self.attack_position = f64::from(self.level);
        }
        self.stage = AdsrStage::Attack;
        self.excess = 0.0;
    }

    pub fn gate_off(&mut self) {
        if self.stage != AdsrStage::Idle {
            self.stage = AdsrStage::Release;
            self.excess = 0.0;
        }
    }

    pub fn reset(&mut self) {
        self.stage = AdsrStage::Idle;
        self.level = 0.0;
        self.excess = 0.0;
        self.attack_position = 0.0;
    }

    pub fn stage(&self) -> AdsrStage {
        self.stage
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn is_active(&self) -> bool {
        self.stage != AdsrStage::Idle
    }

    pub fn next_level(&mut self) -> f32 {
        match self.stage {
            AdsrStage::Idle => {}
            AdsrStage::Attack => {
                self.attack_position += self.attack_step;
                if self.attack_position >= 1.0 {
                    self.level = 1.0;
                    self.excess = 1.0 - self.sustain;
                    self.stage = AdsrStage::Decay;
                } else {
                    self.level = self.attack_position as f32;
                }
            }
            AdsrStage::Decay => {
                self.excess *= self.decay_coefficient;
                self.level = self.sustain + self.excess;
                if self.excess.abs() <= DECAY_RATIO * (1.0 - self.sustain) + SILENT {
                    self.level = self.sustain;
                    self.excess = 0.0;
                    self.stage = AdsrStage::Sustain;
                }
            }
            AdsrStage::Sustain => self.level = self.sustain,
            AdsrStage::Release => {
                self.level *= self.release_coefficient;
                if self.level <= SILENT {
                    self.level = 0.0;
                    self.stage = AdsrStage::Idle;
                }
            }
        }
        self.level
    }
}
