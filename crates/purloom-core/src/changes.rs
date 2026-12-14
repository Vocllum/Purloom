use std::collections::{BTreeMap, BTreeSet};

use crate::command::{Direction, Edit, Step};
use crate::notes::Note;
use crate::suite_index::device_ids;
use crate::suite_ops::Lists;
use crate::{Addr, ClipId, LaneId, LauncherClip, NoteId, Target, TrackId, TrackMix};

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

fn sorted_ids<'a>(notes: impl Iterator<Item = &'a Note>) -> Vec<u64> {
    let mut ids: Vec<u64> = notes.map(|note| note.id.0).collect();
    ids.sort_unstable();
    ids
}

impl Step {
    pub(crate) fn classify(&self, direction: Direction, out: &mut ChangeSet) {
        let (edit, before) = match direction {
            Direction::Redo => (&self.forward, &self.inverse),
            Direction::Undo => (&self.inverse, &self.forward),
        };
        edit.classify(before, self.track, out);
        if direction == Direction::Redo {
            out.created.extend(self.forward.allocated(&self.inverse));
        }
    }
}

impl Edit {
    pub(crate) fn classify(&self, before: &Self, track: Option<TrackId>, out: &mut ChangeSet) {
        match self {
            Self::LauncherSlot { slot, .. } => {
                if self != before {
                    out.tracks.insert(slot.track);
                }
            }
            Self::RestoreTrack { .. }
            | Self::RemoveTrack { .. }
            | Self::RestoreAsset { .. }
            | Self::RemoveAsset { .. } => out.global = true,
            Self::MoveTrack { .. }
            | Self::SetTempoMap { .. }
            | Self::SetMeterMap { .. }
            | Self::SetEdgeFades(_) => {
                out.global |= self != before;
            }
            Self::RenameTrack { .. } | Self::SetNodePosition { .. } => {
                out.presentation |= self != before
            }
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
            Self::TrimClip { .. } | Self::SetAudioRange { .. } | Self::SetDeviceEnabled { .. } => {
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
            Self::NodeSlot { .. }
            | Self::WireSlot { .. }
            | Self::SetLists { .. }
            | Self::SetDeviceAsset { .. }
            | Self::ReplaceInstance { .. } => {
                if self != before {
                    out.touch(track);
                }
            }
            Self::PanelSlot { .. } => out.presentation |= self != before,
            Self::RestoreNoteClip { clip } => {
                out.notes.insert(clip.id);
            }
            Self::RemoveNoteClip { id } => {
                out.notes.insert(*id);
            }
            Self::MoveNoteClip { id, .. } | Self::ResizeNoteClip { id, .. } => {
                if self != before {
                    out.notes.insert(*id);
                }
            }
            Self::RestoreNotes { clip, notes } => {
                if !notes.is_empty() {
                    out.notes.insert(*clip);
                }
            }
            Self::RemoveNotes { clip, ids } => {
                if !ids.is_empty() {
                    out.notes.insert(*clip);
                }
            }
            Self::ReplaceNotes { clip, .. } | Self::UpdateNotes { clip, .. } => {
                if self != before {
                    out.notes.insert(*clip);
                }
            }
            Self::RestoreLane { lane } => {
                out.lanes.insert(lane.id);
            }
            Self::RemoveLane { id } => {
                out.lanes.insert(*id);
            }
            Self::RetargetLane { id, .. } | Self::SpliceLane { id, .. } => {
                if self != before {
                    out.lanes.insert(*id);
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
            Self::RestoreClipPool { .. }
            | Self::RemoveClipPool { .. }
            | Self::SetClipPoolLink { .. }
            | Self::SetTrackKind { .. }
            | Self::SetTrackParent { .. }
            | Self::SetTrackSends { .. }
            | Self::SetCueRouting { .. } => {
                out.global |= self != before;
            }
            Self::SetAudioContent { .. } => {
                if self != before {
                    out.touch(track);
                    out.global = true;
                }
            }
            Self::RestoreContainer { container } => {
                out.tracks.insert(container.track);
            }
            Self::RemoveContainer { .. } => out.touch(track),
            Self::SetContainer { container } => {
                if self != before {
                    out.tracks.insert(container.track);
                    if let Self::SetContainer { container: old } = before {
                        out.tracks.insert(old.track);
                    }
                }
            }
            Self::RestoreTakeLane { lane } => {
                out.tracks.insert(lane.track);
            }
            Self::RemoveTakeLane { .. }
            | Self::SetTakeLaneSourceClip { .. }
            | Self::SetCompRegion { .. } => {
                if self != before {
                    out.touch(track);
                    out.global = true;
                }
            }
            Self::SetClipMixProps { .. } | Self::SetClipWarpSpec { .. } => {
                if self != before {
                    out.touch(track);
                    if track.is_none() {
                        out.global = true;
                    }
                }
            }
            Self::SetNoteExpression { .. }
            | Self::SetSegmentCurve { .. }
            | Self::SetCurveLane { .. } => {
                out.global |= self != before;
            }
            Self::SetDeviceSurface { .. }
            | Self::SetPanelSurface { .. }
            | Self::SetProjectStudioFlags { .. }
            | Self::SetTrackUiMeta { .. }
            | Self::SetClipColor { .. } => {
                out.presentation |= self != before;
            }
            Self::SetSavedInsert { .. } => {
                if self != before {
                    out.touch(track);
                }
            }
            Self::SetTrackIo { .. } => {
                if self != before {
                    out.touch(track);
                    out.global = true;
                }
            }
        }
    }

    pub(crate) fn allocated(&self, before: &Self) -> Vec<u64> {
        match self {
            Self::LauncherSlot { clip, .. } => clip.iter().flat_map(LauncherClip::ids).collect(),
            Self::RestoreTrack { track, .. } => vec![track.id.0],
            Self::RestoreAsset { asset } => vec![asset.id.0],
            Self::RestoreClip { clip } => vec![clip.id.0],
            Self::RestoreDevice { device, .. } => device_ids(device),
            Self::NodeSlot {
                node: Some(node),
                wires,
                ..
            } if matches!(before, Self::NodeSlot { node: None, .. }) => device_ids(node)
                .into_iter()
                .chain(wires.iter().map(|(_, wire)| wire.id.0))
                .collect(),
            Self::WireSlot {
                wire: Some(wire), ..
            } if matches!(before, Self::WireSlot { wire: None, .. }) => vec![wire.id.0],
            Self::PanelSlot {
                panel: Some(panel), ..
            } if matches!(before, Self::PanelSlot { panel: None, .. }) => vec![panel.id.0],
            Self::SetLists {
                lists: Lists::Presets(new),
                ..
            } => match before {
                Self::SetLists {
                    lists: Lists::Presets(old),
                    ..
                } => new
                    .iter()
                    .filter(|preset| old.iter().all(|known| known.id != preset.id))
                    .map(|preset| preset.id.0)
                    .collect(),
                _ => Vec::new(),
            },
            Self::ReplaceInstance { instance, .. } => match before {
                Self::ReplaceInstance { instance: old, .. } => {
                    let known: BTreeSet<u64> = old.inner_ids().into_iter().collect();
                    instance
                        .inner_ids()
                        .into_iter()
                        .filter(|id| !known.contains(id))
                        .collect()
                }
                _ => Vec::new(),
            },
            Self::RestoreNoteClip { clip } => vec![clip.id.0],
            Self::RestoreNotes { notes, .. } => sorted_ids(notes.iter()),
            Self::RestoreLane { lane } => vec![lane.id.0],
            Self::RestoreContainer { container } => vec![container.id.0],
            Self::RestoreTakeLane { lane } => vec![lane.id.0],
            Self::ReplaceNotes { notes, .. } => match before {
                Self::ReplaceNotes { notes: old, .. } => {
                    let known: BTreeSet<NoteId> = old.iter().map(|note| note.id).collect();
                    sorted_ids(notes.iter().filter(|note| !known.contains(&note.id)))
                }
                _ => Vec::new(),
            },
            Self::NodeSlot { .. }
            | Self::WireSlot { .. }
            | Self::PanelSlot { .. }
            | Self::SetLists { .. }
            | Self::RemoveNoteClip { .. }
            | Self::MoveNoteClip { .. }
            | Self::ResizeNoteClip { .. }
            | Self::RemoveNotes { .. }
            | Self::UpdateNotes { .. }
            | Self::RemoveLane { .. }
            | Self::RetargetLane { .. }
            | Self::SpliceLane { .. }
            | Self::RemoveTrack { .. }
            | Self::RenameTrack { .. }
            | Self::SetNodePosition { .. }
            | Self::MoveTrack { .. }
            | Self::SetTrackMix { .. }
            | Self::RemoveAsset { .. }
            | Self::RemoveClip { .. }
            | Self::MoveClip { .. }
            | Self::TrimClip { .. }
            | Self::SetAudioRange { .. }
            | Self::SetTempoMap { .. }
            | Self::SetMeterMap { .. }
            | Self::SetLoopRange(_)
            | Self::SetEdgeFades(_)
            | Self::RemoveDevice { .. }
            | Self::MoveDevice { .. }
            | Self::SetDeviceEnabled { .. }
            | Self::SetDeviceAsset { .. }
            | Self::SetDeviceParam { .. }
            | Self::RestoreClipPool { .. }
            | Self::RemoveClipPool { .. }
            | Self::SetClipPoolLink { .. }
            | Self::SetAudioContent { .. }
            | Self::RemoveContainer { .. }
            | Self::SetContainer { .. }
            | Self::RemoveTakeLane { .. }
            | Self::SetTakeLaneSourceClip { .. }
            | Self::SetCompRegion { .. }
            | Self::SetTrackKind { .. }
            | Self::SetTrackParent { .. }
            | Self::SetTrackSends { .. }
            | Self::SetCueRouting { .. }
            | Self::SetClipMixProps { .. }
            | Self::SetNoteExpression { .. }
            | Self::SetSegmentCurve { .. }
            | Self::SetCurveLane { .. }
            | Self::SetClipWarpSpec { .. }
            | Self::SetDeviceSurface { .. }
            | Self::SetPanelSurface { .. }
            | Self::SetProjectStudioFlags { .. }
            | Self::SetTrackUiMeta { .. }
            | Self::SetTrackIo { .. }
            | Self::SetSavedInsert { .. }
            | Self::SetClipColor { .. } => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::NoteClip;
    use crate::Tick;

    #[test]
    #[rustfmt::skip]
    fn a_restored_note_clip_allocates_its_clip_id_and_no_row_id() {
        let row = |id| Note { id: NoteId(id), start: Tick(0), length: Tick(1), key: 60, velocity: 100 };
        let clip = NoteClip { id: ClipId(9), track: TrackId(1), start: Tick(0), length: Tick(10), notes: vec![row(12), row(11)] };
        let before = Edit::RemoveNoteClip { id: ClipId(9) };
        assert_eq!(Edit::RestoreNoteClip { clip }.allocated(&before), [9]);
    }
}
