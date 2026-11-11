#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waveform {
    Sine,
    Triangle,
    Saw,
    Square,
}

/// Phase-accumulating oscillator; saw and square are band-limited with PolyBLEP.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oscillator {
    phase: f32,
    increment: f32,
    pulse_width: f32,
}

impl Default for Oscillator {
    fn default() -> Self {
        Self {
            phase: 0.0,
            increment: 0.0,
            pulse_width: 0.5,
        }
    }
}

// PolyBLEP residual: Välimäki and Huovilainen, "Antialiasing Oscillators in Subtractive
// Synthesis", IEEE Signal Processing Magazine, 2007 (two-sample polynomial step correction).
fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

impl Oscillator {
    pub fn set_frequency(&mut self, hz: f32, sample_rate: f32) {
        let sample_rate = crate::sample_rate::validated(sample_rate);
        self.increment = (hz / sample_rate).clamp(0.0, 0.5);
    }

    /// Duty cycle of the square wave, limited to 0.05..=0.95.
    pub fn set_pulse_width(&mut self, width: f32) {
        self.pulse_width = width.clamp(0.05, 0.95);
    }

    pub fn reset(&mut self, phase: f32) {
        self.phase = phase.rem_euclid(1.0);
    }

    pub fn phase(&self) -> f32 {
        self.phase
    }

    pub fn next_sample(&mut self, waveform: Waveform) -> f32 {
        let (t, dt) = (self.phase, self.increment);
        let value = match waveform {
            Waveform::Sine => (t * std::f32::consts::TAU).sin(),
            Waveform::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
            Waveform::Saw => 2.0 * t - 1.0 - poly_blep(t, dt),
            Waveform::Square => {
                let naive = if t < self.pulse_width { 1.0 } else { -1.0 };
                naive + poly_blep(t, dt) - poly_blep((t - self.pulse_width).rem_euclid(1.0), dt)
            }
        };
        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        value
    }
}
