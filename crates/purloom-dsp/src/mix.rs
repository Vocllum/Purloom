use crate::dynamics::finite;

pub fn apply_gain(input: f32, linear_gain: f32) -> f32 {
    finite(finite(input, 0.0) * finite(linear_gain, 0.0), 0.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WetDry {
    wet: f32,
    dry: f32,
}

impl Default for WetDry {
    fn default() -> Self {
        Self { wet: 0.0, dry: 1.0 }
    }
}

impl WetDry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&mut self, wet: f32, dry: f32) {
        self.wet = finite(wet, 0.0).clamp(0.0, 1.0);
        self.dry = finite(dry, 0.0).clamp(0.0, 1.0);
    }
    pub fn process(&self, dry_input: f32, wet_input: f32) -> f32 {
        finite(
            apply_gain(dry_input, self.dry) + apply_gain(wet_input, self.wet),
            0.0,
        )
    }
}
