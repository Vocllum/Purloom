use purloom_core::ClipId;
use purloom_ui::views::{ArrangementAction, ContextTarget};

use super::{Menu, Workbench};
use crate::editor::AppAction;

impl Workbench {
    pub(super) fn context_replaces_note_selection(&self, action: &ArrangementAction) -> bool {
        let ArrangementAction::ContextMenu { target, .. } = action else {
            return false;
        };
        let project = self.studio.project();
        let selection = self.studio.editor().selection();
        match target {
            ContextTarget::Track(row) => project
                .tracks()
                .get(*row)
                .is_some_and(|track| !selection.tracks.contains(&track.id)),
            ContextTarget::Clip(id) => {
                let id = ClipId(*id);
                project.clips().contains_key(&id) && !selection.clips.contains(&id)
            }
            ContextTarget::Empty { .. } => false,
        }
    }

    pub(super) fn run_context_command(&mut self, command: Menu, width: f64) {
        let Menu::App(action) = command else {
            self.run_menu(command, width);
            return;
        };
        let ctx = self.context(width);
        let applied = match self
            .detail
            .note_clips
            .perform(&mut self.studio, action, &ctx)
        {
            Some(applied) => {
                self.frame_state.touched += 1;
                applied
            }
            None => self.perform(action, ctx),
        };
        self.after(applied);
    }

    pub(super) fn delete_menu_tracks(&mut self, width: f64) {
        if self.studio.editor().selection().tracks.is_empty() {
            return;
        }
        let ctx = self.context(width);
        let applied = self.perform(AppAction::DeleteSelection, ctx);
        self.after(applied);
    }
}
