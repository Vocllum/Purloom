use crate::lifecycle::Choice;
use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{ClipId, TrackId};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::{snapshot::UnsavedChoice, V2Action};
use purloom_interchange::{LossDomain, LossSeverity};

use crate::export_job::ExportRequest;
use crate::studio::{Request, Studio};

use super::actions_transport::format_key_signature_spec;
use super::{create_session_dir, V2Controller};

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
                self.pending_project = Some(request);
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
        let Some(request) = self.pending_project.take() else {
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
        let pending = self.pending_project.take();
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
            V2Action::Export => {
                self.apply_action(&V2Action::ExportWav { path: None });
            }
            V2Action::ExportWav { path } => {
                self.finish_active_gesture();
                let resolved = path.clone().or_else(|| self.dialogs.pick_export_wav_path());
                let Some(path) = resolved else {
                    return;
                };
                let out_path = match self.export_destination(path, &["wav"]) {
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
                let applied = self.studio.start_new_export(request);
                self.record_applied_message(applied.message);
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
                                format!("{name}{audio}，{summary}")
                            }
                            None => out_path.display().to_string(),
                        };
                        self.record_notice(format!("已导出 {format}：{detail}"));
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }

            // C. History (2 variants)
            V2Action::Undo => {
                self.finish_active_gesture();
                let applied = self.studio.undo();
                self.workbench.delete_key_removes_track = false;
                self.record_applied_message(applied.message);
            }
            V2Action::Redo => {
                self.finish_active_gesture();
                let applied = self.studio.redo();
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
