use std::f64::consts::PI;

use crate::{Pcm, TransientConfig, TransientMarker};

/// Configuration for the cleanroom 3-band spectral/energy flux transient detector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MultiBandTransientConfig {
    /// Sample rate in Hz (default `48_000`).
    pub sample_rate: u32,
    /// Detection sensitivity in `[0.0, 1.0]` (higher detects softer onsets; default `0.5`).
    pub sensitivity: f32,
    /// Minimum inter-onset refractory debounce interval in milliseconds (default `35.0`).
    pub min_gap_ms: f32,
    /// Minimum absolute flux noise floor (default `0.002`).
    pub noise_floor: f32,
    /// Analysis hop size in frames (default `128`).
    pub hop_frames: usize,
    /// Half-width of the adaptive median/mean/spread neighborhood in hops (default `12`).
    pub window_hops: usize,
    /// Low/mid filterbank crossover frequency in Hz (default `250.0`).
    pub low_crossover_hz: f32,
    /// Mid/high filterbank crossover frequency in Hz (default `2_500.0`).
    pub high_crossover_hz: f32,
    /// Relative flux weights for `[low, mid, high]` bands (default `[1.0, 1.2, 1.4]`).
    pub band_weights: [f32; 3],
}

impl Default for MultiBandTransientConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            sensitivity: 0.5,
            min_gap_ms: 35.0,
            noise_floor: 0.002,
            hop_frames: 128,
            window_hops: 12,
            low_crossover_hz: 250.0,
            high_crossover_hz: 2_500.0,
            band_weights: [1.0, 1.2, 1.4],
        }
    }
}

impl MultiBandTransientConfig {
    /// Creates a default multi-band configuration targeting `sample_rate`.
    pub fn with_sample_rate(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            ..Self::default()
        }
    }

    /// Adapts a legacy [`TransientConfig`] into a [`MultiBandTransientConfig`].
    pub fn from_transient_config(sample_rate: u32, config: &TransientConfig) -> Self {
        Self {
            sample_rate,
            sensitivity: config.sensitivity,
            min_gap_ms: config.min_gap_ms,
            noise_floor: config.noise_floor,
            hop_frames: config.hop_frames,
            window_hops: config.window_hops.max(8),
            ..Self::default()
        }
    }
}

/// Unconditionally stable 2-pole Cytomic trapezoidal State-Variable Filter (Butterworth Q).
#[derive(Clone, Copy, Debug)]
struct TptSvf {
    a1: f64,
    a2: f64,
    a3: f64,
    k: f64,
    ic1eq: f64,
    ic2eq: f64,
}

impl TptSvf {
    fn butterworth(cutoff_hz: f64, sample_rate: f64) -> Self {
        let nyquist = 0.5 * sample_rate;
        let fc = cutoff_hz.clamp(1.0, (nyquist * 0.92).max(1.0));
        let g = (PI * fc / sample_rate).tan();
        let k = std::f64::consts::SQRT_2;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        Self {
            a1,
            a2,
            a3,
            k,
            ic1eq: 0.0,
            ic2eq: 0.0,
        }
    }

    #[inline]
    fn step_lp_hp(&mut self, x: f64) -> (f64, f64) {
        let v3 = x - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;
        self.ic1eq = 2.0 * v1 - self.ic1eq;
        self.ic2eq = 2.0 * v2 - self.ic2eq;
        let lp = v2;
        let hp = x - self.k * v1 - v2;
        (lp, hp)
    }
}

/// Detects musical transients using a 3-band (low / mid / high) Butterworth SVF filterbank,
/// multi-resolution causal band RMS envelopes, half-wave rectified spectral/energy flux,
/// adaptive median + local mean/spread thresholding, and minimum inter-onset debounce.
///
/// Returned [`TransientMarker`] entries are strictly ordered by `frame` with normalized
/// `strength` in `[0.0..=1.0]`. Never panics on empty, short, mono, or non-finite inputs.
pub fn detect_transients_multiband(
    pcm: &Pcm,
    config: &MultiBandTransientConfig,
) -> Vec<TransientMarker> {
    let frames = pcm.available_frames() as usize;
    if frames == 0 || config.sample_rate == 0 || !matches!(pcm.channels, 1 | 2) {
        return Vec::new();
    }
    let channels = usize::from(pcm.channels);
    let mut scratch = MultiBandScratch::new(frames, config);
    detect_multiband_impl(
        frames,
        channels,
        |frame, ch| pcm.samples[frame * channels + ch],
        config,
        0,
        &mut scratch,
    );
    scratch.markers
}

#[derive(Default)]
pub(crate) struct MultiBandScratch {
    sums: [Vec<f64>; 3],
    band_rms: [Vec<f64>; 3],
    best_frames: Vec<u64>,
    energy: Vec<f64>,
    flux: Vec<f64>,
    median: Vec<f64>,
    markers: Vec<TransientMarker>,
}

impl MultiBandScratch {
    fn new(frames: usize, cfg: &MultiBandTransientConfig) -> Self {
        let hops = frames.div_ceil(cfg.hop_frames.max(1));
        Self {
            sums: std::array::from_fn(|_| vec![0.0; hops + 1]),
            band_rms: std::array::from_fn(|_| vec![0.0; hops]),
            best_frames: vec![0; hops],
            energy: vec![0.0; hops],
            flux: vec![0.0; hops],
            median: Vec::with_capacity(2 * cfg.window_hops.clamp(4, 256) + 1),
            markers: Vec::new(),
        }
    }

    pub(crate) fn streaming(frames: usize, rate: u32) -> Self {
        if frames == 0 {
            return Self::default();
        }
        let mut scratch = Self::new(frames, &MultiBandTransientConfig::with_sample_rate(rate));
        // Peak picking emits at most one marker per hop, even without debounce.
        scratch.markers = Vec::with_capacity(scratch.best_frames.len());
        scratch
    }

    pub(crate) fn marker_limit(&self) -> usize {
        self.best_frames.len()
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        let doubles = self
            .sums
            .iter()
            .chain(&self.band_rms)
            .map(Vec::capacity)
            .sum::<usize>()
            + self.energy.capacity()
            + self.flux.capacity()
            + self.median.capacity();
        doubles * std::mem::size_of::<f64>()
            + self.best_frames.capacity() * std::mem::size_of::<u64>()
            + self.markers.capacity() * std::mem::size_of::<TransientMarker>()
    }

    pub(crate) fn detect_chunk(
        &mut self,
        frames: usize,
        sample_at: impl FnMut(usize, usize) -> f32,
        rate: u32,
        base_frame: u64,
    ) -> &[TransientMarker] {
        self.markers.clear();
        if frames > 0 {
            detect_multiband_impl(
                frames,
                2,
                sample_at,
                &MultiBandTransientConfig::with_sample_rate(rate),
                base_frame,
                self,
            );
        }
        &self.markers
    }
}

fn detect_multiband_impl(
    frames: usize,
    channels: usize,
    mut sample_at: impl FnMut(usize, usize) -> f32,
    config: &MultiBandTransientConfig,
    base_frame: u64,
    scratch: &mut MultiBandScratch,
) {
    let sr = f64::from(config.sample_rate);
    let nyquist = 0.5 * sr;
    let sensitivity = clamp_finite(config.sensitivity, 0.0, 1.0, 0.5);
    let min_gap_ms = clamp_finite(config.min_gap_ms, 0.0, 10_000.0, 35.0);
    let noise_floor = clamp_finite(config.noise_floor, 0.0, 1.0, 0.002);
    let hop = config.hop_frames.clamp(1, frames);
    let window = config.window_hops.clamp(4, 256);
    let min_gap_frames = ((sr * f64::from(min_gap_ms)) / 1_000.0).round() as u64;

    let low_hz = f64::from(clamp_finite(
        config.low_crossover_hz,
        20.0,
        (nyquist * 0.40) as f32,
        250.0,
    ));
    let high_min = (low_hz * 1.5).min(nyquist * 0.80);
    let high_hz = f64::from(clamp_finite(
        config.high_crossover_hz,
        high_min as f32,
        (nyquist * 0.90) as f32,
        2_500.0,
    ));

    let default_weights = [1.0_f64, 1.2_f64, 1.4_f64];
    let mut weights = [0.0_f64; 3];
    for (idx, &raw_w) in config.band_weights.iter().enumerate() {
        weights[idx] = if raw_w.is_finite() && raw_w >= 0.0 {
            f64::from(raw_w).min(10.0)
        } else {
            default_weights[idx]
        };
    }
    let weight_sum: f64 = weights.iter().sum();
    if weight_sum <= 0.0 {
        weights = default_weights;
    }
    let inv_weight_sum = 1.0 / weights.iter().sum::<f64>();

    let num_hops = frames.div_ceil(hop);
    let hop_sq = &mut scratch.sums;
    let best_frames = &mut scratch.best_frames[..num_hops];
    let mut first_abs = 0.0_f64;
    let mut svf_low = [TptSvf::butterworth(low_hz, sr); 2];
    let mut svf_high = [TptSvf::butterworth(high_hz, sr); 2];
    let mut prev_sample = [0.0_f64; 2];

    for (h, best_slot) in best_frames.iter_mut().enumerate().take(num_hops) {
        let start = h.saturating_mul(hop);
        let end = h.saturating_add(1).saturating_mul(hop).min(frames);
        let len = end - start;

        let mut sum_sq = [0.0_f64; 3];
        let mut best_attack = -1.0_f64;
        let mut best_f = start as u64;

        for f in start..end {
            let mut frame_attack = 0.0_f64;
            for c in 0..channels {
                let raw = sample_at(f, c);
                let x = if raw.is_finite() { f64::from(raw) } else { 0.0 };
                if f == 0 {
                    first_abs = first_abs.max(x.abs());
                }
                let (lo, above_lo) = svf_low[c].step_lp_hp(x);
                let (mid, hi) = svf_high[c].step_lp_hp(above_lo);

                sum_sq[0] += lo * lo;
                sum_sq[1] += mid * mid;
                sum_sq[2] += hi * hi;

                let diff = (x - prev_sample[c]).abs();
                let inst = diff + 0.35 * x.abs();
                if inst > frame_attack {
                    frame_attack = inst;
                }
                prev_sample[c] = x;
            }
            if frame_attack > best_attack {
                best_attack = frame_attack;
                best_f = f as u64;
            }
        }

        let norm = (len * channels) as f64;
        for b in 0..3 {
            hop_sq[b][h] = sum_sq[b] / norm;
        }
        *best_slot = base_frame.saturating_add(best_f);
    }

    // Multi-resolution causal RMS windows eliminate low-frequency half-cycle ripple on steady sines
    // while keeping zero attack lag on percussive transients.
    let band_win_hops = [
        ((sr * 0.025) / hop as f64).ceil().clamp(1.0, 64.0) as usize,
        ((sr * 0.005) / hop as f64).ceil().clamp(1.0, 16.0) as usize,
        1_usize,
    ];

    let band_rms = &mut scratch.band_rms;
    for b in 0..3 {
        let w = band_win_hops[b];
        for h in 0..num_hops {
            let start = h.saturating_sub(w - 1);
            let sum: f64 = hop_sq[b][start..=h].iter().copied().sum();
            let count = (h - start + 1) as f64;
            band_rms[b][h] = (sum.max(0.0) / count).sqrt();
        }
    }

    let energy = &mut scratch.energy[..num_hops];
    let flux = &mut scratch.flux[..num_hops];
    flux[0] = 0.0;
    for (h, energy_slot) in energy.iter_mut().enumerate().take(num_hops) {
        *energy_slot = (weights[0] * band_rms[0][h]
            + weights[1] * band_rms[1][h]
            + weights[2] * band_rms[2][h])
            * inv_weight_sum;
    }

    let noise_floor_f64 = f64::from(noise_floor);
    let warmup_hops = ((sr * 0.008) / hop as f64).ceil().clamp(1.0, 16.0) as usize;
    if num_hops == 1 {
        if energy[0] > noise_floor_f64 && (frames <= 3 || first_abs > noise_floor_f64) {
            flux[0] = energy[0];
        }
    } else {
        let post_hop = (2 / hop + 1).min(num_hops - 1);
        if energy[0] > 1.5 * energy[post_hop]
            || (frames <= 3 && first_abs > noise_floor_f64 && energy[0] > noise_floor_f64)
        {
            flux[0] = energy[0];
        }
    }

    // If the clip starts abruptly mid-waveform (non-silent hop 0), suppress filter-settling
    // ramp-up during the initial warmup hops unless energy genuinely spikes above the plateau.
    let starts_non_silent = energy[0] > noise_floor_f64;
    let plateau_hop = warmup_hops.min(num_hops - 1);
    let plateau_energy = energy[plateau_hop];

    for h in 1..num_hops {
        let mut combined = 0.0_f64;
        for b in 0..3 {
            let diff = (band_rms[b][h] - band_rms[b][h - 1]).max(0.0);
            combined += weights[b] * diff;
        }
        let val = combined * inv_weight_sum;
        if starts_non_silent && h <= warmup_hops && energy[h] <= 1.5 * plateau_energy {
            flux[h] = 0.0;
        } else {
            flux[h] = val;
        }
    }

    pick_multiband_peaks(
        scratch,
        num_hops,
        sensitivity,
        noise_floor,
        window,
        min_gap_frames,
    )
}

fn pick_multiband_peaks(
    workspace: &mut MultiBandScratch,
    n: usize,
    sensitivity: f32,
    noise_floor: f32,
    window: usize,
    min_gap_frames: u64,
) {
    let flux = &workspace.flux[..n];
    let energy = &workspace.energy[..n];
    let frames = &workspace.best_frames[..n];
    let max_flux = flux
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    if !max_flux.is_finite() || max_flux <= f64::from(noise_floor) {
        return;
    }

    // Per-band squared energies are dead after RMS; reuse the storage for peak prefix sums.
    let [prefix_flux, prefix_flux_sq, prefix_energy] = &mut workspace.sums;
    prefix_flux[0] = 0.0;
    prefix_flux_sq[0] = 0.0;
    prefix_energy[0] = 0.0;
    for i in 0..n {
        let f_val = if flux[i].is_finite() { flux[i] } else { 0.0 };
        let e_val = if energy[i].is_finite() {
            energy[i]
        } else {
            0.0
        };
        prefix_flux[i + 1] = prefix_flux[i] + f_val;
        prefix_flux_sq[i + 1] = prefix_flux_sq[i] + f_val * f_val;
        prefix_energy[i + 1] = prefix_energy[i] + e_val;
    }

    let sens = f64::from(sensitivity);
    let k_mean = 1.5 + (1.0 - sens) * 3.5;
    let k_std = 3.2 + (1.0 - sens) * 2.4;
    let energy_floor_scale = 0.14 + (1.0 - sens) * 0.12;

    let scratch = &mut workspace.median;
    let markers = &mut workspace.markers;

    for i in 0..n {
        let fi = if flux[i].is_finite() { flux[i] } else { 0.0 };
        if fi <= f64::from(noise_floor) {
            continue;
        }
        let left_ok = i == 0 || fi > flux[i - 1];
        let right_ok = i + 1 == n || fi >= flux[i + 1];
        if !(left_ok && right_ok) {
            continue;
        }

        let lo = i.saturating_sub(window);
        let hi = i.saturating_add(window).min(n - 1);
        let count = (hi - lo + 1) as f64;
        let bg_count = (count - 1.0).max(1.0);

        let sum_bg = (prefix_flux[hi + 1] - prefix_flux[lo]) - fi;
        let sum_sq_bg = (prefix_flux_sq[hi + 1] - prefix_flux_sq[lo]) - fi * fi;
        let mu_flux = (sum_bg / bg_count).max(0.0);
        let var_flux = ((sum_sq_bg / bg_count) - mu_flux * mu_flux).max(0.0);
        let std_flux = var_flux.sqrt();

        let mu_energy = (prefix_energy[hi + 1] - prefix_energy[lo]) / count;

        scratch.clear();
        for &val in &flux[lo..=hi] {
            scratch.push(if val.is_finite() { val } else { 0.0 });
        }
        let mid = scratch.len() / 2;
        let (_, median_val, _) = scratch.select_nth_unstable_by(mid, f64::total_cmp);
        let median_flux = *median_val;

        let adaptive =
            (median_flux + k_mean * mu_flux + k_std * std_flux).max(energy_floor_scale * mu_energy);
        let thresh = adaptive.max(f64::from(noise_floor));

        if fi <= thresh {
            continue;
        }

        let raw_strength = if max_flux > 0.0 && fi.is_finite() {
            (fi / max_flux).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let strength = if raw_strength.is_finite() {
            raw_strength as f32
        } else {
            0.0
        };
        let frame = frames[i];

        if let Some(last) = markers.last_mut() {
            if frame < last.frame.saturating_add(min_gap_frames) {
                if strength > last.strength {
                    *last = TransientMarker { frame, strength };
                }
                continue;
            }
        }
        markers.push(TransientMarker { frame, strength });
    }
}

fn clamp_finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}
