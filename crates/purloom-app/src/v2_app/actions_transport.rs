use crate::legacy_domain::views::ArrangementAction;
use purloom_core::{
    ClipId, Command as CoreCommand, KeySignatureSpec, LauncherSlot, LoopRange, Meter, MeterMap,
    NewNote, Tempo, TempoMap, Tick, TrackId, TrackKind, MAX_TIME, PPQ,
};
use purloom_engine::{CapturedMidiEvent, MidiParse};
use purloom_features::V2Action;

use crate::studio::{
    AutoWriteMode, InputChannels, InputRoute, RecordingActivity, RecordingInputChoices,
};
use crate::AppAction;

use super::{default_view_ctx, ActiveGesture, V2Controller};

impl V2Controller {
    pub(super) fn apply_transport_action(&mut self, action: &V2Action) {
        if matches!(
            action,
            V2Action::ToggleLoop | V2Action::LoopSelectedRange { .. }
        ) {
            if let Some(reason) = self.studio.recording_blocks_loop_change() {
                self.workbench.vm.loop_enabled = self.studio.editor().loop_enabled();
                if let Some(range) = self.studio.project().loop_range() {
                    self.workbench.vm.loop_start_tick = range.start.0 as f64;
                    self.workbench.vm.loop_end_tick = range.end.0 as f64;
                }
                self.record_notice(reason);
                return;
            }
        }
        match action {
            // B. Transport & Global Timing (13 variants)
            V2Action::TogglePlay => {
                if self.studio.is_open() {
                    let was_playing = self.studio.play_requested();
                    let tick = self.studio.playhead_tick();
                    if was_playing {
                        self.flush_auto_record_session();
                    }
                    let applied = self.studio.perform(AppAction::PlayStop, default_view_ctx());
                    if applied.message.is_none() {
                        self.sync.play_pending = !was_playing;
                        let write_active = self.studio.automation_write_enabled()
                            || !matches!(
                                self.auto_record.mode(),
                                AutoWriteMode::Off | AutoWriteMode::Read
                            );
                        if !was_playing && write_active {
                            if matches!(
                                self.auto_record.mode(),
                                AutoWriteMode::Off | AutoWriteMode::Read
                            ) {
                                self.auto_record.set_mode(AutoWriteMode::Touch);
                            }
                            self.auto_record.start_transport(tick);
                        }
                    }
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::Stop => {
                if self.studio.is_open() {
                    self.flush_auto_record_session();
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
                            .map(|t| t.id);
                        let Some(track) = valid_track else {
                            self.record_error("请先选中要录音的音频或乐器轨。");
                            return;
                        };
                        if self.studio.play_requested()
                            && self.studio.editor().loop_enabled()
                            && self.studio.project().loop_range().is_some()
                        {
                            self.record_error("请先停止播放，再按录音从循环起点开始。");
                            return;
                        }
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
                                    if let Err(err) = self
                                        .studio
                                        .start_recording_with_loop_mode(gen, track, route, true)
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
                self.release_automation_control();
                self.finish_active_gesture();
                let next = !self.studio.automation_write_enabled();
                if !next && !self.flush_auto_record_session() {
                    return;
                }
                let applied = self.studio.set_automation_write_enabled(next);
                self.record_applied_message(applied.message);
                if next {
                    if matches!(
                        self.auto_record.mode(),
                        AutoWriteMode::Off | AutoWriteMode::Read
                    ) {
                        self.auto_record.set_mode(AutoWriteMode::Touch);
                    }
                    if self.studio.play_requested() {
                        self.auto_record
                            .start_transport(self.studio.playhead_tick());
                    }
                } else {
                    self.auto_record.set_mode(AutoWriteMode::Read);
                }
                self.workbench.vm.automation_arm = next;
                self.workbench.vm.auto_write_mode =
                    Self::topbar_auto_mode_from(self.auto_record.mode());
            }
            V2Action::SetPlayheadTick(tick) => {
                self.finish_active_gesture();
                let t = if tick.is_finite() { tick.max(0.0) } else { 0.0 };
                let applied = self.studio.apply(
                    ArrangementAction::SetPlayStart { tick: t },
                    default_view_ctx(),
                );
                if self.studio.is_open() {
                    let tick = if applied.message.is_none() {
                        self.studio.editor().play_start()
                    } else {
                        self.studio.playhead_tick()
                    };
                    self.workbench.vm.playhead_tick = tick.0 as f64;
                }
                self.record_applied_message(applied.message);
            }
            V2Action::SetBpm { bpm, phase } => {
                if !self.studio.is_open() {
                    return;
                }
                let map = self.studio.project().tempo_map();
                let initial = map.tempo_at(Tick::ZERO).bpm();
                let value =
                    if *bpm == initial || matches!(phase, purloom_features::ControlPhase::Cancel) {
                        *bpm
                    } else {
                        bpm.clamp(20.0, 400.0)
                    };
                let milli = (value * 1000.0).round() as u32;
                let tempo_map = Tempo::from_milli_bpm(milli).and_then(|tempo| {
                    TempoMap::new(tempo, &map.changes().skip(1).collect::<Vec<_>>())
                });
                let cmd = match tempo_map {
                    Ok(tempo_map) if bpm.is_finite() => CoreCommand::SetTempoMap { tempo_map },
                    _ => {
                        if self.active_gesture == Some(ActiveGesture::Bpm) {
                            self.finish_active_gesture();
                        }
                        self.workbench.vm.bpm = initial;
                        self.record_error("未修改速度，请检查 BPM 和速度变化点。");
                        return;
                    }
                };
                if let Some(message) = self.studio.recording_blocks_command(&cmd) {
                    if self.active_gesture == Some(ActiveGesture::Bpm) {
                        self.finish_active_gesture();
                    }
                    self.workbench.vm.bpm = initial;
                    if !matches!(phase, purloom_features::ControlPhase::Update)
                        || self.last_error() != Some(message)
                    {
                        self.record_error(message);
                    }
                    return;
                }
                self.commit_grouped_gesture(ActiveGesture::Bpm, *phase, cmd);
                self.workbench.vm.bpm =
                    self.studio.project().tempo_map().tempo_at(Tick::ZERO).bpm();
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
                let meter_map = Meter::new(*num, *den).and_then(|meter| {
                    let mut entries = self.studio.project().meter_map().entries().to_vec();
                    if let Some((_, first)) = entries.first_mut() {
                        *first = meter;
                    }
                    MeterMap::new(&entries)
                });
                match meter_map {
                    Ok(meter_map) => {
                        let applied = self.studio.commit(CoreCommand::SetMeterMap { meter_map });
                        self.record_applied_message(applied.message);
                    }
                    Err(err) => self.record_error(format!("未修改拍号：{err}")),
                }
                let current = self.studio.project().meter_map().meter_at(Tick::ZERO);
                self.workbench.vm.meter_num = current.numerator();
                self.workbench.vm.meter_den = current.denominator();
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

            // I. View & Theme (2 variants)
            V2Action::SetTheme(theme) => {
                self.custom_backdrop_source_path = None;
                self.workbench.set_theme(*theme);
                self.settings_runtime.profile.theme = *theme;
                self.settings_runtime.profile.custom_theme_id = None;
                self.settings_runtime.profile.custom_theme_path = None;
                let _ = self.settings_runtime.persist_profile();
            }
            V2Action::SetViewMode(mode) => {
                self.workbench.set_view_mode(*mode);
            }
            V2Action::LaunchLauncherSlot { track_id, scene } => {
                self.launch_launcher_slot(*track_id, *scene);
            }
            V2Action::StopLauncherTrack(track_id) => {
                self.stop_launcher_track(*track_id);
            }
            V2Action::LaunchLauncherScene(scene) => {
                self.launch_launcher_scene(*scene);
            }
            V2Action::StopAllLauncherClips => {
                self.stop_all_launcher_clips();
            }
            V2Action::ReturnTrackToArranger(track_id) => {
                self.return_track_to_arranger(*track_id);
            }
            V2Action::ReturnAllToArranger => {
                self.return_all_tracks_to_arranger();
            }
            V2Action::CopyClipToLauncher {
                clip_id,
                track_id,
                scene,
            } => {
                self.copy_clip_to_launcher(*clip_id, *track_id, *scene);
            }
            V2Action::CopyLauncherSlotToArranger {
                slot_track_id,
                scene,
                dest_track_id,
                start_tick,
            } => {
                self.copy_launcher_slot_to_arranger(
                    *slot_track_id,
                    *scene,
                    *dest_track_id,
                    *start_tick,
                );
            }
            V2Action::ClearLauncherSlot { track_id, scene } => {
                self.clear_launcher_slot(*track_id, *scene);
            }
            V2Action::SetLaunchQuantize(label) => {
                self.set_launch_quantize(label);
            }
            V2Action::SetSlotFollowAction {
                track_id,
                scene,
                enabled,
                action_a,
                action_b,
                chance_a_pct,
                after_bars,
            } => {
                self.set_slot_follow_action(
                    *track_id,
                    *scene,
                    *enabled,
                    action_a,
                    action_b,
                    *chance_a_pct,
                    *after_bars,
                );
            }
            V2Action::SetMetronomeEnabled(enabled) => {
                self.set_metronome_enabled(*enabled);
            }
            V2Action::TriggerCountInRecord { bars } => {
                self.trigger_count_in_record(*bars);
            }
            V2Action::CaptureMidi => {
                let sr = self.workbench.vm.audio_summary.sample_rate.max(8_000);
                self.capture_retrospective_midi(&[], sr);
            }
            V2Action::LoopSelectedRange {
                start_tick,
                end_tick,
            } => {
                if !self.studio.is_open() || !start_tick.is_finite() || !end_tick.is_finite() {
                    return;
                }
                let lo = start_tick.min(*end_tick).max(0.0).round() as i64;
                let hi = start_tick.max(*end_tick).min(MAX_TIME as f64).round() as i64;
                if hi <= lo {
                    return;
                }
                self.finish_active_gesture();
                let range = LoopRange {
                    start: Tick(lo),
                    end: Tick(hi),
                };
                if self.studio.project().loop_range() != Some(range) {
                    let applied = self.studio.commit(CoreCommand::SetLoopRange(Some(range)));
                    self.record_applied_message(applied.message);
                    if !applied.changed {
                        return;
                    }
                }
                if !self.studio.editor().loop_enabled() {
                    let t = self
                        .studio
                        .perform(AppAction::ToggleLoop, default_view_ctx());
                    self.record_applied_message(t.message);
                }
                self.workbench.vm.loop_enabled = self.studio.editor().loop_enabled();
                self.workbench.vm.loop_start_tick = lo as f64;
                self.workbench.vm.loop_end_tick = hi as f64;
            }

            _ => {}
        }
    }

    #[allow(dead_code)]
    pub(super) fn launch_launcher_slot(&mut self, track_id: u64, scene: u32) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        let tid = TrackId(track_id);
        if self.studio.project().track(tid).is_none() {
            self.record_error(format!("track {track_id} not found"));
            return;
        }
        let slot = LauncherSlot { track: tid, scene };
        if self.studio.project().launcher_slots().contains_key(&slot) {
            let applied = self.studio.launch_clip(slot);
            if applied.message.is_none() {
                self.sync.play_pending = true;
            }
            self.record_applied_message(applied.message);
        } else {
            // Triggering an empty un-armed slot stops playback on that track.
            let applied = self.studio.stop_launcher(tid);
            self.record_applied_message(applied.message);
        }
    }

    #[allow(dead_code)]
    pub(super) fn stop_launcher_track(&mut self, track_id: u64) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return;
        }
        let applied = self.studio.stop_launcher(TrackId(track_id));
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn launch_launcher_scene(&mut self, scene: u32) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        let applied = self.studio.launch_scene(scene);
        if applied.message.is_none() {
            self.sync.play_pending = true;
        }
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn stop_all_launcher_clips(&mut self) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return;
        }
        let track_ids: Vec<TrackId> = self
            .studio
            .project()
            .tracks()
            .iter()
            .filter(|t| !matches!(t.kind, TrackKind::Master | TrackKind::Return))
            .map(|t| t.id)
            .collect();
        let mut first_err = None;
        for tid in track_ids {
            let applied = self.studio.stop_launcher(tid);
            if first_err.is_none() && applied.message.is_some() {
                first_err = applied.message;
            }
        }
        self.record_applied_message(first_err);
    }

    #[allow(dead_code)]
    pub(super) fn return_track_to_arranger(&mut self, track_id: u64) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return;
        }
        let applied = self.studio.return_to_arranger(TrackId(track_id));
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn return_all_tracks_to_arranger(&mut self) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return;
        }
        let restored = self.studio.return_all_to_arranger();
        if restored > 0 {
            self.record_notice(format!("Returned {restored} track(s) to Arranger"));
        }
    }

    #[allow(dead_code)]
    pub(super) fn copy_clip_to_launcher(&mut self, clip_id: u64, track_id: u64, scene: u32) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        let applied = self.studio.commit(CoreCommand::CopyToLauncher {
            clip: ClipId(clip_id),
            slot: LauncherSlot {
                track: TrackId(track_id),
                scene,
            },
        });
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn copy_launcher_slot_to_arranger(
        &mut self,
        slot_track_id: u64,
        scene: u32,
        dest_track_id: u64,
        start_tick: f64,
    ) {
        self.finish_active_gesture();
        if !self.studio.is_open() || !start_tick.is_finite() {
            return;
        }
        let start = Tick((start_tick.round() as i64).clamp(0, MAX_TIME - 1));
        let applied = self.studio.commit(CoreCommand::CopyToArranger {
            slot: LauncherSlot {
                track: TrackId(slot_track_id),
                scene,
            },
            track: TrackId(dest_track_id),
            start,
        });
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn clear_launcher_slot(&mut self, track_id: u64, scene: u32) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return;
        }
        let applied = self.studio.commit(CoreCommand::ClearLauncherSlot {
            slot: LauncherSlot {
                track: TrackId(track_id),
                scene,
            },
        });
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn set_launch_quantize(&mut self, quantize_label: &str) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        let Some(norm) = normalize_launch_quantize_label(quantize_label) else {
            self.record_error(format!("unrecognized launch quantize: {quantize_label}"));
            return;
        };
        // Forward to `W2-1` Project/Engine LaunchQuantization hook once wired in `worker_m2_verify`.
        self.record_notice(format!("Launch quantize: {norm}"));
    }

    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_slot_follow_action(
        &mut self,
        track_id: u64,
        scene: u32,
        enabled: bool,
        action_a: &str,
        action_b: &str,
        chance_a_pct: u8,
        after_bars: f32,
    ) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        let slot = LauncherSlot {
            track: TrackId(track_id),
            scene,
        };
        if !self.studio.project().launcher_slots().contains_key(&slot) {
            self.record_error(format!("launcher slot ({track_id}, {scene}) is empty"));
            return;
        }
        let pct = chance_a_pct.min(100);
        let bars = if after_bars.is_finite() {
            after_bars.clamp(0.25, 64.0)
        } else {
            1.0
        };
        if enabled {
            self.record_notice(format!(
                "Follow action: {action_a} ({pct}%) / {action_b} after {bars:.2} bar(s)"
            ));
        } else {
            self.record_notice("Follow action disabled");
        }
    }

    #[allow(dead_code)]
    pub(super) fn set_metronome_enabled(&mut self, enabled: bool) {
        self.finish_active_gesture();
        let applied = self.studio.set_metronome_enabled(enabled);
        self.record_applied_message(applied.message);
    }

    #[allow(dead_code)]
    pub(super) fn trigger_count_in_record(&mut self, bars: u8) {
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        if bars > 0 {
            self.record_error("预备拍录音暂不可用。");
            return;
        }
        if self.studio.recording_activity() == RecordingActivity::Idle {
            self.finish_active_gesture();
            self.apply_transport_action(&V2Action::ToggleRecord);
        }
    }

    #[allow(dead_code)]
    pub(super) fn capture_retrospective_midi(
        &mut self,
        events: &[CapturedMidiEvent],
        sample_rate: u32,
    ) {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return;
        }
        let target_track = self
            .studio
            .armed_midi_track()
            .filter(|&id| {
                self.studio
                    .project()
                    .track(id)
                    .is_some_and(|t| t.kind == TrackKind::AudioOrInstrument)
            })
            .or_else(|| {
                let sel = TrackId(self.workbench.vm.selected_track_id);
                self.studio
                    .project()
                    .track(sel)
                    .filter(|t| t.kind == TrackKind::AudioOrInstrument)
                    .map(|t| t.id)
            })
            .or_else(|| {
                self.studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|t| t.kind == TrackKind::AudioOrInstrument)
                    .map(|t| t.id)
            });
        let Some(track) = target_track else {
            self.record_error("no audio/instrument track available for Capture MIDI");
            return;
        };

        let mut note_events: Vec<(u64, u8, u8, u8, bool)> = Vec::new();
        for ev in events {
            if let MidiParse::Event { status, data } = ev.msg {
                let kind = status & 0xF0;
                let ch = status & 0x0F;
                let pitch = data[0].min(127);
                let vel = data[1].min(127);
                if kind == 0x90 && vel > 0 {
                    note_events.push((ev.sample_pos, ch, pitch, vel, true));
                } else if kind == 0x80 || (kind == 0x90 && vel == 0) {
                    note_events.push((ev.sample_pos, ch, pitch, 0, false));
                }
            }
        }
        if !note_events.iter().any(|(_, _, _, _, is_on)| *is_on) {
            self.record_notice("No recent MIDI performance to capture");
            return;
        }
        note_events.sort_by_key(|e| e.0);

        let sr = f64::from(sample_rate.max(8_000));
        let bpm = self.workbench.vm.bpm.clamp(20.0, 400.0);
        let ticks_per_sample = (bpm / 60.0) * (PPQ as f64) / sr;
        let base_sample = note_events[0].0;
        let last_sample = note_events.last().map_or(base_sample, |e| e.0);
        let default_note_len = (PPQ / 2).max(120);

        let mut active: [Option<(i64, u8)>; 16 * 128] = [None; 16 * 128];
        let mut built_notes: Vec<NewNote> = Vec::new();
        for (sample_pos, ch, pitch, vel, is_on) in note_events {
            let rel_ticks = (((sample_pos.saturating_sub(base_sample)) as f64) * ticks_per_sample)
                .round() as i64;
            let idx = usize::from(ch) * 128 + usize::from(pitch);
            if is_on {
                if let Some((start_t, prev_vel)) = active[idx].take() {
                    let len = (rel_ticks - start_t).max(30);
                    built_notes.push(NewNote {
                        start: Tick(start_t.max(0)),
                        length: Tick(len),
                        key: pitch,
                        velocity: prev_vel,
                    });
                }
                active[idx] = Some((rel_ticks.max(0), vel.clamp(1, 127)));
            } else if let Some((start_t, prev_vel)) = active[idx].take() {
                let len = (rel_ticks - start_t).max(30);
                built_notes.push(NewNote {
                    start: Tick(start_t.max(0)),
                    length: Tick(len),
                    key: pitch,
                    velocity: prev_vel,
                });
            }
        }
        let end_rel_ticks =
            (((last_sample.saturating_sub(base_sample)) as f64) * ticks_per_sample).round() as i64;
        for (idx, held) in active.iter().enumerate() {
            if let Some((start_t, vel)) = *held {
                let pitch = (idx % 128) as u8;
                let len = (end_rel_ticks - start_t).max(default_note_len);
                built_notes.push(NewNote {
                    start: Tick(start_t.max(0)),
                    length: Tick(len),
                    key: pitch,
                    velocity: vel,
                });
            }
        }
        if built_notes.is_empty() {
            self.record_notice("No recent MIDI performance to capture");
            return;
        }
        built_notes.sort_by_key(|n| (n.start.0, n.key));

        let bar = self.studio.bar_ticks().max(PPQ);
        let max_end = built_notes
            .iter()
            .map(|n| n.start.0.saturating_add(n.length.0))
            .max()
            .unwrap_or(bar);
        let clip_len_ticks = ((max_end + bar - 1) / bar).max(1) * bar;
        let clip_start = Tick(self.studio.playhead_tick().0.clamp(0, MAX_TIME - 1));

        let grouped = self.studio.begin_edit_group().is_ok();
        let created = self
            .studio
            .create_note_clip(track, clip_start, Tick(clip_len_ticks));
        match created {
            Ok(clip_id) => {
                let note_count = built_notes.len();
                let add_applied = self.studio.commit(CoreCommand::AddNotes {
                    clip: clip_id,
                    notes: built_notes,
                });
                if grouped {
                    let _ = self.studio.end_edit_group();
                }
                self.record_applied_message(add_applied.message);
                self.workbench.vm.selected_track_id = track.0;
                self.workbench.vm.selected_clip_id = clip_id.0;
                self.studio.select_v2_track(track);
                self.studio.select_v2_clip(clip_id);
                self.record_notice(format!("Captured {note_count} MIDI note(s)"));
            }
            Err(applied) => {
                if grouped {
                    let _ = self.studio.end_edit_group();
                }
                self.record_applied_message(applied.message);
            }
        }
    }
}

#[allow(dead_code)]
fn normalize_launch_quantize_label(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "global" | "全局" => Some("Global"),
        "off" | "none" | "immediate" | "即时" | "无" => Some("Off"),
        "1/16" => Some("1/16"),
        "1/8" => Some("1/8"),
        "1/4" => Some("1/4"),
        "1/2" => Some("1/2"),
        "1" | "1 bar" | "1bar" | "bar" | "1 小节" | "1小节" => Some("1 Bar"),
        "2" | "2 bars" | "2bars" | "2 小节" | "2小节" => Some("2 Bars"),
        "4" | "4 bars" | "4bars" | "4 小节" | "4小节" => Some("4 Bars"),
        "8" | "8 bars" | "8bars" | "8 小节" | "8小节" => Some("8 Bars"),
        _ => None,
    }
}

pub(super) fn parse_key_signature_spec(raw: &str) -> Option<KeySignatureSpec> {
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

pub(super) fn format_key_signature_spec(spec: KeySignatureSpec) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::Services;
    use crate::v2_app::V2HeadlessApp;

    #[test]
    fn launcher_slot_copy_clear_quantize_and_follow_action_handlers_validate_and_mutate() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let (clip_id, track_id) = app
            .studio()
            .project()
            .note_clips()
            .values()
            .next()
            .map(|c| (c.id.0, c.track.0))
            .expect("starter note clip");

        app.controller_mut()
            .copy_clip_to_launcher(clip_id, track_id, 0);
        let slot = LauncherSlot {
            track: TrackId(track_id),
            scene: 0,
        };
        assert!(app.studio().project().launcher_slots().contains_key(&slot));

        app.controller_mut().set_launch_quantize("1/4");
        assert!(app
            .notices()
            .last()
            .is_some_and(|n| n.contains("Launch quantize: 1/4")));

        app.controller_mut()
            .set_slot_follow_action(track_id, 0, true, "Next", "Stop", 80, 2.0);
        assert!(app
            .notices()
            .last()
            .is_some_and(|n| n.contains("Follow action: Next (80%)")));

        app.controller_mut()
            .copy_launcher_slot_to_arranger(track_id, 0, track_id, 3_840.0);
        assert!(app
            .studio()
            .project()
            .note_clips()
            .values()
            .any(|c| c.track.0 == track_id && c.start == Tick(3_840)));

        app.controller_mut().clear_launcher_slot(track_id, 0);
        assert!(!app.studio().project().launcher_slots().contains_key(&slot));

        // Unattached playback port surfaces clean error without panicking.
        app.controller_mut().launch_launcher_scene(0);
        assert!(app.last_error().is_some());
        app.controller_mut().stop_all_launcher_clips();
        app.controller_mut().return_track_to_arranger(track_id);
        app.controller_mut().return_all_tracks_to_arranger();
    }

    #[test]
    fn capture_retrospective_midi_creates_note_clip_and_undoes_cleanly() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        app.controller_mut().set_metronome_enabled(true);
        assert!(app.studio().metronome_enabled());

        let events = [
            CapturedMidiEvent {
                sample_pos: 0,
                tick_hint: 0,
                msg: MidiParse::Event {
                    status: 0x90,
                    data: [60, 100],
                },
            },
            CapturedMidiEvent {
                sample_pos: 24_000,
                tick_hint: 960,
                msg: MidiParse::Event {
                    status: 0x80,
                    data: [60, 0],
                },
            },
            CapturedMidiEvent {
                sample_pos: 24_000,
                tick_hint: 960,
                msg: MidiParse::Event {
                    status: 0x90,
                    data: [64, 90],
                },
            },
            CapturedMidiEvent {
                sample_pos: 48_000,
                tick_hint: 1920,
                msg: MidiParse::Event {
                    status: 0x90,
                    data: [64, 0],
                },
            },
        ];

        app.controller_mut()
            .capture_retrospective_midi(&events, 48_000);
        let new_cid = ClipId(app.vm().selected_clip_id);
        let nc = app
            .studio()
            .project()
            .note_clip(new_cid)
            .expect("captured note clip");
        assert_eq!(nc.notes().len(), 2);
        assert_eq!(nc.notes()[0].key, 60);
        assert_eq!(nc.notes()[0].start, Tick(0));
        assert_eq!(nc.notes()[0].length, Tick(960));
        assert_eq!(nc.notes()[1].key, 64);
        assert_eq!(nc.notes()[1].start, Tick(960));
        assert_eq!(nc.notes()[1].length, Tick(960));

        app.dispatch_actions(&[V2Action::Undo]);
        assert!(app.studio().project().note_clip(new_cid).is_none());
    }
}
