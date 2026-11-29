use std::f64::consts::TAU;

use crate::envelope::Adsr;
use crate::sample_rate::validated;
use crate::units::equal_power_pan;

pub const FM_OPERATORS: usize = 4;

const MAX_MOD_RADIANS: f64 = 4.5;
const MAX_FEEDBACK_RADIANS: f64 = 3.2;
const DENORMAL_FLOOR: f32 = 1e-24;
const FB_DENORMAL_FLOOR: f64 = 1e-24;

/// Six classic 4-operator FM/PM routing topologies (Op4 = index 3 carries self-feedback).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FmAlgorithm {
    /// Op4(fb) -> Op3 -> Op2 -> Op1 -> Out
    SerialStack,
    /// Op1 + Op2 + Op3 + Op4(fb) -> Out
    ParallelCarriers,
    /// (Op2 -> Op1) + (Op4(fb) -> Op3) -> Out
    #[default]
    DualPairs,
    /// (Op2 + Op3 + Op4(fb)) -> Op1 -> Out
    BranchModulators,
    /// (Op4(fb) -> Op3 -> Op2) + Op1 -> Out
    StackPlusCarrier,
    /// Op4(fb) -> (Op1 + Op2 + Op3) -> Out
    ModulatorFan,
}

impl FmAlgorithm {
    pub const COUNT: usize = 6;

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::SerialStack,
            1 => Self::ParallelCarriers,
            2 => Self::DualPairs,
            3 => Self::BranchModulators,
            4 => Self::StackPlusCarrier,
            _ => Self::ModulatorFan,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::SerialStack => 0,
            Self::ParallelCarriers => 1,
            Self::DualPairs => 2,
            Self::BranchModulators => 3,
            Self::StackPlusCarrier => 4,
            Self::ModulatorFan => 5,
        }
    }

    const fn carrier_mask(self) -> [bool; FM_OPERATORS] {
        match self {
            Self::SerialStack => [true, false, false, false],
            Self::ParallelCarriers => [true, true, true, true],
            Self::DualPairs => [true, false, true, false],
            Self::BranchModulators => [true, false, false, false],
            Self::StackPlusCarrier => [true, true, false, false],
            Self::ModulatorFan => [true, true, true, false],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FmOperatorParams {
    pub ratio: f32,
    pub detune_hz: f32,
    pub level: f32,
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

impl Default for FmOperatorParams {
    fn default() -> Self {
        Self {
            ratio: 1.0,
            detune_hz: 0.0,
            level: 1.0,
            attack: 0.005,
            decay: 0.35,
            sustain: 0.6,
            release: 0.3,
        }
    }
}

impl FmOperatorParams {
    fn sanitized(self) -> Self {
        let finite = |v: f32, fallback: f32, lo: f32, hi: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        Self {
            ratio: finite(self.ratio, 1.0, 0.125, 32.0),
            detune_hz: finite(self.detune_hz, 0.0, -50.0, 50.0),
            level: finite(self.level, 0.0, 0.0, 1.0),
            attack: finite(self.attack, 0.005, 0.001, 10.0),
            decay: finite(self.decay, 0.35, 0.001, 10.0),
            sustain: finite(self.sustain, 0.6, 0.0, 1.0),
            release: finite(self.release, 0.3, 0.001, 10.0),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct FmOperator {
    phase: f64,
    params: FmOperatorParams,
    env: Adsr,
}

impl FmOperator {
    fn new(params: FmOperatorParams, sample_rate: f32) -> Self {
        let params = params.sanitized();
        let mut env = Adsr::default();
        env.set(
            params.attack,
            params.decay,
            params.sustain,
            params.release,
            sample_rate,
        );
        Self {
            phase: 0.0,
            params,
            env,
        }
    }

    fn apply_env(&mut self, sample_rate: f32) {
        self.env.set(
            self.params.attack,
            self.params.decay,
            self.params.sustain,
            self.params.release,
            sample_rate,
        );
    }

    #[inline]
    fn step(&mut self, base_hz: f64, inv_sr: f64, phase_mod_rad: f64) -> f64 {
        let env = f64::from(self.env.next_level());
        let freq = (base_hz * f64::from(self.params.ratio) + f64::from(self.params.detune_hz))
            .clamp(0.0, 0.49 / inv_sr);
        let dt = freq * inv_sr;
        let out = (TAU * self.phase + phase_mod_rad).sin() * env * f64::from(self.params.level);
        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
        }
        out
    }
}

#[inline]
fn flush_f32(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < DENORMAL_FLOOR {
        0.0
    } else {
        x
    }
}

#[inline]
fn flush_f64(x: f64) -> f64 {
    if !x.is_finite() || x.abs() < FB_DENORMAL_FLOOR {
        0.0
    } else {
        x
    }
}

/// 4-operator phase-modulation FM voice with anti-hunting 2-sample feedback smoothing.
#[derive(Clone, Copy, Debug)]
pub struct FmVoice {
    sample_rate: f32,
    algorithm: FmAlgorithm,
    feedback: f32,
    stereo_spread: f32,
    frequency_hz: f32,
    velocity: f32,
    ops: [FmOperator; FM_OPERATORS],
    fb_prev1: f64,
    fb_prev2: f64,
}

impl Default for FmVoice {
    fn default() -> Self {
        Self::new(48_000.0)
    }
}

impl FmVoice {
    pub fn new(sample_rate: f32) -> Self {
        let sr = validated(sample_rate);
        let defaults = [
            FmOperatorParams {
                ratio: 1.0,
                detune_hz: 0.0,
                level: 1.0,
                attack: 0.005,
                decay: 0.4,
                sustain: 0.65,
                release: 0.3,
            },
            FmOperatorParams {
                ratio: 2.0,
                detune_hz: 0.0,
                level: 0.45,
                attack: 0.002,
                decay: 0.25,
                sustain: 0.2,
                release: 0.2,
            },
            FmOperatorParams {
                ratio: 3.0,
                detune_hz: 0.4,
                level: 0.85,
                attack: 0.005,
                decay: 0.35,
                sustain: 0.55,
                release: 0.3,
            },
            FmOperatorParams {
                ratio: 4.0,
                detune_hz: -0.4,
                level: 0.35,
                attack: 0.002,
                decay: 0.2,
                sustain: 0.15,
                release: 0.18,
            },
        ];
        Self {
            sample_rate: sr,
            algorithm: FmAlgorithm::DualPairs,
            feedback: 0.15,
            stereo_spread: 0.35,
            frequency_hz: 440.0,
            velocity: 1.0,
            ops: defaults.map(|p| FmOperator::new(p, sr)),
            fb_prev1: 0.0,
            fb_prev2: 0.0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = validated(sample_rate);
        for op in &mut self.ops {
            op.apply_env(self.sample_rate);
        }
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn set_algorithm(&mut self, algorithm: FmAlgorithm) {
        self.algorithm = algorithm;
    }

    pub fn algorithm(&self) -> FmAlgorithm {
        self.algorithm
    }

    pub fn set_feedback(&mut self, feedback: f32) {
        self.feedback = if feedback.is_finite() {
            feedback.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn set_stereo_spread(&mut self, spread: f32) {
        self.stereo_spread = if spread.is_finite() {
            spread.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn set_operator(&mut self, index: usize, params: FmOperatorParams) {
        if let Some(op) = self.ops.get_mut(index) {
            op.params = params.sanitized();
            op.apply_env(self.sample_rate);
        }
    }

    pub fn operator(&self, index: usize) -> Option<FmOperatorParams> {
        self.ops.get(index).map(|op| op.params)
    }

    pub fn set_frequency(&mut self, hz: f32) {
        self.frequency_hz = if hz.is_finite() {
            hz.clamp(0.0, self.sample_rate * 0.49)
        } else {
            0.0
        };
    }

    pub fn set_velocity(&mut self, velocity: f32) {
        self.velocity = if velocity.is_finite() {
            velocity.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn note_on(&mut self, hz: f32, velocity: f32) {
        self.set_frequency(hz);
        self.set_velocity(velocity);
        for op in &mut self.ops {
            op.env.gate_on();
        }
    }

    pub fn note_off(&mut self) {
        for op in &mut self.ops {
            op.env.gate_off();
        }
    }

    pub fn is_active(&self) -> bool {
        let mask = self.algorithm.carrier_mask();
        self.ops
            .iter()
            .zip(mask)
            .any(|(op, is_carrier)| is_carrier && op.env.is_active())
    }

    pub fn reset(&mut self) {
        for op in &mut self.ops {
            op.phase = 0.0;
            op.env.reset();
        }
        self.fb_prev1 = 0.0;
        self.fb_prev2 = 0.0;
    }

    /// Generates one stereo frame `[left, right]` with zero heap allocations.
    #[inline]
    pub fn next_frame(&mut self) -> [f32; 2] {
        let base_hz = f64::from(self.frequency_hz);
        let inv_sr = 1.0 / f64::from(self.sample_rate);
        let vel = f64::from(self.velocity);
        // Velocity modulates timbre slightly stronger than unity floor so soft notes stay clean.
        let mod_scale = MAX_MOD_RADIANS * (0.35 + 0.65 * vel);

        // DX-style 2-sample average anti-hunting filter places a zero at Nyquist.
        let fb_smoothed = 0.5 * (self.fb_prev1 + self.fb_prev2);
        let fb_mod = fb_smoothed * f64::from(self.feedback) * MAX_FEEDBACK_RADIANS;
        let y3 = self.ops[3].step(base_hz, inv_sr, fb_mod);
        self.fb_prev2 = self.fb_prev1;
        self.fb_prev1 = flush_f64(y3);

        let (carriers, count): ([f64; FM_OPERATORS], usize) = match self.algorithm {
            FmAlgorithm::SerialStack => {
                let y2 = self.ops[2].step(base_hz, inv_sr, y3 * mod_scale);
                let y1 = self.ops[1].step(base_hz, inv_sr, y2 * mod_scale);
                let y0 = self.ops[0].step(base_hz, inv_sr, y1 * mod_scale);
                ([y0, 0.0, 0.0, 0.0], 1)
            }
            FmAlgorithm::ParallelCarriers => {
                let y2 = self.ops[2].step(base_hz, inv_sr, 0.0);
                let y1 = self.ops[1].step(base_hz, inv_sr, 0.0);
                let y0 = self.ops[0].step(base_hz, inv_sr, 0.0);
                ([y0, y1, y2, y3], 4)
            }
            FmAlgorithm::DualPairs => {
                let y2 = self.ops[2].step(base_hz, inv_sr, y3 * mod_scale);
                let y1 = self.ops[1].step(base_hz, inv_sr, 0.0);
                let y0 = self.ops[0].step(base_hz, inv_sr, y1 * mod_scale);
                ([y0, y2, 0.0, 0.0], 2)
            }
            FmAlgorithm::BranchModulators => {
                let y2 = self.ops[2].step(base_hz, inv_sr, 0.0);
                let y1 = self.ops[1].step(base_hz, inv_sr, 0.0);
                let y0 = self.ops[0].step(base_hz, inv_sr, (y1 + y2 + y3) * mod_scale * 0.5);
                ([y0, 0.0, 0.0, 0.0], 1)
            }
            FmAlgorithm::StackPlusCarrier => {
                let y2 = self.ops[2].step(base_hz, inv_sr, y3 * mod_scale);
                let y1 = self.ops[1].step(base_hz, inv_sr, y2 * mod_scale);
                let y0 = self.ops[0].step(base_hz, inv_sr, 0.0);
                ([y0, y1, 0.0, 0.0], 2)
            }
            FmAlgorithm::ModulatorFan => {
                let mod_sig = y3 * mod_scale;
                let y2 = self.ops[2].step(base_hz, inv_sr, mod_sig);
                let y1 = self.ops[1].step(base_hz, inv_sr, mod_sig);
                let y0 = self.ops[0].step(base_hz, inv_sr, mod_sig);
                ([y0, y1, y2, 0.0], 3)
            }
        };

        let norm = (vel as f32) / (count as f32);
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for (i, &c) in carriers.iter().take(count).enumerate() {
            let pan = if count == 1 {
                0.0
            } else {
                let offset = 2.0 * (i as f32) / ((count - 1) as f32) - 1.0;
                offset * self.stereo_spread
            };
            let (gl, gr) = equal_power_pan(pan);
            let sample = (c as f32) * norm;
            left += sample * gl;
            right += sample * gr;
        }

        [flush_f32(left), flush_f32(right)]
    }

    /// Renders stereo audio into `left` and `right` slices with zero heap allocations.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        for i in 0..frames {
            let [l, r] = self.next_frame();
            left[i] = l;
            right[i] = r;
        }
    }
}
