//! Live winit + wgpu `GpuRenderer` window host AND shared `V2Controller` / `V2HeadlessApp`
//! core for Purloom Studio v2 (`V2Workbench` + `Studio`).

use std::collections::HashSet;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{
    Addr, ClipId, Command as CoreCommand, DeviceId, LoopRange, NewNote, Note, NoteId, ParamKey,
    Tempo, TempoMap, Tick, TrackId, TrackKind,
};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::{
    ControlPhase, StudioViewModel, TrackKindVm, V2Action, V2FrameOutput, V2Workbench,
};
use purloom_gfx::{
    rasterize, GpuContext, GpuFrameTimings, GpuRenderer, GpuSurface, Point, WgpuPowerPreference,
    WgpuPresentMode,
};
use purloom_interchange::{SmfExportOptions, SmfImportOptions};
use purloom_ui::views::{ArrangementAction, ControlPhase as UiControlPhase};
use purloom_ui_core::{
    BottomTab, CursorIcon, InputEvent, Key, Modifiers, PeekState, PeekTarget, PointerButton,
    WorkspaceMsg, PPQ,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::window::{CursorIcon as WinitCursor, Window, WindowId};

use crate::export_job::ExportRequest;
use crate::lifecycle::{Choice, NativeV2Dialogs, QueuedV2Dialogs, V2FileDialogs};
use crate::shell_events::{blit_image_full, xrgb};
use crate::studio::{
    BounceTarget, FreezeOptions, InputChannels, InputRoute, Polled, RecordingActivity,
    RecordingInputChoices, Request, Services, Studio, StudioEvent,
};
use crate::v2_sync::{self, V2SyncState};
use crate::window::WindowArgs;
use crate::{AppAction, ViewContext};

const WINDOW_WIDTH: u32 = 1_440;
const WINDOW_HEIGHT: u32 = 900;
const MIN_WIDTH: u32 = 960;
const MIN_HEIGHT: u32 = 600;

static STARTER_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug)]
enum V2UserEvent {
    Wake,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ActiveGesture {
    TrackGain(u64),
    TrackPan(u64),
    DeviceParam { device: DeviceId, key: ParamKey },
    Bpm,
    SendGain { track_id: u64, send_idx: usize },
    MoveClip(u64),
    EditNote { clip_id: u64, note_id: u64 },
    NoteVelocity { clip_id: u64, note_id: u64 },
}

pub struct V2FrameStep {
    pub frame: V2FrameOutput,
    pub polled: Polled,
    pub minimize_requested: bool,
    pub maximize_toggled: Option<bool>,
    pub close_requested: bool,
}

pub struct V2Controller {
    // Declare `studio` before `owned_starter_dir` and clear it explicitly in `Drop` so worker
    // threads release any file handles inside `owned_starter_dir` before cleanup.
    studio: Studio,
    workbench: V2Workbench,
    sync: V2SyncState,
    dialogs: Box<dyn V2FileDialogs>,
    owned_starter_dir: Option<PathBuf>,
    active_gesture: Option<ActiveGesture>,
    history_group_open: bool,
    minimized: bool,
    maximized: bool,
    should_close: bool,
    minimize_requested: bool,
    maximize_toggled: Option<bool>,
    last_error: Option<String>,
    notices: Vec<String>,
    unsaved_choice: Choice,
}

impl Drop for V2Controller {
    fn drop(&mut self) {
        self.finish_active_gesture();
        self.studio = Studio::empty(Services::headless());
        if let Some(dir) = self.owned_starter_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl V2Controller {
    pub fn new(
        mut studio: Studio,
        owned_starter_dir: Option<PathBuf>,
        bundled_text: bool,
        dialogs: Box<dyn V2FileDialogs>,
    ) -> Self {
        studio.start_waveforms();
        let mut sync = V2SyncState::default();
        let mut vm = StudioViewModel::empty(None);
        v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
        let workbench = if bundled_text {
            V2Workbench::bundled_for_tests(vm)
        } else {
            V2Workbench::new(vm)
        };
        Self {
            studio,
            workbench,
            sync,
            dialogs,
            owned_starter_dir,
            active_gesture: None,
            history_group_open: false,
            minimized: false,
            maximized: false,
            should_close: false,
            minimize_requested: false,
            maximize_toggled: None,
            last_error: None,
            notices: Vec::new(),
            unsaved_choice: Choice::Discard,
        }
    }

    pub fn with_dialogs(mut self, dialogs: Box<dyn V2FileDialogs>) -> Self {
        self.dialogs = dialogs;
        self
    }

    pub fn set_unsaved_choice(&mut self, choice: Choice) {
        self.unsaved_choice = choice;
    }

    pub fn dialogs_mut(&mut self) -> &mut dyn V2FileDialogs {
        self.dialogs.as_mut()
    }

    pub fn studio(&self) -> &Studio {
        &self.studio
    }

    pub fn studio_mut(&mut self) -> &mut Studio {
        &mut self.studio
    }

    pub fn vm(&self) -> &StudioViewModel {
        &self.workbench.vm
    }

    pub fn vm_mut(&mut self) -> &mut StudioViewModel {
        &mut self.workbench.vm
    }

    pub fn workbench(&self) -> &V2Workbench {
        &self.workbench
    }

    pub fn workbench_mut(&mut self) -> &mut V2Workbench {
        &mut self.workbench
    }

    pub fn sync_state(&self) -> &V2SyncState {
        &self.sync
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    pub fn minimized(&self) -> bool {
        self.minimized
    }

    pub fn maximized(&self) -> bool {
        self.maximized
    }

    pub fn should_close(&self) -> bool {
        self.should_close
    }

    pub fn poll_and_sync(&mut self, now_s: f64) -> Polled {
        let polled = self.studio.poll(now_s);
        self.drain_studio_events();
        v2_sync::sync_from_studio(
            &mut self.studio,
            &mut self.workbench.vm,
            &mut self.sync,
            now_s,
        );
        if polled.exit {
            self.should_close = true;
        }
        polled
    }

    pub fn step(
        &mut self,
        phys_w: u32,
        phys_h: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
        now_s: f64,
    ) -> V2FrameStep {
        let mut polled = self.poll_and_sync(now_s);
        let out = self
            .workbench
            .frame_physical(phys_w, phys_h, scale, dt, events);
        if !out.actions.is_empty() {
            self.dispatch_actions(&out.actions);
            polled = self.poll_and_sync(now_s);
        }
        V2FrameStep {
            frame: out,
            polled,
            minimize_requested: std::mem::take(&mut self.minimize_requested),
            maximize_toggled: self.maximize_toggled.take(),
            close_requested: self.should_close,
        }
    }

    pub fn step_logical(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
        now_s: f64,
    ) -> V2FrameStep {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let phys_w = (width.max(1) as f32 * s).round().max(1.0) as u32;
        let phys_h = (height.max(1) as f32 * s).round().max(1.0) as u32;
        self.step(phys_w, phys_h, s, dt, events, now_s)
    }

    pub fn dispatch_actions(&mut self, actions: &[V2Action]) {
        for action in actions {
            self.apply_action(action);
        }
        self.drain_studio_events();
    }

    fn drain_studio_events(&mut self) {
        for ev in self.studio.take_events() {
            match ev {
                StudioEvent::Notice { kind, text } => {
                    if matches!(kind, crate::studio::NoticeKind::Error) {
                        self.last_error = Some(text.clone());
                    }
                    self.notices.push(text);
                }
                StudioEvent::Opened { .. } => {
                    self.studio.start_waveforms();
                }
                StudioEvent::Saved => {
                    self.notices.push("Saved".to_owned());
                }
                StudioEvent::ImportFinished { added, skipped } => {
                    self.notices
                        .push(format!("Imported {added} file(s), skipped {skipped}"));
                }
                StudioEvent::ExportFinished(summary) => {
                    self.notices.push(format!(
                        "Exported {} ({} frames)",
                        summary.path.display(),
                        summary.frames
                    ));
                }
                StudioEvent::ExportFailed(lines) => {
                    let msg = lines.join("; ");
                    self.last_error = Some(msg.clone());
                    self.notices.push(msg);
                }
                StudioEvent::ExportCancelled => {
                    self.notices.push("Export cancelled".to_owned());
                }
                StudioEvent::RecordingFinished {
                    result: Err(err), ..
                } => {
                    let msg = format!("Recording error: {err:?}");
                    self.last_error = Some(msg.clone());
                    self.notices.push(msg);
                }
                _ => {}
            }
        }
    }

    fn record_error(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        self.last_error = Some(s.clone());
        self.notices.push(s);
    }

    fn record_applied_message(&mut self, msg: Option<String>) {
        if let Some(m) = msg {
            self.last_error = Some(m.clone());
            self.notices.push(m);
        }
    }

    fn finish_active_gesture(&mut self) {
        self.active_gesture = None;
        let _ = self.studio.finish_held_control();
        if self.history_group_open {
            self.history_group_open = false;
            let _ = self.studio.end_edit_group();
        }
    }

    fn finish_if_different_gesture(&mut self, tag: &ActiveGesture) {
        if self.active_gesture.as_ref() != Some(tag) {
            self.finish_active_gesture();
        }
    }

    fn commit_grouped_gesture(
        &mut self,
        tag: ActiveGesture,
        phase: ControlPhase,
        command: CoreCommand,
    ) {
        match phase {
            ControlPhase::Begin => {
                self.finish_if_different_gesture(&tag);
                if !self.history_group_open {
                    if self.studio.begin_edit_group().is_ok() {
                        self.history_group_open = true;
                        self.active_gesture = Some(tag);
                    }
                } else {
                    self.active_gesture = Some(tag);
                }
                let applied = self.studio.commit(command);
                self.record_applied_message(applied.message);
            }
            ControlPhase::Update => {
                if self.active_gesture.as_ref() == Some(&tag) && self.history_group_open {
                    let applied = self.studio.commit(command);
                    self.record_applied_message(applied.message);
                } else {
                    self.finish_active_gesture();
                    let applied = self.studio.commit(command);
                    self.record_applied_message(applied.message);
                }
            }
            ControlPhase::End => {
                if self.active_gesture.as_ref() == Some(&tag) && self.history_group_open {
                    let applied = self.studio.commit(command);
                    self.record_applied_message(applied.message);
                    self.finish_active_gesture();
                } else {
                    self.finish_active_gesture();
                    let applied = self.studio.commit(command);
                    self.record_applied_message(applied.message);
                }
            }
        }
    }

    fn replace_owned_dir(&mut self, next: Option<PathBuf>) {
        if let Some(old) = self.owned_starter_dir.take() {
            if next.as_ref() != Some(&old) {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        self.owned_starter_dir = next;
    }

    fn apply_action(&mut self, action: &V2Action) {
        match action {
            // A. Project Lifecycle & Interchange (11 variants)
            V2Action::NewProject { folder } => {
                self.finish_active_gesture();
                let resolved = folder
                    .clone()
                    .or_else(|| self.dialogs.pick_new_project_folder());
                let Some(dir) = resolved else {
                    return;
                };
                let prev_gen = self.studio.generation();
                let applied = self.studio.request(Request::New {
                    folder: dir.clone(),
                });
                if self.studio.question().is_some() {
                    let ans = self.studio.answer(self.unsaved_choice);
                    self.record_applied_message(ans.message);
                }
                self.record_applied_message(applied.message);
                if self.studio.generation() != prev_gen {
                    self.sync.reset_for_new_project();
                    self.replace_owned_dir(None);
                }
            }
            V2Action::OpenProject { folder } => {
                self.finish_active_gesture();
                let resolved = folder
                    .clone()
                    .or_else(|| self.dialogs.pick_open_project_folder());
                let Some(dir) = resolved else {
                    return;
                };
                let applied = self.studio.request(Request::Open { folder: dir });
                if self.studio.question().is_some() {
                    let ans = self.studio.answer(self.unsaved_choice);
                    self.record_applied_message(ans.message);
                }
                self.record_applied_message(applied.message);
            }
            V2Action::Save => {
                self.finish_active_gesture();
                if self.studio.folder().is_some() {
                    let applied = self.studio.request(Request::Save);
                    self.record_applied_message(applied.message);
                } else if let Some(dir) = self.dialogs.pick_save_as_folder() {
                    if let Err(err) = self.studio.save_as(dir) {
                        self.record_error(err);
                    }
                }
            }
            V2Action::SaveAs { folder } => {
                self.finish_active_gesture();
                let resolved = folder
                    .clone()
                    .or_else(|| self.dialogs.pick_save_as_folder());
                let Some(dir) = resolved else {
                    return;
                };
                if let Err(err) = self.studio.save_as(dir) {
                    self.record_error(err);
                }
            }
            V2Action::ImportAudio { files } => {
                self.finish_active_gesture();
                let resolved = if files.is_empty() {
                    self.dialogs.pick_import_audio_files()
                } else {
                    files.clone()
                };
                if resolved.is_empty() {
                    return;
                }
                let applied = self.studio.request(Request::Import { files: resolved });
                self.record_applied_message(applied.message);
            }
            V2Action::ImportMidi { path } => {
                self.finish_active_gesture();
                let resolved = path.clone().or_else(|| self.dialogs.pick_import_midi_file());
                let Some(file) = resolved else {
                    return;
                };
                let is_ump = file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ump"));
                let res = if is_ump {
                    Studio::import_ump(&file)
                } else {
                    Studio::import_smf(&file, &SmfImportOptions::default())
                };
                match res {
                    Ok((imported, _report)) => {
                        let start = self.studio.playhead_tick();
                        let applied = self.studio.import_midi_tracks(&imported, start);
                        self.record_applied_message(applied.message);
                        if applied.changed {
                            if let Some(&new_tid) = applied
                                .changes
                                .created
                                .iter()
                                .find(|&&id| self.studio.project().track(TrackId(id)).is_some())
                            {
                                self.workbench.vm.selected_track_id = new_tid;
                            }
                            if let Some(&new_cid) = applied.changes.created.iter().find(|&&id| {
                                self.studio.project().note_clip(ClipId(id)).is_some()
                            }) {
                                self.workbench.vm.selected_clip_id = new_cid;
                            }
                        }
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::ImportDawproject { path } => {
                self.finish_active_gesture();
                let resolved = path
                    .clone()
                    .or_else(|| self.dialogs.pick_import_dawproject_file());
                let Some(file) = resolved else {
                    return;
                };
                let target_dir = match create_session_dir("dawproject") {
                    Ok(dir) => dir,
                    Err(err) => {
                        self.record_error(err);
                        return;
                    }
                };
                match Studio::import_dawproject_in_folder(&file, &target_dir) {
                    Ok((project, statuses, report)) => {
                        let label = file
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("DAWproject");
                        self.sync.reset_for_new_project();
                        self.studio.load_imported_project(
                            project,
                            statuses,
                            target_dir.clone(),
                            label,
                        );
                        self.replace_owned_dir(Some(target_dir));
                        if !report.is_lossless() {
                            self.notices.push(format!(
                                "DAWproject imported with {} loss note(s)",
                                report.items.len()
                            ));
                        }
                    }
                    Err(err) => {
                        let _ = std::fs::remove_dir_all(&target_dir);
                        self.record_error(err.to_string());
                    }
                }
            }
            V2Action::Export => {
                self.apply_action(&V2Action::ExportWav { path: None });
            }
            V2Action::ExportWav { path } => {
                self.finish_active_gesture();
                let resolved = path.clone().or_else(|| self.dialogs.pick_export_wav_path());
                let Some(out_path) = resolved else {
                    return;
                };
                let range = if self.studio.editor().loop_enabled() {
                    match self.studio.project().loop_range() {
                        Some(lr) if lr.end > lr.start => ExportRange::Ticks(lr.start..lr.end),
                        _ => ExportRange::Arrangement,
                    }
                } else {
                    ExportRange::Arrangement
                };
                let request = ExportRequest {
                    output: out_path,
                    engine_rate: self.studio.project().preferred_sample_rate(),
                    rate: ExportRate::Current,
                    format: OutputFormat::Pcm24,
                    dither: Some(Dither::None),
                    range,
                };
                let applied = self.studio.start_export(request);
                self.record_applied_message(applied.message);
            }
            V2Action::ExportMidi { path } => {
                self.finish_active_gesture();
                let resolved = path.clone().or_else(|| self.dialogs.pick_export_midi_path());
                let Some(out_path) = resolved else {
                    return;
                };
                let is_ump = out_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ump"));
                let res = if is_ump {
                    self.studio.export_ump(&out_path, false)
                } else {
                    self.studio
                        .export_smf(&out_path, &SmfExportOptions::default())
                };
                match res {
                    Ok(_) => self
                        .notices
                        .push(format!("Exported MIDI: {}", out_path.display())),
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::ExportDawproject { path } => {
                self.finish_active_gesture();
                let resolved = path
                    .clone()
                    .or_else(|| self.dialogs.pick_export_dawproject_path());
                let Some(out_path) = resolved else {
                    return;
                };
                match self.studio.export_dawproject(&out_path) {
                    Ok(_) => self
                        .notices
                        .push(format!("Exported DAWproject: {}", out_path.display())),
                    Err(err) => self.record_error(err.to_string()),
                }
            }

            // B. Transport & Global Timing (8 variants)
            V2Action::TogglePlay => {
                if self.studio.is_open() {
                    let was_playing = self.studio.audio().is_some_and(|s| s.playing)
                        || self.sync.play_pending;
                    let applied = self
                        .studio
                        .perform(AppAction::PlayStop, default_view_ctx());
                    if applied.message.is_none() {
                        self.sync.play_pending = !was_playing;
                    }
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::Stop => {
                if self.studio.is_open() {
                    let applied = self
                        .studio
                        .perform(AppAction::StopOrHome, default_view_ctx());
                    self.sync.play_pending = false;
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::ToggleRecord => {
                if !self.studio.is_open() {
                    self.record_error("no project is open");
                    return;
                }
                match self.studio.recording_activity() {
                    RecordingActivity::Active(_) => {
                        if let Err(err) = self.studio.stop_recording() {
                            self.record_error(format!("stop recording failed: {err}"));
                        }
                    }
                    RecordingActivity::Discarding => {
                        self.notices
                            .push("The discarded take is still being removed.".to_owned());
                    }
                    RecordingActivity::Idle => {
                        let target_track = TrackId(self.workbench.vm.selected_track_id);
                        let valid_track = self
                            .studio
                            .project()
                            .track(target_track)
                            .filter(|t| t.kind == TrackKind::AudioOrInstrument)
                            .map(|t| t.id)
                            .or_else(|| {
                                self.studio
                                    .project()
                                    .tracks()
                                    .iter()
                                    .find(|t| t.kind == TrackKind::AudioOrInstrument)
                                    .map(|t| t.id)
                            });
                        let Some(track) = valid_track else {
                            self.record_error("no recordable audio/instrument track selected");
                            return;
                        };
                        match self.studio.recording_input_choices() {
                            RecordingInputChoices::Devices(devices) => {
                                let chosen = devices
                                    .iter()
                                    .find(|d| d.is_default && d.channels.is_ok())
                                    .or_else(|| devices.iter().find(|d| d.channels.is_ok()));
                                if let Some(dev) = chosen {
                                    let ch_count = *dev.channels.as_ref().unwrap_or(&2);
                                    let channels = if ch_count >= 2 {
                                        InputChannels::Stereo([0, 1])
                                    } else {
                                        InputChannels::Mono(0)
                                    };
                                    let route = InputRoute {
                                        device_id: dev.id.clone(),
                                        channels,
                                    };
                                    let gen = self.studio.generation();
                                    if let Err(err) = self.studio.start_recording(gen, track, route) {
                                        self.record_error(format!("Recording did not start: {err}"));
                                    }
                                } else {
                                    self.record_error("no audio input channels available");
                                }
                            }
                            RecordingInputChoices::NotBuilt => {
                                self.record_error("audio input is not available in this audio mode");
                            }
                            RecordingInputChoices::Unavailable(reason) => {
                                self.record_error(format!("audio input unavailable: {reason}"));
                            }
                        }
                    }
                }
            }
            V2Action::ToggleLoop => {
                if self.studio.is_open() {
                    let applied = self
                        .studio
                        .perform(AppAction::ToggleLoop, default_view_ctx());
                    self.record_applied_message(applied.message);
                    if self.studio.editor().loop_enabled()
                        && self.studio.project().loop_range().is_none()
                    {
                        let bar = self.studio.bar_ticks().max(960);
                        let start = Tick(0);
                        let end = Tick(bar * 4);
                        let _ = self
                            .studio
                            .commit(CoreCommand::SetLoopRange(Some(LoopRange { start, end })));
                    }
                }
            }
            V2Action::ToggleMetronome => {
                self.sync.metronome = !self.sync.metronome;
            }
            V2Action::ToggleAutomationArm => {
                self.sync.automation_arm = !self.sync.automation_arm;
            }
            V2Action::SetPlayheadTick(tick) => {
                self.finish_active_gesture();
                let t = if tick.is_finite() {
                    tick.max(0.0)
                } else {
                    0.0
                };
                let applied = self.studio.apply(
                    ArrangementAction::SetPlayStart { tick: t },
                    default_view_ctx(),
                );
                self.record_applied_message(applied.message);
            }
            V2Action::SetBpm { bpm, phase } => {
                if !self.studio.is_open() || !bpm.is_finite() {
                    return;
                }
                let clamped = bpm.clamp(20.0, 400.0);
                let milli = (clamped * 1000.0).round() as u32;
                if let Ok(tempo) = Tempo::from_milli_bpm(milli) {
                    let cmd = CoreCommand::SetTempoMap {
                        tempo_map: TempoMap::constant(tempo),
                    };
                    self.commit_grouped_gesture(ActiveGesture::Bpm, *phase, cmd);
                }
            }

            // C. History (2 variants)
            V2Action::Undo => {
                self.finish_active_gesture();
                let applied = self.studio.undo();
                self.record_applied_message(applied.message);
            }
            V2Action::Redo => {
                self.finish_active_gesture();
                let applied = self.studio.redo();
                self.record_applied_message(applied.message);
            }

            // D. Tracks & Mixer (11 variants)
            V2Action::AddTrack { kind, name } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let core_kind = match kind {
                    TrackKindVm::Audio | TrackKindVm::Midi => TrackKind::AudioOrInstrument,
                    TrackKindVm::Group => TrackKind::Group,
                    TrackKindVm::Return => TrackKind::Return,
                    TrackKindVm::Master => {
                        if self
                            .studio
                            .project()
                            .tracks()
                            .iter()
                            .any(|t| t.kind == TrackKind::Master)
                        {
                            self.record_error("project already has a Master track");
                            return;
                        }
                        TrackKind::Master
                    }
                };
                let resolved_name = match name {
                    Some(n) if !n.trim().is_empty() => n.trim().to_owned(),
                    _ => unique_track_name(self.studio.project().tracks(), *kind),
                };
                let applied = self
                    .studio
                    .add_track_with_kind(resolved_name, core_kind, None);
                self.record_applied_message(applied.message);
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.first() {
                        self.workbench.vm.selected_track_id = new_id;
                        self.studio.select_v2_track(TrackId(new_id));
                        self.workbench.vm.selected_clip_id = 0;
                    }
                }
            }
            V2Action::DeleteSelectedTrack => {
                self.finish_active_gesture();
                let tid = if self.workbench.vm.selected_track_id != 0 {
                    TrackId(self.workbench.vm.selected_track_id)
                } else if let Some(&id) = self.studio.editor().selection().tracks.iter().next() {
                    id
                } else {
                    return;
                };
                let Some(track) = self.studio.project().track(tid) else {
                    return;
                };
                if track.kind == TrackKind::Master {
                    self.record_error("Master track cannot be deleted");
                    return;
                }
                let applied = self.studio.remove_tracks(&[tid]);
                self.record_applied_message(applied.message);
                if applied.changed {
                    let next_tid = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.kind != TrackKind::Master)
                        .or_else(|| self.studio.project().tracks().first())
                        .map_or(0, |t| t.id.0);
                    self.workbench.vm.selected_track_id = next_tid;
                    self.workbench.vm.selected_clip_id = 0;
                }
            }
            V2Action::SelectTrack(id) => {
                if self.studio.project().track(TrackId(*id)).is_some() {
                    self.workbench.vm.selected_track_id = *id;
                    self.studio.select_v2_track(TrackId(*id));
                    let first_clip = self
                        .studio
                        .project()
                        .clips()
                        .values()
                        .find(|c| c.track.0 == *id)
                        .map(|c| c.id.0)
                        .or_else(|| {
                            self.studio
                                .project()
                                .note_clips()
                                .values()
                                .find(|c| c.track.0 == *id)
                                .map(|c| c.id.0)
                        })
                        .unwrap_or(0);
                    self.workbench.vm.selected_clip_id = first_clip;
                    v2_sync::reproject_and_enrich(
                        &self.studio,
                        &mut self.workbench.vm,
                        &mut self.sync,
                    );
                }
            }
            V2Action::ToggleTrackMute(id) => {
                self.finish_active_gesture();
                if let Some(tr) = self.studio.project().track(TrackId(*id)) {
                    let mut mix = tr.mix;
                    mix.mute = !mix.mute;
                    let applied = self.studio.commit(CoreCommand::SetTrackMix {
                        id: TrackId(*id),
                        mix,
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::ToggleTrackSolo(id) => {
                self.finish_active_gesture();
                if let Some(tr) = self.studio.project().track(TrackId(*id)) {
                    let mut mix = tr.mix;
                    mix.solo = !mix.solo;
                    let applied = self.studio.commit(CoreCommand::SetTrackMix {
                        id: TrackId(*id),
                        mix,
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::ToggleTrackArm(id) => {
                if self.studio.project().track(TrackId(*id)).is_some() {
                    let next =
                        (self.studio.armed_midi_track() != Some(TrackId(*id))).then_some(TrackId(*id));
                    let applied = self.studio.arm_midi(next);
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::SetTrackGainDb {
                track_id,
                db,
                phase,
            } => {
                if !db.is_finite() {
                    return;
                }
                let Some(row) = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .position(|t| t.id == TrackId(*track_id))
                else {
                    return;
                };
                let gain = db_to_linear_gain(*db);
                let tag = ActiveGesture::TrackGain(*track_id);
                let ui_phase = self.map_editor_control_phase(tag, *phase);
                let applied = self.studio.apply(
                    ArrangementAction::SetGain {
                        track: row,
                        gain,
                        phase: ui_phase,
                    },
                    default_view_ctx(),
                );
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackPan {
                track_id,
                pan,
                phase,
            } => {
                if !pan.is_finite() {
                    return;
                }
                let Some(row) = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .position(|t| t.id == TrackId(*track_id))
                else {
                    return;
                };
                let pan = pan.clamp(-1.0, 1.0);
                let tag = ActiveGesture::TrackPan(*track_id);
                let ui_phase = self.map_editor_control_phase(tag, *phase);
                let applied = self.studio.apply(
                    ArrangementAction::SetPan {
                        track: row,
                        pan,
                        phase: ui_phase,
                    },
                    default_view_ctx(),
                );
                self.record_applied_message(applied.message);
            }
            V2Action::SetSendGainDb {
                track_id,
                send_idx,
                db,
                phase,
            } => {
                if !db.is_finite() {
                    return;
                }
                let Some(tr) = self.studio.project().track(TrackId(*track_id)) else {
                    return;
                };
                if *send_idx >= tr.sends.len() {
                    return;
                }
                let mut sends = tr.sends.clone();
                sends[*send_idx].gain = db_to_linear_gain(*db);
                let cmd = CoreCommand::SetTrackSends {
                    id: TrackId(*track_id),
                    sends,
                };
                let tag = ActiveGesture::SendGain {
                    track_id: *track_id,
                    send_idx: *send_idx,
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::ToggleGroupFold(id) => {
                if !self.sync.folded_tracks.remove(id) {
                    self.sync.folded_tracks.insert(*id);
                }
            }
            V2Action::ToggleTrackAutomation(id) => {
                if !self.sync.auto_open_tracks.remove(id) {
                    self.sync.auto_open_tracks.insert(*id);
                }
            }

            // E. Clips & Comping (9 variants)
            V2Action::SelectClip(id) => {
                self.select_clip_in_app(*id);
            }
            V2Action::MoveClip {
                clip_id,
                start_tick,
                phase,
            } => {
                if !start_tick.is_finite() {
                    return;
                }
                let start = Tick((start_tick.round() as i64).clamp(0, purloom_core::MAX_TIME - 1));
                let cmd = if let Some(c) = self.studio.project().clips().get(&ClipId(*clip_id)) {
                    CoreCommand::MoveClip {
                        id: ClipId(*clip_id),
                        track: c.track,
                        start,
                    }
                } else if let Some(nc) = self.studio.project().note_clip(ClipId(*clip_id)) {
                    CoreCommand::MoveNoteClipTo {
                        id: ClipId(*clip_id),
                        track: nc.track,
                        start,
                    }
                } else {
                    return;
                };
                self.commit_grouped_gesture(ActiveGesture::MoveClip(*clip_id), *phase, cmd);
            }
            V2Action::SplitSelectedClip => {
                self.finish_active_gesture();
                let cid = self.workbench.vm.selected_clip_id;
                if cid != 0 {
                    self.studio.select_v2_clip(ClipId(cid));
                }
                let applied = self
                    .studio
                    .perform(AppAction::SplitAtPlayStart, default_view_ctx());
                self.record_applied_message(applied.message);
            }
            V2Action::DuplicateSelectedClip => {
                self.finish_active_gesture();
                let cid = self.workbench.vm.selected_clip_id;
                if cid != 0 {
                    self.studio.select_v2_clip(ClipId(cid));
                }
                let applied = self
                    .studio
                    .perform(AppAction::DuplicateSelection, default_view_ctx());
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.first() {
                        self.workbench.vm.selected_clip_id = new_id;
                    }
                }
                self.record_applied_message(applied.message);
            }
            V2Action::DeleteSelectedClip => {
                self.finish_active_gesture();
                let cid = self.workbench.vm.selected_clip_id;
                if cid != 0 {
                    self.studio.select_v2_clip(ClipId(cid));
                }
                let applied = self
                    .studio
                    .perform(AppAction::DeleteSelection, default_view_ctx());
                if applied.changed {
                    self.workbench.vm.selected_clip_id = 0;
                }
                self.record_applied_message(applied.message);
            }
            V2Action::OpenClipInDock(id) => {
                self.select_clip_in_app(*id);
                self.workbench.workspace.bottom_open = true;
                self.workbench.workspace.bottom_tab = BottomTab::Clip;
            }
            V2Action::OpenClipPeek(id) => {
                let clip_exists = self.studio.project().clips().contains_key(&ClipId(*id))
                    || self.studio.project().note_clip(ClipId(*id)).is_some();
                if !clip_exists {
                    return;
                }
                self.select_clip_in_app(*id);
                let target = PeekTarget::Clip(*id);
                if !self
                    .workbench
                    .workspace
                    .peeks
                    .iter()
                    .any(|p| p.target == target)
                {
                    let peek_id = self.unique_peek_id(*id, 10_000);
                    self.workbench
                        .workspace
                        .update(WorkspaceMsg::OpenPeek(PeekState::new(
                            peek_id,
                            target,
                            [0.0; 4],
                        )));
                }
            }
            V2Action::FlattenComp => {
                self.finish_active_gesture();
                let tid = TrackId(self.workbench.vm.selected_track_id);
                let crossfade_ticks = ((f64::from(self.workbench.vm.comp_crossfade_ms) / 1000.0)
                    * (self.workbench.vm.bpm / 60.0)
                    * PPQ)
                    .round()
                    .max(0.0) as i64;
                if let Err(err) = self.studio.flatten_comp_to_clips(tid, crossfade_ticks) {
                    self.record_error(err.to_string());
                }
            }
            V2Action::BounceCompNewClip => {
                self.finish_active_gesture();
                let tid = TrackId(self.workbench.vm.selected_track_id);
                let (start, end) = comp_or_track_range(&self.studio, tid);
                if let Err(err) = self.studio.bounce_range_in_place(
                    tid,
                    start,
                    end,
                    BounceTarget::NewAudioTrack { name: None },
                    FreezeOptions::default(),
                ) {
                    self.record_error(err.to_string());
                }
            }

            // F. Piano Roll Notes (4 variants)
            V2Action::AddNote {
                clip_id,
                start_tick,
                length_ticks,
                key,
                velocity,
            } => {
                self.finish_active_gesture();
                if self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .is_none()
                {
                    return;
                }
                let note = NewNote {
                    start: Tick((*start_tick).clamp(0, purloom_core::MAX_TIME - 1)),
                    length: Tick((*length_ticks).clamp(1, purloom_core::MAX_TIME)),
                    key: (*key).min(127),
                    velocity: (*velocity).clamp(1, 127),
                };
                let applied = self.studio.commit(CoreCommand::AddNotes {
                    clip: ClipId(*clip_id),
                    notes: vec![note],
                });
                self.record_applied_message(applied.message);
            }
            V2Action::EditNote {
                clip_id,
                note_id,
                start_tick,
                length_ticks,
                key,
                phase,
            } => {
                let Some(existing) = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .and_then(|nc| nc.notes().iter().find(|n| n.id == NoteId(*note_id)))
                    .copied()
                else {
                    return;
                };
                let updated = Note {
                    id: existing.id,
                    start: Tick((*start_tick).clamp(0, purloom_core::MAX_TIME - 1)),
                    length: Tick((*length_ticks).clamp(1, purloom_core::MAX_TIME)),
                    key: (*key).min(127),
                    velocity: existing.velocity,
                };
                let cmd = CoreCommand::EditNotes {
                    clip: ClipId(*clip_id),
                    notes: vec![updated],
                };
                let tag = ActiveGesture::EditNote {
                    clip_id: *clip_id,
                    note_id: *note_id,
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::RemoveNote { clip_id, note_id } => {
                self.finish_active_gesture();
                let exists = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .is_some_and(|nc| nc.notes().iter().any(|n| n.id == NoteId(*note_id)));
                if !exists {
                    return;
                }
                let applied = self.studio.commit(CoreCommand::RemoveNotes {
                    clip: ClipId(*clip_id),
                    ids: vec![NoteId(*note_id)],
                });
                self.record_applied_message(applied.message);
            }
            V2Action::SetNoteVelocity {
                clip_id,
                note_id,
                velocity,
                phase,
            } => {
                let Some(existing) = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .and_then(|nc| nc.notes().iter().find(|n| n.id == NoteId(*note_id)))
                    .copied()
                else {
                    return;
                };
                let updated = Note {
                    velocity: (*velocity).clamp(1, 127),
                    ..existing
                };
                let cmd = CoreCommand::EditNotes {
                    clip: ClipId(*clip_id),
                    notes: vec![updated],
                };
                let tag = ActiveGesture::NoteVelocity {
                    clip_id: *clip_id,
                    note_id: *note_id,
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }

            // G. Devices & Parameters (5 variants)
            V2Action::AddDevice { track_id, kind } => {
                self.finish_active_gesture();
                let target = if self.studio.project().track(TrackId(*track_id)).is_some() {
                    TrackId(*track_id)
                } else {
                    TrackId(self.workbench.vm.selected_track_id)
                };
                let applied = self.studio.insert_factory_device(kind, target, None);
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.first() {
                        self.workbench.vm.selected_device_id = new_id;
                    }
                }
                self.record_applied_message(applied.message);
            }
            V2Action::SelectDevice(id) => {
                if self.studio.project().device(DeviceId(*id)).is_some() {
                    self.workbench.vm.selected_device_id = *id;
                }
            }
            V2Action::ToggleDeviceBypass(id) => {
                self.finish_active_gesture();
                if let Some(dev) = self.studio.project().device(DeviceId(*id)) {
                    let applied = self.studio.commit(CoreCommand::SetDeviceEnabled {
                        id: DeviceId(*id),
                        enabled: !dev.enabled,
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::OpenDevicePeek(id) => {
                if self.studio.project().device(DeviceId(*id)).is_some() {
                    self.workbench.vm.selected_device_id = *id;
                    let target = PeekTarget::Device(*id);
                    if !self
                        .workbench
                        .workspace
                        .peeks
                        .iter()
                        .any(|p| p.target == target)
                    {
                        let peek_id = self.unique_peek_id(*id, 20_000);
                        self.workbench
                            .workspace
                            .update(WorkspaceMsg::OpenPeek(PeekState::new(
                                peek_id,
                                target,
                                [0.0; 4],
                            )));
                    }
                }
            }
            V2Action::SetDeviceParam {
                device_id,
                param_id,
                param_key,
                value,
                phase,
            } => {
                if !value.is_finite() {
                    return;
                }
                let key = if !param_key.is_empty() {
                    match ParamKey::new(param_key) {
                        Ok(k) => k,
                        Err(_) => return,
                    }
                } else if let Some(k) = self.sync.param_key_for(*device_id, *param_id) {
                    k.clone()
                } else {
                    return;
                };
                let dev_id = DeviceId(*device_id);
                let addr = Addr {
                    device: dev_id,
                    key: key.clone(),
                };
                if self.studio.device_param_value(&addr).is_none() {
                    return;
                }
                let norm = f64::from(value.clamp(0.0, 1.0));
                let tag = ActiveGesture::DeviceParam {
                    device: dev_id,
                    key,
                };
                let ui_phase = self.map_editor_control_phase(tag, *phase);
                let applied = self.studio.edit_device_param(addr, ui_phase, norm);
                self.record_applied_message(applied.message);
            }

            // H. Browser & Search (3 variants)
            V2Action::SetBrowserQuery(q) => {
                self.workbench.vm.browser_query = q.clone();
            }
            V2Action::SetBrowserCategory(cat) => {
                self.workbench.vm.browser_category = *cat;
            }
            V2Action::TriggerBrowserItem(item_id) => {
                self.finish_active_gesture();
                if let Some(&cid) = self.sync.browser_clip_targets.get(item_id) {
                    self.select_clip_in_app(cid);
                    return;
                }
                let Some(browser_id) = self.sync.browser_target(*item_id).cloned() else {
                    return;
                };
                let target_track = self
                    .studio
                    .project()
                    .track(TrackId(self.workbench.vm.selected_track_id))
                    .filter(|t| t.kind != TrackKind::Master)
                    .map(|t| t.id)
                    .or_else(|| {
                        self.studio
                            .project()
                            .tracks()
                            .iter()
                            .find(|t| t.kind != TrackKind::Master)
                            .map(|t| t.id)
                    });
                let Some(track) = target_track else {
                    self.record_error("no target track available for browser item");
                    return;
                };
                let at = self.studio.playhead_tick();
                let applied = self.studio.insert_browser_entry(&browser_id, track, at);
                if applied.changed {
                    self.workbench.vm.selected_track_id = track.0;
                    if let Some(&new_id) = applied.changes.created.first() {
                        if self.studio.project().device(DeviceId(new_id)).is_some() {
                            self.workbench.vm.selected_device_id = new_id;
                        } else if self.studio.project().clips().contains_key(&ClipId(new_id)) {
                            self.workbench.vm.selected_clip_id = new_id;
                        }
                    }
                }
                self.record_applied_message(applied.message);
            }

            // I. View, Theme & Window Controls (5 variants)
            V2Action::SetTheme(theme) => {
                self.workbench.set_theme(*theme);
            }
            V2Action::SetViewMode(mode) => {
                self.workbench.set_view_mode(*mode);
            }
            V2Action::MinimizeWindow => {
                self.minimized = true;
                self.minimize_requested = true;
            }
            V2Action::MaximizeWindow => {
                self.maximized = !self.maximized;
                self.maximize_toggled = Some(self.maximized);
            }
            V2Action::CloseWindow => {
                self.finish_active_gesture();
                let was_dirty = self.studio.is_dirty();
                let applied = self.studio.request(Request::Close);
                let mut answered_cancel = false;
                if self.studio.question().is_some() {
                    if self.unsaved_choice == Choice::Cancel {
                        answered_cancel = true;
                    }
                    let ans = self.studio.answer(self.unsaved_choice);
                    self.record_applied_message(ans.message);
                }
                self.record_applied_message(applied.message);
                if !answered_cancel && (!was_dirty || self.unsaved_choice != Choice::Save) {
                    self.should_close = true;
                }
            }
        }
    }

    fn map_editor_control_phase(
        &mut self,
        tag: ActiveGesture,
        phase: ControlPhase,
    ) -> UiControlPhase {
        match phase {
            ControlPhase::Begin => {
                self.finish_if_different_gesture(&tag);
                self.active_gesture = Some(tag);
                UiControlPhase::Begin
            }
            ControlPhase::Update => {
                if self.active_gesture.as_ref() == Some(&tag) {
                    UiControlPhase::Update
                } else {
                    self.finish_active_gesture();
                    UiControlPhase::Instant
                }
            }
            ControlPhase::End => {
                if self.active_gesture.as_ref() == Some(&tag) {
                    self.active_gesture = None;
                    UiControlPhase::End
                } else {
                    self.finish_active_gesture();
                    UiControlPhase::Instant
                }
            }
        }
    }

    fn select_clip_in_app(&mut self, id: u64) {
        let owner = self
            .studio
            .project()
            .clips()
            .get(&ClipId(id))
            .map(|c| c.track)
            .or_else(|| {
                self.studio
                    .project()
                    .note_clip(ClipId(id))
                    .map(|nc| nc.track)
            });
        if let Some(track_id) = owner {
            self.workbench.vm.selected_clip_id = id;
            self.workbench.vm.selected_track_id = track_id.0;
            self.studio.select_v2_clip(ClipId(id));
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
        }
    }

    fn unique_peek_id(&self, base: u64, offset: u64) -> u64 {
        let mut candidate = base.wrapping_add(offset);
        while self
            .workbench
            .workspace
            .peeks
            .iter()
            .any(|p| p.id == candidate)
        {
            candidate = candidate.wrapping_add(1);
        }
        candidate
    }
}

pub struct V2HeadlessApp {
    controller: V2Controller,
}

impl V2HeadlessApp {
    pub fn new_starter(services: Services) -> Result<Self, String> {
        let dir = create_session_dir("headless-starter")?;
        let studio = Studio::create_starter(dir.clone(), services).map_err(|e| e.to_string())?;
        Ok(Self {
            controller: V2Controller::new(
                studio,
                Some(dir),
                true,
                Box::new(QueuedV2Dialogs::default()),
            ),
        })
    }

    pub fn new_starter_in(folder: PathBuf, services: Services) -> Result<Self, String> {
        let studio = Studio::create_starter(folder, services).map_err(|e| e.to_string())?;
        Ok(Self {
            controller: V2Controller::new(
                studio,
                None,
                true,
                Box::new(QueuedV2Dialogs::default()),
            ),
        })
    }

    pub fn open_folder(folder: &Path, services: Services) -> Result<Self, String> {
        let studio = Studio::open_folder(folder, services).map_err(|e| e.to_string())?;
        Ok(Self {
            controller: V2Controller::new(
                studio,
                None,
                true,
                Box::new(QueuedV2Dialogs::default()),
            ),
        })
    }

    pub fn with_dialogs(mut self, dialogs: Box<dyn V2FileDialogs>) -> Self {
        self.controller = self.controller.with_dialogs(dialogs);
        self
    }

    pub fn with_queued_dialogs(self, dialogs: QueuedV2Dialogs) -> Self {
        self.with_dialogs(Box::new(dialogs))
    }

    pub fn controller(&self) -> &V2Controller {
        &self.controller
    }

    pub fn controller_mut(&mut self) -> &mut V2Controller {
        &mut self.controller
    }

    pub fn tick(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
        now_s: f64,
    ) -> V2FrameStep {
        self.controller
            .step_logical(width, height, scale, dt, events, now_s)
    }

    pub fn dispatch_actions(&mut self, actions: &[V2Action]) {
        self.controller.dispatch_actions(actions);
        let _ = self.controller.poll_and_sync(0.0);
    }

    pub fn poll_and_sync(&mut self, now_s: f64) -> Polled {
        self.controller.poll_and_sync(now_s)
    }

    pub fn studio(&self) -> &Studio {
        self.controller.studio()
    }

    pub fn studio_mut(&mut self) -> &mut Studio {
        self.controller.studio_mut()
    }

    pub fn vm(&self) -> &StudioViewModel {
        self.controller.vm()
    }

    pub fn workbench(&self) -> &V2Workbench {
        self.controller.workbench()
    }

    pub fn workbench_mut(&mut self) -> &mut V2Workbench {
        self.controller.workbench_mut()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.controller.last_error()
    }

    pub fn notices(&self) -> &[String] {
        self.controller.notices()
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        self.controller.take_notices()
    }

    pub fn window_state(&self) -> (bool, bool, bool) {
        (
            self.controller.minimized(),
            self.controller.maximized(),
            self.controller.should_close(),
        )
    }
}

fn db_to_linear_gain(db: f32) -> f32 {
    if db <= -59.5 {
        0.0
    } else {
        10.0_f32
            .powf(db / 20.0)
            .clamp(0.0, purloom_core::MAX_GAIN)
    }
}

fn unique_track_name(tracks: &[purloom_core::Track], kind: TrackKindVm) -> String {
    let prefix = match kind {
        TrackKindVm::Midi => "MIDI",
        TrackKindVm::Audio => "Audio",
        TrackKindVm::Group => "Group",
        TrackKindVm::Return => "Return",
        TrackKindVm::Master => "Master",
    };
    let used: HashSet<&str> = tracks.iter().map(|t| t.name.as_str()).collect();
    if kind == TrackKindVm::Master && !used.contains(prefix) {
        return prefix.to_owned();
    }
    (1_u64..)
        .map(|n| format!("{prefix} {n}"))
        .find(|cand| !used.contains(cand.as_str()))
        .unwrap_or_else(|| prefix.to_owned())
}

fn comp_or_track_range(studio: &Studio, track_id: TrackId) -> (Tick, Tick) {
    let segs = studio.active_comp_segments(track_id);
    if !segs.is_empty() {
        let start = segs.iter().map(|s| s.start).min().unwrap_or(Tick(0));
        let end = segs.iter().map(|s| s.end).max().unwrap_or(Tick(3840));
        if end > start {
            return (start, end);
        }
    }
    if let Some(lr) = studio.project().loop_range() {
        if lr.end > lr.start {
            return (lr.start, lr.end);
        }
    }
    let bar = studio.bar_ticks().max(960);
    (Tick(0), Tick(bar * 4))
}

fn create_session_dir(label: &str) -> Result<PathBuf, String> {
    let seq = STARTER_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir()
        .join("purloom-studio")
        .join(format!("{label}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("cannot create session folder {}: {e}", dir.display()))?;
    Ok(dir)
}

pub fn select_v2_services(wake: Arc<dyn Fn() + Send + Sync>) -> Services {
    match std::env::var("PURLOOM_AUDIO") {
        Ok(val) if val.eq_ignore_ascii_case("null") => Services::null(wake),
        Ok(val) if val.eq_ignore_ascii_case("headless") => Services::headless(),
        _ => Services::real(wake),
    }
}

enum V2Target {
    Gpu {
        surface: GpuSurface,
        renderer: GpuRenderer,
    },
    Software {
        _context: softbuffer::Context<Arc<Window>>,
        surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
        buf_size: (u32, u32),
    },
}

enum DialogResponse {
    Action(V2Action),
    Cancelled,
}

struct V2App {
    controller: V2Controller,
    window: Option<Arc<Window>>,
    target: Option<V2Target>,
    gpu_ctx: Option<Arc<GpuContext>>,
    events: Vec<InputEvent>,
    mods: Modifiers,
    pointer_logical: Point,
    cursor: CursorIcon,
    started: Instant,
    last_frame: Instant,
    frames_left: u32,
    exit_when_done: bool,
    drawn: u32,
    dirty: bool,
    error: Option<String>,
    wake: Arc<dyn Fn() + Send + Sync>,
    dialog_tx: Sender<DialogResponse>,
    dialog_rx: Receiver<DialogResponse>,
    dialog_in_flight: bool,
    next_wake_at: Option<f64>,
}

impl V2App {
    fn new(
        studio: Studio,
        owned_starter_dir: Option<PathBuf>,
        args: &WindowArgs,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let controller = V2Controller::new(
            studio,
            owned_starter_dir,
            false,
            Box::new(NativeV2Dialogs),
        );
        let (dialog_tx, dialog_rx) = mpsc::channel();
        let now = Instant::now();
        Self {
            controller,
            window: None,
            target: None,
            gpu_ctx: None,
            events: Vec::new(),
            mods: Modifiers::default(),
            pointer_logical: Point::new(0.0, 0.0),
            cursor: CursorIcon::Default,
            started: now,
            last_frame: now,
            frames_left: args.frames.unwrap_or(0),
            exit_when_done: args.exit,
            drawn: 0,
            dirty: true,
            error: None,
            wake,
            dialog_tx,
            dialog_rx,
            dialog_in_flight: false,
            next_wake_at: None,
        }
    }

    fn drain_dialog_responses(&mut self) {
        let mut resolved = Vec::new();
        while let Ok(resp) = self.dialog_rx.try_recv() {
            self.dialog_in_flight = false;
            if let DialogResponse::Action(act) = resp {
                resolved.push(act);
            }
        }
        if !resolved.is_empty() {
            self.controller.dispatch_actions(&resolved);
            self.dirty = true;
        }
    }

    fn spawn_dialog_for_action(&mut self, action: &V2Action) -> bool {
        enum DialogKind {
            NewProject,
            OpenProject,
            SaveAs,
            ImportAudio,
            ImportMidi,
            ImportDawproject,
            ExportWav,
            ExportMidi,
            ExportDawproject,
        }
        let kind = match action {
            V2Action::NewProject { folder: None } => DialogKind::NewProject,
            V2Action::OpenProject { folder: None } => DialogKind::OpenProject,
            V2Action::SaveAs { folder: None } => DialogKind::SaveAs,
            V2Action::Save if self.controller.studio().folder().is_none() => DialogKind::SaveAs,
            V2Action::ImportAudio { files } if files.is_empty() => DialogKind::ImportAudio,
            V2Action::ImportMidi { path: None } => DialogKind::ImportMidi,
            V2Action::ImportDawproject { path: None } => DialogKind::ImportDawproject,
            V2Action::Export | V2Action::ExportWav { path: None } => DialogKind::ExportWav,
            V2Action::ExportMidi { path: None } => DialogKind::ExportMidi,
            V2Action::ExportDawproject { path: None } => DialogKind::ExportDawproject,
            _ => return false,
        };
        if self.dialog_in_flight {
            return true;
        }
        self.dialog_in_flight = true;
        let tx = self.dialog_tx.clone();
        let wake = Arc::clone(&self.wake);
        std::thread::Builder::new()
            .name("purloom-v2-dialog".to_owned())
            .spawn(move || {
                let mut dialogs = NativeV2Dialogs;
                let resp = match kind {
                    DialogKind::NewProject => dialogs
                        .pick_new_project_folder()
                        .map_or(DialogResponse::Cancelled, |folder| {
                            DialogResponse::Action(V2Action::NewProject {
                                folder: Some(folder),
                            })
                        }),
                    DialogKind::OpenProject => dialogs
                        .pick_open_project_folder()
                        .map_or(DialogResponse::Cancelled, |folder| {
                            DialogResponse::Action(V2Action::OpenProject {
                                folder: Some(folder),
                            })
                        }),
                    DialogKind::SaveAs => dialogs
                        .pick_save_as_folder()
                        .map_or(DialogResponse::Cancelled, |folder| {
                            DialogResponse::Action(V2Action::SaveAs {
                                folder: Some(folder),
                            })
                        }),
                    DialogKind::ImportAudio => {
                        let files = dialogs.pick_import_audio_files();
                        if files.is_empty() {
                            DialogResponse::Cancelled
                        } else {
                            DialogResponse::Action(V2Action::ImportAudio { files })
                        }
                    }
                    DialogKind::ImportMidi => dialogs
                        .pick_import_midi_file()
                        .map_or(DialogResponse::Cancelled, |p| {
                            DialogResponse::Action(V2Action::ImportMidi { path: Some(p) })
                        }),
                    DialogKind::ImportDawproject => dialogs
                        .pick_import_dawproject_file()
                        .map_or(DialogResponse::Cancelled, |p| {
                            DialogResponse::Action(V2Action::ImportDawproject { path: Some(p) })
                        }),
                    DialogKind::ExportWav => dialogs
                        .pick_export_wav_path()
                        .map_or(DialogResponse::Cancelled, |p| {
                            DialogResponse::Action(V2Action::ExportWav { path: Some(p) })
                        }),
                    DialogKind::ExportMidi => dialogs
                        .pick_export_midi_path()
                        .map_or(DialogResponse::Cancelled, |p| {
                            DialogResponse::Action(V2Action::ExportMidi { path: Some(p) })
                        }),
                    DialogKind::ExportDawproject => dialogs
                        .pick_export_dawproject_path()
                        .map_or(DialogResponse::Cancelled, |p| {
                            DialogResponse::Action(V2Action::ExportDawproject { path: Some(p) })
                        }),
                };
                let _ = tx.send(resp);
                wake();
            })
            .ok();
        true
    }

    fn redraw(&mut self) {
        self.drain_dialog_responses();
        let Some(window) = self.window.clone() else {
            return;
        };
        let phys = window.inner_size();
        let (Some(pw), Some(ph)) = (NonZeroU32::new(phys.width), NonZeroU32::new(phys.height))
        else {
            return;
        };
        let scale = window.scale_factor().max(0.5) as f32;
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        self.last_frame = now;
        let now_s = self.started.elapsed().as_secs_f64();

        let mut polled = self.controller.poll_and_sync(now_s);
        let events = std::mem::take(&mut self.events);
        let compose_start = Instant::now();
        let out = self
            .controller
            .workbench_mut()
            .frame_physical(pw.get(), ph.get(), scale, dt, &events);
        let compose_us = compose_start.elapsed().as_micros() as u64;

        if !out.actions.is_empty() {
            let mut immediate = Vec::new();
            for act in &out.actions {
                if !self.spawn_dialog_for_action(act) {
                    immediate.push(act.clone());
                }
            }
            if !immediate.is_empty() {
                self.controller.dispatch_actions(&immediate);
                polled = self.controller.poll_and_sync(now_s);
            }
        }
        self.next_wake_at = polled.wake_at;

        if self.controller.minimize_requested {
            self.controller.minimize_requested = false;
            window.set_minimized(true);
        }
        if let Some(max) = self.controller.maximize_toggled.take() {
            window.set_maximized(max);
        }

        if out.cursor != self.cursor {
            window.set_cursor(map_cursor(out.cursor));
            self.cursor = out.cursor;
        }

        let frame_start = Instant::now();
        let mut gpu_failed = false;
        match self.target.as_mut() {
            Some(V2Target::Gpu { surface, renderer }) => {
                match renderer.render_to_surface(
                    surface,
                    &out.frame,
                    out.theme_epoch,
                    out.playhead_color,
                ) {
                    Ok(timings) => {
                        log_v2_gpu_csv(
                            self.drawn,
                            compose_us,
                            timings,
                            frame_start.elapsed().as_micros() as u64,
                        );
                    }
                    Err(e) => {
                        eprintln!("purloom v2 gpu present failed ({e}); falling back to CPU");
                        gpu_failed = true;
                    }
                }
            }
            Some(V2Target::Software { .. }) | None => {}
        }
        if gpu_failed {
            if let Ok(context) = softbuffer::Context::new(window.clone()) {
                if let Ok(surface) = softbuffer::Surface::new(&context, window.clone()) {
                    self.target = Some(V2Target::Software {
                        _context: context,
                        surface,
                        buf_size: (0, 0),
                    });
                } else {
                    self.error = Some("failed to create software fallback surface".to_owned());
                    return;
                }
            } else {
                self.error = Some("failed to create software fallback context".to_owned());
                return;
            }
        }
        if let Some(V2Target::Software {
            surface, buf_size, ..
        }) = self.target.as_mut()
        {
            let flat = out.frame.flatten(out.playhead_color);
            match rasterize(&flat) {
                Ok(img) => {
                    if *buf_size != (pw.get(), ph.get()) {
                        let _ = surface.resize(pw, ph);
                        *buf_size = (pw.get(), ph.get());
                    }
                    if let Ok(mut buffer) = surface.buffer_mut() {
                        let bg = xrgb(flat.background());
                        blit_image_full(&img, &mut buffer, (pw.get(), ph.get()), bg);
                        let _ = buffer.present();
                    }
                }
                Err(e) => {
                    self.error = Some(e.to_string());
                    return;
                }
            }
        }

        self.drawn = self.drawn.saturating_add(1);
        self.frames_left = self.frames_left.saturating_sub(1);
        self.dirty = out.wants_redraw || polled.wants_frame;
    }
}

impl ApplicationHandler<V2UserEvent> for V2App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!(
                "Purloom Studio — {}",
                self.controller.vm().project_title
            ))
            .with_inner_size(LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(e.to_string());
                event_loop.exit();
                return;
            }
        };

        let force_cpu = std::env::var("PURLOOM_CPU_RENDER")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let mut target = None;
        if !force_cpu {
            if self.gpu_ctx.is_none() {
                if let Ok(ctx) = GpuContext::new(WgpuPowerPreference::HighPerformance)
                    .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
                {
                    self.gpu_ctx = Some(Arc::new(ctx));
                }
            }
            if let Some(ctx) = self.gpu_ctx.clone() {
                let sz = window.inner_size();
                let mode = if std::env::var("PURLOOM_PRESENT_IMMEDIATE")
                    .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                {
                    WgpuPresentMode::Immediate
                } else {
                    WgpuPresentMode::Fifo
                };
                if let Ok(surface) = ctx.create_surface(window.clone(), sz.width, sz.height, mode) {
                    target = Some(V2Target::Gpu {
                        surface,
                        renderer: GpuRenderer::new(ctx),
                    });
                }
            }
        }
        if target.is_none() {
            if let Ok(context) = softbuffer::Context::new(window.clone()) {
                if let Ok(surface) = softbuffer::Surface::new(&context, window.clone()) {
                    target = Some(V2Target::Software {
                        _context: context,
                        surface,
                        buf_size: (0, 0),
                    });
                }
            }
        }
        window.request_redraw();
        self.window = Some(window);
        self.target = target;
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _event: V2UserEvent) {
        self.drain_dialog_responses();
        let polled = self
            .controller
            .poll_and_sync(self.started.elapsed().as_secs_f64());
        self.next_wake_at = polled.wake_at;
        self.dirty = true;
        if self.controller.should_close() {
            event_loop.exit();
            return;
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor()) as f32;
        let t = self.started.elapsed().as_secs_f64();
        match event {
            WindowEvent::CloseRequested => {
                self.controller.dispatch_actions(&[V2Action::CloseWindow]);
                if self.controller.should_close() {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(sz) => {
                if let Some(V2Target::Gpu { surface, .. }) = self.target.as_mut() {
                    if let Some(ctx) = &self.gpu_ctx {
                        surface.resize(ctx, sz.width.max(1), sz.height.max(1));
                    }
                }
                self.dirty = true;
            }
            WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(true)
            | WindowEvent::Occluded(false) => {
                self.dirty = true;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.mods = Modifiers {
                    shift: s.shift_key(),
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    meta: s.super_key(),
                };
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pt = Point::new(position.x as f32 / scale, position.y as f32 / scale);
                self.pointer_logical = pt;
                self.events
                    .push(InputEvent::PointerMove { pos: pt, time: t });
                self.dirty = true;
            }
            WindowEvent::CursorLeft { .. } => {
                self.events.push(InputEvent::PointerLeave);
                self.dirty = true;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let btn = match button {
                    MouseButton::Left => PointerButton::Primary,
                    MouseButton::Right => PointerButton::Secondary,
                    MouseButton::Middle => PointerButton::Middle,
                    _ => return,
                };
                match state {
                    ElementState::Pressed => self.events.push(InputEvent::PointerDown {
                        pos: self.pointer_logical,
                        button: btn,
                        mods: self.mods,
                        time: t,
                    }),
                    ElementState::Released => self.events.push(InputEvent::PointerUp {
                        pos: self.pointer_logical,
                        button: btn,
                        time: t,
                    }),
                }
                self.dirty = true;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(x, y) => Point::new(x * 24.0, y * 24.0),
                    MouseScrollDelta::PixelDelta(p) => {
                        Point::new(p.x as f32 / scale, p.y as f32 / scale)
                    }
                };
                self.events.push(InputEvent::Wheel {
                    pos: self.pointer_logical,
                    delta: d,
                    mods: self.mods,
                });
                self.dirty = true;
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(key) = map_key(&event.logical_key) {
                    self.events.push(InputEvent::Key {
                        key,
                        mods: self.mods,
                    });
                    self.dirty = true;
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                if self.error.is_some()
                    || self.controller.should_close()
                    || (self.exit_when_done && self.frames_left == 0)
                {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.drain_dialog_responses();
        let now_s = self.started.elapsed().as_secs_f64();
        let polled = self.controller.poll_and_sync(now_s);
        self.next_wake_at = polled.wake_at;
        if polled.wants_frame {
            self.dirty = true;
        }
        if self.error.is_some()
            || self.controller.should_close()
            || (self.exit_when_done && self.frames_left == 0)
        {
            event_loop.exit();
            return;
        }
        if self.dirty || self.frames_left > 0 {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(8),
            ));
        } else if let Some(wake_s) = self.next_wake_at {
            let delay = (wake_s - now_s).clamp(0.005, 0.25);
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_secs_f64(delay),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

pub(crate) fn run_v2_window(args: &WindowArgs) -> Result<u32, String> {
    let event_loop = EventLoop::<V2UserEvent>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = Mutex::new(event_loop.create_proxy());
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(V2UserEvent::Wake);
        }
    });
    let services = select_v2_services(Arc::clone(&wake));
    let (studio, owned_starter_dir) = match args.folder.as_deref() {
        Some(folder) => (
            Studio::open_folder(folder, services).map_err(|e| e.to_string())?,
            None,
        ),
        None => {
            let dir = create_session_dir("starter")?;
            let studio = match Studio::create_starter(dir.clone(), services) {
                Ok(s) => s,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&dir);
                    return Err(e.to_string());
                }
            };
            (studio, Some(dir))
        }
    };
    let mut app = V2App::new(studio, owned_starter_dir, args, wake);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    app.error.map_or(Ok(app.drawn), Err)
}

fn map_cursor(c: CursorIcon) -> WinitCursor {
    match c {
        CursorIcon::Default => WinitCursor::Default,
        CursorIcon::Pointer => WinitCursor::Pointer,
        CursorIcon::Grab => WinitCursor::Grab,
        CursorIcon::Grabbing => WinitCursor::Grabbing,
        CursorIcon::ResizeEw => WinitCursor::EwResize,
        CursorIcon::ResizeNs => WinitCursor::NsResize,
        CursorIcon::Text => WinitCursor::Text,
        CursorIcon::Crosshair => WinitCursor::Crosshair,
        CursorIcon::Move => WinitCursor::Move,
        CursorIcon::NotAllowed => WinitCursor::NotAllowed,
    }
}

fn map_key(k: &WinitKey) -> Option<Key> {
    match k {
        WinitKey::Named(NamedKey::Escape) => Some(Key::Escape),
        WinitKey::Named(NamedKey::Tab) => Some(Key::Tab),
        WinitKey::Named(NamedKey::Enter) => Some(Key::Enter),
        WinitKey::Named(NamedKey::Space) => Some(Key::Space),
        WinitKey::Named(NamedKey::ArrowLeft) => Some(Key::Left),
        WinitKey::Named(NamedKey::ArrowRight) => Some(Key::Right),
        WinitKey::Named(NamedKey::ArrowUp) => Some(Key::Up),
        WinitKey::Named(NamedKey::ArrowDown) => Some(Key::Down),
        WinitKey::Named(NamedKey::Delete | NamedKey::Backspace) => Some(Key::Delete),
        WinitKey::Character(s) => s.chars().next().map(Key::Char),
        _ => None,
    }
}

fn log_v2_gpu_csv(frame_idx: u32, compose_us: u64, t: GpuFrameTimings, wall_us: u64) {
    let Ok(path) = std::env::var("PURLOOM_FRAME_CSV") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    use std::io::Write;
    let exists = Path::new(&path).exists();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        if !exists {
            let _ = writeln!(
                file,
                "frame,backend,compose_us,encode_us,submit_us,gpu_total_us,wall_us,draw_calls,sdf_instances,atlas_instances,path_vertices,blur_passes,atlas_uploads,static_hit"
            );
        }
        let _ = writeln!(
            file,
            "{frame_idx},wgpu_v2,{compose_us},{},{},{},{wall_us},{},{},{},{},{},{},{}",
            t.encode_us,
            t.submit_us,
            t.total_us,
            t.draw_calls,
            t.sdf_instances,
            t.atlas_instances,
            t.path_vertices,
            t.blur_passes,
            t.atlas_uploads,
            u8::from(t.static_cache_hit),
        );
    }
}

fn default_view_ctx() -> ViewContext {
    ViewContext {
        viewport: purloom_ui::timeline::Viewport {
            left: 0.0,
            scale: 0.05,
        },
        width_px: 1200.0,
        grid: purloom_ui::timeline::GridMode {
            adaptive: true,
            step: 960,
        },
        mac: cfg!(target_os = "macos"),
    }
}
