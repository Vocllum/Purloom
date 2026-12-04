use std::collections::BTreeSet;

use crate::legacy_domain::views::NotesTool;
use purloom_core::{ClipId, History, Project};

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
    pub const fn id(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::SelectAll => "select_all",
            Self::Escape => "escape",
            Self::SelectClipPrev { extend: false } => "select_previous_clip",
            Self::SelectClipPrev { extend: true } => "extend_selection_previous_clip",
            Self::SelectClipNext { extend: false } => "select_next_clip",
            Self::SelectClipNext { extend: true } => "extend_selection_next_clip",
            Self::SelectTrackAbove => "select_track_above",
            Self::SelectTrackBelow => "select_track_below",
            Self::DeleteSelection => "delete_selection",
            Self::DuplicateSelection => "duplicate_selection",
            Self::SplitAtPlayStart => "split_at_play_start",
            Self::NudgeLeft { fine: false } => "nudge_left",
            Self::NudgeLeft { fine: true } => "nudge_left_fine",
            Self::NudgeRight { fine: false } => "nudge_right",
            Self::NudgeRight { fine: true } => "nudge_right_fine",
            Self::AddAudioTrack => "add_audio_track",
            Self::MoveTrackUp => "move_track_up",
            Self::MoveTrackDown => "move_track_down",
            Self::PlayStop => "play_stop",
            Self::StopOrHome => "stop_or_home",
            Self::ToggleLoop => "toggle_loop",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomFit => "zoom_fit",
            Self::GridFiner => "grid_finer",
            Self::GridCoarser => "grid_coarser",
            Self::ToggleAdaptiveGrid => "toggle_adaptive_grid",
            Self::ToggleSnap => "toggle_snap",
            Self::NewProject => "new_project",
            Self::OpenProject => "open_project",
            Self::SaveProject => "save_project",
            Self::ImportAudio => "import_audio",
            Self::ExportAudio => "export_audio",
            Self::ProjectSettings => "project_settings",
            Self::PreviewVolumeUp => "preview_volume_up",
            Self::PreviewVolumeDown => "preview_volume_down",
            Self::ResetPreviewVolume => "preview_volume_reset",
            Self::MutePreview => "preview_volume_mute",
            Self::SetNotesTool(NotesTool::Select) => "notes_tool_select",
            Self::SetNotesTool(NotesTool::Draw) => "notes_tool_draw",
            Self::SetNotesTool(NotesTool::Erase) => "notes_tool_erase",
            Self::OpenCommandBar => "open_command_bar",
            Self::KeyboardShortcuts => "keyboard_shortcuts",
        }
    }

    pub fn shortcut_id(self) -> Option<&'static str> {
        Some(self.id())
    }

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
        self.perform_inner(project, history, action, ctx, None)
    }

    pub(crate) fn perform_with_note_clips(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: AppAction,
        ctx: ViewContext,
        notes: &mut BTreeSet<ClipId>,
    ) -> Applied {
        self.perform_inner(project, history, action, ctx, Some(notes))
    }

    fn perform_inner(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: AppAction,
        ctx: ViewContext,
        mut notes: Option<&mut BTreeSet<ClipId>>,
    ) -> Applied {
        self.prune(project);
        let legacy_track = notes.is_some();
        if let Some(ext) = notes.as_deref_mut() {
            ext.retain(|id| project.note_clip(*id).is_some());
            self.selection.note_clips = ext.clone();
        }
        self.renaming = None;
        let applied = match action {
            AppAction::Undo => return self.undo(project, history),
            AppAction::Redo => return self.redo(project, history),
            AppAction::SelectAll => self.select_all(project),
            AppAction::Escape => self.escape(project, history),
            AppAction::SelectClipPrev { extend } => {
                self.step_clip(project, legacy_track, (false, extend))
            }
            AppAction::SelectClipNext { extend } => {
                self.step_clip(project, legacy_track, (true, extend))
            }
            AppAction::SelectTrackAbove => self.step_track(project, legacy_track, true),
            AppAction::SelectTrackBelow => self.step_track(project, legacy_track, false),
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
        if let Some(ext) = notes {
            match action {
                AppAction::SelectClipPrev { .. }
                | AppAction::SelectClipNext { .. }
                | AppAction::SelectTrackAbove
                | AppAction::SelectTrackBelow
                | AppAction::DeleteSelection
                | AppAction::DuplicateSelection
                | AppAction::SplitAtPlayStart => {
                    *ext = self.selection.note_clips.clone();
                }
                AppAction::AddAudioTrack if applied.changed => {
                    ext.clear();
                }
                _ => {}
            }
        }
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
                || self
                    .selection
                    .note_clips
                    .iter()
                    .any(|id| project.note_clip(*id).is_some())
        };
        match action {
            AppAction::Undo => idle && history.undo_len() > 0,
            AppAction::Redo => idle && history.redo_len() > 0,
            AppAction::SelectAll => {
                tracks || !project.clips().is_empty() || !project.note_clips().is_empty()
            }
            AppAction::Escape => !idle || tracks || self.selection.has_clips(),
            AppAction::SelectClipPrev { .. }
            | AppAction::SelectClipNext { .. }
            | AppAction::SelectTrackAbove
            | AppAction::SelectTrackBelow => {
                !project.clips().is_empty() || !project.note_clips().is_empty()
            }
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
