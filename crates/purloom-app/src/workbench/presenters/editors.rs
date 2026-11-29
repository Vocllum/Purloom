use purloom_core::{
    ClipId, ClipMixProps, Command, LaneId, NoteExpression, NoteId,
    SegmentCurve as CoreSegmentCurve, Target, Tick, TrackId, WarpPin, WarpStretchMode,
    CLIP_GAIN_MAX_DB as CORE_CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB as CORE_CLIP_GAIN_MIN_DB,
    CLIP_PITCH_MAX_SEMITONES, CLIP_PITCH_MIN_SEMITONES, MAX_TIME, NOTE_GAIN_MAX_DB,
    NOTE_GAIN_MIN_DB, NOTE_PITCH_BEND_MAX_CENTS, NOTE_PITCH_BEND_MIN_CENTS,
};
use purloom_gfx::{Color, Command as GfxCommand, Rect};
use purloom_ui::layout::{inset, split_left, split_right, split_top};
use purloom_ui::theme::{SPACE_1, SPACE_2, TEXT_11, TEXT_12};
use purloom_ui::views::{
    piano_roll_layout, AudioClipAction, AudioClipView, AutomationAction, AutomationOverrideState,
    ClipFade, ControlPhase, CurvedAutomationAction, CurvedPointView, DragPhase, ExprLaneKind,
    ExprPoint, ExprSegShape, GhostNoteLook, NoteAction, NoteExprData, NoteLayer, NotesOutput,
    NotesTool, NotesToolSet, NotesView, PianoRollAction, PianoRollView, SegmentCurve, ShellLayout,
    StackedAutomationView, StackedLaneView, StereoWaveLook, StretchAlgorithm, Tone, WarpMarker,
    WarpOverlay, AUTOMATION_ROW, STACKED_LANE_MIN_HEIGHT,
};
use purloom_ui::{Align, ButtonKind, Ui, WidgetId};

use super::shell::{WorkbenchPaneHost, PROPOSAL_BAR_ROOT, PROPOSAL_PANE_ROOT};
use crate::studio::{ArpPattern, ProposalDiffSummary, ProposalId, ScaleKind};
use crate::timeline_map::meters_for_ui;
use crate::workbench::format::tool_id;
use crate::workbench::names::{self, track_color};
use crate::workbench::nav::Tab;
use crate::workbench::view::left_meter;
use crate::workbench::{audio, automation, devices, note_clips, notes, Workbench};

pub(in crate::workbench) struct DetailState {
    pub(in crate::workbench) devices: devices::Devices,
    pub(in crate::workbench) note_clips: note_clips::NoteClips,
    pub(in crate::workbench) note_editor: notes::NoteEditor,
    pub(in crate::workbench) pending_note_tool: Option<NotesTool>,
    pub(in crate::workbench) shown_note_tool: NotesTool,
    pub(in crate::workbench) notes_have_capture: bool,
    pub(in crate::workbench) audio: audio::AudioEditor,
    pub(in crate::workbench) notes_width: f64,
    pub(in crate::workbench) automation: automation::Automation,
    pub(in crate::workbench) automation_width: f64,
}

impl DetailState {
    pub(in crate::workbench) fn new() -> Self {
        Self {
            devices: devices::Devices::new(),
            note_clips: note_clips::NoteClips::default(),
            note_editor: notes::NoteEditor::new(),
            pending_note_tool: None,
            shown_note_tool: NotesTool::default(),
            notes_have_capture: false,
            audio: audio::AudioEditor::new(),
            notes_width: 0.0,
            automation: automation::Automation::new(),
            automation_width: 0.0,
        }
    }
}

pub(super) struct DeviceDock {
    pub(super) color: purloom_gfx::Color,
    pub(super) rack: WidgetId,
    pub(super) shown: devices::Shown,
}

pub(super) struct AutomationDock {
    pub(super) color: purloom_gfx::Color,
    pub(super) shown: automation::Shown,
    pub(super) meters: Vec<purloom_ui::timeline::MeterEntry>,
    pub(super) step: i64,
    pub(super) content: f64,
}

pub(super) struct NoteDock {
    pub(super) color: purloom_gfx::Color,
    pub(super) looks: Vec<purloom_ui::views::NoteLook>,
    pub(super) clip: (i64, i64),
    pub(super) meters: Vec<purloom_ui::timeline::MeterEntry>,
    pub(super) step: i64,
    pub(super) playhead: Option<i64>,
    pub(super) hint: Option<&'static str>,
    pub(super) content: f64,
}

pub(super) struct PreparedDocks {
    pub(super) audio: Option<audio::AudioDock>,
    pub(super) note: Option<NoteDock>,
    pub(super) device: Option<DeviceDock>,
    pub(super) automation: Option<AutomationDock>,
}

impl Workbench {
    pub(in crate::workbench) fn note_env(&self) -> notes::Env {
        notes::Env {
            snap: self.studio.editor().snap,
            grid: self.view.grid,
            mac: cfg!(target_os = "macos"),
            width: self.detail.notes_width,
        }
    }

    pub(in crate::workbench) fn shown_tools(&self) -> NotesToolSet {
        let hidden = self.preferences().notes_tools_hidden().unwrap_or_default();
        NotesTool::ALL
            .into_iter()
            .fold(NotesToolSet::NONE, |shown, tool| {
                let hide = tool_id(tool).is_some_and(|id| hidden.iter().any(|found| found == id));
                shown.with(tool, !hide)
            })
    }

    pub(in crate::workbench) fn toggle_tool_shown(&mut self, tool: NotesTool) {
        let shown = self.shown_tools();
        let next = shown.with(tool, !shown.contains(tool));
        if next.count() == 0 {
            return;
        }
        let known = |id: &str| {
            NotesTool::ALL
                .into_iter()
                .any(|tool| tool_id(tool) == Some(id))
        };
        let unknown = self
            .preferences()
            .notes_tools_hidden()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !known(id));
        let ids: Vec<String> = NotesTool::ALL
            .into_iter()
            .filter(|tool| !next.contains(*tool))
            .filter_map(tool_id)
            .map(str::to_owned)
            .chain(unknown)
            .collect();
        self.edit_preferences(|preferences| preferences.set_notes_tools_hidden(&ids));
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn automation_env(&self) -> automation::Env {
        automation::Env {
            snap: self.studio.editor().snap,
            grid: self.view.grid,
            width: self.detail.automation_width,
            content: automation::Automation::content(
                self.studio.project(),
                automation::Automation::far_tick(&self.studio, self.current_track()),
            ),
        }
    }

    pub(super) fn prepare_docks(
        &mut self,
        dock_clip: Option<ClipId>,
        layout: &ShellLayout,
        full: bool,
    ) -> PreparedDocks {
        let note = dock_clip
            .filter(|id| self.studio.project().note_clip(*id).is_some())
            .and_then(|id| self.note_dock(id, layout, full));
        let device = (self.nav.tab == Some(Tab::Devices)).then(|| self.device_dock());
        let automation =
            (self.nav.tab == Some(Tab::Automation)).then(|| self.automation_dock(layout, full));
        let audio = self.audio_dock(dock_clip, layout, full);
        PreparedDocks {
            audio,
            note,
            device,
            automation,
        }
    }

    fn device_dock(&mut self) -> DeviceDock {
        let track = self.current_track();
        let color = track
            .and_then(|id| {
                self.studio
                    .project()
                    .tracks()
                    .iter()
                    .any(|candidate| candidate.id == id)
                    .then(|| track_color(id))
            })
            .unwrap_or(purloom_ui::theme::TRACK_MASTER);
        DeviceDock {
            color,
            rack: track.map_or(WidgetId::new("devices.empty-rack"), |track| {
                devices::rack_id(self.studio.generation(), track)
            }),
            shown: self.detail.devices.shown(&self.studio, track),
        }
    }

    fn automation_dock(&mut self, layout: &ShellLayout, full: bool) -> AutomationDock {
        let room = if full { layout.page } else { layout.dock };
        let top_cut = if full { 52.0 } else { 28.0 };
        let body = Rect::new(
            room.x,
            room.y + top_cut,
            room.width,
            (room.height - top_cut).max(0.0),
        );
        let list_w = 160.0_f32.min((body.width * 0.25).floor());
        let stack_w = (body.width - list_w).max(0.0);
        let lane_header_w = 224.0_f32.min((stack_w / 3.0).floor());
        let canvas_w = (stack_w - lane_header_w - 12.0).max(1.0);
        self.detail.automation_width = f64::from(canvas_w);
        let track = self.current_track();
        self.detail.automation.sync(&self.studio, track);
        let far = automation::Automation::far_tick(&self.studio, track);
        let project = self.studio.project();
        let content = automation::Automation::content(project, far);
        self.detail
            .automation
            .fit(content, self.detail.automation_width);
        let color = track
            .and_then(|id| {
                project
                    .tracks()
                    .iter()
                    .any(|candidate| candidate.id == id)
                    .then(|| track_color(id))
            })
            .unwrap_or(purloom_ui::theme::TRACK_MASTER);
        let meter = left_meter(project, self.detail.automation.viewport);
        let step = self.view.grid.effective(
            meter.beat().0,
            meter.bar().0,
            self.detail.automation.viewport.scale,
        );
        AutomationDock {
            color,
            shown: self.detail.automation.shown(&self.studio, track),
            meters: meters_for_ui(project.meter_map()),
            step,
            content,
        }
    }

    fn note_dock(&mut self, id: ClipId, layout: &ShellLayout, full: bool) -> Option<NoteDock> {
        let room = if full { layout.page } else { layout.dock };
        let top_cut = if full { 52.0 } else { 28.0 };
        let body = Rect::new(
            room.x,
            room.y + top_cut,
            room.width,
            (room.height - top_cut).max(0.0),
        );
        let grid = piano_roll_layout(body, true).grid;
        self.detail.notes_width = f64::from(grid.width);
        let project = self.studio.project();
        self.detail.note_editor.open(project, id);
        self.detail
            .note_editor
            .fit(project, self.detail.notes_width);
        if let Some(key) = self.detail.note_editor.take_center() {
            let offset = f32::from(127 - key) * purloom_ui::views::KEY_ROW - grid.height / 2.0;
            self.workspace_ui.notes.scroll.offset = offset.max(0.0);
        }
        let env = self.note_env();
        let project = self.studio.project();
        let clip = project.note_clip(id)?;
        let track = project
            .tracks()
            .iter()
            .find(|found| found.id == clip.track)?;
        Some(NoteDock {
            color: track_color(track.id),
            looks: self.detail.note_editor.looks(clip),
            clip: (clip.start.0, clip.start.0.saturating_add(clip.length.0)),
            meters: meters_for_ui(project.meter_map()),
            step: self.detail.note_editor.step(project, &env, clip.start.0),
            playhead: self.playhead(),
            hint: notes::NoteEditor::hint(project, clip),
            content: self.detail.note_editor.content(project),
        })
    }
}

pub(super) fn to_ui_stretch(mode: WarpStretchMode) -> StretchAlgorithm {
    match mode {
        WarpStretchMode::Off => StretchAlgorithm::Off,
        WarpStretchMode::Uniform => StretchAlgorithm::Uniform,
        WarpStretchMode::RePitch => StretchAlgorithm::RePitch,
        WarpStretchMode::Beats => StretchAlgorithm::Beats,
        WarpStretchMode::Monophonic => StretchAlgorithm::Monophonic,
        WarpStretchMode::Polyphonic => StretchAlgorithm::Polyphonic,
        WarpStretchMode::Texture => StretchAlgorithm::Texture,
    }
}

fn to_core_stretch(algo: StretchAlgorithm) -> WarpStretchMode {
    match algo {
        StretchAlgorithm::Off => WarpStretchMode::Off,
        StretchAlgorithm::Uniform => WarpStretchMode::Uniform,
        StretchAlgorithm::RePitch => WarpStretchMode::RePitch,
        StretchAlgorithm::Beats => WarpStretchMode::Beats,
        StretchAlgorithm::Monophonic => WarpStretchMode::Monophonic,
        StretchAlgorithm::Polyphonic => WarpStretchMode::Polyphonic,
        StretchAlgorithm::Texture => WarpStretchMode::Texture,
    }
}

fn to_ui_segment_curve(curve: CoreSegmentCurve) -> SegmentCurve {
    match curve {
        CoreSegmentCurve::Linear => SegmentCurve::Linear,
        CoreSegmentCurve::Hold => SegmentCurve::Hold,
        CoreSegmentCurve::Curve { tension } => SegmentCurve::Curve { tension },
        CoreSegmentCurve::SCurve { tension } => SegmentCurve::SCurve { tension },
    }
}

fn to_core_segment_curve(curve: SegmentCurve) -> CoreSegmentCurve {
    match curve {
        SegmentCurve::Linear => CoreSegmentCurve::Linear,
        SegmentCurve::Hold => CoreSegmentCurve::Hold,
        SegmentCurve::Curve { tension } => CoreSegmentCurve::Curve { tension },
        SegmentCurve::SCurve { tension } => CoreSegmentCurve::SCurve { tension },
    }
}

fn note_gain_db_to_unit(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    if db >= 0.0 {
        (db / NOTE_GAIN_MAX_DB).clamp(0.0, 1.0)
    } else {
        (db / (-NOTE_GAIN_MIN_DB)).clamp(-1.0, 0.0)
    }
}

fn unit_to_note_gain_db(unit: f32) -> f32 {
    if !unit.is_finite() {
        return 0.0;
    }
    let clamped = unit.clamp(-1.0, 1.0);
    if clamped >= 0.0 {
        clamped * NOTE_GAIN_MAX_DB
    } else {
        clamped * (-NOTE_GAIN_MIN_DB)
    }
}

fn expr_shape_from_core(curve: CoreSegmentCurve) -> ExprSegShape {
    match curve {
        CoreSegmentCurve::Hold => ExprSegShape::Hold,
        CoreSegmentCurve::Linear => ExprSegShape::Linear,
        CoreSegmentCurve::Curve { tension } | CoreSegmentCurve::SCurve { tension } => {
            ExprSegShape::Curve { tension }
        }
    }
}

fn note_expr_to_ui(note_id: u64, note_len: i64, expr: &NoteExpression) -> NoteExprData {
    let end_tick = note_len.max(1);
    let pitch_bend = if !expr.pitch_envelope.is_empty() {
        expr.pitch_envelope
            .iter()
            .map(|bp| ExprPoint {
                offset_ticks: bp.offset_ticks.0,
                value: bp.value / 100.0,
                shape: expr_shape_from_core(bp.curve),
            })
            .collect()
    } else if expr.pitch_bend_cents.abs() > 1.0e-4 {
        let semis = expr.pitch_bend_cents / 100.0;
        vec![
            ExprPoint {
                offset_ticks: 0,
                value: semis,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: end_tick,
                value: semis,
                shape: ExprSegShape::Linear,
            },
        ]
    } else {
        Vec::new()
    };
    let timbre = if !expr.timbre_envelope.is_empty() {
        expr.timbre_envelope
            .iter()
            .map(|bp| ExprPoint {
                offset_ticks: bp.offset_ticks.0,
                value: bp.value,
                shape: expr_shape_from_core(bp.curve),
            })
            .collect()
    } else if expr.timbre > 1.0e-4 {
        vec![
            ExprPoint {
                offset_ticks: 0,
                value: expr.timbre,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: end_tick,
                value: expr.timbre,
                shape: ExprSegShape::Linear,
            },
        ]
    } else {
        Vec::new()
    };
    let pressure = if !expr.pressure_envelope.is_empty() {
        expr.pressure_envelope
            .iter()
            .map(|bp| ExprPoint {
                offset_ticks: bp.offset_ticks.0,
                value: bp.value,
                shape: expr_shape_from_core(bp.curve),
            })
            .collect()
    } else if expr.pressure > 1.0e-4 {
        vec![
            ExprPoint {
                offset_ticks: 0,
                value: expr.pressure,
                shape: ExprSegShape::Linear,
            },
            ExprPoint {
                offset_ticks: end_tick,
                value: expr.pressure,
                shape: ExprSegShape::Linear,
            },
        ]
    } else {
        Vec::new()
    };
    NoteExprData {
        note_id,
        release_velocity: Some(expr.release_velocity),
        pitch_bend,
        timbre,
        pressure,
        gain: Some(note_gain_db_to_unit(expr.gain_db)),
        pan: Some(expr.pan),
        chance: Some(expr.chance),
    }
}

pub(super) struct OwnedPianoData {
    pub(super) sorted_looks: Vec<purloom_ui::views::NoteLook>,
    max_duration: i64,
    layers: Vec<NoteLayer>,
    ghosts: Vec<GhostNoteLook>,
    exprs: Vec<NoteExprData>,
}

pub(super) fn build_piano_data(
    workbench: &Workbench,
    active_clip: ClipId,
    dock: &NoteDock,
) -> OwnedPianoData {
    let studio = &workbench.studio;
    let project = studio.project();
    let mut sorted_looks = dock.looks.clone();
    sorted_looks.sort_by_key(|note| note.start);
    let max_duration = sorted_looks
        .iter()
        .map(|note| note.end.saturating_sub(note.start).max(1))
        .max()
        .unwrap_or(1);
    let exprs = sorted_looks
        .iter()
        .map(|note| {
            let expr = studio.note_expression(NoteId(note.id));
            note_expr_to_ui(note.id, note.end.saturating_sub(note.start), &expr)
        })
        .collect();
    let mut layers = Vec::new();
    let mut ghosts = Vec::new();
    for (id, clip) in project.note_clips() {
        let track_name = project
            .tracks()
            .iter()
            .find(|t| t.id == clip.track)
            .map_or_else(|| "Track".to_owned(), |t| names::track_name(&t.name));
        let color = track_color(clip.track);
        let is_active = *id == active_clip;
        let visible = !workbench.nav.workspace.hidden_note_layers.contains(&id.0);
        let locked = if is_active {
            workbench.nav.workspace.locked_note_layers.contains(&id.0)
        } else {
            !workbench.nav.workspace.locked_note_layers.contains(&id.0)
        };
        layers.push(NoteLayer {
            clip_id: id.0,
            track_name,
            clip_name: format!("Clip #{}", id.0),
            color,
            active: is_active,
            visible,
            locked,
        });
        if !is_active && visible {
            for note in clip.notes() {
                let start = clip.start.0.saturating_add(note.start.0);
                let end = start.saturating_add(note.length.0);
                ghosts.push(GhostNoteLook {
                    clip_id: id.0,
                    id: note.id.0,
                    start,
                    end,
                    key: note.key,
                    velocity: note.velocity,
                    color,
                });
            }
        }
    }
    OwnedPianoData {
        sorted_looks,
        max_duration,
        layers,
        ghosts,
        exprs,
    }
}

pub(super) struct OwnedStackedLane {
    pub(super) id: u64,
    target: Option<Target>,
    lane_core_id: Option<LaneId>,
    is_primary: bool,
    name: String,
    pub(super) color: Color,
    points: Vec<CurvedPointView>,
    base_unit: f32,
    base_text: String,
    top: String,
    bottom: String,
    collapsed: bool,
    override_state: AutomationOverrideState,
}

fn to_lane_unit(target: &Target, value: f64) -> f32 {
    let unit = match target {
        Target::Param(_) => value,
        Target::Gain(_) => value / 4.0,
        Target::Pan(_) => (value + 1.0) / 2.0,
    };
    if unit.is_finite() {
        unit.clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

pub(super) fn build_stacked_lanes(
    workbench: &Workbench,
    dock: &AutomationDock,
    track: Option<TrackId>,
) -> Vec<OwnedStackedLane> {
    let studio = &workbench.studio;
    let color = dock.color;
    let active_target = track.and_then(|t| workbench.detail.automation.active_target(studio, t));
    let track_targets = track
        .map(|t| studio.automation_targets(t))
        .unwrap_or_default();
    let active_lane_core_id = active_target.as_ref().and_then(|tgt| {
        track_targets
            .iter()
            .find(|entry| &entry.target == tgt)
            .and_then(|entry| entry.lanes.first().copied())
    });

    let points: Vec<CurvedPointView> = dock
        .shown
        .points
        .iter()
        .enumerate()
        .map(|(idx, pt)| {
            let curve = active_target.as_ref().map_or_else(
                || {
                    if pt.hold {
                        SegmentCurve::Hold
                    } else {
                        SegmentCurve::Linear
                    }
                },
                |tgt| {
                    let core_curve = studio.segment_curve(tgt, Tick(pt.tick));
                    if core_curve == CoreSegmentCurve::Linear && pt.hold {
                        SegmentCurve::Hold
                    } else {
                        to_ui_segment_curve(core_curve)
                    }
                },
            );
            CurvedPointView {
                id: idx as u64 + 1,
                tick: pt.tick,
                unit: pt.unit,
                curve,
                selected: pt.selected,
                text: pt.text.clone(),
            }
        })
        .collect();
    let selected_name = dock
        .shown
        .targets
        .iter()
        .find(|t| t.selected)
        .map_or_else(|| "Track Gain".to_owned(), |t| t.name.clone());
    let lane_id = active_lane_core_id
        .map(|l| l.0)
        .unwrap_or_else(|| track.map_or(1, |t| t.0.wrapping_mul(64).wrapping_add(1)));
    let collapsed = workbench
        .nav
        .workspace
        .collapsed_auto_lanes
        .contains(&lane_id);
    let override_state = if workbench
        .nav
        .workspace
        .bypassed_auto_lanes
        .contains(&lane_id)
    {
        AutomationOverrideState::Bypassed
    } else {
        AutomationOverrideState::Active
    };
    let mut seen_lanes = std::collections::BTreeSet::new();
    let mut lanes = Vec::new();
    if dock.shown.lane {
        seen_lanes.insert(lane_id);
        lanes.push(OwnedStackedLane {
            id: lane_id,
            target: active_target.clone(),
            lane_core_id: active_lane_core_id,
            is_primary: true,
            name: selected_name,
            color,
            points,
            base_unit: dock.shown.base_unit,
            base_text: dock.shown.base_text.clone(),
            top: dock.shown.top.clone(),
            bottom: dock.shown.bottom.clone(),
            collapsed,
            override_state,
        });
    }
    for (idx, target_view) in dock.shown.targets.iter().enumerate() {
        if target_view.selected || !target_view.automated {
            continue;
        }
        let matching_entry = track_targets.get(idx);
        let core_lane_id = matching_entry.and_then(|e| e.lanes.first().copied());
        let extra_id = core_lane_id.map(|l| l.0).unwrap_or_else(|| {
            track.map_or(100 + idx as u64, |t| {
                t.0.wrapping_mul(64).wrapping_add(10 + idx as u64)
            })
        });
        if !seen_lanes.insert(extra_id) {
            continue;
        }
        let extra_points = match (
            matching_entry,
            core_lane_id.and_then(|id| studio.project().lane(id)),
        ) {
            (Some(entry), Some(lane)) => lane
                .points()
                .iter()
                .enumerate()
                .map(|(pt_idx, pt)| {
                    let core_curve = studio.segment_curve(&entry.target, pt.tick);
                    let curve = if core_curve == CoreSegmentCurve::Linear
                        && matches!(pt.shape, purloom_core::Shape::Hold)
                    {
                        SegmentCurve::Hold
                    } else {
                        to_ui_segment_curve(core_curve)
                    };
                    CurvedPointView {
                        id: pt_idx as u64 + 1,
                        tick: pt.tick.0,
                        unit: to_lane_unit(&entry.target, pt.value),
                        curve,
                        selected: false,
                        text: format!("{:.2}", pt.value),
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        lanes.push(OwnedStackedLane {
            id: extra_id,
            target: matching_entry.map(|e| e.target.clone()),
            lane_core_id: core_lane_id,
            is_primary: false,
            name: target_view.name.clone(),
            color,
            points: extra_points,
            base_unit: 0.5,
            base_text: target_view.name.clone(),
            top: "100%".to_owned(),
            bottom: "0%".to_owned(),
            collapsed: workbench
                .nav
                .workspace
                .collapsed_auto_lanes
                .contains(&extra_id),
            override_state: if workbench
                .nav
                .workspace
                .bypassed_auto_lanes
                .contains(&extra_id)
            {
                AutomationOverrideState::Bypassed
            } else {
                AutomationOverrideState::Active
            },
        });
    }
    lanes
}

pub(super) struct OwnedAudioDetail {
    pub(super) has_audio_clip: bool,
    pub(super) mix: ClipMixProps,
    pub(super) warp_markers: Vec<WarpMarker>,
    pub(super) stretch_algorithm: StretchAlgorithm,
    pub(super) detected_bpm: Option<f32>,
}

pub(super) struct OwnedProposalSummary {
    pub(super) id: ProposalId,
    pub(super) diff: ProposalDiffSummary,
    pub(super) stale: bool,
}

pub(super) enum ProposalUiAction {
    Select(ProposalId),
    Audition(ProposalId),
    Accept(ProposalId),
    Discard(ProposalId),
}

impl WorkbenchPaneHost<'_> {
    pub(super) fn active_proposal(&self) -> Option<&OwnedProposalSummary> {
        self.workspace
            .active_proposal_id
            .and_then(|id| self.pending_proposals.iter().find(|p| p.id == id))
            .or_else(|| self.pending_proposals.first())
    }

    pub(super) fn draw_proposal_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(prop) = self.active_proposal() else {
            return;
        };
        let prop_id = prop.id;
        let stale = prop.stale;
        let base_rev = prop.diff.base_revision;
        let label = prop.diff.label.clone();
        let cmd_count = prop.diff.command_count;
        let notes_added = prop.diff.notes_added;
        let notes_removed = prop.diff.notes_removed;
        let notes_modified = prop.diff.notes_modified;

        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_raised,
        });
        ui.scene().push(GfxCommand::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.accent_modulation,
        });
        let (btn_area, info_area) = split_right(inset(rect, SPACE_2, 2.0), 216.0);
        let stale_tag = if stale { " [STALE]" } else { "" };
        let audition_tag = self
            .workspace
            .proposal_audition
            .filter(|(id, ..)| *id == prop_id)
            .map_or_else(String::new, |(_, differs, rms_o, rms_s)| {
                format!(
                    " | A/B {:.2}/{:.2}{}",
                    rms_o,
                    rms_s,
                    if differs { "*" } else { "" }
                )
            });
        let summary = format!(
            "Ghost Diff: {} | rev {}{} | {} cmds (+{} -{} ~{} notes){}",
            label,
            base_rev,
            stale_tag,
            cmd_count,
            notes_added,
            notes_removed,
            notes_modified,
            audition_tag
        );
        ui.label(
            info_area,
            &summary,
            TEXT_11,
            if stale {
                p.text_secondary
            } else {
                p.text_primary
            },
            Align::Start,
        );
        let (aud_r, rest) = split_left(btn_area, 68.0);
        let (_, rest) = split_left(rest, 4.0);
        let (acc_r, rest) = split_left(rest, 68.0);
        let (_, disc_r) = split_left(rest, 4.0);
        if ui
            .action_button(
                PROPOSAL_BAR_ROOT.child(1),
                aud_r,
                "Audition",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            self.actions
                .proposals
                .push(ProposalUiAction::Audition(prop_id));
        }
        if ui
            .action_button(
                PROPOSAL_BAR_ROOT.child(2),
                acc_r,
                "Accept",
                ButtonKind::Primary,
                !stale,
            )
            .clicked
        {
            self.actions
                .proposals
                .push(ProposalUiAction::Accept(prop_id));
        }
        if ui
            .action_button(
                PROPOSAL_BAR_ROOT.child(3),
                disc_r,
                "Discard",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            self.actions
                .proposals
                .push(ProposalUiAction::Discard(prop_id));
        }
    }

    pub(super) fn draw_proposal_review_pane(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        let mut inner = inset(rect, SPACE_2, SPACE_2);
        let Some(active) = self.active_proposal() else {
            return;
        };
        let active_id = active.id;
        let active_diff = active.diff.clone();
        let active_stale = active.stale;

        if self.pending_proposals.len() > 1 {
            let (pills_r, rest) = split_top(inner, 24.0);
            inner = rest;
            let mut row = pills_r;
            let ids: Vec<(ProposalId, String)> = self
                .pending_proposals
                .iter()
                .map(|item| (item.id, item.diff.label.clone()))
                .collect();
            for (idx, (pid, lbl)) in ids.into_iter().enumerate() {
                let w = 92.0_f32.min(row.width);
                if w < 30.0 {
                    break;
                }
                let (pill, after) = split_left(row, w);
                let (_, next) = split_left(after, 4.0);
                row = next;
                if ui
                    .action_button(
                        PROPOSAL_PANE_ROOT.child(100 + idx as u64),
                        pill,
                        &lbl,
                        if pid == active_id {
                            ButtonKind::Primary
                        } else {
                            ButtonKind::Plain
                        },
                        true,
                    )
                    .clicked
                {
                    self.actions.proposals.push(ProposalUiAction::Select(pid));
                }
            }
        }

        let lines = [
            format!("Proposal #{}: {}", active_id, active_diff.label),
            format!(
                "Base rev: {}{}",
                active_diff.base_revision,
                if active_stale { " (STALE)" } else { " (Ready)" }
            ),
            format!(
                "Commands: {} | Tracks: {} | Clips: {} | Devices: {}",
                active_diff.command_count,
                active_diff.tracks_touched.len(),
                active_diff.clips_touched.len(),
                active_diff.devices_touched.len()
            ),
            format!(
                "Notes: +{} added, -{} removed, ~{} modified",
                active_diff.notes_added, active_diff.notes_removed, active_diff.notes_modified
            ),
        ];
        for line in lines {
            let (line_r, rest) = split_top(inner, 18.0);
            inner = rest;
            ui.label(line_r, &line, TEXT_11, p.text_primary, Align::Start);
        }
        if let Some((_, differs, rms_o, rms_s)) = self
            .workspace
            .proposal_audition
            .filter(|(id, ..)| *id == active_id)
        {
            let (aud_line, rest) = split_top(inner, 18.0);
            inner = rest;
            ui.label(
                aud_line,
                &format!(
                    "Audition RMS: orig {:.4} vs staged {:.4} ({})",
                    rms_o,
                    rms_s,
                    if differs { "differs" } else { "identical" }
                ),
                TEXT_11,
                p.accent_modulation,
                Align::Start,
            );
        }
        let (btn_r, _) = split_top(inner, 26.0);
        let (aud_r, rest) = split_left(btn_r, 76.0);
        let (_, rest) = split_left(rest, 4.0);
        let (acc_r, rest) = split_left(rest, 76.0);
        let (_, rest) = split_left(rest, 4.0);
        let (disc_r, _) = split_left(rest, 76.0);
        if ui
            .action_button(
                PROPOSAL_PANE_ROOT.child(1),
                aud_r,
                "Audition",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            self.actions
                .proposals
                .push(ProposalUiAction::Audition(active_id));
        }
        if ui
            .action_button(
                PROPOSAL_PANE_ROOT.child(2),
                acc_r,
                "Accept",
                ButtonKind::Primary,
                !active_stale,
            )
            .clicked
        {
            self.actions
                .proposals
                .push(ProposalUiAction::Accept(active_id));
        }
        if ui
            .action_button(
                PROPOSAL_PANE_ROOT.child(3),
                disc_r,
                "Discard",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            self.actions
                .proposals
                .push(ProposalUiAction::Discard(active_id));
        }
    }
}

pub(super) fn draw_clip_detail(host: &mut WorkbenchPaneHost<'_>, ui: &mut Ui, body: Rect) {
    let p = ui.theme().palette;
    if let (Some(note_dock), Some(piano_data)) =
        (host.prepared_docks.note.as_ref(), host.piano_data)
    {
        let base = NotesView {
            notes: &piano_data.sorted_looks,
            clip: note_dock.clip,
            viewport: host.note_viewport,
            content_ticks: note_dock.content,
            meters: &note_dock.meters,
            grid_step: note_dock.step,
            playhead: note_dock.playhead,
            color: note_dock.color,
            hint: note_dock.hint,
            tools: host.note_tools,
            tool_keys: host.tool_keys,
        };
        let supported_expr_lanes = ExprLaneKind::ALL
            .iter()
            .fold(0_u8, |mask, kind| mask | kind.bit());
        let view = PianoRollView {
            base,
            notes_sorted: true,
            max_note_duration: piano_data.max_duration,
            layers: &piano_data.layers,
            ghost_notes: &piano_data.ghosts,
            follow_selection: host.workspace.piano_follow_selection,
            expressions: &piano_data.exprs,
            supported_expr_lanes,
            scale: host.workspace.piano_scale,
            fold: host.workspace.piano_fold,
        };
        let out = ui.piano_roll(body, &view, host.notes_state);
        host.actions.piano_roll.extend(out.actions);
        host.actions.hovered_note_tool = out.hovered_tool;
        host.actions.notes_output = Some(NotesOutput {
            actions: Vec::new(),
            layout: out.layout,
            notes: out.notes,
            tools_strip: out.tools_strip,
        });
    } else if let Some(audio_dock) = host.prepared_docks.audio.as_ref() {
        let base = audio_dock.view(host.audio_preview);
        let stereo_wave = StereoWaveLook::from_wave_look(base.wave);
        let stereo_lead = StereoWaveLook::from_wave_look(base.lead);
        let stereo_tail = StereoWaveLook::from_wave_look(base.tail);
        let (gain_db, fade_in, fade_out, stretch_algorithm, pitch_semitones, reverse, warp_overlay) =
            if let Some(detail) = host.audio_detail {
                let mix = detail.mix;
                let warp = detail.has_audio_clip.then(|| WarpOverlay {
                    markers: detail.warp_markers.clone(),
                    transients: Vec::new(),
                    algorithm: detail.stretch_algorithm,
                    detected_bpm: detail.detected_bpm,
                });
                (
                    mix.gain_db,
                    ClipFade {
                        length_ticks: mix.fade_in_ticks.0,
                        curve: mix.fade_in_curve,
                    },
                    ClipFade {
                        length_ticks: mix.fade_out_ticks.0,
                        curve: mix.fade_out_curve,
                    },
                    detail.stretch_algorithm,
                    mix.pitch_semitones,
                    mix.reverse,
                    warp,
                )
            } else {
                (
                    0.0,
                    ClipFade::default(),
                    ClipFade::default(),
                    StretchAlgorithm::Off,
                    0.0,
                    false,
                    None,
                )
            };
        let view = AudioClipView {
            base,
            stereo_wave: &stereo_wave,
            stereo_lead: &stereo_lead,
            stereo_tail: &stereo_tail,
            gain_db,
            fade_in,
            fade_out,
            warp: warp_overlay.as_ref(),
            stretch_algorithm,
            pitch_semitones,
            reverse,
        };
        let acts = ui.audio_clip_editor(body, &view, host.audio_state);
        host.actions.audio_clip.extend(acts);
    } else {
        ui.label(
            body,
            "Select an audio or note clip to edit",
            TEXT_12,
            p.text_muted,
            Align::Center,
        );
    }
}

pub(super) fn draw_automation_detail(host: &mut WorkbenchPaneHost<'_>, ui: &mut Ui, body: Rect) {
    let p = ui.theme().palette;
    if let Some(auto_dock) = host.prepared_docks.automation.as_ref() {
        let list_w = 160.0_f32.min((body.width * 0.25).floor());
        let (list_rect, stack_outer) = split_left(body, list_w);
        ui.scene().push(GfxCommand::Rect {
            rect: list_rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        ui.scene().push(GfxCommand::Rect {
            rect: Rect::new(list_rect.right() - 1.0, list_rect.y, 1.0, list_rect.height),
            radius: 0.0,
            color: p.border_subtle,
        });
        let auto_root = WidgetId::new("workbench.automation");
        ui.push_clip(list_rect);
        for (idx, target) in auto_dock.shown.targets.iter().enumerate() {
            let row = Rect::new(
                list_rect.x + 4.0,
                list_rect.y + 4.0 + idx as f32 * AUTOMATION_ROW,
                (list_rect.width - 9.0).max(0.0),
                (AUTOMATION_ROW - 2.0).max(0.0),
            );
            if row.y > list_rect.bottom() {
                break;
            }
            let kind = if target.selected {
                ButtonKind::Selected
            } else {
                ButtonKind::Plain
            };
            let reply = ui.action_button(
                auto_root.child(100 + idx as u64),
                row,
                &target.name,
                kind,
                true,
            );
            if reply.clicked {
                host.actions
                    .base_automation
                    .push(AutomationAction::Target(idx));
            }
        }
        ui.pop_clip();

        let (bar_r, stack_rect) = split_top(stack_outer, 24.0);
        ui.scene().push(GfxCommand::Rect {
            rect: bar_r,
            radius: 0.0,
            color: p.surface_panel,
        });
        ui.scene().push(GfxCommand::Rect {
            rect: Rect::new(bar_r.x, bar_r.bottom() - 1.0, bar_r.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        let bar_inner = inset(bar_r, SPACE_2, 2.0);
        let (clear_r, rest) =
            purloom_ui::layout::split_right(bar_inner, 92.0_f32.min(bar_inner.width));
        let (_, rest) = purloom_ui::layout::split_right(rest, SPACE_1);
        let (hold_r, title_r) = purloom_ui::layout::split_right(rest, 64.0_f32.min(rest.width));
        let selected_point = auto_dock
            .shown
            .points
            .iter()
            .enumerate()
            .find(|(_, pt)| pt.selected);
        let dragging = host.automation_state.holding();
        let can_hold = !dragging
            && selected_point.is_some_and(|(idx, _)| idx + 1 < auto_dock.shown.points.len());
        let hold_on = selected_point.is_some_and(|(_, pt)| pt.hold);
        let can_clear = !dragging && !auto_dock.shown.points.is_empty();
        if let Some((_, target)) = auto_dock
            .shown
            .targets
            .iter()
            .enumerate()
            .find(|(_, t)| t.selected)
        {
            ui.label(
                title_r,
                &target.name,
                TEXT_11,
                p.text_secondary,
                Align::Start,
            );
        }
        if ui
            .action_button(
                auto_root.child(1),
                hold_r,
                "Hold",
                if hold_on {
                    ButtonKind::Selected
                } else {
                    ButtonKind::Plain
                },
                can_hold,
            )
            .clicked
        {
            if let Some((idx, pt)) = selected_point {
                host.actions
                    .base_automation
                    .push(AutomationAction::ToggleHold {
                        point: idx,
                        origin: pt.tick,
                    });
            }
        }
        if ui
            .action_button(
                auto_root.child(2),
                clear_r,
                "Clear lane",
                ButtonKind::Plain,
                can_clear,
            )
            .clicked
        {
            host.actions.base_automation.push(AutomationAction::Clear);
        }

        let lane_height = (stack_rect.height - 22.0 - 12.0).clamp(STACKED_LANE_MIN_HEIGHT, 112.0);
        let lanes: Vec<StackedLaneView<'_>> = host
            .stacked_lanes
            .iter()
            .map(|lane| StackedLaneView {
                id: lane.id,
                name: &lane.name,
                color: lane.color,
                points: &lane.points,
                base_unit: lane.base_unit,
                base_text: &lane.base_text,
                top: &lane.top,
                bottom: &lane.bottom,
                height: lane_height,
                collapsed: lane.collapsed,
                override_state: lane.override_state,
            })
            .collect();
        let view = StackedAutomationView {
            lanes: &lanes,
            viewport: host.auto_viewport,
            content_ticks: auto_dock.content,
            meters: &auto_dock.meters,
            grid_step: auto_dock.step,
            playhead: host.arrangement_view.playhead,
        };
        let acts = ui.stacked_automation_editor(stack_rect, &view, host.automation_state);
        host.actions.stacked_automation.extend(acts);
    } else {
        ui.label(
            body,
            "Select a track to edit automation",
            TEXT_12,
            p.text_muted,
            Align::Center,
        );
    }
}

impl Workbench {
    pub(super) fn dispatch_proposal_actions(&mut self, actions: Vec<ProposalUiAction>) {
        for action in actions {
            match action {
                ProposalUiAction::Select(id) => {
                    self.nav.workspace.active_proposal_id = Some(id);
                    self.frame_state.touched += 1;
                }
                ProposalUiAction::Audition(id) => {
                    if let Some(session) = self.studio.pending_proposals().get(&id) {
                        let pair = session.audition_pair(self.studio.project(), 0.25);
                        self.nav.workspace.active_proposal_id = Some(id);
                        self.nav.workspace.proposal_audition =
                            Some((id, pair.differs(), pair.rms_original, pair.rms_staged));
                        self.nav.workspace.proposal_status = Some(format!(
                            "Audition '{}': orig {:.3} -> staged {:.3}",
                            session.label, pair.rms_original, pair.rms_staged
                        ));
                        self.feedback.note(
                            format!(
                                "Auditioned '{}': A/B RMS {:.3} vs {:.3}",
                                session.label, pair.rms_original, pair.rms_staged
                            ),
                            Tone::Info,
                            self.frame_state.now,
                        );
                        self.frame_state.touched += 1;
                    }
                }
                ProposalUiAction::Accept(id) => match self.studio.accept_proposal(id) {
                    Ok(report) => {
                        if self.nav.workspace.active_proposal_id == Some(id) {
                            self.nav.workspace.active_proposal_id = None;
                        }
                        self.nav.workspace.proposal_audition = None;
                        self.nav.workspace.proposal_status = Some(format!(
                            "Accepted '{}' -> rev {}",
                            report.label, report.new_revision
                        ));
                        self.nav.workspace.cached_compile_summary = None;
                        self.frame_state.touched += 1;
                        self.feedback.note(
                            format!("Accepted '{}' (rev {})", report.label, report.new_revision),
                            Tone::Info,
                            self.frame_state.now,
                        );
                    }
                    Err(err) => {
                        self.feedback.note(
                            format!("Proposal accept failed: {err}"),
                            Tone::Warning,
                            self.frame_state.now,
                        );
                    }
                },
                ProposalUiAction::Discard(id) => {
                    if let Some(session) = self.studio.discard_proposal(id) {
                        if self.nav.workspace.active_proposal_id == Some(id) {
                            self.nav.workspace.active_proposal_id = None;
                        }
                        self.nav.workspace.proposal_audition = None;
                        self.nav.workspace.proposal_status =
                            Some(format!("Discarded '{}'", session.label));
                        self.frame_state.touched += 1;
                        self.feedback.note(
                            format!("Discarded '{}'", session.label),
                            Tone::Info,
                            self.frame_state.now,
                        );
                    }
                }
            }
        }
    }

    pub(super) fn dispatch_piano_roll(
        &mut self,
        actions: Vec<PianoRollAction>,
        dock_clip: Option<ClipId>,
        finishing_tool_change: bool,
    ) -> Option<NotesTool> {
        let mut button_tool = None;
        for action in actions {
            match action {
                PianoRollAction::Note(note_action) => {
                    if dock_clip != self.notes_clip()
                        || (finishing_tool_change
                            && !crate::workbench::format::during_notes_tool_change(note_action))
                    {
                        continue;
                    }
                    if let NoteAction::SetTool { tool } = note_action {
                        self.nav.focus_dock = true;
                        button_tool = Some(tool);
                        continue;
                    }
                    self.notes_action(note_action);
                }
                PianoRollAction::SetFold(fold) => {
                    self.nav.workspace.piano_fold = fold;
                    self.frame_state.touched += 1;
                }
                PianoRollAction::SetKeyRowHeight(h) => {
                    self.workspace_ui.notes.set_key_row_height(h);
                    self.frame_state.touched += 1;
                }
                PianoRollAction::SelectExprLane(kind) => {
                    self.workspace_ui.notes.set_active_expr_lane(kind);
                    self.frame_state.touched += 1;
                }
                PianoRollAction::EditExprValue {
                    note,
                    kind,
                    value,
                    phase,
                } => {
                    if kind == ExprLaneKind::Velocity {
                        let vel = (value * 127.0).round().clamp(1.0, 127.0) as u8;
                        self.notes_action(NoteAction::Velocity {
                            note,
                            velocity: vel,
                            phase,
                        });
                        continue;
                    }
                    if phase == ControlPhase::Cancel {
                        continue;
                    }
                    let note_id = NoteId(note);
                    let mut expr = self.studio.note_expression(note_id);
                    match kind {
                        ExprLaneKind::Velocity => {}
                        ExprLaneKind::ReleaseVelocity => {
                            expr.release_velocity = (value * 127.0).round().clamp(0.0, 127.0) as u8;
                        }
                        ExprLaneKind::PitchBend => {
                            expr.pitch_bend_cents = (value.clamp(-1.0, 1.0) * 1200.0)
                                .clamp(NOTE_PITCH_BEND_MIN_CENTS, NOTE_PITCH_BEND_MAX_CENTS);
                            if !expr.pitch_envelope.is_empty() {
                                if let Some(first) = expr.pitch_envelope.first_mut() {
                                    first.value = expr.pitch_bend_cents;
                                }
                            }
                        }
                        ExprLaneKind::Timbre => {
                            expr.timbre = value.clamp(0.0, 1.0);
                            if !expr.timbre_envelope.is_empty() {
                                if let Some(first) = expr.timbre_envelope.first_mut() {
                                    first.value = expr.timbre;
                                }
                            }
                        }
                        ExprLaneKind::Pressure => {
                            expr.pressure = value.clamp(0.0, 1.0);
                            if !expr.pressure_envelope.is_empty() {
                                if let Some(first) = expr.pressure_envelope.first_mut() {
                                    first.value = expr.pressure;
                                }
                            }
                        }
                        ExprLaneKind::Gain => {
                            expr.gain_db = unit_to_note_gain_db(value);
                        }
                        ExprLaneKind::Pan => {
                            expr.pan = value.clamp(-1.0, 1.0);
                        }
                        ExprLaneKind::Chance => {
                            expr.chance = value.clamp(0.0, 1.0);
                        }
                    }
                    let applied = self
                        .studio
                        .set_note_expression(note_id, Some(expr.sanitized()));
                    self.after(applied);
                }
                PianoRollAction::PromoteLayer(clip_id) => {
                    self.open_detail_clip(ClipId(clip_id));
                }
                PianoRollAction::ToggleLayerVisible(clip_id) => {
                    if !self.nav.workspace.hidden_note_layers.remove(&clip_id) {
                        self.nav.workspace.hidden_note_layers.insert(clip_id);
                    }
                    self.frame_state.touched += 1;
                }
                PianoRollAction::ToggleLayerLock(clip_id) => {
                    if !self.nav.workspace.locked_note_layers.remove(&clip_id) {
                        self.nav.workspace.locked_note_layers.insert(clip_id);
                    }
                    self.frame_state.touched += 1;
                }
                PianoRollAction::ToggleFollowSelection => {
                    self.nav.workspace.piano_follow_selection =
                        !self.nav.workspace.piano_follow_selection;
                    self.frame_state.touched += 1;
                }
                PianoRollAction::Quantize {
                    grid_ticks,
                    swing_ratio,
                    strength,
                } => {
                    if let Some(clip) = dock_clip {
                        let sel = self.selected_note_ids_for(clip).cloned();
                        let grid = if grid_ticks > 0 {
                            grid_ticks
                        } else {
                            self.view.grid.step.max(1)
                        };
                        let applied = self.studio.quantize_notes_selected(
                            clip,
                            sel.as_ref(),
                            grid,
                            swing_ratio,
                            strength,
                        );
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
                PianoRollAction::Humanize {
                    timing_jitter_ticks,
                    velocity_jitter,
                } => {
                    if let Some(clip) = dock_clip {
                        let sel = self.selected_note_ids_for(clip).cloned();
                        let seed = clip.0 ^ (self.studio.edits() + 1);
                        let applied = self.studio.humanize_notes_selected(
                            clip,
                            sel.as_ref(),
                            seed,
                            timing_jitter_ticks,
                            velocity_jitter,
                        );
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
                PianoRollAction::ScaleLockTranspose {
                    root_pitch_class,
                    scale_index,
                    semitone_shift,
                } => {
                    if let Some(clip) = dock_clip {
                        let sel = self.selected_note_ids_for(clip).cloned();
                        let scale = match scale_index {
                            1 => ScaleKind::NaturalMinor,
                            2 => ScaleKind::PentatonicMajor,
                            3 => ScaleKind::PentatonicMinor,
                            4 => ScaleKind::Dorian,
                            5 => ScaleKind::HarmonicMinor,
                            6 => ScaleKind::Blues,
                            7 => ScaleKind::Chromatic,
                            _ => ScaleKind::Major,
                        };
                        let applied = self.studio.scale_lock_and_transpose_selected(
                            clip,
                            sel.as_ref(),
                            root_pitch_class % 12,
                            scale,
                            semitone_shift,
                        );
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
                PianoRollAction::Legato { gap_ticks } => {
                    if let Some(clip) = dock_clip {
                        let sel = self.selected_note_ids_for(clip).cloned();
                        let applied =
                            self.studio
                                .legato_notes_selected(clip, sel.as_ref(), gap_ticks);
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
                PianoRollAction::VelocityRamp {
                    start_vel,
                    end_vel,
                    curve_tension,
                } => {
                    if let Some(clip) = dock_clip {
                        let sel = self.selected_note_ids_for(clip).cloned();
                        let applied = self.studio.velocity_ramp_selected(
                            clip,
                            sel.as_ref(),
                            start_vel,
                            end_vel,
                            curve_tension,
                        );
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
                PianoRollAction::Arpeggiate {
                    step_ticks,
                    pattern_index,
                    octaves,
                } => {
                    if let Some(clip) = dock_clip {
                        let sel = self.selected_note_ids_for(clip).cloned();
                        let step = if step_ticks > 0 {
                            step_ticks
                        } else {
                            self.view.grid.step.max(120)
                        };
                        let pattern = match pattern_index {
                            1 => ArpPattern::Down,
                            2 => ArpPattern::UpDown,
                            3 => ArpPattern::ChordOrder,
                            _ => ArpPattern::Up,
                        };
                        let applied = self.studio.arpeggiate_notes_selected(
                            clip,
                            sel.as_ref(),
                            step,
                            pattern,
                            octaves.max(1),
                        );
                        self.after(applied);
                        self.frame_state.touched += 1;
                    }
                }
            }
        }
        button_tool
    }

    pub(in crate::workbench) fn active_note_clip_for_ops(&self) -> Option<ClipId> {
        self.nav
            .dock
            .filter(|id| self.studio.project().note_clip(*id).is_some())
            .or_else(|| {
                self.single_selected_clip()
                    .filter(|id| self.studio.project().note_clip(*id).is_some())
            })
            .or_else(|| {
                self.studio
                    .editor()
                    .selection()
                    .clips
                    .iter()
                    .copied()
                    .find(|id| self.studio.project().note_clip(*id).is_some())
            })
    }

    pub(in crate::workbench) fn active_audio_clip_for_ops(&self) -> Option<ClipId> {
        self.nav
            .dock
            .filter(|id| self.studio.project().audio_clip(*id).is_some())
            .or_else(|| {
                self.single_selected_clip()
                    .filter(|id| self.studio.project().audio_clip(*id).is_some())
            })
            .or_else(|| {
                self.studio
                    .editor()
                    .selection()
                    .clips
                    .iter()
                    .copied()
                    .find(|id| self.studio.project().audio_clip(*id).is_some())
            })
    }

    fn selected_note_ids_for(&self, clip: ClipId) -> Option<&std::collections::BTreeSet<NoteId>> {
        (!self.detail.note_editor.selection.is_empty() && self.notes_clip() == Some(clip))
            .then_some(&self.detail.note_editor.selection)
    }

    pub(in crate::workbench) fn midi_quantize_clip(&mut self, clip: ClipId) {
        let sel = self.selected_note_ids_for(clip).cloned();
        let grid_ticks = self.view.grid.step.max(1);
        let applied = self
            .studio
            .quantize_notes_selected(clip, sel.as_ref(), grid_ticks, 0.0, 1.0);
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn midi_humanize_clip(&mut self, clip: ClipId) {
        let sel = self.selected_note_ids_for(clip).cloned();
        let seed = clip.0 ^ (self.studio.edits() + 1);
        let applied = self
            .studio
            .humanize_notes_selected(clip, sel.as_ref(), seed, 20, 8);
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn midi_scale_lock_transpose_clip(&mut self, clip: ClipId) {
        let sel = self.selected_note_ids_for(clip).cloned();
        let (root, scale) =
            self.nav
                .workspace
                .piano_scale
                .map_or((0_u8, ScaleKind::Major), |spec| {
                    let kind = match spec.name {
                        "Minor" | "Natural Minor" => ScaleKind::NaturalMinor,
                        "Harmonic Minor" => ScaleKind::HarmonicMinor,
                        "Dorian" => ScaleKind::Dorian,
                        "Pentatonic Major" => ScaleKind::PentatonicMajor,
                        "Pentatonic Minor" => ScaleKind::PentatonicMinor,
                        "Blues" => ScaleKind::Blues,
                        "Chromatic" => ScaleKind::Chromatic,
                        _ => ScaleKind::Major,
                    };
                    (spec.root % 12, kind)
                });
        let applied =
            self.studio
                .scale_lock_and_transpose_selected(clip, sel.as_ref(), root, scale, 0);
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn midi_legato_clip(&mut self, clip: ClipId) {
        let sel = self.selected_note_ids_for(clip).cloned();
        let applied = self.studio.legato_notes_selected(clip, sel.as_ref(), 0);
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn midi_velocity_ramp_clip(&mut self, clip: ClipId) {
        let sel = self.selected_note_ids_for(clip).cloned();
        let applied = self
            .studio
            .velocity_ramp_selected(clip, sel.as_ref(), 48, 120, 0.0);
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn midi_arpeggiate_clip(&mut self, clip: ClipId) {
        let sel = self.selected_note_ids_for(clip).cloned();
        let step_ticks = self.view.grid.step.max(120);
        let applied = self.studio.arpeggiate_notes_selected(
            clip,
            sel.as_ref(),
            step_ticks,
            ArpPattern::Up,
            1,
        );
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn slice_transients_for_clip(&mut self, clip_id: ClipId) {
        let Some(track_id) = self
            .studio
            .project()
            .audio_clip(clip_id)
            .map(|c| c.track)
            .or_else(|| self.current_track())
        else {
            self.feedback.note(
                "Select an audio clip to slice transients.",
                Tone::Warning,
                self.frame_state.now,
            );
            return;
        };
        let applied = self
            .studio
            .slice_transients_to_notes(clip_id, track_id, 36, 0.2);
        if applied.changed {
            self.feedback.note(
                "Sliced audio transients to a new MIDI clip.",
                Tone::Info,
                self.frame_state.now,
            );
        }
        self.after(applied);
        self.frame_state.touched += 1;
    }

    pub(super) fn dispatch_stacked_automation(
        &mut self,
        actions: Vec<CurvedAutomationAction>,
        stacked_lanes: &[OwnedStackedLane],
    ) {
        let find_lane = |lane_id: u64| -> Option<&OwnedStackedLane> {
            stacked_lanes.iter().find(|l| l.id == lane_id)
        };
        for action in actions {
            match action {
                CurvedAutomationAction::SelectPoints {
                    lane_id, point_ids, ..
                } => {
                    if let Some(lane) = find_lane(lane_id) {
                        if let Some(first_pt) = point_ids
                            .first()
                            .and_then(|pid| pid.checked_sub(1))
                            .and_then(|idx| lane.points.get(idx as usize))
                        {
                            self.detail.automation.point = Some(first_pt.tick);
                            self.frame_state.touched += 1;
                        }
                    }
                }
                CurvedAutomationAction::AddPoint {
                    lane_id,
                    tick,
                    unit,
                } => {
                    let lane_meta = find_lane(lane_id);
                    if lane_meta.is_none_or(|l| l.is_primary) {
                        self.automation_action(AutomationAction::Add { tick, unit });
                    } else if let (Some(core_id), Some(target)) = (
                        lane_meta.and_then(|l| l.lane_core_id),
                        lane_meta.and_then(|l| l.target.as_ref()),
                    ) {
                        let value = match target {
                            Target::Param(_) => f64::from(unit).clamp(0.0, 1.0),
                            Target::Gain(_) => f64::from(unit).clamp(0.0, 1.0) * 4.0,
                            Target::Pan(_) => f64::from(unit).clamp(0.0, 1.0) * 2.0 - 1.0,
                        };
                        let at = Tick(tick.round().clamp(0.0, MAX_TIME as f64) as i64);
                        let insert_at = self
                            .studio
                            .project()
                            .lane(core_id)
                            .map_or(0, |l| l.points().partition_point(|pt| pt.tick < at));
                        let applied = self.studio.commit(Command::EditLane {
                            id: core_id,
                            remove: insert_at..insert_at,
                            insert: vec![purloom_core::LanePoint {
                                tick: at,
                                value,
                                shape: purloom_core::Shape::Linear,
                            }],
                        });
                        self.after(applied);
                    }
                }
                CurvedAutomationAction::MovePoints {
                    lane_id,
                    point_ids,
                    delta_ticks,
                    delta_unit,
                    phase,
                } => {
                    if phase == DragPhase::Cancel {
                        self.automation_action(AutomationAction::Move {
                            point: 0,
                            origin: 0,
                            phase: DragPhase::Cancel,
                            tick: 0.0,
                            unit: 0.0,
                        });
                        continue;
                    }
                    if let Some(lane) = find_lane(lane_id) {
                        if let Some((index, pt)) = point_ids
                            .first()
                            .and_then(|pid| pid.checked_sub(1))
                            .and_then(|idx| {
                                lane.points.get(idx as usize).map(|p| (idx as usize, p))
                            })
                        {
                            if lane.is_primary {
                                let origin_and_base =
                                    match (phase, self.detail.automation.drag.as_ref()) {
                                        (DragPhase::Begin, _) => lane
                                            .lane_core_id
                                            .and_then(|cid| {
                                                let tgt = lane.target.as_ref()?;
                                                let real = self
                                                    .studio
                                                    .project()
                                                    .lane(cid)?
                                                    .points()
                                                    .get(index)?;
                                                Some((real.tick.0, to_lane_unit(tgt, real.value)))
                                            })
                                            .or(Some((pt.tick, pt.unit))),
                                        (_, Some(drag)) => lane
                                            .lane_core_id
                                            .and_then(|cid| {
                                                let tgt = lane.target.as_ref()?;
                                                let real = self
                                                    .studio
                                                    .project()
                                                    .lane(cid)?
                                                    .points()
                                                    .get(index)?;
                                                Some((drag.origin, to_lane_unit(tgt, real.value)))
                                            })
                                            .or(Some((drag.origin, pt.unit))),
                                        (_, None) => None,
                                    };
                                if let Some((origin, base_unit)) = origin_and_base {
                                    let new_tick =
                                        (origin as f64 + delta_ticks).clamp(0.0, MAX_TIME as f64);
                                    let new_unit = (base_unit + delta_unit).clamp(0.0, 1.0);
                                    self.automation_action(AutomationAction::Move {
                                        point: index,
                                        origin,
                                        phase,
                                        tick: new_tick,
                                        unit: new_unit,
                                    });
                                }
                            } else if phase == DragPhase::End {
                                let new_tick =
                                    (pt.tick as f64 + delta_ticks).clamp(0.0, MAX_TIME as f64);
                                let new_unit = (pt.unit + delta_unit).clamp(0.0, 1.0);
                                if let (Some(core_id), Some(target)) =
                                    (lane.lane_core_id, lane.target.as_ref())
                                {
                                    let value = match target {
                                        Target::Param(_) => f64::from(new_unit),
                                        Target::Gain(_) => f64::from(new_unit) * 4.0,
                                        Target::Pan(_) => f64::from(new_unit) * 2.0 - 1.0,
                                    };
                                    let applied = self.studio.commit(Command::EditLane {
                                        id: core_id,
                                        remove: index..index + 1,
                                        insert: vec![purloom_core::LanePoint {
                                            tick: Tick(new_tick.round() as i64),
                                            value,
                                            shape: purloom_core::Shape::Linear,
                                        }],
                                    });
                                    self.after(applied);
                                }
                            }
                        }
                    }
                }
                CurvedAutomationAction::RemovePoint { lane_id, point_id } => {
                    if let Some(index) = point_id.checked_sub(1).map(|i| i as usize) {
                        let lane_meta = find_lane(lane_id);
                        if lane_meta.is_none_or(|l| l.is_primary) {
                            if let Some((origin, _)) = self.automation_points().get(index).copied()
                            {
                                self.automation_action(AutomationAction::Remove {
                                    point: index,
                                    origin,
                                });
                            }
                        } else if let (Some(core_id), Some(pt)) = (
                            lane_meta.and_then(|l| l.lane_core_id),
                            lane_meta.and_then(|l| l.points.get(index)),
                        ) {
                            let applied =
                                self.studio.remove_automation_point(core_id, Tick(pt.tick));
                            self.after(applied);
                        }
                    }
                }
                CurvedAutomationAction::SetSegmentCurve {
                    lane_id,
                    point_id,
                    curve,
                    phase,
                } => {
                    if phase == DragPhase::Cancel {
                        continue;
                    }
                    if let Some(lane) = find_lane(lane_id) {
                        if let (Some(target), Some(pt)) = (
                            lane.target.clone(),
                            point_id
                                .checked_sub(1)
                                .and_then(|idx| lane.points.get(idx as usize)),
                        ) {
                            let applied = self.studio.set_segment_curve(
                                target,
                                Tick(pt.tick),
                                Some(to_core_segment_curve(curve)),
                            );
                            self.after(applied);
                        }
                    }
                }
                CurvedAutomationAction::RearmOverride { lane_id } => {
                    self.nav.workspace.bypassed_auto_lanes.remove(&lane_id);
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::RearmAllOverrides => {
                    self.nav.workspace.bypassed_auto_lanes.clear();
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::ToggleLaneCollapse { lane_id } => {
                    if !self.nav.workspace.collapsed_auto_lanes.remove(&lane_id) {
                        self.nav.workspace.collapsed_auto_lanes.insert(lane_id);
                    }
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::ToggleLaneBypass { lane_id } => {
                    if !self.nav.workspace.bypassed_auto_lanes.remove(&lane_id) {
                        self.nav.workspace.bypassed_auto_lanes.insert(lane_id);
                    }
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::Zoom { anchor_px, factor } => {
                    self.automation_action(AutomationAction::Zoom { anchor_px, factor });
                }
                CurvedAutomationAction::ScrollTimeline { left_ticks } => {
                    self.automation_action(AutomationAction::ScrollTimeline { left_ticks });
                }
            }
        }
    }

    pub(super) fn dispatch_audio_clip(
        &mut self,
        actions: Vec<AudioClipAction>,
        dock_clip: Option<ClipId>,
    ) {
        let Some(clip_id) = dock_clip else {
            return;
        };
        for action in actions {
            match action {
                AudioClipAction::Clip(base) => self.audio_action(base),
                AudioClipAction::SetFade {
                    edge, length_ticks, ..
                } => {
                    let mut props = self.studio.clip_mix_props(clip_id);
                    match edge {
                        purloom_ui::views::ClipEdge::Start => {
                            props.fade_in_ticks = Tick(length_ticks.clamp(0, MAX_TIME));
                        }
                        purloom_ui::views::ClipEdge::End => {
                            props.fade_out_ticks = Tick(length_ticks.clamp(0, MAX_TIME));
                        }
                    }
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                AudioClipAction::SetFadeCurve { edge, curve, .. } => {
                    let mut props = self.studio.clip_mix_props(clip_id);
                    match edge {
                        purloom_ui::views::ClipEdge::Start => {
                            props.fade_in_curve = curve.clamp(-1.0, 1.0);
                        }
                        purloom_ui::views::ClipEdge::End => {
                            props.fade_out_curve = curve.clamp(-1.0, 1.0);
                        }
                    }
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                AudioClipAction::SetGainDb { gain_db, .. } => {
                    let mut props = self.studio.clip_mix_props(clip_id);
                    props.gain_db = gain_db.clamp(CORE_CLIP_GAIN_MIN_DB, CORE_CLIP_GAIN_MAX_DB);
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                AudioClipAction::AddWarpMarker { tick } => {
                    let song_tick = Tick(tick.clamp(0, MAX_TIME));
                    let mut spec = self.studio.clip_warp_spec(clip_id);
                    if spec.pins.iter().any(|p| p.song_tick == song_tick) {
                        continue;
                    }
                    let pos = spec.pins.partition_point(|p| p.song_tick < song_tick);
                    let source_frame = match (
                        pos.checked_sub(1).and_then(|i| spec.pins.get(i)),
                        spec.pins.get(pos),
                    ) {
                        (Some(left), Some(right)) => {
                            if right.source_frame <= left.source_frame + 1
                                || right.song_tick.0 <= left.song_tick.0
                            {
                                continue;
                            }
                            let frac = (song_tick.0 - left.song_tick.0) as f64
                                / (right.song_tick.0 - left.song_tick.0) as f64;
                            let est = left.source_frame as f64
                                + (right.source_frame - left.source_frame) as f64 * frac;
                            (est.round() as u64)
                                .clamp(left.source_frame + 1, right.source_frame - 1)
                        }
                        (Some(left), None) => {
                            let delta_ticks = (song_tick.0 - left.song_tick.0).max(1) as u64;
                            left.source_frame
                                .saturating_add(delta_ticks.saturating_mul(25))
                        }
                        (None, Some(right)) => {
                            let est = (song_tick.0.max(0) as u64).saturating_mul(25);
                            est.min(right.source_frame.saturating_sub(1))
                        }
                        (None, None) => (song_tick.0.max(0) as u64).saturating_mul(25),
                    };
                    if source_frame > MAX_TIME as u64 {
                        continue;
                    }
                    spec.pins.insert(
                        pos,
                        WarpPin {
                            source_frame,
                            song_tick,
                            locked: false,
                        },
                    );
                    let applied = self.studio.set_clip_warp_spec(clip_id, Some(spec));
                    self.workspace_ui
                        .audio
                        .set_selected_warp_marker(Some(pos as u64 + 1));
                    self.after(applied);
                }
                AudioClipAction::MoveWarpMarker {
                    id, tick, phase, ..
                } => {
                    if phase == DragPhase::Cancel {
                        continue;
                    }
                    let Some(idx) = id.checked_sub(1).map(|i| i as usize) else {
                        continue;
                    };
                    let mut spec = self.studio.clip_warp_spec(clip_id);
                    if idx >= spec.pins.len() {
                        continue;
                    }
                    let low = idx
                        .checked_sub(1)
                        .and_then(|i| spec.pins.get(i))
                        .map_or(0, |p| p.song_tick.0 + 1);
                    let high = spec
                        .pins
                        .get(idx + 1)
                        .map_or(MAX_TIME, |p| p.song_tick.0 - 1);
                    if low > high {
                        continue;
                    }
                    let clamped = (tick.round() as i64).clamp(low, high);
                    spec.pins[idx].song_tick = Tick(clamped);
                    let applied = self.studio.set_clip_warp_spec(clip_id, Some(spec));
                    self.after(applied);
                }
                AudioClipAction::DeleteWarpMarker { id } => {
                    let Some(idx) = id.checked_sub(1).map(|i| i as usize) else {
                        continue;
                    };
                    let mut spec = self.studio.clip_warp_spec(clip_id);
                    if idx >= spec.pins.len() {
                        continue;
                    }
                    spec.pins.remove(idx);
                    if self.workspace_ui.audio.selected_warp_marker() == Some(id) {
                        self.workspace_ui.audio.set_selected_warp_marker(None);
                    }
                    let next = (!spec.is_default()).then_some(spec);
                    let applied = self.studio.set_clip_warp_spec(clip_id, next);
                    self.after(applied);
                }
                AudioClipAction::SelectWarpMarker(marker) => {
                    self.workspace_ui.audio.set_selected_warp_marker(marker);
                    self.frame_state.touched += 1;
                }
                AudioClipAction::SetStretchAlgorithm(algo) => {
                    let mut spec = self.studio.clip_warp_spec(clip_id);
                    spec.mode = to_core_stretch(algo);
                    let next = (!spec.is_default()).then_some(spec);
                    let applied = self.studio.set_clip_warp_spec(clip_id, next);
                    self.after(applied);
                }
                AudioClipAction::ToggleReverse => {
                    let mut props = self.studio.clip_mix_props(clip_id);
                    props.reverse = !props.reverse;
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                AudioClipAction::SetPitchSemitones { semitones, .. } => {
                    let mut props = self.studio.clip_mix_props(clip_id);
                    props.pitch_semitones =
                        semitones.clamp(CLIP_PITCH_MIN_SEMITONES, CLIP_PITCH_MAX_SEMITONES);
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                AudioClipAction::SliceTransientsToMidi => {
                    self.slice_transients_for_clip(clip_id);
                }
            }
        }
    }
}
