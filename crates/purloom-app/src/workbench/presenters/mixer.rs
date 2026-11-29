use purloom_core::{Command, DeviceId, TrackId};
use purloom_gfx::Rect;
use purloom_ui::views::{
    ArrangementAction, ChannelStripView, InsertSlotView, MeterTelemetry, MixerConsoleAction,
    MixerConsoleView, MixerDeviceKey, MixerTrackKey, MonitorMode, StripKind,
};
use purloom_ui::Ui;

use super::arrange::track_color_label;
use super::shell::WorkbenchPaneHost;
use crate::workbench::{devices, mixer, Workbench};

pub(super) fn build_mixer_strips(workbench: &Workbench) -> Vec<ChannelStripView> {
    let project = workbench.studio.project();
    let selected = &workbench.studio.editor().selection().tracks;
    let base = mixer::strips(&workbench.studio, selected, &workbench.feedback.tracks);
    project
        .tracks()
        .iter()
        .zip(base.iter())
        .map(|(track, strip)| {
            let key = MixerTrackKey(track.id.0);
            let kind = if strip.can_arm {
                StripKind::Instrument
            } else {
                StripKind::Audio
            };
            let inserts = track
                .devices
                .iter()
                .map(|device| {
                    InsertSlotView::new(MixerDeviceKey(device.id.0), devices::device_name(device))
                        .bypassed(!device.enabled)
                        .with_kind_tag(if device.inner.is_some() {
                            "Suite"
                        } else {
                            "DSP"
                        })
                        .active(workbench.detail.devices.active == Some(device.id))
                })
                .collect();
            let mut channel = ChannelStripView::new(key, kind, &strip.name, strip.color)
                .selected(strip.selected)
                .with_mix(strip.gain, strip.pan)
                .with_mute_solo(strip.mute, strip.solo)
                .with_arm(strip.can_arm, strip.armed, strip.arm_note.clone())
                .with_monitor(MonitorMode::Off)
                .with_cue_listen(workbench.studio.is_track_cued(track.id))
                .frozen(workbench.studio.is_track_frozen(track.id))
                .with_inserts(inserts);
            channel.color_label = Some(track_color_label(track.id).to_owned());
            if let Some(levels) = strip.level_db {
                channel = channel.with_meter(MeterTelemetry::peak(levels));
            }
            channel
        })
        .collect()
}

impl WorkbenchPaneHost<'_> {
    pub(super) fn draw_mixer_page(&mut self, ui: &mut Ui, rect: Rect) {
        let console_view = MixerConsoleView::new(self.mixer_strips, self.master_strip)
            .with_cue(self.cue_strip)
            .with_toolbar(true);
        let moves = ui.mixer_console_page(rect, &console_view, &mut self.workspace.mixer);
        self.actions.mixer_console.extend(moves);
    }
}

impl Workbench {
    pub(super) fn dispatch_mixer_console(&mut self, actions: Vec<MixerConsoleAction>, width: f64) {
        for action in actions {
            match action {
                MixerConsoleAction::SetDensity(density) => {
                    self.set_mixer_density(density);
                }
                MixerConsoleAction::ToggleSection(section) => {
                    self.nav.workspace.mixer.sections.toggle(section);
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::Select { track, modifiers } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(
                            ArrangementAction::ClickTrack {
                                track: row,
                                modifiers,
                            },
                            width,
                        );
                    }
                }
                MixerConsoleAction::ToggleGroupFold(track) => {
                    let id = TrackId(track.0);
                    if !self.nav.workspace.folded_groups.remove(&id) {
                        self.nav.workspace.folded_groups.insert(id);
                    }
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::SetGain { track, gain, phase } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(
                            ArrangementAction::SetGain {
                                track: row,
                                gain,
                                phase,
                            },
                            width,
                        );
                    }
                }
                MixerConsoleAction::SetPan { track, pan, phase } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(
                            ArrangementAction::SetPan {
                                track: row,
                                pan,
                                phase,
                            },
                            width,
                        );
                    }
                }
                MixerConsoleAction::ToggleMute(track) => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(ArrangementAction::ToggleMute { track: row }, width);
                    }
                }
                MixerConsoleAction::ToggleSolo { track, modifiers } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(
                            ArrangementAction::ToggleSolo {
                                track: row,
                                modifiers,
                            },
                            width,
                        );
                    }
                }
                MixerConsoleAction::ToggleArm(track) => {
                    let id = TrackId(track.0);
                    let next = (self.studio.armed_midi_track() != Some(id)).then_some(id);
                    let applied = self.studio.arm_midi(next);
                    self.frame_state.touched += 1;
                    self.after(applied);
                }
                MixerConsoleAction::ToggleCueListen(track) => {
                    let id = TrackId(track.0);
                    let next = !self.studio.is_track_cued(id);
                    let applied = self.studio.set_cue_track(id, next);
                    self.frame_state.touched += 1;
                    self.after(applied);
                }
                MixerConsoleAction::OpenInsert { track, device } => {
                    let track_id = TrackId(track.0);
                    if self.single_selected_track() != Some(track_id) {
                        self.detail.note_clips.clear();
                    }
                    self.select_track(track_id, width);
                    self.detail.devices.active = Some(DeviceId(device.0));
                    self.open_page_arrange();
                    self.open_detail_devices();
                }
                MixerConsoleAction::ToggleInsertBypass { device, .. } => {
                    let dev_id = DeviceId(device.0);
                    if let Some(found) = self.studio.project().device(dev_id) {
                        let applied = self.commit(Command::SetDeviceEnabled {
                            id: dev_id,
                            enabled: !found.enabled,
                        });
                        self.after(applied);
                    }
                }
                MixerConsoleAction::OpenDeviceChain(track) => {
                    let track_id = TrackId(track.0);
                    if self.single_selected_track() != Some(track_id) {
                        self.detail.note_clips.clear();
                    }
                    self.select_track(track_id, width);
                    self.open_page_arrange();
                    self.open_detail_devices();
                }
                MixerConsoleAction::AddInsert { track } => {
                    let track_id = TrackId(track.0);
                    if self.single_selected_track() != Some(track_id) {
                        self.detail.note_clips.clear();
                    }
                    self.select_track(track_id, width);
                    self.open_page_arrange();
                    self.open_detail_devices();
                    self.nav.workspace.device_rack.chooser_open = true;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::SetMasterGain { gain, .. } => {
                    self.nav.workspace.master_gain = gain;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleMasterMute => {
                    self.nav.workspace.master_mute = !self.nav.workspace.master_mute;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleMasterDim => {
                    self.nav.workspace.master_dim = !self.nav.workspace.master_dim;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleMasterMono => {
                    self.nav.workspace.master_mono = !self.nav.workspace.master_mono;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::SetCueGain { gain, .. } => {
                    self.nav.workspace.cue_gain = gain;
                    let applied = self.studio.set_cue_gain(gain);
                    self.frame_state.touched += 1;
                    self.after(applied);
                }
                MixerConsoleAction::ToggleCueMute => {
                    let next = !self.studio.cue_routing().mute;
                    self.nav.workspace.cue_mute = next;
                    let applied = self.studio.set_cue_mute(next);
                    self.frame_state.touched += 1;
                    self.after(applied);
                }
                MixerConsoleAction::ClearClip(track) => {
                    self.nav.workspace.mixer.clear_peak_hold(track);
                    self.frame_state.touched += 1;
                }
                _ => {}
            }
        }
    }
}
