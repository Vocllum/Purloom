use purloom_core::{History, Project};

use super::{Applied, Editor, ViewContext};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppAction {
    Undo,
    Redo,
    SelectAll,
    Escape,
    SelectClipPrev { extend: bool },
    SelectClipNext { extend: bool },
    SelectTrackAbove,
    SelectTrackBelow,
    DeleteSelection,
    DuplicateSelection,
    SplitAtPlayStart,
    NudgeLeft { fine: bool },
    NudgeRight { fine: bool },
    AddAudioTrack,
    MoveTrackUp,
    MoveTrackDown,
    PlayStop,
    StopOrHome,
    ToggleLoop,
    ZoomIn,
    ZoomOut,
    GridFiner,
    GridCoarser,
    ToggleAdaptiveGrid,
    ToggleSnap,
    NewProject,
    OpenProject,
    SaveProject,
}

impl AppAction {
    pub(super) fn repeats(self) -> bool {
        matches!(
            self,
            Self::Undo
                | Self::Redo
                | Self::SelectClipPrev { .. }
                | Self::SelectClipNext { .. }
                | Self::SelectTrackAbove
                | Self::SelectTrackBelow
                | Self::NudgeLeft { .. }
                | Self::NudgeRight { .. }
                | Self::DeleteSelection
                | Self::ZoomIn
                | Self::ZoomOut
        )
    }
}

impl Editor {
    pub fn perform(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: AppAction,
        ctx: ViewContext,
    ) -> Applied {
        self.prune(project);
        self.renaming = None;
        let applied = match action {
            AppAction::Undo => return self.undo(project, history),
            AppAction::Redo => return self.redo(project, history),
            AppAction::SelectAll => self.select_all(project),
            AppAction::Escape => self.escape(project, history),
            AppAction::SelectClipPrev { extend } => self.step_clip(project, (false, extend)),
            AppAction::SelectClipNext { extend } => self.step_clip(project, (true, extend)),
            AppAction::SelectTrackAbove => self.step_track(project, true),
            AppAction::SelectTrackBelow => self.step_track(project, false),
            AppAction::DeleteSelection => self.delete_selection(project, history),
            AppAction::DuplicateSelection => self.duplicate_selection(project, history),
            AppAction::SplitAtPlayStart => self.split_at_play_start(project, history),
            AppAction::NudgeLeft { fine } => self.nudge(project, history, &ctx, (false, fine)),
            AppAction::NudgeRight { fine } => self.nudge(project, history, &ctx, (true, fine)),
            AppAction::AddAudioTrack => self.add_audio_track(project, history),
            AppAction::MoveTrackUp => self.move_track(project, history, false),
            AppAction::MoveTrackDown => self.move_track(project, history, true),
            AppAction::ToggleLoop => {
                self.loop_enabled = !self.loop_enabled;
                Applied::default()
            }
            AppAction::ToggleSnap => {
                self.snap.enabled = !self.snap.enabled;
                Applied::default()
            }
            _ => Applied {
                deferred: Some(action),
                ..Applied::default()
            },
        };
        self.message.clone_from(&applied.message);
        applied
    }

    fn escape(&mut self, project: &mut Project, history: &mut History) -> Applied {
        if !self.busy() {
            self.selection.clear();
            return Applied::default();
        }
        self.gesture = None;
        self.looping = None;
        self.cancel_control(project, history)
    }
}
