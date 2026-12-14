use purloom_core::{
    AssetId, ClipId, Command, LaneId, LauncherSlot, Note, Tick, TrackId, CLIP_GAIN_MAX_DB,
    CLIP_GAIN_MIN_DB, CLIP_PITCH_MAX_SEMITONES, CLIP_PITCH_MIN_SEMITONES, MAX_NOTE_KEY, MAX_TIME,
};

pub use purloom_core::{
    ClipCopyMode, ClipPool, ClipPoolId, ClipPoolKind, ContainerChild, ContainerClip, ContainerId,
    ShareMode, TakeLane,
};

use super::midi_ops::swung_grid_target;
use super::{refused, Studio};
use crate::editor::Applied;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipPropertyPatch {
    pub start: Option<Tick>,
    pub length: Option<Tick>,
    pub source_offset: Option<i64>,
    pub loop_enabled: Option<bool>,
    pub loop_length_ticks: Option<Option<i64>>,
    pub gain_db: Option<f32>,
    pub pitch_semitones: Option<f32>,
    pub color: Option<Option<[u8; 4]>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipPoolSummary {
    pub id: ClipPoolId,
    pub kind: ClipPoolKind,
    pub members: Vec<ClipId>,
}

impl Studio {
    pub fn clip_share_mode(&self, id: ClipId) -> ShareMode {
        if !self.is_open() {
            return ShareMode::Independent;
        }
        self.project.share_mode(id)
    }

    pub fn clip_pool_members(&self, pool: ClipPoolId) -> Vec<ClipId> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project.pool_members(pool)
    }

    pub fn clip_pools(&self) -> Vec<ClipPoolSummary> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .clip_pools()
            .values()
            .map(|pool| ClipPoolSummary {
                id: pool.id,
                kind: pool.kind,
                members: self.project.pool_members(pool.id),
            })
            .collect()
    }

    pub fn container(&self, id: ContainerId) -> Option<&ContainerClip> {
        self.is_open().then(|| self.project.container(id)).flatten()
    }

    pub fn containers(&self) -> Vec<ContainerClip> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project.containers().values().cloned().collect()
    }

    pub fn container_of_clip(&self, id: ClipId) -> Option<ContainerId> {
        self.is_open()
            .then(|| self.project.container_of_clip(id))
            .flatten()
    }

    pub fn take_lanes(&self, track: TrackId) -> Vec<TakeLane> {
        if !self.is_open() {
            return Vec::new();
        }
        self.project
            .take_lanes()
            .values()
            .filter(|lane| lane.track == track)
            .cloned()
            .collect()
    }

    pub(crate) fn split_selected_at(&mut self, at: Tick) -> Applied {
        self.edit(|editor, project, history| editor.split_at(project, history, at))
    }

    pub(crate) fn edit_range(
        &mut self,
        track: TrackId,
        lo: Tick,
        hi: Tick,
        edit: crate::editor::RangeEdit,
    ) -> Applied {
        self.edit(|editor, project, history| {
            editor.edit_range(project, history, track, lo, hi, edit)
        })
    }

    pub fn duplicate_clip_linked(&mut self, id: ClipId, track: TrackId, start: Tick) -> Applied {
        self.commit(Command::DuplicateClipLinked { id, track, start })
    }

    pub fn link_clips(&mut self, source: ClipId, target: ClipId) -> Applied {
        self.commit(Command::LinkClips { source, target })
    }

    pub fn make_clip_unique(&mut self, id: ClipId) -> Applied {
        self.commit(Command::MakeClipUnique { id })
    }

    pub fn copy_to_launcher_mode(
        &mut self,
        clip: ClipId,
        slot: LauncherSlot,
        mode: ClipCopyMode,
    ) -> Applied {
        self.commit(Command::CopyToLauncherMode { clip, slot, mode })
    }

    pub fn copy_to_arranger_mode(
        &mut self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
        mode: ClipCopyMode,
    ) -> Applied {
        self.commit(Command::CopyToArrangerMode {
            slot,
            track,
            start,
            mode,
        })
    }

    pub fn nest_clips_to_container(&mut self, track: TrackId, children: Vec<ClipId>) -> Applied {
        self.commit(Command::NestClipsToContainer { track, children })
    }

    pub fn add_container_child(
        &mut self,
        container: ContainerId,
        child: ContainerChild,
    ) -> Applied {
        self.commit(Command::AddContainerChild { container, child })
    }

    pub fn remove_container_child(
        &mut self,
        container: ContainerId,
        child: ContainerChild,
    ) -> Applied {
        self.commit(Command::RemoveContainerChild { container, child })
    }

    pub fn move_container(&mut self, id: ContainerId, track: TrackId, start: Tick) -> Applied {
        self.commit(Command::MoveContainer { id, track, start })
    }

    pub fn resize_container(&mut self, id: ContainerId, length: Tick) -> Applied {
        self.commit(Command::ResizeContainer { id, length })
    }

    pub fn unpack_container(&mut self, id: ContainerId) -> Applied {
        self.commit(Command::UnpackContainer { id })
    }

    pub fn add_take_lane(&mut self, track: TrackId, name: String) -> Applied {
        self.commit(Command::AddTakeLane { track, name })
    }

    pub fn set_comp_region(
        &mut self,
        take_lane: LaneId,
        active_ranges: Vec<(Tick, Tick, ClipId)>,
    ) -> Applied {
        self.commit(Command::SetCompRegion {
            take_lane,
            active_ranges,
        })
    }

    pub fn remove_take_lane(&mut self, id: LaneId) -> Applied {
        self.commit(Command::RemoveTakeLane { id })
    }

    pub fn create_note_clip(
        &mut self,
        track: TrackId,
        start: Tick,
        length: Tick,
    ) -> Result<ClipId, Applied> {
        if !self.is_open() {
            return Err(refused());
        }
        let predicted = ClipId(self.project.next_id());
        let applied = self.commit(Command::AddNoteClip {
            track,
            start,
            length,
        });
        if applied.changed {
            Ok(predicted)
        } else {
            Err(applied)
        }
    }

    pub fn create_audio_clip(
        &mut self,
        track: TrackId,
        asset: AssetId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    ) -> Result<ClipId, Applied> {
        if !self.is_open() {
            return Err(refused());
        }
        let predicted = ClipId(self.project.next_id());
        let applied = self.commit(Command::AddClip {
            track,
            asset,
            start,
            source_offset,
            source_frames,
        });
        if applied.changed {
            Ok(predicted)
        } else {
            Err(applied)
        }
    }

    pub fn set_clip_properties(&mut self, clips: &[ClipId], patch: ClipPropertyPatch) -> Applied {
        self.apply_clip_properties(clips, patch, None)
    }

    pub(crate) fn set_displayed_clip_properties(
        &mut self,
        clip: ClipId,
        mut patch: ClipPropertyPatch,
    ) -> Applied {
        let mut note_pitch = None;
        if let Some(target) = patch
            .pitch_semitones
            .filter(|_| self.project.note_clip(clip).is_some())
        {
            let previous = self.clip_mix_props(clip).pitch_semitones.round();
            patch.pitch_semitones = Some(target - previous);
            note_pitch = Some(target);
        }
        self.apply_clip_properties(&[clip], patch, note_pitch)
    }

    fn apply_clip_properties(
        &mut self,
        clips: &[ClipId],
        patch: ClipPropertyPatch,
        note_pitch: Option<f32>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if clips.is_empty() {
            return Applied::default();
        }
        let mut commands = Vec::new();
        for &clip_id in clips {
            if let Some(&clip) = self.project.audio_clip(clip_id) {
                let target_start = patch.start.unwrap_or(clip.start);
                if let Some(new_offset) = patch.source_offset {
                    let asset_frames = self
                        .project
                        .assets()
                        .get(&clip.asset)
                        .map_or(i64::MAX, |a| a.frames);
                    let clamped_offset = new_offset.max(0).min(asset_frames.saturating_sub(1));
                    let max_frames = asset_frames.saturating_sub(clamped_offset).max(1);
                    let frames = clip.source_frames.clamp(1, max_frames);
                    commands.push(Command::TrimClip {
                        id: clip_id,
                        start: target_start,
                        source_offset: clamped_offset,
                        source_frames: frames,
                    });
                } else if target_start != clip.start {
                    commands.push(Command::MoveClip {
                        id: clip_id,
                        track: clip.track,
                        start: target_start,
                    });
                }

                if let Some(new_len) = patch.length {
                    let clamped = Tick(new_len.0.clamp(1, MAX_TIME));
                    commands.push(Command::SetClipStretch {
                        id: clip_id,
                        length: Some(clamped),
                    });
                }

                let mut mix = self.clip_mix_props(clip_id);
                let orig_mix = mix;
                if let Some(loop_en) = patch.loop_enabled {
                    mix.loop_enabled = loop_en;
                }
                if let Some(loop_len) = patch.loop_length_ticks {
                    mix.loop_length_ticks = loop_len.map(|t| Tick(t.clamp(1, MAX_TIME)));
                }
                if let Some(gain_db) = patch.gain_db {
                    if gain_db.is_finite() {
                        mix.gain_db = gain_db.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
                    }
                }
                if let Some(pitch) = patch.pitch_semitones {
                    if pitch.is_finite() {
                        mix.pitch_semitones =
                            pitch.clamp(CLIP_PITCH_MIN_SEMITONES, CLIP_PITCH_MAX_SEMITONES);
                    }
                }
                if mix != orig_mix {
                    commands.push(Command::SetClipMixProps {
                        clip: clip_id,
                        props: (!mix.is_default()).then_some(mix),
                    });
                }
                if let Some(color_opt) = patch.color {
                    commands.push(Command::SetClipColor {
                        clip: clip_id,
                        color: color_opt,
                    });
                }
            } else if let Some(note_clip) = self.project.note_clip(clip_id) {
                if let Some(start) = patch.start {
                    if start != note_clip.start {
                        commands.push(Command::MoveNoteClip { id: clip_id, start });
                    }
                }
                if let Some(len) = patch.length {
                    let clamped = Tick(len.0.clamp(1, MAX_TIME));
                    if clamped != note_clip.length {
                        commands.push(Command::ResizeNoteClip {
                            id: clip_id,
                            length: clamped,
                        });
                    }
                }
                let mut mix = self.clip_mix_props(clip_id);
                let orig_mix = mix;
                if let Some(loop_en) = patch.loop_enabled {
                    mix.loop_enabled = loop_en;
                }
                if let Some(loop_len) = patch.loop_length_ticks {
                    mix.loop_length_ticks = loop_len.map(|t| Tick(t.clamp(1, MAX_TIME)));
                }
                if let Some(gain_db) = patch.gain_db {
                    if gain_db.is_finite() {
                        mix.gain_db = gain_db.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
                    }
                }
                if let Some(pitch) = note_pitch {
                    mix.pitch_semitones = pitch;
                }
                if mix != orig_mix {
                    commands.push(Command::SetClipMixProps {
                        clip: clip_id,
                        props: (!mix.is_default()).then_some(mix),
                    });
                }
                if let Some(pitch_delta) = patch.pitch_semitones {
                    let delta = pitch_delta.round() as i16;
                    if delta != 0 && !note_clip.notes().is_empty() {
                        let edited: Vec<Note> = note_clip
                            .notes()
                            .iter()
                            .map(|note| Note {
                                key: (i16::from(note.key) + delta).clamp(0, i16::from(MAX_NOTE_KEY))
                                    as u8,
                                ..*note
                            })
                            .collect();
                        commands.push(Command::EditNotes {
                            clip: clip_id,
                            notes: edited,
                        });
                    }
                }
                if let Some(color_opt) = patch.color {
                    commands.push(Command::SetClipColor {
                        clip: clip_id,
                        color: color_opt,
                    });
                }
            } else {
                return Applied::failed(&purloom_core::Error::MissingClip(clip_id));
            }
        }
        if commands.is_empty() {
            return Applied::default();
        }
        if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        }
    }

    pub fn quantize_selection(
        &mut self,
        clips: &[ClipId],
        grid_ticks: i64,
        swing_pct: Option<u32>,
    ) -> Applied {
        self.quantize_span(clips, grid_ticks, swing_pct, None)
    }

    pub(crate) fn quantize_span(
        &mut self,
        clips: &[ClipId],
        grid_ticks: i64,
        swing_pct: Option<u32>,
        range: Option<(Tick, Tick)>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if grid_ticks <= 0 {
            return Applied::failed(&"quantize grid must be positive");
        }
        if clips.is_empty() {
            return Applied::default();
        }
        let swing_ratio =
            f64::from(swing_pct.unwrap_or_else(|| self.groove_pct()).min(100)) / 100.0;
        let mut commands = Vec::new();
        for &clip_id in clips {
            if let Some(note_clip) = self.project.note_clip(clip_id) {
                let clip_max_start = note_clip.length.0.saturating_sub(1).max(0);
                let mut edited = Vec::new();
                for &note in note_clip.notes() {
                    let max_start = clip_max_start.min(MAX_TIME.saturating_sub(note.length.0));
                    let next_start = if let Some((lo, hi)) = range {
                        let origin = note_clip.start.0;
                        let at = origin + note.start.0;
                        if at < lo.0 || at + note.length.0 > hi.0 {
                            continue;
                        }
                        let target = swung_grid_target(at, grid_ticks, swing_ratio);
                        Tick(
                            (target.clamp(lo.0, hi.0 - note.length.0) - origin).clamp(0, max_start),
                        )
                    } else {
                        Tick(
                            swung_grid_target(note.start.0, grid_ticks, swing_ratio)
                                .clamp(0, max_start),
                        )
                    };
                    if next_start != note.start {
                        edited.push(Note {
                            start: next_start,
                            ..note
                        });
                    }
                }
                if !edited.is_empty() {
                    commands.push(Command::EditNotes {
                        clip: clip_id,
                        notes: edited,
                    });
                }
            } else if let Some(&audio_clip) = self.project.audio_clip(clip_id) {
                let target = swung_grid_target(audio_clip.start.0, grid_ticks, swing_ratio);
                let next_start = if let Some((lo, hi)) = range {
                    let Some(end) = self.project.clip_end(clip_id) else {
                        continue;
                    };
                    if audio_clip.start < lo || end > hi {
                        continue;
                    }
                    Tick(target.clamp(lo.0, hi.0 - (end.0 - audio_clip.start.0)))
                } else {
                    Tick(target.clamp(0, MAX_TIME))
                };
                if next_start != audio_clip.start {
                    commands.push(Command::MoveClip {
                        id: clip_id,
                        track: audio_clip.track,
                        start: next_start,
                    });
                }
            } else {
                return Applied::failed(&purloom_core::Error::MissingClip(clip_id));
            }
        }
        if commands.is_empty() {
            return Applied::default();
        }
        if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        }
    }
}
