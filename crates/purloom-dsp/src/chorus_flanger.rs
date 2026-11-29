use std::f64::consts::TAU;

use crate::audio_rate_interp::catmull_rom;
use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;

const MIN_RATE_HZ: f32 = 0.05;
const MAX_RATE_HZ: f32 = 10.0;
const MIN_DELAY_MS: f32 = 0.5;
const MAX_DELAY_MS: f32 = 30.0;
const MAX_FEEDBACK: f32 = 0.95;
const MAX_BUFFER_SECONDS: f64 = 0.070;
const MIN_ALLOC_RATE: f32 = 192_000.0;
const PARAM_SMOOTH_SECONDS: f64 = 0.015;
const SILENCE_LN: f64 = 13.815_510_557_964_274;
const MAX_TAIL_SECONDS: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModDelayMode {
    Chorus,
    Flanger,
}

#[derive(Debug, PartialEq)]
pub struct ChorusFlanger {
    sample_rate: f32,
    max_delay_samples: usize,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write: usize,
    mode: ModDelayMode,
    rate_hz: f32,
    depth: f32,
    delay_ms: f32,
    feedback: f32,
    width: f32,
    mix: f32,
    phase: f64,
    phase_inc: f64,
    param_coeff: f64,
    depth_state: f64,
    delay_ms_state: f64,
    width_state: f64,
    mix_state: f64,
    last_delay_l: f64,
    last_delay_r: f64,
}

impl Clone for ChorusFlanger {
    fn clone(&self) -> Self {
        Self {
            sample_rate: self.sample_rate,
            max_delay_samples: self.max_delay_samples,
            buf_l: self.buf_l.clone(),
            buf_r: self.buf_r.clone(),
            write: self.write,
            mode: self.mode,
            rate_hz: self.rate_hz,
            depth: self.depth,
            delay_ms: self.delay_ms,
            feedback: self.feedback,
            width: self.width,
            mix: self.mix,
            phase: self.phase,
            phase_inc: self.phase_inc,
            param_coeff: self.param_coeff,
            depth_state: self.depth_state,
            delay_ms_state: self.delay_ms_state,
            width_state: self.width_state,
            mix_state: self.mix_state,
            last_delay_l: self.last_delay_l,
            last_delay_r: self.last_delay_r,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.sample_rate = source.sample_rate;
        self.max_delay_samples = source.max_delay_samples;
        if self.buf_l.len() == source.buf_l.len() {
            self.buf_l.copy_from_slice(&source.buf_l);
        } else {
            self.buf_l.clone_from(&source.buf_l);
        }
        if self.buf_r.len() == source.buf_r.len() {
            self.buf_r.copy_from_slice(&source.buf_r);
        } else {
            self.buf_r.clone_from(&source.buf_r);
        }
        self.write = source.write;
        self.mode = source.mode;
        self.rate_hz = source.rate_hz;
        self.depth = source.depth;
        self.delay_ms = source.delay_ms;
        self.feedback = source.feedback;
        self.width = source.width;
        self.mix = source.mix;
        self.phase = source.phase;
        self.phase_inc = source.phase_inc;
        self.param_coeff = source.param_coeff;
        self.depth_state = source.depth_state;
        self.delay_ms_state = source.delay_ms_state;
        self.width_state = source.width_state;
        self.mix_state = source.mix_state;
        self.last_delay_l = source.last_delay_l;
        self.last_delay_r = source.last_delay_r;
    }
}

impl ChorusFlanger {
    pub fn new(sample_rate: f32) -> Self {
        let rate = validated(sample_rate);
        let alloc_rate = f64::from(rate.max(MIN_ALLOC_RATE));
        let max_delay_samples = (MAX_BUFFER_SECONDS * alloc_rate).ceil() as usize + 8;
        let mut fx = Self {
            sample_rate: rate,
            max_delay_samples,
            buf_l: vec![0.0; max_delay_samples + 8],
            buf_r: vec![0.0; max_delay_samples + 8],
            write: 0,
            mode: ModDelayMode::Chorus,
            rate_hz: 0.6,
            depth: 0.5,
            delay_ms: 8.0,
            feedback: 0.25,
            width: 1.0,
            mix: 0.5,
            phase: 0.0,
            phase_inc: 0.0,
            param_coeff: 0.0,
            depth_state: 0.5,
            delay_ms_state: 8.0,
            width_state: 1.0,
            mix_state: 0.5,
            last_delay_l: 0.0,
            last_delay_r: 0.0,
        };
        fx.update_coefficients();
        fx.snap_smoothers();
        fx
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        mode: ModDelayMode,
        rate_hz: f32,
        depth: f32,
        delay_ms: f32,
        feedback: f32,
        width: f32,
        mix: f32,
    ) {
        self.mode = mode;
        self.rate_hz = finite(rate_hz, 0.6).clamp(MIN_RATE_HZ, MAX_RATE_HZ);
        self.depth = finite(depth, 0.5).clamp(0.0, 1.0);
        self.delay_ms = finite(delay_ms, 8.0).clamp(MIN_DELAY_MS, MAX_DELAY_MS);
        self.feedback = finite(feedback, 0.0).clamp(-MAX_FEEDBACK, MAX_FEEDBACK);
        self.width = finite(width, 1.0).clamp(0.0, 1.0);
        self.mix = finite(mix, 0.5).clamp(0.0, 1.0);
        self.update_coefficients();
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let rate = validated(sample_rate);
        if (rate - self.sample_rate).abs() <= f32::EPSILON {
            return;
        }
        self.sample_rate = rate;
        self.update_coefficients();
    }

    pub fn snap_smoothers(&mut self) {
        self.depth_state = f64::from(self.depth);
        self.delay_ms_state = f64::from(self.delay_ms);
        self.width_state = f64::from(self.width);
        self.mix_state = f64::from(self.mix);
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write = 0;
        self.phase = 0.0;
        self.last_delay_l = 0.0;
        self.last_delay_r = 0.0;
        self.snap_smoothers();
    }

    pub fn current_delays_ms(&self) -> (f64, f64) {
        (self.last_delay_l, self.last_delay_r)
    }

    pub fn tail_frames(&self) -> u64 {
        if self.mix <= 0.0 {
            return 0;
        }
        let rate = f64::from(self.sample_rate);
        let cap = (MAX_TAIL_SECONDS * rate).ceil();
        let max_ms = f64::from(self.delay_ms) * 1.9;
        let max_samples = (max_ms / 1000.0) * rate;
        let fb = f64::from(self.feedback.abs());
        let echoes = if fb < 1.0e-6 {
            1.0
        } else {
            (-SILENCE_LN / fb.ln()).ceil().max(1.0)
        };
        (max_samples * echoes + 16.0).min(cap).ceil().max(0.0) as u64
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let dry_l = flush_tiny(finite(left, 0.0));
        let dry_r = flush_tiny(finite(right, 0.0));

        self.depth_state =
            f64::from(self.depth) + (self.depth_state - f64::from(self.depth)) * self.param_coeff;
        self.delay_ms_state = f64::from(self.delay_ms)
            + (self.delay_ms_state - f64::from(self.delay_ms)) * self.param_coeff;
        self.width_state =
            f64::from(self.width) + (self.width_state - f64::from(self.width)) * self.param_coeff;
        self.mix_state =
            f64::from(self.mix) + (self.mix_state - f64::from(self.mix)) * self.param_coeff;

        let lfo_l = (TAU * self.phase).sin();
        let lfo_r = (TAU * (self.phase + 0.25 * self.width_state)).sin();
        self.phase = (self.phase + self.phase_inc).rem_euclid(1.0);

        let (delay_ms_l, delay_ms_r) = match self.mode {
            ModDelayMode::Chorus => {
                let swing = self.depth_state * (self.delay_ms_state * 0.55).min(8.0);
                (
                    (self.delay_ms_state + swing * lfo_l).max(0.25),
                    (self.delay_ms_state + swing * lfo_r).max(0.25),
                )
            }
            ModDelayMode::Flanger => {
                let swing = self.depth_state * (self.delay_ms_state * 0.85);
                (
                    (self.delay_ms_state + swing * lfo_l).max(0.15),
                    (self.delay_ms_state + swing * lfo_r).max(0.15),
                )
            }
        };
        self.last_delay_l = delay_ms_l;
        self.last_delay_r = delay_ms_r;

        let rate = f64::from(self.sample_rate);
        let d_samp_l =
            ((delay_ms_l / 1000.0) * rate).clamp(1.0, self.max_delay_samples as f64) - 1.0;
        let d_samp_r =
            ((delay_ms_r / 1000.0) * rate).clamp(1.0, self.max_delay_samples as f64) - 1.0;

        let delayed_l = f64::from(read_catmull(&self.buf_l, self.write, d_samp_l.max(0.0)));
        let delayed_r = f64::from(read_catmull(&self.buf_r, self.write, d_samp_r.max(0.0)));

        let fb = f64::from(self.feedback);
        let write_l = f64::from(dry_l) + delayed_l * fb;
        let write_r = f64::from(dry_r) + delayed_r * fb;

        let len = self.buf_l.len();
        self.write = (self.write + 1) % len;
        self.buf_l[self.write] = flush_tiny(finite(write_l as f32, 0.0));
        self.buf_r[self.write] = flush_tiny(finite(write_r as f32, 0.0));

        if self.mix <= 0.0 && self.mix_state <= 1.0e-7 {
            return (dry_l, dry_r);
        }

        let mid = 0.5 * (delayed_l + delayed_r);
        let side = 0.5 * (delayed_l - delayed_r) * self.width_state;
        let wet_l = mid + side;
        let wet_r = mid - side;

        let mix = self.mix_state.clamp(0.0, 1.0);
        let out_l = f64::from(dry_l) * (1.0 - mix) + wet_l * mix;
        let out_r = f64::from(dry_r) * (1.0 - mix) + wet_r * mix;
        (
            flush_tiny(finite(out_l as f32, 0.0)),
            flush_tiny(finite(out_r as f32, 0.0)),
        )
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        for (l, r) in left[..frames].iter_mut().zip(right[..frames].iter_mut()) {
            let (out_l, out_r) = self.process_frame(*l, *r);
            *l = out_l;
            *r = out_r;
        }
    }

    fn update_coefficients(&mut self) {
        let rate = f64::from(self.sample_rate);
        self.phase_inc = f64::from(self.rate_hz) / rate;
        self.param_coeff = (-1.0 / (PARAM_SMOOTH_SECONDS * rate)).exp();
    }
}

fn read_catmull(buffer: &[f32], write: usize, delay: f64) -> f32 {
    let len = buffer.len();
    if len <= 6 {
        return 0.0;
    }
    let delay = if delay.is_finite() {
        delay.clamp(0.0, (len - 5) as f64)
    } else {
        0.0
    };
    let whole = delay.floor();
    let t = (delay - whole) as f32;
    let base = whole as usize;
    let idx = |offset: isize| -> usize {
        let back = (base as isize + offset).max(0) as usize;
        (write + len - (back % len)) % len
    };
    let y0 = buffer[idx(-1)];
    let y1 = buffer[idx(0)];
    let y2 = buffer[idx(1)];
    let y3 = buffer[idx(2)];
    catmull_rom(y0, y1, y2, y3, t)
}
