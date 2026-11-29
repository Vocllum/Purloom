#![allow(dead_code)]

use std::collections::HashMap;
use std::ops::Range;

use purloom_gfx::Rect;

use crate::layout::coordinate;
use crate::theme::{Theme, TRACK_ROW_HEIGHT};

pub const MIN_TRACK_HEIGHT: f32 = 28.0;
pub const MAX_TRACK_HEIGHT: f32 = 320.0;
pub const DEFAULT_TRACK_HEIGHT: f32 = TRACK_ROW_HEIGHT;
pub const MIN_SUB_LANE_HEIGHT: f32 = 24.0;
pub const MAX_SUB_LANE_HEIGHT: f32 = 200.0;
pub const DEFAULT_SUB_LANE_HEIGHT: f32 = 48.0;

/// Stable track identity key (`TrackId.0`); never a mutable row index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackKey(pub u64);

impl From<u64> for TrackKey {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrackKindView {
    #[default]
    Audio,
    Instrument,
    Group,
    Return,
    Master,
}

impl TrackKindView {
    pub const fn is_group(self) -> bool {
        matches!(self, Self::Group)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Audio => "Audio",
            Self::Instrument => "Inst",
            Self::Group => "Group",
            Self::Return => "Return",
            Self::Master => "Master",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LaneKind {
    Automation(u64),
    Take(u64),
}

impl LaneKind {
    pub const fn id(self) -> u64 {
        match self {
            Self::Automation(id) | Self::Take(id) => id,
        }
    }

    pub const fn kind_label(self) -> &'static str {
        match self {
            Self::Automation(_) => "Auto",
            Self::Take(_) => "Take",
        }
    }
}

/// Canonical per-track vertical layout metrics shared 1:1 across track headers,
/// docked `Scene = Column` launcher rows, and arrangement timeline rows.
///
/// Uses `group_depth: u16` and `sub_lane_count: u16` per M2/M2b disambiguation;
/// pixel indentation is computed via `Theme::group_indent(self.group_depth)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackBandMetrics {
    pub track_id: TrackKey,
    pub y_offset: f32,
    pub height: f32,
    pub total_height: f32,
    pub group_depth: u16,
    pub folded: bool,
    pub sub_lane_count: u16,
}

impl TrackBandMetrics {
    pub fn indent_px(&self, theme: &Theme) -> f32 {
        theme.group_indent(self.group_depth)
    }

    pub fn main_bottom(&self) -> f32 {
        self.y_offset + self.height
    }

    pub fn bottom(&self) -> f32 {
        self.y_offset + self.total_height
    }
}

/// Input specification for one track band (including optional automation/take sub-lanes).
#[derive(Clone, Debug, PartialEq)]
pub struct TrackBand {
    pub key: TrackKey,
    pub kind: TrackKindView,
    pub group_depth: u16,
    pub folded: bool,
    pub height: f32,
    pub lanes: Vec<(LaneKind, f32)>,
}

impl TrackBand {
    pub fn standard(id: u64) -> Self {
        Self {
            key: TrackKey(id),
            kind: TrackKindView::Audio,
            group_depth: 0,
            folded: false,
            height: DEFAULT_TRACK_HEIGHT,
            lanes: Vec::new(),
        }
    }

    pub fn group(id: u64, group_depth: u16, folded: bool) -> Self {
        Self {
            key: TrackKey(id),
            kind: TrackKindView::Group,
            group_depth,
            folded,
            height: DEFAULT_TRACK_HEIGHT,
            lanes: Vec::new(),
        }
    }

    pub fn with_kind(mut self, kind: TrackKindView) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_depth(mut self, group_depth: u16) -> Self {
        self.group_depth = group_depth;
        self
    }

    pub fn with_folded(mut self, folded: bool) -> Self {
        self.folded = folded;
        self
    }

    pub fn with_height(mut self, height: f32) -> Self {
        self.height = clamp_track_height(height);
        self
    }

    pub fn with_lanes(mut self, lanes: Vec<(LaneKind, f32)>) -> Self {
        self.lanes = lanes
            .into_iter()
            .map(|(kind, h)| (kind, clamp_lane_height(h)))
            .collect();
        self
    }

    pub fn sanitized(mut self) -> Self {
        self.height = clamp_track_height(self.height);
        for (_, h) in &mut self.lanes {
            *h = clamp_lane_height(*h);
        }
        self
    }
}

pub fn clamp_track_height(height: f32) -> f32 {
    if !height.is_finite() {
        DEFAULT_TRACK_HEIGHT
    } else {
        height.clamp(MIN_TRACK_HEIGHT, MAX_TRACK_HEIGHT).round()
    }
}

pub fn clamp_lane_height(height: f32) -> f32 {
    if !height.is_finite() {
        DEFAULT_SUB_LANE_HEIGHT
    } else {
        height
            .clamp(MIN_SUB_LANE_HEIGHT, MAX_SUB_LANE_HEIGHT)
            .round()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum BandStorage {
    /// Zero-allocation fast path for uniform tracks (scales cleanly to 1,000,000 tracks).
    Uniform { count: usize, row_height: f32 },
    /// Variable-height bands with group hierarchy, fold culling, and sub-lanes.
    Variable {
        bands: Vec<TrackBand>,
        metrics: Vec<TrackBandMetrics>,
        tops: Vec<f32>,
        source_indices: Vec<usize>,
        key_to_band: HashMap<TrackKey, usize>,
        total: f32,
    },
}

/// Shared vertical track geometry table driving track headers, docked launcher rows,
/// and arrangement timeline lanes from a single source of truth.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackBands {
    storage: BandStorage,
}

impl Default for TrackBands {
    fn default() -> Self {
        Self::uniform_count(0, DEFAULT_TRACK_HEIGHT)
    }
}

impl TrackBands {
    /// Zero-allocation uniform layout matching legacy `TRACK_ROW_HEIGHT = 72.0`.
    pub fn uniform_count(count: usize, row_height: f32) -> Self {
        let row_height = if row_height.is_finite() && row_height > 0.0 {
            row_height
        } else {
            DEFAULT_TRACK_HEIGHT
        };
        Self {
            storage: BandStorage::Uniform { count, row_height },
        }
    }

    /// Builds variable-height bands from a list of visible bands.
    pub fn new(bands: Vec<TrackBand>) -> Self {
        let source_indices: Vec<usize> = (0..bands.len()).collect();
        Self::build_variable(bands, source_indices)
    }

    /// Builds visible bands from a full track hierarchy, automatically hiding children
    /// nested beneath any folded `Group` folder (`group_depth > folded_group_depth`).
    pub fn from_hierarchy(all_bands: &[TrackBand]) -> Self {
        let mut visible = Vec::with_capacity(all_bands.len());
        let mut source_indices = Vec::with_capacity(all_bands.len());
        let mut hidden_below_depth: Option<u16> = None;

        for (src_idx, band) in all_bands.iter().enumerate() {
            if let Some(fold_depth) = hidden_below_depth {
                if band.group_depth > fold_depth {
                    continue;
                }
                hidden_below_depth = None;
            }
            visible.push(band.clone());
            source_indices.push(src_idx);
            if band.kind.is_group() && band.folded {
                hidden_below_depth = Some(band.group_depth);
            }
        }

        Self::build_variable(visible, source_indices)
    }

    /// Convenience builder for uniform tracks with explicit keys.
    pub fn uniform(keys: &[TrackKey]) -> Self {
        let bands = keys.iter().map(|k| TrackBand::standard(k.0)).collect();
        Self::new(bands)
    }

    fn build_variable(raw_bands: Vec<TrackBand>, source_indices: Vec<usize>) -> Self {
        let mut bands = Vec::with_capacity(raw_bands.len());
        let mut metrics = Vec::with_capacity(raw_bands.len());
        let mut tops = Vec::with_capacity(raw_bands.len());
        let mut key_to_band = HashMap::with_capacity(raw_bands.len());
        let mut cursor = 0.0_f64;

        for (idx, raw) in raw_bands.into_iter().enumerate() {
            let band = raw.sanitized();
            let sub_sum: f64 = band.lanes.iter().map(|(_, h)| f64::from(*h)).sum();
            let total_h = (f64::from(band.height) + sub_sum) as f32;
            let y_offset = cursor as f32;
            let sub_lane_count = u16::try_from(band.lanes.len()).unwrap_or(u16::MAX);

            tops.push(y_offset);
            key_to_band.insert(band.key, idx);
            metrics.push(TrackBandMetrics {
                track_id: band.key,
                y_offset,
                height: band.height,
                total_height: total_h,
                group_depth: band.group_depth,
                folded: band.folded,
                sub_lane_count,
            });
            bands.push(band);
            cursor += f64::from(total_h);
        }

        Self {
            storage: BandStorage::Variable {
                bands,
                metrics,
                tops,
                source_indices,
                key_to_band,
                total: cursor as f32,
            },
        }
    }

    pub fn len(&self) -> usize {
        match &self.storage {
            BandStorage::Uniform { count, .. } => *count,
            BandStorage::Variable { bands, .. } => bands.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn total(&self) -> f32 {
        match &self.storage {
            BandStorage::Uniform { count, row_height } => {
                (*count as f64 * f64::from(*row_height)) as f32
            }
            BandStorage::Variable { total, .. } => *total,
        }
    }

    pub fn total_f64(&self) -> f64 {
        match &self.storage {
            BandStorage::Uniform { count, row_height } => *count as f64 * f64::from(*row_height),
            BandStorage::Variable { total, .. } => f64::from(*total),
        }
    }

    /// Returns the materialized `TrackBandMetrics` slice for variable bands
    /// (empty for the zero-alloc `Uniform` fast path; use `metrics_at(i)` for both).
    pub fn metrics(&self) -> &[TrackBandMetrics] {
        match &self.storage {
            BandStorage::Uniform { .. } => &[],
            BandStorage::Variable { metrics, .. } => metrics,
        }
    }

    pub fn bands(&self) -> &[TrackBand] {
        match &self.storage {
            BandStorage::Uniform { .. } => &[],
            BandStorage::Variable { bands, .. } => bands,
        }
    }

    pub fn band(&self, index: usize) -> Option<&TrackBand> {
        match &self.storage {
            BandStorage::Uniform { .. } => None,
            BandStorage::Variable { bands, .. } => bands.get(index),
        }
    }

    pub fn metrics_at(&self, index: usize) -> Option<TrackBandMetrics> {
        match &self.storage {
            BandStorage::Uniform { count, row_height } => {
                (index < *count).then(|| TrackBandMetrics {
                    track_id: TrackKey(index as u64),
                    y_offset: (index as f64 * f64::from(*row_height)) as f32,
                    height: *row_height,
                    total_height: *row_height,
                    group_depth: 0,
                    folded: false,
                    sub_lane_count: 0,
                })
            }
            BandStorage::Variable { metrics, .. } => metrics.get(index).copied(),
        }
    }

    pub fn source_index(&self, band_index: usize) -> Option<usize> {
        match &self.storage {
            BandStorage::Uniform { count, .. } => (band_index < *count).then_some(band_index),
            BandStorage::Variable { source_indices, .. } => source_indices.get(band_index).copied(),
        }
    }

    pub fn index_of(&self, key: TrackKey) -> Option<usize> {
        match &self.storage {
            BandStorage::Uniform { count, .. } => {
                usize::try_from(key.0).ok().filter(|&i| i < *count)
            }
            BandStorage::Variable { key_to_band, .. } => key_to_band.get(&key).copied(),
        }
    }

    /// Returns the exact visible range of band indices overlapping `[scroll_y, scroll_y + height)`.
    pub fn visible(&self, scroll_y: f32, height: f32) -> Range<usize> {
        if !(scroll_y.is_finite() && height.is_finite()) || height <= 0.0 {
            return 0..0;
        }
        let scroll = f64::from(scroll_y.max(0.0));
        let bottom = scroll + f64::from(height);
        match &self.storage {
            BandStorage::Uniform { count, row_height } => {
                let row = f64::from(*row_height);
                let first = (scroll / row).floor().max(0.0) as usize;
                let end = (bottom / row).ceil().max(0.0) as usize;
                first.min(*count)..end.min(*count)
            }
            BandStorage::Variable { metrics, tops, .. } => {
                if metrics.is_empty() {
                    return 0..0;
                }
                let scroll_f32 = scroll as f32;
                let bottom_f32 = bottom as f32;
                // Find first band whose bottom > scroll_y
                let mut first = tops.partition_point(|&top| top <= scroll_f32);
                if first > 0 && metrics[first - 1].bottom() > scroll_f32 {
                    first -= 1;
                }
                // Find first band whose top >= scroll_y + height
                let end = tops.partition_point(|&top| top < bottom_f32);
                first.min(metrics.len())..end.min(metrics.len())
            }
        }
    }

    /// Resolves a content-space Y coordinate (`0.0` at top of track 0) to
    /// `(band_index, None)` for the main track row or `(band_index, Some(sub_lane_index))`
    /// for one of its sub-lanes. Uses O(log N) binary search for variable heights.
    pub fn row_at(&self, content_y: f32) -> Option<(usize, Option<usize>)> {
        if !content_y.is_finite() || content_y < 0.0 {
            return None;
        }
        self.row_at_f64(f64::from(content_y))
    }

    pub fn row_at_f64(&self, content_y: f64) -> Option<(usize, Option<usize>)> {
        if !content_y.is_finite() || content_y < 0.0 {
            return None;
        }
        match &self.storage {
            BandStorage::Uniform { count, row_height } => {
                let row = (content_y / f64::from(*row_height)).floor();
                (row >= 0.0 && row < *count as f64).then_some((row as usize, None))
            }
            BandStorage::Variable {
                bands,
                metrics,
                tops,
                total,
                ..
            } => {
                if metrics.is_empty() || content_y >= f64::from(*total) {
                    return None;
                }
                let y = content_y as f32;
                let idx = tops.partition_point(|&top| top <= y).saturating_sub(1);
                let metric = metrics.get(idx)?;
                if y < metric.y_offset || y >= metric.bottom() {
                    return None;
                }
                if y < metric.main_bottom() {
                    return Some((idx, None));
                }
                let mut lane_top = metric.main_bottom();
                for (lane_idx, &(_, lane_h)) in bands[idx].lanes.iter().enumerate() {
                    let lane_bottom = lane_top + lane_h;
                    if y < lane_bottom {
                        return Some((idx, Some(lane_idx)));
                    }
                    lane_top = lane_bottom;
                }
                // Guard rounding at the exact last pixel of the band.
                let last_lane = bands[idx].lanes.len().checked_sub(1);
                Some((idx, last_lane))
            }
        }
    }

    /// Clamps any content-space Y into the nearest valid band index (for drag targets).
    pub fn clamped_band_at(&self, content_y: f32) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        let y = if content_y.is_nan() { 0.0 } else { content_y };
        self.clamped_band_at_f64(f64::from(y))
    }

    pub fn clamped_band_at_f64(&self, content_y: f64) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        let y = if content_y.is_nan() { 0.0 } else { content_y };
        match &self.storage {
            BandStorage::Uniform { count, row_height } => {
                let last = count.saturating_sub(1) as f64;
                let row = (y / f64::from(*row_height)).floor().clamp(0.0, last);
                Some(row as usize)
            }
            BandStorage::Variable { tops, .. } => {
                if y <= 0.0 {
                    return Some(0);
                }
                let idx = tops.partition_point(|&top| top <= y as f32);
                Some(idx.saturating_sub(1).min(tops.len() - 1))
            }
        }
    }

    /// Main track body top Y in viewport coordinates.
    pub fn band_top(&self, index: usize, scroll_y: f32, viewport_top: f32) -> f32 {
        match &self.storage {
            BandStorage::Uniform { row_height, .. } => {
                let offset = index as f64 * f64::from(*row_height) - f64::from(scroll_y);
                coordinate(viewport_top + offset as f32)
            }
            BandStorage::Variable { tops, .. } => {
                let y_offset = tops.get(index).copied().unwrap_or(0.0);
                coordinate(viewport_top + (f64::from(y_offset) - f64::from(scroll_y)) as f32)
            }
        }
    }

    /// Main track body height (excluding sub-lanes).
    pub fn band_height(&self, index: usize) -> f32 {
        match &self.storage {
            BandStorage::Uniform { row_height, .. } => *row_height,
            BandStorage::Variable { metrics, .. } => metrics
                .get(index)
                .map_or(DEFAULT_TRACK_HEIGHT, |m| m.height),
        }
    }

    /// Total band height (main track body + all visible sub-lanes).
    pub fn band_total_height(&self, index: usize) -> f32 {
        match &self.storage {
            BandStorage::Uniform { row_height, .. } => *row_height,
            BandStorage::Variable { metrics, .. } => metrics
                .get(index)
                .map_or(DEFAULT_TRACK_HEIGHT, |m| m.total_height),
        }
    }

    /// Main track body rectangle (excludes sub-lanes). Shared 1:1 by headers, launcher, and timeline.
    pub fn band_rect(&self, index: usize, x: f32, width: f32, scroll_y: f32, top: f32) -> Rect {
        Rect::new(
            x,
            self.band_top(index, scroll_y, top),
            width.max(0.0),
            self.band_height(index),
        )
    }

    /// Full band rectangle including the main track body and all sub-lanes below it.
    pub fn band_total_rect(
        &self,
        index: usize,
        x: f32,
        width: f32,
        scroll_y: f32,
        top: f32,
    ) -> Rect {
        Rect::new(
            x,
            self.band_top(index, scroll_y, top),
            width.max(0.0),
            self.band_total_height(index),
        )
    }

    /// Exact rectangle of sub-lane `lane_index` directly below track band `band_index`.
    pub fn lane_rect(
        &self,
        band_index: usize,
        lane_index: usize,
        x: f32,
        width: f32,
        scroll_y: f32,
        top: f32,
    ) -> Option<Rect> {
        let BandStorage::Variable { bands, metrics, .. } = &self.storage else {
            return None;
        };
        let band = bands.get(band_index)?;
        let metric = metrics.get(band_index)?;
        let &(_, lane_h) = band.lanes.get(lane_index)?;
        let preceding: f32 = band.lanes[..lane_index].iter().map(|(_, h)| *h).sum();
        let lane_y = coordinate(
            top + (f64::from(metric.main_bottom() + preceding) - f64::from(scroll_y)) as f32,
        );
        Some(Rect::new(x, lane_y, width.max(0.0), lane_h))
    }

    /// Vertical span covering an unfolded group folder and all its visible descendants,
    /// used to render the continuous group color rail down the header column.
    pub fn group_span_rect(
        &self,
        group_band_index: usize,
        x: f32,
        width: f32,
        scroll_y: f32,
        top: f32,
    ) -> Option<Rect> {
        let BandStorage::Variable { bands, metrics, .. } = &self.storage else {
            return None;
        };
        let root = bands.get(group_band_index)?;
        if !root.kind.is_group() {
            return None;
        }
        let start_y = metrics[group_band_index].y_offset;
        let mut end_y = metrics[group_band_index].bottom();
        if !root.folded {
            for idx in (group_band_index + 1)..bands.len() {
                if bands[idx].group_depth <= root.group_depth {
                    break;
                }
                end_y = metrics[idx].bottom();
            }
        }
        let screen_y = coordinate(top + (f64::from(start_y) - f64::from(scroll_y)) as f32);
        Some(Rect::new(
            x,
            screen_y,
            width.max(0.0),
            (end_y - start_y).max(0.0),
        ))
    }

    /// Updates a single track band's height (clamped to `[MIN_TRACK_HEIGHT, MAX_TRACK_HEIGHT]`)
    /// and recomputes prefix sums atomically.
    pub fn set_band_height(&mut self, key: TrackKey, height: f32) -> bool {
        let BandStorage::Variable {
            bands,
            source_indices,
            key_to_band,
            ..
        } = &mut self.storage
        else {
            return false;
        };
        let Some(&idx) = key_to_band.get(&key) else {
            return false;
        };
        let next = clamp_track_height(height);
        if (bands[idx].height - next).abs() < 0.5 {
            return false;
        }
        bands[idx].height = next;
        let rebuilt = Self::build_variable(std::mem::take(bands), std::mem::take(source_indices));
        *self = rebuilt;
        true
    }

    /// Scales one track band's height by `factor` (e.g. `Alt+wheel` vertical zoom).
    pub fn scale_band_height(&mut self, key: TrackKey, factor: f32) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let Some(idx) = self.index_of(key) else {
            return false;
        };
        let current = self.band_height(idx);
        self.set_band_height(key, current * factor)
    }

    /// Scales all track band heights uniformly (e.g. `Alt+Shift+wheel`).
    pub fn scale_all_heights(&mut self, factor: f32) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        match &mut self.storage {
            BandStorage::Uniform { row_height, .. } => {
                let next = clamp_track_height(*row_height * factor);
                if (*row_height - next).abs() < 0.5 {
                    return false;
                }
                *row_height = next;
                true
            }
            BandStorage::Variable {
                bands,
                source_indices,
                ..
            } => {
                let mut changed = false;
                for band in bands.iter_mut() {
                    let next = clamp_track_height(band.height * factor);
                    if (band.height - next).abs() >= 0.5 {
                        band.height = next;
                        changed = true;
                    }
                }
                if changed {
                    let rebuilt =
                        Self::build_variable(std::mem::take(bands), std::mem::take(source_indices));
                    *self = rebuilt;
                }
                changed
            }
        }
    }
}
