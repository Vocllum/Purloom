use purloom_core::{Command, History, Project, TrackId, TrackMix, MAX_GAIN};
use purloom_ui::views::{ArrangementAction as Action, ControlPhase};

use super::commit::BUSY;
use super::{Applied, Editor};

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

pub(super) struct Control {
    pub(super) track: TrackId,
    edited: bool,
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
        let owner = project.tracks().get(row).map(|track| track.id);
        match phase {
            ControlPhase::Begin => {
                let cancelled = self.cancel_control(project, history);
                let Some(track) = owner else {
                    return cancelled;
                };
                match history.begin_group() {
                    Ok(()) => {
                        self.control = Some(Control {
                            track,
                            edited: false,
                        });
                        cancelled
                    }
                    Err(error) => Applied::failed(&error),
                }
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
        let Some(track) = self.control.as_ref().map(|control| control.track) else {
            return Applied::default();
        };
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
        self.control = None;
        match history.end_group() {
            Ok(()) => edit,
            Err(error) => edit.merged(Applied::failed(&error)),
        }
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
        match self.submit(project, history, vec![command]) {
            Ok(done) => {
                if let Some(control) = &mut self.control {
                    control.edited = true;
                }
                done.applied
            }
            Err(refused) => refused,
        }
    }
}
