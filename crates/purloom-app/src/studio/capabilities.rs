use super::Studio;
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
            _ => self.editor.permits(&self.project, &self.history, action),
        }
    }
}
