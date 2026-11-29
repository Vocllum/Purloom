use crate::audio_rate_interp::catmull_rom;
use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;
use crate::units::{db_to_gain, gain_to_db};

const TP_DELAY: usize = 6;
const Q32_ONE: u64 = 1u64 << 32;

// 48-tap 4-phase Kaiser-windowed (beta=7.5) Nyquist-sinc 4x interpolator; Phase 0 is exact x[n-6].
const TP_PHASE_1: [f64; 12] = [
    -3.681_079_133_938_626_7e-4,
    3.320_996_980_370_745e-3,
    -1.318_244_534_237_773_7e-2,
    3.779_369_392_490_545_4e-2,
    -9.499_858_805_416_377e-2,
    2.841_229_020_854_302_3e-1,
    8.948_802_549_525_011e-1,
    -1.545_134_411_333_421_2e-1,
    6.019_885_832_592_64e-2,
    -2.293_953_442_136_178_3e-2,
    7.002_895_963_696_072e-3,
    -1.317_485_368_190_673_7e-3,
];

const TP_PHASE_2: [f64; 12] = [
    -1.051_095_409_191_401_4e-3,
    6.937_701_207_995_99e-3,
    -2.479_336_138_421_507_6e-2,
    6.764_520_217_004_412e-2,
    -1.700_562_254_517_955e-1,
    6.213_177_788_671_618e-1,
    6.213_177_788_671_618e-1,
    -1.700_562_254_517_955e-1,
    6.764_520_217_004_412e-2,
    -2.479_336_138_421_507_6e-2,
    6.937_701_207_995_99e-3,
    -1.051_095_409_191_401_4e-3,
];

const TP_PHASE_3: [f64; 12] = [
    -1.317_485_368_190_673_7e-3,
    7.002_895_963_696_072e-3,
    -2.293_953_442_136_178_3e-2,
    6.019_885_832_592_64e-2,
    -1.545_134_411_333_421_2e-1,
    8.948_802_549_525_011e-1,
    2.841_229_020_854_302_3e-1,
    -9.499_858_805_416_377e-2,
    3.779_369_392_490_545_4e-2,
    -1.318_244_534_237_773_7e-2,
    3.320_996_980_370_745e-3,
    -3.681_079_133_938_626_7e-4,
];

fn detect_true_peak_48(hist: &[f32; 12]) -> f32 {
    let mut peak = f64::from(hist[TP_DELAY].abs());
    let mut acc1 = 0.0;
    let mut acc2 = 0.0;
    let mut acc3 = 0.0;
    for k in 0..12 {
        let s = f64::from(hist[k]);
        acc1 += s * TP_PHASE_1[k];
        acc2 += s * TP_PHASE_2[k];
        acc3 += s * TP_PHASE_3[k];
    }
    peak = peak.max(acc1.abs()).max(acc2.abs()).max(acc3.abs());
    peak as f32
}

// Catmull-Rom curvature compensation calibrated for fs/4 pi/4 and startup edge peak estimation.
const CUBIC_BULGE_GAIN: f64 = 1.73;
// One-sided 3-point quadratic curvature compensation for 1-frame lookahead.
const QUAD_BULGE_GAIN: f64 = 2.60;

fn cubic_calibrated_peak(y0: f32, y1: f32, y2: f32, y3: f32) -> f32 {
    let mut peak = y1.abs().max(y2.abs());
    let fy1 = f64::from(y1);
    let fy2 = f64::from(y2);
    for &mu in &[0.25f32, 0.5, 0.75] {
        let cr = f64::from(catmull_rom(y0, y1, y2, y3, mu));
        let lin = fy1 + (fy2 - fy1) * f64::from(mu);
        let est = (lin + CUBIC_BULGE_GAIN * (cr - lin)).abs() as f32;
        peak = peak.max(est);
    }
    peak
}

fn quadratic_calibrated_peak(y0: f32, y1: f32, y2: f32) -> f32 {
    let mut peak = y1.abs().max(y2.abs());
    let fy0 = f64::from(y0);
    let fy1 = f64::from(y1);
    let fy2 = f64::from(y2);
    let curvature = fy2 - 2.0 * fy1 + fy0;
    for &mu in &[0.25f64, 0.5, 0.75] {
        let lin = fy1 + (fy2 - fy1) * mu;
        let bulge = 0.5 * mu * (mu - 1.0) * curvature;
        let est = (lin + QUAD_BULGE_GAIN * bulge).abs() as f32;
        peak = peak.max(est);
    }
    peak
}

fn detect_cubic_peak(hist: &[f32; 12], lookahead: usize) -> f32 {
    if lookahead == 1 {
        return cubic_calibrated_peak(hist[3], hist[2], hist[1], hist[0])
            .max(quadratic_calibrated_peak(hist[2], hist[1], hist[0]));
    }
    cubic_calibrated_peak(hist[3], hist[2], hist[1], hist[0])
}

/// Stereo-linked lookahead true-peak limiter with exact PDC latency reporting.
#[derive(Clone, Debug, PartialEq)]
pub struct TruePeakLimiter {
    max_lookahead: usize,
    lookahead_frames: usize,
    w1: usize,
    avg_len: usize,
    audio_l: Vec<f32>,
    audio_r: Vec<f32>,
    audio_write: usize,
    tp_hist_l: [f32; 12],
    tp_hist_r: [f32; 12],
    deque: Vec<(u64, f32)>,
    dq_mask: usize,
    dq_head: usize,
    dq_len: usize,
    avg_ring: Vec<u64>,
    avg_idx: usize,
    avg_sum: u64,
    sample_index: u64,
    release_coeff: f64,
    release_gain: f64,
    limit_linear: f32,
    input_gain: f32,
    last_gain_db: f32,
}

impl TruePeakLimiter {
    pub fn new(max_lookahead_frames: usize) -> Self {
        let audio_len = max_lookahead_frames.saturating_add(1);
        let dq_cap = max_lookahead_frames
            .saturating_add(16)
            .checked_next_power_of_two()
            .unwrap_or(1 << 20);
        let avg_cap = max_lookahead_frames.saturating_add(16);
        let mut limiter = Self {
            max_lookahead: max_lookahead_frames,
            lookahead_frames: 0,
            w1: 0,
            avg_len: 1,
            audio_l: vec![0.0; audio_len],
            audio_r: vec![0.0; audio_len],
            audio_write: 0,
            tp_hist_l: [0.0; 12],
            tp_hist_r: [0.0; 12],
            deque: vec![(0, 1.0); dq_cap],
            dq_mask: dq_cap - 1,
            dq_head: 0,
            dq_len: 0,
            avg_ring: vec![Q32_ONE; avg_cap],
            avg_idx: 0,
            avg_sum: Q32_ONE,
            sample_index: 0,
            release_coeff: 0.0,
            release_gain: 1.0,
            limit_linear: 1.0,
            input_gain: 1.0,
            last_gain_db: 0.0,
        };
        limiter.set(0.0, -0.3, 0.005, 0.05, 48_000.0);
        limiter
    }

    pub fn max_lookahead_frames(&self) -> usize {
        self.max_lookahead
    }

    pub fn set(
        &mut self,
        threshold_db: f32,
        ceiling_db: f32,
        lookahead_seconds: f32,
        release_seconds: f32,
        sample_rate: f32,
    ) {
        let rate = validated(sample_rate);
        let threshold = finite(threshold_db, 0.0).clamp(-60.0, 0.0);
        let ceiling = finite(ceiling_db, -0.3).clamp(-60.0, 0.0);
        self.limit_linear = db_to_gain(threshold.min(ceiling));

        let lookahead_sec = finite(lookahead_seconds, 0.005).max(0.0);
        let target_frames = (f64::from(lookahead_sec) * f64::from(rate)).round() as usize;
        self.set_lookahead_frames(target_frames);

        let release_sec = finite(release_seconds, 0.05).max(0.0);
        let rel_samples = f64::from(release_sec) * f64::from(rate);
        self.release_coeff = if rel_samples >= 1.0 {
            0.001_f64.powf(1.0 / rel_samples)
        } else {
            0.0
        };
    }

    pub fn set_lookahead_frames(&mut self, frames: usize) {
        // Real-time: reuses pre-allocated ring buffers without heap allocation.
        let clamped = frames.min(self.max_lookahead);
        if clamped == self.lookahead_frames && self.avg_len > 0 {
            return;
        }
        self.lookahead_frames = clamped;
        let (w1, w2) = if clamped >= TP_DELAY {
            let w = clamped - TP_DELAY;
            if w == 0 {
                (1, 0)
            } else if w == 1 {
                (2, 1)
            } else {
                let h = (w / 2).min(4);
                (w + h, w - h)
            }
        } else if clamped >= 2 {
            let w = clamped - 2;
            if w == 0 {
                (1, 0)
            } else if w == 1 {
                (2, 1)
            } else {
                let h = (w / 2).min(2);
                (w + h, w - h)
            }
        } else if clamped == 1 {
            (1, 0)
        } else {
            (0, 0)
        };
        self.w1 = w1;
        self.avg_len = w2 + 1;
        let q_init = ((self.release_gain.clamp(0.0, 1.0)) * Q32_ONE as f64).floor() as u64;
        self.avg_ring[..self.avg_len].fill(q_init);
        self.avg_idx = 0;
        self.avg_sum = q_init * self.avg_len as u64;
        self.dq_head = 0;
        self.dq_len = 0;
    }

    pub fn set_input_gain_db(&mut self, gain_db: f32) {
        let clamped = finite(gain_db, 0.0).clamp(-24.0, 48.0);
        self.input_gain = db_to_gain(clamped);
    }

    pub fn latency_frames(&self) -> u32 {
        self.lookahead_frames as u32
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.last_gain_db
    }

    pub fn reset(&mut self) {
        self.audio_l.fill(0.0);
        self.audio_r.fill(0.0);
        self.audio_write = 0;
        self.tp_hist_l = [0.0; 12];
        self.tp_hist_r = [0.0; 12];
        self.dq_head = 0;
        self.dq_len = 0;
        self.avg_ring[..self.avg_len].fill(Q32_ONE);
        self.avg_idx = 0;
        self.avg_sum = Q32_ONE * self.avg_len as u64;
        self.sample_index = 0;
        self.release_gain = 1.0;
        self.last_gain_db = 0.0;
    }

    fn push_deque(&mut self, idx: u64, gain: f32) {
        while self.dq_len > 0 {
            let back_pos = (self.dq_head + self.dq_len - 1) & self.dq_mask;
            if self.deque[back_pos].1 >= gain {
                self.dq_len -= 1;
            } else {
                break;
            }
        }
        let insert_pos = (self.dq_head + self.dq_len) & self.dq_mask;
        self.deque[insert_pos] = (idx, gain);
        self.dq_len += 1;

        let window = self.w1 as u64;
        while self.dq_len > 1 && idx.saturating_sub(self.deque[self.dq_head].0) > window {
            self.dq_head = (self.dq_head + 1) & self.dq_mask;
            self.dq_len -= 1;
        }
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let in_l = flush_tiny(finite(finite(left, 0.0) * self.input_gain, 0.0));
        let in_r = flush_tiny(finite(finite(right, 0.0) * self.input_gain, 0.0));

        let cap = self.audio_l.len();
        self.audio_l[self.audio_write] = in_l;
        self.audio_r[self.audio_write] = in_r;

        self.tp_hist_l.copy_within(0..11, 1);
        self.tp_hist_l[0] = in_l;
        self.tp_hist_r.copy_within(0..11, 1);
        self.tp_hist_r[0] = in_r;

        let peak = if self.lookahead_frames >= TP_DELAY {
            detect_true_peak_48(&self.tp_hist_l).max(detect_true_peak_48(&self.tp_hist_r))
        } else if self.lookahead_frames > 0 {
            detect_cubic_peak(&self.tp_hist_l, self.lookahead_frames)
                .max(detect_cubic_peak(&self.tp_hist_r, self.lookahead_frames))
        } else {
            in_l.abs().max(in_r.abs())
        };

        let g_req = if peak > self.limit_linear {
            (self.limit_linear / peak.max(1.0e-12)).clamp(0.0, 1.0)
        } else {
            1.0
        };

        // Monotonic deque + exponential release + Q32 boxcar average keeps gain <= g_req across peak neighborhood.
        let idx = self.sample_index;
        self.sample_index = self.sample_index.wrapping_add(1);
        self.push_deque(idx, g_req);
        let g_min = f64::from(self.deque[self.dq_head].1);

        if g_min < self.release_gain {
            self.release_gain = g_min;
        } else {
            self.release_gain = g_min + (self.release_gain - g_min) * self.release_coeff;
        }
        if !self.release_gain.is_finite() {
            self.release_gain = 1.0;
        }

        let q = ((self.release_gain.clamp(0.0, 1.0)) * Q32_ONE as f64).floor() as u64;
        let q = q.min(Q32_ONE);
        self.avg_sum = self.avg_sum - self.avg_ring[self.avg_idx] + q;
        self.avg_ring[self.avg_idx] = q;
        self.avg_idx += 1;
        if self.avg_idx >= self.avg_len {
            self.avg_idx = 0;
        }

        let g_smooth = (self.avg_sum / self.avg_len as u64) as f32 / Q32_ONE as f32;
        self.last_gain_db = if g_smooth >= 1.0 {
            0.0
        } else {
            gain_to_db(g_smooth).min(0.0)
        };

        let read_idx = (self.audio_write + cap - self.lookahead_frames) % cap;
        let delayed_l = self.audio_l[read_idx];
        let delayed_r = self.audio_r[read_idx];
        self.audio_write += 1;
        if self.audio_write >= cap {
            self.audio_write = 0;
        }

        let mut out_l = flush_tiny(finite(delayed_l * g_smooth, 0.0));
        let mut out_r = flush_tiny(finite(delayed_r * g_smooth, 0.0));
        if self.lookahead_frames == 0 {
            out_l = out_l.clamp(-self.limit_linear, self.limit_linear);
            out_r = out_r.clamp(-self.limit_linear, self.limit_linear);
        }
        (out_l, out_r)
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        for (l, r) in left[..frames].iter_mut().zip(right[..frames].iter_mut()) {
            let (out_l, out_r) = self.process_frame(*l, *r);
            *l = out_l;
            *r = out_r;
        }
    }
}
