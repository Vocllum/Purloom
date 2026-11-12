/// Both slices have the same length; state advances sample by sample, so every block partition renders the same bits.
pub trait StereoEffect: Send {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);

    /// Frames after the input ends until the output stays below -120 dB.
    fn tail_frames(&self) -> u64 {
        0
    }
}
