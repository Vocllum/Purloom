use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dto::{items, retain_keys};
use crate::notes::{check_note_lens, Note, NoteClip};
use crate::{ClipId, NoteId, Project, Result, Tick, TrackId};

pub(crate) const NOTE_CLIP_KEYS: [&str; 5] = ["id", "track", "start", "length", "notes"];
pub(crate) const NOTE_COLUMNS: usize = 5;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoteClipDto {
    id: u64,
    track: u64,
    start: i64,
    length: i64,
    notes: Vec<NoteRow>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct NoteRow(u64, i64, i64, u8, u8);

pub(crate) fn note_clip_dtos(project: &Project) -> Vec<NoteClipDto> {
    project
        .note_clips
        .values()
        .map(|clip| NoteClipDto {
            id: clip.id.0,
            track: clip.track.0,
            start: clip.start.0,
            length: clip.length.0,
            notes: clip
                .notes
                .iter()
                .map(|note| {
                    NoteRow(
                        note.id.0,
                        note.start.0,
                        note.length.0,
                        note.key,
                        note.velocity,
                    )
                })
                .collect(),
        })
        .collect()
}

pub(crate) fn check_note_dto_counts(dtos: &[NoteClipDto]) -> Result<()> {
    check_note_lens(dtos.iter().map(|clip| clip.notes.len()))
}

pub(crate) fn note_ids(dtos: &[NoteClipDto]) -> impl Iterator<Item = u64> + '_ {
    dtos.iter()
        .flat_map(|clip| std::iter::once(clip.id).chain(clip.notes.iter().map(|row| row.0)))
}

pub(crate) fn build_note_clips(dtos: Vec<NoteClipDto>) -> BTreeMap<ClipId, NoteClip> {
    dtos.into_iter()
        .map(|dto| {
            let clip = NoteClip {
                id: ClipId(dto.id),
                track: TrackId(dto.track),
                start: Tick(dto.start),
                length: Tick(dto.length),
                notes: dto
                    .notes
                    .into_iter()
                    .map(|NoteRow(id, start, length, key, velocity)| Note {
                        id: NoteId(id),
                        start: Tick(start),
                        length: Tick(length),
                        key,
                        velocity,
                    })
                    .collect(),
            };
            (clip.id, clip)
        })
        .collect()
}

pub(crate) fn prune_note_clips(value: Option<&mut Value>) {
    for clip in items(value) {
        if let Some(map) = retain_keys(clip, &NOTE_CLIP_KEYS) {
            for row in items(map.get_mut("notes")) {
                if let Some(columns) = row.as_array_mut() {
                    columns.truncate(NOTE_COLUMNS);
                }
            }
        }
    }
}
