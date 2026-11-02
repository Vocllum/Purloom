use crate::{Asset, AssetId, Clip, ClipId, Project, Result, Track, TrackId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    AddTrack {
        name: String,
    },
    AddAsset {
        rel_path: String,
        content_hash: String,
        channels: u16,
        frames: i64,
    },
    AddClip {
        track: TrackId,
        asset: AssetId,
        start: i64,
        src_offset: i64,
        length: i64,
    },
    RemoveClip {
        id: ClipId,
    },
    MoveClip {
        id: ClipId,
        track: TrackId,
        start: i64,
    },
    TrimClip {
        id: ClipId,
        start: i64,
        src_offset: i64,
        length: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    forward: Edit,
    inverse: Edit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Edit {
    RestoreTrack {
        track: Track,
        position: usize,
    },
    RemoveTrack {
        id: TrackId,
    },
    RestoreAsset {
        asset: Asset,
    },
    RemoveAsset {
        id: AssetId,
    },
    RestoreClip {
        clip: Clip,
    },
    RemoveClip {
        id: ClipId,
    },
    MoveClip {
        id: ClipId,
        track: TrackId,
        start: i64,
    },
    TrimClip {
        id: ClipId,
        start: i64,
        src_offset: i64,
        length: i64,
    },
}

impl Applied {
    pub fn undo(&self, project: &mut Project) -> Result<()> {
        self.inverse.apply(project)
    }

    pub fn redo(&self, project: &mut Project) -> Result<()> {
        self.forward.apply(project)
    }

    pub(crate) fn coalesce_move(&mut self, later: &Self) -> bool {
        if matches!(
            (&self.forward, &later.forward),
            (Edit::MoveClip { id: first, .. }, Edit::MoveClip { id: last, .. }) if first == last
        ) {
            self.forward = later.forward.clone();
            true
        } else {
            false
        }
    }
}

impl Edit {
    fn apply(&self, project: &mut Project) -> Result<()> {
        match self {
            Self::RestoreTrack { track, position } => {
                project.restore_track(track.clone(), *position)
            }
            Self::RemoveTrack { id } => project.remove_track(*id).map(|_| ()),
            Self::RestoreAsset { asset } => project.restore_asset(asset.clone()),
            Self::RemoveAsset { id } => project.remove_asset(*id).map(|_| ()),
            Self::RestoreClip { clip } => project.restore_clip(*clip),
            Self::RemoveClip { id } => project.remove_clip(*id).map(|_| ()),
            Self::MoveClip { id, track, start } => project.set_clip_position(*id, *track, *start),
            Self::TrimClip {
                id,
                start,
                src_offset,
                length,
            } => project.set_clip_trim(*id, *start, *src_offset, *length),
        }
    }
}

impl Project {
    pub fn apply(&mut self, command: Command) -> Result<Applied> {
        let (forward, inverse) = match command {
            Command::AddTrack { name } => {
                let position = self.tracks.len();
                let id = self.add_track(name)?;
                (
                    Edit::RestoreTrack {
                        track: self.tracks[position].clone(),
                        position,
                    },
                    Edit::RemoveTrack { id },
                )
            }
            Command::AddAsset {
                rel_path,
                content_hash,
                channels,
                frames,
            } => {
                let id = self.add_asset(rel_path, content_hash, channels, frames)?;
                (
                    Edit::RestoreAsset {
                        asset: self.assets[&id].clone(),
                    },
                    Edit::RemoveAsset { id },
                )
            }
            Command::AddClip {
                track,
                asset,
                start,
                src_offset,
                length,
            } => {
                let id = self.add_clip(track, asset, start, src_offset, length)?;
                (
                    Edit::RestoreClip {
                        clip: self.clips[&id],
                    },
                    Edit::RemoveClip { id },
                )
            }
            Command::RemoveClip { id } => {
                let clip = self.remove_clip(id)?;
                (Edit::RemoveClip { id }, Edit::RestoreClip { clip })
            }
            Command::MoveClip { id, track, start } => {
                let old = self
                    .clips
                    .get(&id)
                    .copied()
                    .ok_or(crate::Error::MissingClip(id))?;
                self.set_clip_position(id, track, start)?;
                (
                    Edit::MoveClip { id, track, start },
                    Edit::MoveClip {
                        id,
                        track: old.track,
                        start: old.start,
                    },
                )
            }
            Command::TrimClip {
                id,
                start,
                src_offset,
                length,
            } => {
                let old = self
                    .clips
                    .get(&id)
                    .copied()
                    .ok_or(crate::Error::MissingClip(id))?;
                self.set_clip_trim(id, start, src_offset, length)?;
                (
                    Edit::TrimClip {
                        id,
                        start,
                        src_offset,
                        length,
                    },
                    Edit::TrimClip {
                        id,
                        start: old.start,
                        src_offset: old.src_offset,
                        length: old.length,
                    },
                )
            }
        };
        Ok(Applied { forward, inverse })
    }
}
