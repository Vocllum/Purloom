//! Live winit + wgpu `GpuRenderer` window host AND shared `V2Controller` / `V2HeadlessApp`
//! core for Purloom Studio v2 (`V2Workbench` + `Studio`).

mod actions_clips;
mod actions_devices;
mod actions_project;
mod actions_settings;
mod actions_transport;
mod controller;
mod plugin_scan;
mod winit_host;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_core::{DeviceId, ParamKey, TrackId};
use purloom_features::{
    CompToolMode, CompZoomTab, ExprLaneKind, StudioViewModel, V2Action, V2FrameOutput, V2Workbench,
};
use purloom_ui_core::InputEvent;

use crate::lifecycle::{Choice, QueuedV2Dialogs, V2FileDialogs};
use crate::studio::{AutoRecordSession, Polled, RecoverySnapshotInfo, Services, Studio};
use crate::v2_sync::V2SyncState;
use crate::ViewContext;

pub use actions_settings::V2SettingsRuntime;
pub(crate) use winit_host::run_v2_window;
pub use winit_host::select_v2_services;

pub(super) static STARTER_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ActiveGesture {
    TrackGain(u64),
    TrackPan(u64),
    DeviceParam {
        device: DeviceId,
        key: ParamKey,
    },
    EqBand {
        device: DeviceId,
        targets: Vec<purloom_core::Addr>,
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
    ClipWarpRatio(u64),
    GraphNodeMove {
        owner: u64,
        node: u64,
    },
}

/// Pure UI-local fields on `StudioViewModel` that are not persisted inside `purloom_core::Project`
/// and must survive revision re-projections for the same open project generation.
pub(super) struct UiLocalVmSnapshot {
    arranger_origin_tick: f64,
    arranger_overscroll_tick: f64,
    arranger_scroll_y: f32,
    arr_snap_enabled: bool,
    auto_write_mode: purloom_features::topbar::TopBarAutoMode,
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
    comp_mode: CompToolMode,
    comp_follow: bool,
    comp_zoom_tab: CompZoomTab,
    assistant_prompt: String,
    assistant_response: String,
    open_device_graph_id: Option<u64>,
}

impl UiLocalVmSnapshot {
    pub(super) fn capture(vm: &StudioViewModel) -> Self {
        Self {
            arranger_origin_tick: vm.arranger_origin_tick,
            arranger_overscroll_tick: vm.arranger_overscroll_tick,
            arranger_scroll_y: vm.arranger_scroll_y,
            arr_snap_enabled: vm.arr_snap_enabled,
            auto_write_mode: vm.auto_write_mode,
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
            open_device_graph_id: vm.open_device_graph_id,
        }
    }

    pub(super) fn restore_into(self, vm: &mut StudioViewModel) {
        vm.arranger_origin_tick = self.arranger_origin_tick;
        vm.arranger_overscroll_tick = self.arranger_overscroll_tick;
        vm.arranger_scroll_y = self.arranger_scroll_y;
        vm.arr_snap_enabled = self.arr_snap_enabled;
        vm.auto_write_mode = self.auto_write_mode;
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
        vm.open_device_graph_id = self.open_device_graph_id;
    }
}

pub struct V2FrameStep {
    pub frame: V2FrameOutput,
    pub polled: Polled,
    pub minimize_requested: bool,
    pub maximize_toggled: Option<bool>,
    pub close_requested: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PendingProject {
    Unsaved(crate::studio::Request),
    TemporaryInserts {
        generation: crate::lifecycle::Generation,
        topology_epoch: u64,
        action: InsertDecision,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum InsertDecision {
    Leave(Box<V2Action>),
    DeleteTrack {
        track: TrackId,
        slot: u64,
    },
    UseWithout {
        track: TrackId,
        slot: u64,
    },
    History {
        redo: bool,
        revision: u64,
        losses: Vec<(TrackId, u64)>,
    },
}

pub struct V2Controller {
    // Declare `studio` before `owned_starter_dir` and clear it explicitly in `Drop` so worker
    // threads release any file handles inside `owned_starter_dir` before cleanup.
    pub(crate) studio: Studio,
    pub(crate) workbench: V2Workbench,
    pub(crate) sync: V2SyncState,
    pub(crate) settings_runtime: actions_settings::V2SettingsRuntime,
    plugin_scan: Option<plugin_scan::PluginScanJob>,
    pub(crate) dialogs: Box<dyn V2FileDialogs>,
    pub(crate) owned_starter_dir: Option<PathBuf>,
    pub(crate) active_gesture: Option<ActiveGesture>,
    pub(crate) history_group_open: bool,
    pub(crate) auto_record: AutoRecordSession,
    pub(crate) was_playing: bool,
    pub(crate) verified_scan_generation: u64,
    pub(crate) browser_preview_request: Option<u64>,
    pub(crate) last_controller_gen: Option<u64>,
    pub(crate) preferred_sample_rate: Option<u32>,
    pub(crate) preferred_buffer_size: Option<u32>,
    pub(crate) param_mod_overrides: BTreeMap<(u64, String), f32>,
    pub(crate) custom_backdrop_source_path: Option<PathBuf>,
    pub(crate) minimized: bool,
    pub(crate) maximized: bool,
    pub(crate) should_close: bool,
    pub(crate) minimize_requested: bool,
    pub(crate) maximize_toggled: Option<bool>,
    pub(crate) last_error: Option<String>,
    pub(crate) notices: Vec<String>,
    pub(crate) unsaved_choice: Option<Choice>,
    pub(crate) pending_project: Option<PendingProject>,
    pub(crate) offered_recovery: Option<RecoverySnapshotInfo>,
    pub(crate) startup_probe: bool,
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

pub(super) fn create_session_dir(label: &str) -> Result<PathBuf, String> {
    let seq = STARTER_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir()
        .join("purloom-studio")
        .join(format!("{label}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("cannot create session folder {}: {e}", dir.display()))?;
    Ok(dir)
}

pub(super) fn default_view_ctx() -> ViewContext {
    ViewContext {
        viewport: crate::legacy_domain::timeline::Viewport {
            left: 0.0,
            scale: 0.05,
        },
        width_px: 1200.0,
        grid: crate::legacy_domain::timeline::GridMode {
            adaptive: true,
            step: 960,
        },
        mac: cfg!(target_os = "macos"),
    }
}
