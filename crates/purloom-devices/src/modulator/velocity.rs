use super::Polarity;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VelocitySource {
    velocity: f32,
}

impl VelocitySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn output(&self) -> f32 {
        self.velocity
    }

    pub fn polarity(&self) -> Polarity {
        Polarity::Unipolar
    }

    pub fn set_velocity(&mut self, velocity: f32) {
        if !velocity.is_nan() {
            self.velocity = velocity.clamp(0.0, 1.0);
        }
    }

    pub fn set_midi(&mut self, velocity: u8) {
        self.velocity = f32::from(velocity.min(127)) / 127.0;
    }

    pub fn reset(&mut self) {
        self.velocity = 0.0;
    }
}
