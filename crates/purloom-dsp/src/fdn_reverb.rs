use crate::audio_rate_interp::AudioRateSmoother;
use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;

const LINES: usize = 8;
const BASE_DELAYS_48K: [usize; LINES] = [1499, 1789, 2111, 2473, 2857, 3299, 3767, 4289];
const HADAMARD_NORM: f64 = 0.353_553_390_593_273_8;
const MAX_PRE_DELAY_MS: f32 = 200.0;
const MIN_DECAY_S: f32 = 0.1;
const MAX_DECAY_S: f32 = 20.0;
const DEFAULT_PRE_DELAY_MS: f32 = 10.0;
const DEFAULT_SIZE: f32 = 0.5;
const DEFAULT_DECAY_S: f32 = 1.8;
const DEFAULT_DAMP: f32 = 0.35;
const DEFAULT_WIDTH: f32 = 1.0;
const DEFAULT_MIX: f32 = 0.3;
const SMOOTH_SECONDS: f32 = 0.012;
const MIN_ALLOC_RATE: f32 = 192_000.0;

#[derive(Debug, PartialEq)]
pub struct FdnReverb {
    sample_rate: f32,
    max_pre_delay_samples: usize,
    max_line_delay_samples: usize,
    pre_delay_l: Vec<f32>,
    pre_delay_r: Vec<f32>,
    pre_write: usize,
    lines: [Vec<f32>; LINES],
    writes: [usize; LINES],
    damp_state: [f64; LINES],
    delay_lengths: [usize; LINES],
    delay_smoothers: [AudioRateSmoother; LINES],
    feedback_gains: [f64; LINES],
    pre_delay_ms: f32,
    size: f32,
    decay_s: f32,
    damp: f32,
    width: f32,
    mix: f32,
    damp_coeff: f64,
    pre_delay_smoother: AudioRateSmoother,
    width_smoother: AudioRateSmoother,
    mix_smoother: AudioRateSmoother,
}

impl Clone for FdnReverb {
    fn clone(&self) -> Self {
        Self {
            sample_rate: self.sample_rate,
            max_pre_delay_samples: self.max_pre_delay_samples,
            max_line_delay_samples: self.max_line_delay_samples,
            pre_delay_l: self.pre_delay_l.clone(),
            pre_delay_r: self.pre_delay_r.clone(),
            pre_write: self.pre_write,
            lines: self.lines.clone(),
            writes: self.writes,
            damp_state: self.damp_state,
            delay_lengths: self.delay_lengths,
            delay_smoothers: self.delay_smoothers,
            feedback_gains: self.feedback_gains,
            pre_delay_ms: self.pre_delay_ms,
            size: self.size,
            decay_s: self.decay_s,
            damp: self.damp,
            width: self.width,
            mix: self.mix,
            damp_coeff: self.damp_coeff,
            pre_delay_smoother: self.pre_delay_smoother,
            width_smoother: self.width_smoother,
            mix_smoother: self.mix_smoother,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.sample_rate = source.sample_rate;
        self.max_pre_delay_samples = source.max_pre_delay_samples;
        self.max_line_delay_samples = source.max_line_delay_samples;
        if self.pre_delay_l.len() == source.pre_delay_l.len() {
            self.pre_delay_l.copy_from_slice(&source.pre_delay_l);
        } else {
            self.pre_delay_l.clone_from(&source.pre_delay_l);
        }
        if self.pre_delay_r.len() == source.pre_delay_r.len() {
            self.pre_delay_r.copy_from_slice(&source.pre_delay_r);
        } else {
            self.pre_delay_r.clone_from(&source.pre_delay_r);
        }
        self.pre_write = source.pre_write;
        for (dst, src) in self.lines.iter_mut().zip(source.lines.iter()) {
            if dst.len() == src.len() {
                dst.copy_from_slice(src);
            } else {
                dst.clone_from(src);
            }
        }
        self.writes = source.writes;
        self.damp_state = source.damp_state;
        self.delay_lengths = source.delay_lengths;
        self.delay_smoothers = source.delay_smoothers;
        self.feedback_gains = source.feedback_gains;
        self.pre_delay_ms = source.pre_delay_ms;
        self.size = source.size;
        self.decay_s = source.decay_s;
        self.damp = source.damp;
        self.width = source.width;
        self.mix = source.mix;
        self.damp_coeff = source.damp_coeff;
        self.pre_delay_smoother = source.pre_delay_smoother;
        self.width_smoother = source.width_smoother;
        self.mix_smoother = source.mix_smoother;
    }
}

impl FdnReverb {
    pub fn new(sample_rate: f32) -> Self {
        let rate = validated(sample_rate);
        let alloc_rate = f64::from(rate.max(MIN_ALLOC_RATE));
        let max_pre = ((f64::from(MAX_PRE_DELAY_MS) / 1000.0) * alloc_rate).ceil() as usize + 4;
        let max_line =
            ((BASE_DELAYS_48K[LINES - 1] as f64) * (alloc_rate / 48_000.0)).ceil() as usize + 64;
        let mut reverb = Self {
            sample_rate: rate,
            max_pre_delay_samples: max_pre,
            max_line_delay_samples: max_line,
            pre_delay_l: vec![0.0; max_pre + 4],
            pre_delay_r: vec![0.0; max_pre + 4],
            pre_write: 0,
            lines: std::array::from_fn(|_| vec![0.0; max_line + 4]),
            writes: [0; LINES],
            damp_state: [0.0; LINES],
            delay_lengths: BASE_DELAYS_48K,
            delay_smoothers: [AudioRateSmoother::new(SMOOTH_SECONDS, rate, 1024.0); LINES],
            feedback_gains: [0.0; LINES],
            pre_delay_ms: DEFAULT_PRE_DELAY_MS,
            size: DEFAULT_SIZE,
            decay_s: DEFAULT_DECAY_S,
            damp: DEFAULT_DAMP,
            width: DEFAULT_WIDTH,
            mix: DEFAULT_MIX,
            damp_coeff: 0.0,
            pre_delay_smoother: AudioRateSmoother::new(SMOOTH_SECONDS, rate, 0.0),
            width_smoother: AudioRateSmoother::new(SMOOTH_SECONDS, rate, DEFAULT_WIDTH),
            mix_smoother: AudioRateSmoother::new(SMOOTH_SECONDS, rate, DEFAULT_MIX),
        };
        reverb.set(
            DEFAULT_PRE_DELAY_MS,
            DEFAULT_SIZE,
            DEFAULT_DECAY_S,
            DEFAULT_DAMP,
            DEFAULT_WIDTH,
            DEFAULT_MIX,
        );
        reverb.snap_smoothers();
        reverb
    }

    pub fn set(
        &mut self,
        pre_delay_ms: f32,
        size: f32,
        decay_s: f32,
        damp: f32,
        width: f32,
        mix: f32,
    ) {
        self.pre_delay_ms = finite(pre_delay_ms, DEFAULT_PRE_DELAY_MS).clamp(0.0, MAX_PRE_DELAY_MS);
        self.size = finite(size, DEFAULT_SIZE).clamp(0.0, 1.0);
        self.decay_s = finite(decay_s, DEFAULT_DECAY_S).clamp(MIN_DECAY_S, MAX_DECAY_S);
        self.damp = finite(damp, DEFAULT_DAMP).clamp(0.0, 1.0);
        self.width = finite(width, DEFAULT_WIDTH).clamp(0.0, 1.0);
        self.mix = finite(mix, DEFAULT_MIX).clamp(0.0, 1.0);
        self.update_coefficients();
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let rate = validated(sample_rate);
        if (rate - self.sample_rate).abs() <= f32::EPSILON {
            return;
        }
        self.sample_rate = rate;
        for smoother in &mut self.delay_smoothers {
            smoother.set_time(SMOOTH_SECONDS, rate);
        }
        self.pre_delay_smoother.set_time(SMOOTH_SECONDS, rate);
        self.width_smoother.set_time(SMOOTH_SECONDS, rate);
        self.mix_smoother.set_time(SMOOTH_SECONDS, rate);
        self.update_coefficients();
        self.snap_smoothers();
    }

    pub fn reset(&mut self) {
        self.pre_delay_l.fill(0.0);
        self.pre_delay_r.fill(0.0);
        self.pre_write = 0;
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.writes = [0; LINES];
        self.damp_state = [0.0; LINES];
        self.snap_smoothers();
    }

    pub fn delay_lengths(&self) -> [usize; LINES] {
        self.delay_lengths
    }

    pub fn tail_frames(&self) -> u64 {
        if self.mix <= 0.0 {
            return 0;
        }
        let rate = f64::from(self.sample_rate);
        let pre = (f64::from(self.pre_delay_ms) / 1000.0) * rate;
        let max_delay = self.delay_lengths.iter().copied().max().unwrap_or(0) as f64;
        let decay = 2.0 * f64::from(self.decay_s) * rate;
        (pre + decay + max_delay + 64.0).ceil().max(0.0) as u64
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let dry_l = flush_tiny(finite(left, 0.0));
        let dry_r = flush_tiny(finite(right, 0.0));

        let pre_target = ((f64::from(self.pre_delay_ms) / 1000.0) * f64::from(self.sample_rate))
            .clamp(0.0, self.max_pre_delay_samples as f64) as f32;
        let pre_delay = f64::from(self.pre_delay_smoother.process_sample(pre_target));
        let width = f64::from(self.width_smoother.process_sample(self.width));
        let mix = f64::from(self.mix_smoother.process_sample(self.mix));

        let pre_len = self.pre_delay_l.len();
        self.pre_write = advance(self.pre_write, pre_len);
        self.pre_delay_l[self.pre_write] = dry_l;
        self.pre_delay_r[self.pre_write] = dry_r;

        let [in_l, in_r] = read_linear(
            [&self.pre_delay_l, &self.pre_delay_r],
            self.pre_write,
            pre_delay,
        )
        .map(f64::from);

        let mut tapped = [0.0_f64; LINES];
        for (i, tap) in tapped.iter_mut().enumerate() {
            let target = self.delay_lengths[i] as f32;
            let delay = f64::from(self.delay_smoothers[i].process_sample(target))
                .clamp(1.0, self.max_line_delay_samples as f64);
            let [raw] = read_linear([&self.lines[i]], self.writes[i], (delay - 1.0).max(0.0))
                .map(f64::from);
            let filtered = raw * (1.0 - self.damp_coeff) + self.damp_state[i] * self.damp_coeff;
            let clean = flush_tiny_f64(filtered);
            self.damp_state[i] = clean;
            *tap = clean * self.feedback_gains[i];
        }

        let raw_l = 0.5 * (tapped[0] + tapped[2] - tapped[4] - tapped[6]);
        let raw_r = 0.5 * (tapped[1] - tapped[3] + tapped[5] - tapped[7]);
        let mid = 0.5 * (raw_l + raw_r);
        let side = 0.5 * (raw_l - raw_r) * width;
        let wet_l = mid + side;
        let wet_r = mid - side;

        let mut mixed = tapped;
        hadamard8(&mut mixed);

        let inj_l = [0.5 * in_l, -0.5 * in_l, 0.5 * in_l, -0.5 * in_l];
        let inj_r = [0.5 * in_r, -0.5 * in_r, 0.5 * in_r, -0.5 * in_r];
        for i in 0..LINES {
            let inj = if i % 2 == 0 {
                inj_l[i / 2]
            } else {
                inj_r[i / 2]
            };
            let line_len = self.lines[i].len();
            self.writes[i] = advance(self.writes[i], line_len);
            self.lines[i][self.writes[i]] = flush_tiny(finite((mixed[i] + inj) as f32, 0.0));
        }

        if mix <= 0.0 && self.mix <= 0.0 {
            return (dry_l, dry_r);
        }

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
        let rate_scale = rate / 48_000.0;
        let size_scale = 0.4 + 0.6 * f64::from(self.size);
        let decay = f64::from(self.decay_s);
        let max_line = self.max_line_delay_samples.max(32);

        for (i, &base_delay) in BASE_DELAYS_48K.iter().enumerate() {
            let raw = ((base_delay as f64) * rate_scale * size_scale).round() as usize;
            let mut candidate = raw.clamp(17, max_line.saturating_sub(2));
            if candidate % 2 == 0 {
                candidate = (candidate + 1).min(max_line.saturating_sub(1));
            }
            let mut attempts = 0;
            while attempts < 256 && !is_coprime_with(&self.delay_lengths[..i], candidate) {
                candidate += 2;
                if candidate >= max_line {
                    candidate = raw.clamp(17, max_line.saturating_sub(2)) | 1;
                    break;
                }
                attempts += 1;
            }
            self.delay_lengths[i] = candidate;
            let exponent = -3.0 * (candidate as f64) / (decay * rate);
            self.feedback_gains[i] = 10.0_f64.powf(exponent).clamp(0.0, 0.9999);
        }

        self.damp_coeff = f64::from(self.damp) * 0.85;
    }

    pub fn snap_smoothers(&mut self) {
        for i in 0..LINES {
            self.delay_smoothers[i].reset(self.delay_lengths[i] as f32);
        }
        let pre_target = ((f64::from(self.pre_delay_ms) / 1000.0) * f64::from(self.sample_rate))
            .clamp(0.0, self.max_pre_delay_samples as f64) as f32;
        self.pre_delay_smoother.reset(pre_target);
        self.width_smoother.reset(self.width);
        self.mix_smoother.reset(self.mix);
    }
}

fn hadamard8(x: &mut [f64; LINES]) {
    for i in (0..LINES).step_by(2) {
        let (a, b) = (x[i], x[i + 1]);
        x[i] = a + b;
        x[i + 1] = a - b;
    }
    for base in [0, 4] {
        for i in 0..2 {
            let (a, b) = (x[base + i], x[base + i + 2]);
            x[base + i] = a + b;
            x[base + i + 2] = a - b;
        }
    }
    for i in 0..4 {
        let (a, b) = (x[i], x[i + 4]);
        x[i] = (a + b) * HADAMARD_NORM;
        x[i + 4] = (a - b) * HADAMARD_NORM;
    }
}

fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn is_coprime_with(prior: &[usize], candidate: usize) -> bool {
    prior.iter().all(|&other| gcd(other, candidate) == 1)
}

fn advance(write: usize, len: usize) -> usize {
    let next = write + 1;
    if next == len {
        0
    } else {
        next
    }
}

fn read_linear<const N: usize>(channels: [&[f32]; N], write: usize, delay: f64) -> [f32; N] {
    let len = channels[0].len();
    if len <= 2 {
        return [0.0; N];
    }
    let delay = if delay.is_finite() {
        delay.clamp(0.0, (len - 2) as f64)
    } else {
        0.0
    };
    let whole = delay.floor();
    let frac = (delay - whole) as f32;
    let offset = whole as usize;
    let newer = if write >= offset {
        write - offset
    } else {
        write + len - offset
    };
    let older = if newer == 0 { len - 1 } else { newer - 1 };
    channels.map(|buffer| {
        let a = buffer[newer];
        let b = buffer[older];
        flush_tiny(finite(a + (b - a) * frac, 0.0))
    })
}

fn flush_tiny_f64(value: f64) -> f64 {
    if !value.is_finite() || value.abs() < 1.0e-30 {
        0.0
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_linear_matches_scalar_modulo_bit_for_bit() {
        let left = [0.7, -0.2, 0.1, 0.9, -0.4, 0.6, -0.8, 0.3, 0.0, 0.5, -1.0];
        let mut right = left;
        right.reverse();
        let edges = [
            -1.5,
            -0.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
        ];
        for len in [2, 3, 8, 11] {
            let channels = [&left[..len], &right[..len]];
            let sweep = (0..=len).flat_map(|n| [n as f64, n as f64 + 0.37]);
            for delay in edges.into_iter().chain(sweep) {
                for write in 0..len {
                    let expected = channels.map(|buffer| {
                        if len <= 2 {
                            return 0.0;
                        }
                        let d = if delay.is_finite() {
                            delay.clamp(0.0, (len - 2) as f64)
                        } else {
                            0.0
                        };
                        let base = d.floor() as usize;
                        let t = (d - d.floor()) as f32;
                        let newer = (write + len - (base % len)) % len;
                        let a = buffer[newer];
                        let b = buffer[(newer + len - 1) % len];
                        flush_tiny(finite(a + (b - a) * t, 0.0))
                    });
                    let actual = read_linear(channels, write, delay);
                    let [mono] = read_linear([channels[0]], write, delay);
                    assert_eq!(mono.to_bits(), expected[0].to_bits());
                    assert_eq!(
                        actual.map(f32::to_bits),
                        expected.map(f32::to_bits),
                        "len={len} write={write} delay={delay}"
                    );
                }
            }
        }
    }

    #[test]
    fn ring_writes_wrap_at_capacity() {
        let mut fx = FdnReverb::new(48_000.0);
        let pre = fx.pre_delay_l.len();
        let line = fx.lines[0].len();
        fx.pre_write = pre - 2;
        fx.writes.fill(line - 2);
        for n in 1..=4 {
            fx.process_frame(0.5, -0.25);
            assert_eq!(fx.pre_write, (pre - 2 + n) % pre);
            assert_eq!(fx.writes, [(line - 2 + n) % line; LINES]);
        }
    }
}
