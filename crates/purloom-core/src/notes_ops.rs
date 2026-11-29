use std::collections::{BTreeMap, BTreeSet};

use crate::command::{Command, Edit, Step};
use crate::notes::{check_clip_span, check_note_counts, check_rows, NewNote, Note, NoteClip};
use crate::{
    ClipId, Error, LauncherClip, NoteId, Project, Result, Tick, TrackId, MAX_NOTES_PER_CLIP,
    MAX_NOTE_CLIPS,
};

impl Project {
    pub(crate) fn apply_note_command(&mut self, command: Command) -> Result<Step> {
        let next_id = self.next_id;
        let result = self.plan_note(command).and_then(|forward| {
            let inverse = self.apply_note_edit(&forward, true)?;
            Ok(Step {
                forward,
                inverse,
                track: None,
            })
        });
        if result.is_err() {
            self.next_id = next_id;
        }
        result
    }

    fn plan_note(&mut self, command: Command) -> Result<Edit> {
        Ok(match command {
            Command::AddNoteClip {
                track,
                start,
                length,
            } => {
                if !self.index.contains_key(&track) {
                    return Err(Error::MissingTrack(track));
                }
                check_clip_span(start, length)?;
                check_note_counts(self.note_clip_count() + 1, 0, 0)?;
                let id = ClipId(self.allocate_id()?);
                Edit::RestoreNoteClip {
                    clip: NoteClip {
                        id,
                        track,
                        start,
                        length,
                        notes: Vec::new(),
                    },
                }
            }
            Command::DuplicateNoteClip { id, track, start } => {
                let source = self
                    .note_clip(id)
                    .cloned()
                    .ok_or(Error::MissingNoteClip(id))?;
                Edit::RestoreNoteClip {
                    clip: self.allocate_note_clip_copy(source, track, start)?,
                }
            }
            Command::MoveNoteClip { id, start } => Edit::MoveNoteClip {
                id,
                track: self.note_clip(id).ok_or(Error::MissingNoteClip(id))?.track,
                start,
            },
            Command::MoveNoteClipTo { id, track, start } => Edit::MoveNoteClip { id, track, start },
            Command::ResizeNoteClip { id, length } => Edit::ResizeNoteClip { id, length },
            Command::RemoveNoteClip { id } => Edit::RemoveNoteClip { id },
            Command::AddNotes { clip, notes } => {
                let kept = self.note_clip_len(clip)?;
                let notes = self.new_rows(&notes, kept, 0)?;
                Edit::RestoreNotes { clip, notes }
            }
            Command::RemoveNotes { clip, ids } => Edit::RemoveNotes { clip, ids },
            Command::SetNotes { clip, notes } => {
                let replaced = self.note_clip_len(clip)?;
                let notes = self.new_rows(&notes, 0, replaced)?;
                Edit::ReplaceNotes { clip, notes }
            }
            Command::EditNotes { clip, notes } => Edit::UpdateNotes { clip, notes },
            _ => unreachable!("only note commands are planned here"),
        })
    }

    pub(crate) fn allocate_note_clip_copy(
        &mut self,
        mut clip: NoteClip,
        track: TrackId,
        start: Tick,
    ) -> Result<NoteClip> {
        clip.id = ClipId(self.allocate_id()?);
        clip.track = track;
        clip.start = start;
        for note in &mut clip.notes {
            note.id = NoteId(self.allocate_id()?);
        }
        Ok(clip)
    }

    fn note_clip_len(&self, clip: ClipId) -> Result<usize> {
        self.any_note_clip(clip)
            .map(|clip| clip.notes.len())
            .ok_or(Error::MissingNoteClip(clip))
    }

    fn check_note_room(&self, in_clip: usize, added: usize) -> Result<()> {
        let in_project = if added == 0 {
            0
        } else {
            self.note_count() + added
        };
        check_note_counts(0, in_clip, in_project)
    }

    fn new_rows(&mut self, notes: &[NewNote], kept: usize, replaced: usize) -> Result<Vec<Note>> {
        notes.iter().try_for_each(NewNote::check)?;
        self.check_note_room(kept + notes.len(), notes.len().saturating_sub(replaced))?;
        let mut rows = Vec::with_capacity(notes.len());
        for note in notes {
            rows.push(Note {
                id: NoteId(self.allocate_id()?),
                start: note.start,
                length: note.length,
                key: note.key,
                velocity: note.velocity,
            });
        }
        rows.sort_unstable_by_key(Note::order);
        Ok(rows)
    }

    pub(crate) fn apply_note_edit(&mut self, edit: &Edit, fresh: bool) -> Result<Edit> {
        Ok(match edit {
            Edit::RestoreNoteClip { clip } => {
                self.restore_note_clip(clip.clone(), fresh)?;
                Edit::RemoveNoteClip { id: clip.id }
            }
            Edit::RemoveNoteClip { id } => Edit::RestoreNoteClip {
                clip: self
                    .note_clips
                    .remove(id)
                    .ok_or(Error::MissingNoteClip(*id))?,
            },
            Edit::MoveNoteClip { id, track, start } => {
                if !self.index.contains_key(track) {
                    return Err(Error::MissingTrack(*track));
                }
                let clip = self.note_clip_mut(*id)?;
                check_clip_span(*start, clip.length)?;
                Edit::MoveNoteClip {
                    id: *id,
                    track: std::mem::replace(&mut clip.track, *track),
                    start: std::mem::replace(&mut clip.start, *start),
                }
            }
            Edit::ResizeNoteClip { id, length } => {
                let (_, clip) = self
                    .any_note_clip_mut(*id)
                    .ok_or(Error::MissingNoteClip(*id))?;
                check_clip_span(clip.start, *length)?;
                Edit::ResizeNoteClip {
                    id: *id,
                    length: std::mem::replace(&mut clip.length, *length),
                }
            }
            Edit::RestoreNotes { clip, notes } => {
                self.restore_notes(*clip, notes, fresh)?;
                Edit::RemoveNotes {
                    clip: *clip,
                    ids: notes.iter().map(|note| note.id).collect(),
                }
            }
            Edit::RemoveNotes { clip, ids } => Edit::RestoreNotes {
                clip: *clip,
                notes: self.remove_notes(*clip, ids)?,
            },
            Edit::ReplaceNotes { clip, notes } => Edit::ReplaceNotes {
                clip: *clip,
                notes: self.replace_notes(*clip, notes, fresh)?,
            },
            Edit::UpdateNotes { clip, notes } => Edit::UpdateNotes {
                clip: *clip,
                notes: self.edit_notes(*clip, notes)?,
            },
            _ => unreachable!("only note edits are applied here"),
        })
    }

    fn note_clip_mut(&mut self, id: ClipId) -> Result<&mut NoteClip> {
        self.note_clips
            .get_mut(&id)
            .ok_or(Error::MissingNoteClip(id))
    }

    fn restore_note_clip(&mut self, clip: NoteClip, fresh: bool) -> Result<()> {
        if self.note_clip_count() >= MAX_NOTE_CLIPS {
            return Err(Error::LimitExceeded("note clips"));
        }
        self.validate_restore_id(clip.id.0)?;
        if !self.index.contains_key(&clip.track) {
            return Err(Error::MissingTrack(clip.track));
        }
        check_clip_span(clip.start, clip.length)?;
        check_rows(&clip.notes)?;
        self.check_note_room(clip.notes.len(), clip.notes.len())?;
        if !fresh {
            self.check_new_note_ids(&clip.notes, None, Some(clip.id))?;
        }
        self.note_clips.insert(clip.id, clip);
        Ok(())
    }

    fn restore_notes(&mut self, clip: ClipId, rows: &[Note], fresh: bool) -> Result<()> {
        let kept = self.note_clip_len(clip)?;
        check_rows(rows)?;
        self.check_note_room(kept + rows.len(), rows.len())?;
        if !fresh {
            self.check_new_note_ids(rows, None, None)?;
        }
        let (in_launcher, target) = self
            .any_note_clip_mut(clip)
            .ok_or(Error::MissingNoteClip(clip))?;
        target.notes.extend_from_slice(rows);
        target.notes.sort_by_key(Note::order);
        if in_launcher.is_some() {
            for note in rows {
                self.launcher_ids.insert(note.id.0);
            }
        }
        Ok(())
    }

    fn remove_notes(&mut self, clip: ClipId, ids: &[NoteId]) -> Result<Vec<Note>> {
        let (in_launcher, target) = self
            .any_note_clip_mut(clip)
            .ok_or(Error::MissingNoteClip(clip))?;
        let wanted: BTreeSet<NoteId> = ids.iter().copied().collect();
        let mut present: BTreeSet<NoteId> = target
            .notes
            .iter()
            .map(|note| note.id)
            .filter(|id| wanted.contains(id))
            .collect();
        if let Some(missing) = ids.iter().find(|id| !present.remove(*id)) {
            return Err(Error::MissingNote(*missing));
        }
        let (removed, kept) = std::mem::take(&mut target.notes)
            .into_iter()
            .partition(|note| wanted.contains(&note.id));
        target.notes = kept;
        if in_launcher.is_some() {
            for note in &removed {
                self.launcher_ids.remove(&note.id.0);
            }
        }
        Ok(removed)
    }

    fn replace_notes(&mut self, clip: ClipId, rows: &[Note], fresh: bool) -> Result<Vec<Note>> {
        let old = self.note_clip_len(clip)?;
        check_rows(rows)?;
        self.check_note_room(rows.len(), rows.len().saturating_sub(old))?;
        if !fresh {
            self.check_new_note_ids(rows, Some(clip), None)?;
        }
        let (in_launcher, target) = self
            .any_note_clip_mut(clip)
            .ok_or(Error::MissingNoteClip(clip))?;
        let previous = std::mem::replace(&mut target.notes, rows.to_vec());
        if in_launcher.is_some() {
            for note in &previous {
                self.launcher_ids.remove(&note.id.0);
            }
            for note in rows {
                self.launcher_ids.insert(note.id.0);
            }
        }
        Ok(previous)
    }

    fn edit_notes(&mut self, clip: ClipId, rows: &[Note]) -> Result<Vec<Note>> {
        let (_, target) = self
            .any_note_clip_mut(clip)
            .ok_or(Error::MissingNoteClip(clip))?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        if rows.len() > MAX_NOTES_PER_CLIP {
            return Err(Error::LimitExceeded("notes per clip"));
        }
        let mut positions = BTreeMap::new();
        for row in rows {
            row.check()?;
            if positions.insert(row.id, None).is_some() {
                return Err(Error::DuplicateId { id: row.id.0 });
            }
        }
        for (index, note) in target.notes.iter().enumerate() {
            if let Some(position) = positions.get_mut(&note.id) {
                *position = Some(index);
            }
        }
        let indices = rows
            .iter()
            .map(|row| positions[&row.id].ok_or(Error::MissingNote(row.id)))
            .collect::<Result<Vec<_>>>()?;
        let mut moved = false;
        let previous = rows
            .iter()
            .zip(indices)
            .map(|(row, index)| {
                let note = &mut target.notes[index];
                moved |= note.start != row.start;
                std::mem::replace(note, *row)
            })
            .collect();
        if moved {
            target.notes.sort_unstable_by_key(Note::order);
        }
        Ok(previous)
    }

    pub(crate) fn check_new_note_ids(
        &self,
        rows: &[Note],
        replaced: Option<ClipId>,
        owner: Option<ClipId>,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut ids: Vec<u64> = rows.iter().map(|note| note.id.0).collect();
        ids.sort_unstable();
        if let Some(pair) = ids.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(Error::DuplicateId { id: pair[0] });
        }
        for &id in &ids {
            if id >= self.next_id {
                return Err(Error::IdNotBelowNextId {
                    id,
                    next_id: self.next_id,
                });
            }
            if self.id_in_use(id) || owner.is_some_and(|owner| owner.0 == id) {
                return Err(Error::DuplicateId { id });
            }
        }
        for clip in self
            .note_clips
            .values()
            .chain(self.launcher_slots.values().filter_map(|lc| match lc {
                LauncherClip::Notes(nc) => Some(nc),
                LauncherClip::Audio(_) => None,
            }))
            .filter(|clip| Some(clip.id) != replaced)
        {
            if let Some(note) = clip
                .notes
                .iter()
                .find(|note| ids.binary_search(&note.id.0).is_ok())
            {
                return Err(Error::DuplicateId { id: note.id.0 });
            }
        }
        Ok(())
    }
}
