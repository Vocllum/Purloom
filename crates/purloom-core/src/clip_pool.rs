use std::collections::{BTreeMap, BTreeSet};

use crate::command::{owned_step, step, Edit, Step};
use crate::model::RateViews;
use crate::notes::{check_clip_span, check_note_counts, NewNote, Note, NoteClip};
use crate::stretch::AudioRange;
use crate::{
    validate_track_name, AssetId, Clip, ClipId, Command, Error, InvariantViolation, LaneId,
    LauncherClip, LauncherSlot, NoteId, Project, Result, Tick, TrackId, MAX_CLIP_POOLS,
    MAX_COMP_REGIONS, MAX_CONTAINERS, MAX_CONTAINER_CHILDREN, MAX_CONTAINER_NESTING,
    MAX_TAKE_LANES, MAX_TIME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClipPoolId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareMode {
    Independent,
    Linked(ClipPoolId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipCopyMode {
    Copy,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipPoolKind {
    Audio,
    Notes,
    Container,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipPool {
    pub id: ClipPoolId,
    pub kind: ClipPoolKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContainerId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContainerChild {
    Clip(ClipId),
    Container(ContainerId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerClip {
    pub id: ContainerId,
    pub track: TrackId,
    pub start: Tick,
    pub length: Tick,
    pub children: Vec<ClipId>,
    pub sub_containers: Vec<ContainerId>,
    pub link: Option<ClipPoolId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeLane {
    pub id: LaneId,
    pub track: TrackId,
    pub name: String,
    pub active_ranges: Vec<(Tick, Tick, ClipId)>,
    pub source_clip: Option<ClipId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnyClip<'a> {
    Audio(&'a Clip, Option<LauncherSlot>),
    Notes(&'a NoteClip, Option<LauncherSlot>),
}

impl Project {
    pub fn share_mode(&self, id: ClipId) -> ShareMode {
        self.clip_links
            .get(&id)
            .copied()
            .map_or(ShareMode::Independent, ShareMode::Linked)
    }

    pub fn clip_pools(&self) -> &BTreeMap<ClipPoolId, ClipPool> {
        &self.clip_pools
    }

    pub fn clip_links(&self) -> &BTreeMap<ClipId, ClipPoolId> {
        &self.clip_links
    }

    pub fn pool_members(&self, pool: ClipPoolId) -> Vec<ClipId> {
        self.clip_links
            .iter()
            .filter_map(|(&clip, &p)| (p == pool).then_some(clip))
            .collect()
    }

    pub fn containers(&self) -> &BTreeMap<ContainerId, ContainerClip> {
        &self.containers
    }

    pub fn container(&self, id: ContainerId) -> Option<&ContainerClip> {
        self.containers.get(&id)
    }

    pub fn container_of_clip(&self, id: ClipId) -> Option<ContainerId> {
        self.containers
            .values()
            .find(|c| c.children.contains(&id))
            .map(|c| c.id)
    }

    pub fn container_of_container(&self, id: ContainerId) -> Option<ContainerId> {
        self.containers
            .values()
            .find(|c| c.sub_containers.contains(&id))
            .map(|c| c.id)
    }

    pub fn take_lanes(&self) -> &BTreeMap<LaneId, TakeLane> {
        &self.take_lanes
    }

    pub(crate) fn any_note_clip(&self, id: ClipId) -> Option<&NoteClip> {
        self.note_clips.get(&id).or_else(|| {
            if !self.launcher_ids.contains(&id.0) {
                return None;
            }
            self.launcher_slots.values().find_map(|clip| match clip {
                LauncherClip::Notes(nc) if nc.id == id => Some(nc),
                _ => None,
            })
        })
    }

    pub(crate) fn any_note_clip_mut(
        &mut self,
        id: ClipId,
    ) -> Option<(Option<LauncherSlot>, &mut NoteClip)> {
        if let Some(nc) = self.note_clips.get_mut(&id) {
            return Some((None, nc));
        }
        if !self.launcher_ids.contains(&id.0) {
            return None;
        }
        self.launcher_slots
            .iter_mut()
            .find_map(|(&slot, clip)| match clip {
                LauncherClip::Notes(nc) if nc.id == id => Some((Some(slot), nc)),
                _ => None,
            })
    }

    fn any_clip(&self, id: ClipId) -> Option<AnyClip<'_>> {
        if let Some(clip) = self.clips.get(&id) {
            return Some(AnyClip::Audio(clip, None));
        }
        if let Some(nc) = self.note_clips.get(&id) {
            return Some(AnyClip::Notes(nc, None));
        }
        if !self.launcher_ids.contains(&id.0) {
            return None;
        }
        for (&slot, clip) in &self.launcher_slots {
            match clip {
                LauncherClip::Audio(c) if c.id == id => return Some(AnyClip::Audio(c, Some(slot))),
                LauncherClip::Notes(n) if n.id == id => return Some(AnyClip::Notes(n, Some(slot))),
                _ => {}
            }
        }
        None
    }

    fn arranged_clip_span(&self, id: ClipId) -> Option<(TrackId, Tick, Tick)> {
        if let Some(clip) = self.clips.get(&id) {
            let end = self
                .clip_end(id)
                .or_else(|| self.checked_end(clip, &mut RateViews::default()).ok())?;
            return Some((clip.track, clip.start, end));
        }
        if let Some(nc) = self.note_clips.get(&id) {
            return Some((nc.track, nc.start, Tick(nc.start.0 + nc.length.0)));
        }
        None
    }

    pub(crate) fn check_clip_container_bounds(
        &self,
        id: ClipId,
        track: TrackId,
        start: Tick,
        end: Tick,
    ) -> Result<()> {
        if let Some(cid) = self.container_of_clip(id) {
            let c = &self.containers[&cid];
            if track != c.track || start < c.start || end.0 > c.start.0 + c.length.0 {
                return Err(Error::InvariantViolation(
                    InvariantViolation::ContainerBounds,
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn set_audio_content(
        &mut self,
        id: ClipId,
        asset: AssetId,
        source_offset: i64,
        source_frames: i64,
        stretch_length: Option<Tick>,
    ) -> Result<(AssetId, i64, i64, Option<Tick>)> {
        if let Some(original) = self.clips.get(&id).copied() {
            let updated = Clip {
                asset,
                source_offset,
                source_frames,
                stretch_length,
                ..original
            };
            let end = self.checked_end(&updated, &mut RateViews::default())?;
            self.replace_clip(original, updated, end);
            return Ok((
                original.asset,
                original.source_offset,
                original.source_frames,
                original.stretch_length,
            ));
        }
        if self.launcher_ids.contains(&id.0) {
            if let Some((slot, original)) = self.launcher_slots.iter().find_map(|(&slot, lc)| {
                if let LauncherClip::Audio(c) = lc {
                    (c.id == id).then_some((slot, *c))
                } else {
                    None
                }
            }) {
                let updated = LauncherClip::Audio(Clip {
                    asset,
                    source_offset,
                    source_frames,
                    stretch_length,
                    ..original
                });
                self.validate_launcher_clip(slot, &updated)?;
                self.launcher_slots.insert(slot, updated);
                return Ok((
                    original.asset,
                    original.source_offset,
                    original.source_frames,
                    original.stretch_length,
                ));
            }
        }
        Err(Error::MissingClip(id))
    }

    pub(crate) fn apply_clip_pool_edit(&mut self, edit: &Edit) -> Result<Edit> {
        Ok(match edit {
            Edit::RestoreClipPool { pool } => {
                if self.clip_pools.len() >= MAX_CLIP_POOLS {
                    return Err(Error::LimitExceeded("clip pools"));
                }
                self.validate_restore_id(pool.id.0)?;
                self.clip_pools.insert(pool.id, pool.clone());
                Edit::RemoveClipPool { id: pool.id }
            }
            Edit::RemoveClipPool { id } => {
                if self.clip_links.values().any(|p| p == id)
                    || self.containers.values().any(|c| c.link == Some(*id))
                {
                    return Err(Error::InvariantViolation(
                        InvariantViolation::ClipPoolMismatch,
                    ));
                }
                let pool = self
                    .clip_pools
                    .remove(id)
                    .ok_or(Error::MissingClipPool(*id))?;
                Edit::RestoreClipPool { pool }
            }
            Edit::SetClipPoolLink { clip, pool } => {
                if let Some(pid) = pool {
                    let pool_entry = self
                        .clip_pools
                        .get(pid)
                        .ok_or(Error::MissingClipPool(*pid))?;
                    match (pool_entry.kind, self.any_clip(*clip)) {
                        (ClipPoolKind::Audio, Some(AnyClip::Audio(..)))
                        | (ClipPoolKind::Notes, Some(AnyClip::Notes(..))) => {}
                        (_, None) => return Err(Error::MissingClip(*clip)),
                        _ => {
                            return Err(Error::InvariantViolation(InvariantViolation::ClipPoolKind))
                        }
                    }
                }
                let old = match pool {
                    Some(pid) => self.clip_links.insert(*clip, *pid),
                    None => self.clip_links.remove(clip),
                };
                Edit::SetClipPoolLink {
                    clip: *clip,
                    pool: old,
                }
            }
            Edit::SetAudioContent {
                id,
                asset,
                source_offset,
                source_frames,
                stretch_length,
            } => {
                let (old_asset, old_offset, old_frames, old_stretch) = self.set_audio_content(
                    *id,
                    *asset,
                    *source_offset,
                    *source_frames,
                    *stretch_length,
                )?;
                Edit::SetAudioContent {
                    id: *id,
                    asset: old_asset,
                    source_offset: old_offset,
                    source_frames: old_frames,
                    stretch_length: old_stretch,
                }
            }
            Edit::RestoreContainer { container } => {
                if self.containers.len() >= MAX_CONTAINERS {
                    return Err(Error::LimitExceeded("container clips"));
                }
                self.validate_restore_id(container.id.0)?;
                if !self.index.contains_key(&container.track) {
                    return Err(Error::MissingTrack(container.track));
                }
                check_clip_span(container.start, container.length)?;
                self.containers.insert(container.id, container.clone());
                Edit::RemoveContainer { id: container.id }
            }
            Edit::RemoveContainer { id } => {
                let container = self
                    .containers
                    .remove(id)
                    .ok_or(Error::MissingContainer(*id))?;
                Edit::RestoreContainer { container }
            }
            Edit::SetContainer { container } => {
                if !self.containers.contains_key(&container.id) {
                    return Err(Error::MissingContainer(container.id));
                }
                if !self.index.contains_key(&container.track) {
                    return Err(Error::MissingTrack(container.track));
                }
                check_clip_span(container.start, container.length)?;
                let old = self
                    .containers
                    .insert(container.id, container.clone())
                    .expect("container existence verified");
                Edit::SetContainer { container: old }
            }
            Edit::RestoreTakeLane { lane } => {
                if self.take_lanes.len() >= MAX_TAKE_LANES {
                    return Err(Error::LimitExceeded("take lanes"));
                }
                self.validate_restore_id(lane.id.0)?;
                if !self.index.contains_key(&lane.track) {
                    return Err(Error::MissingTrack(lane.track));
                }
                validate_track_name(&lane.name)?;
                self.take_lanes.insert(lane.id, lane.clone());
                Edit::RemoveTakeLane { id: lane.id }
            }
            Edit::RemoveTakeLane { id } => {
                let lane = self
                    .take_lanes
                    .remove(id)
                    .ok_or(Error::MissingTakeLane(*id))?;
                Edit::RestoreTakeLane { lane }
            }
            Edit::SetCompRegion { id, active_ranges } => {
                let lane = self
                    .take_lanes
                    .get_mut(id)
                    .ok_or(Error::MissingTakeLane(*id))?;
                let old = std::mem::replace(&mut lane.active_ranges, active_ranges.clone());
                Edit::SetCompRegion {
                    id: *id,
                    active_ranges: old,
                }
            }
            Edit::SetTakeLaneSourceClip { id, source_clip } => {
                let lane = self
                    .take_lanes
                    .get_mut(id)
                    .ok_or(Error::MissingTakeLane(*id))?;
                let old = std::mem::replace(&mut lane.source_clip, *source_clip);
                Edit::SetTakeLaneSourceClip {
                    id: *id,
                    source_clip: old,
                }
            }
            _ => unreachable!("only clip pool / container / take lane edits handled here"),
        })
    }

    fn apply_step_checked(&mut self, forward: Edit, track: Option<TrackId>) -> Result<Step> {
        let inverse = forward.apply(self)?;
        Ok(Step {
            forward,
            inverse,
            track,
        })
    }

    pub(crate) fn run_atomic_steps(
        &mut self,
        op: impl FnOnce(&mut Self, &mut Vec<Step>) -> Result<()>,
    ) -> Result<Vec<Step>> {
        let next_id = self.next_id;
        let mut steps = Vec::new();
        match op(self, &mut steps) {
            Ok(()) => Ok(steps),
            Err(err) => {
                // Undo recorded steps before restoring next_id so Restore* checks see valid IDs.
                for step in steps.iter().rev() {
                    step.inverse.apply(self)?;
                }
                self.next_id = next_id;
                Err(err)
            }
        }
    }

    pub(crate) fn unlink_clip_steps(&mut self, id: ClipId) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| this.unlink_clip_into(id, steps))
    }

    fn unlink_clip_into(&mut self, id: ClipId, steps: &mut Vec<Step>) -> Result<()> {
        let Some(pool) = self.clip_links.get(&id).copied() else {
            return Ok(());
        };
        steps.push(self.apply_step_checked(
            Edit::SetClipPoolLink {
                clip: id,
                pool: None,
            },
            None,
        )?);
        let still_linked = self.clip_links.values().any(|&p| p == pool)
            || self.containers.values().any(|c| c.link == Some(pool));
        if !still_linked {
            steps.push(self.apply_step_checked(Edit::RemoveClipPool { id: pool }, None)?);
        }
        Ok(())
    }

    fn ensure_pool_for_source(
        &mut self,
        source: ClipId,
        kind: ClipPoolKind,
        steps: &mut Vec<Step>,
    ) -> Result<ClipPoolId> {
        if let Some(pool) = self.clip_links.get(&source).copied() {
            let entry = self
                .clip_pools
                .get(&pool)
                .ok_or(Error::MissingClipPool(pool))?;
            if entry.kind != kind {
                return Err(Error::InvariantViolation(InvariantViolation::ClipPoolKind));
            }
            return Ok(pool);
        }
        if self.clip_pools.len() >= MAX_CLIP_POOLS {
            return Err(Error::LimitExceeded("clip pools"));
        }
        let pool_id = ClipPoolId(self.allocate_id()?);
        let pool = ClipPool { id: pool_id, kind };
        steps.push(self.apply_step_checked(Edit::RestoreClipPool { pool }, None)?);
        steps.push(self.apply_step_checked(
            Edit::SetClipPoolLink {
                clip: source,
                pool: Some(pool_id),
            },
            None,
        )?);
        Ok(pool_id)
    }

    /// Includes inactive take sources and clips used only by a comp region.
    pub fn clip_referenced_by_take_lane(&self, id: ClipId) -> bool {
        self.take_lanes.values().any(|lane| {
            lane.source_clip == Some(id) || lane.active_ranges.iter().any(|&(_, _, cid)| cid == id)
        })
    }

    fn clear_take_lane_clip_refs_into(&mut self, id: ClipId, steps: &mut Vec<Step>) -> Result<()> {
        struct TakeLaneClear {
            lane_id: LaneId,
            track: TrackId,
            clear_source: bool,
            filtered_ranges: Option<Vec<(Tick, Tick, ClipId)>>,
        }
        let updates: Vec<TakeLaneClear> = self
            .take_lanes
            .values()
            .filter_map(|lane| {
                let clear_source = lane.source_clip == Some(id);
                let has_region = lane.active_ranges.iter().any(|&(_, _, cid)| cid == id);
                if !clear_source && !has_region {
                    return None;
                }
                let filtered_ranges = has_region.then(|| {
                    lane.active_ranges
                        .iter()
                        .copied()
                        .filter(|&(_, _, cid)| cid != id)
                        .collect()
                });
                Some(TakeLaneClear {
                    lane_id: lane.id,
                    track: lane.track,
                    clear_source,
                    filtered_ranges,
                })
            })
            .collect();
        for update in updates {
            if update.clear_source {
                steps.push(self.apply_step_checked(
                    Edit::SetTakeLaneSourceClip {
                        id: update.lane_id,
                        source_clip: None,
                    },
                    Some(update.track),
                )?);
            }
            if let Some(active_ranges) = update.filtered_ranges {
                steps.push(self.apply_step_checked(
                    Edit::SetCompRegion {
                        id: update.lane_id,
                        active_ranges,
                    },
                    Some(update.track),
                )?);
            }
        }
        Ok(())
    }

    pub(crate) fn apply_remove_clip_with_pool(&mut self, id: ClipId) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            if this.container_of_clip(id).is_some() {
                return Err(Error::ClipInContainer(id));
            }
            if !this.clips.contains_key(&id) {
                return Err(Error::MissingClip(id));
            }
            this.clear_take_lane_clip_refs_into(id, steps)?;
            this.unlink_clip_into(id, steps)?;
            let clip = this.remove_clip(id)?;
            steps.push(owned_step(
                clip.track,
                Edit::RemoveClip { id },
                Edit::RestoreClip { clip },
            ));
            Ok(())
        })
    }

    fn update_audio_mix_into(
        &mut self,
        clip: ClipId,
        track: TrackId,
        props: Option<crate::ClipMixProps>,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        if self.clip_mix_props(clip).copied() != props {
            steps
                .push(self.apply_step_checked(Edit::SetClipMixProps { clip, props }, Some(track))?);
        }
        Ok(())
    }

    fn clear_slot_metadata_and_links(
        &mut self,
        slot: LauncherSlot,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        let Some(old) = self.launcher_slots.get(&slot) else {
            return Ok(());
        };
        let id = old.id();
        let marked: Vec<_> = old
            .notes()
            .iter()
            .filter_map(|n| self.note_expression(n.id).map(|_| n.id))
            .collect();
        for note in marked {
            steps.push(self.apply_step_checked(
                Edit::SetNoteExpression {
                    note,
                    expression: None,
                },
                None,
            )?);
        }
        steps.extend(self.clear_clip_production_steps(id));
        self.unlink_clip_into(id, steps)
    }

    fn copy_new_clip_metadata(
        &mut self,
        source: ClipId,
        clip: ClipId,
        track: TrackId,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        let owner = Some(track);
        if let Some(&props) = self.clip_mix_props(source) {
            steps.push(self.apply_step_checked(
                Edit::SetClipMixProps {
                    clip,
                    props: Some(props),
                },
                owner,
            )?);
        }
        if let Some(color) = self.clip_color(source) {
            steps.push(self.apply_step_checked(
                Edit::SetClipColor {
                    clip,
                    color: Some(color),
                },
                owner,
            )?);
        }
        if let Some(mut warp) = self.clip_warp_spec(source).cloned() {
            let start = self
                .audio_clip(source)
                .ok_or(Error::MissingClip(source))?
                .start;
            let target = self.audio_clip(clip).ok_or(Error::MissingClip(clip))?.start;
            for pin in &mut warp.pins {
                pin.song_tick.0 = pin
                    .song_tick
                    .0
                    .checked_sub(start.0)
                    .and_then(|local| local.checked_add(target.0))
                    .ok_or(Error::LimitExceeded("warp pin time"))?;
            }
            steps.push(self.apply_step_checked(
                Edit::SetClipWarpSpec {
                    clip,
                    warp: Some(warp),
                },
                owner,
            )?);
        }
        if let Some(notes) = self.any_note_clip(source) {
            let target = self
                .any_note_clip(clip)
                .ok_or(Error::MissingNoteClip(clip))?;
            let marked: Vec<_> = notes
                .notes()
                .iter()
                .zip(target.notes())
                .filter_map(|(from, to)| self.note_expression(from.id).map(|_| (from.id, to.id)))
                .collect();
            for (from, note) in marked {
                let expression = self.note_expression(from).cloned();
                steps.push(
                    self.apply_step_checked(Edit::SetNoteExpression { note, expression }, None)?,
                );
            }
        }
        Ok(())
    }

    pub(crate) fn apply_clear_launcher_slot_with_pool(
        &mut self,
        slot: LauncherSlot,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            this.clear_slot_metadata_and_links(slot, steps)?;
            let inverse = this.apply_launcher_edit(slot, None)?;
            steps.push(owned_step(
                slot.track,
                Edit::LauncherSlot { slot, clip: None },
                inverse,
            ));
            Ok(())
        })
    }

    pub(crate) fn apply_duplicate_clip_linked(
        &mut self,
        id: ClipId,
        track: TrackId,
        start: Tick,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            this.duplicate_clip_linked_inner(id, track, start, steps)
        })
    }

    fn duplicate_clip_linked_inner(
        &mut self,
        id: ClipId,
        track: TrackId,
        start: Tick,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        let (pool_id, dup_id) = match self.any_clip(id) {
            Some(AnyClip::Audio(clip, _)) => {
                let original = *clip;
                let pool_id = self.ensure_pool_for_source(id, ClipPoolKind::Audio, steps)?;
                let dup_step = self.insert_audio(Clip {
                    track,
                    start,
                    ..original
                })?;
                let dup_id = match &dup_step.forward {
                    Edit::RestoreClip { clip } => clip.id,
                    _ => unreachable!(),
                };
                steps.push(dup_step);
                (pool_id, dup_id)
            }
            Some(AnyClip::Notes(nc, _)) => {
                let source = nc.clone();
                if !self.index.contains_key(&track) {
                    return Err(Error::MissingTrack(track));
                }
                check_clip_span(start, source.length)?;
                check_note_counts(
                    self.note_clip_count() + 1,
                    source.notes().len(),
                    self.note_count() + source.notes().len(),
                )?;
                let pool_id = self.ensure_pool_for_source(id, ClipPoolKind::Notes, steps)?;
                let copy = self.allocate_note_clip_copy(source, track, start)?;
                let dup_id = copy.id;
                let forward = Edit::RestoreNoteClip { clip: copy };
                let inverse = self.apply_note_edit(&forward, true)?;
                steps.push(Step {
                    forward,
                    inverse,
                    track: None,
                });
                (pool_id, dup_id)
            }
            None => return Err(Error::MissingClip(id)),
        };
        self.copy_new_clip_metadata(id, dup_id, track, steps)?;
        steps.push(self.apply_step_checked(
            Edit::SetClipPoolLink {
                clip: dup_id,
                pool: Some(pool_id),
            },
            None,
        )?);
        Ok(())
    }

    pub(crate) fn apply_link_clips(&mut self, source: ClipId, target: ClipId) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| this.link_clips_inner(source, target, steps))
    }

    fn link_clips_inner(
        &mut self,
        source: ClipId,
        target: ClipId,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        let src_kind = match self.any_clip(source) {
            Some(AnyClip::Audio(..)) => ClipPoolKind::Audio,
            Some(AnyClip::Notes(..)) => ClipPoolKind::Notes,
            None => return Err(Error::MissingClip(source)),
        };
        let dst_kind = match self.any_clip(target) {
            Some(AnyClip::Audio(..)) => ClipPoolKind::Audio,
            Some(AnyClip::Notes(..)) => ClipPoolKind::Notes,
            None => return Err(Error::MissingClip(target)),
        };
        if src_kind != dst_kind {
            return Err(Error::InvariantViolation(InvariantViolation::ClipPoolKind));
        }
        if source == target {
            return Ok(());
        }
        if let (Some(p1), Some(p2)) = (self.clip_links.get(&source), self.clip_links.get(&target)) {
            if p1 == p2 {
                return Ok(());
            }
        }

        match src_kind {
            ClipPoolKind::Audio => {
                let src_clip = *self.audio_clip(source).ok_or(Error::MissingClip(source))?;
                let dst_clip = *self.audio_clip(target).ok_or(Error::MissingClip(target))?;
                let updated = Clip {
                    asset: src_clip.asset,
                    source_offset: src_clip.source_offset,
                    source_frames: src_clip.source_frames,
                    stretch_length: src_clip.stretch_length,
                    ..dst_clip
                };
                if self.clips.contains_key(&target) {
                    let end = self.checked_end(&updated, &mut RateViews::default())?;
                    self.check_clip_container_bounds(target, updated.track, updated.start, end)?;
                } else {
                    let slot = self
                        .launcher_slots
                        .iter()
                        .find_map(|(&s, lc)| (lc.id() == target).then_some(s))
                        .ok_or(Error::MissingClip(target))?;
                    self.validate_launcher_clip(slot, &LauncherClip::Audio(updated))?;
                }
            }
            ClipPoolKind::Notes => {
                let src_nc = self
                    .any_note_clip(source)
                    .cloned()
                    .ok_or(Error::MissingNoteClip(source))?;
                let dst_nc = self
                    .any_note_clip(target)
                    .cloned()
                    .ok_or(Error::MissingNoteClip(target))?;
                check_clip_span(dst_nc.start, src_nc.length)?;
                let added_notes = src_nc.notes().len().saturating_sub(dst_nc.notes().len());
                check_note_counts(0, src_nc.notes().len(), self.note_count() + added_notes)?;
                if self.note_clips.contains_key(&target) {
                    self.check_clip_container_bounds(
                        target,
                        dst_nc.track,
                        dst_nc.start,
                        Tick(dst_nc.start.0 + src_nc.length.0),
                    )?;
                }
            }
            ClipPoolKind::Container => unreachable!(),
        }

        self.unlink_clip_into(target, steps)?;
        let pool_id = self.ensure_pool_for_source(source, src_kind, steps)?;

        match src_kind {
            ClipPoolKind::Audio => {
                let src_clip = *self.audio_clip(source).ok_or(Error::MissingClip(source))?;
                steps.push(self.apply_step_checked(
                    Edit::SetAudioContent {
                        id: target,
                        asset: src_clip.asset,
                        source_offset: src_clip.source_offset,
                        source_frames: src_clip.source_frames,
                        stretch_length: src_clip.stretch_length,
                    },
                    None,
                )?);
            }
            ClipPoolKind::Notes => {
                let src_nc = self
                    .any_note_clip(source)
                    .cloned()
                    .ok_or(Error::MissingNoteClip(source))?;
                let dst_len = self
                    .any_note_clip(target)
                    .ok_or(Error::MissingNoteClip(target))?
                    .length;
                if dst_len != src_nc.length {
                    let forward = Edit::ResizeNoteClip {
                        id: target,
                        length: src_nc.length,
                    };
                    let inverse = self.apply_note_edit(&forward, true)?;
                    steps.push(Step {
                        forward,
                        inverse,
                        track: None,
                    });
                }
                let mut rows = Vec::with_capacity(src_nc.notes().len());
                for note in src_nc.notes() {
                    rows.push(Note {
                        id: NoteId(self.allocate_id()?),
                        start: note.start,
                        length: note.length,
                        key: note.key,
                        velocity: note.velocity,
                    });
                }
                rows.sort_unstable_by_key(Note::order);
                let forward = Edit::ReplaceNotes {
                    clip: target,
                    notes: rows,
                };
                let inverse = self.apply_note_edit(&forward, true)?;
                steps.push(Step {
                    forward,
                    inverse,
                    track: None,
                });
            }
            ClipPoolKind::Container => unreachable!(),
        }

        steps.push(self.apply_step_checked(
            Edit::SetClipPoolLink {
                clip: target,
                pool: Some(pool_id),
            },
            None,
        )?);
        Ok(())
    }

    pub(crate) fn apply_make_clip_unique(&mut self, id: ClipId) -> Result<Vec<Step>> {
        if self.any_clip(id).is_none() {
            return Err(Error::MissingClip(id));
        }
        self.unlink_clip_steps(id)
    }

    pub(crate) fn apply_copy_to_launcher_mode(
        &mut self,
        clip: ClipId,
        slot: LauncherSlot,
        mode: ClipCopyMode,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            this.copy_to_launcher_mode_inner(clip, slot, mode, steps)
        })
    }

    fn copy_to_launcher_mode_inner(
        &mut self,
        clip: ClipId,
        slot: LauncherSlot,
        mode: ClipCopyMode,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        self.clear_slot_metadata_and_links(slot, steps)?;
        steps.push(self.copy_to_launcher(clip, slot)?);
        let new_id = self.launcher_slots[&slot].id();
        self.copy_new_clip_metadata(clip, new_id, slot.track, steps)?;
        if mode == ClipCopyMode::Link {
            let kind = match self.any_clip(clip) {
                Some(AnyClip::Audio(..)) => ClipPoolKind::Audio,
                Some(AnyClip::Notes(..)) => ClipPoolKind::Notes,
                None => return Err(Error::MissingClip(clip)),
            };
            let pool_id = self.ensure_pool_for_source(clip, kind, steps)?;
            steps.push(self.apply_step_checked(
                Edit::SetClipPoolLink {
                    clip: new_id,
                    pool: Some(pool_id),
                },
                None,
            )?);
        }
        Ok(())
    }

    pub(crate) fn apply_copy_to_arranger_mode(
        &mut self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
        mode: ClipCopyMode,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            this.copy_to_arranger_mode_inner(slot, track, start, mode, steps)
        })
    }

    fn copy_to_arranger_mode_inner(
        &mut self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
        mode: ClipCopyMode,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        let launcher = self
            .launcher_slots
            .get(&slot)
            .cloned()
            .ok_or(Error::MissingLauncherSlot(slot))?;
        let source_id = launcher.id();
        let kind = match &launcher {
            LauncherClip::Audio(_) => ClipPoolKind::Audio,
            LauncherClip::Notes(_) => ClipPoolKind::Notes,
        };
        let copy_steps = self
            .apply(self.arranger_copy(slot, track, start)?)?
            .into_steps();
        let new_id = match &copy_steps[0].forward {
            Edit::RestoreClip { clip } => clip.id,
            Edit::RestoreNoteClip { clip } => clip.id,
            _ => unreachable!(),
        };
        steps.extend(copy_steps);
        if mode == ClipCopyMode::Link {
            let pool_id = self.ensure_pool_for_source(source_id, kind, steps)?;
            steps.push(self.apply_step_checked(
                Edit::SetClipPoolLink {
                    clip: new_id,
                    pool: Some(pool_id),
                },
                None,
            )?);
        }
        Ok(())
    }

    fn audio_pool_siblings(&self, id: ClipId) -> Vec<ClipId> {
        let Some(pool) = self.clip_links.get(&id).copied() else {
            return Vec::new();
        };
        self.pool_members(pool)
            .into_iter()
            .filter(|&sib| sib != id)
            .collect()
    }

    pub(crate) fn apply_trim_clip_with_pool(
        &mut self,
        id: ClipId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            let original = *this.clips.get(&id).ok_or(Error::MissingClip(id))?;
            if original.stretch_length.is_some() {
                return Err(Error::StretchedClipTrim(id));
            }
            let updated = Clip {
                start,
                source_offset,
                source_frames,
                ..original
            };
            let mut views = RateViews::default();
            let end = this.checked_end(&updated, &mut views)?;
            this.check_clip_container_bounds(id, updated.track, updated.start, end)?;

            let siblings = this.audio_pool_siblings(id);
            for &sib in &siblings {
                let sib_clip = *this.audio_clip(sib).ok_or(Error::MissingClip(sib))?;
                let sib_updated = Clip {
                    source_offset,
                    source_frames,
                    ..sib_clip
                };
                if this.clips.contains_key(&sib) {
                    let sib_end = this.checked_end(&sib_updated, &mut views)?;
                    this.check_clip_container_bounds(
                        sib,
                        sib_updated.track,
                        sib_updated.start,
                        sib_end,
                    )?;
                } else {
                    let slot = this
                        .launcher_slots
                        .iter()
                        .find_map(|(&s, lc)| (lc.id() == sib).then_some(s))
                        .ok_or(Error::MissingClip(sib))?;
                    this.validate_launcher_clip(slot, &LauncherClip::Audio(sib_updated))?;
                }
            }

            this.set_clip_trim(id, start, source_offset, source_frames)?;
            steps.push(owned_step(
                original.track,
                Edit::TrimClip {
                    id,
                    start,
                    source_offset,
                    source_frames,
                },
                Edit::TrimClip {
                    id,
                    start: original.start,
                    source_offset: original.source_offset,
                    source_frames: original.source_frames,
                },
            ));
            for sib in siblings {
                let sib_clip = *this.audio_clip(sib).expect("sibling validated");
                let new_range = AudioRange::from(Clip {
                    source_offset,
                    source_frames,
                    ..sib_clip
                });
                let old_range = AudioRange::from(sib_clip);
                if new_range != old_range {
                    this.replace_audio_range(sib, new_range)?;
                    steps.push(owned_step(
                        sib_clip.track,
                        Edit::SetAudioRange {
                            id: sib,
                            range: new_range,
                        },
                        Edit::SetAudioRange {
                            id: sib,
                            range: old_range,
                        },
                    ));
                }
            }
            Ok(())
        })
    }

    pub(crate) fn apply_set_stretch_with_pool(
        &mut self,
        id: ClipId,
        length: Option<Tick>,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            let original = *this.audio_clip(id).ok_or(Error::MissingClip(id))?;
            let new_range = AudioRange::from(Clip {
                stretch_length: length,
                ..original
            });
            if new_range == AudioRange::from(original) {
                return Ok(());
            }

            let mut views = RateViews::default();
            let validate_one = |cid: ClipId, clip: Clip, views: &mut RateViews| -> Result<()> {
                let updated = Clip {
                    stretch_length: length,
                    ..clip
                };
                if this.clips.contains_key(&cid) {
                    let end = this.checked_end(&updated, views)?;
                    this.check_clip_container_bounds(cid, updated.track, updated.start, end)?;
                } else {
                    let slot = this
                        .launcher_slots
                        .iter()
                        .find_map(|(&s, lc)| (lc.id() == cid).then_some(s))
                        .ok_or(Error::MissingClip(cid))?;
                    this.validate_launcher_clip(slot, &LauncherClip::Audio(updated))?;
                }
                Ok(())
            };

            validate_one(id, original, &mut views)?;
            let siblings = this.audio_pool_siblings(id);
            for &sib in &siblings {
                let sib_clip = *this.audio_clip(sib).ok_or(Error::MissingClip(sib))?;
                validate_one(sib, sib_clip, &mut views)?;
            }

            if let Some(step) = this.set_stretch(id, length)? {
                steps.push(step);
            }
            for sib in siblings {
                if let Some(step) = this.set_stretch(sib, length)? {
                    steps.push(step);
                }
            }
            Ok(())
        })
    }

    pub(crate) fn apply_crop_stretched_with_pool(
        &mut self,
        id: ClipId,
        start: Tick,
        end: Tick,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            let _ = *this.clips.get(&id).ok_or(Error::MissingClip(id))?;
            let Some(step) = this.crop_stretched(id, start, end)? else {
                return Ok(());
            };
            steps.push(step);
            let cropped = *this.clips.get(&id).expect("clip exists");
            let mut views = RateViews::default();
            let cropped_end = this.checked_end(&cropped, &mut views)?;
            this.check_clip_container_bounds(id, cropped.track, cropped.start, cropped_end)?;

            let siblings = this.audio_pool_siblings(id);
            for &sib in &siblings {
                let sib_clip = *this.audio_clip(sib).ok_or(Error::MissingClip(sib))?;
                let sib_updated = Clip {
                    source_offset: cropped.source_offset,
                    source_frames: cropped.source_frames,
                    stretch_length: cropped.stretch_length,
                    ..sib_clip
                };
                if this.clips.contains_key(&sib) {
                    let sib_end = this.checked_end(&sib_updated, &mut views)?;
                    this.check_clip_container_bounds(
                        sib,
                        sib_updated.track,
                        sib_updated.start,
                        sib_end,
                    )?;
                } else {
                    let slot = this
                        .launcher_slots
                        .iter()
                        .find_map(|(&s, lc)| (lc.id() == sib).then_some(s))
                        .ok_or(Error::MissingClip(sib))?;
                    this.validate_launcher_clip(slot, &LauncherClip::Audio(sib_updated))?;
                }
            }

            for sib in siblings {
                let sib_clip = *this.audio_clip(sib).expect("sibling validated");
                let new_range = AudioRange::from(Clip {
                    source_offset: cropped.source_offset,
                    source_frames: cropped.source_frames,
                    stretch_length: cropped.stretch_length,
                    ..sib_clip
                });
                let old_range = AudioRange::from(sib_clip);
                if new_range != old_range {
                    this.replace_audio_range(sib, new_range)?;
                    steps.push(owned_step(
                        sib_clip.track,
                        Edit::SetAudioRange {
                            id: sib,
                            range: new_range,
                        },
                        Edit::SetAudioRange {
                            id: sib,
                            range: old_range,
                        },
                    ));
                }
            }
            Ok(())
        })
    }

    pub(crate) fn apply_split_stretched_with_pool(
        &mut self,
        id: ClipId,
        at: Tick,
    ) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| {
            let container_id = this.container_of_clip(id);
            if let Some(cid) = container_id {
                let c = &this.containers[&cid];
                if c.children.len() + c.sub_containers.len() >= MAX_CONTAINER_CHILDREN {
                    return Err(Error::LimitExceeded("container children"));
                }
            }

            let original = *this.clips.get(&id).ok_or(Error::MissingClip(id))?;
            let end = original
                .checked_stretch_end()?
                .ok_or(Error::LimitExceeded("split requires a stretched clip"))?;
            if at <= original.start || at >= end {
                return Err(Error::LimitExceeded(
                    "stretch crop must retain a positive source range inside the clip",
                ));
            }

            this.unlink_clip_into(id, steps)?;
            let split_steps = this.split_stretched(id, at)?;
            let right_id = split_steps
                .iter()
                .find_map(|s| match &s.forward {
                    Edit::RestoreClip { clip } => Some(clip.id),
                    _ => None,
                })
                .expect("split produces right clip");
            steps.extend(split_steps);
            if let Some(&mix) = this.clip_mix_props(id) {
                let (left_mix, right_mix) =
                    mix.split_at_lengths(Tick(at.0 - original.start.0), Tick(end.0 - at.0));
                this.update_audio_mix_into(
                    id,
                    original.track,
                    (!left_mix.is_default()).then_some(left_mix),
                    steps,
                )?;
                this.update_audio_mix_into(
                    right_id,
                    original.track,
                    (!right_mix.is_default()).then_some(right_mix),
                    steps,
                )?;
            }
            if let Some(cid) = container_id {
                let mut updated = this.containers[&cid].clone();
                updated.children.push(right_id);
                let container_step =
                    this.apply_step_checked(Edit::SetContainer { container: updated }, None)?;
                steps.push(container_step);
            }
            Ok(())
        })
    }

    fn remove_note_rows_into(&mut self, forward: Edit, steps: &mut Vec<Step>) -> Result<()> {
        let inverse = self.apply_note_edit(&forward, true)?;
        let removed = match &inverse {
            Edit::RestoreNoteClip { clip } => clip.notes(),
            Edit::RestoreNotes { notes, .. } | Edit::ReplaceNotes { notes, .. } => notes,
            _ => unreachable!(),
        };
        for row in removed {
            let note = row.id;
            if let Some(old) = self.production.note_expressions.remove(&note) {
                steps.push(step(
                    Edit::SetNoteExpression {
                        note,
                        expression: None,
                    },
                    Edit::SetNoteExpression {
                        note,
                        expression: Some(old),
                    },
                ));
            }
        }
        steps.push(step(forward, inverse));
        Ok(())
    }

    pub(crate) fn apply_note_command_with_pool(&mut self, command: Command) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| this.note_command_with_pool_inner(command, steps))
    }

    fn note_command_with_pool_inner(
        &mut self,
        command: Command,
        steps: &mut Vec<Step>,
    ) -> Result<()> {
        match command {
            Command::MoveNoteClip { id, start } => {
                let nc = self.note_clip(id).ok_or(Error::MissingNoteClip(id))?;
                if self.container_of_clip(id).is_some() {
                    check_clip_span(start, nc.length)?;
                    self.check_clip_container_bounds(
                        id,
                        nc.track,
                        start,
                        Tick(start.0 + nc.length.0),
                    )?;
                }
                steps.push(self.apply_note_command(Command::MoveNoteClip { id, start })?);
                Ok(())
            }
            Command::MoveNoteClipTo { id, track, start } => {
                let nc = self.note_clip(id).ok_or(Error::MissingNoteClip(id))?;
                if track != nc.track && self.clip_referenced_by_take_lane(id) {
                    return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
                }
                if self.container_of_clip(id).is_some() {
                    check_clip_span(start, nc.length)?;
                    self.check_clip_container_bounds(
                        id,
                        track,
                        start,
                        Tick(start.0 + nc.length.0),
                    )?;
                }
                steps.push(self.apply_note_command(Command::MoveNoteClipTo {
                    id,
                    track,
                    start,
                })?);
                Ok(())
            }
            Command::DuplicateNoteClip { id, track, start } => {
                let orig_note_ids: Vec<NoteId> = self
                    .note_clip(id)
                    .ok_or(Error::MissingNoteClip(id))?
                    .notes()
                    .iter()
                    .map(|n| n.id)
                    .collect();
                let dup_step =
                    self.apply_note_command(Command::DuplicateNoteClip { id, track, start })?;
                let (new_clip_id, new_note_ids): (ClipId, Vec<NoteId>) = match &dup_step.forward {
                    Edit::RestoreNoteClip { clip } => {
                        (clip.id, clip.notes().iter().map(|n| n.id).collect())
                    }
                    _ => unreachable!("DuplicateNoteClip produces RestoreNoteClip"),
                };
                steps.push(dup_step);
                if let Some(&props) = self.clip_mix_props(id) {
                    steps.push(self.apply_step_checked(
                        Edit::SetClipMixProps {
                            clip: new_clip_id,
                            props: Some(props),
                        },
                        Some(track),
                    )?);
                }
                if let Some(color) = self.clip_color(id) {
                    steps.push(self.apply_step_checked(
                        Edit::SetClipColor {
                            clip: new_clip_id,
                            color: Some(color),
                        },
                        Some(track),
                    )?);
                }
                for (orig_nid, new_nid) in orig_note_ids.into_iter().zip(new_note_ids) {
                    if let Some(expr) = self.note_expression(orig_nid).cloned() {
                        steps.push(self.apply_step_checked(
                            Edit::SetNoteExpression {
                                note: new_nid,
                                expression: Some(expr),
                            },
                            Some(track),
                        )?);
                    }
                }
                Ok(())
            }
            Command::RemoveNoteClip { id } => {
                if self.container_of_clip(id).is_some() {
                    return Err(Error::ClipInContainer(id));
                }
                if !self.note_clips.contains_key(&id) {
                    return Err(Error::MissingNoteClip(id));
                }
                self.clear_take_lane_clip_refs_into(id, steps)?;
                self.unlink_clip_into(id, steps)?;
                steps.extend(self.clear_clip_production_steps(id));
                self.remove_note_rows_into(Edit::RemoveNoteClip { id }, steps)
            }
            Command::ResizeNoteClip { id, length } => {
                let target = self.any_note_clip(id).ok_or(Error::MissingNoteClip(id))?;
                check_clip_span(target.start, length)?;
                if self.note_clips.contains_key(&id) {
                    self.check_clip_container_bounds(
                        id,
                        target.track,
                        target.start,
                        Tick(target.start.0 + length.0),
                    )?;
                }
                let siblings = self.audio_pool_siblings(id);
                for &sib in &siblings {
                    let sib_nc = self.any_note_clip(sib).ok_or(Error::MissingNoteClip(sib))?;
                    check_clip_span(sib_nc.start, length)?;
                    if self.note_clips.contains_key(&sib) {
                        self.check_clip_container_bounds(
                            sib,
                            sib_nc.track,
                            sib_nc.start,
                            Tick(sib_nc.start.0 + length.0),
                        )?;
                    }
                }
                for cid in std::iter::once(id).chain(siblings) {
                    let forward = Edit::ResizeNoteClip { id: cid, length };
                    let inverse = self.apply_note_edit(&forward, true)?;
                    steps.push(Step {
                        forward,
                        inverse,
                        track: None,
                    });
                }
                Ok(())
            }
            Command::SplitNoteClip { id, at } => {
                let container_id = self.container_of_clip(id);
                if let Some(cid) = container_id {
                    let c = &self.containers[&cid];
                    if c.children.len() + c.sub_containers.len() >= MAX_CONTAINER_CHILDREN {
                        return Err(Error::LimitExceeded("container children"));
                    }
                }
                let original = self
                    .note_clip(id)
                    .cloned()
                    .ok_or(Error::MissingNoteClip(id))?;
                let end = original
                    .start
                    .0
                    .checked_add(original.length.0)
                    .ok_or(Error::LimitExceeded("clip end"))?;
                if at.0 <= original.start.0 || at.0 >= end {
                    return Err(Error::LimitExceeded(
                        "split requires a point strictly inside the note clip",
                    ));
                }
                check_note_counts(self.note_clip_count() + 1, 0, 0)?;

                let rel = at.0 - original.start.0;
                let right_len = end - at.0;

                let mut left_updates = Vec::new();
                let mut moved_ids = Vec::new();
                let mut right_notes = Vec::new();
                let mut split_expr_pairs = Vec::new();
                for note in original.notes() {
                    let note_end = note.start.0 + note.length.0;
                    if note.start.0 < rel && note_end > rel {
                        let mut left_note = *note;
                        left_note.length = Tick(rel - note.start.0);
                        left_updates.push(left_note);
                        let new_right_id = NoteId(self.allocate_id()?);
                        let audible_end = Tick(note_end.min(original.length.0) - note.start.0);
                        split_expr_pairs.push((
                            note.id,
                            new_right_id,
                            left_note.length,
                            audible_end,
                        ));
                        right_notes.push(Note {
                            id: new_right_id,
                            start: Tick(0),
                            length: Tick(note_end - rel),
                            key: note.key,
                            velocity: note.velocity,
                        });
                    } else if note.start.0 >= rel {
                        moved_ids.push(note.id);
                        right_notes.push(Note {
                            id: note.id,
                            start: Tick(note.start.0 - rel),
                            length: note.length,
                            key: note.key,
                            velocity: note.velocity,
                        });
                    }
                }
                right_notes.sort_unstable_by_key(Note::order);

                let right_id = ClipId(self.allocate_id()?);
                let added_notes = left_updates.len();
                if added_notes > 0 {
                    check_note_counts(0, right_notes.len(), self.note_count() + added_notes)?;
                }

                self.unlink_clip_into(id, steps)?;

                let resize_fwd = Edit::ResizeNoteClip {
                    id,
                    length: Tick(rel),
                };
                let resize_inv = self.apply_note_edit(&resize_fwd, true)?;
                steps.push(Step {
                    forward: resize_fwd,
                    inverse: resize_inv,
                    track: None,
                });

                if !left_updates.is_empty() {
                    let upd_fwd = Edit::UpdateNotes {
                        clip: id,
                        notes: left_updates,
                    };
                    let upd_inv = self.apply_note_edit(&upd_fwd, true)?;
                    steps.push(Step {
                        forward: upd_fwd,
                        inverse: upd_inv,
                        track: None,
                    });
                }

                if !moved_ids.is_empty() {
                    let rem_fwd = Edit::RemoveNotes {
                        clip: id,
                        ids: moved_ids,
                    };
                    let rem_inv = self.apply_note_edit(&rem_fwd, true)?;
                    steps.push(Step {
                        forward: rem_fwd,
                        inverse: rem_inv,
                        track: None,
                    });
                }

                let right_clip = NoteClip {
                    id: right_id,
                    track: original.track,
                    start: at,
                    length: Tick(right_len),
                    notes: right_notes,
                };
                let res_fwd = Edit::RestoreNoteClip { clip: right_clip };
                let res_inv = self.apply_note_edit(&res_fwd, true)?;
                steps.push(Step {
                    forward: res_fwd,
                    inverse: res_inv,
                    track: None,
                });

                if let Some(&props) = self.clip_mix_props(id) {
                    steps.push(self.apply_step_checked(
                        Edit::SetClipMixProps {
                            clip: right_id,
                            props: Some(props),
                        },
                        Some(original.track),
                    )?);
                }
                if let Some(color) = self.clip_color(id) {
                    steps.push(self.apply_step_checked(
                        Edit::SetClipColor {
                            clip: right_id,
                            color: Some(color),
                        },
                        Some(original.track),
                    )?);
                }
                for (source, continuation, cut, audible_end) in split_expr_pairs {
                    if let Some(expression) = self.note_expression(source) {
                        let (left, right) = expression
                            .split_at_exact(cut, audible_end)
                            .unwrap_or_else(|| (None, expression.clone()));
                        if let Some(left) = left {
                            steps.push(self.apply_step_checked(
                                Edit::SetNoteExpression {
                                    note: source,
                                    expression: Some(left),
                                },
                                Some(original.track),
                            )?);
                        }
                        steps.push(self.apply_step_checked(
                            Edit::SetNoteExpression {
                                note: continuation,
                                expression: Some(right),
                            },
                            Some(original.track),
                        )?);
                    }
                }

                if let Some(cid) = container_id {
                    let mut updated = self.containers[&cid].clone();
                    updated.children.push(right_id);
                    let container_step =
                        self.apply_step_checked(Edit::SetContainer { container: updated }, None)?;
                    steps.push(container_step);
                }

                Ok(())
            }
            Command::AddNotes { clip, notes } => {
                if self.any_note_clip(clip).is_none() {
                    return Err(Error::MissingNoteClip(clip));
                }
                let siblings = self.audio_pool_siblings(clip);
                let total_copies = 1 + siblings.len();
                let mut max_per_clip =
                    self.any_note_clip(clip).expect("clip exists").notes().len() + notes.len();
                for &sib in &siblings {
                    let sib_len = self
                        .any_note_clip(sib)
                        .ok_or(Error::MissingNoteClip(sib))?
                        .notes()
                        .len();
                    max_per_clip = max_per_clip.max(sib_len + notes.len());
                }
                notes.iter().try_for_each(NewNote::check)?;
                check_note_counts(
                    0,
                    max_per_clip,
                    self.note_count() + notes.len() * total_copies,
                )?;
                for cid in std::iter::once(clip).chain(siblings) {
                    let mut rows = Vec::with_capacity(notes.len());
                    for note in &notes {
                        rows.push(Note {
                            id: NoteId(self.allocate_id()?),
                            start: note.start,
                            length: note.length,
                            key: note.key,
                            velocity: note.velocity,
                        });
                    }
                    rows.sort_unstable_by_key(Note::order);
                    let forward = Edit::RestoreNotes {
                        clip: cid,
                        notes: rows,
                    };
                    let inverse = self.apply_note_edit(&forward, true)?;
                    steps.push(Step {
                        forward,
                        inverse,
                        track: None,
                    });
                }
                Ok(())
            }
            Command::RemoveNotes { clip, ids } => {
                let primary = self
                    .any_note_clip(clip)
                    .ok_or(Error::MissingNoteClip(clip))?;
                let id_set: BTreeSet<NoteId> = ids.iter().copied().collect();
                let signature = |n: &Note| (n.start, n.length, n.key, n.velocity);
                let selected: Vec<_> = primary
                    .notes()
                    .iter()
                    .enumerate()
                    .filter(|(_, note)| id_set.contains(&note.id))
                    .map(|(index, note)| (index, signature(note)))
                    .collect();
                self.remove_note_rows_into(Edit::RemoveNotes { clip, ids }, steps)?;
                for sib in self.audio_pool_siblings(clip) {
                    let sib_nc = self.any_note_clip(sib).ok_or(Error::MissingNoteClip(sib))?;
                    let mut sib_ids = Vec::with_capacity(selected.len());
                    for &(index, expected) in &selected {
                        let row = sib_nc
                            .notes()
                            .get(index)
                            .filter(|n| signature(n) == expected)
                            .ok_or(Error::InvariantViolation(
                                InvariantViolation::ClipPoolMismatch,
                            ))?;
                        sib_ids.push(row.id);
                    }
                    self.remove_note_rows_into(
                        Edit::RemoveNotes {
                            clip: sib,
                            ids: sib_ids,
                        },
                        steps,
                    )?;
                }
                Ok(())
            }
            Command::SetNotes { clip, notes } => {
                let primary_len = self
                    .any_note_clip(clip)
                    .ok_or(Error::MissingNoteClip(clip))?
                    .notes()
                    .len();
                let siblings = self.audio_pool_siblings(clip);
                notes.iter().try_for_each(NewNote::check)?;
                let mut old_total = primary_len;
                for &sib in &siblings {
                    old_total += self
                        .any_note_clip(sib)
                        .ok_or(Error::MissingNoteClip(sib))?
                        .notes()
                        .len();
                }
                let new_total = notes.len() * (1 + siblings.len());
                let net_added = new_total.saturating_sub(old_total);
                check_note_counts(0, notes.len(), self.note_count() + net_added)?;

                for cid in std::iter::once(clip).chain(siblings) {
                    let mut rows = Vec::with_capacity(notes.len());
                    for note in &notes {
                        rows.push(Note {
                            id: NoteId(self.allocate_id()?),
                            start: note.start,
                            length: note.length,
                            key: note.key,
                            velocity: note.velocity,
                        });
                    }
                    rows.sort_unstable_by_key(Note::order);
                    self.remove_note_rows_into(
                        Edit::ReplaceNotes {
                            clip: cid,
                            notes: rows,
                        },
                        steps,
                    )?;
                }
                Ok(())
            }
            Command::EditNotes { clip, notes } => {
                let before_primary = self
                    .any_note_clip(clip)
                    .cloned()
                    .ok_or(Error::MissingNoteClip(clip))?;
                let index_by_id: BTreeMap<NoteId, usize> = before_primary
                    .notes()
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.id, i))
                    .collect();
                let mut indexed_updates = Vec::with_capacity(notes.len());
                for row in &notes {
                    if let Some(&idx) = index_by_id.get(&row.id) {
                        indexed_updates.push((idx, *row));
                    }
                }

                let primary_forward = Edit::UpdateNotes {
                    clip,
                    notes: notes.clone(),
                };
                let primary_inverse = self.apply_note_edit(&primary_forward, true)?;
                steps.push(Step {
                    forward: primary_forward,
                    inverse: primary_inverse,
                    track: None,
                });

                let siblings = self.audio_pool_siblings(clip);
                for sib in siblings {
                    let sib_nc = self.any_note_clip(sib).ok_or(Error::MissingNoteClip(sib))?;
                    if sib_nc.notes().len() != before_primary.notes().len() {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ClipPoolMismatch,
                        ));
                    }
                    let sib_rows: Vec<Note> = indexed_updates
                        .iter()
                        .map(|&(idx, row)| Note {
                            id: sib_nc.notes()[idx].id,
                            start: row.start,
                            length: row.length,
                            key: row.key,
                            velocity: row.velocity,
                        })
                        .collect();
                    let forward = Edit::UpdateNotes {
                        clip: sib,
                        notes: sib_rows,
                    };
                    let inverse = self.apply_note_edit(&forward, true)?;
                    steps.push(Step {
                        forward,
                        inverse,
                        track: None,
                    });
                }
                Ok(())
            }
            other => {
                steps.push(self.apply_note_command(other)?);
                Ok(())
            }
        }
    }

    pub(crate) fn apply_container_command(&mut self, command: Command) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| this.container_command_inner(command, steps))
    }

    fn container_reaches(&self, root: ContainerId, target: ContainerId) -> bool {
        if root == target {
            return true;
        }
        let mut stack = vec![root];
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            if cur == target {
                return true;
            }
            if let Some(c) = self.containers.get(&cur) {
                stack.extend(&c.sub_containers);
            }
        }
        false
    }

    fn container_ancestor_depth(&self, mut id: ContainerId) -> usize {
        let mut depth = 1_usize;
        let mut seen = BTreeSet::new();
        while let Some(parent) = self.container_of_container(id) {
            if !seen.insert(parent) {
                break;
            }
            depth += 1;
            id = parent;
        }
        depth
    }

    fn container_subtree_height(&self, id: ContainerId) -> usize {
        let Some(c) = self.containers.get(&id) else {
            return 0;
        };
        let mut max_child = 0_usize;
        for &sub in &c.sub_containers {
            max_child = max_child.max(self.container_subtree_height(sub));
        }
        1 + max_child
    }

    fn container_command_inner(&mut self, command: Command, steps: &mut Vec<Step>) -> Result<()> {
        match command {
            Command::NestClipsToContainer { track, children } => {
                if !self.index.contains_key(&track) {
                    return Err(Error::MissingTrack(track));
                }
                if children.is_empty() || children.len() > MAX_CONTAINER_CHILDREN {
                    return Err(Error::InvariantViolation(
                        InvariantViolation::ContainerBounds,
                    ));
                }
                if self.containers.len() >= MAX_CONTAINERS {
                    return Err(Error::LimitExceeded("container clips"));
                }
                let mut seen = BTreeSet::new();
                let mut min_start = Tick(i64::MAX);
                let mut max_end = Tick(i64::MIN);
                for &cid in &children {
                    if !seen.insert(cid) {
                        return Err(Error::DuplicateId { id: cid.0 });
                    }
                    if self.container_of_clip(cid).is_some() {
                        return Err(Error::ClipInContainer(cid));
                    }
                    let (ctrack, cstart, cend) = self
                        .arranged_clip_span(cid)
                        .ok_or(Error::MissingClip(cid))?;
                    if ctrack != track {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ContainerBounds,
                        ));
                    }
                    min_start = Tick(min_start.0.min(cstart.0));
                    max_end = Tick(max_end.0.max(cend.0));
                }
                let length = Tick(max_end.0 - min_start.0);
                check_clip_span(min_start, length)?;
                let id = ContainerId(self.allocate_id()?);
                let container = ContainerClip {
                    id,
                    track,
                    start: min_start,
                    length,
                    children,
                    sub_containers: Vec::new(),
                    link: None,
                };
                steps.push(
                    self.apply_step_checked(Edit::RestoreContainer { container }, Some(track))?,
                );
                Ok(())
            }
            Command::AddContainerChild { container, child } => {
                let mut updated = self
                    .containers
                    .get(&container)
                    .cloned()
                    .ok_or(Error::MissingContainer(container))?;
                if updated.children.len() + updated.sub_containers.len() >= MAX_CONTAINER_CHILDREN {
                    return Err(Error::LimitExceeded("container children"));
                }
                let c_end = updated.start.0 + updated.length.0;
                match child {
                    ContainerChild::Clip(cid) => {
                        if self.container_of_clip(cid).is_some() {
                            return Err(Error::ClipInContainer(cid));
                        }
                        let (ctrack, cstart, cend) = self
                            .arranged_clip_span(cid)
                            .ok_or(Error::MissingClip(cid))?;
                        if ctrack != updated.track || cstart < updated.start || cend.0 > c_end {
                            return Err(Error::InvariantViolation(
                                InvariantViolation::ContainerBounds,
                            ));
                        }
                        updated.children.push(cid);
                    }
                    ContainerChild::Container(sub_id) => {
                        if sub_id == container || self.container_reaches(sub_id, container) {
                            return Err(Error::InvariantViolation(
                                InvariantViolation::ContainerCycle,
                            ));
                        }
                        if self.container_of_container(sub_id).is_some() {
                            return Err(Error::ContainerInContainer(sub_id));
                        }
                        let sub = self
                            .containers
                            .get(&sub_id)
                            .ok_or(Error::MissingContainer(sub_id))?;
                        if sub.track != updated.track
                            || sub.start < updated.start
                            || sub.start.0 + sub.length.0 > c_end
                        {
                            return Err(Error::InvariantViolation(
                                InvariantViolation::ContainerBounds,
                            ));
                        }
                        let depth = self.container_ancestor_depth(container)
                            + self.container_subtree_height(sub_id);
                        if depth > MAX_CONTAINER_NESTING {
                            return Err(Error::InvariantViolation(
                                InvariantViolation::ContainerNesting,
                            ));
                        }
                        updated.sub_containers.push(sub_id);
                    }
                }
                steps.push(
                    self.apply_step_checked(Edit::SetContainer { container: updated }, None)?,
                );
                Ok(())
            }
            Command::RemoveContainerChild { container, child } => {
                let mut updated = self
                    .containers
                    .get(&container)
                    .cloned()
                    .ok_or(Error::MissingContainer(container))?;
                match child {
                    ContainerChild::Clip(cid) => {
                        let pos = updated
                            .children
                            .iter()
                            .position(|&x| x == cid)
                            .ok_or(Error::MissingClip(cid))?;
                        updated.children.remove(pos);
                    }
                    ContainerChild::Container(sub_id) => {
                        let pos = updated
                            .sub_containers
                            .iter()
                            .position(|&x| x == sub_id)
                            .ok_or(Error::MissingContainer(sub_id))?;
                        updated.sub_containers.remove(pos);
                    }
                }
                steps.push(
                    self.apply_step_checked(Edit::SetContainer { container: updated }, None)?,
                );
                Ok(())
            }
            Command::MoveContainer { id, track, start } => {
                if !self.index.contains_key(&track) {
                    return Err(Error::MissingTrack(track));
                }
                let root = self
                    .containers
                    .get(&id)
                    .cloned()
                    .ok_or(Error::MissingContainer(id))?;
                if let Some(parent_id) = self.container_of_container(id) {
                    let parent = &self.containers[&parent_id];
                    if track != parent.track
                        || start < parent.start
                        || start.0.saturating_add(root.length.0) > parent.start.0 + parent.length.0
                    {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ContainerBounds,
                        ));
                    }
                }
                let delta = start
                    .0
                    .checked_sub(root.start.0)
                    .ok_or(Error::InvariantViolation(
                        InvariantViolation::ContainerBounds,
                    ))?;

                let mut desc_containers = Vec::new();
                let mut desc_clips = Vec::new();
                let mut stack = vec![id];
                let mut seen_c = BTreeSet::new();
                while let Some(cid) = stack.pop() {
                    if !seen_c.insert(cid) {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ContainerCycle,
                        ));
                    }
                    let c = self
                        .containers
                        .get(&cid)
                        .ok_or(Error::MissingContainer(cid))?;
                    desc_containers.push(c.clone());
                    desc_clips.extend(&c.children);
                    stack.extend(&c.sub_containers);
                }

                let mut views = RateViews::default();
                for c in &desc_containers {
                    let new_start =
                        c.start
                            .0
                            .checked_add(delta)
                            .ok_or(Error::InvariantViolation(
                                InvariantViolation::ContainerBounds,
                            ))?;
                    check_clip_span(Tick(new_start), c.length)?;
                }
                for &cid in &desc_clips {
                    if let Some(clip) = self.clips.get(&cid).copied() {
                        let new_start = clip
                            .start
                            .0
                            .checked_add(delta)
                            .ok_or(Error::InvariantViolation(InvariantViolation::ClipStart))?;
                        let shifted = Clip {
                            track,
                            start: Tick(new_start),
                            ..clip
                        };
                        self.checked_end(&shifted, &mut views)?;
                    } else if let Some(nc) = self.note_clips.get(&cid) {
                        let new_start = nc
                            .start
                            .0
                            .checked_add(delta)
                            .ok_or(Error::LimitExceeded("clip start"))?;
                        check_clip_span(Tick(new_start), nc.length)?;
                    } else {
                        return Err(Error::MissingClip(cid));
                    }
                    if track != root.track && self.clip_referenced_by_take_lane(cid) {
                        return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
                    }
                }

                for c in desc_containers {
                    let new_start = Tick(c.start.0 + delta);
                    let updated = ContainerClip {
                        track,
                        start: new_start,
                        ..c
                    };
                    steps.push(self.apply_step_checked(
                        Edit::SetContainer { container: updated },
                        Some(track),
                    )?);
                }
                for cid in desc_clips {
                    if let Some(clip) = self.clips.get(&cid).copied() {
                        let new_start = Tick(clip.start.0 + delta);
                        self.set_clip_position(cid, track, new_start)?;
                        steps.push(owned_step(
                            clip.track,
                            Edit::MoveClip {
                                id: cid,
                                track,
                                start: new_start,
                            },
                            Edit::MoveClip {
                                id: cid,
                                track: clip.track,
                                start: clip.start,
                            },
                        ));
                    } else if let Some(nc) = self.note_clips.get(&cid) {
                        let new_start = Tick(nc.start.0 + delta);
                        let forward = Edit::MoveNoteClip {
                            id: cid,
                            track,
                            start: new_start,
                        };
                        let inverse = self.apply_note_edit(&forward, true)?;
                        steps.push(Step {
                            forward,
                            inverse,
                            track: None,
                        });
                    }
                }
                Ok(())
            }
            Command::ResizeContainer { id, length } => {
                let mut updated = self
                    .containers
                    .get(&id)
                    .cloned()
                    .ok_or(Error::MissingContainer(id))?;
                check_clip_span(updated.start, length)?;
                let new_end = updated.start.0 + length.0;
                if let Some(parent_id) = self.container_of_container(id) {
                    let parent = &self.containers[&parent_id];
                    if new_end > parent.start.0 + parent.length.0 {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ContainerBounds,
                        ));
                    }
                }
                for &cid in &updated.children {
                    let (_, cstart, cend) = self
                        .arranged_clip_span(cid)
                        .ok_or(Error::MissingClip(cid))?;
                    if cstart < updated.start || cend.0 > new_end {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ContainerBounds,
                        ));
                    }
                }
                for &sub_id in &updated.sub_containers {
                    let sub = self
                        .containers
                        .get(&sub_id)
                        .ok_or(Error::MissingContainer(sub_id))?;
                    if sub.start < updated.start || sub.start.0 + sub.length.0 > new_end {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ContainerBounds,
                        ));
                    }
                }
                updated.length = length;
                steps.push(
                    self.apply_step_checked(Edit::SetContainer { container: updated }, None)?,
                );
                Ok(())
            }
            Command::UnpackContainer { id } => {
                let target = self
                    .containers
                    .get(&id)
                    .cloned()
                    .ok_or(Error::MissingContainer(id))?;
                if let Some(parent_id) = self.container_of_container(id) {
                    let mut parent = self.containers[&parent_id].clone();
                    if let Some(pos) = parent.sub_containers.iter().position(|&x| x == id) {
                        parent.sub_containers.remove(pos);
                    }
                    parent.children.extend(&target.children);
                    parent.sub_containers.extend(&target.sub_containers);
                    if parent.children.len() + parent.sub_containers.len() > MAX_CONTAINER_CHILDREN
                    {
                        return Err(Error::LimitExceeded("container children"));
                    }
                    steps.push(
                        self.apply_step_checked(Edit::SetContainer { container: parent }, None)?,
                    );
                }
                steps.push(self.apply_step_checked(Edit::RemoveContainer { id }, None)?);
                if let Some(pool) = target.link {
                    let still_linked = self.clip_links.values().any(|&p| p == pool)
                        || self.containers.values().any(|c| c.link == Some(pool));
                    if !still_linked && self.clip_pools.contains_key(&pool) {
                        steps.push(
                            self.apply_step_checked(Edit::RemoveClipPool { id: pool }, None)?,
                        );
                    }
                }
                Ok(())
            }
            _ => unreachable!("only container commands handled here"),
        }
    }

    pub(crate) fn apply_take_lane_command(&mut self, command: Command) -> Result<Vec<Step>> {
        self.run_atomic_steps(|this, steps| this.take_lane_command_inner(command, steps))
    }

    fn take_lane_command_inner(&mut self, command: Command, steps: &mut Vec<Step>) -> Result<()> {
        match command {
            Command::AddTakeLane { track, name } => {
                if !self.index.contains_key(&track) {
                    return Err(Error::MissingTrack(track));
                }
                validate_track_name(&name)?;
                if self.take_lanes.len() >= MAX_TAKE_LANES {
                    return Err(Error::LimitExceeded("take lanes"));
                }
                let id = LaneId(self.allocate_id()?);
                let lane = TakeLane {
                    id,
                    track,
                    name,
                    active_ranges: Vec::new(),
                    source_clip: None,
                };
                steps.push(self.apply_step_checked(Edit::RestoreTakeLane { lane }, Some(track))?);
                Ok(())
            }
            Command::SetTakeLaneSourceClip { id, source_clip } => {
                let lane = self.take_lanes.get(&id).ok_or(Error::MissingTakeLane(id))?;
                if let Some(cid) = source_clip {
                    let (ctrack, _, _) = self
                        .arranged_clip_span(cid)
                        .ok_or(Error::MissingClip(cid))?;
                    if ctrack != lane.track {
                        return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
                    }
                }
                let old = lane.source_clip;
                steps.push(
                    step(
                        Edit::SetTakeLaneSourceClip { id, source_clip },
                        Edit::SetTakeLaneSourceClip {
                            id,
                            source_clip: old,
                        },
                    )
                    .apply_and_return(self)?,
                );
                Ok(())
            }
            Command::SetCompRegion {
                take_lane,
                active_ranges,
            } => {
                let lane = self
                    .take_lanes
                    .get(&take_lane)
                    .ok_or(Error::MissingTakeLane(take_lane))?;
                validate_comp_ranges(self, lane.track, &active_ranges)?;
                steps.push(
                    step(
                        Edit::SetCompRegion {
                            id: take_lane,
                            active_ranges: active_ranges.clone(),
                        },
                        Edit::SetCompRegion {
                            id: take_lane,
                            active_ranges: self.take_lanes[&take_lane].active_ranges.clone(),
                        },
                    )
                    .apply_and_return(self)?,
                );
                Ok(())
            }
            Command::RemoveTakeLane { id } => {
                if !self.take_lanes.contains_key(&id) {
                    return Err(Error::MissingTakeLane(id));
                }
                steps.push(self.apply_step_checked(Edit::RemoveTakeLane { id }, None)?);
                Ok(())
            }
            _ => unreachable!("only take lane commands handled here"),
        }
    }
}

impl Step {
    fn apply_and_return(self, project: &mut Project) -> Result<Self> {
        let inverse = self.forward.apply(project)?;
        Ok(Self {
            forward: self.forward,
            inverse,
            track: self.track,
        })
    }
}

fn validate_comp_ranges(
    project: &Project,
    track: TrackId,
    ranges: &[(Tick, Tick, ClipId)],
) -> Result<()> {
    if ranges.len() > MAX_COMP_REGIONS {
        return Err(Error::LimitExceeded("comp regions per take lane"));
    }
    let mut prev_end = Tick(0);
    for (idx, &(start, end, clip_id)) in ranges.iter().enumerate() {
        if start.0 < 0 || end <= start || end.0 > MAX_TIME {
            return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
        }
        if idx > 0 && start < prev_end {
            return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
        }
        prev_end = end;
        let (ctrack, _, _) = project
            .arranged_clip_span(clip_id)
            .ok_or(Error::MissingClip(clip_id))?;
        if ctrack != track {
            return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
        }
    }
    Ok(())
}

pub(crate) fn validate_clip_pools(project: &Project) -> Result<()> {
    if project.clip_pools.len() > MAX_CLIP_POOLS {
        return Err(Error::LimitExceeded("clip pools"));
    }
    let mut members_by_pool: BTreeMap<ClipPoolId, Vec<ClipId>> = BTreeMap::new();
    for (&clip_id, &pool_id) in &project.clip_links {
        let pool = project
            .clip_pools
            .get(&pool_id)
            .ok_or(Error::MissingClipPool(pool_id))?;
        match (pool.kind, project.any_clip(clip_id)) {
            (ClipPoolKind::Audio, Some(AnyClip::Audio(..)))
            | (ClipPoolKind::Notes, Some(AnyClip::Notes(..))) => {}
            (_, None) => return Err(Error::MissingClip(clip_id)),
            _ => return Err(Error::InvariantViolation(InvariantViolation::ClipPoolKind)),
        }
        members_by_pool.entry(pool_id).or_default().push(clip_id);
    }

    let mut container_members_by_pool: BTreeMap<ClipPoolId, Vec<&ContainerClip>> = BTreeMap::new();
    for container in project.containers.values() {
        if let Some(pool_id) = container.link {
            let pool = project
                .clip_pools
                .get(&pool_id)
                .ok_or(Error::MissingClipPool(pool_id))?;
            if pool.kind != ClipPoolKind::Container {
                return Err(Error::InvariantViolation(InvariantViolation::ClipPoolKind));
            }
            container_members_by_pool
                .entry(pool_id)
                .or_default()
                .push(container);
        }
    }

    for (&pool_id, pool) in &project.clip_pools {
        match pool.kind {
            ClipPoolKind::Audio => {
                let members = members_by_pool
                    .get(&pool_id)
                    .ok_or(Error::InvariantViolation(
                        InvariantViolation::ClipPoolMismatch,
                    ))?;
                let first = project.audio_clip(members[0]).expect("member validated");
                let signature = (
                    first.asset,
                    first.source_offset,
                    first.source_frames,
                    first.stretch_length,
                );
                for &cid in &members[1..] {
                    let c = project.audio_clip(cid).expect("member validated");
                    if (c.asset, c.source_offset, c.source_frames, c.stretch_length) != signature {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ClipPoolMismatch,
                        ));
                    }
                }
            }
            ClipPoolKind::Notes => {
                let members = members_by_pool
                    .get(&pool_id)
                    .ok_or(Error::InvariantViolation(
                        InvariantViolation::ClipPoolMismatch,
                    ))?;
                let first = project.any_note_clip(members[0]).expect("member validated");
                let first_notes: Vec<_> = first
                    .notes()
                    .iter()
                    .map(|n| (n.start, n.length, n.key, n.velocity))
                    .collect();
                for &cid in &members[1..] {
                    let nc = project.any_note_clip(cid).expect("member validated");
                    if nc.length != first.length
                        || nc.notes().len() != first_notes.len()
                        || nc.notes().iter().zip(&first_notes).any(|(n, &expected)| {
                            (n.start, n.length, n.key, n.velocity) != expected
                        })
                    {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ClipPoolMismatch,
                        ));
                    }
                }
            }
            ClipPoolKind::Container => {
                let members =
                    container_members_by_pool
                        .get(&pool_id)
                        .ok_or(Error::InvariantViolation(
                            InvariantViolation::ClipPoolMismatch,
                        ))?;
                let first = members[0];
                for c in &members[1..] {
                    if c.length != first.length
                        || c.children.len() != first.children.len()
                        || c.sub_containers.len() != first.sub_containers.len()
                    {
                        return Err(Error::InvariantViolation(
                            InvariantViolation::ClipPoolMismatch,
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_containers(project: &Project) -> Result<()> {
    if project.containers.len() > MAX_CONTAINERS {
        return Err(Error::LimitExceeded("container clips"));
    }
    let mut owned_clips = BTreeSet::new();
    let mut owned_containers = BTreeSet::new();
    for container in project.containers.values() {
        if !project.index.contains_key(&container.track) {
            return Err(Error::MissingTrack(container.track));
        }
        check_clip_span(container.start, container.length)?;
        if container.children.len() + container.sub_containers.len() > MAX_CONTAINER_CHILDREN {
            return Err(Error::LimitExceeded("container children"));
        }
        let c_end = container.start.0 + container.length.0;
        for &cid in &container.children {
            if !owned_clips.insert(cid) {
                return Err(Error::ClipInContainer(cid));
            }
            let (ctrack, cstart, cend) = project
                .arranged_clip_span(cid)
                .ok_or(Error::MissingClip(cid))?;
            if ctrack != container.track || cstart < container.start || cend.0 > c_end {
                return Err(Error::InvariantViolation(
                    InvariantViolation::ContainerBounds,
                ));
            }
        }
        for &sub_id in &container.sub_containers {
            if sub_id == container.id {
                return Err(Error::InvariantViolation(
                    InvariantViolation::ContainerCycle,
                ));
            }
            if !owned_containers.insert(sub_id) {
                return Err(Error::ContainerInContainer(sub_id));
            }
            let sub = project
                .containers
                .get(&sub_id)
                .ok_or(Error::MissingContainer(sub_id))?;
            if sub.track != container.track
                || sub.start < container.start
                || sub.start.0 + sub.length.0 > c_end
            {
                return Err(Error::InvariantViolation(
                    InvariantViolation::ContainerBounds,
                ));
            }
        }
    }

    enum State {
        Visiting,
        Visited(usize),
    }
    let mut states: BTreeMap<ContainerId, State> = BTreeMap::new();
    fn dfs(
        project: &Project,
        id: ContainerId,
        states: &mut BTreeMap<ContainerId, State>,
    ) -> Result<usize> {
        if let Some(state) = states.get(&id) {
            return match state {
                State::Visiting => Err(Error::InvariantViolation(
                    InvariantViolation::ContainerCycle,
                )),
                State::Visited(depth) => Ok(*depth),
            };
        }
        states.insert(id, State::Visiting);
        let mut max_sub = 0_usize;
        for &sub_id in &project.containers[&id].sub_containers {
            max_sub = max_sub.max(dfs(project, sub_id, states)?);
        }
        let depth = 1 + max_sub;
        if depth > MAX_CONTAINER_NESTING {
            return Err(Error::InvariantViolation(
                InvariantViolation::ContainerNesting,
            ));
        }
        states.insert(id, State::Visited(depth));
        Ok(depth)
    }

    for &id in project.containers.keys() {
        dfs(project, id, &mut states)?;
    }
    Ok(())
}

pub(crate) fn validate_take_lanes(project: &Project) -> Result<()> {
    if project.take_lanes.len() > MAX_TAKE_LANES {
        return Err(Error::LimitExceeded("take lanes"));
    }
    for lane in project.take_lanes.values() {
        if !project.index.contains_key(&lane.track) {
            return Err(Error::MissingTrack(lane.track));
        }
        validate_track_name(&lane.name)?;
        if let Some(cid) = lane.source_clip {
            let (ctrack, _, _) = project
                .arranged_clip_span(cid)
                .ok_or(Error::MissingClip(cid))?;
            if ctrack != lane.track {
                return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
            }
        }
        validate_comp_ranges(project, lane.track, &lane.active_ranges)?;
    }
    Ok(())
}
