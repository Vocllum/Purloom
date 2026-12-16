use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use crate::audio_rate_interp::catmull_finite;
#[cfg(test)]
use crate::audio_rate_interp::catmull_rom;
use crate::dynamics::finite;
use crate::sample_rate::validated;
use crate::units::equal_power_pan;

pub const WAVETABLE_SIZE: usize = 2048;
pub const WAVETABLE_FRAMES_PER_BANK: usize = 4;
pub const WAVETABLE_MIP_LEVELS: usize = 11;
pub const WAVETABLE_MAX_UNISON: usize = 7;

const _: () = assert!(WAVETABLE_SIZE <= u16::MAX as usize);
const _: () = assert!(WAVETABLE_FRAMES_PER_BANK <= u8::MAX as usize);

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

const TOTAL_MIPS: usize = WavetableBank::COUNT * WAVETABLE_MIP_LEVELS;
type Mip = [[f32; WAVETABLE_FRAMES_PER_BANK]; WAVETABLE_SIZE];

struct WavetableLibrary {
    data: Box<[Mip]>,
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
        let mut data =
            vec![[[0.0; WAVETABLE_FRAMES_PER_BANK]; WAVETABLE_SIZE]; TOTAL_MIPS].into_boxed_slice();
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
                    let dst = &mut data[bank_idx * WAVETABLE_MIP_LEVELS + mip];
                    for (columns, &src) in dst.iter_mut().zip(re.iter()) {
                        columns[frame] = finite((src * scale) as f32, 0.0);
                    }
                }
            }
        }

        Self { data }
    }

    #[inline]
    fn bank(&self, bank: usize) -> &[Mip] {
        let start = bank * WAVETABLE_MIP_LEVELS;
        &self.data[start..start + WAVETABLE_MIP_LEVELS]
    }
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

#[cfg(test)]
fn sample_table(table: &Mip, frame: usize, phase: f64) -> f32 {
    let pos = phase.rem_euclid(1.0) * WAVETABLE_SIZE as f64;
    let i1 = (pos as usize) & TABLE_MASK;
    let frac = (pos - pos.floor()) as f32;
    let i0 = i1.wrapping_sub(1) & TABLE_MASK;
    let i2 = (i1 + 1) & TABLE_MASK;
    let i3 = (i1 + 2) & TABLE_MASK;
    catmull_rom(
        table[i0][frame],
        table[i1][frame],
        table[i2][frame],
        table[i3][frame],
        frac,
    )
}

#[inline]
fn catmull_four(taps: [[f32; 4]; 4], frac: f32) -> [f32; 4] {
    debug_assert!(taps.iter().flatten().all(|value| value.is_finite()));
    debug_assert!((0.0..=1.0).contains(&frac));
    const MIN: u32 = 1.0e-30_f32.to_bits();
    const MAX: u32 = f32::MAX.to_bits();
    let [a, b, c, d] = taps;
    let t = f64::from(frac);
    std::array::from_fn(|i| {
        let (y0, y1, y2, y3) = (
            f64::from(a[i]),
            f64::from(b[i]),
            f64::from(c[i]),
            f64::from(d[i]),
        );
        let c1 = 0.5 * (y2 - y0);
        let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
        let sample = (((c3 * t + c2) * t + c1) * t + y1) as f32;
        // Flush each rounded tap before the mip and morph interpolations.
        let bits = sample.to_bits();
        let magnitude = bits & 0x7fff_ffff;
        let keep = u32::from(magnitude.wrapping_sub(MIN) <= MAX - MIN);
        f32::from_bits(bits & 0_u32.wrapping_sub(keep))
    })
}

#[inline]
fn flush_denormal(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < DENORMAL_FLOOR {
        0.0
    } else {
        x
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Evaluations {
    ratios: usize,
    pans: usize,
    steps: usize,
}

#[derive(Clone, Copy, Debug, Default)]
struct UnisonLane {
    ratio: f64,
    step: f64,
    gains: (f32, f32),
    mip_fraction: f32,
    mip_lo: u8,
    mip_hi: u8,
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
    lanes: [UnisonLane; WAVETABLE_MAX_UNISON],
    norm: f32,
    ratios_dirty: bool,
    pans_dirty: bool,
    steps_dirty: bool,
    #[cfg(test)]
    evaluations: Evaluations,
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
            lanes: [UnisonLane::default(); WAVETABLE_MAX_UNISON],
            norm: 1.0,
            ratios_dirty: true,
            pans_dirty: true,
            steps_dirty: true,
            #[cfg(test)]
            evaluations: Evaluations::default(),
        };
        osc.reset();
        osc
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let rate = validated(sample_rate);
        self.steps_dirty |= rate.to_bits() != self.sample_rate.to_bits();
        self.sample_rate = rate;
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
        let hz = if hz.is_finite() {
            hz.clamp(0.0, self.sample_rate * 0.49)
        } else {
            0.0
        };
        self.steps_dirty |= hz.to_bits() != self.frequency_hz.to_bits();
        self.frequency_hz = hz;
    }

    pub fn set_morph(&mut self, morph: f32) {
        if morph.is_finite() {
            self.morph = morph.clamp(0.0, 1.0);
        } else {
            self.morph = 0.0;
        }
    }

    pub fn set_unison(&mut self, voices: usize, detune_cents: f32, stereo_spread: f32) {
        let count = voices.clamp(1, WAVETABLE_MAX_UNISON);
        let detune = if detune_cents.is_finite() {
            detune_cents.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let spread = if stereo_spread.is_finite() {
            stereo_spread.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let resized = count != self.unison_voices;
        self.ratios_dirty |= resized || detune.to_bits() != self.detune_cents.to_bits();
        self.pans_dirty |= resized || spread.to_bits() != self.stereo_spread.to_bits();
        if resized {
            self.norm = 1.0 / (count as f32).sqrt();
        }
        self.unison_voices = count;
        self.detune_cents = detune;
        self.stereo_spread = spread;
    }

    fn refresh_unison(&mut self) {
        let count = self.unison_voices;
        for (v, lane) in self.lanes[..count].iter_mut().enumerate() {
            let offset = if count == 1 {
                0.0
            } else {
                2.0 * v as f32 / (count - 1) as f32 - 1.0
            };
            if self.ratios_dirty {
                #[cfg(test)]
                {
                    self.evaluations.ratios += 1;
                }
                let cents = offset * self.detune_cents;
                lane.ratio = (f64::from(cents) / 1200.0).exp2();
            }
            if self.pans_dirty {
                #[cfg(test)]
                {
                    self.evaluations.pans += 1;
                }
                let pan = if count == 1 {
                    0.0
                } else {
                    offset * self.stereo_spread
                };
                lane.gains = equal_power_pan(pan);
            }
        }
        self.steps_dirty |= self.ratios_dirty;
        self.ratios_dirty = false;
        self.pans_dirty = false;
    }

    fn refresh_steps(&mut self) {
        let rate = f64::from(self.sample_rate);
        let inv_sr = 1.0 / rate;
        for lane in &mut self.lanes[..self.unison_voices] {
            #[cfg(test)]
            {
                self.evaluations.steps += 1;
            }
            let freq = (f64::from(self.frequency_hz) * lane.ratio).clamp(0.0, rate * 0.49);
            lane.step = (freq * inv_sr).clamp(0.0, 0.49);
            if lane.step > 0.0 {
                let mip = (lane.step as f32 * MAX_HARMONIC as f32 / NYQUIST_SAFE_RATIO)
                    .max(1.0)
                    .log2()
                    .clamp(0.0, (WAVETABLE_MIP_LEVELS - 1) as f32);
                lane.mip_lo = mip as u8;
                lane.mip_hi = (lane.mip_lo + 1).min((WAVETABLE_MIP_LEVELS - 1) as u8);
                lane.mip_fraction = mip - f32::from(lane.mip_lo);
            }
        }
        // A denormal input can be flushed on the render thread but not on the control thread.
        self.steps_dirty = self.sample_rate.is_subnormal() || self.frequency_hz.is_subnormal();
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
        if self.ratios_dirty || self.pans_dirty {
            self.refresh_unison();
        }
        if self.steps_dirty {
            self.refresh_steps();
        }
        let bank = self.tables.bank(self.bank.index());

        let morph_pos = self.morph * (WAVETABLE_FRAMES_PER_BANK - 1) as f32;
        let frame = morph_pos as u8;
        let frame_frac = morph_pos - f32::from(frame);
        let frame_lo = usize::from(frame);
        let frame_hi = frame_lo + 1;

        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for (phase, lane) in self
            .phases
            .iter_mut()
            .zip(&self.lanes[..self.unison_voices])
        {
            let sample = if lane.step > 0.0 {
                // Phase stays in [0, 1); every mip and morph tap shares this cubic position.
                let pos = *phase * WAVETABLE_SIZE as f64;
                let column = pos as u16;
                let frac = (pos - f64::from(column)) as f32;
                let index = usize::from(column);
                let indices = [
                    index.wrapping_sub(1) & TABLE_MASK,
                    index & TABLE_MASK,
                    (index + 1) & TABLE_MASK,
                    (index + 2) & TABLE_MASK,
                ];
                let low = &bank[usize::from(lane.mip_lo)];
                let high = &bank[usize::from(lane.mip_hi)];
                let value = if frame_hi == WAVETABLE_FRAMES_PER_BANK {
                    let read = |mip: &Mip| {
                        let [a, b, c, d] = indices;
                        catmull_finite(
                            mip[a][frame_lo],
                            mip[b][frame_lo],
                            mip[c][frame_lo],
                            mip[d][frame_lo],
                            frac,
                        )
                    };
                    let (a, b) = (read(low), read(high));
                    a + (b - a) * lane.mip_fraction
                } else {
                    let read = |i: usize| {
                        let l = &low[i][frame_lo..=frame_hi];
                        let h = &high[i][frame_lo..=frame_hi];
                        [l[0], l[1], h[0], h[1]]
                    };
                    let [a, b, c, d] = indices;
                    let taps = [read(a), read(b), read(c), read(d)];
                    let [lo_a, hi_a, lo_b, hi_b] = catmull_four(taps, frac);
                    let lo = lo_a + (lo_b - lo_a) * lane.mip_fraction;
                    let hi = hi_a + (hi_b - hi_a) * lane.mip_fraction;
                    lo + (hi - lo) * frame_frac
                };
                *phase += lane.step;
                if *phase >= 1.0 {
                    *phase -= 1.0;
                }
                value
            } else {
                0.0
            };
            let (gl, gr) = lane.gains;
            left += sample * gl * self.norm;
            right += sample * gr * self.norm;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar(osc: &WavetableOsc, phases: &mut [f64; WAVETABLE_MAX_UNISON]) -> [f32; 2] {
        let count = osc.unison_voices;
        let bank = osc.tables.bank(osc.bank.index());
        let morph = osc.morph * (WAVETABLE_FRAMES_PER_BANK - 1) as f32;
        let lo = (morph.floor() as usize).min(WAVETABLE_FRAMES_PER_BANK - 1);
        let hi = (lo + 1).min(WAVETABLE_FRAMES_PER_BANK - 1);
        let norm = 1.0 / (count as f32).sqrt();
        let rate = f64::from(osc.sample_rate);
        let mut out = [0.0; 2];
        for (i, phase) in phases.iter_mut().take(count).enumerate() {
            let offset = if count == 1 {
                0.0
            } else {
                2.0 * i as f32 / (count - 1) as f32 - 1.0
            };
            let ratio = (f64::from(offset * osc.detune_cents) / 1200.0).exp2();
            let freq = (f64::from(osc.frequency_hz) * ratio).clamp(0.0, rate * 0.49);
            let dt = (freq * (1.0 / rate)).clamp(0.0, 0.49);
            if !dt.is_finite() || dt <= 0.0 {
                continue;
            }
            let mip = (dt as f32 * MAX_HARMONIC as f32 / NYQUIST_SAFE_RATIO)
                .max(1.0)
                .log2()
                .clamp(0.0, (WAVETABLE_MIP_LEVELS - 1) as f32);
            let a = mip.floor() as usize;
            let b = (a + 1).min(WAVETABLE_MIP_LEVELS - 1);
            let read = |frame| {
                let x = sample_table(&bank[a], frame, *phase);
                let y = sample_table(&bank[b], frame, *phase);
                x + (y - x) * (mip - a as f32)
            };
            let mut sample = read(lo);
            if lo != hi {
                sample += (read(hi) - sample) * (morph - lo as f32);
            }
            *phase += dt;
            if *phase >= 1.0 {
                *phase -= 1.0;
            }
            let (gl, gr) = equal_power_pan(offset * osc.stereo_spread);
            out[0] += sample * gl * norm;
            out[1] += sample * gr * norm;
        }
        out.map(flush_denormal)
    }

    #[test]
    fn step_cache_respects_the_current_denormal_mode() {
        let tiny = std::hint::black_box(f32::from_bits(0x40_0000));
        for rate in [false, true] {
            let mut osc = WavetableOsc::new(48_000.0);
            osc.set_unison(2, 14.0, 0.65);
            if rate {
                osc.set_sample_rate(tiny);
            } else {
                osc.set_frequency(tiny);
            }
            let mut phases = osc.phases;
            let mut check = |osc: &mut WavetableOsc| {
                let expected = scalar(std::hint::black_box(&*osc), &mut phases);
                assert_eq!(
                    osc.next_frame().map(f32::to_bits),
                    expected.map(f32::to_bits),
                    "subnormal sample rate: {rate}"
                );
                assert_eq!(osc.phases.map(f64::to_bits), phases.map(f64::to_bits));
            };
            check(&mut osc);
            {
                let _guard = crate::DenormalGuard::enter();
                check(&mut osc);
                check(&mut osc);
            }
            check(&mut osc);
        }
    }

    #[test]
    fn modulated_unison_matches_scalar_samples_and_phases() {
        let mut osc = WavetableOsc::new(44_100.0);
        let initial = osc.phases;
        let mut phases = initial;
        for (pass, count) in [1, 7, 2, 7, 3, 4, 5, 6, 0, usize::MAX]
            .into_iter()
            .enumerate()
        {
            osc.set_sample_rate([44_100.0, 96_000.0, 48_000.0, f32::NAN][pass % 4]);
            for i in 0..257_u32 {
                let t = (i % 64) as f32 / 63.0;
                let hz = match i {
                    0..=31 => 440.0,
                    32..=63 => f32::from_bits(440.0_f32.to_bits() + i % 2),
                    64..=191 => (i - 64) as f32 * 193.25,
                    192 => f32::NAN,
                    193 => f32::INFINITY,
                    194 => -1.0,
                    _ => f32::MAX,
                };
                let detune = if i < 96 { 14.0 } else { t * 102.0 };
                let spread = if i < 128 { 0.65 } else { 1.0 - t };
                osc.set_unison(count, detune, spread);
                osc.set_frequency(hz);
                osc.set_morph(t);
                osc.set_bank(WavetableBank::from_index((i as usize / 32) % 4));
                if i == 196 {
                    osc.set_sample_rate(32_000.0);
                }
                if i == 220 {
                    osc.reset();
                    phases = initial;
                }
                let expected = scalar(&osc, &mut phases);
                let actual = osc.next_frame();
                assert_eq!(
                    actual.map(f32::to_bits),
                    expected.map(f32::to_bits),
                    "{pass}:{i}"
                );
                assert_eq!(
                    osc.phases.map(f64::to_bits),
                    phases.map(f64::to_bits),
                    "{pass}:{i}"
                );
            }
        }
    }

    #[test]
    fn four_cubics_preserve_each_scalar_rounding_and_cleanup() {
        let floor = 1.0e-30_f32;
        let below = f32::from_bits(floor.to_bits() - 1);
        let tiny = f32::from_bits(1);
        let tap_sets = [
            [
                [-0.0, tiny, -f32::MAX, 0.125],
                [-0.0, -tiny, f32::MAX, -0.625],
                [0.0, floor, f32::MAX, 0.25],
                [0.0, -floor, -f32::MAX, -0.0625],
            ],
            [
                [floor, -floor, below, -below],
                [floor, -floor, below, -below],
                [floor, -floor, below, -below],
                [floor, -floor, below, -below],
            ],
        ];
        for taps in tap_sets {
            for frac in [
                0.0,
                tiny,
                0.125,
                0.5,
                f32::from_bits(1.0_f32.to_bits() - 1),
                1.0,
            ] {
                let expected: [f32; 4] = std::array::from_fn(|i| {
                    catmull_rom(taps[0][i], taps[1][i], taps[2][i], taps[3][i], frac)
                });
                assert_eq!(
                    catmull_four(taps, frac).map(f32::to_bits),
                    expected.map(f32::to_bits)
                );
            }
        }
    }

    #[test]
    fn group_and_scalar_match_at_the_table_wrap_and_morph_end() {
        let mut osc = WavetableOsc::new(48_000.0);
        osc.set_unison(7, 14.0, 0.65);
        for hz in [0.0, 11.5, 440.0, 23_520.0, f32::NAN, f32::INFINITY] {
            osc.set_frequency(hz);
            for bank in 0..WavetableBank::COUNT {
                osc.set_bank(WavetableBank::from_index(bank));
                for morph in [
                    0.0,
                    0.49,
                    f32::from_bits(1.0_f32.to_bits() - 1),
                    1.0,
                    -f32::INFINITY,
                    f32::NAN,
                ] {
                    osc.set_morph(morph);
                    osc.phases = [
                        0.0,
                        f64::from_bits(1.0_f64.to_bits() - 1),
                        1.0 / WAVETABLE_SIZE as f64,
                        0.5,
                        0.75,
                        1.0 - 1.0 / WAVETABLE_SIZE as f64,
                        f64::from_bits((1.0 - 1.0 / WAVETABLE_SIZE as f64).to_bits() - 1),
                    ];
                    let mut phases = osc.phases;
                    for _ in 0..5 {
                        let expected = scalar(&osc, &mut phases);
                        assert_eq!(
                            osc.next_frame().map(f32::to_bits),
                            expected.map(f32::to_bits)
                        );
                        assert_eq!(osc.phases.map(f64::to_bits), phases.map(f64::to_bits));
                    }
                }
            }
        }
    }

    #[test]
    fn cubic_pairs_match_scalar_on_both_sides_of_every_table_and_morph_boundary() {
        let mut osc = WavetableOsc::new(48_000.0);
        osc.set_unison(3, 14.0, 0.65);
        for guarded in [false, true] {
            let _guard = guarded.then(crate::DenormalGuard::enter);
            for bank in 0..WavetableBank::COUNT {
                osc.set_bank(WavetableBank::from_index(bank));
                for i in 0..WAVETABLE_SIZE {
                    let phase = i as f64 / WAVETABLE_SIZE as f64;
                    osc.set_frequency([1.0, 440.0, 999.25, 23_520.0][i % 4]);
                    for f in 0..WAVETABLE_FRAMES_PER_BANK {
                        let morph = f as f32 / (WAVETABLE_FRAMES_PER_BANK - 1) as f32;
                        for bits in [
                            morph.to_bits().saturating_sub(1),
                            morph.to_bits(),
                            morph.to_bits() + 1,
                        ] {
                            osc.set_morph(f32::from_bits(bits));
                            osc.phases[..3].copy_from_slice(&[
                                if i == 0 {
                                    f64::from_bits(1.0_f64.to_bits() - 1)
                                } else {
                                    f64::from_bits(phase.to_bits() - 1)
                                },
                                phase,
                                f64::from_bits(phase.to_bits() + 1),
                            ]);
                            let mut phases = osc.phases;
                            let expected = scalar(&osc, &mut phases);
                            assert_eq!(
                                osc.next_frame().map(f32::to_bits),
                                expected.map(f32::to_bits),
                                "bank {bank}, index {i}, morph {bits}, guard {guarded}"
                            );
                            assert_eq!(osc.phases.map(f64::to_bits), phases.map(f64::to_bits));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unison_recalculates_only_changed_layers() {
        let mut osc = WavetableOsc::new(48_000.0);
        let check = |osc: &mut WavetableOsc, ratios, pans, steps| {
            assert_eq!(
                std::mem::take(&mut osc.evaluations),
                Evaluations {
                    ratios,
                    pans,
                    steps
                }
            );
        };
        for i in 0..256 {
            osc.set_frequency(440.0);
            osc.set_unison(3, 14.0, 0.65);
            osc.set_sample_rate(48_000.0);
            osc.set_morph(i as f32 / 255.0);
            osc.set_bank(WavetableBank::from_index(i / 64));
            osc.next_frame();
        }
        check(&mut osc, 3, 3, 3);
        osc.reset();
        osc.next_frame();
        check(&mut osc, 0, 0, 0);
        for i in 1..=64 {
            osc.set_frequency(f32::from_bits(440.0_f32.to_bits() + i));
            osc.next_frame();
        }
        check(&mut osc, 0, 0, 3 * 64);
        osc.set_unison(3, 14.0, 0.25);
        osc.next_frame();
        check(&mut osc, 0, 3, 0);
        osc.set_unison(3, 28.0, 0.25);
        osc.next_frame();
        check(&mut osc, 3, 0, 3);
        osc.set_sample_rate(96_000.0);
        osc.next_frame();
        check(&mut osc, 0, 0, 3);
        osc.set_unison(9, f32::NAN, -1.0);
        osc.next_frame();
        osc.set_unison(7, 0.0, 0.0);
        osc.next_frame();
        check(&mut osc, 7, 7, 7);
    }
}
