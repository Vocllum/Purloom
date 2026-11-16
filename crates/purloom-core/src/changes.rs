use std::collections::{BTreeMap, BTreeSet};

use crate::command::{Direction, Edit, Step};
use crate::{Addr, ClipId, LaneId, Target, TrackId, TrackMix};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangeSet {
    pub params: Vec<(Target, f64)>,
    pub lanes: BTreeSet<LaneId>,
    pub notes: BTreeSet<ClipId>,
    pub tracks: BTreeSet<TrackId>,
    pub global: bool,
    pub transport: bool,
    pub presentation: bool,
    pub created: Vec<u64>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
            && self.lanes.is_empty()
            && self.notes.is_empty()
            && self.tracks.is_empty()
            && !self.global
            && !self.transport
            && !self.presentation
            && self.created.is_empty()
    }

    pub fn merge(&mut self, other: Self) {
        self.params.extend(other.params);
        self.lanes.extend(other.lanes);
        self.notes.extend(other.notes);
        self.tracks.extend(other.tracks);
        self.global |= other.global;
        self.transport |= other.transport;
        self.presentation |= other.presentation;
        self.created.extend(other.created);
        self.keep_last_params();
    }

    pub(crate) fn keep_last_params(&mut self) {
        if self.params.len() < 2 {
            return;
        }
        let mut last = BTreeMap::new();
        for (index, (target, _)) in self.params.iter().enumerate() {
            last.insert(target, index);
        }
        let keep: Vec<bool> = self
            .params
            .iter()
            .enumerate()
            .map(|(index, (target, _))| last[target] == index)
            .collect();
        let mut index = 0;
        self.params.retain(|_| {
            index += 1;
            keep[index - 1]
        });
    }

    fn touch(&mut self, track: Option<TrackId>) {
        self.tracks.extend(track);
    }

    fn mix(&mut self, id: TrackId, mix: TrackMix, old: TrackMix) {
        if mix.gain != old.gain {
            self.params.push((Target::Gain(id), f64::from(mix.gain)));
        }
        if mix.pan != old.pan {
            self.params.push((Target::Pan(id), f64::from(mix.pan)));
        }
        self.global |= mix.mute != old.mute || mix.solo != old.solo;
    }
}

impl Step {
    pub(crate) fn classify(&self, direction: Direction, out: &mut ChangeSet) {
        let (edit, before) = match direction {
            Direction::Redo => (&self.forward, &self.inverse),
            Direction::Undo => (&self.inverse, &self.forward),
        };
        edit.classify(before, self.track, out);
        if direction == Direction::Redo {
            out.created.extend(self.forward.allocated());
        }
    }
}

impl Edit {
    pub(crate) fn classify(&self, before: &Self, track: Option<TrackId>, out: &mut ChangeSet) {
        match self {
            Self::RestoreTrack { .. }
            | Self::RemoveTrack { .. }
            | Self::RestoreAsset { .. }
            | Self::RemoveAsset { .. } => out.global = true,
            Self::MoveTrack { .. } | Self::SetTempoMap { .. } | Self::SetMeterMap { .. } => {
                out.global |= self != before;
            }
            Self::RenameTrack { .. } => out.presentation |= self != before,
            Self::SetLoopRange(_) => out.transport |= self != before,
            Self::SetTrackMix { id, mix } => {
                if let Self::SetTrackMix { mix: old, .. } = before {
                    out.mix(*id, *mix, *old);
                }
            }
            Self::RestoreClip { clip } => {
                out.tracks.insert(clip.track);
            }
            Self::RestoreDevice { track, .. } => {
                out.tracks.insert(*track);
            }
            Self::RemoveClip { .. } | Self::RemoveDevice { .. } => out.touch(track),
            Self::TrimClip { .. } | Self::SetDeviceEnabled { .. } => {
                if self != before {
                    out.touch(track);
                }
            }
            Self::MoveClip { track: to, .. } | Self::MoveDevice { track: to, .. } => {
                if self != before {
                    out.tracks.insert(*to);
                    if let Self::MoveClip { track: from, .. }
                    | Self::MoveDevice { track: from, .. } = before
                    {
                        out.tracks.insert(*from);
                    }
                }
            }
            Self::SetDeviceParam { id, key, value } => match (before, value) {
                (Self::SetDeviceParam { value: old, .. }, value) if old == value => {}
                (_, Some(value)) => out.params.push((
                    Target::Param(Addr {
                        device: *id,
                        key: key.clone(),
                    }),
                    *value,
                )),
                (_, None) => out.touch(track),
            },
        }
    }

    pub(crate) fn allocated(&self) -> Option<u64> {
        match self {
            Self::RestoreTrack { track, .. } => Some(track.id.0),
            Self::RestoreAsset { asset } => Some(asset.id.0),
            Self::RestoreClip { clip } => Some(clip.id.0),
            Self::RestoreDevice { device, .. } => Some(device.id.0),
            Self::RemoveTrack { .. }
            | Self::RenameTrack { .. }
            | Self::MoveTrack { .. }
            | Self::SetTrackMix { .. }
            | Self::RemoveAsset { .. }
            | Self::RemoveClip { .. }
            | Self::MoveClip { .. }
            | Self::TrimClip { .. }
            | Self::SetTempoMap { .. }
            | Self::SetMeterMap { .. }
            | Self::SetLoopRange(_)
            | Self::RemoveDevice { .. }
            | Self::MoveDevice { .. }
            | Self::SetDeviceEnabled { .. }
            | Self::SetDeviceParam { .. } => None,
        }
    }
}
