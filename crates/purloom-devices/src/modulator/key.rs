use super::Polarity;

const MAX_KEY: u8 = 127;
const MIN_SPAN: f32 = 1.0;
const MAX_SPAN: f32 = 127.0;
const DEFAULT_SPAN: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeySource {
    key: u8,
    center: u8,
    span: f32,
}

impl KeySource {
    pub fn new(center_key: u8, span_semitones: f32) -> Self {
        let center = center_key.min(MAX_KEY);
        let mut source = Self {
            key: center,
            center,
            span: DEFAULT_SPAN,
        };
        source.set_span(span_semitones);
        source
    }

    pub fn output(&self) -> f32 {
        ((f32::from(self.key) - f32::from(self.center)) / self.span).clamp(-1.0, 1.0)
    }

    pub fn polarity(&self) -> Polarity {
        Polarity::Bipolar
    }

    pub fn key(&self) -> u8 {
        self.key
    }

    pub fn center(&self) -> u8 {
        self.center
    }

    pub fn span(&self) -> f32 {
        self.span
    }

    pub fn set_key(&mut self, key: u8) {
        self.key = key.min(MAX_KEY);
    }

    pub fn set_center(&mut self, center: u8) {
        self.center = center.min(MAX_KEY);
    }

    pub fn set_span(&mut self, span: f32) {
        if !span.is_nan() {
            self.span = span.clamp(MIN_SPAN, MAX_SPAN);
        }
    }

    pub fn reset(&mut self) {
        self.key = self.center;
    }
}
