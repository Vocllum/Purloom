//! Piano roll, comping, and device dock/card click handlers.

use purloom_gfx::Rect;
use purloom_ui_core::{BottomTab, PeekTarget, WidgetId, WorkspaceMsg};
use purloom_widgets::{knob_double_click_reset, FilterMode, OscWave};

use crate::automation_curve::AutomationPlot;
use crate::comping::{self, CompLayout};
use crate::device_dock::{self, DockLayout};
use crate::inspector;
use crate::peek;
use crate::piano_roll::{self, PianoRollLayout};
use crate::shell::dispatch::format_param_readout;
use crate::shell::{ActivePopover, V2Workbench};
use crate::snapshot::{
    ClipKindVm, CompToolMode, CompZoomTab, ControlPhase, DeviceKindVm, EditTool, V2Action, ViewMode,
};

use super::{cycle_str, SNAP_DIVISIONS};

impl V2Workbench {
    pub(super) fn handle_piano_roll_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        pr_l: &Option<PianoRollLayout>,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == piano_roll::ID_PR_SNAP {
            let next = cycle_str(SNAP_DIVISIONS, &self.vm.snap_label);
            self.vm.snap_label = next.clone();
            actions.push(V2Action::SetSnapDivision(next));
            return true;
        }
        if id == piano_roll::ID_PR_SCALE {
            self.vm.pr_scale_lock = !self.vm.pr_scale_lock;
            actions.push(V2Action::ToggleScaleLock(self.vm.pr_scale_lock));
            return true;
        }
        if id == piano_roll::ID_PR_FOLD {
            self.vm.pr_fold = !self.vm.pr_fold;
            return true;
        }
        if id == piano_roll::ID_PR_GHOST {
            self.vm.pr_ghost_notes = !self.vm.pr_ghost_notes;
            return true;
        }
        if id == piano_roll::ID_PR_EXPR_TOGGLE {
            self.vm.pr_expr_visible = !self.vm.pr_expr_visible;
            return true;
        }
        if id == piano_roll::ID_PR_FOLLOW {
            self.vm.follow_playhead = !self.vm.follow_playhead;
            self.vm.pr_follow = self.vm.follow_playhead;
            return true;
        }
        if self.vm.view_mode == ViewMode::Edit {
            if let Some(pitch) = inspector::inspector_pitch(id) {
                if self.vm.midi_notes.iter().any(|n| n.pitch == pitch) {
                    self.vm.selected_note_ids.clear();
                    for note in &mut self.vm.midi_notes {
                        note.selected = note.pitch == pitch;
                    }
                    self.vm.refresh_multi_select_summary();
                    self.input
                        .set_focus(Some(piano_roll::ID_PR_GRID), &mut Vec::new());
                }
                return true;
            }
        }
        let readout = inspector::inspector_expression(id);
        for (idx, kind) in piano_roll::EXPR_LANES.iter().copied().enumerate() {
            if id == piano_roll::ID_PR_EXPR_BASE.child(idx as u64) || readout == Some(kind) {
                if readout.is_some() {
                    self.vm.pr_expr_visible = true;
                }
                if self.vm.expr_lane != kind {
                    self.vm.expr_lane = kind;
                    for note in &mut self.vm.midi_notes {
                        note.project_curve(kind);
                    }
                }
                return true;
            }
        }
        let cid = self.vm.selected_clip_id;
        if id == piano_roll::ID_PR_SELBAR_MORE {
            let docked = self
                .last_press_pos
                .zip(dock_l.as_ref())
                .is_some_and(|(pos, dock)| dock.body.contains(pos));
            let menu = ActivePopover::PianoNotes {
                clip_id: cid,
                docked,
            };
            self.popover = if self.popover == menu {
                ActivePopover::None
            } else {
                menu
            };
            return true;
        }
        if matches!(self.popover, ActivePopover::PianoNotes { .. }) {
            self.popover = ActivePopover::None;
        }
        if id == piano_roll::ID_PR_SELBAR_QUANTIZE {
            if cid != 0 {
                actions.push(V2Action::QuantizeNotes { clip_id: cid });
            }
            return true;
        }
        if id == piano_roll::ID_PR_SELBAR_LEGATO {
            if cid != 0 {
                actions.push(V2Action::LegatoNotes { clip_id: cid });
            }
            return true;
        }
        if id == piano_roll::ID_PR_SELBAR_OCT_DOWN {
            if cid != 0 {
                actions.push(V2Action::TransposeSelectedNotes {
                    clip_id: cid,
                    semitones: -12,
                });
            }
            return true;
        }
        if id == piano_roll::ID_PR_SELBAR_OCT_UP {
            if cid != 0 {
                actions.push(V2Action::TransposeSelectedNotes {
                    clip_id: cid,
                    semitones: 12,
                });
            }
            return true;
        }
        if id == piano_roll::ID_PR_SELBAR_HUMANIZE {
            if cid != 0 {
                actions.push(V2Action::HumanizeNotes {
                    clip_id: cid,
                    timing_ticks: 18,
                    velocity_delta: 10,
                });
            }
            return true;
        }
        if id == piano_roll::ID_PR_SELBAR_HALF_TIME || id == piano_roll::ID_PR_SELBAR_DOUBLE_TIME {
            if cid != 0 {
                actions.push(V2Action::ScaleNoteTiming {
                    clip_id: cid,
                    factor: if id == piano_roll::ID_PR_SELBAR_HALF_TIME {
                        2.0
                    } else {
                        0.5
                    },
                });
            }
            return true;
        }
        if id == piano_roll::ID_PR_SELBAR_DELETE {
            self.delete_selected_notes(actions);
            return true;
        }
        if let Some(pos) = self
            .vm
            .midi_notes
            .iter()
            .position(|n| id == piano_roll::ID_PR_NOTE_BASE.child(n.id))
        {
            let nid = self.vm.midi_notes[pos].id;
            if self.vm.edit_tool == EditTool::Slice {
                self.vm.midi_notes.remove(pos);
                self.input
                    .set_focus(Some(piano_roll::ID_PR_GRID), &mut Vec::new());
                actions.push(V2Action::RemoveNote {
                    clip_id: cid,
                    note_id: nid,
                });
            } else if self.input.mods.shift {
                self.vm.midi_notes[pos].selected = !self.vm.midi_notes[pos].selected;
            } else {
                for n in &mut self.vm.midi_notes {
                    n.selected = n.id == nid;
                }
            }
            return true;
        }
        if id == piano_roll::ID_PR_GRID {
            if self.vm.edit_tool == EditTool::Slice {
                return true;
            }
            if self.vm.edit_tool == EditTool::Draw || click_count >= 2 {
                if let (Some(pl), Some(pos)) = (pr_l, self.last_press_pos) {
                    let note = pl.note_at(&self.vm, pos);
                    actions.push(V2Action::AddNote {
                        clip_id: cid,
                        start_tick: note.start_tick,
                        length_ticks: note.length_ticks,
                        key: note.key,
                        velocity: 100,
                    });
                }
            } else {
                self.vm.selected_note_ids.clear();
                for n in &mut self.vm.midi_notes {
                    n.selected = false;
                }
            }
            return true;
        }
        if id == piano_roll::ID_PR_AUTO_PLOT {
            if let (Some(pl), Some(pos)) = (pr_l, self.last_press_pos) {
                let plot = AutomationPlot::piano(pl, &self.vm);
                if self.vm.piano_roll_track().is_none()
                    || plot.nearest(&self.vm.piano_roll_auto, pos).is_some()
                {
                    return true;
                }
                let (tick, val) = plot.read(pos);
                self.upsert_piano_roll_auto_point(tick, val);
                actions.push(V2Action::SetPianoRollAutoPoint {
                    clip_id: cid,
                    tick,
                    value: val,
                    phase: ControlPhase::End,
                });
            }
            return true;
        }
        false
    }

    pub(super) fn handle_comping_and_dock_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        comp_l: &Option<CompLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if (id == device_dock::ID_CLIP_DOCK_FADE_IN
            || id == device_dock::ID_CLIP_DOCK_FADE_OUT
            || id == comping::ID_COMP_SCRUB_FADE_IN
            || id == comping::ID_COMP_SCRUB_FADE_OUT
            || id == comping::ID_COMP_SCRUB_GAIN)
            && click_count >= 2
        {
            let cid = self.vm.clip_edit_target().map_or(0, |c| c.id);
            if id == comping::ID_COMP_SCRUB_GAIN {
                self.vm.comp_clip_gain_db = 0.0;
            } else if id == comping::ID_COMP_SCRUB_FADE_IN {
                self.vm.comp_fade_in_ms = 0.0;
            } else if id == comping::ID_COMP_SCRUB_FADE_OUT {
                self.vm.comp_fade_out_ms = 0.0;
            }
            if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                if id == comping::ID_COMP_SCRUB_GAIN {
                    c.gain_db = 0.0;
                } else if id == device_dock::ID_CLIP_DOCK_FADE_IN
                    || id == comping::ID_COMP_SCRUB_FADE_IN
                {
                    c.fade_in_ticks = 0.0;
                } else {
                    c.fade_out_ticks = 0.0;
                }
                actions.push(V2Action::SetCompClipFades {
                    clip_id: cid,
                    gain_db: c.gain_db,
                    fade_in_ticks: c.fade_in_ticks,
                    fade_out_ticks: c.fade_out_ticks,
                    phase: ControlPhase::End,
                });
            }
        } else if id == comping::ID_COMP_SCRUB_XFADE && click_count >= 2 {
            self.vm.comp_crossfade_ms = 12.0;
            self.emit_comp_settings(actions);
        } else if id == device_dock::ID_CLIP_DOCK_OPEN_EDIT {
            let is_midi = self
                .vm
                .clip_edit_target()
                .is_some_and(|c| c.kind == ClipKindVm::Midi);
            let target = if is_midi {
                ViewMode::Edit
            } else {
                ViewMode::Comp
            };
            self.switch_mode(target, actions);
        } else if let Some(tab) = device_dock::dock_tab(id) {
            self.workspace.update(WorkspaceMsg::SetBottomTab(tab));
        } else if id == device_dock::ID_DOCK_LANES_TOGGLE {
            self.workspace.update(WorkspaceMsg::ToggleBottomLanesExpand);
        } else if id == device_dock::ID_DOCK_ADD_PARALLEL_LANE {
            if let Some(action) =
                device_dock::ParallelDraft::for_chain(&self.vm).action(self.vm.selected_track_id)
            {
                actions.push(action);
            }
        } else if id == device_dock::ID_MIX_TOGGLE_IO {
            self.vm.mixer_show_io = !self.vm.mixer_show_io;
        } else if id == device_dock::ID_MIX_TOGGLE_SENDS {
            self.vm.mixer_show_sends = !self.vm.mixer_show_sends;
        } else if id == device_dock::ID_MIX_TOGGLE_INSERTS {
            self.vm.mixer_show_inserts = !self.vm.mixer_show_inserts;
        } else if id == comping::ID_COMP_FLATTEN {
            actions.push(V2Action::FlattenComp);
        } else if id == comping::ID_COMP_NEW_CLIP {
            actions.push(V2Action::BounceCompNewClip);
        } else if id == comping::ID_COMP_RULER {
            if let (Some(cl), Some(pos)) = (comp_l, self.last_press_pos) {
                let tick = comping::comp_x_to_tick(cl, pos.x);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
        } else if id == comping::ID_COMP_ZOOM_WAVE {
            if let (Some(cl), Some(pos)) = (comp_l, self.last_press_pos) {
                let tick = comping::comp_zoom_x_to_tick(cl, pos.x);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
        } else if id == comping::ID_COMP_XFADE_BADGE {
            let existing = self
                .workspace
                .peeks
                .iter()
                .find(|p| matches!(p.target, PeekTarget::Crossfade(_)))
                .map(|p| p.id);
            if let Some(pid) = existing {
                self.workspace.update(WorkspaceMsg::ClosePeek(pid));
            } else {
                let anchor = comp_l
                    .as_ref()
                    .map(|c| c.xfade_anchor)
                    .unwrap_or(Rect::ZERO);
                self.open_peek_with_anchor(PeekTarget::Crossfade(1), anchor);
            }
        } else if id == comping::ID_COMP_MODE_COMP {
            self.vm.comp_mode = CompToolMode::Comp;
        } else if id == comping::ID_COMP_MODE_AUDITION {
            self.vm.comp_mode = CompToolMode::Audition;
        } else if id == comping::ID_COMP_MODE_TRIM {
            self.vm.comp_mode = CompToolMode::Trim;
        } else if id == comping::ID_COMP_AUTO_XFADE {
            self.vm.comp_auto_xfade = !self.vm.comp_auto_xfade;
            self.emit_comp_settings(actions);
        } else if id == comping::ID_COMP_HIDE_UNUSED {
            self.vm.comp_hide_unused = !self.vm.comp_hide_unused;
            self.emit_comp_settings(actions);
        } else if id == comping::ID_COMP_FOLLOW {
            self.vm.follow_playhead = !self.vm.follow_playhead;
            self.vm.comp_follow = self.vm.follow_playhead;
        } else if id == comping::ID_COMP_AUDITION {
            self.vm.comp_audition = !self.vm.comp_audition;
            let lane_index = self.vm.comp_audition.then_some(0);
            actions.push(V2Action::AuditionTakeLane {
                track_id: self.vm.selected_track_id,
                lane_index,
            });
        } else if id == comping::ID_COMP_ZOOM_TRANSIENT {
            self.vm.comp_zoom_tab = CompZoomTab::Transient;
        } else if id == comping::ID_COMP_ZOOM_ZERO {
            self.vm.comp_zoom_tab = CompZoomTab::ZeroCrossing;
        } else if id == comping::ID_COMP_ZOOM_SPECTRUM {
            self.vm.comp_zoom_tab = CompZoomTab::Spectrum;
        } else {
            if let Some(cl) = comp_l {
                for &(seam_idx, anchor) in &cl.xfade_badges {
                    if id == comping::ID_COMP_XFADE_BADGE_BASE.child(seam_idx as u64) {
                        let target_id = (seam_idx + 1) as u64;
                        let existing = self
                            .workspace
                            .peeks
                            .iter()
                            .find(|p| p.target == PeekTarget::Crossfade(target_id))
                            .map(|p| p.id);
                        if let Some(pid) = existing {
                            self.workspace.update(WorkspaceMsg::ClosePeek(pid));
                        } else {
                            self.open_peek_with_anchor(PeekTarget::Crossfade(target_id), anchor);
                        }
                        return true;
                    }
                }
            }
            for (idx, take) in self.vm.comp_takes.iter().enumerate() {
                if id == comping::ID_COMP_TAKE_SOLO_BASE.child(take.id)
                    || id == comping::ID_COMP_TAKE_BASE.child(take.id)
                {
                    let next_solo = !take.solo;
                    for (j, t) in self.vm.comp_takes.iter_mut().enumerate() {
                        t.solo = next_solo && j == idx;
                    }
                    actions.push(V2Action::AuditionTakeLane {
                        track_id: self.vm.selected_track_id,
                        lane_index: next_solo.then_some(idx),
                    });
                    return true;
                }
            }
            return false;
        }
        true
    }

    pub(crate) fn show_inspected_device(&mut self, did: u64, actions: &mut Vec<V2Action>) {
        if !self.workspace.bottom_open || self.workspace.bottom_tab != BottomTab::Devices {
            self.workspace
                .update(WorkspaceMsg::SetBottomTab(BottomTab::Devices));
        }
        if self.vm.open_device_graph_id.take().is_some() {
            self.cancel_graph_interaction(actions);
            actions.push(V2Action::SetDeviceGraphView(None));
        }
        self.vm.selected_device_id = did;
        self.reveal_selected_device();
        actions.push(V2Action::SelectDevice(did));
    }

    pub(super) fn handle_device_click(
        &mut self,
        id: WidgetId,
        click_count: u8,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        if self.hits.get(device_dock::ID_RACK_POSITION).is_some() {
            if let Some(did) = device_dock::rack_target(&self.vm, id) {
                self.show_inspected_device(did, actions);
                self.input
                    .set_focus(Some(device_dock::ID_RACK_POSITION), &mut Vec::new());
                return;
            }
        }
        if click_count < 2 && !self.input.mods.shift {
            if let Some(device) = self
                .vm
                .devices
                .iter()
                .find(|d| id == inspector::ID_DEVICE_ROW_BASE.child(d.id))
            {
                self.show_inspected_device(device.id, actions);
                return;
            }
        }
        for dev in &mut self.vm.devices {
            let did = dev.id;
            if id == device_dock::ID_DEV_CARD_BASE.child(did)
                || id == inspector::ID_DEVICE_ROW_BASE.child(did)
            {
                self.vm.selected_device_id = did;
                actions.push(V2Action::SelectDevice(did));
                if click_count >= 2 || self.input.mods.shift {
                    let anchor = dock_l
                        .as_ref()
                        .and_then(|dl| dl.cards.iter().find(|c| c.device_id == did).map(|c| c.rect))
                        .or_else(|| self.hits.get(id).map(|h| h.rect))
                        .unwrap_or(Rect::ZERO);
                    self.open_peek_with_anchor(PeekTarget::Device(did), anchor);
                    actions.push(V2Action::OpenDevicePeek(did));
                }
                return;
            }
            if id == device_dock::ID_DEV_BYPASS_BASE.child(did) {
                dev.enabled = !dev.enabled;
                actions.push(V2Action::ToggleDeviceBypass(did));
                return;
            }
            if id == device_dock::ID_DEV_PRESET_BASE.child(did) {
                self.popover = if self.popover == ActivePopover::DevicePresetMenu(did) {
                    ActivePopover::None
                } else {
                    ActivePopover::DevicePresetMenu(did)
                };
                return;
            }
            if click_count >= 2
                && (id == device_dock::ID_EQ_CURVE_BASE.child(did)
                    || (0..16_u64).any(|b| id == device_dock::ID_EQ_NODE_BASE.child(did * 16 + b)))
            {
                actions.extend(device_dock::apply_eq_band_double_click(dev));
                return;
            }
            if click_count >= 2 {
                for p in &mut dev.params {
                    if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                        || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                    {
                        if let Some(def) = knob_double_click_reset(click_count, p.default) {
                            p.value = def;
                            p.readout = format_param_readout(&self.vm.device_units, did, p, def);
                            actions.push(V2Action::SetDeviceParam {
                                device_id: did,
                                param_id: p.id,
                                param_key: p.key.clone(),
                                value: def,
                                phase: ControlPhase::End,
                            });
                        }
                        return;
                    }
                }
            }
            for (m, wave) in [
                OscWave::Saw,
                OscWave::Square,
                OscWave::Triangle,
                OscWave::Sine,
            ]
            .into_iter()
            .enumerate()
            {
                if id == device_dock::ID_WAVE_BASE.child(did * 16 + m as u64) {
                    dev.osc_wave = wave;
                    let (pid, pkey) = dev
                        .params
                        .iter()
                        .find(|p| p.key.contains("wave"))
                        .map_or((0, "waveform".to_owned()), |p| (p.id, p.key.clone()));
                    actions.push(V2Action::SetDeviceParam {
                        device_id: did,
                        param_id: pid,
                        param_key: pkey,
                        value: m as f32 / 3.0,
                        phase: ControlPhase::End,
                    });
                    return;
                }
            }
            for (m, fm) in [
                FilterMode::LowPass24,
                FilterMode::LowPass12,
                FilterMode::BandPass,
                FilterMode::HighPass,
            ]
            .into_iter()
            .enumerate()
            {
                if id == device_dock::ID_FILTER_BASE.child(did * 16 + m as u64) {
                    if dev.kind == DeviceKindVm::TiltEq {
                        dev.tilt_linear = m == 0;
                        actions.push(V2Action::SetDeviceParam {
                            device_id: did,
                            param_id: 0,
                            param_key: "tilt_mode".to_owned(),
                            value: m as f32,
                            phase: ControlPhase::End,
                        });
                    } else {
                        dev.filter_mode = fm;
                        actions.push(V2Action::SetDeviceParam {
                            device_id: did,
                            param_id: 0,
                            param_key: "filter_mode".to_owned(),
                            value: m as f32 / 3.0,
                            phase: ControlPhase::End,
                        });
                    }
                    return;
                }
            }
        }
    }
}
