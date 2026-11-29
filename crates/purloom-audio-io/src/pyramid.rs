use std::fmt;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::{Error, Pcm, WavReader};

pub const LEAF_FRAMES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
}

impl Peak {
    const EMPTY: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
    };

    fn include(&mut self, sample: f32) {
        self.min = self.min.min(sample);
        self.max = self.max.max(sample);
    }

    fn merge(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaveformPyramid {
    channels: u16,
    frames: u64,
    levels: Vec<Vec<Peak>>,
}

impl WaveformPyramid {
    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    /// Peaks of `level`, indexed `bucket * channels + channel`.
    pub fn level(&self, level: usize) -> &[Peak] {
        &self.levels[level]
    }

    pub fn bucket_frames(&self, level: usize) -> usize {
        LEAF_FRAMES << level
    }
}

#[derive(Debug)]
pub struct PyramidBuilder {
    channels: usize,
    frames: u64,
    leaves: Vec<Peak>,
    current: Vec<Peak>,
    current_frames: usize,
}

impl PyramidBuilder {
    pub fn new(channels: u16) -> Self {
        assert!(channels > 0, "a waveform needs at least one channel");
        Self {
            channels: usize::from(channels),
            frames: 0,
            leaves: Vec::new(),
            current: vec![Peak::EMPTY; usize::from(channels)],
            current_frames: 0,
        }
    }

    pub fn push(&mut self, interleaved: &[f32]) {
        assert_eq!(
            interleaved.len() % self.channels,
            0,
            "interleaved input must hold whole frames"
        );
        for frame in interleaved.chunks_exact(self.channels) {
            for (peak, &sample) in self.current.iter_mut().zip(frame) {
                peak.include(sample);
            }
            self.current_frames += 1;
            if self.current_frames == LEAF_FRAMES {
                self.flush_leaf();
            }
        }
        self.frames += (interleaved.len() / self.channels) as u64;
    }

    pub fn finish(mut self) -> WaveformPyramid {
        if self.current_frames > 0 {
            self.flush_leaf();
        }
        let mut levels = Vec::new();
        if !self.leaves.is_empty() {
            levels.push(self.leaves);
            while levels[levels.len() - 1].len() > self.channels {
                let below = &levels[levels.len() - 1];
                let mut above = Vec::with_capacity(below.len().div_ceil(2));
                for pair in below.chunks(2 * self.channels) {
                    let (left, right) = pair.split_at(self.channels);
                    for (channel, &peak) in left.iter().enumerate() {
                        above.push(right.get(channel).map_or(peak, |&other| peak.merge(other)));
                    }
                }
                levels.push(above);
            }
        }
        WaveformPyramid {
            channels: self.channels as u16,
            frames: self.frames,
            levels,
        }
    }

    fn flush_leaf(&mut self) {
        self.leaves.extend_from_slice(&self.current);
        self.current.fill(Peak::EMPTY);
        self.current_frames = 0;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PyramidError {
    Unreadable(String),
    Empty,
}

impl fmt::Display for PyramidError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(formatter, "cannot read the audio file: {reason}"),
            Self::Empty => write!(formatter, "the audio file holds no frames"),
        }
    }
}

impl std::error::Error for PyramidError {}

pub fn build_pyramid(path: &Path) -> Result<WaveformPyramid, PyramidError> {
    let unreadable = |error: Error| PyramidError::Unreadable(error.to_string());
    let file = File::open(path).map_err(|error| unreadable(error.into()))?;
    let mut reader = WavReader::new(BufReader::new(file)).map_err(unreadable)?;
    let mut builder = PyramidBuilder::new(reader.spec().channels);
    reader
        .stream(|chunk| {
            builder.push(chunk);
            Ok(())
        })
        .map_err(unreadable)?;
    let pyramid = builder.finish();
    if pyramid.frames() == 0 {
        return Err(PyramidError::Empty);
    }
    Ok(pyramid)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransientConfig {
    pub sensitivity: f32,
    pub min_gap_ms: f32,
    pub noise_floor: f32,
    pub hop_frames: usize,
    pub window_hops: usize,
}

impl Default for TransientConfig {
    fn default() -> Self {
        Self {
            sensitivity: 0.5,
            min_gap_ms: 35.0,
            noise_floor: 0.002,
            hop_frames: 128,
            window_hops: 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransientMarker {
    pub frame: u64,
    pub strength: f32,
}

pub fn detect_transients_pcm(
    pcm: &Pcm,
    sample_rate: u32,
    config: &TransientConfig,
) -> Vec<TransientMarker> {
    let frames = pcm.available_frames() as usize;
    if frames == 0 || sample_rate == 0 || !matches!(pcm.channels, 1 | 2) {
        return Vec::new();
    }

    let sensitivity = clamp_finite(config.sensitivity, 0.0, 1.0, 0.5);
    let min_gap_ms = clamp_finite(config.min_gap_ms, 0.0, 10_000.0, 35.0);
    let noise_floor = clamp_finite(config.noise_floor, 0.0, 1.0, 0.002);
    let hop = config.hop_frames.clamp(1, frames);
    let window = config.window_hops.max(4);
    let min_gap_frames =
        ((f64::from(sample_rate) * f64::from(min_gap_ms)) / 1_000.0).round() as u64;

    let channels = usize::from(pcm.channels);
    let num_hops = frames.div_ceil(hop);
    let mut energy = Vec::with_capacity(num_hops);
    let mut best_frames = Vec::with_capacity(num_hops);
    let mut prev1 = [0.0_f64; 2];
    let mut prev2 = [0.0_f64; 2];

    for h in 0..num_hops {
        let start = h.saturating_mul(hop);
        let end = h.saturating_add(1).saturating_mul(hop).min(frames);
        let len = end - start;
        let mut sum_sq = 0.0_f64;
        let mut hf_peak = 0.0_f64;
        let mut best_inst = -1.0_f64;
        let mut best_f = start as u64;

        for f in start..end {
            let mut inst_frame = 0.0_f64;
            let mut d2_frame = 0.0_f64;
            for c in 0..channels {
                let raw = pcm.samples[f * channels + c];
                let sample = if raw.is_finite() { f64::from(raw) } else { 0.0 };
                let d1 = (sample - prev1[c]).abs();
                let d2 = if f == 0 {
                    d1
                } else if f == 1 {
                    if prev1[c] != 0.0 || frames <= 2 {
                        0.5 * (sample - 2.0 * prev1[c]).abs()
                    } else {
                        0.0
                    }
                } else {
                    0.5 * (sample - 2.0 * prev1[c] + prev2[c]).abs()
                };
                prev2[c] = prev1[c];
                prev1[c] = sample;
                sum_sq += d2 * d2;
                if d1 > inst_frame {
                    inst_frame = d1;
                }
                if d2 > d2_frame {
                    d2_frame = d2;
                }
            }
            if d2_frame > hf_peak {
                hf_peak = d2_frame;
            }
            if inst_frame > best_inst {
                best_inst = inst_frame;
                best_f = f as u64;
            }
        }

        let hf_rms = (sum_sq / (len * channels) as f64).sqrt();
        energy.push(0.6 * hf_rms + 0.4 * hf_peak);
        best_frames.push(best_f);
    }

    let mut flux = vec![0.0_f64; num_hops];
    let first_abs = (0..channels)
        .map(|c| {
            let raw = pcm.samples[c];
            if raw.is_finite() {
                f64::from(raw).abs()
            } else {
                0.0
            }
        })
        .fold(0.0_f64, f64::max);
    let noise_floor_f64 = f64::from(noise_floor);
    if num_hops == 1 {
        if energy[0] > noise_floor_f64 && (frames <= 3 || first_abs > noise_floor_f64) {
            flux[0] = energy[0];
        }
    } else {
        let post_stencil_hop = (2 / hop + 1).min(num_hops - 1);
        if energy[0] > 1.5 * energy[post_stencil_hop]
            || (frames <= 3 && first_abs > noise_floor_f64 && energy[0] > noise_floor_f64)
        {
            flux[0] = energy[0];
        }
    }
    for h in 1..num_hops {
        flux[h] = (energy[h] - energy[h - 1]).max(0.0);
    }

    pick_onset_peaks(
        &flux,
        &energy,
        &best_frames,
        sensitivity,
        noise_floor,
        window,
        min_gap_frames,
        0.10,
    )
}

pub fn detect_transients_pyramid(
    pyramid: &WaveformPyramid,
    sample_rate: u32,
    config: &TransientConfig,
) -> Vec<TransientMarker> {
    if pyramid.frames() == 0
        || pyramid.level_count() == 0
        || pyramid.channels() == 0
        || sample_rate == 0
    {
        return Vec::new();
    }

    let sensitivity = clamp_finite(config.sensitivity, 0.0, 1.0, 0.5);
    let min_gap_ms = clamp_finite(config.min_gap_ms, 0.0, 10_000.0, 35.0);
    let noise_floor = clamp_finite(config.noise_floor, 0.0, 1.0, 0.002);
    let window = config.window_hops.max(4);
    let min_gap_frames =
        ((f64::from(sample_rate) * f64::from(min_gap_ms)) / 1_000.0).round() as u64;

    let leaves = pyramid.level(0);
    let channels = usize::from(pyramid.channels());
    let num_buckets = leaves.len() / channels;
    if num_buckets == 0 {
        return Vec::new();
    }

    let mut env = Vec::with_capacity(num_buckets);
    let mut bucket_frames = Vec::with_capacity(num_buckets);
    let max_frame = pyramid.frames().saturating_sub(1);

    for b in 0..num_buckets {
        let mut mag = 0.0_f64;
        for c in 0..channels {
            let peak = leaves[b * channels + c];
            let min_abs = if peak.min.is_finite() {
                f64::from(peak.min).abs()
            } else {
                0.0
            };
            let max_abs = if peak.max.is_finite() {
                f64::from(peak.max).abs()
            } else {
                0.0
            };
            mag = mag.max(min_abs.max(max_abs));
        }
        env.push(mag);
        bucket_frames.push(((b as u64) * LEAF_FRAMES as u64).min(max_frame));
    }

    // Hold causal peak envelope across > 25 ms (20 Hz half-period) so steady sub-bass
    // tones do not dip at zero-crossings and emit false-positive onset flux.
    let hold_buckets =
        (((f64::from(sample_rate) * 0.030) / LEAF_FRAMES as f64).ceil() as usize).clamp(2, 64);
    let mut smooth = Vec::with_capacity(num_buckets);
    for b in 0..num_buckets {
        let start = b.saturating_sub(hold_buckets - 1);
        let held = env[start..=b].iter().copied().fold(0.0_f64, f64::max);
        smooth.push(held);
    }

    let mut flux = vec![0.0_f64; num_buckets];
    if num_buckets == 1 {
        if env[0] > f64::from(noise_floor) {
            flux[0] = env[0];
        }
    } else if env[0] > 1.5 * env[1] {
        flux[0] = env[0];
    }
    for b in 1..num_buckets {
        flux[b] = (smooth[b] - smooth[b - 1]).max(0.0);
    }

    pick_onset_peaks(
        &flux,
        &smooth,
        &bucket_frames,
        sensitivity,
        noise_floor,
        window,
        min_gap_frames,
        0.40,
    )
}

#[allow(clippy::too_many_arguments)]
fn pick_onset_peaks(
    flux: &[f64],
    energy: &[f64],
    frames: &[u64],
    sensitivity: f32,
    noise_floor: f32,
    window: usize,
    min_gap_frames: u64,
    energy_floor_scale: f64,
) -> Vec<TransientMarker> {
    let n = flux.len();
    if n == 0 {
        return Vec::new();
    }

    let max_flux = flux
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    if !max_flux.is_finite() || max_flux <= f64::from(noise_floor) {
        return Vec::new();
    }

    let mut prefix_flux = Vec::with_capacity(n + 1);
    let mut prefix_energy = Vec::with_capacity(n + 1);
    prefix_flux.push(0.0_f64);
    prefix_energy.push(0.0_f64);
    for i in 0..n {
        let f_val = if flux[i].is_finite() { flux[i] } else { 0.0 };
        let e_val = if energy[i].is_finite() {
            energy[i]
        } else {
            0.0
        };
        prefix_flux.push(prefix_flux[i] + f_val);
        prefix_energy.push(prefix_energy[i] + e_val);
    }

    let k = 1.0 + (1.0 - f64::from(sensitivity)) * 4.0;
    let mut markers: Vec<TransientMarker> = Vec::new();

    for i in 0..n {
        let lo = i.saturating_sub(window);
        let hi = i.saturating_add(window).min(n - 1);
        let count = (hi - lo + 1) as f64;
        let bg_count = (count - 1.0).max(1.0);
        let fi = if flux[i].is_finite() { flux[i] } else { 0.0 };
        let mu_flux = ((prefix_flux[hi + 1] - prefix_flux[lo]) - fi) / bg_count;
        let mu_energy = (prefix_energy[hi + 1] - prefix_energy[lo]) / count;
        let thresh = (k * mu_flux + energy_floor_scale * mu_energy).max(f64::from(noise_floor));

        if fi <= thresh {
            continue;
        }
        let left_ok = i == 0 || flux[i] > flux[i - 1];
        let right_ok = i + 1 == n || flux[i] >= flux[i + 1];
        if !(left_ok && right_ok) {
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

    markers
}

fn clamp_finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}
