use super::{RecordingActivity, Studio};
use crate::editor::AppAction;

impl Studio {
    pub fn can(&self, action: AppAction) -> bool {
        match action {
            _ if action.view_level() => true,
            _ if action.preview_volume().is_some() => true,
            AppAction::NewProject | AppAction::OpenProject => true,
            _ if !self.is_open() => false,
            AppAction::PlayStop | AppAction::StopOrHome => self.audio.attached(),
            AppAction::SaveProject | AppAction::ImportAudio => true,
            AppAction::ExportAudio => self.export.is_none(),
            AppAction::ProjectSettings => self.project_settings_blocked().is_none(),
            _ => self.editor.permits(&self.project, &self.history, action),
        }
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
