pub mod auto_record;
mod automation;
mod capabilities;
mod catalog;
mod clips;
pub mod comping;
mod cue;
mod devices;
mod document;
mod events;
mod exec;
mod export;
pub mod freeze;
mod graph_summary;
mod imports;
pub mod interchange;
pub mod library;
mod lifecycle;
pub mod loom_stage;
mod metering;
pub mod midi_ops;
mod peaks;
mod playback;
mod preset_preview;
mod preview;
pub mod production;
mod recording;
pub mod recovery;
#[cfg(test)]
mod replacement;
mod routing;
mod saved_insert;
mod suggestions;
mod suites;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::legacy_domain::views::{ArrangementAction, ContextTarget, ControlPhase};
use purloom_core::{
    open_project, Addr, AssetId, AssetStatus, ClipId, Command, DeviceId, History, NodePosition,
    Project, Target, TrackId,
};
use purloom_engine::{
    ClickMix, HostedPluginMonitor, HostedPluginSlot, PluginDescriptor, PluginOpaqueState,
    WorkerSupervisorBackend,
};
use purloom_gfx::Point;

use crate::device_params;
use crate::editor::{AppAction, Applied, Editor, ViewContext};
use crate::export_job::ExportJob;
use crate::legacy_domain::{locate, WorkbenchError};
use crate::lifecycle::Generation;
use crate::playback::{null_playback, real_playback};
use crate::waveforms::PyramidWorker;

pub use crate::lifecycle::DeviceAssetImport;
pub use auto_record::{
    rdp_thin, AutoRecordConfig, AutoRecordSession, AutoWriteMode, DEFAULT_RDP_EPSILON,
    DEFAULT_TOUCH_RETURN_TICKS,
};
pub use automation::AutomationTarget;
pub use catalog::{BrowserEntry, BrowserId, CatalogCategory, CatalogEntry, CatalogEntryId};
pub use clips::{
    ClipCopyMode, ClipPool, ClipPoolId, ClipPoolKind, ClipPoolSummary, ClipPropertyPatch,
    ContainerChild, ContainerClip, ContainerId, ShareMode, TakeLane,
};
pub use comping::{
    CompAuditionState, CompSegment, CompSwipeReport, CompingError, FlattenCompReport,
    FlattenedCompClip, TakePassInfo, TakePassReport,
};
pub use cue::{CueBusState, CueMix, CueRouting, PreviewCueIsolation};
pub use devices::{
    DeviceCategory, DevicePresetRef, DeviceRichSpec, ModRouteSummary, ParamPageSpec, PresetSource,
    RichParamSpec,
};
pub use events::{EventQueue, NoticeKind, StudioEvent, EVENT_LIMIT};
pub use exec::{FolderUse, Jobs, Need};
pub use freeze::{
    BounceReport, BounceTarget, FreezeError, FreezeOptions, FreezeReport, FrozenAudioClip,
    FrozenDeviceState, FrozenNote, FrozenNoteClip, FrozenTakeBinding, FrozenTrackRecord,
    UnfreezeReport, FREEZE_SNAPSHOT_PANEL_NAME,
};
pub use graph_summary::{
    BusCompileSummary, BypassPolicy, DelayPlan, EdgeDelaySummary, GraphCompileSummary,
    ModTelemetryBank, ModTelemetryEntry, NodeCompileSummary, TrackCompileSummary,
};
pub use interchange::{
    decode_missing_plugin_placeholder, encode_ump_events_bytes, export_project_dawproject,
    export_project_smf, export_project_ump, extract_missing_plugin_placeholders,
    import_project_dawproject, import_project_smf, import_project_ump,
    insert_missing_plugin_placeholder, interchange_to_project, loss_report_to_json,
    missing_plugin_placeholder_records, project_summary_counts, project_to_interchange,
    InterchangeStudioError, NoteTimingMode, PlaceholderRecord, MISSING_PLUGIN_PANEL_NAME,
};
pub use library::{
    DevicePreset, ExternalPluginRef, LibraryCategory, LibraryEntry, LibraryError, LibrarySource,
    MediaLibraryIndex, RefreshStats, PRESET_EXTENSION, PRESET_SCHEMA_VERSION,
};
pub use lifecycle::{Act, Input, Lifecycle, Question, Replacement, Request};
pub use loom_stage::{
    AuditionPair, AutoWeaveSurface, CommitTiming, GraphCommitReport, GraphStageSession,
    LoomCommitReport, LoomStage, LoomStageError, MemberCommitAction, PoolMemberTarget,
    PoolStageDiff, PoolStageSession, ProposalCommitReport, ProposalDiffSummary, ProposalId,
    ProposalStageSession,
};
pub use metering::{MasterMeterSnapshot, TrackMeterSnapshot};
pub use midi_ops::{
    transient_markers_to_notes, ArpPattern, DetectedChord, ScaleKind, TransientSliceSpec,
};
pub use playback::{
    ArbitrationOwner, ArbitrationPending, LauncherArbitrationReport, PlaybackFactory, Polled,
    TrackArbitrationSnapshot,
};
pub use preview::{
    PreviewLoad, PreviewPoll, PreviewProgress, PreviewRead, PreviewState, PreviewVolume,
    PreviewVolumeAction,
};
pub use production::{AudioEngineSummary, NoteExprEnvelopeKind, NoteExprField};
pub use purloom_core::{CompSettings, KeySignatureSpec, ProjectStudioFlags, TrackUiMeta};
pub use purloom_devices::ModuleDescription;
pub use recording::{
    InputChannels, InputFactory, InputRoute, RecordedClip, RecordingActivity, RecordingError,
    RecordingInputChoice, RecordingInputChoices, RecordingPhase, RecordingStatus,
};
pub use recovery::{
    project_dir_of_journal, recovery_dir_for, resolve_project_dir, RecoveredProject, RecoveryError,
    RecoveryProbe, RecoverySnapshotInfo, RecoveryState, RECOVERY_DIR_NAME, RECOVERY_JOURNAL_FILE,
};
pub use routing::{
    SendSpec, SendTap, TrackGroupSummary, TrackInputSource, TrackIoRoute, TrackKind,
    TrackOutputChoice, TrackOutputDest,
};
pub use suggestions::{
    AskTarget, SuggestionAudition, SuggestionError, SuggestionId, SuggestionProposal,
};
pub use suites::SuiteInsertTarget;

use exec::Exec;
use imports::AssetImports;
use playback::Audio;

const NO_PROJECT: &str = "no project is open";

#[non_exhaustive]
pub struct Services {
    pub wake: Arc<dyn Fn() + Send + Sync>,
    pub playback: Option<PlaybackFactory>,
    pub input: Option<InputFactory>,
    pub preview: Option<PreviewLoad>,
    pub preview_budget_bytes: u64,
    #[doc(hidden)]
    pub preview_poll: Option<PreviewPoll>,
}

impl Services {
    pub fn headless() -> Self {
        Self {
            wake: Arc::new(|| {}),
            playback: None,
            input: None,
            preview: None,
            preview_budget_bytes: preview::PREVIEW_BUDGET_BYTES,
            preview_poll: None,
        }
    }

    pub fn real(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake,
            playback: Some(Box::new(real_playback)),
            input: if cfg!(any(windows, target_os = "macos", feature = "linux-audio")) {
                Some(Box::new(crate::audio::real_input))
            } else {
                None
            },
            preview: None,
            preview_budget_bytes: preview::PREVIEW_BUDGET_BYTES,
            preview_poll: None,
        }
    }

    pub fn null(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake,
            playback: Some(Box::new(null_playback)),
            input: None,
            preview: None,
            preview_budget_bytes: preview::PREVIEW_BUDGET_BYTES,
            preview_poll: None,
        }
    }
}

pub(super) struct HostedPluginRecord {
    pub(super) track_id: TrackId,
    pub(super) descriptor: PluginDescriptor,
    pub(super) monitor: Arc<HostedPluginMonitor>,
    pub(super) reader: Option<purloom_plugin_host::WorkerStateReader>,
    pub(super) offline_slot: Option<Box<HostedPluginSlot>>,
    pub(super) insert: Option<crate::export::ExportInsert>,
}

pub struct Studio {
    project: Project,
    history: History,
    editor: Editor,
    statuses: BTreeMap<AssetId, AssetStatus>,
    folder: Option<PathBuf>,
    lifecycle: Lifecycle,
    events: EventQueue,
    audio: Audio,
    preview: preview::Preview,
    armed_midi: Option<TrackId>,
    recorder: recording::Recorder,
    exec: Exec,
    asset_imports: AssetImports,
    waves: Option<PyramidWorker>,
    export: Option<ExportJob>,
    file_ahead: Option<Generation>,
    checkpoint: recovery::Checkpointing,
    revision: u64,
    suggestion_audition: Option<SuggestionAudition>,
    pending_proposals: BTreeMap<ProposalId, ProposalStageSession>,
    next_proposal_id: ProposalId,
    dag_workers: usize,
    click_mix: ClickMix,
    pending_graph_commits: Vec<loom_stage::PendingGraphCommit>,
    insert_job: Option<saved_insert::InsertJob>,
    plugin_backend: WorkerSupervisorBackend,
    plugin_records: BTreeMap<u64, HostedPluginRecord>,
    plugin_states: BTreeMap<u64, PluginOpaqueState>,
    disconnected_plugins: BTreeMap<TrackId, u64>,
    plugin_topology_epoch: u64,
    local_scan_generation: u64,
    frozen_tracks: BTreeMap<TrackId, FrozenTrackRecord>,
    comp_audition: CompAuditionState,
    take_lane_loop_recording: bool,
    retained_peaks: BTreeMap<AssetId, (String, String, Arc<purloom_audio_io::WaveformPyramid>)>,
    opened_wave_keys: BTreeMap<AssetId, (String, String)>,
    master_peak_cache: Option<peaks::MasterPeakCache>,
    meter_bank: metering::MeterBank,
    library: MediaLibraryIndex,
    active_device_presets: BTreeMap<DeviceId, String>,
}

fn refused() -> Applied {
    Applied {
        message: Some(NO_PROJECT.to_owned()),
        ..Applied::default()
    }
}

impl Studio {
    fn assemble(
        project: Project,
        statuses: BTreeMap<AssetId, AssetStatus>,
        (folder, lifecycle): (Option<PathBuf>, Lifecycle),
        services: Services,
    ) -> Self {
        let preview = preview::Preview::new(
            Arc::clone(&services.wake),
            services.preview,
            services.preview_budget_bytes,
            services.preview_poll,
        );
        let mut studio = Self {
            project,
            history: History::new(),
            editor: Editor::default(),
            statuses,
            folder,
            lifecycle,
            events: EventQueue::default(),
            audio: Audio::new(services.playback),
            preview,
            armed_midi: None,
            recorder: recording::Recorder::new(services.input),
            exec: Exec::new(services.wake),
            asset_imports: AssetImports::new(),
            waves: None,
            export: None,
            file_ahead: None,
            checkpoint: recovery::Checkpointing::default(),
            revision: 0,
            suggestion_audition: None,
            pending_proposals: BTreeMap::new(),
            next_proposal_id: 1,
            dag_workers: 1,
            click_mix: ClickMix::default(),
            pending_graph_commits: Vec::new(),
            plugin_backend: WorkerSupervisorBackend::default(),
            plugin_records: BTreeMap::new(),
            plugin_states: BTreeMap::new(),
            disconnected_plugins: BTreeMap::new(),
            insert_job: None,
            plugin_topology_epoch: 0,
            local_scan_generation: 0,
            frozen_tracks: BTreeMap::new(),
            comp_audition: CompAuditionState::default(),
            take_lane_loop_recording: false,
            retained_peaks: BTreeMap::new(),
            opened_wave_keys: BTreeMap::new(),
            master_peak_cache: None,
            meter_bank: metering::MeterBank::default(),
            library: MediaLibraryIndex::new(),
            active_device_presets: BTreeMap::new(),
        };
        studio.seed_library_roots();
        studio.bind_audio();
        studio
    }

    fn bind_audio(&mut self) {
        self.plugin_records.clear();
        self.plugin_states.clear();
        self.meter_bank.rt_probe_attached = false;
        self.refresh_frozen_tracks();
        if !self.project.saved_inserts().is_empty() {
            self.warn(format!(
                "工程含 {} 条插件记录，尚未加载。选轨后请在扩展设置中扫描并连接。",
                self.project.saved_inserts().len()
            ));
        }
        if let Some(folder) = self.folder.as_deref() {
            self.audio.create(folder, &self.project);
            self.audio.set_dag_workers(self.dag_workers);
            self.publish_click_mix();
            self.sync_loop();
            self.publish_preview_gain();
        }
    }

    pub fn empty(services: Services) -> Self {
        let closed = (None, Lifecycle::new());
        Self::assemble(Project::new(), BTreeMap::new(), closed, services)
    }

    pub fn from_project(
        project: Project,
        statuses: BTreeMap<AssetId, AssetStatus>,
        folder: PathBuf,
        services: Services,
    ) -> Self {
        let open = (Some(folder), Lifecycle::with_project());
        Self::assemble(project, statuses, open, services)
    }

    pub fn open_folder(folder: &Path, services: Services) -> Result<Self, WorkbenchError> {
        let file = locate(folder)?;
        let opened = open_project(&file).map_err(|source| WorkbenchError::Open {
            folder: folder.to_path_buf(),
            source,
        })?;
        let (project, statuses) = (opened.project, opened.asset_statuses);
        Ok(Self::from_project(
            project,
            statuses,
            folder.to_path_buf(),
            services,
        ))
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn statuses(&self) -> &BTreeMap<AssetId, AssetStatus> {
        &self.statuses
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn is_open(&self) -> bool {
        self.lifecycle.is_open()
    }

    pub fn is_dirty(&self) -> bool {
        let ahead = self.file_ahead == Some(self.lifecycle.generation());
        self.is_open() && (self.history.is_dirty() || ahead)
    }

    pub fn edits(&self) -> u64 {
        self.lifecycle.edits()
    }

    pub fn generation(&self) -> Generation {
        self.lifecycle.generation()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn question(&self) -> Option<Question> {
        self.lifecycle.question()
    }

    pub fn apply(&mut self, action: ArrangementAction, ctx: ViewContext) -> Applied {
        self.apply_inner(action, ctx, None)
    }

    #[allow(dead_code)]
    pub(crate) fn apply_with_note_clips(
        &mut self,
        action: ArrangementAction,
        ctx: ViewContext,
        notes: &mut BTreeSet<ClipId>,
    ) -> Applied {
        self.apply_inner(action, ctx, Some(notes))
    }

    fn apply_inner(
        &mut self,
        action: ArrangementAction,
        ctx: ViewContext,
        notes: Option<&mut BTreeSet<ClipId>>,
    ) -> Applied {
        if matches!(action, ArrangementAction::Loop { .. }) && self.editor.loop_enabled() {
            if let Some(reason) = self.recording_blocks_loop_change() {
                return Applied::failed(&reason);
            }
        }
        if matches!(action, ArrangementAction::SetPlayStart { .. }) && self.recording_blocks_seek()
        {
            return Applied::failed(&"请等录音结束后再移动播放头。");
        }
        let applied = self.edit(|editor, project, history| match notes {
            Some(notes) => editor.apply_with_note_clips(project, history, action, ctx, notes),
            None => editor.apply(project, history, action, ctx),
        });
        if matches!(action, ArrangementAction::SetPlayStart { .. }) {
            self.follow_marker();
        }
        applied
    }

    pub fn perform(&mut self, action: AppAction, ctx: ViewContext) -> Applied {
        self.perform_inner(action, ctx, None)
    }

    #[allow(dead_code)]
    pub(crate) fn perform_with_note_clips(
        &mut self,
        action: AppAction,
        ctx: ViewContext,
        notes: &mut BTreeSet<ClipId>,
    ) -> Applied {
        self.perform_inner(action, ctx, Some(notes))
    }

    fn perform_inner(
        &mut self,
        action: AppAction,
        ctx: ViewContext,
        notes: Option<&mut BTreeSet<ClipId>>,
    ) -> Applied {
        if let Some(reason) = self.recording_blocks_action(action) {
            return Applied::failed(&reason);
        }
        if let Some(volume) = action.preview_volume() {
            self.adjust_preview_volume(volume);
            return Applied::default();
        }
        if action == AppAction::SaveProject {
            return self.request(Request::Save);
        }
        let new_or_open = matches!(action, AppAction::NewProject | AppAction::OpenProject);
        if action.view_level() || (new_or_open && !self.is_open()) {
            return Applied {
                deferred: Some(action),
                ..Applied::default()
            };
        }
        let applied = self.edit(|editor, project, history| match notes {
            Some(notes) => editor.perform_with_note_clips(project, history, action, ctx, notes),
            None => editor.perform(project, history, action, ctx),
        });
        match applied.deferred {
            Some(AppAction::PlayStop | AppAction::StopOrHome) => self.transport(action),
            _ => applied,
        }
    }

    pub fn commit(&mut self, command: Command) -> Applied {
        if let Some(message) = self.recording_blocks_command(&command) {
            return Applied::failed(&message);
        }
        self.edit(|editor, project, history| editor.commit(project, history, command))
    }

    pub fn set_node_position(
        &mut self,
        owner: DeviceId,
        node: DeviceId,
        position: Option<NodePosition>,
    ) -> Applied {
        self.commit(Command::SetNodePosition {
            owner,
            node,
            position,
        })
    }

    #[allow(dead_code)]
    pub(crate) fn anchor_on(&mut self, clip: ClipId) {
        if self.is_open() {
            self.editor.anchor_on(clip);
        }
    }

    /// Returns the normalized base value, including an unstored module default.
    pub fn device_param_value(&self, addr: &Addr) -> Option<f64> {
        if !self.is_open() {
            return None;
        }
        device_params::resolve(self.project(), addr).map(|(_, value)| value)
    }

    /// Applies a normalized edit phase using the address captured at Begin.
    pub fn edit_device_param(&mut self, addr: Addr, phase: ControlPhase, value: f64) -> Applied {
        let target_top = devices::top_level_device_for(&self.project, addr.device);
        let applied = self.edit(|editor, project, history| {
            editor.edit_device_param(project, history, addr, phase, value)
        });
        if applied.changed {
            if let Some(top_id) = target_top {
                self.active_device_presets.remove(&top_id);
            }
        }
        applied
    }

    pub fn finish_held_control(&mut self) -> Applied {
        if !self.is_open() {
            return Applied::default();
        }
        self.edit(|editor, _, history| editor.finish_control(history))
    }

    pub fn select_v2_track(&mut self, track: TrackId) {
        if self.is_open() && self.has_track(track) {
            self.editor.select_track(track);
        }
    }

    pub fn select_v2_clip(&mut self, clip: ClipId) {
        if self.is_open() {
            self.editor
                .select_clip_preserving_play_start(&self.project, clip);
        }
    }

    pub(crate) fn drop_clips(
        &mut self,
        anchor: ClipId,
        target: TrackId,
        delta: i64,
        copy: bool,
    ) -> Applied {
        self.edit(|editor, project, history| {
            editor.drop_clips(project, history, anchor, target, delta, copy)
        })
    }

    pub fn select_v2_clips(&mut self, clips: &[ClipId]) {
        if self.is_open() {
            self.editor
                .select_clips_preserving_play_start(&self.project, clips);
        }
    }

    fn edit_in_progress(&self) -> bool {
        self.editor.busy() || self.history.has_open_group()
    }

    pub fn begin_edit_group(&mut self) -> Result<(), String> {
        if !self.is_open() {
            return Err(NO_PROJECT.to_owned());
        }
        self.history.begin_group().map_err(|e| e.to_string())
    }

    pub fn end_edit_group(&mut self) -> Result<(), String> {
        if !self.is_open() {
            return Err(NO_PROJECT.to_owned());
        }
        self.history.end_group().map_err(|e| e.to_string())
    }

    pub fn can_undo(&self) -> bool {
        self.is_open() && self.recording_history_blocked().is_none() && self.history.undo_len() > 0
    }

    pub fn can_redo(&self) -> bool {
        self.is_open() && self.recording_history_blocked().is_none() && self.history.redo_len() > 0
    }

    pub fn remove_tracks(&mut self, tracks: &[TrackId]) -> Applied {
        if let Some(reason) = tracks
            .iter()
            .find_map(|&track| self.recording_blocks_removal(track))
        {
            return Applied::failed(&reason);
        }
        self.edit(|editor, project, history| editor.remove_tracks(project, history, tracks))
    }

    pub fn commit_rename(&mut self, name: String) -> Applied {
        self.edit(|editor, project, history| editor.commit_rename(project, history, name))
    }

    pub fn undo(&mut self) -> Applied {
        self.step_history(Editor::undo)
    }

    pub fn redo(&mut self) -> Applied {
        self.step_history(Editor::redo)
    }

    fn step_history(
        &mut self,
        step: fn(&mut Editor, &mut Project, &mut History) -> Applied,
    ) -> Applied {
        if let Some(reason) = self.recording_history_blocked() {
            return Applied::failed(&reason);
        }
        let applied = self.edit(step);
        if applied.changed {
            self.reconcile_presets_for_history_change(&applied);
        }
        applied
    }

    fn reconcile_presets_for_history_change(&mut self, applied: &Applied) {
        if applied.changes.global {
            self.active_device_presets.clear();
            return;
        }
        if !applied.changes.tracks.is_empty() {
            self.active_device_presets.retain(|dev_id, _| {
                self.project
                    .owner_track(*dev_id)
                    .is_some_and(|t| !applied.changes.tracks.contains(&t))
            });
        }
    }

    pub fn cancel_rename(&mut self) {
        self.editor.cancel_rename();
    }

    pub fn set_play_start(&mut self, tick: f64) {
        if self.is_open() {
            self.editor.set_play_start(tick);
        }
    }

    pub fn take_context_menu(&mut self) -> Option<(ContextTarget, Point)> {
        self.editor.take_context_menu()
    }

    pub fn take_reveal(&mut self) -> Option<TrackId> {
        self.editor.take_reveal()
    }

    pub fn take_events(&mut self) -> Vec<StudioEvent> {
        self.events.take()
    }

    pub fn dropped_events(&self) -> u64 {
        self.events.dropped()
    }

    fn edit(
        &mut self,
        run: impl FnOnce(&mut Editor, &mut Project, &mut History) -> Applied,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        self.editor.split_rate = self.audio().and_then(|status| status.rate);
        let applied = run(&mut self.editor, &mut self.project, &mut self.history);
        self.editor.split_rate = None;
        self.settle(applied)
    }

    fn settle(&mut self, applied: Applied) -> Applied {
        if applied.changed {
            self.prune_selections();
            self.check_recording_target();
            self.lifecycle.step(Input::Edited);
            self.revision = self.revision.saturating_add(1);
            self.clear_suggestion_audition();
            self.refresh_frozen_tracks();
            if self.armed_midi.is_some_and(|id| !self.has_track(id)) {
                self.set_midi_arm(None);
            }
            self.active_device_presets
                .retain(|dev_id, _| self.project.device(*dev_id).is_some());
            for (target, _) in &applied.changes.params {
                if let Target::Param(addr) = target {
                    if let Some(top_id) = devices::top_level_device_for(&self.project, addr.device)
                    {
                        self.active_device_presets.remove(&top_id);
                    }
                }
            }
            self.publish_preview_gain();
            self.master_peak_cache = None;
            self.meter_bank.invalidate_mirror();
            self.audio.project_changed(&self.project, &applied.changes);
            if applied.changes.global || !applied.changes.tracks.is_empty() {
                self.prune_track_plugins();
                self.sync_waveforms_incremental();
            }
        }
        self.sync_loop();
        applied
    }

    fn has_track(&self, id: TrackId) -> bool {
        self.project.tracks().iter().any(|track| track.id == id)
    }
}
