use purloom_core::{
    Command as CoreCommand, KeySignatureSpec, LoopRange, Meter, MeterMap, Tempo, TempoMap, Tick,
    TrackId, TrackKind,
};
use purloom_features::V2Action;
use purloom_ui::views::ArrangementAction;

use crate::studio::{
    AutoWriteMode, InputChannels, InputRoute, RecordingActivity, RecordingInputChoices,
};
use crate::AppAction;

use super::{default_view_ctx, ActiveGesture, V2Controller};

impl V2Controller {
    pub(super) fn apply_transport_action(&mut self, action: &V2Action) {
        match action {
            // B. Transport & Global Timing (13 variants)
            V2Action::TogglePlay => {
                if self.studio.is_open() {
                    let was_playing =
                        self.studio.audio().is_some_and(|s| s.playing) || self.sync.play_pending;
                    let tick = self.studio.playhead_tick();
                    if was_playing {
                        self.auto_record.stop_transport(tick);
                        let flushed = self.studio.flush_auto_record(&mut self.auto_record);
                        self.record_applied_message(flushed.message);
                    }
                    let applied = self.studio.perform(AppAction::PlayStop, default_view_ctx());
                    if applied.message.is_none() {
                        self.sync.play_pending = !was_playing;
                        if !was_playing && self.studio.automation_write_enabled() {
                            self.auto_record.set_mode(AutoWriteMode::Touch);
                            self.auto_record.start_transport(tick);
                        }
                    }
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::Stop => {
                if self.studio.is_open() {
                    let tick = self.studio.playhead_tick();
                    self.auto_record.stop_transport(tick);
                    let flushed = self.studio.flush_auto_record(&mut self.auto_record);
                    self.record_applied_message(flushed.message);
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
                            .map(|t| t.id)
                            .or_else(|| {
                                self.studio
                                    .project()
                                    .tracks()
                                    .iter()
                                    .find(|t| t.kind == TrackKind::AudioOrInstrument)
                                    .map(|t| t.id)
                            });
                        let Some(track) = valid_track else {
                            self.record_error("no recordable audio/instrument track selected");
                            return;
                        };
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
                                    if let Err(err) = self.studio.start_recording(gen, track, route)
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
                self.finish_active_gesture();
                let next = !self.studio.automation_write_enabled();
                let applied = self.studio.set_automation_write_enabled(next);
                self.record_applied_message(applied.message);
                if next {
                    self.auto_record.set_mode(AutoWriteMode::Touch);
                    if self.studio.audio().is_some_and(|s| s.playing) {
                        self.auto_record
                            .start_transport(self.studio.playhead_tick());
                    }
                } else {
                    let tick = self.studio.playhead_tick();
                    self.auto_record.stop_transport(tick);
                    let flushed = self.studio.flush_auto_record(&mut self.auto_record);
                    self.record_applied_message(flushed.message);
                    self.auto_record.set_mode(AutoWriteMode::Read);
                }
            }
            V2Action::SetPlayheadTick(tick) => {
                self.finish_active_gesture();
                let t = if tick.is_finite() { tick.max(0.0) } else { 0.0 };
                let applied = self.studio.apply(
                    ArrangementAction::SetPlayStart { tick: t },
                    default_view_ctx(),
                );
                self.record_applied_message(applied.message);
            }
            V2Action::SetBpm { bpm, phase } => {
                if !self.studio.is_open() || !bpm.is_finite() {
                    return;
                }
                let clamped = bpm.clamp(20.0, 400.0);
                let milli = (clamped * 1000.0).round() as u32;
                if let Ok(tempo) = Tempo::from_milli_bpm(milli) {
                    let cmd = CoreCommand::SetTempoMap {
                        tempo_map: TempoMap::constant(tempo),
                    };
                    self.commit_grouped_gesture(ActiveGesture::Bpm, *phase, cmd);
                }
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
                match Meter::new(*num, *den) {
                    Ok(meter) => {
                        let applied = self.studio.commit(CoreCommand::SetMeterMap {
                            meter_map: MeterMap::constant(meter),
                        });
                        self.record_applied_message(applied.message);
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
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
                self.workbench.set_theme(*theme);
            }
            V2Action::SetViewMode(mode) => {
                self.workbench.set_view_mode(*mode);
            }

            _ => {}
        }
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
