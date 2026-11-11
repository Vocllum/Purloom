use crate::{apply_gain, GainComputer, PeakFollower};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Compressor {
    follower: PeakFollower,
    gain: GainComputer,
}

impl Compressor {
    pub fn new() -> Self {
        let mut compressor = Self {
            follower: PeakFollower::new(),
            gain: GainComputer::new(),
        };
        compressor.set(0.0, 1.0, 0.01, 0.1, 0.0, 48_000.0);
        compressor
    }

    /// Threshold is dBFS, makeup is dB; attack/release are seconds to settle 60 dB.
    pub fn set(
        &mut self,
        threshold_db: f32,
        ratio: f32,
        attack: f32,
        release: f32,
        makeup_db: f32,
        sample_rate: f32,
    ) {
        self.follower.set(attack, release, sample_rate);
        self.gain.set(threshold_db, ratio, makeup_db);
    }
    pub fn reset(&mut self) {
        self.follower.reset();
    }
    pub fn process(&mut self, input: f32) -> f32 {
        apply_gain(input, self.gain.process(self.follower.process(input)))
    }
}

impl Default for Compressor {
    fn default() -> Self {
        Self::new()
    }
}
