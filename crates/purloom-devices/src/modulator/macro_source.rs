use super::Polarity;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MacroSource {
    polarity: Polarity,
    value: f32,
}

impl MacroSource {
    pub fn new(polarity: Polarity, value: f32) -> Self {
        Self {
            polarity,
            value: polarity.clamp(value),
        }
    }

    pub fn output(&self) -> f32 {
        self.value
    }

    pub fn polarity(&self) -> Polarity {
        self.polarity
    }

    pub fn set_value(&mut self, value: f32) {
        if !value.is_nan() {
            self.value = self.polarity.clamp(value);
        }
    }

    pub fn set_polarity(&mut self, polarity: Polarity) {
        self.polarity = polarity;
        self.value = polarity.clamp(self.value);
    }

    pub fn reset(&mut self) {}
}
