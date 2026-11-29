use purloom_gfx::Rect;
use purloom_ui::views::{arrangement_layout, ArrangementOutput, ArrangementView};
use purloom_ui::{Event, Ui};

use super::Waves;
use crate::workbench::view::arrangement_view;
use crate::workbench::Workbench;

impl Workbench {
    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> ArrangementOutput {
        self.frame_state.now = ui.now();
        self.sync_ui_theme(ui);
        self.studio.poll_waveforms();
        self.follow();
        let rows = arrangement_layout(area).rows;
        let width = f64::from(rows.width);
        self.view.fit(self.frame_state.content, width);
        self.reveal(rows.height);
        let view = self.build_arrangement_view(width);
        let output = ui.arrangement(area, &view, &mut self.view.state);
        for action in &output.actions {
            self.arrange(*action, width);
        }
        self.route_dock_focus(ui, events);
        self.route_keys(ui, events, width);
        self.pump();
        output
    }

    pub(in crate::workbench) fn build_arrangement_view(&mut self, width: f64) -> ArrangementView {
        let content = self.frame_state.content;
        let mut waves = Waves {
            studio: &self.studio,
            cache: &mut self.cache,
        };
        let mut view = arrangement_view(
            self.studio.project(),
            self.studio.statuses(),
            &self.view,
            content,
            width,
            &mut waves,
        );
        self.studio.editor().overlay(&mut view);
        self.detail.note_clips.overlay(&mut view);
        view.playhead = self.playhead();
        view
    }

    pub(in crate::workbench) fn reveal(&mut self, rows_height: f32) {
        if let Some(track) = self.studio.take_reveal() {
            let row = self
                .studio
                .project()
                .tracks()
                .iter()
                .position(|t| t.id == track);
            if let Some(row) = row {
                self.view.reveal_row(row, rows_height);
            }
        }
    }

    pub(in crate::workbench) fn playhead(&self) -> Option<i64> {
        let status = self.studio.audio().filter(|status| status.playing)?;
        Some(status.position.0)
    }
}
