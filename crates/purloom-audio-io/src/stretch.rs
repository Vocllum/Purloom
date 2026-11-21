use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Weak};

use crate::Pcm;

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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StretchMap {
    pcm_start: u64,
    source_frames: usize,
    anchors: Box<[(usize, u64)]>,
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
            hop,
            search,
        })
    }

    pub fn is_identity(&self) -> bool {
        let (frames, ticks) = self.end();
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
