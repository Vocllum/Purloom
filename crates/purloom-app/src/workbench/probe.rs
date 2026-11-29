use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use purloom_core::{AssetId, AssetStatus, ClipId, History, Project, TrackId};
use purloom_gfx::Point;
use purloom_ui::views::{ArrangeTool, LayoutView, MixStrip, ShellNavState};
use purloom_ui::Event;

use super::format::visible_note;
use super::modals::Overlay;
use super::names::window_title;
use super::nav::{Page, Tab};
use super::{
    automation, devices, launcher, mixer, Dialog, FrameOutput, ViewState, Workbench, WAITING_TITLE,
};
use crate::editor::{ActionId, ActionRegistry, ArrangementTool, Editor};
use crate::studio::{PreviewState, Studio};
use crate::waveforms::PyramidState;

impl Workbench {
    pub fn studio(&self) -> &Studio {
        &self.studio
    }

    pub fn registry(&self) -> &ActionRegistry {
        &self.registry
    }

    pub fn shown_top_bar_pins(&self) -> Vec<String> {
        self.frame_state
            .shown_pins
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    pub fn action_exists(&self, id: &str) -> bool {
        self.registry.get_str(id).is_some()
    }

    pub fn action_shortcut_label(&self, id: &str) -> Option<String> {
        let action_id = ActionId::owned(id);
        self.registry
            .primary_shortcut_label(&action_id, cfg!(target_os = "macos"))
    }

    pub fn action_conflicts(&self) -> Vec<(String, String, String)> {
        self.registry
            .detect_conflicts()
            .into_iter()
            .map(|conflict| {
                (
                    conflict.first.as_str().to_owned(),
                    conflict.second.as_str().to_owned(),
                    conflict.trigger.to_string(),
                )
            })
            .collect()
    }

    pub fn shell_nav(&self) -> &ShellNavState {
        &self.nav.shell_nav
    }

    pub fn shell_nav_mut(&mut self) -> &mut ShellNavState {
        &mut self.nav.shell_nav
    }

    pub fn edit_layout(&self) -> bool {
        self.nav.shell_nav.edit_layout
    }

    pub fn active_arrange_tool(&self) -> ArrangeTool {
        match self.nav.arrangement_tool {
            ArrangementTool::Pointer => ArrangeTool::Pointer,
            ArrangementTool::Range => ArrangeTool::Range,
            ArrangementTool::Draw => ArrangeTool::Draw,
            ArrangementTool::Erase => ArrangeTool::Erase,
            ArrangementTool::Slice => ArrangeTool::Slice,
        }
    }

    pub fn track_meter_levels(&self, track: TrackId) -> Option<[f32; 2]> {
        self.feedback.tracks.levels(track)
    }

    pub fn all_track_meters(&self) -> Vec<(TrackId, [f32; 2])> {
        self.feedback.tracks.all_levels()
    }

    pub fn master_meter_levels(&self) -> Option<[f32; 2]> {
        self.studio.audio().map(|_| self.feedback.meter.levels())
    }

    pub fn project(&self) -> &Project {
        self.studio.project()
    }

    pub fn history(&self) -> &History {
        self.studio.history()
    }

    pub fn editor(&self) -> &Editor {
        self.studio.editor()
    }

    pub fn statuses(&self) -> &BTreeMap<AssetId, AssetStatus> {
        self.studio.statuses()
    }

    pub fn dialog(&self) -> Dialog {
        if self.studio.question().is_some() {
            return Dialog::Question;
        }
        match self.modals.overlays.last() {
            None => Dialog::None,
            Some(Overlay::Chooser(_)) => Dialog::Chooser,
            Some(Overlay::Export(_)) => Dialog::Export,
            Some(Overlay::Report(_) | Overlay::ReplacementReport { .. }) => Dialog::Report,
            Some(Overlay::Recording) => Dialog::Recording,
            Some(Overlay::ProjectSettings(_)) => Dialog::ProjectSettings,
            Some(Overlay::Preferences(_)) => Dialog::Preferences,
        }
    }

    pub fn take_backlog(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.input_gate.backlog)
    }

    pub(crate) fn take_drop_capture(&mut self) -> bool {
        std::mem::take(&mut self.input_gate.drop_capture) || self.detail.pending_note_tool.is_some()
    }

    pub(crate) fn tool_change_pending(&self) -> bool {
        self.detail.pending_note_tool.is_some()
    }

    pub fn keep_backlog(&mut self, events: Vec<Event>) {
        self.input_gate.backlog = events;
    }

    pub fn last_frame(&self) -> Option<&FrameOutput> {
        self.frame_state.last.as_ref()
    }

    pub fn set_start_directory(&mut self, dir: PathBuf) {
        self.modals.last_dir = Some(dir);
    }

    pub fn following(&self) -> bool {
        self.nav.follow
    }

    pub fn detail(&self) -> Option<ClipId> {
        self.nav.dock.filter(|_| self.nav.tab == Some(Tab::Clip))
    }

    pub fn device_controls(&self) -> Vec<(String, String, bool)> {
        let Some(track) = self.current_track() else {
            return Vec::new();
        };
        let project = self.studio.project();
        let Some(found) = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Vec::new();
        };
        let index = self
            .detail
            .devices
            .active_index(project, track)
            .unwrap_or_default();
        let Some(device) = found.devices.get(index) else {
            return Vec::new();
        };
        devices::control_addrs(&self.studio, device)
            .into_iter()
            .map(|(addr, label)| match addr {
                Some(addr) => {
                    let view = devices::control_view(&self.studio, &addr, &label);
                    (view.label, view.display, view.available)
                }
                None => (label, String::new(), false),
            })
            .collect()
    }

    pub fn active_device_index(&self) -> Option<usize> {
        let track = self.current_track()?;
        self.detail
            .devices
            .active_index(self.studio.project(), track)
    }

    pub fn device_cells(&self) -> Option<(u16, Vec<(u16, u16)>)> {
        let track = self.current_track()?;
        let project = self.studio.project();
        let found = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)?;
        let index = self
            .detail
            .devices
            .active_index(project, track)
            .unwrap_or_default();
        devices::panel_cells(found.devices.get(index)?)
    }

    pub fn layout_view(&self) -> Option<LayoutView<'_>> {
        self.detail.devices.layout_view()
    }

    pub fn graph_nodes(&self) -> Vec<purloom_ui::views::GraphModelNode> {
        self.detail.devices.nodes()
    }

    pub fn graph_pan(&self) -> Point {
        self.nav.workspace.graph.camera.pan
    }

    pub fn graph_epoch(&self) -> Option<u64> {
        self.detail.devices.model().map(|model| model.epoch)
    }

    pub fn graph_inspector(&self) -> Option<purloom_ui::views::Inspector> {
        self.detail
            .devices
            .model()
            .map(|model| model.inspector.clone())
    }

    pub fn graph_catalogue(&self) -> Vec<String> {
        self.detail.devices.model().map_or_else(Vec::new, |model| {
            model
                .catalogue
                .iter()
                .map(|item| item.label.clone())
                .collect()
        })
    }

    pub fn devices_open(&self) -> bool {
        self.nav.tab == Some(Tab::Devices)
    }

    pub fn mixer_strips(&self) -> Vec<MixStrip> {
        mixer::strips(
            &self.studio,
            &self.studio.editor().selection().tracks,
            &self.feedback.tracks,
        )
    }

    pub fn mixer_open(&self) -> bool {
        self.nav.page == Page::Mixer
    }

    pub fn launcher_open(&self) -> bool {
        self.nav.page == Page::Launcher
    }

    pub fn launcher_rows(&self) -> Vec<u32> {
        let grid = launcher::Grid::build(&self.studio);
        grid.rows.iter().map(|row| row.scene).collect()
    }

    pub fn launcher_scroll(&self) -> (f32, f32) {
        let state = self.view.state.launcher();
        (state.horizontal.offset, 0.0)
    }

    pub fn device_gesture_active(&self) -> bool {
        self.detail.devices.holding()
            || self.nav.workspace.graph.holding()
            || self.nav.workspace.surface.holding()
    }

    pub fn toast_count(&self) -> usize {
        self.feedback.toasts.len()
    }

    pub fn status_message(&self) -> Option<String> {
        let audio = self.audio_text();
        visible_note(
            self.feedback.current_note(self.frame_state.now),
            audio.as_ref(),
        )
        .map(|(text, _)| text.to_owned())
    }

    pub fn selected_note_clips(&self) -> Vec<ClipId> {
        self.detail.note_clips.selection.iter().copied().collect()
    }

    pub fn selected_notes(&self) -> Vec<purloom_core::NoteId> {
        self.detail.note_editor.selection.iter().copied().collect()
    }

    pub fn notes_gesture_active(&self) -> bool {
        self.detail.note_editor.holding()
    }

    pub fn notes_scroll(&self) -> f32 {
        self.workspace_ui.notes.scroll.offset
    }

    pub fn notes_viewport(&self) -> purloom_ui::timeline::Viewport {
        self.detail.note_editor.viewport
    }

    pub fn browser_entries(&self) -> &[crate::studio::BrowserEntry] {
        self.browser.entries()
    }

    pub fn browser_scroll(&self) -> f32 {
        self.workspace_ui.browser.scroll.offset
    }

    pub fn shown_preview(&self) -> Option<(AssetId, PreviewState)> {
        self.frame_state.shown_preview
    }

    pub fn export_summary(&self) -> Option<&str> {
        self.modals
            .overlays
            .iter()
            .rev()
            .find_map(|overlay| match overlay {
                Overlay::Export(draft) => Some(draft.summary()),
                _ => None,
            })
    }

    pub fn export_problem(&self) -> Option<&str> {
        self.modals
            .overlays
            .iter()
            .rev()
            .find_map(|overlay| match overlay {
                Overlay::Export(draft) => draft.problem.as_deref(),
                _ => None,
            })
    }

    pub fn report(&self) -> Option<(&str, &[String])> {
        match self.modals.overlays.last() {
            Some(Overlay::Report(report) | Overlay::ReplacementReport { report, .. }) => {
                Some((&report.title, &report.lines))
            }
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        if !self.studio.is_open() {
            return WAITING_TITLE.to_owned();
        }
        let base = window_title(self.studio.folder());
        if self.studio.is_dirty() {
            format!("{base} *")
        } else {
            base
        }
    }

    pub fn animating(&self) -> bool {
        !self.feedback.toasts.is_empty()
            || self.feedback.meter.moving()
            || ((self.mixer_visible() || self.arrange_visible()) && self.feedback.tracks.active())
            || self.input_gate.hovering > 0
            || !self.input_gate.backlog.is_empty()
            || self
                .frame_state
                .noted_until
                .is_some_and(|until| self.frame_state.now >= until)
            || self.chip_owed()
            || self.studio.jobs().opening
            || self.studio.preview() != self.frame_state.shown_preview
            || self.detail.pending_note_tool.is_some()
            || (self.dock_is_notes() && self.detail.note_editor.tool != self.detail.shown_note_tool)
    }

    fn chip_owed(&self) -> bool {
        match (&self.frame_state.shown_chip, self.audio_text()) {
            (Some(shown), Some(now)) => *shown != now,
            _ => false,
        }
    }

    pub fn folder(&self) -> &Path {
        self.studio.folder().unwrap_or(Path::new(""))
    }

    pub fn view_state(&self) -> &ViewState {
        &self.view
    }

    pub fn load_waveforms(&mut self, wake: impl Fn() + Send + 'static) {
        self.studio.start_waveforms_with(wake);
        self.cache.clear();
    }

    pub fn wait_waveforms(&mut self) {
        self.studio.wait_waveforms();
    }

    pub fn waveform_state(&self, asset: AssetId) -> Option<&PyramidState> {
        self.studio.waveform_state(asset)
    }

    pub fn pending_waveforms(&self) -> usize {
        self.studio.pending_waveforms()
    }

    pub fn automation_content(&self) -> f64 {
        let far = automation::Automation::far_tick(&self.studio, self.current_track());
        automation::Automation::content(self.studio.project(), far)
    }

    pub fn automation_viewport(&self) -> purloom_ui::timeline::Viewport {
        self.detail.automation.viewport
    }

    pub fn automation_open(&self) -> bool {
        self.nav.tab == Some(Tab::Automation)
    }

    pub fn automation_points(&self) -> Vec<(i64, f32)> {
        let shown = self
            .detail
            .automation
            .shown(&self.studio, self.current_track());
        shown
            .points
            .iter()
            .map(|point| (point.tick, point.unit))
            .collect()
    }

    pub fn automation_targets(&self) -> Vec<(String, bool, bool)> {
        let shown = self
            .detail
            .automation
            .shown(&self.studio, self.current_track());
        shown
            .targets
            .iter()
            .map(|target| (target.name.clone(), target.automated, target.selected))
            .collect()
    }
}
