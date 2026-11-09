use purloom_dsp::sample_rate::validated;

use super::Polarity;

const MAX_TIME: f32 = 10.0;
const MAX_GAIN: f32 = 16.0;
const FLUSH_BELOW: f64 = 1.0e-12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FollowerSource {
    sample_rate: f32,
    attack: f32,
    release: f32,
    gain: f32,
    attack_coefficient: f64,
    release_coefficient: f64,
    envelope: f64,
}

impl FollowerSource {
    /// A sample rate that is not finite and positive counts as 48 kHz.
    pub fn new(sample_rate: f32) -> Self {
        let sample_rate = validated(sample_rate);
        let attack = 0.01;
        let release = 0.1;
        Self {
            sample_rate,
            attack,
            release,
            gain: 1.0,
            attack_coefficient: coefficient(attack, sample_rate),
            release_coefficient: coefficient(release, sample_rate),
            envelope: 0.0,
        }
    }

    pub fn attack(&self) -> f32 {
        self.attack
    }

    pub fn release(&self) -> f32 {
        self.release
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn polarity(&self) -> Polarity {
        Polarity::Unipolar
    }

    pub fn output(&self) -> f32 {
        Polarity::Unipolar.clamp(self.envelope as f32)
    }

    pub fn set_attack(&mut self, seconds: f32) {
        if !seconds.is_nan() {
            self.attack = seconds.clamp(0.0, MAX_TIME);
            self.attack_coefficient = coefficient(self.attack, self.sample_rate);
        }
    }

    pub fn set_release(&mut self, seconds: f32) {
        if !seconds.is_nan() {
            self.release = seconds.clamp(0.0, MAX_TIME);
            self.release_coefficient = coefficient(self.release, self.sample_rate);
        }
    }

    pub fn set_gain(&mut self, gain: f32) {
        if !gain.is_nan() {
            self.gain = gain.clamp(0.0, MAX_GAIN);
        }
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
    }

    pub fn process(&mut self, block: &[f32]) -> f32 {
        let mut envelope = self.envelope;
        for &sample in block {
            let scaled = (f64::from(sample) * f64::from(self.gain)).abs();
            let level = if scaled.is_finite() { scaled } else { 0.0 };
            let coefficient = if level > envelope {
                self.attack_coefficient
            } else {
                self.release_coefficient
            };
            envelope += coefficient * (level - envelope);
            if envelope < FLUSH_BELOW {
                envelope = 0.0;
            }
        }
        self.envelope = envelope;
        self.output()
    }
}

fn coefficient(seconds: f32, sample_rate: f32) -> f64 {
    if seconds == 0.0 {
        1.0
    } else {
        1.0 - (-1.0 / (f64::from(seconds) * f64::from(sample_rate))).exp()
    }
}
