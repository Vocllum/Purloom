use std::f64::consts::TAU;

use crate::audio_rate_interp::catmull_rom;
use crate::dynamics::{finite, flush_tiny};
use crate::sample_rate::validated;

const MAX_DELAY_SECONDS: f64 = 4.5;
const MIN_TEMPO_BPM: f64 = 20.0;
const MAX_TEMPO_BPM: f64 = 300.0;
const MIN_TIME_MS: f32 = 1.0;
const MAX_TIME_MS: f32 = 2000.0;
const MIN_DAMP_HZ: f32 = 200.0;
const MAX_DAMP_HZ: f32 = 20_000.0;
const MAX_FEEDBACK: f32 = 0.95;
const DEFAULT_HP_HZ: f32 = 20.0;
const DELAY_SMOOTH_SECONDS: f64 = 0.020;
const PARAM_SMOOTH_SECONDS: f64 = 0.010;
const SILENCE_LN: f64 = 13.815_510_557_964_274;
const MAX_TAIL_SECONDS: f64 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteDivision {
    SixteenthTriplet,
    Sixteenth,
    EighthTriplet,
    SixteenthDotted,
    Eighth,
    QuarterTriplet,
    EighthDotted,
    Quarter,
    HalfTriplet,
    QuarterDotted,
    Half,
    WholeTriplet,
    HalfDotted,
    Whole,
    WholeDotted,
}

impl NoteDivision {
    pub const COUNT: usize = 15;

    pub const ALL: [Self; Self::COUNT] = [
        Self::SixteenthTriplet,
        Self::Sixteenth,
        Self::EighthTriplet,
        Self::SixteenthDotted,
        Self::Eighth,
        Self::QuarterTriplet,
        Self::EighthDotted,
        Self::Quarter,
        Self::HalfTriplet,
        Self::QuarterDotted,
        Self::Half,
        Self::WholeTriplet,
        Self::HalfDotted,
        Self::Whole,
        Self::WholeDotted,
    ];

    pub fn from_index(index: usize) -> Self {
        Self::ALL[index.min(Self::COUNT - 1)]
    }

    pub fn index(self) -> usize {
        match self {
            Self::SixteenthTriplet => 0,
            Self::Sixteenth => 1,
            Self::EighthTriplet => 2,
            Self::SixteenthDotted => 3,
            Self::Eighth => 4,
            Self::QuarterTriplet => 5,
            Self::EighthDotted => 6,
            Self::Quarter => 7,
            Self::HalfTriplet => 8,
            Self::QuarterDotted => 9,
            Self::Half => 10,
            Self::WholeTriplet => 11,
            Self::HalfDotted => 12,
            Self::Whole => 13,
            Self::WholeDotted => 14,
        }
    }

    pub fn beats(self) -> f64 {
        match self {
            Self::SixteenthTriplet => 1.0 / 6.0,
            Self::Sixteenth => 0.25,
            Self::EighthTriplet => 1.0 / 3.0,
            Self::SixteenthDotted => 0.375,
            Self::Eighth => 0.5,
            Self::QuarterTriplet => 2.0 / 3.0,
            Self::EighthDotted => 0.75,
            Self::Quarter => 1.0,
            Self::HalfTriplet => 4.0 / 3.0,
            Self::QuarterDotted => 1.5,
            Self::Half => 2.0,
            Self::WholeTriplet => 8.0 / 3.0,
            Self::HalfDotted => 3.0,
            Self::Whole => 4.0,
            Self::WholeDotted => 6.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FeedbackFilter {
    lp_state: f64,
    hp_y: f64,
    hp_prev_x: f64,
}

impl FeedbackFilter {
    fn reset(&mut self) {
        self.lp_state = 0.0;
        self.hp_y = 0.0;
        self.hp_prev_x = 0.0;
    }

    fn process(&mut self, input: f64, lp_coeff: f64, hp_coeff: f64) -> f64 {
        let lp = if lp_coeff > 0.0 {
            self.lp_state = input + (self.lp_state - input) * lp_coeff;
            flush_f64(self.lp_state)
        } else {
            self.lp_state = input;
            input
        };
        if hp_coeff > 0.0 {
            let hp = hp_coeff * (self.hp_y + lp - self.hp_prev_x);
            self.hp_prev_x = lp;
            self.hp_y = flush_f64(hp);
            self.hp_y
        } else {
            self.hp_prev_x = lp;
            self.hp_y = 0.0;
            lp
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct StereoDelay {
    sample_rate: f32,
    max_delay_samples: usize,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write: usize,
    sync: bool,
    division: NoteDivision,
    time_ms: f32,
    tempo_bpm: f64,
    feedback: f32,
    damp_hz: f32,
    hp_hz: f32,
    ping_pong: bool,
    width: f32,
    mix: f32,
    target_delay_samples: f64,
    delay_state: f64,
    delay_coeff: f64,
    param_coeff: f64,
    width_state: f64,
    mix_state: f64,
    lp_coeff: f64,
    hp_coeff: f64,
    filter_l: FeedbackFilter,
    filter_r: FeedbackFilter,
}

impl Clone for StereoDelay {
    fn clone(&self) -> Self {
        Self {
            sample_rate: self.sample_rate,
            max_delay_samples: self.max_delay_samples,
            buf_l: self.buf_l.clone(),
            buf_r: self.buf_r.clone(),
            write: self.write,
            sync: self.sync,
            division: self.division,
            time_ms: self.time_ms,
            tempo_bpm: self.tempo_bpm,
            feedback: self.feedback,
            damp_hz: self.damp_hz,
            hp_hz: self.hp_hz,
            ping_pong: self.ping_pong,
            width: self.width,
            mix: self.mix,
            target_delay_samples: self.target_delay_samples,
            delay_state: self.delay_state,
            delay_coeff: self.delay_coeff,
            param_coeff: self.param_coeff,
            width_state: self.width_state,
            mix_state: self.mix_state,
            lp_coeff: self.lp_coeff,
            hp_coeff: self.hp_coeff,
            filter_l: self.filter_l,
            filter_r: self.filter_r,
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
        self.sync = source.sync;
        self.division = source.division;
        self.time_ms = source.time_ms;
        self.tempo_bpm = source.tempo_bpm;
        self.feedback = source.feedback;
        self.damp_hz = source.damp_hz;
        self.hp_hz = source.hp_hz;
        self.ping_pong = source.ping_pong;
        self.width = source.width;
        self.mix = source.mix;
        self.target_delay_samples = source.target_delay_samples;
        self.delay_state = source.delay_state;
        self.delay_coeff = source.delay_coeff;
        self.param_coeff = source.param_coeff;
        self.width_state = source.width_state;
        self.mix_state = source.mix_state;
        self.lp_coeff = source.lp_coeff;
        self.hp_coeff = source.hp_coeff;
        self.filter_l = source.filter_l;
        self.filter_r = source.filter_r;
    }
}

impl StereoDelay {
    pub fn new(sample_rate: f32) -> Self {
        Self::with_max_seconds(sample_rate, MAX_DELAY_SECONDS)
    }

    pub fn with_max_seconds(sample_rate: f32, max_seconds: f64) -> Self {
        let rate = validated(sample_rate);
        let cap_seconds = if max_seconds.is_finite() {
            max_seconds.max(0.1)
        } else {
            MAX_DELAY_SECONDS
        };
        let max_delay_samples = (f64::from(rate.max(48_000.0)) * cap_seconds).ceil() as usize + 8;
        let mut delay = Self {
            sample_rate: rate,
            max_delay_samples,
            buf_l: vec![0.0; max_delay_samples + 8],
            buf_r: vec![0.0; max_delay_samples + 8],
            write: 0,
            sync: true,
            division: NoteDivision::Quarter,
            time_ms: 250.0,
            tempo_bpm: 120.0,
            feedback: 0.35,
            damp_hz: 8_000.0,
            hp_hz: DEFAULT_HP_HZ,
            ping_pong: false,
            width: 1.0,
            mix: 0.35,
            target_delay_samples: 0.0,
            delay_state: 0.0,
            delay_coeff: 0.0,
            param_coeff: 0.0,
            width_state: 1.0,
            mix_state: 0.35,
            lp_coeff: 0.0,
            hp_coeff: 0.0,
            filter_l: FeedbackFilter::default(),
            filter_r: FeedbackFilter::default(),
        };
        delay.update_coefficients();
        delay.snap_smoothers();
        delay
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        sync: bool,
        division: NoteDivision,
        time_ms: f32,
        tempo_bpm: f64,
        feedback: f32,
        damp_hz: f32,
        ping_pong: bool,
        width: f32,
        mix: f32,
    ) {
        self.sync = sync;
        self.division = division;
        self.time_ms = finite(time_ms, 250.0).clamp(MIN_TIME_MS, MAX_TIME_MS);
        self.tempo_bpm = if tempo_bpm.is_finite() {
            tempo_bpm.clamp(MIN_TEMPO_BPM, MAX_TEMPO_BPM)
        } else {
            120.0
        };
        self.feedback = finite(feedback, 0.0).clamp(-MAX_FEEDBACK, MAX_FEEDBACK);
        self.damp_hz = finite(damp_hz, 8_000.0).clamp(MIN_DAMP_HZ, MAX_DAMP_HZ);
        self.ping_pong = ping_pong;
        self.width = finite(width, 1.0).clamp(0.0, 1.0);
        self.mix = finite(mix, 0.35).clamp(0.0, 1.0);
        self.update_coefficients();
    }

    pub fn set_hp_hz(&mut self, hp_hz: f32) {
        self.hp_hz = if hp_hz.is_finite() {
            hp_hz.clamp(0.0, 1_000.0)
        } else {
            DEFAULT_HP_HZ
        };
        self.update_coefficients();
    }

    pub fn set_tempo_bpm(&mut self, tempo_bpm: f64) {
        if tempo_bpm.is_finite() && tempo_bpm > 0.0 {
            self.tempo_bpm = tempo_bpm.clamp(MIN_TEMPO_BPM, MAX_TEMPO_BPM);
            self.update_coefficients();
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let rate = validated(sample_rate);
        if (rate - self.sample_rate).abs() <= f32::EPSILON {
            return;
        }
        self.sample_rate = rate;
        self.update_coefficients();
        self.snap_smoothers();
    }

    pub fn snap_smoothers(&mut self) {
        self.delay_state = self.target_delay_samples;
        self.width_state = f64::from(self.width);
        self.mix_state = f64::from(self.mix);
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write = 0;
        self.filter_l.reset();
        self.filter_r.reset();
        self.snap_smoothers();
    }

    pub fn target_delay_samples(&self) -> f64 {
        self.target_delay_samples
    }

    pub fn tail_frames(&self) -> u64 {
        if self.mix <= 0.0 {
            return 0;
        }
        let rate = f64::from(self.sample_rate);
        let cap = (MAX_TAIL_SECONDS * rate).ceil();
        let delay = self.target_delay_samples.max(self.delay_state);
        let fb = f64::from(self.feedback.abs());
        let echoes = if fb < 1.0e-6 {
            1.0
        } else {
            (-SILENCE_LN / fb.ln()).ceil().max(1.0)
        };
        let frames = if self.ping_pong {
            delay * (echoes + 1.0) + 8.0
        } else {
            delay * echoes + 8.0
        };
        frames.min(cap).ceil().max(0.0) as u64
    }

    pub fn process_frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let dry_l = flush_tiny(finite(left, 0.0));
        let dry_r = flush_tiny(finite(right, 0.0));

        self.delay_state = self.target_delay_samples
            + (self.delay_state - self.target_delay_samples) * self.delay_coeff;
        self.width_state =
            f64::from(self.width) + (self.width_state - f64::from(self.width)) * self.param_coeff;
        self.mix_state =
            f64::from(self.mix) + (self.mix_state - f64::from(self.mix)) * self.param_coeff;

        let delay_samples = self.delay_state.clamp(1.0, self.max_delay_samples as f64);
        let read_delay = (delay_samples - 1.0).max(0.0);
        let [delayed_l, delayed_r] =
            read_catmull([&self.buf_l, &self.buf_r], self.write, read_delay).map(f64::from);

        let filtered_l = self
            .filter_l
            .process(delayed_l, self.lp_coeff, self.hp_coeff);
        let filtered_r = self
            .filter_r
            .process(delayed_r, self.lp_coeff, self.hp_coeff);
        let fb = f64::from(self.feedback);

        let (write_l, write_r) = if self.ping_pong {
            let mono = 0.5 * (f64::from(dry_l) + f64::from(dry_r));
            (mono + filtered_r * fb, filtered_l * fb)
        } else {
            (
                f64::from(dry_l) + filtered_l * fb,
                f64::from(dry_r) + filtered_r * fb,
            )
        };

        self.write += 1;
        if self.write == self.buf_l.len() {
            self.write = 0;
        }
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
        let seconds = if self.sync {
            self.division.beats() * 60.0 / self.tempo_bpm
        } else {
            f64::from(self.time_ms) / 1000.0
        };
        self.target_delay_samples = (seconds * rate).clamp(1.0, self.max_delay_samples as f64);
        self.delay_coeff = (-1.0 / (DELAY_SMOOTH_SECONDS * rate)).exp();
        self.param_coeff = (-1.0 / (PARAM_SMOOTH_SECONDS * rate)).exp();
        let damp_hz = f64::from(self.damp_hz);
        self.lp_coeff = if damp_hz >= 0.49 * rate {
            0.0
        } else {
            (-TAU * damp_hz / rate).exp()
        };
        let hp_hz = f64::from(self.hp_hz);
        self.hp_coeff = if hp_hz <= 0.0 {
            0.0
        } else {
            1.0 / (1.0 + TAU * hp_hz.min(0.45 * rate) / rate)
        };
    }
}

fn read_catmull(channels: [&[f32]; 2], write: usize, delay: f64) -> [f32; 2] {
    let len = channels[0].len();
    if len <= 6 {
        return [0.0; 2];
    }
    let delay = if delay.is_finite() {
        delay.clamp(0.0, (len - 5) as f64)
    } else {
        0.0
    };
    let whole = delay.floor();
    let t = (delay - whole) as f32;
    let base = whole as usize;
    let idx = |back: usize| {
        if write >= back {
            write - back
        } else {
            write + len - back
        }
    };
    let i0 = idx(base.saturating_sub(1));
    let i1 = idx(base);
    let i2 = idx(base + 1);
    let i3 = idx(base + 2);
    channels.map(|buffer| catmull_rom(buffer[i0], buffer[i1], buffer[i2], buffer[i3], t))
}

fn flush_f64(value: f64) -> f64 {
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
    fn ring_catmull_matches_scalar_modulo_bit_for_bit() {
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
        for len in [6, 7, 8, 11] {
            let channels = [&left[..len], &right[..len]];
            let sweep = (0..=len).flat_map(|n| [n as f64, n as f64 + 0.37]);
            for delay in edges.into_iter().chain(sweep) {
                for write in 0..len {
                    let expected = channels.map(|buffer| {
                        if len <= 6 {
                            return 0.0;
                        }
                        let d = if delay.is_finite() {
                            delay.clamp(0.0, (len - 5) as f64)
                        } else {
                            0.0
                        };
                        let base = d.floor() as usize;
                        let t = (d - d.floor()) as f32;
                        let sample = |offset: isize| {
                            let back = (base as isize + offset).max(0) as usize;
                            buffer[(write + len - (back % len)) % len]
                        };
                        catmull_rom(sample(-1), sample(0), sample(1), sample(2), t)
                    });
                    let actual = read_catmull(channels, write, delay);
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
        let mut fx = StereoDelay::with_max_seconds(48_000.0, 0.1);
        let len = fx.buf_l.len();
        fx.write = len - 2;
        for n in 1..=4 {
            fx.process_frame(0.5, -0.25);
            assert_eq!(fx.write, (len - 2 + n) % len);
            assert_eq!([fx.buf_l[fx.write], fx.buf_r[fx.write]], [0.5, -0.25]);
        }
    }
}
