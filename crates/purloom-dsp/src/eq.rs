use crate::{Biquad, BiquadCoefficients};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PeakingEq {
    section: Biquad,
}

impl PeakingEq {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&mut self, frequency: f32, q: f32, gain_db: f32, sample_rate: f32) {
        self.section.set_coefficients(BiquadCoefficients::peaking(
            frequency,
            q,
            gain_db,
            sample_rate,
        ));
    }
    pub fn set_coefficients(&mut self, coefficients: BiquadCoefficients) {
        self.section.set_coefficients(coefficients);
    }
    pub fn reset(&mut self) {
        self.section.reset();
    }
    pub fn process(&mut self, input: f32) -> f32 {
        self.section.process(input)
    }
    /// Advances the filter history using coefficients for this sample only.
    pub fn process_with_coefficients(
        &mut self,
        input: f32,
        coefficients: BiquadCoefficients,
    ) -> f32 {
        self.section.process_with_coefficients(input, coefficients)
    }
}
