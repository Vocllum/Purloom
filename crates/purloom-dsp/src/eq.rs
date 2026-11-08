/// One peaking equaliser section from the Audio EQ Cookbook (Robert Bristow-Johnson).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeakingEq {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl PeakingEq {
    pub fn new() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    pub fn set(&mut self, frequency: f32, q: f32, gain_db: f32, sample_rate: f32) {
        let sample_rate = sample_rate.max(1.0);
        let frequency = if frequency.is_finite() {
            frequency.clamp(10.0, 0.49 * sample_rate)
        } else {
            1_000.0
        };
        let q = if q.is_finite() {
            q.clamp(0.1, 40.0)
        } else {
            0.707
        };
        let gain_db = if gain_db.is_finite() { gain_db } else { 0.0 };
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * frequency / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos;
        let a2 = 1.0 - alpha / a;
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let input = if input.is_finite() { input } else { 0.0 };
        let output = self.b0 * input + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = input;
        self.y2 = self.y1;
        self.y1 = if output.is_finite() { output } else { 0.0 };
        self.y1
    }
}

impl Default for PeakingEq {
    fn default() -> Self {
        Self::new()
    }
}
