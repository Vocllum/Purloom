use std::collections::HashSet;

use purloom_core::{
    Addr, ClipId, Command as CoreCommand, DeviceId, End, ParamKey, Target, Tick, TrackId,
    TrackInputSource, TrackKind, TrackOutputDest, MAX_TIME,
};
use purloom_features::{ControlPhase, TrackKindVm, V2Action};
use purloom_ui::views::ArrangementAction;
use purloom_ui_core::{PeekState, PeekTarget, WorkspaceMsg};

use crate::studio::{BrowserId, CatalogEntryId};
use crate::v2_sync;

use super::{default_view_ctx, ActiveGesture, V2Controller};

impl V2Controller {
    pub(super) fn apply_device_action(&mut self, action: &V2Action) {
        match action {
            // D. Tracks, Routing & Mixer (17 variants)
            V2Action::AddTrack { kind, name } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let core_kind = match kind {
                    TrackKindVm::Audio | TrackKindVm::Midi => TrackKind::AudioOrInstrument,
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
                        self.workbench.vm.selected_track_id = new_id;
                        self.studio.select_v2_track(TrackId(new_id));
                        self.workbench.vm.selected_clip_id = 0;
                    }
                }
            }
            V2Action::DeleteSelectedTrack => {
                self.finish_active_gesture();
                let tid = if self.workbench.vm.selected_track_id != 0 {
                    TrackId(self.workbench.vm.selected_track_id)
                } else if let Some(&id) = self.studio.editor().selection().tracks.iter().next() {
                    id
                } else {
                    return;
                };
                let Some(track) = self.studio.project().track(tid) else {
                    return;
                };
                if track.kind == TrackKind::Master {
                    self.record_error("Master track cannot be deleted");
                    return;
                }
                let applied = self.studio.remove_tracks(&[tid]);
                self.record_applied_message(applied.message);
                if applied.changed {
                    let next_tid = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.kind != TrackKind::Master)
                        .or_else(|| self.studio.project().tracks().first())
                        .map_or(0, |t| t.id.0);
                    self.workbench.vm.selected_track_id = next_tid;
                    self.workbench.vm.selected_clip_id = 0;
                }
            }
            V2Action::SelectTrack(id) => {
                if self.studio.project().track(TrackId(*id)).is_some() {
                    self.workbench.vm.selected_track_id = *id;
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
                let ui_phase = self.map_editor_control_phase(tag, *phase);
                let applied = self.studio.apply(
                    ArrangementAction::SetGain {
                        track: row,
                        gain,
                        phase: ui_phase,
                    },
                    default_view_ctx(),
                );
                self.record_applied_message(applied.message);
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
                let ui_phase = self.map_editor_control_phase(tag, *phase);
                let applied = self.studio.apply(
                    ArrangementAction::SetPan {
                        track: row,
                        pan,
                        phase: ui_phase,
                    },
                    default_view_ctx(),
                );
                self.record_applied_message(applied.message);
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

            // G. Devices, Presets & Parameters (7 variants)
            V2Action::AddDevice { track_id, kind } => {
                self.finish_active_gesture();
                let target = if self.studio.project().track(TrackId(*track_id)).is_some() {
                    TrackId(*track_id)
                } else {
                    TrackId(self.workbench.vm.selected_track_id)
                };
                let applied = self.studio.insert_factory_device(kind, target, None);
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.first() {
                        self.workbench.vm.selected_device_id = new_id;
                    }
                }
                self.record_applied_message(applied.message);
            }
            V2Action::SelectDevice(id) => {
                if self.studio.project().device(DeviceId(*id)).is_some() {
                    self.workbench.vm.selected_device_id = *id;
                }
            }
            V2Action::ToggleDeviceBypass(id) => {
                self.finish_active_gesture();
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
            V2Action::SetDeviceParam {
                device_id,
                param_id,
                param_key,
                value,
                phase,
            } => {
                if !value.is_finite() {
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
                    if self.studio.device_param_value(&addr).is_some() {
                        let tag = ActiveGesture::DeviceParam {
                            device: dev_id,
                            key: key.clone(),
                        };
                        let ui_phase = self.map_editor_control_phase(tag, *phase);
                        let applied = self.studio.edit_device_param(addr.clone(), ui_phase, norm);
                        self.record_applied_message(applied.message);
                        self.feed_auto_record_target(Target::Param(addr), norm as f32, *phase);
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

            _ => {}
        }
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
                    }
                }
                self.param_mod_overrides
                    .insert((device_id.0, key_str), amount);
            }
        }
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
                if self.studio.audio().is_some() {
                    if let Some(clip) = self.studio.project().clips().get(&ClipId(cid)) {
                        let asset = clip.asset;
                        let _ = self.studio.preview_asset(asset);
                    }
                }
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

        let target_track = track_override
            .and_then(|tid| self.studio.project().track(tid))
            .filter(|t| t.kind != TrackKind::Master)
            .map(|t| t.id)
            .or_else(|| {
                self.studio
                    .project()
                    .track(TrackId(self.workbench.vm.selected_track_id))
                    .filter(|t| t.kind != TrackKind::Master)
                    .map(|t| t.id)
            })
            .or_else(|| {
                self.studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|t| t.kind != TrackKind::Master)
                    .map(|t| t.id)
            });
        let Some(track) = target_track else {
            self.record_error("no target track available for browser item");
            return;
        };
        let at = tick_override.unwrap_or_else(|| self.studio.playhead_tick());

        let applied = if let Some(cat_id) = catalog_target {
            if self.studio.audio().is_some() {
                match &cat_id {
                    CatalogEntryId::ProjectAsset(aid) => {
                        let _ = self.studio.preview_asset(*aid);
                    }
                    CatalogEntryId::SampleFile(path) => {
                        let _ = self.studio.preview_file(path);
                    }
                    _ => {}
                }
            }
            self.studio.insert_catalog_entry(&cat_id, track, at)
        } else if let Some(browser_id) = self.sync.browser_target(item_id).cloned() {
            if self.studio.audio().is_some() {
                if let BrowserId::Asset(aid) = &browser_id {
                    let _ = self.studio.preview_asset(*aid);
                }
            }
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

    pub(super) fn sync_browser_audition(&mut self) {
        let hint = self.workbench.workspace.hover_hint.clone();
        if hint == self.last_audition_hint {
            return;
        }
        self.last_audition_hint = hint.clone();
        let Some(text) = hint else {
            return;
        };
        if text.starts_with("停止试听") {
            self.studio.stop_preview();
            return;
        }
        if !text.starts_with("试听 ›") || self.studio.audio().is_none() {
            return;
        }
        let Some(item_id) = self
            .workbench
            .vm
            .browser_items
            .iter()
            .find(|i| i.selected)
            .map(|i| i.id)
        else {
            return;
        };
        if let Some(&cid) = self.sync.browser_clip_targets.get(&item_id) {
            if let Some(clip) = self.studio.project().clips().get(&ClipId(cid)) {
                let asset = clip.asset;
                let _ = self.studio.preview_asset(asset);
            }
            return;
        }
        if let Some(cat_id) = self.sync.browser_catalog_target(item_id).cloned() {
            match cat_id {
                CatalogEntryId::ProjectAsset(aid) => {
                    let _ = self.studio.preview_asset(aid);
                }
                CatalogEntryId::SampleFile(path) => {
                    let _ = self.studio.preview_file(&path);
                }
                _ => {}
            }
        } else if let Some(BrowserId::Asset(aid)) = self.sync.browser_target(item_id).cloned() {
            let _ = self.studio.preview_asset(aid);
        }
    }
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
    project: &purloom_core::Project,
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
