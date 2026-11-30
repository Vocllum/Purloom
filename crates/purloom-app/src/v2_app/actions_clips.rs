use std::collections::BTreeSet;

use purloom_core::{
    Addr, ClipId, Command as CoreCommand, CompSettings, ExprBreakpoint, KeySignatureSpec,
    LanePoint, NewNote, Note, NoteId, Shape, Target, Tick, TrackId, TrackKind, CLIP_GAIN_MAX_DB,
    CLIP_GAIN_MIN_DB, CLIP_PITCH_MAX_SEMITONES, CLIP_PITCH_MIN_SEMITONES, MAX_TIME,
    NOTE_GAIN_MAX_DB, NOTE_GAIN_MIN_DB, NOTE_PITCH_BEND_MAX_CENTS, NOTE_PITCH_BEND_MIN_CENTS,
};
use purloom_features::{ControlPhase, CrossfadeCurve, ExprLaneKind, V2Action};
use purloom_ui_core::{BottomTab, PeekState, PeekTarget, WorkspaceMsg, PPQ};

use crate::studio::{BounceTarget, ClipPropertyPatch, FreezeOptions, Studio};
use crate::v2_sync;
use crate::AppAction;

use super::{default_view_ctx, ActiveGesture, V2Controller};

impl V2Controller {
    pub(super) fn remove_notes_batch(&mut self, clip_id: u64, ids: Vec<NoteId>) {
        self.finish_active_gesture();
        let Some(nc) = self.studio.project().note_clip(ClipId(clip_id)) else {
            return;
        };
        let existing: Vec<NoteId> = ids
            .into_iter()
            .filter(|id| nc.notes().iter().any(|n| n.id == *id))
            .collect();
        if existing.is_empty() {
            return;
        }
        let applied = self.studio.commit(CoreCommand::RemoveNotes {
            clip: ClipId(clip_id),
            ids: existing,
        });
        self.record_applied_message(applied.message);
    }

    pub(super) fn apply_clip_action(&mut self, action: &V2Action) {
        match action {
            // D. Track Automation (3 variants)
            V2Action::ToggleTrackAutomation(id) => {
                self.finish_active_gesture();
                let tid = TrackId(*id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let next = !self.studio.track_ui_meta(tid).automation_open;
                let applied = self.studio.set_track_automation_open(tid, next);
                self.record_applied_message(applied.message);
            }
            V2Action::SelectTrackAutomationTarget { track_id, param } => {
                self.finish_active_gesture();
                let tid = TrackId(*track_id);
                if self.studio.project().track(tid).is_none() {
                    return;
                }
                let resolved = resolve_track_auto_target(&self.studio, tid, param);
                let applied_target = self.studio.set_track_automation_target(tid, resolved);
                self.record_applied_message(applied_target.message);
                let applied_open = self.studio.set_track_automation_open(tid, true);
                self.record_applied_message(applied_open.message);
            }
            V2Action::SetTrackAutoPoint {
                track_id,
                tick,
                value,
                phase,
            } => {
                self.apply_track_auto_point(
                    TrackId(*track_id),
                    ActiveGesture::TrackAuto {
                        track_id: *track_id,
                    },
                    *tick,
                    *value,
                    *phase,
                );
            }

            // E. Clips, Arranger Ops & Comping (19 variants)
            V2Action::SelectClip(id) => {
                self.select_clip_in_app(*id);
            }
            V2Action::MoveClip {
                clip_id,
                start_tick,
                phase,
            } => {
                if !start_tick.is_finite() {
                    return;
                }
                let start = Tick((start_tick.round() as i64).clamp(0, MAX_TIME - 1));
                let cmd = if let Some(c) = self.studio.project().clips().get(&ClipId(*clip_id)) {
                    CoreCommand::MoveClip {
                        id: ClipId(*clip_id),
                        track: c.track,
                        start,
                    }
                } else if let Some(nc) = self.studio.project().note_clip(ClipId(*clip_id)) {
                    CoreCommand::MoveNoteClipTo {
                        id: ClipId(*clip_id),
                        track: nc.track,
                        start,
                    }
                } else {
                    return;
                };
                self.commit_grouped_gesture(ActiveGesture::MoveClip(*clip_id), *phase, cmd);
            }
            V2Action::CreateClip {
                track_id,
                start_tick,
                length_ticks,
            } => {
                self.finish_active_gesture();
                if !self.studio.is_open() || !start_tick.is_finite() || !length_ticks.is_finite() {
                    return;
                }
                let tid = self
                    .studio
                    .project()
                    .track(TrackId(*track_id))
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
                let Some(track) = tid else {
                    self.record_error("no track available to create clip");
                    return;
                };
                let start = Tick((start_tick.round() as i64).clamp(0, MAX_TIME - 1));
                let len = Tick(
                    (length_ticks.round() as i64).clamp(1, MAX_TIME.saturating_sub(start.0).max(1)),
                );
                match self.studio.create_note_clip(track, start, len) {
                    Ok(new_id) => {
                        self.select_clip_in_app(new_id.0);
                    }
                    Err(applied) => self.record_applied_message(applied.message),
                }
            }
            V2Action::SetClipColor {
                clip_id,
                custom_color,
            } => {
                self.finish_active_gesture();
                let applied = self.studio.set_clip_color(ClipId(*clip_id), *custom_color);
                self.record_applied_message(applied.message);
            }
            V2Action::SetClipProperties {
                clip_id,
                start_tick,
                length_ticks,
                source_offset_ticks,
                loop_enabled,
                loop_bars,
                gain_db,
                transpose,
                phase,
            } => {
                if !self.studio.is_open() {
                    return;
                }
                let cid = ClipId(*clip_id);
                let is_note_clip = self.studio.project().note_clip(cid).is_some();
                let is_audio_clip = self.studio.project().clips().contains_key(&cid);
                if !is_note_clip && !is_audio_clip {
                    return;
                }
                let bar_ticks = self.studio.bar_ticks().max(1);
                let start = start_tick
                    .filter(|v| v.is_finite())
                    .map(|v| Tick((v.round() as i64).clamp(0, MAX_TIME - 1)));
                let length = length_ticks
                    .filter(|v| v.is_finite())
                    .map(|v| Tick((v.round() as i64).clamp(1, MAX_TIME)));
                let loop_length_ticks =
                    loop_bars.filter(|v| v.is_finite() && *v > 0.0).map(|bars| {
                        Some(
                            ((f64::from(bars) * bar_ticks as f64).round() as i64)
                                .clamp(1, MAX_TIME),
                        )
                    });
                let gain = gain_db.filter(|v| v.is_finite());

                let mut note_clip_target_pitch = None;
                let pitch_semitones = if let Some(target_st) = *transpose {
                    let clamped_st = (target_st as f32)
                        .clamp(CLIP_PITCH_MIN_SEMITONES, CLIP_PITCH_MAX_SEMITONES);
                    if is_note_clip {
                        let prev_st =
                            self.studio.clip_mix_props(cid).pitch_semitones.round() as i32;
                        let delta = (clamped_st.round() as i32) - prev_st;
                        note_clip_target_pitch = Some(clamped_st);
                        (delta != 0).then_some(delta as f32)
                    } else {
                        Some(clamped_st)
                    }
                } else {
                    None
                };

                let patch = ClipPropertyPatch {
                    start,
                    length,
                    source_offset: *source_offset_ticks,
                    loop_enabled: *loop_enabled,
                    loop_length_ticks,
                    gain_db: gain,
                    pitch_semitones,
                    color: None,
                };
                self.run_grouped_gesture(
                    ActiveGesture::ClipProperties(*clip_id),
                    *phase,
                    move |studio| {
                        let applied = studio.set_clip_properties(&[cid], patch);
                        if applied.message.is_some() {
                            return applied;
                        }
                        if let Some(target_pitch) = note_clip_target_pitch {
                            let mut mix = studio.clip_mix_props(cid);
                            if (mix.pitch_semitones - target_pitch).abs() > 1e-4 {
                                mix.pitch_semitones = target_pitch;
                                let mix_applied = studio.commit(CoreCommand::SetClipMixProps {
                                    clip: cid,
                                    props: (!mix.is_default()).then_some(mix),
                                });
                                if mix_applied.message.is_some() || mix_applied.changed {
                                    return mix_applied;
                                }
                            }
                        }
                        applied
                    },
                );
            }
            V2Action::SplitSelectedClip => {
                self.finish_active_gesture();
                let cid = self.workbench.vm.selected_clip_id;
                if cid != 0 {
                    self.studio.select_v2_clip(ClipId(cid));
                }
                let applied = self
                    .studio
                    .perform(AppAction::SplitAtPlayStart, default_view_ctx());
                self.record_applied_message(applied.message);
            }
            V2Action::DuplicateSelectedClip => {
                self.finish_active_gesture();
                let cid = self.workbench.vm.selected_clip_id;
                if cid != 0 {
                    self.studio.select_v2_clip(ClipId(cid));
                }
                let applied = self
                    .studio
                    .perform(AppAction::DuplicateSelection, default_view_ctx());
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.first() {
                        self.workbench.vm.selected_clip_id = new_id;
                    }
                }
                self.record_applied_message(applied.message);
            }
            V2Action::ConsolidateSelectedClips => {
                self.finish_active_gesture();
                let clips = self.selected_or_track_clip_ids();
                if clips.is_empty() {
                    self.record_error("no clip selected to consolidate");
                    return;
                }
                let applied = self.studio.consolidate_clips(&clips, None);
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.iter().find(|&&id| {
                        self.studio.project().clips().contains_key(&ClipId(id))
                            || self.studio.project().note_clip(ClipId(id)).is_some()
                    }) {
                        self.select_clip_in_app(new_id);
                    }
                }
                self.record_applied_message(applied.message);
            }
            V2Action::QuantizeSelection => {
                self.finish_active_gesture();
                let clips = self.selected_or_track_clip_ids();
                if clips.is_empty() {
                    return;
                }
                let grid_ticks =
                    snap_label_to_ticks(&self.workbench.vm.snap_label, self.studio.bar_ticks());
                let groove = self.studio.groove_pct();
                let applied = self
                    .studio
                    .quantize_selection(&clips, grid_ticks, Some(groove));
                self.record_applied_message(applied.message);
            }
            V2Action::BounceSelectionOrTrack => {
                self.finish_active_gesture();
                let cid = ClipId(self.workbench.vm.selected_clip_id);
                let (tid, start, end) = if let Some(&ac) = self.studio.project().clips().get(&cid) {
                    let end = self
                        .studio
                        .project()
                        .clip_end(cid)
                        .unwrap_or_else(|| Tick(ac.start.0 + self.studio.bar_ticks().max(960)));
                    (ac.track, ac.start, end)
                } else if let Some(nc) = self.studio.project().note_clip(cid) {
                    (
                        nc.track,
                        nc.start,
                        Tick(nc.start.0.saturating_add(nc.length.0)),
                    )
                } else {
                    let tid = TrackId(self.workbench.vm.selected_track_id);
                    let (start, end) = comp_or_track_range(&self.studio, tid);
                    (tid, start, end)
                };
                match self.studio.bounce_range_in_place(
                    tid,
                    start,
                    end,
                    BounceTarget::NewAudioTrack { name: None },
                    FreezeOptions::default(),
                ) {
                    Ok(report) => {
                        self.select_clip_in_app(report.clip_id.0);
                        self.record_notice(format!("Bounced to {}", report.rel_path));
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::DeleteSelectedClip => {
                self.finish_active_gesture();
                let cid = self.workbench.vm.selected_clip_id;
                if cid != 0 {
                    self.studio.select_v2_clip(ClipId(cid));
                }
                let applied = self
                    .studio
                    .perform(AppAction::DeleteSelection, default_view_ctx());
                if applied.changed {
                    self.workbench.vm.selected_clip_id = 0;
                }
                self.record_applied_message(applied.message);
            }
            V2Action::OpenClipInDock(id) => {
                self.select_clip_in_app(*id);
                self.workbench.workspace.bottom_open = true;
                self.workbench.workspace.bottom_tab = BottomTab::Clip;
            }
            V2Action::OpenClipPeek(id) => {
                let clip_exists = self.studio.project().clips().contains_key(&ClipId(*id))
                    || self.studio.project().note_clip(ClipId(*id)).is_some();
                if !clip_exists {
                    return;
                }
                self.select_clip_in_app(*id);
                let target = PeekTarget::Clip(*id);
                if !self
                    .workbench
                    .workspace
                    .peeks
                    .iter()
                    .any(|p| p.target == target)
                {
                    let peek_id = self.unique_peek_id(*id, 10_000);
                    self.workbench
                        .workspace
                        .update(WorkspaceMsg::OpenPeek(PeekState::new(
                            peek_id, target, [0.0; 4],
                        )));
                }
            }
            V2Action::FlattenComp => {
                self.finish_active_gesture();
                let tid = TrackId(self.workbench.vm.selected_track_id);
                let xfade_ms = self.studio.comp_settings().crossfade_ms;
                let crossfade_ticks = ((f64::from(xfade_ms) / 1000.0)
                    * (self.workbench.vm.bpm.max(20.0) / 60.0)
                    * PPQ)
                    .round()
                    .max(0.0) as i64;
                if let Err(err) = self.studio.flatten_comp_to_clips(tid, crossfade_ticks) {
                    self.record_error(err.to_string());
                }
            }
            V2Action::BounceCompNewClip => {
                self.finish_active_gesture();
                let tid = TrackId(self.workbench.vm.selected_track_id);
                let (start, end) = comp_or_track_range(&self.studio, tid);
                match self.studio.bounce_range_in_place(
                    tid,
                    start,
                    end,
                    BounceTarget::NewAudioTrack { name: None },
                    FreezeOptions::default(),
                ) {
                    Ok(report) => {
                        self.select_clip_in_app(report.clip_id.0);
                    }
                    Err(err) => self.record_error(err.to_string()),
                }
            }
            V2Action::SwipeCompRange {
                track_id,
                lane_index,
                start_tick,
                end_tick,
            } => {
                self.finish_active_gesture();
                if !start_tick.is_finite() || !end_tick.is_finite() {
                    return;
                }
                let a = (start_tick.round() as i64).clamp(0, MAX_TIME - 1);
                let b = (end_tick.round() as i64).clamp(0, MAX_TIME);
                let lo = a.min(b).clamp(0, MAX_TIME - 1);
                let hi = a.max(b).clamp(lo + 1, MAX_TIME);
                let tid = TrackId(*track_id);
                if let Err(err) = self
                    .studio
                    .swipe_comp_range(tid, *lane_index, Tick(lo), Tick(hi))
                {
                    self.record_error(err.to_string());
                }
            }
            V2Action::AuditionTakeLane {
                track_id,
                lane_index,
            } => {
                self.studio
                    .set_audition_take_lane(TrackId(*track_id), *lane_index);
            }
            V2Action::SetCompSettings {
                crossfade_ms,
                curve,
                zero_cross,
                auto_xfade,
                hide_unused,
            } => {
                self.finish_active_gesture();
                let settings = CompSettings {
                    crossfade_ms: if crossfade_ms.is_finite() {
                        *crossfade_ms
                    } else {
                        12.0
                    },
                    curve: match curve {
                        CrossfadeCurve::Linear => -0.5,
                        CrossfadeCurve::EqualPower => 0.0,
                    },
                    zero_cross: *zero_cross,
                    auto_xfade: *auto_xfade,
                    hide_unused: *hide_unused,
                };
                let applied = self.studio.set_comp_settings(settings);
                self.record_applied_message(applied.message);
            }
            V2Action::SetCompClipFades {
                clip_id,
                gain_db,
                fade_in_ticks,
                fade_out_ticks,
                phase,
            } => {
                if !self.studio.is_open()
                    || !gain_db.is_finite()
                    || !fade_in_ticks.is_finite()
                    || !fade_out_ticks.is_finite()
                {
                    return;
                }
                let resolved_cid = if *clip_id != 0
                    && (self
                        .studio
                        .project()
                        .clips()
                        .contains_key(&ClipId(*clip_id))
                        || self.studio.project().note_clip(ClipId(*clip_id)).is_some())
                {
                    Some(ClipId(*clip_id))
                } else {
                    let tid = TrackId(self.workbench.vm.selected_track_id);
                    self.studio
                        .take_lanes(tid)
                        .into_iter()
                        .find_map(|lane| lane.source_clip)
                        .or_else(|| {
                            let sel = ClipId(self.workbench.vm.selected_clip_id);
                            (sel.0 != 0
                                && (self.studio.project().clips().contains_key(&sel)
                                    || self.studio.project().note_clip(sel).is_some()))
                            .then_some(sel)
                        })
                };
                let Some(cid) = resolved_cid else {
                    return;
                };
                let mut mix = self.studio.clip_mix_props(cid);
                mix.gain_db = gain_db.clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
                mix.fade_in_ticks = Tick(fade_in_ticks.round().clamp(0.0, MAX_TIME as f64) as i64);
                mix.fade_out_ticks =
                    Tick(fade_out_ticks.round().clamp(0.0, MAX_TIME as f64) as i64);
                let cmd = CoreCommand::SetClipMixProps {
                    clip: cid,
                    props: (!mix.is_default()).then_some(mix),
                };
                self.commit_grouped_gesture(ActiveGesture::CompClipFades(cid.0), *phase, cmd);
            }

            // F. Piano Roll Notes & Expression (8 variants)
            V2Action::AddNote {
                clip_id,
                start_tick,
                length_ticks,
                key,
                velocity,
            } => {
                self.finish_active_gesture();
                if self.studio.project().note_clip(ClipId(*clip_id)).is_none() {
                    return;
                }
                let note = NewNote {
                    start: Tick((*start_tick).clamp(0, MAX_TIME - 1)),
                    length: Tick((*length_ticks).clamp(1, MAX_TIME)),
                    key: (*key).min(127),
                    velocity: (*velocity).clamp(1, 127),
                };
                let applied = self.studio.commit(CoreCommand::AddNotes {
                    clip: ClipId(*clip_id),
                    notes: vec![note],
                });
                self.record_applied_message(applied.message);
            }
            V2Action::EditNote {
                clip_id,
                note_id,
                start_tick,
                length_ticks,
                key,
                phase,
            } => {
                let Some(existing) = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .and_then(|nc| nc.notes().iter().find(|n| n.id == NoteId(*note_id)))
                    .copied()
                else {
                    return;
                };
                let updated = Note {
                    id: existing.id,
                    start: Tick((*start_tick).clamp(0, MAX_TIME - 1)),
                    length: Tick((*length_ticks).clamp(1, MAX_TIME)),
                    key: (*key).min(127),
                    velocity: existing.velocity,
                };
                let cmd = CoreCommand::EditNotes {
                    clip: ClipId(*clip_id),
                    notes: vec![updated],
                };
                let tag = ActiveGesture::EditNote {
                    clip_id: *clip_id,
                    note_id: *note_id,
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::RemoveNote { clip_id, note_id } => {
                self.finish_active_gesture();
                let exists = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .is_some_and(|nc| nc.notes().iter().any(|n| n.id == NoteId(*note_id)));
                if !exists {
                    return;
                }
                let applied = self.studio.commit(CoreCommand::RemoveNotes {
                    clip: ClipId(*clip_id),
                    ids: vec![NoteId(*note_id)],
                });
                self.record_applied_message(applied.message);
            }
            V2Action::SetNoteVelocity {
                clip_id,
                note_id,
                velocity,
                phase,
            } => {
                let Some(existing) = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .and_then(|nc| nc.notes().iter().find(|n| n.id == NoteId(*note_id)))
                    .copied()
                else {
                    return;
                };
                let updated = Note {
                    velocity: (*velocity).clamp(1, 127),
                    ..existing
                };
                let cmd = CoreCommand::EditNotes {
                    clip: ClipId(*clip_id),
                    notes: vec![updated],
                };
                let tag = ActiveGesture::NoteVelocity {
                    clip_id: *clip_id,
                    note_id: *note_id,
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::SetNoteExpression {
                clip_id,
                note_id,
                lane,
                value,
                phase,
            } => {
                if !value.is_finite() {
                    return;
                }
                let Some(existing) = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .and_then(|nc| nc.notes().iter().find(|n| n.id == NoteId(*note_id)))
                    .copied()
                else {
                    return;
                };
                let tag = ActiveGesture::NoteExpression {
                    clip_id: *clip_id,
                    note_id: *note_id,
                    lane: *lane,
                };
                if *lane == ExprLaneKind::Velocity {
                    let updated = Note {
                        velocity: (value.round() as i32).clamp(1, 127) as u8,
                        ..existing
                    };
                    let cmd = CoreCommand::EditNotes {
                        clip: ClipId(*clip_id),
                        notes: vec![updated],
                    };
                    self.commit_grouped_gesture(tag, *phase, cmd);
                    return;
                }
                let mut expr = self.studio.note_expression(existing.id);
                let note_len = existing.length.0.max(1);
                let vm_curve = (self.workbench.vm.expr_lane == *lane)
                    .then(|| {
                        self.workbench
                            .vm
                            .midi_notes
                            .iter()
                            .find(|n| n.id == *note_id && n.mpe_curve.len() >= 2)
                            .map(|n| n.mpe_curve.clone())
                    })
                    .flatten();
                match lane {
                    ExprLaneKind::Velocity => unreachable!(),
                    ExprLaneKind::Chance => {
                        expr.chance = value.clamp(0.0, 1.0);
                    }
                    ExprLaneKind::Gain => {
                        expr.gain_db = value.clamp(NOTE_GAIN_MIN_DB, NOTE_GAIN_MAX_DB);
                    }
                    ExprLaneKind::Pan => {
                        expr.pan = value.clamp(-1.0, 1.0);
                    }
                    ExprLaneKind::Timbre => {
                        let v = value.clamp(0.0, 1.0);
                        expr.timbre = v;
                        expr.timbre_envelope =
                            build_mpe_envelope(vm_curve.as_deref(), note_len, v, |norm| {
                                norm.clamp(0.0, 1.0)
                            });
                    }
                    ExprLaneKind::Pressure => {
                        let v = value.clamp(0.0, 1.0);
                        expr.pressure = v;
                        expr.pressure_envelope =
                            build_mpe_envelope(vm_curve.as_deref(), note_len, v, |norm| {
                                norm.clamp(0.0, 1.0)
                            });
                    }
                    ExprLaneKind::Pitch => {
                        let v = value.clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS);
                        expr.pitch_bend_cents = v;
                        expr.pitch_envelope =
                            build_mpe_envelope(vm_curve.as_deref(), note_len, v, |norm| {
                                ((norm.clamp(0.0, 1.0) * 2.0 - 1.0)
                                    * purloom_features::piano_roll::EXPR_PITCH_MAX_CENTS)
                                    .clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS)
                            });
                    }
                }
                let sanitized = expr.sanitized();
                let cmd = CoreCommand::SetNoteExpression {
                    note: existing.id,
                    expression: (!sanitized.is_default()).then_some(sanitized),
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::SetPianoRollAutoPoint {
                clip_id,
                tick,
                value,
                phase,
            } => {
                let tid = self
                    .studio
                    .project()
                    .note_clip(ClipId(*clip_id))
                    .map(|nc| nc.track)
                    .or_else(|| {
                        self.studio
                            .project()
                            .clips()
                            .get(&ClipId(*clip_id))
                            .map(|c| c.track)
                    })
                    .unwrap_or(TrackId(self.workbench.vm.selected_track_id));
                self.apply_track_auto_point(
                    tid,
                    ActiveGesture::PianoRollAuto { clip_id: *clip_id },
                    *tick,
                    *value,
                    *phase,
                );
            }
            V2Action::QuantizeNotes { clip_id } => {
                self.finish_active_gesture();
                let cid = if *clip_id != 0 {
                    ClipId(*clip_id)
                } else {
                    ClipId(self.workbench.vm.selected_clip_id)
                };
                if cid.0 == 0 || self.studio.project().note_clip(cid).is_none() {
                    return;
                }
                let grid_ticks =
                    snap_label_to_ticks(&self.workbench.vm.snap_label, self.studio.bar_ticks());
                let swing = (self.studio.groove_pct() as f32) / 100.0;
                let selected: BTreeSet<NoteId> = self
                    .workbench
                    .vm
                    .midi_notes
                    .iter()
                    .filter(|n| n.selected)
                    .map(|n| NoteId(n.id))
                    .collect();
                let sel_opt = (!selected.is_empty()).then_some(&selected);
                let applied = self
                    .studio
                    .quantize_notes_selected(cid, sel_opt, grid_ticks, swing, 1.0);
                self.record_applied_message(applied.message);
            }
            V2Action::ToggleScaleLock(enabled) => {
                self.workbench.vm.pr_scale_lock = *enabled;
                if *enabled && self.studio.is_open() && self.studio.key_signature().is_none() {
                    let detected = self
                        .studio
                        .detect_clip_key_signature(ClipId(self.workbench.vm.selected_clip_id))
                        .unwrap_or(KeySignatureSpec {
                            root_pitch_class: 0,
                            scale_code: 0,
                        });
                    let applied = self.studio.set_key_signature(Some(detected));
                    self.record_applied_message(applied.message);
                }
            }

            _ => {}
        }
    }

    fn selected_or_track_clip_ids(&self) -> Vec<ClipId> {
        let mut set = BTreeSet::new();
        let sel = self.studio.editor().selection();
        for &cid in &sel.clips {
            if self.studio.project().clips().contains_key(&cid) {
                set.insert(cid);
            }
        }
        for &cid in &sel.note_clips {
            if self.studio.project().note_clip(cid).is_some() {
                set.insert(cid);
            }
        }
        if self.workbench.vm.selected_clip_id != 0 {
            let cid = ClipId(self.workbench.vm.selected_clip_id);
            if self.studio.project().clips().contains_key(&cid)
                || self.studio.project().note_clip(cid).is_some()
            {
                set.insert(cid);
            }
        }
        if set.is_empty() && self.workbench.vm.selected_track_id != 0 {
            let tid = TrackId(self.workbench.vm.selected_track_id);
            for (&cid, clip) in self.studio.project().clips() {
                if clip.track == tid {
                    set.insert(cid);
                }
            }
            for (&cid, nc) in self.studio.project().note_clips() {
                if nc.track == tid {
                    set.insert(cid);
                }
            }
        }
        set.into_iter().collect()
    }

    fn apply_track_auto_point(
        &mut self,
        track_id: TrackId,
        tag: ActiveGesture,
        tick: f64,
        value: f32,
        phase: ControlPhase,
    ) {
        if !self.studio.is_open()
            || !tick.is_finite()
            || !value.is_finite()
            || self.studio.project().track(track_id).is_none()
        {
            return;
        }
        let target = self
            .studio
            .track_ui_meta(track_id)
            .active_automation_target
            .or_else(|| {
                self.workbench
                    .vm
                    .tracks
                    .iter()
                    .find(|t| t.id == track_id.0 && !t.auto_label.is_empty())
                    .and_then(|t| resolve_track_auto_target(&self.studio, track_id, &t.auto_label))
            })
            .unwrap_or(Target::Gain(track_id));
        let clamped_val = match &target {
            Target::Gain(_) => f64::from(value.clamp(0.0, purloom_core::MAX_GAIN)),
            Target::Pan(_) => f64::from(value.clamp(-1.0, 1.0)),
            Target::Param(_) => f64::from(value.clamp(0.0, 1.0)),
        };
        let point = LanePoint {
            tick: Tick((tick.round() as i64).clamp(0, MAX_TIME - 1)),
            value: clamped_val,
            shape: Shape::Linear,
        };
        self.run_grouped_gesture(tag, phase, move |studio| {
            studio.set_automation_point(target, point)
        });
    }

    pub(super) fn select_clip_in_app(&mut self, id: u64) {
        let owner = self
            .studio
            .project()
            .clips()
            .get(&ClipId(id))
            .map(|c| c.track)
            .or_else(|| {
                self.studio
                    .project()
                    .note_clip(ClipId(id))
                    .map(|nc| nc.track)
            });
        if let Some(track_id) = owner {
            self.workbench.vm.selected_clip_id = id;
            self.workbench.vm.selected_track_id = track_id.0;
            self.studio.select_v2_clip(ClipId(id));
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
        }
    }
}

fn comp_or_track_range(studio: &Studio, track_id: TrackId) -> (Tick, Tick) {
    let segs = studio.active_comp_segments(track_id);
    if !segs.is_empty() {
        let start = segs.iter().map(|s| s.start).min().unwrap_or(Tick(0));
        let end = segs.iter().map(|s| s.end).max().unwrap_or(Tick(3840));
        if end > start {
            return (start, end);
        }
    }
    if let Some(lr) = studio.project().loop_range() {
        if lr.end > lr.start {
            return (lr.start, lr.end);
        }
    }
    let bar = studio.bar_ticks().max(960);
    (Tick(0), Tick(bar * 4))
}

fn resolve_track_auto_target(studio: &Studio, track_id: TrackId, param: &str) -> Option<Target> {
    let trimmed = param.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    if lower == "volume" || lower == "gain" || trimmed == "音量" {
        return Some(Target::Gain(track_id));
    }
    if lower == "pan" || trimmed == "声像" {
        return Some(Target::Pan(track_id));
    }
    let targets = studio.track_automation_targets(track_id);
    if let Some(found) = targets.iter().find(|t| {
        t.name.eq_ignore_ascii_case(trimmed)
            || t.name
                .rsplit('·')
                .next()
                .is_some_and(|tail| tail.trim().eq_ignore_ascii_case(trimmed))
            || matches!(&t.target, Target::Param(addr) if addr.key.as_str().eq_ignore_ascii_case(trimmed))
    }) {
        return Some(found.target.clone());
    }
    if let Some(tr) = studio.project().track(track_id) {
        for dev in &tr.devices {
            if let Some(suite) = dev.inner.as_deref() {
                if let Some(exp) = suite.exposed.iter().find(|e| {
                    e.name.eq_ignore_ascii_case(trimmed)
                        || e.key.as_str().eq_ignore_ascii_case(trimmed)
                }) {
                    return Some(Target::Param(Addr {
                        device: dev.id,
                        key: exp.key.clone(),
                    }));
                }
            }
        }
    }
    None
}

fn snap_label_to_ticks(label: &str, bar_ticks: i64) -> i64 {
    let q = (PPQ.round() as i64).max(1);
    let bar = bar_ticks.max(q);
    match label.trim() {
        "1/1" | "1 小节" | "1 Bar" => bar,
        "1/2" => (q * 2).max(1),
        "1/4" => q,
        "1/8" => (q / 2).max(1),
        "1/16" | "自适应" => (q / 4).max(1),
        "1/32" => (q / 8).max(1),
        "1/64" => (q / 16).max(1),
        _ => (q / 4).max(1),
    }
}

fn build_mpe_envelope(
    vm_curve: Option<&[(f32, f32)]>,
    note_len: i64,
    fallback_val: f32,
    map_norm: impl Fn(f32) -> f32,
) -> Vec<ExprBreakpoint> {
    if let Some(curve) = vm_curve {
        if curve.len() >= 2 {
            let mut pts: Vec<ExprBreakpoint> = curve
                .iter()
                .filter(|(t, v)| t.is_finite() && v.is_finite())
                .map(|&(t, v)| {
                    let offset =
                        ((t.clamp(0.0, 1.0) * note_len as f32).round() as i64).clamp(0, note_len);
                    ExprBreakpoint::new(Tick(offset), map_norm(v))
                })
                .collect();
            pts.sort_by_key(|bp| bp.offset_ticks.0);
            pts.dedup_by_key(|bp| bp.offset_ticks.0);
            if pts.len() >= 2 {
                return pts;
            }
        }
    }
    vec![
        ExprBreakpoint::new(Tick(0), fallback_val),
        ExprBreakpoint::new(Tick(note_len.max(1)), fallback_val),
    ]
}
