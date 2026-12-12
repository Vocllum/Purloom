use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{ClipId, TrackId};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::V2Action;
use purloom_interchange::{SmfExportOptions, SmfImportOptions};

use crate::export_job::ExportRequest;
use crate::studio::{Request, Studio};

use super::actions_transport::format_key_signature_spec;
use super::{create_session_dir, V2Controller};

impl V2Controller {
    pub(super) fn apply_project_action(&mut self, action: &V2Action) {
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
                    Ok((imported, report)) => {
                        let start = self.studio.playhead_tick();
                        let applied = self.studio.import_midi_tracks(&imported, start);
                        self.record_applied_message(applied.message);
                        if let Some(summary) =
                            crate::studio::interchange::format_loss_report_notice_zh(
                                "MIDI", &report,
                            )
                        {
                            self.record_notice(summary);
                        }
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
                        if let Some(summary) =
                            crate::studio::interchange::format_loss_report_notice_zh(
                                "DAWproject",
                                &report,
                            )
                        {
                            self.record_notice(summary);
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
}
