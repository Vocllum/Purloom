use crate::dynamics::finite;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiquadCoefficients {
    numerator: [f64; 3],
    denominator: [f64; 2],
}

impl Default for BiquadCoefficients {
    fn default() -> Self {
        Self {
            numerator: [1.0, 0.0, 0.0],
            denominator: [0.0, 0.0],
        }
    }
}

impl BiquadCoefficients {
    /// Normalized denominator is 1 + a1 z^-1 + a2 z^-2; unstable or nonfinite values return None.
    pub fn new(numerator: [f64; 3], denominator: [f64; 2]) -> Option<Self> {
        let [a1, a2] = denominator;
        if !numerator
            .iter()
            .chain(denominator.iter())
            .all(|x| x.is_finite())
            || a2.abs() >= 1.0
            || 1.0 + a1 + a2 <= 0.0
            || 1.0 - a1 + a2 <= 0.0
        {
            return None;
        }
        Some(Self {
            numerator,
            denominator,
        })
    }

    /// RBJ Audio EQ Cookbook peaking coefficients; invalid/unrepresentable results fall back to unity.
    pub fn peaking(frequency: f32, q: f32, gain_db: f32, sample_rate: f32) -> Self {
        let rate = f64::from(crate::sample_rate::validated(sample_rate));
        let frequency =
            f64::from(finite(frequency, 1_000.0)).clamp(10.0_f64.min(0.49 * rate), 0.49 * rate);
        let q = f64::from(finite(q, 0.707).clamp(0.1, 40.0));
        let a = 10f64.powf(f64::from(finite(gain_db, 0.0).clamp(-120.0, 120.0)) / 40.0);
        let (sin, cos) = (std::f64::consts::TAU * frequency / rate).sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        Self::new(
            [
                (1.0 + alpha * a) / a0,
                -2.0 * cos / a0,
                (1.0 - alpha * a) / a0,
            ],
            [-2.0 * cos / a0, (1.0 - alpha / a) / a0],
        )
        .unwrap_or_default()
    }

    /// Blends two sections: `t = 0` gives `self` and `t = 1` gives `other`, both exactly.
    pub fn lerp(self, other: Self, t: f64) -> Self {
        let blend = |from: f64, to: f64| from * (1.0 - t) + to * t;
        Self {
            numerator: [
                blend(self.numerator[0], other.numerator[0]),
                blend(self.numerator[1], other.numerator[1]),
                blend(self.numerator[2], other.numerator[2]),
            ],
            denominator: [
                blend(self.denominator[0], other.denominator[0]),
                blend(self.denominator[1], other.denominator[1]),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Biquad {
    coefficients: BiquadCoefficients,
    inputs: [f64; 2],
    outputs: [f64; 2],
}

impl Biquad {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_coefficients(&mut self, coefficients: BiquadCoefficients) {
        self.coefficients = coefficients;
    }
    pub fn reset(&mut self) {
        self.inputs = [0.0; 2];
        self.outputs = [0.0; 2];
    }
    pub fn process(&mut self, input: f32) -> f32 {
        self.process_with_coefficients(input, self.coefficients)
    }
    pub(crate) fn process_with_coefficients(
        &mut self,
        input: f32,
        coefficients: BiquadCoefficients,
    ) -> f32 {
        let input = f64::from(finite(input, 0.0));
        let [b0, b1, b2] = coefficients.numerator;
        let [a1, a2] = coefficients.denominator;
        let computed = b0 * input + b1 * self.inputs[0] + b2 * self.inputs[1]
            - a1 * self.outputs[0]
            - a2 * self.outputs[1];
        let (output, audio) = match computed as f32 {
            rounded if rounded.is_finite() => (computed, rounded),
            _ => (0.0, 0.0),
        };
        self.inputs = [input, self.inputs[0]];
        self.outputs = [output, self.outputs[0]];
        audio
    }
}
