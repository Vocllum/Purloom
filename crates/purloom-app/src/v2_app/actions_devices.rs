use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use crate::legacy_domain::views::ArrangementAction;
use purloom_core::{
    Addr, AssetId, Binding, ClipId, Command as CoreCommand, Device, DeviceId, End, Exposed,
    ModuleKind, NodePosition, Panel, PanelId, ParamKey, PortDir, PortDomain, Project, Suite,
    SuiteInit, SuitePort, SuiteRef, Target, Tick, TrackId, TrackInputSource, TrackKind,
    TrackOutputDest, Wire, WireId, MAX_TIME, SUITE_KIND,
};
use purloom_devices::{SAMPLER_KIND, SAMPLE_SLOT};
use purloom_engine::PluginDescriptor;
use purloom_features::{ControlPhase, TrackKindVm, V2Action};
use purloom_ui_core::{PeekState, PeekTarget, WorkspaceMsg};

use crate::studio::{BrowserId, CatalogEntryId};
use crate::v2_sync;

use super::{default_view_ctx, ActiveGesture, V2Controller};

impl V2Controller {
    fn insert_at_gap(&mut self, target: purloom_features::snapshot::DeviceGap, kind: String) {
        self.finish_active_gesture();
        if target.track_id != self.workbench.vm.selected_track_id
            || !target.matches_project(self.studio.project(), self.studio.generation().0)
        {
            self.record_error("设备链已变化，请重新选择插入位置");
            return;
        }
        self.insert_device(&kind, Some(target.track_id), Some(target.position));
    }

    fn deletion_target(&self) -> Option<TrackId> {
        match self.workbench.vm.selected_track_id {
            0 => self
                .studio
                .editor()
                .selection()
                .tracks
                .iter()
                .next()
                .copied(),
            id => Some(TrackId(id)),
        }
    }

    pub(super) fn insert_on_deletion_target(&self) -> Option<(TrackId, u64)> {
        let target = self.deletion_target()?;
        if self.studio.recording_blocks_removal(target).is_some()
            || self.studio.project().track(target)?.kind == TrackKind::Master
        {
            return None;
        }
        self.studio
            .external_plugin_slot_latencies()
            .into_iter()
            .find_map(|(slot, (track, _))| (track == target).then_some((track, slot)))
    }

    pub(super) fn apply_device_action(&mut self, action: &V2Action) {
        match action {
            // D. Tracks, Routing & Mixer (17 variants)
            V2Action::AddTrack { kind, name } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let core_kind = match kind {
                    TrackKindVm::Audio | TrackKindVm::Midi | TrackKindVm::AudioOrInstrument => {
                        TrackKind::AudioOrInstrument
                    }
                    TrackKindVm::Group => TrackKind::Group,
                    TrackKindVm::Return => TrackKind::Return,
                    TrackKindVm::Master => {
                        if self
                            .studio
                            .project()
                            .tracks()
                            .iter()
                            .any(|t| t.kind == TrackKind::Master)
                        {
                            self.record_error("project already has a Master track");
                            return;
                        }
                        TrackKind::Master
                    }
                };
                let resolved_name = match name {
                    Some(n) if !n.trim().is_empty() => n.trim().to_owned(),
                    _ => unique_track_name(self.studio.project().tracks(), *kind),
                };
                let applied = self
                    .studio
                    .add_track_with_kind(resolved_name, core_kind, None);
                self.record_applied_message(applied.message);
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.first() {
                        self.workbench.arranger_range = None;
                        self.workbench.vm.selected_track_id = new_id;
                        self.studio.select_v2_track(TrackId(new_id));
                        self.workbench.vm.selected_clip_id = 0;
                        self.workbench.delete_key_removes_track = true;
                    }
                }
            }
            V2Action::DeleteSelectedTrack => {
                let Some(tid) = self.deletion_target() else {
                    return;
                };
                let Some(track) = self.studio.project().track(tid) else {
                    return;
                };
                if track.kind == TrackKind::Master {
                    self.record_error("Master track cannot be deleted");
                    return;
                }
                if let Some(reason) = self.studio.recording_blocks_removal(tid) {
                    self.record_notice(reason);
                    return;
                }
                if self.auto_record.has_pending_target(|target| match target {
                    Target::Gain(id) | Target::Pan(id) => *id == tid,
                    Target::Param(addr) => {
                        self.studio.project().owner_track(addr.device) == Some(tid)
                    }
                }) {
                    self.record_notice("请先停止播放，完成本次自动化录制后再删除轨道");
                    return;
                }
                self.finish_active_gesture();
                let applied = self.studio.remove_tracks(&[tid]);
                self.record_applied_message(applied.message);
                if applied.changed {
                    self.auto_record
                        .disarm_missing_targets(self.studio.project());
                    let next_tid = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.kind != TrackKind::Master)
                        .or_else(|| self.studio.project().tracks().first())
                        .map_or(0, |t| t.id.0);
                    self.workbench.arranger_range = None;
                    self.workbench.vm.selected_track_id = next_tid;
                    self.workbench.vm.selected_clip_id = 0;
                    self.workbench.delete_key_removes_track = false;
                }
            }
            V2Action::RenameTrack { track_id, name } => {
                let id = TrackId(*track_id);
                if self
                    .studio
                    .project()
                    .track(id)
                    .is_none_or(|track| track.name == *name)
                {
                    return;
                }
                if purloom_core::validate_track_name(name).is_err() {
                    self.record_error(
                        "轨道名须包含 1 到 128 个字符，且不能含控制字符或零宽字符".to_owned(),
                    );
                    return;
                }
                self.finish_active_gesture();
                let applied = self.studio.commit(CoreCommand::RenameTrack {
                    id,
                    name: name.clone(),
                });
                self.record_applied_message(applied.message);
            }
            V2Action::SelectTrack(id) => {
                if self.studio.project().track(TrackId(*id)).is_some() {
                    self.workbench.arranger_range = None;
                    self.workbench.vm.selected_track_id = *id;
                    self.workbench.delete_key_removes_track = true;
                    self.studio.select_v2_track(TrackId(*id));
                    let first_clip = self
                        .studio
                        .project()
                        .clips()
                        .values()
                        .find(|c| c.track.0 == *id)
                        .map(|c| c.id.0)
                        .or_else(|| {
                            self.studio
                                .project()
                                .note_clips()
                                .values()
                                .find(|c| c.track.0 == *id)
                                .map(|c| c.id.0)
                        })
                        .unwrap_or(0);
                    self.workbench.vm.selected_clip_id = first_clip;
                    v2_sync::reproject_and_enrich(
                        &self.studio,
                        &mut self.workbench.vm,
                        &mut self.sync,
                    );
                }
            }
            V2Action::ToggleTrackMute(id) => {
                self.finish_active_gesture();
                if let Some(tr) = self.studio.project().track(TrackId(*id)) {
                    let mut mix = tr.mix;
                    mix.mute = !mix.mute;
                    let applied = self.studio.commit(CoreCommand::SetTrackMix {
                        id: TrackId(*id),
                        mix,
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::ToggleTrackSolo(id) => {
                self.finish_active_gesture();
                if let Some(tr) = self.studio.project().track(TrackId(*id)) {
                    let mut mix = tr.mix;
                    mix.solo = !mix.solo;
                    let applied = self.studio.commit(CoreCommand::SetTrackMix {
                        id: TrackId(*id),
                        mix,
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::ToggleTrackArm(id) => {
                if self.studio.project().track(TrackId(*id)).is_some() {
                    let next = (self.studio.armed_midi_track() != Some(TrackId(*id)))
                        .then_some(TrackId(*id));
                    let applied = self.studio.arm_midi(next);
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::SetTrackGainDb {
                track_id,
                db,
                phase,
            } => {
                if !db.is_finite() {
                    return;
                }
                let Some(row) = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .position(|t| t.id == TrackId(*track_id))
                else {
                    return;
                };
                let gain = db_to_linear_gain(*db);
                let tag = ActiveGesture::TrackGain(*track_id);
                if let Some(ui_phase) = self.map_editor_control_phase(tag, *phase) {
                    let applied = self.studio.apply(
                        ArrangementAction::SetGain {
                            track: row,
                            gain,
                            phase: ui_phase,
                        },
                        default_view_ctx(),
                    );
                    self.record_applied_message(applied.message);
                }
                self.feed_auto_record_target(Target::Gain(TrackId(*track_id)), gain, *phase);
            }
            V2Action::SetTrackPan {
                track_id,
                pan,
                phase,
            } => {
                if !pan.is_finite() {
                    return;
                }
                let Some(row) = self
                    .studio
                    .project()
                    .tracks()
                    .iter()
                    .position(|t| t.id == TrackId(*track_id))
                else {
                    return;
                };
                let pan = pan.clamp(-1.0, 1.0);
                let tag = ActiveGesture::TrackPan(*track_id);
                if let Some(ui_phase) = self.map_editor_control_phase(tag, *phase) {
                    let applied = self.studio.apply(
                        ArrangementAction::SetPan {
                            track: row,
                            pan,
                            phase: ui_phase,
                        },
                        default_view_ctx(),
                    );
                    self.record_applied_message(applied.message);
                }
                self.feed_auto_record_target(Target::Pan(TrackId(*track_id)), pan, *phase);
            }
            V2Action::SetSendGainDb {
                track_id,
                send_idx,
                db,
                phase,
            } => {
                if !db.is_finite() {
                    return;
                }
                let Some(tr) = self.studio.project().track(TrackId(*track_id)) else {
                    return;
                };
                if *send_idx >= tr.sends.len() {
                    return;
                }
                let mut sends = tr.sends.clone();
                sends[*send_idx].gain = db_to_linear_gain(*db);
                let cmd = CoreCommand::SetTrackSends {
                    id: TrackId(*track_id),
                    sends,
                };
                let tag = ActiveGesture::SendGain {
                    track_id: *track_id,
                    send_idx: *send_idx,
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::AddSend {
                track_id,
                target_track_id,
            } => {
                self.finish_active_gesture();
                let applied = self
                    .studio
                    .add_send(TrackId(*track_id), target_track_id.map(TrackId));
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackInput {
                track_id,
                input_label,
            } => {
                self.finish_active_gesture();
                let tid = TrackId(*track_id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let mut io = self.studio.track_io(tid);
                io.input = parse_track_input_source(self.studio.project(), tid, input_label);
                let applied = self.studio.set_track_io(tid, io);
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackOutput {
                track_id,
                output_label,
            } => {
                self.finish_active_gesture();
                let tid = TrackId(*track_id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let mut io = self.studio.track_io(tid);
                io.output = parse_track_output_dest(self.studio.project(), tid, output_label);
                let applied = self.studio.set_track_io(tid, io);
                self.record_applied_message(applied.message);
            }
            V2Action::SetTrackColor {
                track_id,
                hue_index,
                custom_color,
            } => {
                self.finish_active_gesture();
                let applied =
                    self.studio
                        .set_track_hue(TrackId(*track_id), *hue_index, *custom_color);
                self.record_applied_message(applied.message);
            }
            V2Action::ToggleGroupFold(id) => {
                self.finish_active_gesture();
                let tid = TrackId(*id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let next = !self.studio.track_ui_meta(tid).folded;
                let applied = self.studio.set_track_folded(tid, next);
                self.record_applied_message(applied.message);
            }
            V2Action::ClearTrackClip(id) => {
                self.studio.clear_track_clip(TrackId(*id));
            }
            V2Action::ClearMasterClip => {
                self.studio.clear_master_clip();
            }
            V2Action::ToggleTrackDeviceBypass {
                track_id: _,
                device_id,
            } => {
                self.finish_active_gesture();
                if let Some(dev) = self.studio.project().device(DeviceId(*device_id)) {
                    let applied = self.studio.commit(CoreCommand::SetDeviceEnabled {
                        id: DeviceId(*device_id),
                        enabled: !dev.enabled,
                    });
                    self.record_applied_message(applied.message);
                }
            }

            // G. Devices, Presets & Parameters (8 variants)
            V2Action::AddDevice { track_id, kind } => {
                self.finish_active_gesture();
                let target_hint = (*track_id != 0).then_some(*track_id);
                let _ = self.insert_device(kind, target_hint, None);
            }
            V2Action::DropBrowserDevice {
                target,
                item_id,
                entry_key,
            } => {
                let current = self
                    .workbench
                    .vm
                    .browser_items
                    .iter()
                    .any(|it| it.id == *item_id && it.entry_key == *entry_key);
                let Some(CatalogEntryId::FactoryDevice { kind, version: 1 }) = self
                    .sync
                    .browser_catalog_target(*item_id)
                    .filter(|_| current)
                else {
                    self.record_notice("此位置仅支持当前目录中的内置设备，已取消插入");
                    return;
                };
                self.insert_at_gap(*target, kind.clone());
            }
            V2Action::InsertDeviceAt { target, kind } => self.insert_at_gap(*target, kind.clone()),
            V2Action::SelectDevice(id) => {
                if self.studio.project().device(DeviceId(*id)).is_some() {
                    self.workbench.vm.selected_device_id = *id;
                    self.workbench.reveal_selected_device();
                }
            }
            V2Action::ToggleDeviceBypass(id) => {
                self.finish_active_gesture();
                if self.block_frozen_device_edit(DeviceId(*id)) {
                    return;
                }
                if let Some(dev) = self.studio.project().device(DeviceId(*id)) {
                    let applied = self.studio.commit(CoreCommand::SetDeviceEnabled {
                        id: DeviceId(*id),
                        enabled: !dev.enabled,
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::OpenDevicePeek(id) => {
                if self.studio.project().device(DeviceId(*id)).is_some() {
                    self.workbench.vm.selected_device_id = *id;
                    self.workbench.reveal_selected_device();
                    let target = PeekTarget::Device(*id);
                    if !self
                        .workbench
                        .workspace
                        .peeks
                        .iter()
                        .any(|p| p.target == target)
                    {
                        let peek_id = self.unique_peek_id(*id, 20_000);
                        self.workbench
                            .workspace
                            .update(WorkspaceMsg::OpenPeek(PeekState::new(
                                peek_id, target, [0.0; 4],
                            )));
                    }
                }
            }
            V2Action::BeginEqBandDrag(device_id) => {
                let device = DeviceId(*device_id);
                if !self.studio.is_open() || self.block_frozen_device_edit(device) {
                    return;
                }
                self.finish_active_gesture();
                if let Err(err) = self.studio.begin_edit_group() {
                    self.record_error(err);
                    return;
                }
                self.active_gesture = Some(ActiveGesture::EqBand {
                    device,
                    targets: Vec::new(),
                });
                self.history_group_open = true;
            }
            V2Action::EndEqBandDrag { device_id, cancel } => {
                if matches!(&self.active_gesture, Some(ActiveGesture::EqBand { device, .. }) if device.0 == *device_id)
                {
                    if *cancel {
                        self.cancel_active_gesture();
                    } else {
                        self.finish_active_gesture();
                    }
                }
            }
            V2Action::SetDeviceParam {
                device_id,
                param_id,
                param_key,
                value,
                phase,
            } => {
                if !value.is_finite() || self.block_frozen_device_edit(DeviceId(*device_id)) {
                    return;
                }
                let dev_id = DeviceId(*device_id);
                let norm = f64::from(value.clamp(0.0, 1.0));
                let resolved_key = if !param_key.is_empty() {
                    ParamKey::new(param_key).ok()
                } else {
                    self.sync.param_key_for(*device_id, *param_id).cloned()
                };
                if let Some(key) = resolved_key {
                    let addr = Addr {
                        device: dev_id,
                        key: key.clone(),
                    };
                    if let Some(ActiveGesture::EqBand { device, targets }) =
                        &mut self.active_gesture
                    {
                        if *device == dev_id && *phase == ControlPhase::Update {
                            let Some((leaf, current)) =
                                crate::device_params::resolve(self.studio.project(), &addr)
                            else {
                                return;
                            };
                            if current as f32 == norm as f32 {
                                return;
                            }
                            let applied = self.studio.commit(CoreCommand::SetDeviceParam {
                                id: leaf.device,
                                key: leaf.key,
                                value: norm,
                            });
                            if applied.changed {
                                if !targets.contains(&addr) {
                                    targets.push(addr.clone());
                                }
                                self.feed_auto_record_target(
                                    Target::Param(addr),
                                    norm as f32,
                                    *phase,
                                );
                            }
                            self.record_applied_message(applied.message);
                            return;
                        }
                    }
                    if self.studio.device_param_value(&addr).is_some() {
                        let tag = ActiveGesture::DeviceParam {
                            device: dev_id,
                            key: key.clone(),
                        };
                        if let Some(ui_phase) = self.map_editor_control_phase(tag, *phase) {
                            let applied =
                                self.studio.edit_device_param(addr.clone(), ui_phase, norm);
                            self.record_applied_message(applied.message);
                        }
                        self.feed_auto_record_target(Target::Param(addr), norm as f32, *phase);
                        return;
                    }
                    if project_contains_suite_node(self.studio.project(), dev_id) {
                        let tag = ActiveGesture::DeviceParam {
                            device: dev_id,
                            key: key.clone(),
                        };
                        self.commit_grouped_gesture(
                            tag,
                            *phase,
                            CoreCommand::SetDeviceParam {
                                id: dev_id,
                                key,
                                value: norm,
                            },
                        );
                        v2_sync::reproject_and_enrich(
                            &self.studio,
                            &mut self.workbench.vm,
                            &mut self.sync,
                        );
                        return;
                    }
                    let key_str = key.as_str().to_owned();
                    let tag = ActiveGesture::DeviceParam {
                        device: dev_id,
                        key,
                    };
                    self.run_grouped_gesture(tag, *phase, move |studio| {
                        studio.set_device_param_by_key(dev_id, &key_str, norm as f32)
                    });
                } else if !param_key.is_empty() {
                    let key_str = param_key.clone();
                    let tag = ActiveGesture::DeviceModRoute {
                        device: dev_id,
                        key: key_str.clone(),
                    };
                    self.run_grouped_gesture(tag, *phase, move |studio| {
                        studio.set_device_param_by_key(dev_id, &key_str, norm as f32)
                    });
                }
            }
            V2Action::SetDeviceParamModRange {
                device_id,
                param_id,
                param_key,
                mod_range,
                phase,
            } => {
                if self.block_frozen_device_edit(DeviceId(*device_id)) {
                    return;
                }
                self.apply_device_mod_range(
                    DeviceId(*device_id),
                    *param_id,
                    param_key,
                    *mod_range,
                    *phase,
                );
            }
            V2Action::LoadDevicePreset {
                track_id,
                device_id,
                preset_name,
            } => {
                self.finish_active_gesture();
                let dev_id = DeviceId(*device_id);
                let tid = self
                    .studio
                    .project()
                    .track(TrackId(*track_id))
                    .filter(|t| t.devices.iter().any(|d| d.id == dev_id))
                    .map(|t| t.id)
                    .or_else(|| {
                        self.studio
                            .project()
                            .tracks()
                            .iter()
                            .find(|t| t.devices.iter().any(|d| d.id == dev_id))
                            .map(|t| t.id)
                    });
                let Some(track) = tid else {
                    return;
                };
                let presets = self.studio.list_device_presets(dev_id);
                let target_preset = presets.iter().find(|p| p.name == *preset_name).or_else(|| {
                    presets
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(preset_name))
                });
                let Some(preset_ref) = target_preset else {
                    self.record_error(format!(
                        "preset '{preset_name}' not found for device {}",
                        dev_id.0
                    ));
                    return;
                };
                let applied = self
                    .studio
                    .load_device_preset_ref(track, dev_id, preset_ref);
                self.record_applied_message(applied.message);
            }

            // H. Browser & Search (4 variants)
            V2Action::SetBrowserQuery(q) => {
                self.workbench.vm.browser_query = q.clone();
                self.workbench.vm.browser_scroll_y = 0.0;
            }
            V2Action::SetBrowserCategory(cat) => {
                self.workbench.vm.browser_category = *cat;
                self.workbench.vm.browser_scroll_y = 0.0;
            }
            V2Action::TriggerBrowserItem(item_id) => {
                self.insert_browser_item(*item_id, None, None, true);
            }
            V2Action::InsertBrowserItemAt {
                item_id,
                track_id,
                tick,
            } => {
                let target_track = (*track_id != 0).then_some(TrackId(*track_id));
                let target_tick = tick
                    .is_finite()
                    .then(|| Tick((tick.round() as i64).clamp(0, MAX_TIME - 1)));
                self.insert_browser_item(*item_id, target_track, target_tick, false);
            }
            V2Action::AssignModulator {
                device_id,
                mod_kind,
                param_key,
                depth,
            } => {
                let target_key = (!param_key.is_empty()).then_some(param_key.as_str());
                let _ = self.assign_modulator(DeviceId(*device_id), mod_kind, target_key, *depth);
            }
            V2Action::RemoveModulatorSlot {
                device_id,
                mod_node_id,
            } => {
                let _ = self.remove_modulator_slot(DeviceId(*device_id), DeviceId(*mod_node_id));
            }
            V2Action::ClearModulatorRoute {
                device_id,
                wire_id,
                param_key,
            } => {
                let target_key = (!param_key.is_empty()).then_some(param_key.as_str());
                let _ = self.clear_modulator_route(DeviceId(*device_id), *wire_id, target_key);
            }
            V2Action::SetModulatorDepth {
                device_id,
                wire_id,
                param_key,
                depth,
                phase,
            } => {
                let _ = self.set_modulator_depth(
                    DeviceId(*device_id),
                    *wire_id,
                    param_key,
                    *depth,
                    *phase,
                );
            }
            V2Action::SetSidechainSource {
                track_id,
                source_label,
            } => {
                let _ = self.set_sidechain_source_by_label(*track_id, source_label);
            }
            V2Action::InsertClapPlugin {
                track_id,
                uid_or_path,
            } => {
                let _ = self
                    .insert_clap_plugin_by_id(uid_or_path, (*track_id != 0).then_some(*track_id));
            }
            V2Action::StartBrowserAudition(item_id) => {
                let _ = self.audition_start(*item_id);
            }
            V2Action::StopBrowserAudition => {
                self.audition_stop();
            }
            V2Action::ToggleDeviceGraphView(dev_id) => {
                self.finish_active_gesture();
                if *dev_id == 0 || self.workbench.vm.open_device_graph_id == Some(*dev_id) {
                    self.workbench.vm.open_device_graph_id = None;
                } else {
                    self.workbench.vm.open_device_graph_id = Some(*dev_id);
                    self.workbench.vm.selected_device_id = *dev_id;
                }
            }
            V2Action::SetDeviceGraphView(target) => {
                self.finish_active_gesture();
                let resolved = target.filter(|&id| id != 0);
                self.workbench.vm.open_device_graph_id = resolved;
                if let Some(dev_id) = resolved {
                    self.workbench.vm.selected_device_id = dev_id;
                }
            }
            V2Action::ConnectGraphPorts {
                owner_id,
                from_node,
                from_port,
                to_node,
                to_port,
                amount,
            } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let (Ok(fk), Ok(tk)) = (ParamKey::new(from_port), ParamKey::new(to_port)) else {
                    self.record_error("invalid modular graph port key");
                    return;
                };
                let applied = self.studio.commit(CoreCommand::Connect {
                    owner: DeviceId(*owner_id),
                    from: End {
                        node: from_node.map(DeviceId),
                        key: fk,
                    },
                    to: End {
                        node: to_node.map(DeviceId),
                        key: tk,
                    },
                    amount: f64::from(*amount),
                });
                self.record_applied_message(applied.message);
            }
            V2Action::DisconnectGraphPorts { wire_id, .. } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let applied = self.studio.commit(CoreCommand::Disconnect {
                    id: WireId(*wire_id),
                });
                self.record_applied_message(applied.message);
            }
            V2Action::AddGraphNode {
                owner_id,
                kind,
                x,
                y,
            } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let Ok(mk) = ModuleKind::new(kind) else {
                    self.record_error(format!("invalid modular node kind: {kind}"));
                    return;
                };
                let predicted_id = DeviceId(self.studio.project().next_id());
                let mut cmds = vec![CoreCommand::AddNode {
                    owner: DeviceId(*owner_id),
                    kind: mk,
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                }];
                if let Ok(pos) = NodePosition::new(*x, *y) {
                    cmds.push(CoreCommand::SetNodePosition {
                        owner: DeviceId(*owner_id),
                        node: predicted_id,
                        position: Some(pos),
                    });
                }
                let applied = self.studio.commit(CoreCommand::Batch(cmds));
                self.record_applied_message(applied.message);
            }
            V2Action::RemoveGraphNode { node_id, .. } => {
                if self.studio.is_open() {
                    self.remove_graph_node(DeviceId(*node_id));
                }
            }
            V2Action::MoveGraphNode {
                owner_id,
                node_id,
                x,
                y,
                phase,
            } => {
                if !self.studio.is_open() {
                    return;
                }
                let Ok(pos) = NodePosition::new(*x, *y) else {
                    return;
                };
                let cmd = CoreCommand::SetNodePosition {
                    owner: DeviceId(*owner_id),
                    node: DeviceId(*node_id),
                    position: Some(pos),
                };
                self.commit_grouped_gesture(
                    ActiveGesture::GraphNodeMove {
                        owner: *owner_id,
                        node: *node_id,
                    },
                    *phase,
                    cmd,
                );
            }
            V2Action::AppendContainerSerialStage {
                owner_id,
                layer_index,
                module_kind,
            } => {
                let _ = self.append_container_serial_stage(*owner_id, *layer_index, module_kind);
            }
            V2Action::AppendLayerEffect {
                owner_id,
                layer_index,
                gain_node_id,
                module_kind,
            } => {
                if self.append_serial_stage(
                    *owner_id,
                    *layer_index,
                    module_kind,
                    Some(*gain_node_id),
                ) {
                    self.workbench
                        .mod_dock
                        .container_pages
                        .insert((*owner_id, Some(*layer_index)), usize::MAX);
                }
            }
            V2Action::AddContainerVoice {
                owner_id,
                target,
                wave,
            } => {
                if self.add_parallel_layer(*owner_id, ParallelLayer::Voice(*target, *wave)) {
                    self.workbench
                        .mod_dock
                        .container_pages
                        .insert((*owner_id, None), usize::MAX);
                }
            }
            V2Action::AddContainerParallelLayer {
                owner_id,
                module_kind,
            } => {
                let _ = self.add_container_parallel_layer(*owner_id, module_kind);
            }
            V2Action::ToggleContainerCellBypass { owner_id, node_id } => {
                let _ = self.toggle_container_cell_bypass(*owner_id, *node_id);
            }
            V2Action::RemoveContainerCell { owner_id, node_id } => {
                let _ = self.remove_container_cell(*owner_id, *node_id);
            }
            V2Action::WrapDeviceInContainer {
                track_id,
                device_id,
            } => {
                let _ = self.wrap_device_in_container(*track_id, *device_id);
            }

            _ => {}
        }
    }

    fn block_frozen_device_edit(&mut self, id: DeviceId) -> bool {
        if self.studio.is_open()
            && self
                .studio
                .project()
                .owner_track(id)
                .is_some_and(|track| self.studio.is_track_frozen(track))
        {
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            self.record_notice("请先解冻轨道，再编辑设备");
            return true;
        }
        false
    }

    pub fn toggle_container_cell_bypass(&mut self, owner_id: u64, node_id: u64) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() || self.block_frozen_device_edit(DeviceId(owner_id)) {
            return false;
        }
        let cur_enabled = self
            .studio
            .project()
            .device(DeviceId(owner_id))
            .and_then(|d| d.inner.as_deref())
            .and_then(|s| s.nodes.iter().find(|n| n.id == DeviceId(node_id)))
            .map(|n| n.enabled);
        let Some(enabled) = cur_enabled else {
            return false;
        };
        let applied = self.studio.commit(CoreCommand::SetDeviceEnabled {
            id: DeviceId(node_id),
            enabled: !enabled,
        });
        self.record_applied_message(applied.message);
        if applied.changed {
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
        }
        applied.changed
    }

    pub fn append_container_serial_stage(
        &mut self,
        owner_id: u64,
        layer_index: usize,
        module_kind: &str,
    ) -> bool {
        self.append_serial_stage(owner_id, layer_index, module_kind, None)
    }

    fn append_serial_stage(
        &mut self,
        owner_id: u64,
        layer_index: usize,
        module_kind: &str,
        expected_gain: Option<u64>,
    ) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() || self.block_frozen_device_edit(DeviceId(owner_id)) {
            return false;
        }
        let owner = DeviceId(owner_id);
        let Some(suite) = self
            .studio
            .project()
            .device(owner)
            .and_then(|d| d.inner.as_deref())
            .cloned()
        else {
            return false;
        };
        let Some(container) = purloom_features::snapshot::project_suite_container(owner_id, &suite)
        else {
            return false;
        };
        let Some(layer) = container.layers.get(layer_index) else {
            return false;
        };
        if let Some(gid) = expected_gain {
            if layer.effect_target != Some(gid)
                || !matches!(module_kind, "purloom.lowpass" | "purloom.peq")
            {
                self.record_notice("目标层已变化，请重新选择效果");
                return false;
            }
        }
        let origin = suite.origin.as_ref().map(|o| o.kind.as_str());
        if origin == Some("purloom.note-fx") {
            self.record_notice("音符层不能插入音频槽，请在自由模组中编辑");
            return false;
        }
        let has_mix = suite
            .exposed
            .iter()
            .any(|p| matches!(p.key.as_str(), "mix" | "wet_mix"))
            || self.studio.project().device(owner).is_some_and(|d| {
                d.params
                    .keys()
                    .any(|k| matches!(k.as_str(), "mix" | "wet_mix"))
            });
        if origin == Some("purloom.fx-layer")
            && has_mix
            && layer.gain_node_id.is_some_and(|gid| {
                suite
                    .wires
                    .iter()
                    .any(|w| w.from.node.is_none() && w.to.node == Some(DeviceId(gid)))
                    && suite
                        .wires
                        .iter()
                        .any(|w| w.from.node == Some(DeviceId(gid)) && w.to.node.is_none())
            })
        {
            self.record_notice("这是干声层，添加串行槽会改变干湿比例。请在自由模组中编辑。");
            return false;
        }
        if origin == Some("purloom.fx-layer") && layer.effect_target.is_none() {
            self.record_notice("这条通路不是独立的并行层，请在自由模组中接入效果");
            return false;
        }
        let canonical_kind = match module_kind.trim() {
            "" | "empty" | "passthrough" => "purloom.gain",
            "purloom.peak-eq" => "purloom.peq",
            "purloom.delay" => "purloom.feedback_delay",
            other => other,
        };
        let Ok(mk) = ModuleKind::new(canonical_kind) else {
            return false;
        };
        let (Ok(k_in), Ok(k_out)) = (ParamKey::new("in"), ParamKey::new("out")) else {
            return false;
        };
        let mut params = BTreeMap::new();
        if canonical_kind == "purloom.gain" {
            if let Ok(k) = ParamKey::new("gain_db") {
                params.insert(k, CONTAINER_UNITY_GAIN_NORM);
            }
        } else if canonical_kind == "purloom.lowpass" {
            if let Ok(k) = ParamKey::new("cutoff") {
                params.insert(k, 0.62);
            }
        } else if canonical_kind == "purloom.peq" {
            if let Ok(k) = ParamKey::new("freq") {
                params.insert(k, 0.58);
            }
            if let Ok(k) = ParamKey::new("gain_db") {
                params.insert(k, 0.62);
            }
        }

        // Prefer splicing immediately BEFORE the layer's tail gain node so the per-layer
        // output gain knob always remains post-FX. Fall back to splicing after the last cell
        // for legacy containers without a direct tail gain node.
        let splice_wire = layer
            .gain_node_id
            .and_then(|gid| {
                let gain_id = DeviceId(gid);
                suite
                    .wires
                    .iter()
                    .find(|w| w.to.node == Some(gain_id) && w.to.key.as_str() == "in")
                    .cloned()
            })
            .or_else(|| {
                layer.cells.last().and_then(|tail_cell| {
                    let tail_id = DeviceId(tail_cell.node_id);
                    suite
                        .wires
                        .iter()
                        .find(|w| w.from.node == Some(tail_id) && w.from.key.as_str() == "out")
                        .cloned()
                })
            });
        let Some(splice_wire) = splice_wire else {
            self.record_notice("此层无法直接添加串行槽，请在自由模组中编辑");
            return false;
        };

        let new_id = DeviceId(self.studio.project().next_id());
        let mut cmds = vec![
            CoreCommand::AddNode {
                owner,
                kind: mk,
                module_version: 1,
                params,
                inner: None,
            },
            CoreCommand::Disconnect { id: splice_wire.id },
            CoreCommand::Connect {
                owner,
                from: splice_wire.from,
                to: End {
                    node: Some(new_id),
                    key: k_in,
                },
                amount: 1.0,
            },
            CoreCommand::Connect {
                owner,
                from: End {
                    node: Some(new_id),
                    key: k_out,
                },
                to: splice_wire.to,
                amount: splice_wire.amount,
            },
        ];
        let stage_x = 180.0 + layer.cells.len() as f32 * 150.0;
        let stage_y = 48.0 + layer_index as f32 * 96.0;
        if let Ok(pos) = NodePosition::new(stage_x, stage_y) {
            cmds.push(CoreCommand::SetNodePosition {
                owner,
                node: new_id,
                position: Some(pos),
            });
        }
        let wire_applied = self.studio.commit(CoreCommand::Batch(cmds));
        self.record_applied_message(wire_applied.message);
        if wire_applied.changed {
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            let notice = if canonical_kind == "purloom.gain" {
                format!("已在层 L{} 插入空直通槽", layer_index + 1)
            } else {
                let label = match canonical_kind {
                    "purloom.lowpass" => "单声道低通",
                    "purloom.peq" => "Peak EQ",
                    _ => "效果器",
                };
                format!("L{} 已追加 {label}", layer_index + 1)
            };
            self.record_notice(notice);
        }
        wire_applied.changed
    }

    pub fn add_container_parallel_layer(&mut self, owner_id: u64, module_kind: &str) -> bool {
        self.add_parallel_layer(owner_id, ParallelLayer::Fx(module_kind))
    }

    fn add_parallel_layer(&mut self, owner_id: u64, layer: ParallelLayer<'_>) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() || self.block_frozen_device_edit(DeviceId(owner_id)) {
            return false;
        }
        let owner = DeviceId(owner_id);
        let Some(suite) = self
            .studio
            .project()
            .device(owner)
            .and_then(|d| d.inner.as_deref())
        else {
            return false;
        };
        let Some(rack) = purloom_features::snapshot::project_suite_container(owner_id, suite)
        else {
            return false;
        };
        let existing_layers = rack.layers.len();
        match layer {
            ParallelLayer::Voice(target, _) if rack.voice_target != Some(target) => {
                self.record_notice("声部连接已变化，请在自由模组中检查");
                return false;
            }
            ParallelLayer::Fx(_) if rack.is_instrument => {
                self.record_notice("请先选择要添加的声部");
                return false;
            }
            _ => {}
        }
        let Some(commands) = parallel_layer_commands(
            owner,
            suite,
            self.studio.project().next_id(),
            layer,
            48.0 + existing_layers as f32 * 96.0,
        ) else {
            self.record_notice("无法直接添加并行层，请在自由模组中检查连接");
            return false;
        };
        let applied = self.studio.commit(CoreCommand::Batch(commands));
        self.record_applied_message(applied.message);
        if applied.changed {
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            self.record_notice(format!("已扩展并行层 L{}", existing_layers + 1));
        }
        applied.changed
    }

    fn remove_graph_node(&mut self, id: DeviceId) -> bool {
        if self
            .auto_record
            .has_pending_target(|target| target_uses_device(self.studio.project(), id, target))
        {
            self.record_notice("请先停止播放，完成本次自动化录制后再移除节点");
            return false;
        }
        self.finish_active_gesture();
        let applied = self.studio.commit(CoreCommand::RemoveNode { id });
        self.record_applied_message(applied.message);
        if applied.changed {
            self.auto_record
                .disarm_missing_targets(self.studio.project());
        }
        applied.changed
    }

    fn has_device_bindings(&self, id: DeviceId) -> bool {
        let project = self.studio.project();
        let meta = project.production();
        let targets_device = |target: &Target| target_uses_device(project, id, target);
        project.device_surface(id).is_some()
            || self.auto_record.has_pending_target(targets_device)
            || project
                .lanes()
                .values()
                .any(|lane| targets_device(&lane.target))
            || meta.curve_lanes.keys().any(targets_device)
            || meta.track_ui.values().any(|m| {
                m.active_automation_target
                    .as_ref()
                    .is_some_and(targets_device)
            })
            || self
                .param_mod_overrides
                .keys()
                .any(|(device, _)| *device == id.0)
            || self.workbench.mod_dock.slots.iter().any(|slot| {
                slot.source_device_id == id.0 || slot.targets.iter().any(|t| t.device_id == id.0)
            })
    }

    pub fn remove_container_cell(&mut self, owner_id: u64, node_id: u64) -> bool {
        if !self.studio.is_open() {
            return false;
        }
        let owner = DeviceId(owner_id);
        let id = DeviceId(node_id);
        let Some(track) = self
            .studio
            .project()
            .tracks()
            .iter()
            .find(|track| track.devices.iter().any(|d| d.id == owner))
        else {
            return false;
        };
        if self.studio.is_track_frozen(track.id) {
            self.record_notice("先解冻轨道，再移除效果");
            return false;
        }
        let Some(reconnect) = serial_reconnect(self.studio.project(), owner, id) else {
            self.record_notice("无法直接移除这个格子，请在自由模组中检查连接");
            return false;
        };
        if self.has_device_bindings(id) {
            self.record_notice("该效果已绑定自动化、调制或面板，请改用旁通");
            return false;
        }
        self.finish_active_gesture();
        let applied = self.studio.commit(CoreCommand::Batch(vec![
            CoreCommand::RemoveNode { id },
            reconnect,
        ]));
        self.record_applied_message(applied.message);
        if applied.changed {
            self.auto_record
                .disarm_missing_targets(self.studio.project());
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            self.record_notice("已移除串行效果，可撤销");
        }
        applied.changed
    }

    pub fn wrap_device_in_container(&mut self, track_id: u64, device_id: u64) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return false;
        }
        let tid = TrackId(track_id);
        let dev_id = DeviceId(device_id);
        let Some((pos, orig_dev)) = self.studio.project().track(tid).and_then(|t| {
            t.devices
                .iter()
                .enumerate()
                .find(|(_, d)| d.id == dev_id)
                .map(|(i, d)| (i, d.clone()))
        }) else {
            return false;
        };
        if self.studio.is_track_frozen(tid) || self.studio.audio().is_some_and(|s| s.playing) {
            self.record_notice("先停止播放并解冻轨道，再封装设备");
            return false;
        }
        if !orig_dev.enabled {
            self.record_notice("先启用设备，再封装");
            return false;
        }
        if !is_layer_processor(&orig_dev) {
            self.record_notice("保留原设备。请在设备链中另加 FX Layer");
            return false;
        }
        let cross_modulation = self.studio.project().track(tid).is_some_and(|t| {
            t.devices
                .iter()
                .filter_map(|d| d.inner.as_deref())
                .any(|s| {
                    s.wires.iter().any(|w| w.to.node == Some(dev_id))
                        || s.ports.iter().any(|p| {
                            p.dir == PortDir::Out
                                && p.key
                                    .as_str()
                                    .strip_prefix("mod.")
                                    .and_then(|s| s.split_once('.'))
                                    .and_then(|(id, _)| id.parse::<u64>().ok())
                                    == Some(device_id)
                        })
                })
        });
        if cross_modulation || self.has_device_bindings(dev_id) {
            self.record_notice("该设备带有自动化、调制或自定义面板，未封装");
            return false;
        }
        let Some(suite_init) = build_wrapped_fx_container_suite_init(&orig_dev) else {
            return false;
        };
        let Ok(suite_mk) = ModuleKind::new(purloom_core::SUITE_KIND) else {
            return false;
        };
        let applied = self.studio.commit(CoreCommand::Batch(vec![
            CoreCommand::RemoveDevice { id: dev_id },
            CoreCommand::AddSuiteDevice {
                track: tid,
                position: pos,
                kind: suite_mk,
                module_version: 1,
                params: BTreeMap::new(),
                inner: suite_init,
            },
        ]));
        self.record_applied_message(applied.message);
        if applied.changed {
            self.auto_record
                .disarm_missing_targets(self.studio.project());
            if let Some(&new_id) = applied.changes.created.first() {
                self.workbench.vm.selected_device_id = new_id;
            }
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            self.record_notice("已封装，L2 音量为 −∞ dB，调高即可混入");
        }
        applied.changed
    }

    fn apply_device_mod_range(
        &mut self,
        device_id: DeviceId,
        param_id: u64,
        param_key: &str,
        mod_range: Option<f32>,
        phase: ControlPhase,
    ) {
        if !self.studio.is_open() {
            return;
        }
        let key_str = if !param_key.is_empty() {
            param_key.to_owned()
        } else if let Some(k) = self.sync.param_key_for(device_id.0, param_id) {
            k.as_str().to_owned()
        } else {
            return;
        };
        let depth = mod_range
            .filter(|v| v.is_finite() && v.abs() > 1e-4)
            .map(|v| v.clamp(-1.0, 1.0));

        let resolved_leaf = ParamKey::new(&key_str)
            .ok()
            .and_then(|k| {
                self.studio.project().resolve(&Addr {
                    device: device_id,
                    key: k,
                })
            })
            .or_else(|| {
                self.studio.device_rich_spec(device_id).and_then(|spec| {
                    spec.params
                        .into_iter()
                        .find(|p| p.key == key_str)
                        .and_then(|p| {
                            ParamKey::new(&p.target_key).ok().map(|k| Addr {
                                device: p.target_device,
                                key: k,
                            })
                        })
                })
            });

        let existing_wires: Vec<purloom_core::WireId> = if let Some(leaf) = &resolved_leaf {
            self.studio
                .device_mod_routes(device_id)
                .into_iter()
                .filter(|r| r.target_device == leaf.device && r.target_key == leaf.key.as_str())
                .map(|r| r.wire_id)
                .collect()
        } else {
            Vec::new()
        };

        let tag = ActiveGesture::DeviceModRoute {
            device: device_id,
            key: key_str.clone(),
        };

        match depth {
            None => {
                self.param_mod_overrides.remove(&(device_id.0, key_str));
                if !existing_wires.is_empty() {
                    let cmd = if existing_wires.len() == 1 {
                        CoreCommand::Disconnect {
                            id: existing_wires[0],
                        }
                    } else {
                        CoreCommand::Batch(
                            existing_wires
                                .into_iter()
                                .map(|id| CoreCommand::Disconnect { id })
                                .collect(),
                        )
                    };
                    self.commit_grouped_gesture(tag, phase, cmd);
                }
            }
            Some(amount) => {
                if let Some(&wire_id) = existing_wires.first() {
                    self.param_mod_overrides.remove(&(device_id.0, key_str));
                    self.commit_grouped_gesture(
                        tag,
                        phase,
                        CoreCommand::SetWireAmount {
                            id: wire_id,
                            amount: f64::from(amount),
                        },
                    );
                    return;
                }
                if let Some(leaf) = resolved_leaf {
                    if let Some((src_node, src_key)) =
                        find_suite_modulator_source(self.studio.project(), device_id, leaf.device)
                    {
                        let cmd = CoreCommand::Connect {
                            owner: device_id,
                            from: End {
                                node: Some(src_node),
                                key: src_key,
                            },
                            to: End {
                                node: Some(leaf.device),
                                key: leaf.key,
                            },
                            amount: f64::from(amount),
                        };
                        let before_rev = self.studio.revision();
                        self.commit_grouped_gesture(tag, phase, cmd);
                        if self.studio.revision() != before_rev {
                            self.param_mod_overrides.remove(&(device_id.0, key_str));
                            return;
                        }
                    } else if self
                        .studio
                        .project()
                        .device(device_id)
                        .is_some_and(|d| d.inner.is_some())
                    {
                        if let (Ok(mod_kind), Ok(out_port)) =
                            (ModuleKind::new("purloom.lfo"), ParamKey::new("out"))
                        {
                            let new_mod_id = DeviceId(self.studio.project().next_id());
                            let cmd = CoreCommand::Batch(vec![
                                CoreCommand::AddNode {
                                    owner: device_id,
                                    kind: mod_kind,
                                    module_version: 1,
                                    params: default_modulator_params("purloom.lfo"),
                                    inner: None,
                                },
                                CoreCommand::Connect {
                                    owner: device_id,
                                    from: End {
                                        node: Some(new_mod_id),
                                        key: out_port,
                                    },
                                    to: End {
                                        node: Some(leaf.device),
                                        key: leaf.key,
                                    },
                                    amount: f64::from(amount),
                                },
                            ]);
                            let before_rev = self.studio.revision();
                            self.commit_grouped_gesture(tag, phase, cmd);
                            if self.studio.revision() != before_rev {
                                self.param_mod_overrides.remove(&(device_id.0, key_str));
                                return;
                            }
                        }
                    }
                }
                self.param_mod_overrides
                    .insert((device_id.0, key_str), amount);
            }
        }
    }

    /// Inserts a built-in factory device, leaf module, or container suite (`FX Layer`,
    /// `Instrument Layer`, `FX Selector`) onto `track_id` (or the selected/first non-Master track).
    pub(crate) fn insert_device(
        &mut self,
        kind: &str,
        track_id: Option<u64>,
        position: Option<usize>,
    ) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return false;
        }
        let Some(target) = self.resolve_target_track(track_id.map(TrackId), true) else {
            self.record_error("no target track available for device");
            return false;
        };

        if let Some(canonical_container) = normalize_container_kind(kind) {
            let Some(inner) = build_container_suite_init(canonical_container) else {
                self.record_error(format!("failed to build container template: {kind}"));
                return false;
            };
            let Ok(suite_kind) = ModuleKind::new(SUITE_KIND) else {
                return false;
            };
            let track_len = self
                .studio
                .project()
                .track(target)
                .map_or(0, |t| t.devices.len());
            let insert_pos = position.unwrap_or(track_len).min(track_len);
            let applied = self.studio.commit(CoreCommand::AddSuiteDevice {
                track: target,
                position: insert_pos,
                kind: suite_kind,
                module_version: 1,
                params: BTreeMap::new(),
                inner,
            });
            if applied.changed {
                self.workbench.vm.selected_track_id = target.0;
                if let Some(&new_id) = applied.changes.created.first() {
                    self.workbench.vm.selected_device_id = new_id;
                }
            }
            self.record_applied_message(applied.message);
            return applied.changed;
        }

        let applied = self.studio.insert_factory_device(kind, target, position);
        if applied.changed {
            self.workbench.vm.selected_track_id = target.0;
            if let Some(&new_id) = applied.changes.created.first() {
                self.workbench.vm.selected_device_id = new_id;
            }
        }
        self.record_applied_message(applied.message);
        applied.changed
    }

    pub(super) fn available_plugin_slot(&self) -> Option<u64> {
        let project = self.studio.project();
        let saved = project
            .saved_inserts()
            .values()
            .map(|insert| insert.slot_id);
        let disconnected = self
            .studio
            .disconnected_plugin_slots()
            .map(|(_, slot)| slot);
        next_plugin_slot(project.next_id(), saved.chain(disconnected), |slot| {
            self.studio.external_plugin_monitor(slot).is_some()
        })
    }

    /// Hosts an external CLAP plugin descriptor on `track_id` (or the active track) via `Studio`.
    pub(crate) fn insert_clap_plugin(
        &mut self,
        descriptor: PluginDescriptor,
        track_id: Option<u64>,
    ) -> Option<u64> {
        self.check_insert_destination().ok()?;
        self.finish_active_gesture();
        let Some(target) = self.resolve_target_track(track_id.map(TrackId), true) else {
            self.record_error("no target track available for external CLAP plugin");
            return None;
        };
        let Some(slot_id) = self.available_plugin_slot() else {
            self.record_error("没有可用的外部插件槽位。");
            return None;
        };
        let name = descriptor.name.clone();
        match self
            .studio
            .insert_external_plugin(slot_id, target, descriptor)
        {
            Ok(_fence) => {
                self.workbench.vm.selected_track_id = target.0;
                self.record_temporary_insert(&name);
                Some(slot_id)
            }
            Err(err) => {
                self.record_error(format!("CLAP plugin load failed ({name}): {err}"));
                None
            }
        }
    }

    /// Scans a `.clap` path (or default CLAP search paths) for `uid_or_path` and loads it onto
    /// `track_id` when found.
    pub(crate) fn insert_clap_plugin_by_id(
        &mut self,
        uid_or_path: &str,
        track_id: Option<u64>,
    ) -> Option<u64> {
        self.check_insert_destination().ok()?;
        let trimmed = uid_or_path.trim();
        if trimmed.is_empty() {
            self.record_error("empty CLAP plugin identifier");
            return None;
        }
        let candidate = Path::new(trimmed);
        let by_path = candidate.exists();
        let search_paths = if by_path {
            vec![candidate.to_path_buf()]
        } else {
            purloom_plugin_host::default_clap_search_paths()
        };
        let found = self.studio.scan_external_plugins(&search_paths);
        let Some(desc) = manual_plugin(&found, trimmed, by_path).cloned() else {
            self.record_error(format!(
                "无法唯一匹配外部插件，请指定确切的插件 ID 或文件路径：{trimmed}"
            ));
            return None;
        };
        self.insert_clap_plugin(desc, track_id)
    }

    /// Inserts a browser sample/asset/MIDI clip onto a track (optionally creating a track) or
    /// binds a dropped sample directly into a `purloom.sampler` slot on the device dock.
    pub(crate) fn insert_sample_as_track_or_clip(
        &mut self,
        item_id: u64,
        track_override: Option<TrackId>,
        tick_override: Option<Tick>,
        on_device_dock: bool,
        create_track_if_missing: bool,
    ) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return false;
        }
        let catalog_target = self.sync.browser_catalog_target(item_id).cloned();
        let browser_target = self.sync.browser_target(item_id).cloned();
        let item_name = self
            .workbench
            .vm
            .browser_items
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| i.name.clone())
            .unwrap_or_default();

        if on_device_dock {
            let resolved_asset = match (&catalog_target, &browser_target) {
                (Some(CatalogEntryId::ProjectAsset(aid)), _) | (_, Some(BrowserId::Asset(aid))) => {
                    Some(*aid)
                }
                (Some(CatalogEntryId::SampleFile(path)), _) => {
                    asset_id_for_sample_path(self.studio.project(), self.studio.folder(), path)
                }
                _ => None,
            };
            if let Some(aid) = resolved_asset {
                let Some(track) = self.resolve_target_track(track_override, false) else {
                    self.record_error("no track available for Sampler device");
                    return false;
                };
                let Some(sampler_id) = self.ensure_sampler_on_track(track) else {
                    return false;
                };
                let Ok(slot) = ParamKey::new(SAMPLE_SLOT) else {
                    return false;
                };
                let applied = self.studio.commit(CoreCommand::SetDeviceAsset {
                    id: sampler_id,
                    slot,
                    asset: Some(aid),
                });
                if applied.changed {
                    self.workbench.vm.selected_track_id = track.0;
                    self.workbench.vm.selected_device_id = sampler_id.0;
                }
                self.record_applied_message(applied.message);
                return applied.changed;
            }
            if let Some(CatalogEntryId::SampleFile(path)) = catalog_target {
                let Some(track) = self.resolve_target_track(track_override, false) else {
                    self.record_error("no track available for Sampler device");
                    return false;
                };
                let Some(sampler_id) = self.ensure_sampler_on_track(track) else {
                    return false;
                };
                let Ok(slot) = ParamKey::new(SAMPLE_SLOT) else {
                    return false;
                };
                let gen = self.studio.generation();
                match self.studio.begin_device_asset_import(gen, sampler_id, slot) {
                    Ok(selection) => {
                        let applied = self.studio.import_device_asset(selection, path);
                        self.workbench.vm.selected_track_id = track.0;
                        self.workbench.vm.selected_device_id = sampler_id.0;
                        self.record_applied_message(applied.message);
                        return true;
                    }
                    Err(err) => {
                        self.record_error(err);
                        return false;
                    }
                }
            }
        }

        let explicit_track = track_override
            .and_then(|tid| self.studio.project().track(tid))
            .filter(|t| t.kind != TrackKind::Master)
            .map(|t| t.id);
        let track = if let Some(tid) = explicit_track {
            tid
        } else if create_track_if_missing {
            let vm_kind = match &catalog_target {
                Some(CatalogEntryId::MidiFile(_)) => TrackKindVm::Midi,
                _ => TrackKindVm::Audio,
            };
            let track_name =
                unique_named_track(self.studio.project().tracks(), &item_name, vm_kind);
            let created =
                self.studio
                    .add_track_with_kind(track_name, TrackKind::AudioOrInstrument, None);
            if !created.changed {
                self.record_applied_message(created.message);
                return false;
            }
            let Some(&new_tid) = created.changes.created.first() else {
                return false;
            };
            let tid = TrackId(new_tid);
            self.workbench.vm.selected_track_id = tid.0;
            self.studio.select_v2_track(tid);
            tid
        } else if let Some(tid) = self.resolve_target_track(None, false) {
            tid
        } else {
            let track_name = unique_track_name(self.studio.project().tracks(), TrackKindVm::Audio);
            let created =
                self.studio
                    .add_track_with_kind(track_name, TrackKind::AudioOrInstrument, None);
            let Some(&new_tid) = created.changes.created.first() else {
                self.record_applied_message(created.message);
                return false;
            };
            TrackId(new_tid)
        };

        let at = tick_override.unwrap_or_else(|| self.studio.playhead_tick());
        let applied = match catalog_target {
            Some(CatalogEntryId::ProjectAsset(aid)) => {
                self.studio
                    .insert_catalog_entry(&CatalogEntryId::ProjectAsset(aid), track, at)
            }
            Some(CatalogEntryId::SampleFile(path)) => {
                if let Some(aid) =
                    asset_id_for_sample_path(self.studio.project(), self.studio.folder(), &path)
                {
                    self.studio
                        .insert_catalog_entry(&CatalogEntryId::ProjectAsset(aid), track, at)
                } else {
                    self.studio
                        .insert_catalog_entry(&CatalogEntryId::SampleFile(path), track, at)
                }
            }
            Some(CatalogEntryId::MidiFile(path)) => {
                self.studio
                    .insert_catalog_entry(&CatalogEntryId::MidiFile(path), track, at)
            }
            Some(other) => self.studio.insert_catalog_entry(&other, track, at),
            None => match browser_target {
                Some(bid) => self.studio.insert_browser_entry(&bid, track, at),
                None => return false,
            },
        };

        if applied.changed {
            self.workbench.vm.selected_track_id = track.0;
            if let Some(&new_id) = applied.changes.created.first() {
                if self.studio.project().device(DeviceId(new_id)).is_some() {
                    self.workbench.vm.selected_device_id = new_id;
                } else if self.studio.project().clips().contains_key(&ClipId(new_id))
                    || self.studio.project().note_clip(ClipId(new_id)).is_some()
                {
                    self.workbench.vm.selected_clip_id = new_id;
                }
            }
        }
        let ok = applied.message.is_none();
        self.record_applied_message(applied.message);
        ok
    }

    /// Starts isolated Cue Bus audition for a browser clip, project asset, WAV file, or preset.
    pub(crate) fn audition_start(&mut self, item_id: u64) -> bool {
        self.browser_preview_request = if self.start_preview_for_entry(item_id) {
            self.studio.preview_request()
        } else {
            None
        };
        if self.browser_preview_request.is_some() {
            self.workbench.confirm_browser_audition(item_id);
            true
        } else {
            self.workbench.clear_browser_audition();
            false
        }
    }

    fn start_preview_for_entry(&mut self, item_id: u64) -> bool {
        if !self.studio.is_open() {
            return false;
        }
        self.studio.stop_all_cue_audition();

        if let Some(&cid) = self.sync.browser_clip_targets.get(&item_id) {
            if let Some(clip) = self.studio.project().clips().get(&ClipId(cid)) {
                let asset = clip.asset;
                let applied = self.studio.preview_asset(asset);
                if let Some(msg) = applied.message {
                    self.record_error(msg);
                    return false;
                }
                return true;
            }
            return false;
        }

        if let Some(cat_id) = self.sync.browser_catalog_target(item_id).cloned() {
            match cat_id {
                CatalogEntryId::ProjectAsset(aid) => {
                    let applied = self.studio.preview_asset(aid);
                    if let Some(msg) = applied.message {
                        self.record_error(msg);
                        return false;
                    }
                    return true;
                }
                CatalogEntryId::SampleFile(path) => {
                    let applied = self.studio.preview_file(&path);
                    if let Some(msg) = applied.message {
                        self.record_error(msg);
                        return false;
                    }
                    return true;
                }
                CatalogEntryId::FactoryPreset {
                    device_kind,
                    preset_name,
                } if purloom_features::snapshot::browser_preset_has_preview(&format!(
                    "preset:{device_kind}:{preset_name}"
                )) =>
                {
                    return match self.studio.preview_synth_preset(&preset_name) {
                        Ok(request) => self.studio.preview_request() == Some(request),
                        Err(message) => {
                            self.record_error(message);
                            false
                        }
                    };
                }
                CatalogEntryId::FactoryPreset { .. } | CatalogEntryId::UserPreset { .. } => {
                    self.record_notice("该预设还不能单独试听。双击可加载到轨道。");
                    return false;
                }
                _ => return false,
            }
        }

        if let Some(BrowserId::Asset(aid)) = self.sync.browser_target(item_id).cloned() {
            let applied = self.studio.preview_asset(aid);
            if let Some(msg) = applied.message {
                self.record_error(msg);
                return false;
            }
            return true;
        }
        false
    }

    /// Stops any active Cue Bus sample or suggestion audition without touching main transport.
    pub(crate) fn audition_stop(&mut self) {
        self.browser_preview_request = None;
        self.workbench.clear_browser_audition();
        self.studio.stop_all_cue_audition();
    }

    /// Adds (if missing) a modulator node inside a suite device and wires it to `target_param_key`
    /// with modulation depth `depth` in a single atomic undoable command.
    pub(crate) fn assign_modulator(
        &mut self,
        device_id: DeviceId,
        mod_kind: &str,
        target_param_key: Option<&str>,
        depth: f32,
    ) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() || !depth.is_finite() {
            return false;
        }
        let Some(dev) = self.studio.project().device(device_id) else {
            self.record_error(format!("device {} not found", device_id.0));
            return false;
        };
        if dev.inner.is_none() {
            self.record_error("modulator slots require a suite device");
            return false;
        }

        let target_addr = target_param_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .and_then(|k| resolve_device_param_target(&self.studio, device_id, k))
            .or_else(|| default_modulatable_target(&self.studio, device_id));
        let Some(target) = target_addr else {
            self.record_error("no modulatable parameter found on target device");
            return false;
        };

        let clamped = depth.clamp(-1.0, 1.0);
        let (canonical_mod, default_port) = normalize_modulator_kind(mod_kind);

        if let Some((src_node, src_key)) = find_suite_modulator_of_kind(
            self.studio.project(),
            device_id,
            target.device,
            canonical_mod,
        ) {
            if let Some(existing) = self
                .studio
                .device_mod_routes(device_id)
                .into_iter()
                .find(|r| {
                    r.source_device == src_node
                        && r.target_device == target.device
                        && r.target_key == target.key.as_str()
                })
            {
                let applied = self
                    .studio
                    .set_mod_route_amount(existing.wire_id, f64::from(clamped));
                self.record_applied_message(applied.message);
                return applied.changed || (existing.amount as f32 - clamped).abs() < 1e-4;
            }
            let applied = self.studio.add_mod_route(
                device_id,
                src_node,
                src_key.as_str(),
                target.device,
                target.key.as_str(),
                f64::from(clamped),
            );
            self.record_applied_message(applied.message);
            return applied.changed;
        }

        let Ok(mod_module_kind) = ModuleKind::new(canonical_mod) else {
            return false;
        };
        let Ok(out_port) = ParamKey::new(default_port) else {
            return false;
        };
        let new_mod_id = DeviceId(self.studio.project().next_id());
        let applied = self.studio.commit(CoreCommand::Batch(vec![
            CoreCommand::AddNode {
                owner: device_id,
                kind: mod_module_kind,
                module_version: 1,
                params: default_modulator_params(canonical_mod),
                inner: None,
            },
            CoreCommand::Connect {
                owner: device_id,
                from: End {
                    node: Some(new_mod_id),
                    key: out_port,
                },
                to: End {
                    node: Some(target.device),
                    key: target.key,
                },
                amount: f64::from(clamped),
            },
        ]));
        self.record_applied_message(applied.message);
        applied.changed
    }

    /// Removes modulation route(s) either by explicit `wire_id` or by target parameter key.
    pub(crate) fn clear_modulator_route(
        &mut self,
        device_id: DeviceId,
        wire_id: Option<u64>,
        param_key: Option<&str>,
    ) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return false;
        }
        if let Some(wid) = wire_id {
            let applied = self.studio.remove_mod_route(WireId(wid));
            self.record_applied_message(applied.message);
            return applied.changed;
        }
        let Some(key_raw) = param_key.map(str::trim).filter(|k| !k.is_empty()) else {
            return false;
        };
        self.param_mod_overrides
            .remove(&(device_id.0, key_raw.to_owned()));
        let resolved = resolve_device_param_target(&self.studio, device_id, key_raw);
        let wire_ids: Vec<WireId> = self
            .studio
            .device_mod_routes(device_id)
            .into_iter()
            .filter(|r| match &resolved {
                Some(addr) => r.target_device == addr.device && r.target_key == addr.key.as_str(),
                None => r.target_key == key_raw,
            })
            .map(|r| r.wire_id)
            .collect();
        if wire_ids.is_empty() {
            return false;
        }
        let cmd = if wire_ids.len() == 1 {
            CoreCommand::Disconnect { id: wire_ids[0] }
        } else {
            CoreCommand::Batch(
                wire_ids
                    .into_iter()
                    .map(|id| CoreCommand::Disconnect { id })
                    .collect(),
            )
        };
        let applied = self.studio.commit(cmd);
        self.record_applied_message(applied.message);
        applied.changed
    }

    /// Removes an internal modulator node slot and any attached modulation wires from a suite device.
    pub(crate) fn remove_modulator_slot(
        &mut self,
        device_id: DeviceId,
        mod_node_id: DeviceId,
    ) -> bool {
        if !self.studio.is_open() {
            return false;
        }
        let belongs = self
            .studio
            .project()
            .device(device_id)
            .and_then(|d| d.inner.as_deref())
            .is_some_and(|s| s.nodes.iter().any(|n| n.id == mod_node_id));
        belongs && self.remove_graph_node(mod_node_id)
    }

    /// Updates modulation depth on an existing route (`wire_id`) or parameter (`param_key`).
    pub(crate) fn set_modulator_depth(
        &mut self,
        device_id: DeviceId,
        wire_id: Option<u64>,
        param_key: &str,
        depth: f32,
        phase: ControlPhase,
    ) -> bool {
        if !self.studio.is_open() || !depth.is_finite() {
            return false;
        }
        let clamped = depth.clamp(-1.0, 1.0);
        if let Some(wid) = wire_id {
            let tag = ActiveGesture::DeviceModRoute {
                device: device_id,
                key: param_key.to_owned(),
            };
            let cmd = if clamped.abs() <= 1e-4 {
                CoreCommand::Disconnect { id: WireId(wid) }
            } else {
                CoreCommand::SetWireAmount {
                    id: WireId(wid),
                    amount: f64::from(clamped),
                }
            };
            let before_rev = self.studio.revision();
            self.commit_grouped_gesture(tag, phase, cmd);
            return self.studio.revision() != before_rev || clamped.abs() > 1e-4;
        }
        let range = (clamped.abs() > 1e-4).then_some(clamped);
        let before_rev = self.studio.revision();
        self.apply_device_mod_range(device_id, 0, param_key, range, phase);
        self.studio.revision() != before_rev
            || self
                .param_mod_overrides
                .contains_key(&(device_id.0, param_key.to_owned()))
    }

    /// Configures a track's sidechain source (`None` clears sidechain; rejects self-sidechain).
    pub(crate) fn set_sidechain_source(&mut self, track_id: u64, source: Option<TrackId>) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            return false;
        }
        let tid = TrackId(track_id);
        if self.studio.project().track(tid).is_none() {
            self.record_error(format!("track {track_id} not found"));
            return false;
        }
        if source == Some(tid) {
            self.record_error("track cannot sidechain from itself");
            return false;
        }
        let mut io = self.studio.track_io(tid);
        if io.sidechain_source == source {
            return true;
        }
        io.sidechain_source = source;
        let applied = self.studio.set_track_io(tid, io);
        let ok = applied.message.is_none();
        self.record_applied_message(applied.message);
        ok
    }

    /// Resolves a sidechain source track by display name (or `"None"` / `"无"`) and applies it.
    pub(crate) fn set_sidechain_source_by_label(&mut self, track_id: u64, label: &str) -> bool {
        let trimmed = label.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty()
            || lower == "none"
            || lower == "no sidechain"
            || trimmed == "无"
            || trimmed == "无侧链"
        {
            return self.set_sidechain_source(track_id, None);
        }
        let tid = TrackId(track_id);
        let found = self
            .studio
            .project()
            .tracks()
            .iter()
            .find(|t| t.kind != TrackKind::Master && t.name.eq_ignore_ascii_case(trimmed))
            .or_else(|| {
                trimmed
                    .parse::<u64>()
                    .ok()
                    .and_then(|id| self.studio.project().track(TrackId(id)))
                    .filter(|t| t.kind != TrackKind::Master)
            })
            .map(|t| t.id);
        match found {
            Some(src) if src == tid => self.set_sidechain_source(track_id, Some(tid)),
            Some(src) => self.set_sidechain_source(track_id, Some(src)),
            None => {
                self.record_error(format!("unknown sidechain source track: {trimmed}"));
                false
            }
        }
    }

    fn resolve_target_track(
        &self,
        track_override: Option<TrackId>,
        allow_master: bool,
    ) -> Option<TrackId> {
        let accepts = |t: &purloom_core::Track| allow_master || t.kind != TrackKind::Master;
        track_override
            .filter(|tid| tid.0 != 0)
            .and_then(|tid| self.studio.project().track(tid))
            .filter(|t| accepts(t))
            .map(|t| t.id)
            .or_else(|| {
                self.studio
                    .project()
                    .track(TrackId(self.workbench.vm.selected_track_id))
                    .filter(|t| t.kind != TrackKind::Master || allow_master)
                    .map(|t| t.id)
            })
            .or_else(|| {
                self.studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|t| t.kind != TrackKind::Master)
                    .map(|t| t.id)
            })
    }

    fn ensure_sampler_on_track(&mut self, track: TrackId) -> Option<DeviceId> {
        if let Some(sel) = self
            .studio
            .project()
            .device(DeviceId(self.workbench.vm.selected_device_id))
        {
            if sel.inner.is_none()
                && sel.kind.as_str() == SAMPLER_KIND
                && self.studio.project().owner_track(sel.id) == Some(track)
            {
                return Some(sel.id);
            }
        }
        if let Some(existing) = self.studio.project().track(track).and_then(|t| {
            t.devices
                .iter()
                .find(|d| d.inner.is_none() && d.kind.as_str() == SAMPLER_KIND)
        }) {
            return Some(existing.id);
        }
        let applied = self.studio.insert_factory_device(SAMPLER_KIND, track, None);
        if applied.changed {
            if let Some(&new_id) = applied.changes.created.first() {
                self.workbench.vm.selected_device_id = new_id;
                return Some(DeviceId(new_id));
            }
        }
        self.record_applied_message(applied.message);
        None
    }

    fn insert_browser_item(
        &mut self,
        item_id: u64,
        track_override: Option<TrackId>,
        tick_override: Option<Tick>,
        allow_clip_select: bool,
    ) {
        self.finish_active_gesture();
        if allow_clip_select {
            if let Some(&cid) = self.sync.browser_clip_targets.get(&item_id) {
                self.select_clip_in_app(cid);
                let _ = self.audition_start(item_id);
                return;
            }
        }

        if let Some(entry_key) = self
            .workbench
            .vm
            .browser_items
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| i.entry_key.clone())
        {
            if let Some(plugin_id) = entry_key.strip_prefix("plugin:") {
                let _ = self.insert_clap_plugin_by_id(plugin_id, track_override.map(|t| t.0));
                return;
            }
        }

        let catalog_target = self.sync.browser_catalog_target(item_id).cloned();
        if let Some(CatalogEntryId::ProjectFile(ref path)) = catalog_target {
            let folder = if path.is_dir() {
                path.clone()
            } else {
                path.parent().unwrap_or(path).to_path_buf()
            };
            self.apply_action(&V2Action::OpenProject {
                folder: Some(folder),
            });
            return;
        }

        let is_media = matches!(
            catalog_target,
            Some(
                CatalogEntryId::ProjectAsset(_)
                    | CatalogEntryId::SampleFile(_)
                    | CatalogEntryId::MidiFile(_)
            )
        ) || matches!(self.sync.browser_target(item_id), Some(BrowserId::Asset(_)));
        if is_media {
            let create_new =
                !allow_clip_select && track_override.is_none() && tick_override.is_none();
            let _ = self.insert_sample_as_track_or_clip(
                item_id,
                track_override,
                tick_override,
                false,
                create_new,
            );
            return;
        }

        let Some(track) = self.resolve_target_track(track_override, false) else {
            self.record_error("no target track available for browser item");
            return;
        };
        let at = tick_override.unwrap_or_else(|| self.studio.playhead_tick());

        let applied = if let Some(cat_id) = catalog_target {
            if let CatalogEntryId::FactoryDevice { ref kind, .. } = cat_id {
                if normalize_container_kind(kind).is_some() {
                    let _ = self.insert_device(kind, Some(track.0), None);
                    return;
                }
            }
            self.studio.insert_catalog_entry(&cat_id, track, at)
        } else if let Some(browser_id) = self.sync.browser_target(item_id).cloned() {
            self.studio.insert_browser_entry(&browser_id, track, at)
        } else {
            return;
        };

        if applied.changed {
            self.workbench.vm.selected_track_id = track.0;
            if let Some(&new_id) = applied.changes.created.first() {
                if self.studio.project().device(DeviceId(new_id)).is_some() {
                    self.workbench.vm.selected_device_id = new_id;
                } else if self.studio.project().clips().contains_key(&ClipId(new_id))
                    || self.studio.project().note_clip(ClipId(new_id)).is_some()
                {
                    self.workbench.vm.selected_clip_id = new_id;
                }
            }
        }
        self.record_applied_message(applied.message);
    }
}

fn next_plugin_slot(
    start: u64,
    reserved: impl IntoIterator<Item = u64>,
    mut hosted: impl FnMut(u64) -> bool,
) -> Option<u64> {
    let reserved: HashSet<_> = reserved.into_iter().collect();
    let mut slot = start.max(1);
    while reserved.contains(&slot) || hosted(slot) {
        slot = slot.checked_add(1)?;
    }
    Some(slot)
}

fn manual_plugin<'a>(
    found: &'a [PluginDescriptor],
    id: &str,
    by_path: bool,
) -> Option<&'a PluginDescriptor> {
    let mut matches = found.iter().filter(|desc| {
        if by_path {
            desc.path.as_os_str() == Path::new(id).as_os_str()
        } else {
            desc.stable_id == id
        }
    });
    let desc = matches.next()?;
    if matches.next().is_some() || desc.stable_id.trim().is_empty() {
        return None;
    }
    if desc.format == purloom_engine::PluginFormat::Vst3
        && found.iter().any(|other| {
            other.path == desc.path
                && other.stable_id != desc.stable_id
                && other.name == desc.stable_id
        })
    {
        return None;
    }
    Some(desc)
}

fn db_to_linear_gain(db: f32) -> f32 {
    if db <= -59.5 {
        0.0
    } else {
        10.0_f32.powf(db / 20.0).clamp(0.0, purloom_core::MAX_GAIN)
    }
}

fn unique_track_name(tracks: &[purloom_core::Track], kind: TrackKindVm) -> String {
    let prefix = match kind {
        TrackKindVm::Midi => "MIDI",
        TrackKindVm::Audio => "Audio",
        TrackKindVm::AudioOrInstrument => "Hybrid",
        TrackKindVm::Group => "Group",
        TrackKindVm::Return => "Return",
        TrackKindVm::Master => "Master",
    };
    let used: HashSet<&str> = tracks.iter().map(|t| t.name.as_str()).collect();
    if kind == TrackKindVm::Master && !used.contains(prefix) {
        return prefix.to_owned();
    }
    (1_u64..)
        .map(|n| format!("{prefix} {n}"))
        .find(|cand| !used.contains(cand.as_str()))
        .unwrap_or_else(|| prefix.to_owned())
}

fn parse_track_input_source(
    project: &purloom_core::Project,
    track_id: TrackId,
    label: &str,
) -> TrackInputSource {
    let trimmed = label.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty() || trimmed.contains("无输入") || lower == "none" || lower == "no input"
    {
        return TrackInputSource::None;
    }
    if trimmed.contains("立体声") || lower.contains("stereo") || lower.contains("in 1") {
        return TrackInputSource::StereoAudio { pair: 0 };
    }
    if trimmed.contains("单声道") || lower.contains("mono") {
        return TrackInputSource::MonoAudio { channel: 0 };
    }
    if lower.contains("midi") {
        let ch = trimmed
            .split(|c: char| !c.is_ascii_digit())
            .find_map(|tok| tok.parse::<u8>().ok())
            .filter(|&c| (1..=16).contains(&c));
        return TrackInputSource::AllMidi { channel: ch };
    }
    if let Some(src) = project
        .tracks()
        .iter()
        .find(|t| t.id != track_id && t.name.eq_ignore_ascii_case(trimmed))
    {
        return TrackInputSource::TrackOutput { track: src.id };
    }
    TrackInputSource::None
}

fn parse_track_output_dest(
    project: &purloom_core::Project,
    track_id: TrackId,
    label: &str,
) -> TrackOutputDest {
    let trimmed = label.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty() || lower == "parent" || lower == "parent / master" {
        return TrackOutputDest::ParentOrMaster;
    }
    if lower == "master" || trimmed == "主轨" {
        return TrackOutputDest::Master;
    }
    if trimmed.contains("无输出") || lower == "none" || lower == "no output" {
        return TrackOutputDest::None;
    }
    if trimmed.contains("输出") || lower.contains("ext") || lower.contains("out 1") {
        return TrackOutputDest::HardwareStereo { pair: 0 };
    }
    if let Some(dst) = project
        .tracks()
        .iter()
        .find(|t| t.id != track_id && t.name.eq_ignore_ascii_case(trimmed))
    {
        return TrackOutputDest::Track(dst.id);
    }
    TrackOutputDest::ParentOrMaster
}

fn find_suite_modulator_source(
    project: &Project,
    suite_id: DeviceId,
    target_node: DeviceId,
) -> Option<(DeviceId, ParamKey)> {
    let suite = project.device(suite_id)?.inner.as_deref()?;
    let reg = crate::device_params::registry();
    for node in &suite.nodes {
        if node.id == target_node {
            continue;
        }
        if let Some(module) = reg.module(node.kind.as_str(), node.module_version) {
            if let Some(port) = module.description.ports.iter().find(|p| {
                p.dir == purloom_devices::Dir::Out && p.domain == purloom_devices::Domain::Control
            }) {
                if let Ok(key) = ParamKey::new(port.id.as_str()) {
                    return Some((node.id, key));
                }
            }
        }
    }
    None
}

fn find_suite_modulator_of_kind(
    project: &Project,
    suite_id: DeviceId,
    target_node: DeviceId,
    canonical_mod_kind: &str,
) -> Option<(DeviceId, ParamKey)> {
    let suite = project.device(suite_id)?.inner.as_deref()?;
    let reg = crate::device_params::registry();
    for node in &suite.nodes {
        if node.id == target_node || node.kind.as_str() != canonical_mod_kind {
            continue;
        }
        if let Some(module) = reg.module(node.kind.as_str(), node.module_version) {
            if let Some(port) = module.description.ports.iter().find(|p| {
                p.dir == purloom_devices::Dir::Out && p.domain == purloom_devices::Domain::Control
            }) {
                if let Ok(key) = ParamKey::new(port.id.as_str()) {
                    return Some((node.id, key));
                }
            }
        }
    }
    None
}

fn unique_named_track(
    tracks: &[purloom_core::Track],
    preferred: &str,
    fallback_kind: TrackKindVm,
) -> String {
    let trimmed = preferred.trim();
    let used: HashSet<&str> = tracks.iter().map(|t| t.name.as_str()).collect();
    if !trimmed.is_empty() && purloom_core::validate_track_name(trimmed).is_ok() {
        if !used.contains(trimmed) {
            return trimmed.to_owned();
        }
        if let Some(cand) = (2_u64..)
            .map(|n| format!("{trimmed} {n}"))
            .find(|c| purloom_core::validate_track_name(c).is_ok() && !used.contains(c.as_str()))
        {
            return cand;
        }
    }
    unique_track_name(tracks, fallback_kind)
}

fn asset_id_for_sample_path(
    project: &Project,
    folder: Option<&Path>,
    path: &Path,
) -> Option<AssetId> {
    let root = folder?;
    let needle = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    for asset in project.assets().values() {
        let full = root.join(&asset.rel_path);
        let canon = std::fs::canonicalize(&full).unwrap_or(full);
        if canon == needle {
            return Some(asset.id);
        }
    }
    None
}

fn resolve_device_param_target(
    studio: &crate::studio::Studio,
    device_id: DeviceId,
    key_str: &str,
) -> Option<Addr> {
    ParamKey::new(key_str)
        .ok()
        .and_then(|k| {
            studio.project().resolve(&Addr {
                device: device_id,
                key: k,
            })
        })
        .or_else(|| {
            studio.device_rich_spec(device_id).and_then(|spec| {
                spec.params
                    .into_iter()
                    .find(|p| p.key == key_str || p.target_key == key_str)
                    .and_then(|p| {
                        ParamKey::new(&p.target_key).ok().map(|k| Addr {
                            device: p.target_device,
                            key: k,
                        })
                    })
            })
        })
}

fn default_modulatable_target(studio: &crate::studio::Studio, device_id: DeviceId) -> Option<Addr> {
    let spec = studio.device_rich_spec(device_id)?;
    let chosen = spec
        .params
        .iter()
        .find(|p| p.modulatable && matches!(p.key.as_str(), "cutoff" | "freq" | "mix" | "gain_db"))
        .or_else(|| spec.params.iter().find(|p| p.modulatable))
        .or_else(|| spec.params.first())?;
    ParamKey::new(&chosen.target_key).ok().map(|k| Addr {
        device: chosen.target_device,
        key: k,
    })
}

fn normalize_modulator_kind(kind: &str) -> (&'static str, &'static str) {
    match kind.trim().to_ascii_lowercase().as_str() {
        "adsr" | "purloom.adsr" | "env" | "envelope" => ("purloom.adsr", "env"),
        "random" | "purloom.random" => ("purloom.random", "out"),
        "step" | "purloom.step" => ("purloom.step", "out"),
        "macro" | "purloom.macro" => ("purloom.macro", "out"),
        "follower" | "purloom.follower" => ("purloom.follower", "out"),
        _ => ("purloom.lfo", "out"),
    }
}

fn default_modulator_params(canonical_kind: &str) -> BTreeMap<ParamKey, f64> {
    let mut params = BTreeMap::new();
    match canonical_kind {
        "purloom.lfo" => {
            if let Ok(k) = ParamKey::new("rate") {
                params.insert(k, 0.45);
            }
        }
        "purloom.adsr" => {
            for (name, val) in [
                ("attack", 0.05),
                ("decay", 0.40),
                ("sustain", 0.70),
                ("release", 0.35),
            ] {
                if let Ok(k) = ParamKey::new(name) {
                    params.insert(k, val);
                }
            }
        }
        _ => {}
    }
    params
}

fn normalize_container_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "fx layer" | "fx-layer" | "fx_layer" | "purloom.fx-layer" => Some("purloom.fx-layer"),
        "instrument layer"
        | "instrument-layer"
        | "instrument_layer"
        | "purloom.instrument-layer" => Some("purloom.instrument-layer"),
        "fx selector" | "fx-selector" | "fx_selector" | "purloom.fx-selector" => {
            Some("purloom.fx-selector")
        }
        _ => None,
    }
}

const CONTAINER_UNITY_GAIN_NORM: f64 = 120.0 / 144.0;

fn target_uses_device(project: &Project, id: DeviceId, target: &Target) -> bool {
    let Target::Param(addr) = target else {
        return false;
    };
    let leaf = project
        .resolve(addr)
        .map_or(addr.device, |leaf| leaf.device);
    addr.device == id
        || leaf == id
        || project
            .device(id)
            .and_then(|device| device.inner.as_deref())
            .is_some_and(|suite| suite_contains_node(suite, leaf))
}

fn suite_contains_node(suite: &Suite, target: DeviceId) -> bool {
    suite.nodes.iter().any(|n| {
        n.id == target
            || n.inner
                .as_deref()
                .is_some_and(|inner| suite_contains_node(inner, target))
    })
}

fn project_contains_suite_node(project: &purloom_core::Project, target: DeviceId) -> bool {
    project.tracks().iter().any(|t| {
        t.devices.iter().any(|d| {
            d.inner
                .as_deref()
                .is_some_and(|s| suite_contains_node(s, target))
        })
    })
}

enum ParallelLayer<'a> {
    Fx(&'a str),
    Voice(
        purloom_features::snapshot::InstrumentVoiceTarget,
        purloom_widgets::OscWave,
    ),
}

fn parallel_layer_commands(
    owner: DeviceId,
    suite: &Suite,
    next_id: u64,
    layer: ParallelLayer<'_>,
    layer_y: f32,
) -> Option<Vec<CoreCommand>> {
    let leaf = |kind: &str, params| {
        Some(CoreCommand::AddNode {
            owner,
            kind: ModuleKind::new(kind).ok()?,
            module_version: 1,
            params,
            inner: None,
        })
    };
    let wire = |from, output: &str, to, input: &str| {
        Some(CoreCommand::Connect {
            owner,
            from: End {
                node: from,
                key: ParamKey::new(output).ok()?,
            },
            to: End {
                node: to,
                key: ParamKey::new(input).ok()?,
            },
            amount: 1.0,
        })
    };
    let place = |node, x, y| {
        Some(CoreCommand::SetNodePosition {
            owner,
            node,
            position: Some(NodePosition::new(x, y).ok()?),
        })
    };
    let gain = leaf(
        "purloom.gain",
        BTreeMap::from([(ParamKey::new("gain_db").ok()?, CONTAINER_UNITY_GAIN_NORM)]),
    )?;
    let first = DeviceId(next_id);
    let module_kind = match layer {
        ParallelLayer::Fx(kind) => kind,
        ParallelLayer::Voice(target, wave) => {
            use purloom_widgets::OscWave;
            let previous = suite.wires.iter().find(|w| w.id.0 == target.feed_wire_id)?;
            let note = DeviceId(target.note_id);
            let shape = match wave {
                OscWave::Sine => 0.0,
                OscWave::Saw => 1.0 / 3.0,
                OscWave::Square => 2.0 / 3.0,
                OscWave::Triangle => 1.0,
            };
            let gain_id = DeviceId(next_id.checked_add(1)?);
            let math_id = DeviceId(next_id.checked_add(2)?);
            return Some(vec![
                leaf(
                    "purloom.osc",
                    BTreeMap::from([(ParamKey::new("wave").ok()?, shape)]),
                )?,
                gain,
                leaf(
                    "purloom.audio-math",
                    BTreeMap::from([(ParamKey::new("op").ok()?, 0.0)]),
                )?,
                CoreCommand::Disconnect { id: previous.id },
                wire(Some(note), "pitch", Some(first), "pitch")?,
                wire(Some(first), "out", Some(gain_id), "in")?,
                CoreCommand::Connect {
                    owner,
                    from: previous.from.clone(),
                    to: End {
                        node: Some(math_id),
                        key: ParamKey::new("a").ok()?,
                    },
                    amount: previous.amount,
                },
                wire(Some(gain_id), "out", Some(math_id), "b")?,
                CoreCommand::Connect {
                    owner,
                    from: End {
                        node: Some(math_id),
                        key: ParamKey::new("out").ok()?,
                    },
                    to: previous.to.clone(),
                    amount: 1.0,
                },
                place(first, 180.0, layer_y)?,
                place(gain_id, 340.0, layer_y)?,
                place(math_id, 480.0, layer_y * 0.5)?,
            ]);
        }
    };
    let kind = module_kind.trim();
    let mut commands = vec![gain];
    if kind.is_empty()
        || kind.eq_ignore_ascii_case("empty")
        || kind.eq_ignore_ascii_case("passthrough")
        || kind == "purloom.gain"
    {
        commands.push(wire(None, "audio_in", Some(first), "in")?);
        commands.push(place(first, 320.0, layer_y)?);
    } else {
        let kind = match kind {
            "purloom.peak-eq" => "purloom.peq",
            "purloom.delay" => "purloom.feedback_delay",
            other => other,
        };
        let effect = DeviceId(next_id.checked_add(1)?);
        commands.push(leaf(kind, BTreeMap::new())?);
        commands.push(wire(None, "audio_in", Some(effect), "in")?);
        commands.push(wire(Some(effect), "out", Some(first), "in")?);
        commands.push(place(effect, 180.0, layer_y)?);
        commands.push(place(first, 340.0, layer_y)?);
    }
    commands.push(wire(Some(first), "out", None, "audio_out")?);
    Some(commands)
}

fn serial_reconnect(project: &Project, owner: DeviceId, id: DeviceId) -> Option<CoreCommand> {
    let device = project.device(owner)?;
    let suite = device.inner.as_deref()?;
    let leaf = suite.nodes.iter().find(|d| d.id == id)?;
    if !is_layer_processor(leaf)
        || suite
            .exposed
            .iter()
            .any(|e| e.node == id || matches!(e.key.as_str(), "mix" | "wet_mix"))
        || device
            .params
            .keys()
            .any(|k| matches!(k.as_str(), "mix" | "wet_mix"))
    {
        return None;
    }
    let rack = purloom_features::snapshot::project_suite_container(owner.0, suite)?;
    let (layer, index) = rack.layers.iter().find_map(|l| {
        l.cells
            .iter()
            .position(|c| c.node_id == id.0)
            .map(|i| (l, i))
    })?;
    let gain = layer.effect_target?;
    let prev = index
        .checked_sub(1)
        .map(|i| DeviceId(layer.cells[i].node_id));
    let next = DeviceId(layer.cells.get(index + 1).map_or(gain, |cell| cell.node_id));
    let mut incoming = suite.wires.iter().filter(|w| w.to.node == Some(id));
    let mut outgoing = suite.wires.iter().filter(|w| w.from.node == Some(id));
    let input = incoming.next()?;
    let output = outgoing.next()?;
    if incoming.next().is_some()
        || outgoing.next().is_some()
        || input.amount != 1.0
        || input.from.node != prev
        || output.to.node != Some(next)
        || input.from.key.as_str() != if prev.is_some() { "out" } else { "audio_in" }
        || input.to.key.as_str() != "in"
        || output.from.key.as_str() != "out"
        || output.to.key.as_str() != "in"
    {
        return None;
    }
    Some(CoreCommand::Connect {
        owner,
        from: input.from.clone(),
        to: output.to.clone(),
        amount: output.amount,
    })
}

fn is_layer_processor(dev: &Device) -> bool {
    dev.inner.is_none()
        && dev.assets.is_empty()
        && dev.module_version == 1
        && matches!(
            dev.kind.as_str(),
            "purloom.lowpass" | "purloom.peq" | "purloom.gain"
        )
}

fn layer_gain_node(id: u32, norm: f64) -> Option<Device> {
    Some(Device {
        id: DeviceId(u64::from(id)),
        kind: ModuleKind::new("purloom.gain").ok()?,
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([(ParamKey::new("gain_db").ok()?, norm)]),
        assets: BTreeMap::new(),
        def: id,
        inner: None,
    })
}

fn build_wrapped_fx_container_suite_init(orig_dev: &Device) -> Option<SuiteInit> {
    let mut wrapped_node = orig_dev.clone();
    wrapped_node.id = DeviceId(1);
    wrapped_node.def = 1;

    let l1_gain = layer_gain_node(2, CONTAINER_UNITY_GAIN_NORM)?;
    let l2_gain = layer_gain_node(3, 0.0)?;

    Some(SuiteInit(Suite {
        name: "FX Layer".to_owned(),
        nodes: vec![wrapped_node, l1_gain, l2_gain],
        node_positions: BTreeMap::new(),
        wires: vec![
            Wire {
                id: WireId(10),
                from: End {
                    node: None,
                    key: ParamKey::new("audio_in").ok()?,
                },
                to: End {
                    node: Some(DeviceId(1)),
                    key: ParamKey::new("in").ok()?,
                },
                amount: 1.0,
            },
            Wire {
                id: WireId(11),
                from: End {
                    node: Some(DeviceId(1)),
                    key: ParamKey::new("out").ok()?,
                },
                to: End {
                    node: Some(DeviceId(2)),
                    key: ParamKey::new("in").ok()?,
                },
                amount: 1.0,
            },
            Wire {
                id: WireId(12),
                from: End {
                    node: Some(DeviceId(2)),
                    key: ParamKey::new("out").ok()?,
                },
                to: End {
                    node: None,
                    key: ParamKey::new("audio_out").ok()?,
                },
                amount: 1.0,
            },
            Wire {
                id: WireId(13),
                from: End {
                    node: None,
                    key: ParamKey::new("audio_in").ok()?,
                },
                to: End {
                    node: Some(DeviceId(3)),
                    key: ParamKey::new("in").ok()?,
                },
                amount: 1.0,
            },
            Wire {
                id: WireId(14),
                from: End {
                    node: Some(DeviceId(3)),
                    key: ParamKey::new("out").ok()?,
                },
                to: End {
                    node: None,
                    key: ParamKey::new("audio_out").ok()?,
                },
                amount: 1.0,
            },
        ],
        ports: vec![
            SuitePort {
                key: ParamKey::new("audio_in").ok()?,
                domain: PortDomain::Audio,
                dir: PortDir::In,
                channels: 2,
            },
            SuitePort {
                key: ParamKey::new("audio_out").ok()?,
                domain: PortDomain::Audio,
                dir: PortDir::Out,
                channels: 2,
            },
        ],
        exposed: Vec::new(),
        panels: Vec::new(),
        presets: Vec::new(),
        origin: Some(SuiteRef {
            kind: ModuleKind::new("purloom.fx-layer").ok()?,
            version: 1,
        }),
    }))
}

fn build_container_suite_init(canonical_kind: &str) -> Option<SuiteInit> {
    match canonical_kind {
        "purloom.fx-layer" => Some(SuiteInit(Suite {
            name: "FX Layer".to_owned(),
            nodes: vec![
                layer_gain_node(1, CONTAINER_UNITY_GAIN_NORM)?,
                layer_gain_node(2, CONTAINER_UNITY_GAIN_NORM)?,
            ],
            node_positions: BTreeMap::new(),
            wires: vec![
                Wire {
                    id: WireId(10),
                    from: End {
                        node: None,
                        key: ParamKey::new("audio_in").ok()?,
                    },
                    to: End {
                        node: Some(DeviceId(1)),
                        key: ParamKey::new("in").ok()?,
                    },
                    amount: 1.0,
                },
                Wire {
                    id: WireId(11),
                    from: End {
                        node: Some(DeviceId(1)),
                        key: ParamKey::new("out").ok()?,
                    },
                    to: End {
                        node: None,
                        key: ParamKey::new("audio_out").ok()?,
                    },
                    amount: 1.0,
                },
                Wire {
                    id: WireId(12),
                    from: End {
                        node: None,
                        key: ParamKey::new("audio_in").ok()?,
                    },
                    to: End {
                        node: Some(DeviceId(2)),
                        key: ParamKey::new("in").ok()?,
                    },
                    amount: 1.0,
                },
                Wire {
                    id: WireId(13),
                    from: End {
                        node: Some(DeviceId(2)),
                        key: ParamKey::new("out").ok()?,
                    },
                    to: End {
                        node: None,
                        key: ParamKey::new("audio_out").ok()?,
                    },
                    amount: 1.0,
                },
            ],
            ports: vec![
                SuitePort {
                    key: ParamKey::new("audio_in").ok()?,
                    domain: PortDomain::Audio,
                    dir: PortDir::In,
                    channels: 2,
                },
                SuitePort {
                    key: ParamKey::new("audio_out").ok()?,
                    domain: PortDomain::Audio,
                    dir: PortDir::Out,
                    channels: 2,
                },
            ],
            exposed: Vec::new(),
            panels: Vec::new(),
            presets: Vec::new(),
            origin: Some(SuiteRef {
                kind: ModuleKind::new("purloom.fx-layer").ok()?,
                version: 1,
            }),
        })),
        "purloom.instrument-layer" => {
            let mut note_params = BTreeMap::new();
            note_params.insert(ParamKey::new("voices").ok()?, 0.111_111_11);

            let mut osc_a_params = BTreeMap::new();
            osc_a_params.insert(ParamKey::new("wave").ok()?, 0.333_333_34);

            let mut osc_b_params = BTreeMap::new();
            osc_b_params.insert(ParamKey::new("wave").ok()?, 0.666_666_7);

            let mut math_params = BTreeMap::new();
            math_params.insert(ParamKey::new("op").ok()?, 0.0);

            let mut lp_params = BTreeMap::new();
            lp_params.insert(ParamKey::new("cutoff").ok()?, 0.62);
            lp_params.insert(ParamKey::new("q").ok()?, 0.30);

            let mut adsr_params = BTreeMap::new();
            adsr_params.insert(ParamKey::new("attack").ok()?, 0.05);
            adsr_params.insert(ParamKey::new("decay").ok()?, 0.45);
            adsr_params.insert(ParamKey::new("sustain").ok()?, 0.72);
            adsr_params.insert(ParamKey::new("release").ok()?, 0.42);

            let cutoff_key = ParamKey::new("cutoff").ok()?;
            let attack_key = ParamKey::new("attack").ok()?;
            let release_key = ParamKey::new("release").ok()?;

            Some(SuiteInit(Suite {
                name: "Instrument Layer".to_owned(),
                nodes: vec![
                    Device {
                        id: DeviceId(1),
                        kind: ModuleKind::new("purloom.note").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: note_params,
                        assets: BTreeMap::new(),
                        def: 1,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(2),
                        kind: ModuleKind::new("purloom.osc").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: osc_a_params,
                        assets: BTreeMap::new(),
                        def: 2,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(3),
                        kind: ModuleKind::new("purloom.osc").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: osc_b_params,
                        assets: BTreeMap::new(),
                        def: 3,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(4),
                        kind: ModuleKind::new("purloom.audio-math").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: math_params,
                        assets: BTreeMap::new(),
                        def: 4,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(5),
                        kind: ModuleKind::new("purloom.lowpass").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: lp_params,
                        assets: BTreeMap::new(),
                        def: 5,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(6),
                        kind: ModuleKind::new("purloom.adsr").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: adsr_params,
                        assets: BTreeMap::new(),
                        def: 6,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(7),
                        kind: ModuleKind::new("purloom.vca").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: BTreeMap::new(),
                        assets: BTreeMap::new(),
                        def: 7,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(8),
                        kind: ModuleKind::new("purloom.voice-sum").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: BTreeMap::new(),
                        assets: BTreeMap::new(),
                        def: 8,
                        inner: None,
                    },
                    layer_gain_node(21, CONTAINER_UNITY_GAIN_NORM)?,
                    layer_gain_node(22, CONTAINER_UNITY_GAIN_NORM)?,
                ],
                node_positions: BTreeMap::new(),
                wires: vec![
                    Wire {
                        id: WireId(10),
                        from: End {
                            node: None,
                            key: ParamKey::new("notes").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(1)),
                            key: ParamKey::new("events").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(11),
                        from: End {
                            node: Some(DeviceId(1)),
                            key: ParamKey::new("pitch").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(2)),
                            key: ParamKey::new("pitch").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(12),
                        from: End {
                            node: Some(DeviceId(1)),
                            key: ParamKey::new("pitch").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(3)),
                            key: ParamKey::new("pitch").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(13),
                        from: End {
                            node: Some(DeviceId(1)),
                            key: ParamKey::new("gate").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(6)),
                            key: ParamKey::new("gate").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(14),
                        from: End {
                            node: Some(DeviceId(21)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(4)),
                            key: ParamKey::new("a").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(15),
                        from: End {
                            node: Some(DeviceId(22)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(4)),
                            key: ParamKey::new("b").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(16),
                        from: End {
                            node: Some(DeviceId(4)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(5)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(17),
                        from: End {
                            node: Some(DeviceId(5)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(7)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(18),
                        from: End {
                            node: Some(DeviceId(6)),
                            key: ParamKey::new("env").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(7)),
                            key: ParamKey::new("gain").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(19),
                        from: End {
                            node: Some(DeviceId(7)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(8)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(20),
                        from: End {
                            node: Some(DeviceId(8)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: None,
                            key: ParamKey::new("audio_out").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(23),
                        from: End {
                            node: Some(DeviceId(2)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(21)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(24),
                        from: End {
                            node: Some(DeviceId(3)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(22)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                ],
                ports: vec![
                    SuitePort {
                        key: ParamKey::new("notes").ok()?,
                        domain: PortDomain::Event,
                        dir: PortDir::In,
                        channels: 1,
                    },
                    SuitePort {
                        key: ParamKey::new("audio_out").ok()?,
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
                exposed: vec![
                    Exposed {
                        key: cutoff_key.clone(),
                        name: "Cutoff".to_owned(),
                        node: DeviceId(5),
                        target: cutoff_key.clone(),
                    },
                    Exposed {
                        key: attack_key.clone(),
                        name: "Attack".to_owned(),
                        node: DeviceId(6),
                        target: attack_key.clone(),
                    },
                    Exposed {
                        key: release_key.clone(),
                        name: "Release".to_owned(),
                        node: DeviceId(6),
                        target: release_key.clone(),
                    },
                ],
                panels: vec![Panel {
                    id: PanelId(25),
                    name: "Instrument Layer".to_owned(),
                    schema: 1,
                    bindings: vec![
                        Binding {
                            control: "cutoff".to_owned(),
                            exposed: cutoff_key,
                        },
                        Binding {
                            control: "attack".to_owned(),
                            exposed: attack_key,
                        },
                        Binding {
                            control: "release".to_owned(),
                            exposed: release_key,
                        },
                    ],
                    blob: serde_json::json!({"layout": "row"}),
                }],
                presets: Vec::new(),
                origin: Some(SuiteRef {
                    kind: ModuleKind::new("purloom.instrument-layer").ok()?,
                    version: 1,
                }),
            }))
        }
        "purloom.fx-selector" => {
            let mut lp_params = BTreeMap::new();
            lp_params.insert(ParamKey::new("cutoff").ok()?, 0.52);
            lp_params.insert(ParamKey::new("q").ok()?, 0.32);

            let mut peq_params = BTreeMap::new();
            peq_params.insert(ParamKey::new("freq").ok()?, 0.62);
            peq_params.insert(ParamKey::new("q").ok()?, 0.38);
            peq_params.insert(ParamKey::new("gain_db").ok()?, 0.64);

            let mut math_params = BTreeMap::new();
            math_params.insert(ParamKey::new("op").ok()?, 1.0);
            math_params.insert(ParamKey::new("mix").ok()?, 0.0);

            let selector_key = ParamKey::new("selector").ok()?;
            let mix_key = ParamKey::new("mix").ok()?;
            let cutoff_key = ParamKey::new("cutoff").ok()?;
            let gain_key = ParamKey::new("gain_db").ok()?;

            Some(SuiteInit(Suite {
                name: "FX Selector".to_owned(),
                nodes: vec![
                    Device {
                        id: DeviceId(1),
                        kind: ModuleKind::new("purloom.lowpass").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: lp_params,
                        assets: BTreeMap::new(),
                        def: 1,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(2),
                        kind: ModuleKind::new("purloom.peq").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: peq_params,
                        assets: BTreeMap::new(),
                        def: 2,
                        inner: None,
                    },
                    Device {
                        id: DeviceId(3),
                        kind: ModuleKind::new("purloom.audio-math").ok()?,
                        module_version: 1,
                        enabled: true,
                        params: math_params,
                        assets: BTreeMap::new(),
                        def: 3,
                        inner: None,
                    },
                ],
                node_positions: BTreeMap::new(),
                wires: vec![
                    Wire {
                        id: WireId(10),
                        from: End {
                            node: None,
                            key: ParamKey::new("audio_in").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(1)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(11),
                        from: End {
                            node: None,
                            key: ParamKey::new("audio_in").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(2)),
                            key: ParamKey::new("in").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(12),
                        from: End {
                            node: Some(DeviceId(1)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(3)),
                            key: ParamKey::new("a").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(13),
                        from: End {
                            node: Some(DeviceId(2)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: Some(DeviceId(3)),
                            key: ParamKey::new("b").ok()?,
                        },
                        amount: 1.0,
                    },
                    Wire {
                        id: WireId(14),
                        from: End {
                            node: Some(DeviceId(3)),
                            key: ParamKey::new("out").ok()?,
                        },
                        to: End {
                            node: None,
                            key: ParamKey::new("audio_out").ok()?,
                        },
                        amount: 1.0,
                    },
                ],
                ports: vec![
                    SuitePort {
                        key: ParamKey::new("audio_in").ok()?,
                        domain: PortDomain::Audio,
                        dir: PortDir::In,
                        channels: 2,
                    },
                    SuitePort {
                        key: ParamKey::new("audio_out").ok()?,
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
                exposed: vec![
                    Exposed {
                        key: selector_key.clone(),
                        name: "Selector".to_owned(),
                        node: DeviceId(3),
                        target: mix_key,
                    },
                    Exposed {
                        key: cutoff_key.clone(),
                        name: "Chain A Cutoff".to_owned(),
                        node: DeviceId(1),
                        target: cutoff_key.clone(),
                    },
                    Exposed {
                        key: gain_key.clone(),
                        name: "Chain B Gain".to_owned(),
                        node: DeviceId(2),
                        target: gain_key.clone(),
                    },
                ],
                panels: vec![Panel {
                    id: PanelId(20),
                    name: "FX Selector".to_owned(),
                    schema: 1,
                    bindings: vec![
                        Binding {
                            control: "selector".to_owned(),
                            exposed: selector_key,
                        },
                        Binding {
                            control: "cutoff".to_owned(),
                            exposed: cutoff_key,
                        },
                        Binding {
                            control: "gain_db".to_owned(),
                            exposed: gain_key,
                        },
                    ],
                    blob: serde_json::json!({"layout": "row"}),
                }],
                presets: Vec::new(),
                origin: Some(SuiteRef {
                    kind: ModuleKind::new("purloom.fx-selector").ok()?,
                    version: 1,
                }),
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use purloom_plugin_host::{make_mock_descriptor, PluginFormat};

    use super::*;
    use crate::lifecycle::QueuedV2Dialogs;
    use crate::studio::{Services, Studio};
    use crate::v2_app::V2HeadlessApp;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestScratch(std::path::PathBuf);

    impl TestScratch {
        fn new(name: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "purloom-actions-devices-{}-{}-{seq}",
                std::process::id(),
                name
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }
    }

    impl Drop for TestScratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn insert_device_and_containers_populate_compilable_suites() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter app");
        let ctrl = app.controller_mut();

        assert!(ctrl.insert_device("FX Layer", None, None));
        let fx_layer_id = DeviceId(ctrl.vm().selected_device_id);
        let fx_layer = ctrl
            .studio()
            .project()
            .device(fx_layer_id)
            .expect("FX Layer device");
        assert_eq!(fx_layer.inner.as_deref().unwrap().name, "FX Layer");

        assert!(ctrl.insert_device("Instrument Layer", None, None));
        let inst_layer_id = DeviceId(ctrl.vm().selected_device_id);
        assert_eq!(
            ctrl.studio()
                .project()
                .device(inst_layer_id)
                .unwrap()
                .inner
                .as_deref()
                .unwrap()
                .name,
            "Instrument Layer"
        );

        assert!(ctrl.insert_device("FX Selector", None, None));
        let selector_id = DeviceId(ctrl.vm().selected_device_id);
        assert_eq!(
            ctrl.studio()
                .project()
                .device(selector_id)
                .unwrap()
                .inner
                .as_deref()
                .unwrap()
                .name,
            "FX Selector"
        );

        assert!(ctrl.insert_device("purloom.peak-eq", None, None));
        assert!(purloom_core::validate_project(ctrl.studio().project()).is_ok());

        let folder = ctrl.studio().folder().expect("starter folder");
        let store = purloom_audio_io::AssetStore::new(
            folder.to_path_buf(),
            purloom_audio_io::DEFAULT_BUDGET_BYTES,
        );
        let registry = purloom_devices::ModuleRegistry::builtin();
        assert!(
            purloom_engine::compile(ctrl.studio().project(), &store, &registry, 48_000).is_ok()
        );
    }

    #[test]
    fn assign_set_depth_and_clear_modulator_roundtrip_on_suite_device() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter app");
        let ctrl = app.controller_mut();

        assert!(ctrl.insert_device("purloom.peak-eq", None, None));
        let eq_id = DeviceId(ctrl.vm().selected_device_id);
        assert!(ctrl.studio().device_mod_routes(eq_id).is_empty());

        assert!(ctrl.assign_modulator(eq_id, "lfo", Some("freq"), 0.42));
        let routes = ctrl.studio().device_mod_routes(eq_id);
        assert_eq!(routes.len(), 1);
        let wire_id = routes[0].wire_id;
        let mod_node_id = routes[0].source_device;
        assert_eq!(routes[0].target_key, "freq");
        assert!((routes[0].amount - 0.42).abs() < 1.0e-4);

        assert!(ctrl.set_modulator_depth(eq_id, Some(wire_id.0), "freq", -0.25, ControlPhase::End));
        let updated = ctrl.studio().device_mod_routes(eq_id);
        assert_eq!(updated.len(), 1);
        assert!((updated[0].amount + 0.25).abs() < 1.0e-4);

        assert!(ctrl.clear_modulator_route(eq_id, Some(wire_id.0), Some("freq")));
        assert!(ctrl.studio().device_mod_routes(eq_id).is_empty());

        assert!(ctrl.remove_modulator_slot(eq_id, mod_node_id));
        let has_mod_node = ctrl
            .studio()
            .project()
            .device(eq_id)
            .unwrap()
            .inner
            .as_deref()
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.id == mod_node_id);
        assert!(!has_mod_node);
    }

    #[test]
    fn sidechain_source_routes_and_rejects_self_sidechain() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter app");
        let ctrl = app.controller_mut();
        ctrl.apply_action(&V2Action::AddTrack {
            kind: TrackKindVm::Audio,
            name: Some("Kick SC".to_owned()),
        });
        ctrl.apply_action(&V2Action::AddTrack {
            kind: TrackKindVm::Audio,
            name: Some("Bass SC".to_owned()),
        });

        let kick = ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .find(|t| t.name == "Kick SC")
            .unwrap()
            .id;
        let bass = ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .find(|t| t.name == "Bass SC")
            .unwrap()
            .id;

        assert!(ctrl.set_sidechain_source(bass.0, Some(kick)));
        assert_eq!(ctrl.studio().track_io(bass).sidechain_source, Some(kick));

        assert!(!ctrl.set_sidechain_source(bass.0, Some(bass)));
        assert!(ctrl.last_error().is_some());
        assert_eq!(ctrl.studio().track_io(bass).sidechain_source, Some(kick));

        assert!(ctrl.set_sidechain_source_by_label(bass.0, "None"));
        assert_eq!(ctrl.studio().track_io(bass).sidechain_source, None);
    }

    #[test]
    fn project_rail_cue_switches_real_assets_once_per_click_and_never_edits_the_song() {
        use purloom_features::{sidebar::ID_ITEM_AUDITION_BASE, BrowserCategory};
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton};

        let scratch = TestScratch::new("project-rail-cue");
        let dir = scratch.0.join("sample");
        crate::sample::write_sample_project(&dir).unwrap();
        let studio = Studio::open_folder(&dir, Services::null(Arc::new(|| {}))).unwrap();
        let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
        ctrl.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Samples)]);
        ctrl.step(1280, 720, 1.0, 0.016, &[], 0.0);
        let assets: Vec<_> = ctrl
            .vm()
            .browser_items
            .iter()
            .filter_map(|item| match ctrl.sync.browser_catalog_target(item.id) {
                Some(CatalogEntryId::ProjectAsset(asset)) => Some((item.id, *asset)),
                _ => None,
            })
            .take(2)
            .collect();
        assert_eq!(assets.len(), 2);
        assert_ne!(assets[0].1, assets[1].1);
        let revision = ctrl.studio().revision();
        for item in &mut ctrl.vm_mut().browser_items {
            item.name = "和声".into();
            item.subtitle = "采样".into();
        }
        let click = |ctrl: &mut V2Controller, id, time| {
            let pos = ctrl
                .workbench()
                .hit_stack()
                .get(ID_ITEM_AUDITION_BASE.child(id))
                .unwrap()
                .rect
                .center();
            let events = [
                InputEvent::PointerDown {
                    pos,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time,
                },
                InputEvent::PointerUp {
                    pos,
                    button: PointerButton::Primary,
                    time: time + 0.02,
                },
            ];
            ctrl.step(1280, 720, 1.0, 0.016, &events, time + 0.02)
                .frame
                .actions
        };
        for (i, &(id, asset)) in assets.iter().enumerate() {
            let time = 0.1 + i as f64 * 0.5;
            let before = ctrl.notices().len();
            assert_eq!(
                click(&mut ctrl, id, time),
                [V2Action::StartBrowserAudition(id)]
            );
            assert_eq!(ctrl.studio().preview().map(|p| p.0), Some(asset));
            let request = ctrl.studio().preview_request();
            ctrl.step(1280, 720, 1.0, 0.016, &[], time + 0.03);
            assert_eq!(ctrl.studio().preview_request(), request);
            assert!(request.is_some());
            assert_eq!(ctrl.browser_preview_request, request);
            assert!(!ctrl.notices()[before..]
                .iter()
                .any(|s| s.starts_with("Cue audition")));
        }
        let prior = ctrl.studio().preview_request().unwrap();
        ctrl.studio_mut().stop_preview();
        ctrl.step(1280, 720, 1.0, 0.016, &[], 0.85);
        assert_eq!(
            click(&mut ctrl, assets[1].0, 0.92),
            [V2Action::StartBrowserAudition(assets[1].0)],
            "a stale stop target must not consume the first click"
        );
        assert!(ctrl
            .studio()
            .preview_request()
            .is_some_and(|ticket| ticket != prior));
        assert_eq!(
            click(&mut ctrl, assets[1].0, 1.6),
            [V2Action::StopBrowserAudition]
        );
        assert!(ctrl.studio().preview().is_none());
        assert_eq!(ctrl.studio().revision(), revision);
        assert!(ctrl.studio().preview_isolation().master_meters_isolated);
        assert!(ctrl.studio().preview_isolation().history_isolated);
    }

    #[test]
    fn sample_drop_creates_track_clip_binds_sampler_and_isolates_cue_audition() {
        let scratch = TestScratch::new("sample-drop-cue");
        let proj_dir = scratch.0.join("sample");
        crate::sample::write_sample_project(&proj_dir).expect("write sample project");
        let studio =
            Studio::open_folder(&proj_dir, Services::null(Arc::new(|| {}))).expect("open sample");
        let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
        for step in 0..40 {
            let _ = ctrl.poll_and_sync(step as f64 * 0.01);
            if ctrl
                .studio()
                .audio()
                .is_some_and(|s| s.state == crate::PlaybackState::Running)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let first_asset = *ctrl
            .studio()
            .project()
            .assets()
            .keys()
            .next()
            .expect("sample project asset");
        let item_id = 99_001_u64;
        ctrl.sync
            .browser_catalog_map
            .insert(item_id, CatalogEntryId::ProjectAsset(first_asset));

        let tracks_before = ctrl.studio().project().tracks().len();
        assert!(ctrl.insert_sample_as_track_or_clip(item_id, None, Some(Tick(960)), false, true));
        assert_eq!(ctrl.studio().project().tracks().len(), tracks_before + 1);
        let new_track = TrackId(ctrl.vm().selected_track_id);
        assert!(ctrl
            .studio()
            .project()
            .clips()
            .values()
            .any(|c| c.track == new_track && c.asset == first_asset && c.start == Tick(960)));

        assert!(ctrl.insert_sample_as_track_or_clip(item_id, Some(new_track), None, true, false));
        let sampler_id = DeviceId(ctrl.vm().selected_device_id);
        let sampler = ctrl
            .studio()
            .project()
            .device(sampler_id)
            .expect("sampler device");
        assert_eq!(sampler.kind.as_str(), SAMPLER_KIND);
        let slot = ParamKey::new(SAMPLE_SLOT).unwrap();
        assert_eq!(sampler.assets.get(&slot).copied(), Some(first_asset));

        assert!(ctrl.audition_start(item_id));
        assert!(ctrl.studio().preview().is_some());
        assert!(ctrl.studio().preview_isolation().master_meters_isolated);
        assert!(ctrl.studio().preview_isolation().history_isolated);

        ctrl.audition_stop();
        assert!(ctrl.studio().preview().is_none());
    }

    #[test]
    fn n3f_slot_selection_reserves_a_saved_slot_beside_the_hosted_one() {
        use purloom_core::{SavedInsert, SavedInsertFormat};
        use purloom_engine::{HostedPluginSlot, MockPluginBackend, PluginOpaqueState};

        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let tracks: Vec<_> = ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .filter(|t| t.kind == TrackKind::AudioOrInstrument)
            .take(2)
            .map(|t| t.id)
            .collect();
        let first = ctrl.studio().project().next_id();
        let desc = make_mock_descriptor(1, "test.live", PluginFormat::Clap, 0);
        let mut backend = MockPluginBackend::new();
        backend.register_plugin(desc.clone(), 1.0);
        let slot =
            HostedPluginSlot::instantiate(first, tracks[0].0, 1, &mut backend, desc, 48_000, 64)
                .unwrap();
        ctrl.studio_mut()
            .attach_external_plugin_slot(tracks[0], slot)
            .unwrap();
        let state = PluginOpaqueState::new(PluginFormat::Clap, "test.saved", "1.0", vec![1], 1);
        let applied = ctrl.studio_mut().commit(CoreCommand::SetSavedInsert {
            track: tracks[1],
            insert: Some(SavedInsert {
                slot_id: first + 1,
                format: SavedInsertFormat::Clap,
                stable_id: state.plugin_id,
                name: "Saved".into(),
                version: state.version,
                binary_hash: [3; 32],
                state: state.blob,
                state_hash: state.blake3_hash,
            }),
        });
        assert!(applied.changed);
        assert_eq!(ctrl.available_plugin_slot(), Some(first + 2));
        assert_eq!(ctrl.studio().project().next_id(), first);
    }

    #[test]
    fn n3f_slot_selection_skips_sparse_reservations_and_never_repeats_the_limit() {
        let mut probes = Vec::new();
        let result = next_plugin_slot(u64::MAX - 1, [], |id| {
            probes.push(id);
            probes.len() <= 2
        });
        assert_eq!(result, None);
        assert_eq!(probes, [u64::MAX - 1, u64::MAX]);
        assert_eq!(next_plugin_slot(u64::MAX, [], |_| false), Some(u64::MAX));
        assert_eq!(next_plugin_slot(u64::MAX, [u64::MAX], |_| false), None);
        assert_eq!(next_plugin_slot(0, [3, 1, 9, 3], |id| id == 2), Some(4));
    }

    #[test]
    fn n3f_manual_insert_requires_unique_exact_id_or_path_not_a_name_or_directory() {
        let mut actual = make_mock_descriptor(1, "test.one", PluginFormat::Clap, 0);
        actual.path = "fixtures/actual.clap".into();
        let mut other = make_mock_descriptor(2, "test.two", PluginFormat::Clap, 0);
        other.path = "fixtures/other.clap".into();
        other.name = actual.stable_id.clone();
        let found = [other.clone(), actual.clone()];
        assert_eq!(manual_plugin(&found, "test.one", false), Some(&actual));
        assert_eq!(
            manual_plugin(&found, "fixtures/other.clap", true),
            Some(&other)
        );
        assert!(manual_plugin(&found, &actual.name, false).is_none());
        assert!(manual_plugin(&found, "fixtures", true).is_none());
        other.stable_id = actual.stable_id.clone();
        assert!(manual_plugin(&[other.clone(), actual.clone()], "test.one", false).is_none());
        other.stable_id = "test.two".into();
        other.path = actual.path.clone();
        assert!(manual_plugin(
            &[other.clone(), actual.clone()],
            "fixtures/actual.clap",
            true
        )
        .is_none());
        actual.format = PluginFormat::Vst3;
        other.format = PluginFormat::Vst3;
        assert!(manual_plugin(&[other, actual.clone()], "test.one", false).is_none());
        actual.stable_id.clear();
        assert!(manual_plugin(&[actual], "fixtures/actual.clap", true).is_none());
    }

    #[test]
    fn insert_clap_plugin_handles_missing_and_explicit_descriptor() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter app");
        let ctrl = app.controller_mut();

        assert!(ctrl
            .insert_clap_plugin_by_id("nonexistent.clap.id", None)
            .is_none());
        assert!(ctrl.last_error().is_some());

        let desc = make_mock_descriptor(1, "test.clap.eq", PluginFormat::Clap, 0);
        match ctrl.insert_clap_plugin(desc, None) {
            Some(slot_id) => {
                assert!(ctrl.studio().external_plugin_monitor(slot_id).is_some());
            }
            None => {
                assert!(ctrl.last_error().is_some());
            }
        }
    }
}
