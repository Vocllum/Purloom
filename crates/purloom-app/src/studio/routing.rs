use std::collections::BTreeSet;

use purloom_core::{Command, Error, Project, Track, TrackId, MAX_GAIN, MAX_SENDS_PER_TRACK};

pub use purloom_core::{
    SendSpec, SendTap, TrackInputSource, TrackIoRoute, TrackKind, TrackOutputDest,
};

use super::{refused, Studio};
use crate::editor::Applied;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackOutputChoice {
    pub dest: TrackOutputDest,
    pub label: String,
}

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

    pub fn track_io(&self, id: TrackId) -> TrackIoRoute {
        if !self.is_open() {
            return TrackIoRoute::default();
        }
        let mut route = self.project.track_io_route(id).copied().unwrap_or_default();
        if route.output == TrackOutputDest::ParentOrMaster {
            if let Some(parent) = self.project.track(id).and_then(|t| t.parent_group) {
                route.output = TrackOutputDest::Track(parent);
            }
        }
        route
    }

    pub fn set_track_io(&mut self, id: TrackId, io: TrackIoRoute) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(track) = self.project.track(id).cloned() else {
            return Applied::failed(&Error::MissingTrack(id));
        };
        if let Err(err) = self.project.validate_track_io_route(id, &io) {
            return Applied::failed(&err);
        }
        let mut commands = Vec::new();
        if matches!(track.kind, TrackKind::AudioOrInstrument | TrackKind::Group) {
            let desired_parent = match io.output {
                TrackOutputDest::Track(gid)
                    if self
                        .project
                        .track(gid)
                        .is_some_and(|t| t.kind == TrackKind::Group) =>
                {
                    Some(gid)
                }
                _ => None,
            };
            if track.parent_group != desired_parent {
                commands.push(Command::SetTrackParent {
                    id,
                    parent: desired_parent,
                });
            }
        }
        commands.push(Command::SetTrackIo { id, io });
        if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        }
    }

    pub fn available_output_targets(&self, track_id: TrackId) -> Vec<TrackOutputChoice> {
        let mut out = vec![
            TrackOutputChoice {
                dest: TrackOutputDest::ParentOrMaster,
                label: "Parent / Master".to_owned(),
            },
            TrackOutputChoice {
                dest: TrackOutputDest::Master,
                label: "Master".to_owned(),
            },
        ];
        if !self.is_open() {
            return out;
        }
        for candidate in self.project.tracks() {
            if candidate.kind != TrackKind::Group || candidate.id == track_id {
                continue;
            }
            // Prevent cycle: skip groups that are descendants of track_id
            let mut cur = candidate.parent_group;
            let mut is_descendant = false;
            let mut hops = 0;
            while let Some(pid) = cur {
                if pid == track_id {
                    is_descendant = true;
                    break;
                }
                hops += 1;
                if hops > 32 {
                    break;
                }
                cur = self.project.track(pid).and_then(|t| t.parent_group);
            }
            if !is_descendant {
                out.push(TrackOutputChoice {
                    dest: TrackOutputDest::Track(candidate.id),
                    label: candidate.name.clone(),
                });
            }
        }
        out.push(TrackOutputChoice {
            dest: TrackOutputDest::HardwareStereo { pair: 0 },
            label: "Ext. Out 1/2".to_owned(),
        });
        out.push(TrackOutputChoice {
            dest: TrackOutputDest::None,
            label: "No Output".to_owned(),
        });
        out
    }

    pub fn available_send_targets(&self, track_id: TrackId) -> Vec<(TrackId, String)> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .tracks()
            .iter()
            .filter(|t| t.kind == TrackKind::Return && t.id != track_id)
            .map(|t| (t.id, t.name.clone()))
            .collect()
    }

    pub fn add_send(&mut self, track_id: TrackId, target: Option<TrackId>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(track) = self.project.track(track_id).cloned() else {
            return Applied::failed(&Error::MissingTrack(track_id));
        };
        if track.sends.len() >= MAX_SENDS_PER_TRACK {
            return Applied::failed(&"maximum sends per track reached");
        }
        let mut commands = Vec::new();
        let target_id = match target {
            Some(tid) => {
                if self
                    .project
                    .track(tid)
                    .is_none_or(|t| t.kind != TrackKind::Return)
                {
                    return Applied::failed(&"send target must be a Return track");
                }
                tid
            }
            None => {
                if let Some(existing) = self.project.tracks().iter().find(|t| {
                    t.kind == TrackKind::Return
                        && t.id != track_id
                        && !track.sends.iter().any(|s| s.target == t.id)
                }) {
                    existing.id
                } else {
                    let existing_names: std::collections::BTreeSet<&str> = self
                        .project
                        .tracks()
                        .iter()
                        .filter(|t| t.kind == TrackKind::Return)
                        .map(|t| t.name.as_str())
                        .collect();
                    let name = (0_usize..26)
                        .map(|idx| format!("Return {}", char::from(b'A' + idx as u8)))
                        .chain((27_usize..).map(|idx| format!("Return {idx}")))
                        .find(|candidate| !existing_names.contains(candidate.as_str()))
                        .unwrap_or_else(|| "Return".to_owned());
                    let new_id = TrackId(self.project.next_id());
                    commands.push(Command::AddTrackWithKind {
                        name,
                        kind: TrackKind::Return,
                        parent_group: None,
                    });
                    new_id
                }
            }
        };
        let mut sends = track.sends;
        sends.push(SendSpec {
            target: target_id,
            gain: 0.25,
            tap: SendTap::PostFader,
            enabled: true,
        });
        commands.push(Command::SetTrackSends {
            id: track_id,
            sends,
        });
        if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        }
    }

    pub fn remove_send(&mut self, track_id: TrackId, index: usize) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(track) = self.project.track(track_id) else {
            return Applied::failed(&Error::MissingTrack(track_id));
        };
        if index >= track.sends.len() {
            return Applied::failed(&"send index out of range");
        }
        let mut sends = track.sends.clone();
        sends.remove(index);
        self.commit(Command::SetTrackSends {
            id: track_id,
            sends,
        })
    }

    pub fn set_send_gain(&mut self, track_id: TrackId, index: usize, gain: f32) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(track) = self.project.track(track_id) else {
            return Applied::failed(&Error::MissingTrack(track_id));
        };
        if index >= track.sends.len() {
            return Applied::failed(&"send index out of range");
        }
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, MAX_GAIN)
        } else {
            return Applied::failed(&"send gain must be finite");
        };
        let mut sends = track.sends.clone();
        sends[index].gain = clamped;
        self.commit(Command::SetTrackSends {
            id: track_id,
            sends,
        })
    }

    pub fn set_send_tap(&mut self, track_id: TrackId, index: usize, tap: SendTap) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(track) = self.project.track(track_id) else {
            return Applied::failed(&Error::MissingTrack(track_id));
        };
        if index >= track.sends.len() {
            return Applied::failed(&"send index out of range");
        }
        let mut sends = track.sends.clone();
        sends[index].tap = tap;
        self.commit(Command::SetTrackSends {
            id: track_id,
            sends,
        })
    }

    pub fn set_send_enabled(&mut self, track_id: TrackId, index: usize, enabled: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(track) = self.project.track(track_id) else {
            return Applied::failed(&Error::MissingTrack(track_id));
        };
        if index >= track.sends.len() {
            return Applied::failed(&"send index out of range");
        }
        let mut sends = track.sends.clone();
        sends[index].enabled = enabled;
        self.commit(Command::SetTrackSends {
            id: track_id,
            sends,
        })
    }
}
