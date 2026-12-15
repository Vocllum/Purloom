use crate::lifecycle::Choice;
use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{ClipId, TrackId};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::{snapshot::UnsavedChoice, V2Action};
use purloom_interchange::{LossDomain, LossSeverity};

use crate::export_job::ExportRequest;
use crate::studio::{Request, Studio};

use super::actions_transport::format_key_signature_spec;
use super::{create_session_dir, InsertDecision, PendingProject, V2Controller};

impl V2Controller {
    pub(super) fn prepare_recording_for_project_io(&mut self) -> bool {
        use crate::studio::{RecordingActivity, RecordingPhase};
        match self.studio.recording_activity() {
            RecordingActivity::Idle => {}
            RecordingActivity::Active(s)
                if matches!(
                    s.phase,
                    RecordingPhase::Recording | RecordingPhase::Starting
                ) =>
            {
                self.record_notice("请先按录音键结束当前录音");
                return false;
            }
            _ => {
                self.record_notice("正在完成录音，请稍后再试");
                return false;
            }
        }
        if !self.auto_record.has_pending_target(|_| true) {
            return true;
        }
        if self.auto_record.mode() != crate::studio::AutoWriteMode::Touch {
            self.record_notice("请先停止播放，完成本次自动化录制");
            return false;
        }
        if !self.flush_auto_record_session() {
            return false;
        }
        if self.studio.play_requested() {
            self.auto_record
                .start_transport(self.studio.playhead_tick());
        }
        true
    }

    pub(super) fn needs_project_destination(&self) -> bool {
        self.studio.folder().is_none_or(|dir| {
            self.dialogs.scripted_unsaved_choice().is_none()
                && self
                    .owned_starter_dir
                    .as_deref()
                    .is_some_and(|root| dir.starts_with(root))
        })
    }

    pub(super) fn has_temporary_inserts(&self) -> bool {
        !self.studio.external_plugin_slot_latencies().is_empty()
    }

    pub(super) fn check_insert_destination(&mut self) -> Result<(), String> {
        let jobs = self.studio.jobs();
        let message = if !self.studio.is_open() {
            "请先打开工程，再插入外部插件。"
        } else if self.pending_project.is_some() || jobs.asking || jobs.saving || jobs.opening {
            "请先完成工程保存或切换，再插入外部插件。"
        } else {
            return Ok(());
        };
        self.record_error(message);
        Err(message.to_owned())
    }

    pub(super) fn record_temporary_insert(&mut self, name: &str) {
        self.record_notice(format!(
            "外部插件「{name}」默认仅本次有效。要保留设置，请在「设置 → 扩展」收录状态或并轨。"
        ));
    }

    pub(super) fn first_disconnected_insert(&self) -> Option<(TrackId, u64)> {
        self.studio.disconnected_plugin_slots().next()
    }

    pub(super) fn ask_about_insert(&mut self, action: InsertDecision) {
        let target = |track: TrackId, slot: u64| {
            let name = self
                .studio
                .project()
                .track(track)
                .map_or("", |t| t.name.as_str());
            format!("槽 {slot} · 轨道 ID {} · {name}", track.0)
        };
        match &action {
            InsertDecision::Leave(_) if self.first_disconnected_insert().is_some() => {
                self.workbench.open_disconnected_exit()
            }
            InsertDecision::Leave(_) => self.workbench.open_temporary_inserts(),
            InsertDecision::DeleteTrack { track, slot } => self
                .workbench
                .open_track_insert_deletion(target(*track, *slot)),
            InsertDecision::History { redo, losses, .. } => {
                let text = match losses.as_slice() {
                    [] => return,
                    [(track, slot)] => target(*track, *slot),
                    _ => {
                        let targets = losses
                            .iter()
                            .take(3)
                            .map(|(track, slot)| format!("轨{}·槽{slot}", track.0))
                            .collect::<Vec<_>>()
                            .join("，");
                        let more = if losses.len() > 3 { "…" } else { "" };
                        format!("共 {} 个插件：{targets}{more}", losses.len())
                    }
                };
                self.workbench.open_insert_history(*redo, text);
            }
            InsertDecision::UseWithout { track, slot } => self
                .workbench
                .open_disconnected_insert(target(*track, *slot)),
        }
        self.pending_project = Some(PendingProject::TemporaryInserts {
            generation: self.studio.generation(),
            topology_epoch: self.studio.plugin_topology_epoch(),
            action,
        });
    }

    /// Consent to lose temporary inserts never discards edits to the document.
    pub(super) fn answer_temporary_inserts(&mut self, choice: UnsavedChoice) {
        let Some(PendingProject::TemporaryInserts {
            generation,
            topology_epoch,
            action,
        }) = self.pending_project.take()
        else {
            return;
        };
        let history_direction = match &self.workbench.active_dialog {
            Some(purloom_features::shell::ShellDialogSlot::HistoryWithInserts { redo, .. }) => {
                Some(*redo)
            }
            _ => None,
        };
        self.workbench.close_dialog();
        if self.studio.generation() != generation {
            return;
        }
        if choice != UnsavedChoice::Discard {
            if matches!(action, InsertDecision::UseWithout { .. }) {
                self.record_notice("未导出。请重新插入失联的插件。");
            }
            return;
        }
        if self.studio.plugin_topology_epoch() != topology_epoch {
            self.record_notice("插件状态已更改，请重新确认。");
            return;
        }
        match action {
            InsertDecision::Leave(action) => self.apply_confirmed_action(&action),
            InsertDecision::DeleteTrack { track, slot } => {
                if self.insert_on_deletion_target() == Some((track, slot)) {
                    self.apply_confirmed_action(&V2Action::DeleteSelectedTrack);
                } else {
                    self.record_notice("轨道或插件已更改，未删除轨道。");
                }
            }
            InsertDecision::History {
                redo,
                revision,
                losses,
            } => {
                if history_direction != Some(redo)
                    || self.studio.revision() != revision
                    || self.studio.history_insert_losses(redo) != losses
                {
                    self.record_notice("工程或历史记录已更改，请重新确认。");
                    return;
                }
                let step = if redo { V2Action::Redo } else { V2Action::Undo };
                self.apply_confirmed_action(&step);
            }
            InsertDecision::UseWithout { track, slot } => {
                let text = if !self.studio.acknowledge_disconnected_plugin(track, slot) {
                    "插件状态已更改，未导出。请再次检查。"
                } else if self.first_disconnected_insert().is_some() {
                    "还有其他插件失联。请再次点导出逐一确认。"
                } else {
                    "已确认不再使用此插件。请再次点导出 WAV。"
                };
                self.record_notice(text);
            }
        }
    }

    pub(super) fn request_project_transition(&mut self, request: Request) {
        if let Request::New { folder } | Request::Open { folder } = &request {
            if let Err(err) = self.validate_outside_starter(folder) {
                self.record_error(err);
                return;
            }
        }
        let before = self.studio.generation();
        let applied = self.studio.request(request.clone());
        self.record_applied_message(applied.message);
        if self.studio.question().is_some() {
            if let Some(choice) = self
                .unsaved_choice
                .or_else(|| self.dialogs.scripted_unsaved_choice())
            {
                let ans = self.studio.answer(choice);
                self.record_applied_message(ans.message);
            } else {
                self.pending_project = Some(PendingProject::Unsaved(request));
                self.workbench
                    .open_unsaved_changes(self.needs_project_destination());
                return;
            }
        }
        self.complete_project_transition(before, &request);
    }

    fn complete_project_transition(
        &mut self,
        before: crate::lifecycle::Generation,
        request: &Request,
    ) {
        if matches!(request, Request::Close) && !self.studio.is_open() {
            if self.studio.has_session_checkpoint() {
                let _ = self.studio.mark_recovery_clean_shutdown();
            }
            self.should_close = true;
        } else if self.studio.generation() != before {
            self.sync.reset_for_new_project();
            self.param_mod_overrides.clear();
            self.auto_record.clear();
            self.was_playing = false;
        }
    }

    fn answer_unsaved(&mut self, answer: UnsavedChoice) {
        if self.studio.question().is_none() || self.pending_project.is_none() {
            return;
        }
        let choice = match answer {
            UnsavedChoice::Cancel => Choice::Cancel,
            UnsavedChoice::Discard => Choice::Discard,
            UnsavedChoice::Save if self.needs_project_destination() => return,
            UnsavedChoice::Save => Choice::Save,
        };
        let Some(PendingProject::Unsaved(request)) = self.pending_project.take() else {
            return;
        };
        self.workbench.close_dialog();
        let before = self.studio.generation();
        let ans = self.studio.answer(choice);
        self.record_applied_message(ans.message);
        self.complete_project_transition(before, &request);
    }

    fn validate_save_destination(&self, dir: &std::path::Path) -> Result<(), String> {
        if self.dialogs.scripted_unsaved_choice().is_some() {
            return Ok(());
        }
        if dir.exists()
            && std::fs::read_dir(dir)
                .map_err(|e| e.to_string())?
                .next()
                .is_some()
        {
            return Err("请另选一个空文件夹，避免覆盖已有工程".into());
        }
        self.validate_outside_starter(dir)
    }

    fn validate_outside_starter(&self, dir: &std::path::Path) -> Result<(), String> {
        let Some(root) = self.owned_starter_dir.as_deref() else {
            return Ok(());
        };
        let canonical = if dir.exists() {
            std::fs::canonicalize(dir)
        } else if let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) {
            std::fs::canonicalize(parent).map(|root| root.join(name))
        } else {
            return Err("请选择有效的工程文件夹".into());
        }
        .map_err(|e| e.to_string())?;
        if dir.starts_with(root)
            || canonical.starts_with(std::fs::canonicalize(root).map_err(|e| e.to_string())?)
        {
            return Err("请在临时工程目录之外选择文件夹".into());
        }
        Ok(())
    }

    pub(super) fn allow_archive_import(&mut self) -> bool {
        if self.studio.is_dirty() && self.dialogs.scripted_unsaved_choice().is_none() {
            self.record_notice("请先保存当前工程，再导入其他工程");
            return false;
        }
        true
    }

    fn export_wav(&mut self, path: Option<&std::path::Path>, rate: ExportRate) {
        let engine_rate = self
            .studio
            .audio()
            .and_then(|status| status.current_sample_rate())
            .unwrap_or_else(|| self.studio.project().preferred_sample_rate());
        if rate.resolve(engine_rate).is_err() {
            self.record_error(match rate {
                ExportRate::Current => format!(
                    "引擎采样率为 {engine_rate} Hz，WAV 不支持。请使用「按采样率导出 WAV」。"
                ),
                ExportRate::Hz(hz) => format!("WAV 不支持指定采样率 {hz} Hz，请从导出菜单选择。"),
            });
            return;
        }
        self.finish_active_gesture();
        if let Some((track, slot)) = self.first_disconnected_insert() {
            self.ask_about_insert(InsertDecision::UseWithout { track, slot });
            return;
        }
        let resolved = path
            .map(std::path::Path::to_path_buf)
            .or_else(|| self.dialogs.pick_export_wav_path());
        let Some(path) = resolved else {
            return;
        };
        let output = match self.export_destination(path, &["wav"]) {
            Ok(path) => path,
            Err(err) => {
                self.record_error(err);
                return;
            }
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
            output,
            engine_rate,
            rate,
            format: OutputFormat::Pcm24,
            dither: Some(Dither::None),
            range,
        };
        let applied = self.studio.start_new_export(request);
        self.record_applied_message(applied.message);
    }

    fn export_destination(
        &self,
        mut path: std::path::PathBuf,
        extensions: &[&str],
    ) -> Result<std::path::PathBuf, String> {
        if path.extension().is_none() {
            path.set_extension(extensions[0]);
        }
        if !path
            .extension()
            .is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)))
        {
            return Err(format!("请使用以下导出扩展名：{}", extensions.join(" / ")));
        }
        self.validate_outside_starter(&path)?;
        let parent = path.parent().ok_or("请选择导出文件夹")?;
        let real_parent = std::fs::canonicalize(parent).map_err(|e| e.to_string())?;
        if parent
            .iter()
            .chain(real_parent.iter())
            .any(|part| part.eq_ignore_ascii_case(crate::studio::RECOVERY_DIR_NAME))
        {
            return Err("请不要把导出文件放在自动恢复目录中".into());
        }
        match std::fs::symlink_metadata(&path) {
            Ok(_) => Err("文件已存在，请用新的文件名导出".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save_project_as(&mut self, dir: std::path::PathBuf) {
        if let Err(err) = self.validate_save_destination(&dir) {
            self.record_error(err);
            return;
        }
        let pending = match self.pending_project.take() {
            Some(PendingProject::Unsaved(request)) => Some(request),
            _ => None,
        };
        if pending.is_some() {
            self.studio.answer(Choice::Cancel);
            self.workbench.close_dialog();
        }
        match self.studio.save_as(dir) {
            Ok(()) => {
                if self.dialogs.scripted_unsaved_choice().is_none() {
                    self.replace_owned_dir(None);
                }
                if let Some(request) = pending {
                    self.request_project_transition(request);
                }
            }
            Err(err) => {
                self.record_error(err);
                if let Some(request) = pending {
                    self.request_project_transition(request);
                }
            }
        }
    }

    pub(super) fn apply_project_action(&mut self, action: &V2Action) {
        if !matches!(
            action,
            V2Action::Undo | V2Action::Redo | V2Action::RunAssistantPrompt(_)
        ) && !self.prepare_recording_for_project_io()
        {
            return;
        }
        match action {
            // A. Project Lifecycle & Interchange (11 variants)
            V2Action::NewProject { folder } => {
                self.finish_active_gesture();
                if let Some(folder) = folder
                    .clone()
                    .or_else(|| self.dialogs.pick_new_project_folder())
                {
                    self.request_project_transition(Request::New { folder });
                }
            }
            V2Action::OpenProject { folder } => {
                self.finish_active_gesture();
                if let Some(folder) = folder
                    .clone()
                    .or_else(|| self.dialogs.pick_open_project_folder())
                {
                    self.request_project_transition(Request::Open { folder });
                }
            }
            V2Action::AnswerUnsaved(choice) => self.answer_unsaved(*choice),
            V2Action::Save => {
                self.finish_active_gesture();
                if !self.needs_project_destination() {
                    let applied = self.studio.request(Request::Save);
                    self.record_applied_message(applied.message);
                } else if let Some(dir) = self.dialogs.pick_save_as_folder() {
                    self.save_project_as(dir);
                }
            }
            V2Action::SaveAs { folder } => {
                self.finish_active_gesture();
                if let Some(dir) = folder
                    .clone()
                    .or_else(|| self.dialogs.pick_save_as_folder())
                {
                    self.save_project_as(dir);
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
                    crate::studio::interchange::import_smf_for_insert(&file)
                };
                match res {
                    Ok((imported, report)) => {
                        let start = self.studio.playhead_tick();
                        let applied = self.studio.import_midi_tracks(&imported, start);
                        if !applied.changed {
                            if applied.message.is_some() {
                                self.record_applied_message(applied.message);
                            } else {
                                self.record_notice("未导入 MIDI，文件中没有可插入的音符片段");
                            }
                            return;
                        }
                        self.record_applied_message(applied.message);
                        if let Some(summary) =
                            crate::studio::interchange::format_loss_report_notice_zh(
                                "MIDI", &report,
                            )
                        {
                            self.record_notice(summary);
                        }
                        if let Some(&new_tid) = applied
                            .changes
                            .created
                            .iter()
                            .find(|&&id| self.studio.project().track(TrackId(id)).is_some())
                        {
                            self.workbench.vm.selected_track_id = new_tid;
                        }
                        if let Some(&new_cid) = applied
                            .changes
                            .created
                            .iter()
                            .find(|&&id| self.studio.project().note_clip(ClipId(id)).is_some())
                        {
                            self.workbench.vm.selected_clip_id = new_cid;
                        }
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::ImportDawproject { path } => {
                self.finish_active_gesture();
                if !self.allow_archive_import() {
                    return;
                }
                let resolved = path
                    .clone()
                    .or_else(|| self.dialogs.pick_import_dawproject_file());
                let Some(file) = resolved else {
                    return;
                };
                let root = match create_session_dir("dawproject") {
                    Ok(dir) => dir,
                    Err(err) => {
                        self.record_error(err);
                        return;
                    }
                };
                // The editable document lives in a private working folder, not the archive.
                // Show the song's name, not the process-specific parent, until Save As.
                let stem = file
                    .file_stem()
                    .and_then(|s| std::path::Path::new(s).file_name())
                    .unwrap_or_else(|| std::ffi::OsStr::new("DAWproject"));
                let target_dir = root.join(stem);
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
                        let recovery_root = self
                            .studio
                            .unsaved_recovery_root()
                            .map(|p| p.to_owned())
                            .or_else(|| {
                                self.settings_runtime.prefs_path.as_ref().map(|p| {
                                    p.with_file_name(
                                        crate::lifecycle::recovery::UNSAVED_RECOVERY_DIR_NAME,
                                    )
                                })
                            });
                        self.studio
                            .load_imported_project(project, statuses, target_dir, "");
                        self.studio.mark_unsaved();
                        if let Some(root) = recovery_root {
                            self.studio.enable_unsaved_recovery_in(root);
                        }
                        self.replace_owned_dir(Some(root));
                        let notice = crate::studio::interchange::format_loss_report_notice_zh(
                            "DAWproject",
                            &report,
                        )
                        .unwrap_or_else(|| format!("已导入 {label}"));
                        self.record_notice(notice);
                    }
                    Err(err) => {
                        let _ = std::fs::remove_dir_all(&root);
                        self.record_error(err.to_string());
                    }
                }
            }
            V2Action::Export => self.export_wav(None, ExportRate::Current),
            V2Action::ExportWav { path } => {
                self.export_wav(path.as_deref(), ExportRate::Current);
            }
            V2Action::ExportWavAtRate { path, sample_rate } => {
                self.export_wav(path.as_deref(), ExportRate::Hz(*sample_rate));
            }
            V2Action::ExportMidi { path } | V2Action::ExportDawproject { path } => {
                self.finish_active_gesture();
                let (resolved, extensions, format): (_, &[_], _) =
                    if matches!(action, V2Action::ExportMidi { .. }) {
                        (
                            path.clone()
                                .or_else(|| self.dialogs.pick_export_midi_path()),
                            &["mid", "midi", "ump"],
                            "MIDI",
                        )
                    } else {
                        (
                            path.clone()
                                .or_else(|| self.dialogs.pick_export_dawproject_path()),
                            &["dawproject"],
                            "DAWproject",
                        )
                    };
                let Some(path) = resolved else {
                    return;
                };
                let out_path = match self.export_destination(path, extensions) {
                    Ok(path) => path,
                    Err(err) => {
                        self.record_error(err);
                        return;
                    }
                };
                match self.studio.export_new_interchange(&out_path) {
                    Ok(report) => {
                        let detail = match crate::studio::interchange::loss_summary_zh(&report) {
                            Some(summary) => {
                                let name =
                                    out_path.file_name().unwrap_or_default().to_string_lossy();
                                let audio = if report.items.iter().any(|item| {
                                    item.domain == LossDomain::Asset
                                        && item.severity == LossSeverity::Warning
                                }) {
                                    "，部分音频未嵌入"
                                } else {
                                    ""
                                };
                                if report.items.iter().any(|item| {
                                    item.domain == LossDomain::PluginState
                                        && item.severity == LossSeverity::Dropped
                                }) {
                                    format!("{summary}；已导出 {format}：{name}{audio}")
                                } else {
                                    format!("已导出 {format}：{name}{audio}，{summary}")
                                }
                            }
                            None => format!("已导出 {format}：{}", out_path.display()),
                        };
                        self.record_notice(detail);
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }

            // C. History (2 variants)
            V2Action::Undo | V2Action::Redo => {
                let applied = if matches!(action, V2Action::Redo) {
                    self.studio.redo()
                } else {
                    self.studio.undo()
                };
                self.workbench.delete_key_removes_track = false;
                self.record_applied_message(applied.message);
            }

            // H. Assistant
            V2Action::RunAssistantPrompt(prompt) => {
                self.run_assistant_prompt(prompt);
            }

            _ => {}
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
            .unwrap_or("未选轨道");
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
            .unwrap_or_else(|| "未设置".to_owned());
        let pdc_ms = self.sync.total_pdc_latency_ms();
        let lower = trimmed.to_lowercase();

        let response = if lower.contains("chord")
            || lower.contains("harmony")
            || lower.contains("和弦")
            || lower.contains("调性")
            || lower.contains("调号")
            || lower == "调"
            || lower == "key"
        {
            let clip = self
                .workbench
                .vm
                .selected_clip()
                .map_or("未选片段", |c| c.title.as_str());
            if project
                .note_clip(ClipId(self.workbench.vm.selected_clip_id))
                .is_none()
            {
                format!("调性 {key_sig} · 请先选择一个 MIDI 片段，再分析和弦。")
            } else if chords.is_empty() {
                format!("{clip} · 调性 {key_sig} · 未识别到和弦。")
            } else {
                let seq: Vec<&str> = chords.iter().map(|c| c.label.as_str()).take(8).collect();
                format!("{clip} · 调性 {key_sig} · 和弦 {}", seq.join(" → "))
            }
        } else if lower.contains("mix")
            || lower.contains("loud")
            || lower.contains("lufs")
            || lower.contains("clip")
            || lower.contains("混音")
            || lower.contains("响度")
        {
            if meter == Default::default() {
                "主总线尚无可用信号，无法判断响度或削波。".to_owned()
            } else {
                let clip_warn = if meter.clip_l || meter.clip_r {
                    "检测到削波，请降低总线增益"
                } else {
                    "未检测到削波"
                };
                format!(
                    "主总线综合响度 {:.1} LUFS，短时 {:.1} LUFS，真峰值 {:.1} dBTP。{clip_warn}。",
                    meter.integrated_lufs, meter.short_term_lufs, meter.true_peak_dbtp
                )
            }
        } else if lower.contains("cpu")
            || lower.contains("freeze")
            || lower.contains("latency")
            || lower.contains("冻结")
            || lower.contains("延迟")
        {
            let frozen_label = if frozen { "已冻结" } else { "未冻结" };
            format!(
                "{selected_track_name} · {frozen_label} · {} 台设备。工程延迟补偿 {:.1} ms（{} 个采样）· CPU {:.1}%。",
                devices.len(),
                pdc_ms,
                self.sync.total_pdc_latency_frames(),
                self.workbench.vm.cpu_pct
            )
        } else if [
            "概览",
            "概况",
            "工程信息",
            "项目概况",
            "overview",
            "summary",
            "bpm",
        ]
        .iter()
        .any(|key| lower.contains(key))
        {
            let dev_names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).take(4).collect();
            let chain = if dev_names.is_empty() {
                "无设备".to_owned()
            } else {
                dev_names.join(" → ")
            };
            format!(
                "工程概览 · {:.1} BPM · {}/{} · 调性 {key_sig} · 律动 {}% · {track_count} 条轨道 · {clip_count} 个片段。{selected_track_name}（{chain}）· 延迟补偿 {:.1} ms。",
                self.workbench.vm.bpm,
                self.workbench.vm.meter_num,
                self.workbench.vm.meter_den,
                self.studio.groove_pct(),
                pdc_ms
            )
        } else {
            format!(
                "未识别这条指令。目前支持：{}。",
                purloom_features::sidebar::QUICK_PROMPTS.join("、")
            )
        };
        self.workbench.vm.assistant_prompt = trimmed.to_owned();
        self.workbench.vm.assistant_response = response;
    }
}

#[cfg(test)]
mod temporary_insert_tests {
    use super::*;
    use crate::lifecycle::NativeV2Dialogs;
    use crate::studio::Services;
    use crate::v2_app::{V2HeadlessApp, V2SettingsRuntime};
    use purloom_engine::{make_mock_descriptor, PluginFormat, WorkerPluginSpec};
    use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton, WidgetId};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    const LEAVE: WidgetId = WidgetId::named("shell.temporary-inserts.leave");
    const BACK: WidgetId = WidgetId::named("shell.unsaved.cancel");
    const SAVE: WidgetId = WidgetId::named("shell.unsaved.save");

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn song(format: PluginFormat) -> (Scratch, V2HeadlessApp, u64) {
        let root = Scratch(create_session_dir("hosted-loss").unwrap());
        let mut app = V2HeadlessApp::new_starter_in(root.0.join("song"), Services::headless())
            .unwrap()
            .with_dialogs(Box::new(NativeV2Dialogs));
        let track = app
            .studio()
            .project()
            .tracks()
            .iter()
            .find(|track| track.kind == purloom_core::TrackKind::AudioOrInstrument)
            .unwrap()
            .id;
        let desc = make_mock_descriptor(1, "test.temporary", format, 0);
        app.studio_mut()
            .set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(0.5));
        let slot = match format {
            PluginFormat::Vst3 => app
                .controller_mut()
                .insert_clap_plugin(desc, Some(track.0))
                .unwrap(),
            PluginFormat::Clap => {
                let mut rt = V2SettingsRuntime::in_memory();
                app.controller_mut()
                    .insert_clap_plugin_slot(&mut rt, 13, track, desc, None)
                    .unwrap();
                13
            }
        };
        assert!(!app.studio().is_dirty());
        (root, app, slot)
    }

    fn finish_save(app: &mut V2HeadlessApp) {
        let start = Instant::now();
        while app.studio().jobs().saving && start.elapsed() < Duration::from_secs(3) {
            app.poll_and_sync(start.elapsed().as_secs_f64());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!app.studio().jobs().saving && !app.studio().is_dirty());
    }

    fn click(app: &mut V2HeadlessApp, id: WidgetId) {
        let pos = app
            .workbench()
            .hit_stack()
            .get(id)
            .expect("dialog button")
            .rect
            .center();
        app.tick(960, 600, 1.0, 0.016, &primary(pos), 0.13);
    }

    fn primary(pos: purloom_gfx::Point) -> [InputEvent; 3] {
        [
            InputEvent::PointerMove { pos, time: 0.10 },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.11,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 0.12,
            },
        ]
    }

    struct HeldImport {
        app: V2HeadlessApp,
        root: Scratch,
        source: PathBuf,
        pcm: Vec<u8>,
        track: TrackId,
    }

    fn import_during_automation_gesture() -> HeldImport {
        use crate::lifecycle::{create_project, project_file};
        use purloom_core::{Command, TrackUiMeta};
        use purloom_features::{arranger::ID_AUTO_LANE_BASE, ControlPhase};
        use purloom_gfx::Point;

        let root = Scratch(create_session_dir("import-after-gesture").unwrap());
        let folder = root.0.join("song");
        let source = root.0.join("take.wav");
        let pcm = purloom_audio_io::encode_wav(
            &[0.125; 4800],
            1,
            48_000,
            OutputFormat::Pcm24,
            Dither::None,
        )
        .unwrap();
        std::fs::write(&source, &pcm).unwrap();
        let mut project = create_project(&folder).unwrap();
        project
            .apply(Command::AddTrack {
                name: "Automation".into(),
            })
            .unwrap();
        let track = project.tracks()[0].id;
        project
            .set_track_ui_meta(
                track,
                Some(TrackUiMeta {
                    automation_open: true,
                    ..TrackUiMeta::default()
                }),
            )
            .unwrap();
        project.save_atomic(project_file(&folder)).unwrap();

        let (deliver, delivered) = std::sync::mpsc::channel();
        let mut services = Services::headless();
        services.wake = std::sync::Arc::new(move || {
            if std::thread::current().name() == Some("purloom-project") {
                let _ = deliver.send(());
            }
        });
        let mut app = V2HeadlessApp::open_folder(&folder, services)
            .unwrap()
            .with_dialogs(Box::new(NativeV2Dialogs));
        app.controller_mut().startup_probe = false;
        assert!(!app.studio().is_dirty());
        app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
        app.tick(1280, 800, 1., 0.016, &[], 0.1);
        assert!(!app.studio().is_dirty());
        assert!(app.studio().project().lanes().is_empty());
        let rect = app
            .workbench()
            .hit_stack()
            .get(ID_AUTO_LANE_BASE.child(track.0))
            .expect("arranger automation lane")
            .rect;
        let origin = Point::new(rect.x + 32., rect.center().y);
        let moved = Point::new(origin.x + 36., origin.y - 5.);

        let ctrl = app.controller_mut();
        ctrl.dispatch_actions(&[V2Action::ImportAudio {
            files: vec![source.clone()],
        }]);
        assert_eq!(ctrl.studio().jobs().importing, 1);
        let drag = ctrl.compose_frame(
            1280,
            800,
            1.,
            0.016,
            &[
                InputEvent::PointerDown {
                    pos: origin,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.2,
                },
                InputEvent::PointerMove {
                    pos: moved,
                    time: 0.3,
                },
            ],
        );
        assert!(
            drag.actions
                .iter()
                .any(|a| track_automation_phase(a, track, ControlPhase::Begin)),
            "{:?}",
            drag.actions
        );
        ctrl.dispatch_actions(&drag.actions);
        assert!(ctrl.history_group_open);
        assert!(!ctrl.studio().editor().busy());
        assert!(!ctrl.studio().project().lanes().is_empty());
        delivered
            .recv_timeout(Duration::from_secs(5))
            .expect("worker has queued the WAV result");

        HeldImport {
            app,
            root,
            source,
            pcm,
            track,
        }
    }

    fn track_automation_phase(
        action: &V2Action,
        track: TrackId,
        want: purloom_features::ControlPhase,
    ) -> bool {
        matches!(
            action,
            V2Action::SetTrackAutoPoint { track_id, phase, .. }
                if *track_id == track.0 && *phase == want
        )
    }

    #[test]
    fn v2_audio_import_does_not_join_a_canceled_automation_gesture() {
        use purloom_features::ControlPhase;

        let HeldImport {
            root,
            mut app,
            source,
            pcm,
            track,
        } = import_during_automation_gesture();
        let phase = |a: &V2Action, want| track_automation_phase(a, track, want);
        let folder = root.0.join("song");
        let leave = app.tick(1280, 800, 1., 0.016, &[InputEvent::PointerLeave], 0.4);
        assert!(!leave
            .frame
            .actions
            .iter()
            .any(|a| phase(a, ControlPhase::End) || phase(a, ControlPhase::Cancel)));
        assert!(app.controller().history_group_open);
        app.poll_and_sync(0.5);
        let before_escape = (
            app.studio().jobs().importing,
            app.studio().project().assets().len(),
            app.studio().project().clips().len(),
        );

        let canceled = app.tick(
            1280,
            800,
            1.,
            0.016,
            &[InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            }],
            0.6,
        );
        assert!(
            canceled
                .frame
                .actions
                .iter()
                .any(|a| phase(a, ControlPhase::Cancel)),
            "{:?}",
            canceled.frame.actions
        );
        assert!(!app.controller().history_group_open);
        app.poll_and_sync(0.7);
        assert!(app.studio().project().lanes().is_empty());
        assert_eq!(
            app.studio().project().assets().len(),
            1,
            "Escape rolled back a published import; before Escape: {before_escape:?}",
        );
        assert_eq!(before_escape, (1, 0, 0), "import must wait for the gesture");
        assert_eq!(app.studio().project().clips().len(), 1);
        assert_eq!(app.studio().jobs().importing, 0);
        assert_eq!(
            app.notices()
                .iter()
                .filter(|text| text.as_str() == "Imported 1 file(s), skipped 0")
                .count(),
            1
        );
        let (id, asset) = app.studio().project().assets().iter().next().unwrap();
        assert_eq!(
            purloom_core::hash_file(&folder.join(&asset.rel_path)).unwrap(),
            asset.content_hash
        );
        let imported = *id;
        assert_eq!(app.studio().history().undo_len(), 1);
        app.dispatch_actions(&[V2Action::Undo]);
        assert!(app.studio().project().assets().is_empty());
        assert!(app.studio().project().clips().is_empty());
        assert!(app.studio().project().track(track).is_some());
        assert!(app.studio().project().lanes().is_empty());
        app.dispatch_actions(&[V2Action::Redo]);
        assert!(app.studio().project().assets().contains_key(&imported));
        assert_eq!(app.studio().project().clips().len(), 1);
        assert_eq!(std::fs::read(&source).unwrap(), pcm);
    }

    fn focus_loss_and_project_action(
        app: &mut V2HeadlessApp,
        track: TrackId,
        action: V2Action,
        poll: bool,
    ) {
        if poll {
            app.poll_and_sync(0.4);
        }
        assert!(app.controller().history_group_open);
        assert_eq!(app.studio().jobs().importing, 1);
        assert!(app.studio().project().assets().is_empty());
        assert!(app.studio().project().clips().is_empty());
        let ctrl = app.controller_mut();
        let mut frame = ctrl.compose_frame(1280, 800, 1., 0.016, &[InputEvent::PointerCancel]);
        assert!(
            frame.actions.iter().any(|a| track_automation_phase(
                a,
                track,
                purloom_features::ControlPhase::Cancel,
            )),
            "{:?}",
            frame.actions
        );
        frame.actions.push(action);
        ctrl.dispatch_actions(&frame.actions);
        assert!(!ctrl.history_group_open);
        assert!(ctrl.studio().project().lanes().is_empty());
    }

    #[test]
    fn v2_focus_loss_and_close_in_the_same_frame_prompt_for_the_held_import() {
        close_during_import(true);
    }

    #[test]
    fn v2_focus_loss_and_close_after_the_last_poll_include_the_queued_import() {
        close_during_import(false);
    }

    fn close_during_import(poll: bool) {
        let HeldImport {
            root: _root,
            mut app,
            track,
            ..
        } = import_during_automation_gesture();
        focus_loss_and_project_action(&mut app, track, V2Action::CloseWindow, poll);
        assert!(
            !app.controller().should_close(),
            "close discarded the held import"
        );
        assert!(app.studio().is_open());
        assert_eq!(app.studio().jobs().importing, 0);
        assert_eq!(app.studio().project().assets().len(), 1);
        assert_eq!(app.studio().project().clips().len(), 1);
        assert!(app.studio().is_dirty());
        assert_eq!(
            app.studio().question(),
            Some(crate::studio::Question::SaveChanges {
                then: crate::lifecycle::Intent::Close,
            })
        );
        assert!(matches!(
            &app.controller().pending_project,
            Some(PendingProject::Unsaved(Request::Close))
        ));
    }

    #[test]
    fn v2_focus_loss_and_save_in_the_same_frame_include_the_held_import() {
        save_during_import(true);
    }

    #[test]
    fn v2_focus_loss_and_save_after_the_last_poll_include_the_queued_import() {
        save_during_import(false);
    }

    fn save_during_import(poll: bool) {
        let HeldImport {
            root,
            mut app,
            track,
            ..
        } = import_during_automation_gesture();
        focus_loss_and_project_action(&mut app, track, V2Action::Save, poll);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.studio().jobs().saving {
            assert!(Instant::now() < deadline, "save did not finish");
            app.poll_and_sync(1.);
            std::thread::yield_now();
        }
        let folder = root.0.join("song");
        let reopened = purloom_core::open_project(&crate::lifecycle::project_file(&folder))
            .unwrap()
            .project;
        assert_eq!(reopened.assets().len(), 1);
        assert_eq!(reopened.clips().len(), 1);
        assert!(reopened.lanes().is_empty());
        assert!(!app.studio().is_dirty());
    }

    #[test]
    fn v2_focus_loss_and_save_as_in_the_same_frame_include_the_held_import() {
        save_as_during_import(true);
    }

    #[test]
    fn v2_focus_loss_and_save_as_after_the_last_poll_include_the_queued_import() {
        save_as_during_import(false);
    }

    fn save_as_during_import(poll: bool) {
        let HeldImport {
            root,
            mut app,
            track,
            ..
        } = import_during_automation_gesture();
        let copy = root.0.join("copy");
        focus_loss_and_project_action(
            &mut app,
            track,
            V2Action::SaveAs {
                folder: Some(copy.clone()),
            },
            poll,
        );
        assert_eq!(app.studio().folder(), Some(copy.as_path()));
        assert_eq!(app.studio().jobs().importing, 0);
        let reopened = purloom_core::open_project(&crate::lifecycle::project_file(&copy))
            .unwrap()
            .project;
        assert_eq!(reopened.assets().len(), 1);
        assert_eq!(reopened.clips().len(), 1);
        assert!(reopened.lanes().is_empty());
        let asset = reopened.assets().values().next().unwrap();
        assert_eq!(
            purloom_core::hash_file(&copy.join(&asset.rel_path)).unwrap(),
            asset.content_hash
        );
    }

    #[test]
    fn temporary_insert_recovery_only_accepts_a_click_after_the_new_offer_is_painted() {
        use purloom_features::dialogs_settings::layout_crash_recovery_modal;
        use purloom_gfx::Rect;
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let wb = app.workbench_mut();
        let layout =
            layout_crash_recovery_modal(Rect::new(0.0, 0.0, 960.0, 600.0), &wb.vm.crash_recovery);
        let click = primary(layout.discard_btn.center());
        wb.open_crash_recovery("rescue");
        let before = wb.frame(960, 600, 1.0, 0.016, &click);
        assert!(wb.vm.crash_recovery.open && !before.actions.contains(&V2Action::DiscardRecovery));
        wb.open_crash_recovery("newer rescue");
        let switched = wb.frame(960, 600, 1.0, 0.016, &click);
        assert!(
            wb.vm.crash_recovery.open && !switched.actions.contains(&V2Action::DiscardRecovery)
        );
        let after = wb.frame(960, 600, 1.0, 0.016, &click);
        assert!(after.actions.contains(&V2Action::DiscardRecovery));
        wb.open_crash_recovery("defer");
        let mut escape = vec![InputEvent::Key {
            key: Key::Escape,
            mods: Modifiers::default(),
        }];
        escape.extend(click);
        let canceled = wb.frame(960, 600, 1.0, 0.016, &escape);
        assert!(!wb.vm.crash_recovery.open && canceled.actions.is_empty());
    }

    #[test]
    fn temporary_insert_warns_on_both_insert_paths_and_real_save_events_only() {
        for format in [PluginFormat::Clap, PluginFormat::Vst3] {
            let (root, mut app, slot) = song(format);
            let msg = app.workbench().active_toast().unwrap().message.as_str();
            assert!(
                msg.contains("仅本次") && msg.contains("test.temporary"),
                "{msg}"
            );
            app.take_notices();
            app.dispatch_actions(&[V2Action::Save]);
            finish_save(&mut app);
            let copy = root.0.join("copy");
            app.dispatch_actions(&[V2Action::SaveAs {
                folder: Some(copy.clone()),
            }]);
            assert_eq!(app.studio().folder(), Some(copy.as_path()));
            assert!(app.studio().external_plugin_monitor(slot).is_some());
            assert!(Studio::open_folder(&copy, Services::headless())
                .unwrap()
                .external_plugin_monitor(slot)
                .is_none());
            for _ in 0..3 {
                app.poll_and_sync(0.5);
            }
            let notices = app.take_notices();
            assert_eq!(
                notices
                    .iter()
                    .filter(|n| n.contains("未保存外部插件"))
                    .count(),
                2,
                "{notices:?}"
            );
            assert!(!notices.iter().any(|n| n == "Saved"));
            assert!(app.studio_mut().remove_external_plugin(slot));
            app.dispatch_actions(&[V2Action::Save]);
            finish_save(&mut app);
            assert!(!app.notices().iter().any(|n| n.contains("外部插件")));
            app.dispatch_actions(&[V2Action::CloseWindow]);
            assert!(app.window_state().2);
        }
    }

    #[test]
    fn temporary_insert_clean_close_defaults_to_return_and_requires_deliberate_leave() {
        let (_root, mut app, slot) = song(PluginFormat::Vst3);
        for key in [Key::Enter, Key::Escape] {
            app.dispatch_actions(&[
                V2Action::CloseWindow,
                V2Action::AnswerUnsaved(UnsavedChoice::Discard),
            ]);
            app.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
            assert!(
                !app.window_state().2,
                "clean close silently lost the insert"
            );
            app.tick(960, 600, 1.0, 0.016, &[], 0.02);
            assert!(app.workbench().hit_stack().get(LEAVE).is_some());
            assert!(app.workbench().hit_stack().get(SAVE).is_none());
            assert!(app
                .workbench()
                .hit_stack()
                .get(purloom_features::topbar::ID_PLAY)
                .is_none());
            app.tick(
                960,
                600,
                1.0,
                0.016,
                &[InputEvent::Key {
                    key,
                    mods: Modifiers::default(),
                }],
                0.05,
            );
            assert!(app.workbench().active_dialog.is_none() && !app.window_state().2);
            assert!(app.studio().external_plugin_monitor(slot).is_some());
        }
        app.dispatch_actions(&[V2Action::CloseWindow]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.10);
        click(&mut app, LEAVE);
        assert!(app.window_state().2);
    }

    #[test]
    fn temporary_insert_cancel_preserves_every_replacement_route_before_io() {
        let (root, mut app, slot) = song(PluginFormat::Clap);
        let next = root.0.join("next");
        app.take_notices();
        for action in [
            V2Action::NewProject {
                folder: Some(next.clone()),
            },
            V2Action::OpenProject {
                folder: Some(root.0.join("song")),
            },
            V2Action::ImportDawproject {
                path: Some(root.0.join("missing.dawproject")),
            },
            V2Action::RecoverLastSession,
        ] {
            app.dispatch_actions(&[action]);
            app.tick(960, 600, 1.0, 0.016, &[], 0.02);
            assert!(app.workbench().hit_stack().get(LEAVE).is_some());
            assert!(!next.exists() && !app.studio().jobs().opening);
            click(&mut app, BACK);
            assert!(app.studio().external_plugin_monitor(slot).is_some());
            assert!(app.workbench().active_dialog.is_none());
        }
        assert!(app.notices().is_empty(), "{:?}", app.notices());
        app.dispatch_actions(&[V2Action::NewProject {
            folder: Some(next.clone()),
        }]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.10);
        click(&mut app, LEAVE);
        assert_eq!(app.studio().folder(), Some(next.as_path()));
        assert!(app.studio().external_plugin_monitor(slot).is_none());
    }

    #[test]
    fn temporary_insert_acknowledgement_does_not_discard_a_dirty_song() {
        let (_root, mut app, slot) = song(PluginFormat::Clap);
        app.dispatch_actions(&[
            V2Action::SetBpm {
                bpm: 143.0,
                phase: purloom_features::ControlPhase::End,
            },
            V2Action::CloseWindow,
        ]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        let continue_at = app
            .workbench()
            .hit_stack()
            .get(LEAVE)
            .unwrap()
            .rect
            .center();
        click(&mut app, LEAVE);
        assert!(app.studio().question().is_some());
        assert!(app.workbench().hit_stack().get(SAVE).is_some());
        assert!(app
            .workbench()
            .hit_stack()
            .get(BACK)
            .unwrap()
            .rect
            .contains(continue_at));
        click(&mut app, BACK);
        assert!(app.studio().is_dirty() && !app.window_state().2);
        assert!(app.studio().external_plugin_monitor(slot).is_some());
        assert!(!app
            .notices()
            .iter()
            .any(|n| n == "Saved" || n.contains("已保存")));
    }

    #[test]
    fn temporary_insert_cannot_join_a_song_while_open_or_save_is_in_flight() {
        for opening in [true, false] {
            let (root, mut app, slot) = song(PluginFormat::Clap);
            assert!(app.studio_mut().remove_external_plugin(slot));
            let ctrl = app.controller_mut();
            let track = ctrl
                .studio()
                .project()
                .tracks()
                .iter()
                .find(|track| track.kind == purloom_core::TrackKind::AudioOrInstrument)
                .unwrap()
                .id;
            let action = if opening {
                V2Action::OpenProject {
                    folder: Some(root.0.join("song")),
                }
            } else {
                V2Action::Save
            };
            ctrl.dispatch_actions(&[action]);
            assert!(ctrl.studio().jobs().opening || ctrl.studio().jobs().saving);
            let desc = make_mock_descriptor(2, "test.temporary", PluginFormat::Clap, 0);
            let mut runtime = V2SettingsRuntime::in_memory();
            let direct = ctrl.insert_clap_plugin(desc.clone(), Some(track.0));
            let registered = ctrl.insert_clap_plugin_slot(&mut runtime, 101, track, desc, None);
            assert!(direct.is_none() && registered.is_err());
            assert!(runtime.hosted_slots.is_empty());
            assert!(ctrl.studio().external_plugin_slot_latencies().is_empty());
        }
    }

    #[test]
    fn temporary_insert_late_recovery_offer_cancels_the_pending_save_question() {
        let (root, mut app, slot) = song(PluginFormat::Clap);
        app.controller_mut().startup_probe = false;
        let folder = root.0.join("song");
        let info =
            Studio::write_recovery_checkpoint_to(&folder, app.studio().project(), 7).unwrap();
        app.dispatch_actions(&[
            V2Action::SetBpm {
                bpm: 143.0,
                phase: purloom_features::ControlPhase::End,
            },
            V2Action::CloseWindow,
        ]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        click(&mut app, LEAVE);
        assert!(app.studio().question().is_some());
        app.studio_mut().request_recovery_probe();
        let limit = Instant::now() + Duration::from_secs(3);
        while !app.vm().crash_recovery.open && Instant::now() < limit {
            app.poll_and_sync(0.20);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(app.vm().crash_recovery.open);
        assert!(app.studio().question().is_none() && app.controller().pending_project.is_none());
        app.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
        app.tick(
            960,
            600,
            1.0,
            0.016,
            &[InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            }],
            0.25,
        );
        assert!(!app.vm().crash_recovery.open && !app.window_state().2);
        assert!(app.studio().is_dirty() && app.studio().external_plugin_monitor(slot).is_some());
        assert!(Studio::probe_recovery_points(&folder).contains(&info));
        app.dispatch_actions(&[V2Action::CloseWindow]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.30);
        assert!(app.workbench().hit_stack().get(LEAVE).is_some());
    }

    fn other_audio_track(app: &V2HeadlessApp, first: TrackId) -> TrackId {
        app.studio()
            .project()
            .tracks()
            .iter()
            .find(|t| t.id != first && t.kind == purloom_core::TrackKind::AudioOrInstrument)
            .unwrap()
            .id
    }

    fn disconnected(app: &V2HeadlessApp) -> Vec<(TrackId, u64)> {
        app.studio().disconnected_plugin_slots().collect()
    }

    fn remove_and_undo(studio: &mut Studio, tracks: &[TrackId]) {
        assert!(studio.remove_tracks(tracks).changed);
        assert!(studio.undo().changed);
    }

    fn add_history_insert(app: &mut V2HeadlessApp, track: TrackId, slot: u64) {
        let desc = make_mock_descriptor(2, "test.temporary", PluginFormat::Clap, 0);
        app.studio_mut()
            .insert_external_plugin(slot, track, desc)
            .unwrap();
    }

    fn new_hosted_track(app: &mut V2HeadlessApp) -> TrackId {
        app.dispatch_actions(&[V2Action::AddTrack {
            kind: purloom_features::TrackKindVm::AudioOrInstrument,
            name: Some("Lead".to_owned()),
        }]);
        let track = TrackId(app.workbench().vm.selected_track_id);
        add_history_insert(app, track, 14);
        track
    }

    fn history_key(app: &mut V2HeadlessApp, key: Key) {
        let event = InputEvent::Key {
            key,
            mods: Modifiers {
                ctrl: matches!(key, Key::Char(_)),
                ..Modifiers::default()
            },
        };
        app.tick(960, 600, 1.0, 0.016, &[event], 0.15);
    }

    #[test]
    fn temporary_insert_history_ctrl_z_needs_consent_only_if_it_would_drop_an_insert() {
        let (_root, mut app, slot) = song(PluginFormat::Clap);
        app.dispatch_actions(&[V2Action::Undo, V2Action::Redo]);
        assert!(app.workbench().active_dialog.is_none());
        let track = new_hosted_track(&mut app);
        let before = app.studio().history().undo_len();
        app.dispatch_actions(&[V2Action::SetBpm {
            bpm: 137.0,
            phase: purloom_features::ControlPhase::Begin,
        }]);
        history_key(&mut app, Key::Char('z'));
        assert!(app.workbench().active_dialog.is_none());
        assert_eq!(app.studio().history().undo_len(), before);
        assert!(app.studio().project().track(track).is_some());

        for cancel in [Key::Enter, Key::Escape] {
            history_key(&mut app, Key::Char('z'));
            assert!(app.studio().external_plugin_monitor(14).is_some());
            assert!(matches!(
                app.workbench().active_dialog.as_ref(),
                Some(purloom_features::shell::ShellDialogSlot::HistoryWithInserts { redo: false, target })
                    if target.contains("Lead") && target.contains("槽 14")
            ));
            assert!(app.workbench().hit_stack().get(LEAVE).is_some());
            history_key(&mut app, cancel);
            assert!(app.workbench().active_dialog.is_none());
            assert_eq!(app.studio().history().undo_len(), before);
        }
        history_key(&mut app, Key::Char('z'));
        click(&mut app, LEAVE);
        assert!(app.studio().project().track(track).is_none());
        assert!(app.studio().external_plugin_monitor(slot).is_some());
        assert_eq!(app.studio().history().undo_len(), before - 1);
        history_key(&mut app, Key::Char('y'));
        assert_eq!(disconnected(&app), [(track, 14)]);
        assert!(app.workbench().active_dialog.is_none());
    }

    #[test]
    fn temporary_insert_history_ctrl_y_rechecks_all_reinserted_tracks_as_one_step() {
        let (_root, mut app, slot) = song(PluginFormat::Clap);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        let other = other_audio_track(&app, track);
        remove_and_undo(app.studio_mut(), &[track, other]);
        add_history_insert(&mut app, track, slot);
        add_history_insert(&mut app, other, 14);
        let before = app.studio().history().redo_len();
        history_key(&mut app, Key::Char('y'));
        assert_eq!(app.studio().history().redo_len(), before);
        assert!(matches!(
            app.workbench().active_dialog.as_ref(),
            Some(purloom_features::shell::ShellDialogSlot::HistoryWithInserts { redo: true, target })
                if target.contains("2 个插件") && target.contains(&format!("轨{}·槽{slot}", track.0))
                    && target.contains(&format!("轨{}·槽14", other.0))
        ));
        assert!(app.workbench().hit_stack().get(LEAVE).is_some());
        click(&mut app, BACK);
        assert!(app.studio().external_plugin_monitor(slot).is_some());
        assert!(app.studio().external_plugin_monitor(14).is_some());
        history_key(&mut app, Key::Char('y'));
        app.dispatch_actions(&[
            V2Action::AnswerUnsaved(UnsavedChoice::Discard),
            V2Action::Undo,
        ]);
        assert_eq!(app.studio().history().redo_len(), before - 1);
        assert!(app.studio().project().track(track).is_none());
        assert!(app.studio().project().track(other).is_none());
    }

    #[test]
    fn temporary_insert_history_stale_confirm_cannot_undo_a_newer_edit_or_replacement() {
        let (_root, mut app, _slot) = song(PluginFormat::Clap);
        let track = new_hosted_track(&mut app);
        for replace in [false, true] {
            app.dispatch_actions(&[
                V2Action::Undo,
                V2Action::AnswerUnsaved(UnsavedChoice::Discard),
            ]);
            app.tick(960, 600, 1.0, 0.016, &[], 0.2);
            assert!(app.workbench().hit_stack().get(LEAVE).is_some());
            if replace {
                assert!(app.studio_mut().remove_external_plugin(14));
                add_history_insert(&mut app, track, 14);
            } else {
                assert!(
                    app.studio_mut()
                        .add_track_with_kind(
                            "New edit".to_owned(),
                            purloom_core::TrackKind::AudioOrInstrument,
                            None,
                        )
                        .changed
                );
                assert!(app.studio_mut().undo().changed);
            }
            let before = app.studio().revision();
            click(&mut app, LEAVE);
            assert_eq!(app.studio().revision(), before);
            assert!(app.studio().external_plugin_monitor(14).is_some());
            assert!(app.workbench().active_dialog.is_none());
        }
    }

    #[test]
    fn temporary_insert_track_deletion_checks_the_visible_target_before_committing() {
        let (_root, mut app, slot) = song(PluginFormat::Vst3);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        let other = other_audio_track(&app, track);
        let delete = |id: TrackId| [V2Action::SelectTrack(id.0), V2Action::DeleteSelectedTrack];
        app.dispatch_actions(&delete(other));
        assert!(app.studio().project().track(other).is_none());
        assert!(app.workbench().active_dialog.is_none());
        app.dispatch_actions(&[V2Action::Undo]);
        let original = app.studio().project().snapshot();
        let undo = app.studio().history().undo_len();
        for stale in [false, true] {
            app.dispatch_actions(&delete(track));
            app.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
            assert_eq!(
                app.studio().project().tracks().len(),
                original.tracks().len()
            );
            app.tick(960, 600, 1.0, 0.016, &[], 0.02);
            if stale {
                app.workbench_mut().vm.selected_track_id = other.0;
                app.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
            } else {
                click(&mut app, BACK);
            }
            assert!(app.workbench().active_dialog.is_none());
            assert_eq!(app.studio().history().undo_len(), undo);
            assert_eq!(app.studio().project(), &original);
            assert!(app.studio().external_plugin_monitor(slot).is_some());
        }
        app.dispatch_actions(&delete(track));
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        click(&mut app, LEAVE);
        assert!(app.studio().project().track(track).is_none());
        assert_eq!(app.studio().history().undo_len(), undo + 1);
        app.dispatch_actions(&[V2Action::Undo]);
        assert!(app.studio().project().track(track).is_some());
        assert!(app.studio().external_plugin_monitor(slot).is_none());
        assert_eq!(disconnected(&app), [(track, slot)]);
    }

    #[test]
    fn temporary_insert_wav_confirmation_only_accepts_one_loss_and_never_starts_a_mix() {
        let (root, app, slot) = song(PluginFormat::Clap);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        let other = other_audio_track(&app, track);
        let out = root.0.join("master.wav");
        let mut dialogs = crate::lifecycle::QueuedV2Dialogs::default();
        dialogs.queue_export_wav(Some(out.clone()));
        let mut app = app.with_queued_dialogs(dialogs);
        let desc = make_mock_descriptor(2, "test.temporary", PluginFormat::Clap, 0);
        app.studio_mut()
            .insert_external_plugin(14, other, desc)
            .unwrap();
        remove_and_undo(app.studio_mut(), &[track, other]);
        let both = disconnected(&app);
        assert_eq!(both.len(), 2);
        app.dispatch_actions(&[V2Action::Export]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        assert!(app.workbench().hit_stack().get(LEAVE).is_some());
        app.tick(
            960,
            600,
            1.0,
            0.016,
            &[InputEvent::Key {
                key: Key::Enter,
                mods: Modifiers::default(),
            }],
            0.05,
        );
        assert_eq!(disconnected(&app), both);
        assert!(app.notices().last().unwrap().contains("重新插入"));
        for remaining in [&both[1..], &both[2..]] {
            app.dispatch_actions(&[V2Action::ExportWav {
                path: Some(out.clone()),
            }]);
            app.tick(960, 600, 1.0, 0.016, &[], 0.02);
            let (track, slot) = disconnected(&app)[0];
            let name = &app.studio().project().track(track).unwrap().name;
            assert!(matches!(
                app.workbench().active_dialog.as_ref(),
                Some(purloom_features::shell::ShellDialogSlot::DisconnectedInsert { target })
                    if target.contains(name) && target.contains(&format!("槽 {slot}"))
            ));
            let hits = app.workbench().hit_stack();
            let confirm = hits.get(LEAVE).unwrap().rect;
            assert!(confirm.width >= 128.0 && confirm.right() < hits.get(BACK).unwrap().rect.x);
            click(&mut app, LEAVE);
            assert_eq!(disconnected(&app), remaining);
            assert!(app.workbench().active_dialog.is_none());
            assert!(app.studio().export_progress().is_none() && !out.exists());
        }
        assert!(app.notices().last().unwrap().contains("再次"));
        app.dispatch_actions(&[V2Action::Export]);
        let start = Instant::now();
        while app.studio().export_progress().is_some() && start.elapsed() < Duration::from_secs(8) {
            app.poll_and_sync(start.elapsed().as_secs_f64());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(out.is_file(), "{:?}", app.notices());
    }

    #[test]
    fn n3y_explicit_wav_rate_cannot_bypass_disconnected_insert_prompt() {
        let (root, mut app, slot) = song(PluginFormat::Clap);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        remove_and_undo(app.studio_mut(), &[track]);
        let path = root.0.join("incomplete.wav");
        app.dispatch_actions(&[V2Action::ExportWavAtRate {
            path: Some(path.clone()),
            sample_rate: 96_000,
        }]);
        app.tick(960, 600, 1., 0.016, &[], 0.10);
        assert!(app.workbench().hit_stack().get(LEAVE).is_some());
        assert_eq!(disconnected(&app), [(track, slot)]);
        assert!(app.studio().export_progress().is_none() && !path.exists());
    }

    #[test]
    fn temporary_insert_one_confirmation_cannot_authorize_a_later_loss_of_the_same_slot() {
        let (root, mut app, slot) = song(PluginFormat::Clap);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        remove_and_undo(app.studio_mut(), &[track]);
        let path = root.0.join("never.wav");
        app.dispatch_actions(&[V2Action::ExportWav {
            path: Some(path.clone()),
        }]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        assert!(app.workbench().hit_stack().get(LEAVE).is_some());

        let desc = make_mock_descriptor(1, "test.temporary", PluginFormat::Clap, 0);
        let mut rt = V2SettingsRuntime::in_memory();
        let ctrl = app.controller_mut();
        assert!(ctrl
            .insert_clap_plugin(desc.clone(), Some(track.0))
            .is_none());
        assert!(ctrl
            .insert_clap_plugin_slot(&mut rt, slot, track, desc.clone(), None)
            .is_err());
        assert!(rt.hosted_slots.is_empty());
        let generation = ctrl.studio().generation();
        ctrl.studio_mut()
            .insert_external_plugin(slot, track, desc)
            .unwrap();
        assert!(ctrl.studio().disconnected_plugin_slots().next().is_none());
        remove_and_undo(ctrl.studio_mut(), &[track]);
        assert_eq!(ctrl.studio().generation(), generation);
        ctrl.dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
        assert_eq!(disconnected(&app), [(track, slot)]);
        assert!(app.studio().export_progress().is_none() && !path.exists());
    }

    #[test]
    fn temporary_insert_stale_consent_cannot_clear_the_same_slot_in_a_reopened_song() {
        let (root, mut app, slot) = song(PluginFormat::Clap);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        remove_and_undo(app.studio_mut(), &[track]);
        let generation = app.studio().generation();
        app.dispatch_actions(&[V2Action::ExportWav {
            path: Some(root.0.join("stale.wav")),
        }]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        assert!(app.workbench().hit_stack().get(LEAVE).is_some());
        let s = app.studio_mut();
        s.request(Request::Open {
            folder: root.0.join("song"),
        });
        if s.question().is_some() {
            s.answer(Choice::Discard);
        }
        let start = Instant::now();
        while s.jobs().opening && start.elapsed() < Duration::from_secs(3) {
            s.poll(start.elapsed().as_secs_f64());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_ne!(s.generation(), generation);
        let desc = make_mock_descriptor(1, "test.temporary", PluginFormat::Clap, 0);
        s.set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(0.5));
        s.insert_external_plugin(slot, track, desc).unwrap();
        remove_and_undo(s, &[track]);
        app.controller_mut()
            .dispatch_actions(&[V2Action::AnswerUnsaved(UnsavedChoice::Discard)]);
        assert_eq!(disconnected(&app), [(track, slot)]);
    }

    #[test]
    fn temporary_insert_lost_slot_is_not_an_active_insert_but_saving_and_leaving_warn() {
        let (_root, mut app, slot) = song(PluginFormat::Clap);
        let track = app.studio().external_plugin_slot_latencies()[&slot].0;
        remove_and_undo(app.studio_mut(), &[track]);
        assert!(!app.controller().has_temporary_inserts());
        app.take_notices();
        app.dispatch_actions(&[V2Action::Save]);
        finish_save(&mut app);
        assert!(app.notices().iter().any(|n| n.contains("失联")));
        assert!(!app.notices().iter().any(|n| n == "Saved"));
        app.dispatch_actions(&[V2Action::CloseWindow]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        assert!(!app.window_state().2);
        click(&mut app, BACK);
        assert!(app.workbench().active_dialog.is_none());
        assert_eq!(disconnected(&app), [(track, slot)]);
        app.dispatch_actions(&[V2Action::CloseWindow]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        click(&mut app, LEAVE);
        assert!(app.window_state().2);
    }
}
