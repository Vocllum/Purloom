use std::collections::BTreeSet;

use purloom_core::{Clip, ClipId, Command, History, NoteClip, Project, Tick, TrackId, MAX_TIME};

use super::drag::Drag;
use super::geometry::step_at;
use super::{Applied, Editor, Scene, ViewContext};

fn selected_clips(editor: &Editor, project: &Project) -> Vec<Clip> {
    let found = editor.selection.clips.iter();
    found
        .filter_map(|id| project.clips().get(id).copied())
        .collect()
}

fn selected_note_clips<'a>(editor: &Editor, project: &'a Project) -> Vec<&'a NoteClip> {
    editor
        .selection
        .note_clips
        .iter()
        .filter_map(|id| project.note_clip(*id))
        .collect()
}

fn split_note_command(clip: &NoteClip, at: Tick) -> Option<Command> {
    let end = clip.start.0.checked_add(clip.length.0)?;
    (clip.start < at && at.0 < end).then_some(Command::SplitNoteClip { id: clip.id, at })
}

fn shared_room(project: &Project, clips: &[Clip], phrases: &[&NoteClip], wanted: i64) -> i64 {
    let audio: BTreeSet<ClipId> = clips.iter().map(|clip| clip.id).collect();
    let notes: BTreeSet<ClipId> = phrases.iter().map(|clip| clip.id).collect();
    let Some(anchor) = audio.first().or(notes.first()).copied() else {
        return wanted;
    };
    Drag::begin(project, (&audio, &notes), anchor).map_or(0, |drag| drag.limit_delta(wanted))
}

fn removal(project: &Project, tracks: &BTreeSet<TrackId>) -> Vec<Command> {
    let notes = project.note_clips().values();
    let mut commands: Vec<_> = notes
        .filter(|clip| tracks.contains(&clip.track))
        .map(|clip| Command::RemoveNoteClip { id: clip.id })
        .collect();
    for &id in tracks {
        let clips = project.clips_on_track(id);
        commands.extend(clips.map(|clip| Command::RemoveClip { id: clip.id }));
        commands.extend(
            project
                .launcher_on_track(id)
                .map(|(slot, _)| Command::ClearLauncherSlot { slot }),
        );
        commands.push(Command::RemoveTrack { id });
    }
    commands
}

fn split_commands(project: &Project, clip: &Clip, at: Tick) -> Option<Vec<Command>> {
    let end = project.clip_end(clip.id)?;
    if !(clip.start < at && at < end) {
        return None;
    }
    if let Some(frame) = clip.stretch_source_frame_at(at) {
        let source_end = clip.source_offset + clip.source_frames;
        return (clip.source_offset < frame && frame < source_end)
            .then(|| vec![Command::SplitStretchedClip { id: clip.id, at }]);
    }
    let rate = project.assets().get(&clip.asset)?.sample_rate;
    let native = project.tempo_map().at_rate(rate).ok()?;
    let first = native.frame_at(at) - native.frame_at(clip.start);
    let rest = clip.source_frames - first;
    (first > 0 && rest > 0).then(|| {
        vec![
            Command::TrimClip {
                id: clip.id,
                start: clip.start,
                source_offset: clip.source_offset,
                source_frames: first,
            },
            Command::AddClip {
                track: clip.track,
                asset: clip.asset,
                start: at,
                source_offset: clip.source_offset + first,
                source_frames: rest,
            },
        ]
    })
}

impl Editor {
    pub(crate) fn remove_tracks(
        &mut self,
        project: &mut Project,
        history: &mut History,
        tracks: &[TrackId],
    ) -> Applied {
        let tracks = tracks.iter().copied().collect();
        let commands = removal(project, &tracks);
        self.commit(project, history, Command::Batch(commands))
    }

    pub(super) fn can_split(&self, project: &Project) -> bool {
        let audio = self
            .selection
            .clips
            .iter()
            .filter_map(|id| project.clips().get(id))
            .any(|clip| split_commands(project, clip, self.play_start).is_some());
        let notes = self
            .selection
            .note_clips
            .iter()
            .filter_map(|id| project.note_clip(*id))
            .any(|clip| split_note_command(clip, self.play_start).is_some());
        audio || notes
    }

    pub(super) fn delete_selection(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        let commands: Vec<Command> = if self.selection.tracks.is_empty() {
            self.selection
                .clips
                .iter()
                .map(|id| Command::RemoveClip { id: *id })
                .chain(
                    self.selection
                        .note_clips
                        .iter()
                        .map(|id| Command::RemoveNoteClip { id: *id }),
                )
                .collect()
        } else {
            removal(project, &self.selection.tracks)
        };
        if commands.is_empty() {
            return Applied::failed(&"nothing is selected to delete");
        }
        match self.submit(project, history, commands) {
            Ok(done) => {
                self.selection.clear();
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn duplicate_selection(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        if !self.selection.has_clips() && !self.selection.tracks.is_empty() {
            return Applied::failed(&"duplicating tracks is not part of W1");
        }
        let clips = selected_clips(self, project);
        let note_clips = selected_note_clips(self, project);
        let end_of = |clip: &Clip| project.clip_end(clip.id).map(|end| end.0);
        let first = clips
            .iter()
            .map(|clip| clip.start.0)
            .chain(note_clips.iter().map(|clip| clip.start.0))
            .min();
        let last = clips
            .iter()
            .filter_map(end_of)
            .chain(
                note_clips
                    .iter()
                    .filter_map(|clip| clip.start.0.checked_add(clip.length.0)),
            )
            .max();
        let (Some(first), Some(last)) = (first, last) else {
            return Applied::failed(&"nothing is selected to duplicate");
        };
        let shift = last - first;
        let commands: Vec<Command> = clips
            .iter()
            .map(|clip| Command::DuplicateAudioClip {
                id: clip.id,
                track: clip.track,
                start: Tick(clip.start.0 + shift),
            })
            .chain(note_clips.iter().map(|clip| Command::DuplicateNoteClip {
                id: clip.id,
                track: clip.track,
                start: Tick(clip.start.0 + shift),
            }))
            .collect();
        match self.submit(project, history, commands) {
            Ok(done) => {
                self.anchor = done.made.last().copied();
                let (made_audio, made_notes): (Vec<_>, Vec<_>) = done
                    .made
                    .into_iter()
                    .partition(|id| project.clips().contains_key(id));
                self.selection.clear();
                self.selection.add(made_audio);
                self.selection.add_note_clips(made_notes);
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn split_at_play_start(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        let at = self.play_start;
        let clips = selected_clips(self, project);
        let note_clips = selected_note_clips(self, project);
        let commands: Vec<_> = clips
            .iter()
            .filter_map(|clip| split_commands(project, clip, at))
            .flatten()
            .chain(
                note_clips
                    .iter()
                    .filter_map(|clip| split_note_command(clip, at)),
            )
            .collect();
        if commands.is_empty() {
            return Applied::failed(&"no selected clip can be split at the play start");
        }
        match self.submit(project, history, commands) {
            Ok(done) => {
                self.anchor = done.made.last().copied().or(self.anchor);
                let (made_audio, made_notes): (Vec<_>, Vec<_>) = done
                    .made
                    .into_iter()
                    .partition(|id| project.clips().contains_key(id));
                self.selection.add(made_audio);
                self.selection.add_note_clips(made_notes);
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn nudge(
        &mut self,
        project: &mut Project,
        history: &mut History,
        ctx: &ViewContext,
        (right, fine): (bool, bool),
    ) -> Applied {
        let clips = selected_clips(self, project);
        let phrases = selected_note_clips(self, project);
        let starts = clips
            .iter()
            .map(|clip| clip.start.0)
            .chain(phrases.iter().map(|clip| clip.start.0));
        let edge = if right { starts.max() } else { starts.min() };
        let Some(edge) = edge else {
            return Applied::failed(&"select clips to move first");
        };
        let scene = Scene {
            project,
            ctx,
            snap: self.snap,
        };
        let step = step_at(&scene, edge).clamp(1, MAX_TIME);
        let step = if fine { (step / 16).max(1) } else { step };
        let wanted = if right { step } else { -step };
        let delta = shared_room(project, &clips, &phrases, wanted);
        if delta == 0 {
            return Applied::failed(&"the selection cannot move further");
        }
        let audio = clips.iter().map(|clip| Command::MoveClip {
            id: clip.id,
            track: clip.track,
            start: Tick(clip.start.0 + delta),
        });
        let notes = phrases.iter().map(|clip| Command::MoveNoteClipTo {
            id: clip.id,
            track: clip.track,
            start: Tick(clip.start.0 + delta),
        });
        let commands = audio.chain(notes).collect();
        self.run(project, history, commands)
    }
}
