use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    Addr, ClipId, ClipPoolId, Command, Device, DeviceId, History, LauncherClip, Note, NoteClip,
    NoteId, ParamKey, Project, SurfaceControlDef, SurfaceDef, SurfaceWidgetKind, Tick, Track,
    TrackId, MAX_SURFACE_COLUMNS, MAX_SURFACE_CONTROLS, MAX_SURFACE_LABEL_BYTES, MAX_SURFACE_ROWS,
    MAX_TIME,
};
use purloom_devices::{Curve, ParameterDefinition, Unit};
use purloom_engine::{compile, prepare_assets, render_offline, EngineConfig};

use super::Studio;
use crate::device_params;

const MIN_AUDITION_SECS: f32 = 0.01;
const MAX_AUDITION_SECS: f32 = 10.0;
const AUDITION_DIFF_EPSILON: f32 = 1e-6;

pub type ProposalId = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoomStageError {
    NoProject,
    Busy,
    StaleRevision { expected: u64, current: u64 },
    MissingPool(ClipPoolId),
    MissingTrack(TrackId),
    MissingDevice(DeviceId),
    MissingProposal(ProposalId),
    DeviceNotOnTrack { track: TrackId, device: DeviceId },
    MissingPoolMember { pool: ClipPoolId, clip: ClipId },
    NoSyncTarget { pool: ClipPoolId },
    InvalidColumns(u16),
    InvalidTiming { current_tick: Tick, bar_ticks: i64 },
    EmptyStage,
    CommandFailed(String),
    SurfaceInvalid(String),
    AuditionFailed(String),
}

impl fmt::Display for LoomStageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str("no project is open"),
            Self::Busy => f.write_str("cannot run loom stage while another operation is busy"),
            Self::StaleRevision { expected, current } => write!(
                f,
                "stale stage revision: expected {expected}, current {current}"
            ),
            Self::MissingPool(pool) => write!(f, "missing clip pool {pool:?}"),
            Self::MissingTrack(track) => write!(f, "missing track {track:?}"),
            Self::MissingDevice(device) => write!(f, "missing device {device:?}"),
            Self::MissingProposal(id) => write!(f, "missing staged proposal {id}"),
            Self::DeviceNotOnTrack { track, device } => {
                write!(f, "device {device:?} does not belong to track {track:?}")
            }
            Self::MissingPoolMember { pool, clip } => {
                write!(f, "clip {clip:?} is not a member of pool {pool:?}")
            }
            Self::NoSyncTarget { pool } => {
                write!(
                    f,
                    "clip pool {pool:?} has no remaining SyncLinked members for staged edits"
                )
            }
            Self::InvalidColumns(cols) => write!(
                f,
                "surface columns {cols} must be in 1..={MAX_SURFACE_COLUMNS}"
            ),
            Self::InvalidTiming {
                current_tick,
                bar_ticks,
            } => write!(
                f,
                "invalid commit timing: current_tick={} bar_ticks={bar_ticks}",
                current_tick.0
            ),
            Self::EmptyStage => f.write_str("staged session contains no changes to commit"),
            Self::CommandFailed(reason) => write!(f, "staged command failed: {reason}"),
            Self::SurfaceInvalid(reason) => write!(f, "invalid synthesized surface: {reason}"),
            Self::AuditionFailed(reason) => write!(f, "audition render failed: {reason}"),
        }
    }
}

impl std::error::Error for LoomStageError {}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditionPair {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub original: Vec<f32>,
    pub staged: Vec<f32>,
    pub rms_original: f32,
    pub rms_staged: f32,
    pub max_abs_diff: f32,
}

impl AuditionPair {
    pub fn differs(&self) -> bool {
        self.max_abs_diff > AUDITION_DIFF_EPSILON
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberCommitAction {
    SyncLinked,
    BranchUnique,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolMemberTarget {
    pub clip_id: ClipId,
    pub track_id: TrackId,
    pub start_tick: Tick,
    pub action: MemberCommitAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolStageDiff {
    pub pool_id: ClipPoolId,
    pub base_revision: u64,
    pub sync_count: usize,
    pub branch_count: usize,
    pub synced_clips: Vec<ClipId>,
    pub branched_clips: Vec<ClipId>,
    pub staged_command_count: usize,
    pub notes_added: usize,
    pub notes_removed: usize,
    pub notes_modified: usize,
    pub property_changes: usize,
}

impl PoolStageDiff {
    pub fn is_stale(&self, current_revision: u64) -> bool {
        current_revision != self.base_revision
    }

    pub fn has_changes(&self) -> bool {
        self.branch_count > 0
            || self.notes_added > 0
            || self.notes_removed > 0
            || self.notes_modified > 0
            || self.property_changes > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoomCommitReport {
    pub pool_id: ClipPoolId,
    pub base_revision: u64,
    pub new_revision: u64,
    pub synced_clips: Vec<ClipId>,
    pub branched_clips: Vec<ClipId>,
    pub command_count: usize,
}

#[derive(Debug)]
pub struct PoolStageSession {
    pool_id: ClipPoolId,
    base_revision: u64,
    base_snapshot: Project,
    scratch: Project,
    members: Vec<PoolMemberTarget>,
    staged_commands: Vec<Command>,
    media_root: Option<PathBuf>,
}

impl PoolStageSession {
    pub fn pool_id(&self) -> ClipPoolId {
        self.pool_id
    }

    pub fn base_revision(&self) -> u64 {
        self.base_revision
    }

    pub fn members(&self) -> &[PoolMemberTarget] {
        &self.members
    }

    pub fn scratch(&self) -> &Project {
        &self.scratch
    }

    pub fn staged_commands(&self) -> &[Command] {
        &self.staged_commands
    }

    pub fn is_stale(&self, current_revision: u64) -> bool {
        current_revision != self.base_revision
    }

    pub fn stage_command(&mut self, cmd: Command) -> Result<(), LoomStageError> {
        self.staged_commands.push(cmd);
        if let Err(err) = self.rebuild_scratch() {
            self.staged_commands.pop();
            return Err(err);
        }
        Ok(())
    }

    pub fn set_member_action(
        &mut self,
        clip_id: ClipId,
        action: MemberCommitAction,
    ) -> Result<(), LoomStageError> {
        let index = self
            .members
            .iter()
            .position(|member| member.clip_id == clip_id)
            .ok_or(LoomStageError::MissingPoolMember {
                pool: self.pool_id,
                clip: clip_id,
            })?;
        let previous = self.members[index].action;
        if previous == action {
            return Ok(());
        }
        self.members[index].action = action;
        if let Err(err) = self.rebuild_scratch() {
            self.members[index].action = previous;
            return Err(err);
        }
        Ok(())
    }

    pub fn diff_summary(&self, live: &Project) -> PoolStageDiff {
        let mut synced_clips = Vec::new();
        let mut branched_clips = Vec::new();
        for member in &self.members {
            match member.action {
                MemberCommitAction::SyncLinked => synced_clips.push(member.clip_id),
                MemberCommitAction::BranchUnique => branched_clips.push(member.clip_id),
            }
        }
        let mut notes_added = 0_usize;
        let mut notes_removed = 0_usize;
        let mut notes_modified = 0_usize;
        let mut property_changes = 0_usize;

        for member in &self.members {
            let clip_id = member.clip_id;
            let live_note = find_note_clip(live, clip_id);
            let scratch_note = find_note_clip(&self.scratch, clip_id);
            if let (Some(before), Some(after)) = (live_note, scratch_note) {
                let (added, removed, modified) = diff_notes(before.notes(), after.notes());
                notes_added += added;
                notes_removed += removed;
                notes_modified += modified;
                if before.track != after.track
                    || before.start != after.start
                    || before.length != after.length
                {
                    property_changes += 1;
                }
            }
            let live_audio = find_audio_clip(live, clip_id);
            let scratch_audio = find_audio_clip(&self.scratch, clip_id);
            if let (Some(before), Some(after)) = (live_audio, scratch_audio) {
                if before != after {
                    property_changes += 1;
                }
            }
            if live.clip_mix_props(clip_id) != self.scratch.clip_mix_props(clip_id) {
                property_changes += 1;
            }
            if live.clip_warp_spec(clip_id) != self.scratch.clip_warp_spec(clip_id) {
                property_changes += 1;
            }
        }

        PoolStageDiff {
            pool_id: self.pool_id,
            base_revision: self.base_revision,
            sync_count: synced_clips.len(),
            branch_count: branched_clips.len(),
            synced_clips,
            branched_clips,
            staged_command_count: self.staged_commands.len(),
            notes_added,
            notes_removed,
            notes_modified,
            property_changes,
        }
    }

    pub fn audition_pair(&self, live: &Project, duration_secs: f32) -> AuditionPair {
        render_audition_pair(
            live,
            &self.scratch,
            self.media_root.as_deref(),
            duration_secs,
        )
    }

    pub fn try_audition_pair(
        &self,
        live: &Project,
        duration_secs: f32,
    ) -> Result<AuditionPair, LoomStageError> {
        try_render_audition_pair(
            live,
            &self.scratch,
            self.media_root.as_deref(),
            duration_secs,
        )
    }

    fn build_commit_commands(&self, strict_sync: bool) -> Result<Vec<Command>, LoomStageError> {
        let mut branched = BTreeSet::new();
        let mut synced = Vec::new();
        for member in &self.members {
            match member.action {
                MemberCommitAction::BranchUnique => {
                    branched.insert(member.clip_id);
                }
                MemberCommitAction::SyncLinked => {
                    synced.push(member.clip_id);
                }
            }
        }

        let mut batch = Vec::with_capacity(branched.len() + self.staged_commands.len());
        for &clip_id in &branched {
            batch.push(Command::MakeClipUnique { id: clip_id });
        }

        if !self.staged_commands.is_empty() {
            let Some(&sync_anchor) = synced.first() else {
                if strict_sync {
                    return Err(LoomStageError::NoSyncTarget { pool: self.pool_id });
                }
                return Ok(batch);
            };
            for cmd in &self.staged_commands {
                batch.push(retarget_pool_command(
                    cmd,
                    &branched,
                    sync_anchor,
                    &self.base_snapshot,
                ));
            }
        }

        Ok(batch)
    }

    fn rebuild_scratch(&mut self) -> Result<(), LoomStageError> {
        let batch = self.build_commit_commands(false)?;
        let mut next = self.base_snapshot.snapshot();
        if !batch.is_empty() {
            let mut history = History::new();
            history
                .commit_changes(&mut next, Command::Batch(batch))
                .map_err(|err| LoomStageError::CommandFailed(err.to_string()))?;
        }
        self.scratch = next;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitTiming {
    Immediate,
    NextBar { current_tick: Tick, bar_ticks: i64 },
}

impl CommitTiming {
    pub fn resolve_swap_tick(self, fallback_current_tick: Tick) -> Result<Tick, LoomStageError> {
        match self {
            Self::Immediate => Ok(fallback_current_tick),
            Self::NextBar {
                current_tick,
                bar_ticks,
            } => {
                if current_tick.0 < 0 || bar_ticks <= 0 {
                    return Err(LoomStageError::InvalidTiming {
                        current_tick,
                        bar_ticks,
                    });
                }
                let bars = current_tick.0.div_euclid(bar_ticks).saturating_add(1);
                let boundary = bars.saturating_mul(bar_ticks).min(MAX_TIME);
                Ok(Tick(boundary))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCommitReport {
    pub track_id: TrackId,
    pub device_id: DeviceId,
    pub playing_revision: u64,
    pub new_revision: u64,
    pub timing: CommitTiming,
    pub swap_tick: Tick,
    pub surface_applied: bool,
    pub command_count: usize,
}

#[derive(Clone, Debug)]
pub(super) struct PendingGraphCommit {
    pub(super) swap_tick: Tick,
    pub(super) commands: Vec<Command>,
}

#[derive(Debug)]
pub struct GraphStageSession {
    track_id: TrackId,
    device_id: DeviceId,
    playing_revision: u64,
    editing_scratch: Project,
    staged_commands: Vec<Command>,
    staged_surface: Option<SurfaceDef>,
    media_root: Option<PathBuf>,
}

impl GraphStageSession {
    pub fn track_id(&self) -> TrackId {
        self.track_id
    }

    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    pub fn playing_revision(&self) -> u64 {
        self.playing_revision
    }

    pub fn editing_scratch(&self) -> &Project {
        &self.editing_scratch
    }

    pub fn staged_commands(&self) -> &[Command] {
        &self.staged_commands
    }

    pub fn staged_surface(&self) -> Option<&SurfaceDef> {
        self.staged_surface.as_ref()
    }

    pub fn is_stale(&self, current_revision: u64) -> bool {
        current_revision != self.playing_revision
    }

    pub fn stage_command(&mut self, cmd: Command) -> Result<(), LoomStageError> {
        let mut next = self.editing_scratch.snapshot();
        let mut history = History::new();
        history
            .commit_changes(&mut next, cmd.clone())
            .map_err(|err| LoomStageError::CommandFailed(err.to_string()))?;
        self.editing_scratch = next;
        self.staged_commands.push(cmd);
        Ok(())
    }

    pub fn auto_weave_surface(&mut self, cols: u16) -> Result<SurfaceDef, LoomStageError> {
        let surface = AutoWeaveSurface::synthesize(&self.editing_scratch, self.device_id, cols)?;
        let cmd = Command::SetDeviceSurface {
            device: self.device_id,
            surface: Some(surface.clone()),
        };
        let mut next = self.editing_scratch.snapshot();
        let mut history = History::new();
        history
            .commit_changes(&mut next, cmd)
            .map_err(|err| LoomStageError::SurfaceInvalid(err.to_string()))?;
        self.editing_scratch = next;
        self.staged_surface = Some(surface.clone());
        Ok(surface)
    }

    pub fn audition_pair(&self, live: &Project, duration_secs: f32) -> AuditionPair {
        render_audition_pair(
            live,
            &self.editing_scratch,
            self.media_root.as_deref(),
            duration_secs,
        )
    }
}

pub struct AutoWeaveSurface;

impl AutoWeaveSurface {
    pub fn synthesize(
        project: &Project,
        device_id: DeviceId,
        cols: u16,
    ) -> Result<SurfaceDef, LoomStageError> {
        if cols == 0 || cols > MAX_SURFACE_COLUMNS {
            return Err(LoomStageError::InvalidColumns(cols));
        }
        let device = project
            .device(device_id)
            .ok_or(LoomStageError::MissingDevice(device_id))?;

        let mut specs = collect_device_surface_specs(project, device);
        let max_param_controls = MAX_SURFACE_CONTROLS.saturating_sub(1);
        specs.truncate(max_param_controls);

        let mut packer = GridPacker::new(cols);
        let mut controls = Vec::with_capacity(specs.len() + 1);

        if specs.is_empty() {
            let label = sanitize_label(
                device
                    .inner
                    .as_deref()
                    .filter(|suite| !suite.name.trim().is_empty())
                    .map_or(device.kind.as_str(), |suite| suite.name.as_str()),
            );
            let (col, row) = packer.place(1, 1)?;
            controls.push(SurfaceControlDef {
                kind: SurfaceWidgetKind::Label,
                col,
                row,
                col_span: 1,
                row_span: 1,
                target_param: None,
                label,
            });
        } else {
            for spec in specs {
                let (col, row) = packer.place(1, 1)?;
                controls.push(SurfaceControlDef {
                    kind: spec.kind,
                    col,
                    row,
                    col_span: 1,
                    row_span: 1,
                    target_param: Some(spec.key),
                    label: spec.label,
                });
            }
        }

        if controls.len() < MAX_SURFACE_CONTROLS {
            if let Ok((col, row)) = packer.place(1, 1) {
                controls.push(SurfaceControlDef {
                    kind: SurfaceWidgetKind::Meter,
                    col,
                    row,
                    col_span: 1,
                    row_span: 1,
                    target_param: None,
                    label: "Out".to_owned(),
                });
            }
        }

        let rows = packer.rows().max(1);
        SurfaceDef::new(cols, rows, controls)
            .map_err(|err| LoomStageError::SurfaceInvalid(err.to_string()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalDiffSummary {
    pub label: String,
    pub base_revision: u64,
    pub command_count: usize,
    pub tracks_touched: Vec<TrackId>,
    pub clips_touched: Vec<ClipId>,
    pub notes_added: usize,
    pub notes_removed: usize,
    pub notes_modified: usize,
    pub devices_touched: Vec<DeviceId>,
    pub has_changes: bool,
}

impl ProposalDiffSummary {
    pub fn is_stale(&self, current_revision: u64) -> bool {
        current_revision != self.base_revision
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalCommitReport {
    pub label: String,
    pub base_revision: u64,
    pub new_revision: u64,
    pub command_count: usize,
    pub diff: ProposalDiffSummary,
}

#[derive(Debug)]
pub struct ProposalStageSession {
    pub base_revision: u64,
    pub label: String,
    pub commands: Vec<Command>,
    scratch: Project,
    diff: ProposalDiffSummary,
    media_root: Option<PathBuf>,
}

impl ProposalStageSession {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn base_revision(&self) -> u64 {
        self.base_revision
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn scratch(&self) -> &Project {
        &self.scratch
    }

    pub fn diff_summary(&self) -> &ProposalDiffSummary {
        &self.diff
    }

    pub fn is_stale(&self, current_revision: u64) -> bool {
        current_revision != self.base_revision
    }

    pub fn audition_pair(&self, live: &Project, duration_secs: f32) -> AuditionPair {
        render_audition_pair(
            live,
            &self.scratch,
            self.media_root.as_deref(),
            duration_secs,
        )
    }

    pub fn try_audition_pair(
        &self,
        live: &Project,
        duration_secs: f32,
    ) -> Result<AuditionPair, LoomStageError> {
        try_render_audition_pair(
            live,
            &self.scratch,
            self.media_root.as_deref(),
            duration_secs,
        )
    }

    pub fn discard(self) {
        drop(self);
    }
}

#[derive(Debug)]
pub enum LoomStage {
    Pool(Box<PoolStageSession>),
    Graph(Box<GraphStageSession>),
    Proposal(Box<ProposalStageSession>),
}

impl LoomStage {
    pub fn base_revision(&self) -> u64 {
        match self {
            Self::Pool(session) => session.base_revision(),
            Self::Graph(session) => session.playing_revision(),
            Self::Proposal(session) => session.base_revision,
        }
    }

    pub fn is_stale(&self, current_revision: u64) -> bool {
        current_revision != self.base_revision()
    }

    pub fn scratch(&self) -> &Project {
        match self {
            Self::Pool(session) => session.scratch(),
            Self::Graph(session) => session.editing_scratch(),
            Self::Proposal(session) => session.scratch(),
        }
    }

    pub fn audition_pair(&self, live: &Project, duration_secs: f32) -> AuditionPair {
        match self {
            Self::Pool(session) => session.audition_pair(live, duration_secs),
            Self::Graph(session) => session.audition_pair(live, duration_secs),
            Self::Proposal(session) => session.audition_pair(live, duration_secs),
        }
    }
}

impl Studio {
    fn check_loom_ready(&self) -> Result<(), LoomStageError> {
        if !self.is_open() {
            return Err(LoomStageError::NoProject);
        }
        if self.lifecycle.replacing_or_closing() || self.editor.busy() {
            return Err(LoomStageError::Busy);
        }
        Ok(())
    }

    pub fn begin_pool_stage(
        &self,
        pool_id: ClipPoolId,
    ) -> Result<PoolStageSession, LoomStageError> {
        self.check_loom_ready()?;
        if !self.project.clip_pools().contains_key(&pool_id) {
            return Err(LoomStageError::MissingPool(pool_id));
        }
        let member_ids = self.project.pool_members(pool_id);
        let mut members = Vec::with_capacity(member_ids.len());
        for clip_id in member_ids {
            if let Some((track_id, start_tick)) = clip_location(&self.project, clip_id) {
                members.push(PoolMemberTarget {
                    clip_id,
                    track_id,
                    start_tick,
                    action: MemberCommitAction::SyncLinked,
                });
            }
        }
        let base_snapshot = self.project.snapshot();
        let scratch = base_snapshot.snapshot();
        Ok(PoolStageSession {
            pool_id,
            base_revision: self.revision,
            base_snapshot,
            scratch,
            members,
            staged_commands: Vec::new(),
            media_root: self.folder.clone(),
        })
    }

    pub fn commit_pool_stage(
        &mut self,
        session: PoolStageSession,
    ) -> Result<LoomCommitReport, LoomStageError> {
        self.check_loom_ready()?;
        if self.revision != session.base_revision {
            return Err(LoomStageError::StaleRevision {
                expected: session.base_revision,
                current: self.revision,
            });
        }
        let commands = session.build_commit_commands(true)?;
        if commands.is_empty() {
            return Err(LoomStageError::EmptyStage);
        }

        let mut synced_clips = Vec::new();
        let mut branched_clips = Vec::new();
        for member in &session.members {
            match member.action {
                MemberCommitAction::SyncLinked => synced_clips.push(member.clip_id),
                MemberCommitAction::BranchUnique => branched_clips.push(member.clip_id),
            }
        }

        let command_count = commands.len();
        dry_run_batch(&self.project, &commands)?;
        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "pool stage batch produced no changes".to_owned());
            return Err(LoomStageError::CommandFailed(reason));
        }

        Ok(LoomCommitReport {
            pool_id: session.pool_id,
            base_revision: session.base_revision,
            new_revision: self.revision,
            synced_clips,
            branched_clips,
            command_count,
        })
    }

    pub fn begin_graph_stage(
        &self,
        track_id: TrackId,
        device_id: DeviceId,
    ) -> Result<GraphStageSession, LoomStageError> {
        self.check_loom_ready()?;
        let track = self
            .project
            .track(track_id)
            .ok_or(LoomStageError::MissingTrack(track_id))?;
        if self.project.device(device_id).is_none() {
            return Err(LoomStageError::MissingDevice(device_id));
        }
        if !track_contains_device(track, device_id) {
            return Err(LoomStageError::DeviceNotOnTrack {
                track: track_id,
                device: device_id,
            });
        }
        Ok(GraphStageSession {
            track_id,
            device_id,
            playing_revision: self.revision,
            editing_scratch: self.project.snapshot(),
            staged_commands: Vec::new(),
            staged_surface: None,
            media_root: self.folder.clone(),
        })
    }

    pub fn commit_graph_stage(
        &mut self,
        session: GraphStageSession,
        timing: CommitTiming,
    ) -> Result<GraphCommitReport, LoomStageError> {
        self.check_loom_ready()?;
        if self.revision != session.playing_revision {
            return Err(LoomStageError::StaleRevision {
                expected: session.playing_revision,
                current: self.revision,
            });
        }
        let swap_tick = timing.resolve_swap_tick(self.editor.play_start())?;

        let mut commands = session.staged_commands;
        let surface_applied = if let Some(surface) = session.staged_surface {
            commands.push(Command::SetDeviceSurface {
                device: session.device_id,
                surface: Some(surface),
            });
            true
        } else {
            false
        };
        if commands.is_empty() {
            return Err(LoomStageError::EmptyStage);
        }

        let command_count = commands.len();
        dry_run_batch(&self.project, &commands)?;
        let should_defer = matches!(timing, CommitTiming::NextBar { .. })
            && self.play_requested()
            && self
                .audio()
                .is_some_and(|status| status.playing && status.position < swap_tick);
        if should_defer {
            self.pending_graph_commits.push(PendingGraphCommit {
                swap_tick,
                commands,
            });
            return Ok(GraphCommitReport {
                track_id: session.track_id,
                device_id: session.device_id,
                playing_revision: session.playing_revision,
                new_revision: self.revision,
                timing,
                swap_tick,
                surface_applied,
                command_count,
            });
        }
        let applied = self.commit(Command::Batch(commands));
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "graph stage batch produced no changes".to_owned());
            return Err(LoomStageError::CommandFailed(reason));
        }

        Ok(GraphCommitReport {
            track_id: session.track_id,
            device_id: session.device_id,
            playing_revision: session.playing_revision,
            new_revision: self.revision,
            timing,
            swap_tick,
            surface_applied,
            command_count,
        })
    }

    pub fn pending_graph_commits(&self) -> usize {
        self.pending_graph_commits.len()
    }

    pub fn next_pending_graph_swap_tick(&self) -> Option<Tick> {
        self.pending_graph_commits
            .iter()
            .map(|entry| entry.swap_tick)
            .min()
    }

    pub(super) fn flush_pending_graph_commits(&mut self, position: Tick, playing: bool) {
        if self.pending_graph_commits.is_empty() {
            return;
        }
        if !self.is_open() {
            self.pending_graph_commits.clear();
            return;
        }
        let mut ready = Vec::new();
        let mut remaining = Vec::new();
        for entry in std::mem::take(&mut self.pending_graph_commits) {
            if !playing || position >= entry.swap_tick {
                ready.push(entry);
            } else {
                remaining.push(entry);
            }
        }
        self.pending_graph_commits = remaining;
        for entry in ready {
            let _ = self.commit(Command::Batch(entry.commands));
        }
    }

    pub fn begin_proposal_stage(
        &self,
        label: impl Into<String>,
        commands: Vec<Command>,
    ) -> Result<ProposalStageSession, LoomStageError> {
        self.begin_proposal_stage_at(self.revision, label, commands)
    }

    pub fn begin_proposal_stage_at(
        &self,
        base_revision: u64,
        label: impl Into<String>,
        commands: Vec<Command>,
    ) -> Result<ProposalStageSession, LoomStageError> {
        self.check_loom_ready()?;
        if base_revision != self.revision {
            return Err(LoomStageError::StaleRevision {
                expected: base_revision,
                current: self.revision,
            });
        }
        if commands.is_empty() {
            return Err(LoomStageError::EmptyStage);
        }
        let mut scratch = self.project.snapshot();
        let mut history = History::new();
        let changes = history
            .commit_changes(&mut scratch, Command::Batch(commands.clone()))
            .map_err(|err| LoomStageError::CommandFailed(err.to_string()))?;
        if changes.is_none() {
            return Err(LoomStageError::EmptyStage);
        }
        let label = label.into();
        let diff = compute_proposal_diff(
            &label,
            base_revision,
            commands.len(),
            &self.project,
            &scratch,
        );
        Ok(ProposalStageSession {
            base_revision,
            label,
            commands,
            scratch,
            diff,
            media_root: self.folder.clone(),
        })
    }

    pub fn commit_proposal_stage(
        &mut self,
        session: ProposalStageSession,
    ) -> Result<ProposalCommitReport, LoomStageError> {
        self.check_loom_ready()?;
        if self.revision != session.base_revision {
            return Err(LoomStageError::StaleRevision {
                expected: session.base_revision,
                current: self.revision,
            });
        }
        if session.commands.is_empty() {
            return Err(LoomStageError::EmptyStage);
        }

        let command_count = session.commands.len();
        dry_run_batch(&self.project, &session.commands)?;
        let applied = self.commit(Command::Batch(session.commands));
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "proposal batch produced no changes".to_owned());
            return Err(LoomStageError::CommandFailed(reason));
        }

        Ok(ProposalCommitReport {
            label: session.label,
            base_revision: session.base_revision,
            new_revision: self.revision,
            command_count,
            diff: session.diff,
        })
    }

    pub fn pending_proposals(&self) -> &BTreeMap<ProposalId, ProposalStageSession> {
        &self.pending_proposals
    }

    pub fn stage_proposal_at(
        &mut self,
        base_revision: u64,
        label: impl Into<String>,
        commands: Vec<Command>,
    ) -> Result<ProposalId, LoomStageError> {
        let session = self.begin_proposal_stage_at(base_revision, label, commands)?;
        let id = self.next_proposal_id;
        self.next_proposal_id = self.next_proposal_id.saturating_add(1);
        self.pending_proposals.insert(id, session);
        Ok(id)
    }

    pub fn accept_proposal(
        &mut self,
        id: ProposalId,
    ) -> Result<ProposalCommitReport, LoomStageError> {
        self.check_loom_ready()?;
        let base_revision = self
            .pending_proposals
            .get(&id)
            .ok_or(LoomStageError::MissingProposal(id))?
            .base_revision;
        if self.revision != base_revision {
            return Err(LoomStageError::StaleRevision {
                expected: base_revision,
                current: self.revision,
            });
        }
        let session = self
            .pending_proposals
            .remove(&id)
            .ok_or(LoomStageError::MissingProposal(id))?;
        self.commit_proposal_stage(session)
    }

    pub fn discard_proposal(&mut self, id: ProposalId) -> Option<ProposalStageSession> {
        self.pending_proposals.remove(&id)
    }
}

fn dry_run_batch(project: &Project, commands: &[Command]) -> Result<(), LoomStageError> {
    let mut scratch = project.snapshot();
    let mut history = History::new();
    let changes = history
        .commit_changes(&mut scratch, Command::Batch(commands.to_vec()))
        .map_err(|err| LoomStageError::CommandFailed(err.to_string()))?;
    if changes.is_none() {
        return Err(LoomStageError::EmptyStage);
    }
    Ok(())
}

fn clip_location(project: &Project, id: ClipId) -> Option<(TrackId, Tick)> {
    if let Some(clip) = project.clips().get(&id) {
        return Some((clip.track, clip.start));
    }
    if let Some(clip) = project.note_clip(id) {
        return Some((clip.track, clip.start));
    }
    for (slot, entry) in project.launcher_slots() {
        if entry.id() == id {
            return Some((slot.track, Tick::ZERO));
        }
    }
    None
}

fn find_note_clip(project: &Project, id: ClipId) -> Option<&NoteClip> {
    if let Some(clip) = project.note_clip(id) {
        return Some(clip);
    }
    project
        .launcher_slots()
        .values()
        .find_map(|entry| match entry {
            LauncherClip::Notes(clip) if clip.id == id => Some(clip),
            _ => None,
        })
}

fn find_audio_clip(project: &Project, id: ClipId) -> Option<&purloom_core::Clip> {
    if let Some(clip) = project.clips().get(&id) {
        return Some(clip);
    }
    project
        .launcher_slots()
        .values()
        .find_map(|entry| match entry {
            LauncherClip::Audio(clip) if clip.id == id => Some(clip),
            _ => None,
        })
}

fn diff_notes(before: &[Note], after: &[Note]) -> (usize, usize, usize) {
    let before_map: BTreeMap<NoteId, (Tick, Tick, u8, u8)> = before
        .iter()
        .map(|n| (n.id, (n.start, n.length, n.key, n.velocity)))
        .collect();
    let after_map: BTreeMap<NoteId, (Tick, Tick, u8, u8)> = after
        .iter()
        .map(|n| (n.id, (n.start, n.length, n.key, n.velocity)))
        .collect();

    let mut added = 0_usize;
    let mut removed = 0_usize;
    let mut modified = 0_usize;

    for (id, value) in &after_map {
        match before_map.get(id) {
            None => added += 1,
            Some(prev) if prev != value => modified += 1,
            Some(_) => {}
        }
    }
    for id in before_map.keys() {
        if !after_map.contains_key(id) {
            removed += 1;
        }
    }
    (added, removed, modified)
}

fn retarget_pool_command(
    cmd: &Command,
    branched: &BTreeSet<ClipId>,
    sync_anchor: ClipId,
    base: &Project,
) -> Command {
    match cmd {
        Command::AddNotes { clip, notes } if branched.contains(clip) => Command::AddNotes {
            clip: sync_anchor,
            notes: notes.clone(),
        },
        Command::SetNotes { clip, notes } if branched.contains(clip) => Command::SetNotes {
            clip: sync_anchor,
            notes: notes.clone(),
        },
        Command::RemoveNotes { clip, ids } if branched.contains(clip) => {
            let mapped = map_note_ids_across_clips(base, *clip, sync_anchor, ids);
            Command::RemoveNotes {
                clip: sync_anchor,
                ids: mapped,
            }
        }
        Command::EditNotes { clip, notes } if branched.contains(clip) => {
            let mapped = map_edited_notes_across_clips(base, *clip, sync_anchor, notes);
            Command::EditNotes {
                clip: sync_anchor,
                notes: mapped,
            }
        }
        Command::ResizeNoteClip { id, length } if branched.contains(id) => {
            Command::ResizeNoteClip {
                id: sync_anchor,
                length: *length,
            }
        }
        Command::TrimClip {
            id,
            start,
            source_offset,
            source_frames,
        } if branched.contains(id) => Command::TrimClip {
            id: sync_anchor,
            start: *start,
            source_offset: *source_offset,
            source_frames: *source_frames,
        },
        Command::SetClipStretch { id, length } if branched.contains(id) => {
            Command::SetClipStretch {
                id: sync_anchor,
                length: *length,
            }
        }
        Command::SetClipMixProps { clip, props } if branched.contains(clip) => {
            Command::SetClipMixProps {
                clip: sync_anchor,
                props: *props,
            }
        }
        Command::SetClipWarpSpec { clip, warp } if branched.contains(clip) => {
            Command::SetClipWarpSpec {
                clip: sync_anchor,
                warp: warp.clone(),
            }
        }
        Command::SetClipColor { clip, color } if branched.contains(clip) => {
            Command::SetClipColor {
                clip: sync_anchor,
                color: *color,
            }
        }
        Command::Batch(items) => Command::Batch(
            items
                .iter()
                .map(|item| retarget_pool_command(item, branched, sync_anchor, base))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn map_note_ids_across_clips(
    project: &Project,
    from: ClipId,
    to: ClipId,
    ids: &[NoteId],
) -> Vec<NoteId> {
    let (Some(src), Some(dst)) = (find_note_clip(project, from), find_note_clip(project, to))
    else {
        return ids.to_vec();
    };
    let mut used = vec![false; dst.notes().len()];
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        let Some(note) = src.notes().iter().find(|n| n.id == id) else {
            out.push(id);
            continue;
        };
        let target_tuple = (note.start, note.length, note.key, note.velocity);
        if let Some(idx) =
            dst.notes().iter().enumerate().position(|(i, n)| {
                !used[i] && (n.start, n.length, n.key, n.velocity) == target_tuple
            })
        {
            used[idx] = true;
            out.push(dst.notes()[idx].id);
        } else {
            out.push(id);
        }
    }
    out
}

fn map_edited_notes_across_clips(
    project: &Project,
    from: ClipId,
    to: ClipId,
    notes: &[Note],
) -> Vec<Note> {
    let (Some(src), Some(dst)) = (find_note_clip(project, from), find_note_clip(project, to))
    else {
        return notes.to_vec();
    };
    let mut used = vec![false; dst.notes().len()];
    let mut out = Vec::with_capacity(notes.len());
    for edited in notes {
        let Some(orig) = src.notes().iter().find(|n| n.id == edited.id) else {
            out.push(*edited);
            continue;
        };
        let orig_tuple = (orig.start, orig.length, orig.key, orig.velocity);
        if let Some(idx) = dst
            .notes()
            .iter()
            .enumerate()
            .position(|(i, n)| !used[i] && (n.start, n.length, n.key, n.velocity) == orig_tuple)
        {
            used[idx] = true;
            out.push(Note {
                id: dst.notes()[idx].id,
                ..*edited
            });
        } else {
            out.push(*edited);
        }
    }
    out
}

fn track_contains_device(track: &Track, target: DeviceId) -> bool {
    fn device_contains(device: &Device, target: DeviceId) -> bool {
        if device.id == target {
            return true;
        }
        device
            .inner
            .as_deref()
            .is_some_and(|suite| suite.nodes.iter().any(|node| device_contains(node, target)))
    }
    track
        .devices
        .iter()
        .any(|device| device_contains(device, target))
}

struct SurfaceParamSpec {
    key: ParamKey,
    label: String,
    kind: SurfaceWidgetKind,
}

fn collect_device_surface_specs(project: &Project, device: &Device) -> Vec<SurfaceParamSpec> {
    let mut specs = Vec::new();
    let mut seen = BTreeSet::new();

    if let Some(suite) = device.inner.as_deref() {
        for exposed in &suite.exposed {
            if !seen.insert(exposed.key.clone()) {
                continue;
            }
            let addr = Addr {
                device: device.id,
                key: exposed.key.clone(),
            };
            let def = project
                .resolve(&addr)
                .and_then(|leaf| {
                    project
                        .device(leaf.device)
                        .and_then(|node| lookup_param_def(node, &leaf.key))
                })
                .or_else(|| {
                    project
                        .device(exposed.node)
                        .and_then(|node| lookup_param_def(node, &exposed.target))
                });
            let kind = def.map_or(SurfaceWidgetKind::Knob, widget_kind_for_param);
            let raw_label = if exposed.name.trim().is_empty() {
                exposed.key.as_str()
            } else {
                exposed.name.as_str()
            };
            specs.push(SurfaceParamSpec {
                key: exposed.key.clone(),
                label: sanitize_label(raw_label),
                kind,
            });
        }
        if specs.is_empty() {
            for node in &suite.nodes {
                for spec in collect_leaf_param_specs(node) {
                    if seen.insert(spec.key.clone()) {
                        specs.push(spec);
                    }
                }
            }
        }
    } else {
        for spec in collect_leaf_param_specs(device) {
            if seen.insert(spec.key.clone()) {
                specs.push(spec);
            }
        }
    }

    specs
}

fn collect_leaf_param_specs(device: &Device) -> Vec<SurfaceParamSpec> {
    let mut specs = Vec::new();
    let mut seen = BTreeSet::new();
    let registry = device_params::registry();
    let (kind, version) = (device.kind.as_str(), device.module_version);
    let defs: Option<&[ParameterDefinition]> = registry
        .module(kind, version)
        .map(|module| module.description.params.definitions())
        .or_else(|| {
            registry
                .get(kind, version)
                .map(|entry| entry.parameters.definitions())
        });

    if let Some(defs) = defs {
        for def in defs {
            if let Ok(key) = ParamKey::new(def.id().as_str()) {
                if seen.insert(key.clone()) {
                    specs.push(SurfaceParamSpec {
                        key,
                        label: sanitize_label(def.name()),
                        kind: widget_kind_for_param(def),
                    });
                }
            }
        }
    }

    for key in device.params.keys() {
        if seen.insert(key.clone()) {
            specs.push(SurfaceParamSpec {
                key: key.clone(),
                label: sanitize_label(key.as_str()),
                kind: SurfaceWidgetKind::Knob,
            });
        }
    }

    specs
}

fn lookup_param_def(device: &Device, key: &ParamKey) -> Option<&'static ParameterDefinition> {
    let registry = device_params::registry();
    let (kind, version) = (device.kind.as_str(), device.module_version);
    if let Some(module) = registry.module(kind, version) {
        return module.description.params.get(key.as_str());
    }
    registry.get(kind, version)?.parameters.get(key.as_str())
}

fn widget_kind_for_param(def: &ParameterDefinition) -> SurfaceWidgetKind {
    let spec = def.spec();
    match spec.curve() {
        Curve::Stepped { levels: 2 } => return SurfaceWidgetKind::Toggle,
        Curve::Stepped { .. } => return SurfaceWidgetKind::SteppedSelector,
        Curve::Linear | Curve::Exponential => {}
    }
    if def.unit() == Unit::Bipolar
        || (spec.min() < 0.0 && spec.max() > 0.0 && (spec.min() + spec.max()).abs() <= 1e-3)
    {
        return SurfaceWidgetKind::BipolarKnob;
    }
    let id_lower = def.id().as_str().to_ascii_lowercase();
    if def.unit() == Unit::Decibels
        && (id_lower.contains("gain") || id_lower.contains("level") || id_lower.contains("vol"))
    {
        return SurfaceWidgetKind::VerticalFader;
    }
    SurfaceWidgetKind::Knob
}

fn sanitize_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    let source = if cleaned.is_empty() {
        "Param"
    } else {
        cleaned.as_str()
    };
    let mut end = source.len().min(MAX_SURFACE_LABEL_BYTES);
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    source[..end].to_owned()
}

struct GridPacker {
    cols: u16,
    rows: u16,
    occupied: Vec<bool>,
}

impl GridPacker {
    fn new(cols: u16) -> Self {
        Self {
            cols,
            rows: 0,
            occupied: Vec::new(),
        }
    }

    fn rows(&self) -> u16 {
        self.rows
    }

    fn ensure_rows(&mut self, needed: u16) -> Result<(), LoomStageError> {
        if needed > MAX_SURFACE_ROWS {
            return Err(LoomStageError::SurfaceInvalid(format!(
                "grid rows {needed} exceed maximum {MAX_SURFACE_ROWS}"
            )));
        }
        if needed > self.rows {
            self.rows = needed;
            self.occupied
                .resize(usize::from(self.cols) * usize::from(self.rows), false);
        }
        Ok(())
    }

    fn can_fit(&self, col: u16, row: u16, col_span: u16, row_span: u16) -> bool {
        if col + col_span > self.cols || row + row_span > self.rows {
            return false;
        }
        for r in row..row + row_span {
            for c in col..col + col_span {
                let idx = usize::from(r) * usize::from(self.cols) + usize::from(c);
                if self.occupied[idx] {
                    return false;
                }
            }
        }
        true
    }

    fn mark(&mut self, col: u16, row: u16, col_span: u16, row_span: u16) {
        for r in row..row + row_span {
            for c in col..col + col_span {
                let idx = usize::from(r) * usize::from(self.cols) + usize::from(c);
                self.occupied[idx] = true;
            }
        }
    }

    fn place(&mut self, col_span: u16, row_span: u16) -> Result<(u16, u16), LoomStageError> {
        let mut row = 0_u16;
        loop {
            self.ensure_rows(row.saturating_add(row_span))?;
            for col in 0..=self.cols.saturating_sub(col_span) {
                if self.can_fit(col, row, col_span, row_span) {
                    self.mark(col, row, col_span, row_span);
                    return Ok((col, row));
                }
            }
            row = row
                .checked_add(1)
                .ok_or_else(|| LoomStageError::SurfaceInvalid("surface row overflow".to_owned()))?;
        }
    }
}

fn collect_all_devices(project: &Project) -> BTreeMap<DeviceId, (TrackId, &Device)> {
    fn walk<'a>(
        track_id: TrackId,
        device: &'a Device,
        out: &mut BTreeMap<DeviceId, (TrackId, &'a Device)>,
    ) {
        out.insert(device.id, (track_id, device));
        if let Some(suite) = device.inner.as_deref() {
            for node in &suite.nodes {
                walk(track_id, node, out);
            }
        }
    }
    let mut map = BTreeMap::new();
    for track in project.tracks() {
        for device in &track.devices {
            walk(track.id, device, &mut map);
        }
    }
    map
}

fn collect_all_note_clips(project: &Project) -> BTreeMap<ClipId, (TrackId, &NoteClip)> {
    let mut map = BTreeMap::new();
    for (&id, clip) in project.note_clips() {
        map.insert(id, (clip.track, clip));
    }
    for (slot, entry) in project.launcher_slots() {
        if let LauncherClip::Notes(clip) = entry {
            map.insert(clip.id, (slot.track, clip));
        }
    }
    map
}

fn collect_all_audio_clips(project: &Project) -> BTreeMap<ClipId, (TrackId, &purloom_core::Clip)> {
    let mut map = BTreeMap::new();
    for (&id, clip) in project.clips() {
        map.insert(id, (clip.track, clip));
    }
    for (slot, entry) in project.launcher_slots() {
        if let LauncherClip::Audio(clip) = entry {
            map.insert(clip.id, (slot.track, clip));
        }
    }
    map
}

fn compute_proposal_diff(
    label: &str,
    base_revision: u64,
    command_count: usize,
    before: &Project,
    after: &Project,
) -> ProposalDiffSummary {
    let mut tracks_touched = BTreeSet::new();
    let mut clips_touched = BTreeSet::new();
    let mut devices_touched = BTreeSet::new();
    let mut notes_added = 0_usize;
    let mut notes_removed = 0_usize;
    let mut notes_modified = 0_usize;

    let before_tracks: BTreeMap<TrackId, &Track> =
        before.tracks().iter().map(|t| (t.id, t)).collect();
    let after_tracks: BTreeMap<TrackId, &Track> =
        after.tracks().iter().map(|t| (t.id, t)).collect();
    for (&id, &track) in &before_tracks {
        match after_tracks.get(&id) {
            None => {
                tracks_touched.insert(id);
            }
            Some(&other) if other != track => {
                tracks_touched.insert(id);
            }
            Some(_) => {}
        }
    }
    for &id in after_tracks.keys() {
        if !before_tracks.contains_key(&id) {
            tracks_touched.insert(id);
        }
    }

    let before_notes = collect_all_note_clips(before);
    let after_notes = collect_all_note_clips(after);
    for (&id, &(track, clip)) in &before_notes {
        match after_notes.get(&id) {
            None => {
                clips_touched.insert(id);
                tracks_touched.insert(track);
                notes_removed += clip.notes().len();
            }
            Some(&(after_track, after_clip)) => {
                let (added, removed, modified) = diff_notes(clip.notes(), after_clip.notes());
                notes_added += added;
                notes_removed += removed;
                notes_modified += modified;
                if clip != after_clip
                    || before.clip_mix_props(id) != after.clip_mix_props(id)
                    || before.share_mode(id) != after.share_mode(id)
                {
                    clips_touched.insert(id);
                    tracks_touched.insert(track);
                    tracks_touched.insert(after_track);
                }
            }
        }
    }
    for (&id, &(track, clip)) in &after_notes {
        if !before_notes.contains_key(&id) {
            clips_touched.insert(id);
            tracks_touched.insert(track);
            notes_added += clip.notes().len();
        }
    }

    let before_audio = collect_all_audio_clips(before);
    let after_audio = collect_all_audio_clips(after);
    for (&id, &(track, clip)) in &before_audio {
        match after_audio.get(&id) {
            None => {
                clips_touched.insert(id);
                tracks_touched.insert(track);
            }
            Some(&(after_track, after_clip)) => {
                if clip != after_clip
                    || before.clip_mix_props(id) != after.clip_mix_props(id)
                    || before.clip_warp_spec(id) != after.clip_warp_spec(id)
                    || before.share_mode(id) != after.share_mode(id)
                {
                    clips_touched.insert(id);
                    tracks_touched.insert(track);
                    tracks_touched.insert(after_track);
                }
            }
        }
    }
    for (&id, &(track, _)) in &after_audio {
        if !before_audio.contains_key(&id) {
            clips_touched.insert(id);
            tracks_touched.insert(track);
        }
    }

    let before_devices = collect_all_devices(before);
    let after_devices = collect_all_devices(after);
    for (&id, &(track, dev)) in &before_devices {
        match after_devices.get(&id) {
            None => {
                devices_touched.insert(id);
                tracks_touched.insert(track);
            }
            Some(&(after_track, after_dev)) => {
                if dev != after_dev || before.device_surface(id) != after.device_surface(id) {
                    devices_touched.insert(id);
                    tracks_touched.insert(track);
                    tracks_touched.insert(after_track);
                }
            }
        }
    }
    for (&id, &(track, _)) in &after_devices {
        if !before_devices.contains_key(&id) {
            devices_touched.insert(id);
            tracks_touched.insert(track);
        }
    }

    ProposalDiffSummary {
        label: label.to_owned(),
        base_revision,
        command_count,
        tracks_touched: tracks_touched.into_iter().collect(),
        clips_touched: clips_touched.into_iter().collect(),
        notes_added,
        notes_removed,
        notes_modified,
        devices_touched: devices_touched.into_iter().collect(),
        has_changes: before != after,
    }
}

fn render_audition_pair(
    live: &Project,
    staged: &Project,
    media_root: Option<&Path>,
    duration_secs: f32,
) -> AuditionPair {
    match try_render_audition_pair(live, staged, media_root, duration_secs) {
        Ok(pair) => pair,
        Err(_) => AuditionPair {
            sample_rate: live.preferred_sample_rate(),
            channels: 2,
            frames: 0,
            original: Vec::new(),
            staged: Vec::new(),
            rms_original: 0.0,
            rms_staged: 0.0,
            max_abs_diff: 0.0,
        },
    }
}

fn try_render_audition_pair(
    live: &Project,
    staged: &Project,
    media_root: Option<&Path>,
    duration_secs: f32,
) -> Result<AuditionPair, LoomStageError> {
    let sample_rate = live.preferred_sample_rate();
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return Ok(AuditionPair {
            sample_rate,
            channels: 2,
            frames: 0,
            original: Vec::new(),
            staged: Vec::new(),
            rms_original: 0.0,
            rms_staged: 0.0,
            max_abs_diff: 0.0,
        });
    }
    let clamped_secs = duration_secs.clamp(MIN_AUDITION_SECS, MAX_AUDITION_SECS);
    let frames = ((f64::from(clamped_secs) * f64::from(sample_rate)).round() as usize).max(1);

    let original = render_project_window(live, media_root, sample_rate, frames)?;
    let staged_buf = render_project_window(staged, media_root, sample_rate, frames)?;

    let rms_original = buffer_rms(&original);
    let rms_staged = buffer_rms(&staged_buf);
    let max_abs_diff = original
        .iter()
        .zip(&staged_buf)
        .map(|(&a, &b)| (a - b).abs())
        .fold(0.0_f32, f32::max);

    Ok(AuditionPair {
        sample_rate,
        channels: 2,
        frames,
        original,
        staged: staged_buf,
        rms_original,
        rms_staged,
        max_abs_diff,
    })
}

fn render_project_window(
    project: &Project,
    media_root: Option<&Path>,
    sample_rate: u32,
    frames: usize,
) -> Result<Vec<f32>, LoomStageError> {
    let mut store = AssetStore::new(
        media_root.map(Path::to_path_buf).unwrap_or_default(),
        DEFAULT_BUDGET_BYTES,
    );
    if media_root.is_some() {
        let _ = prepare_assets(project, &mut store, sample_rate);
    }
    let compiled = compile(project, &store, device_params::registry(), sample_rate)
        .map_err(|err| LoomStageError::AuditionFailed(err.to_string()))?;
    render_offline(EngineConfig::new(sample_rate), compiled.plan, frames)
        .map_err(|err| LoomStageError::AuditionFailed(err.to_string()))
}

fn buffer_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s);
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use purloom_core::{Command, Project};

    use super::*;
    use crate::studio::Services;

    #[test]
    fn proposal_inbox_stages_without_mutating_project_and_enforces_revision() {
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("."),
            Services::headless(),
        );
        let base_rev = studio.revision();
        assert_eq!(studio.project().tracks().len(), 0);

        let id1 = studio
            .stage_proposal_at(
                base_rev,
                "Add Drum Track",
                vec![Command::AddTrack {
                    name: "Drums".to_owned(),
                }],
            )
            .unwrap();
        assert_eq!(studio.revision(), base_rev);
        assert_eq!(studio.project().tracks().len(), 0);
        let session = studio.pending_proposals().get(&id1).unwrap();
        assert_eq!(session.label(), "Add Drum Track");
        assert_eq!(session.base_revision(), base_rev);
        assert_eq!(session.commands().len(), 1);

        let id2 = studio
            .stage_proposal_at(
                base_rev,
                "Add Bass Track",
                vec![Command::AddTrack {
                    name: "Bass".to_owned(),
                }],
            )
            .unwrap();
        assert_ne!(id1, id2);
        assert_eq!(studio.pending_proposals().len(), 2);

        let report = studio.accept_proposal(id1).unwrap();
        assert_eq!(report.label, "Add Drum Track");
        assert_eq!(report.base_revision, base_rev);
        assert_eq!(report.new_revision, base_rev + 1);
        assert_eq!(studio.project().tracks().len(), 1);
        assert!(!studio.pending_proposals().contains_key(&id1));

        assert_eq!(
            studio.accept_proposal(id2),
            Err(LoomStageError::StaleRevision {
                expected: base_rev,
                current: base_rev + 1,
            })
        );
        assert!(studio.discard_proposal(id2).is_some());
        assert!(studio.pending_proposals().is_empty());
        assert_eq!(
            studio.accept_proposal(id2),
            Err(LoomStageError::MissingProposal(id2))
        );
    }

    #[test]
    fn commit_graph_stage_next_bar_defers_while_playing_and_flushes_at_bar_boundary() {
        use crate::editor::AppAction;
        use crate::playback::{PlaybackPort, PlaybackState, PlaybackStatus};
        use purloom_core::{ChangeSet, LoopRange, ModuleKind, PPQ};
        use std::sync::atomic::{AtomicI64, Ordering};
        use std::sync::Arc;

        struct SharedPosPort {
            pos: Arc<AtomicI64>,
            playing: bool,
        }
        impl PlaybackPort for SharedPosPort {
            fn play_from(&mut self, tick: Tick) {
                self.playing = true;
                self.pos.store(tick.0, Ordering::Relaxed);
            }
            fn stop(&mut self) -> Tick {
                self.playing = false;
                Tick(self.pos.load(Ordering::Relaxed))
            }
            fn seek(&mut self, tick: Tick) {
                self.pos.store(tick.0, Ordering::Relaxed);
            }
            fn set_loop(&mut self, _range: Option<LoopRange>) {}
            fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}
            fn poll(&mut self) {}
            fn status(&mut self) -> PlaybackStatus {
                PlaybackStatus {
                    state: PlaybackState::Running,
                    rate: Some(48_000),
                    buffer_frames: Some(512),
                    muted: false,
                    cpu_pct: 0.0,
                    latency_ms: 0.0,
                    playing: self.playing,
                    compiling: false,
                    position: Tick(self.pos.load(Ordering::Relaxed)),
                    deadline_misses: 0,
                    late_callbacks: 0,
                    max_callback_ns: 0,
                    notices: Vec::new(),
                    banner: None,
                }
            }
            fn take_peaks(&mut self) -> [f32; 2] {
                [0.0, 0.0]
            }
        }

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("."),
            Services::headless(),
        );
        let track_id = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Synth".to_owned(),
                })
                .changes
                .created[0],
        );
        let device_id = DeviceId(
            studio
                .commit(Command::AddDevice {
                    track: track_id,
                    position: 0,
                    kind: ModuleKind::new("test.gain").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                })
                .changes
                .created[0],
        );
        let pos = Arc::new(AtomicI64::new(0));
        studio.attach_playback(Box::new(SharedPosPort {
            pos: Arc::clone(&pos),
            playing: false,
        }));
        studio.transport(AppAction::PlayStop);
        pos.store(1200, Ordering::Relaxed);
        studio.poll(0.2);

        let mut session = studio.begin_graph_stage(track_id, device_id).unwrap();
        let surface = session.auto_weave_surface(2).unwrap();
        let bar_ticks = PPQ * 4;
        let pre_rev = studio.revision();
        let report = studio
            .commit_graph_stage(
                session,
                CommitTiming::NextBar {
                    current_tick: Tick(1200),
                    bar_ticks,
                },
            )
            .unwrap();
        assert_eq!(report.swap_tick, Tick(bar_ticks));
        assert_eq!(studio.pending_graph_commits(), 1);
        assert_eq!(studio.revision(), pre_rev);
        assert!(studio.project().device_surface(device_id).is_none());

        pos.store(bar_ticks, Ordering::Relaxed);
        studio.poll(0.4);
        assert_eq!(studio.pending_graph_commits(), 0);
        assert_eq!(studio.revision(), pre_rev + 1);
        assert_eq!(studio.project().device_surface(device_id), Some(&surface));
    }
}
