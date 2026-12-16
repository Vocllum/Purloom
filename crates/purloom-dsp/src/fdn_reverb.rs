use crate::audio_rate_interp::AudioRateSmoother;
use crate::dynamics::finite;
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
        self.process_frame_with::<false>(left, right, &[0; LINES])
    }

    #[inline]
    fn process_frame_with<const FIXED: bool>(
        &mut self,
        left: f32,
        right: f32,
        offsets: &[usize; LINES],
    ) -> (f32, f32) {
        let dry_l = clean_f32(left);
        let dry_r = clean_f32(right);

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
            let [raw] = if FIXED {
                read_linear_at([&self.lines[i]], self.writes[i], offsets[i], 0.0)
            } else {
                let target = self.delay_lengths[i] as f32;
                let delay = f64::from(self.delay_smoothers[i].process_sample(target))
                    .clamp(1.0, self.max_line_delay_samples as f64);
                read_linear([&self.lines[i]], self.writes[i], (delay - 1.0).max(0.0))
            };
            let raw = f64::from(raw);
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
            self.lines[i][self.writes[i]] = clean_f32((mixed[i] + inj) as f32);
        }

        if mix <= 0.0 && self.mix <= 0.0 {
            return (dry_l, dry_r);
        }

        let out_l = f64::from(dry_l) * (1.0 - mix) + wet_l * mix;
        let out_r = f64::from(dry_r) * (1.0 - mix) + wet_r * mix;
        (clean_f32(out_l as f32), clean_f32(out_r as f32))
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        let samples = left[..frames].iter_mut().zip(&mut right[..frames]);
        if frames > 1 {
            if let Some(offsets) = self.settled_line_offsets() {
                for (l, r) in samples {
                    (*l, *r) = self.process_frame_with::<true>(*l, *r, &offsets);
                }
                return;
            }
        }
        for (l, r) in samples {
            (*l, *r) = self.process_frame(*l, *r);
        }
    }

    fn settled_line_offsets(&self) -> Option<[usize; LINES]> {
        let mut offsets = [0; LINES];
        for (i, offset) in offsets.iter_mut().enumerate() {
            let target = self.delay_lengths[i] as f32;
            let len = self.lines[i].len();
            if len <= 2 || target < 1.0 || !self.delay_smoothers[i].holds(target) {
                return None;
            }
            let delay = f64::from(target).clamp(1.0, self.max_line_delay_samples as f64) - 1.0;
            *offset = delay.clamp(0.0, (len - 2) as f64) as usize;
        }
        Some(offsets)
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
    read_linear_at(channels, write, whole as usize, frac)
}

#[inline]
fn read_linear_at<const N: usize>(
    channels: [&[f32]; N],
    write: usize,
    offset: usize,
    frac: f32,
) -> [f32; N] {
    let len = channels[0].len();
    let newer = if write >= offset {
        write - offset
    } else {
        write + len - offset
    };
    let older = if newer == 0 { len - 1 } else { newer - 1 };
    channels.map(|buffer| {
        let a = buffer[newer];
        let b = buffer[older];
        clean_f32(a + (b - a) * frac)
    })
}

#[inline]
fn clean_f32(value: f32) -> f32 {
    let magnitude = value.to_bits() & 0x7fff_ffff;
    if (1.0e-30_f32.to_bits()..f32::INFINITY.to_bits()).contains(&magnitude) {
        value
    } else {
        0.0
    }
}

#[inline]
fn flush_tiny_f64(value: f64) -> f64 {
    let magnitude = value.to_bits() & 0x7fff_ffff_ffff_ffff;
    if (1.0e-30_f64.to_bits()..f64::INFINITY.to_bits()).contains(&magnitude) {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dynamics::flush_tiny;

    #[test]
    fn integer_cleanup_matches_scalar_finite_and_tiny_boundaries() {
        let low = 1.0e-30_f32.to_bits();
        let high = f32::INFINITY.to_bits();
        for sign in [0, 1 << 31] {
            for mag in [
                0,
                1,
                0x7f_ffff,
                low - 1,
                low,
                low + 1,
                high - 1,
                high,
                high + 1,
                0x7fff_ffff,
            ] {
                let x = f32::from_bits(sign | mag);
                assert_eq!(clean_f32(x).to_bits(), flush_tiny(finite(x, 0.0)).to_bits());
            }
        }
        let low = 1.0e-30_f64.to_bits();
        let high = f64::INFINITY.to_bits();
        for sign in [0, 1 << 63] {
            for mag in [
                0,
                1,
                0xf_ffff_ffff_ffff,
                low - 1,
                low,
                low + 1,
                high - 1,
                high,
                high + 1,
                0x7fff_ffff_ffff_ffff,
            ] {
                let x = f64::from_bits(sign | mag);
                let old = if !x.is_finite() || x.abs() < 1.0e-30 {
                    0.0
                } else {
                    x
                };
                assert_eq!(flush_tiny_f64(x).to_bits(), old.to_bits());
            }
        }
    }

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

    fn samples_match(left: &[f32], right: &[f32]) -> bool {
        left.iter()
            .map(|x| x.to_bits())
            .eq(right.iter().map(|x| x.to_bits()))
    }

    fn assert_reverb_state(a: &FdnReverb, b: &FdnReverb) {
        assert_eq!(
            (a.pre_write, a.writes, a.delay_lengths),
            (b.pre_write, b.writes, b.delay_lengths)
        );
        assert_eq!(
            (a.max_pre_delay_samples, a.max_line_delay_samples),
            (b.max_pre_delay_samples, b.max_line_delay_samples)
        );
        for (i, (left, right)) in a
            .lines
            .iter()
            .zip(&b.lines)
            .chain([
                (&a.pre_delay_l, &b.pre_delay_l),
                (&a.pre_delay_r, &b.pre_delay_r),
            ])
            .enumerate()
        {
            assert!(samples_match(left, right), "delay buffer {i}");
        }
        assert_eq!(
            a.damp_state.map(f64::to_bits),
            b.damp_state.map(f64::to_bits)
        );
        assert_eq!(
            a.feedback_gains.map(f64::to_bits),
            b.feedback_gains.map(f64::to_bits)
        );
        assert_eq!(a.damp_coeff.to_bits(), b.damp_coeff.to_bits());
        let params = |fx: &FdnReverb| {
            [
                fx.sample_rate,
                fx.pre_delay_ms,
                fx.size,
                fx.decay_s,
                fx.damp,
                fx.width,
                fx.mix,
            ]
            .map(f32::to_bits)
        };
        assert_eq!(params(a), params(b));
        let states = |fx: &FdnReverb| fx.delay_smoothers.map(|s| s.state_bits());
        assert_eq!(states(a), states(b));
        for (left, right) in [
            (&a.pre_delay_smoother, &b.pre_delay_smoother),
            (&a.width_smoother, &b.width_smoother),
            (&a.mix_smoother, &b.mix_smoother),
        ] {
            assert_eq!(left.state_bits(), right.state_bits());
        }
    }

    fn compare_scalar(block: &mut FdnReverb, scalar: &mut FdnReverb, frames: usize) {
        let sample = |i: usize| match i % 41 {
            0 => f32::MAX,
            1 => -f32::MAX,
            2 => -0.0,
            3 => f32::NAN,
            4 => f32::INFINITY,
            5 => f32::NEG_INFINITY,
            6 => f32::from_bits(1),
            _ => ((i % 117) as f32 - 58.0) * 0.013,
        };
        let mut left: Vec<_> = (0..frames + 1).map(sample).collect();
        let mut right: Vec<_> = (0..frames).map(|i| sample(i + 30)).collect();
        let mut scalar_l = left.clone();
        let mut scalar_r = right.clone();
        for (l, r) in scalar_l.iter_mut().zip(&mut scalar_r) {
            (*l, *r) = scalar.process_frame(*l, *r);
        }
        block.process(&mut left, &mut right);
        assert!(left[..frames].iter().chain(&right).all(|s| s.is_finite()));
        assert!(
            samples_match(&left, &scalar_l),
            "left channel or untouched suffix"
        );
        assert!(samples_match(&right, &scalar_r), "right channel");
        assert_reverb_state(block, scalar);
    }

    #[test]
    fn fdn_block_matches_scalar_after_automation_rate_reset_and_clone_from() {
        for rate in [1.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let mut block = FdnReverb::new(rate);
            block.pre_write = block.pre_delay_l.len() - 2;
            block.writes.fill(block.lines[0].len() - 2);
            let mut scalar = block.clone();
            for frames in [0, 1, 31, 128, 7000] {
                compare_scalar(&mut block, &mut scalar, frames);
            }
            for fx in [&mut block, &mut scalar] {
                fx.set(11.37, 0.91, f32::INFINITY, -0.0, 0.5, 1.0);
            }
            compare_scalar(&mut block, &mut scalar, 1027);
            let mut copy = FdnReverb::new(240_000.0);
            copy.clone_from(&block);
            compare_scalar(&mut copy, &mut scalar, 65);
            for fx in [&mut copy, &mut scalar] {
                fx.set_sample_rate(88_200.0);
            }
            compare_scalar(&mut copy, &mut scalar, 4100);
            for fx in [&mut copy, &mut scalar] {
                fx.set(f32::NAN, 0.28, 0.31, 0.47, -0.0, -0.0);
                fx.reset();
            }
            compare_scalar(&mut copy, &mut scalar, 97);
            for fx in [&mut copy, &mut scalar] {
                fx.set(2.15, 0.28, 0.31, 0.47, 0.77, 1.0);
                fx.snap_smoothers();
            }
            compare_scalar(&mut copy, &mut scalar, 8193);
        }
    }

    #[test]
    fn fdn_block_keeps_unrounded_smoother_state() {
        let mut block = FdnReverb::new(48_000.0);
        let target = block.delay_lengths[0] as f32;
        let smoother = &mut block.delay_smoothers[0];
        smoother.reset(f32::from_bits(target.to_bits() + 1));
        for _ in 0..512 {
            smoother.process_sample(target);
        }
        assert_eq!(smoother.value().to_bits(), target.to_bits());
        assert_ne!(smoother.state_bits()[0], f64::from(target).to_bits());
        let mut scalar = block.clone();
        assert!(block.settled_line_offsets().is_none());
        compare_scalar(&mut block, &mut scalar, 37);
    }

    #[test]
    fn fdn_block_resumes_fixed_taps_after_room_size_automation_settles() {
        let mut block = FdnReverb::new(48_000.0);
        block.set(3.0, 0.92, 1.0, 0.3, 0.7, 0.45);
        assert!(block.settled_line_offsets().is_none());
        let mut scalar = block.clone();
        compare_scalar(&mut block, &mut scalar, 32_768);
        assert!(block
            .delay_smoothers
            .iter()
            .zip(block.delay_lengths)
            .any(|(s, d)| s.state_bits()[0] != (d as f64).to_bits()));
        assert_eq!(
            block.settled_line_offsets(),
            Some(block.delay_lengths.map(|d| d - 1))
        );
        compare_scalar(&mut block, &mut scalar, 512);
        for fx in [&mut block, &mut scalar] {
            fx.set(3.0, 0.26, 1.0, 0.3, 0.7, 0.45);
        }
        assert!(block.settled_line_offsets().is_none());
        compare_scalar(&mut block, &mut scalar, 95);
    }

    #[test]
    fn fdn_block_preserves_the_two_sample_interpolation_and_short_ring_fallback() {
        check_extreme_and_short_lines();
        let _guard = crate::DenormalGuard::enter();
        check_extreme_and_short_lines();
    }

    fn check_extreme_and_short_lines() {
        let mut block = FdnReverb::new(48_000.0);
        let len = block.lines[0].len();
        let newer = len - (block.delay_lengths[0] - 1);
        block.lines[0][newer] = f32::MAX;
        block.lines[0][newer - 1] = -f32::MAX;
        let mut scalar = block.clone();
        assert_eq!(
            block.settled_line_offsets(),
            Some(block.delay_lengths.map(|d| d - 1))
        );
        compare_scalar(&mut block, &mut scalar, 32);
        for fx in [&mut block, &mut scalar] {
            fx.lines[0].truncate(2);
            fx.writes[0] = 1;
        }
        assert!(block.settled_line_offsets().is_none());
        compare_scalar(&mut block, &mut scalar, 32);
    }
}
