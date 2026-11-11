#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PeakFollower {
    attack: f32,
    release: f32,
    level: f32,
}

impl PeakFollower {
    pub fn new() -> Self {
        Self::default()
    }

    /// Times are seconds to settle 60 dB; rate is samples per second.
    pub fn set(&mut self, attack_seconds: f32, release_seconds: f32, sample_rate: f32) {
        let rate = crate::sample_rate::validated(sample_rate);
        self.attack = coefficient(attack_seconds, rate);
        self.release = coefficient(release_seconds, rate);
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
    }
    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let target = finite(input, 0.0).abs();
        let coefficient = if target > self.level {
            self.attack
        } else {
            self.release
        };
        self.level = flush_tiny(coefficient * self.level + (1.0 - coefficient) * target);
        self.level
    }
}

fn coefficient(seconds: f32, rate: f32) -> f32 {
    let samples = f64::from(finite(seconds, 0.0).max(0.0)) * f64::from(rate);
    if samples >= 1.0 {
        0.001_f64.powf(1.0 / samples) as f32
    } else {
        0.0
    }
}

pub(crate) fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

pub(crate) fn flush_tiny(value: f32) -> f32 {
    if value.abs() < 1.0e-30 {
        0.0
    } else {
        value
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainComputer {
    threshold_db: f32,
    ratio: f32,
    makeup_db: f32,
}

impl Default for GainComputer {
    fn default() -> Self {
        Self {
            threshold_db: 0.0,
            ratio: 1.0,
            makeup_db: 0.0,
        }
    }
}

impl GainComputer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hard knee; threshold is dBFS, makeup is dB, ratio is at least one.
    pub fn set(&mut self, threshold_db: f32, ratio: f32, makeup_db: f32) {
        self.threshold_db = finite(threshold_db, 0.0).clamp(-120.0, 24.0);
        self.ratio = finite(ratio, 1.0).max(1.0);
        self.makeup_db = finite(makeup_db, 0.0).clamp(-120.0, 24.0);
    }

    /// Returns linear gain, not processed audio; the input is a linear amplitude envelope.
    pub fn process(&self, envelope: f32) -> f32 {
        let level = finite(envelope, 0.0).abs();
        let reduction_db = if level > 0.0 {
            let over_db = (20.0 * level.log10() - self.threshold_db).max(0.0);
            over_db * (1.0 / self.ratio - 1.0)
        } else {
            0.0
        };
        10f32.powf((reduction_db + self.makeup_db) / 20.0)
    }
}
