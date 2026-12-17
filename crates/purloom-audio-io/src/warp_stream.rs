use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use crate::transients::MultiBandScratch;
use crate::{Pcm, TransientMarker, WarpBoundary, WarpMap};

const OLA_RING_CAP: usize = 16_384;
const OLA_RING_MASK: usize = OLA_RING_CAP - 1;
const WSOLA_SCORE_TAPS: usize = 64;
const WSOLA_COARSE_STEPS: usize = 24;
const WSOLA_FINE_STEPS: usize = 8;
const BEATS_CHUNK_FRAMES: usize = 65_536;
const BEATS_CHUNK_OVERLAP: usize = 2_048;

/// Streaming time-stretch / warp processing algorithm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WarpAlgorithm {
    /// Coupled pitch and tempo via 4-point Catmull-Rom / cubic Hermite resampling.
    RePitch,
    /// Transient-anchored slice playback with raised-cosine crossfades.
    Beats,
    /// YIN fundamental period estimation + pitch-synchronous overlap-add (PSOLA).
    Monophonic,
    /// Stereo-coherent streaming WSOLA with shared dual-channel lag alignment.
    #[default]
    Polyphonic,
    /// Multi-grain Hann-windowed granular streaming for creative/extreme stretches.
    Texture,
}

/// Random-access audio source abstraction for zero-copy streaming over [`Pcm`],
/// `Arc<Pcm>`, `&Pcm`, or chunked/virtual synthetic sources.
pub trait WarpSource {
    /// Number of channels (`1` for mono, `2` for stereo).
    fn channels(&self) -> u8;

    /// Total number of source frames available.
    fn total_frames(&self) -> u64;

    /// Returns a stereo sample pair `(left, right)` at `frame`.
    /// Mono sources duplicate their channel to both outputs; out-of-bounds or
    /// non-finite samples return `0.0`.
    fn frame_stereo(&self, frame: u64) -> (f32, f32);

    /// Optional control-side accounting for a bounded offline render. Live sources have no meter.
    fn account_analysis(&self, _sample_comparisons: u64) {}

    /// Bulk-reads `len = out_l.len().min(out_r.len())` frames starting at `start_frame`.
    fn read_stereo_range(&self, start_frame: u64, out_l: &mut [f32], out_r: &mut [f32]) {
        let len = out_l.len().min(out_r.len());
        for i in 0..len {
            let (l, r) = self.frame_stereo(start_frame.saturating_add(i as u64));
            out_l[i] = l;
            out_r[i] = r;
        }
    }
}

impl WarpSource for Pcm {
    #[inline]
    fn channels(&self) -> u8 {
        self.channels
    }

    #[inline]
    fn total_frames(&self) -> u64 {
        self.available_frames()
    }

    #[inline]
    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        let avail = self.available_frames();
        if frame >= avail {
            return (0.0, 0.0);
        }
        let idx = frame as usize;
        match self.channels {
            1 => {
                let s = sanitize_sample(self.samples[idx]);
                (s, s)
            }
            2 => {
                let base = idx * 2;
                (
                    sanitize_sample(self.samples[base]),
                    sanitize_sample(self.samples[base + 1]),
                )
            }
            _ => (0.0, 0.0),
        }
    }

    fn read_stereo_range(&self, start_frame: u64, out_l: &mut [f32], out_r: &mut [f32]) {
        let len = out_l.len().min(out_r.len());
        let avail = self.available_frames();
        if start_frame >= avail || !matches!(self.channels, 1 | 2) {
            out_l[..len].fill(0.0);
            out_r[..len].fill(0.0);
            return;
        }
        let copy_frames = len.min((avail - start_frame) as usize);
        let base_frame = start_frame as usize;
        if self.channels == 1 {
            let src = &self.samples[base_frame..base_frame + copy_frames];
            for i in 0..copy_frames {
                let s = sanitize_sample(src[i]);
                out_l[i] = s;
                out_r[i] = s;
            }
        } else {
            let src = &self.samples[base_frame * 2..(base_frame + copy_frames) * 2];
            for i in 0..copy_frames {
                out_l[i] = sanitize_sample(src[i * 2]);
                out_r[i] = sanitize_sample(src[i * 2 + 1]);
            }
        }
        if copy_frames < len {
            out_l[copy_frames..len].fill(0.0);
            out_r[copy_frames..len].fill(0.0);
        }
    }
}

impl<T: WarpSource + ?Sized> WarpSource for &T {
    #[inline]
    fn channels(&self) -> u8 {
        (**self).channels()
    }

    #[inline]
    fn total_frames(&self) -> u64 {
        (**self).total_frames()
    }

    #[inline]
    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        (**self).frame_stereo(frame)
    }

    fn read_stereo_range(&self, start_frame: u64, out_l: &mut [f32], out_r: &mut [f32]) {
        (**self).read_stereo_range(start_frame, out_l, out_r);
    }
}

impl<T: WarpSource + ?Sized> WarpSource for Arc<T> {
    #[inline]
    fn channels(&self) -> u8 {
        (**self).channels()
    }

    #[inline]
    fn total_frames(&self) -> u64 {
        (**self).total_frames()
    }

    #[inline]
    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        (**self).frame_stereo(frame)
    }

    fn read_stereo_range(&self, start_frame: u64, out_l: &mut [f32], out_r: &mut [f32]) {
        (**self).read_stereo_range(start_frame, out_l, out_r);
    }
}

impl<T: WarpSource + ?Sized> WarpSource for Box<T> {
    #[inline]
    fn channels(&self) -> u8 {
        (**self).channels()
    }

    #[inline]
    fn total_frames(&self) -> u64 {
        (**self).total_frames()
    }

    #[inline]
    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        (**self).frame_stereo(frame)
    }

    fn read_stereo_range(&self, start_frame: u64, out_l: &mut [f32], out_r: &mut [f32]) {
        (**self).read_stereo_range(start_frame, out_l, out_r);
    }
}

/// Configuration for [`WarpStreamer`].
#[derive(Clone, Debug, PartialEq)]
pub struct WarpConfig {
    /// Optional playback tempo override (BPM). When `None`, uses `warp_map.nominal_bpm()`.
    pub playback_bpm: Option<f64>,
    /// Pitch shift in semitones (clamped to `[-48.0, 48.0]`, default `0.0`).
    pub pitch_semitones: f32,
    /// Expected maximum audio block size for internal scratch sizing (default `1024`).
    pub max_block_size: usize,
    /// Optional pre-detected transient markers used by [`WarpAlgorithm::Beats`].
    /// When `None`, `Beats` detects transients lazily in bounded source chunks.
    pub transients: Option<Vec<TransientMarker>>,
    /// Grain duration in milliseconds for [`WarpAlgorithm::Texture`] (default `45.0`).
    pub texture_grain_ms: f32,
    /// Granular scatter amount in `[0.0, 1.0]` for [`WarpAlgorithm::Texture`] (default `0.15`).
    pub texture_flux: f32,
}

impl Default for WarpConfig {
    fn default() -> Self {
        Self {
            playback_bpm: None,
            pitch_semitones: 0.0,
            max_block_size: 1_024,
            transients: None,
            texture_grain_ms: 45.0,
            texture_flux: 0.15,
        }
    }
}

/// Real-time streaming multi-mode time-stretch and pitch-shift processor operating
/// directly over a [`WarpSource`] + [`WarpMap`] with O(block_size) bounded scratch memory.
pub struct WarpStreamer<S: WarpSource = Arc<Pcm>> {
    source: S,
    warp_map: WarpMap,
    algorithm: WarpAlgorithm,
    sample_rate: u32,
    effective_source_frames: u64,
    origin_beat: f64,
    end_beat: f64,
    playback_bpm: f64,
    frames_per_beat: f64,
    total_timeline_frames: u64,
    timeline_pos: u64,
    pitch_semitones: f32,
    pitch_ratio: f64,
    max_block_size: usize,

    // RePitch streaming phase (used when pitch_semitones != 0.0).
    repitch_src_pos: f64,
    repitch_phase_valid: bool,

    // Shared OLA ring buffer for Monophonic / Polyphonic / Texture (fixed O(1) capacity).
    ring_l: Vec<f32>,
    ring_r: Vec<f32>,
    ring_w: Vec<f32>,

    // Monophonic (YIN + PSOLA) state.
    mono_min_lag: usize,
    mono_max_lag: usize,
    mono_next_center: f64,
    mono_prev_src: f64,
    mono_has_prev: bool,
    mono_last_period: f64,
    mono_last_voiced: bool,
    mono_grains_since_full_scan: u32,
    mono_buf_l: Vec<f32>,
    mono_buf_r: Vec<f32>,
    mono_analysis: Vec<f32>,
    mono_ds: Vec<f32>,
    mono_yin_diff: Vec<f64>,

    // Polyphonic (stereo-coherent WSOLA) state.
    poly_win: usize,
    poly_hop: usize,
    poly_search: usize,
    poly_next_start: i64,
    poly_nat_src: f64,
    poly_has_prev: bool,
    poly_hann: Vec<f32>,
    poly_nat_l: Vec<f32>,
    poly_nat_r: Vec<f32>,
    poly_cand_l: Vec<f32>,
    poly_cand_r: Vec<f32>,

    // Texture (multi-grain Hann granular) state.
    tex_grain_len: usize,
    tex_grain_hop: usize,
    tex_flux: f32,
    tex_next_start: i64,
    tex_grain_index: u64,
    tex_hann: Vec<f32>,

    // Beats (transient-anchored slice playback) state.
    beats_explicit_slices: Option<Vec<u64>>,
    beats_chunk_start: u64,
    beats_chunk_end: u64,
    beats_chunk_slices: Vec<u32>,
    beats_detector: MultiBandScratch,
}

impl<S: WarpSource> WarpStreamer<S> {
    /// Creates a new real-time streaming warp processor positioned at timeline frame `0`.
    pub fn new(source: S, warp_map: WarpMap, algorithm: WarpAlgorithm, config: WarpConfig) -> Self {
        let sample_rate = warp_map.sample_rate();
        let effective_source_frames = warp_map.source_frames().min(source.total_frames());
        let origin_beat = warp_map.beat_at_frame(0.0, WarpBoundary::Extrapolate);
        let end_beat =
            warp_map.beat_at_frame(effective_source_frames as f64, WarpBoundary::Extrapolate);

        let playback_bpm = sanitize_bpm(config.playback_bpm, warp_map.nominal_bpm());
        let frames_per_beat = (60.0 / playback_bpm) * f64::from(sample_rate);
        let total_beats = (end_beat - origin_beat).max(0.0);
        let total_timeline_frames = if effective_source_frames == 0 || !total_beats.is_finite() {
            0
        } else {
            (total_beats * frames_per_beat).round().max(0.0) as u64
        };

        let pitch_semitones = sanitize_semitones(config.pitch_semitones);
        let pitch_ratio = semitones_to_ratio(pitch_semitones);
        let max_block_size = config.max_block_size.clamp(16, 16_384);

        // Monophonic PSOLA sizing.
        let mono_min_lag = (sample_rate as usize / 1_200).clamp(16, 256);
        let mono_max_lag = (sample_rate as usize / 50).clamp(mono_min_lag * 2, 2_048);
        let mono_buf_len = mono_max_lag * 2 + 16;

        // Polyphonic WSOLA sizing.
        let poly_win = ((sample_rate as usize * 32) / 1_000).clamp(256, 2_048) & !1;
        let poly_hop = poly_win / 2;
        let poly_search = ((sample_rate as usize * 10) / 1_000).clamp(32, 512);
        let poly_hann = build_hann(poly_win);
        let poly_cand_len = poly_hop + 2 * poly_search + 16;

        // Texture granular sizing.
        let grain_ms = clamp_finite(config.texture_grain_ms, 5.0, 200.0, 45.0);
        let tex_grain_len = (((f64::from(grain_ms) * f64::from(sample_rate)) / 1_000.0).round()
            as usize)
            .clamp(128, OLA_RING_CAP / 2)
            & !1;
        let tex_grain_hop = (tex_grain_len / 4).max(32);
        let tex_flux = clamp_finite(config.texture_flux, 0.0, 1.0, 0.15);
        let tex_hann = build_hann(tex_grain_len);

        // Explicit Beats slices if caller supplied transient markers.
        let beats_explicit_slices = config
            .transients
            .map(|markers| build_slice_boundaries(&markers, &warp_map, effective_source_frames));

        // A live mode switch can enter Beats on the audio thread.
        let chunk = if beats_explicit_slices.is_none() {
            effective_source_frames.min(BEATS_CHUNK_FRAMES as u64) as usize
        } else {
            0
        };
        let beats_detector = MultiBandScratch::streaming(chunk, sample_rate);
        // Strictly ordered whole-frame anchors, one marker per hop, and endpoint room.
        let slice_capacity = if chunk == 0 {
            0
        } else {
            (beats_detector.marker_limit() + warp_map.len().min(chunk) + 2)
                .max(chunk.div_ceil(256) + 1)
        };
        let mut streamer = Self {
            source,
            warp_map,
            algorithm,
            sample_rate,
            effective_source_frames,
            origin_beat,
            end_beat,
            playback_bpm,
            frames_per_beat,
            total_timeline_frames,
            timeline_pos: 0,
            pitch_semitones,
            pitch_ratio,
            max_block_size,

            repitch_src_pos: 0.0,
            repitch_phase_valid: false,

            ring_l: vec![0.0; OLA_RING_CAP],
            ring_r: vec![0.0; OLA_RING_CAP],
            ring_w: vec![0.0; OLA_RING_CAP],

            mono_min_lag,
            mono_max_lag,
            mono_next_center: 0.0,
            mono_prev_src: 0.0,
            mono_has_prev: false,
            mono_last_period: (f64::from(sample_rate) / 150.0)
                .clamp(mono_min_lag as f64, mono_max_lag as f64),
            mono_last_voiced: false,
            mono_grains_since_full_scan: 0,
            mono_buf_l: vec![0.0; mono_buf_len],
            mono_buf_r: vec![0.0; mono_buf_len],
            mono_analysis: vec![0.0; mono_buf_len],
            mono_ds: vec![0.0; mono_buf_len / 2 + 2],
            mono_yin_diff: vec![0.0; mono_max_lag + 2],

            poly_win,
            poly_hop,
            poly_search,
            poly_next_start: 0,
            poly_nat_src: 0.0,
            poly_has_prev: false,
            poly_hann,
            poly_nat_l: vec![0.0; poly_hop],
            poly_nat_r: vec![0.0; poly_hop],
            poly_cand_l: vec![0.0; poly_cand_len],
            poly_cand_r: vec![0.0; poly_cand_len],

            tex_grain_len,
            tex_grain_hop,
            tex_flux,
            tex_next_start: 0,
            tex_grain_index: 0,
            tex_hann,

            beats_explicit_slices,
            beats_chunk_start: u64::MAX,
            beats_chunk_end: 0,
            beats_chunk_slices: Vec::with_capacity(slice_capacity),
            beats_detector,
        };
        streamer.reset_streaming_state(0);
        streamer
    }

    /// Repositions the streaming playhead to `timeline_frame` and resets internal OLA state.
    pub fn seek(&mut self, timeline_frame: u64) {
        self.timeline_pos = timeline_frame.min(self.total_timeline_frames);
        self.reset_streaming_state(self.timeline_pos);
    }

    /// Switches the active warp algorithm at the current playhead position.
    pub fn set_algorithm(&mut self, algorithm: WarpAlgorithm) {
        if self.algorithm != algorithm {
            self.algorithm = algorithm;
            self.reset_streaming_state(self.timeline_pos);
        }
    }

    /// Updates the pitch shift in semitones (sanitized and clamped to `[-48.0, 48.0]`).
    pub fn set_pitch_semitones(&mut self, semitones: f32) {
        let clamped = sanitize_semitones(semitones);
        self.pitch_semitones = clamped;
        self.pitch_ratio = semitones_to_ratio(clamped);
    }

    /// Updates playback tempo override (BPM). `None` reverts to `warp_map.nominal_bpm()`.
    pub fn set_playback_bpm(&mut self, bpm: Option<f64>) {
        let next_bpm = sanitize_bpm(bpm, self.warp_map.nominal_bpm());
        if (next_bpm - self.playback_bpm).abs() <= f64::EPSILON {
            return;
        }
        let current_beat = self.origin_beat + self.timeline_pos as f64 / self.frames_per_beat;
        self.playback_bpm = next_bpm;
        self.frames_per_beat = (60.0 / self.playback_bpm) * f64::from(self.sample_rate);
        let total_beats = (self.end_beat - self.origin_beat).max(0.0);
        self.total_timeline_frames =
            if self.effective_source_frames == 0 || !total_beats.is_finite() {
                0
            } else {
                (total_beats * self.frames_per_beat).round().max(0.0) as u64
            };
        let new_pos = ((current_beat - self.origin_beat) * self.frames_per_beat)
            .round()
            .max(0.0) as u64;
        self.seek(new_pos);
    }

    /// Reports algorithmic lookahead latency in samples (currently zero-latency timeline-aligned).
    pub fn latency_samples(&self) -> usize {
        0
    }

    /// Returns the active [`WarpAlgorithm`].
    pub fn algorithm(&self) -> WarpAlgorithm {
        self.algorithm
    }

    /// Returns the current pitch shift in semitones.
    pub fn pitch_semitones(&self) -> f32 {
        self.pitch_semitones
    }

    /// Returns the current playback position in timeline frames.
    pub fn position(&self) -> u64 {
        self.timeline_pos
    }

    /// Returns the total timeline duration in frames under the current `WarpMap` and tempo.
    pub fn total_timeline_frames(&self) -> u64 {
        self.total_timeline_frames
    }

    /// Returns a reference to the underlying [`WarpSource`].
    pub fn source(&self) -> &S {
        &self.source
    }

    /// Returns a reference to the active [`WarpMap`].
    pub fn warp_map(&self) -> &WarpMap {
        &self.warp_map
    }

    /// Returns the approximate heap bytes currently allocated for internal streaming scratch buffers.
    pub fn scratch_memory_bytes(&self) -> usize {
        let f32_elems = self.ring_l.capacity()
            + self.ring_r.capacity()
            + self.ring_w.capacity()
            + self.mono_buf_l.capacity()
            + self.mono_buf_r.capacity()
            + self.mono_analysis.capacity()
            + self.mono_ds.capacity()
            + self.poly_hann.capacity()
            + self.poly_nat_l.capacity()
            + self.poly_nat_r.capacity()
            + self.poly_cand_l.capacity()
            + self.poly_cand_r.capacity()
            + self.tex_hann.capacity();
        let f64_elems = self.mono_yin_diff.capacity();
        let u64_elems = self.beats_explicit_slices.as_ref().map_or(0, Vec::capacity);
        f32_elems * std::mem::size_of::<f32>()
            + f64_elems * std::mem::size_of::<f64>()
            + u64_elems * std::mem::size_of::<u64>()
            + self.beats_chunk_slices.capacity() * std::mem::size_of::<u32>()
            + self.beats_detector.memory_bytes()
    }

    /// Renders up to `out_l.len().min(out_r.len())` stereo timeline frames into `out_l` and `out_r`.
    /// Returns the exact number of timeline frames rendered (any tail past clip end is zero-filled).
    pub fn read_block(&mut self, out_l: &mut [f32], out_r: &mut [f32]) -> usize {
        let req = out_l.len().min(out_r.len());
        if req == 0 {
            return 0;
        }
        if self.effective_source_frames == 0 || self.timeline_pos >= self.total_timeline_frames {
            out_l[..req].fill(0.0);
            out_r[..req].fill(0.0);
            return 0;
        }

        let remaining = (self.total_timeline_frames - self.timeline_pos) as usize;
        let to_write = req.min(remaining);

        // Process in bounded sub-blocks up to `max_block_size` so scratch usage stays O(block_size).
        let mut offset = 0;
        while offset < to_write {
            let chunk = (to_write - offset).min(self.max_block_size);
            let dst_l = &mut out_l[offset..offset + chunk];
            let dst_r = &mut out_r[offset..offset + chunk];
            match self.algorithm {
                WarpAlgorithm::RePitch => self.render_repitch(dst_l, dst_r),
                WarpAlgorithm::Beats => self.render_beats(dst_l, dst_r),
                WarpAlgorithm::Monophonic => self.render_monophonic(dst_l, dst_r),
                WarpAlgorithm::Polyphonic => self.render_polyphonic(dst_l, dst_r),
                WarpAlgorithm::Texture => self.render_texture(dst_l, dst_r),
            }
            offset += chunk;
        }

        if to_write < req {
            out_l[to_write..req].fill(0.0);
            out_r[to_write..req].fill(0.0);
        }

        to_write
    }

    fn reset_streaming_state(&mut self, pos: u64) {
        self.ring_l.fill(0.0);
        self.ring_r.fill(0.0);
        self.ring_w.fill(0.0);

        self.repitch_src_pos = self.source_frame_at(pos as f64);
        self.repitch_phase_valid = true;

        self.mono_next_center = pos as f64;
        self.mono_prev_src = self.repitch_src_pos;
        self.mono_has_prev = false;
        self.mono_last_voiced = false;
        self.mono_grains_since_full_scan = 0;

        self.poly_next_start = pos as i64 - self.poly_hop as i64;
        self.poly_nat_src = self.repitch_src_pos;
        self.poly_has_prev = false;

        self.tex_next_start = pos as i64 - (self.tex_grain_len as i64 - self.tex_grain_hop as i64);
        self.tex_grain_index = pos / self.tex_grain_hop as u64;
    }

    #[inline]
    fn source_frame_at(&self, timeline_frame: f64) -> f64 {
        if self.effective_source_frames == 0 || !timeline_frame.is_finite() {
            return 0.0;
        }
        let beat = self.origin_beat + timeline_frame / self.frames_per_beat;
        let src = self.warp_map.frame_at_beat(beat, WarpBoundary::Extrapolate);
        if src.is_finite() {
            src.clamp(0.0, self.effective_source_frames as f64)
        } else {
            0.0
        }
    }

    #[inline]
    fn timeline_frame_at_source(&self, source_frame: f64) -> f64 {
        if self.total_timeline_frames == 0 || !source_frame.is_finite() {
            return 0.0;
        }
        let beat = self
            .warp_map
            .beat_at_frame(source_frame, WarpBoundary::Extrapolate);
        let tl = (beat - self.origin_beat) * self.frames_per_beat;
        if tl.is_finite() {
            tl.clamp(0.0, self.total_timeline_frames as f64)
        } else {
            0.0
        }
    }

    /// 4-point Catmull-Rom / cubic Hermite fractional sample lookup.
    #[inline]
    fn sample_cubic(&self, pos: f64) -> (f32, f32) {
        if self.effective_source_frames == 0 || !pos.is_finite() {
            return (0.0, 0.0);
        }
        let max_idx = (self.effective_source_frames - 1) as i64;
        if pos < 0.0 || pos > max_idx as f64 + 1.0 {
            return (0.0, 0.0);
        }
        let i = pos.floor() as i64;
        let t = (pos - i as f64) as f32;

        let fetch = |idx: i64| -> (f32, f32) {
            let clamped = idx.clamp(0, max_idx) as u64;
            self.source.frame_stereo(clamped)
        };

        let (l0, r0) = fetch(i - 1);
        let (l1, r1) = fetch(i);
        let (l2, r2) = fetch(i + 1);
        let (l3, r3) = fetch(i + 2);

        (
            sanitize_sample(catmull_rom(l0, l1, l2, l3, t)),
            sanitize_sample(catmull_rom(r0, r1, r2, r3, t)),
        )
    }

    #[inline]
    fn pop_ola_frame(&mut self, abs_frame: u64) -> (f32, f32) {
        let idx = (abs_frame as usize) & OLA_RING_MASK;
        let w = self.ring_w[idx];
        let (l, r) = if w > 1e-6 {
            let inv = 1.0 / w;
            (
                sanitize_sample(self.ring_l[idx] * inv),
                sanitize_sample(self.ring_r[idx] * inv),
            )
        } else {
            (0.0, 0.0)
        };
        self.ring_l[idx] = 0.0;
        self.ring_r[idx] = 0.0;
        self.ring_w[idx] = 0.0;
        (l, r)
    }

    // -------------------------------------------------------------------------
    // 1. RePitch: 4-point Catmull-Rom / cubic Hermite fractional resampling
    // -------------------------------------------------------------------------
    fn render_repitch(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        let pitched = self.pitch_semitones.abs() > 1e-5;
        if !self.repitch_phase_valid {
            self.repitch_src_pos = self.source_frame_at(self.timeline_pos as f64);
            self.repitch_phase_valid = true;
        }
        for i in 0..n {
            let t = self.timeline_pos + i as u64;
            let src_pos = if !pitched {
                self.source_frame_at(t as f64)
            } else {
                let p = self.repitch_src_pos;
                let ds = (self.source_frame_at((t + 1) as f64) - self.source_frame_at(t as f64))
                    .max(0.0);
                self.repitch_src_pos = (self.repitch_src_pos + ds * self.pitch_ratio)
                    .clamp(0.0, self.effective_source_frames as f64);
                p
            };
            let (l, r) = self.sample_cubic(src_pos);
            out_l[i] = l;
            out_r[i] = r;
        }
        self.timeline_pos += n as u64;
        if !pitched {
            self.repitch_src_pos = self.source_frame_at(self.timeline_pos as f64);
        }
    }

    // -------------------------------------------------------------------------
    // 2. Beats: transient-anchored slice playback with raised-cosine crossfades
    // -------------------------------------------------------------------------
    fn render_beats(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        let xfade_base = 0.004 * f64::from(self.sample_rate);
        let pitch_ratio = self.pitch_ratio;
        let max_src = self.effective_source_frames;

        for i in 0..n {
            let t = self.timeline_pos + i as u64;
            let t_f = t as f64;
            let mapped_src = self.source_frame_at(t_f);
            let (s_start, s_end) = self.beats_slice_for_source(mapped_src);

            let o_start = self.timeline_frame_at_source(s_start as f64);
            let o_end = self.timeline_frame_at_source(s_end as f64);
            let slice_src_len = s_end.saturating_sub(s_start) as f64;
            let slice_tl_len = (o_end - o_start).max(1.0);

            if slice_src_len <= 0.0 {
                out_l[i] = 0.0;
                out_r[i] = 0.0;
                continue;
            }

            let xfade = xfade_base
                .min(slice_tl_len * 0.25)
                .min(slice_src_len * 0.25)
                .max(1.0);
            let dt = (t_f - o_start).max(0.0);
            let src_offset = dt * pitch_ratio;

            let (mut l, mut r) = if src_offset < slice_src_len {
                let (sl, sr) = self.sample_cubic(s_start as f64 + src_offset);
                // Smooth raised-cosine fade-out near slice end when stretched (prevents double-trigger).
                if slice_tl_len > slice_src_len / pitch_ratio + 1.0
                    && src_offset > slice_src_len - xfade
                {
                    let u = ((src_offset - (slice_src_len - xfade)) / xfade).clamp(0.0, 1.0);
                    let gain = (0.5 * (1.0 + (PI * u).cos())) as f32;
                    (sl * gain, sr * gain)
                } else {
                    (sl, sr)
                }
            } else {
                (0.0, 0.0)
            };

            // Raised-cosine splice crossfade approaching the next transient onset.
            if s_end < max_src && t_f >= o_end - xfade && t_f < o_end {
                let rem = (o_end - t_f).clamp(0.0, xfade);
                let u = 1.0 - rem / xfade;
                let fade_out = (0.5 * (1.0 + (PI * u).cos())) as f32;
                let fade_in = 1.0 - fade_out;
                let pre_src = s_end as f64 - rem * pitch_ratio;
                let (nl, nr) = if pre_src >= 0.0 {
                    self.sample_cubic(pre_src)
                } else {
                    (0.0, 0.0)
                };
                l = l * fade_out + nl * fade_in;
                r = r * fade_out + nr * fade_in;
            }

            out_l[i] = sanitize_sample(l);
            out_r[i] = sanitize_sample(r);
        }

        self.timeline_pos += n as u64;
    }

    fn beats_slice_for_source(&mut self, mapped_src: f64) -> (u64, u64) {
        let src_u64 = (mapped_src.floor().max(0.0) as u64).min(self.effective_source_frames);
        if let Some(slices) = &self.beats_explicit_slices {
            return lookup_slice(slices, src_u64, self.effective_source_frames);
        }

        // Lazy bounded chunked transient analysis (O(1) scratch memory even on multi-hour clips).
        let needs_chunk = self.beats_chunk_start == u64::MAX
            || src_u64 < self.beats_chunk_start
            || src_u64 >= self.beats_chunk_end;
        if needs_chunk {
            self.populate_beats_chunk(src_u64);
        }
        let start = self.beats_chunk_start;
        let (lo, hi) = lookup_slice(
            &self.beats_chunk_slices,
            (src_u64 - start) as u32,
            (self.beats_chunk_end - start) as u32,
        );
        (start + u64::from(lo), start + u64::from(hi))
    }

    fn populate_beats_chunk(&mut self, anchor_src: u64) {
        let chunk_start = anchor_src.saturating_sub(BEATS_CHUNK_OVERLAP as u64);
        let chunk_end = chunk_start
            .saturating_add(BEATS_CHUNK_FRAMES as u64)
            .min(self.effective_source_frames);
        let len = chunk_end.saturating_sub(chunk_start) as usize;

        // OLA is inactive in Beats; every mode change resets the rings.
        self.source.account_analysis((len * 2) as u64);
        let mut loaded = 0..0;
        let markers = self.beats_detector.detect_chunk(
            len,
            |frame, ch| {
                if !loaded.contains(&frame) {
                    loaded = frame..(frame + OLA_RING_CAP).min(len);
                    self.source.read_stereo_range(
                        chunk_start + frame as u64,
                        &mut self.ring_l[..loaded.len()],
                        &mut self.ring_r[..loaded.len()],
                    );
                }
                let i = frame - loaded.start;
                if ch == 0 {
                    self.ring_l[i]
                } else {
                    self.ring_r[i]
                }
            },
            self.sample_rate,
            chunk_start,
        );
        let slices = &mut self.beats_chunk_slices;
        slices.clear();
        for m in markers {
            if m.frame >= chunk_start && m.frame < chunk_end {
                slices.push((m.frame - chunk_start) as u32);
            }
        }
        let anchors = self.warp_map.anchors();
        let from = anchors.partition_point(|a| a.source_frame < chunk_start);
        for anchor in &anchors[from..] {
            if anchor.source_frame >= chunk_end {
                break;
            }
            slices.push((anchor.source_frame - chunk_start) as u32);
        }

        // Reload right at the last real transient inside this chunk (when strictly past `anchor_src`
        // and not yet at end-of-clip) so real slices never get split by arbitrary chunk edges.
        let valid_end = if chunk_end < self.effective_source_frames {
            match slices.iter().copied().max() {
                Some(last) if chunk_start + u64::from(last) > anchor_src => {
                    chunk_start + u64::from(last)
                }
                _ => chunk_end,
            }
        } else {
            chunk_end
        };
        let end = (valid_end - chunk_start) as u32;
        slices.push(0);
        slices.push(end);
        slices.sort_unstable();
        slices.dedup();

        // Fallback periodic micro-slices when a long chunk has zero transients (e.g. steady drone).
        if slices.len() == 2 && end > self.sample_rate / 4 {
            let step = (self.sample_rate / 8).max(256) as usize;
            slices.clear();
            for f in (0..end).step_by(step) {
                slices.push(f);
            }
            slices.push(end);
        }

        self.beats_chunk_start = chunk_start;
        self.beats_chunk_end = valid_end;
    }

    // -------------------------------------------------------------------------
    // 3. Monophonic: YIN pitch estimation + phase-locked TD-PSOLA
    // -------------------------------------------------------------------------
    fn render_monophonic(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        let guard = self.mono_max_lag as f64;
        for i in 0..n {
            let t = self.timeline_pos + i as u64;
            while self.mono_next_center <= (t as f64) + guard {
                self.synthesize_monophonic_grain(t as i64);
            }
            let (l, r) = self.pop_ola_frame(t);
            out_l[i] = l;
            out_r[i] = r;
        }
        self.timeline_pos += n as u64;
    }

    fn synthesize_monophonic_grain(&mut self, min_tl_frame: i64) {
        let center_tl = self.mono_next_center;
        let target_src = self.source_frame_at(center_tl);

        let (period, voiced) = self.estimate_pitch_period(target_src);
        let mut grain_src = if voiced {
            if self.mono_has_prev {
                let k = ((target_src - self.mono_prev_src) / period).round();
                let snapped = self.mono_prev_src + k * period;
                if (snapped - target_src).abs() <= 1.75 * period
                    && snapped >= 0.0
                    && snapped <= self.effective_source_frames as f64
                {
                    snapped
                } else {
                    target_src
                }
            } else {
                target_src
            }
        } else {
            target_src
        };

        let synth_step = if voiced {
            (period / self.pitch_ratio).clamp(8.0, self.mono_max_lag as f64)
        } else {
            (f64::from(self.sample_rate) * 0.010).clamp(32.0, (self.mono_max_lag / 2) as f64)
        };
        let half = period.max(synth_step).min(self.mono_max_lag as f64);

        // Keep voiced grain centers at least one half-window inside valid audio when possible
        // by shifting by an exact integer period (zero phase error, zero boundary droop).
        if voiced {
            let max_f = self.effective_source_frames as f64;
            if center_tl > min_tl_frame as f64 && grain_src < half && grain_src + period <= max_f {
                grain_src += period;
            } else if grain_src + half > max_f && grain_src >= period {
                grain_src -= period;
            }
        }

        self.mono_prev_src = grain_src;
        self.mono_has_prev = true;

        let start_tl = (center_tl - half).ceil() as i64;
        let end_tl = (center_tl + half).floor() as i64;
        let clamped_start = start_tl.max(min_tl_frame);
        let max_tl = min_tl_frame + (OLA_RING_CAP as i64 - 16);
        let clamped_end = end_tl.min(max_tl);

        let inv_half = 1.0 / half.max(1.0);
        for tl in clamped_start..=clamped_end {
            let rel = tl as f64 - center_tl;
            let u = rel * inv_half;
            if u.abs() >= 1.0 {
                continue;
            }
            let w = (0.5 * (1.0 + (PI * u).cos())) as f32;
            if w <= 0.0 {
                continue;
            }
            let src_pos = grain_src + rel;
            let (l, r) = self.sample_cubic(src_pos);
            let idx = (tl as usize) & OLA_RING_MASK;
            self.ring_l[idx] += l * w;
            self.ring_r[idx] += r * w;
            self.ring_w[idx] += w;
        }

        self.mono_next_center += synth_step;
    }

    /// Hybrid tracked + 2x-downsampled YIN (CMNDF) pitch period estimator with
    /// parabolic sub-sample refinement.
    fn estimate_pitch_period(&mut self, center_src: f64) -> (f64, bool) {
        let max_lag = self.mono_max_lag;
        let min_lag = self.mono_min_lag;
        let buf_len = (max_lag * 2).min(self.mono_buf_l.len());
        let default_period =
            (f64::from(self.sample_rate) / 150.0).clamp(min_lag as f64, max_lag as f64);

        if self.effective_source_frames < (min_lag * 2) as u64 {
            self.mono_last_voiced = false;
            return (default_period, false);
        }

        let max_start = self.effective_source_frames.saturating_sub(buf_len as u64);
        let start = ((center_src as i64) - (buf_len as i64 / 2)).max(0) as u64;
        let start = start.min(max_start);

        self.source.read_stereo_range(
            start,
            &mut self.mono_buf_l[..buf_len],
            &mut self.mono_buf_r[..buf_len],
        );

        // Collapse to mono safely without canceling anti-phase stereo signals.
        let mut energy_sum = 0.0_f64;
        let mut energy_l = 0.0_f64;
        let mut energy_r = 0.0_f64;
        for i in 0..buf_len {
            let l = f64::from(self.mono_buf_l[i]);
            let r = f64::from(self.mono_buf_r[i]);
            let s = 0.5 * (l + r);
            energy_sum += s * s;
            energy_l += l * l;
            energy_r += r * r;
        }
        let max_ch_energy = energy_l.max(energy_r);
        if max_ch_energy <= 1e-10 * buf_len as f64 {
            self.mono_last_voiced = false;
            return (default_period, false);
        }
        if energy_sum >= 0.25 * max_ch_energy {
            for i in 0..buf_len {
                self.mono_analysis[i] = 0.5 * (self.mono_buf_l[i] + self.mono_buf_r[i]);
            }
        } else if energy_l >= energy_r {
            self.mono_analysis[..buf_len].copy_from_slice(&self.mono_buf_l[..buf_len]);
        } else {
            self.mono_analysis[..buf_len].copy_from_slice(&self.mono_buf_r[..buf_len]);
        }

        // Fast full-rate tracking around the previous voiced period (checks <= 25 lags).
        let eval_len = (buf_len / 2).min(512);
        if self.mono_last_voiced && self.mono_grains_since_full_scan < 12 {
            let prev = self.mono_last_period.round() as usize;
            let lo = prev.saturating_sub(12).max(min_lag);
            let hi = (prev + 12)
                .min(max_lag)
                .min(buf_len.saturating_sub(eval_len + 1));
            if lo + 2 <= hi {
                let mut track_errs = [1.0_f64; 25];
                let count = (hi - lo + 1).min(track_errs.len());
                self.source.account_analysis((count * eval_len) as u64);
                let mut best_idx = 0;
                let mut best_val = f64::INFINITY;
                for (k, slot) in track_errs.iter_mut().enumerate().take(count) {
                    let lag = lo + k;
                    let (diff, energy) = yin_diff_and_energy(&self.mono_analysis, eval_len, lag);
                    let val = if energy > 1e-12 { diff / energy } else { 1.0 };
                    *slot = val;
                    if val < best_val {
                        best_val = val;
                        best_idx = k;
                    }
                }
                if best_val < 0.08 {
                    let best_lag = lo + best_idx;
                    let offset = if best_idx > 0 && best_idx + 1 < count {
                        parabolic_offset(
                            track_errs[best_idx - 1],
                            track_errs[best_idx],
                            track_errs[best_idx + 1],
                        )
                    } else {
                        0.0
                    };
                    let period = (best_lag as f64 + offset).clamp(min_lag as f64, max_lag as f64);
                    self.mono_last_period = period;
                    self.mono_grains_since_full_scan += 1;
                    return (period, true);
                }
            }
        }

        // Full-range YIN scan (2x box-downsampled when sample_rate >= 32 kHz for real-time speed).
        self.mono_grains_since_full_scan = 0;
        let ds_factor = if self.sample_rate >= 32_000 { 2 } else { 1 };
        let (signal, ds_len, ds_min, ds_max) = if ds_factor == 2 {
            let n_ds = buf_len / 2;
            for i in 0..n_ds {
                self.mono_ds[i] = 0.5 * (self.mono_analysis[i * 2] + self.mono_analysis[i * 2 + 1]);
            }
            (
                &self.mono_ds[..n_ds],
                n_ds,
                (min_lag / 2).max(8),
                (max_lag / 2).min(n_ds / 2),
            )
        } else {
            (
                &self.mono_analysis[..buf_len],
                buf_len,
                min_lag,
                max_lag.min(buf_len / 2),
            )
        };

        let ds_eval = (ds_len / 2).min(256);
        if ds_max <= ds_min + 1 || ds_eval < 16 {
            self.mono_last_voiced = false;
            return (default_period, false);
        }

        self.source.account_analysis((ds_max * ds_eval) as u64);
        self.mono_yin_diff[0] = 1.0;
        let mut running_sum = 0.0_f64;
        for lag in 1..=ds_max {
            let mut sum = 0.0_f64;
            for j in 0..ds_eval {
                let d = f64::from(signal[j] - signal[j + lag]);
                sum += d * d;
            }
            running_sum += sum;
            self.mono_yin_diff[lag] = if running_sum > 1e-18 {
                sum * (lag as f64) / running_sum
            } else {
                1.0
            };
        }

        // Classic YIN absolute threshold pick: first local minimum below 0.15.
        let mut chosen_ds = None;
        let mut lag = ds_min;
        while lag <= ds_max {
            if self.mono_yin_diff[lag] < 0.15 {
                while lag < ds_max && self.mono_yin_diff[lag + 1] < self.mono_yin_diff[lag] {
                    lag += 1;
                }
                chosen_ds = Some((lag, self.mono_yin_diff[lag]));
                break;
            }
            lag += 1;
        }
        if chosen_ds.is_none() {
            let mut best = (ds_min, self.mono_yin_diff[ds_min]);
            for l in (ds_min + 1)..=ds_max {
                if self.mono_yin_diff[l] < best.1 {
                    best = (l, self.mono_yin_diff[l]);
                }
            }
            if best.1 < 0.35 {
                chosen_ds = Some(best);
            }
        }

        let Some((coarse_ds, _)) = chosen_ds else {
            self.mono_last_voiced = false;
            return (default_period, false);
        };

        // Refine at full sample rate around `coarse_ds * ds_factor` ± 4 lags + parabolic fit.
        let coarse_full = coarse_ds * ds_factor;
        let r_lo = coarse_full.saturating_sub(4).max(min_lag);
        let r_hi = (coarse_full + 4)
            .min(max_lag)
            .min(buf_len.saturating_sub(eval_len + 1));
        if r_lo >= r_hi {
            let p = (coarse_full as f64).clamp(min_lag as f64, max_lag as f64);
            self.mono_last_period = p;
            self.mono_last_voiced = true;
            return (p, true);
        }

        let mut errs = [0.0_f64; 11];
        let count = (r_hi - r_lo + 1).min(errs.len());
        self.source.account_analysis((count * eval_len) as u64);
        let mut best_idx = 0;
        let mut best_val = f64::INFINITY;
        for (k, slot) in errs.iter_mut().enumerate().take(count) {
            let l = r_lo + k;
            let (diff, energy) = yin_diff_and_energy(&self.mono_analysis, eval_len, l);
            let val = if energy > 1e-12 { diff / energy } else { 1.0 };
            *slot = val;
            if val < best_val {
                best_val = val;
                best_idx = k;
            }
        }
        let best_full = r_lo + best_idx;
        let offset = if best_idx > 0 && best_idx + 1 < count {
            parabolic_offset(errs[best_idx - 1], errs[best_idx], errs[best_idx + 1])
        } else {
            0.0
        };
        let period = (best_full as f64 + offset).clamp(min_lag as f64, max_lag as f64);
        self.mono_last_period = period;
        self.mono_last_voiced = true;
        (period, true)
    }

    // -------------------------------------------------------------------------
    // 4. Polyphonic: Stereo-coherent streaming WSOLA
    // -------------------------------------------------------------------------
    fn render_polyphonic(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        for i in 0..n {
            let t = self.timeline_pos + i as u64;
            while self.poly_next_start <= t as i64 {
                self.synthesize_polyphonic_grain(t as i64);
            }
            let (l, r) = self.pop_ola_frame(t);
            out_l[i] = l;
            out_r[i] = r;
        }
        self.timeline_pos += n as u64;
    }

    fn synthesize_polyphonic_grain(&mut self, min_tl_frame: i64) {
        let win_start = self.poly_next_start;
        let win = self.poly_win;
        let hop = self.poly_hop;
        let pitch_ratio = self.pitch_ratio;
        let pitched = self.pitch_semitones.abs() > 1e-5;

        let center_tl = win_start as f64 + hop as f64;
        let grain_src_span = win as f64 * pitch_ratio;
        let max_src = (self.effective_source_frames as f64 - grain_src_span).max(0.0);
        let raw_expected_src = self.source_frame_at(center_tl) - hop as f64 * pitch_ratio;

        let best_src = if raw_expected_src < 0.0 {
            raw_expected_src
        } else {
            let expected_src = raw_expected_src.clamp(0.0, max_src);
            if self.poly_has_prev && !pitched && max_src >= 1.0 && self.poly_search > 0 {
                self.wsola_best_match(expected_src.round() as u64, max_src.floor() as u64) as f64
            } else {
                expected_src
            }
        };

        let max_tl = min_tl_frame + (OLA_RING_CAP as i64 - 16);
        if !pitched {
            let start_i64 = best_src.round() as i64;
            for i in 0..win {
                let tl = win_start + i as i64;
                if tl < min_tl_frame || tl > max_tl {
                    continue;
                }
                let w = self.poly_hann[i];
                if w <= 0.0 {
                    continue;
                }
                let src_i = start_i64 + i as i64;
                let (l, r) = if src_i >= 0 {
                    self.source.frame_stereo(src_i as u64)
                } else {
                    (0.0, 0.0)
                };
                let idx = (tl as usize) & OLA_RING_MASK;
                self.ring_l[idx] += l * w;
                self.ring_r[idx] += r * w;
                self.ring_w[idx] += w;
            }
        } else {
            for i in 0..win {
                let tl = win_start + i as i64;
                if tl < min_tl_frame || tl > max_tl {
                    continue;
                }
                let w = self.poly_hann[i];
                if w <= 0.0 {
                    continue;
                }
                let (l, r) = self.sample_cubic(best_src + i as f64 * pitch_ratio);
                let idx = (tl as usize) & OLA_RING_MASK;
                self.ring_l[idx] += l * w;
                self.ring_r[idx] += r * w;
                self.ring_w[idx] += w;
            }
        }

        self.poly_nat_src = (best_src + hop as f64 * pitch_ratio).clamp(0.0, max_src);
        self.poly_has_prev = true;
        self.poly_next_start += hop as i64;
    }

    fn wsola_best_match(&mut self, expected: u64, max_src: u64) -> u64 {
        let hop = self.poly_hop;
        let search = self.poly_search as u64;
        let low = expected.saturating_sub(search);
        let high = expected.saturating_add(search).min(max_src);
        if low >= high {
            return expected.min(max_src);
        }

        let nat_start = self.poly_nat_src.round().max(0.0) as u64;
        self.source.read_stereo_range(
            nat_start,
            &mut self.poly_nat_l[..hop],
            &mut self.poly_nat_r[..hop],
        );

        let cand_span = ((high - low) as usize).saturating_add(hop);
        if cand_span > self.poly_cand_l.len() {
            return expected.min(max_src);
        }
        self.source.read_stereo_range(
            low,
            &mut self.poly_cand_l[..cand_span],
            &mut self.poly_cand_r[..cand_span],
        );

        let stride = hop.div_ceil(WSOLA_SCORE_TAPS).max(1);
        let mut nat_power = 0.0_f64;
        for i in (0..hop).step_by(stride) {
            let l = f64::from(self.poly_nat_l[i]);
            let r = f64::from(self.poly_nat_r[i]);
            nat_power += l * l + r * r;
        }
        if nat_power <= 1e-18 {
            return expected.min(max_src);
        }

        let exp_off = (expected.clamp(low, high) - low) as usize;
        let max_off = (high - low) as usize;
        let search_denom = (self.poly_search.max(1)) as f64;

        let score = |off: usize| -> f64 {
            self.source
                .account_analysis((2 * hop.div_ceil(stride)) as u64);
            let mut dot = 0.0_f64;
            let mut cand_power = 0.0_f64;
            for i in (0..hop).step_by(stride) {
                let nl = f64::from(self.poly_nat_l[i]);
                let nr = f64::from(self.poly_nat_r[i]);
                let cl = f64::from(self.poly_cand_l[off + i]);
                let cr = f64::from(self.poly_cand_r[off + i]);
                dot += nl * cl + nr * cr;
                cand_power += cl * cl + cr * cr;
            }
            if cand_power <= 1e-18 {
                return -1.0;
            }
            let proximity = off.abs_diff(exp_off) as f64 / search_denom;
            dot / (nat_power * cand_power).sqrt() - 0.015 * proximity
        };

        let mut best = (exp_off, score(exp_off));
        let coarse = max_off.div_ceil(WSOLA_COARSE_STEPS).max(1);
        let fine = coarse.div_ceil(WSOLA_FINE_STEPS).max(1);
        for (radius, step) in [(self.poly_search, coarse), (coarse, fine), (fine, 1)] {
            let from = best.0.saturating_sub(radius);
            let to = best.0.saturating_add(radius).min(max_off);
            for off in (from..=to).step_by(step) {
                let s = score(off);
                if s > best.1 {
                    best = (off, s);
                }
            }
        }

        low + best.0 as u64
    }

    // -------------------------------------------------------------------------
    // 5. Texture: Multi-grain Hann-windowed granular streaming
    // -------------------------------------------------------------------------
    fn render_texture(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        for i in 0..n {
            let t = self.timeline_pos + i as u64;
            while self.tex_next_start <= t as i64 {
                self.synthesize_texture_grain(t as i64);
            }
            let (l, r) = self.pop_ola_frame(t);
            out_l[i] = l;
            out_r[i] = r;
        }
        self.timeline_pos += n as u64;
    }

    fn synthesize_texture_grain(&mut self, min_tl_frame: i64) {
        let win_start = self.tex_next_start;
        let grain_len = self.tex_grain_len;
        let pitch_ratio = self.pitch_ratio;
        let center_tl = win_start as f64 + 0.5 * grain_len as f64;
        let base_src = self.source_frame_at(center_tl);

        let jitter = deterministic_signed_unit(self.tex_grain_index)
            * f64::from(self.tex_flux)
            * (0.5 * grain_len as f64);
        let max_src =
            (self.effective_source_frames as f64 - grain_len as f64 * pitch_ratio).max(0.0);
        let grain_src_start =
            (base_src + jitter - 0.5 * grain_len as f64 * pitch_ratio).clamp(0.0, max_src);

        let max_tl = min_tl_frame + (OLA_RING_CAP as i64 - 16);
        for i in 0..grain_len {
            let tl = win_start + i as i64;
            if tl < min_tl_frame || tl > max_tl {
                continue;
            }
            let w = self.tex_hann[i];
            if w <= 0.0 {
                continue;
            }
            let (l, r) = self.sample_cubic(grain_src_start + i as f64 * pitch_ratio);
            let idx = (tl as usize) & OLA_RING_MASK;
            self.ring_l[idx] += l * w;
            self.ring_r[idx] += r * w;
            self.ring_w[idx] += w;
        }

        self.tex_next_start += self.tex_grain_hop as i64;
        self.tex_grain_index = self.tex_grain_index.wrapping_add(1);
    }
}

fn build_slice_boundaries(
    markers: &[TransientMarker],
    warp_map: &WarpMap,
    source_frames: u64,
) -> Vec<u64> {
    let mut slices = Vec::with_capacity(markers.len() + warp_map.anchors().len() + 2);
    slices.push(0);
    for m in markers {
        if m.frame <= source_frames {
            slices.push(m.frame);
        }
    }
    for a in warp_map.anchors() {
        if a.source_frame <= source_frames {
            slices.push(a.source_frame);
        }
    }
    slices.push(source_frames);
    slices.sort_unstable();
    slices.dedup();
    slices
}

fn lookup_slice<T: Copy + Ord + Default>(slices: &[T], src_frame: T, source_frames: T) -> (T, T) {
    if slices.len() < 2 {
        return (T::default(), source_frames);
    }
    let right = slices.partition_point(|&s| s <= src_frame);
    if right == 0 {
        (slices[0], slices[1])
    } else if right >= slices.len() {
        (slices[slices.len() - 2], slices[slices.len() - 1])
    } else {
        (slices[right - 1], slices[right])
    }
}

fn build_hann(len: usize) -> Vec<f32> {
    let mut w = Vec::with_capacity(len);
    let denom = len.max(1) as f64;
    for i in 0..len {
        w.push((0.5 * (1.0 - (TAU * i as f64 / denom).cos())) as f32);
    }
    w
}

#[inline]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}

#[inline]
fn yin_diff_and_energy(signal: &[f32], eval_len: usize, lag: usize) -> (f64, f64) {
    let mut diff = 0.0_f64;
    let mut energy = 0.0_f64;
    for j in 0..eval_len {
        let a = f64::from(signal[j]);
        let b = f64::from(signal[j + lag]);
        let d = a - b;
        diff += d * d;
        energy += a * a + b * b;
    }
    (diff, energy)
}

#[inline]
fn parabolic_offset(left: f64, center: f64, right: f64) -> f64 {
    let denom = 2.0 * (left - 2.0 * center + right);
    if denom.abs() <= 1e-18 || !denom.is_finite() {
        0.0
    } else {
        ((left - right) / denom).clamp(-0.5, 0.5)
    }
}

#[inline]
fn deterministic_signed_unit(index: u64) -> f64 {
    let mut x = index.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let unit = ((x >> 11) as f64) * (1.0 / ((1_u64 << 53) as f64));
    2.0 * unit - 1.0
}

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

#[inline]
fn sanitize_bpm(bpm: Option<f64>, fallback: f64) -> f64 {
    match bpm {
        Some(v) if v.is_finite() && v > 0.0 => v.clamp(1.0, 9_999.0),
        _ => fallback.clamp(1.0, 9_999.0),
    }
}

#[inline]
fn sanitize_semitones(semitones: f32) -> f32 {
    if semitones.is_finite() {
        semitones.clamp(-48.0, 48.0)
    } else {
        0.0
    }
}

#[inline]
fn semitones_to_ratio(semitones: f32) -> f64 {
    2.0_f64.powf(f64::from(semitones) / 12.0)
}

#[inline]
fn clamp_finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}
