#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SvfOutput {
    pub low: f32,
    pub band: f32,
    pub high: f32,
}

impl SvfOutput {
    pub fn notch(&self) -> f32 {
        self.low + self.high
    }
}

// Linear trapezoidal integrated state variable filter: Andrew Simper, "Linear Trapezoidal
// Integrated SVF", Cytomic technical paper, 2013 (zero-delay feedback, stable under modulation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Svf {
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
    ic1: f32,
    ic2: f32,
}

impl Default for Svf {
    fn default() -> Self {
        let mut filter = Self {
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            k: 0.0,
            ic1: 0.0,
            ic2: 0.0,
        };
        filter.set(1_000.0, std::f32::consts::FRAC_1_SQRT_2, 48_000.0);
        filter
    }
}

impl Svf {
    /// Cutoff has a 10 Hz floor when below 0.49 of the sample rate; Q is limited to 0.1..=40.
    pub fn set(&mut self, cutoff_hz: f32, q: f32, sample_rate: f32) {
        let sample_rate = crate::sample_rate::validated(sample_rate);
        let cutoff = cutoff_hz.clamp(10.0_f32.min(sample_rate * 0.49), sample_rate * 0.49);
        let g = (std::f32::consts::PI * cutoff / sample_rate).tan();
        self.k = 1.0 / q.clamp(0.1, 40.0);
        self.a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    pub fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }

    pub fn process(&mut self, input: f32) -> SvfOutput {
        let v3 = input - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        SvfOutput {
            low: v2,
            band: v1,
            high: input - self.k * v1 - v2,
        }
    }
}
