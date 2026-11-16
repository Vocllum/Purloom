use super::Studio;
use crate::editor::AppAction;

impl Studio {
    pub fn can(&self, action: AppAction) -> bool {
        match action {
            _ if action.view_level() => true,
            AppAction::NewProject | AppAction::OpenProject => true,
            _ if !self.is_open() => false,
            AppAction::PlayStop | AppAction::StopOrHome => self.audio.attached(),
            AppAction::SaveProject | AppAction::ImportAudio | AppAction::ExportAudio => true,
            _ => self.editor.permits(&self.project, &self.history, action),
        }
    }
}
