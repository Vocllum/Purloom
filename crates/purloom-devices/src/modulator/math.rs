use super::Polarity;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Multiply,
    Min,
    Max,
    Crossfade,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MathSource {
    op: MathOp,
    polarity: Polarity,
    mix: f32,
    output: f32,
}

fn sanitise(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

impl MathSource {
    pub fn new(op: MathOp, polarity: Polarity) -> Self {
        Self {
            op,
            polarity,
            mix: 0.5,
            output: 0.0,
        }
    }

    pub fn output(&self) -> f32 {
        self.output
    }

    pub fn polarity(&self) -> Polarity {
        self.polarity
    }

    pub fn op(&self) -> MathOp {
        self.op
    }

    pub fn mix(&self) -> f32 {
        self.mix
    }

    pub fn set_op(&mut self, op: MathOp) {
        self.op = op;
    }

    pub fn set_polarity(&mut self, polarity: Polarity) {
        self.polarity = polarity;
        self.output = polarity.clamp(self.output);
    }

    pub fn set_mix(&mut self, mix: f32) {
        if !mix.is_nan() {
            self.mix = mix.clamp(0.0, 1.0);
        }
    }

    pub fn combine(&mut self, a: f32, b: f32) -> f32 {
        let a = sanitise(a);
        let b = sanitise(b);
        let result = match self.op {
            MathOp::Add => a + b,
            MathOp::Multiply => a * b,
            MathOp::Min => a.min(b),
            MathOp::Max => a.max(b),
            MathOp::Crossfade => a * (1.0 - self.mix) + b * self.mix,
        };
        self.output = self.polarity.clamp(result);
        self.output
    }

    pub fn reset(&mut self) {
        self.output = 0.0;
    }
}
