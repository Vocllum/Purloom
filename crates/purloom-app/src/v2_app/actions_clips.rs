use std::collections::BTreeSet;

use purloom_core::{
    Addr, ClipId, ClipWarpSpec, Command as CoreCommand, CompSettings, ExprBreakpoint,
    KeySignatureSpec, LaneId, LanePoint, NewNote, Note, NoteId, Shape, Target, Tick, TrackId,
    TrackKind, WarpPin, WarpStretchMode, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB,
    CLIP_PITCH_MAX_SEMITONES, CLIP_PITCH_MIN_SEMITONES, MAX_NOTE_KEY, MAX_TIME, NOTE_GAIN_MAX_DB,
    NOTE_GAIN_MIN_DB, NOTE_PITCH_BEND_MAX_CENTS, NOTE_PITCH_BEND_MIN_CENTS,
};
use purloom_features::snapshot::{AudioTrimVm, AUDIO_EDGE_STALE_NOTICE};
use purloom_features::{
    AutoPointVm, ChordVm, ControlPhase, CrossfadeCurve, ExprLaneKind, V2Action,
};
use purloom_ui_core::{BottomTab, PeekState, PeekTarget, WorkspaceMsg, PPQ};

use crate::studio::{
    rdp_thin, AutoWriteMode, BounceTarget, ClipPropertyPatch, FreezeOptions, ScaleKind, Studio,
    DEFAULT_RDP_EPSILON,
};
use crate::v2_sync;
use crate::AppAction;

use super::{default_view_ctx, ActiveGesture, V2Controller};

enum AutomationOrigin {
    Arrangement(TrackId),
    PianoRoll(ClipId),
}

/// Non-destructive MIDI transform operations exposed on `V2Controller` (A9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiTransformOp {
    Humanize {
        timing_jitter_ticks: i64,
        velocity_jitter: u8,
    },
    Legato {
        gap_ticks: i64,
    },
    Transpose {
        semitones: i8,
    },
    Invert {
        pivot_pitch: Option<u8>,
    },
    Retrograde,
    DoubleSpeed,
    HalfSpeed,
}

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
        if applied.changed && clip_id == self.workbench.vm.selected_clip_id {
            self.refresh_selected_clip_chords();
        }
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
                let meta = self.studio.track_ui_meta(tid);
                let implicit_target = self
                    .workbench
                    .vm
                    .tracks
                    .iter()
                    .find(|tr| tr.id == *id && !tr.auto_points.is_empty())
                    .and_then(|tr| tr.auto_target.clone());
                let applied = if !meta.automation_open
                    && meta.active_automation_target.is_none()
                    && implicit_target.is_some()
                {
                    self.studio
                        .set_track_automation_target(tid, implicit_target)
                } else {
                    self.studio
                        .set_track_automation_open(tid, !meta.automation_open)
                };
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
            V2Action::MoveTrackAutoPoint {
                track_id,
                target,
                from,
                to,
            } => {
                self.move_auto_point(
                    AutomationOrigin::Arrangement(TrackId(*track_id)),
                    target,
                    *from,
                    *to,
                );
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
            V2Action::SelectClipForCommand(id) => {
                if self.workbench.vm.effective_selected_clip_ids().contains(id) {
                    self.workbench.vm.selected_clip_id = *id;
                    self.select_effective_clips_in_studio();
                } else {
                    self.select_clip_in_app(*id);
                }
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
                let ids = self.workbench.vm.effective_selected_clip_ids();
                let applied = if ids.len() > 1
                    && ids.contains(clip_id)
                    && !self.workbench.vm.color_apply_to_track
                {
                    self.studio.commit(CoreCommand::Batch(
                        ids.into_iter()
                            .map(|id| CoreCommand::SetClipColor {
                                clip: ClipId(id),
                                color: *custom_color,
                            })
                            .collect(),
                    ))
                } else {
                    self.studio.set_clip_color(ClipId(*clip_id), *custom_color)
                };
                self.record_applied_message(applied.message);
            }
            V2Action::SetAudioClipMuted { clip_id, muted } => {
                let clip = ClipId(*clip_id);
                if !self.studio.is_open()
                    || self.workbench.vm.selected_clip_id != *clip_id
                    || !self.studio.project().clips().contains_key(&clip)
                {
                    return;
                }
                self.finish_active_gesture();
                let mut mix = self.studio.clip_mix_props(clip);
                if mix.muted == *muted {
                    return;
                }
                mix.muted = *muted;
                let applied = self
                    .studio
                    .set_clip_mix_props(clip, (!mix.is_default()).then_some(mix));
                self.record_applied_message(applied.message);
            }
            V2Action::TrimAudioEdge {
                source,
                scope,
                left,
                at_tick,
            } => {
                let current = |studio: &Studio| {
                    studio.is_open()
                        && *scope == (studio.generation().0, studio.revision())
                        && studio.project().clips().get(&source.id) == Some(source)
                };
                if !current(&self.studio) {
                    self.record_error(AUDIO_EDGE_STALE_NOTICE);
                    return;
                }
                if let Some(problem) =
                    AudioTrimVm::blocked_reason(self.studio.project(), *source, *left)
                {
                    self.record_error(problem);
                    return;
                }
                let commands = match crate::editor::audio_edge_commands(
                    self.studio.project(),
                    *source,
                    *left,
                    Tick(*at_tick),
                    self.studio.audio().and_then(|a| a.rate),
                ) {
                    Ok(commands) => commands,
                    Err(message) => {
                        self.record_error(message);
                        return;
                    }
                };
                if !commands.is_empty() {
                    self.finish_active_gesture();
                    if !current(&self.studio) {
                        self.record_error(AUDIO_EDGE_STALE_NOTICE);
                        return;
                    }
                    let applied = self.studio.commit(CoreCommand::Batch(commands));
                    self.record_applied_message(applied.message);
                }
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
                let bar_ticks = self.workbench.vm.bar_ticks().max(1.);
                let start = start_tick
                    .filter(|v| v.is_finite())
                    .map(|v| Tick((v.round() as i64).clamp(0, MAX_TIME - 1)));
                let length = length_ticks
                    .filter(|v| v.is_finite())
                    .map(|v| Tick((v.round() as i64).clamp(1, MAX_TIME)));
                let loop_length_ticks =
                    loop_bars.filter(|v| v.is_finite() && *v > 0.0).map(|bars| {
                        Some(((f64::from(bars) * bar_ticks).round() as i64).clamp(1, MAX_TIME))
                    });
                let gain = gain_db.filter(|v| v.is_finite());

                let pitch_semitones = transpose.map(|target| {
                    let residual = if is_audio_clip {
                        let current = self.studio.clip_mix_props(cid).pitch_semitones;
                        let (coarse, _) = purloom_features::ClipVm::pitch_parts(current);
                        current - coarse as f32
                    } else {
                        0.
                    };
                    (target as f32 + residual)
                        .clamp(CLIP_PITCH_MIN_SEMITONES, CLIP_PITCH_MAX_SEMITONES)
                });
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
                    move |studio| studio.set_displayed_clip_properties(cid, patch),
                );
            }
            V2Action::SplitSelectedAt(at) => {
                self.finish_active_gesture();
                self.select_effective_clips_in_studio();
                let applied = self.studio.split_selected_at(Tick(*at));
                if applied.changed {
                    self.workbench.arranger_range = None;
                }
                self.record_applied_message(applied.message);
            }
            V2Action::SplitSelectedClip => {
                self.finish_active_gesture();
                self.select_effective_clips_in_studio();
                let applied = if self.studio.play_requested() && self.workbench.vm.playing {
                    let at = Tick(self.workbench.vm.playhead_tick.round() as i64);
                    self.studio.split_selected_at(at)
                } else {
                    self.studio
                        .perform(AppAction::SplitAtPlayStart, default_view_ctx())
                };
                self.record_applied_message(applied.message);
            }
            V2Action::DropClips {
                anchor,
                track,
                delta,
                copy,
            } => {
                self.finish_active_gesture();
                self.select_effective_clips_in_studio();
                let applied =
                    self.studio
                        .drop_clips(ClipId(*anchor), TrackId(*track), *delta, *copy);
                if applied.changed {
                    if *copy {
                        self.sync_clip_selection();
                    }
                    self.workbench.arranger_range = None;
                    self.workbench.vm.selected_track_id = *track;
                }
                self.record_applied_message(applied.message);
            }
            V2Action::DuplicateSelectedClip => {
                self.finish_active_gesture();
                self.select_effective_clips_in_studio();
                let applied = self
                    .studio
                    .perform(AppAction::DuplicateSelection, default_view_ctx());
                if applied.changed {
                    self.sync_clip_selection();
                    self.workbench.arranger_range = None;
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
                let count = clips.len();
                let applied = self
                    .studio
                    .consolidate_span(&clips, None, self.selected_span());
                if applied.changed {
                    if let Some(&new_id) = applied.changes.created.iter().rev().find(|&&id| {
                        self.studio.project().clips().contains_key(&ClipId(id))
                            || self.studio.project().note_clip(ClipId(id)).is_some()
                    }) {
                        self.select_clip_in_app(new_id);
                    }
                    self.refresh_selected_clip_chords();
                    self.workbench.arranger_range = None;
                    self.record_notice(format!("已合并 {count} 个片段"));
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
                let applied = self.studio.quantize_span(
                    &clips,
                    grid_ticks,
                    Some(groove),
                    self.selected_span().map(|(_, lo, hi)| (lo, hi)),
                );
                if applied.changed {
                    v2_sync::reproject_and_enrich(
                        &self.studio,
                        &mut self.workbench.vm,
                        &mut self.sync,
                    );
                    self.refresh_selected_clip_chords();
                    self.record_notice(format!("已量化 {} 个片段，律动 {}%", clips.len(), groove));
                }
                self.record_applied_message(applied.message);
            }
            V2Action::BounceSelectionOrTrack => {
                let _ = self.bounce_in_place(false);
            }
            V2Action::BounceWholeTrack(id) => {
                self.finish_active_gesture();
                let track = TrackId(*id);
                if self
                    .studio
                    .project()
                    .track(track)
                    .is_none_or(|source| source.kind != TrackKind::AudioOrInstrument)
                {
                    self.record_error("请选择音频轨或乐器轨，组轨、返回轨和主输出暂不支持并轨");
                    return;
                }
                let applied = self.studio.bounce_selection_or_track(track, &[], None);
                if let Some(&id) = applied
                    .changes
                    .created
                    .iter()
                    .find(|&&id| self.studio.project().audio_clip(ClipId(id)).is_some())
                {
                    self.workbench.arranger_range = None;
                    self.workbench.delete_key_removes_track = false;
                    self.select_clip_in_app(id);
                    self.record_notice("已将整条轨道渲染到新音频轨");
                }
                self.record_applied_message(applied.message);
            }
            V2Action::DeleteSelectedClip => {
                self.finish_active_gesture();
                self.select_effective_clips_in_studio();
                let applied = self
                    .studio
                    .perform(AppAction::DeleteSelection, default_view_ctx());
                if applied.changed {
                    self.workbench.vm.selected_clip_id = 0;
                    self.workbench.vm.selected_clip_ids.clear();
                    self.workbench.arranger_range = None;
                    self.workbench.delete_key_removes_track = false;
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
                let settings = self.studio.comp_settings();
                let xfade_ms = if settings.auto_xfade {
                    settings.crossfade_ms
                } else {
                    0.0
                };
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
                if applied.changed && *clip_id == self.workbench.vm.selected_clip_id {
                    self.refresh_selected_clip_chords();
                }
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
                if matches!(phase, ControlPhase::End | ControlPhase::Cancel)
                    && *clip_id == self.workbench.vm.selected_clip_id
                {
                    self.refresh_selected_clip_chords();
                }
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
                if applied.changed && *clip_id == self.workbench.vm.selected_clip_id {
                    self.refresh_selected_clip_chords();
                }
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
                let vm_curve = (self.workbench.vm.expr_lane == *lane
                    && self.workbench.vm.selected_clip_id == *clip_id)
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
                        expr.timbre_envelope = build_mpe_envelope(
                            vm_curve.as_deref(),
                            note_len,
                            &expr.timbre_envelope,
                            v,
                            |norm| norm.clamp(0.0, 1.0),
                        );
                    }
                    ExprLaneKind::Pressure => {
                        let v = value.clamp(0.0, 1.0);
                        expr.pressure = v;
                        expr.pressure_envelope = build_mpe_envelope(
                            vm_curve.as_deref(),
                            note_len,
                            &expr.pressure_envelope,
                            v,
                            |norm| norm.clamp(0.0, 1.0),
                        );
                    }
                    ExprLaneKind::Pitch => {
                        let v = value.clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS);
                        expr.pitch_bend_cents = v;
                        expr.pitch_envelope = build_mpe_envelope(
                            vm_curve.as_deref(),
                            note_len,
                            &expr.pitch_envelope,
                            v,
                            |norm| {
                                ((norm.clamp(0.0, 1.0) * 2.0 - 1.0)
                                    * purloom_features::piano_roll::EXPR_PITCH_MAX_CENTS)
                                    .clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS)
                            },
                        );
                    }
                }
                let sanitized = expr.sanitized();
                let cmd = CoreCommand::SetNoteExpression {
                    note: existing.id,
                    expression: (!sanitized.is_default()).then_some(sanitized),
                };
                self.commit_grouped_gesture(tag, *phase, cmd);
            }
            V2Action::MovePianoRollAutoPoint {
                clip_id,
                target,
                from,
                to,
            } => {
                self.move_auto_point(
                    AutomationOrigin::PianoRoll(ClipId(*clip_id)),
                    target,
                    *from,
                    *to,
                );
            }
            V2Action::SetPianoRollAutoPoint {
                clip_id,
                tick,
                value,
                phase,
            } => {
                let Some(clip) = self.studio.project().note_clip(ClipId(*clip_id)) else {
                    return;
                };
                let tid = clip.track;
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
                let selected = self.selected_note_ids_for_clip(cid);
                let sel_opt = (!selected.is_empty()).then_some(&selected);
                let applied = self
                    .studio
                    .quantize_notes_selected(cid, sel_opt, grid_ticks, swing, 1.0);
                if applied.changed {
                    v2_sync::reproject_and_enrich(
                        &self.studio,
                        &mut self.workbench.vm,
                        &mut self.sync,
                    );
                    self.refresh_selected_clip_chords();
                    self.record_notice("Quantized notes");
                }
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
                self.refresh_selected_clip_chords();
            }
            V2Action::CycleAutoWriteMode => {
                self.cycle_auto_write_mode();
            }
            V2Action::SetAutoWriteMode(mode) => {
                use purloom_features::topbar::TopBarAutoMode;
                let mapped = match mode {
                    TopBarAutoMode::Read => AutoWriteMode::Read,
                    TopBarAutoMode::Touch => AutoWriteMode::Touch,
                    TopBarAutoMode::Latch => AutoWriteMode::Latch,
                    TopBarAutoMode::Write => AutoWriteMode::Write,
                };
                self.set_auto_write_mode(mapped);
            }
            V2Action::ToggleFreezeSelectedTrack => {
                self.toggle_freeze_selected_track();
            }
            V2Action::BounceTrackInPlace { replace_on_track } => {
                self.bounce_in_place(*replace_on_track);
            }
            V2Action::ApplyGroove(pct) => {
                self.apply_groove_to_selection(*pct);
            }
            V2Action::DetectClipChords(clip_id) => {
                if *clip_id != 0 {
                    let chords = self.detect_clip_chords_for(*clip_id);
                    self.workbench.vm.chords = chords;
                } else {
                    self.refresh_selected_clip_chords();
                }
            }
            V2Action::SetClipFinePitch { clip_id, cents } => {
                let cid = ClipId(*clip_id);
                if !self.studio.is_open()
                    || !self.studio.project().clips().contains_key(&cid)
                    || !(-50..50).contains(cents)
                {
                    return;
                }
                let previous = self.studio.clip_mix_props(cid).pitch_semitones;
                let (coarse, _) = purloom_features::ClipVm::pitch_parts(previous);
                let next = (coarse as f32 + *cents as f32 / 100.)
                    .clamp(CLIP_PITCH_MIN_SEMITONES, CLIP_PITCH_MAX_SEMITONES);
                if previous == next {
                    return;
                }
                self.finish_active_gesture();
                let patch = ClipPropertyPatch {
                    pitch_semitones: Some(next),
                    ..Default::default()
                };
                let applied = self.studio.set_displayed_clip_properties(cid, patch);
                self.record_applied_message(applied.message);
            }
            V2Action::SetClipLoopLength {
                clip_id,
                length_ticks,
                activate,
            } => {
                if !self.studio.is_open() || (*activate && length_ticks.is_none()) {
                    return;
                }
                let cid = ClipId(*clip_id);
                let project = self.studio.project();
                let Some(clip) = project.clips().get(&cid) else {
                    return;
                };
                let Some(end) = project
                    .complete_warp_clip_end(cid, None)
                    .or_else(|| project.clip_end(cid))
                else {
                    return;
                };
                let prev = self.studio.clip_mix_props(cid);
                if length_ticks.is_some_and(|ticks| !(1..=end.0 - clip.start.0).contains(&ticks))
                    || (prev.loop_length_ticks.map(|t| t.0) == *length_ticks
                        && (!*activate || prev.loop_enabled))
                {
                    return;
                }
                self.finish_active_gesture();
                let patch = ClipPropertyPatch {
                    loop_length_ticks: Some(*length_ticks),
                    loop_enabled: activate.then_some(true),
                    ..Default::default()
                };
                let applied = self.studio.set_displayed_clip_properties(cid, patch);
                self.record_applied_message(applied.message);
            }
            V2Action::SetClipWarpMode { clip_id, mode } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let cid = ClipId(*clip_id);
                if !self.studio.project().clips().contains_key(&cid) {
                    return;
                }
                let next_mode = purloom_features::snapshot::parse_warp_mode_label(mode);
                let pins = self
                    .studio
                    .project()
                    .clip_warp_spec(cid)
                    .map(|s| s.pins.clone())
                    .unwrap_or_default();
                let applied = self.studio.commit(CoreCommand::SetClipWarpSpec {
                    clip: cid,
                    warp: Some(ClipWarpSpec {
                        mode: next_mode,
                        pins,
                    }),
                });
                self.record_applied_message(applied.message);
            }
            V2Action::SetClipWarpRatio {
                clip_id,
                ratio,
                phase,
            } => {
                if !self.studio.is_open() || !ratio.is_finite() {
                    return;
                }
                let cid = ClipId(*clip_id);
                let Some(clip) = self.studio.project().clips().get(&cid).cloned() else {
                    return;
                };
                let sample_rate = self
                    .studio
                    .project()
                    .assets()
                    .get(&clip.asset)
                    .map(|a| a.sample_rate)
                    .unwrap_or_else(|| self.studio.project().preferred_sample_rate())
                    .max(1);
                let bpm = f64::from(
                    self.studio
                        .project()
                        .tempo_map()
                        .tempo_at(clip.start)
                        .milli_bpm(),
                ) / 1000.0;
                let natural_secs = clip.source_frames as f64 / f64::from(sample_rate);
                let natural_ticks = (natural_secs * (bpm / 60.0) * PPQ).max(1.0);
                let r = ratio.clamp(0.25, 4.0);
                let is_unity = (r - 1.0).abs() <= 0.001;
                let new_len = Tick(((natural_ticks * f64::from(r)).round() as i64).max(1));

                let mut spec = self
                    .studio
                    .project()
                    .clip_warp_spec(cid)
                    .cloned()
                    .unwrap_or(ClipWarpSpec {
                        mode: WarpStretchMode::Beats,
                        pins: Vec::new(),
                    });
                if !is_unity && spec.mode == WarpStretchMode::Off {
                    spec.mode = WarpStretchMode::Beats;
                }
                let cmd = CoreCommand::Batch(vec![
                    CoreCommand::SetClipWarpSpec {
                        clip: cid,
                        warp: Some(spec),
                    },
                    CoreCommand::SetClipStretch {
                        id: cid,
                        length: (!is_unity).then_some(new_len),
                    },
                ]);
                self.commit_grouped_gesture(ActiveGesture::ClipWarpRatio(*clip_id), *phase, cmd);
            }
            V2Action::UpsertWarpMarker {
                clip_id,
                beat,
                source_frame,
            } => {
                self.finish_active_gesture();
                if !self.studio.is_open() || !beat.is_finite() {
                    return;
                }
                let cid = ClipId(*clip_id);
                let Some(clip) = self.studio.project().clips().get(&cid) else {
                    return;
                };
                let max_src = clip.source_frames.max(0) as u64;
                let clamped_frame = ((*source_frame).max(0) as u64).min(max_src);
                let song_tick = Tick(((*beat).max(0.0) * PPQ).round() as i64);
                let mut spec = self
                    .studio
                    .project()
                    .clip_warp_spec(cid)
                    .cloned()
                    .unwrap_or(ClipWarpSpec {
                        mode: WarpStretchMode::Beats,
                        pins: Vec::new(),
                    });
                if spec.mode == WarpStretchMode::Off {
                    spec.mode = WarpStretchMode::Beats;
                }
                spec.pins
                    .retain(|p| p.source_frame != clamped_frame && p.song_tick != song_tick);
                spec.pins.push(WarpPin {
                    source_frame: clamped_frame,
                    song_tick,
                    locked: true,
                });
                spec.pins.sort_by_key(|p| p.source_frame);
                // Enforce strict monotonicity in both source_frame and song_tick.
                let mut mono: Vec<WarpPin> = Vec::with_capacity(spec.pins.len());
                for p in spec.pins {
                    if let Some(last) = mono.last() {
                        if p.source_frame <= last.source_frame || p.song_tick <= last.song_tick {
                            continue;
                        }
                    }
                    mono.push(p);
                }
                spec.pins = mono;
                let applied = self.studio.commit(CoreCommand::SetClipWarpSpec {
                    clip: cid,
                    warp: Some(spec),
                });
                self.record_applied_message(applied.message);
            }
            V2Action::RemoveWarpMarker { clip_id, index } => {
                self.finish_active_gesture();
                if !self.studio.is_open() {
                    return;
                }
                let cid = ClipId(*clip_id);
                let Some(mut spec) = self.studio.project().clip_warp_spec(cid).cloned() else {
                    return;
                };
                if *index < spec.pins.len() {
                    spec.pins.remove(*index);
                    let applied = self.studio.commit(CoreCommand::SetClipWarpSpec {
                        clip: cid,
                        warp: Some(spec),
                    });
                    self.record_applied_message(applied.message);
                }
            }
            V2Action::ReverseAudioClip(clip_id) => self.edit_audio_selection(*clip_id, None),
            V2Action::NormalizeAudioClip { clip_id, target_db } => {
                self.edit_audio_selection(*clip_id, Some(*target_db))
            }
            V2Action::TransposeSelectedNotes { clip_id, semitones } => {
                let st = (*semitones).clamp(-127, 127) as i8;
                let ids = self.clip_edit_targets(*clip_id);
                let span = self.selected_span();
                if ids.len() == 1 && span.is_none() {
                    self.apply_midi_transform(
                        ids[0].0,
                        MidiTransformOp::Transpose { semitones: st },
                    );
                } else {
                    self.finish_active_gesture();
                    let mut commands = Vec::new();
                    for clip in ids {
                        let Some(nc) = self.studio.project().note_clip(clip) else {
                            continue;
                        };
                        let notes: Vec<_> = nc
                            .notes()
                            .iter()
                            .copied()
                            .filter_map(|mut note| {
                                let start = nc.start.0 + note.start.0;
                                if span.is_some_and(|(track, lo, hi)| {
                                    nc.track != track
                                        || start < lo.0
                                        || start + note.length.0 > hi.0
                                }) {
                                    return None;
                                }
                                let key = (i16::from(note.key) + i16::from(st))
                                    .clamp(0, i16::from(MAX_NOTE_KEY))
                                    as u8;
                                if key == note.key {
                                    return None;
                                }
                                note.key = key;
                                Some(note)
                            })
                            .collect();
                        if !notes.is_empty() {
                            commands.push(CoreCommand::EditNotes { clip, notes });
                        }
                    }
                    if !commands.is_empty() {
                        let applied = self.studio.commit(CoreCommand::Batch(commands));
                        if applied.changed {
                            self.refresh_selected_clip_chords();
                        }
                        self.record_applied_message(applied.message);
                    }
                }
            }
            V2Action::LegatoNotes { clip_id } => {
                let _ =
                    self.apply_midi_transform(*clip_id, MidiTransformOp::Legato { gap_ticks: 0 });
            }
            V2Action::HumanizeNotes {
                clip_id,
                timing_ticks,
                velocity_delta,
            } => {
                let _ = self.apply_midi_transform(
                    *clip_id,
                    MidiTransformOp::Humanize {
                        timing_jitter_ticks: *timing_ticks,
                        velocity_jitter: *velocity_delta,
                    },
                );
            }
            V2Action::ScaleNoteTiming { clip_id, factor } => {
                if !factor.is_finite() || *factor <= 0.0 {
                    return;
                }
                if (*factor - 0.5).abs() < 1e-3 {
                    let _ = self.apply_midi_transform(*clip_id, MidiTransformOp::DoubleSpeed);
                } else if (*factor - 2.0).abs() < 1e-3 {
                    let _ = self.apply_midi_transform(*clip_id, MidiTransformOp::HalfSpeed);
                } else {
                    self.finish_active_gesture();
                    let cid = if *clip_id != 0 {
                        ClipId(*clip_id)
                    } else {
                        ClipId(self.workbench.vm.selected_clip_id)
                    };
                    let Some(nc) = self.studio.project().note_clip(cid) else {
                        return;
                    };
                    let nc_start = nc.start.0;
                    let nc_length = nc.length.0;
                    let all_notes: Vec<Note> = nc.notes().to_vec();
                    let selected = self.selected_note_ids_for_clip(cid);
                    let targets: Vec<Note> = if selected.is_empty() {
                        all_notes
                    } else {
                        all_notes
                            .into_iter()
                            .filter(|n| selected.contains(&n.id))
                            .collect()
                    };
                    if targets.is_empty() {
                        return;
                    }
                    let f = f64::from(factor.clamp(0.125, 8.0));
                    let anchor = targets.iter().map(|n| n.start.0).min().unwrap_or(0);
                    let mut edited = Vec::with_capacity(targets.len());
                    let mut max_end = nc_length;
                    for mut note in targets {
                        let rel = note.start.0.saturating_sub(anchor) as f64;
                        let next_start = anchor
                            .saturating_add((rel * f).round() as i64)
                            .clamp(0, MAX_TIME - 1);
                        let next_len = ((note.length.0 as f64 * f).round() as i64)
                            .clamp(1, MAX_TIME.saturating_sub(next_start).max(1));
                        note.start = Tick(next_start);
                        note.length = Tick(next_len);
                        max_end = max_end.max(next_start.saturating_add(next_len));
                        edited.push(note);
                    }
                    let target_clip_len = max_end.min(MAX_TIME.saturating_sub(nc_start).max(1));
                    let applied = if target_clip_len > nc_length {
                        self.studio.commit(CoreCommand::Batch(vec![
                            CoreCommand::ResizeNoteClip {
                                id: cid,
                                length: Tick(target_clip_len),
                            },
                            CoreCommand::EditNotes {
                                clip: cid,
                                notes: edited,
                            },
                        ]))
                    } else {
                        self.studio.commit(CoreCommand::EditNotes {
                            clip: cid,
                            notes: edited,
                        })
                    };
                    if applied.changed {
                        v2_sync::reproject_and_enrich(
                            &self.studio,
                            &mut self.workbench.vm,
                            &mut self.sync,
                        );
                        self.refresh_selected_clip_chords();
                    }
                    self.record_applied_message(applied.message);
                }
            }

            _ => {}
        }
    }

    // --- A7: Real-Time Automation Recording (Read / Touch / Latch / Write + rdp_thin) ---

    pub(super) fn topbar_auto_mode_from(
        mode: AutoWriteMode,
    ) -> purloom_features::topbar::TopBarAutoMode {
        match mode {
            AutoWriteMode::Off | AutoWriteMode::Read => {
                purloom_features::topbar::TopBarAutoMode::Read
            }
            AutoWriteMode::Touch => purloom_features::topbar::TopBarAutoMode::Touch,
            AutoWriteMode::Latch => purloom_features::topbar::TopBarAutoMode::Latch,
            AutoWriteMode::Write => purloom_features::topbar::TopBarAutoMode::Write,
        }
    }

    pub fn auto_write_mode(&self) -> AutoWriteMode {
        self.auto_record.mode()
    }

    pub fn set_auto_write_mode(&mut self, mode: AutoWriteMode) {
        self.release_automation_control();
        self.finish_active_gesture();
        if self.auto_record.mode() != mode {
            if !self.flush_auto_record_session() {
                return;
            }
            self.auto_record.set_mode(mode);
        }

        let write_enabled = !matches!(mode, AutoWriteMode::Off | AutoWriteMode::Read);
        if self.studio.is_open() {
            let applied = self.studio.set_automation_write_enabled(write_enabled);
            self.record_applied_message(applied.message);
            if mode == AutoWriteMode::Write {
                let tid = TrackId(self.workbench.vm.selected_track_id);
                if self.studio.project().track(tid).is_some() {
                    let target = self.active_track_auto_target(tid);
                    let init_val = self.current_auto_target_value(&target);
                    self.auto_record.arm_target(target, init_val);
                }
            }
            if write_enabled && self.studio.play_requested() {
                self.auto_record
                    .start_transport(self.studio.playhead_tick());
            }
        }
        self.workbench.vm.automation_arm = write_enabled;
        self.workbench.vm.auto_write_mode = Self::topbar_auto_mode_from(mode);
        self.record_notice(format!("Automation mode: {}", format_auto_write_mode(mode)));
    }

    pub fn cycle_auto_write_mode(&mut self) -> AutoWriteMode {
        let next = match self.auto_record.mode() {
            AutoWriteMode::Off | AutoWriteMode::Read => AutoWriteMode::Touch,
            AutoWriteMode::Touch => AutoWriteMode::Latch,
            AutoWriteMode::Latch => AutoWriteMode::Write,
            AutoWriteMode::Write => AutoWriteMode::Read,
        };
        self.set_auto_write_mode(next);
        next
    }

    pub fn record_automation_gesture(
        &mut self,
        target: Target,
        tick: Tick,
        value: f32,
        phase: ControlPhase,
    ) {
        if !self.studio.is_open() || !value.is_finite() {
            return;
        }
        let mode = self.auto_record.mode();
        if matches!(mode, AutoWriteMode::Off | AutoWriteMode::Read) {
            return;
        }
        if mode == AutoWriteMode::Write && !self.auto_record.is_armed(&target) {
            let init_val = self.current_auto_target_value(&target);
            self.auto_record.arm_target(target.clone(), init_val);
        }
        match phase {
            ControlPhase::Begin => {
                self.auto_record.begin_touch(target, tick, value);
            }
            ControlPhase::Update => {
                if !self.auto_record.is_touched(&target) {
                    self.auto_record.begin_touch(target.clone(), tick, value);
                }
                self.auto_record.record_sample(target, tick, value);
            }
            ControlPhase::End => {
                if !self.auto_record.is_touched(&target) {
                    self.auto_record.begin_touch(target.clone(), tick, value);
                }
                self.auto_record.record_sample(target.clone(), tick, value);
                let applied = self.auto_record.end_touch(&mut self.studio, &target, tick);
                self.record_applied_message(applied.message);
            }
            ControlPhase::Cancel => {
                if mode == AutoWriteMode::Touch {
                    self.auto_record.discard_touch(&target);
                } else if self.auto_record.is_touched(&target) {
                    let applied = self.auto_record.end_touch(&mut self.studio, &target, tick);
                    self.record_applied_message(applied.message);
                }
            }
        }
    }

    pub fn flush_auto_record_session(&mut self) -> bool {
        if !self.studio.is_open() {
            self.auto_record.clear();
            return true;
        }
        self.release_automation_control();
        let tick = self.studio.playhead_tick();
        self.auto_record.stop_transport(tick);
        let flushed = self.studio.flush_auto_record(&mut self.auto_record);
        let completed = flushed.changed || flushed.message.is_none();
        self.record_applied_message(flushed.message);
        completed
    }

    pub fn thin_automation_lane(&mut self, target: &Target, epsilon: f64) -> bool {
        if !self.studio.is_open() {
            return false;
        }
        let Some(lane_id) = find_lane_for_target(self.studio.project(), target) else {
            return false;
        };
        let Some(lane) = self.studio.project().lane(lane_id) else {
            return false;
        };
        let raw_pts: Vec<(Tick, f64)> = lane.points().iter().map(|p| (p.tick, p.value)).collect();
        if raw_pts.len() <= 2 {
            return false;
        }
        let eps = if epsilon.is_finite() {
            epsilon.max(0.0)
        } else {
            DEFAULT_RDP_EPSILON
        };
        let thinned = rdp_thin(&raw_pts, eps);
        if thinned.len() >= raw_pts.len() {
            return false;
        }
        let insert: Vec<LanePoint> = thinned
            .into_iter()
            .map(|(tick, value)| LanePoint {
                tick,
                value,
                shape: Shape::Linear,
            })
            .collect();
        let applied = self.studio.commit(CoreCommand::EditLane {
            id: lane_id,
            remove: 0..raw_pts.len(),
            insert,
        });
        self.record_applied_message(applied.message);
        applied.changed
    }

    // --- A8: Track Freeze / Unfreeze / Consolidate / Bounce In Place ---

    pub fn is_track_frozen(&self, track_id: u64) -> bool {
        self.studio.is_track_frozen(TrackId(track_id))
    }

    pub fn freeze_track(&mut self, track_id: u64) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return false;
        }
        let tid = TrackId(track_id);
        let Some(track_name) = self.studio.project().track(tid).map(|t| t.name.clone()) else {
            self.record_error(format!("track {track_id} not found"));
            return false;
        };
        if self.studio.is_track_frozen(tid) {
            self.record_notice(format!("Track '{track_name}' is already frozen"));
            return false;
        }
        match self.studio.freeze_track(tid, FreezeOptions::default()) {
            Ok(report) => {
                self.workbench.vm.selected_track_id = tid.0;
                self.select_clip_in_app(report.clip_id.0);
                self.record_notice(format!(
                    "Froze '{track_name}' ({} frames, bypassed {} device(s))",
                    report.frames, report.bypassed_devices
                ));
                true
            }
            Err(err) => {
                self.record_error(err.to_string());
                false
            }
        }
    }

    pub fn unfreeze_track(&mut self, track_id: u64) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return false;
        }
        let tid = TrackId(track_id);
        let track_name = self
            .studio
            .project()
            .track(tid)
            .map_or_else(|| format!("Track {track_id}"), |t| t.name.clone());
        match self.studio.unfreeze_track(tid) {
            Ok(report) => {
                self.workbench.vm.selected_track_id = tid.0;
                if let Some(&cid) = report
                    .restored_note_clips
                    .first()
                    .or_else(|| report.restored_audio_clips.first())
                {
                    self.select_clip_in_app(cid.0);
                } else {
                    v2_sync::reproject_and_enrich(
                        &self.studio,
                        &mut self.workbench.vm,
                        &mut self.sync,
                    );
                }
                self.refresh_selected_clip_chords();
                self.record_notice(format!(
                    "Unfroze '{track_name}' (restored {} device(s))",
                    report.restored_devices
                ));
                true
            }
            Err(err) => {
                self.record_error(err.to_string());
                false
            }
        }
    }

    pub fn toggle_freeze_selected_track(&mut self) -> bool {
        let tid = self.resolve_target_audio_or_inst_track().map_or(0, |t| t.0);
        if tid == 0 {
            self.record_error("no freezeable track selected");
            return false;
        }
        if self.is_track_frozen(tid) {
            self.unfreeze_track(tid)
        } else {
            self.freeze_track(tid)
        }
    }

    pub fn bounce_in_place(&mut self, replace_on_track: bool) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return false;
        }
        if !replace_on_track && self.workbench.vm.view_mode == purloom_features::ViewMode::Arrange {
            let ids = self.clip_edit_targets(0);
            let range = self.selected_span().map(|(_, lo, hi)| (lo, hi));
            if !ids.is_empty() || range.is_some() {
                let reports = match self.studio.bounce_selected_clips(&ids, range) {
                    Ok(reports) => reports,
                    Err(err) => {
                        self.record_error(err.to_string());
                        return false;
                    }
                };
                let clips: Vec<_> = reports.iter().map(|r| r.clip_id).collect();
                self.studio.select_v2_clips(&clips);
                self.sync_clip_selection();
                self.workbench.vm.selected_track_id = reports[0].target_track_id.0;
                self.workbench.arranger_range = None;
                self.workbench.delete_key_removes_track = false;
                self.record_notice(format!("已并轨到 {} 条新音频轨", reports.len()));
                return true;
            }
        }
        let cid = ClipId(self.workbench.vm.selected_clip_id);
        let (tid, start, end, explicit_range) =
            if let Some(&ac) = self.studio.project().clips().get(&cid) {
                let end = self
                    .studio
                    .project()
                    .clip_end(cid)
                    .unwrap_or_else(|| Tick(ac.start.0 + self.studio.bar_ticks().max(960)));
                (ac.track, ac.start, end, false)
            } else if let Some(nc) = self.studio.project().note_clip(cid) {
                (
                    nc.track,
                    nc.start,
                    Tick(nc.start.0.saturating_add(nc.length.0)),
                    false,
                )
            } else {
                let selected = self.workbench.vm.selected_track_id;
                let Some(tid) = self
                    .resolve_target_audio_or_inst_track()
                    .filter(|id| selected == 0 || id.0 == selected)
                else {
                    self.record_error("请选择要并轨的音频轨或乐器轨");
                    return false;
                };
                if !replace_on_track
                    && self.workbench.vm.view_mode == purloom_features::ViewMode::Arrange
                    && self.studio.project().loop_range().is_none()
                {
                    match self.studio.whole_track_bounce_span(tid) {
                        Ok((start, end)) => (tid, start, end, false),
                        Err(err) => {
                            self.record_error(err.to_string());
                            return false;
                        }
                    }
                } else {
                    let (start, end) = comp_or_track_range(&self.studio, tid);
                    (tid, start, end, true)
                }
            };
        let target = if replace_on_track {
            BounceTarget::ReplaceOnTrack
        } else {
            BounceTarget::NewAudioTrack { name: None }
        };
        match self.studio.bounce_span(
            tid,
            start,
            end,
            target,
            FreezeOptions::default(),
            explicit_range,
        ) {
            Ok(report) => {
                self.select_clip_in_app(report.clip_id.0);
                self.record_notice(format!("Bounced to {}", report.rel_path));
                true
            }
            Err(err) => {
                self.record_error(err.to_string());
                false
            }
        }
    }

    // --- A9: Quantize, ApplyGroove, MIDI Transforms & Chord Detection ---

    pub fn apply_groove_to_selection(&mut self, groove_pct: Option<u32>) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return false;
        }
        let pct = groove_pct
            .map(|p| p.min(100))
            .unwrap_or_else(|| self.studio.groove_pct());
        let grid_ticks =
            snap_label_to_ticks(&self.workbench.vm.snap_label, self.studio.bar_ticks());

        let need_flag_update = groove_pct.is_some() && pct != self.studio.groove_pct();
        let group_opened = if need_flag_update {
            self.studio.begin_edit_group().is_ok()
        } else {
            false
        };
        if need_flag_update {
            let mut flags = self.studio.studio_flags();
            flags.groove_pct = pct;
            let flag_applied = self
                .studio
                .commit(CoreCommand::SetProjectStudioFlags { flags });
            self.record_applied_message(flag_applied.message);
        }

        let sel_cid = ClipId(self.workbench.vm.selected_clip_id);
        let applied = if sel_cid.0 != 0 && self.studio.project().note_clip(sel_cid).is_some() {
            let selected = self.selected_note_ids_for_clip(sel_cid);
            let sel_opt = (!selected.is_empty()).then_some(&selected);
            self.studio.quantize_notes_selected(
                sel_cid,
                sel_opt,
                grid_ticks,
                (pct as f32) / 100.0,
                1.0,
            )
        } else {
            let clips = self.selected_or_track_clip_ids();
            if clips.is_empty() {
                if group_opened {
                    let _ = self.studio.end_edit_group();
                }
                self.record_error("no clip selected to apply groove");
                return false;
            }
            self.studio
                .quantize_selection(&clips, grid_ticks, Some(pct))
        };

        if group_opened {
            let _ = self.studio.end_edit_group();
        }
        if applied.changed {
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            self.refresh_selected_clip_chords();
            self.record_notice(format!("Applied {pct}% groove"));
        }
        self.record_applied_message(applied.message);
        applied.changed || need_flag_update
    }

    pub fn apply_midi_transform(&mut self, clip_id: u64, op: MidiTransformOp) -> bool {
        self.finish_active_gesture();
        if !self.studio.is_open() {
            self.record_error("no project is open");
            return false;
        }
        let cid = if clip_id != 0 {
            ClipId(clip_id)
        } else {
            ClipId(self.workbench.vm.selected_clip_id)
        };
        let Some(nc) = self.studio.project().note_clip(cid) else {
            self.record_error("no MIDI clip selected for transform");
            return false;
        };
        let nc_start = nc.start.0;
        let nc_length = nc.length.0;
        let all_notes: Vec<Note> = nc.notes().to_vec();
        if all_notes.is_empty() {
            return false;
        }

        let selected = self.selected_note_ids_for_clip(cid);
        let sel_opt = (!selected.is_empty()).then_some(&selected);
        let target_notes: Vec<Note> = match sel_opt {
            Some(ids) => all_notes
                .iter()
                .copied()
                .filter(|n| ids.contains(&n.id))
                .collect(),
            None => all_notes,
        };
        if target_notes.is_empty() {
            return false;
        }

        let applied = match op {
            MidiTransformOp::Humanize {
                timing_jitter_ticks,
                velocity_jitter,
            } => {
                let seed = cid.0.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ self.studio.revision().wrapping_add(1);
                self.studio.humanize_notes_selected(
                    cid,
                    sel_opt,
                    seed,
                    timing_jitter_ticks,
                    velocity_jitter,
                )
            }
            MidiTransformOp::Legato { gap_ticks } => {
                self.studio.legato_notes_selected(cid, sel_opt, gap_ticks)
            }
            MidiTransformOp::Transpose { semitones } => {
                if semitones == 0 {
                    return false;
                }
                if self.workbench.vm.pr_scale_lock {
                    if let Some(ks) = self
                        .studio
                        .key_signature()
                        .or_else(|| self.studio.detect_clip_key_signature(cid))
                    {
                        let scale = key_sig_scale_kind(ks);
                        self.studio.scale_lock_and_transpose_selected(
                            cid,
                            sel_opt,
                            ks.root_pitch_class,
                            scale,
                            semitones,
                        )
                    } else {
                        self.commit_note_transform_edit(cid, &target_notes, |mut note| {
                            note.key = (i16::from(note.key) + i16::from(semitones))
                                .clamp(0, i16::from(MAX_NOTE_KEY))
                                as u8;
                            note
                        })
                    }
                } else {
                    self.commit_note_transform_edit(cid, &target_notes, |mut note| {
                        note.key = (i16::from(note.key) + i16::from(semitones))
                            .clamp(0, i16::from(MAX_NOTE_KEY))
                            as u8;
                        note
                    })
                }
            }
            MidiTransformOp::Invert { pivot_pitch } => {
                let pivot = pivot_pitch.map(i16::from).unwrap_or_else(|| {
                    let min_k = target_notes
                        .iter()
                        .map(|n| i16::from(n.key))
                        .min()
                        .unwrap_or(60);
                    let max_k = target_notes
                        .iter()
                        .map(|n| i16::from(n.key))
                        .max()
                        .unwrap_or(60);
                    (min_k + max_k) / 2
                });
                self.commit_note_transform_edit(cid, &target_notes, |mut note| {
                    note.key =
                        (2 * pivot - i16::from(note.key)).clamp(0, i16::from(MAX_NOTE_KEY)) as u8;
                    note
                })
            }
            MidiTransformOp::Retrograde => {
                let span_start = target_notes.iter().map(|n| n.start.0).min().unwrap_or(0);
                let span_end = target_notes
                    .iter()
                    .map(|n| n.start.0.saturating_add(n.length.0))
                    .max()
                    .unwrap_or(span_start + 1);
                self.commit_note_transform_edit(cid, &target_notes, |mut note| {
                    let note_end = note.start.0.saturating_add(note.length.0);
                    let max_start = MAX_TIME.saturating_sub(note.length.0);
                    let mirrored = span_start
                        .saturating_add(span_end.saturating_sub(note_end))
                        .clamp(0, max_start);
                    note.start = Tick(mirrored);
                    note
                })
            }
            MidiTransformOp::DoubleSpeed => {
                let anchor = target_notes.iter().map(|n| n.start.0).min().unwrap_or(0);
                self.commit_note_transform_edit(cid, &target_notes, |mut note| {
                    let rel = note.start.0.saturating_sub(anchor);
                    let next_start = anchor.saturating_add(rel / 2).clamp(0, MAX_TIME - 1);
                    let next_len = (note.length.0 / 2)
                        .max(1)
                        .min(MAX_TIME.saturating_sub(next_start).max(1));
                    note.start = Tick(next_start);
                    note.length = Tick(next_len);
                    note
                })
            }
            MidiTransformOp::HalfSpeed => {
                let anchor = target_notes.iter().map(|n| n.start.0).min().unwrap_or(0);
                let mut edited = Vec::with_capacity(target_notes.len());
                let mut changed = false;
                let mut max_end = nc_length;
                for mut note in target_notes {
                    let rel = note.start.0.saturating_sub(anchor);
                    let next_start = anchor
                        .saturating_add(rel.saturating_mul(2))
                        .clamp(0, MAX_TIME - 1);
                    let next_len = note
                        .length
                        .0
                        .saturating_mul(2)
                        .clamp(1, MAX_TIME.saturating_sub(next_start).max(1));
                    if next_start != note.start.0 || next_len != note.length.0 {
                        note.start = Tick(next_start);
                        note.length = Tick(next_len);
                        changed = true;
                    }
                    max_end = max_end.max(next_start.saturating_add(next_len));
                    edited.push(note);
                }
                if !changed {
                    return false;
                }
                let max_clip_len = MAX_TIME.saturating_sub(nc_start).max(1);
                let target_clip_len = max_end.min(max_clip_len);
                if target_clip_len > nc_length {
                    self.studio.commit(CoreCommand::Batch(vec![
                        CoreCommand::ResizeNoteClip {
                            id: cid,
                            length: Tick(target_clip_len),
                        },
                        CoreCommand::EditNotes {
                            clip: cid,
                            notes: edited,
                        },
                    ]))
                } else {
                    self.studio.commit(CoreCommand::EditNotes {
                        clip: cid,
                        notes: edited,
                    })
                }
            }
        };

        if applied.changed {
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
            self.refresh_selected_clip_chords();
            self.record_notice(format!("已应用{}", format_midi_transform_name(op)));
        }
        self.record_applied_message(applied.message);
        applied.changed
    }

    pub fn detect_clip_chords_for(&self, clip_id: u64) -> Vec<ChordVm> {
        if !self.studio.is_open() || clip_id == 0 {
            return Vec::new();
        }
        let cid = ClipId(clip_id);
        if self.studio.project().note_clip(cid).is_none() {
            return Vec::new();
        }
        let key_sig = self
            .studio
            .key_signature()
            .or_else(|| self.studio.detect_clip_key_signature(cid));
        self.studio
            .detect_clip_chords(cid)
            .into_iter()
            .map(|ch| {
                let start_beat = (ch.start_tick.0 as f64 / PPQ) as f32;
                let len_beats = ((ch.end_tick.0 - ch.start_tick.0).max(1) as f64 / PPQ) as f32;
                let roman = key_sig
                    .and_then(|ks| chord_roman_numeral_for_actions(&ch.label, ks))
                    .unwrap_or_default();
                ChordVm {
                    name: ch.label,
                    roman,
                    start_beat,
                    len_beats,
                }
            })
            .collect()
    }

    pub fn refresh_selected_clip_chords(&mut self) {
        if !self.studio.is_open() {
            self.workbench.vm.chords.clear();
            return;
        }
        let cid = if self.workbench.vm.selected_clip_id != 0 {
            self.workbench.vm.selected_clip_id
        } else {
            let tid = TrackId(self.workbench.vm.selected_track_id);
            self.studio
                .project()
                .track_note_clips(tid)
                .next()
                .map_or(0, |nc| nc.id.0)
        };
        self.workbench.vm.chords = self.detect_clip_chords_for(cid);
    }

    fn commit_note_transform_edit(
        &mut self,
        clip_id: ClipId,
        targets: &[Note],
        mut f: impl FnMut(Note) -> Note,
    ) -> crate::Applied {
        let mut edited = Vec::with_capacity(targets.len());
        let mut changed = false;
        for &note in targets {
            let next = f(note);
            if next != note {
                changed = true;
            }
            edited.push(next);
        }
        if !changed {
            return crate::Applied::default();
        }
        self.studio.commit(CoreCommand::EditNotes {
            clip: clip_id,
            notes: edited,
        })
    }

    fn selected_note_ids_for_clip(&self, cid: ClipId) -> BTreeSet<NoteId> {
        let mut selected = BTreeSet::new();
        if cid.0 == self.workbench.vm.selected_clip_id {
            for nid in self.workbench.vm.effective_selected_note_ids() {
                selected.insert(NoteId(nid));
            }
            for n in &self.workbench.vm.midi_notes {
                if n.selected {
                    selected.insert(NoteId(n.id));
                }
            }
        }
        selected
    }

    fn resolve_target_audio_or_inst_track(&self) -> Option<TrackId> {
        let sel = TrackId(self.workbench.vm.selected_track_id);
        self.studio
            .project()
            .track(sel)
            .filter(|t| t.kind == TrackKind::AudioOrInstrument)
            .map(|t| t.id)
            .or_else(|| {
                self.studio
                    .project()
                    .tracks()
                    .iter()
                    .find(|t| t.kind == TrackKind::AudioOrInstrument)
                    .map(|t| t.id)
            })
    }

    fn active_track_auto_target(&self, track_id: TrackId) -> Target {
        self.studio
            .track_ui_meta(track_id)
            .active_automation_target
            .or_else(|| {
                self.workbench
                    .vm
                    .tracks
                    .iter()
                    .find(|t| t.id == track_id.0)
                    .and_then(|t| t.auto_target.clone())
            })
            .unwrap_or(Target::Gain(track_id))
    }

    fn current_auto_target_value(&self, target: &Target) -> f32 {
        match target {
            Target::Gain(tid) => self
                .studio
                .project()
                .track(*tid)
                .map_or(1.0, |t| t.mix.gain),
            Target::Pan(tid) => self.studio.project().track(*tid).map_or(0.0, |t| t.mix.pan),
            Target::Param(addr) => self
                .studio
                .device_param_value(addr)
                .map_or(0.5, |v| v as f32),
        }
    }

    pub(super) fn selected_span(&self) -> Option<(TrackId, Tick, Tick)> {
        self.workbench
            .arranger_range
            .filter(|(_, a, b)| {
                self.workbench.vm.view_mode == purloom_features::ViewMode::Arrange
                    && (a - b).abs() > 1.0
            })
            .map(|(track, a, b)| {
                (
                    TrackId(track),
                    Tick(a.min(b).round() as i64),
                    Tick(a.max(b).round() as i64),
                )
            })
    }

    fn clip_edit_targets(&self, id: u64) -> Vec<ClipId> {
        let vm = &self.workbench.vm;
        if vm.view_mode == purloom_features::ViewMode::Arrange
            && (id == 0 || id == vm.selected_clip_id)
        {
            return self
                .workbench
                .arranger_range_clip_ids()
                .unwrap_or_else(|| vm.effective_selected_clip_ids())
                .into_iter()
                .map(ClipId)
                .collect();
        }
        vec![ClipId(if id == 0 { vm.selected_clip_id } else { id })]
    }

    fn edit_audio_selection(&mut self, id: u64, target_db: Option<f32>) {
        self.finish_active_gesture();
        if !self.studio.is_open() || target_db.is_some_and(|db| !db.is_finite()) {
            return;
        }
        let mut ids = self.clip_edit_targets(id);
        ids.retain(|cid| self.studio.project().clips().contains_key(cid));
        if ids.is_empty() {
            return;
        }
        let plan;
        let (project, ids, mut commands) = if let Some((track, lo, hi)) = self.selected_span() {
            plan = match crate::editor::RangePlan::build(
                ids,
                self.studio.project(),
                track,
                lo,
                hi,
                crate::editor::RangeEdit::Split,
                self.studio.audio().and_then(|status| status.rate),
            ) {
                Ok(plan) => plan,
                Err(err) => {
                    self.record_error(err);
                    return;
                }
            };
            (&plan.preview, plan.selected, plan.commands)
        } else {
            (self.studio.project(), ids, Vec::new())
        };
        let cuts = commands.len();
        let mut skipped = 0;
        for &clip in &ids {
            let original = project.clip_mix_props(clip).copied().unwrap_or_default();
            let mut mix = original;
            if let Some(db) = target_db {
                let Some(peak) = self.source_peak(project, clip).filter(|&p| p > 1e-5) else {
                    skipped += 1;
                    continue;
                };
                mix.gain_db = (db - 20.0 * peak.log10()).clamp(CLIP_GAIN_MIN_DB, CLIP_GAIN_MAX_DB);
            } else {
                mix.reverse = !mix.reverse;
            }
            if mix != original {
                commands.push(CoreCommand::SetClipMixProps {
                    clip,
                    props: (!mix.is_default()).then_some(mix),
                });
            }
        }
        if commands.len() > cuts {
            let applied = self.studio.commit(CoreCommand::Batch(commands));
            if applied.changed && cuts > 0 {
                self.studio.select_v2_clips(&ids);
                self.sync_clip_selection();
                self.workbench.arranger_range = None;
            }
            self.record_applied_message(applied.message);
        }
        if skipped > 0 {
            self.record_notice(format!("已跳过 {skipped} 个无有效峰值的音频片段"));
        }
    }

    fn source_peak(&self, project: &purloom_core::Project, id: ClipId) -> Option<f32> {
        let clip = project.audio_clip(id)?;
        if self.studio.project().audio_clip(id) == Some(clip) {
            let peak = self
                .studio
                .clip_peaks(id, 4096)
                .into_iter()
                .fold(0.0_f32, |p, (lo, hi)| p.max(lo.abs()).max(hi.abs()));
            if peak > 1e-5 {
                return Some(peak);
            }
        }
        let asset = self.studio.project().assets().get(&clip.asset)?;
        let file = std::fs::File::open(self.studio.folder()?.join(&asset.rel_path)).ok()?;
        let mut reader = purloom_audio_io::WavReader::new(std::io::BufReader::new(file)).ok()?;
        let channels = usize::from(reader.spec().channels);
        let start = clip.source_offset as usize;
        let end = start.saturating_add(clip.source_frames as usize);
        let mut buf = vec![0.0_f32; 4096 * channels];
        let mut frame = 0;
        let mut peak = 0.0_f32;
        while frame < end {
            let n = reader.read_frames(&mut buf).ok()?;
            if n == 0 {
                return None;
            }
            let lo = start.saturating_sub(frame).min(n);
            let hi = (end - frame).min(n);
            for sample in &buf[lo * channels..hi * channels] {
                peak = peak.max(sample.abs());
            }
            frame += n;
        }
        Some(peak)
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
        for raw_cid in self.workbench.vm.effective_selected_clip_ids() {
            let cid = ClipId(raw_cid);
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

    fn moving_automation_live(&self) -> bool {
        self.studio.play_requested()
            && self.studio.automation_write_enabled()
            && !matches!(
                self.auto_record.mode(),
                AutoWriteMode::Off | AutoWriteMode::Read
            )
    }

    fn move_auto_point(
        &mut self,
        origin: AutomationOrigin,
        target: &Target,
        from: AutoPointVm,
        to: AutoPointVm,
    ) {
        if !self.studio.is_open()
            || from == to
            || from.hold != to.hold
            || !from.tick.is_finite()
            || !to.tick.is_finite()
            || !to.value.is_finite()
        {
            return;
        }
        if self.moving_automation_live() {
            self.record_notice("正在写入自动化，停止后可移动控制点");
            return;
        }
        self.finish_active_gesture();
        let project = self.studio.project();
        let (track_id, span) = match origin {
            AutomationOrigin::PianoRoll(id) => {
                let Some(clip) = project.note_clip(id) else {
                    return;
                };
                if self.workbench.vm.selected_clip_id != id.0 {
                    return;
                }
                (clip.track, clip.start.0..=clip.start.0 + clip.length.0)
            }
            AutomationOrigin::Arrangement(track_id) => {
                if !self
                    .workbench
                    .vm
                    .tracks
                    .iter()
                    .any(|tr| tr.id == track_id.0 && tr.auto_open)
                {
                    return;
                }
                (track_id, 0..=MAX_TIME - 1)
            }
        };
        if project.track(track_id).is_none() || &self.active_track_auto_target(track_id) != target {
            return;
        }
        let range = match target {
            Target::Gain(_) => 0.0..=purloom_core::MAX_GAIN,
            Target::Pan(_) => -1.0..=1.0,
            Target::Param(_) => 0.0..=1.0,
        };
        if to.value != from.value && !range.contains(&to.value) {
            return;
        }
        let Some(lane) = find_lane_for_target(project, target).and_then(|id| project.lane(id))
        else {
            return;
        };
        let points = lane.points();
        let Ok(index) = points.binary_search_by_key(&Tick(from.tick as i64), |p| p.tick) else {
            return;
        };
        let original = points[index];
        let tick = Tick(to.tick.round() as i64);
        if original.tick.0 as f64 != from.tick
            || original.value as f32 != from.value
            || (original.shape == Shape::Hold) != from.hold
            || !span.contains(&original.tick.0)
            || !span.contains(&tick.0)
            || (index > 0 && points[index - 1].tick >= tick)
            || points.get(index + 1).is_some_and(|p| p.tick <= tick)
        {
            return;
        }
        let value = if to.value == from.value {
            original.value
        } else {
            f64::from(to.value)
        };
        let point = LanePoint {
            tick,
            value,
            ..original
        };
        if point == original {
            return;
        }
        let applied = self.studio.commit(CoreCommand::EditLane {
            id: lane.id,
            remove: index..index + 1,
            insert: vec![point],
        });
        self.record_applied_message(applied.message);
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
        let target = self.active_track_auto_target(track_id);
        let clamped_val = match &target {
            Target::Gain(_) => f64::from(value.clamp(0.0, purloom_core::MAX_GAIN)),
            Target::Pan(_) => f64::from(value.clamp(-1.0, 1.0)),
            Target::Param(_) => f64::from(value.clamp(0.0, 1.0)),
        };
        let point_tick = Tick((tick.round() as i64).clamp(0, MAX_TIME - 1));
        let editing = self.history_group_open && self.active_gesture.as_ref() == Some(&tag);
        let live = !editing && self.moving_automation_live();
        if phase == ControlPhase::Begin {
            self.live_lane_gesture = live.then(|| (tag.clone(), target.clone()));
        } else if let Some((_, source)) = self
            .live_lane_gesture
            .as_ref()
            .filter(|(owner, _)| *owner == tag)
        {
            let continuing = live && source == &target && self.auto_record.is_touched(source);
            if matches!(phase, ControlPhase::End | ControlPhase::Cancel) {
                self.live_lane_gesture = None;
            }
            if !continuing {
                return;
            }
        }
        if live {
            self.record_automation_gesture(target, point_tick, clamped_val as f32, phase);
            return;
        }
        let project = self.studio.project();
        let shape = find_lane_for_target(project, &target)
            .and_then(|id| project.lane(id))
            .and_then(|lane| {
                let points = lane.points();
                points
                    .binary_search_by_key(&point_tick, |p| p.tick)
                    .ok()
                    .map(|i| points[i].shape)
            })
            .unwrap_or(Shape::Linear);
        let point = LanePoint {
            tick: point_tick,
            value: clamped_val,
            shape,
        };
        self.run_grouped_gesture(tag, phase, move |studio| {
            studio.set_automation_point(target, point)
        });
    }

    fn select_effective_clips_in_studio(&mut self) {
        let clips: Vec<ClipId> = self
            .workbench
            .vm
            .effective_selected_clip_ids()
            .into_iter()
            .map(ClipId)
            .collect();
        self.studio.select_v2_clips(&clips);
    }

    pub(super) fn sync_clip_selection(&mut self) {
        let selection = self.studio.editor().selection();
        let selected: Vec<u64> = selection
            .clips
            .iter()
            .chain(&selection.note_clips)
            .map(|id| id.0)
            .collect();
        self.workbench.vm.selected_clip_id = selected.first().copied().unwrap_or(0);
        self.workbench.vm.selected_clip_ids = selected;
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
            self.workbench.vm.selected_clip_ids = vec![id];
            self.workbench.vm.selected_track_id = track_id.0;
            self.studio.select_v2_clip(ClipId(id));
            v2_sync::reproject_and_enrich(&self.studio, &mut self.workbench.vm, &mut self.sync);
        }
    }
}

fn find_lane_for_target(project: &purloom_core::Project, target: &Target) -> Option<LaneId> {
    let leaf = match target {
        Target::Param(addr) => project.resolve(addr).map(Target::Param)?,
        Target::Gain(_) | Target::Pan(_) => target.clone(),
    };
    project
        .lanes()
        .keys()
        .copied()
        .find(|&id| project.lane_leaf(id).as_ref() == Some(&leaf))
}

fn format_auto_write_mode(mode: AutoWriteMode) -> &'static str {
    match mode {
        AutoWriteMode::Off => "Off",
        AutoWriteMode::Read => "Read",
        AutoWriteMode::Touch => "Touch",
        AutoWriteMode::Latch => "Latch",
        AutoWriteMode::Write => "Write",
    }
}

fn format_midi_transform_name(op: MidiTransformOp) -> &'static str {
    match op {
        MidiTransformOp::Humanize { .. } => "人性化",
        MidiTransformOp::Legato { .. } => "连奏",
        MidiTransformOp::Transpose { .. } => "移调",
        MidiTransformOp::Invert { .. } => "倒影",
        MidiTransformOp::Retrograde => "逆行",
        MidiTransformOp::DoubleSpeed => "倍速",
        MidiTransformOp::HalfSpeed => "半速",
    }
}

fn key_sig_scale_kind(spec: KeySignatureSpec) -> ScaleKind {
    match spec.scale_code {
        0 => ScaleKind::Major,
        1 => ScaleKind::NaturalMinor,
        2 => ScaleKind::HarmonicMinor,
        3 => ScaleKind::Dorian,
        4 => ScaleKind::PentatonicMajor,
        5 => ScaleKind::PentatonicMinor,
        6 => ScaleKind::Blues,
        7 => ScaleKind::Chromatic,
        _ => ScaleKind::Major,
    }
}

fn chord_roman_numeral_for_actions(label: &str, key_sig: KeySignatureSpec) -> Option<String> {
    let bytes = label.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let parse_nat = |b: u8| match b {
        b'C' => Some(0_u8),
        b'D' => Some(2),
        b'E' => Some(4),
        b'F' => Some(5),
        b'G' => Some(7),
        b'A' => Some(9),
        b'B' => Some(11),
        _ => None,
    };
    let (root_pc, rest) = if label.len() >= 2 {
        match &label[..2] {
            "C#" | "Db" => (1_u8, &label[2..]),
            "D#" | "Eb" => (3_u8, &label[2..]),
            "F#" | "Gb" => (6_u8, &label[2..]),
            "G#" | "Ab" => (8_u8, &label[2..]),
            "A#" | "Bb" => (10_u8, &label[2..]),
            _ => (parse_nat(bytes[0])?, &label[1..]),
        }
    } else {
        (parse_nat(bytes[0])?, "")
    };

    const DEGREES: [&str; 12] = [
        "I", "bII", "II", "bIII", "III", "IV", "#IV", "V", "bVI", "VI", "bVII", "VII",
    ];
    let semi = (root_pc + 12 - (key_sig.root_pitch_class % 12)) % 12;
    let base = DEGREES[usize::from(semi)];
    let is_minor = (rest.starts_with('m') && !rest.starts_with("maj")) || rest.starts_with("dim");
    let mut numeral = if is_minor {
        let mut s = String::with_capacity(base.len());
        for ch in base.chars() {
            if ch == 'b' || ch == '#' {
                s.push(ch);
            } else {
                s.extend(ch.to_lowercase());
            }
        }
        s
    } else {
        base.to_owned()
    };

    if rest == "dim" || rest == "dim7" || rest == "m7b5" {
        numeral.push('°');
    } else if rest == "aug" {
        numeral.push('+');
    }
    if rest.contains('7') {
        numeral.push('7');
    }
    Some(numeral)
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
    previous: &[ExprBreakpoint],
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
                    let mut point = ExprBreakpoint::new(Tick(offset), map_norm(v));
                    if let Ok(i) = previous.binary_search_by_key(&offset, |bp| bp.offset_ticks.0) {
                        let old = &previous[i];
                        point.curve = old.curve;
                        if (point.value - old.value).abs() <= f32::EPSILON * old.value.abs().max(1.)
                        {
                            point.value = old.value;
                        }
                    }
                    point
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

#[cfg(test)]
mod tests {
    use purloom_core::{ClipId, Command as CoreCommand, NewNote, Target, Tick, TrackId};
    use purloom_features::{ControlPhase, V2Action};

    use super::MidiTransformOp;
    use crate::studio::{AutoWriteMode, Services};
    use crate::v2_app::V2HeadlessApp;

    #[test]
    fn auto_record_modes_rdp_thin_and_undo_work_on_controller() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let tid = TrackId(app.vm().tracks[0].id);
        let target = Target::Gain(tid);

        // Read mode never writes automation lanes
        app.controller_mut()
            .set_auto_write_mode(AutoWriteMode::Read);
        assert_eq!(app.controller().auto_write_mode(), AutoWriteMode::Read);
        assert!(!app.vm().automation_arm);
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(0),
            0.5,
            ControlPhase::Begin,
        );
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(480),
            0.9,
            ControlPhase::End,
        );
        assert!(app.studio().project().lanes().is_empty());

        // Touch mode thins collinear points via rdp_thin and commits 1 undo step
        app.controller_mut()
            .set_auto_write_mode(AutoWriteMode::Touch);
        assert!(app.vm().automation_arm);
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(0),
            0.2,
            ControlPhase::Begin,
        );
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(240),
            0.5,
            ControlPhase::Update,
        );
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(480),
            0.8,
            ControlPhase::End,
        );
        assert_eq!(app.studio().project().lanes().len(), 1);
        app.dispatch_actions(&[V2Action::Undo]);
        assert!(app.studio().project().lanes().is_empty());

        // Latch & Write modes hold and flush cleanly in 1 undoable batch
        assert_eq!(
            app.controller_mut().cycle_auto_write_mode(),
            AutoWriteMode::Latch
        );
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(0),
            0.4,
            ControlPhase::Begin,
        );
        app.controller_mut().record_automation_gesture(
            target.clone(),
            Tick(960),
            1.1,
            ControlPhase::End,
        );
        app.controller_mut().flush_auto_record_session();
        assert_eq!(app.studio().project().lanes().len(), 1);

        assert_eq!(
            app.controller_mut().cycle_auto_write_mode(),
            AutoWriteMode::Write
        );
        assert_eq!(
            app.controller_mut().cycle_auto_write_mode(),
            AutoWriteMode::Read
        );
        assert!(!app.vm().automation_arm);
    }

    #[test]
    fn topbar_auto_write_mode_persists_across_poll_and_sync_without_clobbering_auto_source() {
        use purloom_features::topbar::TopBarAutoMode;

        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let sources_before: Vec<String> = app
            .vm()
            .tracks
            .iter()
            .map(|t| t.auto_source.clone())
            .collect();

        for (action_mode, expected_auto_mode) in [
            (TopBarAutoMode::Latch, AutoWriteMode::Latch),
            (TopBarAutoMode::Write, AutoWriteMode::Write),
        ] {
            app.dispatch_actions(&[V2Action::SetAutoWriteMode(action_mode)]);
            let _ = app.controller_mut().poll_and_sync(0.1);
            assert_eq!(app.controller().auto_write_mode(), expected_auto_mode);
            assert_eq!(app.vm().auto_write_mode, action_mode);
            assert_eq!(TopBarAutoMode::from_vm(app.vm()), action_mode);
            assert!(app.vm().automation_arm);
            let sources_after: Vec<String> = app
                .vm()
                .tracks
                .iter()
                .map(|t| t.auto_source.clone())
                .collect();
            assert_eq!(sources_after, sources_before);
        }

        // Setting Read returns both TopBarAutoMode and AutoWriteMode to Read
        app.dispatch_actions(&[V2Action::SetAutoWriteMode(TopBarAutoMode::Read)]);
        let _ = app.controller_mut().poll_and_sync(0.2);
        assert_eq!(app.controller().auto_write_mode(), AutoWriteMode::Read);
        assert_eq!(TopBarAutoMode::from_vm(app.vm()), TopBarAutoMode::Read);
        assert!(!app.vm().automation_arm);
    }

    #[test]
    fn audio_clip_mute_button_drives_document_undo_and_only_the_active_clip() {
        use purloom_core::ClipMixProps;
        use purloom_features::device_dock::ID_CLIP_DOCK_MUTE;
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton};

        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let clip = *app.studio().project().clips().values().next().unwrap();
        let neighbor = app.studio_mut().commit(CoreCommand::AddClip {
            track: clip.track,
            asset: clip.asset,
            start: Tick(clip.start.0 + 20_000),
            source_offset: clip.source_offset,
            source_frames: clip.source_frames,
        });
        assert!(neighbor.changed, "{:?}", neighbor.message);
        let neighbor = ClipId(neighbor.changes.created[0]);
        let original_track_mix = app.studio().project().track(clip.track).unwrap().mix;
        assert!(app
            .studio_mut()
            .set_clip_mix_props(clip.id, None)
            .message
            .is_none());
        app.workbench_mut().workspace.reduced_motion = true;
        app.dispatch_actions(&[V2Action::OpenClipInDock(clip.id.0)]);
        let selection = vec![clip.id.0, neighbor.0];
        app.workbench_mut().vm.selected_clip_ids = selection.clone();
        app.dispatch_actions(&[V2Action::SetClipSelection(selection)]);
        assert_eq!(app.vm().selected_clip_id, clip.id.0);

        let mut now = 0.2;
        let mut click = |app: &mut V2HeadlessApp| {
            now += 0.5;
            app.tick(960, 600, 1., 0.016, &[], now);
            let pos = app
                .workbench()
                .hit_stack()
                .get(ID_CLIP_DOCK_MUTE)
                .expect("visible audio clip mute")
                .rect
                .center();
            app.tick(
                960,
                600,
                1.,
                0.016,
                &[
                    InputEvent::PointerDown {
                        pos,
                        button: PointerButton::Primary,
                        mods: Modifiers::default(),
                        time: now + 0.01,
                    },
                    InputEvent::PointerUp {
                        pos,
                        button: PointerButton::Primary,
                        time: now + 0.02,
                    },
                ],
                now + 0.02,
            )
            .frame
            .actions
        };

        let before = app.studio().history().undo_len();
        assert!(!app.vm().selected_clip().unwrap().muted);
        assert_eq!(
            click(&mut app),
            [V2Action::SetAudioClipMuted {
                clip_id: clip.id.0,
                muted: true
            }]
        );
        assert!(app.vm().selected_clip().unwrap().muted);
        assert!(app.studio().clip_mix_props(clip.id).muted);
        assert!(app.studio().project().clip_mix_props(neighbor).is_none());
        assert_eq!(app.studio().history().undo_len(), before + 1);
        assert_eq!(
            app.studio().project().track(clip.track).unwrap().mix,
            original_track_mix
        );

        app.dispatch_actions(&[V2Action::Undo]);
        assert!(!app.vm().selected_clip().unwrap().muted);
        assert!(app.studio().project().clip_mix_props(clip.id).is_none());
        app.dispatch_actions(&[V2Action::Redo]);
        assert!(app.vm().selected_clip().unwrap().muted);
        assert_eq!(click(&mut app).len(), 1);
        assert!(!app.vm().selected_clip().unwrap().muted);
        assert!(app.studio().project().clip_mix_props(clip.id).is_none());

        let original = ClipMixProps {
            gain_db: -6.0,
            fade_in_ticks: Tick(100),
            fade_out_ticks: Tick(50),
            pitch_semitones: 2.25,
            ..ClipMixProps::default()
        };
        assert!(
            app.studio_mut()
                .set_clip_mix_props(clip.id, Some(original))
                .changed
        );
        assert_eq!(click(&mut app).len(), 1);
        let mix = app.studio().clip_mix_props(clip.id);
        assert_eq!(mix.gain_db, original.gain_db);
        assert_eq!(mix.fade_in_ticks, original.fade_in_ticks);
        assert_eq!(mix.fade_out_ticks, original.fade_out_ticks);
        assert_eq!(mix.pitch_semitones, original.pitch_semitones);
        assert!(app.vm().selected_clip().unwrap().muted);
        assert_eq!(click(&mut app).len(), 1);
        assert_eq!(
            app.studio().project().clip_mix_props(clip.id),
            Some(&original)
        );

        let revision = app.studio().revision();
        let midi = *app.studio().project().note_clips().keys().next().unwrap();
        app.dispatch_actions(&[
            V2Action::SetAudioClipMuted {
                clip_id: neighbor.0,
                muted: true,
            },
            V2Action::SetAudioClipMuted {
                clip_id: u64::MAX,
                muted: true,
            },
            V2Action::OpenClipInDock(midi.0),
            V2Action::SetAudioClipMuted {
                clip_id: midi.0,
                muted: true,
            },
        ]);
        assert_eq!(app.vm().selected_clip_id, midi.0);
        assert!(app.studio().project().clip_mix_props(neighbor).is_none());
        assert!(!app.studio().clip_mix_props(midi).muted);
        assert!(!app.vm().selected_clip().unwrap().muted);
        assert_eq!(app.studio().revision(), revision);
    }

    #[test]
    fn freeze_unfreeze_consolidate_and_bounce_in_place_preserve_state_and_undo() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let keys_id = app
            .vm()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .expect("Keys track")
            .id;
        app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);

        assert!(!app.controller().is_track_frozen(keys_id));
        assert!(app.controller_mut().freeze_track(keys_id));
        assert!(app.controller().is_track_frozen(keys_id));

        // Undo unfreezes; Redo re-freezes
        app.dispatch_actions(&[V2Action::Undo]);
        assert!(!app.controller().is_track_frozen(keys_id));
        app.dispatch_actions(&[V2Action::Redo]);
        assert!(app.controller().is_track_frozen(keys_id));

        // Explicit unfreeze restores original track state
        assert!(app.controller_mut().unfreeze_track(keys_id));
        assert!(!app.controller().is_track_frozen(keys_id));

        // Bounce in place (replace on track) renders offline WAV & replaces clip
        assert!(app.controller_mut().bounce_in_place(true));
        assert!(!app.studio().project().clips().is_empty());
    }

    #[test]
    fn midi_transforms_groove_and_chord_detection_populate_chords_and_undo() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
        let keys_id = app
            .vm()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .expect("Keys track")
            .id;
        let clip_id = ClipId(
            app.studio_mut()
                .commit(CoreCommand::AddNoteClip {
                    track: TrackId(keys_id),
                    start: Tick(0),
                    length: Tick(3_840),
                })
                .changes
                .created[0],
        );
        app.studio_mut().commit(CoreCommand::AddNotes {
            clip: clip_id,
            notes: vec![
                NewNote {
                    start: Tick(15),
                    length: Tick(480),
                    key: 60,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(15),
                    length: Tick(480),
                    key: 64,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(15),
                    length: Tick(480),
                    key: 67,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(1920),
                    length: Tick(480),
                    key: 65,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(1920),
                    length: Tick(480),
                    key: 69,
                    velocity: 100,
                },
                NewNote {
                    start: Tick(1920),
                    length: Tick(480),
                    key: 72,
                    velocity: 100,
                },
            ],
        });
        app.dispatch_actions(&[V2Action::SelectClip(clip_id.0)]);
        app.controller_mut().refresh_selected_clip_chords();
        assert!(!app.vm().chords.is_empty());
        assert_eq!(app.vm().chords[0].name, "C");

        // Transpose +2 semitones updates chords to D and undoes cleanly
        assert!(app
            .controller_mut()
            .apply_midi_transform(clip_id.0, MidiTransformOp::Transpose { semitones: 2 }));
        assert_eq!(app.vm().chords[0].name, "D");
        app.dispatch_actions(&[V2Action::Undo]);
        app.controller_mut().refresh_selected_clip_chords();
        assert_eq!(app.vm().chords[0].name, "C");

        // Exercise remaining MIDI transforms + Groove
        for op in [
            MidiTransformOp::Invert { pivot_pitch: None },
            MidiTransformOp::Retrograde,
            MidiTransformOp::DoubleSpeed,
            MidiTransformOp::HalfSpeed,
            MidiTransformOp::Legato { gap_ticks: 0 },
            MidiTransformOp::Humanize {
                timing_jitter_ticks: 16,
                velocity_jitter: 10,
            },
        ] {
            assert!(app.controller_mut().apply_midi_transform(clip_id.0, op));
        }
        assert!(app.controller_mut().apply_groove_to_selection(Some(40)));
    }
}
