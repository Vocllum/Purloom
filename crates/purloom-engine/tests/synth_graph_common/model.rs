use std::f64::consts::TAU;

use super::Voice;

const ACTIVE_LEVEL: f64 = 1e-4;

enum Stage {
    Attack,
    Decay,
    Sustain,
    Release,
    Idle,
}

// Linear attack, then decay and release that fall 60 dB in their set times: coefficient 0.001^(1 / (seconds * rate)), as purloom_dsp::Adsr documents.
pub fn envelope(
    rate: u32,
    [attack, decay, sustain, release]: [f32; 4],
    voice: Voice,
    frames: usize,
) -> Vec<f64> {
    let hz = rate as f32;
    let rise = 1.0 / (f64::from(attack) * f64::from(hz));
    let decay_coefficient = f64::from(0.001_f32.powf(1.0 / (decay * hz)));
    let release_coefficient = f64::from(0.001_f32.powf(1.0 / (release * hz)));
    let threshold = f64::from(0.001_f32 * (1.0 - sustain) + 1e-5);
    let sustain = f64::from(sustain);
    let mut levels = vec![0.0; frames];
    let (mut stage, mut level, mut position, mut excess) = (Stage::Attack, 0.0, 0.0, 0.0);
    for n in voice.on..frames as i64 {
        if n >= voice.off && !matches!(stage, Stage::Release | Stage::Idle) {
            stage = Stage::Release;
        }
        match stage {
            Stage::Attack => {
                position += rise;
                if position >= 1.0 {
                    (level, excess, stage) = (1.0, 1.0 - sustain, Stage::Decay);
                } else {
                    level = position;
                }
            }
            Stage::Decay => {
                excess *= decay_coefficient;
                level = sustain + excess;
                if excess.abs() <= threshold {
                    (level, excess, stage) = (sustain, 0.0, Stage::Sustain);
                }
            }
            Stage::Sustain => level = sustain,
            Stage::Release => {
                level *= release_coefficient;
                if level <= 1e-5 {
                    (level, stage) = (0.0, Stage::Idle);
                }
            }
            Stage::Idle => break,
        }
        levels[n as usize] = level;
    }
    let idle = |n: &i64| n % 32 == 0 && levels[(n - 1) as usize] <= ACTIVE_LEVEL;
    if let Some(from) = (voice.off + 1..frames as i64).find(idle) {
        levels[from as usize..].fill(0.0);
    }
    levels
}

// RBJ Audio EQ Cookbook lowpass, evaluated as a transposed direct form II recurrence in f64.
pub struct Lowpass {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Lowpass {
    pub fn new(hz: f64, rate: u32) -> Self {
        let mut filter = Self {
            b: [0.0; 3],
            a: [0.0; 2],
            state: [0.0; 2],
        };
        filter.retune(hz, rate);
        filter
    }

    pub fn retune(&mut self, hz: f64, rate: u32) {
        let rate = f64::from(rate);
        let (sin, cos) = (TAU * hz.min(0.45 * rate) / rate).sin_cos();
        let alpha = sin / (2.0 * 0.707);
        let a0 = 1.0 + alpha;
        let half = (1.0 - cos) / (2.0 * a0);
        self.b = [half, 2.0 * half, half];
        self.a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
    }

    pub fn step(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state = [
            self.b[1] * x - self.a[0] * y + self.state[1],
            self.b[2] * x - self.a[1] * y,
        ];
        y
    }
}

pub fn pitch_step(key: u8, rate: u32) -> f64 {
    440.0 * ((f64::from(key) - 69.0) / 12.0).exp2() / f64::from(rate)
}

pub fn heard_envelope(rate: u32, params: [f32; 4], voices: &[Voice], frames: usize) -> Vec<f64> {
    let mut total = vec![0.0; frames];
    for &voice in voices {
        let levels = envelope(rate, params, voice, frames);
        for (sum, level) in total.iter_mut().zip(levels) {
            *sum += level * f64::from(voice.velocity);
        }
    }
    total
}

pub fn heard_sine(
    rate: u32,
    params: [f32; 4],
    voices: &[Voice],
    hz: f64,
    frames: usize,
) -> Vec<f64> {
    let mut total = vec![0.0; frames];
    for &voice in voices {
        let levels = envelope(rate, params, voice, frames);
        let mut filter = Lowpass::new(hz, rate);
        let step = pitch_step(voice.key, rate);
        for n in voice.on..frames as i64 {
            let level = levels[n as usize];
            if n > voice.off && level == 0.0 {
                break;
            }
            let x = (TAU * step * (n - voice.on) as f64).sin();
            total[n as usize] += filter.step(x) * level * f64::from(voice.velocity);
        }
    }
    total
}

pub fn heard_bare(rate: u32, params: [f32; 4], voices: &[Voice], frames: usize) -> Vec<f64> {
    let mut total = vec![0.0; frames];
    for &voice in voices {
        let levels = envelope(rate, params, voice, frames);
        let step = pitch_step(voice.key, rate);
        for n in voice.on..frames as i64 {
            let x = (TAU * step * (n - voice.on) as f64).sin();
            total[n as usize] += x * levels[n as usize] * f64::from(voice.velocity);
        }
    }
    total
}

pub fn heard_moving(
    rate: u32,
    params: [f32; 4],
    voices: &[Voice],
    hertz: &dyn Fn(i64) -> f64,
    frames: usize,
) -> Vec<f64> {
    let mut total = vec![0.0; frames];
    for &voice in voices {
        let levels = envelope(rate, params, voice, frames);
        let mut filter = Lowpass::new(1_000.0, rate);
        let step = pitch_step(voice.key, rate);
        for n in voice.on..frames as i64 {
            let level = levels[n as usize];
            if n > voice.off && level == 0.0 {
                break;
            }
            if n == voice.on || n % 32 == 0 {
                filter.retune(hertz(n - n.rem_euclid(32) + 32), rate);
            }
            let x = (TAU * step * (n - voice.on) as f64).sin();
            total[n as usize] += filter.step(x) * level * f64::from(voice.velocity);
        }
    }
    total
}
