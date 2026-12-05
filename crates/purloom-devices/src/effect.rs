use crate::Slope;

/// The slopes of every parameter in definition order and where a segment sits inside its period.
#[derive(Clone, Copy, Debug)]
pub struct ParamRamp<'a> {
    pub slopes: &'a [Slope],
    pub offset: u32,
    pub length: u32,
}

impl ParamRamp<'_> {
    pub fn is_flat(&self) -> bool {
        self.slopes
            .iter()
            .all(|slope| slope.from.to_bits() == slope.to.to_bits())
    }

    /// The part of the period that has passed after sample `i` of the segment; the last sample is exactly 1.
    pub fn fraction(&self, i: usize) -> f64 {
        let length = u64::from(self.length.max(1));
        let step = u64::from(self.offset)
            .saturating_add(i as u64)
            .saturating_add(1)
            .min(length);
        step as f64 / length as f64
    }
}

/// Both slices have the same length; state advances sample by sample, so every block partition renders the same bits.
pub trait StereoEffect: Send {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);

    /// Processes stereo audio with an optional external sidechain detector signal (RT-safe, zero alloc).
    fn process_with_sidechain(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        _sidechain: Option<(&[f32], &[f32])>,
    ) {
        self.process(left, right);
    }

    /// Processes like `process_with_sidechain` while each parameter moves from the `from` to the `to` of its slope.
    fn process_ramped(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        sidechain: Option<(&[f32], &[f32])>,
        _ramp: &ParamRamp<'_>,
    ) {
        self.process_with_sidechain(left, right, sidechain);
    }

    /// Instantaneous positive gain reduction in dB for dynamics processors (`None` for non-dynamics).
    fn gain_reduction_db(&self) -> Option<f32> {
        None
    }

    /// Frames after the input ends until the output stays below -120 dB.
    fn tail_frames(&self) -> u64 {
        0
    }

    /// Intrinsic processing lookahead latency in samples.
    fn latency_samples(&self) -> u32 {
        0
    }

    /// Applies actual parameter values in definition order; coefficients change, state is kept.
    fn set_params(&mut self, _actual: &[f32]) {}

    fn set_tempo_bpm(&mut self, _bpm: f64) {}

    /// The default swaps the whole effect with `previous`.
    fn adopt_memory(&mut self, previous: &mut Self)
    where
        Self: Sized,
    {
        std::mem::swap(self, previous);
    }
}
