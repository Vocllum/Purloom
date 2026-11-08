//! Feed-forward peak compressor with 60 dB attack/release settle times.

const SETTLE_RATIO: f32 = 0.001;

/// Peak detector into a gain computer; makeup is linear amplitude.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Compressor {
    threshold: f32,
    ratio: f32,
    attack_coefficient: f32,
    release_coefficient: f32,
    makeup: f32,
    envelope: f32,
    gain: f32,
}

impl Compressor {
    pub fn new() -> Self {
        let mut compressor = Self {
            threshold: 1.0,
            ratio: 1.0,
            attack_coefficient: 0.0,
            release_coefficient: 0.0,
            makeup: 1.0,
            envelope: 0.0,
            gain: 1.0,
        };
        compressor.set(0.0, 1.0, 0.01, 0.1, 0.0, 48_000.0);
        compressor
    }

    /// Threshold and makeup in dBFS, ratio >= 1, attack/release in seconds.
    pub fn set(
        &mut self,
        threshold_db: f32,
        ratio: f32,
        attack: f32,
        release: f32,
        makeup_db: f32,
        sample_rate: f32,
    ) {
        let sample_rate = sample_rate.max(1.0);
        let threshold_db = if threshold_db.is_finite() {
            threshold_db
        } else {
            0.0
        };
        let makeup_db = if makeup_db.is_finite() {
            makeup_db
        } else {
            0.0
        };
        let ratio = if ratio.is_finite() {
            ratio.max(1.0)
        } else {
            1.0
        };
        let attack = if attack.is_finite() {
            attack.max(0.0)
        } else {
            0.0
        };
        let release = if release.is_finite() {
            release.max(0.0)
        } else {
            0.0
        };
        self.threshold = 10f32.powf(threshold_db / 20.0);
        self.ratio = ratio;
        self.attack_coefficient = coefficient(attack, sample_rate);
        self.release_coefficient = coefficient(release, sample_rate);
        self.makeup = 10f32.powf(makeup_db / 20.0);
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = 1.0;
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let input = if input.is_finite() { input } else { 0.0 };
        let level = input.abs();
        let coefficient = if level > self.envelope {
            self.attack_coefficient
        } else {
            self.release_coefficient
        };
        self.envelope = if coefficient <= 0.0 {
            level
        } else {
            coefficient * self.envelope + (1.0 - coefficient) * level
        };

        let desired = if self.envelope <= self.threshold || self.threshold <= 0.0 {
            1.0
        } else {
            let over = self.envelope / self.threshold;
            over.powf(1.0 / self.ratio - 1.0)
        };
        self.gain = desired;
        let output = input * self.gain * self.makeup;
        if output.is_finite() {
            output
        } else {
            0.0
        }
    }
}

fn coefficient(seconds: f32, sample_rate: f32) -> f32 {
    let samples = seconds * sample_rate;
    if samples >= 1.0 {
        SETTLE_RATIO.powf(1.0 / samples)
    } else {
        0.0
    }
}

impl Default for Compressor {
    fn default() -> Self {
        Self::new()
    }
}
