use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dto::{build_clip, clip_dto, items, retain_keys, ClipDto, CLIP_KEYS};
use crate::notes_dto::{
    build_note_clip, note_clip_dto, note_dto_len, prune_note_clip, NoteClipDto,
};
use crate::{
    Error, InvariantViolation, LauncherClip, LauncherSlot, Project, Result, MAX_LAUNCHER_SLOTS,
};

pub(crate) const LAUNCHER_READER_VERSION: u64 = 4;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LauncherSlotDto {
    scene: u32,
    clip: LauncherClipDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LauncherClipDto {
    Audio(ClipDto),
    Notes(NoteClipDto),
}

pub(crate) fn launcher_dtos(project: &Project) -> Vec<LauncherSlotDto> {
    project
        .launcher_slots()
        .iter()
        .map(|(slot, clip)| LauncherSlotDto {
            scene: slot.scene,
            clip: match clip {
                LauncherClip::Audio(clip) => LauncherClipDto::Audio(clip_dto(clip)),
                LauncherClip::Notes(clip) => LauncherClipDto::Notes(note_clip_dto(clip)),
            },
        })
        .collect()
}

pub(crate) fn launcher_note_lengths(dtos: &[LauncherSlotDto]) -> impl Iterator<Item = usize> + '_ {
    dtos.iter().filter_map(|dto| match &dto.clip {
        LauncherClipDto::Audio(_) => None,
        LauncherClipDto::Notes(clip) => Some(note_dto_len(clip)),
    })
}

pub(crate) fn build_slots(
    dtos: Vec<LauncherSlotDto>,
) -> Result<BTreeMap<LauncherSlot, LauncherClip>> {
    if dtos.len() > MAX_LAUNCHER_SLOTS {
        return Err(Error::LimitExceeded("launcher slots"));
    }
    let mut slots = BTreeMap::new();
    for dto in dtos {
        let (track, clip) = match dto.clip {
            LauncherClipDto::Audio(clip) => {
                let clip = build_clip(clip);
                (clip.track, LauncherClip::Audio(clip))
            }
            LauncherClipDto::Notes(clip) => {
                let clip = build_note_clip(clip);
                (clip.track, LauncherClip::Notes(clip))
            }
        };
        if slots
            .insert(
                LauncherSlot {
                    track,
                    scene: dto.scene,
                },
                clip,
            )
            .is_some()
        {
            return Err(Error::InvariantViolation(InvariantViolation::LauncherSlot));
        }
    }
    Ok(slots)
}

pub(crate) fn prune_launcher_slots(value: Option<&mut Value>) {
    for entry in items(value) {
        let clip = retain_keys(entry, &["scene", "clip"])
            .and_then(|entry| entry.get_mut("clip"))
            .and_then(|clip| retain_keys(clip, &["audio", "notes"]));
        if let Some(clip) = clip {
            if let Some(audio) = clip.get_mut("audio") {
                retain_keys(audio, &CLIP_KEYS);
            }
            if let Some(notes) = clip.get_mut("notes") {
                prune_note_clip(notes);
            }
        }
    }
}
