use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use crate::audio_rate_interp::catmull_rom;
use crate::sample_rate::validated;
use crate::units::equal_power_pan;

pub const WAVETABLE_SIZE: usize = 2048;
pub const WAVETABLE_FRAMES_PER_BANK: usize = 4;
pub const WAVETABLE_MIP_LEVELS: usize = 11;
pub const WAVETABLE_MAX_UNISON: usize = 7;

const TABLE_MASK: usize = WAVETABLE_SIZE - 1;
const MAX_HARMONIC: usize = WAVETABLE_SIZE / 2;
const NYQUIST_SAFE_RATIO: f32 = 0.24;
const DENORMAL_FLOOR: f32 = 1e-24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WavetableBank {
    #[default]
    AnalogMorph,
    Formant,
    DigitalBell,
    WarmPad,
}

impl WavetableBank {
    pub const COUNT: usize = 4;

    pub const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Formant,
            2 => Self::DigitalBell,
            3 => Self::WarmPad,
            _ => Self::AnalogMorph,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::AnalogMorph => 0,
            Self::Formant => 1,
            Self::DigitalBell => 2,
            Self::WarmPad => 3,
        }
    }
}

const TOTAL_TABLES: usize = WavetableBank::COUNT * WAVETABLE_FRAMES_PER_BANK * WAVETABLE_MIP_LEVELS;

struct WavetableLibrary {
    data: Box<[f32]>,
}

impl std::fmt::Debug for WavetableLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WavetableLibrary(..)")
    }
}

static LIBRARY: OnceLock<WavetableLibrary> = OnceLock::new();

fn library() -> &'static WavetableLibrary {
    LIBRARY.get_or_init(WavetableLibrary::build)
}

impl WavetableLibrary {
    fn build() -> Self {
        let mut data = vec![0.0f32; TOTAL_TABLES * WAVETABLE_SIZE].into_boxed_slice();
        let mut cos_coeff = vec![0.0f64; MAX_HARMONIC + 1];
        let mut sin_coeff = vec![0.0f64; MAX_HARMONIC + 1];
        let mut re = vec![0.0f64; WAVETABLE_SIZE];
        let mut im = vec![0.0f64; WAVETABLE_SIZE];

        for bank_idx in 0..WavetableBank::COUNT {
            let bank = WavetableBank::from_index(bank_idx);
            for frame in 0..WAVETABLE_FRAMES_PER_BANK {
                cos_coeff.fill(0.0);
                sin_coeff.fill(0.0);
                fill_harmonics(bank, frame, &mut cos_coeff, &mut sin_coeff);

                let mut base_scale = 1.0f64;
                for mip in 0..WAVETABLE_MIP_LEVELS {
                    let max_h = (MAX_HARMONIC >> mip).max(1);
                    synthesize_bandlimited(&cos_coeff, &sin_coeff, max_h, &mut re, &mut im);
                    let peak = re.iter().fold(0.0f64, |acc, &x| acc.max(x.abs()));
                    if mip == 0 {
                        base_scale = if peak > 1e-9 { 1.0 / peak } else { 1.0 };
                    }
                    let scale = if peak * base_scale > 1.0 {
                        1.0 / peak
                    } else {
                        base_scale
                    };
                    let offset = table_offset(bank_idx, frame, mip);
                    let dst = &mut data[offset..offset + WAVETABLE_SIZE];
                    for (d, &src) in dst.iter_mut().zip(re.iter()) {
                        *d = (src * scale) as f32;
                    }
                }
            }
        }

        Self { data }
    }

    #[inline]
    fn table(&self, bank: usize, frame: usize, mip: usize) -> &[f32] {
        let offset = table_offset(bank, frame, mip);
        &self.data[offset..offset + WAVETABLE_SIZE]
    }
}

#[inline]
const fn table_offset(bank: usize, frame: usize, mip: usize) -> usize {
    ((bank * WAVETABLE_FRAMES_PER_BANK + frame) * WAVETABLE_MIP_LEVELS + mip) * WAVETABLE_SIZE
}

fn fill_harmonics(bank: WavetableBank, frame: usize, cos_c: &mut [f64], sin_c: &mut [f64]) {
    match bank {
        WavetableBank::AnalogMorph => match frame {
            // Frame 0: Pure sine
            0 => {
                sin_c[1] = 1.0;
            }
            // Frame 1: Triangle
            1 => {
                for k in (1..=MAX_HARMONIC).step_by(2) {
                    let sign = if ((k - 1) / 2) % 2 == 0 { 1.0 } else { -1.0 };
                    sin_c[k] = sign / (k as f64 * k as f64);
                }
            }
            // Frame 2: Saw
            2 => {
                for (k, slot) in sin_c.iter_mut().enumerate().take(MAX_HARMONIC + 1).skip(1) {
                    let sign = if k % 2 == 1 { 1.0 } else { -1.0 };
                    *slot = sign / (k as f64);
                }
            }
            // Frame 3: Pulse (35% duty cycle)
            _ => {
                let duty = 0.35;
                for k in 1..=MAX_HARMONIC {
                    let kf = k as f64;
                    let angle = TAU * kf * duty;
                    cos_c[k] = angle.sin() / kf;
                    sin_c[k] = (1.0 - angle.cos()) / kf;
                }
            }
        },
        WavetableBank::Formant => {
            // Vowel-inspired formant spectral peaks (harmonic centers & bandwidths).
            let formants: [(f64, f64, f64, f64); 4] = [
                (3.0, 1.4, 9.0, 2.2),  // Ah
                (2.2, 1.1, 14.0, 2.5), // Eh
                (1.5, 0.9, 18.0, 2.4), // Ee
                (2.0, 1.0, 5.5, 1.5),  // Oo
            ];
            let (f1, w1, f2, w2) = formants[frame.min(3)];
            for (k, slot) in sin_c
                .iter_mut()
                .enumerate()
                .take(MAX_HARMONIC.min(64) + 1)
                .skip(1)
            {
                let kf = k as f64;
                let g1 = (-0.5 * ((kf - f1) / w1).powi(2)).exp();
                let g2 = 0.75 * (-0.5 * ((kf - f2) / w2).powi(2)).exp();
                let rolloff = 1.0 / (1.0 + 0.04 * kf);
                *slot = (0.12 / kf + g1 + g2) * rolloff;
            }
        }
        WavetableBank::DigitalBell => {
            let profiles: [&[(usize, f64)]; 4] = [
                &[(1, 1.0), (2, 0.35), (5, 0.45), (9, 0.25), (15, 0.14)],
                &[(1, 0.9), (3, 0.55), (7, 0.48), (11, 0.32), (19, 0.18)],
                &[
                    (1, 0.8),
                    (4, 0.52),
                    (6, 0.36),
                    (13, 0.40),
                    (21, 0.22),
                    (31, 0.12),
                ],
                &[
                    (1, 0.75),
                    (2, 0.4),
                    (7, 0.5),
                    (14, 0.38),
                    (23, 0.26),
                    (37, 0.15),
                ],
            ];
            for &(k, amp) in profiles[frame.min(3)] {
                if k <= MAX_HARMONIC {
                    sin_c[k] = amp;
                    if k > 1 {
                        cos_c[k] = amp * 0.25;
                    }
                }
            }
        }
        WavetableBank::WarmPad => {
            let tilt = [1.8, 1.4, 1.15, 0.95][frame.min(3)];
            let even_boost = [0.25, 0.55, 0.8, 1.0][frame.min(3)];
            for k in 1..=MAX_HARMONIC.min(48) {
                let kf = k as f64;
                let weight = if k % 2 == 0 { even_boost } else { 1.0 };
                let amp = weight / kf.powf(tilt);
                sin_c[k] = amp;
                if k <= 8 {
                    cos_c[k] = amp * 0.15 * (frame as f64 / 3.0);
                }
            }
        }
    }
}

fn synthesize_bandlimited(
    cos_c: &[f64],
    sin_c: &[f64],
    max_h: usize,
    re: &mut [f64],
    im: &mut [f64],
) {
    re.fill(0.0);
    im.fill(0.0);

    // Re((a_k - i b_k) * e^{+i 2 pi k n / N}) = a_k cos + b_k sin.
    for k in 1..=max_h.min(MAX_HARMONIC) {
        // Lanczos sigma factor reduces Gibbs overshoot while keeping harmonic 1 at unity.
        let sigma = if max_h > 2 && k > 1 {
            let x = PI * (k as f64) / ((max_h + 1) as f64);
            x.sin() / x
        } else {
            1.0
        };
        re[k] = cos_c[k] * sigma;
        im[k] = -sin_c[k] * sigma;
    }

    ifft_inplace(re, im);
}

// Radix-2 Cooley-Tukey inverse FFT without 1/N scaling (spectrum is normalized per frame).
fn ifft_inplace(re: &mut [f64], im: &mut [f64]) {
    let n = WAVETABLE_SIZE;
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle_step = TAU / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let angle = angle_step * k as f64;
                let (w_im, w_re) = angle.sin_cos();
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half];
                let v_im = im[start + k + half];
                let t_re = v_re * w_re - v_im * w_im;
                let t_im = v_re * w_im + v_im * w_re;
                re[start + k] = u_re + t_re;
                im[start + k] = u_im + t_im;
                re[start + k + half] = u_re - t_re;
                im[start + k + half] = u_im - t_im;
            }
        }
        len <<= 1;
    }
}

#[inline]
fn sample_table(table: &[f32], phase: f64) -> f32 {
    let pos = phase.rem_euclid(1.0) * WAVETABLE_SIZE as f64;
    let i1 = (pos as usize) & TABLE_MASK;
    let frac = (pos - pos.floor()) as f32;
    let i0 = i1.wrapping_sub(1) & TABLE_MASK;
    let i2 = (i1 + 1) & TABLE_MASK;
    let i3 = (i1 + 2) & TABLE_MASK;
    catmull_rom(table[i0], table[i1], table[i2], table[i3], frac)
}

#[inline]
fn flush_denormal(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < DENORMAL_FLOOR {
        0.0
    } else {
        x
    }
}

/// Band-limited mipmapped morphing wavetable oscillator with stereo unison.
#[derive(Clone, Copy, Debug)]
pub struct WavetableOsc {
    tables: &'static WavetableLibrary,
    sample_rate: f32,
    bank: WavetableBank,
    frequency_hz: f32,
    morph: f32,
    unison_voices: usize,
    detune_cents: f32,
    stereo_spread: f32,
    phases: [f64; WAVETABLE_MAX_UNISON],
}

impl Default for WavetableOsc {
    fn default() -> Self {
        Self::new(48_000.0)
    }
}

impl WavetableOsc {
    /// Initializes the oscillator and ensures the shared band-limited mipmap library is ready.
    pub fn new(sample_rate: f32) -> Self {
        let mut osc = Self {
            tables: library(),
            sample_rate: validated(sample_rate),
            bank: WavetableBank::AnalogMorph,
            frequency_hz: 440.0,
            morph: 0.0,
            unison_voices: 1,
            detune_cents: 12.0,
            stereo_spread: 0.5,
            phases: [0.0; WAVETABLE_MAX_UNISON],
        };
        osc.reset();
        osc
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = validated(sample_rate);
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn set_bank(&mut self, bank: WavetableBank) {
        self.bank = bank;
    }

    pub fn bank(&self) -> WavetableBank {
        self.bank
    }

    pub fn set_frequency(&mut self, hz: f32) {
        if hz.is_finite() {
            self.frequency_hz = hz.clamp(0.0, self.sample_rate * 0.49);
        } else {
            self.frequency_hz = 0.0;
        }
    }

    pub fn set_morph(&mut self, morph: f32) {
        if morph.is_finite() {
            self.morph = morph.clamp(0.0, 1.0);
        } else {
            self.morph = 0.0;
        }
    }

    pub fn set_unison(&mut self, voices: usize, detune_cents: f32, stereo_spread: f32) {
        self.unison_voices = voices.clamp(1, WAVETABLE_MAX_UNISON);
        self.detune_cents = if detune_cents.is_finite() {
            detune_cents.clamp(0.0, 100.0)
        } else {
            0.0
        };
        self.stereo_spread = if stereo_spread.is_finite() {
            stereo_spread.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    /// Resets all unison voice phases deterministically.
    pub fn reset(&mut self) {
        // Deterministic golden-ratio phase spread avoids constructive DC/transient spikes on unison starts.
        const INITIAL_PHASES: [f64; WAVETABLE_MAX_UNISON] = [
            0.0, 0.381_966, 0.618_034, 0.236_068, 0.763_932, 0.145_898, 0.854_102,
        ];
        self.phases = INITIAL_PHASES;
    }

    /// Generates one stereo frame `[left, right]` with zero heap allocations.
    #[inline]
    pub fn next_frame(&mut self) -> [f32; 2] {
        let count = self.unison_voices;
        let bank_idx = self.bank.index();

        let morph_pos = self.morph * (WAVETABLE_FRAMES_PER_BANK - 1) as f32;
        let frame_lo = (morph_pos.floor() as usize).min(WAVETABLE_FRAMES_PER_BANK - 1);
        let frame_hi = (frame_lo + 1).min(WAVETABLE_FRAMES_PER_BANK - 1);
        let frame_frac = morph_pos - frame_lo as f32;

        let norm = 1.0 / (count as f32).sqrt();
        let inv_sr = 1.0 / f64::from(self.sample_rate);
        let mut left = 0.0f32;
        let mut right = 0.0f32;

        for v in 0..count {
            let offset = if count == 1 {
                0.0f32
            } else {
                2.0 * (v as f32) / ((count - 1) as f32) - 1.0
            };
            let cents = offset * self.detune_cents;
            let freq = (f64::from(self.frequency_hz) * (f64::from(cents) / 1200.0).exp2())
                .clamp(0.0, f64::from(self.sample_rate) * 0.49);
            let dt = (freq * inv_sr).clamp(0.0, 0.49);

            let sample = if dt > 0.0 {
                let raw_mip = ((dt as f32) * (MAX_HARMONIC as f32) / NYQUIST_SAFE_RATIO)
                    .max(1.0)
                    .log2()
                    .clamp(0.0, (WAVETABLE_MIP_LEVELS - 1) as f32);
                let m_lo = raw_mip.floor() as usize;
                let m_hi = (m_lo + 1).min(WAVETABLE_MIP_LEVELS - 1);
                let m_frac = raw_mip - m_lo as f32;

                let phase = self.phases[v];
                let s_lo_a = sample_table(self.tables.table(bank_idx, frame_lo, m_lo), phase);
                let s_lo_b = sample_table(self.tables.table(bank_idx, frame_lo, m_hi), phase);
                let s_lo = s_lo_a + (s_lo_b - s_lo_a) * m_frac;

                let s = if frame_lo == frame_hi {
                    s_lo
                } else {
                    let s_hi_a = sample_table(self.tables.table(bank_idx, frame_hi, m_lo), phase);
                    let s_hi_b = sample_table(self.tables.table(bank_idx, frame_hi, m_hi), phase);
                    let s_hi = s_hi_a + (s_hi_b - s_hi_a) * m_frac;
                    s_lo + (s_hi - s_lo) * frame_frac
                };

                let mut next_phase = phase + dt;
                if next_phase >= 1.0 {
                    next_phase -= 1.0;
                }
                self.phases[v] = next_phase;
                s
            } else {
                0.0
            };

            let pan = if count == 1 {
                0.0
            } else {
                offset * self.stereo_spread
            };
            let (gl, gr) = equal_power_pan(pan);
            left += sample * gl * norm;
            right += sample * gr * norm;
        }

        [flush_denormal(left), flush_denormal(right)]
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
