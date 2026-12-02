use purloom_core::{
    Addr, ChangeSet, Command, History, Project, Target, TrackId, TrackMix, MAX_GAIN,
};
use crate::legacy_domain::views::{ArrangementAction as Action, ControlPhase};

use super::commit::BUSY;
use super::{Applied, Editor};
use crate::device_params;
use crate::playback::stored_value;

#[derive(Clone, Copy)]
pub(super) enum Level {
    Gain(f32),
    Pan(f32),
}

impl Level {
    fn finite(self) -> bool {
        match self {
            Self::Gain(value) | Self::Pan(value) => value.is_finite(),
        }
    }

    fn set(self, mix: TrackMix) -> TrackMix {
        match self {
            Self::Gain(gain) => TrackMix {
                gain: gain.clamp(0.0, MAX_GAIN),
                ..mix
            },
            Self::Pan(pan) => TrackMix {
                pan: pan.clamp(-1.0, 1.0),
                ..mix
            },
        }
    }
}

pub(super) enum ControlTarget {
    Track(TrackId),
    Device { addr: Addr, leaf: Addr },
}

pub(super) struct Control {
    pub(super) target: ControlTarget,
    pub(super) edited: bool,
    pub(super) changes: ChangeSet,
}

impl Control {
    pub(super) fn device(&self) -> Option<(&Addr, &Addr)> {
        match &self.target {
            ControlTarget::Device { addr, leaf } => Some((addr, leaf)),
            ControlTarget::Track(_) => None,
        }
    }
}

fn reverted(mut changes: ChangeSet, project: &Project) -> ChangeSet {
    let before = changes.params.len();
    changes.params.retain_mut(|(target, value)| {
        let restored = match target {
            Target::Param(addr) => device_params::resolve(project, addr).map(|(_, value)| value),
            _ => stored_value(project, target),
        };
        match restored {
            Some(now) => {
                *value = now;
                true
            }
            None => false,
        }
    });
    changes.global |= changes.params.len() < before;
    changes
}

impl Editor {
    pub(super) fn abandon(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: &Action,
    ) -> Applied {
        let (keeps_rename, keeps_control) = match action {
            Action::Zoom { .. } | Action::ScrollTimeline { .. } | Action::ScrollRows { .. } => {
                (true, true)
            }
            Action::RenameTrack { .. } => (true, false),
            Action::SetGain { .. } | Action::SetPan { .. } => (false, true),
            _ => (false, false),
        };
        if !keeps_rename {
            self.renaming = None;
        }
        if keeps_control {
            return Applied::default();
        }
        self.cancel_control(project, history)
    }

    pub(super) fn begin_control(
        &mut self,
        history: &mut History,
        target: ControlTarget,
    ) -> Applied {
        match history.begin_group() {
            Ok(()) => {
                self.control = Some(Control {
                    target,
                    edited: false,
                    changes: ChangeSet::default(),
                });
                Applied::default()
            }
            Err(error) => Applied::failed(&error),
        }
    }

    pub(super) fn end_control(&mut self, history: &mut History, edit: Applied) -> Applied {
        self.control = None;
        match history.end_group() {
            Ok(()) => edit,
            Err(error) => edit.merged(Applied::failed(&error)),
        }
    }

    pub(crate) fn finish_control(&mut self, history: &mut History) -> Applied {
        if self.control.is_none() {
            return Applied::default();
        }
        self.end_control(history, Applied::default())
    }

    pub(super) fn cancel_control(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        let Some(control) = self.control.take() else {
            return Applied::default();
        };
        match history.cancel_group(project) {
            Ok(()) => Applied {
                changed: control.edited,
                changes: reverted(control.changes, project),
                ..Applied::default()
            },
            Err(error) => Applied::failed(&error),
        }
    }

    pub(super) fn control(
        &mut self,
        project: &mut Project,
        history: &mut History,
        (row, level): (usize, Level),
        phase: ControlPhase,
    ) -> Applied {
        if self.control.as_ref().and_then(Control::device).is_some() {
            return match phase {
                ControlPhase::Begin | ControlPhase::Instant => Applied::failed(&BUSY),
                _ => Applied::default(),
            };
        }
        let owner = project.tracks().get(row).map(|track| track.id);
        match phase {
            ControlPhase::Begin => {
                let cancelled = self.cancel_control(project, history);
                let Some(track) = owner else {
                    return cancelled;
                };
                cancelled.merged(self.begin_control(history, ControlTarget::Track(track)))
            }
            ControlPhase::Instant => match (owner, &self.control) {
                (_, Some(_)) => Applied::failed(&BUSY),
                (Some(track), None) => self.set_level(project, history, (track, level)),
                (None, None) => Applied::default(),
            },
            ControlPhase::Update | ControlPhase::End | ControlPhase::Cancel => {
                self.follow_control(project, history, (owner, level), phase)
            }
        }
    }

    fn follow_control(
        &mut self,
        project: &mut Project,
        history: &mut History,
        (owner, level): (Option<TrackId>, Level),
        phase: ControlPhase,
    ) -> Applied {
        let Some(ControlTarget::Track(track)) =
            self.control.as_ref().map(|control| &control.target)
        else {
            return Applied::default();
        };
        let track = *track;
        let gone = !project.tracks().iter().any(|t| t.id == track);
        if gone || phase == ControlPhase::Cancel {
            return self.cancel_control(project, history);
        }
        if owner != Some(track) {
            return Applied::default();
        }
        let edit = self.set_level(project, history, (track, level));
        if phase == ControlPhase::Update {
            return edit;
        }
        self.end_control(history, edit)
    }

    fn set_level(
        &mut self,
        project: &mut Project,
        history: &mut History,
        (track, level): (TrackId, Level),
    ) -> Applied {
        let current = project.tracks().iter().find(|t| t.id == track);
        let (Some(current), true) = (current, level.finite()) else {
            return Applied::default();
        };
        let mix = level.set(current.mix);
        if mix == current.mix {
            return Applied::default();
        }
        let command = Command::SetTrackMix { id: track, mix };
        self.run(project, history, vec![command])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_the_project_no_longer_holds_is_dropped_and_the_set_becomes_global() {
        let changes = ChangeSet {
            params: vec![(Target::Gain(TrackId(7)), 0.5)],
            ..ChangeSet::default()
        };
        let reverted = reverted(changes, &Project::new());
        assert!(reverted.params.is_empty() && reverted.global);
    }
}
