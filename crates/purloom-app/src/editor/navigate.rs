use std::cmp::Reverse;

use purloom_core::{Clip, ClipId, Project, TrackId};

use super::{Applied, Editor};

fn line(project: &Project, track: TrackId) -> Vec<Clip> {
    let mut clips: Vec<Clip> = project.clips_on_track(track).copied().collect();
    clips.sort_unstable_by_key(|clip| (clip.start, clip.id));
    clips
}

fn best(project: &Project, anchor: &Clip, candidates: &[Clip]) -> Option<ClipId> {
    let end_of = |clip: &Clip| project.clip_end(clip.id).map_or(clip.start.0, |end| end.0);
    let (from, to) = (anchor.start.0, end_of(anchor));
    let shared = |clip: &Clip| (to.min(end_of(clip)) - from.max(clip.start.0)).max(0);
    let key = |clip: &Clip| {
        let near = if shared(clip) > 0 {
            0
        } else {
            clip.start.0.abs_diff(from)
        };
        (Reverse(shared(clip)), near, clip.start, clip.id)
    };
    candidates
        .iter()
        .min_by_key(|clip| key(clip))
        .map(|clip| clip.id)
}

impl Editor {
    fn anchor_clip(&self, project: &Project) -> Option<Clip> {
        let id = self.anchor.filter(|id| self.selection.clips.contains(id))?;
        project.clips().get(&id).copied()
    }

    fn pick(&mut self, project: &Project, clip: ClipId, extend: bool) {
        if extend {
            self.selection.add([clip]);
        } else {
            self.selection.replace([clip]);
        }
        self.anchor = Some(clip);
        self.follow_play_start(project);
    }

    fn follow_play_start(&mut self, project: &Project) {
        let only = self
            .selection
            .clips
            .first()
            .filter(|_| self.selection.clips.len() == 1);
        if let Some(clip) = only.and_then(|id| project.clips().get(id)) {
            self.play_start = clip.start;
        }
    }

    pub(super) fn select_all(&mut self, project: &Project) -> Applied {
        if self.selection.tracks.is_empty() {
            let all = project.clips().keys().copied();
            self.selection.replace(all);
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
                next.and_then(|next| clips.get(next)).map(|clip| clip.id)
            }
            None => first_line(project, true).and_then(|clips| {
                let edge = if forward { clips.first() } else { clips.last() };
                edge.map(|clip| clip.id)
            }),
        };
        if let Some(clip) = target {
            self.pick(project, clip, extend);
        }
        Applied::default()
    }

    pub(super) fn step_track(&mut self, project: &Project, above: bool) -> Applied {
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
                found.and_then(|clips| best(project, &anchor, &clips))
            }
            None => first_line(project, !above).and_then(|clips| clips.first().map(|c| c.id)),
        };
        if let Some(clip) = target {
            self.pick(project, clip, false);
        }
        Applied::default()
    }
}

fn first_line(project: &Project, from_top: bool) -> Option<Vec<Clip>> {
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
