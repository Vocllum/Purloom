use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Weak};

use purloom_core::{Tick, PPQ};

use crate::{Pcm, TransientMarker};

const SCORE_TAPS: usize = 64;
const COARSE_STEPS: usize = 32;
const FINE_STEPS: usize = 16;
const CACHE_BYTES: u64 = 128 << 20;
const CACHE_ENTRIES: usize = 1_024;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StretchFailure {
    SourceTooLong,
    TargetTooLong,
    TooShort,
    Ratio,
    TempoChanges,
    PcmBudget { needed: u64, limit: u64 },
    WorkBudget { needed: u64, limit: u64 },
    CacheBusy,
    InvalidPcm,
    Allocation,
}

impl fmt::Display for StretchFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceTooLong => f.write_str("the stretch source slice exceeds 60 seconds"),
            Self::TargetTooLong => f.write_str("the stretch target exceeds 60 seconds"),
            Self::TooShort => f.write_str("the stretch needs at least 20 ms of source and target audio"),
            Self::Ratio => f.write_str("the stretch ratio must stay between 0.5× and 2× through every tempo segment"),
            Self::TempoChanges => f.write_str("the stretch crosses more than 64 tempo changes"),
            Self::PcmBudget { needed, limit } => write!(f, "stretches need {needed} bytes of prepared audio, above the {limit}-byte compile limit"),
            Self::WorkBudget { needed, limit } => write!(f, "stretches need up to {needed} sample comparisons, above the {limit} compile limit"),
            Self::CacheBusy => f.write_str("playing or queued plans are holding the stretch cache; retry after they are retired"),
            Self::InvalidPcm => f.write_str("the decoded stretch source does not contain the requested slice"),
            Self::Allocation => f.write_str("the prepared stretch audio could not be allocated"),
        }
    }
}

impl std::error::Error for StretchFailure {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpAnchor {
    pub source_frame: u64,
    pub beat: f64,
}

impl WarpAnchor {
    pub fn new(source_frame: u64, beat: f64) -> Result<Self, WarpError> {
        if !beat.is_finite() {
            return Err(WarpError::NonFiniteBeat);
        }
        Ok(Self { source_frame, beat })
    }

    pub fn from_ticks(source_frame: u64, ticks: i64) -> Self {
        Self {
            source_frame,
            beat: ticks as f64 / PPQ as f64,
        }
    }

    pub fn ticks(&self) -> i64 {
        (self.beat * PPQ as f64).round() as i64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarpBoundary {
    Clamp,
    Extrapolate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WarpError {
    InvalidSampleRate(u32),
    InvalidTempo,
    NonFiniteBeat,
    OutOfBounds {
        source_frame: u64,
        source_frames: u64,
    },
    DuplicateSourceFrame(u64),
    DuplicateBeat,
    NonMonotonic,
    ZeroSpan,
    InvalidIndex(usize),
    StretchIncompatible(StretchFailure),
}

impl fmt::Display for WarpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => {
                write!(
                    f,
                    "invalid warp sample rate {rate} Hz (expected 8000..=384000)"
                )
            }
            Self::InvalidTempo => {
                f.write_str("warp nominal/playback tempo must be finite and positive")
            }
            Self::NonFiniteBeat => f.write_str("warp anchor beat must be finite"),
            Self::OutOfBounds {
                source_frame,
                source_frames,
            } => write!(
                f,
                "warp anchor frame {source_frame} exceeds source length {source_frames}"
            ),
            Self::DuplicateSourceFrame(frame) => {
                write!(f, "duplicate warp anchor at source frame {frame}")
            }
            Self::DuplicateBeat => f.write_str("duplicate warp anchor beat position"),
            Self::NonMonotonic => {
                f.write_str("warp anchors must have strictly increasing source frames and beats")
            }
            Self::ZeroSpan => f.write_str("warp segment cannot have zero span"),
            Self::InvalidIndex(index) => write!(f, "warp anchor index {index} out of bounds"),
            Self::StretchIncompatible(failure) => write!(f, "stretch conversion failed: {failure}"),
        }
    }
}

impl std::error::Error for WarpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::StretchIncompatible(failure) => Some(failure),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WarpMap {
    sample_rate: u32,
    source_frames: u64,
    nominal_bpm: f64,
    anchors: Vec<WarpAnchor>,
}

impl WarpMap {
    pub fn new(sample_rate: u32, source_frames: u64, nominal_bpm: f64) -> Result<Self, WarpError> {
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(WarpError::InvalidSampleRate(sample_rate));
        }
        if !nominal_bpm.is_finite() || nominal_bpm <= 0.0 {
            return Err(WarpError::InvalidTempo);
        }
        Ok(Self {
            sample_rate,
            source_frames,
            nominal_bpm,
            anchors: Vec::new(),
        })
    }

    pub fn from_anchors(
        sample_rate: u32,
        source_frames: u64,
        nominal_bpm: f64,
        anchors: Vec<WarpAnchor>,
    ) -> Result<Self, WarpError> {
        let mut map = Self::new(sample_rate, source_frames, nominal_bpm)?;
        for anchor in &anchors {
            if !anchor.beat.is_finite() {
                return Err(WarpError::NonFiniteBeat);
            }
            if anchor.source_frame > source_frames {
                return Err(WarpError::OutOfBounds {
                    source_frame: anchor.source_frame,
                    source_frames,
                });
            }
        }
        for pair in anchors.windows(2) {
            check_strict_pair(pair[0], pair[1])?;
        }
        map.anchors = anchors;
        Ok(map)
    }

    pub fn from_transients(
        sample_rate: u32,
        source_frames: u64,
        nominal_bpm: f64,
        markers: &[TransientMarker],
    ) -> Result<Self, WarpError> {
        let mut map = Self::new(sample_rate, source_frames, nominal_bpm)?;
        let mut frames: Vec<u64> = markers
            .iter()
            .filter_map(|m| (m.frame <= source_frames).then_some(m.frame))
            .collect();
        frames.sort_unstable();
        frames.dedup();

        let slope = map.nominal_beats_per_frame();
        for frame in frames {
            let beat = frame as f64 * slope;
            if let Some(prev) = map.anchors.last() {
                if beat <= prev.beat {
                    continue;
                }
            }
            map.anchors.push(WarpAnchor {
                source_frame: frame,
                beat,
            });
        }
        Ok(map)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn source_frames(&self) -> u64 {
        self.source_frames
    }

    pub fn nominal_bpm(&self) -> f64 {
        self.nominal_bpm
    }

    pub fn anchors(&self) -> &[WarpAnchor] {
        &self.anchors
    }

    pub fn len(&self) -> usize {
        self.anchors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }

    pub fn insert_anchor(&mut self, anchor: WarpAnchor) -> Result<usize, WarpError> {
        if !anchor.beat.is_finite() {
            return Err(WarpError::NonFiniteBeat);
        }
        if anchor.source_frame > self.source_frames {
            return Err(WarpError::OutOfBounds {
                source_frame: anchor.source_frame,
                source_frames: self.source_frames,
            });
        }
        match self
            .anchors
            .binary_search_by_key(&anchor.source_frame, |a| a.source_frame)
        {
            Ok(idx) => {
                if self.anchors[idx].beat == anchor.beat {
                    Err(WarpError::ZeroSpan)
                } else {
                    Err(WarpError::DuplicateSourceFrame(anchor.source_frame))
                }
            }
            Err(idx) => {
                if let Some(&prev) = idx.checked_sub(1).and_then(|i| self.anchors.get(i)) {
                    check_strict_pair(prev, anchor)?;
                }
                if let Some(&next) = self.anchors.get(idx) {
                    check_strict_pair(anchor, next)?;
                }
                self.anchors.insert(idx, anchor);
                Ok(idx)
            }
        }
    }

    pub fn remove_anchor(&mut self, index: usize) -> Result<WarpAnchor, WarpError> {
        if index >= self.anchors.len() {
            return Err(WarpError::InvalidIndex(index));
        }
        Ok(self.anchors.remove(index))
    }

    pub fn move_anchor(
        &mut self,
        index: usize,
        new_source_frame: u64,
        new_beat: f64,
    ) -> Result<(), WarpError> {
        if index >= self.anchors.len() {
            return Err(WarpError::InvalidIndex(index));
        }
        if !new_beat.is_finite() {
            return Err(WarpError::NonFiniteBeat);
        }
        if new_source_frame > self.source_frames {
            return Err(WarpError::OutOfBounds {
                source_frame: new_source_frame,
                source_frames: self.source_frames,
            });
        }
        let candidate = WarpAnchor {
            source_frame: new_source_frame,
            beat: new_beat,
        };
        if let Some(&prev) = index.checked_sub(1).and_then(|i| self.anchors.get(i)) {
            check_strict_pair(prev, candidate)?;
        }
        if let Some(&next) = self.anchors.get(index + 1) {
            check_strict_pair(candidate, next)?;
        }
        self.anchors[index] = candidate;
        Ok(())
    }

    pub fn beat_at_frame(&self, source_frame: f64, boundary: WarpBoundary) -> f64 {
        let f = sanitize_query_coord(source_frame, self.source_frames as f64);
        let slope = self.nominal_beats_per_frame();
        match self.anchors.as_slice() {
            [] => {
                let clamped = match boundary {
                    WarpBoundary::Clamp => f.clamp(0.0, self.source_frames as f64),
                    WarpBoundary::Extrapolate => f,
                };
                clamped * slope
            }
            [only] => match boundary {
                WarpBoundary::Clamp => only.beat,
                WarpBoundary::Extrapolate => only.beat + (f - only.source_frame as f64) * slope,
            },
            anchors => {
                let first = anchors[0];
                let last = anchors[anchors.len() - 1];
                if f <= first.source_frame as f64 {
                    return match boundary {
                        WarpBoundary::Clamp => first.beat,
                        WarpBoundary::Extrapolate => {
                            let next = anchors[1];
                            let seg_slope = (next.beat - first.beat)
                                / (next.source_frame - first.source_frame) as f64;
                            first.beat + (f - first.source_frame as f64) * seg_slope
                        }
                    };
                }
                if f >= last.source_frame as f64 {
                    return match boundary {
                        WarpBoundary::Clamp => last.beat,
                        WarpBoundary::Extrapolate => {
                            let prev = anchors[anchors.len() - 2];
                            let seg_slope = (last.beat - prev.beat)
                                / (last.source_frame - prev.source_frame) as f64;
                            last.beat + (f - last.source_frame as f64) * seg_slope
                        }
                    };
                }
                let right = anchors.partition_point(|a| (a.source_frame as f64) <= f);
                let left = anchors[right - 1];
                let end = anchors[right];
                let t =
                    (f - left.source_frame as f64) / (end.source_frame - left.source_frame) as f64;
                left.beat + t * (end.beat - left.beat)
            }
        }
    }

    pub fn frame_at_beat(&self, beat: f64, boundary: WarpBoundary) -> f64 {
        let slope = self.nominal_beats_per_frame();
        let max_beat = self.source_frames as f64 * slope;
        let b = if beat.is_nan() || beat == f64::NEG_INFINITY {
            match self.anchors.first() {
                Some(first) => first.beat,
                None => 0.0,
            }
        } else if beat == f64::INFINITY {
            match self.anchors.last() {
                Some(last) => last.beat,
                None => max_beat,
            }
        } else {
            beat
        };

        match self.anchors.as_slice() {
            [] => {
                let raw = b / slope;
                match boundary {
                    WarpBoundary::Clamp => raw.clamp(0.0, self.source_frames as f64),
                    WarpBoundary::Extrapolate => raw,
                }
            }
            [only] => match boundary {
                WarpBoundary::Clamp => only.source_frame as f64,
                WarpBoundary::Extrapolate => only.source_frame as f64 + (b - only.beat) / slope,
            },
            anchors => {
                let first = anchors[0];
                let last = anchors[anchors.len() - 1];
                if b <= first.beat {
                    return match boundary {
                        WarpBoundary::Clamp => first.source_frame as f64,
                        WarpBoundary::Extrapolate => {
                            let next = anchors[1];
                            let inv_slope = (next.source_frame - first.source_frame) as f64
                                / (next.beat - first.beat);
                            first.source_frame as f64 + (b - first.beat) * inv_slope
                        }
                    };
                }
                if b >= last.beat {
                    return match boundary {
                        WarpBoundary::Clamp => last.source_frame as f64,
                        WarpBoundary::Extrapolate => {
                            let prev = anchors[anchors.len() - 2];
                            let inv_slope = (last.source_frame - prev.source_frame) as f64
                                / (last.beat - prev.beat);
                            last.source_frame as f64 + (b - last.beat) * inv_slope
                        }
                    };
                }
                let right = anchors.partition_point(|a| a.beat <= b);
                let left = anchors[right - 1];
                let end = anchors[right];
                let t = (b - left.beat) / (end.beat - left.beat);
                left.source_frame as f64 + t * (end.source_frame - left.source_frame) as f64
            }
        }
    }

    pub fn tick_at_frame(&self, source_frame: f64, boundary: WarpBoundary) -> Tick {
        Tick((self.beat_at_frame(source_frame, boundary) * PPQ as f64).round() as i64)
    }

    pub fn frame_at_tick(&self, tick: Tick, boundary: WarpBoundary) -> f64 {
        self.frame_at_beat(tick.0 as f64 / PPQ as f64, boundary)
    }

    pub fn local_stretch_ratio_at_frame(&self, source_frame: f64) -> f64 {
        if !source_frame.is_finite() || self.anchors.len() < 2 {
            return 1.0;
        }
        let first = self.anchors[0];
        let last = self.anchors[self.anchors.len() - 1];
        let (a, b) = if source_frame <= first.source_frame as f64 {
            (self.anchors[0], self.anchors[1])
        } else if source_frame >= last.source_frame as f64 {
            (
                self.anchors[self.anchors.len() - 2],
                self.anchors[self.anchors.len() - 1],
            )
        } else {
            let right = self
                .anchors
                .partition_point(|anchor| (anchor.source_frame as f64) <= source_frame);
            (self.anchors[right - 1], self.anchors[right])
        };
        let df = (b.source_frame - a.source_frame) as f64;
        let db = b.beat - a.beat;
        let output_frames = db * (60.0 / self.nominal_bpm) * f64::from(self.sample_rate);
        output_frames / df
    }

    pub fn to_stretch_map(
        &self,
        pcm_start: u64,
        playback_bpm: f64,
    ) -> Result<StretchMap, WarpError> {
        StretchMap::from_warp_map(self.sample_rate, pcm_start, self, playback_bpm)
    }

    fn nominal_beats_per_frame(&self) -> f64 {
        self.nominal_bpm / (60.0 * f64::from(self.sample_rate))
    }
}

fn check_strict_pair(left: WarpAnchor, right: WarpAnchor) -> Result<(), WarpError> {
    if left.source_frame == right.source_frame && left.beat == right.beat {
        return Err(WarpError::ZeroSpan);
    }
    if left.source_frame == right.source_frame {
        return Err(WarpError::DuplicateSourceFrame(right.source_frame));
    }
    if left.beat == right.beat {
        return Err(WarpError::DuplicateBeat);
    }
    if left.source_frame > right.source_frame || left.beat > right.beat {
        return Err(WarpError::NonMonotonic);
    }
    Ok(())
}

fn sanitize_query_coord(value: f64, max_value: f64) -> f64 {
    if value.is_nan() || value == f64::NEG_INFINITY {
        0.0
    } else if value == f64::INFINITY {
        max_value
    } else {
        value
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StretchMap {
    pcm_start: u64,
    source_frames: usize,
    anchors: Box<[(usize, u64)]>,
    warp_points: Option<Box<[(usize, usize)]>>,
    hop: usize,
    search: usize,
}

impl StretchMap {
    /// Anchors hold relative output frames and relative musical ticks, including both endpoints.
    pub fn new(
        rate: u32,
        pcm_start: u64,
        source_frames: u64,
        anchors: Box<[(usize, u64)]>,
    ) -> Option<Self> {
        let (frames, ticks) = *anchors.last()?;
        let source_frames = usize::try_from(source_frames).ok()?;
        if anchors.first() != Some(&(0, 0))
            || !(8_000..=384_000).contains(&rate)
            || ticks == 0
            || frames.min(source_frames) == 0
            || anchors
                .windows(2)
                .any(|pair| pair[0].0 >= pair[1].0 || pair[0].1 >= pair[1].1)
        {
            return None;
        }
        let hop = (rate as usize * 14 / 1_000)
            .min(source_frames.min(frames) / 4)
            .max(1);
        let search = (rate as usize * 8 / 1_000).min(hop);
        Some(Self {
            pcm_start,
            source_frames,
            anchors,
            warp_points: None,
            hop,
            search,
        })
    }

    pub fn from_warp_map(
        rate: u32,
        pcm_start: u64,
        warp: &WarpMap,
        playback_bpm: f64,
    ) -> Result<Self, WarpError> {
        if !(8_000..=384_000).contains(&rate) || rate != warp.sample_rate() {
            return Err(WarpError::InvalidSampleRate(rate));
        }
        if !playback_bpm.is_finite() || playback_bpm <= 0.0 {
            return Err(WarpError::InvalidTempo);
        }
        let source_frames = usize::try_from(warp.source_frames())
            .map_err(|_| WarpError::StretchIncompatible(StretchFailure::SourceTooLong))?;
        if source_frames == 0 {
            return Err(WarpError::StretchIncompatible(StretchFailure::TooShort));
        }

        let mut knots: Vec<(usize, f64)> = Vec::with_capacity(warp.anchors.len() + 2);
        if warp.anchors.first().map(|a| a.source_frame) != Some(0) {
            knots.push((0, warp.beat_at_frame(0.0, WarpBoundary::Extrapolate)));
        }
        for anchor in &warp.anchors {
            knots.push((anchor.source_frame as usize, anchor.beat));
        }
        if warp.anchors.last().map(|a| a.source_frame) != Some(warp.source_frames()) {
            knots.push((
                source_frames,
                warp.beat_at_frame(warp.source_frames() as f64, WarpBoundary::Extrapolate),
            ));
        }

        let origin_beat = knots[0].1;
        let frames_per_beat = (60.0 / playback_bpm) * f64::from(rate);
        let mut anchors = Vec::with_capacity(knots.len());
        let mut warp_points = Vec::with_capacity(knots.len());

        for (src_frame, beat) in knots {
            let rel_beat = beat - origin_beat;
            if !rel_beat.is_finite() || rel_beat < 0.0 {
                return Err(WarpError::NonMonotonic);
            }
            let out_f64 = (rel_beat * frames_per_beat).round();
            let tick_f64 = (rel_beat * PPQ as f64).round();
            if !out_f64.is_finite() || !tick_f64.is_finite() || out_f64 < 0.0 || tick_f64 < 0.0 {
                return Err(WarpError::NonFiniteBeat);
            }
            if out_f64 > usize::MAX as f64 || tick_f64 > u64::MAX as f64 {
                return Err(WarpError::StretchIncompatible(
                    StretchFailure::TargetTooLong,
                ));
            }
            let out_frame = out_f64 as usize;
            let tick = tick_f64 as u64;
            if let Some(&(prev_out, prev_tick)) = anchors.last() {
                if out_frame <= prev_out || tick <= prev_tick {
                    return Err(WarpError::ZeroSpan);
                }
            }
            anchors.push((out_frame, tick));
            warp_points.push((out_frame, src_frame));
        }

        let (frames, ticks) = *anchors
            .last()
            .ok_or(WarpError::StretchIncompatible(StretchFailure::TooShort))?;
        if anchors.first() != Some(&(0, 0)) || frames == 0 || ticks == 0 {
            return Err(WarpError::StretchIncompatible(StretchFailure::TooShort));
        }

        let hop = (rate as usize * 14 / 1_000)
            .min(source_frames.min(frames) / 4)
            .max(1);
        let search = (rate as usize * 8 / 1_000).min(hop);
        Ok(Self {
            pcm_start,
            source_frames,
            anchors: anchors.into_boxed_slice(),
            warp_points: Some(warp_points.into_boxed_slice()),
            hop,
            search,
        })
    }

    pub fn to_warp_map(&self, rate: u32, bpm: f64) -> Result<WarpMap, WarpError> {
        if !(8_000..=384_000).contains(&rate) {
            return Err(WarpError::InvalidSampleRate(rate));
        }
        if !bpm.is_finite() || bpm <= 0.0 {
            return Err(WarpError::InvalidTempo);
        }
        let end_tick = self.end().1 as f64;
        let anchors = if let Some(points) = &self.warp_points {
            points
                .iter()
                .zip(self.anchors.iter())
                .map(|(&(_, src_frame), &(_, tick))| {
                    WarpAnchor::from_ticks(src_frame as u64, tick as i64)
                })
                .collect()
        } else {
            self.anchors
                .iter()
                .map(|&(_, tick)| {
                    let src_frame =
                        ((tick as f64 / end_tick) * self.source_frames as f64).round() as u64;
                    WarpAnchor::from_ticks(src_frame, tick as i64)
                })
                .collect()
        };
        WarpMap::from_anchors(rate, self.source_frames as u64, bpm, anchors)
    }

    pub fn is_identity(&self) -> bool {
        let (frames, ticks) = self.end();
        if let Some(points) = &self.warp_points {
            return frames == self.source_frames
                && points
                    .iter()
                    .all(|&(out_frame, src_frame)| out_frame == src_frame);
        }
        frames == self.source_frames
            && self.anchors.iter().all(|&(frame, tick)| {
                frame as u128 * u128::from(ticks) == frames as u128 * u128::from(tick)
            })
    }

    pub fn frames(&self) -> u64 {
        self.end().0 as u64
    }

    pub fn cost(&self, channels: u8) -> (u64, u64) {
        let bytes = self.frames().saturating_mul(u64::from(channels) * 4);
        let candidates = (COARSE_STEPS + 1) + (2 * FINE_STEPS + 1) + (2 * FINE_STEPS + 1) + 1;
        let work = (self.steps() as u64)
            .saturating_mul((candidates * SCORE_TAPS) as u64 * u64::from(channels));
        (bytes, work)
    }

    fn end(&self) -> (usize, u64) {
        self.anchors[self.anchors.len() - 1]
    }

    fn window(&self) -> usize {
        (self.hop * 2).min(self.source_frames).min(self.end().0)
    }

    fn steps(&self) -> usize {
        (self.end().0 - self.window()).div_ceil(self.hop)
    }

    fn source_at(&self, output: usize) -> usize {
        if let Some(points) = &self.warp_points {
            let last = points[points.len() - 1];
            if output >= last.0 {
                return last.1;
            }
            let next = points.partition_point(|&(out_f, _)| out_f <= output);
            let (from_out, from_src) = points[next - 1];
            let (to_out, to_src) = points[next];
            let fraction = (output - from_out) as f64 / (to_out - from_out) as f64;
            return (from_src as f64 + fraction * (to_src as f64 - from_src as f64)).round()
                as usize;
        }
        let next = self.anchors.partition_point(|&(frame, _)| frame <= output);
        let (from, left) = self.anchors[next - 1];
        let (to, right) = self.anchors[next];
        let fraction = (output - from) as f64 / (to - from) as f64;
        let ticks = left as f64 + fraction * (right - left) as f64;
        (ticks * self.source_frames as f64 / self.end().1 as f64).round() as usize
    }

    fn source<'a>(&self, pcm: &'a Pcm) -> Result<&'a [f32], StretchFailure> {
        let channels = usize::from(pcm.channels);
        let first = usize::try_from(self.pcm_start).map_err(|_| StretchFailure::InvalidPcm)?;
        let end = first
            .checked_add(self.source_frames)
            .ok_or(StretchFailure::InvalidPcm)?;
        if end as u64 > pcm.available_frames() {
            return Err(StretchFailure::InvalidPcm);
        }
        Ok(&pcm.samples[first * channels..end * channels])
    }

    fn render(&self, pcm: &Pcm) -> Result<Pcm, StretchFailure> {
        let samples = self.source(pcm)?;
        let channels = usize::from(pcm.channels);
        let frames = self.end().0;
        let len = frames
            .checked_mul(channels)
            .ok_or(StretchFailure::Allocation)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(len)
            .map_err(|_| StretchFailure::Allocation)?;
        output.resize(len, 0.0);
        let window = self.window();
        output[..window * channels].copy_from_slice(&samples[..window * channels]);
        let steps = self.steps();
        let mut previous = 0;
        for step in 1..=steps {
            let at = ((frames - window) as u64 * step as u64 / steps as u64) as usize;
            let overlap = previous + window - at;
            let last_source = self.source_frames - window;
            let source_at = if step == steps {
                last_source
            } else {
                let expected = self
                    .source_at(at + window / 2)
                    .saturating_sub(window / 2)
                    .min(last_source);
                let prefix = &output[at * channels..(at + overlap) * channels];
                best_match(
                    samples,
                    channels,
                    prefix,
                    expected,
                    self.search,
                    last_source,
                )
            };
            let grain = &samples[source_at * channels..(source_at + window) * channels];
            let target = &mut output[at * channels..(at + window) * channels];
            blend(target, grain, overlap, channels);
            previous = at;
        }
        Pcm::new(pcm.channels, output.into_boxed_slice()).ok_or(StretchFailure::InvalidPcm)
    }
}

fn blend(target: &mut [f32], grain: &[f32], overlap: usize, channels: usize) {
    let end = overlap * channels;
    for (i, (old, next)) in target[..end]
        .chunks_exact_mut(channels)
        .zip(grain[..end].chunks_exact(channels))
        .enumerate()
    {
        let weight = i as f64 / overlap as f64;
        for (old, &next) in old.iter_mut().zip(next) {
            *old = ((1.0 - weight) * f64::from(*old) + weight * f64::from(next)) as f32;
        }
    }
    target[end..].copy_from_slice(&grain[end..]);
}

// WSOLA, Verhelst and Roelands (ICASSP 1993), with one shared correlation offset for both channels.
fn best_match(
    input: &[f32],
    channels: usize,
    prefix: &[f32],
    expected: usize,
    search: usize,
    last: usize,
) -> usize {
    let low = expected.saturating_sub(search);
    let high = (expected + search).min(last);
    let stride = (prefix.len() / channels).div_ceil(SCORE_TAPS).max(1);
    let power = |value: f32| f64::from(value).powi(2);
    let prefix_power: f64 = taps(prefix, channels, stride).map(power).sum();
    if prefix_power <= 1e-20 {
        return expected;
    }
    let score = |at: usize| {
        let from = at * channels;
        let (dot, energy) = taps(prefix, channels, stride)
            .zip(taps(&input[from..from + prefix.len()], channels, stride))
            .fold((0.0, 0.0), |(dot, energy), (a, b)| {
                (dot + f64::from(a) * f64::from(b), energy + power(b))
            });
        if energy <= 1e-20 {
            return -1.0;
        }
        let proximity = at.abs_diff(expected) as f64 / search.max(1) as f64;
        dot / (prefix_power * energy).sqrt() - 0.015 * proximity
    };
    let mut best = (expected, score(expected));
    let coarse = (high - low).div_ceil(COARSE_STEPS).max(1);
    let fine = coarse.div_ceil(FINE_STEPS).max(1);
    for (radius, stride) in [(search, coarse), (coarse, fine), (fine, 1)] {
        let from = best.0.saturating_sub(radius).max(low);
        let to = (best.0 + radius).min(high);
        for at in (from..=to).step_by(stride) {
            let found = score(at);
            if found > best.1 {
                best = (at, found);
            }
        }
    }
    best.0
}

fn taps(samples: &[f32], channels: usize, stride: usize) -> impl Iterator<Item = f32> + '_ {
    samples
        .chunks_exact(channels)
        .step_by(stride)
        .flatten()
        .copied()
}

#[derive(Default)]
pub(crate) struct StretchCache {
    entries: VecDeque<Entry>,
    bytes: u64,
}

struct Entry {
    source: Weak<Pcm>,
    map: StretchMap,
    output: Arc<Pcm>,
}

impl StretchCache {
    pub(crate) fn get_or_build(
        &mut self,
        source: &Arc<Pcm>,
        map: &StretchMap,
    ) -> Result<Arc<Pcm>, StretchFailure> {
        if let Some(index) = self.entries.iter().position(|entry| {
            std::ptr::eq(entry.source.as_ptr(), Arc::as_ptr(source)) && entry.map == *map
        }) {
            let entry = self.entries.remove(index).expect("the cache entry exists");
            let audio = Arc::clone(&entry.output);
            self.entries.push_back(entry);
            return Ok(audio);
        }
        let (bytes, _) = map.cost(source.channels);
        while self.bytes.saturating_add(bytes) > CACHE_BYTES || self.entries.len() >= CACHE_ENTRIES
        {
            let unused = self
                .entries
                .iter()
                .position(|entry| Arc::strong_count(&entry.output) == 1);
            let Some(entry) = unused.and_then(|index| self.entries.remove(index)) else {
                return Err(StretchFailure::CacheBusy);
            };
            self.bytes -= entry.output.samples.len() as u64 * 4;
        }
        let output = Arc::new(map.render(source)?);
        self.bytes += bytes;
        self.entries.push_back(Entry {
            source: Arc::downgrade(source),
            map: map.clone(),
            output: Arc::clone(&output),
        });
        Ok(output)
    }
}
