//! Esc drag revert helpers for `V2Workbench`.

use purloom_ui_core::{WorkspaceMsg, PPQ};

use crate::shell::{V2Workbench, ANIM_ARR_OVERSCROLL};
use crate::snapshot::{ControlPhase, ExprLaneKind, V2Action};

use super::ActiveDrag;

impl V2Workbench {
    pub(super) fn revert_canceled_drag(&mut self, drag: ActiveDrag, actions: &mut Vec<V2Action>) {
        match drag {
            ActiveDrag::Bpm { start_bpm, .. } => {
                self.vm.bpm = start_bpm;
                actions.push(V2Action::SetBpm {
                    bpm: start_bpm,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::Groove { start_pct, .. } => {
                self.vm.groove_pct = start_pct;
                actions.push(V2Action::SetGroovePct {
                    pct: start_pct,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::PlayheadScrub { start_tick, .. }
            | ActiveDrag::Ruler { start_tick }
            | ActiveDrag::CompRuler { start_tick, .. } => {
                self.vm.playhead_tick = start_tick;
                actions.push(V2Action::SetPlayheadTick(start_tick));
            }
            ActiveDrag::MinimapScrub {
                start_tick,
                start_origin_tick,
            } => {
                self.vm.playhead_tick = start_tick;
                self.vm.arranger_origin_tick = start_origin_tick;
                actions.push(V2Action::SetPlayheadTick(start_tick));
            }
            ActiveDrag::TimelinePan {
                start_origin_tick,
                start_scroll_y,
            } => {
                self.vm.arranger_origin_tick = start_origin_tick;
                self.vm.arranger_overscroll_tick = 0.0;
                self.vm.arranger_scroll_y = start_scroll_y;
                self.springs.remove(ANIM_ARR_OVERSCROLL);
            }
            ActiveDrag::RangeSelect { prev_range, .. } => {
                self.arranger_range = prev_range;
            }
            ActiveDrag::Clip {
                clip_id,
                start_tick,
                duplicate: false,
                ..
            } => {
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.start_tick = start_tick;
                }
                actions.push(V2Action::MoveClip {
                    clip_id,
                    start_tick,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::AutoPoint {
                track_id,
                start_points,
                cur_tick,
                cur_val,
                ..
            } => {
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.auto_points = start_points;
                }
                actions.push(V2Action::SetTrackAutoPoint {
                    track_id,
                    tick: cur_tick,
                    value: cur_val,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::PrAutoHandle(handle) => {
                handle.finish(&mut self.vm, false);
            }
            ActiveDrag::PrAutoPoint {
                clip_id,
                start_points,
                cur_tick,
                cur_val,
                ..
            } => {
                if let Some(clip) = self.vm.clips.iter().find(|c| c.id == clip_id) {
                    if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == clip.track_id) {
                        t.auto_points.clone_from(&start_points);
                    }
                }
                if self.vm.selected_clip_id == clip_id {
                    self.vm.piano_roll_auto = start_points;
                }
                actions.push(V2Action::SetPianoRollAutoPoint {
                    clip_id,
                    tick: cur_tick,
                    value: cur_val,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                start_val,
                start_readout,
                ..
            } => {
                let mut restored = false;
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.value = start_val;
                        p.readout = start_readout;
                        restored = true;
                    }
                }
                if !restored {
                    for dev in &mut self.vm.devices {
                        if let Some(cont) = dev.container.as_mut() {
                            if let Some(layer) = cont
                                .layers
                                .iter_mut()
                                .find(|l| l.gain_node_id == Some(device_id))
                            {
                                layer.gain_norm = start_val;
                                break;
                            }
                        }
                    }
                }
                actions.push(V2Action::SetDeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    value: start_val,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::EqBand { device_id } => {
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    self.eq_interactive.cancel_drag(dev);
                } else {
                    self.eq_interactive.dragging = None;
                }
                actions.push(V2Action::EndEqBandDrag {
                    device_id,
                    cancel: true,
                });
            }
            ActiveDrag::KnobMod {
                device_id,
                param_id,
                param_key,
                start_mod,
                ..
            } => {
                self.frame_mod_ring = None;
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.mod_range = start_mod;
                    }
                }
                actions.push(V2Action::SetDeviceParamModRange {
                    device_id,
                    param_id,
                    param_key,
                    mod_range: start_mod,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::Fader {
                track_id, start_db, ..
            }
            | ActiveDrag::TrackGain {
                track_id, start_db, ..
            } => {
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = start_db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db: start_db,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::TrackPan {
                track_id,
                start_pan,
                ..
            } => {
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.pan = start_pan;
                }
                actions.push(V2Action::SetTrackPan {
                    track_id,
                    pan: start_pan,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::SendKnob {
                track_id,
                send_idx,
                send_id,
                start_norm,
                start_db,
                ..
            } => {
                if send_id != 0 {
                    if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == send_id) {
                        s.norm = start_norm;
                        s.db = start_db;
                    }
                }
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    if send_idx == 0 {
                        t.fx_send = start_norm;
                    } else if send_idx == 1 {
                        t.room_send = start_norm;
                    }
                }
                actions.push(V2Action::SetSendGainDb {
                    track_id,
                    send_idx,
                    db: start_db,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::ClipGain {
                clip_id,
                is_comp,
                start_db,
                ..
            } => {
                if is_comp {
                    self.vm.comp_clip_gain_db = start_db;
                }
                let (fi, fo) = if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.gain_db = start_db;
                    (c.fade_in_ticks, c.fade_out_ticks)
                } else {
                    (0.0, 0.0)
                };
                if is_comp {
                    actions.push(V2Action::SetCompClipFades {
                        clip_id,
                        gain_db: start_db,
                        fade_in_ticks: fi,
                        fade_out_ticks: fo,
                        phase: ControlPhase::Cancel,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(start_db),
                        transpose: None,
                        phase: ControlPhase::Cancel,
                    });
                }
            }
            ActiveDrag::ClipTranspose {
                clip_id, start_st, ..
            } => {
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.transpose = start_st;
                }
                actions.push(V2Action::SetClipProperties {
                    clip_id,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(start_st),
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::ClipFade {
                clip_id,
                is_fade_in,
                is_comp,
                start_ticks,
                start_ms,
                ..
            } => {
                if is_comp {
                    if is_fade_in {
                        self.vm.comp_fade_in_ms = start_ms;
                    } else {
                        self.vm.comp_fade_out_ms = start_ms;
                    }
                }
                let (gain_db, fi, fo) =
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                        if is_fade_in {
                            c.fade_in_ticks = start_ticks;
                        } else {
                            c.fade_out_ticks = start_ticks;
                        }
                        (c.gain_db, c.fade_in_ticks, c.fade_out_ticks)
                    } else {
                        (self.vm.comp_clip_gain_db, 0.0, 0.0)
                    };
                actions.push(V2Action::SetCompClipFades {
                    clip_id,
                    gain_db,
                    fade_in_ticks: fi,
                    fade_out_ticks: fo,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::CompXfade { start_ms, .. } => {
                self.vm.comp_crossfade_ms = start_ms;
                self.emit_comp_settings(actions);
            }
            ActiveDrag::NoteEdit {
                clip_id,
                note_id,
                orig_start_tick,
                orig_len_ticks,
                orig_key,
                ..
            } => {
                if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                    n.start_beat = (orig_start_tick as f64 / PPQ) as f32;
                    n.len_beats = (orig_len_ticks as f64 / PPQ) as f32;
                    n.pitch = i32::from(orig_key);
                }
                actions.push(V2Action::EditNote {
                    clip_id,
                    note_id,
                    start_tick: orig_start_tick,
                    length_ticks: orig_len_ticks,
                    key: orig_key,
                    phase: ControlPhase::Cancel,
                });
            }
            ActiveDrag::NoteExpr {
                clip_id,
                note_id,
                lane,
                orig_vel,
                orig_val,
                orig_mpe_curve,
                ..
            } => {
                if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                    n.velocity = orig_vel;
                    n.mpe_curve = orig_mpe_curve;
                    match lane {
                        ExprLaneKind::Velocity => {}
                        ExprLaneKind::Chance => n.chance = orig_val,
                        ExprLaneKind::Gain => n.gain_db = orig_val,
                        ExprLaneKind::Pan => n.pan = orig_val,
                        ExprLaneKind::Timbre => n.timbre = orig_val,
                        ExprLaneKind::Pressure => n.pressure = orig_val,
                        ExprLaneKind::Pitch => n.pitch_bend_cents = orig_val,
                    }
                }
                if lane == ExprLaneKind::Velocity {
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id,
                        note_id,
                        velocity: orig_vel,
                        phase: ControlPhase::Cancel,
                    });
                } else {
                    actions.push(V2Action::SetNoteExpression {
                        clip_id,
                        note_id,
                        lane,
                        value: orig_val,
                        phase: ControlPhase::Cancel,
                    });
                }
            }
            ActiveDrag::Peek {
                peek_id,
                start_offset,
            } => {
                self.workspace
                    .update(WorkspaceMsg::MovePeek(peek_id, start_offset));
            }
            ActiveDrag::SplitLeft { start_w } => {
                self.workspace.update(WorkspaceMsg::ResizeLeft(start_w));
            }
            ActiveDrag::SplitRight { start_w } => {
                self.workspace.update(WorkspaceMsg::ResizeRight(start_w));
            }
            ActiveDrag::SplitBottom { start_h } => {
                self.workspace.update(WorkspaceMsg::ResizeBottom(start_h));
            }
            ActiveDrag::Clip {
                duplicate: true, ..
            }
            | ActiveDrag::ClipDraw { .. }
            | ActiveDrag::CompSwipe { .. }
            | ActiveDrag::NoteDraw { .. }
            | ActiveDrag::DockThumb { .. }
            | ActiveDrag::BrowserItem { .. } => {}
        }
    }
}
