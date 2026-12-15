use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::legacy_domain::views::ControlPhase as UiControlPhase;
use purloom_audio_io::OutputFormat;
use purloom_core::{ClipId, Command as CoreCommand, NoteId, Target, TrackId};
use purloom_features::{
    ControlPhase, CrossfadeCurve, ExprLaneKind, StudioViewModel, V2Action, V2Workbench,
};
use purloom_ui_core::InputEvent;

use crate::export_job::ExportSummary;
use crate::lifecycle::{Choice, V2FileDialogs};
use crate::studio::{
    AutoRecordSession, AutoWriteMode, NoticeKind, Polled, RecoverySnapshotInfo, Services, Studio,
    StudioEvent,
};
use crate::v2_sync::{self, V2SyncState};
use crate::Applied;

use super::actions_transport::format_key_signature_spec;
use super::{ActiveGesture, PendingProject, UiLocalVmSnapshot, V2Controller, V2FrameStep};

const MIN_CHECKPOINT_INTERVAL_SECS: u32 = 15;

impl Drop for V2Controller {
    fn drop(&mut self) {
        self.plugin_scan = None;
        self.finish_active_gesture();
        if self.owned_starter_dir.is_some() && !self.studio.is_dirty() {
            let _ = self.studio.mark_recovery_clean_shutdown();
        }
        self.studio = Studio::empty(Services::headless());
        if let Some(dir) = self.owned_starter_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn project_auto_mode(studio: &Studio) -> AutoWriteMode {
    if studio.automation_write_enabled() {
        AutoWriteMode::Touch
    } else {
        AutoWriteMode::Read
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
        let auto_mode = project_auto_mode(&studio);
        let mut sync = V2SyncState::default();
        let mut vm = StudioViewModel::empty(None);
        v2_sync::sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
        let workbench = if bundled_text {
            V2Workbench::bundled_for_tests(vm)
        } else {
            V2Workbench::new(vm)
        };
        let settings_runtime = if bundled_text {
            super::actions_settings::V2SettingsRuntime::in_memory()
        } else {
            super::actions_settings::V2SettingsRuntime::default()
        };
        if owned_starter_dir.is_some() && !bundled_text {
            if let Some(root) = crate::studio::recovery::unsaved_recovery_root() {
                studio.enable_unsaved_recovery_in(root);
            }
        }
        let startup_probe = studio.is_open()
            && ((owned_starter_dir.is_none() && studio.folder().is_some())
                || (owned_starter_dir.is_some() && studio.unsaved_recovery_root().is_some()));
        let mut controller = Self {
            studio,
            workbench,
            sync,
            settings_runtime,
            plugin_scan: None,
            dialogs,
            owned_starter_dir,
            active_gesture: None,
            history_group_open: false,
            auto_record: AutoRecordSession::new(auto_mode),
            was_playing: false,
            verified_scan_generation: 0,
            browser_preview_request: None,
            last_controller_gen: Some(initial_gen),
            param_mod_overrides: BTreeMap::new(),
            custom_backdrop_source_path: None,
            minimized: false,
            maximized: false,
            should_close: false,
            minimize_requested: false,
            maximize_toggled: None,
            last_error: None,
            notices: Vec::new(),
            unsaved_choice: None,
            pending_project: None,
            offered_recovery: None,
            startup_probe,
        };
        controller.reconcile_vm_with_studio();
        if bundled_text {
            controller
                .studio
                .set_click_mix(controller.settings_runtime.profile.click_mix());
        } else {
            let rt = std::mem::replace(
                &mut controller.settings_runtime,
                super::actions_settings::V2SettingsRuntime::in_memory(),
            );
            controller.apply_settings_profile_to_runtime(&rt);
            controller.settings_runtime = rt;
        }
        controller
    }

    pub fn with_dialogs(mut self, dialogs: Box<dyn V2FileDialogs>) -> Self {
        self.dialogs = dialogs;
        self
    }

    pub fn set_unsaved_choice(&mut self, choice: Choice) {
        self.unsaved_choice = Some(choice);
    }

    pub fn set_settings_runtime(&mut self, runtime: super::actions_settings::V2SettingsRuntime) {
        self.invalidate_plugin_scan();
        self.apply_settings_profile_to_runtime(&runtime);
        self.settings_runtime = runtime;
    }

    pub fn enable_unsaved_recovery_in(&mut self, root: PathBuf) {
        self.studio.enable_unsaved_recovery_in(root);
        self.startup_probe = self.studio.is_open();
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
        if std::mem::take(&mut self.startup_probe)
            && self.settings_runtime.profile.auto_recovery_enabled
        {
            self.studio.request_recovery_probe();
        }
        let mut polled = self.studio.poll(now_s);
        let cur_gen = self.studio.generation().0;
        let same_gen = self.last_controller_gen == Some(cur_gen);
        if !same_gen || self.browser_preview_request != self.studio.preview_request() {
            self.browser_preview_request = None;
            self.workbench.clear_browser_audition();
        }
        let ui_local = same_gen.then(|| UiLocalVmSnapshot::capture(&self.workbench.vm));
        if !same_gen {
            self.last_controller_gen = Some(cur_gen);
            self.workbench.clear_project_transients();
            if self.pending_project.take().is_some() {
                self.workbench.close_dialog();
            }
            self.active_gesture = None;
            self.history_group_open = false;
            self.param_mod_overrides.clear();
            self.auto_record = AutoRecordSession::with_config(
                project_auto_mode(&self.studio),
                self.auto_record.config(),
            );
            self.was_playing = false;
        }

        self.drain_studio_events();
        let checkpoint_wake = self.run_autosave(now_s);
        self.drain_studio_events();
        polled.wake_at = match (polled.wake_at, checkpoint_wake) {
            (Some(audio), Some(checkpoint)) => Some(audio.min(checkpoint)),
            (audio, checkpoint) => audio.or(checkpoint),
        };
        self.poll_plugin_scan(now_s, &mut polled);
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

    fn run_autosave(&mut self, now_s: f64) -> Option<f64> {
        let profile = &self.settings_runtime.profile;
        if !profile.autosave_enabled
            || !profile.auto_recovery_enabled
            || (self.owned_starter_dir.is_some()
                && self.studio.recovery_folder_override().is_none())
            || self.workbench.vm.crash_recovery.open
        {
            return None;
        }
        if let Some(offered) = &self.offered_recovery {
            self.studio.resume_autosave_after_offer(offered);
        }
        let interval_s = f64::from(
            profile
                .autosave_interval_secs
                .max(MIN_CHECKPOINT_INTERVAL_SECS),
        );
        self.studio.checkpoint_if_due(now_s, interval_s);
        self.studio.checkpoint_wake_at(interval_s)
    }

    fn offer_recovery(&mut self, folder: &Path, info: &RecoverySnapshotInfo) {
        if let Some(PendingProject::Unsaved(_)) = self.pending_project.take() {
            self.studio.answer(Choice::Cancel);
        }
        self.offered_recovery = Some(info.clone());
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        let prompt = &mut self.workbench.vm.crash_recovery;
        prompt.project_title = info.project_identity.clone();
        prompt.project_path = folder.display().to_string();
        prompt.revision = info.revision;
        prompt.timestamp_label = age_label(now_ms, info.timestamp_ms);
        prompt.checkpoint_file = info.checkpoint_file.clone();
        prompt.corrupted_reason = None;
        self.workbench
            .open_crash_recovery(info.checkpoint_file.clone());
    }

    fn update_auto_record_transport(&mut self) {
        let playing_now =
            self.studio.play_requested() && self.studio.audio().is_some_and(|s| s.playing);
        let armed = self.studio.automation_write_enabled();
        let tick = self.studio.playhead_tick();
        if playing_now {
            if armed {
                if matches!(
                    self.auto_record.mode(),
                    AutoWriteMode::Off | AutoWriteMode::Read
                ) {
                    self.auto_record.set_mode(AutoWriteMode::Touch);
                    self.auto_record.start_transport(tick);
                } else if !self.was_playing {
                    self.auto_record.start_transport(tick);
                } else {
                    self.auto_record.advance_transport(tick);
                }
            }
        } else if self.was_playing {
            self.flush_auto_record_session();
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
        if vm.automation_arm
            && matches!(
                self.auto_record.mode(),
                AutoWriteMode::Off | AutoWriteMode::Read
            )
        {
            self.auto_record.set_mode(AutoWriteMode::Touch);
        } else if !vm.automation_arm
            && !matches!(
                self.auto_record.mode(),
                AutoWriteMode::Off | AutoWriteMode::Read
            )
        {
            self.auto_record.set_mode(AutoWriteMode::Read);
        }
        vm.auto_write_mode = Self::topbar_auto_mode_from(self.auto_record.mode());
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

        // Project timbre / pressure / pitch MPE envelopes into `mpe_curve` when viewing those lanes so
        // MPE curves remain faithfully reflected in the Piano Roll.
        if matches!(
            vm.expr_lane,
            ExprLaneKind::Timbre | ExprLaneKind::Pressure | ExprLaneKind::Pitch
        ) {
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
                        ExprLaneKind::Timbre if !expr.timbre_envelope.is_empty() => {
                            note_vm.mpe_curve = expr
                                .timbre_envelope
                                .iter()
                                .map(|bp| {
                                    (
                                        (bp.offset_ticks.0 as f32 / note_len).clamp(0.0, 1.0),
                                        bp.value.clamp(0.0, 1.0),
                                    )
                                })
                                .collect();
                        }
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

        let hosted_reports = self.poll_hosted_insert_slots(&self.settings_runtime);
        let insertion = super::actions_settings::InsertDestination::resolve(
            &self.studio,
            &self.settings_runtime,
            purloom_core::TrackId(self.workbench.vm.selected_track_id),
            self.scanned_insert_scope(),
        );
        self.settings_runtime.sync_plugins_and_settings(
            &mut self.workbench.vm,
            &hosted_reports,
            insertion,
            self.workbench.settings_state.open
                && self.workbench.settings_state.tab
                    == purloom_features::dialogs_settings::SettingsTab::Extensions,
        );
        self.workbench.vm.settings.dag_workers = self.studio.dag_workers();
        self.workbench.vm.settings.selected_insert = self.selected_insert_vm();
        self.sync_plugin_scan_status();
    }

    pub(super) fn compose_frame(
        &mut self,
        phys_width: u32,
        phys_height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
    ) -> purloom_features::V2FrameOutput {
        let entry = |key, mods| {
            if self.should_close || self.pending_project.is_some() {
                return None;
            }
            self.settings_runtime.entry_shortcut(key, mods)
        };
        self.workbench.frame_physical_with_shortcuts(
            phys_width,
            phys_height,
            scale,
            dt,
            events,
            Some(&entry),
        )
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
        let mut out = self.compose_frame(phys_w, phys_h, scale, dt, events);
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
            if matches!(
                self.pending_project,
                Some(PendingProject::TemporaryInserts { .. })
            ) {
                if idx == 0 && self.workbench.temporary_insert_prompt_visible() {
                    if let V2Action::AnswerUnsaved(choice) = actions[idx] {
                        self.answer_temporary_inserts(choice);
                    }
                }
                break;
            }
            if self.pending_project.is_some()
                && !(matches!(actions[idx], V2Action::AnswerUnsaved(_))
                    || (matches!(actions[idx], V2Action::SaveAs { .. })
                        && self.needs_project_destination()))
            {
                idx += 1;
                continue;
            }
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
                StudioEvent::Opened { folder } => {
                    self.offered_recovery = None;
                    // Open can finish on a later poll. Keep the demo alive until the new
                    // song actually loads, then allow its own recovery journal to run.
                    if self.studio.folder() == Some(folder.as_path())
                        && self
                            .owned_starter_dir
                            .as_ref()
                            .is_some_and(|root| !folder.starts_with(root))
                    {
                        self.replace_owned_dir(None);
                    }
                    self.studio.start_waveforms();
                }
                StudioEvent::Saved => {
                    if !self.studio.project().saved_inserts().is_empty() {
                        self.record_notice("工程已保存。只包含已收录的插件状态，新改动请重新收录；重开需手动连接。");
                    } else if self.first_disconnected_insert().is_some() {
                        self.record_notice("工程已保存，不含外部插件及失联记录。请重新插入。");
                    } else if self.has_temporary_inserts() {
                        self.record_notice(
                            "工程已保存，未保存外部插件。请并轨到新音轨或导出音频。",
                        );
                    } else {
                        self.record_notice("Saved");
                    }
                }
                StudioEvent::ImportFinished { added, skipped } => {
                    self.record_notice(format!("Imported {added} file(s), skipped {skipped}"));
                }
                StudioEvent::ExportFinished(summary) => {
                    self.record_notice(export_finished_text(&summary));
                }
                StudioEvent::ExportFailed(lines) => {
                    self.record_error(lines.join("; "));
                }
                StudioEvent::ExportCancelled => {
                    self.record_notice("Export cancelled");
                }
                StudioEvent::RecordingFinished {
                    result: Err(crate::studio::RecordingError::Cancelled),
                    ..
                } => {
                    self.record_notice("已取消录音。");
                }
                StudioEvent::RecordingFinished {
                    result: Err(err), ..
                } => {
                    self.record_error(format!("Recording error: {err}"));
                }
                StudioEvent::RecordingFinished {
                    result: Ok(clip), ..
                } if !clip.salvaged_on_fault => {
                    self.record_notice("Recording saved");
                }
                StudioEvent::RecoveryOffered { folder, info } => {
                    if self.settings_runtime.profile.auto_recovery_enabled {
                        self.offer_recovery(&folder, &info);
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn record_error(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        self.last_error = Some(s.clone());
        self.notices.push(s.clone());
        self.workbench.show_notice(s, true);
    }

    pub(super) fn record_notice(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        self.notices.push(s.clone());
        self.workbench.show_notice(s, false);
    }

    pub(super) fn record_applied_message(&mut self, msg: Option<String>) {
        if let Some(m) = msg {
            self.last_error = Some(m.clone());
            self.notices.push(m.clone());
            self.workbench.show_notice(m, true);
        }
    }

    pub(super) fn release_automation_control(&mut self) {
        let target = match self.active_gesture.as_ref() {
            Some(ActiveGesture::EqBand { targets, .. }) => {
                if targets
                    .iter()
                    .any(|addr| self.auto_record.is_touched(&Target::Param(addr.clone())))
                {
                    self.workbench.release_automation_drag();
                    self.end_eq_band(false);
                }
                return;
            }
            Some(ActiveGesture::TrackGain(id)) => Target::Gain(TrackId(*id)),
            Some(ActiveGesture::TrackPan(id)) => Target::Pan(TrackId(*id)),
            Some(ActiveGesture::DeviceParam { device, key }) => Target::Param(purloom_core::Addr {
                device: *device,
                key: key.clone(),
            }),
            _ => return,
        };
        if !self.auto_record.is_touched(&target) {
            return;
        }
        self.workbench.release_automation_drag();
        self.active_gesture = None;
        let released = if self.auto_record.mode() == AutoWriteMode::Touch {
            if !self.studio.editor().busy() {
                return;
            }
            self.studio
                .perform(crate::AppAction::Escape, super::default_view_ctx())
        } else {
            self.studio.finish_held_control()
        };
        self.record_applied_message(released.message);
    }

    fn end_eq_band(&mut self, cancel: bool) -> bool {
        let Some(ActiveGesture::EqBand { targets, .. }) = self.active_gesture.take() else {
            return false;
        };
        self.history_group_open = false;
        let touch = self.auto_record.mode() == AutoWriteMode::Touch
            && targets
                .iter()
                .any(|addr| self.auto_record.is_touched(&Target::Param(addr.clone())));
        if cancel || touch {
            let reverted = self.studio.cancel_parameter_group(&targets);
            self.record_applied_message(reverted.message);
        } else if let Err(error) = self.studio.end_edit_group() {
            self.record_error(error);
        }
        self.auto_record.finish_group_targets(cancel);
        if !touch && !cancel {
            let tick = self.studio.playhead_tick();
            for addr in targets {
                let target = Target::Param(addr);
                if self.auto_record.is_touched(&target) {
                    self.auto_record.end_touch(&mut self.studio, &target, tick);
                }
            }
        }
        touch && !cancel
    }

    pub(super) fn finish_active_gesture(&mut self) {
        if matches!(self.active_gesture, Some(ActiveGesture::EqBand { .. })) {
            if self.end_eq_band(false) {
                self.flush_auto_record_session();
            }
            return;
        }
        self.active_gesture = None;
        let _ = self.studio.finish_held_control();
        if self.history_group_open {
            self.history_group_open = false;
            let _ = self.studio.end_edit_group();
        }
    }

    pub(super) fn cancel_active_gesture(&mut self) {
        if matches!(self.active_gesture, Some(ActiveGesture::EqBand { .. })) {
            self.end_eq_band(true);
            return;
        }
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

    pub(super) fn run_grouped_gesture(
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
            ControlPhase::Cancel => {
                if self.active_gesture.as_ref() == Some(&tag) && self.history_group_open {
                    let applied = run(&mut self.studio);
                    self.record_applied_message(applied.message);
                    self.cancel_active_gesture();
                } else {
                    self.cancel_active_gesture();
                    let applied = run(&mut self.studio);
                    self.record_applied_message(applied.message);
                }
            }
        }
    }

    pub(super) fn commit_grouped_gesture(
        &mut self,
        tag: ActiveGesture,
        phase: ControlPhase,
        command: CoreCommand,
    ) {
        self.run_grouped_gesture(tag, phase, |studio| studio.commit(command));
    }

    fn recording_mode(&self) -> Option<AutoWriteMode> {
        if !self.studio.play_requested() {
            return None;
        }
        match self.auto_record.mode() {
            AutoWriteMode::Off | AutoWriteMode::Read => self
                .studio
                .automation_write_enabled()
                .then_some(AutoWriteMode::Touch),
            mode => Some(mode),
        }
    }

    pub(super) fn feed_auto_record_target(
        &mut self,
        target: Target,
        value: f32,
        phase: ControlPhase,
    ) {
        let Some(mode) = self.recording_mode() else {
            return;
        };
        let tick = self.studio.playhead_tick();
        if self.auto_record.mode() != mode {
            self.auto_record.set_mode(mode);
            self.auto_record.start_transport(tick);
        }
        if matches!(self.active_gesture, Some(ActiveGesture::EqBand { .. })) {
            self.auto_record.begin_group_target(&target);
        }
        self.record_automation_gesture(target, tick, value, phase);
    }

    pub(super) fn replace_owned_dir(&mut self, next: Option<PathBuf>) {
        if let Some(old) = self.owned_starter_dir.take() {
            if next.as_ref() != Some(&old) {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        self.owned_starter_dir = next;
    }

    pub(super) fn map_editor_control_phase(
        &mut self,
        tag: ActiveGesture,
        phase: ControlPhase,
    ) -> Option<UiControlPhase> {
        let editor_phase = match phase {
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
            ControlPhase::Cancel => {
                if self.active_gesture.as_ref() == Some(&tag) {
                    self.active_gesture = None;
                } else {
                    self.cancel_active_gesture();
                }
                UiControlPhase::Cancel
            }
        };
        // In Touch the editor is only a live preview. Roll it back before the take captures its return value.
        if self.recording_mode() == Some(AutoWriteMode::Touch) {
            match editor_phase {
                UiControlPhase::End => return Some(UiControlPhase::Cancel),
                UiControlPhase::Instant => return None,
                _ => {}
            }
        }
        Some(editor_phase)
    }

    pub(super) fn unique_peek_id(&self, base: u64, offset: u64) -> u64 {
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

    pub(super) fn apply_action(&mut self, action: &V2Action) {
        if matches!(
            action,
            V2Action::CloseWindow
                | V2Action::NewProject { .. }
                | V2Action::OpenProject { .. }
                | V2Action::ImportDawproject { .. }
                | V2Action::RecoverLastSession
        ) && (self.has_temporary_inserts() || self.first_disconnected_insert().is_some())
        {
            if !self.prepare_recording_for_project_io() {
                return;
            }
            self.finish_active_gesture();
            self.ask_about_insert(super::InsertDecision::Leave(Box::new(action.clone())));
            return;
        }
        if matches!(action, V2Action::DeleteSelectedTrack) {
            if let Some((track, slot)) = self.insert_on_deletion_target() {
                self.finish_active_gesture();
                self.ask_about_insert(super::InsertDecision::DeleteTrack { track, slot });
                return;
            }
        }
        if matches!(action, V2Action::Undo | V2Action::Redo) {
            if let Some(reason) = self.studio.recording_history_blocked() {
                self.record_notice(reason);
                return;
            }
            self.finish_active_gesture();
            let redo = matches!(action, V2Action::Redo);
            let losses = self.studio.history_insert_losses(redo);
            if !losses.is_empty() {
                self.ask_about_insert(super::InsertDecision::History {
                    redo,
                    revision: self.studio.revision(),
                    losses,
                });
                return;
            }
        }
        self.apply_confirmed_action(action)
    }

    pub(super) fn apply_confirmed_action(&mut self, action: &V2Action) {
        if let V2Action::SelectClip(id) | V2Action::SelectClipForCommand(id) = action {
            if self.workbench.arranger_range.is_some()
                && (matches!(action, V2Action::SelectClip(_))
                    || !self.workbench.vm.effective_selected_clip_ids().contains(id))
                && self.workbench.vm.clips.iter().any(|clip| clip.id == *id)
            {
                self.workbench.arranger_range = None;
            }
        }
        if matches!(
            action,
            V2Action::SplitSelectedClip
                | V2Action::DuplicateSelectedClip
                | V2Action::ConsolidateSelectedClips
                | V2Action::QuantizeSelection
                | V2Action::BounceSelectionOrTrack
                | V2Action::DeleteSelectedClip
        ) {
            if let Some(ids) = self.workbench.arranger_range_clip_ids() {
                let Some(&first) = ids.first() else {
                    self.record_notice("所选区间没有片段");
                    return;
                };
                self.studio
                    .select_v2_clips(&ids.iter().copied().map(ClipId).collect::<Vec<_>>());
                self.workbench.vm.selected_clip_id = first;
                self.workbench.vm.selected_clip_ids = ids;
                use crate::editor::RangeEdit;
                let edit = match action {
                    V2Action::SplitSelectedClip => Some(RangeEdit::Split),
                    V2Action::DeleteSelectedClip => Some(RangeEdit::Delete),
                    V2Action::DuplicateSelectedClip => Some(RangeEdit::Duplicate),
                    _ => None,
                };
                if let (Some(edit), Some((track, lo, hi))) = (edit, self.selected_span()) {
                    self.finish_active_gesture();
                    let applied = self.studio.edit_range(track, lo, hi, edit);
                    if applied.changed {
                        self.workbench.arranger_range = None;
                        self.workbench.delete_key_removes_track = false;
                        self.sync_clip_selection();
                    }
                    self.record_applied_message(applied.message);
                    return;
                }
            }
        }
        match action {
            // A. Project Lifecycle & Interchange (11 variants), C. History (2), H. Assistant (1)
            V2Action::NewProject { .. }
            | V2Action::AnswerUnsaved(_)
            | V2Action::OpenProject { .. }
            | V2Action::Save
            | V2Action::SaveAs { .. }
            | V2Action::ImportAudio { .. }
            | V2Action::ImportMidi { .. }
            | V2Action::ImportDawproject { .. }
            | V2Action::Export
            | V2Action::ExportWav { .. }
            | V2Action::ExportWavAtRate { .. }
            | V2Action::ExportMidi { .. }
            | V2Action::ExportDawproject { .. }
            | V2Action::Undo
            | V2Action::Redo
            | V2Action::RunAssistantPrompt(_) => self.apply_project_action(action),

            // B. Transport & Global Timing, Launcher, View & Theme
            V2Action::TogglePlay
            | V2Action::Stop
            | V2Action::ToggleRecord
            | V2Action::ToggleLoop
            | V2Action::ToggleMetronome
            | V2Action::ToggleAutomationArm
            | V2Action::SetPlayheadTick(_)
            | V2Action::SetBpm { .. }
            | V2Action::SetGroovePct { .. }
            | V2Action::SetTimeSignature { .. }
            | V2Action::SetKeySignature(_)
            | V2Action::SetSnapDivision(_)
            | V2Action::SetGridDivision(_)
            | V2Action::SetTheme(_)
            | V2Action::SetViewMode(_)
            | V2Action::LaunchLauncherSlot { .. }
            | V2Action::StopLauncherTrack(_)
            | V2Action::LaunchLauncherScene(_)
            | V2Action::StopAllLauncherClips
            | V2Action::ReturnTrackToArranger(_)
            | V2Action::ReturnAllToArranger
            | V2Action::CopyClipToLauncher { .. }
            | V2Action::CopyLauncherSlotToArranger { .. }
            | V2Action::ClearLauncherSlot { .. }
            | V2Action::SetLaunchQuantize(_)
            | V2Action::SetSlotFollowAction { .. }
            | V2Action::SetMetronomeEnabled(_)
            | V2Action::TriggerCountInRecord { .. }
            | V2Action::CaptureMidi
            | V2Action::LoopSelectedRange { .. } => self.apply_transport_action(action),

            // E. Clips, Arranger Ops & Comping, F. Piano Roll Notes & Expression,
            // D. Track Automation, A7/A8/A9 extensions
            V2Action::SetClipSelection(ids) => {
                self.finish_active_gesture();
                self.studio
                    .select_v2_clips(&ids.iter().copied().map(ClipId).collect::<Vec<_>>());
            }
            V2Action::SelectClip(_)
            | V2Action::SelectClipForCommand(_)
            | V2Action::MoveClip { .. }
            | V2Action::CreateClip { .. }
            | V2Action::SetClipColor { .. }
            | V2Action::SetClipProperties { .. }
            | V2Action::SplitSelectedClip
            | V2Action::SplitSelectedAt(_)
            | V2Action::DuplicateSelectedClip
            | V2Action::ConsolidateSelectedClips
            | V2Action::QuantizeSelection
            | V2Action::BounceSelectionOrTrack
            | V2Action::BounceWholeTrack(_)
            | V2Action::DeleteSelectedClip
            | V2Action::DropClips { .. }
            | V2Action::OpenClipInDock(_)
            | V2Action::OpenClipPeek(_)
            | V2Action::FlattenComp
            | V2Action::BounceCompNewClip
            | V2Action::SwipeCompRange { .. }
            | V2Action::AuditionTakeLane { .. }
            | V2Action::SetCompSettings { .. }
            | V2Action::SetCompClipFades { .. }
            | V2Action::AddNote { .. }
            | V2Action::EditNote { .. }
            | V2Action::RemoveNote { .. }
            | V2Action::SetNoteVelocity { .. }
            | V2Action::SetNoteExpression { .. }
            | V2Action::SetPianoRollAutoPoint { .. }
            | V2Action::QuantizeNotes { .. }
            | V2Action::ToggleScaleLock(_)
            | V2Action::ToggleTrackAutomation(_)
            | V2Action::SelectTrackAutomationTarget { .. }
            | V2Action::SetTrackAutoPoint { .. }
            | V2Action::CycleAutoWriteMode
            | V2Action::SetAutoWriteMode(_)
            | V2Action::ToggleFreezeSelectedTrack
            | V2Action::BounceTrackInPlace { .. }
            | V2Action::ApplyGroove(_)
            | V2Action::DetectClipChords(_)
            | V2Action::SetClipWarpMode { .. }
            | V2Action::SetClipWarpRatio { .. }
            | V2Action::UpsertWarpMarker { .. }
            | V2Action::RemoveWarpMarker { .. }
            | V2Action::ReverseAudioClip(_)
            | V2Action::NormalizeAudioClip { .. }
            | V2Action::TransposeSelectedNotes { .. }
            | V2Action::LegatoNotes { .. }
            | V2Action::HumanizeNotes { .. }
            | V2Action::ScaleNoteTiming { .. } => self.apply_clip_action(action),

            // D. Tracks, Routing & Mixer, G. Devices, Modulators & Sidechain, H. Browser & Audition
            V2Action::AddTrack { .. }
            | V2Action::DeleteSelectedTrack
            | V2Action::SelectTrack(_)
            | V2Action::RenameTrack { .. }
            | V2Action::ToggleTrackMute(_)
            | V2Action::ToggleTrackSolo(_)
            | V2Action::ToggleTrackArm(_)
            | V2Action::SetTrackGainDb { .. }
            | V2Action::SetTrackPan { .. }
            | V2Action::SetSendGainDb { .. }
            | V2Action::AddSend { .. }
            | V2Action::SetTrackInput { .. }
            | V2Action::SetTrackOutput { .. }
            | V2Action::SetTrackColor { .. }
            | V2Action::ToggleGroupFold(_)
            | V2Action::ClearTrackClip(_)
            | V2Action::ClearMasterClip
            | V2Action::ToggleTrackDeviceBypass { .. }
            | V2Action::AddDevice { .. }
            | V2Action::InsertDeviceAt { .. }
            | V2Action::SelectDevice(_)
            | V2Action::ToggleDeviceBypass(_)
            | V2Action::OpenDevicePeek(_)
            | V2Action::BeginEqBandDrag(_)
            | V2Action::EndEqBandDrag { .. }
            | V2Action::SetDeviceParam { .. }
            | V2Action::SetDeviceParamModRange { .. }
            | V2Action::LoadDevicePreset { .. }
            | V2Action::SetBrowserQuery(_)
            | V2Action::SetBrowserCategory(_)
            | V2Action::TriggerBrowserItem(_)
            | V2Action::InsertBrowserItemAt { .. }
            | V2Action::AssignModulator { .. }
            | V2Action::RemoveModulatorSlot { .. }
            | V2Action::ClearModulatorRoute { .. }
            | V2Action::SetModulatorDepth { .. }
            | V2Action::SetSidechainSource { .. }
            | V2Action::InsertClapPlugin { .. }
            | V2Action::StartBrowserAudition(_)
            | V2Action::StopBrowserAudition
            | V2Action::ToggleDeviceGraphView(_)
            | V2Action::SetDeviceGraphView(_)
            | V2Action::ConnectGraphPorts { .. }
            | V2Action::DisconnectGraphPorts { .. }
            | V2Action::AddGraphNode { .. }
            | V2Action::RemoveGraphNode { .. }
            | V2Action::MoveGraphNode { .. }
            | V2Action::AppendContainerSerialStage { .. }
            | V2Action::AppendLayerEffect { .. }
            | V2Action::AddContainerVoice { .. }
            | V2Action::AddContainerParallelLayer { .. }
            | V2Action::ToggleContainerCellBypass { .. }
            | V2Action::RemoveContainerCell { .. }
            | V2Action::WrapDeviceInContainer { .. } => self.apply_device_action(action),

            // I. Audio Settings, Window Controls, Preferences, Recovery & CLAP UX
            V2Action::SetAudioSampleRate(_)
            | V2Action::SetAudioBufferSize(_)
            | V2Action::MinimizeWindow
            | V2Action::MaximizeWindow
            | V2Action::CloseWindow
            | V2Action::OpenSettings(_)
            | V2Action::ToggleAutosave(_)
            | V2Action::CycleAutosaveInterval
            | V2Action::ToggleAutoRecovery(_)
            | V2Action::ToggleWelcomeOnStartup(_)
            | V2Action::ToggleDefaultClipFades(_)
            | V2Action::CycleAudioDriver
            | V2Action::CycleOutputDevice
            | V2Action::AdjustMetronomeVolumeDb(_)
            | V2Action::ToggleMetronomeMute
            | V2Action::CycleMetronomeRouting
            | V2Action::CycleCountInBars
            | V2Action::CycleDagWorkers
            | V2Action::CycleAmbientMode
            | V2Action::ToggleReducedMotion
            | V2Action::ToggleReduceTransparency
            | V2Action::RebindShortcut { .. }
            | V2Action::ResetShortcut(_)
            | V2Action::ResetAllShortcuts
            | V2Action::AddPluginSearchPath
            | V2Action::RemovePluginSearchPath { .. }
            | V2Action::ToggleDefaultClapPaths
            | V2Action::RemoveClapSearchPath(_)
            | V2Action::ReleaseInsertConflict { .. }
            | V2Action::InsertScannedPlugin(_)
            | V2Action::SnapshotExternalInsert { .. }
            | V2Action::RestoreSavedInsert { .. }
            | V2Action::ForgetSavedInsert { .. }
            | V2Action::RescanClapPlugins
            | V2Action::ReloadClapWorker(_)
            | V2Action::UnquarantineClapPlugin(_)
            | V2Action::BypassClapSlot(_)
            | V2Action::RecoverLastSession
            | V2Action::DiscardRecovery
            | V2Action::ApplyCuratedTheme(_)
            | V2Action::SetControlCraft(_)
            | V2Action::SetBackdropPreset(_)
            | V2Action::SetCustomBackdropImage { .. }
            | V2Action::ImportCustomTheme { .. }
            | V2Action::CreateThemeFromCurrent
            | V2Action::SaveInspectorLayout
            | V2Action::TogglePinnedAction(_) => self.apply_settings_action(action),
        }
    }
}

fn age_label(now_ms: u64, then_ms: u64) -> String {
    let secs = now_ms.saturating_sub(then_ms) / 1000;
    match secs {
        0..=59 => "刚刚".to_owned(),
        60..=3_599 => format!("{} 分钟前", secs / 60),
        3_600..=86_399 => format!("{} 小时前", secs / 3_600),
        _ => format!("{} 天前", secs / 86_400),
    }
}

fn export_finished_text(summary: &ExportSummary) -> String {
    let name = summary.path.file_name().map_or_else(
        || summary.path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let peak = summary.peak_db().map_or_else(
        || "峰值 —".to_owned(),
        |db| format!("峰值 {} dBFS", signed_db(db)),
    );
    let over = match (summary.clipped, summary.format) {
        (0, _) => String::new(),
        (count, OutputFormat::Float32) => format!(" · {count} 个样本超出满刻度（原样保留）"),
        (count, OutputFormat::Pcm16 | OutputFormat::Pcm24) => format!(" · {count} 个样本被削平"),
    };
    format!("已导出 · {peak}{over} · {name}")
}

fn signed_db(db: f64) -> String {
    let rounded = (db * 10.0).round() / 10.0;
    if rounded > 0.0 {
        format!("+{rounded:.1}")
    } else if rounded == 0.0 {
        "0.0".to_owned()
    } else {
        format!("{rounded:.1}")
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use purloom_audio_io::OutputFormat;
    use purloom_core::{Addr, DeviceId, ParamKey};
    use purloom_features::{ControlPhase, V2Action};
    use purloom_ui_core::{type_scale, TextEngine};

    use super::{age_label, export_finished_text};
    use crate::export_job::ExportSummary;
    use crate::studio::Services;
    use crate::v2_app::{ActiveGesture, V2HeadlessApp};

    const TOAST_TEXT_WIDTH: f32 = 392.0;

    fn finished(format: OutputFormat, peak: f32, clipped: u64) -> ExportSummary {
        ExportSummary {
            path: PathBuf::from("/music/mix.wav"),
            rate: 48_000,
            format,
            frames: 96_000,
            seconds: 2.0,
            peak,
            clipped,
            sanitized: 0,
            notes: Vec::new(),
            audible_errors: 0,
        }
    }

    #[test]
    fn the_export_notice_names_the_peak_and_the_file() {
        assert_eq!(
            export_finished_text(&finished(OutputFormat::Pcm24, 0.5, 0)),
            "已导出 · 峰值 -6.0 dBFS · mix.wav"
        );
    }

    #[test]
    fn a_float_file_keeps_its_samples_over_full_scale_and_the_notice_says_so() {
        assert_eq!(
            export_finished_text(&finished(OutputFormat::Float32, 2.0, 12)),
            "已导出 · 峰值 +6.0 dBFS · 12 个样本超出满刻度（原样保留） · mix.wav"
        );
    }

    #[test]
    fn an_integer_file_flattens_its_samples_over_full_scale_and_the_notice_says_so() {
        for format in [OutputFormat::Pcm16, OutputFormat::Pcm24] {
            assert_eq!(
                export_finished_text(&finished(format, 2.0, 1)),
                "已导出 · 峰值 +6.0 dBFS · 1 个样本被削平 · mix.wav"
            );
        }
    }

    #[test]
    fn nothing_about_overload_is_written_when_no_sample_was_counted() {
        for format in [
            OutputFormat::Pcm16,
            OutputFormat::Pcm24,
            OutputFormat::Float32,
        ] {
            assert_eq!(
                export_finished_text(&finished(format, 0.9, 0)),
                "已导出 · 峰值 -0.9 dBFS · mix.wav"
            );
        }
    }

    #[test]
    fn a_file_without_a_peak_writes_a_dash() {
        for peak in [0.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                export_finished_text(&finished(OutputFormat::Float32, peak, 0)),
                "已导出 · 峰值 — · mix.wav"
            );
        }
    }

    #[test]
    fn the_peak_is_rounded_to_a_tenth_and_zero_has_no_sign() {
        let notice = |linear: f32| export_finished_text(&finished(OutputFormat::Pcm24, linear, 0));
        assert_eq!(notice(1.0), "已导出 · 峰值 0.0 dBFS · mix.wav");
        assert_eq!(notice(0.9999), "已导出 · 峰值 0.0 dBFS · mix.wav");
        assert_eq!(notice(1.0116), "已导出 · 峰值 +0.1 dBFS · mix.wav");
        assert_eq!(notice(0.5), "已导出 · 峰值 -6.0 dBFS · mix.wav");
    }

    #[test]
    fn a_path_without_a_file_name_is_shown_whole() {
        let mut summary = finished(OutputFormat::Pcm24, 0.5, 0);
        summary.path = PathBuf::from("/");
        assert_eq!(
            export_finished_text(&summary),
            "已导出 · 峰值 -6.0 dBFS · /"
        );
    }

    #[test]
    fn the_numbers_of_the_export_notice_fit_the_toast_before_the_file_name() {
        let mut engine = TextEngine::new();
        for (format, clipped) in [
            (OutputFormat::Float32, 1_234_567),
            (OutputFormat::Pcm24, 1_234_567),
            (OutputFormat::Pcm16, 0),
        ] {
            let notice = export_finished_text(&finished(format, 2.0, clipped));
            let before_the_name = notice
                .strip_suffix(" mix.wav")
                .expect("the file name closes the notice");
            let shaped = engine.shape_line(before_the_name, &type_scale::BODY_12, None);
            if shaped.missing_glyphs > 0 {
                eprintln!("SKIPPED: this machine has no font for the Chinese words of the notice");
                return;
            }
            assert!(
                shaped.width <= TOAST_TEXT_WIDTH,
                "{before_the_name:?} is {} px wide",
                shaped.width
            );
        }
    }

    #[test]
    fn a_checkpoint_age_reads_in_the_largest_whole_unit() {
        let at = |secs: u64| age_label(secs * 1000 + 5, 5);
        assert_eq!(at(0), "刚刚");
        assert_eq!(at(59), "刚刚");
        assert_eq!(at(60), "1 分钟前");
        assert_eq!(at(3_599), "59 分钟前");
        assert_eq!(at(3_600), "1 小时前");
        assert_eq!(at(86_399), "23 小时前");
        assert_eq!(at(86_400), "1 天前");
        assert_eq!(at(172_800), "2 天前");
        assert_eq!(age_label(1_000, 9_000), "刚刚");
    }

    fn app_with_lagging_playback() -> (
        V2HeadlessApp,
        std::rc::Rc<std::cell::RefCell<crate::playback::PlaybackStatus>>,
    ) {
        use crate::playback::{PlaybackPort, PlaybackStatus};
        use purloom_core::{ChangeSet, LoopRange, Project, Tick};
        use std::{cell::RefCell, rc::Rc};

        struct LaggingPort(Rc<RefCell<PlaybackStatus>>);
        impl PlaybackPort for LaggingPort {
            fn play_from(&mut self, tick: Tick) {
                let mut status = self.0.borrow_mut();
                status.position = tick;
                status.playing = true;
            }
            fn stop(&mut self) -> Tick {
                self.0.borrow().position
            }
            fn seek(&mut self, _: Tick) {}
            fn set_loop(&mut self, _: Option<LoopRange>) {}
            fn project_changed(&mut self, _: &Project, _: &ChangeSet) {}
            fn poll(&mut self) {}
            fn status(&mut self) -> PlaybackStatus {
                self.0.borrow().clone()
            }
            fn take_peaks(&mut self) -> [f32; 2] {
                [0.; 2]
            }
        }
        let mut app =
            V2HeadlessApp::new_starter(Services::null(std::sync::Arc::new(|| {}))).unwrap();
        app.poll_and_sync(0.);
        let reported = Rc::new(RefCell::new(app.studio().audio().unwrap().clone()));
        app.studio_mut()
            .attach_playback(Box::new(LaggingPort(reported.clone())));
        app.poll_and_sync(0.1);
        (app, reported)
    }

    #[test]
    fn n3y_output_preferences_never_mask_measured_rate_buffer_or_latency() {
        use crate::playback::PlaybackState;
        let (mut app, reported) = app_with_lagging_playback();
        {
            let mut output = reported.borrow_mut();
            output.rate = Some(44_100);
            output.buffer_frames = Some(128);
            output.latency_ms = 11.25;
            output.muted = true;
            output.state = PlaybackState::Running;
        }
        app.poll_and_sync(0.2);
        app.dispatch_actions(&[
            V2Action::SetAudioSampleRate(96_000),
            V2Action::SetAudioBufferSize(512),
        ]);
        app.poll_and_sync(0.3);
        let vm = app.vm();
        assert_eq!(vm.audio_summary.sample_rate, 44_100);
        assert_eq!(vm.audio_summary.buffer_size, 128);
        assert_eq!(vm.buffer_frames, Some(128));
        assert_eq!(vm.audio_summary.latency_ms, 11.25);
        assert_eq!(vm.latency_ms, 11.25);
        assert_eq!(vm.settings.sample_rate, 96_000);
        assert_eq!(vm.settings.buffer_size, 512);
        use purloom_features::dialogs_settings::OutputStateVm;
        assert_eq!(vm.settings.output.state, OutputStateVm::Muted);
        assert_eq!(vm.settings.output.sample_rate, Some(44_100));
        assert_eq!(vm.settings.output.buffer_frames, Some(128));
        reported.borrow_mut().muted = false;
        app.poll_and_sync(0.4);
        assert_eq!(app.vm().settings.output.state, OutputStateVm::Running);
        reported.borrow_mut().state = PlaybackState::Rebuilding;
        app.poll_and_sync(0.5);
        assert_eq!(app.vm().settings.output.state, OutputStateVm::Rebuilding);
    }

    #[test]
    fn a_stopped_playhead_obeys_the_new_marker_before_the_next_audio_callback() {
        use purloom_core::Tick;
        let (mut app, reported) = app_with_lagging_playback();
        app.dispatch_actions(&[V2Action::TogglePlay]);
        reported.borrow_mut().position = Tick(960);
        app.poll_and_sync(0.2);
        assert!(app.vm().playing);
        assert_eq!(app.vm().playhead_tick, 960.);
        app.dispatch_actions(&[V2Action::Stop, V2Action::SetPlayheadTick(1920.)]);
        app.poll_and_sync(0.3);
        assert!(app.studio().audio().unwrap().playing);
        assert!(!app.vm().playing);
        assert_eq!(app.studio().editor().play_start(), Tick(1920));
        assert_eq!(app.studio().playhead_tick(), Tick(1920));
        assert_eq!(app.vm().playhead_tick, 1920.);
        app.dispatch_actions(&[V2Action::Stop]);
        assert_eq!(app.vm().playhead_tick, 0.);
        app.dispatch_actions(&[V2Action::TogglePlay]);
        assert_eq!(reported.borrow().position, Tick::ZERO);
    }

    #[test]
    fn split_during_playback_uses_the_visible_playhead_and_respects_an_explicit_cut() {
        use purloom_core::Tick;
        let (mut app, reported) = app_with_lagging_playback();
        let before = app.studio().project().note_clips().clone();
        let clip = before.values().next().unwrap();
        let anchor = clip.start.0 + clip.length.0 / 4;
        let live = clip.start.0 + clip.length.0 / 2;
        let cut = clip.start.0 + clip.length.0 * 3 / 4;
        app.dispatch_actions(&[
            V2Action::SelectClip(clip.id.0),
            V2Action::SetPlayheadTick(anchor as f64),
            V2Action::TogglePlay,
        ]);
        reported.borrow_mut().position = Tick(live);
        app.poll_and_sync(0.2);
        assert!(app.vm().playing);
        assert_eq!(app.vm().playhead_tick, live as f64);
        assert_eq!(app.studio().editor().play_start(), Tick(anchor));

        for (action, expected) in [
            (vec![V2Action::SplitSelectedClip], live),
            (vec![V2Action::SplitSelectedAt(cut)], cut),
            (
                vec![
                    V2Action::SetPlayheadTick(cut as f64),
                    V2Action::SplitSelectedClip,
                ],
                cut,
            ),
        ] {
            app.dispatch_actions(&[V2Action::SelectClip(clip.id.0)]);
            app.dispatch_actions(&action);
            let clips = app.studio().project().note_clips();
            assert_eq!(clips.len(), before.len() + 1);
            let right = clips
                .values()
                .find(|c| !before.contains_key(&c.id))
                .unwrap();
            assert_eq!(right.start, Tick(expected));
            assert!(app.vm().playing);
            app.dispatch_actions(&[V2Action::Undo]);
            assert_eq!(app.studio().project().note_clips(), &before);
        }
    }

    #[test]
    fn a_late_playing_status_after_stop_cannot_restart_automation() {
        use crate::studio::AutoWriteMode;
        let (mut app, reported) = app_with_lagging_playback();
        app.controller_mut()
            .set_auto_write_mode(AutoWriteMode::Write);
        let before = app.studio().project().lanes().clone();
        app.dispatch_actions(&[V2Action::TogglePlay, V2Action::Stop]);
        app.poll_and_sync(0.2);
        assert!(app.studio().audio().unwrap().playing);
        assert!(!app.vm().playing);
        assert_ne!(app.studio().project().lanes(), &before);
        reported.borrow_mut().playing = false;
        app.dispatch_actions(&[V2Action::Undo]);
        app.poll_and_sync(0.3);
        assert!(!app.studio().audio().unwrap().playing);
        assert_eq!(app.studio().project().lanes(), &before);
    }

    #[test]
    fn control_phase_cancel_closes_grouped_gesture_and_reverts_bpm() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let orig_bpm = app.vm().bpm;

        app.dispatch_actions(&[
            V2Action::SetBpm {
                bpm: 135.0,
                phase: ControlPhase::Begin,
            },
            V2Action::SetBpm {
                bpm: 142.0,
                phase: ControlPhase::Update,
            },
        ]);
        assert!(app.controller().history_group_open);
        assert_eq!(app.controller().active_gesture, Some(ActiveGesture::Bpm));

        app.dispatch_actions(&[V2Action::SetBpm {
            bpm: orig_bpm,
            phase: ControlPhase::Cancel,
        }]);
        assert!(!app.controller().history_group_open);
        assert_eq!(app.controller().active_gesture, None);
        assert!((app.vm().bpm - orig_bpm).abs() < 0.05);

        app.dispatch_actions(&[V2Action::SetBpm {
            bpm: 150.0,
            phase: ControlPhase::End,
        }]);
        assert!(!app.controller().history_group_open);
        assert!((app.vm().bpm - 150.0).abs() < 0.05);
    }

    #[test]
    fn control_phase_cancel_reverts_editor_mapped_device_param() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let keys_id = app
            .vm()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .expect("Keys track")
            .id;
        app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);

        let dev_id = app.vm().devices[0].id;
        let param = app.vm().devices[0].params[0].clone();
        let addr = Addr {
            device: DeviceId(dev_id),
            key: ParamKey::new(&param.key).expect("param key"),
        };
        let orig_val = app.studio().device_param_value(&addr).expect("param value");

        app.dispatch_actions(&[
            V2Action::SetDeviceParam {
                device_id: dev_id,
                param_id: param.id,
                param_key: param.key.clone(),
                value: 0.2,
                phase: ControlPhase::Begin,
            },
            V2Action::SetDeviceParam {
                device_id: dev_id,
                param_id: param.id,
                param_key: param.key.clone(),
                value: 0.75,
                phase: ControlPhase::Update,
            },
        ]);
        assert!(app.controller().active_gesture.is_some());

        app.dispatch_actions(&[V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key,
            value: orig_val as f32,
            phase: ControlPhase::Cancel,
        }]);
        assert!(!app.controller().history_group_open);
        assert_eq!(app.controller().active_gesture, None);
        let after = app.studio().device_param_value(&addr).expect("param value");
        assert!((after - orig_val).abs() < 1e-4);
    }

    #[test]
    fn cancel_active_gesture_closes_open_history_group() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        app.dispatch_actions(&[V2Action::SetBpm {
            bpm: 130.0,
            phase: ControlPhase::Begin,
        }]);
        assert!(app.controller().history_group_open);

        app.controller_mut().cancel_active_gesture();
        assert!(!app.controller().history_group_open);
        assert_eq!(app.controller().active_gesture, None);
    }
}
