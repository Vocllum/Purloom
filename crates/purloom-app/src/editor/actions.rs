use std::collections::BTreeSet;

use purloom_core::{ClipId, History, Project};
use purloom_ui::views::NotesTool;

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
    ZoomFit,
    GridFiner,
    GridCoarser,
    ToggleAdaptiveGrid,
    ToggleSnap,
    NewProject,
    OpenProject,
    SaveProject,
    ImportAudio,
    ExportAudio,
    ProjectSettings,
    PreviewVolumeUp,
    PreviewVolumeDown,
    ResetPreviewVolume,
    MutePreview,
    SetNotesTool(NotesTool),
    OpenCommandBar,
    KeyboardShortcuts,
}

impl AppAction {
    pub(crate) fn works_without_project(self) -> bool {
        matches!(
            self,
            Self::NewProject | Self::OpenProject | Self::OpenCommandBar | Self::KeyboardShortcuts
        )
    }

    pub(crate) fn works_while_typing(self) -> bool {
        self == Self::OpenCommandBar
    }

    pub(crate) fn view_level(self) -> bool {
        matches!(
            self,
            Self::ZoomIn
                | Self::ZoomOut
                | Self::ZoomFit
                | Self::GridFiner
                | Self::GridCoarser
                | Self::ToggleAdaptiveGrid
        )
    }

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
        self.perform_with_note_clips(project, history, action, ctx, &mut BTreeSet::new())
    }

    pub(crate) fn perform_with_note_clips(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: AppAction,
        ctx: ViewContext,
        notes: &mut BTreeSet<ClipId>,
    ) -> Applied {
        self.prune(project);
        self.renaming = None;
        let applied = match action {
            AppAction::Undo => return self.undo(project, history),
            AppAction::Redo => return self.redo(project, history),
            AppAction::SelectAll => self.select_all(project),
            AppAction::Escape => self.escape(project, history),
            AppAction::SelectClipPrev { extend } => self.step_clip(project, notes, (false, extend)),
            AppAction::SelectClipNext { extend } => self.step_clip(project, notes, (true, extend)),
            AppAction::SelectTrackAbove => self.step_track(project, notes, true),
            AppAction::SelectTrackBelow => self.step_track(project, notes, false),
            AppAction::DeleteSelection => self.delete_selection(project, history),
            AppAction::DuplicateSelection => self.duplicate_selection(project, history),
            AppAction::SplitAtPlayStart => self.split_at_play_start(project, history),
            AppAction::NudgeLeft { fine } => {
                self.nudge(project, history, (&ctx, notes), (false, fine))
            }
            AppAction::NudgeRight { fine } => {
                self.nudge(project, history, (&ctx, notes), (true, fine))
            }
            AppAction::AddAudioTrack => {
                let applied = self.add_audio_track(project, history);
                if applied.changed {
                    notes.clear();
                }
                applied
            }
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

    pub(crate) fn permits(&self, project: &Project, history: &History, action: AppAction) -> bool {
        let idle = !self.busy();
        let tracks = !self.selection.tracks.is_empty();
        let picked = || {
            self.selection
                .clips
                .iter()
                .any(|id| project.clips().contains_key(id))
        };
        match action {
            AppAction::Undo => idle && history.undo_len() > 0,
            AppAction::Redo => idle && history.redo_len() > 0,
            AppAction::SelectAll => {
                tracks || !project.clips().is_empty() || !project.note_clips().is_empty()
            }
            AppAction::Escape => !idle || tracks || !self.selection.clips.is_empty(),
            AppAction::SelectClipPrev { .. }
            | AppAction::SelectClipNext { .. }
            | AppAction::SelectTrackAbove
            | AppAction::SelectTrackBelow => !project.clips().is_empty(),
            AppAction::DeleteSelection => idle && (tracks || picked()),
            AppAction::DuplicateSelection => idle && picked(),
            AppAction::SplitAtPlayStart => idle && self.can_split(project),
            AppAction::NudgeLeft { .. } | AppAction::NudgeRight { .. } => idle && picked(),
            AppAction::AddAudioTrack => idle,
            AppAction::MoveTrackUp => idle && self.can_move_track(project, false),
            AppAction::MoveTrackDown => idle && self.can_move_track(project, true),
            AppAction::ToggleLoop | AppAction::ToggleSnap => true,
            AppAction::PlayStop
            | AppAction::StopOrHome
            | AppAction::NewProject
            | AppAction::OpenProject
            | AppAction::SaveProject
            | AppAction::ImportAudio
            | AppAction::ExportAudio
            | AppAction::ProjectSettings
            | AppAction::PreviewVolumeUp
            | AppAction::PreviewVolumeDown
            | AppAction::ResetPreviewVolume
            | AppAction::MutePreview
            | AppAction::SetNotesTool(_)
            | AppAction::OpenCommandBar
            | AppAction::KeyboardShortcuts
            | AppAction::ZoomIn
            | AppAction::ZoomOut
            | AppAction::ZoomFit
            | AppAction::GridFiner
            | AppAction::GridCoarser
            | AppAction::ToggleAdaptiveGrid => false,
        }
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
