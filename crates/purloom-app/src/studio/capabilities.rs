use super::{RecordingActivity, RecordingPhase, Studio};
use crate::editor::AppAction;

impl Studio {
    pub fn can(&self, action: AppAction) -> bool {
        match action {
            _ if action.view_level() => true,
            _ if action.preview_volume().is_some() => true,
            AppAction::NewProject | AppAction::OpenProject => true,
            _ if !self.is_open() => false,
            _ if self.recording_blocks_action(action).is_some() => false,
            AppAction::PlayStop | AppAction::StopOrHome => self.audio.attached(),
            AppAction::SaveProject | AppAction::ImportAudio => true,
            AppAction::ExportAudio => self.export.is_none(),
            AppAction::ProjectSettings => self.project_settings_blocked().is_none(),
            _ => self.editor.permits(&self.project, &self.history, action),
        }
    }

    pub(super) fn recording_blocks_action(&self, action: AppAction) -> Option<&'static str> {
        let take = self.recording_status()?;
        match action {
            AppAction::Undo | AppAction::Redo => self.recording_history_blocked(),
            AppAction::ToggleLoop => self.recording_blocks_loop_change(),
            AppAction::DeleteSelection if self.editor.selection().tracks.contains(&take.track) => {
                self.recording_blocks_removal(take.track)
            }
            _ => None,
        }
    }

    pub(crate) fn recording_history_blocked(&self) -> Option<&'static str> {
        self.recording_status().map(|status| match status.phase {
            RecordingPhase::Starting | RecordingPhase::Recording => "请先结束录音，再撤销或重做。",
            RecordingPhase::Stopping | RecordingPhase::Finalizing => {
                "录音正在写入工程，请稍后再撤销或重做。"
            }
        })
    }

    pub fn project_settings_blocked(&self) -> Option<&'static str> {
        if !self.is_open() {
            return Some("Open a project before changing project settings.");
        }
        if matches!(self.recording_activity(), RecordingActivity::Active(_)) {
            return Some("Stop recording to use this command.");
        }
        let jobs = self.jobs();
        (jobs.opening || jobs.saving || jobs.asking)
            .then_some("Another project operation is in progress.")
    }
}
