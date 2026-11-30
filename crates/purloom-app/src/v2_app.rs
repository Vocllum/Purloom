//! Live winit + wgpu `GpuRenderer` window host AND shared `V2Controller` / `V2HeadlessApp`
//! core for Purloom Studio v2 (`V2Workbench` + `Studio`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{
    Addr, ClipId, Command as CoreCommand, CompSettings, DeviceId, End, ExprBreakpoint,
    KeySignatureSpec, LanePoint, LoopRange, Meter, MeterMap, NewNote, Note, NoteId, ParamKey,
    Shape, Target, Tempo, TempoMap, Tick, TrackId, TrackInputSource, TrackKind, TrackOutputDest,
    CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, CLIP_PITCH_MAX_SEMITONES, CLIP_PITCH_MIN_SEMITONES,
    MAX_TIME, NOTE_GAIN_MAX_DB, NOTE_GAIN_MIN_DB, NOTE_PITCH_BEND_MAX_CENTS,
    NOTE_PITCH_BEND_MIN_CENTS,
};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::{
    ControlPhase, CrossfadeCurve, ExprLaneKind, StudioViewModel, TrackKindVm, V2Action,
    V2FrameOutput, V2Workbench,
};
use purloom_gfx::{
    hash_scene, rasterize, FrameScene, GpuContext, GpuFrameTimings, GpuRenderer, GpuSurface, Point,
    WgpuPowerPreference, WgpuPresentMode,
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
    AutoRecordSession, AutoWriteMode, BounceTarget, BrowserId, CatalogEntryId, ClipPropertyPatch,
    FreezeOptions, InputChannels, InputRoute, NoticeKind, Polled, RecordingActivity,
    RecordingInputChoices, Request, Services, Studio, StudioEvent,
};
use crate::v2_sync::{self, V2SyncState};
use crate::window::WindowArgs;
use crate::{AppAction, Applied, ViewContext};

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
    DeviceParam {
        device: DeviceId,
        key: ParamKey,
    },
    DeviceModRoute {
        device: DeviceId,
        key: String,
    },
    Bpm,
    GroovePct,
    SendGain {
        track_id: u64,
        send_idx: usize,
    },
    TrackAuto {
        track_id: u64,
    },
    PianoRollAuto {
        clip_id: u64,
    },
    MoveClip(u64),
    ClipProperties(u64),
    CompClipFades(u64),
    EditNote {
        clip_id: u64,
        note_id: u64,
    },
    NoteVelocity {
        clip_id: u64,
        note_id: u64,
    },
    NoteExpression {
        clip_id: u64,
        note_id: u64,
        lane: ExprLaneKind,
    },
}

/// Pure UI-local fields on `StudioViewModel` that are not persisted inside `purloom_core::Project`
/// and must survive revision re-projections for the same open project generation.
struct UiLocalVmSnapshot {
    arranger_origin_tick: f64,
    arranger_overscroll_tick: f64,
    arranger_scroll_y: f32,
    arr_snap_enabled: bool,
    mixer_scroll_x: f32,
    mixer_show_inserts: bool,
    mixer_show_sends: bool,
    mixer_show_io: bool,
    browser_scroll_y: f32,
    pr_scale_lock: bool,
    pr_fold: bool,
    pr_ghost_notes: bool,
    pr_expr_visible: bool,
    pr_follow: bool,
    pr_audition: bool,
    comp_mode: purloom_features::CompToolMode,
    comp_follow: bool,
    comp_zoom_tab: purloom_features::CompZoomTab,
    assistant_prompt: String,
    assistant_response: String,
}

impl UiLocalVmSnapshot {
    fn capture(vm: &StudioViewModel) -> Self {
        Self {
            arranger_origin_tick: vm.arranger_origin_tick,
            arranger_overscroll_tick: vm.arranger_overscroll_tick,
            arranger_scroll_y: vm.arranger_scroll_y,
            arr_snap_enabled: vm.arr_snap_enabled,
            mixer_scroll_x: vm.mixer_scroll_x,
            mixer_show_inserts: vm.mixer_show_inserts,
            mixer_show_sends: vm.mixer_show_sends,
            mixer_show_io: vm.mixer_show_io,
            browser_scroll_y: vm.browser_scroll_y,
            pr_scale_lock: vm.pr_scale_lock,
            pr_fold: vm.pr_fold,
            pr_ghost_notes: vm.pr_ghost_notes,
            pr_expr_visible: vm.pr_expr_visible,
            pr_follow: vm.pr_follow,
            pr_audition: vm.pr_audition,
            comp_mode: vm.comp_mode,
            comp_follow: vm.comp_follow,
            comp_zoom_tab: vm.comp_zoom_tab,
            assistant_prompt: vm.assistant_prompt.clone(),
            assistant_response: vm.assistant_response.clone(),
        }
    }

    fn restore_into(self, vm: &mut StudioViewModel) {
        vm.arranger_origin_tick = self.arranger_origin_tick;
        vm.arranger_overscroll_tick = self.arranger_overscroll_tick;
        vm.arranger_scroll_y = self.arranger_scroll_y;
        vm.arr_snap_enabled = self.arr_snap_enabled;
        vm.mixer_scroll_x = self.mixer_scroll_x;
        vm.mixer_show_inserts = self.mixer_show_inserts;
        vm.mixer_show_sends = self.mixer_show_sends;
        vm.mixer_show_io = self.mixer_show_io;
        vm.browser_scroll_y = self.browser_scroll_y;
        vm.pr_scale_lock = self.pr_scale_lock;
        vm.pr_fold = self.pr_fold;
        vm.pr_ghost_notes = self.pr_ghost_notes;
        vm.pr_expr_visible = self.pr_expr_visible;
        vm.pr_follow = self.pr_follow;
        vm.pr_audition = self.pr_audition;
        vm.comp_mode = self.comp_mode;
        vm.comp_follow = self.comp_follow;
        vm.comp_zoom_tab = self.comp_zoom_tab;
        vm.assistant_prompt = self.assistant_prompt;
        vm.assistant_response = self.assistant_response;
    }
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
    auto_record: AutoRecordSession,
    was_playing: bool,
    last_controller_gen: Option<u64>,
    preferred_sample_rate: Option<u32>,
    preferred_buffer_size: Option<u32>,
    param_mod_overrides: BTreeMap<(u64, String), f32>,
    last_audition_hint: Option<String>,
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
        let initial_gen = studio.generation().0;
        let auto_mode = if studio.automation_write_enabled() {
            AutoWriteMode::Touch
        } else {
            AutoWriteMode::Read
        };
        let mut sync = V2SyncState::default();
        let mut vm = StudioViewModel::empty(None);
        v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
        let workbench = if bundled_text {
            V2Workbench::bundled_for_tests(vm)
        } else {
            V2Workbench::new(vm)
        };
        let mut controller = Self {
            studio,
            workbench,
            sync,
            dialogs,
            owned_starter_dir,
            active_gesture: None,
            history_group_open: false,
            auto_record: AutoRecordSession::new(auto_mode),
            was_playing: false,
            last_controller_gen: Some(initial_gen),
            preferred_sample_rate: None,
            preferred_buffer_size: None,
            param_mod_overrides: BTreeMap::new(),
            last_audition_hint: None,
            minimized: false,
            maximized: false,
            should_close: false,
            minimize_requested: false,
            maximize_toggled: None,
            last_error: None,
            notices: Vec::new(),
            unsaved_choice: Choice::Discard,
        };
        controller.reconcile_vm_with_studio();
        controller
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
        let cur_gen = self.studio.generation().0;
        let same_gen = self.last_controller_gen == Some(cur_gen);
        let ui_local = same_gen.then(|| UiLocalVmSnapshot::capture(&self.workbench.vm));
        if !same_gen {
            self.last_controller_gen = Some(cur_gen);
            self.param_mod_overrides.clear();
            self.auto_record.clear();
            self.was_playing = false;
        }

        let polled = self.studio.poll(now_s);
        self.drain_studio_events();
        self.update_auto_record_transport();

        v2_sync::sync_from_studio(
            &mut self.studio,
            &mut self.workbench.vm,
            &mut self.sync,
            now_s,
        );
        if let Some(saved) = ui_local {
            saved.restore_into(&mut self.workbench.vm);
        }
        self.reconcile_vm_with_studio();
        if polled.exit {
            self.should_close = true;
        }
        polled
    }

    fn update_auto_record_transport(&mut self) {
        let playing_now = self.studio.audio().is_some_and(|s| s.playing);
        let armed = self.studio.automation_write_enabled();
        let tick = self.studio.playhead_tick();
        if playing_now {
            if armed {
                if self.auto_record.mode() != AutoWriteMode::Touch {
                    self.auto_record.set_mode(AutoWriteMode::Touch);
                    self.auto_record.start_transport(tick);
                } else if !self.was_playing {
                    self.auto_record.start_transport(tick);
                } else {
                    self.auto_record.advance_transport(tick);
                }
            }
        } else if self.was_playing {
            self.auto_record.stop_transport(tick);
            let flushed = self.studio.flush_auto_record(&mut self.auto_record);
            self.record_applied_message(flushed.message);
        }
        self.was_playing = playing_now;
    }

    fn reconcile_vm_with_studio(&mut self) {
        if !self.studio.is_open() {
            return;
        }
        let vm = &mut self.workbench.vm;
        vm.metronome = self.studio.metronome_enabled();
        vm.automation_arm = self.studio.automation_write_enabled();
        vm.groove_pct = self.studio.groove_pct();

        let (snap_opt, grid_opt) = self.studio.snap_and_grid_labels();
        if let Some(snap) = snap_opt {
            vm.snap_label = snap.to_owned();
        }
        if let Some(grid) = grid_opt {
            vm.grid_label = grid.to_owned();
        }
        if let Some(ks) = self.studio.key_signature() {
            vm.key_signature = format_key_signature_spec(ks);
        }

        let comp = self.studio.comp_settings();
        vm.comp_crossfade_ms = comp.crossfade_ms;
        vm.comp_curve = if comp.curve <= -0.25 {
            CrossfadeCurve::Linear
        } else {
            CrossfadeCurve::EqualPower
        };
        vm.comp_zero_cross = comp.zero_cross;
        vm.comp_auto_xfade = comp.auto_xfade;
        vm.comp_hide_unused = comp.hide_unused;

        let selected_tid = TrackId(vm.selected_track_id);
        let audition_lane = self.studio.audition_take_lane(selected_tid);
        vm.comp_audition = audition_lane.is_some();
        for (idx, take) in vm.comp_takes.iter_mut().enumerate() {
            take.solo = audition_lane == Some(idx);
        }

        let project = self.studio.project();
        for tr in &mut vm.tracks {
            let tid = TrackId(tr.id);
            if let Some(meta) = project.track_ui_meta(tid) {
                tr.folded = meta.folded;
                if let Some(hi) = meta.hue_index {
                    let hues = purloom_ui_core::ClipHue::ALL;
                    tr.hue = hues[usize::from(hi) % hues.len()];
                }
                tr.custom_color = meta
                    .custom_color
                    .map(|[r, g, b, a]| purloom_gfx::Color::rgba(r, g, b, a));
            } else {
                tr.folded = false;
                tr.custom_color = None;
            }
        }
        for clip in &mut vm.clips {
            let cid = ClipId(clip.id);
            let tr_custom = vm
                .tracks
                .iter()
                .find(|t| t.id == clip.track_id)
                .and_then(|t| t.custom_color);
            clip.custom_color = project
                .clip_color(cid)
                .map(|[r, g, b, a]| purloom_gfx::Color::rgba(r, g, b, a))
                .or(tr_custom);
        }

        // Project pressure / pitch MPE envelopes into `mpe_curve` when viewing those lanes so
        // non-timbre MPE curves remain faithfully reflected in the Piano Roll.
        if matches!(vm.expr_lane, ExprLaneKind::Pressure | ExprLaneKind::Pitch) {
            if let Some(nc) = project.note_clip(ClipId(vm.selected_clip_id)) {
                for note_vm in &mut vm.midi_notes {
                    let Some(expr) = project.note_expression(NoteId(note_vm.id)) else {
                        continue;
                    };
                    let note_len = nc
                        .notes()
                        .iter()
                        .find(|n| n.id == NoteId(note_vm.id))
                        .map_or(1.0_f32, |n| n.length.0.max(1) as f32);
                    match vm.expr_lane {
                        ExprLaneKind::Pressure if !expr.pressure_envelope.is_empty() => {
                            note_vm.mpe_curve = expr
                                .pressure_envelope
                                .iter()
                                .map(|bp| {
                                    (
                                        (bp.offset_ticks.0 as f32 / note_len).clamp(0.0, 1.0),
                                        bp.value.clamp(0.0, 1.0),
                                    )
                                })
                                .collect();
                        }
                        ExprLaneKind::Pitch if !expr.pitch_envelope.is_empty() => {
                            note_vm.mpe_curve = expr
                                .pitch_envelope
                                .iter()
                                .map(|bp| {
                                    let norm = ((bp.value
                                        / purloom_features::piano_roll::EXPR_PITCH_MAX_CENTS)
                                        * 0.5
                                        + 0.5)
                                        .clamp(0.0, 1.0);
                                    ((bp.offset_ticks.0 as f32 / note_len).clamp(0.0, 1.0), norm)
                                })
                                .collect();
                        }
                        _ => {}
                    }
                }
            }
        }

        // Preserve fallback modulation depth indicators for devices without internal suite wires.
        for dev in &mut vm.devices {
            for param in &mut dev.params {
                if param.mod_range.is_none() {
                    if let Some(&depth) = self.param_mod_overrides.get(&(dev.id, param.key.clone()))
                    {
                        param.mod_range = Some(depth);
                    }
                }
            }
        }

        // Apply user-selected audio engine sample rate / buffer size overrides consistently.
        if let Some(sr) = self.preferred_sample_rate {
            vm.audio_summary.sample_rate = sr;
        }
        if let Some(buf) = self.preferred_buffer_size {
            vm.audio_summary.buffer_size = buf;
            vm.buffer_frames = Some(buf);
            let sr = vm.audio_summary.sample_rate.max(1) as f32;
            let lat = (buf as f32 / sr) * 1000.0;
            vm.audio_summary.latency_ms = lat;
            vm.latency_ms = lat;
        }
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
        let mut out = self
            .workbench
            .frame_physical(phys_w, phys_h, scale, dt, events);
        self.sync_browser_audition();
        if !out.actions.is_empty() {
            let emitted_actions = out.actions.clone();
            let prev_ghosts = out.frame.overlay.drag_ghosts.clone();
            let prev_wants_redraw = out.wants_redraw;
            self.dispatch_actions(&emitted_actions);
            polled = self.poll_and_sync(now_s);
            let mut recomposed = self
                .workbench
                .frame_physical(phys_w, phys_h, scale, 0.0, &[]);
            if recomposed.frame.overlay.drag_ghosts.is_empty() && !prev_ghosts.is_empty() {
                recomposed.frame.overlay.drag_ghosts = prev_ghosts;
            }
            recomposed.actions = emitted_actions;
            recomposed.wants_redraw |= prev_wants_redraw;
            out = recomposed;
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
        let mut idx = 0;
        while idx < actions.len() {
            // Coalesce contiguous `RemoveNote` actions targeting the same clip into one atomic
            // `RemoveNotes` command so multi-note Delete produces a single undo step.
            if let V2Action::RemoveNote { clip_id, note_id } = actions[idx] {
                let mut ids = vec![NoteId(note_id)];
                let mut next = idx + 1;
                while let Some(&V2Action::RemoveNote {
                    clip_id: next_cid,
                    note_id: next_nid,
                }) = actions.get(next)
                {
                    if next_cid != clip_id {
                        break;
                    }
                    let nid = NoteId(next_nid);
                    if !ids.contains(&nid) {
                        ids.push(nid);
                    }
                    next += 1;
                }
                if ids.len() > 1 {
                    self.remove_notes_batch(clip_id, ids);
                    idx = next;
                    continue;
                }
            }
            self.apply_action(&actions[idx]);
            idx += 1;
        }
        self.drain_studio_events();
    }

    fn remove_notes_batch(&mut self, clip_id: u64, ids: Vec<NoteId>) {
        self.finish_active_gesture();
        let Some(nc) = self.studio.project().note_clip(ClipId(clip_id)) else {
            return;
        };
        let existing: Vec<NoteId> = ids
            .into_iter()
            .filter(|id| nc.notes().iter().any(|n| n.id == *id))
            .collect();
        if existing.is_empty() {
            return;
        }
        let applied = self.studio.commit(CoreCommand::RemoveNotes {
            clip: ClipId(clip_id),
            ids: existing,
        });
        self.record_applied_message(applied.message);
    }

    fn drain_studio_events(&mut self) {
        for ev in self.studio.take_events() {
            match ev {
                StudioEvent::Notice { kind, text } => {
                    let is_error = !matches!(kind, NoticeKind::Info);
                    if matches!(kind, NoticeKind::Error) {
                        self.last_error = Some(text.clone());
                    }
                    self.notices.push(text.clone());
                    self.workbench.show_notice(text, is_error);
                }
                StudioEvent::Opened { .. } => {
                    self.studio.start_waveforms();
                }
                StudioEvent::Saved => {
                    self.record_notice("Saved");
                }
                StudioEvent::ImportFinished { added, skipped } => {
                    self.record_notice(format!("Imported {added} file(s), skipped {skipped}"));
                }
                StudioEvent::ExportFinished(summary) => {
                    self.record_notice(format!(
                        "Exported {} ({} frames)",
                        summary.path.display(),
                        summary.frames
                    ));
                }
                StudioEvent::ExportFailed(lines) => {
                    self.record_error(lines.join("; "));
                }
                StudioEvent::ExportCancelled => {
                    self.record_notice("Export cancelled");
                }
                StudioEvent::RecordingFinished {
                    result: Err(err), ..
                } => {
                    self.record_error(format!("Recording error: {err:?}"));
                }
                StudioEvent::RecordingFinished { result: Ok(_), .. } => {
                    self.record_notice("Recording saved");
                }
                _ => {}
            }
        }
    }

    fn record_error(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        self.last_error = Some(s.clone());
        self.notices.push(s.clone());
        self.workbench.show_notice(s, true);
    }

    fn record_notice(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        self.notices.push(s.clone());
        self.workbench.show_notice(s, false);
    }

    fn record_applied_message(&mut self, msg: Option<String>) {
        if let Some(m) = msg {
            self.last_error = Some(m.clone());
            self.notices.push(m.clone());
            self.workbench.show_notice(m, true);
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

    fn run_grouped_gesture(
        &mut self,
        tag: ActiveGesture,
        phase: ControlPhase,
        run: impl FnOnce(&mut Studio) -> Applied,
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
                let applied = run(&mut self.studio);
                self.record_applied_message(applied.message);
            }
            ControlPhase::Update => {
                if self.active_gesture.as_ref() == Some(&tag) && self.history_group_open {
                    let applied = run(&mut self.studio);
                    self.record_applied_message(applied.message);
                } else {
                    self.finish_active_gesture();
                    let applied = run(&mut self.studio);
                    self.record_applied_message(applied.message);
                }
            }
            ControlPhase::End => {
                if self.active_gesture.as_ref() == Some(&tag) && self.history_group_open {
                    let applied = run(&mut self.studio);
                    self.record_applied_message(applied.message);
                    self.finish_active_gesture();
                } else {
                    self.finish_active_gesture();
                    let applied = run(&mut self.studio);
                    self.record_applied_message(applied.message);
                }
            }
        }
    }

    fn commit_grouped_gesture(
        &mut self,
        tag: ActiveGesture,
        phase: ControlPhase,
        command: CoreCommand,
    ) {
        self.run_grouped_gesture(tag, phase, |studio| studio.commit(command));
    }

    fn feed_auto_record_target(&mut self, target: Target, value: f32, phase: ControlPhase) {
        if !self.studio.automation_write_enabled()
            || !self.studio.audio().is_some_and(|s| s.playing)
        {
            return;
        }
        let tick = self.studio.playhead_tick();
        if self.auto_record.mode() != AutoWriteMode::Touch {
            self.auto_record.set_mode(AutoWriteMode::Touch);
            self.auto_record.start_transport(tick);
        }
        match phase {
            ControlPhase::Begin => {
                self.auto_record.begin_touch(target, tick, value);
            }
            ControlPhase::Update => {
                if !self.auto_record.is_touched(&target) {
                    self.auto_record.begin_touch(target.clone(), tick, value);
                }
                self.auto_record.record_sample(target, tick, value);
            }
            ControlPhase::End => {
                if !self.auto_record.is_touched(&target) {
                    self.auto_record.begin_touch(target.clone(), tick, value);
                }
                self.auto_record.record_sample(target.clone(), tick, value);
                let applied = self.auto_record.end_touch(&mut self.studio, &target, tick);
                self.record_applied_message(applied.message);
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
                    self.param_mod_overrides.clear();
                    self.auto_record.clear();
                    self.was_playing = false;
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
                let prev_gen = self.studio.generation();
                let applied = self.studio.request(Request::Open { folder: dir });
                if self.studio.question().is_some() {
                    let ans = self.studio.answer(self.unsaved_choice);
                    self.record_applied_message(ans.message);
                }
                self.record_applied_message(applied.message);
                if self.studio.generation() != prev_gen {
                    self.sync.reset_for_new_project();
                    self.param_mod_overrides.clear();
                    self.auto_record.clear();
                    self.was_playing = false;
                    self.replace_owned_dir(None);
                }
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
                let resolved = path
                    .clone()
                    .or_else(|| self.dialogs.pick_import_midi_file());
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
                            if let Some(&new_cid) =
                                applied.changes.created.iter().find(|&&id| {
                                    self.studio.project().note_clip(ClipId(id)).is_some()
                                })
                            {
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
                        self.param_mod_overrides.clear();
                        self.auto_record.clear();
                        self.was_playing = false;
                        self.studio.load_imported_project(
                            project,
                            statuses,
                            target_dir.clone(),
                            label,
                        );
                        self.replace_owned_dir(Some(target_dir));
                        if !report.is_lossless() {
                            self.record_notice(format!(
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
                let engine_rate = self
                    .preferred_sample_rate
                    .unwrap_or_else(|| self.studio.project().preferred_sample_rate());
                let request = ExportRequest {
                    output: out_path,
                    engine_rate,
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
                let resolved = path
                    .clone()
                    .or_else(|| self.dialogs.pick_export_midi_path());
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
                    Ok(_) => self.record_notice(format!("Exported MIDI: {}", out_path.display())),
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
                    Ok(_) => {
                        self.record_notice(format!("Exported DAWproject: {}", out_path.display()))
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }

            // B. Transport & Global Timing (13 variants)
            V2Action::TogglePlay => {
                if self.studio.is_open() {
                    let was_playing =
                        self.studio.audio().is_some_and(|s| s.playing) || self.sync.play_pending;
                    let tick = self.studio.playhead_tick();
                    if was_playing {
                        self.auto_record.stop_transport(tick);
                        let flushed = self.studio.flush_auto_record(&mut self.auto_record);
                        self.record_applied_message(flushed.message);
                    }
                    let applied = self.studio.perform(AppAction::PlayStop, default_view_ctx());
                    if applied.message.is_none() {
                        self.sync.play_pending = !was_playing;
                        if !was_playing && self.studio.automation_write_enabled() {
                            self.auto_record.set_mode(AutoWriteMode::Touch);
                            self.auto_record.start_transport(tick);
                        }
                    }
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::Stop => {
                if self.studio.is_open() {
                    let tick = self.studio.playhead_tick();
                    self.auto_record.stop_transport(tick);
                    let flushed = self.studio.flush_auto_record(&mut self.auto_record);
                    self.record_applied_message(flushed.message);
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
                        self.record_notice("The discarded take is still being removed.");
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
                                    if let Err(err) = self.studio.start_recording(gen, track, route)
                                    {
                                        self.record_error(format!(
                                            "Recording did not start: {err}"
                                        ));
                                    }
                                } else {
                                    self.record_error("no audio input channels available");
                                }
                            }
                            RecordingInputChoices::NotBuilt => {
                                self.record_error(
                                    "audio input is not available in this audio mode",
                                );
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
                self.finish_active_gesture();
                let next = !self.studio.metronome_enabled();
                let applied = self.studio.set_metronome_enabled(next);
                self.record_applied_message(applied.message);
            }
            V2Action::ToggleAutomationArm => {
                self.finish_active_gesture();
                let next = !self.studio.automation_write_enabled();
                let applied = self.studio.set_automation_write_enabled(next);
                self.record_applied_message(applied.message);
                if next {
                    self.auto_record.set_mode(AutoWriteMode::Touch);
                    if self.studio.audio().is_some_and(|s| s.playing) {
                        self.auto_record
                            .start_transport(self.studio.playhead_tick());
                    }
                } else {
                    let tick = self.studio.playhead_tick();
                    self.auto_record.stop_transport(tick);
                    let flushed = self.studio.flush_auto_record(&mut self.auto_record);
                    self.record_applied_message(flushed.message);
                    self.auto_record.set_mode(AutoWriteMode::Read);
                }
            }
            V2Action::SetPlayheadTick(tick) => {
                self.finish_active_gesture();
                let t = if tick.is_finite() { tick.max(0.0) } else { 0.0 };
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
            V2Action::SetGroovePct { pct, phase } => {
                if !self.studio.is_open() {
                    return;
                }
                let mut flags = self.studio.studio_flags();
                flags.groove_pct = (*pct).min(100);
                let cmd = CoreCommand::SetProjectStudioFlags { flags };
                self.commit_grouped_gesture(ActiveGesture::GroovePct, *phase, cmd);
            }
            V2Action::SetTimeSignature { num, den } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                match Meter::new(*num, *den) {
                    Ok(meter) => {
                        let applied = self.studio.commit(CoreCommand::SetMeterMap {
                            meter_map: MeterMap::constant(meter),
                        });
                        self.record_applied_message(applied.message);
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::SetKeySignature(label) => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let parsed = match label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    None => None,
                    Some(raw) => match parse_key_signature_spec(raw) {
                        Some(spec) => Some(spec),
                        None => {
                            self.record_error(format!("unrecognized key signature: {raw}"));
                            return;
                        }
                    },
                };
                let applied = self.studio.set_key_signature(parsed);
                self.record_applied_message(applied.message);
            }
            V2Action::SetSnapDivision(div) => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let (_, cur_grid) = self.studio.snap_and_grid_labels();
                let grid = cur_grid.map(str::to_owned);
                let snap = (!div.trim().is_empty()).then(|| div.trim().to_owned());
                let applied = self.studio.set_snap_and_grid_labels(snap, grid);
                self.record_applied_message(applied.message);
            }
            V2Action::SetGridDivision(div) => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let (cur_snap, _) = self.studio.snap_and_grid_labels();
                let snap = cur_snap.map(str::to_owned);
                let grid = (!div.trim().is_empty()).then(|| div.trim().to_owned());
                let applied = self.studio.set_snap_and_grid_labels(snap, grid);
                self.record_applied_message(applied.message);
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

            // D. Tracks, Routing & Mixer (20 variants)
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
                    let next = (self.studio.armed_midi_track() != Some(TrackId(*id)))
                        .then_some(TrackId(*id));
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
                self.feed_auto_record_target(Target::Gain(TrackId(*track_id)), gain, *phase);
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
                self.feed_auto_record_target(Target::Pan(TrackId(*track_id)), pan, *phase);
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
            V2Action::AddSend {
                track_id,
                target_track_id,
            } => {
                self.finish_active_gesture();
                let applied = self
                    .studio
                    .add_send(TrackId(*track_id), target_track_id.map(TrackId));
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackInput {
                track_id,
                input_label,
            } => {
                self.finish_active_gesture();
                let tid = TrackId(*track_id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let mut io = self.studio.track_io(tid);
                io.input = parse_track_input_source(self.studio.project(), tid, input_label);
                let applied = self.studio.set_track_io(tid, io);
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackOutput {
                track_id,
                output_label,
            } => {
                self.finish_active_gesture();
                let tid = TrackId(*track_id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let mut io = self.studio.track_io(tid);
                io.output = parse_track_output_dest(self.studio.project(), tid, output_label);
                let applied = self.studio.set_track_io(tid, io);
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackColor {
                track_id,
                hue_index,
                custom_color,
            } => {
                self.finish_active_gesture();
                let applied =
                    self.studio
                        .set_track_hue(TrackId(*track_id), *hue_index, *custom_color);
                self.record_applied_message(applied.message);
            }
            V2Action::ToggleGroupFold(id) => {
                self.finish_active_gesture();
                let tid = TrackId(*id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let next = !self.studio.track_ui_meta(tid).folded;
                let applied = self.studio.set_track_folded(tid, next);
                self.record_applied_message(applied.message);
            }
            V2Action::ToggleTrackAutomation(id) => {
                self.finish_active_gesture();
                let tid = TrackId(*id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let next = !self.studio.track_ui_meta(tid).automation_open;
                let applied = self.studio.set_track_automation_open(tid, next);
                self.record_applied_message(applied.message);
            }
            V2Action::SelectTrackAutomationTarget { track_id, param } => {
                self.finish_active_gesture();
                let tid = TrackId(*track_id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let resolved = resolve_track_auto_target(&self.studio, tid, param);
                let applied_target = self.studio.set_track_automation_target(tid, resolved);
                self.record_applied_message(applied_target.message);
                let applied_open = self.studio.set_track_automation_open(tid, true);
                self.record_applied_message(applied_open.message);
            }
            V2Action::SetTrackAutoPoint {
                track_id,
                tick,
                value,
                phase,
            } => {
                self.apply_track_auto_point(
                    TrackId(*track_id),
                    ActiveGesture::TrackAuto {
                        track_id: *track_id,
                    },
                    *tick,
                    *value,
                    *phase,
                );
            }
            V2Action::ClearTrackClip(id) => {
                self.studio.clear_track_clip(TrackId(*id));
            }
            V2Action::ClearMasterClip => {
                self.studio.clear_master_clip();
            }
            V2Action::ToggleTrackDeviceBypass {
                track_id: _,
                device_id,
            } => {
                self.finish_active_gesture();
                if let Some(dev) = self.studio.project().device(DeviceId(*device_id)) {
                    let applied = self.studio.commit(CoreCommand::SetDeviceEnabled {
                        id: DeviceId(*device_id),
                        enabled: !dev.enabled,
                    });
                    self.record_applied_message(applied.message);
                }
            }

            // E. Clips, Arranger Ops & Comping (19 variants)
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
                let start = Tick((start_tick.round() as i64).clamp(0, MAX_TIME - 1));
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
            V2Action::CreateClip {
                track_id,
                start_tick,
                length_ticks,
            } => {
                self.finish_active_gesture();
                if !self.studio.is_open() || !start_tick.is_finite() || !length_ticks.is_finite() {
                    return;
                }
                let tid = self
                    .studio
                    .project()
                    .track(TrackId(*track_id))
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
                let Some(track) = tid else {
                    self.record_error("no track available to create clip");
                    return;
                };
                let start = Tick((start_tick.round() as i64).clamp(0, MAX_TIME - 1));
                let len = Tick(
                    (length_ticks.round() as i64).clamp(1, MAX_TIME.saturating_sub(start.0).max(1)),
                );
                match self.studio.create_note_clip(track, start, len) {
                    Ok(new_id) => {
                        self.select_clip_in_app(new_id.0);
                    }
                    Err(applied) => self.record_applied_message(applied.message),
                }
            }
            V2Action::SetClipColor {
                clip_id,
                custom_color,
            } => {
                self.finish_active_gesture();
                let applied = self.studio.set_clip_color(ClipId(*clip_id), *custom_color);
                self.record_applied_message(applied.message);
            }
            V2Action::SetClipProperties {
                clip_id,
                start_tick,
                length_ticks,
                source_offset_ticks,
                loop_enabled,
                loop_bars,
                gain_db,
                transpose,
                phase,
            } => {
                if !self.studio.is_open() {
                    return;
                }
                let cid = ClipId(*clip_id);
                let is_note_clip = self.studio.project().note_clip(cid).is_some();
                let is_audio_clip = self.studio.project().clips().contains_key(&cid);
                if !is_note_clip && !is_audio_clip {
                    return;
                }
                let bar_ticks = self.studio.bar_ticks().max(1);
                let start = start_tick
                    .filter(|v| v.is_finite())
                    .map(|v| Tick((v.round() as i64).clamp(0, MAX_TIME - 1)));
                let length = length_ticks
                    .filter(|v| v.is_finite())
                    .map(|v| Tick((v.round() as i64).clamp(1, MAX_TIME)));
                let loop_length_ticks =
                    loop_bars.filter(|v| v.is_finite() && *v > 0.0).map(|bars| {
                        Some(
                            ((f64::from(bars) * bar_ticks as f64).round() as i64)
                                .clamp(1, MAX_TIME),
                        )
                    });
                let gain = gain_db.filter(|v| v.is_finite());

                let mut note_clip_target_pitch = None;
                let pitch_semitones = if let Some(target_st) = *transpose {
                    let clamped_st = (target_st as f32)
                        .clamp(CLIP_PITCH_MIN_SEMITONES, CLIP_PITCH_MAX_SEMITONES);
                    if is_note_clip {
                        let prev_st =
                            self.studio.clip_mix_props(cid).pitch_semitones.round() as i32;
                        let delta = (clamped_st.round() as i32) - prev_st;
                        note_clip_target_pitch = Some(clamped_st);
                        (delta != 0).then_some(delta as f32)
                    } else {
                        Some(clamped_st)
                    }
                } else {
                    None
                };

                let patch = ClipPropertyPatch {
                    start,
                    length,
                    source_offset: *source_offset_ticks,
                    loop_enabled: *loop_enabled,
                    loop_length_ticks,
                    gain_db: gain,
                    pitch_semitones,
                    color: None,
                };
                self.run_grouped_gesture(
                    ActiveGesture::ClipProperties(*clip_id),
                    *phase,
                    move |studio| {
                        let applied = studio.set_clip_properties(&[cid], patch);
                        if applied.message.is_some() {
                            return applied;
                        }
                        if let Some(target_pitch) = note_clip_target_pitch {
                            let mut mix = studio.clip_mix_props(cid);
                            if (mix.pitch_semitones - target_pitch).abs() > 1e-4 {
                                mix.pitch_semitones = target_pitch;
                                let mix_applied = studio.commit(CoreCommand::SetClipMixProps {
                                    clip: cid,
                                    props: (!mix.is_default()).then_some(mix),
                                });
                                if mix_applied.message.is_some() || mix_applied.changed {
                                    return mix_applied;
                                }
                            }
                        }
                        applied
                    },
                );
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
            V2Action::ConsolidateSelectedClips => {
                self.finish_active_gesture();
                let clips = self.selected_or_track_clip_ids();
                if clips.is_empty() {
                    self.record_error("no clip selected to consolidate");
                    return;
                }
                let applied = self.studio.consolidate_clips(&clips, None);
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.iter().find(|&&id| {
                        self.studio.project().clips().contains_key(&ClipId(id))
                            || self.studio.project().note_clip(ClipId(id)).is_some()
                    }) {
                        self.select_clip_in_app(new_id);
                    }
                }
                self.record_applied_message(applied.message);
            }
            V2Action::QuantizeSelection => {
                self.finish_active_gesture();
                let clips = self.selected_or_track_clip_ids();
                if clips.is_empty() {
                    return;
                }
                let grid_ticks =
                    snap_label_to_ticks(&self.workbench.vm.snap_label, self.studio.bar_ticks());
                let groove = self.studio.groove_pct();
                let applied = self
                    .studio
                    .quantize_selection(&clips, grid_ticks, Some(groove));
                self.record_applied_message(applied.message);
            }
            V2Action::BounceSelectionOrTrack => {
                self.finish_active_gesture();
                let cid = ClipId(self.workbench.vm.selected_clip_id);
                let (tid, start, end) = if let Some(&ac) = self.studio.project().clips().get(&cid) {
                    let end = self
                        .studio
                        .project()
                        .clip_end(cid)
                        .unwrap_or_else(|| Tick(ac.start.0 + self.studio.bar_ticks().max(960)));
                    (ac.track, ac.start, end)
                } else if let Some(nc) = self.studio.project().note_clip(cid) {
                    (
                        nc.track,
                        nc.start,
                        Tick(nc.start.0.saturating_add(nc.length.0)),
                    )
                } else {
                    let tid = TrackId(self.workbench.vm.selected_track_id);
                    let (start, end) = comp_or_track_range(&self.studio, tid);
                    (tid, start, end)
                };
                match self.studio.bounce_range_in_place(
                    tid,
                    start,
                    end,
                    BounceTarget::NewAudioTrack { name: None },
                    FreezeOptions::default(),
                ) {
                    Ok(report) => {
                        self.select_clip_in_app(report.clip_id.0);
                        self.record_notice(format!("Bounced to {}", report.rel_path));
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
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
                            peek_id, target, [0.0; 4],
                        )));
                }
            }
            V2Action::FlattenComp => {
                self.finish_active_gesture();
                let tid = TrackId(self.workbench.vm.selected_track_id);
                let xfade_ms = self.studio.comp_settings().crossfade_ms;
                let crossfade_ticks = ((f64::from(xfade_ms) / 1000.0)
                    * (self.workbench.vm.bpm.max(20.0) / 60.0)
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
                match self.studio.bounce_range_in_place(
                    tid,
                    start,
                    end,
                    BounceTarget::NewAudioTrack { name: None },
                    FreezeOptions::default(),
                ) {
                    Ok(report) => {
                        self.select_clip_in_app(report.clip_id.0);
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::SwipeCompRange {
                track_id,
                lane_index,
                start_tick,
                end_tick,
            } => {
                self.finish_active_gesture();
                if !start_tick.is_finite() || !end_tick.is_finite() {
                    return;
                }
                let a = (start_tick.round() as i64).clamp(0, MAX_TIME - 1);
                let b = (end_tick.round() as i64).clamp(0, MAX_TIME);
                let lo = a.min(b).clamp(0, MAX_TIME - 1);
                let hi = a.max(b).clamp(lo + 1, MAX_TIME);
                let tid = TrackId(*track_id);
                if let Err(err) = self
                    .studio
                    .swipe_comp_range(tid, *lane_index, Tick(lo), Tick(hi))
                {
                    self.record_error(err.to_string());
                }
            }
            V2Action::AuditionTakeLane {
                track_id,
                lane_index,
            } => {
                self.studio
                    .set_audition_take_lane(TrackId(*track_id), *lane_index);
            }
            V2Action::SetCompSettings {
                crossfade_ms,
                curve,
                zero_cross,
                auto_xfade,
                hide_unused,
            } => {
                self.finish_active_gesture();
                let settings = CompSettings {
                    crossfade_ms: if crossfade_ms.is_finite() {
                        *crossfade_ms
                    } else {
                        12.0
                    },
                    curve: match curve {
                        CrossfadeCurve::Linear => -0.5,
                        CrossfadeCurve::EqualPower => 0.0,
                    },
                    zero_cross: *zero_cross,
                    auto_xfade: *auto_xfade,
                    hide_unused: *hide_unused,
                };
                let applied = self.studio.set_comp_settings(settings);
                self.record_applied_message(applied.message);
            }
            V2Action::SetCompClipFades {
                clip_id,
                gain_db,
                fade_in_ticks,
                fade_out_ticks,
                phase,
            } => {
                if !self.studio.is_open()
                    || !gain_db.is_finite()
                    || !fade_in_ticks.is_finite()
                    || !fade_out_ticks.is_finite()
                {
                    return;
                }
                let resolved_cid = if *clip_id != 0
                    && (self
                        .studio
                        .project()
                        .clips()
                        .contains_key(&ClipId(*clip_id))
                        || self.studio.project().note_clip(ClipId(*clip_id)).is_some())
                {
                    Some(ClipId(*clip_id))
                } else {
                    let tid = TrackId(self.workbench.vm.selected_track_id);
                    self.studio
                        .take_lanes(tid)
                        .into_iter()
                        .find_map(|lane| lane.source_clip)
                        .or_else(|| {
                            let sel = ClipId(self.workbench.vm.selected_clip_id);
                            (sel.0 != 0
                                && (self.studio.project().clips().contains_key(&sel)
                                    || self.studio.project().note_clip(sel).is_some()))
                            .then_some(sel)
                        })
                };
                let Some(cid) = resolved_cid else {
                    return;
                };
                let mut mix = self.studio.clip_mix_props(cid);
                mix.gain_db = gain_db.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
                mix.fade_in_ticks = Tick(fade_in_ticks.round().clamp(0.0, MAX_TIME as f64) as i64);
                mix.fade_out_ticks =
                    Tick(fade_out_ticks.round().clamp(0.0, MAX_TIME as f64) as i64);
                let cmd = CoreCommand::SetClipMixProps {
                    clip: cid,
                    props: (!mix.is_default()).then_some(mix),
                };
                self.commit_grouped_gesture(ActiveGesture::CompClipFades(cid.0), *phase, cmd);
            }

            // F. Piano Roll Notes & Expression (8 variants)
            V2Action::AddNote {
                clip_id,
                start_tick,
                length_ticks,
                key,
                velocity,
            } => {
                self.finish_active_gesture();
                if self.studio.project().note_clip(ClipId(*clip_id)).is_none() {
                    return;
                }
                let note = NewNote {
                    start: Tick((*start_tick).clamp(0, MAX_TIME - 1)),
                    length: Tick((*length_ticks).clamp(1, MAX_TIME)),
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
                    start: Tick((*start_tick).clamp(0, MAX_TIME - 1)),
                    length: Tick((*length_ticks).clamp(1, MAX_TIME)),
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
            V2Action::SetNoteExpression {
                clip_id,
                note_id,
                lane,
                value,
                phase,
            } => {
                if !value.is_finite() {
                    return;
                }
                let Some(existing) = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .and_then(|nc| nc.notes().iter().find(|n| n.id == NoteId(*note_id)))
                    .copied()
                else {
                    return;
                };
                let tag = ActiveGesture::NoteExpression {
                    clip_id: *clip_id,
                    note_id: *note_id,
                    lane: *lane,
                };
                if *lane == ExprLaneKind::Velocity {
                    let updated = Note {
                        velocity: (value.round() as i32).clamp(1, 127) as u8,
                        ..existing
                    };
                    let cmd = CoreCommand::EditNotes {
                        clip: ClipId(*clip_id),
                        notes: vec![updated],
                    };
                    self.commit_grouped_gesture(tag, *phase, cmd);
                    return;
                }
                let mut expr = self.studio.note_expression(existing.id);
                let note_len = existing.length.0.max(1);
                let vm_curve = (self.workbench.vm.expr_lane == *lane)
                    .then(|| {
                        self.workbench
                            .vm
                            .midi_notes
                            .iter()
                            .find(|n| n.id == *note_id && n.mpe_curve.len() >= 2)
                            .map(|n| n.mpe_curve.clone())
                    })
                    .flatten();
                match lane {
                    ExprLaneKind::Velocity => unreachable!(),
                    ExprLaneKind::Chance => {
                        expr.chance = value.clamp(0.0, 1.0);
                    }
                    ExprLaneKind::Gain => {
                        expr.gain_db = value.clamp(NOTE_GAIN_MIN_DB, NOTE_GAIN_MAX_DB);
                    }
                    ExprLaneKind::Pan => {
                        expr.pan = value.clamp(-1.0, 1.0);
                    }
                    ExprLaneKind::Timbre => {
                        let v = value.clamp(0.0, 1.0);
                        expr.timbre = v;
                        expr.timbre_envelope =
                            build_mpe_envelope(vm_curve.as_deref(), note_len, v, |norm| {
                                norm.clamp(0.0, 1.0)
                            });
                    }
                    ExprLaneKind::Pressure => {
                        let v = value.clamp(0.0, 1.0);
                        expr.pressure = v;
                        expr.pressure_envelope =
                            build_mpe_envelope(vm_curve.as_deref(), note_len, v, |norm| {
                                norm.clamp(0.0, 1.0)
                            });
                    }
                    ExprLaneKind::Pitch => {
                        let v = value.clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS);
                        expr.pitch_bend_cents = v;
                        expr.pitch_envelope =
                            build_mpe_envelope(vm_curve.as_deref(), note_len, v, |norm| {
                                ((norm.clamp(0.0, 1.0) * 2.0 - 1.0)
                                    * purloom_features::piano_roll::EXPR_PITCH_MAX_CENTS)
                                    .clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS)
                            });
                    }
                }
                let sanitized = expr.sanitized();
                let cmd = CoreCommand::SetNoteExpression {
                    note: existing.id,
                    expression: (!sanitized.is_default()).then_some(sanitized),
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::SetPianoRollAutoPoint {
                clip_id,
                tick,
                value,
                phase,
            } => {
                let tid = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .map(|nc| nc.track)
                    .or_else(|| {
                        self.studio
                            .project()
                            .clips()
                            .get(&ClipId(*clip_id))
                            .map(|c| c.track)
                    })
                    .unwrap_or(TrackId(self.workbench.vm.selected_track_id));
                self.apply_track_auto_point(
                    tid,
                    ActiveGesture::PianoRollAuto { clip_id: *clip_id },
                    *tick,
                    *value,
                    *phase,
                );
            }
            V2Action::QuantizeNotes { clip_id } => {
                self.finish_active_gesture();
                let cid = if *clip_id != 0 {
                    ClipId(*clip_id)
                } else {
                    ClipId(self.workbench.vm.selected_clip_id)
                };
                if cid.0 == 0 || self.studio.project().note_clip(cid).is_none() {
                    return;
                }
                let grid_ticks =
                    snap_label_to_ticks(&self.workbench.vm.snap_label, self.studio.bar_ticks());
                let swing = (self.studio.groove_pct() as f32) / 100.0;
                let selected: BTreeSet<NoteId> = self
                    .workbench
                    .vm
                    .midi_notes
                    .iter()
                    .filter(|n| n.selected)
                    .map(|n| NoteId(n.id))
                    .collect();
                let sel_opt = (!selected.is_empty()).then_some(&selected);
                let applied = self
                    .studio
                    .quantize_notes_selected(cid, sel_opt, grid_ticks, swing, 1.0);
                self.record_applied_message(applied.message);
            }
            V2Action::ToggleScaleLock(enabled) => {
                self.workbench.vm.pr_scale_lock = *enabled;
                if *enabled && self.studio.is_open() && self.studio.key_signature().is_none() {
                    let detected = self
                        .studio
                        .detect_clip_key_signature(ClipId(self.workbench.vm.selected_clip_id))
                        .unwrap_or(KeySignatureSpec {
                            root_pitch_class: 0,
                            scale_code: 0,
                        });
                    let applied = self.studio.set_key_signature(Some(detected));
                    self.record_applied_message(applied.message);
                }
            }

            // G. Devices, Presets & Parameters (7 variants)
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
                                peek_id, target, [0.0; 4],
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
                let dev_id = DeviceId(*device_id);
                let norm = f64::from(value.clamp(0.0, 1.0));
                let resolved_key = if !param_key.is_empty() {
                    ParamKey::new(param_key).ok()
                } else {
                    self.sync.param_key_for(*device_id, *param_id).cloned()
                };
                if let Some(key) = resolved_key {
                    let addr = Addr {
                        device: dev_id,
                        key: key.clone(),
                    };
                    if self.studio.device_param_value(&addr).is_some() {
                        let tag = ActiveGesture::DeviceParam {
                            device: dev_id,
                            key: key.clone(),
                        };
                        let ui_phase = self.map_editor_control_phase(tag, *phase);
                        let applied = self.studio.edit_device_param(addr.clone(), ui_phase, norm);
                        self.record_applied_message(applied.message);
                        self.feed_auto_record_target(Target::Param(addr), norm as f32, *phase);
                        return;
                    }
                    let key_str = key.as_str().to_owned();
                    let tag = ActiveGesture::DeviceParam {
                        device: dev_id,
                        key,
                    };
                    self.run_grouped_gesture(tag, *phase, move |studio| {
                        studio.set_device_param_by_key(dev_id, &key_str, norm as f32)
                    });
                } else if !param_key.is_empty() {
                    let key_str = param_key.clone();
                    let tag = ActiveGesture::DeviceModRoute {
                        device: dev_id,
                        key: key_str.clone(),
                    };
                    self.run_grouped_gesture(tag, *phase, move |studio| {
                        studio.set_device_param_by_key(dev_id, &key_str, norm as f32)
                    });
                }
            }
            V2Action::SetDeviceParamModRange {
                device_id,
                param_id,
                param_key,
                mod_range,
                phase,
            } => {
                self.apply_device_mod_range(
                    DeviceId(*device_id),
                    *param_id,
                    param_key,
                    *mod_range,
                    *phase,
                );
            }
            V2Action::LoadDevicePreset {
                track_id,
                device_id,
                preset_name,
            } => {
                self.finish_active_gesture();
                let dev_id = DeviceId(*device_id);
                let tid = self
                    .studio
                    .project()
                    .track(TrackId(*track_id))
                    .filter(|t| t.devices.iter().any(|d| d.id == dev_id))
                    .map(|t| t.id)
                    .or_else(|| {
                        self.studio
                            .project()
                            .tracks()
                            .iter()
                            .find(|t| t.devices.iter().any(|d| d.id == dev_id))
                            .map(|t| t.id)
                    });
                let Some(track) = tid else {
                    return;
                };
                let presets = self.studio.list_device_presets(dev_id);
                let target_preset = presets.iter().find(|p| p.name == *preset_name).or_else(|| {
                    presets
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(preset_name))
                });
                let Some(preset_ref) = target_preset else {
                    self.record_error(format!(
                        "preset '{preset_name}' not found for device {}",
                        dev_id.0
                    ));
                    return;
                };
                let applied = self
                    .studio
                    .load_device_preset_ref(track, dev_id, preset_ref);
                self.record_applied_message(applied.message);
            }

            // H. Browser, Search & Assistant (5 variants)
            V2Action::SetBrowserQuery(q) => {
                self.workbench.vm.browser_query = q.clone();
                self.workbench.vm.browser_scroll_y = 0.0;
            }
            V2Action::SetBrowserCategory(cat) => {
                self.workbench.vm.browser_category = *cat;
                self.workbench.vm.browser_scroll_y = 0.0;
            }
            V2Action::TriggerBrowserItem(item_id) => {
                self.insert_browser_item(*item_id, None, None, true);
            }
            V2Action::InsertBrowserItemAt {
                item_id,
                track_id,
                tick,
            } => {
                let target_track = (*track_id != 0).then_some(TrackId(*track_id));
                let target_tick = tick
                    .is_finite()
                    .then(|| Tick((tick.round() as i64).clamp(0, MAX_TIME - 1)));
                self.insert_browser_item(*item_id, target_track, target_tick, false);
            }
            V2Action::RunAssistantPrompt(prompt) => {
                self.run_assistant_prompt(prompt);
            }

            // I. View, Theme, Audio Settings & Window Controls (7 variants)
            V2Action::SetTheme(theme) => {
                self.workbench.set_theme(*theme);
            }
            V2Action::SetViewMode(mode) => {
                self.workbench.set_view_mode(*mode);
            }
            V2Action::SetAudioSampleRate(sr) => {
                let clamped = (*sr).clamp(22_050, 384_000);
                self.preferred_sample_rate = Some(clamped);
                self.workbench.vm.audio_summary.sample_rate = clamped;
                if let Some(buf) = self.workbench.vm.buffer_frames {
                    let lat = (buf as f32 / clamped as f32) * 1000.0;
                    self.workbench.vm.latency_ms = lat;
                    self.workbench.vm.audio_summary.latency_ms = lat;
                }
            }
            V2Action::SetAudioBufferSize(buf) => {
                let clamped = (*buf).clamp(32, 4_096);
                self.preferred_buffer_size = Some(clamped);
                self.workbench.vm.buffer_frames = Some(clamped);
                self.workbench.vm.audio_summary.buffer_size = clamped;
                let sr = self
                    .preferred_sample_rate
                    .unwrap_or(self.workbench.vm.audio_summary.sample_rate.max(44_100));
                let lat = (clamped as f32 / sr as f32) * 1000.0;
                self.workbench.vm.latency_ms = lat;
                self.workbench.vm.audio_summary.latency_ms = lat;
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

    fn selected_or_track_clip_ids(&self) -> Vec<ClipId> {
        let mut set = BTreeSet::new();
        let sel = self.studio.editor().selection();
        for &cid in &sel.clips {
            if self.studio.project().clips().contains_key(&cid) {
                set.insert(cid);
            }
        }
        for &cid in &sel.note_clips {
            if self.studio.project().note_clip(cid).is_some() {
                set.insert(cid);
            }
        }
        if self.workbench.vm.selected_clip_id != 0 {
            let cid = ClipId(self.workbench.vm.selected_clip_id);
            if self.studio.project().clips().contains_key(&cid)
                || self.studio.project().note_clip(cid).is_some()
            {
                set.insert(cid);
            }
        }
        if set.is_empty() && self.workbench.vm.selected_track_id != 0 {
            let tid = TrackId(self.workbench.vm.selected_track_id);
            for (&cid, clip) in self.studio.project().clips() {
                if clip.track == tid {
                    set.insert(cid);
                }
            }
            for (&cid, nc) in self.studio.project().note_clips() {
                if nc.track == tid {
                    set.insert(cid);
                }
            }
        }
        set.into_iter().collect()
    }

    fn apply_track_auto_point(
        &mut self,
        track_id: TrackId,
        tag: ActiveGesture,
        tick: f64,
        value: f32,
        phase: ControlPhase,
    ) {
        if !self.studio.is_open()
            || !tick.is_finite()
            || !value.is_finite()
            || self.studio.project().track(track_id).is_none()
        {
            return;
        }
        let target = self
            .studio
            .track_ui_meta(track_id)
            .active_automation_target
            .or_else(|| {
                self.workbench
                    .vm
                    .tracks
                    .iter()
                    .find(|t| t.id == track_id.0 && !t.auto_label.is_empty())
                    .and_then(|t| resolve_track_auto_target(&self.studio, track_id, &t.auto_label))
            })
            .unwrap_or(Target::Gain(track_id));
        let clamped_val = match &target {
            Target::Gain(_) => f64::from(value.clamp(0.0, purloom_core::MAX_GAIN)),
            Target::Pan(_) => f64::from(value.clamp(-1.0, 1.0)),
            Target::Param(_) => f64::from(value.clamp(0.0, 1.0)),
        };
        let point = LanePoint {
            tick: Tick((tick.round() as i64).clamp(0, MAX_TIME - 1)),
            value: clamped_val,
            shape: Shape::Linear,
        };
        self.run_grouped_gesture(tag, phase, move |studio| {
            studio.set_automation_point(target, point)
        });
    }

    fn apply_device_mod_range(
        &mut self,
        device_id: DeviceId,
        param_id: u64,
        param_key: &str,
        mod_range: Option<f32>,
        phase: ControlPhase,
    ) {
        if !self.studio.is_open() {
            return;
        }
        let key_str = if !param_key.is_empty() {
            param_key.to_owned()
        } else if let Some(k) = self.sync.param_key_for(device_id.0, param_id) {
            k.as_str().to_owned()
        } else {
            return;
        };
        let depth = mod_range
            .filter(|v| v.is_finite() && v.abs() > 1e-4)
            .map(|v| v.clamp(-1.0, 1.0));

        let resolved_leaf = ParamKey::new(&key_str)
            .ok()
            .and_then(|k| {
                self.studio.project().resolve(&Addr {
                    device: device_id,
                    key: k,
                })
            })
            .or_else(|| {
                self.studio.device_rich_spec(device_id).and_then(|spec| {
                    spec.params
                        .into_iter()
                        .find(|p| p.key == key_str)
                        .and_then(|p| {
                            ParamKey::new(&p.target_key).ok().map(|k| Addr {
                                device: p.target_device,
                                key: k,
                            })
                        })
                })
            });

        let existing_wires: Vec<purloom_core::WireId> = if let Some(leaf) = &resolved_leaf {
            self.studio
                .device_mod_routes(device_id)
                .into_iter()
                .filter(|r| r.target_device == leaf.device && r.target_key == leaf.key.as_str())
                .map(|r| r.wire_id)
                .collect()
        } else {
            Vec::new()
        };

        let tag = ActiveGesture::DeviceModRoute {
            device: device_id,
            key: key_str.clone(),
        };

        match depth {
            None => {
                self.param_mod_overrides.remove(&(device_id.0, key_str));
                if !existing_wires.is_empty() {
                    let cmd = if existing_wires.len() == 1 {
                        CoreCommand::Disconnect {
                            id: existing_wires[0],
                        }
                    } else {
                        CoreCommand::Batch(
                            existing_wires
                                .into_iter()
                                .map(|id| CoreCommand::Disconnect { id })
                                .collect(),
                        )
                    };
                    self.commit_grouped_gesture(tag, phase, cmd);
                }
            }
            Some(amount) => {
                if let Some(&wire_id) = existing_wires.first() {
                    self.param_mod_overrides.remove(&(device_id.0, key_str));
                    self.commit_grouped_gesture(
                        tag,
                        phase,
                        CoreCommand::SetWireAmount {
                            id: wire_id,
                            amount: f64::from(amount),
                        },
                    );
                    return;
                }
                if let Some(leaf) = resolved_leaf {
                    if let Some((src_node, src_key)) =
                        find_suite_modulator_source(self.studio.project(), device_id, leaf.device)
                    {
                        let cmd = CoreCommand::Connect {
                            owner: device_id,
                            from: End {
                                node: Some(src_node),
                                key: src_key,
                            },
                            to: End {
                                node: Some(leaf.device),
                                key: leaf.key,
                            },
                            amount: f64::from(amount),
                        };
                        let before_rev = self.studio.revision();
                        self.commit_grouped_gesture(tag, phase, cmd);
                        if self.studio.revision() != before_rev {
                            self.param_mod_overrides.remove(&(device_id.0, key_str));
                            return;
                        }
                    }
                }
                self.param_mod_overrides
                    .insert((device_id.0, key_str), amount);
            }
        }
    }

    fn insert_browser_item(
        &mut self,
        item_id: u64,
        track_override: Option<TrackId>,
        tick_override: Option<Tick>,
        allow_clip_select: bool,
    ) {
        self.finish_active_gesture();
        if allow_clip_select {
            if let Some(&cid) = self.sync.browser_clip_targets.get(&item_id) {
                self.select_clip_in_app(cid);
                if self.studio.audio().is_some() {
                    if let Some(clip) = self.studio.project().clips().get(&ClipId(cid)) {
                        let asset = clip.asset;
                        let _ = self.studio.preview_asset(asset);
                    }
                }
                return;
            }
        }

        let catalog_target = self.sync.browser_catalog_target(item_id).cloned();
        if let Some(CatalogEntryId::ProjectFile(ref path)) = catalog_target {
            let folder = if path.is_dir() {
                path.clone()
            } else {
                path.parent().unwrap_or(path).to_path_buf()
            };
            self.apply_action(&V2Action::OpenProject {
                folder: Some(folder),
            });
            return;
        }

        let target_track = track_override
            .and_then(|tid| self.studio.project().track(tid))
            .filter(|t| t.kind != TrackKind::Master)
            .map(|t| t.id)
            .or_else(|| {
                self.studio
                    .project()
                    .track(TrackId(self.workbench.vm.selected_track_id))
                    .filter(|t| t.kind != TrackKind::Master)
                    .map(|t| t.id)
            })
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
        let at = tick_override.unwrap_or_else(|| self.studio.playhead_tick());

        let applied = if let Some(cat_id) = catalog_target {
            if self.studio.audio().is_some() {
                match &cat_id {
                    CatalogEntryId::ProjectAsset(aid) => {
                        let _ = self.studio.preview_asset(*aid);
                    }
                    CatalogEntryId::SampleFile(path) => {
                        let _ = self.studio.preview_file(path);
                    }
                    _ => {}
                }
            }
            self.studio.insert_catalog_entry(&cat_id, track, at)
        } else if let Some(browser_id) = self.sync.browser_target(item_id).cloned() {
            if self.studio.audio().is_some() {
                if let BrowserId::Asset(aid) = &browser_id {
                    let _ = self.studio.preview_asset(*aid);
                }
            }
            self.studio.insert_browser_entry(&browser_id, track, at)
        } else {
            return;
        };

        if applied.changed {
            self.workbench.vm.selected_track_id = track.0;
            if let Some(&new_id) = applied.changes.created.first() {
                if self.studio.project().device(DeviceId(new_id)).is_some() {
                    self.workbench.vm.selected_device_id = new_id;
                } else if self.studio.project().clips().contains_key(&ClipId(new_id))
                    || self.studio.project().note_clip(ClipId(new_id)).is_some()
                {
                    self.workbench.vm.selected_clip_id = new_id;
                }
            }
        }
        self.record_applied_message(applied.message);
    }

    fn sync_browser_audition(&mut self) {
        let hint = self.workbench.workspace.hover_hint.clone();
        if hint == self.last_audition_hint {
            return;
        }
        self.last_audition_hint = hint.clone();
        let Some(text) = hint else {
            return;
        };
        if text.starts_with("停止试听") {
            self.studio.stop_preview();
            return;
        }
        if !text.starts_with("试听 ›") || self.studio.audio().is_none() {
            return;
        }
        let Some(item_id) = self
            .workbench
            .vm
            .browser_items
            .iter()
            .find(|i| i.selected)
            .map(|i| i.id)
        else {
            return;
        };
        if let Some(&cid) = self.sync.browser_clip_targets.get(&item_id) {
            if let Some(clip) = self.studio.project().clips().get(&ClipId(cid)) {
                let asset = clip.asset;
                let _ = self.studio.preview_asset(asset);
            }
            return;
        }
        if let Some(cat_id) = self.sync.browser_catalog_target(item_id).cloned() {
            match cat_id {
                CatalogEntryId::ProjectAsset(aid) => {
                    let _ = self.studio.preview_asset(aid);
                }
                CatalogEntryId::SampleFile(path) => {
                    let _ = self.studio.preview_file(&path);
                }
                _ => {}
            }
        } else if let Some(BrowserId::Asset(aid)) = self.sync.browser_target(item_id).cloned() {
            let _ = self.studio.preview_asset(aid);
        }
    }

    fn run_assistant_prompt(&mut self, prompt: &str) {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        let project = self.studio.project();
        let tracks = project.tracks();
        let track_count = tracks.len();
        let clip_count = project.clips().len() + project.note_clips().len();
        let meter = self.studio.master_meter();
        let selected_tid = TrackId(self.workbench.vm.selected_track_id);
        let selected_track_name = project
            .track(selected_tid)
            .map(|t| t.name.as_str())
            .unwrap_or("None");
        let devices = self.studio.track_devices_rich(selected_tid);
        let frozen = self.studio.is_track_frozen(selected_tid);
        let chords = self
            .studio
            .detect_clip_chords(ClipId(self.workbench.vm.selected_clip_id));
        let key_sig = self
            .studio
            .key_signature()
            .or_else(|| {
                self.studio
                    .detect_clip_key_signature(ClipId(self.workbench.vm.selected_clip_id))
            })
            .map(format_key_signature_spec)
            .unwrap_or_else(|| "Unset".to_owned());
        let pdc_ms = self.sync.total_pdc_latency_ms();
        let lower = trimmed.to_lowercase();

        let response = if lower.contains("chord")
            || lower.contains("harmony")
            || lower.contains("和弦")
            || lower.contains("调")
        {
            if chords.is_empty() {
                format!(
                    "Key: {key_sig} · No chord progression detected in selected clip on '{selected_track_name}'."
                )
            } else {
                let seq: Vec<&str> = chords.iter().map(|c| c.label.as_str()).take(8).collect();
                format!("Key: {key_sig} · Detected chords: {}", seq.join(" → "))
            }
        } else if lower.contains("mix")
            || lower.contains("loud")
            || lower.contains("lufs")
            || lower.contains("clip")
            || lower.contains("混音")
            || lower.contains("响度")
        {
            let clip_warn = if meter.clip_l || meter.clip_r {
                "CLIPPING — lower master or hot bus"
            } else {
                "headroom OK"
            };
            format!(
                "Master: {:.1} LUFS (short {:.1}, peak {:.1} dBTP, {clip_warn}) · PDC {:.1} ms across {track_count} tracks.",
                meter.integrated_lufs, meter.short_term_lufs, meter.true_peak_dbtp, pdc_ms
            )
        } else if lower.contains("cpu")
            || lower.contains("freeze")
            || lower.contains("latency")
            || lower.contains("冻结")
            || lower.contains("延迟")
        {
            let frozen_label = if frozen { "frozen" } else { "live" };
            format!(
                "Track '{selected_track_name}' ({frozen_label}, {} devices) · Total PDC {:.1} ms ({} samples) · CPU {:.1}%.",
                devices.len(),
                pdc_ms,
                self.sync.total_pdc_latency_frames(),
                self.workbench.vm.cpu_pct
            )
        } else {
            let dev_names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).take(4).collect();
            let chain = if dev_names.is_empty() {
                "empty chain".to_owned()
            } else {
                dev_names.join(" → ")
            };
            format!(
                "Project: {:.1} BPM {}/{}, key {key_sig}, groove {}%, {track_count} tracks, {clip_count} clips. Selected '{selected_track_name}' ({chain}), PDC {:.1} ms.",
                self.workbench.vm.bpm,
                self.workbench.vm.meter_num,
                self.workbench.vm.meter_den,
                self.studio.groove_pct(),
                pdc_ms
            )
        };
        self.workbench.vm.assistant_prompt = trimmed.to_owned();
        self.workbench.vm.assistant_response = response;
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
            controller: V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default())),
        })
    }

    pub fn open_folder(folder: &Path, services: Services) -> Result<Self, String> {
        let studio = Studio::open_folder(folder, services).map_err(|e| e.to_string())?;
        Ok(Self {
            controller: V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default())),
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
        10.0_f32.powf(db / 20.0).clamp(0.0, purloom_core::MAX_GAIN)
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

fn parse_key_signature_spec(raw: &str) -> Option<KeySignatureSpec> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let mut parts = s.split_whitespace();
    let head = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    let (root_str, mut scale_hint) = if head.len() >= 2
        && (head.as_bytes()[1] == b'#'
            || head.as_bytes()[1] == b'b'
            || head.chars().nth(1) == Some('♯')
            || head.chars().nth(1) == Some('♭'))
    {
        let idx = head.char_indices().nth(2).map_or(head.len(), |(i, _)| i);
        (&head[..idx], head[idx..].trim().to_owned())
    } else {
        let idx = head.char_indices().nth(1).map_or(head.len(), |(i, _)| i);
        (&head[..idx], head[idx..].trim().to_owned())
    };
    if !rest.is_empty() {
        if !scale_hint.is_empty() {
            scale_hint.push(' ');
        }
        scale_hint.push_str(&rest.join(" "));
    }
    let norm_root = root_str.replace('♯', "#").replace('♭', "b");
    let root_pitch_class = match norm_root.as_str() {
        "C" | "B#" => 0,
        "C#" | "Db" => 1,
        "D" => 2,
        "D#" | "Eb" => 3,
        "E" | "Fb" => 4,
        "F" | "E#" => 5,
        "F#" | "Gb" => 6,
        "G" => 7,
        "G#" | "Ab" => 8,
        "A" => 9,
        "A#" | "Bb" => 10,
        "B" | "Cb" => 11,
        _ => return None,
    };
    let lower = scale_hint.trim().to_lowercase();
    let scale_code = match lower.as_str() {
        "" | "maj" | "major" | "ionian" | "大调" => 0,
        "m" | "min" | "minor" | "natural minor" | "aeolian" | "小调" => 1,
        "harmonic minor" | "harm minor" => 2,
        "dorian" => 3,
        "pentatonic major" | "major pentatonic" => 4,
        "pentatonic minor" | "minor pentatonic" => 5,
        "blues" => 6,
        "chromatic" => 7,
        _ if lower.starts_with("min") || lower.starts_with('m') => 1,
        _ if lower.starts_with("maj") => 0,
        _ => 0,
    };
    Some(KeySignatureSpec {
        root_pitch_class,
        scale_code,
    })
}

fn format_key_signature_spec(spec: KeySignatureSpec) -> String {
    const ROOTS: [&str; 12] = [
        "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
    ];
    let root = ROOTS[usize::from(spec.root_pitch_class % 12)];
    let scale = match spec.scale_code {
        0 => "Major",
        1 => "Minor",
        2 => "Harmonic Minor",
        3 => "Dorian",
        4 => "Pentatonic Major",
        5 => "Pentatonic Minor",
        6 => "Blues",
        7 => "Chromatic",
        _ => "Major",
    };
    format!("{root} {scale}")
}

fn parse_track_input_source(
    project: &purloom_core::Project,
    track_id: TrackId,
    label: &str,
) -> TrackInputSource {
    let trimmed = label.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty() || trimmed.contains("无输入") || lower == "none" || lower == "no input"
    {
        return TrackInputSource::None;
    }
    if trimmed.contains("立体声") || lower.contains("stereo") || lower.contains("in 1") {
        return TrackInputSource::StereoAudio { pair: 0 };
    }
    if trimmed.contains("单声道") || lower.contains("mono") {
        return TrackInputSource::MonoAudio { channel: 0 };
    }
    if lower.contains("midi") {
        let ch = trimmed
            .split(|c: char| !c.is_ascii_digit())
            .find_map(|tok| tok.parse::<u8>().ok())
            .filter(|&c| (1..=16).contains(&c));
        return TrackInputSource::AllMidi { channel: ch };
    }
    if let Some(src) = project
        .tracks()
        .iter()
        .find(|t| t.id != track_id && t.name.eq_ignore_ascii_case(trimmed))
    {
        return TrackInputSource::TrackOutput { track: src.id };
    }
    TrackInputSource::None
}

fn parse_track_output_dest(
    project: &purloom_core::Project,
    track_id: TrackId,
    label: &str,
) -> TrackOutputDest {
    let trimmed = label.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty() || lower == "parent" || lower == "parent / master" {
        return TrackOutputDest::ParentOrMaster;
    }
    if lower == "master" || trimmed == "主轨" {
        return TrackOutputDest::Master;
    }
    if trimmed.contains("无输出") || lower == "none" || lower == "no output" {
        return TrackOutputDest::None;
    }
    if trimmed.contains("输出") || lower.contains("ext") || lower.contains("out 1") {
        return TrackOutputDest::HardwareStereo { pair: 0 };
    }
    if let Some(dst) = project
        .tracks()
        .iter()
        .find(|t| t.id != track_id && t.name.eq_ignore_ascii_case(trimmed))
    {
        return TrackOutputDest::Track(dst.id);
    }
    TrackOutputDest::ParentOrMaster
}

fn resolve_track_auto_target(studio: &Studio, track_id: TrackId, param: &str) -> Option<Target> {
    let trimmed = param.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    if lower == "volume" || lower == "gain" || trimmed == "音量" {
        return Some(Target::Gain(track_id));
    }
    if lower == "pan" || trimmed == "声像" {
        return Some(Target::Pan(track_id));
    }
    let targets = studio.track_automation_targets(track_id);
    if let Some(found) = targets.iter().find(|t| {
        t.name.eq_ignore_ascii_case(trimmed)
            || t.name
                .rsplit('·')
                .next()
                .is_some_and(|tail| tail.trim().eq_ignore_ascii_case(trimmed))
            || matches!(&t.target, Target::Param(addr) if addr.key.as_str().eq_ignore_ascii_case(trimmed))
    }) {
        return Some(found.target.clone());
    }
    if let Some(tr) = studio.project().track(track_id) {
        for dev in &tr.devices {
            if let Some(suite) = dev.inner.as_deref() {
                if let Some(exp) = suite.exposed.iter().find(|e| {
                    e.name.eq_ignore_ascii_case(trimmed)
                        || e.key.as_str().eq_ignore_ascii_case(trimmed)
                }) {
                    return Some(Target::Param(Addr {
                        device: dev.id,
                        key: exp.key.clone(),
                    }));
                }
            }
        }
    }
    None
}

fn snap_label_to_ticks(label: &str, bar_ticks: i64) -> i64 {
    let q = (PPQ.round() as i64).max(1);
    let bar = bar_ticks.max(q);
    match label.trim() {
        "1/1" | "1 小节" | "1 Bar" => bar,
        "1/2" => (q * 2).max(1),
        "1/4" => q,
        "1/8" => (q / 2).max(1),
        "1/16" | "自适应" => (q / 4).max(1),
        "1/32" => (q / 8).max(1),
        "1/64" => (q / 16).max(1),
        _ => (q / 4).max(1),
    }
}

fn build_mpe_envelope(
    vm_curve: Option<&[(f32, f32)]>,
    note_len: i64,
    fallback_val: f32,
    map_norm: impl Fn(f32) -> f32,
) -> Vec<ExprBreakpoint> {
    if let Some(curve) = vm_curve {
        if curve.len() >= 2 {
            let mut pts: Vec<ExprBreakpoint> = curve
                .iter()
                .filter(|(t, v)| t.is_finite() && v.is_finite())
                .map(|&(t, v)| {
                    let offset =
                        ((t.clamp(0.0, 1.0) * note_len as f32).round() as i64).clamp(0, note_len);
                    ExprBreakpoint::new(Tick(offset), map_norm(v))
                })
                .collect();
            pts.sort_by_key(|bp| bp.offset_ticks.0);
            pts.dedup_by_key(|bp| bp.offset_ticks.0);
            if pts.len() >= 2 {
                return pts;
            }
        }
    }
    vec![
        ExprBreakpoint::new(Tick(0), fallback_val),
        ExprBreakpoint::new(Tick(note_len.max(1)), fallback_val),
    ]
}

fn find_suite_modulator_source(
    project: &purloom_core::Project,
    suite_id: DeviceId,
    target_node: DeviceId,
) -> Option<(DeviceId, ParamKey)> {
    let suite = project.device(suite_id)?.inner.as_deref()?;
    let reg = crate::device_params::registry();
    for node in &suite.nodes {
        if node.id == target_node {
            continue;
        }
        if let Some(module) = reg.module(node.kind.as_str(), node.module_version) {
            if let Some(port) = module.description.ports.iter().find(|p| {
                p.dir == purloom_devices::Dir::Out && p.domain == purloom_devices::Domain::Control
            }) {
                if let Ok(key) = ParamKey::new(port.id.as_str()) {
                    return Some((node.id, key));
                }
            }
        }
    }
    None
}

fn frame_static_signature(frame: &FrameScene, theme_epoch: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |acc: &mut u64, v: u64| {
        *acc ^= v;
        *acc = acc.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(&mut h, theme_epoch);
    mix(&mut h, hash_scene(&frame.base));
    mix(&mut h, frame.layers.len() as u64);
    for layer in &frame.layers {
        mix(&mut h, layer.id.raw());
        mix(&mut h, layer.content_hash);
        mix(&mut h, u64::from(layer.bounds.x.to_bits()));
        mix(&mut h, u64::from(layer.bounds.y.to_bits()));
        mix(&mut h, u64::from(layer.bounds.width.to_bits()));
        mix(&mut h, u64::from(layer.bounds.height.to_bits()));
    }
    h
}

pub fn select_v2_services(wake: Arc<dyn Fn() + Send + Sync>) -> Services {
    match std::env::var("PURLOOM_AUDIO") {
        Ok(val)
            if val.trim().eq_ignore_ascii_case("null")
                || val.trim().eq_ignore_ascii_case("silent") =>
        {
            Services::null(wake)
        }
        Ok(val)
            if val.trim().eq_ignore_ascii_case("headless")
                || val.trim().eq_ignore_ascii_case("none") =>
        {
            Services::headless()
        }
        _ => Services::real(wake),
    }
}

enum V2Target {
    Gpu {
        surface: GpuSurface,
        renderer: GpuRenderer,
        last_static_sig: Option<u64>,
        last_size: (u32, u32),
        last_scale_bits: u32,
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
        let controller =
            V2Controller::new(studio, owned_starter_dir, false, Box::new(NativeV2Dialogs));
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
                    DialogKind::NewProject => dialogs.pick_new_project_folder().map_or(
                        DialogResponse::Cancelled,
                        |folder| {
                            DialogResponse::Action(V2Action::NewProject {
                                folder: Some(folder),
                            })
                        },
                    ),
                    DialogKind::OpenProject => dialogs.pick_open_project_folder().map_or(
                        DialogResponse::Cancelled,
                        |folder| {
                            DialogResponse::Action(V2Action::OpenProject {
                                folder: Some(folder),
                            })
                        },
                    ),
                    DialogKind::SaveAs => {
                        dialogs
                            .pick_save_as_folder()
                            .map_or(DialogResponse::Cancelled, |folder| {
                                DialogResponse::Action(V2Action::SaveAs {
                                    folder: Some(folder),
                                })
                            })
                    }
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
        let mut out =
            self.controller
                .workbench_mut()
                .frame_physical(pw.get(), ph.get(), scale, dt, &events);
        self.controller.sync_browser_audition();

        let mut immediate_dispatched = false;
        if !out.actions.is_empty() {
            let mut immediate = Vec::new();
            for act in &out.actions {
                if !self.spawn_dialog_for_action(act) {
                    immediate.push(act.clone());
                }
            }
            if !immediate.is_empty() {
                let prev_ghosts = out.frame.overlay.drag_ghosts.clone();
                let prev_wants_redraw = out.wants_redraw;
                self.controller.dispatch_actions(&immediate);
                polled = self.controller.poll_and_sync(now_s);
                let mut recomposed = self.controller.workbench_mut().frame_physical(
                    pw.get(),
                    ph.get(),
                    scale,
                    0.0,
                    &[],
                );
                if recomposed.frame.overlay.drag_ghosts.is_empty() && !prev_ghosts.is_empty() {
                    recomposed.frame.overlay.drag_ghosts = prev_ghosts;
                }
                recomposed.wants_redraw |= prev_wants_redraw;
                out = recomposed;
                immediate_dispatched = true;
            }
        }
        let compose_us = compose_start.elapsed().as_micros() as u64;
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
            Some(V2Target::Gpu {
                surface,
                renderer,
                last_static_sig,
                last_size,
                last_scale_bits,
            }) => {
                let sig = frame_static_signature(&out.frame, out.theme_epoch);
                let cur_size = (out.frame.width(), out.frame.height());
                let cur_scale_bits = out.frame.scale().to_bits();
                let use_overlay_fast_path = *last_static_sig == Some(sig)
                    && *last_size == cur_size
                    && *last_scale_bits == cur_scale_bits;
                let render_result = if use_overlay_fast_path {
                    let overlay = out.frame.overlay.to_overlay_scene(out.playhead_color);
                    renderer.render_overlay_and_backdrop_to_surface(
                        surface,
                        &overlay,
                        out.frame.scale(),
                        out.frame.backdrop_time_sec,
                    )
                } else {
                    let res = renderer.render_to_surface(
                        surface,
                        &out.frame,
                        out.theme_epoch,
                        out.playhead_color,
                    );
                    if res.is_ok() {
                        *last_static_sig = Some(sig);
                        *last_size = cur_size;
                        *last_scale_bits = cur_scale_bits;
                    }
                    res
                };
                match render_result {
                    Ok(timings) => {
                        log_v2_gpu_csv(
                            self.drawn,
                            compose_us,
                            timings,
                            frame_start.elapsed().as_micros() as u64,
                        );
                    }
                    Err(e) => {
                        *last_static_sig = None;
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
        self.dirty = out.wants_redraw || polled.wants_frame || immediate_dispatched;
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
                        last_static_sig: None,
                        last_size: (0, 0),
                        last_scale_bits: 0,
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
                if let Some(V2Target::Gpu {
                    surface,
                    last_static_sig,
                    ..
                }) = self.target.as_mut()
                {
                    *last_static_sig = None;
                    if let Some(ctx) = &self.gpu_ctx {
                        surface.resize(ctx, sz.width.max(1), sz.height.max(1));
                    }
                }
                self.dirty = true;
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(V2Target::Gpu {
                    last_static_sig, ..
                }) = self.target.as_mut()
                {
                    *last_static_sig = None;
                }
                self.dirty = true;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::Focused(true) | WindowEvent::Occluded(false) => {
                self.dirty = true;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                let next = Modifiers {
                    shift: s.shift_key(),
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    meta: s.super_key(),
                };
                self.mods = next;
                self.events.push(InputEvent::ModifiersChanged(next));
                self.dirty = true;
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
