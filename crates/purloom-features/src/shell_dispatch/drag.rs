//! Drag update/end handling and readout/snap/comp drag helpers for `V2Workbench`.

use purloom_gfx::{Point, Rect, SpringSpec};
use purloom_ui_core::{rubber_band_clamp, WorkspaceMsg, PPQ};
use purloom_widgets::{fader_norm_to_db, knob_drag_delta, scrub_delta};

use crate::arranger::{hit_smart_clip_zone, ArrangerLayout, ClipDragPreview, SmartClipZone};
use crate::comping::{self, CompLayout};
use crate::device_dock::{DockLayout, LengthDraft};
use crate::piano_roll::{self, PianoRollLayout};
use crate::shell::clicks::upsert_auto_point;
use crate::shell::{V2Workbench, ANIM_ARR_OVERSCROLL};
use crate::snapshot::{
    ControlPhase, DeviceParamVm, EditTool, ExprLaneKind, MidiNoteVm, StudioViewModel, TrackKindVm,
    V2Action,
};

use super::{audio_edge::AudioEdge, ActiveDrag, FINE_SLIDER_MUL, MIXER_FADER_CAP_H};

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClipDragSession {
    clip_id: u64,
    zone: SmartClipZone,
    audio_edge: Option<AudioEdge>,
    is_slice: bool,
    orig_start_tick: f64,
    group_move: bool,
    orig_length_ticks: f64,
    orig_fade_in_ticks: f64,
    orig_fade_out_ticks: f64,
    loop_draft: Option<LengthDraft>,
    raw_tick: f64,
    raw_fade_ticks: f64,
    anchor_tick: f64,
    cur_slice_tick: f64,
    cur_sel_lo: f64,
    cur_sel_hi: f64,
}

impl ClipDragSession {
    pub(super) fn held_edge(
        vm: &StudioViewModel,
        id: u64,
        pos: Point,
        start: f64,
        rect: Rect,
    ) -> Option<Self> {
        let session = init_clip_drag_session(vm, id, Some(pos), start, false, rect, None);
        session.audio_edge.map(|_| session)
    }
    pub(super) fn preview(&self, vm: &StudioViewModel, current: f64) -> Option<ClipDragPreview> {
        let clip = vm.clips.iter().find(|clip| clip.id == self.clip_id)?;
        if self
            .audio_edge
            .is_some_and(|edge| edge.problem(vm).is_some())
        {
            return None;
        }
        let trim = self.audio_edge.map(|e| e.tick());
        let loop_ticks = self
            .loop_draft
            .filter(|d| d.current(clip))
            .map(|d| d.preview);
        let guides = match self.zone {
            SmartClipZone::Move if !self.is_slice => {
                [Some(current), Some(current + self.orig_length_ticks)]
            }
            SmartClipZone::TrimLeft => [Some(trim.unwrap_or(clip.start_tick)), None],
            SmartClipZone::TrimRight => [
                Some(trim.unwrap_or(clip.start_tick + clip.length_ticks)),
                None,
            ],
            SmartClipZone::LoopBrace => {
                [loop_ticks.map(|ticks| clip.start_tick + ticks as f64), None]
            }
            _ => [None, None],
        };
        Some(ClipDragPreview {
            clip_id: self.clip_id,
            zone: self.zone,
            guides,
            slice: self.is_slice.then_some(self.cur_slice_tick),
            loop_ticks,
        })
    }
}

fn snap_arranger_tick(
    vm: &StudioViewModel,
    al: &ArrangerLayout,
    raw_tick: f64,
    exclude_clip_id: Option<u64>,
) -> f64 {
    let grid = snap_ticks_from_label(&vm.snap_label, vm);
    let grid_snapped = al.viewport.snap_tick(raw_tick, grid, None).max(0.0);
    let mut best = grid_snapped;
    let mut best_dist = (grid_snapped - raw_tick).abs();
    let magnet_ticks = 6.0 / al.viewport.px_per_tick.max(1e-6);

    let consider = |candidate: f64, best: &mut f64, best_dist: &mut f64| {
        if candidate >= 0.0 {
            let d = (candidate - raw_tick).abs();
            if d <= magnet_ticks && d < *best_dist {
                *best = candidate;
                *best_dist = d;
            }
        }
    };

    consider(vm.playhead_tick, &mut best, &mut best_dist);
    for c in &vm.clips {
        if Some(c.id) == exclude_clip_id {
            continue;
        }
        consider(c.start_tick, &mut best, &mut best_dist);
        consider(c.start_tick + c.length_ticks, &mut best, &mut best_dist);
    }
    best
}

fn init_clip_drag_session(
    vm: &StudioViewModel,
    clip_id: u64,
    press_pos: Option<Point>,
    start_tick: f64,
    duplicate: bool,
    clip_rect: Rect,
    px_per_tick: Option<f64>,
) -> ClipDragSession {
    let clip_opt = vm.clips.iter().find(|c| c.id == clip_id);
    let orig_len = clip_opt.map_or(vm.bar_ticks(), |c| c.length_ticks);
    let orig_fi = clip_opt.map_or(0.0, |c| c.fade_in_ticks);
    let orig_fo = clip_opt.map_or(0.0, |c| c.fade_out_ticks);
    let ppt = px_per_tick.unwrap_or_else(|| {
        if orig_len > 1.0 && clip_rect.width > 6.0 {
            f64::from(clip_rect.width) / orig_len
        } else {
            180.0 / (PPQ * 4.0)
        }
    });
    let fi_px = (orig_fi * ppt) as f32;
    let fo_px = (orig_fo * ppt) as f32;
    let is_slice = vm.edit_tool == EditTool::Slice;
    let zone = if is_slice || duplicate {
        SmartClipZone::Move
    } else if let (Some(pos), Some(clip)) = (press_pos, clip_opt) {
        hit_smart_clip_zone(clip.kind, clip_rect, pos, fi_px, fo_px)
    } else {
        SmartClipZone::Move
    };

    let press_tick = press_pos.map_or(start_tick, |p| {
        if clip_rect.width > 0.0 && ppt > 0.0 {
            (start_tick + f64::from(p.x - clip_rect.x) / ppt).max(0.0)
        } else {
            start_tick
        }
    });
    let loop_draft = clip_opt
        .filter(|_| zone == SmartClipZone::LoopBrace)
        .map(|c| LengthDraft::new(c, vm));
    let raw_tick = match zone {
        SmartClipZone::TrimLeft => start_tick,
        SmartClipZone::TrimRight => start_tick + orig_len,
        SmartClipZone::LoopBrace => loop_draft.map_or(orig_len, |d| d.preview as f64),
        SmartClipZone::TimeSelect => press_tick,
        SmartClipZone::Move | SmartClipZone::FadeIn | SmartClipZone::FadeOut => {
            if is_slice {
                press_tick
            } else {
                start_tick
            }
        }
    };
    let raw_fade_ticks = match zone {
        SmartClipZone::FadeIn => orig_fi,
        SmartClipZone::FadeOut => orig_fo,
        _ => 0.0,
    };

    ClipDragSession {
        clip_id,
        zone,
        audio_edge: clip_opt.and_then(|c| AudioEdge::new(c, zone, vm.audio_edge_scope)),
        is_slice,
        orig_start_tick: start_tick,
        group_move: zone == SmartClipZone::Move
            && vm.selected_clip_ids.contains(&vm.selected_clip_id)
            && vm.selected_clip_ids.len() > 1
            && vm.selected_clip_ids.contains(&clip_id),
        orig_length_ticks: orig_len,
        orig_fade_in_ticks: orig_fi,
        orig_fade_out_ticks: orig_fo,
        loop_draft,
        raw_tick,
        raw_fade_ticks,
        anchor_tick: press_tick,
        cur_slice_tick: press_tick,
        cur_sel_lo: press_tick,
        cur_sel_hi: press_tick,
    }
}

fn emit_clip_zone_action(
    vm: &StudioViewModel,
    clip_id: u64,
    zone: SmartClipZone,
    phase: ControlPhase,
    actions: &mut Vec<V2Action>,
) {
    let Some(c) = vm.clips.iter().find(|c| c.id == clip_id) else {
        return;
    };
    if matches!(zone, SmartClipZone::TrimLeft | SmartClipZone::TrimRight)
        && c.kind == crate::snapshot::ClipKindVm::Audio
    {
        return;
    }
    match zone {
        SmartClipZone::Move => actions.push(V2Action::MoveClip {
            clip_id,
            start_tick: c.start_tick,
            phase,
        }),
        SmartClipZone::TrimLeft => actions.push(V2Action::SetClipProperties {
            clip_id,
            start_tick: Some(c.start_tick),
            length_ticks: Some(c.length_ticks),
            source_offset_ticks: None,
            loop_enabled: None,
            loop_bars: None,
            gain_db: None,
            transpose: None,
            phase,
        }),
        SmartClipZone::TrimRight => actions.push(V2Action::SetClipProperties {
            clip_id,
            start_tick: None,
            length_ticks: Some(c.length_ticks),
            source_offset_ticks: None,
            loop_enabled: None,
            loop_bars: None,
            gain_db: None,
            transpose: None,
            phase,
        }),
        SmartClipZone::FadeIn | SmartClipZone::FadeOut => {
            actions.push(V2Action::SetCompClipFades {
                clip_id,
                gain_db: c.gain_db,
                fade_in_ticks: c.fade_in_ticks,
                fade_out_ticks: c.fade_out_ticks,
                phase,
            });
        }
        SmartClipZone::TimeSelect | SmartClipZone::LoopBrace => {}
    }
}

/// Converts a snap label into ticks for the current view model meter.
pub(crate) fn snap_ticks_from_label(label: &str, vm: &StudioViewModel) -> f64 {
    let bar_beats = (vm.bar_ticks() / PPQ).max(1.0) as f32;
    let beats = piano_roll::snap_label_to_beats(label, bar_beats, 64.0);
    if beats > 0.0 {
        f64::from(beats) * PPQ
    } else {
        PPQ * 0.25
    }
}

fn infer_param_unit(p: &DeviceParamVm) -> &'static str {
    let u = p.unit.trim();
    if !u.is_empty() {
        let lower = u.to_ascii_lowercase();
        if lower == "khz" {
            return "kHz";
        }
        if lower == "hz" {
            return "Hz";
        }
        if lower == "db" {
            return "dB";
        }
        if lower == "ms" {
            return "ms";
        }
        if lower == "s" || lower == "sec" {
            return "s";
        }
        if lower == "ct" || lower == "cents" {
            return "ct";
        }
        if lower == "st" || lower == "semi" {
            return "st";
        }
        if lower.contains(":1") || lower == "ratio" {
            return ":1";
        }
        if lower == "%" {
            return "%";
        }
    }

    let r = p.readout.trim();
    if r.ends_with("kHz") || r.ends_with("khz") {
        return "kHz";
    }
    if r.ends_with("Hz") || r.ends_with("hz") {
        return "Hz";
    }
    if r.ends_with("dB") || r.ends_with("db") {
        return "dB";
    }
    if r.ends_with("ms") {
        return "ms";
    }
    if r.ends_with(" s") {
        return "s";
    }
    if r.ends_with("ct") {
        return "ct";
    }
    if r.ends_with("st") {
        return "st";
    }
    if r.ends_with(":1") {
        return ":1";
    }
    if r.ends_with('%') {
        return "%";
    }

    let k = p.key.to_ascii_lowercase();
    if k.contains("cutoff") || k.contains("freq") || k.ends_with("_hz") {
        "Hz"
    } else if k.contains("gain")
        || k.contains("level")
        || k.contains("drive")
        || k.contains("threshold")
        || k.contains("makeup")
        || k.contains("knee")
        || k.contains("output")
    {
        "dB"
    } else if k.contains("attack")
        || k.contains("release")
        || k.contains("glide")
        || k.contains("predelay")
        || k.ends_with("_ms")
    {
        "ms"
    } else if k.contains("decay") || k.ends_with("_s") {
        "s"
    } else if k.contains("detune") {
        "ct"
    } else if k.contains("ratio") {
        ":1"
    } else if k == "voices" {
        "voices"
    } else {
        "%"
    }
}

/// Formats a normalized parameter value `[0.0, 1.0]` while preserving its musical unit
/// (`kHz`/`Hz`, `dB`, `ms`, `s`, `ct`, `st`, `:1`, `%`).
pub(crate) fn format_param_readout(
    units: &crate::snapshot::DeviceUnits,
    device_id: u64,
    p: &DeviceParamVm,
    norm: f32,
) -> String {
    if let Some(unit) = units.get(&(device_id, p.id)) {
        return unit.reading(norm);
    }
    let t = norm.clamp(0.0, 1.0);
    let unit = infer_param_unit(p);
    let has_real_range =
        p.min.is_finite() && p.max.is_finite() && p.max > p.min && (p.min != 0.0 || p.max != 1.0);

    if unit == "voices" {
        let v = if has_real_range {
            (p.min + (p.max - p.min) * t).round() as u32
        } else {
            (1.0 + t * 7.0).round() as u32
        };
        return format!("{v}");
    }

    match unit {
        "Hz" | "kHz" => {
            let hz = if has_real_range {
                let raw = if p.min > 0.0 && p.max / p.min >= 10.0 {
                    p.min * (p.max / p.min).powf(t)
                } else {
                    p.min + (p.max - p.min) * t
                };
                if unit == "kHz" && p.max <= 30.0 {
                    raw * 1000.0
                } else {
                    raw
                }
            } else {
                20.0 * (20_000.0_f32 / 20.0).powf(t)
            };
            if hz >= 1000.0 {
                format!("{:.2} kHz", hz / 1000.0)
            } else {
                format!("{hz:.0} Hz")
            }
        }
        "dB" => {
            let db = if has_real_range {
                p.min + (p.max - p.min) * t
            } else if p.bipolar {
                (t * 2.0 - 1.0) * 12.0
            } else if p.key.to_ascii_lowercase().contains("drive") {
                t * 24.0
            } else {
                fader_norm_to_db(t)
            };
            if !has_real_range && db <= -59.5 {
                "-inf dB".to_owned()
            } else if p.bipolar || db > 0.05 {
                format!("{db:+.1} dB")
            } else {
                format!("{db:.1} dB")
            }
        }
        "ms" => {
            let ms = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                t * t * 500.0
            };
            if ms >= 100.0 {
                format!("{ms:.0} ms")
            } else if ms >= 10.0 {
                format!("{ms:.1} ms")
            } else {
                format!("{ms:.2} ms")
            }
        }
        "s" => {
            let sec = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                0.1 + t * 9.9
            };
            format!("{sec:.2} s")
        }
        "ct" => {
            let ct = if has_real_range {
                p.min + (p.max - p.min) * t
            } else if p.bipolar {
                (t * 2.0 - 1.0) * 50.0
            } else {
                t * 20.0
            };
            format!("{ct:+.0} ct")
        }
        "st" => {
            let st = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                (t * 2.0 - 1.0) * 24.0
            };
            format!("{st:+.1} st")
        }
        ":1" => {
            let ratio = if has_real_range {
                p.min + (p.max - p.min) * t
            } else {
                1.0 + t * 19.0
            };
            format!("{ratio:.1}:1")
        }
        _ => {
            let pct = if has_real_range && p.max > 1.5 {
                p.min + (p.max - p.min) * t
            } else {
                t * 100.0
            };
            format!("{pct:.0}%")
        }
    }
}

fn apply_note_expr_to_vm(
    note: &mut MidiNoteVm,
    lane: ExprLaneKind,
    value: f32,
    norm: f32,
    t_frac: f32,
    point_idx: Option<usize>,
) {
    if let Some(idx) = point_idx {
        if let Some(pt) = note.mpe_curve.get_mut(idx) {
            pt.1 = norm.clamp(0.0, 1.0);
        }
        return;
    }
    match lane {
        ExprLaneKind::Velocity => {
            note.velocity = value.round().clamp(1.0, 127.0) as u8;
            return;
        }
        ExprLaneKind::Chance => {
            note.chance = value.clamp(0.0, 1.0);
            return;
        }
        ExprLaneKind::Gain => {
            note.gain_db = value.clamp(-piano_roll::EXPR_GAIN_MAX_DB, piano_roll::EXPR_GAIN_MAX_DB);
            return;
        }
        ExprLaneKind::Pan => {
            note.pan = value.clamp(-1.0, 1.0);
            return;
        }
        ExprLaneKind::Timbre => note.timbre = value.clamp(0.0, 1.0),
        ExprLaneKind::Pressure => note.pressure = value.clamp(0.0, 1.0),
        ExprLaneKind::Pitch => {
            note.pitch_bend_cents = value.clamp(
                -piano_roll::EXPR_PITCH_MAX_CENTS,
                piano_roll::EXPR_PITCH_MAX_CENTS,
            );
        }
    }
    let y_norm = norm.clamp(0.0, 1.0);
    let tf = t_frac.clamp(0.0, 1.0);
    if note.mpe_curve.is_empty() {
        note.mpe_curve = vec![(0.0, y_norm), (1.0, y_norm)];
    } else if tf < 0.12
        && note.mpe_curve.len() == 2
        && (note.mpe_curve[0].1 - note.mpe_curve[1].1).abs() < 1.0e-5
    {
        note.mpe_curve[0].1 = y_norm;
        note.mpe_curve[1].1 = y_norm;
    } else if let Some(existing) = note.mpe_curve.iter_mut().find(|p| (p.0 - tf).abs() < 0.12) {
        existing.1 = y_norm;
    } else {
        note.mpe_curve.push((tf, y_norm));
        note.mpe_curve.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
}

fn apply_optimistic_comp_swipe(
    vm: &mut StudioViewModel,
    lane_index: usize,
    r_start: f32,
    r_end: f32,
) {
    let (lo, hi) = if r_start <= r_end {
        (r_start, r_end)
    } else {
        (r_end, r_start)
    };
    if hi - lo <= 1e-4 || lane_index >= vm.comp_takes.len() {
        return;
    }
    for (idx, take) in vm.comp_takes.iter_mut().enumerate() {
        let mut trimmed = Vec::with_capacity(take.active_ranges.len() + 1);
        for &(a, b) in &take.active_ranges {
            if b <= lo + 1e-4 || a >= hi - 1e-4 {
                trimmed.push((a, b));
            } else {
                if a < lo - 1e-4 {
                    trimmed.push((a, lo));
                }
                if b > hi + 1e-4 {
                    trimmed.push((hi, b));
                }
            }
        }
        if idx == lane_index {
            trimmed.push((lo, hi));
            trimmed.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut merged: Vec<(f32, f32)> = Vec::with_capacity(trimmed.len());
            for (a, b) in trimmed {
                if let Some(last) = merged.last_mut() {
                    if a <= last.1 + 1e-3 {
                        last.1 = last.1.max(b);
                        continue;
                    }
                }
                merged.push((a, b));
            }
            take.active_ranges = merged;
        } else {
            take.active_ranges = trimmed;
        }
    }
}

impl V2Workbench {
    pub(crate) fn paint_clip_drop(
        &self,
        layout: &ArrangerLayout,
        overlay: &mut purloom_gfx::HighFreqOverlay,
        color: purloom_gfx::Color,
    ) {
        let Some(ActiveDrag::Clip {
            clip_id,
            start_tick,
            cur_tick,
            drop_track,
            ..
        }) = self.drag
        else {
            return;
        };
        if let Some(edge) = self
            .clip_gesture
            .filter(|s| s.clip_id == clip_id)
            .and_then(|s| s.audio_edge)
        {
            if self.drag_active && edge.problem(&self.vm).is_none() {
                edge.paint(layout, overlay, color);
            }
            return;
        }
        let Some(target) = drop_track else {
            return;
        };
        let Some(anchor) = self.vm.clips.iter().find(|clip| clip.id == clip_id) else {
            return;
        };
        let index = |id| self.vm.tracks.iter().position(|t| t.id == id);
        let (Some(to), Some(from)) = (index(target), index(anchor.track_id)) else {
            return;
        };
        let selected = self.vm.effective_selected_clip_ids();
        let group = selected.contains(&clip_id);
        let shift = (cur_tick - start_tick).round();
        for clip in self
            .vm
            .clips
            .iter()
            .filter(|c| c.id == clip_id || (group && selected.contains(&c.id)))
        {
            let Some(track) = index(clip.track_id)
                .and_then(|i| i.checked_add_signed(to as isize - from as isize))
                .and_then(|i| self.vm.tracks.get(i))
            else {
                continue;
            };
            let Some(row) = layout
                .rows
                .iter()
                .find(|r| !r.is_auto_lane && r.track_id == track.id)
            else {
                continue;
            };
            let x = layout.viewport.tick_to_x(clip.start_tick + shift);
            let end = layout
                .viewport
                .tick_to_x(clip.start_tick + shift + clip.length_ticks);
            let ghost = Rect::new(
                x,
                row.lane.y + 3.0,
                (end - x).max(6.0),
                row.lane.height - 6.0,
            );
            overlay.push_highlight(
                ghost.intersect(layout.timeline_rect),
                purloom_ui_core::radius::CONTROL,
                color,
            );
        }
    }

    pub(super) fn emit_drag_phase(&mut self, phase: ControlPhase, actions: &mut Vec<V2Action>) {
        match &self.drag {
            Some(ActiveDrag::Bpm { cur_bpm, .. }) => actions.push(V2Action::SetBpm {
                bpm: *cur_bpm,
                phase,
            }),
            Some(ActiveDrag::Groove { cur_pct, .. }) => actions.push(V2Action::SetGroovePct {
                pct: *cur_pct,
                phase,
            }),
            Some(ActiveDrag::Clip {
                clip_id,
                start_tick,
                duplicate,
                clip_rect,
                ..
            }) => {
                let session = self
                    .clip_gesture
                    .filter(|s| s.clip_id == *clip_id)
                    .unwrap_or_else(|| {
                        init_clip_drag_session(
                            &self.vm,
                            *clip_id,
                            self.last_press_pos,
                            *start_tick,
                            *duplicate,
                            *clip_rect,
                            None,
                        )
                    });
                if phase == ControlPhase::Begin {
                    self.clip_gesture = Some(session);
                }
                if !session.is_slice && !duplicate && !session.group_move {
                    emit_clip_zone_action(&self.vm, *clip_id, session.zone, phase, actions);
                }
            }
            Some(ActiveDrag::AutoPoint {
                track_id,
                cur_tick,
                cur_val,
                ..
            }) => actions.push(V2Action::SetTrackAutoPoint {
                track_id: *track_id,
                tick: *cur_tick,
                value: *cur_val,
                phase,
            }),
            Some(ActiveDrag::PrAutoPoint {
                clip_id,
                cur_tick,
                cur_val,
                ..
            }) => actions.push(V2Action::SetPianoRollAutoPoint {
                clip_id: *clip_id,
                tick: *cur_tick,
                value: *cur_val,
                phase,
            }),
            Some(ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                cur_val,
                ..
            }) => actions.push(V2Action::SetDeviceParam {
                device_id: *device_id,
                param_id: *param_id,
                param_key: param_key.clone(),
                value: *cur_val,
                phase,
            }),
            Some(ActiveDrag::KnobMod {
                device_id,
                param_id,
                param_key,
                cur_mod,
                ..
            }) => actions.push(V2Action::SetDeviceParamModRange {
                device_id: *device_id,
                param_id: *param_id,
                param_key: param_key.clone(),
                mod_range: (cur_mod.abs() >= 0.01).then_some(*cur_mod),
                phase,
            }),
            Some(ActiveDrag::EqBand { device_id }) => {
                actions.push(V2Action::BeginEqBandDrag(*device_id));
            }
            Some(ActiveDrag::Fader {
                track_id, cur_db, ..
            })
            | Some(ActiveDrag::TrackGain {
                track_id, cur_db, ..
            }) => actions.push(V2Action::SetTrackGainDb {
                track_id: *track_id,
                db: *cur_db,
                phase,
            }),
            Some(ActiveDrag::TrackPan {
                track_id, cur_pan, ..
            }) => actions.push(V2Action::SetTrackPan {
                track_id: *track_id,
                pan: *cur_pan,
                phase,
            }),
            Some(ActiveDrag::SendKnob {
                track_id,
                send_idx,
                cur_db,
                ..
            }) => actions.push(V2Action::SetSendGainDb {
                track_id: *track_id,
                send_idx: *send_idx,
                db: *cur_db,
                phase,
            }),
            Some(ActiveDrag::ClipGain {
                clip_id,
                is_comp,
                cur_db,
                ..
            }) => {
                if *is_comp {
                    let (fi, fo) = self
                        .vm
                        .clips
                        .iter()
                        .find(|c| c.id == *clip_id)
                        .map_or((0.0, 0.0), |c| (c.fade_in_ticks, c.fade_out_ticks));
                    actions.push(V2Action::SetCompClipFades {
                        clip_id: *clip_id,
                        gain_db: *cur_db,
                        fade_in_ticks: fi,
                        fade_out_ticks: fo,
                        phase,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id: *clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(*cur_db),
                        transpose: None,
                        phase,
                    });
                }
            }
            Some(ActiveDrag::ClipTranspose {
                clip_id, cur_st, ..
            }) => actions.push(V2Action::SetClipProperties {
                clip_id: *clip_id,
                start_tick: None,
                length_ticks: None,
                source_offset_ticks: None,
                loop_enabled: None,
                loop_bars: None,
                gain_db: None,
                transpose: Some(*cur_st),
                phase,
            }),
            Some(ActiveDrag::ClipFade {
                clip_id,
                is_fade_in,
                cur_ticks,
                ..
            }) => {
                let (gain_db, fi, fo) = self
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.id == *clip_id)
                    .map_or((self.vm.comp_clip_gain_db, 0.0, 0.0), |c| {
                        (c.gain_db, c.fade_in_ticks, c.fade_out_ticks)
                    });
                actions.push(V2Action::SetCompClipFades {
                    clip_id: *clip_id,
                    gain_db,
                    fade_in_ticks: if *is_fade_in { *cur_ticks } else { fi },
                    fade_out_ticks: if *is_fade_in { fo } else { *cur_ticks },
                    phase,
                });
            }
            Some(ActiveDrag::NoteEdit {
                clip_id,
                note_id,
                cur_start_tick,
                cur_len_ticks,
                cur_key,
                ..
            }) => actions.push(V2Action::EditNote {
                clip_id: *clip_id,
                note_id: *note_id,
                start_tick: *cur_start_tick,
                length_ticks: *cur_len_ticks,
                key: *cur_key,
                phase,
            }),
            Some(ActiveDrag::NoteExpr {
                clip_id,
                note_id,
                lane,
                cur_vel,
                cur_val,
                ..
            }) => {
                if *lane == ExprLaneKind::Velocity {
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id: *clip_id,
                        note_id: *note_id,
                        velocity: *cur_vel,
                        phase,
                    });
                } else {
                    actions.push(V2Action::SetNoteExpression {
                        clip_id: *clip_id,
                        note_id: *note_id,
                        lane: *lane,
                        value: *cur_val,
                        phase,
                    });
                }
            }
            _ => {}
        }
    }

    pub(super) fn finish_drag(
        &mut self,
        canceled: bool,
        end_pos: Option<Point>,
        arr_l: &Option<ArrangerLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        let was_active = self.drag_active;
        let drag = self.drag.take();
        self.drag_active = false;
        self.workspace.hover_hint = None;

        let Some(drag) = drag else {
            return;
        };
        let clip_session = self
            .clip_gesture
            .take()
            .filter(|s| matches!(&drag,ActiveDrag::Clip{clip_id,..} if *clip_id==s.clip_id));
        if canceled {
            self.frame_drag_ghost = None;
            if let Some(s) = clip_session {
                if let ActiveDrag::Clip {
                    clip_id, duplicate, ..
                } = &drag
                {
                    if s.is_slice
                        || *duplicate
                        || s.group_move
                        || s.audio_edge.is_some()
                        || s.loop_draft.is_some()
                        || s.zone == SmartClipZone::TimeSelect
                    {
                        return;
                    }
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                        c.start_tick = s.orig_start_tick;
                        c.length_ticks = s.orig_length_ticks;
                        c.fade_in_ticks = s.orig_fade_in_ticks;
                        c.fade_out_ticks = s.orig_fade_out_ticks;
                    }
                    emit_clip_zone_action(
                        &self.vm,
                        *clip_id,
                        s.zone,
                        ControlPhase::Cancel,
                        actions,
                    );
                    return;
                }
            }
            self.revert_canceled_drag(drag, actions);
            return;
        }
        if !was_active {
            return;
        }
        match drag {
            ActiveDrag::RangeSelect { track_id, .. } => {
                if let Some(ids) = self.arranger_range_clip_ids() {
                    self.vm.selected_track_id = track_id;
                    self.vm.selected_track_ids.clear();
                    self.vm.selected_note_ids.clear();
                    self.vm.selected_clip_id = ids.first().copied().unwrap_or(0);
                    actions.push(V2Action::SetClipSelection(ids.clone()));
                    self.vm.selected_clip_ids = ids;
                    self.vm.refresh_multi_select_summary();
                    self.delete_key_removes_track = false;
                    self.input.set_focus(None, &mut Vec::new());
                }
            }
            ActiveDrag::NoteDraw {
                clip_id,
                start_tick,
                key,
                cur_len_ticks,
            } => {
                actions.push(V2Action::AddNote {
                    clip_id,
                    start_tick,
                    length_ticks: cur_len_ticks,
                    key,
                    velocity: 100,
                });
            }
            ActiveDrag::ClipDraw {
                track_id,
                start_tick,
                cur_len_ticks,
                ..
            } => {
                actions.push(V2Action::CreateClip {
                    track_id,
                    start_tick,
                    length_ticks: cur_len_ticks.max(PPQ),
                });
            }
            ActiveDrag::Clip {
                clip_id,
                duplicate,
                cur_tick,
                start_tick,
                drop_track,
                ..
            } => {
                if let Some(s) = clip_session {
                    if s.is_slice {
                        let valid_cut =
                            self.vm
                                .clips
                                .iter()
                                .find(|c| c.id == clip_id)
                                .is_some_and(|c| {
                                    s.cur_slice_tick > c.start_tick + 1.0
                                        && s.cur_slice_tick < c.start_tick + c.length_ticks - 1.0
                                });
                        if valid_cut {
                            self.vm.playhead_tick = s.cur_slice_tick;
                            actions.push(V2Action::SelectClip(clip_id));
                            actions.push(V2Action::SetPlayheadTick(s.cur_slice_tick));
                            actions.push(V2Action::SplitSelectedClip);
                        }
                    } else if let Some(edge) = s.audio_edge {
                        if let Some(action) = edge.action() {
                            actions.push(action);
                        }
                    } else if let Some(draft) = s.loop_draft {
                        if let Some(clip) = self.vm.clips.iter().find(|clip| clip.id == clip_id) {
                            draft.commit(clip, true, actions);
                        }
                    } else if s.zone == SmartClipZone::TimeSelect {
                        if s.cur_sel_hi.round() > s.cur_sel_lo.round() {
                            self.vm.playhead_tick = s.cur_sel_lo;
                            actions.push(V2Action::SelectClip(clip_id));
                            actions.push(V2Action::SetPlayheadTick(s.cur_sel_lo));
                            actions.push(V2Action::LoopSelectedRange {
                                start_tick: s.cur_sel_lo,
                                end_tick: s.cur_sel_hi,
                            });
                        }
                    } else if let Some(track) = drop_track {
                        actions.push(V2Action::SelectClipForCommand(clip_id));
                        actions.push(V2Action::DropClips {
                            anchor: clip_id,
                            track,
                            delta: (cur_tick - start_tick).round() as i64,
                            copy: duplicate,
                        });
                    } else {
                        emit_clip_zone_action(
                            &self.vm,
                            clip_id,
                            s.zone,
                            ControlPhase::End,
                            actions,
                        );
                    }
                } else if !duplicate {
                    self.drag = Some(drag);
                    self.emit_drag_phase(ControlPhase::End, actions);
                    self.drag = None;
                }
            }
            ActiveDrag::CompSwipe {
                track_id,
                lane_index,
                start_x,
                cur_x,
                ..
            } => {
                if let Some(cl) = comp_l {
                    if (cur_x - start_x).abs() >= 3.0 {
                        let t0 = comping::comp_x_to_tick(cl, start_x.min(cur_x));
                        let t1 = comping::comp_x_to_tick(cl, start_x.max(cur_x));
                        let (r0, r1) = comping::comp_ticks_to_range(&self.vm, cl, t0, t1);
                        apply_optimistic_comp_swipe(&mut self.vm, lane_index, r0, r1);
                        actions.push(V2Action::SwipeCompRange {
                            track_id,
                            lane_index,
                            start_tick: t0,
                            end_tick: t1,
                        });
                    }
                }
            }
            ActiveDrag::CompXfade { .. } => {
                self.emit_comp_settings(actions);
            }
            ActiveDrag::TimelinePan { .. } => {
                if self.vm.arranger_overscroll_tick.abs() > 0.1 {
                    let cur = self.vm.arranger_overscroll_tick as f32;
                    self.springs.set(ANIM_ARR_OVERSCROLL, cur);
                    self.springs
                        .animate_to(ANIM_ARR_OVERSCROLL, 0.0, SpringSpec::scroll_inertia());
                }
            }
            ActiveDrag::BrowserItem {
                item_id,
                entry_key,
                scope,
                track_id,
                ..
            } => {
                if let Some(pos) = end_pos {
                    if self.vm.audio_edge_scope != scope
                        || self.vm.selected_track_id != track_id
                        || !self
                            .vm
                            .browser_items
                            .iter()
                            .any(|it| it.id == item_id && it.entry_key == entry_key)
                    {
                        self.show_notice("轨道或资源已变化，已取消拖放", true);
                        return;
                    }
                    if let Some((position, _)) = dock_l
                        .as_ref()
                        .and_then(|dock| crate::device_dock::gap_at_point(dock, pos))
                    {
                        if let Some(target) =
                            crate::snapshot::DeviceGap::capture(&self.vm, position)
                        {
                            actions.push(V2Action::DropBrowserDevice {
                                target,
                                item_id,
                                entry_key,
                            });
                        }
                        return;
                    }
                    if let Some(al) = arr_l {
                        if al.timeline_rect.contains(pos) {
                            let track_id = al
                                .rows
                                .iter()
                                .find(|r| {
                                    !r.is_auto_lane && pos.y >= r.lane.y && pos.y <= r.lane.bottom()
                                })
                                .map_or(self.vm.selected_track_id, |r| r.track_id);
                            let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                            let tick = if self.vm.arr_snap_enabled && !self.input.mods.shift {
                                let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                                al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                            } else {
                                raw_tick
                            };
                            actions.push(V2Action::InsertBrowserItemAt {
                                item_id,
                                track_id,
                                tick,
                            });
                            return;
                        }
                    }
                    if dock_l.as_ref().is_some_and(|d| d.body.contains(pos)) {
                        actions.push(V2Action::TriggerBrowserItem(item_id));
                    }
                }
            }
            ActiveDrag::EqBand { device_id } => {
                self.eq_interactive.dragging = None;
                actions.push(V2Action::EndEqBandDrag {
                    device_id,
                    cancel: false,
                });
            }
            ActiveDrag::AutoHandle(handle) => {
                if let Some(action) = handle.finish(&mut self.vm, true) {
                    actions.push(action);
                }
            }
            ActiveDrag::DockThumb { .. } => {}
            other => {
                self.drag = Some(other);
                self.emit_drag_phase(ControlPhase::End, actions);
                self.drag = None;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_drag_move(
        &mut self,
        pos: Point,
        delta: Point,
        total: Point,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        let fine = self.input.mods.shift;
        match self.drag.clone() {
            Some(ActiveDrag::DockThumb { .. }) => self.move_dock_thumb(pos.x),
            Some(ActiveDrag::Bpm { cur_bpm, .. }) => {
                let next =
                    (cur_bpm + f64::from(scrub_delta(delta.y, 1.0, fine))).clamp(40.0, 260.0);
                self.vm.bpm = next;
                let name = if self.vm.tempo_clock().is_some() {
                    "起始速度"
                } else {
                    "速度"
                };
                self.workspace.hover_hint =
                    Some(format!("{name} › {next:.2} BPM · Shift 精调 · Esc 取消"));
                if let Some(ActiveDrag::Bpm { cur_bpm: c, .. }) = &mut self.drag {
                    *c = next;
                }
                actions.push(V2Action::SetBpm {
                    bpm: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Groove { cur_pct_f, .. }) => {
                let next_f = (cur_pct_f + scrub_delta(delta.y, 2.0, fine)).clamp(0.0, 100.0);
                let next = next_f.round() as u32;
                self.vm.groove_pct = next;
                self.workspace.hover_hint = Some(format!("律动  {next}% · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::Groove {
                    cur_pct_f: cf,
                    cur_pct: cp,
                    ..
                }) = &mut self.drag
                {
                    *cf = next_f;
                    *cp = next;
                }
                actions.push(V2Action::SetGroovePct {
                    pct: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::PlayheadScrub { cur_tick, .. }) => {
                let next = self
                    .vm
                    .offset_beats(cur_tick, f64::from(scrub_delta(delta.y, 1.0, fine)));
                self.vm.playhead_tick = next;
                self.workspace.hover_hint = Some(format!(
                    "播放头 › {} · {} · Shift 精调 · Esc 取消",
                    self.vm.musical_position(next),
                    self.vm.timecode_at(next)
                ));
                if let Some(ActiveDrag::PlayheadScrub { cur_tick: ct, .. }) = &mut self.drag {
                    *ct = next;
                }
                actions.push(V2Action::SetPlayheadTick(next));
            }
            Some(ActiveDrag::Ruler { .. }) => {
                if let Some(al) = arr_l {
                    let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    self.vm.playhead_tick = tick;
                    actions.push(V2Action::SetPlayheadTick(tick));
                }
            }
            Some(ActiveDrag::CompRuler { is_zoom, .. }) => {
                if let Some(cl) = comp_l {
                    let tick = if is_zoom {
                        comping::comp_zoom_x_to_tick(cl, pos.x)
                    } else {
                        comping::comp_x_to_tick(cl, pos.x)
                    };
                    self.vm.playhead_tick = tick;
                    actions.push(V2Action::SetPlayheadTick(tick));
                }
            }
            Some(ActiveDrag::MinimapScrub { .. }) => {
                if let Some(al) = arr_l {
                    self.scrub_minimap_to(al, pos.x, actions);
                }
            }
            Some(ActiveDrag::TimelinePan {
                start_origin_tick,
                start_scroll_y,
            }) => {
                if let Some(al) = arr_l {
                    let bar = self.vm.bar_ticks().max(1.0);
                    let raw_origin =
                        start_origin_tick - f64::from(total.x) / al.viewport.px_per_tick.max(1e-6);
                    let span = (f64::from(self.vm.visible_bars.max(4)) * bar) as f32;
                    if raw_origin < 0.0 {
                        self.vm.arranger_origin_tick = 0.0;
                        let clamped = rubber_band_clamp(raw_origin as f32, 0.0, f32::MAX, span);
                        self.vm.arranger_overscroll_tick = f64::from(clamped);
                        self.springs.set(ANIM_ARR_OVERSCROLL, clamped);
                    } else {
                        self.vm.arranger_origin_tick = raw_origin;
                        self.vm.arranger_overscroll_tick = 0.0;
                        self.springs.remove(ANIM_ARR_OVERSCROLL);
                    }
                    let max_y = (self.vm.tracks.len() as f32 * 56.0 - 120.0).max(0.0);
                    self.vm.arranger_scroll_y = (start_scroll_y - total.y).clamp(0.0, max_y);
                }
            }
            Some(ActiveDrag::Clip {
                clip_id,
                start_tick,
                duplicate,
                clip_rect,
                ..
            }) => {
                if let Some(al) = arr_l {
                    let ppt = al.viewport.px_per_tick.max(1e-6);
                    let mut session = self
                        .clip_gesture
                        .filter(|s| s.clip_id == clip_id)
                        .unwrap_or_else(|| {
                            init_clip_drag_session(
                                &self.vm,
                                clip_id,
                                self.last_press_pos,
                                start_tick,
                                duplicate,
                                clip_rect,
                                Some(ppt),
                            )
                        });
                    let fine_mul = if fine {
                        f64::from(FINE_SLIDER_MUL)
                    } else {
                        1.0
                    };
                    let dt_ticks = (f64::from(delta.x) / ppt) * fine_mul;
                    let bar_ticks = self.vm.bar_ticks().max(1.0);

                    if session.is_slice {
                        let (c_start, c_end) = self
                            .vm
                            .clips
                            .iter()
                            .find(|c| c.id == clip_id)
                            .map_or((start_tick, start_tick + bar_ticks), |c| {
                                (c.start_tick, c.start_tick + c.length_ticks)
                            });
                        session.raw_tick = (session.raw_tick + dt_ticks).clamp(c_start, c_end);
                        let slice_t = if self.vm.arr_snap_enabled && !fine {
                            snap_arranger_tick(&self.vm, al, session.raw_tick, None)
                                .clamp(c_start, c_end)
                        } else {
                            session.raw_tick
                        };
                        session.cur_slice_tick = slice_t;
                        let sx = al.viewport.tick_to_x(slice_t);
                        self.frame_drag_ghost =
                            Some(Rect::new(sx - 1.0, clip_rect.y, 2.0, clip_rect.height));
                        self.workspace.hover_hint = Some(format!(
                            "切片 › {} · 松手分割 · Shift 精调 · Esc 取消",
                            self.vm.musical_position(slice_t)
                        ));
                    } else if let Some(edge) = &mut session.audio_edge {
                        session.raw_tick += dt_ticks;
                        let at =
                            if self.vm.arr_snap_enabled && !fine && edge.inside(session.raw_tick) {
                                snap_arranger_tick(&self.vm, al, session.raw_tick, Some(clip_id))
                            } else {
                                session.raw_tick
                            };
                        self.workspace.hover_hint = Some(edge.update(&self.vm, at));
                    } else {
                        match session.zone {
                            SmartClipZone::Move => {
                                session.raw_tick = (session.raw_tick + dt_ticks).max(0.0);
                                let next = if self.vm.arr_snap_enabled && !fine {
                                    snap_arranger_tick(
                                        &self.vm,
                                        al,
                                        session.raw_tick,
                                        Some(clip_id),
                                    )
                                } else {
                                    session.raw_tick
                                };
                                let preview = duplicate || session.group_move;
                                let next = if session.group_move {
                                    let earliest = self
                                        .vm
                                        .clips
                                        .iter()
                                        .filter(|c| self.vm.selected_clip_ids.contains(&c.id))
                                        .map(|c| c.start_tick)
                                        .fold(start_tick, f64::min);
                                    next.max(start_tick - earliest)
                                } else {
                                    next
                                };
                                if let Some(ActiveDrag::Clip {
                                    cur_tick,
                                    drop_track,
                                    ..
                                }) = &mut self.drag
                                {
                                    *cur_tick = next;
                                    if preview {
                                        *drop_track = al
                                            .rows
                                            .iter()
                                            .find(|r| {
                                                !r.is_auto_lane
                                                    && r.lane.contains(pos)
                                                    && self.vm.tracks.iter().any(|t| {
                                                        t.id == r.track_id
                                                            && !matches!(
                                                                t.kind,
                                                                TrackKindVm::Group
                                                                    | TrackKindVm::Master
                                                            )
                                                    })
                                            })
                                            .map(|r| r.track_id)
                                            .or_else(|| {
                                                self.vm
                                                    .clips
                                                    .iter()
                                                    .find(|c| c.id == clip_id)
                                                    .map(|c| c.track_id)
                                            });
                                    }
                                }
                                let dest = self.vm.musical_position(next);
                                if preview {
                                    self.workspace.hover_hint = Some(format!(
                                        "{}片段 › {} → {dest} · Esc 取消",
                                        if duplicate { "复制" } else { "移动" },
                                        self.vm.musical_position(start_tick)
                                    ));
                                } else {
                                    if let Some(c) =
                                        self.vm.clips.iter_mut().find(|c| c.id == clip_id)
                                    {
                                        c.start_tick = next;
                                    }
                                    self.workspace.hover_hint =
                                        Some(format!("移动片段 › {dest} · Shift 精调 · Esc 取消"));
                                    actions.push(V2Action::MoveClip {
                                        clip_id,
                                        start_tick: next,
                                        phase: ControlPhase::Update,
                                    });
                                }
                            }
                            SmartClipZone::TrimLeft => {
                                let orig_end = session.orig_start_tick + session.orig_length_ticks;
                                let min_len = (PPQ * 0.25).min(session.orig_length_ticks);
                                let max_start = (orig_end - min_len).max(0.0);
                                session.raw_tick =
                                    (session.raw_tick + dt_ticks).clamp(0.0, max_start);
                                let new_start = if self.vm.arr_snap_enabled && !fine {
                                    snap_arranger_tick(
                                        &self.vm,
                                        al,
                                        session.raw_tick,
                                        Some(clip_id),
                                    )
                                    .clamp(0.0, max_start)
                                } else {
                                    session.raw_tick
                                };
                                let new_len = (orig_end - new_start).max(min_len);
                                if let Some(ActiveDrag::Clip { cur_tick, .. }) = &mut self.drag {
                                    *cur_tick = new_start;
                                }
                                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id)
                                {
                                    c.start_tick = new_start;
                                    c.length_ticks = new_len;
                                }
                                self.workspace.hover_hint = Some(format!(
                                    "左边缘裁剪 › {} · 长 {} · Shift 精调 · Esc 取消",
                                    self.vm.musical_position(new_start),
                                    self.vm.musical_duration(new_start, new_len)
                                ));
                                emit_clip_zone_action(
                                    &self.vm,
                                    clip_id,
                                    SmartClipZone::TrimLeft,
                                    ControlPhase::Update,
                                    actions,
                                );
                            }
                            SmartClipZone::TrimRight => {
                                let min_len = (PPQ * 0.25).min(session.orig_length_ticks);
                                let min_end = session.orig_start_tick + min_len;
                                session.raw_tick = (session.raw_tick + dt_ticks).max(min_end);
                                let new_end = if self.vm.arr_snap_enabled && !fine {
                                    snap_arranger_tick(
                                        &self.vm,
                                        al,
                                        session.raw_tick,
                                        Some(clip_id),
                                    )
                                    .max(min_end)
                                } else {
                                    session.raw_tick
                                };
                                let new_len = (new_end - session.orig_start_tick).max(min_len);
                                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id)
                                {
                                    c.length_ticks = new_len;
                                }
                                self.workspace.hover_hint = Some(format!(
                                    "右边缘裁剪 › {} · 长 {} · Shift 精调 · Esc 取消",
                                    self.vm.musical_position(new_end),
                                    self.vm.musical_duration(session.orig_start_tick, new_len)
                                ));
                                emit_clip_zone_action(
                                    &self.vm,
                                    clip_id,
                                    SmartClipZone::TrimRight,
                                    ControlPhase::Update,
                                    actions,
                                );
                            }
                            SmartClipZone::FadeIn => {
                                let max_fade = self
                                    .vm
                                    .clips
                                    .iter()
                                    .find(|c| c.id == clip_id)
                                    .map_or(0.0, |c| (c.length_ticks * 0.45).max(0.0));
                                session.raw_fade_ticks =
                                    (session.raw_fade_ticks + dt_ticks).clamp(0.0, max_fade);
                                let fi = session.raw_fade_ticks;
                                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id)
                                {
                                    c.fade_in_ticks = fi;
                                }
                                let ms = fi * 60_000.0 / (self.vm.bpm.max(20.0) * PPQ);
                                self.workspace.hover_hint =
                                    Some(format!("淡入  {ms:.0} ms · Shift 精调 / Esc 取消"));
                                emit_clip_zone_action(
                                    &self.vm,
                                    clip_id,
                                    SmartClipZone::FadeIn,
                                    ControlPhase::Update,
                                    actions,
                                );
                            }
                            SmartClipZone::FadeOut => {
                                let max_fade = self
                                    .vm
                                    .clips
                                    .iter()
                                    .find(|c| c.id == clip_id)
                                    .map_or(0.0, |c| (c.length_ticks * 0.45).max(0.0));
                                session.raw_fade_ticks =
                                    (session.raw_fade_ticks - dt_ticks).clamp(0.0, max_fade);
                                let fo = session.raw_fade_ticks;
                                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id)
                                {
                                    c.fade_out_ticks = fo;
                                }
                                let ms = fo * 60_000.0 / (self.vm.bpm.max(20.0) * PPQ);
                                self.workspace.hover_hint =
                                    Some(format!("淡出  {ms:.0} ms · Shift 精调 / Esc 取消"));
                                emit_clip_zone_action(
                                    &self.vm,
                                    clip_id,
                                    SmartClipZone::FadeOut,
                                    ControlPhase::Update,
                                    actions,
                                );
                            }
                            SmartClipZone::LoopBrace => {
                                session.raw_tick += dt_ticks;
                                let grid = (self.vm.arr_snap_enabled && !fine)
                                    .then(|| snap_ticks_from_label(&self.vm.snap_label, &self.vm));
                                if let (Some(draft), Some(clip)) = (
                                    &mut session.loop_draft,
                                    self.vm.clips.iter().find(|c| c.id == clip_id),
                                ) {
                                    if draft.current(clip) {
                                        draft.drag_to(session.raw_tick, grid);
                                        self.workspace.hover_hint = Some(format!(
                                            "片段 › 循环长度  {} · {} · Shift 精调 · Esc 取消",
                                            clip.loop_label(&self.vm, draft.preview),
                                            self.vm.timecode_between(
                                                clip.start_tick,
                                                clip.start_tick + draft.preview as f64
                                            )
                                        ));
                                    }
                                }
                            }
                            SmartClipZone::TimeSelect => {
                                let (c_start, c_end) = self
                                    .vm
                                    .clips
                                    .iter()
                                    .find(|c| c.id == clip_id)
                                    .map_or((start_tick, start_tick + bar_ticks), |c| {
                                        (c.start_tick, c.start_tick + c.length_ticks)
                                    });
                                session.raw_tick =
                                    (session.raw_tick + dt_ticks).clamp(c_start, c_end);
                                let cur_t = if self.vm.arr_snap_enabled && !fine {
                                    snap_arranger_tick(&self.vm, al, session.raw_tick, None)
                                        .clamp(c_start, c_end)
                                } else {
                                    session.raw_tick
                                };
                                let anchor_t = if self.vm.arr_snap_enabled && !fine {
                                    snap_arranger_tick(&self.vm, al, session.anchor_tick, None)
                                        .clamp(c_start, c_end)
                                } else {
                                    session.anchor_tick.clamp(c_start, c_end)
                                };
                                let lo = anchor_t.min(cur_t);
                                let hi = anchor_t.max(cur_t);
                                session.cur_sel_lo = lo;
                                session.cur_sel_hi = hi;
                                let x0 = al.viewport.tick_to_x(lo);
                                let x1 = al.viewport.tick_to_x(hi);
                                self.frame_drag_ghost = Some(Rect::new(
                                    x0,
                                    clip_rect.y,
                                    (x1 - x0).max(2.0),
                                    clip_rect.height,
                                ));
                                self.workspace.hover_hint = Some(format!(
                                    "走带循环 › {} – {} · {} · Shift 精调 · Esc 取消",
                                    self.vm.musical_position(lo),
                                    self.vm.musical_position(hi),
                                    self.vm.timecode_between(lo, hi)
                                ));
                            }
                        }
                    }
                    self.clip_gesture = Some(session);
                }
            }
            Some(ActiveDrag::RangeSelect {
                track_id,
                anchor_tick,
                ..
            }) => {
                if let Some(al) = arr_l {
                    let raw_tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                    let cur_tick = if self.vm.arr_snap_enabled && !fine {
                        al.viewport.snap_tick(raw_tick, grid, None).max(0.0)
                    } else {
                        raw_tick
                    };
                    let lo = anchor_tick.min(cur_tick);
                    let hi = anchor_tick.max(cur_tick);
                    if (hi - lo) > 1.0 {
                        self.arranger_range = Some((track_id, lo, hi));
                        self.workspace.hover_hint = Some(format!(
                            "时间选区 › {} – {} · {}",
                            self.vm.musical_position(lo),
                            self.vm.musical_position(hi),
                            self.vm.timecode_between(lo, hi),
                        ));
                    } else {
                        self.arranger_range = None;
                        self.workspace.hover_hint = None;
                    }
                }
            }
            Some(ActiveDrag::ClipDraw {
                start_tick,
                lane_rect,
                ..
            }) => {
                if let Some(al) = arr_l {
                    let raw_end = al.viewport.x_to_tick(pos.x).max(start_tick + PPQ);
                    let grid = snap_ticks_from_label(&self.vm.snap_label, &self.vm);
                    let end_tick = if self.vm.arr_snap_enabled && !fine {
                        al.viewport
                            .snap_tick(raw_end, grid, None)
                            .max(start_tick + grid)
                    } else {
                        raw_end
                    };
                    let len = (end_tick - start_tick).max(PPQ);
                    if let Some(ActiveDrag::ClipDraw { cur_len_ticks, .. }) = &mut self.drag {
                        *cur_len_ticks = len;
                    }
                    let x0 = al.viewport.tick_to_x(start_tick);
                    let x1 = al.viewport.tick_to_x(start_tick + len);
                    self.frame_drag_ghost = Some(Rect::new(
                        x0,
                        lane_rect.y + 3.0,
                        (x1 - x0).max(8.0),
                        (lane_rect.height - 6.0).max(8.0),
                    ));
                    self.workspace.hover_hint = Some(format!(
                        "绘制片段 › {} · 长 {} · Esc 取消",
                        self.vm.musical_position(start_tick),
                        self.vm.musical_duration(start_tick, len)
                    ));
                }
            }
            Some(ActiveDrag::AutoPoint { track_id, plot, .. }) => {
                if arr_l.is_some() {
                    let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) else {
                        return;
                    };
                    let (tick, val) = plot.read(pos);
                    let tick = tick.max(0.);
                    let scale = tr.auto_scale();
                    upsert_auto_point(&mut tr.auto_points, tick, val);
                    if let Some(ActiveDrag::AutoPoint {
                        cur_tick, cur_val, ..
                    }) = &mut self.drag
                    {
                        *cur_tick = tick;
                        *cur_val = val;
                    }
                    self.workspace.hover_hint =
                        Some(format!("轨道自动化  {} · Esc 取消", scale.reading(val)));
                    actions.push(V2Action::SetTrackAutoPoint {
                        track_id,
                        tick,
                        value: val,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::AutoHandle(handle)) => {
                self.workspace.hover_hint = handle.preview(&mut self.vm, total, fine);
            }
            Some(ActiveDrag::PrAutoPoint { clip_id, plot, .. }) => {
                let (tick, val) = plot.read(pos);
                let Some(track) = self.vm.piano_roll_track() else {
                    return;
                };
                if clip_id != self.vm.selected_clip_id {
                    return;
                }
                let scale = track.auto_scale();
                self.workspace.hover_hint =
                    Some(format!("轨道自动化  {} · Esc 取消", scale.reading(val)));
                self.upsert_piano_roll_auto_point(tick, val);
                if let Some(ActiveDrag::PrAutoPoint {
                    cur_tick, cur_val, ..
                }) = &mut self.drag
                {
                    *cur_tick = tick;
                    *cur_val = val;
                }
                actions.push(V2Action::SetPianoRollAutoPoint {
                    clip_id,
                    tick,
                    value: val,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Knob {
                device_id,
                param_id,
                param_key,
                cur_val,
                ..
            }) => {
                let next = (cur_val + knob_drag_delta(delta.y, fine)).clamp(0.0, 1.0);
                let mut updated = false;
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.value = next;
                        p.readout = format_param_readout(&self.vm.device_units, dev.id, p, next);
                        self.workspace.hover_hint = Some(format!(
                            "{} › {}  {} · Shift 精调 / Esc 取消",
                            dev.name, p.label, p.readout
                        ));
                        updated = true;
                    }
                }
                if !updated {
                    for dev in &mut self.vm.devices {
                        if let Some(cont) = dev.container.as_mut() {
                            if let Some(layer) = cont
                                .layers
                                .iter_mut()
                                .find(|l| l.gain_node_id == Some(device_id))
                            {
                                layer.gain_norm = next;
                                let db = crate::snapshot::format_container_layer_gain_db(next);
                                self.workspace.hover_hint = Some(format!(
                                    "{} › {} 增益  {db} · Shift 精调 / Esc 取消",
                                    dev.name, layer.name
                                ));
                                break;
                            }
                        }
                    }
                }
                if let Some(ActiveDrag::Knob { cur_val: cv, .. }) = &mut self.drag {
                    *cv = next;
                }
                actions.push(V2Action::SetDeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    value: next,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::EqBand { device_id }) => {
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    let acts = self.eq_interactive.update_drag(dev, pos, fine);
                    actions.extend(acts);
                    self.workspace.hover_hint = Some(format!(
                        "{} › {} · Shift 精调 / Esc 取消",
                        dev.name, dev.subtitle
                    ));
                }
            }
            Some(ActiveDrag::KnobMod {
                device_id,
                param_id,
                param_key,
                knob_rect,
                cur_mod,
                ..
            }) => {
                let next = (cur_mod + knob_drag_delta(delta.y, fine)).clamp(-1.0, 1.0);
                let mod_range = (next.abs() >= 0.01).then_some(next);
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.mod_range = mod_range;
                        self.workspace.hover_hint = Some(format!(
                            "{} › {} 调制深度  {:+.0}% · Esc 取消",
                            dev.name,
                            p.label,
                            next * 100.0
                        ));
                    }
                }
                self.frame_mod_ring = Some((knob_rect, next.abs().max(0.08)));
                if let Some(ActiveDrag::KnobMod { cur_mod: cm, .. }) = &mut self.drag {
                    *cm = next;
                }
                actions.push(V2Action::SetDeviceParamModRange {
                    device_id,
                    param_id,
                    param_key,
                    mod_range,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::Fader {
                track_id,
                slot,
                cur_norm,
                ..
            }) => {
                let usable = (slot.height - MIXER_FADER_CAP_H).max(1.0);
                let step = if fine { FINE_SLIDER_MUL } else { 1.0 };
                let next_norm = (cur_norm - (delta.y / usable.max(192.)) * step).clamp(0.0, 1.0);
                let cap_top = slot.y + (1.0 - next_norm) * usable;
                let next_grab_y = pos.y - cap_top;
                let db = fader_norm_to_db(next_norm);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                    self.workspace.hover_hint = Some(format!(
                        "{} › 推子  {db:.1} dB · Shift 精调 / Esc 取消",
                        t.name
                    ));
                }
                if let Some(ActiveDrag::Fader {
                    grab_y: gy,
                    cur_norm: cn,
                    cur_db: cd,
                    ..
                }) = &mut self.drag
                {
                    *gy = next_grab_y;
                    *cn = next_norm;
                    *cd = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::TrackGain {
                track_id,
                vertical,
                cur_norm,
                ..
            }) => {
                if delta.x == 0. && delta.y == 0. {
                    return;
                }
                let vertical = vertical.unwrap_or(delta.y.abs() > delta.x.abs());
                let motion = if vertical { -delta.y } else { delta.x };
                let step = if fine { FINE_SLIDER_MUL } else { 1.0 };
                let next_norm = (cur_norm + motion / 240. * step).clamp(0., 1.);
                let db = fader_norm_to_db(next_norm);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                    self.workspace.hover_hint = Some(format!(
                        "{} › 音量  {db:.1} dB · Shift 精调 / Esc 取消",
                        t.name
                    ));
                }
                if let Some(ActiveDrag::TrackGain {
                    vertical: axis,
                    cur_norm: cn,
                    cur_db: cd,
                    ..
                }) = &mut self.drag
                {
                    *axis = Some(vertical);
                    *cn = next_norm;
                    *cd = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::TrackPan {
                track_id, cur_pan, ..
            }) => {
                let pan = (cur_pan + knob_drag_delta(delta.y, fine) * 2.0).clamp(-1.0, 1.0);
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.pan = pan;
                    self.workspace.hover_hint = Some(format!(
                        "{} › 声像  {pan:+.2} · Shift 精调 / Esc 取消",
                        t.name
                    ));
                }
                if let Some(ActiveDrag::TrackPan { cur_pan: cp, .. }) = &mut self.drag {
                    *cp = pan;
                }
                actions.push(V2Action::SetTrackPan {
                    track_id,
                    pan,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::SendKnob {
                track_id,
                send_idx,
                send_id,
                cur_norm,
                ..
            }) => {
                let next = (cur_norm + knob_drag_delta(delta.y, fine)).clamp(0.0, 1.0);
                let db = fader_norm_to_db(next);
                if send_id != 0 {
                    if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == send_id) {
                        s.norm = next;
                        s.db = db;
                    }
                }
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    if send_idx == 0 {
                        t.fx_send = next;
                    } else if send_idx == 1 {
                        t.room_send = next;
                    }
                }
                self.workspace.hover_hint = Some(format!(
                    "发送 {}  {db:.1} dB · Shift 精调 / Esc 取消",
                    send_idx + 1
                ));
                if let Some(ActiveDrag::SendKnob {
                    cur_norm: cn,
                    cur_db: cd,
                    ..
                }) = &mut self.drag
                {
                    *cn = next;
                    *cd = db;
                }
                actions.push(V2Action::SetSendGainDb {
                    track_id,
                    send_idx,
                    db,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::ClipGain {
                clip_id,
                is_comp,
                cur_db,
                ..
            }) => {
                let next = (cur_db + scrub_delta(delta.y, 0.5, fine)).clamp(-24.0, 24.0);
                if is_comp {
                    self.vm.comp_clip_gain_db = next;
                }
                let (fi, fo) = if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.gain_db = next;
                    (c.fade_in_ticks, c.fade_out_ticks)
                } else {
                    (0.0, 0.0)
                };
                self.workspace.hover_hint =
                    Some(format!("片段增益  {next:+.1} dB · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::ClipGain { cur_db: cd, .. }) = &mut self.drag {
                    *cd = next;
                }
                if is_comp {
                    actions.push(V2Action::SetCompClipFades {
                        clip_id,
                        gain_db: next,
                        fade_in_ticks: fi,
                        fade_out_ticks: fo,
                        phase: ControlPhase::Update,
                    });
                } else {
                    actions.push(V2Action::SetClipProperties {
                        clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: Some(next),
                        transpose: None,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::ClipTranspose {
                clip_id, cur_st_f, ..
            }) => {
                let limit = self
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.id == clip_id)
                    .map_or(24., |clip| clip.transpose_limit());
                let next_f = (cur_st_f + scrub_delta(delta.y, 0.5, fine)).clamp(-limit, limit);
                let next = next_f.round() as i32;
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                    c.transpose = next;
                }
                self.workspace.hover_hint = Some(format!("片段移调  {next:+} st · Esc 取消"));
                if let Some(ActiveDrag::ClipTranspose {
                    cur_st_f: cf,
                    cur_st: cs,
                    ..
                }) = &mut self.drag
                {
                    *cf = next_f;
                    *cs = next;
                }
                actions.push(V2Action::SetClipProperties {
                    clip_id,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(next),
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::ClipFade {
                clip_id,
                is_fade_in,
                is_comp,
                cur_ms,
                ..
            }) => {
                let next_ms = (cur_ms + scrub_delta(delta.y, 4.0, fine)).clamp(0.0, 2000.0);
                let ticks_per_ms = self.vm.bpm.max(20.0) * PPQ / 60_000.0;
                let next_ticks = f64::from(next_ms) * ticks_per_ms;
                if is_comp {
                    if is_fade_in {
                        self.vm.comp_fade_in_ms = next_ms;
                    } else {
                        self.vm.comp_fade_out_ms = next_ms;
                    }
                }
                let (gain_db, fi, fo) =
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                        if is_fade_in {
                            c.fade_in_ticks = next_ticks;
                        } else {
                            c.fade_out_ticks = next_ticks;
                        }
                        (c.gain_db, c.fade_in_ticks, c.fade_out_ticks)
                    } else {
                        (
                            self.vm.comp_clip_gain_db,
                            if is_fade_in { next_ticks } else { 0.0 },
                            if is_fade_in { 0.0 } else { next_ticks },
                        )
                    };
                self.workspace.hover_hint = Some(format!(
                    "{}  {next_ms:.0} ms · Shift 精调 / Esc 取消",
                    if is_fade_in { "淡入" } else { "淡出" }
                ));
                if let Some(ActiveDrag::ClipFade {
                    cur_ticks: ct,
                    cur_ms: cm,
                    ..
                }) = &mut self.drag
                {
                    *ct = next_ticks;
                    *cm = next_ms;
                }
                actions.push(V2Action::SetCompClipFades {
                    clip_id,
                    gain_db,
                    fade_in_ticks: fi,
                    fade_out_ticks: fo,
                    phase: ControlPhase::Update,
                });
            }
            Some(ActiveDrag::CompXfade { cur_ms, .. }) => {
                let next = (cur_ms + scrub_delta(delta.y, 1.0, fine)).clamp(0.0, 100.0);
                self.vm.comp_crossfade_ms = next;
                self.workspace.hover_hint =
                    Some(format!("交叉淡化  {next:.1} ms · Shift 精调 / Esc 取消"));
                if let Some(ActiveDrag::CompXfade { cur_ms: cm, .. }) = &mut self.drag {
                    *cm = next;
                }
                self.emit_comp_settings(actions);
            }
            Some(ActiveDrag::CompSwipe {
                lane_rect, start_x, ..
            }) => {
                let cx = pos.x.clamp(lane_rect.x, lane_rect.right());
                if let Some(ActiveDrag::CompSwipe { cur_x, .. }) = &mut self.drag {
                    *cur_x = cx;
                }
                let x0 = start_x.min(cx);
                let x1 = start_x.max(cx);
                self.frame_drag_ghost = Some(Rect::new(
                    x0,
                    lane_rect.y + 2.0,
                    (x1 - x0).max(2.0),
                    (lane_rect.height - 4.0).max(4.0),
                ));
                self.workspace.hover_hint = Some("划选拼接区间 · 释放生效 / Esc 取消".to_owned());
            }
            Some(ActiveDrag::NoteDraw { start_tick, .. }) => {
                if let Some(pl) = pr_l {
                    let beat_w = pl.beat_width();
                    let snap_b = if fine {
                        0.0
                    } else {
                        piano_roll::snap_beats_for_vm(&self.vm, beat_w)
                    };
                    let step_ticks = if snap_b > 0.0 {
                        (f64::from(snap_b) * PPQ).round().max(60.0) as i64
                    } else {
                        60
                    };
                    let end_tick =
                        (f64::from((pos.x - pl.grid_rect.x) / beat_w) * PPQ).round() as i64;
                    let len = if !fine && piano_roll::is_bar_snap(&self.vm.snap_label) {
                        let (downbeat, _) = pl.bar_edges(&self.vm, end_tick);
                        let (_, minimum) = pl.bar_edges(&self.vm, start_tick);
                        downbeat.max(minimum) - start_tick
                    } else {
                        ((end_tick - start_tick) / step_ticks).max(1) * step_ticks
                    };
                    if let Some(ActiveDrag::NoteDraw { cur_len_ticks, .. }) = &mut self.drag {
                        *cur_len_ticks = len;
                    }
                    self.workspace.hover_hint =
                        Some(format!("绘制音符  {:.2} 拍 · Esc 取消", len as f64 / PPQ));
                }
            }
            Some(ActiveDrag::NoteEdit {
                clip_id,
                note_id,
                orig_start_tick,
                orig_len_ticks,
                orig_key,
                resize_right,
                ..
            }) => {
                if let Some(pl) = pr_l {
                    let beat_w = pl.beat_width();
                    let snap_b = if fine {
                        0.0
                    } else {
                        piano_roll::snap_beats_for_vm(&self.vm, beat_w)
                    };
                    let step_ticks = if snap_b > 0.0 {
                        (f64::from(snap_b) * PPQ).round().max(60.0) as i64
                    } else {
                        30
                    };
                    let raw_dt = f64::from(total.x / beat_w) * PPQ;
                    let bar_snap = !fine && piano_roll::is_bar_snap(&self.vm.snap_label);
                    let initial = if resize_right {
                        orig_start_tick + orig_len_ticks
                    } else {
                        orig_start_tick
                    };
                    let d_ticks = if bar_snap {
                        let destination = initial + raw_dt.round() as i64;
                        let (left, right) = pl.bar_edges(&self.vm, destination);
                        let nearest = if destination - left <= right - destination {
                            left
                        } else {
                            right
                        };
                        if (nearest - destination).abs() < (destination - initial).abs() {
                            nearest - initial
                        } else {
                            0
                        }
                    } else {
                        (raw_dt / step_ticks as f64).round() as i64 * step_ticks
                    };
                    let (new_start, new_len, new_key) = if resize_right {
                        (
                            orig_start_tick,
                            (orig_len_ticks + d_ticks).max(if bar_snap {
                                pl.bar_edges(&self.vm, orig_start_tick).1 - orig_start_tick
                            } else {
                                step_ticks
                            }),
                            orig_key,
                        )
                    } else {
                        let new_k = if total.y.abs() >= pl.row_height() * 0.45 {
                            pl.y_to_pitch(pos.y)
                        } else {
                            orig_key
                        };
                        ((orig_start_tick + d_ticks).max(0), orig_len_ticks, new_k)
                    };
                    if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) {
                        n.start_beat = (new_start as f64 / PPQ) as f32;
                        n.len_beats = (new_len as f64 / PPQ) as f32;
                        n.pitch = i32::from(new_key);
                    }
                    if let Some(ActiveDrag::NoteEdit {
                        cur_start_tick,
                        cur_len_ticks,
                        cur_key,
                        ..
                    }) = &mut self.drag
                    {
                        *cur_start_tick = new_start;
                        *cur_len_ticks = new_len;
                        *cur_key = new_key;
                    }
                    actions.push(V2Action::EditNote {
                        clip_id,
                        note_id,
                        start_tick: new_start,
                        length_ticks: new_len,
                        key: new_key,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::NoteExpr {
                clip_id,
                note_id,
                lane,
                plot,
                point_idx,
                orig_val,
                ..
            }) => {
                let norm = piano_roll::expr_y_to_norm(plot, pos.y);
                let domain_val = piano_roll::expr_norm_to_value(lane, norm);
                let vel = domain_val.round().clamp(1.0, 127.0) as u8;
                let Some(note) = self.vm.midi_notes.iter_mut().find(|n| n.id == note_id) else {
                    return;
                };
                let t_frac = pr_l.as_ref().map_or(0., |pl| {
                    piano_roll::expression_drag_fraction(plot, note, pl.beat_width(), pos.x)
                });
                apply_note_expr_to_vm(note, lane, domain_val, norm, t_frac, point_idx);
                let value = if point_idx.is_some() {
                    orig_val
                } else {
                    domain_val
                };
                if let Some(ActiveDrag::NoteExpr {
                    cur_vel, cur_val, ..
                }) = &mut self.drag
                {
                    if lane == ExprLaneKind::Velocity {
                        *cur_vel = vel;
                    }
                    *cur_val = value;
                }
                if lane == ExprLaneKind::Velocity {
                    self.workspace.hover_hint = Some(format!("力度  {vel} · Esc 取消"));
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id,
                        note_id,
                        velocity: vel,
                        phase: ControlPhase::Update,
                    });
                } else {
                    let label = piano_roll::lane_label(lane);
                    let reading = match lane {
                        ExprLaneKind::Pitch => format!("{:+.1} st", domain_val / 100.),
                        ExprLaneKind::Gain => format!("{domain_val:+.1} dB"),
                        ExprLaneKind::Pan => format!("{:+.0}%", domain_val * 100.),
                        _ => format!("{:.0}%", domain_val * 100.),
                    };
                    self.workspace.hover_hint = Some(format!("{label}  {reading} · Esc 取消"));
                    actions.push(V2Action::SetNoteExpression {
                        clip_id,
                        note_id,
                        lane,
                        value,
                        phase: ControlPhase::Update,
                    });
                }
            }
            Some(ActiveDrag::BrowserItem { name, .. }) => {
                if let Some((position, strip)) = dock_l
                    .as_ref()
                    .and_then(|dock| crate::device_dock::gap_at_point(dock, pos))
                {
                    self.frame_drag_ghost =
                        Some(Rect::new(strip.center().x - 1.5, strip.y, 3., strip.height));
                    let track = self
                        .vm
                        .selected_track()
                        .map_or("当前轨道", |t| t.name.as_str());
                    self.workspace.hover_hint = Some(format!(
                        "{track} › 第 {} 位 · 放入 {name} · Esc 取消",
                        position + 1
                    ));
                    return;
                }
                self.frame_drag_ghost = Some(Rect::new(pos.x - 54.0, pos.y - 12.0, 108.0, 24.0));
                self.workspace.hover_hint =
                    Some(format!("插入 › {name} · 释放到时间轴或设备栏 / Esc 取消"));
            }
            Some(ActiveDrag::Peek {
                peek_id,
                start_offset,
            }) => {
                self.workspace.update(WorkspaceMsg::MovePeek(
                    peek_id,
                    [start_offset[0] + total.x, start_offset[1] + total.y],
                ));
            }
            Some(ActiveDrag::SplitLeft { start_w }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeLeft(start_w + total.x));
            }
            Some(ActiveDrag::SplitRight { start_w }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeRight(start_w - total.x));
            }
            Some(ActiveDrag::SplitBottom { start_h }) => {
                let raw_h = start_h - total.y;
                let snapped_h = if self.workspace.bottom_tab == purloom_ui_core::BottomTab::Devices
                {
                    let mut h = raw_h;
                    for detent in [264.0_f32, 412.0, 548.0] {
                        if (raw_h - detent).abs() <= 9.0 {
                            h = detent;
                            break;
                        }
                    }
                    h
                } else {
                    raw_h
                };
                self.workspace.update(WorkspaceMsg::ResizeBottom(snapped_h));
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arranger;
    use crate::mixer;
    use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton};

    #[test]
    fn gain_readouts_do_not_replace_real_quiet_parameters_with_fader_silence() {
        let mut p = crate::snapshot::test_fixture_vm()
            .devices
            .remove(0)
            .params
            .remove(0);
        p.key = "gain_db".into();
        p.unit = "dB".into();
        p.min = -120.0;
        p.max = 24.0;
        p.bipolar = true;
        for db in [-119.0, -90.0, -60.0, -24.0, -3.0, 3.0] {
            p.value = (db - p.min) / (p.max - p.min);
            assert_eq!(
                format_param_readout(&Default::default(), 0, &p, p.value),
                format!("{db:+.1} dB")
            );
        }
    }

    fn drag_seq(from: Point, to: Point, mods: Modifiers) -> [InputEvent; 4] {
        let mid = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
        [
            InputEvent::PointerDown {
                pos: from,
                button: PointerButton::Primary,
                mods,
                time: 0.1,
            },
            InputEvent::PointerMove {
                pos: mid,
                time: 0.12,
            },
            InputEvent::PointerMove {
                pos: to,
                time: 0.14,
            },
            InputEvent::PointerUp {
                pos: to,
                button: PointerButton::Primary,
                time: 0.16,
            },
        ]
    }

    #[test]
    fn smart_clip_trim_fade_loop_time_select_alt_dup_and_slice_drag() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        let cid = wb.vm.clips[0].id;
        let orig_start = wb.vm.clips[0].start_tick;
        let orig_len = wb.vm.clips[0].length_ticks;
        let cr = wb
            .hits
            .get(arranger::ID_CLIP_BASE.child(cid))
            .expect("clip hit")
            .rect;

        let right_edge = Point::new(cr.right() - 2.5, cr.center().y);
        let out_trim = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &drag_seq(
                right_edge,
                Point::new(right_edge.x - 40.0, right_edge.y),
                Modifiers::default(),
            ),
        );
        assert_eq!(out_trim.actions.iter().filter(|a|matches!(a,V2Action::TrimAudioEdge{source,left:false,at_tick,..}if source.id.0==cid && (*at_tick as f64)<orig_start+orig_len)).count(),1);
        assert!(!out_trim
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::SetClipProperties { .. })));
        assert_eq!(wb.vm.clips[0].length_ticks, orig_len);

        // Esc cancel on Left-edge trim restores start_tick & length_ticks without End.
        let cr2 = wb.hits.get(arranger::ID_CLIP_BASE.child(cid)).unwrap().rect;
        let len_before_cancel = wb.vm.clips[0].length_ticks;
        let left_edge = Point::new(cr2.x + 2.5, cr2.center().y);
        let out_cancel = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &[
                InputEvent::PointerDown {
                    pos: left_edge,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.2,
                },
                InputEvent::PointerMove {
                    pos: Point::new(left_edge.x + 30.0, left_edge.y),
                    time: 0.22,
                },
                InputEvent::Key {
                    key: Key::Escape,
                    mods: Modifiers::default(),
                },
            ],
        );
        assert!((wb.vm.clips[0].start_tick - orig_start).abs() < 1e-6);
        assert!((wb.vm.clips[0].length_ticks - len_before_cancel).abs() < 1e-6);
        assert!(!out_cancel
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::TrimAudioEdge { .. })));
        assert!(!out_cancel.actions.iter().any(|a| matches!(
            a,
            V2Action::SetClipProperties {
                phase: ControlPhase::End,
                ..
            }
        )));

        // 2. Top-left corner FadeIn drag emits SetCompClipFades Begin/End.
        let fi_pt = Point::new(cr2.x + 8.0, cr2.y + 20.0);
        let out_fade = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &drag_seq(
                fi_pt,
                Point::new(fi_pt.x + 36.0, fi_pt.y),
                Modifiers::default(),
            ),
        );
        assert!(wb.vm.clips[0].fade_in_ticks > 0.0);
        assert!(out_fade.actions.iter().any(|a| matches!(
            a,
            V2Action::SetCompClipFades {
                clip_id,
                phase: ControlPhase::End,
                ..
            } if *clip_id == cid
        )));

        wb.vm.clips[0].loop_length_ticks = Some(15360);
        let loop_pt = Point::new(cr2.center().x, cr2.y + 2.5);
        let out_loop = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &drag_seq(
                loop_pt,
                Point::new(loop_pt.x + 60.0, loop_pt.y),
                Modifiers::default(),
            ),
        );
        assert_eq!(wb.vm.clips[0].loop_length_ticks, Some(15360));
        assert_eq!(out_loop.actions.iter().filter(|a| matches!(a,
            V2Action::SetClipLoopLength{clip_id,length_ticks:Some(t),activate:true} if *clip_id==cid && *t > 15360 && *t <= orig_len as i64
        )).count(),1);
        assert!(!out_loop
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::SetClipProperties { .. })));

        // 4. Bottom-half TimeSelect updates loop range without moving clip.
        let start_before_sel = wb.vm.clips[0].start_tick;
        let orig_loop = (
            wb.vm.loop_start_tick,
            wb.vm.loop_end_tick,
            wb.vm.loop_enabled,
        );
        let sel_pt = Point::new(cr2.x + 24.0, cr2.bottom() - 8.0);
        let out_sel = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &drag_seq(
                sel_pt,
                Point::new(sel_pt.x + 56.0, sel_pt.y),
                Modifiers::default(),
            ),
        );
        assert!((wb.vm.clips[0].start_tick - start_before_sel).abs() < 1e-6);
        assert_eq!(
            orig_loop,
            (
                wb.vm.loop_start_tick,
                wb.vm.loop_end_tick,
                wb.vm.loop_enabled
            )
        );
        assert_eq!(out_sel.actions.iter().filter(|a| matches!(a, V2Action::LoopSelectedRange{start_tick,end_tick} if end_tick>start_tick)).count(),1);
        assert!(out_sel
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::SetPlayheadTick(_))));

        let out_dup = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &drag_seq(
                cr2.center(),
                Point::new(cr2.center().x + 48.0, cr2.center().y),
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
            ),
        );
        assert!((wb.vm.clips[0].start_tick - start_before_sel).abs() < 1e-6);
        assert!(out_dup
            .actions
            .contains(&V2Action::SelectClipForCommand(cid)));
        assert!(out_dup.actions.iter().any(|a| matches!(a, V2Action::DropClips { anchor, delta, copy: true, .. } if *anchor == cid && *delta > 0)));

        // 6. Snapped Slice drag emits SelectClip + SetPlayheadTick + SplitSelectedClip without moving clip.
        wb.vm.edit_tool = EditTool::Slice;
        let slice_pt = Point::new(cr2.x + cr2.width * 0.45, cr2.center().y);
        let out_slice = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &drag_seq(
                slice_pt,
                Point::new(slice_pt.x + 12.0, slice_pt.y),
                Modifiers::default(),
            ),
        );
        assert!((wb.vm.clips[0].start_tick - start_before_sel).abs() < 1e-6);
        assert!(out_slice.actions.contains(&V2Action::SelectClip(cid)));
        assert!(out_slice.actions.contains(&V2Action::SplitSelectedClip));
    }

    #[test]
    fn mid_drag_shift_fine_clip_and_delta_fader_zero_jump() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.set_view_mode(crate::snapshot::ViewMode::Mix);
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        // Delta-based fader: initial vertical grab near bottom moves cleanly by delta, Shift gives 0.1x.
        let tid = wb.vm.tracks[0].id;
        let start_db = wb.vm.tracks[0].gain_db;
        let fr = wb
            .hits
            .get(mixer::ID_MIX_FADER_BASE.child(tid))
            .expect("fader hit")
            .rect;
        let p0 = Point::new(fr.center().x, fr.bottom() - 8.0);
        let _ = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &[
                InputEvent::PointerDown {
                    pos: p0,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: 0.10,
                },
                InputEvent::PointerMove {
                    pos: Point::new(p0.x, p0.y - 20.0),
                    time: 0.12,
                },
            ],
        );
        let db_coarse = wb.vm.tracks[0].gain_db;
        assert!(db_coarse > start_db);

        let _ = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &[
                InputEvent::ModifiersChanged(Modifiers {
                    shift: true,
                    ..Modifiers::default()
                }),
                InputEvent::PointerMove {
                    pos: Point::new(p0.x, p0.y - 40.0),
                    time: 0.14,
                },
                InputEvent::PointerUp {
                    pos: Point::new(p0.x, p0.y - 40.0),
                    button: PointerButton::Primary,
                    time: 0.16,
                },
            ],
        );
        let db_fine = wb.vm.tracks[0].gain_db;
        let fine_step = db_fine - db_coarse;
        let coarse_step = db_coarse - start_db;
        assert!(
            fine_step > 0.0 && fine_step < coarse_step * 0.25,
            "mid-drag Shift must apply ~0.1x fine fader delta: coarse={coarse_step} fine={fine_step}"
        );

        // Clip move with mid-drag Shift applies 0.1x fine adjustment with zero jump.
        wb.set_view_mode(crate::snapshot::ViewMode::Arrange);
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        let cid = wb.vm.clips[0].id;
        let c_start = wb.vm.clips[0].start_tick;
        let cr = wb
            .hits
            .get(arranger::ID_CLIP_BASE.child(cid))
            .expect("clip hit")
            .rect;
        let c0 = cr.center();
        let _ = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &[
                InputEvent::PointerDown {
                    pos: c0,
                    button: PointerButton::Primary,
                    mods: Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    },
                    time: 0.20,
                },
                InputEvent::PointerMove {
                    pos: Point::new(c0.x + 50.0, c0.y),
                    time: 0.22,
                },
                InputEvent::PointerUp {
                    pos: Point::new(c0.x + 50.0, c0.y),
                    button: PointerButton::Primary,
                    time: 0.24,
                },
            ],
        );
        let fine_moved = wb.vm.clips[0].start_tick - c_start;
        assert!(fine_moved > 0.0 && fine_moved < 1000.0);
    }
}
