use std::collections::HashSet;

use purloom_core::{ClipId, Command, History, Project, Track, TrackId, TrackMix};
use purloom_gfx::Point;
use crate::legacy_domain::views::ContextTarget;
use crate::legacy_domain::Modifiers;

use super::{Applied, Editor};
use crate::legacy_domain::display_text;

const NAME_LIMIT: usize = 128;

fn refusal() -> String {
    format!(
        "a track name needs 1 to {NAME_LIMIT} characters and no control or formatting characters"
    )
}

fn plain(name: &str) -> bool {
    let short = name.chars().nth(NAME_LIMIT).is_none();
    short && !name.is_empty() && display_text(name) == name
}

fn row_of(project: &Project, track: TrackId) -> Option<usize> {
    project.tracks().iter().position(|t| t.id == track)
}

fn flip(track: &Track, solo: bool) -> Command {
    let mix = TrackMix { solo, ..track.mix };
    Command::SetTrackMix { id: track.id, mix }
}

impl Editor {
    pub(super) fn click_track(
        &mut self,
        project: &Project,
        row: usize,
        modifiers: Modifiers,
        mac: bool,
    ) -> Applied {
        let Some(id) = project.tracks().get(row).map(|track| track.id) else {
            return Applied::default();
        };
        if modifiers.primary_for(mac) {
            self.selection.clips.clear();
            self.selection.note_clips.clear();
            if !self.selection.tracks.remove(&id) {
                self.selection.tracks.insert(id);
            }
            self.track_anchor = Some(id);
        } else if modifiers.shift {
            let from = self.track_anchor.and_then(|anchor| row_of(project, anchor));
            let from = from.unwrap_or(0);
            let (low, high) = (from.min(row), from.max(row));
            self.selection.clear();
            let range = project.tracks()[low..=high].iter().map(|track| track.id);
            self.selection.tracks.extend(range);
        } else {
            self.select_track(id);
        }
        Applied::default()
    }

    pub(super) fn context_request(
        &mut self,
        project: &Project,
        target: ContextTarget,
        at: Point,
    ) -> Applied {
        match target {
            ContextTarget::Clip(id) => {
                let id = ClipId(id);
                if project.clips().contains_key(&id) {
                    if !self.selection.clips.contains(&id) {
                        self.selection.replace([id]);
                        self.anchor = Some(id);
                    }
                } else if project.note_clip(id).is_some() {
                    if !self.selection.note_clips.contains(&id) {
                        self.selection.replace_note_clips([id]);
                        self.anchor = Some(id);
                    }
                } else {
                    return Applied::default();
                }
            }
            ContextTarget::Track(row) => {
                let Some(id) = project.tracks().get(row).map(|track| track.id) else {
                    return Applied::default();
                };
                if !self.selection.tracks.contains(&id) {
                    self.select_track(id);
                }
            }
            ContextTarget::Empty { .. } => {}
        }
        self.context_menu = Some((target, at));
        Applied::default()
    }

    pub(super) fn request_rename(&mut self, project: &Project, row: usize) -> Applied {
        if let Some(id) = project.tracks().get(row).map(|track| track.id) {
            self.select_track(id);
            self.renaming = Some(id);
        }
        Applied::default()
    }

    pub fn cancel_rename(&mut self) {
        self.renaming = None;
    }

    pub fn commit_rename(
        &mut self,
        project: &mut Project,
        history: &mut History,
        name: String,
    ) -> Applied {
        let Some(id) = self.renaming else {
            return Applied::default();
        };
        let name = name.trim();
        let applied = if !plain(name) {
            Applied::failed(&refusal())
        } else if let Some(track) = project.tracks().iter().find(|track| track.id == id) {
            self.renaming = None;
            if track.name == name {
                Applied::default()
            } else {
                let command = Command::RenameTrack {
                    id,
                    name: name.to_owned(),
                };
                self.run(project, history, vec![command])
            }
        } else {
            self.renaming = None;
            Applied::failed(&"the track no longer exists")
        };
        self.message.clone_from(&applied.message);
        applied
    }

    pub(super) fn toggle_mute(
        &mut self,
        project: &mut Project,
        history: &mut History,
        row: usize,
    ) -> Applied {
        let Some(track) = project.tracks().get(row) else {
            return Applied::default();
        };
        let mix = TrackMix {
            mute: !track.mix.mute,
            ..track.mix
        };
        let command = Command::SetTrackMix { id: track.id, mix };
        self.run(project, history, vec![command])
    }

    pub(super) fn toggle_solo(
        &mut self,
        project: &mut Project,
        history: &mut History,
        (row, exclusive): (usize, bool),
    ) -> Applied {
        let tracks = project.tracks();
        let Some(track) = tracks.get(row) else {
            return Applied::default();
        };
        let soloed = tracks.iter().filter(|other| other.mix.solo).count();
        let commands = if !exclusive {
            vec![flip(track, !track.mix.solo)]
        } else if track.mix.solo && soloed == 1 {
            vec![flip(track, false)]
        } else {
            let others = tracks.iter().filter(|o| o.id != track.id && o.mix.solo);
            let own = (!track.mix.solo).then(|| flip(track, true));
            others.map(|other| flip(other, false)).chain(own).collect()
        };
        self.run(project, history, commands)
    }

    pub(super) fn add_audio_track(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        let used: HashSet<&str> = project.tracks().iter().map(|t| t.name.as_str()).collect();
        let name = (1_u64..)
            .map(|n| format!("Audio {n}"))
            .find(|name| !used.contains(name.as_str()))
            .unwrap_or_default();
        match self.submit(project, history, vec![Command::AddTrack { name }]) {
            Ok(done) => {
                if let Some(track) = project.tracks().last().map(|track| track.id) {
                    self.select_track(track);
                    self.reveal = Some(track);
                }
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn can_move_track(&self, project: &Project, down: bool) -> bool {
        let tracks = project.tracks();
        let row = tracks
            .iter()
            .position(|track| self.selection.tracks.contains(&track.id));
        row.is_some_and(|row| {
            if down {
                row + 1 < tracks.len()
            } else {
                row > 0
            }
        })
    }

    pub(super) fn move_track(
        &mut self,
        project: &mut Project,
        history: &mut History,
        down: bool,
    ) -> Applied {
        let tracks = project.tracks();
        let Some(row) = tracks
            .iter()
            .position(|track| self.selection.tracks.contains(&track.id))
        else {
            return Applied::failed(&"select a track to move first");
        };
        let target = if down {
            row.checked_add(1)
        } else {
            row.checked_sub(1)
        };
        let Some(position) = target.filter(|position| *position < tracks.len()) else {
            let end = if down { "last" } else { "first" };
            return Applied::failed(&format!("the track is already {end}"));
        };
        let command = Command::MoveTrack {
            id: tracks[row].id,
            position,
        };
        self.run(project, history, vec![command])
    }
}
