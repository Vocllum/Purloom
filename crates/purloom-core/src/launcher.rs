use std::collections::BTreeMap;

use crate::command::{owned_step, Edit, Step};
use crate::model::{validate_source_range, RateViews};
use crate::notes::{check_clip_span, check_note_counts, check_rows};
use crate::{
    Clip, ClipId, Command, Error, InvariantViolation, NewNote, Note, NoteClip, NoteId, Project,
    Result, Tick, TrackId,
};

pub const MAX_LAUNCHER_SLOTS: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LauncherSlot {
    pub track: TrackId,
    pub scene: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherClip {
    Audio(Clip),
    Notes(NoteClip),
}

impl LauncherClip {
    pub fn id(&self) -> ClipId {
        match self {
            Self::Audio(clip) => clip.id,
            Self::Notes(clip) => clip.id,
        }
    }

    pub(crate) fn notes(&self) -> &[Note] {
        match self {
            Self::Audio(_) => &[],
            Self::Notes(clip) => clip.notes(),
        }
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        std::iter::once(self.id().0).chain(self.notes().iter().map(|note| note.id.0))
    }
}

impl Project {
    pub fn launcher_slots(&self) -> &BTreeMap<LauncherSlot, LauncherClip> {
        &self.launcher_slots
    }

    pub fn launcher_on_track(
        &self,
        track: TrackId,
    ) -> impl Iterator<Item = (LauncherSlot, &LauncherClip)> {
        let first = LauncherSlot { track, scene: 0 };
        let last = LauncherSlot {
            track,
            scene: u32::MAX,
        };
        self.launcher_slots
            .range(first..=last)
            .map(|(&slot, clip)| (slot, clip))
    }

    pub(crate) fn validate_launcher_clip(
        &self,
        slot: LauncherSlot,
        clip: &LauncherClip,
    ) -> Result<()> {
        if !self.index.contains_key(&slot.track) {
            return Err(Error::MissingTrack(slot.track));
        }
        let (track, start) = match clip {
            LauncherClip::Audio(clip) => {
                let asset = self
                    .assets
                    .get(&clip.asset)
                    .ok_or(Error::MissingAsset(clip.asset))?;
                validate_source_range(clip, asset)?;
                (clip.track, clip.start)
            }
            LauncherClip::Notes(clip) => {
                check_clip_span(Tick::ZERO, clip.length)?;
                check_rows(clip.notes())?;
                (clip.track, clip.start)
            }
        };
        if track != slot.track || start != Tick::ZERO {
            return Err(Error::InvariantViolation(InvariantViolation::LauncherSlot));
        }
        Ok(())
    }

    pub(crate) fn apply_launcher_edit(
        &mut self,
        slot: LauncherSlot,
        clip: Option<LauncherClip>,
    ) -> Result<Edit> {
        if !self.index.contains_key(&slot.track) {
            return Err(Error::MissingTrack(slot.track));
        }
        if let Some(clip) = &clip {
            self.validate_launcher_clip(slot, clip)?;
            let old = self.launcher_slots.get(&slot);
            if old.is_none() && self.launcher_slots.len() >= MAX_LAUNCHER_SLOTS {
                return Err(Error::LimitExceeded("launcher slots"));
            }
            let replaced = old.map_or(0, |clip| clip.notes().len());
            let count = self.note_clip_count()
                + usize::from(matches!(clip, LauncherClip::Notes(_)))
                - usize::from(matches!(old, Some(LauncherClip::Notes(_))));
            let notes = self.note_count() - replaced + clip.notes().len();
            check_note_counts(count, clip.notes().len(), notes)?;
            self.validate_restore_id(clip.id().0)?;
            if self
                .note_clips
                .values()
                .any(|arranged| arranged.notes().iter().any(|note| note.id.0 == clip.id().0))
            {
                return Err(Error::DuplicateId { id: clip.id().0 });
            }
            self.check_new_note_ids(clip.notes(), None, Some(clip.id()))?;
        }
        let old = match clip {
            Some(clip) => {
                self.launcher_ids.extend(clip.ids());
                self.launcher_slots.insert(slot, clip)
            }
            None => self.launcher_slots.remove(&slot),
        };
        for id in old.iter().flat_map(LauncherClip::ids) {
            self.launcher_ids.remove(&id);
        }
        Ok(Edit::LauncherSlot { slot, clip: old })
    }

    pub(crate) fn copy_to_launcher(&mut self, source: ClipId, slot: LauncherSlot) -> Result<Step> {
        let next = self.next_id;
        let result = self
            .copy_launcher_clip(source, slot.track)
            .and_then(|clip| {
                let inverse = self.apply_launcher_edit(slot, Some(clip.clone()))?;
                let forward = Edit::LauncherSlot {
                    slot,
                    clip: Some(clip),
                };
                Ok(owned_step(slot.track, forward, inverse))
            });
        if result.is_err() {
            self.next_id = next;
        }
        result
    }

    fn copy_launcher_clip(&mut self, source: ClipId, track: TrackId) -> Result<LauncherClip> {
        if let Some(clip) = self.clips.get(&source).copied() {
            let id = ClipId(self.allocate_id()?);
            return Ok(LauncherClip::Audio(Clip {
                id,
                track,
                start: Tick::ZERO,
                ..clip
            }));
        }
        let mut clip = self
            .note_clip(source)
            .cloned()
            .ok_or(Error::MissingClip(source))?;
        clip.id = ClipId(self.allocate_id()?);
        clip.track = track;
        clip.start = Tick::ZERO;
        for note in &mut clip.notes {
            note.id = NoteId(self.allocate_id()?);
        }
        Ok(LauncherClip::Notes(clip))
    }

    pub(crate) fn arranger_copy(
        &self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
    ) -> Result<Command> {
        let clip = self
            .launcher_slots
            .get(&slot)
            .ok_or(Error::MissingLauncherSlot(slot))?;
        Ok(match clip {
            LauncherClip::Audio(clip) => Command::AddClip {
                track,
                asset: clip.asset,
                start,
                source_offset: clip.source_offset,
                source_frames: clip.source_frames,
            },
            LauncherClip::Notes(clip) => Command::Batch(vec![
                Command::AddNoteClip {
                    track,
                    start,
                    length: clip.length,
                },
                Command::AddNotes {
                    clip: ClipId(self.next_id),
                    notes: clip
                        .notes()
                        .iter()
                        .map(|note| NewNote {
                            start: note.start,
                            length: note.length,
                            key: note.key,
                            velocity: note.velocity,
                        })
                        .collect(),
                },
            ]),
        })
    }

    pub fn launcher_length(&self, slot: LauncherSlot) -> Option<Tick> {
        match self.launcher_slots.get(&slot)? {
            LauncherClip::Audio(clip) => self.checked_end(clip, &mut RateViews::default()).ok(),
            LauncherClip::Notes(clip) => Some(clip.length),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load_from_str, required_reader, save_to_string, validate_project, History};

    #[test]
    fn launcher_files_require_their_reader_and_validate_references_atomically() {
        let mut project = Project::new();
        let track = project.add_track("Audio").unwrap();
        let asset = project
            .add_asset("audio/shared.wav", "a".repeat(64), 1, 48_000, 3_000)
            .unwrap();
        let clip = project.add_clip(track, asset, Tick(120), 200, 500).unwrap();
        let slot = LauncherSlot { track, scene: 14 };
        let mut history = History::new();
        let copy = Command::CopyToLauncher { clip, slot };
        let bad = Command::CopyToLauncher {
            clip,
            slot: LauncherSlot {
                track: TrackId(99),
                scene: 0,
            },
        };
        let before = save_to_string(&project);
        assert!(history
            .do_(&mut project, Command::Batch(vec![copy.clone(), bad]))
            .is_err());
        assert_eq!(save_to_string(&project), before);
        history.do_(&mut project, copy).unwrap();
        history
            .do_(&mut project, Command::RemoveClip { id: clip })
            .unwrap();
        assert!(
            matches!(project.apply(Command::RemoveAsset { id: asset }), Err(Error::AssetInUse(id)) if id == asset)
        );
        assert_eq!(required_reader(&project), 4);
        let serialized = save_to_string(&project);
        let loaded = load_from_str(&serialized).unwrap();
        assert_eq!(loaded, project);
        validate_project(&loaded).unwrap();
        let downgraded = serialized.replace("\"min_reader\": 4", "\"min_reader\": 3");
        assert!(matches!(
            load_from_str(&downgraded),
            Err(Error::InvariantViolation(InvariantViolation::MinReader))
        ));
        let duplicate = serialized.replace("\"id\": 4,", "\"id\": 2,");
        assert!(matches!(
            load_from_str(&duplicate),
            Err(Error::DuplicateId { id: 2 })
        ));
        assert!(history.undo(&mut project).unwrap());
        assert!(history.undo(&mut project).unwrap());
        assert_eq!(required_reader(&project), 1);
    }
}
