use purloom_core::Tick;
use purloom_ui::timeline::position_text;
use purloom_ui::views::{ArrangementView, RecordView, TransportView};

use crate::editor::AppAction;
use crate::studio::RecordingActivity;
use crate::timeline_map::meters_for_ui;
use crate::workbench::auto_record::mode_label;
use crate::workbench::format::{format_tempo, grid_label, signature_text, single_meter};
use crate::workbench::view::left_meter;
use crate::workbench::{record, Workbench};

pub(super) struct TransportTexts {
    position: String,
    tempo: String,
    signature: String,
    signature_editable: bool,
    grid: String,
}

impl Workbench {
    pub(super) fn transport_texts(&self, view: &ArrangementView) -> TransportTexts {
        let project = self.studio.project();
        let meters = meters_for_ui(project.meter_map());
        let tick = self
            .studio
            .audio()
            .filter(|status| status.playing)
            .map_or_else(|| self.studio.editor().play_start().0, |s| s.position.0);
        let beat_bar = left_meter(project, self.view.viewport);
        let step = view.grid_step;
        TransportTexts {
            position: position_text(tick, &meters),
            tempo: format_tempo(project.tempo_map().tempo_at(Tick(0)).bpm()),
            signature: signature_text(project.meter_map()),
            signature_editable: single_meter(project.meter_map()).is_some(),
            grid: grid_label(step, beat_bar.bar().0),
        }
    }

    pub(super) fn transport_view<'a>(
        &self,
        texts: &'a TransportTexts,
        record_elapsed: &'a str,
        activity: RecordingActivity,
    ) -> TransportView<'a> {
        TransportView {
            playing: self.studio.audio().is_some_and(|status| status.playing),
            can_play: self.studio.can(AppAction::PlayStop),
            looping: self.studio.editor().loop_enabled(),
            follow: self.nav.follow,
            snap: self.studio.editor().snap.enabled,
            position: &texts.position,
            tempo: &texts.tempo,
            signature: &texts.signature,
            signature_editable: texts.signature_editable,
            project_generation: self.studio.generation().0,
            grid: &texts.grid,
            grid_auto: self.view.grid.adaptive,
            can_undo: self.studio.can(AppAction::Undo),
            can_redo: self.studio.can(AppAction::Redo),
            level_db: self.studio.audio().map(|_| self.feedback.meter.levels()),
            record: RecordView {
                phase: record::phase_of(activity),
                elapsed: record_elapsed,
            },
            auto_write_mode: mode_label(self.auto_write_mode),
            take_lane_loop_recording: self.studio.take_lane_loop_recording(),
        }
    }
}
