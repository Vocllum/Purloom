use std::f64::consts::PI;
use std::sync::Arc;

pub use purloom_audio_io::{
    Pcm, WarpAlgorithm, WarpAnchor, WarpBoundary, WarpConfig, WarpError, WarpMap, WarpSource,
    WarpStreamer,
};

/// Engine-side alias for the 5 real-time streaming warp modes (`RePitch`, `Beats`,
/// `Monophonic`, `Polyphonic`, `Texture`).
pub type WarpMode = WarpAlgorithm;

pub const DEFAULT_WARP_CROSSFADE_FRAMES: usize = 128;
pub const MAX_WARP_CROSSFADE_FRAMES: usize = 1024;

const FLUSH_BELOW: f32 = 1e-30;
const MIN_BPM: f64 = 1.0;
const MAX_BPM: f64 = 9_999.0;
const MIN_STRETCH_RATIO: f64 = 0.125;
const MAX_STRETCH_RATIO: f64 = 8.0;

/// Loop region for [`WarpedAudioPlayer`], specified either in timeline frames or musical beats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WarpLoop {
    Frames { start: u64, end: u64 },
    Beats { start_beat: f64, end_beat: f64 },
}

/// Configuration for [`WarpedAudioPlayer`].
#[derive(Clone, Debug, PartialEq)]
pub struct WarpedPlayerConfig {
    pub warp: WarpConfig,
    /// Raised-cosine de-clicking crossfade length in frames (default `128`).
    pub crossfade_frames: usize,
    pub loop_region: Option<WarpLoop>,
    pub gain: f32,
    pub auto_play: bool,
}

impl Default for WarpedPlayerConfig {
    fn default() -> Self {
        Self {
            warp: WarpConfig::default(),
            crossfade_frames: DEFAULT_WARP_CROSSFADE_FRAMES,
            loop_region: None,
            gain: 1.0,
            auto_play: true,
        }
    }
}

/// Real-time audio-clip playback bridge over [`WarpStreamer`] for `purloom-engine`.
///
/// Pre-allocates bounded O(1) scratch and raised-cosine crossfade buffers so playhead seek,
/// loop wrap, live tempo/stretch-ratio changes, pitch shifts, and `render_*` calls operate
/// without heap allocation, while guarding against non-finite samples and denormals.
pub struct WarpedAudioPlayer<S: WarpSource = Arc<Pcm>> {
    streamer: WarpStreamer<S>,
    origin_beat: f64,
    playback_bpm: f64,
    frames_per_beat: f64,
    gain: f32,
    playing: bool,
    has_rendered: bool,
    loop_region: Option<WarpLoop>,
    crossfade_frames: usize,
    xfade_l: Vec<f32>,
    xfade_r: Vec<f32>,
    xfade_tmp_l: Vec<f32>,
    xfade_tmp_r: Vec<f32>,
    xfade_pos: usize,
    xfade_active_len: usize,
    scratch_l: Vec<f32>,
    scratch_r: Vec<f32>,
    last_sample: [f32; 2],
    sanitized: u64,
}

impl<S: WarpSource> WarpedAudioPlayer<S> {
    pub fn new(source: S, warp_map: WarpMap, mode: WarpMode, config: WarpedPlayerConfig) -> Self {
        let sample_rate = warp_map.sample_rate();
        let origin_beat = warp_map.beat_at_frame(0.0, WarpBoundary::Extrapolate);
        let playback_bpm = sanitize_bpm(config.warp.playback_bpm, warp_map.nominal_bpm());
        let frames_per_beat = (60.0 / playback_bpm) * f64::from(sample_rate);
        let max_block = config.warp.max_block_size.clamp(16, 16_384);
        let crossfade_frames = config.crossfade_frames.min(MAX_WARP_CROSSFADE_FRAMES);
        let gain = sanitize_gain(config.gain);

        let streamer = WarpStreamer::new(source, warp_map, mode, config.warp);
        Self {
            streamer,
            origin_beat,
            playback_bpm,
            frames_per_beat,
            gain,
            playing: config.auto_play,
            has_rendered: false,
            loop_region: config.loop_region,
            crossfade_frames,
            xfade_l: vec![0.0; crossfade_frames],
            xfade_r: vec![0.0; crossfade_frames],
            xfade_tmp_l: vec![0.0; crossfade_frames],
            xfade_tmp_r: vec![0.0; crossfade_frames],
            xfade_pos: 0,
            xfade_active_len: 0,
            scratch_l: vec![0.0; max_block],
            scratch_r: vec![0.0; max_block],
            last_sample: [0.0; 2],
            sanitized: 0,
        }
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    /// Halts playback cleanly without advancing playhead; subsequent renders output silence.
    pub fn stop(&mut self) {
        self.playing = false;
        self.has_rendered = false;
        self.xfade_pos = 0;
        self.xfade_active_len = 0;
        self.last_sample = [0.0; 2];
    }

    /// Stops playback, clears crossfade state, and rewinds the streamer cleanly to frame `0`.
    pub fn reset(&mut self) {
        self.stop();
        self.streamer.seek(0);
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn is_crossfading(&self) -> bool {
        self.xfade_pos < self.xfade_active_len
    }

    pub fn mode(&self) -> WarpMode {
        self.streamer.algorithm()
    }

    /// Switches warp mode at the current playhead with crossfade de-clicking when playing.
    pub fn set_mode(&mut self, mode: WarpMode) {
        if self.streamer.algorithm() == mode {
            return;
        }
        let pos = self.streamer.position();
        if self.playing && self.has_rendered {
            self.capture_outgoing_tail(true);
            self.streamer.seek(pos);
        }
        self.streamer.set_algorithm(mode);
    }

    /// Repositions playhead to `timeline_frame` with crossfade de-clicking when playing.
    pub fn seek(&mut self, timeline_frame: u64) {
        if self.playing && self.has_rendered {
            self.capture_outgoing_tail(false);
        } else {
            self.xfade_pos = 0;
            self.xfade_active_len = 0;
        }
        self.streamer.seek(timeline_frame);
    }

    /// Updates playback tempo (BPM) live with short raised-cosine crossfade de-clicking.
    /// `None` reverts to `warp_map.nominal_bpm()`.
    pub fn set_tempo_bpm(&mut self, bpm: Option<f64>) {
        let next_bpm = sanitize_bpm(bpm, self.streamer.warp_map().nominal_bpm());
        if (next_bpm - self.playback_bpm).abs() <= f64::EPSILON {
            return;
        }
        let pos = self.streamer.position();
        if self.playing && self.has_rendered {
            self.capture_outgoing_tail(true);
            self.streamer.seek(pos);
        }
        self.playback_bpm = next_bpm;
        self.frames_per_beat = (60.0 / next_bpm) * f64::from(self.sample_rate());
        self.streamer.set_playback_bpm(Some(next_bpm));
    }

    /// Updates live stretch ratio (`duration_out / duration_in`; `2.0` = half speed, `0.5` = 2x speed)
    /// with raised-cosine crossfade de-clicking.
    pub fn set_stretch_ratio(&mut self, ratio: f64) {
        let clamped = if ratio.is_finite() && ratio > 0.0 {
            ratio.clamp(MIN_STRETCH_RATIO, MAX_STRETCH_RATIO)
        } else {
            1.0
        };
        let target_bpm = self.streamer.warp_map().nominal_bpm() / clamped;
        self.set_tempo_bpm(Some(target_bpm));
    }

    pub fn tempo_bpm(&self) -> f64 {
        self.playback_bpm
    }

    pub fn stretch_ratio(&self) -> f64 {
        self.streamer.warp_map().nominal_bpm() / self.playback_bpm
    }

    /// Updates pitch shift in semitones (clamped to `[-48.0, 48.0]`).
    pub fn set_pitch_semitones(&mut self, semitones: f32) {
        let clean = if semitones.is_finite() {
            semitones.clamp(-48.0, 48.0)
        } else {
            0.0
        };
        if (clean - self.streamer.pitch_semitones()).abs() <= 1e-6 {
            return;
        }
        if self.playing && self.has_rendered && self.streamer.algorithm() == WarpMode::Beats {
            let pos = self.streamer.position();
            self.capture_outgoing_tail(true);
            self.streamer.seek(pos);
        }
        self.streamer.set_pitch_semitones(clean);
    }

    pub fn pitch_semitones(&self) -> f32 {
        self.streamer.pitch_semitones()
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = sanitize_gain(gain);
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn set_loop(&mut self, region: Option<WarpLoop>) {
        self.loop_region = region;
    }

    pub fn set_loop_frames(&mut self, start: u64, end: u64) {
        if start < end {
            self.loop_region = Some(WarpLoop::Frames { start, end });
        } else {
            self.loop_region = None;
        }
    }

    pub fn set_loop_beats(&mut self, start_beat: f64, end_beat: f64) {
        if start_beat.is_finite() && end_beat.is_finite() && start_beat < end_beat {
            self.loop_region = Some(WarpLoop::Beats {
                start_beat,
                end_beat,
            });
        } else {
            self.loop_region = None;
        }
    }

    pub fn clear_loop(&mut self) {
        self.loop_region = None;
    }

    pub fn loop_region(&self) -> Option<WarpLoop> {
        self.loop_region
    }

    pub fn position(&self) -> u64 {
        self.streamer.position()
    }

    pub fn total_timeline_frames(&self) -> u64 {
        self.streamer.total_timeline_frames()
    }

    pub fn sample_rate(&self) -> u32 {
        self.streamer.warp_map().sample_rate()
    }

    pub fn latency_samples(&self) -> usize {
        self.streamer.latency_samples()
    }

    pub fn sanitized_samples(&self) -> u64 {
        self.sanitized
    }

    pub fn streamer(&self) -> &WarpStreamer<S> {
        &self.streamer
    }

    pub fn warp_map(&self) -> &WarpMap {
        self.streamer.warp_map()
    }

    pub fn source(&self) -> &S {
        self.streamer.source()
    }

    /// Total heap bytes held by internal streaming and crossfade scratch buffers.
    pub fn scratch_memory_bytes(&self) -> usize {
        let own_f32 = self.xfade_l.capacity()
            + self.xfade_r.capacity()
            + self.xfade_tmp_l.capacity()
            + self.xfade_tmp_r.capacity()
            + self.scratch_l.capacity()
            + self.scratch_r.capacity();
        self.streamer.scratch_memory_bytes() + own_f32 * std::mem::size_of::<f32>()
    }

    /// Overwrites planar stereo buffers `(out_l, out_r)` with warped audio frames.
    ///
    /// Returns the number of active audio frames rendered (tail past clip end is zero-filled).
    pub fn render_block(&mut self, out_l: &mut [f32], out_r: &mut [f32]) -> usize {
        let _denormal = purloom_dsp::DenormalGuard::enter();
        let req = out_l.len().min(out_r.len());
        if req == 0 {
            return 0;
        }
        if !self.playing {
            out_l[..req].fill(0.0);
            out_r[..req].fill(0.0);
            return 0;
        }

        let mut written = 0usize;
        let max_chunk = self.scratch_l.len().max(1);
        while written < req {
            let active_loop = self.resolved_loop_bounds();
            if let Some((loop_start, loop_end)) = active_loop {
                let mut pos = self.streamer.position();
                if pos >= loop_end {
                    if self.has_rendered {
                        self.capture_outgoing_tail(false);
                    }
                    self.streamer.seek(loop_start);
                    pos = self.streamer.position();
                    if pos >= loop_end {
                        break;
                    }
                }
                let to_boundary = (loop_end - pos) as usize;
                let step = (req - written).min(to_boundary).min(max_chunk);
                let dst_l = &mut out_l[written..written + step];
                let dst_r = &mut out_r[written..written + step];
                let produced = self.streamer.read_block(dst_l, dst_r);
                if produced == 0 {
                    break;
                }
                self.post_process_slice(&mut dst_l[..produced], &mut dst_r[..produced]);
                written += produced;
                if produced < step {
                    // Hit clip end unexpectedly inside loop bounds; wrap on next iteration.
                    if self.has_rendered {
                        self.capture_outgoing_tail(false);
                    }
                    self.streamer.seek(loop_start);
                }
            } else {
                let step = (req - written).min(max_chunk);
                let dst_l = &mut out_l[written..written + step];
                let dst_r = &mut out_r[written..written + step];
                let produced = self.streamer.read_block(dst_l, dst_r);
                if produced > 0 {
                    self.post_process_slice(&mut dst_l[..produced], &mut dst_r[..produced]);
                    written += produced;
                }
                if produced < step {
                    // Drain any remaining crossfade tail against silence at clip end.
                    let tail_rem = (req - written).min(self.xfade_active_len - self.xfade_pos);
                    if tail_rem > 0 {
                        let tail_l = &mut out_l[written..written + tail_rem];
                        let tail_r = &mut out_r[written..written + tail_rem];
                        tail_l.fill(0.0);
                        tail_r.fill(0.0);
                        self.post_process_slice(tail_l, tail_r);
                        written += tail_rem;
                    }
                    break;
                }
            }
        }

        if written < req {
            out_l[written..req].fill(0.0);
            out_r[written..req].fill(0.0);
        }
        written
    }

    /// Renders warped audio additively into planar stereo buffers `(out_l, out_r)`.
    pub fn render_add_planar(&mut self, out_l: &mut [f32], out_r: &mut [f32]) -> usize {
        let _denormal = purloom_dsp::DenormalGuard::enter();
        let req = out_l.len().min(out_r.len());
        if req == 0 || !self.playing {
            return 0;
        }
        let max_chunk = self.scratch_l.len();
        let mut offset = 0usize;
        let mut total_rendered = 0usize;
        while offset < req {
            let chunk = (req - offset).min(max_chunk);
            let mut tmp_l = std::mem::take(&mut self.scratch_l);
            let mut tmp_r = std::mem::take(&mut self.scratch_r);
            // Temporarily keep bounded chunk size via local slice swap without allocating.
            let rendered =
                self.render_block_with_cap(&mut tmp_l[..chunk], &mut tmp_r[..chunk], chunk);
            for i in 0..rendered {
                out_l[offset + i] += tmp_l[i];
                out_r[offset + i] += tmp_r[i];
            }
            self.scratch_l = tmp_l;
            self.scratch_r = tmp_r;
            total_rendered += rendered;
            offset += chunk;
            if rendered < chunk {
                break;
            }
        }
        total_rendered
    }

    /// Overwrites interleaved stereo buffer `[L0, R0, L1, R1, ...]` with warped audio.
    /// Returns rendered stereo frame count.
    pub fn render_interleaved(&mut self, out: &mut [f32]) -> usize {
        let _denormal = purloom_dsp::DenormalGuard::enter();
        let frames = out.len() / 2;
        if frames == 0 {
            return 0;
        }
        if !self.playing {
            out.fill(0.0);
            return 0;
        }
        let max_chunk = self.scratch_l.len();
        let mut offset = 0usize;
        let mut total_rendered = 0usize;
        while offset < frames {
            let chunk = (frames - offset).min(max_chunk);
            let mut tmp_l = std::mem::take(&mut self.scratch_l);
            let mut tmp_r = std::mem::take(&mut self.scratch_r);
            let rendered =
                self.render_block_with_cap(&mut tmp_l[..chunk], &mut tmp_r[..chunk], chunk);
            for i in 0..chunk {
                let dst = (offset + i) * 2;
                out[dst] = tmp_l[i];
                out[dst + 1] = tmp_r[i];
            }
            self.scratch_l = tmp_l;
            self.scratch_r = tmp_r;
            total_rendered += rendered;
            offset += chunk;
            if rendered < chunk {
                out[offset * 2..frames * 2].fill(0.0);
                break;
            }
        }
        total_rendered
    }

    /// Mixes warped audio additively into interleaved stereo buffer `[L0, R0, L1, R1, ...]`.
    /// Ready for direct mixing alongside `Processor::process`.
    pub fn render_add_interleaved(&mut self, out: &mut [f32]) -> usize {
        let _denormal = purloom_dsp::DenormalGuard::enter();
        let frames = out.len() / 2;
        if frames == 0 || !self.playing {
            return 0;
        }
        let max_chunk = self.scratch_l.len();
        let mut offset = 0usize;
        let mut total_rendered = 0usize;
        while offset < frames {
            let chunk = (frames - offset).min(max_chunk);
            let mut tmp_l = std::mem::take(&mut self.scratch_l);
            let mut tmp_r = std::mem::take(&mut self.scratch_r);
            let rendered =
                self.render_block_with_cap(&mut tmp_l[..chunk], &mut tmp_r[..chunk], chunk);
            for i in 0..rendered {
                let dst = (offset + i) * 2;
                out[dst] += tmp_l[i];
                out[dst + 1] += tmp_r[i];
            }
            self.scratch_l = tmp_l;
            self.scratch_r = tmp_r;
            total_rendered += rendered;
            offset += chunk;
            if rendered < chunk {
                break;
            }
        }
        total_rendered
    }

    fn render_block_with_cap(
        &mut self,
        out_l: &mut [f32],
        out_r: &mut [f32],
        max_chunk: usize,
    ) -> usize {
        let req = out_l.len().min(out_r.len());
        let cap = max_chunk.max(1);
        let mut written = 0usize;
        while written < req {
            let active_loop = self.resolved_loop_bounds();
            if let Some((loop_start, loop_end)) = active_loop {
                let mut pos = self.streamer.position();
                if pos >= loop_end {
                    if self.has_rendered {
                        self.capture_outgoing_tail(false);
                    }
                    self.streamer.seek(loop_start);
                    pos = self.streamer.position();
                    if pos >= loop_end {
                        break;
                    }
                }
                let to_boundary = (loop_end - pos) as usize;
                let step = (req - written).min(to_boundary).min(cap);
                let dst_l = &mut out_l[written..written + step];
                let dst_r = &mut out_r[written..written + step];
                let produced = self.streamer.read_block(dst_l, dst_r);
                if produced == 0 {
                    break;
                }
                self.post_process_slice(&mut dst_l[..produced], &mut dst_r[..produced]);
                written += produced;
                if produced < step {
                    if self.has_rendered {
                        self.capture_outgoing_tail(false);
                    }
                    self.streamer.seek(loop_start);
                }
            } else {
                let step = (req - written).min(cap);
                let dst_l = &mut out_l[written..written + step];
                let dst_r = &mut out_r[written..written + step];
                let produced = self.streamer.read_block(dst_l, dst_r);
                if produced > 0 {
                    self.post_process_slice(&mut dst_l[..produced], &mut dst_r[..produced]);
                    written += produced;
                }
                if produced < step {
                    let tail_rem = (req - written).min(self.xfade_active_len - self.xfade_pos);
                    if tail_rem > 0 {
                        let tail_l = &mut out_l[written..written + tail_rem];
                        let tail_r = &mut out_r[written..written + tail_rem];
                        tail_l.fill(0.0);
                        tail_r.fill(0.0);
                        self.post_process_slice(tail_l, tail_r);
                        written += tail_rem;
                    }
                    break;
                }
            }
        }
        if written < req {
            out_l[written..req].fill(0.0);
            out_r[written..req].fill(0.0);
        }
        written
    }

    fn resolved_loop_bounds(&self) -> Option<(u64, u64)> {
        let total = self.streamer.total_timeline_frames();
        if total == 0 {
            return None;
        }
        let (start, end) = match self.loop_region? {
            WarpLoop::Frames { start, end } => (start.min(total), end.min(total)),
            WarpLoop::Beats {
                start_beat,
                end_beat,
            } => {
                let s = ((start_beat - self.origin_beat) * self.frames_per_beat)
                    .round()
                    .max(0.0) as u64;
                let e = ((end_beat - self.origin_beat) * self.frames_per_beat)
                    .round()
                    .max(0.0) as u64;
                (s.min(total), e.min(total))
            }
        };
        (start < end).then_some((start, end))
    }

    fn capture_outgoing_tail(&mut self, _preserve_beat: bool) {
        let fade = self.crossfade_frames;
        if fade == 0 {
            return;
        }
        let n = self
            .streamer
            .read_block(&mut self.xfade_tmp_l[..fade], &mut self.xfade_tmp_r[..fade]);
        for i in 0..n {
            self.xfade_tmp_l[i] = sanitize_sample(self.xfade_tmp_l[i], &mut self.sanitized);
            self.xfade_tmp_r[i] = sanitize_sample(self.xfade_tmp_r[i], &mut self.sanitized);
        }
        if n < fade {
            let (hold_l, hold_r) = if n > 0 {
                (self.xfade_tmp_l[n - 1], self.xfade_tmp_r[n - 1])
            } else {
                (self.last_sample[0], self.last_sample[1])
            };
            self.xfade_tmp_l[n..fade].fill(hold_l);
            self.xfade_tmp_r[n..fade].fill(hold_r);
        }

        if self.xfade_pos < self.xfade_active_len {
            let active = self.xfade_active_len;
            let pos = self.xfade_pos;
            for k in 0..fade {
                let idx = pos + k;
                if idx < active {
                    let prev_alpha = raised_cosine(idx + 1, active + 1);
                    let old_w = 1.0 - prev_alpha;
                    self.xfade_tmp_l[k] =
                        self.xfade_l[idx] * old_w + self.xfade_tmp_l[k] * prev_alpha;
                    self.xfade_tmp_r[k] =
                        self.xfade_r[idx] * old_w + self.xfade_tmp_r[k] * prev_alpha;
                }
            }
        }

        self.xfade_l[..fade].copy_from_slice(&self.xfade_tmp_l[..fade]);
        self.xfade_r[..fade].copy_from_slice(&self.xfade_tmp_r[..fade]);
        self.xfade_pos = 0;
        self.xfade_active_len = fade;
    }

    fn post_process_slice(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        if n == 0 {
            return;
        }
        let gain = self.gain;
        for i in 0..n {
            let mut l = sanitize_sample(left[i], &mut self.sanitized);
            let mut r = sanitize_sample(right[i], &mut self.sanitized);
            if self.xfade_pos < self.xfade_active_len {
                let idx = self.xfade_pos;
                self.xfade_pos += 1;
                let alpha = raised_cosine(self.xfade_pos, self.xfade_active_len + 1);
                let old_w = 1.0 - alpha;
                l = self.xfade_l[idx] * old_w + l * alpha;
                r = self.xfade_r[idx] * old_w + r * alpha;
                if self.xfade_pos == self.xfade_active_len {
                    self.xfade_pos = 0;
                    self.xfade_active_len = 0;
                }
            }
            self.last_sample = [l, r];
            left[i] = flush_denormal(sanitize_sample(l * gain, &mut self.sanitized));
            right[i] = flush_denormal(sanitize_sample(r * gain, &mut self.sanitized));
        }
        self.has_rendered = true;
    }
}

#[inline]
fn raised_cosine(step: usize, total_steps: usize) -> f32 {
    let t = (step as f64 / total_steps.max(1) as f64).clamp(0.0, 1.0);
    (0.5 * (1.0 - (PI * t).cos())) as f32
}

#[inline]
fn sanitize_sample(sample: f32, counter: &mut u64) -> f32 {
    if sample.is_finite() {
        flush_denormal(sample)
    } else {
        *counter = counter.saturating_add(1);
        0.0
    }
}

#[inline]
fn flush_denormal(sample: f32) -> f32 {
    if sample.abs() < FLUSH_BELOW {
        0.0
    } else {
        sample
    }
}

#[inline]
fn sanitize_bpm(bpm: Option<f64>, fallback: f64) -> f64 {
    match bpm {
        Some(v) if v.is_finite() && v > 0.0 => v.clamp(MIN_BPM, MAX_BPM),
        _ => fallback.clamp(MIN_BPM, MAX_BPM),
    }
}

#[inline]
fn sanitize_gain(gain: f32) -> f32 {
    if gain.is_finite() && gain >= 0.0 {
        gain
    } else {
        1.0
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ClipWarpSource {
    pub(crate) pcm: Arc<Pcm>,
    pub(crate) start: u64,
    pub(crate) frames: u64,
    pub(crate) reverse: bool,
}

impl WarpSource for ClipWarpSource {
    fn channels(&self) -> u8 {
        self.pcm.channels
    }

    fn total_frames(&self) -> u64 {
        self.frames
    }

    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        if frame >= self.frames {
            return (0.0, 0.0);
        }
        let src = if self.reverse {
            self.start + (self.frames - 1 - frame)
        } else {
            self.start + frame
        };
        self.pcm.frame_stereo(src)
    }

    fn read_stereo_range(&self, start_frame: u64, out_l: &mut [f32], out_r: &mut [f32]) {
        let len = out_l.len().min(out_r.len());
        if start_frame >= self.frames {
            out_l[..len].fill(0.0);
            out_r[..len].fill(0.0);
            return;
        }
        let avail = self.frames - start_frame;
        let copy = len.min(avail as usize);
        if !self.reverse {
            self.pcm.read_stereo_range(
                self.start + start_frame,
                &mut out_l[..copy],
                &mut out_r[..copy],
            );
        } else {
            for i in 0..copy {
                let (l, r) = self.frame_stereo(start_frame + i as u64);
                out_l[i] = l;
                out_r[i] = r;
            }
        }
        if copy < len {
            out_l[copy..len].fill(0.0);
            out_r[copy..len].fill(0.0);
        }
    }
}
