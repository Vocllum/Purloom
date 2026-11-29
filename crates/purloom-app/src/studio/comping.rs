use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use purloom_core::{
    AssetId, ClipId, ClipMixProps, Command, LaneId, Project, TakeLane, Tick, TrackId,
    MAX_COMP_REGIONS, MAX_TAKE_LANES, MAX_TIME,
};

use super::Studio;
use crate::lifecycle::Generation;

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
    solo_lanes: BTreeMap<TrackId, (Generation, usize)>,
}

impl CompAuditionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.solo_lanes.is_empty()
    }

    pub fn clear(&mut self) {
        self.solo_lanes.clear();
    }

    pub fn clear_track(&mut self, track_id: TrackId) -> bool {
        self.solo_lanes.remove(&track_id).is_some()
    }

    pub(crate) fn set(
        &mut self,
        track_id: TrackId,
        generation: Generation,
        lane_index: Option<usize>,
    ) {
        match lane_index {
            Some(index) => {
                self.solo_lanes.insert(track_id, (generation, index));
            }
            None => {
                self.solo_lanes.remove(&track_id);
            }
        }
    }

    pub(crate) fn get(&self, track_id: TrackId, generation: Generation) -> Option<usize> {
        self.solo_lanes
            .get(&track_id)
            .filter(|(entry_gen, _)| *entry_gen == generation)
            .map(|(_, index)| *index)
    }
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
        if total_ticks <= 0 {
            return Err(CompingError::InvalidTotalTicks(total_ticks));
        }

        let loop_len_ticks = loop_end.0 - loop_start.0;
        let pass_count_i128 =
            (i128::from(total_ticks) + i128::from(loop_len_ticks) - 1) / i128::from(loop_len_ticks);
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

        let existing_track_lanes = self.take_lanes(track_id);
        let base_lane_index = existing_track_lanes.len();
        let mut predicted_id = self.project.next_id();
        let mut commands = Vec::with_capacity(pass_count * 2 + existing_track_lanes.len() + 2);
        let mut passes = Vec::with_capacity(pass_count);
        let mut source_offset_frames = 0_i64;

        for pass_idx in 0..pass_count {
            let offset_ticks = (pass_idx as i64) * loop_len_ticks;
            let remaining_ticks = total_ticks - offset_ticks;
            let pass_ticks = remaining_ticks.min(loop_len_ticks);
            let pass_end = Tick(loop_start.0 + pass_ticks);
            let pass_frames = rate_map.frame_at(pass_end) - loop_start_frame;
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
                start: loop_start,
                source_offset: source_offset_frames,
                source_frames: pass_frames,
            });
            commands.push(Command::AddTakeLane {
                track: track_id,
                name: name.clone(),
            });

            passes.push(TakePassInfo {
                lane_index,
                lane_id,
                clip_id,
                name,
                start: loop_start,
                end: pass_end,
                source_offset_ticks: offset_ticks,
                source_offset_frames,
                source_frames: pass_frames,
            });

            source_offset_frames = required_frames;
        }

        // Default comp activation: latest pass owns [loop_start, last_end), and if the final pass
        // is partial, the penultimate full pass fills [last_end, loop_end).
        let last_pass = passes.last().expect("pass_count >= 1");
        let covered_end = if passes.len() >= 2 && last_pass.end < loop_end {
            loop_end
        } else {
            last_pass.end
        };

        for existing in &existing_track_lanes {
            let trimmed = subtract_range(&existing.active_ranges, loop_start, covered_end);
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

        if passes.len() >= 2 && last_pass.end < loop_end {
            let prev_pass = &passes[passes.len() - 2];
            commands.push(Command::SetCompRegion {
                take_lane: prev_pass.lane_id,
                active_ranges: vec![(last_pass.end, loop_end, prev_pass.clip_id)],
            });
        }
        commands.push(Command::SetCompRegion {
            take_lane: last_pass.lane_id,
            active_ranges: vec![(loop_start, last_pass.end, last_pass.clip_id)],
        });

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

        let target_clip_id = resolve_take_lane_clip(&self.project, track_id, &lanes, lane_index)
            .ok_or(CompingError::MissingTakeClip(ClipId(
                target_lane_id.0.saturating_sub(1),
            )))?;
        let target_clip = self
            .project
            .clips()
            .get(&target_clip_id)
            .copied()
            .ok_or(CompingError::MissingTakeClip(target_clip_id))?;
        let clip_end = self
            .project
            .clip_end(target_clip_id)
            .ok_or(CompingError::MissingTakeClip(target_clip_id))?;
        if start_tick < target_clip.start || end_tick > clip_end {
            return Err(CompingError::RangeOutsideTakeClip {
                start: start_tick,
                end: end_tick,
                clip_start: target_clip.start,
                clip_end,
            });
        }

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
        match lane_index {
            Some(index) => {
                let lanes = self.take_lanes(track_id);
                if index < lanes.len() {
                    self.comp_audition.set(track_id, generation, Some(index));
                } else {
                    self.comp_audition.clear_track(track_id);
                }
            }
            None => {
                self.comp_audition.clear_track(track_id);
            }
        }
    }

    /// Returns the currently solo-auditioned take lane index for `track_id`, if any.
    pub fn audition_take_lane(&self, track_id: TrackId) -> Option<usize> {
        if !self.is_open() {
            return None;
        }
        let index = self.comp_audition.get(track_id, self.generation())?;
        (index < self.take_lanes(track_id).len()).then_some(index)
    }

    pub fn take_lane_span(&self, track_id: TrackId, lane_index: usize) -> Option<(Tick, Tick)> {
        if !self.is_open() {
            return None;
        }
        let lanes = self.take_lanes(track_id);
        let clip_id = resolve_take_lane_clip(&self.project, track_id, &lanes, lane_index)?;
        let clip = self.project.clips().get(&clip_id)?;
        let end = self.project.clip_end(clip_id)?;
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
                if let Some(clip_id) =
                    resolve_take_lane_clip(&self.project, track_id, &lanes, lane_index)
                {
                    if let (Some(clip), Some(end)) = (
                        self.project.clips().get(&clip_id),
                        self.project.clip_end(clip_id),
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

    /// Materializes the active comp partition into contiguous arrangement audio clips with
    /// frame-accurate `source_offset` and anti-click `ClipMixProps` fades at internal seams,
    /// clearing the temporary take lanes and backing take clips in one atomic undoable batch.
    pub fn flatten_comp_to_clips(
        &mut self,
        track_id: TrackId,
        crossfade_ticks: i64,
    ) -> Result<FlattenCompReport, CompingError> {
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
        for pair in raw_segments.windows(2) {
            if pair[0].end > pair[1].start {
                return Err(CompingError::OverlappingCompSegments {
                    track: track_id,
                    previous_end: pair[0].end,
                    next_start: pair[1].start,
                });
            }
        }
        let segments = coalesce_adjacent_same_clip(raw_segments);

        struct PlannedClip {
            source_lane_index: usize,
            asset_id: AssetId,
            start: Tick,
            end: Tick,
            source_offset: i64,
            source_frames: i64,
            mix_props: ClipMixProps,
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
            if source_clip.stretch_length.is_some() {
                return Err(CompingError::StretchedTakeClipUnsupported(seg.clip_id));
            }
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
            let seg_end_frame = rate_map.frame_at(seg.end);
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
                .saturating_add(source_clip.source_frames);
            if source_end > clip_source_end || source_end > asset.frames {
                return Err(CompingError::AssetTooShort {
                    required_frames: source_end,
                    available_frames: asset.frames.min(clip_source_end),
                });
            }

            let mut mix_props = self
                .project
                .clip_mix_props(seg.clip_id)
                .copied()
                .unwrap_or_default();
            mix_props.fade_in_ticks = Tick::ZERO;
            mix_props.fade_out_ticks = Tick::ZERO;
            mix_props.fade_in_curve = 0.0;
            mix_props.fade_out_curve = 0.0;

            planned.push(PlannedClip {
                source_lane_index: seg.lane_index,
                asset_id: source_clip.asset,
                start: seg.start,
                end: seg.end,
                source_offset,
                source_frames,
                mix_props,
            });
        }

        // Compute symmetric anti-click fades at abutting internal seams without overlapping fades.
        if crossfade_ticks > 0 && planned.len() >= 2 {
            let n = planned.len();
            let mut has_left_seam = vec![false; n];
            let mut has_right_seam = vec![false; n];
            for i in 0..(n - 1) {
                if planned[i].end == planned[i + 1].start {
                    has_right_seam[i] = true;
                    has_left_seam[i + 1] = true;
                }
            }
            let max_fade: Vec<i64> = (0..n)
                .map(|idx| {
                    let len = planned[idx].end.0 - planned[idx].start.0;
                    if has_left_seam[idx] && has_right_seam[idx] {
                        len / 2
                    } else {
                        len
                    }
                })
                .collect();
            for i in 0..(n - 1) {
                if has_right_seam[i] {
                    let fade = crossfade_ticks.min(max_fade[i]).min(max_fade[i + 1]);
                    if fade > 0 {
                        planned[i].mix_props.fade_out_ticks = Tick(fade);
                        planned[i + 1].mix_props.fade_in_ticks = Tick(fade);
                    }
                }
            }
        }

        let removed_lanes: Vec<LaneId> = lanes.iter().map(|lane| lane.id).collect();
        let mut take_clip_set = BTreeSet::new();
        for (lane_idx, lane) in lanes.iter().enumerate() {
            for &(_, _, clip_id) in &lane.active_ranges {
                if self.project.clips().contains_key(&clip_id) {
                    take_clip_set.insert(clip_id);
                }
            }
            if let Some(clip_id) = resolve_take_lane_clip(&self.project, track_id, &lanes, lane_idx)
            {
                if self.project.clips().contains_key(&clip_id) {
                    take_clip_set.insert(clip_id);
                }
            }
        }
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

        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "failed to commit flatten comp batch".to_owned());
            return Err(CompingError::CommitFailed(reason));
        }

        self.comp_audition.clear_track(track_id);

        Ok(FlattenCompReport {
            track_id,
            removed_lanes,
            removed_take_clips,
            clips,
        })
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

fn resolve_take_lane_clip(
    project: &Project,
    track_id: TrackId,
    lanes: &[TakeLane],
    lane_index: usize,
) -> Option<ClipId> {
    let lane = lanes.get(lane_index)?;
    if let Some(&(_, _, clip_id)) = lane.active_ranges.first() {
        if project
            .clips()
            .get(&clip_id)
            .is_some_and(|clip| clip.track == track_id)
        {
            return Some(clip_id);
        }
    }
    if let Some(prev_id) = lane.id.0.checked_sub(1) {
        let paired = ClipId(prev_id);
        if project
            .clips()
            .get(&paired)
            .is_some_and(|clip| clip.track == track_id)
        {
            return Some(paired);
        }
    }
    let claimed: BTreeSet<ClipId> = lanes
        .iter()
        .enumerate()
        .filter(|(idx, _)| *idx != lane_index)
        .flat_map(|(_, other)| {
            let direct = other.active_ranges.first().map(|&(_, _, cid)| cid);
            let paired = other.id.0.checked_sub(1).map(ClipId).filter(|cid| {
                project
                    .clips()
                    .get(cid)
                    .is_some_and(|clip| clip.track == track_id)
            });
            direct.into_iter().chain(paired)
        })
        .collect();
    let mut candidates: Vec<ClipId> = project
        .clips_on_track(track_id)
        .map(|clip| clip.id)
        .filter(|cid| !claimed.contains(cid))
        .collect();
    candidates.sort_unstable();
    candidates
        .get(lane_index)
        .or_else(|| candidates.first())
        .copied()
}
