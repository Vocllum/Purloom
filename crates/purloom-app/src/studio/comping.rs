use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use purloom_core::{
    clamp_fade_curve, AssetId, ChangeSet, ClipId, ClipMixProps, Command, LaneId, Meter, MeterMap,
    Project, RateMap, TakeLane, Tick, TrackId, MAX_COMP_REGIONS, MAX_TAKE_LANES, MAX_TIME,
};

use super::{refused, Studio};
use crate::editor::Applied;
use crate::lifecycle::Generation;

mod audition;
mod phase;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompOverlap {
    PreserveLayers,
    Repartition,
}

/// Named crossfade curve presets preserved when flattening comp seams into arranged clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompCrossfadeCurve {
    EqualPower,
    Linear,
    SCurve,
}

impl CompCrossfadeCurve {
    pub const fn to_curve_f32(self) -> f32 {
        match self {
            Self::EqualPower => 0.4,
            Self::Linear => 0.0,
            Self::SCurve => -0.5,
        }
    }
}

/// Bar/beat coordinate derived from the project's `MeterMap` for comp timeline synchronization.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompBarBeat {
    pub bar_index: u32,
    pub beat_in_bar: f64,
    pub meter: Meter,
}

/// Single meter-aligned ruler tick (bar or beat subdivision) on the comp timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompRulerMark {
    pub tick: Tick,
    pub bar_index: u32,
    pub beat_index: u32,
    pub is_bar: bool,
    pub meter: Meter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompingError {
    NoProject,
    MissingTrack(TrackId),
    MissingAsset(AssetId),
    MissingTakeClip(ClipId),
    InvalidLoopRange {
        start: Tick,
        end: Tick,
    },
    InvalidTotalTicks(i64),
    InvalidCompRange {
        start: Tick,
        end: Tick,
    },
    InvalidCrossfadeTicks(i64),
    AssetTooShort {
        required_frames: i64,
        available_frames: i64,
    },
    TooManyTakeLanes {
        requested: usize,
        limit: usize,
    },
    TooManyCompRegions {
        requested: usize,
        limit: usize,
    },
    InvalidTakeLaneIndex {
        track: TrackId,
        lane_index: usize,
        lane_count: usize,
    },
    NoTakeLanes(TrackId),
    NoActiveCompSegments(TrackId),
    OverlappingCompSegments {
        track: TrackId,
        previous_end: Tick,
        next_start: Tick,
    },
    RangeOutsideTakeClip {
        start: Tick,
        end: Tick,
        clip_start: Tick,
        clip_end: Tick,
    },
    StretchedTakeClipUnsupported(ClipId),
    CommitFailed(String),
}

impl fmt::Display for CompingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str("no project is open"),
            Self::MissingTrack(id) => write!(f, "track {} does not exist", id.0),
            Self::MissingAsset(id) => write!(f, "asset {} does not exist", id.0),
            Self::MissingTakeClip(id) => write!(f, "take clip {} does not exist", id.0),
            Self::InvalidLoopRange { start, end } => {
                write!(f, "invalid loop range [{}, {})", start.0, end.0)
            }
            Self::InvalidTotalTicks(ticks) => {
                write!(f, "total recording ticks must be positive, got {ticks}")
            }
            Self::InvalidCompRange { start, end } => {
                write!(f, "invalid comp range [{}, {})", start.0, end.0)
            }
            Self::InvalidCrossfadeTicks(ticks) => {
                write!(f, "invalid crossfade length {ticks} ticks")
            }
            Self::AssetTooShort {
                required_frames,
                available_frames,
            } => write!(
                f,
                "asset has {available_frames} frames but loop passes require {required_frames}"
            ),
            Self::TooManyTakeLanes { requested, limit } => {
                write!(f, "take lane count {requested} exceeds limit {limit}")
            }
            Self::TooManyCompRegions { requested, limit } => {
                write!(
                    f,
                    "comp region count {requested} on take lane exceeds limit {limit}"
                )
            }
            Self::InvalidTakeLaneIndex {
                track,
                lane_index,
                lane_count,
            } => write!(
                f,
                "take lane index {lane_index} out of range for track {} ({lane_count} lanes)",
                track.0
            ),
            Self::NoTakeLanes(track) => write!(f, "track {} has no take lanes", track.0),
            Self::NoActiveCompSegments(track) => {
                write!(f, "track {} has no active comp segments", track.0)
            }
            Self::OverlappingCompSegments {
                track,
                previous_end,
                next_start,
            } => write!(
                f,
                "overlapping comp segments on track {}: previous end {} > next start {}",
                track.0, previous_end.0, next_start.0
            ),
            Self::RangeOutsideTakeClip {
                start,
                end,
                clip_start,
                clip_end,
            } => write!(
                f,
                "comp range [{}, {}) lies outside take clip span [{}, {})",
                start.0, end.0, clip_start.0, clip_end.0
            ),
            Self::StretchedTakeClipUnsupported(id) => {
                write!(
                    f,
                    "stretched take clip {} cannot be flattened directly",
                    id.0
                )
            }
            Self::CommitFailed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for CompingError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompSegment {
    pub lane_index: usize,
    pub lane_id: LaneId,
    pub clip_id: ClipId,
    pub start: Tick,
    pub end: Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakePassInfo {
    pub lane_index: usize,
    pub lane_id: LaneId,
    pub clip_id: ClipId,
    pub name: String,
    pub start: Tick,
    pub end: Tick,
    pub source_offset_ticks: i64,
    pub source_offset_frames: i64,
    pub source_frames: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakePassReport {
    pub track_id: TrackId,
    pub asset_id: AssetId,
    pub loop_start: Tick,
    pub loop_end: Tick,
    pub total_ticks: i64,
    pub passes: Vec<TakePassInfo>,
    pub active_segments: Vec<CompSegment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompSwipeReport {
    pub track_id: TrackId,
    pub lane_index: usize,
    pub lane_id: LaneId,
    pub clip_id: ClipId,
    pub start: Tick,
    pub end: Tick,
    pub changed: bool,
    pub segments: Vec<CompSegment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlattenedCompClip {
    pub clip_id: ClipId,
    pub source_lane_index: usize,
    pub asset_id: AssetId,
    pub start: Tick,
    pub end: Tick,
    pub source_offset: i64,
    pub source_frames: i64,
    pub fade_in_ticks: Tick,
    pub fade_out_ticks: Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlattenCompReport {
    pub track_id: TrackId,
    pub removed_lanes: Vec<LaneId>,
    pub removed_take_clips: Vec<ClipId>,
    pub clips: Vec<FlattenedCompClip>,
}

/// Non-destructive solo audition state for take lanes, keyed by track and project generation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompAuditionState {
    solo_lanes: BTreeMap<TrackId, (Generation, LaneId)>,
    pub(super) token: u64,
}

impl CompAuditionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.solo_lanes.is_empty()
    }

    pub fn clear(&mut self) {
        if !self.solo_lanes.is_empty() {
            self.solo_lanes.clear();
            self.token = self.token.wrapping_add(1);
        }
    }

    pub fn clear_track(&mut self, track_id: TrackId) -> bool {
        let removed = self.solo_lanes.remove(&track_id).is_some();
        if removed {
            self.token = self.token.wrapping_add(1);
        }
        removed
    }

    pub(crate) fn set(&mut self, track_id: TrackId, generation: Generation, lane: Option<LaneId>) {
        self.token = self.token.wrapping_add(1);
        match lane {
            Some(lane) => {
                self.solo_lanes.insert(track_id, (generation, lane));
            }
            None => {
                self.solo_lanes.remove(&track_id);
            }
        }
    }

    pub(crate) fn get(&self, track_id: TrackId, generation: Generation) -> Option<LaneId> {
        self.solo_lanes
            .get(&track_id)
            .filter(|(entry_gen, _)| *entry_gen == generation)
            .map(|(_, index)| *index)
    }
}

pub(super) enum TakeLength {
    Ticks(i64),
    CapturedAsset { first_frame: i64 },
}

impl Studio {
    /// Slices a cyclic loop recording spanning `total_ticks` across `[loop_start, loop_end)`
    /// into sequential `TakeLane` passes with per-pass `source_offset` frames, committed in one
    /// atomic undoable `Command::Batch`.
    pub fn split_recording_into_take_lanes(
        &mut self,
        track_id: TrackId,
        asset_id: AssetId,
        loop_start: Tick,
        loop_end: Tick,
        total_ticks: i64,
    ) -> Result<TakePassReport, CompingError> {
        self.split_take_asset(
            track_id,
            asset_id,
            loop_start,
            loop_end,
            TakeLength::Ticks(total_ticks),
        )
    }

    pub(super) fn split_take_asset(
        &mut self,
        track_id: TrackId,
        asset_id: AssetId,
        loop_start: Tick,
        loop_end: Tick,
        length: TakeLength,
    ) -> Result<TakePassReport, CompingError> {
        if !self.is_open() {
            return Err(CompingError::NoProject);
        }
        if self.project.track(track_id).is_none() {
            return Err(CompingError::MissingTrack(track_id));
        }
        let asset = self
            .project
            .assets()
            .get(&asset_id)
            .cloned()
            .ok_or(CompingError::MissingAsset(asset_id))?;

        if loop_start.0 < 0 || loop_end <= loop_start || loop_end.0 > MAX_TIME {
            return Err(CompingError::InvalidLoopRange {
                start: loop_start,
                end: loop_end,
            });
        }
        let rate_map = self
            .project
            .tempo_map()
            .at_rate(asset.sample_rate)
            .map_err(|err| CompingError::CommitFailed(err.to_string()))?;
        let loop_start_frame = rate_map.frame_at(loop_start);
        let loop_end_frame = rate_map.frame_at(loop_end);
        let full_pass_frames = loop_end_frame - loop_start_frame;
        if full_pass_frames <= 0 {
            return Err(CompingError::InvalidLoopRange {
                start: loop_start,
                end: loop_end,
            });
        }

        let loop_len_ticks = loop_end.0 - loop_start.0;
        let pass_count_i128 = match length {
            TakeLength::Ticks(ticks) if ticks <= 0 => {
                return Err(CompingError::InvalidTotalTicks(ticks));
            }
            TakeLength::Ticks(ticks) => {
                (i128::from(ticks) + i128::from(loop_len_ticks) - 1) / i128::from(loop_len_ticks)
            }
            TakeLength::CapturedAsset { first_frame } => {
                if !(loop_start_frame..loop_end_frame).contains(&first_frame) {
                    return Err(CompingError::InvalidLoopRange {
                        start: loop_start,
                        end: loop_end,
                    });
                }
                let span = i128::from(first_frame - loop_start_frame) + i128::from(asset.frames);
                (span + i128::from(full_pass_frames) - 1) / i128::from(full_pass_frames)
            }
        };
        let pass_count =
            usize::try_from(pass_count_i128).map_err(|_| CompingError::TooManyTakeLanes {
                requested: usize::MAX,
                limit: MAX_TAKE_LANES,
            })?;

        let total_lanes_after = self.project.take_lanes().len().saturating_add(pass_count);
        if total_lanes_after > MAX_TAKE_LANES {
            return Err(CompingError::TooManyTakeLanes {
                requested: total_lanes_after,
                limit: MAX_TAKE_LANES,
            });
        }

        let existing_track_lanes = self.take_lanes(track_id);
        let base_lane_index = existing_track_lanes.len();
        let mut predicted_id = self.project.next_id();
        let mut commands = Vec::with_capacity(pass_count * 2 + existing_track_lanes.len() + 2);
        let mut passes = Vec::with_capacity(pass_count);
        let mut source_offset_frames = 0_i64;
        let mut total_ticks = 0_i64;

        for pass_idx in 0..pass_count {
            let (pass_start, pass_end, pass_frames) = match length {
                TakeLength::Ticks(ticks) => {
                    let end = Tick(loop_start.0 + (ticks - total_ticks).min(loop_len_ticks));
                    (loop_start, end, rate_map.frame_at(end) - loop_start_frame)
                }
                TakeLength::CapturedAsset { first_frame } => {
                    let first = if pass_idx == 0 {
                        first_frame
                    } else {
                        loop_start_frame
                    };
                    let start = rate_map.tick_at(first);
                    let frames = (loop_end_frame - first).min(asset.frames - source_offset_frames);
                    let end = rate_map.ceil_tick_at(rate_map.frame_at(start) + frames);
                    (start, end, frames)
                }
            };
            if pass_frames <= 0 {
                return Err(CompingError::InvalidLoopRange {
                    start: loop_start,
                    end: pass_end,
                });
            }
            let required_frames = source_offset_frames.checked_add(pass_frames).ok_or(
                CompingError::AssetTooShort {
                    required_frames: i64::MAX,
                    available_frames: asset.frames,
                },
            )?;
            if required_frames > asset.frames {
                return Err(CompingError::AssetTooShort {
                    required_frames,
                    available_frames: asset.frames,
                });
            }

            let clip_id = ClipId(predicted_id);
            predicted_id = predicted_id
                .checked_add(1)
                .ok_or_else(|| CompingError::CommitFailed("project id exhausted".to_owned()))?;
            let lane_id = LaneId(predicted_id);
            predicted_id = predicted_id
                .checked_add(1)
                .ok_or_else(|| CompingError::CommitFailed("project id exhausted".to_owned()))?;

            let lane_index = base_lane_index + pass_idx;
            let name = format!("Take {}", lane_index + 1);

            commands.push(Command::AddClip {
                track: track_id,
                asset: asset_id,
                start: pass_start,
                source_offset: source_offset_frames,
                source_frames: pass_frames,
            });
            commands.push(Command::AddTakeLane {
                track: track_id,
                name: name.clone(),
            });
            commands.push(Command::SetTakeLaneSourceClip {
                id: lane_id,
                source_clip: Some(clip_id),
            });

            passes.push(TakePassInfo {
                lane_index,
                lane_id,
                clip_id,
                name,
                start: pass_start,
                end: pass_end,
                source_offset_ticks: total_ticks,
                source_offset_frames,
                source_frames: pass_frames,
            });

            source_offset_frames = required_frames;
            total_ticks = total_ticks.saturating_add(pass_end.0 - pass_start.0);
        }

        let last_pass = passes.last().expect("pass_count >= 1");
        let previous = passes.iter().rev().nth(1);
        let comp_end = if previous.is_some_and(|p| p.start < last_pass.end)
            && rate_map.frame_at(last_pass.end) - rate_map.frame_at(last_pass.start)
                > last_pass.source_frames
        {
            Tick(last_pass.end.0 - 1)
        } else {
            last_pass.end
        };
        let mut selected = Vec::with_capacity(2);
        if let Some(prev) = previous {
            let start = prev.start.max(comp_end);
            if start < prev.end {
                selected.push((prev, start, prev.end));
            }
        }
        if comp_end > last_pass.start {
            selected.push((last_pass, last_pass.start, comp_end));
        }

        for existing in &existing_track_lanes {
            let mut trimmed = existing.active_ranges.clone();
            for &(_, start, end) in &selected {
                trimmed = subtract_range(&trimmed, start, end);
            }
            if trimmed != existing.active_ranges {
                if trimmed.len() > MAX_COMP_REGIONS {
                    return Err(CompingError::TooManyCompRegions {
                        requested: trimmed.len(),
                        limit: MAX_COMP_REGIONS,
                    });
                }
                commands.push(Command::SetCompRegion {
                    take_lane: existing.id,
                    active_ranges: trimmed,
                });
            }
        }

        for (pass, start, end) in selected {
            commands.push(Command::SetCompRegion {
                take_lane: pass.lane_id,
                active_ranges: vec![(start, end, pass.clip_id)],
            });
        }

        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "failed to commit take lanes batch".to_owned());
            return Err(CompingError::CommitFailed(reason));
        }

        let active_segments = self.active_comp_segments(track_id);
        Ok(TakePassReport {
            track_id,
            asset_id,
            loop_start,
            loop_end,
            total_ticks,
            passes,
            active_segments,
        })
    }

    /// Assigns the half-open interval `[start_tick, end_tick)` to `lane_index`, splitting or
    /// trimming any overlapping comp segments on other lanes so the comp partition remains
    /// overlap-free and monotonic, committed in one atomic undoable `Command::Batch`.
    pub fn swipe_comp_range(
        &mut self,
        track_id: TrackId,
        lane_index: usize,
        start_tick: Tick,
        end_tick: Tick,
    ) -> Result<CompSwipeReport, CompingError> {
        if !self.is_open() {
            return Err(CompingError::NoProject);
        }
        if self.project.track(track_id).is_none() {
            return Err(CompingError::MissingTrack(track_id));
        }
        if start_tick.0 < 0 || end_tick <= start_tick || end_tick.0 > MAX_TIME {
            return Err(CompingError::InvalidCompRange {
                start: start_tick,
                end: end_tick,
            });
        }

        let lanes = self.take_lanes(track_id);
        let Some(target_lane) = lanes.get(lane_index) else {
            return Err(CompingError::InvalidTakeLaneIndex {
                track: track_id,
                lane_index,
                lane_count: lanes.len(),
            });
        };
        let target_lane_id = target_lane.id;

        let target_clip_id = resolve_take_lane_clip(&self.project, target_lane)
            .ok_or_else(|| CompingError::CommitFailed("录音分轨没有可用的来源片段。".to_owned()))?;
        let target_clip = self
            .project
            .clips()
            .get(&target_clip_id)
            .copied()
            .ok_or(CompingError::MissingTakeClip(target_clip_id))?;
        let clip_end = purloom_engine::playback_clip_end(&self.project, target_clip_id, None)
            .ok_or(CompingError::MissingTakeClip(target_clip_id))?;
        let clamped_start = start_tick.max(target_clip.start);
        let clamped_end = end_tick.min(clip_end);
        if clamped_start >= clamped_end {
            return Err(CompingError::RangeOutsideTakeClip {
                start: start_tick,
                end: end_tick,
                clip_start: target_clip.start,
                clip_end,
            });
        }
        let start_tick = clamped_start;
        let end_tick = clamped_end;

        let mut commands = Vec::new();
        for (idx, lane) in lanes.iter().enumerate() {
            let mut next_ranges = subtract_range(&lane.active_ranges, start_tick, end_tick);
            if idx == lane_index {
                next_ranges =
                    insert_and_coalesce_range(next_ranges, start_tick, end_tick, target_clip_id);
            }
            if next_ranges.len() > MAX_COMP_REGIONS {
                return Err(CompingError::TooManyCompRegions {
                    requested: next_ranges.len(),
                    limit: MAX_COMP_REGIONS,
                });
            }
            if next_ranges != lane.active_ranges {
                commands.push(Command::SetCompRegion {
                    take_lane: lane.id,
                    active_ranges: next_ranges,
                });
            }
        }

        let changed = if commands.is_empty() {
            false
        } else {
            let applied = self.commit(Command::Batch(commands));
            if !applied.changed {
                let reason = applied
                    .message
                    .unwrap_or_else(|| "failed to commit comp swipe batch".to_owned());
                return Err(CompingError::CommitFailed(reason));
            }
            true
        };

        Ok(CompSwipeReport {
            track_id,
            lane_index,
            lane_id: target_lane_id,
            clip_id: target_clip_id,
            start: start_tick,
            end: end_tick,
            changed,
            segments: self.active_comp_segments(track_id),
        })
    }

    /// Sets or clears solo auditioning of a single take lane on `track_id` without mutating
    /// project state, history, or active comp swipe ranges.
    pub fn set_audition_take_lane(&mut self, track_id: TrackId, lane_index: Option<usize>) {
        if !self.is_open() {
            self.comp_audition.clear_track(track_id);
            return;
        }
        let generation = self.generation();
        let prev = self.comp_audition.get(track_id, generation);
        let requested = lane_index.and_then(|index| {
            self.project
                .take_lanes()
                .values()
                .filter(|lane| lane.track == track_id)
                .nth(index)
                .map(|lane| lane.id)
        });
        if requested == prev {
            return;
        }
        if let Some(lane) = requested {
            if let Err(reason) = self.comp_audition_edits(track_id, lane) {
                self.warn(reason.to_owned());
                return;
            }
        }
        self.comp_audition.set(track_id, generation, requested);
        let mut changes = ChangeSet::default();
        changes.tracks.insert(track_id);
        self.publish_playback_project(&changes);
    }

    /// Returns the currently solo-auditioned take lane index for `track_id`, if any.
    pub fn audition_take_lane(&self, track_id: TrackId) -> Option<usize> {
        if !self.is_open() {
            return None;
        }
        let id = self.comp_audition.get(track_id, self.generation())?;
        self.project
            .take_lanes()
            .values()
            .filter(|lane| lane.track == track_id)
            .position(|lane| lane.id == id)
    }

    pub fn take_lane_span(&self, track_id: TrackId, lane_index: usize) -> Option<(Tick, Tick)> {
        if !self.is_open() {
            return None;
        }
        let lanes = self.take_lanes(track_id);
        let clip_id = resolve_take_lane_clip(&self.project, lanes.get(lane_index)?)?;
        let clip = self.project.clips().get(&clip_id)?;
        let end = purloom_engine::playback_clip_end(&self.project, clip_id, None)?;
        Some((clip.start, end))
    }

    /// Returns the sorted half-open `[start, end)` comp segments across all take lanes on `track_id`.
    pub fn active_comp_segments(&self, track_id: TrackId) -> Vec<CompSegment> {
        if !self.is_open() {
            return Vec::new();
        }
        collect_comp_segments(&self.take_lanes(track_id))
    }

    /// Returns the segments that should play for `track_id`: the solo-auditioned take lane's full
    /// span when auditioning is active, or the active comp partition otherwise.
    pub fn effective_comp_segments(&self, track_id: TrackId) -> Vec<CompSegment> {
        if !self.is_open() {
            return Vec::new();
        }
        if let Some(lane_index) = self.audition_take_lane(track_id) {
            let lanes = self.take_lanes(track_id);
            if let Some(lane) = lanes.get(lane_index) {
                if let Some(clip_id) = resolve_take_lane_clip(&self.project, lane) {
                    let clip = self.project.clips().get(&clip_id);
                    if let (Some(clip), Some(end)) = (
                        clip,
                        purloom_engine::playback_clip_end(&self.project, clip_id, None),
                    ) {
                        return vec![CompSegment {
                            lane_index,
                            lane_id: lane.id,
                            clip_id,
                            start: clip.start,
                            end,
                        }];
                    }
                }
            }
        }
        self.active_comp_segments(track_id)
    }

    /// Returns the bar length in ticks at `tick` under the project's `MeterMap`.
    pub fn comp_bar_ticks_at(&self, tick: Tick) -> i64 {
        self.project.meter_map().meter_at(tick).bar().0
    }

    /// Returns the beat length in ticks at `tick` under the project's `MeterMap`.
    pub fn comp_beat_ticks_at(&self, tick: Tick) -> i64 {
        self.project.meter_map().meter_at(tick).beat().0
    }

    /// Converts an absolute timeline `tick` to 0-based bar index + beat offset using the
    /// project's `MeterMap` (never hardcoding 4x quarter-note bars).
    pub fn comp_tick_to_bar_beat(&self, tick: Tick) -> CompBarBeat {
        tick_to_comp_bar_beat(self.project.meter_map(), tick)
    }

    /// Converts a 0-based `(bar_index, beat_in_bar)` coordinate to an absolute `Tick` using the
    /// project's `MeterMap` (handling non-4/4 and mixed multi-bar meters).
    pub fn comp_bar_beat_to_tick(&self, bar_index: u32, beat_in_bar: f64) -> Tick {
        comp_bar_beat_to_tick_with_map(self.project.meter_map(), bar_index, beat_in_bar)
    }

    /// Converts a half-open 0-based bar range `[start_bar, end_bar)` to timeline ticks aligned
    /// with the project's `MeterMap`.
    pub fn comp_bar_range_to_ticks(&self, start_bar: f64, end_bar: f64) -> (Tick, Tick) {
        let s_bar = start_bar.max(0.0);
        let e_bar = end_bar.max(s_bar);
        let s_idx = s_bar.floor() as u32;
        let e_idx = e_bar.floor() as u32;
        let s_frac = s_bar - f64::from(s_idx);
        let e_frac = e_bar - f64::from(e_idx);
        let s_meter = self.comp_bar_beat_to_tick(s_idx, 0.0);
        let e_meter = self.comp_bar_beat_to_tick(e_idx, 0.0);
        let s_bar_ticks = self.comp_bar_ticks_at(s_meter) as f64;
        let e_bar_ticks = self.comp_bar_ticks_at(e_meter) as f64;
        let start_tick =
            Tick((s_meter.0 + (s_frac * s_bar_ticks).round() as i64).clamp(0, MAX_TIME));
        let end_tick =
            Tick((e_meter.0 + (e_frac * e_bar_ticks).round() as i64).clamp(start_tick.0, MAX_TIME));
        (start_tick, end_tick)
    }

    /// Returns meter-aligned bar and beat ruler marks across `[start_tick, end_tick]`.
    pub fn comp_ruler_marks(&self, start_tick: Tick, end_tick: Tick) -> Vec<CompRulerMark> {
        build_comp_ruler_marks(self.project.meter_map(), start_tick, end_tick)
    }

    /// Materializes the active comp partition into contiguous arrangement audio clips with
    /// frame-accurate `source_offset` and anti-click `ClipMixProps` fades at internal seams,
    /// clearing the temporary take lanes and backing take clips in one atomic undoable batch.
    pub fn flatten_comp_to_clips(
        &mut self,
        track_id: TrackId,
        crossfade_ticks: i64,
    ) -> Result<FlattenCompReport, CompingError> {
        let curve = self.comp_settings().curve;
        self.flatten_selected(
            track_id,
            crossfade_ticks,
            curve,
            CompOverlap::PreserveLayers,
        )
    }

    /// Repartitions overlapping plain takes using a named crossfade curve shape
    /// (`EqualPower`, `Linear`, or `SCurve`).
    pub fn flatten_comp_with_shape(
        &mut self,
        track_id: TrackId,
        crossfade_ticks: i64,
        curve: CompCrossfadeCurve,
    ) -> Result<FlattenCompReport, CompingError> {
        self.flatten_comp_with_curve(track_id, crossfade_ticks, curve.to_curve_f32())
    }

    pub fn commit_comp_to_new_clip(
        &mut self,
        track_id: TrackId,
        crossfade_ticks: i64,
        curve: f32,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        match self.flatten_selected(
            track_id,
            crossfade_ticks,
            curve,
            CompOverlap::PreserveLayers,
        ) {
            Ok(report) => Applied {
                changed: true,
                changes: ChangeSet {
                    global: true,
                    tracks: BTreeSet::from([track_id]),
                    created: report.clips.iter().map(|c| c.clip_id.0).collect(),
                    ..ChangeSet::default()
                },
                ..Applied::default()
            },
            Err(err) => Applied::failed(&err),
        }
    }

    pub fn prune_unused_take_lanes(&mut self, track_id: TrackId) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if self.project.track(track_id).is_none() {
            return Applied::failed(&CompingError::MissingTrack(track_id));
        }
        let lanes = self.take_lanes(track_id);
        let used_clips: BTreeSet<ClipId> = lanes
            .iter()
            .filter(|lane| !lane.active_ranges.is_empty())
            .flat_map(take_clip_ids)
            .collect();
        let mut lane_commands = Vec::new();
        let mut clip_commands = Vec::new();
        let mut removed_clips = BTreeSet::new();
        for lane in &lanes {
            if !lane.active_ranges.is_empty() {
                continue;
            }
            lane_commands.push(Command::RemoveTakeLane { id: lane.id });
            if let Some(clip_id) = lane.source_clip {
                if !used_clips.contains(&clip_id)
                    && self.project.clips().contains_key(&clip_id)
                    && removed_clips.insert(clip_id)
                {
                    clip_commands.push(Command::RemoveClip { id: clip_id });
                }
            }
        }
        let mut commands = lane_commands;
        commands.extend(clip_commands);
        if commands.is_empty() {
            return Applied::default();
        }
        self.commit_without_take_audition(track_id, Command::Batch(commands))
    }

    pub fn trim_comp_range(&mut self, lane_id: LaneId, start: Tick, end: Tick) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if start >= end || start.0 < 0 || end.0 > MAX_TIME {
            return Applied::failed(&CompingError::InvalidCompRange { start, end });
        }
        let Some(lane) = self.project.take_lanes().get(&lane_id).cloned() else {
            return Applied::failed(&purloom_core::Error::MissingLane(lane_id));
        };
        let trimmed = subtract_range(&lane.active_ranges, start, end);
        if trimmed == lane.active_ranges {
            return Applied::default();
        }
        self.commit(Command::SetCompRegion {
            take_lane: lane_id,
            active_ranges: trimmed,
        })
    }

    /// Repartitions overlapping plain takes using a numeric fade curvature `[-1.0, 1.0]`.
    pub fn flatten_comp_with_curve(
        &mut self,
        track_id: TrackId,
        crossfade_ticks: i64,
        crossfade_curve: f32,
    ) -> Result<FlattenCompReport, CompingError> {
        self.flatten_selected(
            track_id,
            crossfade_ticks,
            crossfade_curve,
            CompOverlap::Repartition,
        )
    }

    fn flatten_selected(
        &mut self,
        track_id: TrackId,
        crossfade_ticks: i64,
        crossfade_curve: f32,
        overlap: CompOverlap,
    ) -> Result<FlattenCompReport, CompingError> {
        let crossfade_curve = clamp_fade_curve(crossfade_curve);
        if !self.is_open() {
            return Err(CompingError::NoProject);
        }
        if self.project.track(track_id).is_none() {
            return Err(CompingError::MissingTrack(track_id));
        }
        if !(0..=MAX_TIME).contains(&crossfade_ticks) {
            return Err(CompingError::InvalidCrossfadeTicks(crossfade_ticks));
        }

        let lanes = self.take_lanes(track_id);
        if lanes.is_empty() {
            return Err(CompingError::NoTakeLanes(track_id));
        }

        let raw_segments = collect_comp_segments(&lanes);
        if raw_segments.is_empty() {
            return Err(CompingError::NoActiveCompSegments(track_id));
        }
        let repartition = phase::requires_repartition(&self.project, &raw_segments, overlap)?;
        let mut anchored = raw_segments
            .iter()
            .map(|seg| seg.clip_id)
            .filter(|&id| {
                self.project
                    .clip_warp_spec(id)
                    .is_some_and(|warp| !warp.pins.is_empty())
            })
            .collect::<BTreeSet<_>>();
        let segments = normalize_comp_segments(raw_segments);
        if segments.is_empty() {
            return Err(CompingError::NoActiveCompSegments(track_id));
        }

        let mut planned = Vec::with_capacity(segments.len());
        let tempo_map = self.project.tempo_map();
        for seg in &segments {
            let source_clip = self
                .project
                .clips()
                .get(&seg.clip_id)
                .copied()
                .ok_or(CompingError::MissingTakeClip(seg.clip_id))?;
            let asset = self
                .project
                .assets()
                .get(&source_clip.asset)
                .ok_or(CompingError::MissingAsset(source_clip.asset))?;
            let clip_end = self
                .project
                .clip_end(seg.clip_id)
                .ok_or(CompingError::MissingTakeClip(seg.clip_id))?;
            if seg.start < source_clip.start || seg.end > clip_end {
                return Err(CompingError::RangeOutsideTakeClip {
                    start: seg.start,
                    end: seg.end,
                    clip_start: source_clip.start,
                    clip_end,
                });
            }

            let rate_map = tempo_map
                .at_rate(asset.sample_rate)
                .map_err(|err| CompingError::CommitFailed(err.to_string()))?;
            let clip_start_frame = rate_map.frame_at(source_clip.start);
            let seg_start_frame = rate_map.frame_at(seg.start);
            let seg_end_frame = rate_map
                .frame_at(seg.end)
                .min(clip_start_frame.saturating_add(source_clip.source_frames));
            let delta_frames = seg_start_frame - clip_start_frame;
            let source_frames = seg_end_frame - seg_start_frame;
            if delta_frames < 0 || source_frames <= 0 {
                return Err(CompingError::InvalidCompRange {
                    start: seg.start,
                    end: seg.end,
                });
            }

            let source_offset = source_clip.source_offset.checked_add(delta_frames).ok_or(
                CompingError::InvalidCompRange {
                    start: seg.start,
                    end: seg.end,
                },
            )?;
            let source_end =
                source_offset
                    .checked_add(source_frames)
                    .ok_or(CompingError::AssetTooShort {
                        required_frames: i64::MAX,
                        available_frames: asset.frames,
                    })?;
            let clip_source_end = source_clip
                .source_offset
                .saturating_add(source_clip.source_frames)
                .min(asset.frames);
            if source_end > clip_source_end {
                return Err(CompingError::AssetTooShort {
                    required_frames: source_end,
                    available_frames: clip_source_end,
                });
            }

            let mut mix_props = self
                .project
                .clip_mix_props(seg.clip_id)
                .copied()
                .unwrap_or_default();
            mix_props.fade_in_ticks = Tick::ZERO;
            mix_props.fade_out_ticks = Tick::ZERO;

            planned.push(PlannedClip {
                source: seg.clip_id,
                source_lane_index: seg.lane_index,
                asset_id: source_clip.asset,
                sample_rate: asset.sample_rate,
                clip_start: source_clip.start,
                clip_end,
                clip_source_offset: source_clip.source_offset,
                clip_source_end,
                orig_start: seg.start,
                orig_end: seg.end,
                start: seg.start,
                end: seg.end,
                source_offset,
                source_frames,
                mix_props,
            });
        }

        let check_joins = repartition
            || phase::align(
                &self.project,
                self.audio().and_then(|status| status.rate),
                crossfade_ticks,
                &segments,
                &mut planned,
            )?;

        // Extend abutting internal seams by half the crossfade duration (clamped to available
        // source audio handles and interior fade budgets) so adjacent flattened clips overlap and
        // crossfade smoothly instead of dipping to silence at the seam.
        if crossfade_ticks > 0 && planned.len() >= 2 {
            let n = planned.len();
            let mut has_left_seam = vec![false; n];
            let mut has_right_seam = vec![false; n];
            for i in 0..(n - 1) {
                if planned[i].orig_end == planned[i + 1].orig_start
                    && !planned[i].mix_props.muted
                    && !planned[i + 1].mix_props.muted
                {
                    has_right_seam[i] = true;
                    has_left_seam[i + 1] = true;
                }
            }
            let interior_budget: Vec<i64> = (0..n)
                .map(|idx| {
                    let len = planned[idx].orig_end.0 - planned[idx].orig_start.0;
                    if has_left_seam[idx] && has_right_seam[idx] {
                        len / 2
                    } else {
                        len
                    }
                })
                .collect();
            let half_right = crossfade_ticks / 2;
            let half_left = crossfade_ticks - half_right;

            for i in 0..(n - 1) {
                if !has_right_seam[i] {
                    continue;
                }
                let left_rate = tempo_map
                    .at_rate(planned[i].sample_rate)
                    .map_err(|err| CompingError::CommitFailed(err.to_string()))?;
                let right_rate = tempo_map
                    .at_rate(planned[i + 1].sample_rate)
                    .map_err(|err| CompingError::CommitFailed(err.to_string()))?;

                let ext_right = max_right_extension_ticks(
                    &left_rate,
                    &planned[i],
                    half_right.min(interior_budget[i + 1]),
                );
                let ext_left = max_left_extension_ticks(
                    &right_rate,
                    &planned[i + 1],
                    half_left.min(interior_budget[i]),
                );

                let overlap = ext_left + ext_right;
                if overlap > 0 {
                    planned[i].end = Tick(planned[i].orig_end.0 + ext_right);
                    planned[i + 1].start = Tick(planned[i + 1].orig_start.0 - ext_left);
                    planned[i].mix_props.fade_out_ticks = Tick(overlap);
                    planned[i].mix_props.fade_out_curve = crossfade_curve;
                    planned[i + 1].mix_props.fade_in_ticks = Tick(overlap);
                    planned[i + 1].mix_props.fade_in_curve = crossfade_curve;
                } else {
                    let fade = crossfade_ticks
                        .min(interior_budget[i])
                        .min(interior_budget[i + 1]);
                    if fade > 0 {
                        planned[i].mix_props.fade_out_ticks = Tick(fade);
                        planned[i].mix_props.fade_out_curve = crossfade_curve;
                        planned[i + 1].mix_props.fade_in_ticks = Tick(fade);
                        planned[i + 1].mix_props.fade_in_curve = crossfade_curve;
                    }
                }
            }

            for item in &mut planned {
                if item.start == item.orig_start && item.end == item.orig_end {
                    continue;
                }
                let rate_map = tempo_map
                    .at_rate(item.sample_rate)
                    .map_err(|err| CompingError::CommitFailed(err.to_string()))?;
                let clip_start_frame = rate_map.frame_at(item.clip_start);
                let start_frame = rate_map.frame_at(item.start);
                let end_frame = rate_map
                    .frame_at(item.end)
                    .min(item.source_end_frame(clip_start_frame));
                let delta_frames = start_frame - clip_start_frame;
                let source_frames = end_frame - start_frame;
                if delta_frames < 0 || source_frames <= 0 {
                    return Err(CompingError::InvalidCompRange {
                        start: item.start,
                        end: item.end,
                    });
                }
                let source_offset = item.clip_source_offset.checked_add(delta_frames).ok_or(
                    CompingError::InvalidCompRange {
                        start: item.start,
                        end: item.end,
                    },
                )?;
                let source_end = source_offset.checked_add(source_frames).ok_or(
                    CompingError::AssetTooShort {
                        required_frames: i64::MAX,
                        available_frames: item.clip_source_end,
                    },
                )?;
                if source_end > item.clip_source_end {
                    return Err(CompingError::AssetTooShort {
                        required_frames: source_end,
                        available_frames: item.clip_source_end,
                    });
                }
                item.source_offset = source_offset;
                item.source_frames = source_frames;
            }

            for item in &mut planned {
                let span_ticks = (item.end.0 - item.start.0).max(0);
                let fade_in = item.mix_props.fade_in_ticks.0.max(0);
                let fade_out = item.mix_props.fade_out_ticks.0.max(0);
                let fade_sum = fade_in.saturating_add(fade_out);
                if fade_sum > span_ticks && fade_sum > 0 {
                    let excess = fade_sum - span_ticks;
                    let trim_in = (fade_in.saturating_mul(excess)) / fade_sum;
                    let trim_out = excess - trim_in;
                    item.mix_props.fade_in_ticks = Tick((fade_in - trim_in).max(0));
                    item.mix_props.fade_out_ticks = Tick((fade_out - trim_out).max(0));
                }
            }
        }

        let removed_lanes: Vec<LaneId> = lanes.iter().map(|lane| lane.id).collect();
        let take_clip_set: BTreeSet<_> = lanes
            .iter()
            .flat_map(take_clip_ids)
            .filter(|id| self.project.clips().contains_key(id))
            .collect();
        let removed_take_clips: Vec<ClipId> = take_clip_set.into_iter().collect();

        // RemoveTakeLane and RemoveClip do not advance Project::next_id; each AddClip advances it by 1.
        let mut predicted_id = self.project.next_id();
        let mut commands =
            Vec::with_capacity(removed_lanes.len() + removed_take_clips.len() + planned.len() * 2);

        for &lane_id in &removed_lanes {
            commands.push(Command::RemoveTakeLane { id: lane_id });
        }
        for &clip_id in &removed_take_clips {
            commands.push(Command::RemoveClip { id: clip_id });
        }

        let pin_loss =
            || CompingError::CommitFailed("分轨未改。请整段保留带 Warp 锚点的录音。".into());
        let mut clips = Vec::with_capacity(planned.len());
        for item in planned {
            let new_clip_id = ClipId(predicted_id);
            predicted_id = predicted_id
                .checked_add(1)
                .ok_or_else(|| CompingError::CommitFailed("project id exhausted".to_owned()))?;
            commands.push(Command::AddClip {
                track: track_id,
                asset: item.asset_id,
                start: item.start,
                source_offset: item.source_offset,
                source_frames: item.source_frames,
            });
            if !item.mix_props.is_default() {
                commands.push(Command::SetClipMixProps {
                    clip: new_clip_id,
                    props: Some(item.mix_props),
                });
            }
            if let Some(color) = self.project.clip_color(item.source) {
                commands.push(Command::SetClipColor {
                    clip: new_clip_id,
                    color: Some(color),
                });
            }
            if let Some(warp) = self
                .project
                .clip_warp_spec(item.source)
                .filter(|w| !w.pins.is_empty())
            {
                if !anchored.remove(&item.source)
                    || item.start != item.clip_start
                    || item.source_offset != item.clip_source_offset
                    || item.source_frames != item.clip_source_end - item.clip_source_offset
                {
                    return Err(pin_loss());
                }
                commands.push(Command::SetClipWarpSpec {
                    clip: new_clip_id,
                    warp: Some(warp.clone()),
                });
            }
            clips.push(FlattenedCompClip {
                clip_id: new_clip_id,
                source_lane_index: item.source_lane_index,
                asset_id: item.asset_id,
                start: item.start,
                end: item.end,
                source_offset: item.source_offset,
                source_frames: item.source_frames,
                fade_in_ticks: item.mix_props.fade_in_ticks,
                fade_out_ticks: item.mix_props.fade_out_ticks,
            });
        }

        if !anchored.is_empty() {
            return Err(pin_loss());
        }
        let batch = Command::Batch(commands);
        if check_joins {
            phase::check_joins(&self.project, track_id, &batch, &clips)?;
        }
        let applied = self.commit_without_take_audition(track_id, batch);
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "failed to commit flatten comp batch".to_owned());
            return Err(CompingError::CommitFailed(reason));
        }

        Ok(FlattenCompReport {
            track_id,
            removed_lanes,
            removed_take_clips,
            clips,
        })
    }

    pub(super) fn take_lane_source_clip(&self, lane_id: LaneId) -> Option<ClipId> {
        let lane = self.project.take_lanes().get(&lane_id)?;
        resolve_take_lane_clip(&self.project, lane)
    }
}

fn collect_comp_segments(lanes: &[TakeLane]) -> Vec<CompSegment> {
    let mut segments = Vec::new();
    for (lane_index, lane) in lanes.iter().enumerate() {
        for &(start, end, clip_id) in &lane.active_ranges {
            segments.push(CompSegment {
                lane_index,
                lane_id: lane.id,
                clip_id,
                start,
                end,
            });
        }
    }
    segments.sort_by_key(|seg| (seg.start, seg.end, seg.lane_index));
    segments
}

fn subtract_range(
    ranges: &[(Tick, Tick, ClipId)],
    cut_start: Tick,
    cut_end: Tick,
) -> Vec<(Tick, Tick, ClipId)> {
    let mut out = Vec::with_capacity(ranges.len() + 1);
    for &(start, end, clip_id) in ranges {
        if end <= cut_start || start >= cut_end {
            out.push((start, end, clip_id));
            continue;
        }
        if start < cut_start {
            out.push((start, cut_start, clip_id));
        }
        if end > cut_end {
            out.push((cut_end, end, clip_id));
        }
    }
    out
}

fn insert_and_coalesce_range(
    mut ranges: Vec<(Tick, Tick, ClipId)>,
    start: Tick,
    end: Tick,
    clip_id: ClipId,
) -> Vec<(Tick, Tick, ClipId)> {
    ranges.push((start, end, clip_id));
    ranges.sort_by_key(|&(s, e, _)| (s, e));
    let mut merged: Vec<(Tick, Tick, ClipId)> = Vec::with_capacity(ranges.len());
    for (s, e, cid) in ranges {
        if let Some(last) = merged.last_mut() {
            if last.1 == s && last.2 == cid {
                last.1 = e;
                continue;
            }
        }
        merged.push((s, e, cid));
    }
    merged
}

fn coalesce_adjacent_same_clip(segments: Vec<CompSegment>) -> Vec<CompSegment> {
    let mut merged: Vec<CompSegment> = Vec::with_capacity(segments.len());
    for seg in segments {
        if let Some(last) = merged.last_mut() {
            if last.end == seg.start && last.clip_id == seg.clip_id {
                last.end = seg.end;
                continue;
            }
        }
        merged.push(seg);
    }
    merged
}

/// Resolves any pre-existing overlapping active comp ranges across take lanes into a contiguous,
/// pairwise-disjoint sorted partition without dropping or double-counting overlapping spans.
fn normalize_comp_segments(mut raw: Vec<CompSegment>) -> Vec<CompSegment> {
    raw.retain(|seg| seg.start < seg.end);
    raw.sort_by_key(|seg| (seg.start, seg.lane_index, seg.end));
    let mut resolved: Vec<CompSegment> = Vec::with_capacity(raw.len());
    for seg in raw {
        let mut next = Vec::with_capacity(resolved.len() + 2);
        for existing in resolved {
            if existing.end <= seg.start || existing.start >= seg.end {
                next.push(existing);
                continue;
            }
            if existing.start < seg.start {
                next.push(CompSegment {
                    end: seg.start,
                    ..existing
                });
            }
            if existing.end > seg.end {
                next.push(CompSegment {
                    start: seg.end,
                    ..existing
                });
            }
        }
        next.push(seg);
        next.sort_by_key(|s| (s.start, s.end, s.lane_index));
        resolved = coalesce_adjacent_same_clip(next);
    }
    resolved
}

fn tick_to_comp_bar_beat(meter_map: &MeterMap, tick: Tick) -> CompBarBeat {
    let target = tick.0.max(0);
    let entries = meter_map.entries();
    let mut cur_tick: i64 = 0;
    let mut bar_offset: u32 = 0;

    for (idx, &(_, meter)) in entries.iter().enumerate() {
        let seg_end = entries
            .get(idx + 1)
            .map_or(MAX_TIME, |&(next_tick, _)| next_tick.0);
        let bar_len = meter.bar().0.max(1);
        let beat_len = meter.beat().0.max(1);

        if idx + 1 == entries.len() || target < seg_end {
            let local_ticks = (target - cur_tick).max(0);
            let local_bars = (local_ticks / bar_len) as u32;
            let rem_ticks = local_ticks % bar_len;
            return CompBarBeat {
                bar_index: bar_offset.saturating_add(local_bars),
                beat_in_bar: rem_ticks as f64 / beat_len as f64,
                meter,
            };
        }

        let seg_span = (seg_end - cur_tick).max(0);
        let bars_in_seg = ((seg_span + bar_len - 1) / bar_len) as u32;
        bar_offset = bar_offset.saturating_add(bars_in_seg);
        cur_tick = seg_end;
    }

    let fallback_meter = Meter::COMMON;
    CompBarBeat {
        bar_index: 0,
        beat_in_bar: target as f64 / fallback_meter.beat().0.max(1) as f64,
        meter: fallback_meter,
    }
}

fn comp_bar_beat_to_tick_with_map(meter_map: &MeterMap, bar_index: u32, beat_in_bar: f64) -> Tick {
    let entries = meter_map.entries();
    let beat_clamped = if beat_in_bar.is_finite() {
        beat_in_bar.max(0.0)
    } else {
        0.0
    };
    let mut cur_tick: i64 = 0;
    let mut remaining_bars = bar_index;

    for (idx, &(_, meter)) in entries.iter().enumerate() {
        let seg_end = entries
            .get(idx + 1)
            .map_or(MAX_TIME, |&(next_tick, _)| next_tick.0);
        let bar_len = meter.bar().0.max(1);
        let beat_len = meter.beat().0.max(1);
        let seg_span = (seg_end - cur_tick).max(0);
        let bars_in_seg = ((seg_span + bar_len - 1) / bar_len) as u32;

        if idx + 1 == entries.len() || remaining_bars < bars_in_seg {
            let bar_start =
                cur_tick.saturating_add(i64::from(remaining_bars).saturating_mul(bar_len));
            let beat_ticks = (beat_clamped * beat_len as f64).round() as i64;
            return Tick(bar_start.saturating_add(beat_ticks).clamp(0, MAX_TIME));
        }

        remaining_bars -= bars_in_seg;
        cur_tick = seg_end;
    }

    Tick(0)
}

fn build_comp_ruler_marks(
    meter_map: &MeterMap,
    start_tick: Tick,
    end_tick: Tick,
) -> Vec<CompRulerMark> {
    let min_t = start_tick.0.max(0);
    let max_t = end_tick.0.max(min_t);
    let entries = meter_map.entries();
    let mut marks = Vec::new();
    let mut cur_tick: i64 = 0;
    let mut bar_offset: u32 = 0;

    for (idx, &(_, meter)) in entries.iter().enumerate() {
        let seg_end = entries
            .get(idx + 1)
            .map_or(MAX_TIME, |&(next_tick, _)| next_tick.0);
        let bar_len = meter.bar().0.max(1);
        let beat_len = meter.beat().0.max(1);
        let seg_span = (seg_end - cur_tick).max(0);
        let bars_in_seg = ((seg_span + bar_len - 1) / bar_len) as u32;

        let seg_visible_end = seg_end.min(max_t);
        if seg_visible_end >= min_t && cur_tick <= max_t {
            let first_local_bar = if min_t > cur_tick {
                ((min_t - cur_tick) / bar_len) as u32
            } else {
                0
            };
            let max_local_bar = ((seg_visible_end - cur_tick) / bar_len) as u32;
            let limit_bar = if idx + 1 == entries.len() {
                max_local_bar
            } else {
                max_local_bar.min(bars_in_seg.saturating_sub(1))
            };
            for local_bar in first_local_bar..=limit_bar {
                let bar_tick =
                    cur_tick.saturating_add(i64::from(local_bar).saturating_mul(bar_len));
                if bar_tick >= seg_end && idx + 1 < entries.len() {
                    break;
                }
                let abs_bar = bar_offset.saturating_add(local_bar);
                for beat_idx in 0..u32::from(meter.numerator().max(1)) {
                    let tick =
                        bar_tick.saturating_add(i64::from(beat_idx).saturating_mul(beat_len));
                    if tick > max_t || (tick >= seg_end && idx + 1 < entries.len()) {
                        break;
                    }
                    if tick >= min_t {
                        marks.push(CompRulerMark {
                            tick: Tick(tick),
                            bar_index: abs_bar,
                            beat_index: beat_idx,
                            is_bar: beat_idx == 0,
                            meter,
                        });
                    }
                }
            }
        }

        bar_offset = bar_offset.saturating_add(bars_in_seg);
        cur_tick = seg_end;
        if cur_tick > max_t {
            break;
        }
    }

    marks
}

fn take_clip_ids(lane: &TakeLane) -> impl Iterator<Item = ClipId> + '_ {
    lane.source_clip
        .into_iter()
        .chain(lane.active_ranges.iter().map(|&(_, _, id)| id))
}

fn resolve_take_lane_clip(project: &Project, lane: &TakeLane) -> Option<ClipId> {
    take_clip_ids(lane).find(|id| {
        project
            .clips()
            .get(id)
            .is_some_and(|clip| clip.track == lane.track)
    })
}

struct PlannedClip {
    source: ClipId,
    source_lane_index: usize,
    asset_id: AssetId,
    sample_rate: u32,
    clip_start: Tick,
    clip_end: Tick,
    clip_source_offset: i64,
    clip_source_end: i64,
    orig_start: Tick,
    orig_end: Tick,
    start: Tick,
    end: Tick,
    source_offset: i64,
    source_frames: i64,
    mix_props: ClipMixProps,
}

impl PlannedClip {
    fn source_end_frame(&self, clip_start_frame: i64) -> i64 {
        clip_start_frame
            .saturating_add(self.clip_source_end.saturating_sub(self.clip_source_offset))
    }
}

fn max_right_extension_ticks(rate_map: &RateMap, clip: &PlannedClip, wanted_ticks: i64) -> i64 {
    let max_ticks = wanted_ticks
        .min((clip.clip_end.0 - clip.orig_end.0).max(0))
        .min((MAX_TIME - clip.orig_end.0).max(0))
        .max(0);
    if max_ticks == 0 {
        return 0;
    }
    let clip_start_frame = rate_map.frame_at(clip.clip_start);
    let max_timeline_frame = clip.source_end_frame(clip_start_frame);
    let frame_capped_end = rate_map.tick_at(max_timeline_frame);
    let mut ext = max_ticks.min((frame_capped_end.0 - clip.orig_end.0).max(0));
    while ext > 0 && rate_map.frame_at(Tick(clip.orig_end.0 + ext)) > max_timeline_frame {
        ext -= 1;
    }
    ext
}

fn max_left_extension_ticks(rate_map: &RateMap, clip: &PlannedClip, wanted_ticks: i64) -> i64 {
    let max_ticks = wanted_ticks
        .min((clip.orig_start.0 - clip.clip_start.0).max(0))
        .min(clip.orig_start.0.max(0))
        .max(0);
    if max_ticks == 0 {
        return 0;
    }
    let clip_start_frame = rate_map.frame_at(clip.clip_start);
    let mut ext = max_ticks;
    while ext > 0 {
        let candidate_start = Tick(clip.orig_start.0 - ext);
        let delta = rate_map.frame_at(candidate_start) - clip_start_frame;
        if delta >= 0
            && clip
                .clip_source_offset
                .checked_add(delta)
                .is_some_and(|off| off >= 0)
        {
            return ext;
        }
        ext -= 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_core::{
        validate_project, AssetId, ClipId, Command, CompSettings, LaneId, Meter, MeterMap, Project,
        Tick, TrackId, PPQ,
    };

    use super::{CompCrossfadeCurve, Studio};
    use crate::studio::Services;

    const SAMPLE_RATE: u32 = 48_000;
    const BAR_TICKS: i64 = PPQ * 4;
    const BAR_FRAMES: i64 = 96_000;

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(label: &str) -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "purloom-comping-unit-{label}-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn studio_with_track(dir: &ScratchDir) -> (Studio, TrackId) {
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            dir.0.clone(),
            Services::headless(),
        );
        let applied = studio.commit(Command::AddTrack {
            name: "Vox".to_owned(),
        });
        assert!(applied.changed);
        (studio, TrackId(applied.changes.created[0]))
    }

    fn add_asset(studio: &mut Studio, rel_path: &str, hash_char: char, frames: i64) -> AssetId {
        let applied = studio.commit(Command::AddAsset {
            rel_path: rel_path.to_owned(),
            content_hash: hash_char.to_string().repeat(64),
            channels: 2,
            sample_rate: SAMPLE_RATE,
            frames,
        });
        assert!(applied.changed);
        AssetId(applied.changes.created[0])
    }

    #[test]
    fn mute_audio_clip_cannot_let_neighbors_cross_its_boundaries_when_flattening_takes() {
        let dir = ScratchDir::new("mute-take");
        let (mut studio, track) = studio_with_track(&dir);
        let asset = add_asset(&mut studio, "audio/takes.wav", 'a', BAR_FRAMES * 3);
        let takes = studio
            .split_recording_into_take_lanes(track, asset, Tick(0), Tick(BAR_TICKS), BAR_TICKS * 3)
            .unwrap();
        studio
            .swipe_comp_range(track, 0, Tick(0), Tick(PPQ))
            .unwrap();
        studio
            .swipe_comp_range(track, 1, Tick(PPQ), Tick(3 * PPQ))
            .unwrap();
        let silent_take = takes.passes[1].clip_id;
        let mix = purloom_core::ClipMixProps {
            muted: true,
            gain_db: -5.0,
            ..Default::default()
        };
        assert!(studio.set_clip_mix_props(silent_take, Some(mix)).changed);
        let report = studio.flatten_comp_to_clips(track, 48).unwrap();
        assert_eq!(report.clips.len(), 3);
        for (i, flat) in report.clips.iter().enumerate() {
            assert_eq!(
                (flat.start, flat.end),
                match i {
                    0 => (Tick(0), Tick(PPQ)),
                    1 => (Tick(PPQ), Tick(PPQ * 3)),
                    _ => (Tick(PPQ * 3), Tick(PPQ * 4)),
                }
            );
            assert_eq!(
                (flat.fade_in_ticks, flat.fade_out_ticks),
                (Tick(0), Tick(0))
            );
            assert_eq!(
                studio.clip_mix_props(flat.clip_id),
                if i == 1 { mix } else { Default::default() }
            );
        }
        assert!(studio.undo().changed);
        assert_eq!(studio.clip_mix_props(silent_take), mix);
        assert!(studio.redo().changed);
        assert_eq!(studio.clip_mix_props(report.clips[1].clip_id), mix);
        validate_project(studio.project()).unwrap();
    }

    #[test]
    fn flatten_comp_overlaps_seams_by_half_crossfade_with_handles() {
        let dir = ScratchDir::new("overlap");
        let (mut studio, track) = studio_with_track(&dir);
        let asset = add_asset(&mut studio, "audio/takes.wav", 'a', BAR_FRAMES * 3);

        studio
            .split_recording_into_take_lanes(track, asset, Tick(0), Tick(BAR_TICKS), BAR_TICKS * 3)
            .expect("3-pass split");
        studio
            .swipe_comp_range(track, 0, Tick(0), Tick(PPQ))
            .expect("swipe lane 0");
        studio
            .swipe_comp_range(track, 1, Tick(PPQ), Tick(PPQ * 3))
            .expect("swipe lane 1");

        // Equal-power-like curve (0.4 -> sqrt(t)).
        assert!(
            studio
                .set_comp_settings(CompSettings {
                    curve: 0.4,
                    ..CompSettings::default()
                })
                .changed
        );

        let report = studio
            .flatten_comp_to_clips(track, 48)
            .expect("flatten should succeed");
        assert_eq!(report.clips.len(), 3);

        let beat_frames = BAR_FRAMES / 4; // 24_000 frames per beat (25 frames/tick)
        let half_frames = 24 * 25; // 600 frames
        let expected = [
            (
                0,
                Tick(0),
                Tick(PPQ + 24),
                0,
                beat_frames + half_frames,
                Tick(0),
                Tick(48),
            ),
            (
                1,
                Tick(PPQ - 24),
                Tick(PPQ * 3 + 24),
                BAR_FRAMES + beat_frames - half_frames,
                beat_frames * 2 + half_frames * 2,
                Tick(48),
                Tick(48),
            ),
            (
                2,
                Tick(PPQ * 3 - 24),
                Tick(PPQ * 4),
                BAR_FRAMES * 2 + beat_frames * 3 - half_frames,
                beat_frames + half_frames,
                Tick(48),
                Tick(0),
            ),
        ];

        for (flat, (lane_idx, start, end, offset, frames, fade_in, fade_out)) in
            report.clips.iter().zip(expected)
        {
            assert_eq!(flat.source_lane_index, lane_idx);
            assert_eq!(flat.start, start);
            assert_eq!(flat.end, end);
            assert_eq!(flat.source_offset, offset);
            assert_eq!(flat.source_frames, frames);
            assert_eq!(flat.fade_in_ticks, fade_in);
            assert_eq!(flat.fade_out_ticks, fade_out);
            assert_eq!(studio.project().clip_end(flat.clip_id), Some(end));

            let mix = studio
                .project()
                .clip_mix_props(flat.clip_id)
                .expect("flattened clip must carry ClipMixProps");
            if fade_in.0 > 0 {
                assert!((mix.fade_in_curve - 0.4).abs() < 1e-6);
            }
            if fade_out.0 > 0 {
                assert!((mix.fade_out_curve - 0.4).abs() < 1e-6);
            }
        }

        // Adjacent clips truly overlap over the full crossfade span.
        assert_eq!(report.clips[0].end.0 - report.clips[1].start.0, 48);
        assert_eq!(report.clips[1].end.0 - report.clips[2].start.0, 48);

        validate_project(studio.project()).expect("flattened overlapping clips must validate");
        assert!(studio.undo().changed);
        assert_eq!(studio.take_lanes(track).len(), 3);
    }

    #[test]
    fn flatten_comp_clamps_overlap_to_available_source_handles() {
        let dir = ScratchDir::new("clamped-handles");
        let (mut studio, track) = studio_with_track(&dir);
        let beat_frames = BAR_FRAMES / 4; // 24_000 frames = PPQ (960) ticks
        let ten_tick_frames = 10 * 25; // 250 frames

        // Take A has only 10 ticks of right handle past PPQ; Take B has 0 left handle before PPQ.
        let asset_a = add_asset(
            &mut studio,
            "audio/a.wav",
            'a',
            beat_frames + ten_tick_frames,
        );
        let asset_b = add_asset(&mut studio, "audio/b.wav", 'b', beat_frames);
        let clip_a = ClipId(
            studio
                .commit(Command::AddClip {
                    track,
                    asset: asset_a,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: beat_frames + ten_tick_frames,
                })
                .changes
                .created[0],
        );
        let clip_b = ClipId(
            studio
                .commit(Command::AddClip {
                    track,
                    asset: asset_b,
                    start: Tick(PPQ),
                    source_offset: 0,
                    source_frames: beat_frames,
                })
                .changes
                .created[0],
        );
        let lane_a = LaneId(
            studio
                .commit(Command::AddTakeLane {
                    track,
                    name: "Take 1".to_owned(),
                })
                .changes
                .created[0],
        );
        let lane_b = LaneId(
            studio
                .commit(Command::AddTakeLane {
                    track,
                    name: "Take 2".to_owned(),
                })
                .changes
                .created[0],
        );
        studio.commit(Command::SetTakeLaneSourceClip {
            id: lane_a,
            source_clip: Some(clip_a),
        });
        studio.commit(Command::SetTakeLaneSourceClip {
            id: lane_b,
            source_clip: Some(clip_b),
        });
        studio.commit(Command::SetCompRegion {
            take_lane: lane_a,
            active_ranges: vec![(Tick(0), Tick(PPQ), clip_a)],
        });
        studio.commit(Command::SetCompRegion {
            take_lane: lane_b,
            active_ranges: vec![(Tick(PPQ), Tick(PPQ * 2), clip_b)],
        });

        let report = studio
            .flatten_comp_to_clips(track, 48)
            .expect("flatten with clamped handles should succeed");
        assert_eq!(report.clips.len(), 2);
        assert_eq!(report.clips[0].start, Tick(0));
        assert_eq!(report.clips[0].end, Tick(PPQ + 10));
        assert_eq!(report.clips[0].source_frames, beat_frames + ten_tick_frames);
        assert_eq!(report.clips[0].fade_out_ticks, Tick(10));
        assert_eq!(report.clips[1].start, Tick(PPQ));
        assert_eq!(report.clips[1].end, Tick(PPQ * 2));
        assert_eq!(report.clips[1].source_offset, 0);
        assert_eq!(report.clips[1].source_frames, beat_frames);
        assert_eq!(report.clips[1].fade_in_ticks, Tick(10));
        validate_project(studio.project()).expect("clamped overlap project must validate");
    }

    #[test]
    fn flatten_comp_falls_back_cleanly_when_zero_handles_exist() {
        let dir = ScratchDir::new("zero-handles");
        let (mut studio, track) = studio_with_track(&dir);
        let beat_frames = BAR_FRAMES / 4;
        let asset_a = add_asset(&mut studio, "audio/z1.wav", 'c', beat_frames);
        let asset_b = add_asset(&mut studio, "audio/z2.wav", 'd', beat_frames);
        let clip_a = ClipId(
            studio
                .commit(Command::AddClip {
                    track,
                    asset: asset_a,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: beat_frames,
                })
                .changes
                .created[0],
        );
        let clip_b = ClipId(
            studio
                .commit(Command::AddClip {
                    track,
                    asset: asset_b,
                    start: Tick(PPQ),
                    source_offset: 0,
                    source_frames: beat_frames,
                })
                .changes
                .created[0],
        );
        let lane_a = LaneId(
            studio
                .commit(Command::AddTakeLane {
                    track,
                    name: "Take 1".to_owned(),
                })
                .changes
                .created[0],
        );
        let lane_b = LaneId(
            studio
                .commit(Command::AddTakeLane {
                    track,
                    name: "Take 2".to_owned(),
                })
                .changes
                .created[0],
        );
        studio.commit(Command::SetTakeLaneSourceClip {
            id: lane_a,
            source_clip: Some(clip_a),
        });
        studio.commit(Command::SetTakeLaneSourceClip {
            id: lane_b,
            source_clip: Some(clip_b),
        });
        studio.commit(Command::SetCompRegion {
            take_lane: lane_a,
            active_ranges: vec![(Tick(0), Tick(PPQ), clip_a)],
        });
        studio.commit(Command::SetCompRegion {
            take_lane: lane_b,
            active_ranges: vec![(Tick(PPQ), Tick(PPQ * 2), clip_b)],
        });

        let report = studio
            .flatten_comp_to_clips(track, 48)
            .expect("flatten with zero handles should fall back cleanly");
        assert_eq!(report.clips.len(), 2);
        assert_eq!(report.clips[0].end, Tick(PPQ));
        assert_eq!(report.clips[1].start, Tick(PPQ));
        assert_eq!(report.clips[0].fade_out_ticks, Tick(48));
        assert_eq!(report.clips[1].fade_in_ticks, Tick(48));
        validate_project(studio.project()).expect("zero-handle fallback must validate");
    }

    #[test]
    fn flatten_comp_normalizes_overlapping_and_nested_regions_without_dropping_or_double_counting()
    {
        let dir = ScratchDir::new("overlap-regions");
        let (mut studio, track) = studio_with_track(&dir);
        let asset_a = add_asset(&mut studio, "audio/ov_a.wav", 'e', BAR_FRAMES);
        let asset_b = add_asset(&mut studio, "audio/ov_b.wav", 'f', BAR_FRAMES);

        let clip_a = ClipId(
            studio
                .commit(Command::AddClip {
                    track,
                    asset: asset_a,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: BAR_FRAMES,
                })
                .changes
                .created[0],
        );
        let clip_b = ClipId(
            studio
                .commit(Command::AddClip {
                    track,
                    asset: asset_b,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: BAR_FRAMES,
                })
                .changes
                .created[0],
        );

        let lane_a = LaneId(
            studio
                .commit(Command::AddTakeLane {
                    track,
                    name: "Take A".to_owned(),
                })
                .changes
                .created[0],
        );
        let lane_b = LaneId(
            studio
                .commit(Command::AddTakeLane {
                    track,
                    name: "Take B".to_owned(),
                })
                .changes
                .created[0],
        );
        studio.commit(Command::SetTakeLaneSourceClip {
            id: lane_a,
            source_clip: Some(clip_a),
        });
        studio.commit(Command::SetTakeLaneSourceClip {
            id: lane_b,
            source_clip: Some(clip_b),
        });

        // Lane B overlaps inside Lane A (`[PPQ - 48, PPQ * 2)` inside `[0, PPQ * 3)`).
        studio.commit(Command::SetCompRegion {
            take_lane: lane_a,
            active_ranges: vec![(Tick(0), Tick(PPQ * 3), clip_a)],
        });
        studio.commit(Command::SetCompRegion {
            take_lane: lane_b,
            active_ranges: vec![(Tick(PPQ - 48), Tick(PPQ * 2), clip_b)],
        });

        let report = studio
            .flatten_comp_with_shape(track, 48, CompCrossfadeCurve::EqualPower)
            .expect("overlapping active ranges must flatten cleanly");
        assert_eq!(report.clips.len(), 3);
        assert_eq!(report.clips[0].start, Tick(0));
        assert_eq!(report.clips[0].end, Tick(PPQ - 24));
        assert_eq!(report.clips[0].fade_out_ticks, Tick(48));

        assert_eq!(report.clips[1].start, Tick(PPQ - 72));
        assert_eq!(report.clips[1].end, Tick(PPQ * 2 + 24));
        assert_eq!(report.clips[1].fade_in_ticks, Tick(48));
        assert_eq!(report.clips[1].fade_out_ticks, Tick(48));

        assert_eq!(report.clips[2].start, Tick(PPQ * 2 - 24));
        assert_eq!(report.clips[2].end, Tick(PPQ * 3));
        assert_eq!(report.clips[2].fade_in_ticks, Tick(48));
        validate_project(studio.project()).expect("normalized overlap project must validate");
    }

    #[test]
    fn flatten_comp_with_shape_preserves_equal_power_linear_and_scurve() {
        for shape in [
            CompCrossfadeCurve::EqualPower,
            CompCrossfadeCurve::Linear,
            CompCrossfadeCurve::SCurve,
        ] {
            let dir = ScratchDir::new("shape");
            let (mut studio, track) = studio_with_track(&dir);
            let asset = add_asset(&mut studio, "audio/shape.wav", '1', BAR_FRAMES * 2);
            studio
                .split_recording_into_take_lanes(
                    track,
                    asset,
                    Tick(0),
                    Tick(BAR_TICKS),
                    BAR_TICKS * 2,
                )
                .expect("2-pass split");
            studio
                .swipe_comp_range(track, 0, Tick(0), Tick(PPQ * 2))
                .expect("swipe 0");
            studio
                .swipe_comp_range(track, 1, Tick(PPQ * 2), Tick(BAR_TICKS))
                .expect("swipe 1");

            let report = studio
                .flatten_comp_with_shape(track, 48, shape)
                .expect("shape flatten should succeed");
            assert_eq!(report.clips.len(), 2);

            let expected = shape.to_curve_f32();
            let left_mix = studio
                .project()
                .clip_mix_props(report.clips[0].clip_id)
                .expect("left mix props");
            let right_mix = studio
                .project()
                .clip_mix_props(report.clips[1].clip_id)
                .expect("right mix props");
            assert!((left_mix.fade_out_curve - expected).abs() < 1e-4);
            assert!((right_mix.fade_in_curve - expected).abs() < 1e-4);
            validate_project(studio.project()).expect("curve project must validate");
        }
    }

    #[test]
    fn flatten_comp_clamps_short_middle_region_fades_without_double_counting() {
        let dir = ScratchDir::new("short-mid");
        let (mut studio, track) = studio_with_track(&dir);
        let asset = add_asset(&mut studio, "audio/short.wav", '2', BAR_FRAMES * 3);
        studio
            .split_recording_into_take_lanes(track, asset, Tick(0), Tick(BAR_TICKS), BAR_TICKS * 3)
            .expect("3-pass split");
        studio
            .swipe_comp_range(track, 0, Tick(0), Tick(PPQ))
            .expect("swipe 0");
        studio
            .swipe_comp_range(track, 1, Tick(PPQ), Tick(PPQ + 31))
            .expect("short middle swipe");
        studio
            .swipe_comp_range(track, 2, Tick(PPQ + 31), Tick(PPQ * 2))
            .expect("swipe 2");

        let report = studio
            .flatten_comp_with_shape(track, 96, CompCrossfadeCurve::SCurve)
            .expect("short middle flatten must succeed");
        assert_eq!(report.clips.len(), 3);
        for clip in &report.clips {
            let span = clip.end.0 - clip.start.0;
            assert!(
                clip.fade_in_ticks.0 + clip.fade_out_ticks.0 <= span,
                "fade_in ({}) + fade_out ({}) must not exceed clip span ({span})",
                clip.fade_in_ticks.0,
                clip.fade_out_ticks.0
            );
        }
        validate_project(studio.project()).expect("short middle project must validate");
    }

    #[test]
    fn comp_time_and_ruler_sync_aligns_non_4_4_and_multi_bar_meters() {
        let dir = ScratchDir::new("meter-sync");
        let (mut studio, _track) = studio_with_track(&dir);

        // Pure 3/4 meter: 1 bar = 3 * 960 = 2880 ticks (never 4 * 960 = 3840).
        let meter_3_4 = Meter::new(3, 4).expect("3/4");
        studio.commit(Command::SetMeterMap {
            meter_map: MeterMap::constant(meter_3_4),
        });
        assert_eq!(studio.comp_bar_ticks_at(Tick(0)), PPQ * 3);
        assert_eq!(studio.comp_beat_ticks_at(Tick(0)), PPQ);
        assert_eq!(
            studio.comp_bar_beat_to_tick(2, 1.0),
            Tick(PPQ * 3 * 2 + PPQ)
        );
        let bb_3_4 = studio.comp_tick_to_bar_beat(Tick(PPQ * 3 * 2 + PPQ));
        assert_eq!(bb_3_4.bar_index, 2);
        assert!((bb_3_4.beat_in_bar - 1.0).abs() < 1e-6);

        let marks_3_4 = studio.comp_ruler_marks(Tick(0), Tick(PPQ * 3 - 1));
        assert_eq!(marks_3_4.len(), 3);
        assert!(marks_3_4[0].is_bar);
        assert_eq!(marks_3_4[1].tick, Tick(PPQ));
        assert_eq!(marks_3_4[2].tick, Tick(PPQ * 2));

        // Mixed multi-bar MeterMap: bars 0..2 in 4/4 (7680 ticks), bar 2 in 3/4 (+2880 = 10560),
        // bar 3+ in 7/8 (7 * 480 = 3360 ticks/bar).
        let meter_4_4 = Meter::COMMON;
        let meter_7_8 = Meter::new(7, 8).expect("7/8");
        let mixed = MeterMap::new(&[
            (Tick(0), meter_4_4),
            (Tick(PPQ * 8), meter_3_4),
            (Tick(PPQ * 8 + PPQ * 3), meter_7_8),
        ])
        .expect("mixed meter map");
        studio.commit(Command::SetMeterMap { meter_map: mixed });

        assert_eq!(studio.comp_bar_beat_to_tick(2, 0.0), Tick(7_680));
        assert_eq!(studio.comp_bar_beat_to_tick(3, 0.0), Tick(10_560));
        assert_eq!(studio.comp_bar_beat_to_tick(4, 2.0), Tick(13_920 + 960));

        let bb_mixed = studio.comp_tick_to_bar_beat(Tick(13_920 + 960));
        assert_eq!(bb_mixed.bar_index, 4);
        assert!((bb_mixed.beat_in_bar - 2.0).abs() < 1e-6);
        assert_eq!(bb_mixed.meter, meter_7_8);

        let (r_start, r_end) = studio.comp_bar_range_to_ticks(2.0, 4.0);
        assert_eq!(r_start, Tick(7_680));
        assert_eq!(r_end, Tick(13_920));

        let marks_mixed = studio.comp_ruler_marks(Tick(7_680), Tick(13_920 - 1));
        assert_eq!(marks_mixed.len(), 3 + 7);
        assert!(marks_mixed[0].is_bar && marks_mixed[0].tick == Tick(7_680));
        assert!(marks_mixed[3].is_bar && marks_mixed[3].tick == Tick(10_560));
        assert_eq!(marks_mixed[4].tick, Tick(10_560 + PPQ / 2));
    }
}
