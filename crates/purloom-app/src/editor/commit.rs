use std::collections::BTreeSet;

use purloom_core::{ClipId, Command, History, Project, TrackId};

use super::connections::check_connections;
use super::mix::{Control, ControlTarget};
use super::{Applied, Editor};
use crate::legacy_domain::display_text;

pub(super) const BUSY: &str = "finish the drag before editing";

pub(super) struct Done {
    pub(super) made: Vec<ClipId>,
    pub(super) applied: Applied,
}

pub(super) fn batch(mut commands: Vec<Command>) -> Option<Command> {
    match commands.len() {
        0 => None,
        1 => commands.pop(),
        _ => Some(Command::Batch(commands)),
    }
}

fn touched_tracks(project: &Project, command: &Command, found: &mut BTreeSet<TrackId>) {
    let track_of = |id: &ClipId| project.clips().get(id).map(|clip| clip.track);
    let note_track_of = |id: &ClipId| project.note_clip(*id).map(|clip| clip.track);
    match command {
        Command::Batch(commands) => commands
            .iter()
            .for_each(|command| touched_tracks(project, command, found)),
        Command::AddClip { track, .. }
        | Command::DuplicateAudioClip { track, .. }
        | Command::AddNoteClip { track, .. }
        | Command::DuplicateNoteClip { track, .. } => {
            found.insert(*track);
        }
        Command::CopyToArranger { slot, track, .. }
            if matches!(
                project.launcher_slots().get(slot),
                Some(purloom_core::LauncherClip::Audio(_))
            ) =>
        {
            found.insert(*track);
        }
        Command::MoveClip { id, track, .. } => {
            found.insert(*track);
            found.extend(track_of(id));
        }
        Command::MoveNoteClip { id, .. } | Command::SplitNoteClip { id, .. } => {
            found.extend(note_track_of(id));
        }
        Command::MoveNoteClipTo { id, track, .. } => {
            found.insert(*track);
            found.extend(note_track_of(id));
        }
        Command::TrimClip { id, .. }
        | Command::SetClipStretch { id, .. }
        | Command::CropStretchedClip { id, .. }
        | Command::SplitStretchedClip { id, .. } => found.extend(track_of(id)),
        _ => {}
    }
}

fn overlaps(project: &Project, track: TrackId) -> bool {
    let spans = project
        .clips_on_track(track)
        .filter_map(|clip| Some((clip.start.0, project.clip_end(clip.id)?.0)));
    let mut spans: Vec<(i64, i64)> = spans.collect();
    spans.sort_unstable();
    let mut reach = i64::MIN;
    spans.iter().any(|&(start, end)| {
        let hit = start < reach;
        reach = reach.max(end);
        hit
    })
}

fn hint(
    project: &Project,
    (touched, before): (&BTreeSet<TrackId>, &BTreeSet<TrackId>),
) -> Option<String> {
    let names: Vec<String> = project
        .tracks()
        .iter()
        .filter(|track| touched.contains(&track.id) && !before.contains(&track.id))
        .filter(|track| overlaps(project, track.id))
        .map(|track| display_text(&track.name))
        .collect();
    (!names.is_empty()).then(|| {
        let names = names.join(", ");
        format!("Clips overlap on {names}: the engine plays both")
    })
}

impl Editor {
    fn allows(&self, command: &Command) -> bool {
        let target = self.control.as_ref().map(|control| &control.target);
        let own_control = match (target, command) {
            (None, _) => true,
            (Some(ControlTarget::Track(track)), Command::SetTrackMix { id, .. }) => id == track,
            (Some(ControlTarget::Device { leaf, .. }), Command::SetDeviceParam { id, key, .. }) => {
                *id == leaf.device && *key == leaf.key
            }
            _ => false,
        };
        own_control && self.gesture.is_none() && self.looping.is_none()
    }

    pub(super) fn submit(
        &mut self,
        project: &mut Project,
        history: &mut History,
        commands: Vec<Command>,
    ) -> Result<Done, Applied> {
        let Some(command) = batch(commands) else {
            return Ok(Done {
                made: Vec::new(),
                applied: Applied::default(),
            });
        };
        if !self.allows(&command) {
            return Err(Applied::failed(&BUSY));
        }
        check_connections(project, &command).map_err(|text| Applied::failed(&text))?;
        let mut touched = BTreeSet::new();
        touched_tracks(project, &command, &mut touched);
        let tracks = touched.iter().copied();
        let before: BTreeSet<TrackId> = tracks.filter(|track| overlaps(project, *track)).collect();
        let first_new = ClipId(project.next_id());
        let changes = history
            .commit_changes(project, command)
            .map_err(|error| Applied::failed(&error))?;
        let Some(changes) = changes else {
            return Ok(Done {
                made: Vec::new(),
                applied: Applied::default(),
            });
        };
        if let Some(control) = &mut self.control {
            control.edited = true;
            control.changes.merge(changes.clone());
        }
        self.prune(project);
        let made: Vec<ClipId> = project
            .clips()
            .range(first_new..)
            .map(|(id, _)| *id)
            .chain(project.note_clips().range(first_new..).map(|(id, _)| *id))
            .collect();
        Ok(Done {
            made,
            applied: Applied {
                changed: true,
                changes,
                message: hint(project, (&touched, &before)),
                ..Applied::default()
            },
        })
    }

    pub(super) fn run(
        &mut self,
        project: &mut Project,
        history: &mut History,
        commands: Vec<Command>,
    ) -> Applied {
        let result = self.submit(project, history, commands);
        result.map_or_else(|refused| refused, |done| done.applied)
    }

    pub fn commit(
        &mut self,
        project: &mut Project,
        history: &mut History,
        command: Command,
    ) -> Applied {
        let applied = if self.control.as_ref().and_then(Control::device).is_some() {
            Applied::failed(&BUSY)
        } else {
            self.run(project, history, vec![command])
        };
        self.message.clone_from(&applied.message);
        applied
    }
}
