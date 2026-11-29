/// Both slices have the same length; state advances sample by sample, so every block partition renders the same bits.
pub trait StereoEffect: Send {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);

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
