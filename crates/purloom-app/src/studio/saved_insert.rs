use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use purloom_core::{Command, SavedInsert, SavedInsertFormat, TrackId, MAX_SAVED_INSERT_BYTES};
use purloom_engine::{
    HostedPluginSlot, PluginDescriptor, PluginOpaqueState, PluginStatus, WorkerGeneration,
};
use purloom_plugin_host::{PluginFormat, WorkerStateReader};

use super::{Generation, NoticeKind, RecordingActivity, Studio, StudioEvent};
use crate::export::{local_insert_hash, matches_saved_insert, ExportInsert};

pub(super) const SAVE_BUSY: &str = "插件状态仍在处理，尚未保存工程。请等操作结束再保存。";

pub(super) struct InsertJob {
    interrupted: bool,
    token: InsertToken,
    response: mpsc::Receiver<Result<Completion, String>>,
}

#[derive(Clone, Copy)]
struct InsertToken {
    project: Generation,
    revision: u64,
    topology: u64,
    scanned: bool,
    track: TrackId,
    slot_id: u64,
    rate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FailedInstance {
    generation: WorkerGeneration,
    fault_count: u64,
}

enum Completion {
    Captured {
        generation: WorkerGeneration,
        faults: u64,
        snapshot: Box<SavedInsert>,
        opaque: PluginOpaqueState,
    },
    Prepared {
        replacing: Option<FailedInstance>,
        slot: Box<HostedPluginSlot>,
        insert: Box<ExportInsert>,
        reader: WorkerStateReader,
    },
}

fn retire_slot(slot: Box<HostedPluginSlot>) {
    let _ = thread::Builder::new()
        .name("purloom-retire-insert".to_owned())
        .spawn(move || drop(slot));
}

fn format_of(desc: &PluginDescriptor) -> SavedInsertFormat {
    match desc.format {
        PluginFormat::Clap => SavedInsertFormat::Clap,
        PluginFormat::Vst3 => SavedInsertFormat::Vst3,
    }
}

fn verify_binary(desc: &PluginDescriptor, insert: &ExportInsert) -> Result<[u8; 32], String> {
    let digest = local_insert_hash(desc, &insert.spec)?;
    if insert.verified_binary_hash != Some(digest) {
        Err("本机插件文件已改变。请重新扫描并核对版本。".to_owned())
    } else {
        Ok(digest)
    }
}

fn read_current_state(reader: &WorkerStateReader) -> Result<Vec<u8>, String> {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("音频处理未结束，未覆盖工程中的插件状态。".to_owned());
        }
        match reader.snapshot_at_rest(remaining) {
            Ok(bytes) if bytes.len() <= MAX_SAVED_INSERT_BYTES => return Ok(bytes),
            Ok(_) => return Err("插件状态超过工程快照上限，建议并到新音轨。".to_owned()),
            Err(err) if WorkerStateReader::is_busy(&err) => thread::sleep(Duration::from_millis(2)),
            Err(err) => return Err(format!("未能读取当前插件状态：{err}")),
        }
    }
}

pub(crate) struct InsertConflict<'a> {
    pub live_track: TrackId,
    pub live_slot: u64,
    pub name: &'a str,
}

fn assigned_to_snapshot(
    slot: u64,
    record: &super::HostedPluginRecord,
    saved: &SavedInsert,
) -> bool {
    slot == saved.slot_id
        && saved.stable_id == record.descriptor.stable_id
        && saved.version == record.descriptor.version
        && saved.format == format_of(&record.descriptor)
        && record.insert.as_ref().is_some_and(|insert| {
            insert.verified_binary_hash == Some(saved.binary_hash)
                && insert.state.as_ref().is_some_and(|state| {
                    state.format == record.descriptor.format
                        && state.plugin_id == saved.stable_id
                        && state.version == saved.version
                        && state.blake3_hash == saved.state_hash
                        && state.blob.len() == saved.state.len()
                })
        })
}

pub(crate) struct InsertSelection<'a> {
    pub slot_id: u64,
    pub plugin_name: &'a str,
    pub saved: bool,
    pub connected: bool,
    pub can_snapshot: bool,
    pub conflict: Option<InsertConflict<'a>>,
    pub busy: bool,
}

impl Studio {
    pub(crate) fn local_insert_hash(&self, desc: &PluginDescriptor) -> Option<[u8; 32]> {
        self.plugin_backend.verified_binary_hash(desc)
    }

    pub(crate) fn can_start_insert(&self) -> bool {
        self.insert_job_ready().is_ok()
    }

    pub(crate) fn local_scan_generation(&self) -> u64 {
        self.local_scan_generation
    }

    pub(super) fn invalidate_scanned_insert_job(&mut self) {
        self.local_scan_generation = self.local_scan_generation.wrapping_add(1);
        if let Some(job) = self.insert_job.as_mut().filter(|job| job.token.scanned) {
            job.interrupted = true;
        }
    }

    pub(crate) fn clear_local_insert_scan(&mut self) {
        self.invalidate_scanned_insert_job();
        self.plugin_backend.clear_verified_scan();
    }

    #[cfg(test)]
    pub(crate) fn has_local_insert_candidate(
        &self,
        desc: &purloom_plugin_host::PluginDescriptor,
    ) -> bool {
        self.plugin_backend.verified_binary_hash(desc).is_some()
    }

    pub(crate) fn use_local_insert_scan(
        &mut self,
        cache: &purloom_plugin_host::PluginScanCache,
        report: &purloom_plugin_host::ScanReport,
    ) {
        self.invalidate_scanned_insert_job();
        self.plugin_backend.adopt_verified_scan(cache, report);
    }

    pub(crate) fn selected_insert(&self, track: TrackId) -> Option<InsertSelection<'_>> {
        let saved = self.project.saved_insert(track);
        let active = self
            .plugin_records
            .iter()
            .find(|(_, r)| r.track_id == track);
        let slot_id = saved
            .map(|s| s.slot_id)
            .or_else(|| active.map(|(&slot, _)| slot))?;
        let plugin_name = saved
            .map(|s| s.name.as_str())
            .or_else(|| active.map(|(_, r)| r.descriptor.name.as_str()))?;
        let conflict = saved.and_then(|snapshot| {
            let occupant = active.or_else(|| self.plugin_records.get_key_value(&snapshot.slot_id));
            let (&slot, record) = occupant?;
            (record.track_id != track || !assigned_to_snapshot(slot, record, snapshot)).then_some(
                InsertConflict {
                    live_track: record.track_id,
                    live_slot: slot,
                    name: &record.descriptor.name,
                },
            )
        });
        let compatible = active.filter(|(_, r)| {
            conflict.is_none()
                && (saved.is_none()
                    || (r.monitor.status() == PluginStatus::Ready && !r.monitor.is_auto_bypassed()))
        });
        let can_snapshot = compatible.is_some_and(|(_, r)| {
            r.reader.is_some()
                && r.monitor.status() == PluginStatus::Ready
                && !r.monitor.is_auto_bypassed()
                && r.insert
                    .as_ref()
                    .is_some_and(|recipe| recipe.verified_binary_hash.is_some())
                && (saved.is_some()
                    || !self
                        .project
                        .saved_inserts()
                        .values()
                        .any(|snapshot| snapshot.slot_id == slot_id))
        });
        Some(InsertSelection {
            slot_id,
            plugin_name,
            saved: saved.is_some(),
            conflict,
            connected: compatible.is_some(),
            can_snapshot,
            busy: self.insert_job_pending(),
        })
    }

    pub(crate) fn release_insert_conflict(
        &mut self,
        track: TrackId,
        slot_id: u64,
        live_track: TrackId,
        live_slot: u64,
        epoch: u64,
        revision: u64,
    ) -> Result<(), String> {
        self.insert_job_ready()?;
        if self.plugin_topology_epoch() != epoch
            || self.revision() != revision
            || !self.selected_insert(track).is_some_and(|selected| {
                selected.slot_id == slot_id
                    && selected.conflict.is_some_and(|conflict| {
                        conflict.live_track == live_track && conflict.live_slot == live_slot
                    })
            })
        {
            return Err("插件或工程已变更，未断开当前实例。".into());
        }
        if !self.remove_external_plugin(live_slot) {
            return Err("未能断开临时插件，已保留原实例。".into());
        }
        Ok(())
    }

    pub(crate) fn restore_scanned_insert(
        &mut self,
        track: TrackId,
        slot_id: u64,
    ) -> Result<(), String> {
        self.insert_job_ready()?;
        let saved = self
            .project
            .saved_insert(track)
            .filter(|s| s.slot_id == slot_id)
            .ok_or("已保存的插件已变更，请重新选择轨道。")?;
        let desc = {
            let mut matches = self.plugin_backend.verified_descriptors().filter(|d| {
                format_of(d) == saved.format
                    && d.stable_id == saved.stable_id
                    && d.version == saved.version
                    && self.plugin_backend.verified_binary_hash(d) == Some(saved.binary_hash)
            });
            let first = matches
                .next()
                .ok_or("请先重新扫描本机插件。版本和插件文件必须与收录时完全一致。")?;
            if matches.next().is_some() {
                return Err("本机存在多个相同的插件，请只保留一个扫描位置。".to_owned());
            }
            first.clone()
        };
        self.request_saved_insert_restore(track, desc)
    }

    pub(crate) fn forget_saved_insert(
        &mut self,
        track: TrackId,
        slot_id: u64,
    ) -> Result<(), String> {
        self.insert_job_ready()?;
        if self
            .project
            .saved_insert(track)
            .is_none_or(|s| s.slot_id != slot_id)
        {
            return Err("未找到原来的插件记录，请重新选择轨道。".to_owned());
        }
        let applied = self.commit(Command::SetSavedInsert {
            track,
            insert: None,
        });
        if !applied.changed {
            return Err(applied
                .message
                .unwrap_or_else(|| "无法移除插件记录。".to_owned()));
        }
        self.acknowledge_disconnected_plugin(track, slot_id);
        Ok(())
    }
}

impl Studio {
    pub(super) fn invalidate_insert_job_for_transport(&mut self) {
        if let Some(job) = self.insert_job.as_mut() {
            job.interrupted = true;
        }
    }

    pub fn insert_job_pending(&self) -> bool {
        self.insert_job.is_some()
    }

    pub(super) fn insert_job_affects(&self, only_track: Option<TrackId>) -> bool {
        self.insert_job
            .as_ref()
            .is_some_and(|job| only_track.is_none_or(|id| id == job.token.track))
    }

    pub fn saved_insert_connected(&self, track: TrackId) -> bool {
        let Some(saved) = self.project.saved_insert(track) else {
            return false;
        };
        self.plugin_records
            .get(&saved.slot_id)
            .is_some_and(|record| {
                record.track_id == track
                    && record.monitor.status() == PluginStatus::Ready
                    && !record.monitor.is_auto_bypassed()
                    && record.insert.as_ref().is_some_and(|insert| {
                        matches_saved_insert(saved, saved.slot_id, &record.descriptor, insert)
                    })
            })
    }

    fn insert_job_ready(&self) -> Result<(), String> {
        let jobs = self.jobs();
        if !self.is_open()
            || self.lifecycle.replacing_or_closing()
            || self.editor.busy()
            || self.insert_job_pending()
            || jobs.opening
            || jobs.saving
            || jobs.asking
            || jobs.export.is_some()
            || jobs.importing != 0
            || jobs.suite_files != 0
        {
            return Err("工程正忙，请等当前操作完成后再试。".to_owned());
        }
        if self.play_requested()
            || self.audio().is_some_and(|a| a.playing)
            || self.recording_activity() != RecordingActivity::Idle
        {
            return Err("请先停止播放和录音，再操作插件状态。".to_owned());
        }
        Ok(())
    }

    fn insert_token(&self, track: TrackId, slot_id: u64) -> InsertToken {
        InsertToken {
            project: self.generation(),
            revision: self.revision(),
            topology: self.plugin_topology_epoch(),
            scanned: false,
            track,
            slot_id,
            rate: self.audio().and_then(|a| a.rate).unwrap_or(48_000),
        }
    }

    fn spawn_insert_job(
        &mut self,
        token: InsertToken,
        task: impl FnOnce() -> Result<Completion, String> + Send + 'static,
    ) -> Result<(), String> {
        let (tx, response) = mpsc::sync_channel(1);
        let wake = Arc::clone(&self.exec.wake);
        thread::Builder::new()
            .name("purloom-insert-state".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task))
                    .unwrap_or_else(|_| Err("插件状态任务中断，工程未改动。".to_owned()));
                if tx.send(result).is_ok() {
                    wake();
                }
            })
            .map_err(|err| format!("无法启动插件状态任务：{err}"))?;
        self.insert_job = Some(InsertJob {
            token,
            response,
            interrupted: false,
        });
        Ok(())
    }

    pub fn request_insert_snapshot(&mut self, slot_id: u64) -> Result<(), String> {
        self.insert_job_ready()?;
        let record = self
            .plugin_records
            .get(&slot_id)
            .ok_or("请先连接要保存的外部插件。")?;
        if record.monitor.status() != PluginStatus::Ready || record.monitor.is_auto_bypassed() {
            return Err("插件未正常运行，不能读取状态。".to_owned());
        }
        let token = self.insert_token(record.track_id, slot_id);
        let reader = record
            .reader
            .clone()
            .ok_or("此插件不能读取状态，建议并到新音轨。")?;
        let insert = record
            .insert
            .clone()
            .ok_or("此插件没有独立加载配置，建议并到新音轨。")?;
        let desc = record.descriptor.clone();
        if insert.verified_binary_hash.is_none()
            || self.plugin_backend.verified_binary_hash(&desc) != insert.verified_binary_hash
        {
            return Err("请用本机已扫描的插件重新插入后再保存状态。".to_owned());
        }
        if self
            .project
            .saved_insert(record.track_id)
            .is_some_and(|saved| !matches_saved_insert(saved, slot_id, &desc, &insert))
            || self
                .project
                .saved_inserts()
                .iter()
                .any(|(&track, saved)| saved.slot_id == slot_id && track != record.track_id)
        {
            return Err("当前实例与已保存的插件状态冲突，请先核对原记录。".to_owned());
        }
        let generation = record.monitor.generation();
        let faults = record.monitor.fault_count();
        self.spawn_insert_job(token, move || {
            let binary_hash = verify_binary(&desc, &insert)?;
            let bytes = read_current_state(&reader)?;
            let opaque = PluginOpaqueState::new(
                desc.format,
                desc.stable_id.clone(),
                desc.version.clone(),
                bytes,
                token.revision,
            );
            let snapshot = SavedInsert {
                slot_id,
                format: format_of(&desc),
                stable_id: desc.stable_id,
                version: desc.version,
                name: desc.name,
                binary_hash,
                state: Arc::clone(&opaque.blob),
                state_hash: opaque.blake3_hash,
            };
            snapshot.validate().map_err(|err| err.to_string())?;
            Ok(Completion::Captured {
                generation,
                faults,
                snapshot: Box::new(snapshot),
                opaque,
            })
        })
    }

    pub(super) fn verified_project_preset(
        &self,
        track: TrackId,
        slot_id: u64,
        desc: &PluginDescriptor,
    ) -> Result<PluginOpaqueState, String> {
        let saved = self
            .project
            .saved_insert(track)
            .ok_or("此轨没有保存在工程中的插件。")?;
        if saved.slot_id != slot_id
            || saved.stable_id != desc.stable_id
            || saved.format != format_of(desc)
            || saved.version != desc.version
            || self.plugin_backend.verified_binary_hash(desc) != Some(saved.binary_hash)
        {
            return Err("需要重新扫描并选择与原版本完全一致的本机插件。".to_owned());
        }
        Ok(PluginOpaqueState {
            format: desc.format,
            plugin_id: desc.stable_id.clone(),
            version: desc.version.clone(),
            blob: Arc::clone(&saved.state),
            blake3_hash: saved.state_hash,
            revision: self.revision(),
        })
    }

    fn restore_target(
        &self,
        track: TrackId,
        saved: &SavedInsert,
    ) -> Result<Option<FailedInstance>, String> {
        if let Some(previous) = self.plugin_records.get(&saved.slot_id) {
            let monitor = &previous.monitor;
            if previous.track_id == track
                && matches!(
                    monitor.status(),
                    PluginStatus::Crashed | PluginStatus::Bypassed
                )
                && monitor.fault_count() > 0
                && monitor.is_auto_bypassed()
                && previous.insert.as_ref().is_some_and(|recipe| {
                    matches_saved_insert(saved, saved.slot_id, &previous.descriptor, recipe)
                })
            {
                return Ok(Some(FailedInstance {
                    generation: monitor.generation(),
                    fault_count: monitor.fault_count(),
                }));
            }
        }
        self.check_available_slot(track, saved.slot_id)
            .map_err(|e| e.to_string())?;
        Ok(None)
    }

    fn check_scanned_target(&self, track: TrackId, slot_id: u64) -> Result<(), String> {
        if slot_id == 0
            || self
                .disconnected_plugin_slots()
                .any(|(_, slot)| slot == slot_id)
        {
            return Err("插件槽位无效或仍保留给失联实例。".into());
        }
        self.check_plugin_target(track, slot_id)
            .map_err(|err| err.to_string())
    }

    /// Uses only the current local scan, never a document path or a prior slot's preset.
    pub fn request_scanned_insert(
        &mut self,
        track: TrackId,
        slot_id: u64,
        desc: &PluginDescriptor,
    ) -> Result<(), String> {
        self.insert_job_ready()?;
        self.check_scanned_target(track, slot_id)?;
        let pin = self
            .local_insert_hash(desc)
            .ok_or("请在本机重新扫描并选择已核验的插件。")?;
        let token = InsertToken {
            scanned: true,
            ..self.insert_token(track, slot_id)
        };
        self.prepare_insert_job(token, desc.clone(), pin, None, None)
    }

    pub fn request_saved_insert_restore(
        &mut self,
        track: TrackId,
        desc: PluginDescriptor,
    ) -> Result<(), String> {
        self.insert_job_ready()?;
        let saved = self
            .project
            .saved_insert(track)
            .ok_or("此轨没有保存在工程中的插件。")?;
        let state = self.verified_project_preset(track, saved.slot_id, &desc)?;
        let token = self.insert_token(track, saved.slot_id);
        let replacing = self.restore_target(track, saved)?;
        self.prepare_insert_job(token, desc, saved.binary_hash, Some(state), replacing)
    }

    fn prepare_insert_job(
        &mut self,
        token: InsertToken,
        desc: PluginDescriptor,
        pin: [u8; 32],
        state: Option<PluginOpaqueState>,
        replacing: Option<FailedInstance>,
    ) -> Result<(), String> {
        let generation = replacing.map_or(WorkerGeneration::INITIAL, |old| old.generation.next());
        let insert = ExportInsert {
            config: self.plugin_backend.config().clone(),
            spec: self
                .plugin_backend
                .resolve_spec(&desc)
                .map_err(|err| err.to_string())?,
            state,
            verified_binary_hash: Some(pin),
        };
        self.spawn_insert_job(token, move || {
            let prepared = Self::prepare_external_plugin(
                token.slot_id,
                token.track,
                desc,
                generation,
                &insert,
                token.revision,
                token.rate,
            )
            .map_err(|e| e.to_string())?;
            verify_binary(prepared.slot.descriptor(), &insert)?;
            let reader = prepared.reader.ok_or("未取得当前插件读端。")?;
            Ok(Completion::Prepared {
                replacing,
                slot: Box::new(prepared.slot),
                insert: Box::new(insert),
                reader,
            })
        })
    }

    pub(super) fn poll_insert_job(&mut self) {
        let Some(job) = self.insert_job.as_ref() else {
            return;
        };
        let result = match job.response.try_recv() {
            Ok(res) => res,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("未能取得插件状态。".to_owned()),
        };
        let interrupted = job.interrupted;
        let token = job.token;
        self.insert_job = None;
        let current = self.is_open() && self.generation() == token.project;
        let valid = current
            && !interrupted
            && token.revision == self.revision()
            && token.topology == self.plugin_topology_epoch()
            && self.project.track(token.track).is_some()
            && self.audio().and_then(|a| a.rate).unwrap_or(48_000) == token.rate
            && self.insert_job_ready().is_ok();
        if !valid {
            if let Ok(Completion::Prepared { slot, .. }) = result {
                retire_slot(slot);
            }
            if current {
                self.warn("工程、走带或插件已变更，已放弃旧的插件任务。".to_owned());
            }
            return;
        }
        let (kind, text) =
            match result.and_then(|completion| self.finish_insert_job(token, completion)) {
                Ok(message) => (NoticeKind::Info, message.to_owned()),
                Err(message) => (NoticeKind::Error, message),
            };
        self.events.push(StudioEvent::Notice { kind, text });
    }

    fn finish_insert_job(
        &mut self,
        token: InsertToken,
        completion: Completion,
    ) -> Result<&'static str, String> {
        let InsertToken { slot_id, track, .. } = token;
        match completion {
            Completion::Captured {
                generation,
                faults,
                snapshot,
                opaque,
            } => {
                let snapshot = *snapshot;
                let record = self.plugin_records.get(&slot_id).ok_or("插件已断开。")?;
                if record.track_id != track
                    || record.monitor.generation() != generation
                    || record.monitor.fault_count() != faults
                    || record.monitor.status() != PluginStatus::Ready
                    || record.monitor.is_auto_bypassed()
                    || record.insert.is_none()
                    || self.plugin_backend.verified_binary_hash(&record.descriptor)
                        != Some(snapshot.binary_hash)
                {
                    return Err("插件已发生变化，未覆盖原状态。".to_owned());
                }
                if self.project.saved_insert(track) != Some(&snapshot) {
                    let applied = self.commit(Command::SetSavedInsert {
                        track,
                        insert: Some(snapshot),
                    });
                    if !applied.changed {
                        return Err(applied
                            .message
                            .unwrap_or_else(|| "未能更新插件状态。".to_owned()));
                    }
                }
                if let Some(insert) = self
                    .plugin_records
                    .get_mut(&slot_id)
                    .and_then(|r| r.insert.as_mut())
                {
                    insert.state = Some(opaque);
                }
                Ok("已收录当前插件状态。请保存工程，重开后需手动连接本机插件。")
            }
            Completion::Prepared {
                replacing,
                slot,
                insert,
                reader,
            } => {
                if token.scanned {
                    if slot.bus_id() != track.0
                        || slot.slot_id() != slot_id
                        || replacing.is_some()
                        || insert.state.is_some()
                        || insert.verified_binary_hash.is_none()
                        || self.local_insert_hash(slot.descriptor()) != insert.verified_binary_hash
                        || self.check_scanned_target(track, slot_id).is_err()
                    {
                        retire_slot(slot);
                        return Err("插件、扫描授权或目标槽位已变更，未插入。".to_owned());
                    }
                    self.bind_external_plugin(*slot, Some(*insert), Some(reader))
                        .map_err(|err| err.to_string())?;
                    return Ok("已插入临时插件。需收录插件状态并保存工程，重开后才能手动恢复。");
                }
                let desc = slot.descriptor();
                let saved = self.project.saved_insert(track).ok_or("插件状态已移除。")?;
                if slot.bus_id() != track.0
                    || slot.slot_id() != slot_id
                    || self.plugin_backend.verified_binary_hash(desc) != Some(saved.binary_hash)
                    || !matches_saved_insert(saved, slot_id, desc, &insert)
                {
                    return Err("本机插件与工程记录不一致，未连接。".to_owned());
                }
                if self.restore_target(track, saved)? != replacing {
                    return Err("故障插件已变化，原实例未被替换。".into());
                }
                self.bind_external_plugin(*slot, Some(*insert), Some(reader))
                    .map_err(|err| err.to_string())?;
                Ok("已按工程保存的状态连接本机插件。")
            }
        }
    }
}
