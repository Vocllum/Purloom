use crate::command::{owned_step, Edit, Step};
use crate::model::RateViews;
use crate::notes::check_clip_span;
use crate::{Clip, ClipId, Error, LauncherClip, LauncherSlot, Project, Result, Tick, TrackId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AudioRange {
    start: Tick,
    source_offset: i64,
    source_frames: i64,
    stretch_length: Option<Tick>,
}

impl From<Clip> for AudioRange {
    fn from(clip: Clip) -> Self {
        Self {
            start: clip.start,
            source_offset: clip.source_offset,
            source_frames: clip.source_frames,
            stretch_length: clip.stretch_length,
        }
    }
}

impl AudioRange {
    fn on(self, clip: Clip) -> Clip {
        Clip {
            start: self.start,
            source_offset: self.source_offset,
            source_frames: self.source_frames,
            stretch_length: self.stretch_length,
            ..clip
        }
    }
}

impl Clip {
    pub(crate) fn checked_stretch_end(&self) -> Result<Option<Tick>> {
        self.stretch_length
            .map(|length| {
                check_clip_span(self.start, length)?;
                Ok(Tick(self.start.0 + length.0))
            })
            .transpose()
    }

    /// Native frame nearest the stretched tick, including the exclusive source end at the clip end.
    pub fn stretch_source_frame_at(&self, tick: Tick) -> Option<i64> {
        let length = self.stretch_length?.0;
        let relative = tick.0.checked_sub(self.start.0)?;
        if length <= 0 || !(0..=length).contains(&relative) || self.source_frames <= 0 {
            return None;
        }
        let length = i128::from(length);
        let offset = (i128::from(relative) * i128::from(self.source_frames) + length / 2) / length;
        self.source_offset.checked_add(i64::try_from(offset).ok()?)
    }

    fn cropped(&self, start: Tick, end: Tick) -> Result<AudioRange> {
        let invalid = Error::LimitExceeded(
            "stretch crop must retain a positive source range inside the clip",
        );
        let range = self
            .stretch_source_frame_at(start)
            .zip(self.stretch_source_frame_at(end));
        let Some((first, last)) = range.filter(|(first, last)| start < end && first < last) else {
            return Err(invalid);
        };
        Ok(AudioRange {
            start,
            source_offset: first,
            source_frames: last - first,
            stretch_length: Some(Tick(end.0 - start.0)),
        })
    }
}

impl Project {
    pub fn audio_clip(&self, id: ClipId) -> Option<&Clip> {
        self.clips
            .get(&id)
            .or_else(|| self.launcher_audio(id).map(|(_, clip)| clip))
    }

    fn launcher_audio(&self, id: ClipId) -> Option<(LauncherSlot, &Clip)> {
        if !self.launcher_ids.contains(&id.0) {
            return None;
        }
        self.launcher_slots
            .iter()
            .find_map(|(&slot, clip)| match clip {
                LauncherClip::Audio(clip) if clip.id == id => Some((slot, clip)),
                _ => None,
            })
    }

    pub(crate) fn replace_audio_range(
        &mut self,
        id: ClipId,
        range: AudioRange,
    ) -> Result<AudioRange> {
        if let Some(original) = self.clips.get(&id).copied() {
            let updated = range.on(original);
            let end = self.checked_end(&updated, &mut RateViews::default())?;
            if updated != original {
                self.replace_clip(original, updated, end);
            }
            return Ok(original.into());
        }
        let (slot, original) = self.launcher_audio(id).ok_or(Error::MissingClip(id))?;
        let old = (*original).into();
        let updated = LauncherClip::Audio(range.on(*original));
        self.validate_launcher_clip(slot, &updated)?;
        self.launcher_slots.insert(slot, updated);
        Ok(old)
    }

    pub(crate) fn set_stretch(&mut self, id: ClipId, length: Option<Tick>) -> Result<Option<Step>> {
        let original = *self.audio_clip(id).ok_or(Error::MissingClip(id))?;
        let range = AudioRange {
            stretch_length: length,
            ..original.into()
        };
        self.edit_audio_range(original, range)
    }

    pub(crate) fn crop_stretched(
        &mut self,
        id: ClipId,
        start: Tick,
        end: Tick,
    ) -> Result<Option<Step>> {
        let original = *self.clips.get(&id).ok_or(Error::MissingClip(id))?;
        let range = original.cropped(start, end)?;
        self.edit_audio_range(original, range)
    }

    fn edit_audio_range(&mut self, original: Clip, range: AudioRange) -> Result<Option<Step>> {
        if AudioRange::from(original) == range {
            return Ok(None);
        }
        self.replace_audio_range(original.id, range)?;
        Ok(Some(range_step(original, range)))
    }

    pub(crate) fn split_stretched(&mut self, id: ClipId, at: Tick) -> Result<Vec<Step>> {
        let original = *self.clips.get(&id).ok_or(Error::MissingClip(id))?;
        let end = original
            .checked_stretch_end()?
            .ok_or(Error::LimitExceeded("split requires a stretched clip"))?;
        let first = original.cropped(original.start, at)?;
        let second = original.cropped(at, end)?;
        let left = first.on(original);
        let left_end = self.checked_end(&left, &mut RateViews::default())?;
        let copy = self.insert_audio(second.on(original))?;
        self.replace_clip(original, left, left_end);
        Ok(vec![range_step(original, first), copy])
    }

    pub(crate) fn duplicate_audio(
        &mut self,
        id: ClipId,
        track: TrackId,
        start: Tick,
    ) -> Result<Step> {
        let original = *self.audio_clip(id).ok_or(Error::MissingClip(id))?;
        self.insert_audio(Clip {
            track,
            start,
            ..original
        })
    }

    pub(crate) fn insert_audio(&mut self, clip: Clip) -> Result<Step> {
        let id = self.add_audio_clip(clip)?;
        Ok(owned_step(
            clip.track,
            Edit::RestoreClip {
                clip: self.clips[&id],
            },
            Edit::RemoveClip { id },
        ))
    }
}

fn range_step(original: Clip, range: AudioRange) -> Step {
    let edit = |range| Edit::SetAudioRange {
        id: original.id,
        range,
    };
    owned_step(original.track, edit(range), edit(original.into()))
}
