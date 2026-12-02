use std::cmp::Reverse;

use purloom_core::{Clip, ClipId, NoteClip, Project, Tick, TrackId};

use super::{Applied, Editor};

#[derive(Clone, Copy)]
struct Placed {
    id: ClipId,
    track: TrackId,
    start: Tick,
    end: i64,
    note: bool,
}

fn audio_clip(project: &Project, clip: &Clip) -> Placed {
    let end = project.clip_end(clip.id).map_or(clip.start.0, |end| end.0);
    Placed {
        id: clip.id,
        track: clip.track,
        start: clip.start,
        end,
        note: false,
    }
}

fn note_clip(clip: &NoteClip) -> Placed {
    Placed {
        id: clip.id,
        track: clip.track,
        start: clip.start,
        end: clip.start.0.saturating_add(clip.length.0),
        note: true,
    }
}

fn placed(project: &Project, id: ClipId) -> Option<Placed> {
    match project.clips().get(&id) {
        Some(clip) => Some(audio_clip(project, clip)),
        None => project.note_clip(id).map(note_clip),
    }
}

fn line(project: &Project, track: TrackId) -> Vec<Placed> {
    let audio = project
        .clips_on_track(track)
        .map(|clip| audio_clip(project, clip));
    let notes = project.track_note_clips(track).map(note_clip);
    let mut clips: Vec<Placed> = audio.chain(notes).collect();
    clips.sort_unstable_by_key(|clip| (clip.start, clip.id));
    clips
}

fn best(anchor: Placed, candidates: &[Placed]) -> Option<Placed> {
    let (from, to) = (anchor.start.0, anchor.end);
    let shared = |clip: &Placed| (to.min(clip.end) - from.max(clip.start.0)).max(0);
    let key = |clip: &Placed| {
        let near = if shared(clip) > 0 {
            0
        } else {
            clip.start.0.abs_diff(from)
        };
        (Reverse(shared(clip)), near, clip.start, clip.id)
    };
    candidates.iter().min_by_key(|clip| key(clip)).copied()
}

impl Editor {
    fn anchor_clip(&self, project: &Project) -> Option<Placed> {
        let id = self
            .anchor
            .filter(|id| self.selection.clips.contains(id) || self.selection.note_clips.contains(id))?;
        placed(project, id)
    }

    #[allow(dead_code)]
    pub(crate) fn anchor_on(&mut self, clip: ClipId) {
        self.anchor = Some(clip);
    }

    fn pick(&mut self, project: &Project, clip: Placed, extend: bool, legacy_track: bool) {
        self.anchor = Some(clip.id);
        if clip.note {
            if extend {
                self.selection.add_note_clips([clip.id]);
            } else {
                self.selection.replace_note_clips([clip.id]);
                if legacy_track {
                    self.selection.tracks.insert(clip.track);
                    self.track_anchor = Some(clip.track);
                }
            }
            self.follow_play_start(project);
            return;
        }
        if extend {
            self.selection.add([clip.id]);
        } else {
            self.selection.replace([clip.id]);
        }
        self.follow_play_start(project);
    }

    fn follow_play_start(&mut self, project: &Project) {
        if self.selection.clips.len() == 1 && self.selection.note_clips.is_empty() {
            if let Some(clip) = self
                .selection
                .clips
                .first()
                .and_then(|id| project.clips().get(id))
            {
                self.play_start = clip.start;
            }
        } else if self.selection.note_clips.len() == 1 && self.selection.clips.is_empty() {
            if let Some(clip) = self
                .selection
                .note_clips
                .first()
                .and_then(|id| project.note_clip(*id))
            {
                self.play_start = clip.start;
            }
        }
    }

    pub(super) fn select_all(&mut self, project: &Project) -> Applied {
        if self.selection.tracks.is_empty() {
            let all_audio = project.clips().keys().copied();
            let all_notes = project.note_clips().keys().copied();
            self.selection.replace(all_audio);
            self.selection.add_note_clips(all_notes);
            self.follow_play_start(project);
        } else {
            let all = project.tracks().iter().map(|track| track.id);
            self.selection.clear();
            self.selection.tracks.extend(all);
        }
        Applied::default()
    }

    pub(super) fn step_clip(
        &mut self,
        project: &Project,
        legacy_track: bool,
        (forward, extend): (bool, bool),
    ) -> Applied {
        let target = match self.anchor_clip(project) {
            Some(anchor) => {
                let clips = line(project, anchor.track);
                let at = clips.iter().position(|clip| clip.id == anchor.id);
                let next = if forward {
                    at.map(|at| at + 1)
                } else {
                    at.and_then(|at| at.checked_sub(1))
                };
                next.and_then(|next| clips.get(next)).copied()
            }
            None => first_line(project, true).and_then(|clips| {
                let edge = if forward { clips.first() } else { clips.last() };
                edge.copied()
            }),
        };
        if let Some(clip) = target {
            self.pick(project, clip, extend, legacy_track);
        }
        Applied::default()
    }

    pub(super) fn step_track(
        &mut self,
        project: &Project,
        legacy_track: bool,
        above: bool,
    ) -> Applied {
        let target = match self.anchor_clip(project) {
            Some(anchor) => {
                let tracks = project.tracks();
                let row = tracks.iter().position(|track| track.id == anchor.track);
                let rows: Vec<usize> = match (row, above) {
                    (Some(row), true) => (0..row).rev().collect(),
                    (Some(row), false) => (row + 1..tracks.len()).collect(),
                    (None, _) => Vec::new(),
                };
                let found = rows
                    .into_iter()
                    .map(|row| line(project, tracks[row].id))
                    .find(|clips| !clips.is_empty());
                found.and_then(|clips| best(anchor, &clips))
            }
            None => first_line(project, !above).and_then(|clips| clips.first().copied()),
        };
        if let Some(clip) = target {
            self.pick(project, clip, false, legacy_track);
        }
        Applied::default()
    }
}

fn first_line(project: &Project, from_top: bool) -> Option<Vec<Placed>> {
    let mut lines = project
        .tracks()
        .iter()
        .map(|track| line(project, track.id))
        .filter(|clips| !clips.is_empty());
    if from_top {
        lines.next()
    } else {
        lines.last()
    }
}
