use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, CompSettings, DeviceId, ExprBreakpoint,
    KeySignatureSpec, Meter, Note, NoteExpression, NoteId, ProjectStudioFlags, SegmentCurve,
    SurfaceDef, Target, Tick, TrackId, TrackUiMeta,
};
use purloom_engine::{
    HostedPluginMonitor, HostedPluginSlot, PluginDescriptor, PluginError, PluginHostBackend,
    PluginOpaqueState, PluginStatus, RestoreDisposition, SupervisorConfig, WorkerFence,
    WorkerGeneration, WorkerPluginSpec, WorkerSupervisorBackend, MAX_DAG_WORKERS,
};

use super::{refused, AutomationTarget, HostedPluginRecord, RecordingInputChoices, Studio};
use crate::audio::DeviceListing;
use crate::editor::Applied;
use crate::playback::PlaybackState;

#[derive(Clone, Debug, PartialEq)]
pub struct AudioEngineSummary {
    pub driver_state: PlaybackState,
    pub sample_rate: u32,
    pub preferred_sample_rate: u32,
    pub buffer_frames: Option<u32>,
    pub latency_ms: f32,
    pub cpu_pct: f32,
    pub dag_workers: usize,
    pub muted: bool,
    pub deadline_misses: u64,
    pub late_callbacks: u64,
    pub max_callback_ns: u64,
    pub output_devices: DeviceListing,
    pub input_choices: RecordingInputChoices,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteExprField {
    Velocity(u8),
    ReleaseVelocity(u8),
    Chance(f32),
    GainDb(f32),
    Pan(f32),
    Timbre(f32),
    Pressure(f32),
    PitchBendCents(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteExprEnvelopeKind {
    Pitch,
    Pressure,
    Timbre,
}

pub(super) struct PreparedExternal {
    pub(super) slot: HostedPluginSlot,
    pub(super) reader: Option<purloom_plugin_host::WorkerStateReader>,
    outcomes: Vec<(u64, RestoreDisposition)>,
}

impl Studio {
    pub fn clip_mix_props(&self, clip: ClipId) -> ClipMixProps {
        if !self.is_open() {
            return ClipMixProps::default();
        }
        self.project
            .clip_mix_props(clip)
            .copied()
            .unwrap_or_default()
    }

    pub fn set_clip_mix_props(&mut self, clip: ClipId, props: Option<ClipMixProps>) -> Applied {
        self.commit(Command::SetClipMixProps { clip, props })
    }

    pub fn clip_warp_spec(&self, clip: ClipId) -> ClipWarpSpec {
        if !self.is_open() {
            return ClipWarpSpec::default();
        }
        self.project
            .clip_warp_spec(clip)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_clip_warp_spec(&mut self, clip: ClipId, warp: Option<ClipWarpSpec>) -> Applied {
        self.commit(Command::SetClipWarpSpec { clip, warp })
    }

    pub fn segment_curve(&self, target: &Target, start_tick: Tick) -> SegmentCurve {
        if !self.is_open() {
            return SegmentCurve::default();
        }
        self.project
            .segment_curve(target, start_tick)
            .unwrap_or_default()
    }

    pub fn set_segment_curve(
        &mut self,
        target: Target,
        start_tick: Tick,
        curve: Option<SegmentCurve>,
    ) -> Applied {
        self.commit(Command::SetSegmentCurve {
            target,
            tick: start_tick,
            curve,
        })
    }

    pub fn note_expression(&self, note: NoteId) -> NoteExpression {
        if !self.is_open() {
            return NoteExpression::default();
        }
        self.project
            .note_expression(note)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_note_expression(&mut self, note: NoteId, expr: Option<NoteExpression>) -> Applied {
        self.commit(Command::SetNoteExpression {
            note,
            expression: expr,
        })
    }

    pub fn device_surface(&self, device: DeviceId) -> Option<&SurfaceDef> {
        if !self.is_open() {
            return None;
        }
        self.project.device_surface(device)
    }

    pub fn set_device_surface(&mut self, device: DeviceId, surface: Option<SurfaceDef>) -> Applied {
        self.commit(Command::SetDeviceSurface { device, surface })
    }

    pub fn dag_workers(&self) -> usize {
        self.dag_workers
    }

    pub fn set_dag_workers(&mut self, workers: usize) -> usize {
        self.try_set_dag_workers(workers)
            .unwrap_or(self.dag_workers)
    }

    pub(crate) fn try_set_dag_workers(&mut self, workers: usize) -> Result<usize, &'static str> {
        let clamped = workers.clamp(1, MAX_DAG_WORKERS);
        if clamped == self.dag_workers {
            return Ok(clamped);
        }
        if let Some(reason) = self.dag_worker_change_block() {
            return Err(reason);
        }
        // A host rebuild destroys live insert instances. Even a saved recipe
        // cannot guarantee recovery of edits made since the last snapshot.
        if self.audio.attached()
            && self
                .plugin_records
                .values()
                .any(|record| record.offline_slot.is_none())
        {
            return Err("外部插件仍在使用。为保留当前状态，请在载入插件前更改并行渲染线程数。");
        }
        self.dag_workers = clamped;
        self.audio.set_dag_workers(clamped);
        Ok(clamped)
    }

    pub fn configure_plugin_worker(&mut self, config: SupervisorConfig) {
        self.invalidate_scanned_insert_job();
        self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
        self.plugin_backend = WorkerSupervisorBackend::new(config);
    }

    pub fn set_plugin_worker_spec(&mut self, stable_id: impl Into<String>, spec: WorkerPluginSpec) {
        self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
        self.plugin_backend.set_spec_override(stable_id, spec);
    }

    pub fn scan_external_plugins(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        self.invalidate_scanned_insert_job();
        self.plugin_backend.scan(paths)
    }

    pub fn insert_external_plugin(
        &mut self,
        slot_id: u64,
        track: TrackId,
        descriptor: PluginDescriptor,
    ) -> Result<WorkerFence, PluginError> {
        self.check_plugin_target(track, slot_id)?;
        let (fence, _) =
            self.load_external_plugin(slot_id, track, descriptor, WorkerGeneration::INITIAL)?;
        Ok(fence)
    }

    pub(super) fn check_plugin_target(
        &self,
        track: TrackId,
        slot_id: u64,
    ) -> Result<(), PluginError> {
        if self.project.saved_insert(track).is_some()
            || self
                .project
                .saved_inserts()
                .values()
                .any(|s| s.slot_id == slot_id)
        {
            return Err(PluginError::LoadFailed(
                "此轨或槽位有已保存的插件，请先连接或移除原状态。".to_owned(),
            ));
        }
        self.check_available_slot(track, slot_id)
    }

    pub(super) fn check_available_slot(
        &self,
        track: TrackId,
        slot_id: u64,
    ) -> Result<(), PluginError> {
        if self.project.track(track).is_none() {
            return Err(PluginError::LoadFailed(format!("轨道 {} 不存在", track.0)));
        }
        if self
            .plugin_records
            .values()
            .any(|record| record.track_id == track)
        {
            return Err(PluginError::Unsupported(
                "当前每条轨道只能挂载一个外部插件，请先移除原插件".to_owned(),
            ));
        }
        if self.plugin_records.contains_key(&slot_id) {
            return Err(PluginError::LoadFailed(format!(
                "插件槽 {slot_id} 已被占用"
            )));
        }
        Ok(())
    }

    pub fn attach_external_plugin_slot(
        &mut self,
        track: TrackId,
        slot: HostedPluginSlot,
    ) -> Result<WorkerFence, PluginError> {
        self.check_plugin_target(track, slot.slot_id())?;
        if slot.bus_id() != track.0 {
            return Err(PluginError::LoadFailed("插件槽与目标轨道不匹配".to_owned()));
        }
        self.bind_external_plugin(slot, None, None)
    }

    pub(super) fn bind_external_plugin(
        &mut self,
        slot: HostedPluginSlot,
        insert: Option<crate::export::ExportInsert>,
        reader: Option<purloom_plugin_host::WorkerStateReader>,
    ) -> Result<WorkerFence, PluginError> {
        let slot_id = slot.slot_id();
        let track_id = TrackId(slot.bus_id());
        let descriptor = slot.descriptor().clone();
        let fence = slot.fence();
        let monitor = slot.monitor();
        let offline_slot = if self.audio.attached() {
            self.audio
                .set_bus_plugins(track_id.0, vec![slot])
                .map_err(PluginError::LoadFailed)?;
            None
        } else {
            Some(Box::new(slot))
        };
        self.plugin_records.insert(
            slot_id,
            HostedPluginRecord {
                track_id,
                descriptor,
                monitor,
                reader,
                offline_slot,
                insert,
            },
        );
        self.disconnected_plugins.remove(&track_id);
        self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
        Ok(fence)
    }

    pub fn remove_external_plugin(&mut self, slot_id: u64) -> bool {
        let Some(record) = self.plugin_records.get(&slot_id) else {
            return false;
        };
        if self.audio.attached() {
            if let Err(error) = self.audio.set_bus_plugins(record.track_id.0, Vec::new()) {
                self.warn(format!("无法移除外部插件槽 {slot_id}，请重试。{error}"));
                return false;
            }
        }
        self.plugin_records.remove(&slot_id);
        self.plugin_states.remove(&slot_id);
        self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
        true
    }

    pub(super) fn prune_track_plugins(&mut self) {
        self.plugin_records.retain(|id, record| {
            if self.project.track(record.track_id).is_some() {
                return true;
            }
            if self.audio.attached()
                && self
                    .audio
                    .set_bus_plugins(record.track_id.0, Vec::new())
                    .is_err()
            {
                return true;
            }
            self.plugin_states.remove(id);
            self.disconnected_plugins.insert(record.track_id, *id);
            self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
            false
        });
    }

    pub fn save_external_plugin_state(&mut self, slot_id: u64, state: PluginOpaqueState) {
        self.plugin_states.insert(slot_id, state);
    }

    pub(super) fn require_current_insert_pin(
        &self,
        descriptor: &PluginDescriptor,
        pin: Option<[u8; 32]>,
    ) -> Result<(), String> {
        if pin.is_some() && self.local_insert_hash(descriptor) != pin {
            return Err("原插件未通过当前扫描或文件已更换。请重新扫描并核对版本。".into());
        }
        Ok(())
    }

    pub fn recover_external_plugin(
        &mut self,
        slot_id: u64,
    ) -> Result<(WorkerFence, Vec<(u64, RestoreDisposition)>), PluginError> {
        let Some(record) = self.plugin_records.get(&slot_id) else {
            return Err(PluginError::InvalidState {
                expected: "hosted external plugin slot",
                actual: format!("unknown slot_id {slot_id}"),
            });
        };
        self.require_current_insert_pin(
            &record.descriptor,
            record.insert.as_ref().and_then(|i| i.verified_binary_hash),
        )
        .map_err(PluginError::LoadFailed)?;
        if self.project.saved_inserts().iter().any(|(&track, saved)| {
            (saved.slot_id == slot_id || track == record.track_id)
                && (track != record.track_id
                    || !record.insert.as_ref().is_some_and(|insert| {
                        crate::export::matches_saved_insert(
                            saved,
                            slot_id,
                            &record.descriptor,
                            insert,
                        )
                    }))
        }) {
            return Err(PluginError::LoadFailed(
                "插件状态存在冲突，请先核对工程中的记录。".to_owned(),
            ));
        }
        self.load_external_plugin(
            slot_id,
            record.track_id,
            record.descriptor.clone(),
            record.monitor.generation().next(),
        )
    }

    fn load_external_plugin(
        &mut self,
        slot_id: u64,
        track: TrackId,
        descriptor: PluginDescriptor,
        generation: WorkerGeneration,
    ) -> Result<(WorkerFence, Vec<(u64, RestoreDisposition)>), PluginError> {
        let state = if self.project.saved_insert(track).is_some() {
            Some(
                self.verified_project_preset(track, slot_id, &descriptor)
                    .map_err(PluginError::StateLoadFailed)?,
            )
        } else {
            self.plugin_states.get(&slot_id).cloned()
        };
        let insert = crate::export::ExportInsert {
            config: self.plugin_backend.config().clone(),
            spec: self.plugin_backend.resolve_spec(&descriptor)?,
            verified_binary_hash: self.plugin_backend.verified_binary_hash(&descriptor),
            state,
        };
        self.activate_external_plugin(slot_id, track, descriptor, generation, insert)
    }

    fn activate_external_plugin(
        &mut self,
        slot_id: u64,
        track: TrackId,
        descriptor: PluginDescriptor,
        generation: WorkerGeneration,
        insert: crate::export::ExportInsert,
    ) -> Result<(WorkerFence, Vec<(u64, RestoreDisposition)>), PluginError> {
        self.require_current_insert_pin(&descriptor, insert.verified_binary_hash)
            .map_err(PluginError::LoadFailed)?;
        let rate = self
            .audio()
            .and_then(|status| status.rate)
            .unwrap_or(48_000);
        let prepared = Self::prepare_external_plugin(
            slot_id,
            track,
            descriptor,
            generation,
            &insert,
            self.revision,
            rate,
        )?;
        let fence = self.bind_external_plugin(prepared.slot, Some(insert), prepared.reader)?;
        Ok((fence, prepared.outcomes))
    }

    pub(super) fn prepare_external_plugin(
        slot_id: u64,
        track: TrackId,
        descriptor: PluginDescriptor,
        generation: WorkerGeneration,
        insert: &crate::export::ExportInsert,
        revision: u64,
        rate: u32,
    ) -> Result<PreparedExternal, PluginError> {
        let saved = insert.state.as_ref();
        if let Some(state) = saved {
            if state.plugin_id != descriptor.stable_id || state.format != descriptor.format {
                return Err(PluginError::StateLoadFailed(
                    "保存的状态与插件不匹配".to_owned(),
                ));
            }
            state.verified_bytes()?;
        }
        if let Some(pin) = insert.verified_binary_hash {
            let digest = crate::export::local_insert_hash(&descriptor, &insert.spec)
                .map_err(PluginError::LoadFailed)?;
            if digest != pin {
                return Err(PluginError::LoadFailed(
                    "本机插件文件已改变，请重新扫描。".to_owned(),
                ));
            }
        }
        let mut backend = WorkerSupervisorBackend::new(insert.config.clone())
            .with_spec_override(descriptor.stable_id.clone(), insert.spec.clone());
        let mut slot = HostedPluginSlot::instantiate(
            slot_id,
            track.0,
            revision.max(1),
            &mut backend,
            descriptor,
            rate,
            1024,
        )?;
        slot.set_generation(generation);
        let outcomes = if let Some(saved) = saved {
            slot.enqueue_state_restore(saved.clone());
            let outcomes = slot.flush_state_restores();
            if !matches!(outcomes.last(), Some((_, RestoreDisposition::Applied))) {
                return Err(PluginError::StateLoadFailed(format!(
                    "插件槽 {slot_id} 无法恢复保存的状态"
                )));
            }
            outcomes
        } else {
            Vec::new()
        };
        Ok(PreparedExternal {
            slot,
            reader: backend.take_state_reader(),
            outcomes,
        })
    }

    pub(super) fn restore_output_plugins(&mut self) {
        // Reconnect what was actually audible, not any pending settings. A custom
        // slot without a live instance or a recipe cannot safely be reconstructed.
        for (id, record) in std::mem::take(&mut self.plugin_records) {
            let restored = match (record.offline_slot, record.insert) {
                (Some(slot), insert) => self.bind_external_plugin(*slot, insert, record.reader),
                (None, Some(_))
                    if record.monitor.status() != PluginStatus::Ready
                        || record.monitor.is_auto_bypassed() =>
                {
                    Err(PluginError::LoadFailed(
                        "插件先前发生故障，请排查后手动重新连接。".into(),
                    ))
                }
                (None, Some(insert)) => self
                    .activate_external_plugin(
                        id,
                        record.track_id,
                        record.descriptor,
                        record.monitor.generation().next(),
                        insert,
                    )
                    .map(|(fence, _)| fence),
                (None, None) => Err(PluginError::Unsupported(
                    "该自定义插件未提供已应用的加载配置".to_owned(),
                )),
            };
            if let Err(error) = restored {
                self.plugin_states.remove(&id);
                self.disconnected_plugins.insert(record.track_id, id);
                self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
                self.warn(format!(
                    "音频输出已重建，但无法恢复外部插件槽 {id}。{error}"
                ));
            }
        }
    }

    pub(crate) fn history_insert_losses(&self, redo: bool) -> Vec<(TrackId, u64)> {
        if self.plugin_records.is_empty() || !self.is_open() || self.editor.busy() {
            return Vec::new();
        }
        let mut losses = Vec::new();
        for (&slot, record) in &self.plugin_records {
            let track = record.track_id;
            let removed = if redo {
                self.history.redo_removes_track(track)
            } else {
                self.history.undo_removes_track(track)
            };
            if removed {
                losses.push((track, slot));
            }
        }
        losses.sort_unstable();
        losses
    }

    pub(crate) fn plugin_topology_epoch(&self) -> u64 {
        self.plugin_topology_epoch
    }

    pub fn disconnected_plugin_slots(&self) -> impl Iterator<Item = (TrackId, u64)> + '_ {
        let tracks = if self.is_open() && !self.disconnected_plugins.is_empty() {
            self.project.tracks()
        } else {
            &[]
        };
        tracks.iter().filter_map(|track| {
            self.disconnected_plugins
                .get(&track.id)
                .map(|&slot| (track.id, slot))
        })
    }

    pub fn acknowledge_disconnected_plugin(&mut self, track: TrackId, slot: u64) -> bool {
        if !self.is_open()
            || self.project.track(track).is_none()
            || self.disconnected_plugins.get(&track) != Some(&slot)
        {
            return false;
        }
        self.disconnected_plugins.remove(&track);
        self.plugin_topology_epoch = self.plugin_topology_epoch.saturating_add(1);
        true
    }

    pub(super) fn require_connected_plugins(
        &self,
        only_track: Option<TrackId>,
    ) -> Result<(), String> {
        if self.insert_job_affects(only_track) {
            return Err("插件状态仍在处理，请等操作结束后再渲染。".into());
        }
        if let Some((&track, saved)) = self.project.saved_inserts().iter().find(|(track, _)| {
            only_track.is_none_or(|id| id == **track) && !self.saved_insert_connected(**track)
        }) {
            return Err(format!(
                "轨道 {} 的插件「{}」尚未连接，请在插件设置中连接或移除保存的状态。",
                track.0, saved.name
            ));
        }
        if let Some((track, slot)) = self
            .disconnected_plugin_slots()
            .find(|(track, _)| only_track.is_none_or(|id| id == *track))
        {
            return Err(format!(
                "轨道 {} 的外部插件槽 {slot} 已失联，请重新插入插件，或在「导出 WAV」时确认不再使用此插件。",
                track.0
            ));
        }
        Ok(())
    }

    /// Returns summed active external hosted plugin latencies per bus (`track_id.0 -> latency_frames`).
    pub fn external_plugin_latencies(&self) -> BTreeMap<u64, u32> {
        self.plugin_records
            .values()
            .filter_map(|record| {
                let frames = record.monitor.latency_frames();
                (frames > 0).then_some((record.track_id.0, frames))
            })
            .collect()
    }

    /// Returns per-slot active external hosted plugin latencies (`slot_id -> (track_id, latency_frames)`).
    pub fn external_plugin_slot_latencies(&self) -> BTreeMap<u64, (TrackId, u32)> {
        self.plugin_records
            .iter()
            .map(|(&id, record)| (id, (record.track_id, record.monitor.latency_frames())))
            .collect()
    }

    /// Includes browser inserts and externally attached slots, independent of the scan cache.
    pub(crate) fn hosted_insert_slots(
        &self,
    ) -> impl Iterator<Item = (u64, TrackId, &PluginDescriptor, &HostedPluginMonitor)> {
        self.plugin_records.iter().map(|(&id, record)| {
            (
                id,
                record.track_id,
                &record.descriptor,
                record.monitor.as_ref(),
            )
        })
    }

    pub(crate) fn hosted_clap_slots(
        &self,
    ) -> impl Iterator<Item = (u64, TrackId, &PluginDescriptor, &HostedPluginMonitor)> {
        self.hosted_insert_slots()
            .filter(|(_, _, desc, _)| desc.format == purloom_engine::PluginFormat::Clap)
    }

    pub fn external_plugin_monitor(&self, slot_id: u64) -> Option<&Arc<HostedPluginMonitor>> {
        self.plugin_records
            .get(&slot_id)
            .map(|record| &record.monitor)
    }

    pub fn external_plugin_status(&self, slot_id: u64) -> Option<PluginStatus> {
        self.external_plugin_monitor(slot_id)
            .map(|monitor| monitor.status())
    }

    pub fn external_plugin_generation(&self, slot_id: u64) -> Option<WorkerGeneration> {
        self.external_plugin_monitor(slot_id)
            .map(|monitor| monitor.generation())
    }

    pub fn bar_ticks(&self) -> i64 {
        if !self.is_open() {
            return Meter::COMMON.bar().0;
        }
        let at = self.playhead_tick();
        self.project.meter_map().meter_at(at).bar().0.max(1)
    }

    pub fn playhead_tick(&self) -> Tick {
        if !self.is_open() {
            return Tick::ZERO;
        }
        // A final audio callback can still report playing after Stop or Home.
        self.audio()
            .filter(|status| self.play_requested() && status.playing)
            .map_or_else(|| self.editor.play_start(), |status| status.position)
    }

    pub fn studio_flags(&self) -> ProjectStudioFlags {
        if !self.is_open() {
            return ProjectStudioFlags::default();
        }
        self.project.studio_flags().clone()
    }

    pub fn metronome_enabled(&self) -> bool {
        self.is_open() && self.project.studio_flags().metronome_enabled
    }

    pub fn set_metronome_enabled(&mut self, enabled: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.metronome_enabled == enabled {
            return Applied::default();
        }
        flags.metronome_enabled = enabled;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn automation_write_enabled(&self) -> bool {
        self.is_open() && self.project.studio_flags().automation_write_enabled
    }

    pub fn set_automation_write_enabled(&mut self, enabled: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.automation_write_enabled == enabled {
            return Applied::default();
        }
        flags.automation_write_enabled = enabled;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn groove_pct(&self) -> u32 {
        if !self.is_open() {
            return 0;
        }
        self.project.studio_flags().groove_pct
    }

    pub fn set_groove_pct(&mut self, pct: u32) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let clamped = pct.min(100);
        let mut flags = self.project.studio_flags().clone();
        if flags.groove_pct == clamped {
            return Applied::default();
        }
        flags.groove_pct = clamped;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn key_signature(&self) -> Option<KeySignatureSpec> {
        if !self.is_open() {
            return None;
        }
        self.project.studio_flags().key_signature
    }

    pub fn set_key_signature(&mut self, key: Option<KeySignatureSpec>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.key_signature == key {
            return Applied::default();
        }
        flags.key_signature = key;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn snap_and_grid_labels(&self) -> (Option<&str>, Option<&str>) {
        if !self.is_open() {
            return (None, None);
        }
        let flags = self.project.studio_flags();
        (
            flags.snap_division.as_deref(),
            flags.grid_division.as_deref(),
        )
    }

    pub fn set_snap_and_grid_labels(
        &mut self,
        snap: Option<String>,
        grid: Option<String>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        if flags.snap_division == snap && flags.grid_division == grid {
            return Applied::default();
        }
        flags.snap_division = snap;
        flags.grid_division = grid;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn comp_settings(&self) -> CompSettings {
        if !self.is_open() {
            return CompSettings::default();
        }
        self.project.studio_flags().comp_settings
    }

    pub fn set_comp_settings(&mut self, settings: CompSettings) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut flags = self.project.studio_flags().clone();
        let sanitized = settings.sanitized();
        if flags.comp_settings == sanitized {
            return Applied::default();
        }
        flags.comp_settings = sanitized;
        self.commit(Command::SetProjectStudioFlags { flags })
    }

    pub fn track_ui_meta(&self, track: TrackId) -> TrackUiMeta {
        if !self.is_open() {
            return TrackUiMeta::default();
        }
        self.project
            .track_ui_meta(track)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_track_hue(
        &mut self,
        track: TrackId,
        hue_index: Option<u8>,
        custom_color: Option<[u8; 4]>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        meta.hue_index = hue_index;
        meta.custom_color = custom_color;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn set_track_folded(&mut self, track: TrackId, folded: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        if meta.folded == folded {
            return Applied::default();
        }
        meta.folded = folded;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn set_track_automation_open(&mut self, track: TrackId, open: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        if meta.automation_open == open {
            return Applied::default();
        }
        meta.automation_open = open;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn set_track_automation_target(
        &mut self,
        track: TrackId,
        target: Option<Target>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut meta = self.track_ui_meta(track);
        if meta.active_automation_target == target {
            return Applied::default();
        }
        meta.active_automation_target = target;
        self.commit(Command::SetTrackUiMeta {
            track,
            meta: if meta.is_default() { None } else { Some(meta) },
        })
    }

    pub fn track_automation_targets(&self, track: TrackId) -> Vec<AutomationTarget> {
        if !self.is_open() {
            return Vec::new();
        }
        self.automation_targets(track)
    }

    pub fn clip_color(&self, clip: ClipId) -> Option<[u8; 4]> {
        if !self.is_open() {
            return None;
        }
        self.project.clip_color(clip)
    }

    pub fn set_clip_color(&mut self, clip: ClipId, color: Option<[u8; 4]>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        self.commit(Command::SetClipColor { clip, color })
    }

    pub fn audio_engine_summary(&mut self) -> AudioEngineSummary {
        let preferred_sample_rate = if self.is_open() {
            self.project.preferred_sample_rate()
        } else {
            48_000
        };
        let status = self.audio().cloned();
        let output_devices = crate::audio::enumerate_output_devices();
        let input_choices = self.recording_input_choices();
        let (
            driver_state,
            sample_rate,
            buffer_frames,
            latency_ms,
            cpu_pct,
            muted,
            deadline_misses,
            late_callbacks,
            max_callback_ns,
        ) = match status {
            Some(status) => (
                status.state,
                status.rate.unwrap_or(preferred_sample_rate),
                status.buffer_frames,
                status.latency_ms,
                status.cpu_pct,
                status.muted,
                status.deadline_misses,
                status.late_callbacks,
                status.max_callback_ns,
            ),
            None => (
                PlaybackState::Unavailable,
                preferred_sample_rate,
                None,
                0.0,
                0.0,
                false,
                0,
                0,
                0,
            ),
        };
        AudioEngineSummary {
            driver_state,
            sample_rate,
            preferred_sample_rate,
            buffer_frames,
            latency_ms,
            cpu_pct,
            dag_workers: self.dag_workers,
            muted,
            deadline_misses,
            late_callbacks,
            max_callback_ns,
            output_devices,
            input_choices,
        }
    }

    pub fn set_notes_expression_field(
        &mut self,
        clip: ClipId,
        notes: &[NoteId],
        field: NoteExprField,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(note_clip) = self.project.note_clip(clip) else {
            return Applied::failed(&purloom_core::Error::MissingNoteClip(clip));
        };
        if notes.is_empty() {
            return Applied::default();
        }
        let wanted: BTreeSet<NoteId> = notes.iter().copied().collect();
        if let NoteExprField::Velocity(vel) = field {
            let clamped = vel.clamp(1, purloom_core::MAX_NOTE_VELOCITY);
            let edited: Vec<Note> = note_clip
                .notes()
                .iter()
                .filter(|note| wanted.contains(&note.id))
                .map(|note| Note {
                    velocity: clamped,
                    ..*note
                })
                .collect();
            if edited.is_empty() {
                return Applied::default();
            }
            return self.commit(Command::EditNotes {
                clip,
                notes: edited,
            });
        }
        let mut commands = Vec::new();
        for note in note_clip.notes() {
            if !wanted.contains(&note.id) {
                continue;
            }
            let mut expr = self.note_expression(note.id);
            match field {
                NoteExprField::Velocity(_) => unreachable!(),
                NoteExprField::ReleaseVelocity(rv) => expr.release_velocity = rv,
                NoteExprField::Chance(c) => expr.chance = c,
                NoteExprField::GainDb(db) => expr.gain_db = db,
                NoteExprField::Pan(pan) => expr.pan = pan,
                NoteExprField::Timbre(t) => expr.timbre = t,
                NoteExprField::Pressure(p) => expr.pressure = p,
                NoteExprField::PitchBendCents(cents) => expr.pitch_bend_cents = cents,
            }
            let sanitized = expr.sanitized();
            let expression = (!sanitized.is_default()).then_some(sanitized);
            commands.push(Command::SetNoteExpression {
                note: note.id,
                expression,
            });
        }
        if commands.is_empty() {
            return Applied::default();
        }
        if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        }
    }

    pub fn set_note_expression_envelope(
        &mut self,
        note: NoteId,
        kind: NoteExprEnvelopeKind,
        points: Vec<ExprBreakpoint>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if !self
            .project
            .note_clips()
            .values()
            .any(|clip| clip.notes().iter().any(|candidate| candidate.id == note))
        {
            return Applied::failed(&purloom_core::Error::MissingNote(note));
        }
        let mut expr = self.note_expression(note);
        match kind {
            NoteExprEnvelopeKind::Pitch => expr.pitch_envelope = points,
            NoteExprEnvelopeKind::Pressure => expr.pressure_envelope = points,
            NoteExprEnvelopeKind::Timbre => expr.timbre_envelope = points,
        }
        let sanitized = expr.sanitized();
        let expression = (!sanitized.is_default()).then_some(sanitized);
        self.commit(Command::SetNoteExpression { note, expression })
    }

    pub fn clip_note_expressions(&self, clip: ClipId) -> Vec<(Note, NoteExpression)> {
        if !self.is_open() {
            return Vec::new();
        }
        let Some(note_clip) = self.project.note_clip(clip) else {
            return Vec::new();
        };
        note_clip
            .notes()
            .iter()
            .map(|note| (*note, self.note_expression(note.id)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use purloom_core::{
        Command, ModuleKind, NewNote, Project, SurfaceControlDef, SurfaceDef, SurfaceWidgetKind,
        Target, Tick, WarpPin, WarpStretchMode,
    };
    use purloom_engine::MAX_DAG_WORKERS;

    use super::super::{Services, Studio};
    use super::{ClipMixProps, ClipWarpSpec, NoteExpression, SegmentCurve};

    #[test]
    fn studio_production_v10_and_dag_workers_round_trip() {
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("."),
            Services::headless(),
        );

        assert_eq!(studio.dag_workers(), 1);
        assert_eq!(studio.set_dag_workers(0), 1);
        assert_eq!(studio.set_dag_workers(MAX_DAG_WORKERS + 5), MAX_DAG_WORKERS);
        assert_eq!(studio.set_dag_workers(4), 4);
        assert_eq!(studio.dag_workers(), 4);
        assert_eq!(studio.bar_ticks(), 3_840);
        assert_eq!(studio.playhead_tick(), Tick::ZERO);
        studio.set_play_start(960.0);
        assert_eq!(studio.playhead_tick(), Tick(960));

        assert!(
            studio
                .commit(Command::AddTrack {
                    name: "Lead".to_owned()
                })
                .changed
        );
        let track = studio.project().tracks()[0].id;
        assert!(
            studio
                .commit(Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(3_840),
                })
                .changed
        );
        let clip_id = *studio.project().note_clips().keys().next().unwrap();
        assert!(
            studio
                .commit(Command::AddNotes {
                    clip: clip_id,
                    notes: vec![NewNote {
                        start: Tick(0),
                        length: Tick(480),
                        key: 60,
                        velocity: 100,
                    }],
                })
                .changed
        );
        let note_id = studio.project().note_clip(clip_id).unwrap().notes()[0].id;

        let mix = ClipMixProps {
            gain_db: -3.5,
            pitch_semitones: 2.0,
            ..ClipMixProps::default()
        };
        assert!(studio.set_clip_mix_props(clip_id, Some(mix)).changed);
        assert_eq!(studio.clip_mix_props(clip_id), mix);

        let expr = NoteExpression {
            pitch_bend_cents: 120.0,
            timbre: 0.65,
            pressure: 0.4,
            ..NoteExpression::default()
        };
        assert!(
            studio
                .set_note_expression(note_id, Some(expr.clone()))
                .changed
        );
        assert_eq!(studio.note_expression(note_id), expr);

        let target = Target::Gain(track);
        let curve = SegmentCurve::SCurve { tension: 0.5 };
        assert!(
            studio
                .set_segment_curve(target.clone(), Tick(0), Some(curve))
                .changed
        );
        assert_eq!(studio.segment_curve(&target, Tick(0)), curve);

        assert!(
            studio
                .commit(Command::AddDevice {
                    track,
                    position: 0,
                    kind: ModuleKind::new("purloom.gain").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                })
                .changed
        );
        let device = studio.project().tracks()[0].devices[0].id;
        let surface = SurfaceDef::new(
            2,
            1,
            vec![SurfaceControlDef {
                kind: SurfaceWidgetKind::Knob,
                col: 0,
                row: 0,
                col_span: 1,
                row_span: 1,
                target_param: None,
                label: "Gain".to_owned(),
            }],
        )
        .unwrap();
        assert!(
            studio
                .set_device_surface(device, Some(surface.clone()))
                .changed
        );
        assert_eq!(studio.device_surface(device), Some(&surface));

        let warp = ClipWarpSpec {
            mode: WarpStretchMode::Beats,
            pins: vec![WarpPin {
                source_frame: 0,
                song_tick: Tick(0),
                locked: true,
            }],
        };
        let empty = Studio::empty(Services::headless());
        assert_eq!(empty.clip_warp_spec(clip_id), ClipWarpSpec::default());
        assert!(!studio.set_clip_warp_spec(clip_id, Some(warp)).changed);
    }

    #[test]
    fn studio_hosts_and_recovers_external_plugin_via_worker_supervisor_backend() {
        use purloom_engine::{
            PluginDescriptor, PluginFormat, PluginId, PluginStatus, SupervisorConfig,
            WorkerGeneration, WorkerPluginSpec,
        };

        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("."),
            Services::headless(),
        );
        let track = purloom_core::TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "FX".to_owned(),
                })
                .changes
                .created[0],
        );

        let worker_bin = purloom_engine::resolve_worker_binary(None).expect("worker binary");
        let cfg = SupervisorConfig::default().with_worker_binary(worker_bin);
        studio.configure_plugin_worker(cfg);
        studio.set_plugin_worker_spec("studio.worker.gain", WorkerPluginSpec::Gain(0.5));

        let desc = PluginDescriptor {
            id: PluginId(55),
            stable_id: "studio.worker.gain".to_owned(),
            name: "StudioWorkerGain".to_owned(),
            vendor: "PurloomTest".to_owned(),
            version: "1.0.0".to_owned(),
            format: PluginFormat::Clap,
            path: PathBuf::from("studio-gain.clap"),
            audio_inputs: 2,
            audio_outputs: 2,
            supports_note_input: false,
            supports_param_mod: false,
            has_gui: false,
            default_latency_frames: 0,
        };

        let fence = studio.insert_external_plugin(1, track, desc).unwrap();
        assert_eq!(fence.worker_generation, WorkerGeneration::INITIAL);
        assert_eq!(studio.external_plugin_status(1), Some(PluginStatus::Ready));

        let (rec_fence, _) = studio.recover_external_plugin(1).unwrap();
        assert_eq!(rec_fence.worker_generation, WorkerGeneration(2));
        assert_eq!(
            studio.external_plugin_generation(1),
            Some(WorkerGeneration(2))
        );
    }
}
