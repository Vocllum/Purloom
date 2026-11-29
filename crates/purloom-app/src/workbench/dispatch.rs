use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use purloom_core::{
    ClipId, Command, DeviceId, MeterMap, Target, Tempo, TempoMap, Tick, TrackId, MAX_TIME,
};
use purloom_gfx::Point;
use purloom_ui::views::{
    ArrangementAction, AudioState, AutomationAction, BrowserAction, ContextTarget, ControlPhase,
    DeviceAction, DeviceGraphAction, DockAction, LauncherAction, MixerAction, NoteAction,
    PageCrumb, PageStack, PagesAction, PeekStack, PinAction, PreferencesTab, ShellAction,
    ShellLayout, StartAction, StatusAction, Tone, TransportAction,
};
use purloom_ui::{Event, ToastKind};

use super::browser::ItemSource;
use super::chooser::{start_directory, Purpose};
use super::format::{folder_name, parse_signature, replaces_selection, single_meter};
use super::modals::Overlay;
use super::names::display_text;
use super::nav::{Page, Tab};
use super::view::{content_of, left_meter};
use super::{
    ask, audio, chooser, devices, launcher, menus, mixer, note_clips, notes, record, Dialog,
    ViewState, Workbench,
};
use crate::editor::{
    ActionContext, ActionDescriptor, ActionHandlerKind, ActionId, ActionRegistry, ActionScope,
    ActionTrigger, AppAction, Applied, ArrangementTool, RegistryError, ViewContext,
    WorkbenchAction,
};
use crate::lifecycle::{Choice, DeviceAssetImport, Generation};
use crate::studio::{
    AutoWriteMode, FolderUse, InputRoute, Need, RecordingActivity, RecordingError,
    RecordingInputChoices, Request, Studio, StudioEvent, SuiteInsertTarget, EVENT_LIMIT,
    PRESET_EXTENSION,
};
use crate::LauncherSource;

impl Workbench {
    pub fn set_shortcuts_file(&mut self, path: Option<PathBuf>) {
        self.shortcuts_file = path;
    }

    pub fn set_shortcut_overrides(
        &mut self,
        overrides: Vec<(ActionId, Vec<ActionTrigger>)>,
    ) -> Result<(), RegistryError> {
        let registry = ActionRegistry::with_shortcut_overrides(overrides)?;
        self.apply_registry(registry);
        Ok(())
    }

    pub fn apply_registry(&mut self, registry: ActionRegistry) {
        self.registry = registry;
        let mac = cfg!(target_os = "macos");
        let notices: Vec<String> = self
            .registry
            .displaced_defaults()
            .iter()
            .map(|displaced| {
                let keys = displaced.trigger.label(mac);
                let command = self
                    .registry
                    .get(&displaced.action_id)
                    .map(|desc| desc.label.as_ref())
                    .unwrap_or(displaced.action_id.as_str());
                format!(
                    "\"{keys}\" is used by your shortcuts file, so \"{command}\" has no default key."
                )
            })
            .collect();
        for message in notices {
            if self
                .input_gate
                .reported_shortcut_notices
                .insert(message.clone())
            {
                self.feedback
                    .toast(&message, ToastKind::Info, self.frame_state.now);
                self.feedback
                    .note(message, Tone::Info, self.frame_state.now);
            }
        }
        if let Some(menu) = &mut self.modals.context {
            for (item, pick) in menu.items.iter_mut().zip(&menu.picks) {
                if let Some(action) = pick.action() {
                    item.shortcut = menus::shortcut_text(&self.registry, action, mac);
                }
            }
        }
        self.frame_state.touched += 1;
    }

    pub fn device_action(&mut self, action: DeviceAction) {
        let layout = self.frame_state.last.as_ref().map(|frame| frame.layout);
        self.devices_action(action, layout);
    }

    fn launcher_action(&mut self, action: LauncherAction) {
        let grid = launcher::Grid::build(&self.studio);
        self.frame_state.touched += 1;
        match action {
            LauncherAction::Menu { track, scene, at } => {
                self.open_slot_menu(&grid, (track, scene), at);
            }
            other => {
                let applied = launcher::act(&mut self.studio, &grid, other);
                self.after(applied);
            }
        }
    }

    pub(super) fn slot_pick(&mut self, pick: launcher::SlotPick) {
        let start = self.studio.editor().play_start();
        let applied = launcher::pick(&mut self.studio, pick, start);
        self.frame_state.touched += 1;
        self.after(applied);
    }

    fn mixer_action(&mut self, action: MixerAction, width: f64) {
        match action {
            MixerAction::Arm(row) => {
                let Some(track) = mixer::track_at(self.studio.project(), row) else {
                    return;
                };
                let next = (self.studio.armed_midi_track() != Some(track)).then_some(track);
                let applied = self.studio.arm_midi(next);
                self.frame_state.touched += 1;
                self.after(applied);
            }
            MixerAction::Devices(row) => {
                let Some(track) = mixer::track_at(self.studio.project(), row) else {
                    return;
                };
                if self.single_selected_track() != Some(track) {
                    self.detail.note_clips.clear();
                }
                self.select_track(track, width);
                self.nav.tab = Some(Tab::Devices);
                self.nav.page = Page::Arrange;
                self.nav.shell_nav.pages.push(PageCrumb::Arrangement);
                self.sync_dock_from_flags();
                self.frame_state.touched += 1;
            }
            other => {
                if let Some(action) = mixer::arrangement_action(other) {
                    self.arrange(action, width);
                }
            }
        }
    }

    pub(crate) fn action_context(&self) -> ActionContext {
        let project = self.studio.project();
        let selection = self.studio.editor().selection();
        let jobs = self.studio.jobs();
        let recording_active = matches!(
            self.studio.recording_activity(),
            RecordingActivity::Active(_)
        );
        let job_busy = jobs.opening || jobs.saving || jobs.asking;
        let launcher_has_active_clips = project.tracks().iter().any(|track| {
            let state = self.studio.launcher_state(track.id);
            matches!(state.source, LauncherSource::Clip(_)) || state.queued.is_some()
        });
        let enabled_extensions = self
            .preferences()
            .extensions()
            .enabled_ids()
            .map(str::to_owned)
            .collect();
        ActionContext {
            project_open: self.studio.is_open(),
            focused_scope: self.focused_scope(),
            modal_open: self.dialog() != Dialog::None,
            recording_active,
            job_busy,
            export_busy: jobs.export.is_some(),
            editor_busy: self.studio.is_open()
                && !recording_active
                && !job_busy
                && !self.studio.can(AppAction::AddAudioTrack),
            can_undo: self.studio.history().undo_len() > 0,
            can_redo: self.studio.history().redo_len() > 0,
            has_clips: !project.clips().is_empty(),
            has_note_clips: !project.note_clips().is_empty(),
            has_clip_selection: !selection.clips.is_empty(),
            has_track_selection: !selection.tracks.is_empty(),
            has_note_selection: !self.detail.note_clips.is_clear()
                || !self.detail.note_editor.selection.is_empty(),
            can_split: self.studio.can(AppAction::SplitAtPlayStart),
            can_move_track_up: self.studio.can(AppAction::MoveTrackUp),
            can_move_track_down: self.studio.can(AppAction::MoveTrackDown),
            audio_running: self.studio.can(AppAction::PlayStop),
            can_restart_audio: self.studio.can_restart_audio(),
            notes_dock_open: self.dock_is_notes(),
            notes_tools_active: self.nav.focus_dock && self.dock_is_notes(),
            can_page_back: self.nav.shell_nav.pages.can_go_back(),
            can_page_forward: self.nav.shell_nav.pages.can_go_forward(),
            has_peek_target: self.peek_target_from_selection().is_some(),
            launcher_has_active_clips,
            adaptive_grid: self.view.grid.adaptive,
            snap: self.studio.editor().snap.enabled,
            follow: self.nav.follow,
            looping: self.studio.editor().loop_enabled(),
            browser_open: self.browser.open,
            inspector_open: self.nav.inspector_open,
            edit_layout: self.nav.shell_nav.edit_layout,
            peek_open: !self.nav.shell_nav.peeks.is_empty(),
            take_lane_loop_recording: self.studio.take_lane_loop_recording(),
            selected_track_frozen: self
                .current_track()
                .is_some_and(|id| self.studio.is_track_frozen(id)),
            auto_write_mode: self.auto_write_mode,
            active_arrangement_tool: Some(self.nav.arrangement_tool),
            active_notes_tool: Some(self.detail.note_editor.tool),
            enabled_extensions,
        }
    }

    pub(super) fn run_action(&mut self, id: &ActionId, width: f64) -> bool {
        let Some(desc) = self.registry.get(id).cloned() else {
            return false;
        };
        match desc.handler {
            ActionHandlerKind::App(action) => self.run(action, width),
            ActionHandlerKind::Workbench(action) => self.run_workbench_action(action, width),
            ActionHandlerKind::Extension {
                extension_id,
                command,
            } => {
                match self.extension_host.invoke(
                    &mut self.studio,
                    &self.registry,
                    &extension_id,
                    &command,
                ) {
                    Ok(Some(message)) => {
                        self.feedback.note(
                            display_text(&message),
                            Tone::Info,
                            self.frame_state.now,
                        );
                    }
                    Ok(None) => {}
                    Err(error) => {
                        self.feedback.note(
                            display_text(&error),
                            Tone::Warning,
                            self.frame_state.now,
                        );
                    }
                }
                self.frame_state.touched += 1;
            }
        }
        true
    }

    pub fn run_action_id(&mut self, id: &str) -> bool {
        let action_id = ActionId::owned(id);
        let width = self.current_arrangement_width();
        self.run_action(&action_id, width)
    }

    pub fn register_extension_command(
        &mut self,
        ext_id: &str,
        command: &str,
        label: &str,
    ) -> Result<(), String> {
        let descriptor =
            ActionDescriptor::extension(ext_id, command, label, "Extensions", ActionScope::Global);
        self.registry
            .register_extension_action(ext_id, descriptor)
            .map_err(|err| err.to_string())
    }

    pub fn unregister_extension_commands(&mut self, ext_id: &str) -> usize {
        self.registry.unregister_extension_actions(ext_id)
    }

    pub(super) fn run_workbench_action(&mut self, action: WorkbenchAction, width: f64) {
        match action {
            WorkbenchAction::AddProjectMedia => self.begin_project_media(),
            WorkbenchAction::AddNoteClip => {
                let start = self.studio.editor().play_start().0;
                self.add_note_clip(None, start, width);
            }
            WorkbenchAction::Quit => {
                let _ = self.request_close();
            }
            WorkbenchAction::ToggleFollow => {
                self.nav.follow = !self.nav.follow;
                self.frame_state.touched += 1;
            }
            WorkbenchAction::ToggleBrowser => {
                self.browser.open = !self.browser.open;
                self.sync_dock_from_flags();
                self.frame_state.touched += 1;
            }
            WorkbenchAction::ToggleInspector => {
                self.nav.inspector_open = !self.nav.inspector_open;
                self.sync_dock_from_flags();
                self.frame_state.touched += 1;
            }
            WorkbenchAction::RestartAudio => {
                let applied = self.studio.restart_audio();
                self.frame_state.touched += 1;
                self.after(applied);
            }
            WorkbenchAction::Tempo => self.focus_tempo(),
            WorkbenchAction::CustomizeTools => {
                let strip = self
                    .frame_state
                    .last
                    .as_ref()
                    .and_then(|frame| frame.notes.as_ref())
                    .map(|notes| notes.tools_strip)
                    .filter(|strip| strip.width > 0.0 && strip.height > 0.0);
                if let Some(anchor) = strip.filter(|_| self.dock_is_notes()) {
                    self.open_tool_menu(anchor);
                }
            }
            WorkbenchAction::PageBack => {
                let _ = self.page_back();
            }
            WorkbenchAction::PageForward => {
                let _ = self.page_forward();
            }
            WorkbenchAction::TogglePeek => self.toggle_peek(),
            WorkbenchAction::SelectToolPointer => {
                self.set_editor_arrange_tool(ArrangementTool::Pointer);
            }
            WorkbenchAction::SelectToolRange => {
                self.set_editor_arrange_tool(ArrangementTool::Range);
            }
            WorkbenchAction::SelectToolDraw => {
                self.set_editor_arrange_tool(ArrangementTool::Draw);
            }
            WorkbenchAction::SelectToolErase => {
                self.set_editor_arrange_tool(ArrangementTool::Erase);
            }
            WorkbenchAction::SelectToolSlice => {
                self.set_editor_arrange_tool(ArrangementTool::Slice);
            }
            WorkbenchAction::LauncherReturnToArranger => {
                let track_ids: Vec<TrackId> = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .map(|track| track.id)
                    .filter(|&id| {
                        let state = self.studio.launcher_state(id);
                        matches!(state.source, LauncherSource::Clip(_)) || state.queued.is_some()
                    })
                    .collect();
                for track_id in track_ids {
                    let applied = self.studio.return_to_arranger(track_id);
                    self.after(applied);
                }
                self.frame_state.touched += 1;
            }
            WorkbenchAction::ToggleEditLayout => {
                let next = !self.nav.shell_nav.edit_layout;
                self.set_edit_layout(next);
            }
            WorkbenchAction::OpenPreferences => {
                self.open_preferences(PreferencesTab::General);
            }
            WorkbenchAction::OpenThemeSettings => {
                self.open_preferences(PreferencesTab::Theme);
            }
            WorkbenchAction::OpenExtensions => {
                self.open_preferences(PreferencesTab::Extensions);
            }
            WorkbenchAction::ScanClapPlugins => {
                let _ = self.scan_clap_plugins();
            }
            WorkbenchAction::OpenPluginPreferences => {
                self.open_preferences(PreferencesTab::Plugins);
            }
            WorkbenchAction::SaveDevicePreset => {
                if let Some((track, device)) = self.active_track_device() {
                    self.begin_suite(devices::SuiteRequest::SavePreset(track, device));
                } else {
                    self.feedback.note(
                        "Select a track and device before saving a preset.",
                        Tone::Warning,
                        self.frame_state.now,
                    );
                }
            }
            WorkbenchAction::LoadDevicePreset => {
                if let Some((track, device)) = self.active_track_device() {
                    self.begin_suite(devices::SuiteRequest::LoadPreset(track, device));
                } else {
                    self.feedback.note(
                        "Select a track and device before loading a preset.",
                        Tone::Warning,
                        self.frame_state.now,
                    );
                }
            }
            WorkbenchAction::OpenDeviceChooser => {
                if self.current_track().is_some() {
                    self.open_page_arrange();
                    self.open_detail_devices();
                    self.nav.workspace.device_rack.chooser_open = true;
                    self.frame_state.touched += 1;
                } else {
                    self.feedback.note(
                        "Select a track before adding a device.",
                        Tone::Warning,
                        self.frame_state.now,
                    );
                }
            }
            WorkbenchAction::ToggleTakeLaneLoopRecording => {
                let next = !self.studio.take_lane_loop_recording();
                self.studio.set_take_lane_loop_recording(next);
                self.frame_state.touched += 1;
            }
            WorkbenchAction::ToggleAuditionNextTakeLane => {
                if let Some(track) = self.current_track() {
                    let count = self.studio.take_lanes(track).len();
                    if count > 0 {
                        let next = match self.studio.audition_take_lane(track) {
                            None => Some(0),
                            Some(idx) if idx + 1 < count => Some(idx + 1),
                            Some(_) => None,
                        };
                        self.set_audition_take_lane_on(track, next);
                    }
                }
            }
            WorkbenchAction::FlattenCompToClips => {
                if let Some(track) = self.current_track() {
                    self.flatten_comp_on(track);
                }
            }
            WorkbenchAction::ToggleFreezeTrack => {
                if let Some(track) = self.current_track() {
                    self.toggle_freeze_track(track);
                }
            }
            WorkbenchAction::BounceRangeInPlace => {
                let range = self.nav.workspace.range_selection.clone().or_else(|| {
                    self.studio
                        .project()
                        .loop_range()
                        .map(|lr| purloom_ui::views::RangeSelection {
                            start_tick: lr.start.0,
                            end_tick: lr.end.0,
                            tracks: Vec::new(),
                        })
                });
                if let (Some(track), Some(range)) = (self.current_track(), range) {
                    let start = Tick(range.start_tick.clamp(0, MAX_TIME));
                    let end = Tick(range.end_tick.clamp(start.0.saturating_add(1), MAX_TIME));
                    self.bounce_range_in_place_on(track, start, end);
                } else {
                    self.feedback.note(
                        "Select a track and range (or loop range) to bounce in place.",
                        Tone::Warning,
                        self.frame_state.now,
                    );
                }
            }
            WorkbenchAction::MidiQuantize => {
                if let Some(clip) = self.active_note_clip_for_ops() {
                    self.midi_quantize_clip(clip);
                }
            }
            WorkbenchAction::MidiHumanize => {
                if let Some(clip) = self.active_note_clip_for_ops() {
                    self.midi_humanize_clip(clip);
                }
            }
            WorkbenchAction::MidiScaleLockTranspose => {
                if let Some(clip) = self.active_note_clip_for_ops() {
                    self.midi_scale_lock_transpose_clip(clip);
                }
            }
            WorkbenchAction::MidiLegato => {
                if let Some(clip) = self.active_note_clip_for_ops() {
                    self.midi_legato_clip(clip);
                }
            }
            WorkbenchAction::MidiVelocityRamp => {
                if let Some(clip) = self.active_note_clip_for_ops() {
                    self.midi_velocity_ramp_clip(clip);
                }
            }
            WorkbenchAction::MidiArpeggiate => {
                if let Some(clip) = self.active_note_clip_for_ops() {
                    self.midi_arpeggiate_clip(clip);
                }
            }
            WorkbenchAction::SliceTransientsToMidi => {
                if let Some(clip) = self.active_audio_clip_for_ops() {
                    self.slice_transients_for_clip(clip);
                }
            }
            WorkbenchAction::CycleAutoWriteMode => self.cycle_auto_write_mode(),
            WorkbenchAction::SetAutoWriteOff => self.set_auto_write_mode(AutoWriteMode::Off),
            WorkbenchAction::SetAutoWriteRead => self.set_auto_write_mode(AutoWriteMode::Read),
            WorkbenchAction::SetAutoWriteTouch => self.set_auto_write_mode(AutoWriteMode::Touch),
            WorkbenchAction::SetAutoWriteLatch => self.set_auto_write_mode(AutoWriteMode::Latch),
            WorkbenchAction::SetAutoWriteWrite => self.set_auto_write_mode(AutoWriteMode::Write),
        }
    }

    fn active_track_device(&self) -> Option<(TrackId, DeviceId)> {
        let track = self.current_track()?;
        let device = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)
            .or_else(|| {
                self.studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|t| t.id == track)
                    .and_then(|t| t.devices.first().map(|d| d.id))
            })?;
        Some((track, device))
    }

    fn current_arrangement_width(&self) -> f64 {
        self.frame_state
            .last
            .as_ref()
            .and_then(|frame| frame.arrangement.as_ref())
            .map_or(800.0, |found| f64::from(found.layout.rows.width))
    }

    pub fn run_menu_item(&mut self, menu: &str, item: &str) -> bool {
        let width = self.current_arrangement_width();
        let Some(id) = menus::find_action(&self.registry, menu, item) else {
            return false;
        };
        self.run_action(&id, width)
    }

    pub(super) fn unpin_top_bar_action(&mut self, action_id: &str) {
        let existing = self
            .preferences()
            .top_bar_pins()
            .ok()
            .flatten()
            .unwrap_or_default();
        let next: Vec<String> = existing.into_iter().filter(|id| id != action_id).collect();
        self.edit_preferences(|prefs| {
            if next.is_empty() {
                prefs.set_top_bar_pins(None);
            } else {
                prefs.set_top_bar_pins(Some(&next));
            }
            prefs
                .dock
                .pinned_toolbar_actions
                .retain(|id| id != action_id);
        });
        self.frame_state.touched += 1;
    }

    fn settled(&mut self, applied: Applied) -> Applied {
        self.follow();
        self.frame_state.touched += 1;
        applied
    }

    pub fn apply(&mut self, action: ArrangementAction, ctx: ViewContext) -> Applied {
        let mix_capture = match action {
            ArrangementAction::SetGain { track, gain, phase } => self
                .studio
                .project()
                .tracks()
                .get(track)
                .map(|t| (Target::Gain(t.id), phase, gain)),
            ArrangementAction::SetPan { track, pan, phase } => self
                .studio
                .project()
                .tracks()
                .get(track)
                .map(|t| (Target::Pan(t.id), phase, pan)),
            _ => None,
        };
        let notes = &mut self.detail.note_clips.selection;
        let applied = self.studio.apply_with_note_clips(action, ctx, notes);
        let settled = self.settled(applied);
        if let Some((target, phase, norm)) = mix_capture {
            self.record_automation_gesture(target, phase, norm);
        }
        settled
    }

    pub fn perform(&mut self, action: AppAction, ctx: ViewContext) -> Applied {
        if let AppAction::SetNotesTool(tool) = action {
            if self.nav.focus_dock
                && self.dock_is_notes()
                && self.dialog() == Dialog::None
                && self.modals.context.is_none()
                && tool
                    != self
                        .detail
                        .pending_note_tool
                        .unwrap_or(self.detail.note_editor.tool)
            {
                if self.detail.notes_have_capture || self.detail.pending_note_tool.is_some() {
                    self.detail.pending_note_tool = Some(tool);
                } else {
                    self.detail.note_editor.tool = tool;
                }
                self.frame_state.touched += 1;
            }
            return Applied::default();
        }
        if action.view_level() {
            let meter = left_meter(self.studio.project(), self.view.viewport);
            self.view
                .apply_key(action, meter, self.frame_state.content, ctx.width_px);
            self.frame_state.touched += 1;
            return Applied::default();
        }
        let notes = &mut self.detail.note_clips.selection;
        let applied = self.studio.perform_with_note_clips(action, ctx, notes);
        self.settled(applied)
    }

    pub fn commit(&mut self, command: Command) -> Applied {
        let applied = self.studio.commit(command);
        self.settled(applied)
    }

    pub fn commit_rename(&mut self, name: String) -> Applied {
        let applied = self.studio.commit_rename(name);
        self.settled(applied)
    }

    pub fn cancel_rename(&mut self) {
        self.studio.cancel_rename();
    }

    pub fn take_context_menu(&mut self) -> Option<(ContextTarget, Point)> {
        self.studio.take_context_menu()
    }

    pub fn undo(&mut self) -> Applied {
        let applied = self.studio.undo();
        self.settled(applied)
    }

    pub fn redo(&mut self) -> Applied {
        let applied = self.studio.redo();
        self.settled(applied)
    }

    pub fn set_play_start(&mut self, tick: f64) {
        self.studio.set_play_start(tick);
    }

    pub fn recording_input_choices(&mut self) -> RecordingInputChoices {
        self.studio.recording_input_choices()
    }

    pub fn start_recording(
        &mut self,
        generation: Generation,
        track: TrackId,
        route: InputRoute,
    ) -> Result<(), RecordingError> {
        self.frame_state.touched += 1;
        self.studio.start_recording(generation, track, route)
    }

    pub fn stop_recording(&mut self) -> Result<(), RecordingError> {
        self.frame_state.touched += 1;
        self.studio.stop_recording()
    }

    pub fn cancel_recording(&mut self) -> bool {
        self.frame_state.touched += 1;
        self.studio.cancel_recording()
    }

    pub fn request(&mut self, request: Request) -> Applied {
        let lifecycle = matches!(
            request,
            Request::New { .. } | Request::Open { .. } | Request::Close
        );
        if lifecycle && self.recording_blocks(record::Then::Request(request.clone())) {
            return Applied::default();
        }
        let applied = self.studio.request(request);
        self.follow();
        self.frame_state.touched += 1;
        self.pump();
        applied
    }

    pub fn answer(&mut self, choice: Choice) -> Applied {
        let applied = self.studio.answer(choice);
        self.follow();
        self.frame_state.touched += 1;
        self.pump();
        applied
    }

    pub fn take_events(&mut self) -> Vec<StudioEvent> {
        self.pump();
        std::mem::take(&mut self.input_gate.handed)
    }

    pub fn cancel_export(&mut self) {
        self.studio.cancel_export();
        self.frame_state.touched += 1;
    }

    pub fn open_in_background(&mut self, folder: PathBuf) {
        self.frame_state.opening = Some(folder_name(&folder));
        self.remember(&folder);
        self.request(Request::Open { folder });
    }

    pub fn request_close(&mut self) -> bool {
        if self.studio.question().is_some() || self.recording_blocks(record::Then::Close) {
            return false;
        }
        self.modals.overlays.clear();
        self.modals.sample_request = None;
        self.modals.context = None;
        self.request(Request::Close);
        let exit = self.studio.poll(self.frame_state.now).exit;
        self.sync_after_poll();
        if exit {
            self.flush_preferences();
        }
        exit
    }

    pub(super) fn follow(&mut self) {
        let seen = (self.studio.generation(), self.studio.edits());
        if seen == self.frame_state.seen {
            return;
        }
        if seen.0 != self.frame_state.seen.0 {
            self.input_gate.drop_capture = true;
            self.command_bar.invalidate();
            self.input_gate.hovering = 0;
            self.input_gate.lost_file_drop |= crate::shell_events::InputQueue::Backlog
                .retain_after_replacement(&mut self.input_gate.backlog);
            self.view = ViewState::default();
            self.cache.clear();
            self.nav.dock = None;
            self.nav.tab = None;
            self.nav.page = Page::default();
            self.nav.shell_nav.pages = PageStack::default();
            self.nav.shell_nav.peeks = PeekStack::new();
            self.nav.workspace.reset_for_project();
            self.release_automation();
            self.detail.automation.reset();
            self.release_devices();
            self.detail.devices.reset();
            self.nav.last_track = None;
            self.nav.full = false;
            self.modals.context = None;
            self.detail.note_clips = note_clips::NoteClips::default();
            self.detail.note_editor.reset_project();
            self.release_notes_capture();
            self.detail.audio = audio::AudioEditor::new();
            self.workspace_ui.audio = AudioState::default();
            self.feedback.meter.clear();
            self.recording.input.clear();
            self.recording.failure = None;
            self.recording.gate = None;
            self.modals.overlays.retain(|overlay| {
                !matches!(
                    overlay,
                    Overlay::Recording
                        | Overlay::ReplacementReport { .. }
                        | Overlay::ProjectSettings(_)
                )
            });
        }
        self.frame_state.seen = seen;
        self.frame_state.content = content_of(self.studio.project());
    }

    pub(crate) fn discard_shell_input(&mut self, events: &mut Vec<Event>) {
        if crate::shell_events::InputQueue::Shell.retain_after_replacement(events) {
            self.input_gate.lost_file_drop = true;
            self.pump();
        }
    }

    pub(crate) fn discard_frame_input(&mut self, events: &[Event]) -> Vec<Event> {
        let mut kept = events.to_vec();
        if crate::shell_events::InputQueue::Backlog.retain_after_replacement(&mut kept) {
            self.input_gate.lost_file_drop = true;
            self.pump();
        }
        kept
    }

    pub(super) fn pump(&mut self) {
        let events = self.studio.take_events();
        if events.is_empty() && !self.input_gate.lost_file_drop {
            return;
        }
        self.recording_events(&events);
        for event in &events {
            if let StudioEvent::SuiteInsertFinished {
                target: SuiteInsertTarget::Track { .. },
                result: Ok(id),
                ..
            } = event
            {
                self.detail.devices.active = Some(*id);
            }
        }
        self.input_gate.handed.extend(events.iter().cloned());
        let surplus = self.input_gate.handed.len().saturating_sub(EVENT_LIMIT);
        self.input_gate.handed.drain(..surplus);
        for report in self.feedback.absorb(events, self.frame_state.now) {
            self.modals.overlays.push(Overlay::Report(report));
        }
        if std::mem::take(&mut self.input_gate.lost_file_drop) {
            self.feedback.note(
                "The project changed, so the dropped file was not imported. Drop it again.",
                Tone::Warning,
                self.frame_state.now,
            );
        }
    }

    pub(super) fn context(&self, width_px: f64) -> ViewContext {
        ViewContext {
            viewport: self.view.viewport,
            width_px,
            grid: self.view.grid,
            mac: cfg!(target_os = "macos"),
        }
    }

    pub(super) fn remember(&mut self, folder: &Path) {
        if let Some(parent) = folder.parent().filter(|p| p.is_dir()) {
            self.modals.last_dir = Some(parent.to_path_buf());
        }
    }

    pub(super) fn arrange(&mut self, action: ArrangementAction, width: f64) {
        let ctx = self.context(width);
        self.view.apply(action, self.frame_state.content, width);
        if let Some(handled) = self
            .detail
            .note_clips
            .handle(&mut self.studio, action, &ctx)
        {
            self.frame_state.touched += 1;
            if let Some(track) = handled.track {
                self.select_track(track, width);
            }
            if let Some((clip, at)) = handled.menu {
                self.open_context(ContextTarget::Clip(clip.0), at);
            }
            self.after(handled.applied);
            return;
        }
        if replaces_selection(&action, ctx.mac) || self.context_replaces_note_selection(&action) {
            self.detail.note_clips.clear();
        }
        let applied = self.apply(action, ctx);
        if let ArrangementAction::Marquee {
            tick_from,
            tick_to,
            row_from,
            row_to,
            modifiers,
        } = action
        {
            let additive = modifiers.shift || modifiers.primary_for(ctx.mac);
            self.detail.note_clips.marquee(
                &mut self.studio,
                (tick_from, tick_to),
                (row_from, row_to),
                additive,
            );
        }
        self.after(applied);
        if let Some((target, at)) = self.studio.take_context_menu() {
            self.open_context(target, at);
        }
    }

    pub(super) fn after(&mut self, applied: Applied) {
        if let Some(message) = applied.message.as_deref() {
            self.feedback
                .note(display_text(message), Tone::Warning, self.frame_state.now);
        }
        let Some(need) = applied.deferred.and_then(Studio::needs) else {
            return;
        };
        self.begin(need);
    }

    pub(super) fn begin(&mut self, need: Need) {
        if matches!(need, Need::Folder(_)) && self.recording_blocks(record::Then::Need(need)) {
            return;
        }
        let folder = self.studio.folder().map(Path::to_path_buf);
        let start = |last: &Option<PathBuf>, fallback: Option<&Path>| {
            start_directory(last.as_deref().or(fallback))
        };
        match need {
            Need::Folder(FolderUse::New) => {
                let dir = start(&self.modals.last_dir, None);
                self.push_chooser(Purpose::NewProject, &dir, "");
            }
            Need::Folder(FolderUse::Open) => {
                let dir = start(&self.modals.last_dir, None);
                self.push_chooser(Purpose::OpenProject, &dir, "");
            }
            Need::AudioFiles => {
                let dir = start(&self.modals.last_dir, folder.as_deref());
                self.push_chooser(Purpose::ImportAudio, &dir, "");
            }
            Need::ExportTarget => self.begin_export(),
        }
    }

    pub(super) fn run(&mut self, action: AppAction, width: f64) {
        match action {
            AppAction::OpenCommandBar => {
                self.open_command_bar();
                return;
            }
            AppAction::ProjectSettings => {
                self.begin_project_settings();
                return;
            }
            AppAction::KeyboardShortcuts => {
                let message = crate::editor::shortcut_path().map_or_else(
                    || "The shortcuts.json configuration path is unavailable.".to_owned(),
                    |path| {
                        format!(
                            "Keyboard shortcuts: {}",
                            display_text(&path.to_string_lossy())
                        )
                    },
                );
                self.feedback
                    .note(message, Tone::Info, self.frame_state.now);
                self.open_preferences(PreferencesTab::Shortcuts);
                return;
            }
            AppAction::Escape => {
                if self.frame_state.drag_cancelled_on_escape {
                    return;
                }
                if let Some(applied) = self
                    .audio_keys(action)
                    .or_else(|| self.note_keys(action, width))
                {
                    self.frame_state.touched += 1;
                    self.after(applied);
                    return;
                }
                if self.nav.shell_nav.peeks.close_top_unpinned().is_some() {
                    self.frame_state.touched += 1;
                    return;
                }
                let had_selection = !self.studio.editor().selection().clips.is_empty()
                    || !self.studio.editor().selection().tracks.is_empty()
                    || !self.detail.note_clips.is_clear();
                let ctx = self.context(width);
                let applied = self.perform(action, ctx);
                self.after(applied);
                if !had_selection && !self.nav.shell_nav.pages.current().is_root() {
                    let _ = self.page_pop();
                }
                return;
            }
            _ => {}
        }
        if let Some(applied) = self
            .audio_keys(action)
            .or_else(|| self.note_keys(action, width))
        {
            self.frame_state.touched += 1;
            self.after(applied);
            return;
        }
        let ctx = self.context(width);
        let applied = self.perform(action, ctx);
        self.after(applied);
    }

    pub(super) fn add_note_clip(&mut self, track: Option<TrackId>, start: i64, width: f64) {
        let project = self.studio.project();
        let instrument = project
            .tracks()
            .iter()
            .find(|candidate| notes::has_instrument(project, candidate.id))
            .map(|found| found.id);
        let first = project.tracks().first().map(|found| found.id);
        let chosen = track
            .or_else(|| self.current_track())
            .or(instrument)
            .or(first);
        let Some(track) = chosen else {
            self.feedback.note(
                "Add a track before adding a note clip.",
                Tone::Warning,
                self.frame_state.now,
            );
            return;
        };
        let env = self.note_env();
        let at = Tick(start.clamp(0, MAX_TIME));
        let meter = project.meter_map().meter_at(at);
        let step = env
            .grid
            .effective(meter.beat().0, meter.bar().0, self.view.viewport.scale);
        let begin = purloom_ui::timeline::snap(at.0, step, &[], env.snap, false).clamp(0, MAX_TIME);
        let length = Tick(meter.bar().0.max(1).min(MAX_TIME - begin).max(1));
        let applied = self.studio.commit(Command::AddNoteClip {
            track,
            start: Tick(begin),
            length,
        });
        self.frame_state.touched += 1;
        let created = applied
            .changes
            .created
            .first()
            .copied()
            .filter(|_| applied.changed);
        self.after(applied);
        let Some(id) = created.map(ClipId) else {
            return;
        };
        self.select_track(track, width);
        self.detail.note_clips.selection = BTreeSet::from([id]);
        self.studio.anchor_on(id);
        self.nav.dock = Some(id);
        self.nav.tab = Some(Tab::Clip);
        self.open_subject();
    }

    pub(super) fn devices_action(&mut self, action: DeviceAction, layout: Option<ShellLayout>) {
        if let DeviceAction::ChipMenu { rack, device, at } = action {
            if let Some(layout) = layout {
                self.open_replacement_menu(rack, DeviceId(device), at, layout);
            }
            return;
        }
        let track = self.current_track();
        let auto_capture = match (track, action) {
            (
                Some(track_id),
                DeviceAction::Param {
                    control,
                    phase,
                    value,
                },
            ) => self
                .detail
                .devices
                .resolved_param_target(&self.studio, track_id, control, phase)
                .map(|target| (target, phase, value)),
            (
                Some(_),
                DeviceAction::Graph(DeviceGraphAction::Param {
                    control,
                    phase,
                    value,
                }),
            ) => self
                .detail
                .devices
                .resolved_graph_param_target(&self.studio, control, phase)
                .map(|target| (target, phase, value)),
            _ => None,
        };
        if matches!(action, DeviceAction::Select(_) | DeviceAction::Mode(_)) {
            self.release_devices();
        }
        let applied = self.detail.devices.act(&mut self.studio, track, action);
        let flushed = self.detail.devices.flush(&mut self.studio);
        if let Some((target, phase, value)) = auto_capture {
            self.record_automation_gesture(target, phase, value);
        }
        self.frame_state.touched += 1;
        if let Some(request) = self.detail.devices.take_request() {
            self.begin_suite(request);
        }
        if let Some(target) = self.detail.devices.take_sample() {
            self.begin_sample(target);
        }
        self.after(applied);
        self.after(flushed);
    }

    pub(super) fn import_sample(&mut self, token: DeviceAssetImport, files: Vec<PathBuf>) {
        let Some(file) = files.into_iter().next() else {
            return;
        };
        let applied = self.studio.import_device_asset(token, file);
        self.after(applied);
    }

    fn use_sample(&mut self) {
        self.frame_state.touched += 1;
        let Some(asset) = self.browser.chosen_asset() else {
            self.feedback.note(
                "Pick a project audio file first.",
                Tone::Warning,
                self.frame_state.now,
            );
            return;
        };
        let Some((id, slot)) = self.detail.devices.sample_target() else {
            self.feedback.note(
                "Select a sampler module in the graph first.",
                Tone::Warning,
                self.frame_state.now,
            );
            return;
        };
        let applied = self.studio.commit(Command::SetDeviceAsset {
            id,
            slot,
            asset: Some(asset),
        });
        self.after(applied);
    }

    fn begin_sample(&mut self, target: (DeviceId, purloom_core::ParamKey)) {
        let (device, slot) = target;
        let generation = self.studio.generation();
        let token = match self
            .studio
            .begin_device_asset_import(generation, device, slot)
        {
            Ok(token) => token,
            Err(text) => {
                self.feedback
                    .note(display_text(&text), Tone::Warning, self.frame_state.now);
                return;
            }
        };
        let folder = self.studio.folder().map(Path::to_path_buf);
        let dir = start_directory(self.modals.last_dir.as_deref().or(folder.as_deref()));
        self.modals.sample_request = Some(token);
        self.push_chooser(Purpose::ImportAudio, &dir, "");
    }

    pub(super) fn begin_suite(&mut self, request: devices::SuiteRequest) {
        let folder = self.studio.folder().map(Path::to_path_buf);
        let dir = start_directory(self.modals.last_dir.as_deref().or(folder.as_deref()));
        let (purpose, name) = match request {
            devices::SuiteRequest::Save(id) => {
                let device = self.studio.project().device(id);
                let title = device.map(devices::device_name).unwrap_or_default();
                let slug: String = title
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '-' })
                    .collect();
                (
                    Purpose::SaveSuite,
                    format!("{slug}.{}", chooser::SUITE_EXTENSION),
                )
            }
            devices::SuiteRequest::SavePreset(_, id) => {
                let device = self.studio.project().device(id);
                let title = device.map(devices::device_name).unwrap_or_default();
                let slug: String = title
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '-' })
                    .collect();
                (Purpose::SavePreset, format!("{slug}.{PRESET_EXTENSION}"))
            }
            devices::SuiteRequest::LoadPreset(_, _) => (Purpose::LoadPreset, String::new()),
            _ => (Purpose::OpenSuite, String::new()),
        };
        self.modals.suite_request = Some(request);
        self.push_chooser(purpose, &dir, &name);
    }

    fn note_keys(&mut self, action: AppAction, width: f64) -> Option<Applied> {
        if action == AppAction::Escape {
            let dragging =
                self.detail.automation.holding() || self.workspace_ui.automation.holding();
            self.release_devices();
            if dragging {
                self.release_automation();
                return Some(Applied::default());
            }
        }
        if self.nav.focus_dock
            && self.nav.tab == Some(Tab::Automation)
            && action == AppAction::DeleteSelection
        {
            let track = self.current_track();
            if let Some(applied) = self.detail.automation.key_delete(&mut self.studio, track) {
                return Some(applied);
            }
        }
        if self.nav.focus_dock && self.dock_is_notes() {
            let env = self.note_env();
            if let Some(applied) = self.detail.note_editor.key(&mut self.studio, action, &env) {
                return Some(applied);
            }
        }
        if action == AppAction::DeleteSelection && self.nav.focus_dock && self.nav.tab.is_some() {
            return Some(Applied::default());
        }
        let ctx = self.context(width);
        self.detail
            .note_clips
            .perform(&mut self.studio, action, &ctx)
    }

    pub(super) fn notes_action(&mut self, action: NoteAction) {
        if let NoteAction::CustomizeTools { anchor } = action {
            self.open_tool_menu(anchor);
            return;
        }
        if matches!(
            action,
            NoteAction::Erase {
                phase: ControlPhase::Instant,
                ..
            }
        ) {
            self.nav.focus_dock = true;
        }
        match action {
            NoteAction::Draw { phase, .. } | NoteAction::Erase { phase, .. }
                if !self.nav.focus_dock && phase != ControlPhase::Cancel =>
            {
                return;
            }
            NoteAction::DrawMarquee { .. } if !self.nav.focus_dock => return,
            _ => {}
        }
        let env = self.note_env();
        let applied = self.detail.note_editor.act(&mut self.studio, action, &env);
        self.frame_state.touched += 1;
        self.after(applied);
    }

    fn transport(&mut self, action: TransportAction, width: f64) {
        match action {
            TransportAction::Undo => self.run(AppAction::Undo, width),
            TransportAction::Redo => self.run(AppAction::Redo, width),
            TransportAction::PlayStop => self.run(AppAction::PlayStop, width),
            TransportAction::Stop => self.run(AppAction::StopOrHome, width),
            TransportAction::Record => self.toggle_recording(),
            TransportAction::DiscardRecording => self.discard_recording(),
            TransportAction::ToggleLoop => self.run(AppAction::ToggleLoop, width),
            TransportAction::ToggleFollow => {
                self.run_workbench_action(WorkbenchAction::ToggleFollow, width);
            }
            TransportAction::ToggleSnap => self.run(AppAction::ToggleSnap, width),
            TransportAction::GridFiner => self.run(AppAction::GridFiner, width),
            TransportAction::GridCoarser => self.run(AppAction::GridCoarser, width),
            TransportAction::ToggleAdaptiveGrid => {
                self.run(AppAction::ToggleAdaptiveGrid, width);
            }
            TransportAction::CycleAutoWriteMode => {
                self.cycle_auto_write_mode();
            }
            TransportAction::ToggleTakeLaneLoopRecording => {
                let next = !self.studio.take_lane_loop_recording();
                self.studio.set_take_lane_loop_recording(next);
                self.frame_state.touched += 1;
            }
            TransportAction::SetTempo {
                text,
                project_generation,
            } => self.set_tempo(&text, Generation(project_generation)),
            TransportAction::SetSignature {
                text,
                project_generation,
            } => self.set_signature(&text, Generation(project_generation)),
        }
    }

    pub fn set_tempo(&mut self, text: &str, generation: Generation) {
        const BAD: &str = "Tempo must be a number from 10 to 999.";
        const STALE: &str = "The project changed, so the tempo was not applied.";
        if !self.studio.is_open() || generation != self.studio.generation() {
            self.feedback
                .note(STALE, Tone::Warning, self.frame_state.now);
            return;
        }
        let parsed = text.trim().replace(',', ".").parse::<f64>().ok();
        let milli = parsed
            .filter(|bpm| bpm.is_finite())
            .map(|bpm| (bpm * 1_000.0).round());
        let Some(tempo) = milli
            .filter(|milli| (10_000.0..=999_000.0).contains(milli))
            .and_then(|milli| Tempo::from_milli_bpm(milli as u32).ok())
        else {
            self.feedback.note(BAD, Tone::Warning, self.frame_state.now);
            return;
        };
        let current = self.studio.project().tempo_map();
        if current.tempo_at(Tick(0)) == tempo {
            return;
        }
        let later: Vec<(Tick, Tempo)> = current.changes().skip(1).collect();
        let Ok(tempo_map) = TempoMap::new(tempo, &later) else {
            self.feedback.note(BAD, Tone::Warning, self.frame_state.now);
            return;
        };
        let applied = self.commit(Command::SetTempoMap { tempo_map });
        self.after(applied);
    }

    pub fn set_signature(&mut self, text: &str, generation: Generation) {
        const BAD: &str =
            "Time signature needs 1 to 255 beats over 1, 2, 4, 8, 16 or 32, like 3/4.";
        const STALE: &str = "The project changed, so the time signature was not applied.";
        const SEVERAL: &str =
            "This project has several time signatures and keeps them as they are.";
        if !self.studio.is_open() || generation != self.studio.generation() {
            self.feedback
                .note(STALE, Tone::Warning, self.frame_state.now);
            return;
        }
        let Some(current) = single_meter(self.studio.project().meter_map()) else {
            self.feedback
                .note(SEVERAL, Tone::Warning, self.frame_state.now);
            return;
        };
        let Some(wanted) = parse_signature(text) else {
            self.feedback.note(BAD, Tone::Warning, self.frame_state.now);
            return;
        };
        if wanted == current {
            return;
        }
        let Ok(meter_map) = MeterMap::new(&[(Tick::ZERO, wanted)]) else {
            self.feedback.note(BAD, Tone::Warning, self.frame_state.now);
            return;
        };
        let applied = self.commit(Command::SetMeterMap { meter_map });
        if applied.changed {
            let done = format!(
                "Time signature set to {}/{}.",
                wanted.numerator(),
                wanted.denominator()
            );
            self.feedback.note(done, Tone::Info, self.frame_state.now);
        }
        self.after(applied);
    }

    pub(super) fn shell_action(&mut self, action: ShellAction, width: f64, layout: ShellLayout) {
        match action {
            ShellAction::Menu { menu, item } => {
                let ctx = self.action_context();
                if let Some(id) = menus::action_at(&self.registry, &ctx, menu, item) {
                    self.run_action(&id, width);
                }
            }
            ShellAction::Transport(action) => self.transport(action, width),
            ShellAction::Arrangement(action) => self.arrange(action, width),
            ShellAction::OpenClip(clip) => {
                let id = ClipId(clip);
                let project = self.studio.project();
                if project.clips().contains_key(&id) || project.note_clip(id).is_some() {
                    self.nav.dock = Some(id);
                    self.nav.tab = Some(Tab::Clip);
                    self.open_subject();
                    self.frame_state.touched += 1;
                }
            }
            ShellAction::Start(StartAction::New) => self.run(AppAction::NewProject, width),
            ShellAction::Start(StartAction::Open) => self.run(AppAction::OpenProject, width),
            ShellAction::Pages(action) => self.pages(action),
            ShellAction::Inspector(action) => self.inspector_action(action),
            ShellAction::Browser(action) => self.browse(action, width),
            ShellAction::Dock(DockAction::Close) => {
                self.nav.dock = None;
                self.nav.tab = None;
                self.nav.full = false;
                self.detail.note_editor.close();
                self.sync_dock_from_flags();
                self.frame_state.touched += 1;
            }
            ShellAction::Mixer(action) => self.mixer_action(action, width),
            ShellAction::Launcher(action) => self.launcher_action(action),
            ShellAction::Dock(DockAction::Audio(action)) => self.audio_action(action),
            ShellAction::Dock(DockAction::Notes(action)) => self.notes_action(action),
            ShellAction::Dock(DockAction::Automation(action)) => self.automation_action(action),
            ShellAction::Dock(DockAction::Devices(action)) => {
                self.devices_action(action, Some(layout));
            }
            ShellAction::Dock(DockAction::Expand) => {
                self.nav.full = !self.nav.full;
                if self.nav.full {
                    match self.nav.tab {
                        Some(Tab::Clip) => {
                            if let Some(clip) = self.nav.dock {
                                self.nav.shell_nav.pages.push(PageCrumb::ClipDetail(clip.0));
                            }
                        }
                        Some(Tab::Devices) => {
                            if let Some(device) = self.detail.devices.active {
                                self.nav.shell_nav.pages.push(PageCrumb::DeviceGraph {
                                    device: device.0,
                                    suite_path: Vec::new(),
                                });
                            }
                        }
                        _ => {}
                    }
                } else if !self.nav.shell_nav.pages.current().is_root() {
                    let _ = self.nav.shell_nav.pages.pop();
                }
                self.frame_state.touched += 1;
            }
            ShellAction::Status(StatusAction::CancelJob) => self.cancel_export(),
            ShellAction::Pin(pin_action) => match pin_action {
                PinAction::Run(index) | PinAction::Overflow(index) => {
                    if let Some(id) = self.frame_state.shown_pins.get(index).cloned() {
                        self.run_action(&id, width);
                    }
                }
                PinAction::Menu { index, anchor } => {
                    if let Some(id) = self.frame_state.shown_pins.get(index) {
                        self.open_pin_menu(id.as_str().to_owned(), anchor);
                    }
                }
            },
        }
    }

    fn pages(&mut self, action: PagesAction) {
        match action {
            PagesAction::Page(index) => {
                let (page, crumb) = match index {
                    1 => (Page::Mixer, PageCrumb::Mixer),
                    2 => (Page::Launcher, PageCrumb::LauncherFull),
                    _ => (Page::Arrange, PageCrumb::Arrangement),
                };
                self.nav.page = page;
                self.nav.full = false;
                self.nav.shell_nav.pages.push(crumb);
                self.frame_state.touched += 1;
            }
            PagesAction::Detail(index) => {
                let wanted = match index {
                    0 => Tab::Clip,
                    1 => Tab::Devices,
                    _ => Tab::Automation,
                };
                if self.nav.tab == Some(wanted) {
                    self.nav.tab = None;
                    self.nav.full = false;
                    if wanted == Tab::Clip {
                        self.nav.dock = None;
                        self.detail.note_editor.close();
                    }
                } else if wanted == Tab::Clip {
                    let clip = self.nav.dock.or_else(|| self.single_selected_clip());
                    if clip.is_some() {
                        self.nav.dock = clip;
                        self.nav.tab = Some(Tab::Clip);
                        self.set_default_detail_height(300.0);
                        self.open_subject();
                    }
                } else if self.current_track().is_some() {
                    self.nav.tab = Some(wanted);
                    let height = match wanted {
                        Tab::Devices => 224.0,
                        Tab::Clip | Tab::Automation => 300.0,
                    };
                    self.set_default_detail_height(height);
                }
                self.sync_dock_from_flags();
                self.frame_state.touched += 1;
            }
            PagesAction::Browser => {
                self.browser.open = !self.browser.open;
                self.sync_dock_from_flags();
                self.frame_state.touched += 1;
            }
        }
    }

    fn browse(&mut self, action: purloom_ui::views::BrowserAction, width: f64) {
        if let purloom_ui::views::BrowserAction::Ask {
            query,
            previous_focus,
        } = action
        {
            if self.studio.is_open() && !query.is_empty() {
                self.open_ask(ask::Ask::BrowserSearch { question: query }, previous_focus);
            }
            return;
        }
        if action == purloom_ui::views::BrowserAction::SuiteFile {
            self.frame_state.touched += 1;
            match self.single_selected_track() {
                Some(track) => {
                    let count = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|candidate| candidate.id == track)
                        .map_or(0, |found| found.devices.len());
                    self.begin_suite(devices::SuiteRequest::Insert(track, count));
                }
                None => {
                    let text = "Select a track to put the suite on.";
                    self.feedback
                        .note(text, Tone::Warning, self.frame_state.now);
                }
            }
            return;
        }
        if action == BrowserAction::ScanClapPlugins {
            let _ = self.scan_clap_plugins();
            return;
        }
        if action == BrowserAction::SaveSelectedDevicePreset {
            self.run_workbench_action(WorkbenchAction::SaveDevicePreset, width);
            return;
        }
        if let BrowserAction::UseSample(index) = action {
            self.browser
                .act(BrowserAction::UseSample(index), &mut self.studio);
            self.use_sample();
            return;
        }
        if let BrowserAction::Preview(index) = action {
            self.frame_state.touched += 1;
            let source = self
                .browser
                .item_at(index)
                .map(|entry| entry.source.clone());
            let applied = match source {
                Some(ItemSource::Asset(asset)) => self.studio.preview_asset(asset),
                Some(ItemSource::LocalSample(path)) => self.studio.preview_file(&path),
                _ => Applied {
                    message: Some("The browser entry no longer exists.".to_owned()),
                    ..Applied::default()
                },
            };
            self.after(applied);
            return;
        }
        if action == BrowserAction::StopPreview {
            self.frame_state.touched += 1;
            self.studio.stop_preview();
            return;
        }
        let Some(index) = self.browser.act(action, &mut self.studio) else {
            self.frame_state.touched += 1;
            return;
        };
        let track = self.single_selected_track();
        let active_device = track.and_then(|t| {
            self.detail
                .devices
                .active_device_id(self.studio.project(), t)
        });
        let start = self.studio.editor().play_start();
        let inserted = self
            .browser
            .insert(&mut self.studio, index, track, active_device, start);
        self.frame_state.touched += 1;
        if let Some(created) = inserted.track {
            self.detail.note_clips.clear();
            self.select_track(created, width);
        }
        self.after(inserted.applied);
    }

    pub(super) fn single_selected_track(&self) -> Option<TrackId> {
        let tracks = &self.studio.editor().selection().tracks;
        if tracks.len() == 1 {
            tracks.iter().next().copied()
        } else {
            None
        }
    }

    pub(super) fn single_selected_clip(&self) -> Option<ClipId> {
        let project = self.studio.project();
        let audio = self
            .studio
            .editor()
            .selection()
            .clips
            .iter()
            .copied()
            .filter(|id| project.clips().contains_key(id));
        let notes = self
            .detail
            .note_clips
            .selection
            .iter()
            .copied()
            .filter(|id| project.note_clip(*id).is_some());
        let mut chosen = audio.chain(notes);
        let only = chosen.next()?;
        chosen.next().is_none().then_some(only)
    }

    pub(super) fn select_track(&mut self, track: TrackId, width: f64) {
        let row = self
            .studio
            .project()
            .tracks()
            .iter()
            .position(|candidate| candidate.id == track);
        if let Some(track) = row {
            let ctx = self.context(width);
            let click = ArrangementAction::ClickTrack {
                track,
                modifiers: purloom_ui::Modifiers::default(),
            };
            self.apply(click, ctx);
        }
    }

    pub(super) fn automation_action(&mut self, action: AutomationAction) {
        if matches!(action, AutomationAction::Target(_)) {
            self.release_automation();
        }
        let env = self.automation_env();
        let track = self.current_track();
        let applied = self
            .detail
            .automation
            .act(&mut self.studio, track, action, &env);
        self.frame_state.touched += 1;
        self.after(applied);
    }

    pub fn automation_pick(&mut self, index: usize) {
        self.automation_action(AutomationAction::Target(index));
    }
}
