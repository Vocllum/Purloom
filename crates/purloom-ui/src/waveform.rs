use std::collections::HashMap;

use crate::timeline::Viewport;

const MAX_COLUMNS: f64 = 65_536.0;
const TICK_NOISE: f64 = 1.0e-6;

pub trait PeakSource {
    fn channels(&self) -> usize;
    fn frames(&self) -> i64;
    fn levels(&self) -> usize;
    fn bucket_frames(&self, level: usize) -> i64;
    fn buckets(&self, level: usize) -> usize;
    /// `(min, max)` of one channel in one bucket.
    fn peak(&self, level: usize, bucket: usize, channel: usize) -> (f32, f32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveState {
    Loading,
    Missing,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipSpan {
    pub start: i64,
    pub end: i64,
    pub source_offset: i64,
    pub source_frames: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipWave {
    pub first_column: i32,
    pub columns: Vec<Option<(f32, f32)>>,
}

fn finite(value: f32) -> f32 {
    value.is_finite().then_some(value).unwrap_or_default()
}

fn frames_between(from: i64, to: i64) -> f64 {
    to as f64 - from as f64
}

pub fn level_for(source: &dyn PeakSource, frames_per_pixel: f64) -> usize {
    (0..source.levels())
        .rev()
        .find(|&level| source.bucket_frames(level) as f64 <= frames_per_pixel)
        .unwrap_or(0)
}

fn fold_at(source: &dyn PeakSource, level: usize, from: i64, to: i64) -> Option<(f32, f32)> {
    let (low, high) = (from.max(0), to.min(source.frames()));
    let channels = source.channels();
    if low >= high || channels == 0 || level >= source.levels() {
        return None;
    }
    let size = source.bucket_frames(level);
    let first = usize::try_from(low.checked_div(size)?).ok()?;
    let last = usize::try_from((high - 1).checked_div(size)?)
        .ok()?
        .min(source.buckets(level).checked_sub(1)?);
    let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
    for bucket in first..=last {
        for channel in 0..channels {
            let (low, high) = source.peak(level, bucket, channel);
            for value in [low, high].map(finite) {
                min = min.min(value);
                max = max.max(value);
            }
        }
    }
    (first <= last).then(|| (min.clamp(-1.0, 1.0), max.clamp(-1.0, 1.0)))
}

pub fn fold(source: &dyn PeakSource, from: i64, to: i64) -> Option<(f32, f32)> {
    let level = level_for(source, frames_between(from, to));
    fold_at(source, level, from, to)
}

type ColumnKey = (u64, usize, i64, i64);

#[derive(Debug)]
pub struct ColumnCache {
    capacity: usize,
    columns: HashMap<ColumnKey, Option<(f32, f32)>>,
    computed: u64,
}

impl ColumnCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            columns: HashMap::new(),
            computed: 0,
        }
    }

    pub fn fold(
        &mut self,
        asset: u64,
        source: &dyn PeakSource,
        from: i64,
        to: i64,
    ) -> Option<(f32, f32)> {
        let level = level_for(source, frames_between(from, to));
        let key = (asset, level, from, to);
        if let Some(&hit) = self.columns.get(&key) {
            return hit;
        }
        let folded = fold_at(source, level, from, to);
        self.computed += 1;
        if self.columns.len() >= self.capacity {
            self.columns.clear();
        }
        if self.capacity > 0 {
            self.columns.insert(key, folded);
        }
        folded
    }

    pub fn computed(&self) -> u64 {
        self.computed
    }

    pub fn forget(&mut self, asset: u64) {
        self.columns.retain(|key, _| key.0 != asset);
    }

    pub fn clear(&mut self) {
        self.columns.clear();
        self.computed = 0;
    }
}

fn column_ticks(view: Viewport, x: i32, span: ClipSpan) -> (i64, i64) {
    let left = (view.px_to_tick(f64::from(x)) + TICK_NOISE).floor() as i64;
    let right = ((view.px_to_tick(f64::from(x) + 1.0) - TICK_NOISE).ceil() as i64).max(left + 1);
    let clamp = |tick: i64| tick.clamp(span.start, span.end);
    (clamp(left), clamp(right))
}

pub fn clip_columns(
    cache: &mut ColumnCache,
    asset: u64,
    source: &dyn PeakSource,
    span: ClipSpan,
    view: Viewport,
    width_px: f64,
    source_frame: &dyn Fn(i64) -> i64,
) -> ClipWave {
    let mut wave = ClipWave {
        first_column: 0,
        columns: Vec::new(),
    };
    let width = if width_px.is_nan() {
        0.0
    } else {
        width_px.clamp(0.0, MAX_COLUMNS).ceil()
    };
    if span.start >= span.end || width < 1.0 {
        return wave;
    }
    let first = f64::from(view.tick_to_px(span.start as f64)).floor() - 1.0;
    let last = f64::from(view.tick_to_px(span.end as f64)).ceil() + 1.0;
    let source_end = span.source_offset.saturating_add(span.source_frames);
    for x in first.max(0.0) as i32..last.min(width) as i32 {
        let (left, right) = column_ticks(view, x, span);
        if left >= right {
            if wave.columns.is_empty() {
                continue;
            }
            break;
        }
        if wave.columns.is_empty() {
            wave.first_column = x;
        }
        let from = source_frame(left).max(span.source_offset);
        let to = source_frame(right).min(source_end);
        let folded = (from < to).then(|| cache.fold(asset, source, from, to));
        wave.columns.push(folded.flatten());
    }
    wave
}
