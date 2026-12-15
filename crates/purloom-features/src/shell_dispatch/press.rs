//! Pointer press/release dispatch helpers for `V2Workbench`.

use purloom_gfx::{Point, Rect};
use purloom_ui_core::{springs, Modifiers, PointerButton, WidgetId, PPQ};
use purloom_widgets::{db_to_fader_norm, fader_norm_to_db};

use crate::arranger::{self, ArrangerLayout};
use crate::automation_curve::{AutomationHandle, AutomationPlot};
use crate::comping::{self, CompLayout};
use crate::device_dock::{self, DockLayout};
use crate::inspector;
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll::{self, PianoRollLayout};
use crate::shell::{
    V2Workbench, ANIM_PRESS, ID_PEEK_XFADE_LEN, ID_SPLIT_BOTTOM, ID_SPLIT_LEFT, ID_SPLIT_RIGHT,
};
use crate::sidebar;
use crate::snapshot::{EditTool, ExprLaneKind, MidiNoteVm, TrackKindVm, V2Action};
use crate::topbar;

use super::{snap_ticks_from_label, ActiveDrag, MIXER_FADER_CAP_H};

fn fader_slot_for_rect(fader_rect: Rect) -> Rect {
    Rect::new(
        fader_rect.x,
        fader_rect.y + 4.0,
        fader_rect.width,
        (fader_rect.height - 8.0).max(16.0),
    )
}

fn note_expr_domain_value(note: &MidiNoteVm, lane: ExprLaneKind) -> f32 {
    match lane {
        ExprLaneKind::Velocity => f32::from(note.velocity),
        ExprLaneKind::Chance => note.chance,
        ExprLaneKind::Gain => note.gain_db,
        ExprLaneKind::Pan => note.pan,
        ExprLaneKind::Timbre => note.timbre,
        ExprLaneKind::Pressure => note.pressure,
        ExprLaneKind::Pitch => note.pitch_bend_cents,
    }
}

impl V2Workbench {
    pub(super) fn trigger_press_spring(&mut self) {
        if self.workspace.reduced_motion {
            self.springs.set(ANIM_PRESS, 1.0);
        } else {
            self.springs.set(ANIM_PRESS, 0.0);
            self.springs.animate_to(ANIM_PRESS, 1.0, springs::press());
        }
    }

    pub(super) fn release_press_spring(&mut self) {
        if self.workspace.reduced_motion {
            self.springs.set(ANIM_PRESS, 0.0);
        } else if self.springs.get(ANIM_PRESS).is_some() {
            self.springs.animate_to(ANIM_PRESS, 0.0, springs::press());
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_press(
        &mut self,
        id: WidgetId,
        pos: Point,
        button: PointerButton,
        mods: Modifiers,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        if button == PointerButton::Secondary {
            self.context_menu = self.handle_secondary_press(id, pos, arr_l, pr_l, dock_l, actions);
            return;
        }
        if id == crate::device_dock::ID_DOCK_SCROLLBAR {
            if button == PointerButton::Primary {
                self.begin_dock_thumb_drag(pos, dock_l);
            }
            return;
        }
        if id == topbar::ID_BPM_FIELD {
            self.drag = Some(ActiveDrag::Bpm {
                start_bpm: self.vm.bpm,
                cur_bpm: self.vm.bpm,
            });
            return;
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            self.drag = Some(ActiveDrag::Groove {
                start_pct: self.vm.groove_pct,
                cur_pct_f: self.vm.groove_pct as f32,
                cur_pct: self.vm.groove_pct,
            });
            return;
        }
        if id == topbar::ID_POS_FIELD {
            self.drag = Some(ActiveDrag::PlayheadScrub {
                start_tick: self.vm.playhead_tick,
                cur_tick: self.vm.playhead_tick,
            });
            return;
        }
        if id == arranger::ID_RULER {
            if button == PointerButton::Middle {
                self.drag = Some(ActiveDrag::TimelinePan {
                    start_origin_tick: self.vm.arranger_origin_tick,
                    start_scroll_y: self.vm.arranger_scroll_y,
                });
                return;
            }
            let start_tick = self.vm.playhead_tick;
            if let Some(al) = arr_l {
                let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
            self.drag = Some(ActiveDrag::Ruler { start_tick });
            return;
        }
        if id == arranger::ID_MINIMAP {
            let start_tick = self.vm.playhead_tick;
            let start_origin_tick = self.vm.arranger_origin_tick;
            if let Some(al) = arr_l {
                self.scrub_minimap_to(al, pos.x, actions);
            }
            self.drag = Some(ActiveDrag::MinimapScrub {
                start_tick,
                start_origin_tick,
            });
            return;
        }
        if id == arranger::ID_TIMELINE {
            if button == PointerButton::Middle {
                self.drag = Some(ActiveDrag::TimelinePan {
                    start_origin_tick: self.vm.arranger_origin_tick,
                    start_scroll_y: self.vm.arranger_scroll_y,
                });
                return;
            }
            if button == PointerButton::Primary && self.vm.edit_tool == EditTool::Range {
                if let Some(al) = arr_l {
                    if let Some(row) = al
                        .rows
                        .iter()
                        .find(|r| !r.is_auto_lane && pos.y >= r.lane.y && pos.y <= r.lane.bottom())
                    {
                        let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                        let anchor_tick = if self.vm.arr_snap_enabled && !mods.shift {
                            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                            al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                        } else {
                            raw_tick
                        };
                        let prev_range = self.arranger_range;
                        self.arranger_range = Some((row.track_id, anchor_tick, anchor_tick));
                        self.drag = Some(ActiveDrag::RangeSelect {
                            track_id: row.track_id,
                            anchor_tick,
                            prev_range,
                        });
                    }
                }
                return;
            }
            if button == PointerButton::Primary && self.vm.edit_tool == EditTool::Draw {
                if let Some(al) = arr_l {
                    if let Some(row) = al.rows.iter().find(|r| {
                        !r.is_auto_lane
                            && pos.y >= r.lane.y
                            && pos.y <= r.lane.bottom()
                            && self
                                .vm
                                .tracks
                                .iter()
                                .find(|t| t.id == r.track_id)
                                .is_some_and(|t| t.kind != TrackKindVm::Group)
                    }) {
                        let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                        let start_tick = if self.vm.arr_snap_enabled && !mods.shift {
                            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                            al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                        } else {
                            raw_tick
                        };
                        self.drag = Some(ActiveDrag::ClipDraw {
                            track_id: row.track_id,
                            start_tick,
                            cur_len_ticks: self.vm.bar_ticks(),
                            lane_rect: row.lane,
                        });
                    }
                }
                return;
            }
        }
        if id == comping::ID_COMP_RULER || id == comping::ID_COMP_ZOOM_WAVE {
            let start_tick = self.vm.playhead_tick;
            let is_zoom = id == comping::ID_COMP_ZOOM_WAVE;
            if let Some(cl) = comp_l {
                let tick = if is_zoom {
                    comping::comp_zoom_x_to_tick(cl, pos.x)
                } else {
                    comping::comp_x_to_tick(cl, pos.x)
                };
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
            self.drag = Some(ActiveDrag::CompRuler {
                start_tick,
                is_zoom,
            });
            return;
        }
        if id == inspector::ID_INSP_CLIP_GAIN
            || id == device_dock::ID_CLIP_DOCK_GAIN
            || id == comping::ID_COMP_SCRUB_GAIN
        {
            let is_comp = id == comping::ID_COMP_SCRUB_GAIN;
            let (cid, cur_db) =
                self.vm
                    .clip_edit_target()
                    .map_or((0, self.vm.comp_clip_gain_db), |c| {
                        let db = if is_comp && self.vm.comp_clip_gain_db.abs() > 1e-4 {
                            self.vm.comp_clip_gain_db
                        } else {
                            c.gain_db
                        };
                        (c.id, db)
                    });
            if cid != 0 || is_comp {
                self.drag = Some(ActiveDrag::ClipGain {
                    clip_id: cid,
                    is_comp,
                    start_db: cur_db,
                    cur_db,
                });
            }
            return;
        }
        if id == inspector::ID_INSP_CLIP_TRANSPOSE || id == device_dock::ID_CLIP_DOCK_TRANSPOSE {
            if let Some(c) = self.vm.clip_edit_target() {
                self.drag = Some(ActiveDrag::ClipTranspose {
                    clip_id: c.id,
                    start_st: c.transpose,
                    cur_st_f: c.transpose as f32,
                    cur_st: c.transpose,
                });
            }
            return;
        }
        if id == device_dock::ID_CLIP_DOCK_FADE_IN
            || id == device_dock::ID_CLIP_DOCK_FADE_OUT
            || id == comping::ID_COMP_SCRUB_FADE_IN
            || id == comping::ID_COMP_SCRUB_FADE_OUT
        {
            let is_fade_in =
                id == device_dock::ID_CLIP_DOCK_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_IN;
            let is_comp =
                id == comping::ID_COMP_SCRUB_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_OUT;
            let ms_per_tick = 60_000.0 / (self.vm.bpm.max(20.0) * PPQ);
            let (cid, cur_ticks) = self.vm.clip_edit_target().map_or((0, 0.0), |c| {
                (
                    c.id,
                    if is_fade_in {
                        c.fade_in_ticks
                    } else {
                        c.fade_out_ticks
                    },
                )
            });
            let cur_ms = if is_comp {
                let v = if is_fade_in {
                    self.vm.comp_fade_in_ms
                } else {
                    self.vm.comp_fade_out_ms
                };
                if v > 0.0 {
                    v
                } else {
                    (cur_ticks * ms_per_tick) as f32
                }
            } else {
                (cur_ticks * ms_per_tick) as f32
            };
            self.drag = Some(ActiveDrag::ClipFade {
                clip_id: cid,
                is_fade_in,
                is_comp,
                start_ticks: cur_ticks,
                start_ms: cur_ms,
                cur_ticks,
                cur_ms,
            });
            return;
        }
        if id == comping::ID_COMP_SCRUB_XFADE || id == ID_PEEK_XFADE_LEN {
            self.drag = Some(ActiveDrag::CompXfade {
                start_ms: self.vm.comp_crossfade_ms,
                cur_ms: self.vm.comp_crossfade_ms,
            });
            return;
        }
        if id == ID_SPLIT_LEFT {
            self.drag = Some(ActiveDrag::SplitLeft {
                start_w: self.workspace.left_width,
            });
            return;
        }
        if id == ID_SPLIT_RIGHT {
            self.drag = Some(ActiveDrag::SplitRight {
                start_w: self.workspace.right_width,
            });
            return;
        }
        if id == ID_SPLIT_BOTTOM {
            self.drag = Some(ActiveDrag::SplitBottom {
                start_h: self.workspace.bottom_height,
            });
            return;
        }
        for pl in peek_ls {
            if id == peek::ID_PEEK_HEADER_BASE.child(pl.id) {
                if let Some(p) = self.workspace.peeks.iter().find(|p| p.id == pl.id) {
                    self.drag = Some(ActiveDrag::Peek {
                        peek_id: pl.id,
                        start_offset: p.offset,
                    });
                }
                return;
            }
        }
        if let Some(cl) = comp_l {
            for &(tid, lane_rect) in &cl.take_lanes {
                if id == comping::ID_COMP_TAKE_BASE.child(tid) {
                    if let Some(lane_index) = self.vm.comp_takes.iter().position(|t| t.id == tid) {
                        self.drag = Some(ActiveDrag::CompSwipe {
                            track_id: self.vm.selected_track_id,
                            lane_index,
                            lane_rect,
                            start_x: pos.x.clamp(lane_rect.x, lane_rect.right()),
                            cur_x: pos.x.clamp(lane_rect.x, lane_rect.right()),
                        });
                    }
                    return;
                }
            }
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                let clip_rect = arr_l
                    .as_ref()
                    .and_then(|al| {
                        al.clip_rects
                            .iter()
                            .find(|&&(cid, _)| cid == clip.id)
                            .map(|&(_, r)| r)
                    })
                    .unwrap_or(Rect::ZERO);
                if self.vm.edit_tool == EditTool::Range {
                    if let Some(al) = arr_l {
                        let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                        let anchor_tick = if self.vm.arr_snap_enabled && !mods.shift {
                            let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                            al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                        } else {
                            raw_tick
                        };
                        let prev_range = self.arranger_range;
                        self.arranger_range = Some((clip.track_id, anchor_tick, anchor_tick));
                        self.drag = Some(ActiveDrag::RangeSelect {
                            track_id: clip.track_id,
                            anchor_tick,
                            prev_range,
                        });
                        return;
                    }
                }
                if !mods.alt && clip.audio_trim.is_some() {
                    self.clip_gesture = super::ClipDragSession::held_edge(
                        &self.vm,
                        clip.id,
                        pos,
                        clip.start_tick,
                        clip_rect,
                    );
                }
                self.drag = Some(ActiveDrag::Clip {
                    clip_id: clip.id,
                    start_tick: clip.start_tick,
                    cur_tick: clip.start_tick,
                    duplicate: mods.alt,
                    drop_track: None,
                    clip_rect,
                });
                return;
            }
        }
        if let Some(dl) = dock_l {
            for card in &dl.cards {
                let hit_eq = id == device_dock::ID_EQ_CURVE_BASE.child(card.device_id)
                    || card.eq_node_rects.iter().any(|&(band_idx, _)| {
                        id == device_dock::ID_EQ_NODE_BASE
                            .child(card.device_id * 16 + band_idx as u64)
                    });
                if hit_eq {
                    if let Some(dev) = self.vm.devices.iter().find(|d| d.id == card.device_id) {
                        if let Some(sess) = self.eq_interactive.begin_drag(card, dev, pos) {
                            self.drag = Some(ActiveDrag::EqBand {
                                device_id: sess.device_id,
                            });
                            return;
                        }
                    }
                }
            }
        }
        for dev in &self.vm.devices {
            if let Some(cont) = &dev.container {
                for layer in &cont.layers {
                    if let Some(gid) = layer.gain_node_id {
                        if id
                            == device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((dev.id << 24) ^ gid)
                        {
                            self.drag = Some(ActiveDrag::Knob {
                                device_id: gid,
                                param_id: 0,
                                param_key: "gain_db".to_owned(),
                                start_val: layer.gain_norm,
                                cur_val: layer.gain_norm,
                                start_readout: crate::snapshot::format_container_layer_gain_db(
                                    layer.gain_norm,
                                ),
                            });
                            return;
                        }
                    }
                }
            }
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    if mods.alt {
                        let knob_rect = self.hits.get(id).map_or(Rect::ZERO, |h| h.rect);
                        let cur_mod = p.mod_range.unwrap_or(0.0);
                        self.drag = Some(ActiveDrag::KnobMod {
                            device_id: dev.id,
                            param_id: p.id,
                            param_key: p.key.clone(),
                            knob_rect,
                            start_mod: p.mod_range,
                            cur_mod,
                        });
                    } else {
                        self.drag = Some(ActiveDrag::Knob {
                            device_id: dev.id,
                            param_id: p.id,
                            param_key: p.key.clone(),
                            start_val: p.value,
                            cur_val: p.value,
                            start_readout: p.readout.clone(),
                        });
                    }
                    return;
                }
            }
        }
        let sel_tid = self.vm.selected_track_id;
        for (send_idx, s) in self.vm.sends.iter().enumerate() {
            if id == inspector::ID_SEND_KNOB_BASE.child(s.id) {
                self.drag = Some(ActiveDrag::SendKnob {
                    track_id: sel_tid,
                    send_idx,
                    send_id: s.id,
                    start_norm: s.norm,
                    start_db: s.db,
                    cur_norm: s.norm,
                    cur_db: s.db,
                });
                return;
            }
        }
        for item in &self.vm.browser_items {
            if id == sidebar::ID_ITEM_BASE.child(item.id) {
                self.drag = Some(ActiveDrag::BrowserItem {
                    item_id: item.id,
                    name: item.name.clone(),
                });
                return;
            }
        }
        if let Some(pl) = pr_l.as_ref().filter(|_| button == PointerButton::Primary) {
            if id == piano_roll::ID_PR_GRID && self.vm.edit_tool == EditTool::Draw {
                let note = pl.note_at(&self.vm, pos);
                self.drag = Some(ActiveDrag::NoteDraw {
                    clip_id: self.vm.selected_clip_id,
                    start_tick: note.start_tick,
                    key: note.key,
                    cur_len_ticks: note.length_ticks,
                });
                return;
            }
            for &(nid, nr) in &pl.note_rects {
                if id == piano_roll::ID_PR_NOTE_BASE.child(nid) {
                    if self.vm.edit_tool == EditTool::Slice {
                        return;
                    }
                    if let Some(note) = self.vm.midi_notes.iter().find(|n| n.id == nid) {
                        let start_t = (f64::from(note.start_beat) * PPQ).round() as i64;
                        let len_t = (f64::from(note.len_beats) * PPQ).round().max(1.0) as i64;
                        let k = note.pitch.clamp(0, 127) as u8;
                        let resize_right = nr.width > 12.0 && pos.x >= nr.right() - 6.0;
                        self.drag = Some(ActiveDrag::NoteEdit {
                            clip_id: self.vm.selected_clip_id,
                            note_id: nid,
                            orig_start_tick: start_t,
                            orig_len_ticks: len_t,
                            orig_key: k,
                            cur_start_tick: start_t,
                            cur_len_ticks: len_t,
                            cur_key: k,
                            resize_right,
                        });
                        return;
                    }
                }
            }
            for &(nid, pt_idx, _) in &pl.expr_points {
                if id
                    == piano_roll::ID_PR_EXPR_POINT_BASE
                        .child(piano_roll::expr_point_child_id(nid, pt_idx))
                {
                    if let Some(note) = self.vm.midi_notes.iter().find(|n| n.id == nid) {
                        let lane = self.vm.expr_lane;
                        let orig_val = note_expr_domain_value(note, lane);
                        self.drag = Some(ActiveDrag::NoteExpr {
                            clip_id: self.vm.selected_clip_id,
                            note_id: nid,
                            lane,
                            plot: pl.expr_plot,
                            point_idx: Some(pt_idx),
                            orig_vel: note.velocity,
                            cur_vel: note.velocity,
                            orig_val,
                            cur_val: orig_val,
                            orig_mpe_curve: note.mpe_curve.clone(),
                        });
                        return;
                    }
                }
            }
            for note in &self.vm.midi_notes {
                if id == piano_roll::ID_PR_EXPR_STEM_BASE.child(note.id) {
                    let lane = self.vm.expr_lane;
                    let orig_val = note_expr_domain_value(note, lane);
                    self.drag = Some(ActiveDrag::NoteExpr {
                        clip_id: self.vm.selected_clip_id,
                        note_id: note.id,
                        lane,
                        plot: pl.expr_plot,
                        point_idx: None,
                        orig_vel: note.velocity,
                        cur_vel: note.velocity,
                        orig_val,
                        cur_val: orig_val,
                        orig_mpe_curve: note.mpe_curve.clone(),
                    });
                    return;
                }
            }
            if id == piano_roll::ID_PR_EXPR_PLOT {
                let target_note = self.vm.midi_notes.iter().find(|n| n.selected).or_else(|| {
                    let beat_w = pl.beat_width();
                    let beat = (pos.x - pl.expr_plot.x) / beat_w;
                    self.vm.midi_notes.iter().min_by(|a, b| {
                        (a.start_beat - beat)
                            .abs()
                            .total_cmp(&(b.start_beat - beat).abs())
                    })
                });
                if let Some(note) = target_note {
                    let lane = self.vm.expr_lane;
                    let orig_val = note_expr_domain_value(note, lane);
                    self.drag = Some(ActiveDrag::NoteExpr {
                        clip_id: self.vm.selected_clip_id,
                        note_id: note.id,
                        lane,
                        plot: pl.expr_plot,
                        point_idx: None,
                        orig_vel: note.velocity,
                        cur_vel: note.velocity,
                        orig_val,
                        cur_val: orig_val,
                        orig_mpe_curve: note.mpe_curve.clone(),
                    });
                    return;
                }
            }
            if id == piano_roll::ID_PR_AUTO_PLOT {
                if self.vm.piano_roll_track().is_none() {
                    return;
                }
                let plot = AutomationPlot::piano(pl, &self.vm);
                if let Some(handle) = AutomationHandle::begin(plot, &self.vm, pos) {
                    self.drag = Some(ActiveDrag::AutoHandle(handle));
                    return;
                }
                let (tick, val) = plot.read(pos);
                self.drag = Some(ActiveDrag::PrAutoPoint {
                    clip_id: self.vm.selected_clip_id,
                    plot,
                    start_points: self.vm.piano_roll_auto.clone(),
                    cur_tick: tick,
                    cur_val: val,
                });
                return;
            }
        }
        if let Some(al) = arr_l {
            for row in &al.rows {
                if row.is_auto_lane && id == arranger::ID_AUTO_LANE_BASE.child(row.track_id) {
                    let Some(track) = self.vm.tracks.iter().find(|t| t.id == row.track_id) else {
                        return;
                    };
                    let plot = AutomationPlot::track(row.lane, &al.viewport, track);
                    if let Some(handle) = AutomationHandle::arranger(plot, track, pos) {
                        self.drag = Some(ActiveDrag::AutoHandle(handle));
                        return;
                    }
                    let start_points = track.auto_points.clone();
                    let (tick, val) = plot.read(pos);
                    let tick = tick.max(0.);
                    self.drag = Some(ActiveDrag::AutoPoint {
                        track_id: row.track_id,
                        plot,
                        start_points,
                        cur_tick: tick,
                        cur_val: val,
                    });
                    return;
                }
                if id == arranger::ID_GAIN_BASE.child(row.track_id) {
                    if let Some(sr) = row.gain_slider {
                        let cur_db = self
                            .vm
                            .tracks
                            .iter()
                            .find(|t| t.id == row.track_id)
                            .map_or(0.0, |t| t.gain_db);
                        let cur_norm = db_to_fader_norm(cur_db);
                        let usable = sr.width.max(1.0);
                        let grab_x = pos.x - (sr.x + cur_norm * usable);
                        self.drag = Some(ActiveDrag::TrackGain {
                            track_id: row.track_id,
                            slider: sr,
                            grab_x,
                            start_db: cur_db,
                            cur_norm,
                            cur_db,
                        });
                        return;
                    }
                }
            }
        }
        if let Some(mx) = dock_l.as_ref().and_then(|d| d.mixer.as_ref()) {
            for st in &mx.strips {
                let tr_opt = self.vm.tracks.iter().find(|t| t.id == st.track_id);
                if id == mixer::ID_MIX_FADER_BASE.child(st.track_id) {
                    let cur_db = tr_opt.map_or(0.0, |t| t.gain_db);
                    let slot = fader_slot_for_rect(st.fader_rect);
                    let usable = (slot.height - MIXER_FADER_CAP_H).max(1.0);
                    let cur_norm = db_to_fader_norm(cur_db);
                    let cap_top = slot.y + (1.0 - cur_norm) * usable;
                    let grab_y = pos.y - cap_top;
                    self.drag = Some(ActiveDrag::Fader {
                        track_id: st.track_id,
                        slot,
                        grab_y,
                        start_db: cur_db,
                        cur_norm,
                        cur_db,
                    });
                    return;
                }
                if id == mixer::ID_MIX_PAN_BASE.child(st.track_id) {
                    let pan = tr_opt.map_or(0.0, |t| t.pan);
                    self.drag = Some(ActiveDrag::TrackPan {
                        track_id: st.track_id,
                        start_pan: pan,
                        cur_pan: pan,
                    });
                    return;
                }
                if id == mixer::ID_MIX_FX_BASE.child(st.track_id) {
                    let norm = tr_opt.map_or(0.0, |t| t.fx_send);
                    let db = fader_norm_to_db(norm);
                    self.drag = Some(ActiveDrag::SendKnob {
                        track_id: st.track_id,
                        send_idx: 0,
                        send_id: 0,
                        start_norm: norm,
                        start_db: db,
                        cur_norm: norm,
                        cur_db: db,
                    });
                    return;
                }
                if id == mixer::ID_MIX_ROOM_BASE.child(st.track_id) {
                    let norm = tr_opt.map_or(0.0, |t| t.room_send);
                    let db = fader_norm_to_db(norm);
                    self.drag = Some(ActiveDrag::SendKnob {
                        track_id: st.track_id,
                        send_idx: 1,
                        send_id: 0,
                        start_norm: norm,
                        start_db: db,
                        cur_norm: norm,
                        cur_db: db,
                    });
                    return;
                }
            }
        }
    }
}
