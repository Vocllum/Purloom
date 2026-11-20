use std::collections::BTreeMap;

use crate::{
    ClipId, Error, InvariantViolation, LauncherClip, NoteId, Project, Result, Tick, TrackId,
    MAX_NOTES_PER_CLIP, MAX_NOTES_PER_PROJECT, MAX_NOTE_CLIPS, MAX_NOTE_KEY, MAX_NOTE_VELOCITY,
    MAX_TIME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: NoteId,
    pub start: Tick,
    pub length: Tick,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewNote {
    pub start: Tick,
    pub length: Tick,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteClip {
    pub id: ClipId,
    pub track: TrackId,
    pub start: Tick,
    pub length: Tick,
    pub(crate) notes: Vec<Note>,
}

impl NoteClip {
    /// Rows sorted by `(start, id)`; a start is relative to the clip start.
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }
}

fn check_span(start: Tick, length: Tick, names: [&'static str; 3]) -> Result<()> {
    let [start_name, length_name, end_name] = names;
    if !(0..=MAX_TIME).contains(&start.0) {
        return Err(Error::LimitExceeded(start_name));
    }
    if length.0 < 1 {
        return Err(Error::LimitExceeded(length_name));
    }
    match start.0.checked_add(length.0) {
        Some(end) if end <= MAX_TIME => Ok(()),
        _ => Err(Error::LimitExceeded(end_name)),
    }
}

pub(crate) fn check_clip_span(start: Tick, length: Tick) -> Result<()> {
    check_span(start, length, ["clip start", "clip length", "clip end"])
}

fn check_note_fields(start: Tick, length: Tick, key: u8, velocity: u8) -> Result<()> {
    check_span(start, length, ["note start", "note length", "note end"])?;
    if key > MAX_NOTE_KEY {
        return Err(Error::LimitExceeded("note key"));
    }
    if velocity > MAX_NOTE_VELOCITY {
        return Err(Error::LimitExceeded("note velocity"));
    }
    Ok(())
}

impl NewNote {
    pub(crate) fn check(&self) -> Result<()> {
        check_note_fields(self.start, self.length, self.key, self.velocity)
    }
}

impl Note {
    pub(crate) fn check(&self) -> Result<()> {
        check_note_fields(self.start, self.length, self.key, self.velocity)
    }

    pub(crate) fn order(&self) -> (Tick, NoteId) {
        (self.start, self.id)
    }
}

pub(crate) fn check_rows(rows: &[Note]) -> Result<()> {
    rows.iter().try_for_each(Note::check)?;
    if rows
        .windows(2)
        .any(|pair| pair[0].order() >= pair[1].order())
    {
        return Err(Error::InvariantViolation(InvariantViolation::NoteOrder));
    }
    Ok(())
}

pub(crate) fn check_note_counts(clips: usize, per_clip: usize, project: usize) -> Result<()> {
    if clips > MAX_NOTE_CLIPS {
        return Err(Error::LimitExceeded("note clips"));
    }
    if per_clip > MAX_NOTES_PER_CLIP {
        return Err(Error::LimitExceeded("notes per clip"));
    }
    if project > MAX_NOTES_PER_PROJECT {
        return Err(Error::LimitExceeded("notes per project"));
    }
    Ok(())
}

impl Project {
    pub fn note_clips(&self) -> &BTreeMap<ClipId, NoteClip> {
        &self.note_clips
    }

    pub fn note_clip(&self, id: ClipId) -> Option<&NoteClip> {
        self.note_clips.get(&id)
    }

    /// In clip id order.
    pub fn track_note_clips(&self, track: TrackId) -> impl Iterator<Item = &NoteClip> {
        self.note_clips
            .values()
            .filter(move |clip| clip.track == track)
    }

    /// Notes starting in `[from, to)`, relative to the clip start.
    pub fn notes_in(&self, clip: ClipId, from: Tick, to: Tick) -> &[Note] {
        let Some(clip) = self.note_clips.get(&clip) else {
            return &[];
        };
        let low = clip.notes.partition_point(|note| note.start < from);
        let high = clip.notes.partition_point(|note| note.start < to);
        clip.notes.get(low..high).unwrap_or_default()
    }

    fn note_clip_lengths(&self) -> impl Iterator<Item = usize> + '_ {
        let arranged = self.note_clips.values().map(|clip| clip.notes.len());
        arranged.chain(self.launcher_slots.values().filter_map(|clip| match clip {
            LauncherClip::Notes(clip) => Some(clip.notes.len()),
            LauncherClip::Audio(_) => None,
        }))
    }

    pub(crate) fn note_clip_count(&self) -> usize {
        self.note_clip_lengths().count()
    }

    pub(crate) fn note_count(&self) -> usize {
        self.note_clip_lengths().sum()
    }
}

pub(crate) fn check_note_lens(lens: impl Iterator<Item = usize>) -> Result<()> {
    let (mut clips, mut widest, mut total) = (0, 0, 0);
    for len in lens {
        clips += 1;
        widest = widest.max(len);
        total += len;
    }
    check_note_counts(clips, widest, total)
}

pub(crate) fn check_project_note_counts(project: &Project) -> Result<()> {
    check_note_lens(project.note_clip_lengths())
}

pub(crate) fn validate_note_clips(project: &Project) -> Result<()> {
    for clip in project.note_clips.values() {
        if !project.index.contains_key(&clip.track) {
            return Err(Error::MissingTrack(clip.track));
        }
        check_clip_span(clip.start, clip.length)?;
        check_rows(&clip.notes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(lens: &[usize]) -> String {
        format!("{:?}", check_note_lens(lens.iter().copied()).unwrap_err())
    }

    #[test]
    #[rustfmt::skip]
    fn counts_are_checked_for_clips_the_widest_clip_and_the_whole_project() {
        for lens in [&[10_000; 21][..], &[MAX_NOTES_PER_CLIP; 20], &[0; MAX_NOTE_CLIPS]] {
            assert!(check_note_lens(lens.iter().copied()).is_ok());
        }
        let over_project = [&[MAX_NOTES_PER_CLIP; 20][..], &[1]].concat();
        assert_eq!(refused(&over_project), "LimitExceeded(\"notes per project\")");
        let wide = MAX_NOTES_PER_CLIP + 1;
        for lens in [&[wide][..], &[wide, 1], &[1, wide, 1], &[1, wide]] {
            assert_eq!(refused(lens), "LimitExceeded(\"notes per clip\")");
        }
        assert_eq!(refused(&[0; MAX_NOTE_CLIPS + 1]), "LimitExceeded(\"note clips\")");
    }
}
