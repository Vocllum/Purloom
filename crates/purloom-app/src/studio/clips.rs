use purloom_core::{ClipId, Command, LaneId, LauncherSlot, Tick, TrackId};

pub use purloom_core::{
    ClipCopyMode, ClipPool, ClipPoolId, ClipPoolKind, ContainerChild, ContainerClip, ContainerId,
    ShareMode, TakeLane,
};

use super::Studio;
use crate::editor::Applied;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipPoolSummary {
    pub id: ClipPoolId,
    pub kind: ClipPoolKind,
    pub members: Vec<ClipId>,
}

impl Studio {
    pub fn clip_share_mode(&self, id: ClipId) -> ShareMode {
        if !self.is_open() {
            return ShareMode::Independent;
        }
        self.project.share_mode(id)
    }

    pub fn clip_pool_members(&self, pool: ClipPoolId) -> Vec<ClipId> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project.pool_members(pool)
    }

    pub fn clip_pools(&self) -> Vec<ClipPoolSummary> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .clip_pools()
            .values()
            .map(|pool| ClipPoolSummary {
                id: pool.id,
                kind: pool.kind,
                members: self.project.pool_members(pool.id),
            })
            .collect()
    }

    pub fn container(&self, id: ContainerId) -> Option<&ContainerClip> {
        self.is_open().then(|| self.project.container(id)).flatten()
    }

    pub fn containers(&self) -> Vec<ContainerClip> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project.containers().values().cloned().collect()
    }

    pub fn container_of_clip(&self, id: ClipId) -> Option<ContainerId> {
        self.is_open()
            .then(|| self.project.container_of_clip(id))
            .flatten()
    }

    pub fn take_lanes(&self, track: TrackId) -> Vec<TakeLane> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .take_lanes()
            .values()
            .filter(|lane| lane.track == track)
            .cloned()
            .collect()
    }

    pub fn duplicate_clip_linked(&mut self, id: ClipId, track: TrackId, start: Tick) -> Applied {
        self.commit(Command::DuplicateClipLinked { id, track, start })
    }

    pub fn link_clips(&mut self, source: ClipId, target: ClipId) -> Applied {
        self.commit(Command::LinkClips { source, target })
    }

    pub fn make_clip_unique(&mut self, id: ClipId) -> Applied {
        self.commit(Command::MakeClipUnique { id })
    }

    pub fn copy_to_launcher_mode(
        &mut self,
        clip: ClipId,
        slot: LauncherSlot,
        mode: ClipCopyMode,
    ) -> Applied {
        self.commit(Command::CopyToLauncherMode { clip, slot, mode })
    }

    pub fn copy_to_arranger_mode(
        &mut self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
        mode: ClipCopyMode,
    ) -> Applied {
        self.commit(Command::CopyToArrangerMode {
            slot,
            track,
            start,
            mode,
        })
    }

    pub fn nest_clips_to_container(&mut self, track: TrackId, children: Vec<ClipId>) -> Applied {
        self.commit(Command::NestClipsToContainer { track, children })
    }

    pub fn add_container_child(
        &mut self,
        container: ContainerId,
        child: ContainerChild,
    ) -> Applied {
        self.commit(Command::AddContainerChild { container, child })
    }

    pub fn remove_container_child(
        &mut self,
        container: ContainerId,
        child: ContainerChild,
    ) -> Applied {
        self.commit(Command::RemoveContainerChild { container, child })
    }

    pub fn move_container(&mut self, id: ContainerId, track: TrackId, start: Tick) -> Applied {
        self.commit(Command::MoveContainer { id, track, start })
    }

    pub fn resize_container(&mut self, id: ContainerId, length: Tick) -> Applied {
        self.commit(Command::ResizeContainer { id, length })
    }

    pub fn unpack_container(&mut self, id: ContainerId) -> Applied {
        self.commit(Command::UnpackContainer { id })
    }

    pub fn add_take_lane(&mut self, track: TrackId, name: String) -> Applied {
        self.commit(Command::AddTakeLane { track, name })
    }

    pub fn set_comp_region(
        &mut self,
        take_lane: LaneId,
        active_ranges: Vec<(Tick, Tick, ClipId)>,
    ) -> Applied {
        self.commit(Command::SetCompRegion {
            take_lane,
            active_ranges,
        })
    }

    pub fn remove_take_lane(&mut self, id: LaneId) -> Applied {
        self.commit(Command::RemoveTakeLane { id })
    }
}
