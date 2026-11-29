use super::Polarity;

const SUBNORMAL_FLOOR: f32 = 1e-30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Multiply,
    Min,
    Max,
    Crossfade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathMode {
    Bounded,
    Unclamped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MathSource {
    op: MathOp,
    polarity: Polarity,
    mode: MathMode,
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

fn sanitise_unclamped(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < SUBNORMAL_FLOOR {
        0.0
    } else {
        value
    }
}

impl MathSource {
    pub fn new(op: MathOp, polarity: Polarity) -> Self {
        Self::with_mode(op, polarity, MathMode::Bounded)
    }

    pub fn with_mode(op: MathOp, polarity: Polarity, mode: MathMode) -> Self {
        Self {
            op,
            polarity,
            mode,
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

    pub fn mode(&self) -> MathMode {
        self.mode
    }

    pub fn mix(&self) -> f32 {
        self.mix
    }

    pub fn set_op(&mut self, op: MathOp) {
        self.op = op;
    }

    pub fn set_polarity(&mut self, polarity: Polarity) {
        self.polarity = polarity;
        if self.mode == MathMode::Bounded {
            self.output = polarity.clamp(self.output);
        }
    }

    pub fn set_mode(&mut self, mode: MathMode) {
        self.mode = mode;
        if self.mode == MathMode::Bounded {
            self.output = self.polarity.clamp(self.output);
        }
    }

    pub fn set_mix(&mut self, mix: f32) {
        if !mix.is_nan() {
            self.mix = mix.clamp(0.0, 1.0);
        }
    }

    pub fn combine(&mut self, a: f32, b: f32) -> f32 {
        match self.mode {
            MathMode::Bounded => {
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
            }
            MathMode::Unclamped => {
                let a = sanitise_unclamped(a);
                let b = sanitise_unclamped(b);
                let result = match self.op {
                    MathOp::Add => a + b,
                    MathOp::Multiply => a * b,
                    MathOp::Min => a.min(b),
                    MathOp::Max => a.max(b),
                    MathOp::Crossfade => a * (1.0 - self.mix) + b * self.mix,
                };
                self.output = sanitise_unclamped(result);
            }
        }
        self.output
    }

    pub fn reset(&mut self) {
        self.output = 0.0;
    }
}
