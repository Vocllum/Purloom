use std::collections::BTreeSet;

use purloom_core::{Command, Project, Track, TrackId};

pub use purloom_core::{SendSpec, SendTap, TrackKind};

use super::Studio;
use crate::editor::Applied;

#[derive(Clone, Debug, PartialEq)]
pub struct TrackGroupSummary {
    pub track: TrackId,
    pub kind: TrackKind,
    pub parent_group: Option<TrackId>,
    pub children: Vec<TrackId>,
    pub sends: Vec<SendSpec>,
    pub depth: usize,
}

fn group_depth(project: &Project, mut parent: Option<TrackId>) -> usize {
    let mut depth = 0usize;
    let mut visited = BTreeSet::new();
    while let Some(pid) = parent {
        if !visited.insert(pid) {
            break;
        }
        depth += 1;
        parent = project.track(pid).and_then(|track| track.parent_group);
    }
    depth
}

fn summarize_track(project: &Project, track: &Track) -> TrackGroupSummary {
    TrackGroupSummary {
        track: track.id,
        kind: track.kind,
        parent_group: track.parent_group,
        children: project
            .child_tracks(track.id)
            .map(|child| child.id)
            .collect(),
        sends: track.sends.clone(),
        depth: group_depth(project, track.parent_group),
    }
}

impl Studio {
    pub fn track_kind(&self, id: TrackId) -> Option<TrackKind> {
        self.is_open()
            .then(|| self.project.track(id).map(|track| track.kind))
            .flatten()
    }

    pub fn track_parent_group(&self, id: TrackId) -> Option<TrackId> {
        self.is_open()
            .then(|| self.project.track(id).and_then(|track| track.parent_group))
            .flatten()
    }

    pub fn child_tracks(&self, group: TrackId) -> Vec<TrackId> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .child_tracks(group)
            .map(|track| track.id)
            .collect()
    }

    pub fn track_sends(&self, id: TrackId) -> Vec<SendSpec> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .track(id)
            .map(|track| track.sends.clone())
            .unwrap_or_default()
    }

    pub fn track_group_summary(&self, id: TrackId) -> Option<TrackGroupSummary> {
        if !self.is_open() {
            return None;
        }
        let track = self.project.track(id)?;
        Some(summarize_track(&self.project, track))
    }

    pub fn track_groups(&self) -> Vec<TrackGroupSummary> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .tracks()
            .iter()
            .map(|track| summarize_track(&self.project, track))
            .collect()
    }

    pub fn topological_mix_order(&self) -> purloom_core::Result<Vec<TrackId>> {
        if !self.is_open() {
            return Ok(Vec::new());
        }
        self.project.topological_mix_order()
    }

    pub fn add_track_with_kind(
        &mut self,
        name: String,
        kind: TrackKind,
        parent_group: Option<TrackId>,
    ) -> Applied {
        self.commit(Command::AddTrackWithKind {
            name,
            kind,
            parent_group,
        })
    }

    pub fn set_track_kind(&mut self, id: TrackId, kind: TrackKind) -> Applied {
        self.commit(Command::SetTrackKind { id, kind })
    }

    pub fn set_track_parent(&mut self, id: TrackId, parent: Option<TrackId>) -> Applied {
        self.commit(Command::SetTrackParent { id, parent })
    }

    pub fn set_track_sends(&mut self, id: TrackId, sends: Vec<SendSpec>) -> Applied {
        self.commit(Command::SetTrackSends { id, sends })
    }
}
