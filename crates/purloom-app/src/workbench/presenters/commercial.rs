use std::path::Path;

use purloom_core::{
    Addr, ClipId, ClipMixProps, Command, Device, DeviceId, End, LaneId, LauncherClip, LauncherSlot,
    LoopRange, ModuleKind, NoteExpression, NoteId, ParamKey, Project,
    SegmentCurve as CoreSegmentCurve, SurfaceControlDef, SurfaceDef,
    SurfaceWidgetKind as CoreSurfaceWidgetKind, Target, Tick, TrackId, WarpPin, WarpStretchMode,
    CLIP_GAIN_MAX_DB as CORE_CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB as CORE_CLIP_GAIN_MIN_DB,
    CLIP_PITCH_MAX_SEMITONES, CLIP_PITCH_MIN_SEMITONES, MAX_TIME, NOTE_GAIN_MAX_DB,
    NOTE_GAIN_MIN_DB, NOTE_PITCH_BEND_MAX_CENTS, NOTE_PITCH_BEND_MIN_CENTS,
};
use purloom_gfx::{Color, Command as GfxCommand, Rect};
use purloom_ui::layout::{inset, split_left, split_right, split_top};
use purloom_ui::theme::{
    RADIUS_CONTROL, RADIUS_MARK, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13, TEXT_18, TRACK_MASTER,
};
use purloom_ui::views::{
    docked_arrangement_layout, ArrangementAction, ArrangementLayout, ArrangementOutput,
    ArrangementState, ArrangementView, AudioClipAction, AudioClipView, AudioState, AutoInsertKind,
    AutoLatch, AutomationAction, AutomationOverrideState, AutomationState, BrowserAction,
    BrowserRow, CellSpan, ChainOwner, ChannelStripView, ChromeAction, ClipFade, ClipViewV2,
    CompileStateView, ControlPhase, CrumbView, CueStripView, CurvedAutomationAction,
    CurvedPointView, DeviceAction, DeviceCardView, DeviceKey, DeviceKindView, DeviceMode,
    DeviceRackAction, DeviceRackView, DockAction, DockedArrangementAction, DockedArrangementOutput,
    DockedArrangementView, DockedLauncherAction, DockedLauncherView, DockedTrackInfo,
    DragChordMode, DragPhase, EngineInfoView, ExposeTrayItem, ExprLaneKind, ExprPoint,
    ExprSegShape, FadeView, FooterAction, FooterExtensionSlot, FooterView, GhostNoteLook,
    GraphAction, GraphAction2, GraphCompileSummaryView, GraphNodeKind, GraphView2, InsertSlotView,
    LatencyBadgeView, LaunchCellV2, LauncherAction, LauncherDockMode, MasterStripView,
    MeterTelemetry, MixerConsoleAction, MixerConsoleView, MixerDeviceKey, MixerTrackKey, ModAction,
    ModRate, ModRingView, ModRouteKey, ModRouteRef, ModScope, ModSourceKey, ModSourceSlot,
    ModulatorShape, MonitorMode, MonitorModeView, NavAction, NodeKey, NodeKind, NodeView2,
    NoteAction, NoteExprData, NoteLayer, NotesOutput, NotesState, NotesTool, NotesView, PageCrumb,
    PaneHeader, PaneHost, PaneId, PaneKind, ParamControlView, ParamKeyView, PeekCardState,
    PeekTarget, PendingKind, PendingLaunchView, PianoRollAction, PianoRollView, PinButton,
    PinGlyph, PlaybackOwner, PortDir, PortRef, PortView2, PreferencesTab, RangeBarAction,
    RangeSelection, RateView, RevChip, SceneColumn, SegmentCurve, ShareView, ShellAction,
    ShellChrome, ShellLayout, StackedAutomationView, StackedLaneView, StartAction, StereoWaveLook,
    StretchAlgorithm, StripKind, StripView, SuiteCrumb, SurfaceAction, SurfaceCellKey,
    SurfaceDesignerView, SurfaceSlot, SurfaceTelemetry, SurfaceWidgetKind, TelemetrySlot, Tone,
    TrackBands, TrackKey, TrackKindView, TrackPlaybackArbitration, TrackViewV2, VoiceAggregation,
    WarpMarker, WarpOverlay, WidthClass, WireKey, WireView2, DEFAULT_TRACK_HEIGHT,
};
use purloom_ui::{Align, ButtonKind, Modifiers, Ui, WidgetId};

use super::detail::{AutomationDock, DeviceDock, NoteDock, PreparedDocks};
use crate::editor::AppAction;
use crate::studio::{
    ArbitrationOwner, ArbitrationPending, AutoWeaveSurface, CommitTiming, GraphCompileSummary,
    MemberCommitAction, ModTelemetryBank, ProposalDiffSummary, ProposalId, RecordingActivity,
    ShareMode, Studio, TrackArbitrationSnapshot,
};
use crate::workbench::extension_host::{ExtensionHost, ExtensionPaneRender};
use crate::workbench::format::{folder_name, format_khz, visible_note};
use crate::workbench::graph::GraphModel;
use crate::workbench::names::{self, asset_name, display_text, track_color};
use crate::workbench::nav::{CommercialV2State, Page, Tab};
use crate::workbench::{audio, devices, launcher, menus, mixer, notes, record, Workbench};

const COMMERCIAL_ROOT: WidgetId = WidgetId::new("workbench.commercial.v2");
const SWITCHER_ROOT: WidgetId = COMMERCIAL_ROOT.child(1);
const DETAIL_BAR_ROOT: WidgetId = COMMERCIAL_ROOT.child(2);
const INSPECTOR_ROOT: WidgetId = COMMERCIAL_ROOT.child(3);
const LIBRARY_ROOT: WidgetId = COMMERCIAL_ROOT.child(4);
const START_ROOT: WidgetId = COMMERCIAL_ROOT.child(5);
const LAUNCHER_FULL_ROOT: WidgetId = COMMERCIAL_ROOT.child(6);
const PROPOSAL_BAR_ROOT: WidgetId = COMMERCIAL_ROOT.child(7);
const PROPOSAL_PANE_ROOT: WidgetId = COMMERCIAL_ROOT.child(8);
const EXTENSION_PANE_ROOT: WidgetId = COMMERCIAL_ROOT.child(9);

fn to_ui_stretch(mode: WarpStretchMode) -> StretchAlgorithm {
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

fn to_ui_widget_kind(kind: CoreSurfaceWidgetKind) -> SurfaceWidgetKind {
    match kind {
        CoreSurfaceWidgetKind::Knob => SurfaceWidgetKind::Knob,
        CoreSurfaceWidgetKind::BipolarKnob => SurfaceWidgetKind::BipolarKnob,
        CoreSurfaceWidgetKind::VerticalFader => SurfaceWidgetKind::VerticalFader,
        CoreSurfaceWidgetKind::Toggle => SurfaceWidgetKind::Toggle,
        CoreSurfaceWidgetKind::SteppedSelector => SurfaceWidgetKind::SteppedSelector,
        CoreSurfaceWidgetKind::XyPad => SurfaceWidgetKind::XyPad { y_param: None },
        CoreSurfaceWidgetKind::Meter => SurfaceWidgetKind::Meter,
        CoreSurfaceWidgetKind::Label => SurfaceWidgetKind::Label,
        CoreSurfaceWidgetKind::Divider => SurfaceWidgetKind::Divider,
    }
}

fn to_core_widget_kind(kind: SurfaceWidgetKind) -> CoreSurfaceWidgetKind {
    match kind {
        SurfaceWidgetKind::Knob => CoreSurfaceWidgetKind::Knob,
        SurfaceWidgetKind::BipolarKnob => CoreSurfaceWidgetKind::BipolarKnob,
        SurfaceWidgetKind::VerticalFader => CoreSurfaceWidgetKind::VerticalFader,
        SurfaceWidgetKind::Toggle => CoreSurfaceWidgetKind::Toggle,
        SurfaceWidgetKind::SteppedSelector => CoreSurfaceWidgetKind::SteppedSelector,
        SurfaceWidgetKind::XyPad { .. } => CoreSurfaceWidgetKind::XyPad,
        SurfaceWidgetKind::Meter => CoreSurfaceWidgetKind::Meter,
        SurfaceWidgetKind::Label => CoreSurfaceWidgetKind::Label,
        SurfaceWidgetKind::Divider => CoreSurfaceWidgetKind::Divider,
    }
}

fn share_view_for_clip(studio: &Studio, clip: ClipId) -> (ShareView, Option<Color>) {
    match studio.clip_share_mode(clip) {
        ShareMode::Independent => (ShareView::Independent, None),
        ShareMode::Linked(pool_id) => {
            let members = studio.clip_pool_members(pool_id);
            let count = members.len().clamp(1, usize::from(u16::MAX)) as u16;
            let index = members
                .iter()
                .position(|&m| m == clip)
                .map_or(1, |pos| (pos + 1).min(usize::from(u16::MAX)) as u16);
            (
                ShareView::Linked {
                    pool: pool_id.0,
                    index,
                    count,
                },
                Some(track_color(TrackId(pool_id.0))),
            )
        }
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

const MIN_SCENES: u32 = 6;
const SWITCHER_HEIGHT: f32 = 28.0;
const DETAIL_BAR_HEIGHT: f32 = 24.0;
const MOD_TELEMETRY_SLOT_TAG: u64 = 0x4D4F_4400_0000_0000;
const MOD_TELEMETRY_SLOT_MASK: u64 = 0xFFFF_FF00_0000_0000;

fn mod_telemetry_slot_id(wire_id: u64) -> u64 {
    MOD_TELEMETRY_SLOT_TAG | (wire_id & !MOD_TELEMETRY_SLOT_MASK)
}

const TRACK_COLOR_LABELS: [&str; 8] = [
    "Blue", "Olive", "Amber", "Copper", "Violet", "Teal", "Green", "Rose",
];

fn track_color_label(track: TrackId) -> &'static str {
    TRACK_COLOR_LABELS[(track.0 % TRACK_COLOR_LABELS.len() as u64) as usize]
}

fn arbitration_from_snapshot(snapshot: &TrackArbitrationSnapshot) -> TrackPlaybackArbitration {
    let owner = match snapshot.owner {
        ArbitrationOwner::Arranger => PlaybackOwner::Arranger,
        ArbitrationOwner::Launcher { scene } => PlaybackOwner::Launcher { scene },
        ArbitrationOwner::Stopped => PlaybackOwner::Stopped,
    };
    let pending = snapshot.pending.map(|pending| {
        let kind = match pending {
            ArbitrationPending::Launch { scene } => PendingKind::Launch { scene },
            ArbitrationPending::Stop => PendingKind::Stop,
            ArbitrationPending::ReturnToArranger => PendingKind::ReturnToArranger,
        };
        PendingLaunchView::new(kind, 0.35, None)
    });
    TrackPlaybackArbitration {
        owner,
        pending,
        overridden: snapshot.overridden,
    }
}

fn launcher_clip_name(project: &Project, clip: &LauncherClip) -> (String, bool, i64) {
    match clip {
        LauncherClip::Audio(audio) => {
            let name = project
                .assets()
                .get(&audio.asset)
                .map_or_else(|| "Audio".to_owned(), |asset| asset_name(&asset.rel_path));
            (name, false, 0)
        }
        LauncherClip::Notes(notes) => ("Notes".to_owned(), true, notes.length.0),
    }
}

fn build_docked_tracks(
    workbench: &Workbench,
    arrangement: &ArrangementView,
    compile_summary: Option<&GraphCompileSummary>,
) -> Vec<TrackViewV2> {
    let project = workbench.studio.project();
    let armed = workbench.studio.armed_midi_track();
    let report = workbench.studio.launcher_arbitration_report();
    let sample_rate = compile_summary
        .map(|s| s.sample_rate.max(1))
        .unwrap_or_else(|| project.preferred_sample_rate().max(1));
    project
        .tracks()
        .iter()
        .enumerate()
        .map(|(row, track)| {
            let legacy = arrangement.tracks.get(row);
            let is_instrument = notes::has_instrument(project, track.id);
            let arbitration = report
                .track(track.id)
                .map(arbitration_from_snapshot)
                .unwrap_or_default();
            let height = workbench
                .nav
                .commercial
                .track_heights
                .get(&track.id)
                .copied()
                .unwrap_or(DEFAULT_TRACK_HEIGHT);
            let folded = workbench.nav.commercial.folded_groups.contains(&track.id);
            let color = track_color(track.id);
            let latency = compile_summary
                .and_then(|summary| summary.tracks.iter().find(|t| t.track == track.id))
                .and_then(|ts| {
                    let samples = ts.total_path_latency_frames.max(ts.declared_latency_frames);
                    (samples > 0 || ts.pdc_compensation_frames > 0).then(|| LatencyBadgeView {
                        samples,
                        ms: samples as f32 * 1000.0 / sample_rate as f32,
                        compensated: ts.pdc_compensation_frames > 0,
                        constrained: ts.error_count > 0,
                        worst_contributor: None,
                    })
                });
            TrackViewV2 {
                key: TrackKey(track.id.0),
                name: names::track_name(&track.name),
                color,
                color_label: track_color_label(track.id).to_owned(),
                selected: legacy.is_some_and(|t| t.selected),
                mute: track.mix.mute,
                solo: track.mix.solo,
                arm: armed == Some(track.id),
                monitor: MonitorModeView::Off,
                gain: track.mix.gain,
                pan: track.mix.pan,
                kind: if is_instrument {
                    TrackKindView::Instrument
                } else {
                    TrackKindView::Audio
                },
                group_depth: 0,
                folded,
                height,
                lanes: Vec::new(),
                latency,
                arbitration,
                meter_db: workbench.feedback.tracks.levels(track.id),
            }
        })
        .collect()
}

fn build_docked_clips(
    workbench: &Workbench,
    arrangement: &ArrangementView,
    tracks: &[TrackViewV2],
) -> Vec<ClipViewV2> {
    arrangement
        .clips
        .iter()
        .filter_map(|clip| {
            let track = tracks.get(clip.track)?;
            let clip_id = ClipId(clip.id);
            let mix = workbench.studio.clip_mix_props(clip_id);
            let (share, pool_color) = share_view_for_clip(&workbench.studio, clip_id);
            let mut v2 = ClipViewV2::from_legacy(clip, track.key, track.color, &track.color_label);
            v2.gain_db = mix.gain_db;
            v2.fade_in = FadeView::new(mix.fade_in_ticks.0, mix.fade_in_curve);
            v2.fade_out = FadeView::new(mix.fade_out_ticks.0, mix.fade_out_curve);
            v2.loop_len = mix
                .loop_length_ticks
                .map(|t| t.0)
                .filter(|_| mix.loop_enabled);
            v2.share = share;
            v2.pool_color = pool_color;
            Some(v2)
        })
        .collect()
}

fn build_scene_columns(studio: &Studio, tracks: &[TrackViewV2]) -> Vec<SceneColumn> {
    let project = studio.project();
    let max_scene = project
        .launcher_slots()
        .keys()
        .map(|slot| slot.scene.saturating_add(1))
        .max()
        .unwrap_or(0)
        .max(MIN_SCENES);

    (0..max_scene)
        .map(|scene| {
            let cells = tracks
                .iter()
                .map(|track| {
                    let slot = LauncherSlot {
                        track: TrackId(track.key.0),
                        scene,
                    };
                    let cell = project.launcher_slots().get(&slot).map(|clip| {
                        let (name, is_notes, length_ticks) = launcher_clip_name(project, clip);
                        let state = track
                            .arbitration
                            .cell_state_for_scene(scene, true, track.arm, false);
                        let (share, _) = share_view_for_clip(studio, clip.id());
                        LaunchCellV2 {
                            clip_id: clip.id().0,
                            name,
                            color: track.color,
                            color_label: track.color_label.clone(),
                            notes: is_notes,
                            state,
                            share,
                            length_ticks,
                            progress: if matches!(
                                state,
                                purloom_ui::views::CellVisualState::QueuedPlay
                                    | purloom_ui::views::CellVisualState::QueuedStop
                            ) {
                                0.35
                            } else {
                                0.0
                            },
                        }
                    });
                    (track.key.0, cell)
                })
                .collect();
            SceneColumn::new(scene, format!("Scene {}", scene + 1), cells)
        })
        .collect()
}

fn build_mixer_strips_v2(workbench: &Workbench) -> Vec<ChannelStripView> {
    let project = workbench.studio.project();
    let selected = &workbench.studio.editor().selection().tracks;
    let legacy = mixer::strips(&workbench.studio, selected, &workbench.feedback.tracks);
    project
        .tracks()
        .iter()
        .zip(legacy.iter())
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
                .with_inserts(inserts);
            channel.color_label = Some(track_color_label(track.id).to_owned());
            if let Some(levels) = strip.level_db {
                channel = channel.with_meter(MeterTelemetry::peak(levels));
            }
            channel
        })
        .collect()
}

fn compile_summary_for_device(
    workbench: &Workbench,
    device_id: DeviceId,
    compile_summary: Option<&GraphCompileSummary>,
) -> GraphCompileSummaryView {
    let base_rev = workbench.studio.revision();
    let sample_rate = compile_summary
        .map(|s| s.sample_rate)
        .unwrap_or_else(|| workbench.studio.project().preferred_sample_rate());
    let total_latency_frames = compile_summary.map_or(0, |s| s.total_pdc_latency_frames);
    let mut diagnostics: Vec<String> = compile_summary
        .map(|s| {
            s.diagnostics
                .iter()
                .take(4)
                .map(|diag| format!("{:?}", diag.kind))
                .collect()
        })
        .unwrap_or_default();

    if let Some(err) = workbench.nav.commercial.graph_errors.get(&device_id) {
        diagnostics.insert(0, err.clone());
        return GraphCompileSummaryView {
            state: CompileStateView::Failed,
            editing_rev: base_rev,
            playing_rev: base_rev,
            total_latency_frames,
            sample_rate,
            diagnostics,
        };
    }

    if let Some(stage) = workbench.nav.commercial.graph_stages.get(&device_id) {
        let playing_rev = stage.playing_revision();
        let pending =
            stage.staged_commands().len() as u64 + u64::from(stage.staged_surface().is_some());
        let editing_rev = playing_rev + pending;
        if stage.is_stale(base_rev) {
            diagnostics.insert(
                0,
                format!("Stale graph stage: expected rev {playing_rev}, live rev {base_rev}"),
            );
            return GraphCompileSummaryView {
                state: CompileStateView::Failed,
                editing_rev,
                playing_rev,
                total_latency_frames,
                sample_rate,
                diagnostics,
            };
        }
        let state = if pending > 0 {
            diagnostics.insert(
                0,
                format!("{pending} staged change(s) pending NextBar swap"),
            );
            CompileStateView::Compiled
        } else if compile_summary.is_some_and(|s| s.has_errors) {
            CompileStateView::Failed
        } else {
            CompileStateView::Playing
        };
        return GraphCompileSummaryView {
            state,
            editing_rev,
            playing_rev,
            total_latency_frames,
            sample_rate,
            diagnostics,
        };
    }

    if let Some(swap_tick) = workbench.nav.commercial.last_swap_tick.get(&device_id) {
        diagnostics.push(format!("Last NextBar swap tick {swap_tick}"));
    }
    let state = if compile_summary.is_some_and(|s| s.has_errors) {
        CompileStateView::Failed
    } else if compile_summary.is_some_and(|s| s.live_compiling) {
        CompileStateView::Compiled
    } else {
        CompileStateView::Playing
    };
    GraphCompileSummaryView {
        state,
        editing_rev: base_rev,
        playing_rev: base_rev,
        total_latency_frames,
        sample_rate,
        diagnostics,
    }
}

fn build_device_cards(
    workbench: &Workbench,
    track: TrackId,
    mod_bank: &ModTelemetryBank,
    mod_accent: Color,
    compile_summary: Option<&GraphCompileSummary>,
) -> (Vec<DeviceCardView>, Vec<ModSourceSlot>) {
    let project = workbench.studio.project();
    let Some(found) = project.tracks().iter().find(|t| t.id == track) else {
        return (Vec::new(), Vec::new());
    };
    let active_idx = workbench
        .detail
        .devices
        .active_index(project, track)
        .unwrap_or_default();

    let mut modulators: Vec<ModSourceSlot> = Vec::new();
    let cards = found
        .devices
        .iter()
        .enumerate()
        .map(|(idx, device)| {
            let device_mod_entries: Vec<_> = mod_bank
                .entries
                .iter()
                .filter(|entry| entry.track == track && entry.owner_device == device.id)
                .collect();
            let controls: Vec<ParamControlView> = devices::control_addrs(&workbench.studio, device)
                .into_iter()
                .enumerate()
                .map(|(ctrl_idx, (addr, label))| {
                    let view = match addr.as_ref() {
                        Some(addr) => devices::control_view(&workbench.studio, addr, &label),
                        None => purloom_ui::views::ControlView {
                            label: display_text(&label),
                            value: 0.0,
                            default: 0.0,
                            display: String::new(),
                            bipolar: false,
                            available: false,
                        },
                    };
                    let key_id = addr.as_ref().map_or(ctrl_idx as u64 + 1, |a| {
                        a.device.0.wrapping_mul(1024).wrapping_add(ctrl_idx as u64)
                    });
                    let mut matched: Vec<_> = device_mod_entries
                        .iter()
                        .copied()
                        .filter(|entry| {
                            addr.as_ref().is_some_and(|a| {
                                entry.target_device == Some(a.device)
                                    && (entry.target_port == a.key.as_str()
                                        || entry.target_port.is_empty())
                            })
                        })
                        .collect();
                    if matched.is_empty() {
                        matched = device_mod_entries
                            .iter()
                            .copied()
                            .filter(|entry| {
                                addr.as_ref()
                                    .is_some_and(|a| entry.target_device == Some(a.device))
                            })
                            .collect();
                    }
                    if matched.is_empty() && ctrl_idx == 0 && !device_mod_entries.is_empty() {
                        matched.push(device_mod_entries[0]);
                    }
                    let routes: Vec<ModRingView> = matched
                        .iter()
                        .map(|entry| {
                            let src_raw = entry.source_device.map_or(entry.wire_id.0, |d| d.0);
                            let mut ring = ModRingView::new(
                                ModRouteKey(entry.wire_id.0),
                                ModSourceKey(src_raw),
                                mod_accent,
                                entry.depth,
                            );
                            ring.enabled = entry.active;
                            ring
                        })
                        .collect();
                    let primary = matched.first().copied();
                    let live_effective = primary.and_then(|entry| {
                        entry
                            .live_value
                            .filter(|v| v.is_finite())
                            .map(|live| (view.value + live * entry.depth).clamp(0.0, 1.0))
                    });
                    let telemetry_slot =
                        primary.map(|entry| TelemetrySlot(mod_telemetry_slot_id(entry.wire_id.0)));
                    ParamControlView {
                        key: ParamKeyView(key_id),
                        label: view.label,
                        value: view.value,
                        default: view.default,
                        display: view.display,
                        bipolar: view.bipolar,
                        available: view.available,
                        routes,
                        live_effective,
                        telemetry_slot,
                        automation: AutoLatch::None,
                    }
                })
                .collect();

            for entry in &device_mod_entries {
                let fallback_target = entry.target_device.map_or(entry.wire_id.0, |d| d.0);
                let target_param = controls
                    .iter()
                    .find(|c| {
                        c.routes
                            .iter()
                            .any(|r| r.route == ModRouteKey(entry.wire_id.0))
                    })
                    .map_or(ParamKeyView(fallback_target), |c| c.key);
                let route_ref = ModRouteRef {
                    route: ModRouteKey(entry.wire_id.0),
                    target: target_param,
                    depth: entry.depth,
                    bipolar: false,
                    enabled: entry.active,
                };
                let src_raw = entry.source_device.map_or(entry.wire_id.0, |d| d.0);
                let src_key = ModSourceKey(src_raw);
                if let Some(existing) = modulators.iter_mut().find(|m| m.key == src_key) {
                    existing.routes.push(route_ref);
                } else {
                    let live = entry
                        .live_value
                        .filter(|v| v.is_finite())
                        .map(|v| v.clamp(0.0, 1.0));
                    modulators.push(ModSourceSlot {
                        key: src_key,
                        name: format!("Mod {src_raw}"),
                        detail: entry.source_port.clone(),
                        shape: ModulatorShape::Sine,
                        color: mod_accent,
                        scope: ModScope::Global,
                        rate: ModRate::ControlBlock,
                        aggregation: VoiceAggregation::MeanContributing,
                        enabled: entry.active,
                        live_output: live,
                        telemetry_slot: Some(TelemetrySlot(mod_telemetry_slot_id(entry.wire_id.0))),
                        routes: vec![route_ref],
                    });
                }
            }

            let presets = device
                .inner
                .as_ref()
                .map(|suite| {
                    suite
                        .presets
                        .iter()
                        .map(|preset| display_text(&preset.name))
                        .collect()
                })
                .unwrap_or_default();
            let dev_summary = compile_summary_for_device(workbench, device.id, compile_summary);
            DeviceCardView {
                key: DeviceKey(device.id.0),
                name: devices::device_name(device),
                kind: if device.inner.is_some() {
                    DeviceKindView::Suite
                } else {
                    DeviceKindView::Builtin
                },
                enabled: device.enabled,
                selected: idx == active_idx,
                collapsed: workbench
                    .nav
                    .commercial
                    .collapsed_devices
                    .contains(&device.id),
                can_edit: device.inner.is_some(),
                width: WidthClass::Standard,
                mode: workbench.detail.devices.mode,
                controls,
                latency: None,
                rev: Some(RevChip {
                    editing_rev: dev_summary.editing_rev,
                    playing_rev: dev_summary.playing_rev,
                    state: dev_summary.state,
                }),
                presets,
            }
        })
        .collect();
    (cards, modulators)
}

struct OwnedGraphV2 {
    epoch: u64,
    device: DeviceKey,
    crumbs: Vec<SuiteCrumb>,
    nodes: Vec<NodeView2>,
    wires: Vec<WireView2>,
    summary: GraphCompileSummaryView,
}

fn build_graph_v2(
    workbench: &Workbench,
    dock: &DeviceDock,
    active_device: Option<DeviceId>,
    compile_summary: Option<&GraphCompileSummary>,
) -> Option<OwnedGraphV2> {
    let staged_model = active_device.and_then(|dev_id| {
        let stage = workbench.nav.commercial.graph_stages.get(&dev_id)?;
        if stage.is_stale(workbench.studio.revision()) {
            return None;
        }
        let owner = stage.editing_scratch().device(dev_id)?;
        GraphModel::build(
            &workbench.studio,
            owner,
            &workbench.detail.devices.selection,
            workbench.detail.devices.session,
        )
    });
    let model = staged_model.as_ref().or(dock.shown.graph.as_ref())?;
    let device_id = active_device.unwrap_or(DeviceId(1));
    let device = DeviceKey(device_id.0);
    let cycle_cut_nodes: &[DeviceId] = compile_summary
        .map(|s| s.cycle_cut_nodes.as_slice())
        .unwrap_or(&[]);
    let nodes: Vec<NodeView2> = model
        .nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| {
            let kind = match node.kind {
                NodeKind::Source => GraphNodeKind::Source,
                NodeKind::Sink => GraphNodeKind::Sink,
                NodeKind::Suite => GraphNodeKind::Suite,
                NodeKind::Module => GraphNodeKind::Module,
            };
            let is_cycle_cut = model
                .node_at(idx)
                .is_some_and(|nid| cycle_cut_nodes.contains(&nid));
            let inputs = node
                .inputs
                .iter()
                .enumerate()
                .map(|(p_idx, port)| PortView2 {
                    port: p_idx as u32,
                    label: port.label.clone(),
                    dir: PortDir::Input,
                    signal: port.signal,
                    rate: RateView::AudioRate,
                    poly: false,
                    connected_count: model.wires.iter().filter(|w| w.to == (idx, p_idx)).count()
                        as u16,
                    max_inputs: Some(1),
                })
                .collect();
            let outputs = node
                .outputs
                .iter()
                .enumerate()
                .map(|(p_idx, port)| PortView2 {
                    port: p_idx as u32,
                    label: port.label.clone(),
                    dir: PortDir::Output,
                    signal: port.signal,
                    rate: RateView::AudioRate,
                    poly: false,
                    connected_count: model
                        .wires
                        .iter()
                        .filter(|w| w.from == (idx, p_idx))
                        .count() as u16,
                    max_inputs: None,
                })
                .collect();
            NodeView2 {
                key: NodeKey(idx as u64 + 1),
                name: node.name.clone(),
                detail: node.detail.clone(),
                kind,
                column: node.column,
                inputs,
                outputs,
                selected: node.selected,
                enabled: true,
                position: node.position,
                audio_rate: true,
                sample_and_hold: false,
                latency: None,
                cycle_cut: is_cycle_cut,
                cycle_cut_samples: None,
                diagnostic: None,
            }
        })
        .collect();
    let wires: Vec<WireView2> = model
        .wires
        .iter()
        .enumerate()
        .map(|(idx, wire)| WireView2 {
            key: WireKey(idx as u64 + 1),
            from: PortRef {
                node: NodeKey(wire.from.0 as u64 + 1),
                port: wire.from.1 as u32,
            },
            to: PortRef {
                node: NodeKey(wire.to.0 as u64 + 1),
                port: wire.to.1 as u32,
            },
            signal: wire.signal,
            rate: RateView::AudioRate,
            amount: wire.amount,
            bipolar: wire.amount < 0.0,
            selected: wire.selected,
            conversion: None,
        })
        .collect();
    let summary = compile_summary_for_device(workbench, device_id, compile_summary);
    Some(OwnedGraphV2 {
        epoch: model.epoch,
        device,
        crumbs: vec![SuiteCrumb {
            device,
            label: if dock.shown.name.is_empty() {
                "Suite Graph".to_owned()
            } else {
                dock.shown.name.clone()
            },
        }],
        nodes,
        wires,
        summary,
    })
}

struct OwnedSurfaceV2 {
    epoch: u64,
    columns: u16,
    rows: u16,
    editable: bool,
    has_panel: bool,
    slots: Vec<SurfaceSlot>,
    tray: Vec<ExposeTrayItem>,
    slot_addrs: Vec<Option<Addr>>,
    tray_params: Vec<(ParamKey, String)>,
}

fn resolve_device_param_addr(device: &Device, param: &ParamKey) -> Option<Addr> {
    if let Some(suite) = device.inner.as_deref() {
        if let Some(exposed) = suite.exposed.iter().find(|e| &e.key == param) {
            return Some(Addr {
                device: exposed.node,
                key: exposed.target.clone(),
            });
        }
    }
    Some(Addr {
        device: device.id,
        key: param.clone(),
    })
}

fn collect_device_param_candidates(
    studio: &Studio,
    device: &Device,
) -> Vec<(ParamKey, Addr, String, bool)> {
    if let Some(suite) = device.inner.as_deref() {
        return suite
            .exposed
            .iter()
            .map(|exposed| {
                let addr = Addr {
                    device: exposed.node,
                    key: exposed.target.clone(),
                };
                let label = display_text(&exposed.name);
                let ctrl = devices::control_view(studio, &addr, &label);
                (exposed.key.clone(), addr, label, ctrl.bipolar)
            })
            .collect();
    }
    let Some(module) = studio.graph_module(device.kind.as_str(), device.module_version) else {
        return Vec::new();
    };
    module
        .params
        .definitions()
        .iter()
        .filter_map(|def| {
            let key = ParamKey::new(def.id().as_str()).ok()?;
            let addr = Addr {
                device: device.id,
                key: key.clone(),
            };
            let label = def.name().to_owned();
            let ctrl = devices::control_view(studio, &addr, &label);
            Some((key, addr, label, ctrl.bipolar))
        })
        .collect()
}

fn build_surface_v2(
    workbench: &Workbench,
    dock: &DeviceDock,
    active_device: Option<DeviceId>,
) -> OwnedSurfaceV2 {
    let edits = workbench.studio.revision();
    let staged_project = active_device.and_then(|dev_id| {
        workbench
            .nav
            .commercial
            .graph_stages
            .get(&dev_id)
            .filter(|s| !s.is_stale(edits))
            .map(|s| s.editing_scratch())
    });
    let project = staged_project.unwrap_or_else(|| workbench.studio.project());

    if let Some(dev_id) = active_device {
        if let (Some(surface_def), Some(device)) =
            (project.device_surface(dev_id), project.device(dev_id))
        {
            let candidates = collect_device_param_candidates(&workbench.studio, device);
            let mut placed_keys: Vec<ParamKey> = Vec::new();
            let mut slot_addrs: Vec<Option<Addr>> = Vec::with_capacity(surface_def.controls.len());
            let slots: Vec<SurfaceSlot> = surface_def
                .controls
                .iter()
                .enumerate()
                .map(|(idx, ctrl_def)| {
                    let addr = ctrl_def.target_param.as_ref().and_then(|key| {
                        placed_keys.push(key.clone());
                        resolve_device_param_addr(device, key)
                    });
                    let ctrl = addr
                        .as_ref()
                        .map(|a| devices::control_view(&workbench.studio, a, &ctrl_def.label));
                    let target_text = ctrl_def
                        .target_param
                        .as_ref()
                        .map_or_else(|| ctrl_def.kind.label_fallback(), |k| k.as_str().to_owned());
                    slot_addrs.push(addr);
                    SurfaceSlot {
                        key: SurfaceCellKey(idx as u64 + 1),
                        param: ctrl_def
                            .target_param
                            .as_ref()
                            .map(|_| ParamKeyView(idx as u64 + 1)),
                        label: ctrl_def.label.clone(),
                        target: target_text,
                        available: ctrl.as_ref().is_none_or(|c| c.available),
                        kind: to_ui_widget_kind(ctrl_def.kind),
                        span: CellSpan::new(
                            ctrl_def.col,
                            ctrl_def.row,
                            ctrl_def.col_span,
                            ctrl_def.row_span,
                        ),
                        telemetry: SurfaceTelemetry {
                            base: ctrl.as_ref().map_or(0.5, |c| c.value),
                            default: ctrl.as_ref().map_or(0.5, |c| c.default),
                            display: ctrl
                                .as_ref()
                                .map_or_else(|| ctrl_def.label.clone(), |c| c.display.clone()),
                            ..SurfaceTelemetry::default()
                        },
                    }
                })
                .collect();

            let mut tray_params = Vec::new();
            let mut tray = Vec::new();
            for (key, _addr, label, bipolar) in candidates {
                if placed_keys.contains(&key) {
                    continue;
                }
                let tray_idx = tray_params.len();
                tray_params.push((key.clone(), label.clone()));
                tray.push(ExposeTrayItem {
                    param: ParamKeyView(10_000 + tray_idx as u64),
                    label,
                    target: key.as_str().to_owned(),
                    suggested_kind: if bipolar {
                        SurfaceWidgetKind::BipolarKnob
                    } else {
                        SurfaceWidgetKind::Knob
                    },
                    bipolar,
                });
            }

            return OwnedSurfaceV2 {
                epoch: edits,
                columns: surface_def.columns.max(1),
                rows: surface_def.rows.max(1),
                editable: true,
                has_panel: true,
                slots,
                tray,
                slot_addrs,
                tray_params,
            };
        }
    }

    let Some(layout) = dock.shown.layout.as_ref() else {
        return OwnedSurfaceV2 {
            epoch: edits,
            columns: 4,
            rows: 3,
            editable: active_device.is_some(),
            has_panel: false,
            slots: Vec::new(),
            tray: Vec::new(),
            slot_addrs: Vec::new(),
            tray_params: Vec::new(),
        };
    };
    let columns = layout.columns.max(4);
    let slots: Vec<SurfaceSlot> = layout
        .slots
        .iter()
        .enumerate()
        .map(|(idx, slot)| {
            let (col, row) = slot
                .cell
                .unwrap_or(((idx as u16) % columns, (idx as u16) / columns));
            let ctrl = dock.shown.controls.get(idx);
            SurfaceSlot {
                key: SurfaceCellKey(idx as u64 + 1),
                param: Some(ParamKeyView(idx as u64 + 1)),
                label: slot.label.clone(),
                target: slot.target.clone(),
                available: slot.available,
                kind: if ctrl.is_some_and(|c| c.bipolar) {
                    SurfaceWidgetKind::BipolarKnob
                } else {
                    SurfaceWidgetKind::Knob
                },
                span: CellSpan::new(col, row, 1, 1),
                telemetry: SurfaceTelemetry {
                    base: ctrl.map_or(0.5, |c| c.value),
                    default: ctrl.map_or(0.5, |c| c.default),
                    display: ctrl.map_or_else(String::new, |c| c.display.clone()),
                    ..SurfaceTelemetry::default()
                },
            }
        })
        .collect();
    let tray: Vec<ExposeTrayItem> = layout
        .spare
        .iter()
        .enumerate()
        .map(|(idx, spare)| ExposeTrayItem {
            param: ParamKeyView(10_000 + idx as u64),
            label: spare.label.clone(),
            target: spare.target.clone(),
            suggested_kind: SurfaceWidgetKind::Knob,
            bipolar: false,
        })
        .collect();
    let max_row = slots.iter().map(|s| s.span.bottom_row()).max().unwrap_or(2);
    OwnedSurfaceV2 {
        epoch: edits,
        columns,
        rows: max_row.max(3),
        editable: layout.editable || active_device.is_some(),
        has_panel: layout.has_panel,
        slots,
        tray,
        slot_addrs: Vec::new(),
        tray_params: Vec::new(),
    }
}

trait SurfaceWidgetFallbackLabel {
    fn label_fallback(self) -> String;
}

impl SurfaceWidgetFallbackLabel for CoreSurfaceWidgetKind {
    fn label_fallback(self) -> String {
        match self {
            Self::Meter => "meter".to_owned(),
            Self::Label => "label".to_owned(),
            Self::Divider => "divider".to_owned(),
            _ => String::new(),
        }
    }
}

struct OwnedPianoData {
    sorted_looks: Vec<purloom_ui::views::NoteLook>,
    max_duration: i64,
    layers: Vec<NoteLayer>,
    ghosts: Vec<GhostNoteLook>,
    exprs: Vec<NoteExprData>,
}

fn build_piano_data(workbench: &Workbench, active_clip: ClipId, dock: &NoteDock) -> OwnedPianoData {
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
        let visible = !workbench.nav.commercial.hidden_note_layers.contains(&id.0);
        let locked = if is_active {
            workbench.nav.commercial.locked_note_layers.contains(&id.0)
        } else {
            !workbench.nav.commercial.locked_note_layers.contains(&id.0)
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

struct OwnedStackedLane {
    id: u64,
    target: Option<Target>,
    lane_core_id: Option<LaneId>,
    is_primary: bool,
    name: String,
    color: Color,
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

fn build_stacked_lanes(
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
        .commercial
        .collapsed_auto_lanes
        .contains(&lane_id);
    let override_state = if workbench
        .nav
        .commercial
        .bypassed_auto_lanes
        .contains(&lane_id)
    {
        AutomationOverrideState::Bypassed
    } else {
        AutomationOverrideState::Active
    };
    let mut lanes = Vec::new();
    if dock.shown.lane {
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
        let matching_entry = track_targets.iter().find(|e| e.name == target_view.name);
        let core_lane_id = matching_entry.and_then(|e| e.lanes.first().copied());
        let extra_id = core_lane_id.map(|l| l.0).unwrap_or_else(|| {
            track.map_or(100 + idx as u64, |t| {
                t.0.wrapping_mul(64).wrapping_add(10 + idx as u64)
            })
        });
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
                .commercial
                .collapsed_auto_lanes
                .contains(&extra_id),
            override_state: if workbench
                .nav
                .commercial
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

struct InspectorSnapshot {
    heading: String,
    subtitle: String,
    lines: Vec<(String, String)>,
    track: Option<(usize, TrackId, bool, bool, bool)>,
}

fn build_inspector_snapshot(workbench: &Workbench, open: bool) -> InspectorSnapshot {
    if !open {
        return InspectorSnapshot {
            heading: "Inspector".to_owned(),
            subtitle: "No project open".to_owned(),
            lines: Vec::new(),
            track: None,
        };
    }
    let project = workbench.studio.project();
    let armed = workbench.studio.armed_midi_track();
    if let Some(clip_id) = workbench.single_selected_clip() {
        if let Some(clip) = project.note_clip(clip_id) {
            return InspectorSnapshot {
                heading: format!("Note Clip #{}", clip_id.0),
                subtitle: format!("{} notes", clip.notes().len()),
                lines: vec![
                    ("Start".to_owned(), format!("{} ticks", clip.start.0)),
                    ("Length".to_owned(), format!("{} ticks", clip.length.0)),
                ],
                track: None,
            };
        }
        if let Some(clip) = project.clips().get(&clip_id) {
            let name = project.assets().get(&clip.asset).map_or_else(
                || format!("Clip #{}", clip_id.0),
                |a| asset_name(&a.rel_path),
            );
            return InspectorSnapshot {
                heading: name,
                subtitle: "Audio Clip".to_owned(),
                lines: vec![
                    ("Start".to_owned(), format!("{} ticks", clip.start.0)),
                    ("Frames".to_owned(), format!("{}", clip.source_frames)),
                ],
                track: None,
            };
        }
    }
    if let Some(track_id) = workbench.current_track() {
        if let Some((row, track)) = project
            .tracks()
            .iter()
            .enumerate()
            .find(|(_, t)| t.id == track_id)
        {
            return InspectorSnapshot {
                heading: names::track_name(&track.name),
                subtitle: if notes::has_instrument(project, track.id) {
                    "Instrument Track".to_owned()
                } else {
                    "Audio Track".to_owned()
                },
                lines: vec![
                    ("Gain".to_owned(), format!("{:.0}%", track.mix.gain * 100.0)),
                    ("Pan".to_owned(), format!("{:+.2}", track.mix.pan)),
                    ("Devices".to_owned(), format!("{}", track.devices.len())),
                    ("Color".to_owned(), track_color_label(track.id).to_owned()),
                ],
                track: Some((
                    row,
                    track.id,
                    track.mix.mute,
                    track.mix.solo,
                    armed == Some(track.id),
                )),
            };
        }
    }
    InspectorSnapshot {
        heading: folder_name(workbench.studio.folder().unwrap_or(Path::new(""))),
        subtitle: format!("{} tracks", project.tracks().len()),
        lines: vec![
            (
                "Audio Clips".to_owned(),
                format!("{}", project.clips().len()),
            ),
            (
                "Note Clips".to_owned(),
                format!("{}", project.note_clips().len()),
            ),
        ],
        track: None,
    }
}

struct OwnedAudioDetail {
    has_audio_clip: bool,
    mix: ClipMixProps,
    warp_markers: Vec<WarpMarker>,
    stretch_algorithm: StretchAlgorithm,
    detected_bpm: Option<f32>,
}

struct OwnedProposalSummary {
    id: ProposalId,
    diff: ProposalDiffSummary,
    stale: bool,
}

enum ProposalUiAction {
    Select(ProposalId),
    Audition(ProposalId),
    Accept(ProposalId),
    Discard(ProposalId),
}

#[derive(Default)]
struct CommercialActions {
    docked_arrangement: Vec<DockedArrangementAction>,
    docked_launcher: Vec<DockedLauncherAction>,
    mixer_console: Vec<MixerConsoleAction>,
    device_rack: Vec<DeviceRackAction>,
    graph_v2: Vec<GraphAction2>,
    surface: Vec<SurfaceAction>,
    piano_roll: Vec<PianoRollAction>,
    stacked_automation: Vec<CurvedAutomationAction>,
    audio_clip: Vec<AudioClipAction>,
    shell_actions: Vec<ShellAction>,
    proposals: Vec<ProposalUiAction>,
    extension_actions: Vec<String>,
    open_preferences: bool,
    toggle_launcher_dock: bool,
    select_device_mode: Option<DeviceMode>,
    expand_detail: bool,
    arrangement_output: Option<ArrangementOutput>,
    notes_output: Option<NotesOutput>,
}

struct CommercialPaneHost<'a> {
    open: bool,
    dock_clip: Option<ClipId>,
    active_tab: Option<Tab>,
    device_mode: DeviceMode,
    full: bool,
    primary_key: &'static str,
    opening: Option<&'a str>,
    arrangement_legacy: &'a ArrangementView,
    tracks_v2: &'a [TrackViewV2],
    clips_v2: &'a [ClipViewV2],
    scenes: &'a [SceneColumn],
    launcher_hint: Option<&'a str>,
    mixer_strips: &'a [ChannelStripView],
    cue_strip: &'a CueStripView,
    master_strip: &'a MasterStripView,
    prepared_docks: &'a PreparedDocks,
    audio_preview: &'a audio::Preview,
    audio_detail: Option<&'a OwnedAudioDetail>,
    tool_keys: &'a [Option<&'a str>],
    device_cards: &'a [DeviceCardView],
    device_modulators: &'a [ModSourceSlot],
    device_owner: ChainOwner,
    device_epoch: u64,
    graph_v2: Option<&'a OwnedGraphV2>,
    surface_v2: &'a OwnedSurfaceV2,
    piano_data: Option<&'a OwnedPianoData>,
    stacked_lanes: &'a [OwnedStackedLane],
    pending_proposals: &'a [OwnedProposalSummary],
    extension_host: &'a ExtensionHost,
    inspector: &'a InspectorSnapshot,
    browser_rows: &'a [BrowserRow],
    browser_target: &'a str,
    browser_can_insert: bool,
    peeks_meta: &'a [(u64, String, String)],
    note_tools: purloom_ui::views::NotesTools,
    note_viewport: purloom_ui::timeline::Viewport,
    auto_viewport: purloom_ui::timeline::Viewport,
    arrangement_state: &'a mut ArrangementState,
    commercial: &'a mut CommercialV2State,
    notes_state: &'a mut NotesState,
    audio_state: &'a mut AudioState,
    automation_state: &'a mut AutomationState,
    actions: CommercialActions,
}

impl CommercialPaneHost<'_> {
    fn draw_page_switcher(&mut self, ui: &mut Ui, rect: Rect, active_crumb: &PageCrumb) {
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        ui.scene().push(GfxCommand::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        let inner = inset(rect, SPACE_2, 2.0);
        let mut cursor = inner;
        let pages = [
            (
                0usize,
                "Arrange",
                72.0_f32,
                matches!(
                    active_crumb,
                    PageCrumb::Arrangement | PageCrumb::ContainerClip(_)
                ),
                "Arrangement + Docked Clip Launcher",
            ),
            (
                1usize,
                "Mixer",
                62.0_f32,
                matches!(active_crumb, PageCrumb::Mixer),
                "Commercial Dual-Density Mixer Console",
            ),
            (
                2usize,
                "Launcher",
                80.0_f32,
                matches!(active_crumb, PageCrumb::LauncherFull),
                "Full-Page Scene = Column Clip Launcher",
            ),
        ];
        for (idx, label, width_wanted, active, tip) in pages {
            let w = width_wanted.min(cursor.width);
            if w < 24.0 {
                break;
            }
            let (slot, rest) = split_left(cursor, w);
            let kind = if active {
                ButtonKind::Selected
            } else {
                ButtonKind::Plain
            };
            let reply = ui.action_button(
                SWITCHER_ROOT.child(10 + idx as u64),
                slot,
                label,
                kind,
                true,
            );
            if reply.hovered {
                ui.hint(tip);
            }
            if reply.clicked {
                self.actions.shell_actions.push(ShellAction::Pages(
                    purloom_ui::views::PagesAction::Page(idx),
                ));
            }
            let (_, after) = split_left(rest, SPACE_1);
            cursor = after;
        }
        if matches!(
            active_crumb,
            PageCrumb::Arrangement | PageCrumb::ContainerClip(_)
        ) && cursor.width >= 92.0
        {
            let dock_on = self.arrangement_state.launcher().mode != LauncherDockMode::Hidden;
            let (slot, rest) = split_left(cursor, 88.0);
            let kind = if dock_on {
                ButtonKind::Selected
            } else {
                ButtonKind::Plain
            };
            let reply = ui.action_button(SWITCHER_ROOT.child(30), slot, "Clips Dock", kind, true);
            if reply.hovered {
                ui.hint("Toggle Docked Scene = Column Clip Launcher beside Arranger");
            }
            if reply.clicked {
                self.actions.toggle_launcher_dock = true;
            }
            let (_, after) = split_left(rest, SPACE_2);
            cursor = after;
        }

        // Right-aligned Detail tabs + Preferences button
        let mut right = cursor;
        if right.width >= 60.0 {
            let (slot, rest) = split_right(right, 56.0);
            let reply = ui.action_button(
                SWITCHER_ROOT.child(40),
                slot,
                "Prefs",
                ButtonKind::Plain,
                true,
            );
            if reply.hovered {
                ui.hint("Open Preferences & Themes");
            }
            if reply.clicked {
                self.actions.open_preferences = true;
            }
            right = Rect::new(rest.x, rest.y, (rest.width - SPACE_2).max(0.0), rest.height);
        }
        let details = [
            (
                2usize,
                "Auto",
                56.0_f32,
                self.active_tab == Some(Tab::Automation),
                "Toggle Stacked Curved Automation Editor",
            ),
            (
                1usize,
                "Devices",
                76.0_f32,
                self.active_tab == Some(Tab::Devices),
                "Toggle Device Rack / Modular Graph / Surface Designer",
            ),
            (
                0usize,
                "Clip",
                54.0_f32,
                self.active_tab == Some(Tab::Clip),
                "Toggle Piano Roll / Audio Clip Editor",
            ),
        ];
        for (idx, label, w, active, tip) in details {
            if right.width < w {
                break;
            }
            let (slot, rest) = split_right(right, w);
            let kind = if active {
                ButtonKind::Selected
            } else {
                ButtonKind::Plain
            };
            let reply = ui.action_button(
                SWITCHER_ROOT.child(50 + idx as u64),
                slot,
                label,
                kind,
                true,
            );
            if reply.hovered {
                ui.hint(tip);
            }
            if reply.clicked {
                self.actions.shell_actions.push(ShellAction::Pages(
                    purloom_ui::views::PagesAction::Detail(idx),
                ));
            }
            right = Rect::new(rest.x, rest.y, (rest.width - SPACE_1).max(0.0), rest.height);
        }
    }

    fn draw_start_screen(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_canvas,
        });
        let card_w = 420.0_f32.min((rect.width - 32.0).max(160.0));
        let card_h = 180.0_f32.min((rect.height - 32.0).max(120.0));
        let card = Rect::new(
            (rect.center().x - card_w * 0.5).round(),
            (rect.center().y - card_h * 0.5).round(),
            card_w,
            card_h,
        );
        ui.scene().push(GfxCommand::Rect {
            rect: card,
            radius: RADIUS_PANEL,
            color: p.surface_panel,
        });
        ui.scene().push(GfxCommand::Outline {
            rect: card,
            radius: RADIUS_PANEL,
            width: 1.0,
            color: p.border_subtle,
        });
        let inner = inset(card, SPACE_3, SPACE_3);
        let (title_r, rest) = split_top(inner, 32.0);
        ui.label(
            title_r,
            "Purloom Studio",
            TEXT_18.medium(),
            p.text_primary,
            Align::Center,
        );
        let subtitle = self.opening.map_or_else(
            || {
                format!(
                    "Create or open a project ({}+N / {}+O)",
                    self.primary_key, self.primary_key
                )
            },
            |name| format!("Opening {name}..."),
        );
        let (sub_r, rest) = split_top(rest, 28.0);
        ui.label(sub_r, &subtitle, TEXT_12, p.text_secondary, Align::Center);
        let btn_y = (rest.center().y - 16.0).round();
        let btn_w = 136.0;
        let total_w = btn_w * 2.0 + SPACE_2;
        let x0 = (rest.center().x - total_w * 0.5).round();
        let new_r = Rect::new(x0, btn_y, btn_w, 32.0);
        let open_r = Rect::new(x0 + btn_w + SPACE_2, btn_y, btn_w, 32.0);
        if ui
            .action_button(
                START_ROOT.child(1),
                new_r,
                "New Project",
                ButtonKind::Primary,
                self.opening.is_none(),
            )
            .clicked
        {
            self.actions
                .shell_actions
                .push(ShellAction::Start(StartAction::New));
        }
        if ui
            .action_button(
                START_ROOT.child(2),
                open_r,
                "Open Project",
                ButtonKind::Plain,
                self.opening.is_none(),
            )
            .clicked
        {
            self.actions
                .shell_actions
                .push(ShellAction::Start(StartAction::Open));
        }
    }

    fn active_proposal(&self) -> Option<&OwnedProposalSummary> {
        self.commercial
            .active_proposal_id
            .and_then(|id| self.pending_proposals.iter().find(|p| p.id == id))
            .or_else(|| self.pending_proposals.first())
    }

    fn draw_proposal_bar(&mut self, ui: &mut Ui, rect: Rect) {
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
            .commercial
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

    fn draw_proposal_review_pane(&mut self, ui: &mut Ui, rect: Rect) {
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
            .commercial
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

    fn draw_extension_pane(&mut self, ui: &mut Ui, ext_pane_id: u32, rect: Rect) {
        let Some(render): Option<ExtensionPaneRender> =
            self.extension_host.render_pane_summary(ext_pane_id)
        else {
            return;
        };
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        let mut inner = inset(rect, SPACE_2, SPACE_2);
        let (title_r, rest) = split_top(inner, 20.0);
        inner = rest;
        ui.label(
            title_r,
            &render.title,
            TEXT_12.medium(),
            p.text_primary,
            Align::Start,
        );
        if !render.subtitle.is_empty() {
            let (sub_r, rest) = split_top(inner, 16.0);
            inner = rest;
            ui.label(
                sub_r,
                &render.subtitle,
                TEXT_11,
                p.text_secondary,
                Align::Start,
            );
        }
        for line in &render.lines {
            let (line_r, rest) = split_top(inner, 16.0);
            inner = rest;
            ui.label(line_r, line, TEXT_11, p.text_primary, Align::Start);
        }
        if let (Some(action_id), Some(action_label)) =
            (render.action_id.as_deref(), render.action_label.as_deref())
        {
            let (btn_r, _) = split_top(inner, 24.0);
            let (btn_r, _) = split_left(btn_r, 140.0_f32.min(btn_r.width));
            if ui
                .action_button(
                    EXTENSION_PANE_ROOT.child(u64::from(ext_pane_id) + 1),
                    btn_r,
                    action_label,
                    ButtonKind::Primary,
                    true,
                )
                .clicked
            {
                self.actions.extension_actions.push(action_id.to_owned());
            }
        }
    }

    fn draw_arrangement_page(&mut self, ui: &mut Ui, rect: Rect) {
        let arrange_rect = if self.pending_proposals.is_empty() {
            rect
        } else {
            let (bar, rest) = split_top(rect, 30.0);
            self.draw_proposal_bar(ui, bar);
            rest
        };
        let highlighted_pool = self.dock_clip.and_then(|cid| {
            self.clips_v2
                .iter()
                .find(|c| c.id == cid.0)
                .and_then(|c| c.share.pool_id())
        });
        let docked_view = DockedArrangementView {
            tracks: self.tracks_v2,
            clips: self.clips_v2,
            scenes: self.scenes,
            viewport: self.arrangement_legacy.viewport,
            meters: &self.arrangement_legacy.meters,
            grid_step: self.arrangement_legacy.grid_step,
            playhead: self.arrangement_legacy.playhead,
            play_start: self.arrangement_legacy.play_start,
            loop_range: self.arrangement_legacy.loop_range,
            loop_enabled: self.arrangement_legacy.loop_enabled,
            content_ticks: self.arrangement_legacy.content_ticks,
            range_selection: self.commercial.range_selection.clone(),
            highlighted_pool,
            show_toolbar: true,
            header_width: ui.theme().layout.track_header_width,
            hint: self.launcher_hint,
        };
        let out: DockedArrangementOutput =
            ui.arrangement_docked(arrange_rect, &docked_view, self.arrangement_state);
        if let Some(prop) = self.active_proposal() {
            let p = ui.theme().palette;
            let badge_label = format!(
                "GHOST +{} -{}",
                prop.diff.notes_added, prop.diff.notes_removed
            );
            for &(clip_id, clip_rect) in &out.clip_rects {
                if prop.diff.clips_touched.iter().any(|cid| cid.0 == clip_id) {
                    ui.scene().push(GfxCommand::Rect {
                        rect: clip_rect,
                        radius: RADIUS_MARK,
                        color: p.accent_modulation.with_alpha(0.18),
                    });
                    let tag_w = 78.0_f32.min(clip_rect.width);
                    if tag_w >= 28.0 && clip_rect.height >= 16.0 {
                        let tag = Rect::new(
                            clip_rect.right() - tag_w - 2.0,
                            clip_rect.y + 2.0,
                            tag_w,
                            14.0,
                        );
                        ui.scene().push(GfxCommand::Rect {
                            rect: tag,
                            radius: RADIUS_MARK,
                            color: p.accent_modulation,
                        });
                        ui.label(tag, &badge_label, TEXT_10, p.surface_canvas, Align::Center);
                    }
                }
            }
        }
        self.actions.docked_arrangement.extend(out.actions);
        let headers = out
            .header_rects
            .iter()
            .filter_map(|(key, hrect)| {
                let row = self.tracks_v2.iter().position(|t| t.key == *key)?;
                Some((row, *hrect))
            })
            .collect();
        let layout = ArrangementLayout {
            corner: out.layout.corner,
            ruler: out.layout.ruler,
            loop_bar: out.layout.loop_bar,
            headers: out.layout.headers,
            rows: out.layout.rows,
            vbar: out.layout.vbar,
            hbar: out.layout.hbar,
        };
        self.actions.arrangement_output = Some(ArrangementOutput {
            actions: Vec::new(),
            clips: out.clip_rects,
            opened: Vec::new(),
            headers,
            overlaps: 0,
            layout,
        });
    }

    fn draw_mixer_page(&mut self, ui: &mut Ui, rect: Rect) {
        let console_view = MixerConsoleView::new(self.mixer_strips, self.master_strip)
            .with_cue(self.cue_strip)
            .with_toolbar(true);
        let moves = ui.mixer_console_page(rect, &console_view, &mut self.commercial.mixer);
        self.actions.mixer_console.extend(moves);
    }

    fn draw_launcher_full_page(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_canvas,
        });
        let raw_bands: Vec<_> = self
            .tracks_v2
            .iter()
            .map(TrackViewV2::to_track_band)
            .collect();
        let bands = TrackBands::from_hierarchy(&raw_bands);
        let docked_tracks: Vec<DockedTrackInfo> = self
            .tracks_v2
            .iter()
            .map(TrackViewV2::to_docked_track_info)
            .collect();
        let header_w = 180.0_f32.min((rect.width * 0.25).floor());
        let (track_col, grid_col) = split_left(rect, header_w);
        let (col_head, col_rows) = split_top(track_col, 38.0);
        let (grid_head, grid_rest) = split_top(grid_col, 38.0);
        let (grid_hbar, grid_rows) = purloom_ui::layout::split_bottom(grid_rest, 12.0);
        ui.scene().push(GfxCommand::Rect {
            rect: col_head,
            radius: 0.0,
            color: p.surface_panel,
        });
        ui.label(
            inset(col_head, SPACE_2, 0.0),
            "Tracks",
            TEXT_12.medium(),
            p.text_secondary,
            Align::Start,
        );
        ui.scene().push(GfxCommand::Rect {
            rect: col_rows,
            radius: 0.0,
            color: p.surface_panel,
        });
        let scroll_y = self.arrangement_state.scroll_rows().round();
        ui.push_clip(col_rows);
        for (idx, track) in self.tracks_v2.iter().enumerate() {
            let band_r = bands.band_rect(idx, col_rows.x, col_rows.width, scroll_y, col_rows.y);
            if band_r.bottom() < col_rows.y || band_r.y > col_rows.bottom() {
                continue;
            }
            ui.scene().push(GfxCommand::Rect {
                rect: Rect::new(band_r.x, band_r.y, 4.0, band_r.height),
                radius: 0.0,
                color: track.color,
            });
            ui.label(
                inset(
                    Rect::new(
                        band_r.x + 8.0,
                        band_r.y,
                        (band_r.width - 12.0).max(0.0),
                        band_r.height,
                    ),
                    0.0,
                    2.0,
                ),
                &track.name,
                TEXT_12,
                p.text_primary,
                Align::Start,
            );
            ui.scene().push(GfxCommand::Rect {
                rect: Rect::new(band_r.x, band_r.bottom() - 1.0, band_r.width, 1.0),
                radius: 0.0,
                color: p.border_subtle,
            });
        }
        ui.pop_clip();
        let launcher_view = DockedLauncherView {
            tracks: &docked_tracks,
            scenes: self.scenes,
            bands: &bands,
            vertical_offset: scroll_y,
            header_height: grid_head.height,
            highlighted_pool: None,
            hint: self.launcher_hint,
        };
        let out = ui.docked_launcher(
            grid_head,
            grid_rows,
            Some(grid_hbar),
            &launcher_view,
            self.arrangement_state.launcher_mut(),
        );
        let _ = LAUNCHER_FULL_ROOT;
        self.actions.docked_launcher.extend(out.actions);
    }

    fn draw_detail_editor(&mut self, ui: &mut Ui, rect: Rect) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let p = ui.theme().palette;
        let (bar, body) = split_top(rect, DETAIL_BAR_HEIGHT);
        ui.scene().push(GfxCommand::Rect {
            rect: bar,
            radius: 0.0,
            color: p.surface_panel,
        });
        ui.scene().push(GfxCommand::Rect {
            rect: Rect::new(bar.x, bar.bottom() - 1.0, bar.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        let inner = inset(bar, SPACE_2, 2.0);
        let (expand_slot, left_bar) = split_right(inner, 64.0);
        let expand_label = if self.full { "Dock" } else { "Expand" };
        let expand_reply = ui.action_button(
            DETAIL_BAR_ROOT.child(1),
            expand_slot,
            expand_label,
            ButtonKind::Plain,
            true,
        );
        if expand_reply.hovered {
            ui.hint("Toggle full-page detail editor");
        }
        if expand_reply.clicked {
            self.actions.expand_detail = true;
        }

        if self.active_tab == Some(Tab::Devices) {
            let mut cursor = left_bar;
            let modes = [
                (DeviceMode::Panel, "Rack", "Horizontal Device Rack"),
                (DeviceMode::Graph, "Graph", "Modular Signal Graph Editor v2"),
                (
                    DeviceMode::Layout,
                    "Surface",
                    "Declarative Surface Designer",
                ),
            ];
            for (idx, (mode, label, tip)) in modes.into_iter().enumerate() {
                let w = 68.0_f32.min(cursor.width);
                if w < 24.0 {
                    break;
                }
                let (slot, rest) = split_left(cursor, w);
                let kind = if self.device_mode == mode {
                    ButtonKind::Selected
                } else {
                    ButtonKind::Plain
                };
                let reply = ui.action_button(
                    DETAIL_BAR_ROOT.child(10 + idx as u64),
                    slot,
                    label,
                    kind,
                    true,
                );
                if reply.hovered {
                    ui.hint(tip);
                }
                if reply.clicked {
                    self.actions.select_device_mode = Some(mode);
                }
                let (_, after) = split_left(rest, SPACE_1);
                cursor = after;
            }
        } else {
            let label = match self.active_tab {
                Some(Tab::Clip) if self.prepared_docks.note.is_some() => "Piano Roll",
                Some(Tab::Clip) if self.prepared_docks.audio.is_some() => "Audio Clip Editor",
                Some(Tab::Automation) => "Stacked Curved Automation",
                _ => "Detail",
            };
            ui.label(
                left_bar,
                label,
                TEXT_12.medium(),
                p.text_primary,
                Align::Start,
            );
        }

        match self.active_tab {
            Some(Tab::Clip) => {
                if let (Some(note_dock), Some(piano_data)) =
                    (self.prepared_docks.note.as_ref(), self.piano_data)
                {
                    let base = NotesView {
                        notes: &piano_data.sorted_looks,
                        clip: note_dock.clip,
                        viewport: self.note_viewport,
                        content_ticks: note_dock.content,
                        meters: &note_dock.meters,
                        grid_step: note_dock.step,
                        playhead: note_dock.playhead,
                        color: note_dock.color,
                        hint: note_dock.hint,
                        tools: self.note_tools,
                        tool_keys: self.tool_keys,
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
                        follow_selection: self.commercial.piano_follow_selection,
                        expressions: &piano_data.exprs,
                        supported_expr_lanes,
                        scale: self.commercial.piano_scale,
                        fold: self.commercial.piano_fold,
                    };
                    let out = ui.piano_roll(body, &view, self.notes_state);
                    self.actions.piano_roll.extend(out.actions);
                    self.actions.notes_output = Some(NotesOutput {
                        actions: Vec::new(),
                        layout: out.layout,
                        notes: out.notes,
                        tools_strip: out.tools_strip,
                    });
                } else if let Some(audio_dock) = self.prepared_docks.audio.as_ref() {
                    let base = audio_dock.view(self.audio_preview);
                    let stereo_wave = StereoWaveLook::from_wave_look(base.wave);
                    let stereo_lead = StereoWaveLook::from_wave_look(base.lead);
                    let stereo_tail = StereoWaveLook::from_wave_look(base.tail);
                    let (
                        gain_db,
                        fade_in,
                        fade_out,
                        stretch_algorithm,
                        pitch_semitones,
                        reverse,
                        warp_overlay,
                    ) = if let Some(detail) = self.audio_detail {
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
                    let acts = ui.audio_clip_editor(body, &view, self.audio_state);
                    self.actions.audio_clip.extend(acts);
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
            Some(Tab::Devices) => match self.device_mode {
                DeviceMode::Panel => {
                    let color = self
                        .prepared_docks
                        .device
                        .as_ref()
                        .map_or(TRACK_MASTER, |d| d.color);
                    let rack_id = self
                        .prepared_docks
                        .device
                        .as_ref()
                        .map_or(WidgetId::new("devices.rack.v2"), |d| d.rack);
                    let empty = self
                        .prepared_docks
                        .device
                        .as_ref()
                        .and_then(|d| d.shown.empty.as_deref())
                        .or_else(|| {
                            self.device_cards
                                .is_empty()
                                .then_some("No devices on this track yet")
                        });
                    let view = DeviceRackView {
                        owner: &self.device_owner,
                        epoch: self.device_epoch,
                        color,
                        rack: rack_id,
                        cards: self.device_cards,
                        modulators: self.device_modulators,
                        insert_caret: None,
                        empty,
                    };
                    let rack_rect = inset(body, SPACE_1, 2.0);
                    let out = ui.device_rack(rack_rect, &view, &mut self.commercial.device_rack);
                    self.actions.device_rack.extend(out.actions);
                }
                DeviceMode::Graph => {
                    if let Some(graph) = self.graph_v2 {
                        let view = GraphView2 {
                            epoch: graph.epoch,
                            device: graph.device,
                            suite_path: &[],
                            crumbs: &graph.crumbs,
                            nodes: &graph.nodes,
                            wires: &graph.wires,
                            summary: Some(&graph.summary),
                        };
                        let out = ui.graph_editor_v2(body, &view, &mut self.commercial.graph);
                        self.actions.graph_v2.extend(out.actions);
                    } else {
                        ui.label(
                            body,
                            "Select a Suite device to open the modular Graph Editor",
                            TEXT_12,
                            p.text_muted,
                            Align::Center,
                        );
                    }
                }
                DeviceMode::Layout => {
                    let accent = self
                        .prepared_docks
                        .device
                        .as_ref()
                        .map_or(p.accent_selection, |d| d.color);
                    let view = SurfaceDesignerView {
                        epoch: self.surface_v2.epoch,
                        mode: self.commercial.surface_mode,
                        columns: self.surface_v2.columns,
                        rows: self.surface_v2.rows,
                        editable: self.surface_v2.editable,
                        has_panel: self.surface_v2.has_panel,
                        accent,
                        slots: &self.surface_v2.slots,
                        tray: &self.surface_v2.tray,
                    };
                    let out = ui.surface_designer(body, &view, &mut self.commercial.surface);
                    self.actions.surface.extend(out.actions);
                }
            },
            Some(Tab::Automation) => {
                if let Some(auto_dock) = self.prepared_docks.automation.as_ref() {
                    let lanes: Vec<StackedLaneView<'_>> = self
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
                            height: 112.0,
                            collapsed: lane.collapsed,
                            override_state: lane.override_state,
                        })
                        .collect();
                    let view = StackedAutomationView {
                        lanes: &lanes,
                        viewport: self.auto_viewport,
                        content_ticks: auto_dock.content,
                        meters: &auto_dock.meters,
                        grid_step: auto_dock.step,
                        playhead: self.arrangement_legacy.playhead,
                    };
                    let acts = ui.stacked_automation_editor(body, &view, self.automation_state);
                    self.actions.stacked_automation.extend(acts);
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
            None => {}
        }
    }

    fn draw_inspector_pane(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.theme().palette;
        let inner = inset(rect, SPACE_2, SPACE_2);
        let (title_r, rest) = split_top(inner, 22.0);
        ui.label(
            title_r,
            &self.inspector.heading,
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        let (sub_r, mut rest) = split_top(rest, 18.0);
        ui.label(
            sub_r,
            &self.inspector.subtitle,
            TEXT_11,
            p.text_secondary,
            Align::Start,
        );
        let (_, next) = split_top(rest, SPACE_2);
        rest = next;
        for (key, val) in &self.inspector.lines {
            if rest.height < 20.0 {
                break;
            }
            let (row, rem) = split_top(rest, 20.0);
            let (k_r, v_r) = split_left(row, (row.width * 0.48).floor());
            ui.label(k_r, key, TEXT_11, p.text_muted, Align::Start);
            ui.label(v_r, val, TEXT_11.mono(), p.text_primary, Align::End);
            rest = rem;
        }
        if let Some((row, _track_id, mute, solo, arm)) = self.inspector.track {
            let (_, rem) = split_top(rest, SPACE_2);
            if rem.height >= 26.0 {
                let (btn_row, _) = split_top(rem, 24.0);
                let w = ((btn_row.width - SPACE_1 * 2.0) / 3.0).floor().max(24.0);
                let mut cur = btn_row;
                for (i, (label, on, act)) in [
                    ("M", mute, ArrangementAction::ToggleMute { track: row }),
                    (
                        "S",
                        solo,
                        ArrangementAction::ToggleSolo {
                            track: row,
                            modifiers: Modifiers::default(),
                        },
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let (slot, next_r) = split_left(cur, w);
                    let kind = if on {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Plain
                    };
                    if ui
                        .action_button(INSPECTOR_ROOT.child(10 + i as u64), slot, label, kind, true)
                        .clicked
                    {
                        self.actions
                            .shell_actions
                            .push(ShellAction::Arrangement(act));
                    }
                    let (_, after) = split_left(next_r, SPACE_1);
                    cur = after;
                }
                let (arm_slot, _) = split_left(cur, w);
                let arm_kind = if arm {
                    ButtonKind::Selected
                } else {
                    ButtonKind::Plain
                };
                if ui
                    .action_button(INSPECTOR_ROOT.child(12), arm_slot, "Arm", arm_kind, true)
                    .clicked
                {
                    self.actions
                        .shell_actions
                        .push(ShellAction::Mixer(purloom_ui::views::MixerAction::Arm(row)));
                }
            }
        }
    }

    fn draw_library_pane(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.theme().palette;
        let inner = inset(rect, SPACE_2, SPACE_2);
        let (target_r, mut rest) = split_top(inner, 20.0);
        ui.label(
            target_r,
            self.browser_target,
            TEXT_11,
            p.text_secondary,
            Align::Start,
        );
        let (_, next) = split_top(rest, SPACE_1);
        rest = next;
        for (idx, row) in self.browser_rows.iter().enumerate() {
            if rest.height < 26.0 {
                break;
            }
            let (slot, rem) = split_top(rest, 24.0);
            let bg = if row.selected {
                p.surface_active
            } else {
                p.surface_raised
            };
            ui.scene().push(GfxCommand::Rect {
                rect: slot,
                radius: RADIUS_CONTROL,
                color: bg,
            });
            let (act_slot, label_slot) = split_right(slot, 48.0);
            let hit = ui.interact(LIBRARY_ROOT.child(100 + idx as u64), label_slot);
            if hit.clicked {
                self.actions
                    .shell_actions
                    .push(ShellAction::Browser(BrowserAction::Pick(idx)));
            }
            ui.label(
                inset(label_slot, SPACE_1, 0.0),
                &row.name,
                TEXT_11,
                p.text_primary,
                Align::Start,
            );
            if self.browser_can_insert
                && ui
                    .action_button(
                        LIBRARY_ROOT.child(500 + idx as u64),
                        act_slot,
                        "Add",
                        ButtonKind::Plain,
                        true,
                    )
                    .clicked
            {
                self.actions
                    .shell_actions
                    .push(ShellAction::Browser(BrowserAction::Insert(idx)));
            }
            let (_, after) = split_top(rem, SPACE_1);
            rest = after;
        }
    }
}

impl PaneHost for CommercialPaneHost<'_> {
    fn header(&self, pane: PaneId) -> PaneHeader<'_> {
        match pane.kind {
            PaneKind::Inspector => {
                if self.open {
                    PaneHeader::new("Inspector")
                } else {
                    PaneHeader::empty("Inspector")
                }
            }
            PaneKind::Library => {
                if self.open {
                    PaneHeader::new("Library")
                } else {
                    PaneHeader::empty("Library")
                }
            }
            PaneKind::Detail => {
                if self.open && !self.full && self.active_tab.is_some() {
                    let title = match self.active_tab {
                        Some(Tab::Clip) if self.prepared_docks.note.is_some() => "Piano Roll",
                        Some(Tab::Clip) => "Audio Clip",
                        Some(Tab::Devices) => match self.device_mode {
                            DeviceMode::Panel => "Device Rack",
                            DeviceMode::Graph => "Modular Graph",
                            DeviceMode::Layout => "Surface Designer",
                        },
                        Some(Tab::Automation) => "Automation",
                        None => "Detail",
                    };
                    PaneHeader::new(title)
                } else {
                    PaneHeader::empty("Detail")
                }
            }
            PaneKind::Assistant => {
                if self.pending_proposals.is_empty() {
                    PaneHeader::empty("Assistant")
                } else {
                    PaneHeader::new("Proposal Review")
                }
            }
            PaneKind::LauncherDetached => PaneHeader::empty("Launcher"),
            PaneKind::MixerDock => PaneHeader::empty("Mixer"),
            PaneKind::Peek(id) => {
                let title = self
                    .peeks_meta
                    .iter()
                    .find(|(pid, _, _)| *pid == id.0)
                    .map_or("Peek", |(_, t, _)| t.as_str());
                PaneHeader::new(title)
            }
            PaneKind::Extension(ext_pane_id) => self.extension_host.pane_header(ext_pane_id),
        }
    }

    fn crumb_view(&self, crumb: &PageCrumb) -> CrumbView<'_> {
        CrumbView::new(crumb.default_label())
    }

    fn peek_title(&self, card: &PeekCardState) -> &str {
        self.peeks_meta
            .iter()
            .find(|(id, _, _)| *id == card.id.0)
            .map_or_else(|| card.target.kind_label(), |(_, title, _)| title.as_str())
    }

    fn draw_pane(&mut self, ui: &mut Ui, pane: PaneId, rect: Rect) {
        match pane.kind {
            PaneKind::Inspector => self.draw_inspector_pane(ui, rect),
            PaneKind::Library => self.draw_library_pane(ui, rect),
            PaneKind::Detail => self.draw_detail_editor(ui, rect),
            PaneKind::Assistant => self.draw_proposal_review_pane(ui, rect),
            PaneKind::Extension(ext_pane_id) => self.draw_extension_pane(ui, ext_pane_id, rect),
            PaneKind::Peek(id) => {
                let summary = self
                    .peeks_meta
                    .iter()
                    .find(|(pid, _, _)| *pid == id.0)
                    .map_or("", |(_, _, s)| s.as_str());
                let palette = ui.theme().palette;
                ui.label(
                    inset(rect, SPACE_2, SPACE_2),
                    summary,
                    TEXT_12,
                    palette.text_secondary,
                    Align::Start,
                );
            }
            _ => {}
        }
    }

    fn draw_page(&mut self, ui: &mut Ui, crumb: &PageCrumb, rect: Rect) {
        if !self.open {
            self.draw_start_screen(ui, rect);
            return;
        }
        let (switcher, body) = split_top(rect, SWITCHER_HEIGHT);
        self.draw_page_switcher(ui, switcher, crumb);
        if self.full && self.active_tab.is_some() {
            self.draw_detail_editor(ui, body);
            return;
        }
        match crumb {
            PageCrumb::Arrangement | PageCrumb::ContainerClip(_) => {
                self.draw_arrangement_page(ui, body);
            }
            PageCrumb::Mixer => {
                self.draw_mixer_page(ui, body);
            }
            PageCrumb::LauncherFull => {
                self.draw_launcher_full_page(ui, body);
            }
            PageCrumb::ClipDetail(_) | PageCrumb::AudioClip(_) | PageCrumb::NoteClip(_) => {
                self.draw_detail_editor(ui, body);
            }
            PageCrumb::DeviceGraph { .. } => {
                self.draw_detail_editor(ui, body);
            }
        }
    }

    fn draw_peek(&mut self, ui: &mut Ui, card: &PeekCardState, rect: Rect) {
        let summary = self
            .peeks_meta
            .iter()
            .find(|(pid, _, _)| *pid == card.id.0)
            .map_or("", |(_, _, s)| s.as_str());
        let palette = ui.theme().palette;
        ui.label(
            inset(rect, SPACE_2, SPACE_2),
            summary,
            TEXT_12,
            palette.text_secondary,
            Align::Start,
        );
    }
}

pub(in crate::workbench) struct CommercialFrameOutput {
    pub(in crate::workbench) arrangement: Option<ArrangementOutput>,
    pub(in crate::workbench) notes: Option<NotesOutput>,
    pub(in crate::workbench) layout: ShellLayout,
    pub(in crate::workbench) button_tool: Option<NotesTool>,
}

impl Workbench {
    pub(in crate::workbench) fn paint_commercial_v2(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        dock_clip: Option<ClipId>,
        open: bool,
        width: f64,
        finishing_tool_change: bool,
    ) -> CommercialFrameOutput {
        self.sync_ui_theme(ui);
        self.sync_dock_from_flags();

        // Keep PageStack root synchronized with self.nav.page when not in a drill-down crumb.
        let desired_root = match self.nav.page {
            Page::Arrange => PageCrumb::Arrangement,
            Page::Mixer => PageCrumb::Mixer,
            Page::Launcher => PageCrumb::LauncherFull,
        };
        if self.nav.shell_nav.pages.current().is_root()
            && self.nav.shell_nav.pages.current() != &desired_root
        {
            self.nav.shell_nav.pages.push(desired_root);
        }

        let mac = cfg!(target_os = "macos");
        let key_texts: Vec<Option<String>> = NotesTool::ALL
            .into_iter()
            .map(|tool| menus::shortcut_text(&self.keymap, AppAction::SetNotesTool(tool), mac))
            .collect();
        let tool_keys: Vec<Option<&str>> = key_texts.iter().map(Option::as_deref).collect();
        let activity = self.studio.recording_activity();
        let record_elapsed = match activity {
            RecordingActivity::Active(status) => {
                record::elapsed_text(status.frames, status.sample_rate)
            }
            _ => String::new(),
        };
        let toggles = self.command_toggles();
        let menu_titles = menus::build(&self.studio, &self.keymap, toggles, mac);
        let project_name = if open {
            folder_name(self.studio.folder().unwrap_or(Path::new("")))
        } else {
            String::new()
        };

        let probe_dock = self.nav.shell_nav.dock.solve(
            Rect::new(
                area.x,
                area.y + 114.0,
                area.width,
                (area.height - 140.0).max(0.0),
            ),
            |pane| match pane.kind {
                PaneKind::Inspector => open && self.nav.inspector_open,
                PaneKind::Library => open && self.browser.open,
                PaneKind::Detail => open && !self.nav.full && self.nav.tab.is_some(),
                _ => false,
            },
            self.nav.shell_nav.edit_layout,
        );
        let approx_layout = ShellLayout {
            strip: Rect::new(area.x, area.y, area.width, 30.0),
            transport: Rect::new(area.x, area.y + 30.0, area.width, 52.0),
            pages: Rect::new(area.x, area.y + 82.0, area.width, 32.0),
            inspector: probe_dock
                .pane_kind_rect(PaneKind::Inspector)
                .unwrap_or_default(),
            browser: probe_dock
                .pane_kind_rect(PaneKind::Library)
                .unwrap_or_default(),
            page: probe_dock.center,
            dock: probe_dock
                .pane_kind_rect(PaneKind::Detail)
                .unwrap_or_default(),
            status: Rect::new(area.x, area.bottom() - 26.0, area.width, 26.0),
        };
        let full = open && self.nav.tab.is_some() && self.nav.full;

        let docked_rows_w = f64::from(
            docked_arrangement_layout(
                Rect::new(
                    probe_dock.center.x,
                    probe_dock.center.y + SWITCHER_HEIGHT,
                    probe_dock.center.width,
                    (probe_dock.center.height - SWITCHER_HEIGHT).max(0.0),
                ),
                ui.theme().layout.track_header_width,
                self.view.state.launcher().mode,
                self.view.state.launcher().dock_width,
            )
            .rows
            .width
            .max(1.0),
        );
        let arrange_width = if docked_rows_w > 1.0 {
            docked_rows_w
        } else {
            width
        };

        let prepared_docks = self.prepare_docks(dock_clip, &approx_layout, full);
        let arrangement_legacy = self.build_arrangement_view(arrange_width);
        let audio_preview = self.audio_preview(&arrangement_legacy);
        let texts = self.transport_texts(&arrangement_legacy);
        let jobs = self.studio.jobs();
        let busy = self.busy_text(jobs);
        let audio_info = self.audio_text();
        let note = visible_note(
            self.feedback.current_note(self.frame_state.now),
            audio_info.as_ref(),
        );
        self.frame_state.noted_until = note.and(self.feedback.note_deadline());
        let primary_key = if mac { "Cmd" } else { "Ctrl" };
        let opening = self.frame_state.opening.as_deref().filter(|_| jobs.opening);

        let current_gen = self.studio.generation();
        let current_rev = self.studio.revision();
        if open {
            let needs_refresh = !matches!(
                &self.nav.commercial.cached_compile_summary,
                Some((g, r, _)) if *g == current_gen && *r == current_rev
            );
            if needs_refresh {
                let summary = self.studio.graph_compile_summary();
                self.nav.commercial.cached_compile_summary =
                    Some((current_gen, current_rev, summary));
            }
        } else {
            self.nav.commercial.cached_compile_summary = None;
        }
        let compile_summary = self
            .nav
            .commercial
            .cached_compile_summary
            .as_ref()
            .and_then(|(_, _, res)| res.as_ref().ok());

        let tracks_v2 = build_docked_tracks(self, &arrangement_legacy, compile_summary);
        let clips_v2 = build_docked_clips(self, &arrangement_legacy, &tracks_v2);
        let scenes = build_scene_columns(&self.studio, &tracks_v2);
        let launcher_hint = self
            .studio
            .audio()
            .is_none()
            .then_some("Audio is not running, so clips cannot be launched.");

        let mixer_strips = build_mixer_strips_v2(self);
        let cue_strip = CueStripView::default()
            .with_gain(self.nav.commercial.cue_gain)
            .muted(self.nav.commercial.cue_mute);
        let mut master_strip = MasterStripView::default()
            .with_gain(self.nav.commercial.master_gain)
            .with_monitor_flags(
                self.nav.commercial.master_dim,
                self.nav.commercial.master_mono,
                self.nav.commercial.master_mute,
            )
            .with_cue(self.nav.commercial.cue_gain, self.nav.commercial.cue_mute);
        if let Some(levels) = self.master_meter_levels() {
            master_strip = master_strip.with_meter(MeterTelemetry::peak(levels));
        }

        let current_track = self.current_track();
        let active_device = current_track.and_then(|track| {
            self.detail
                .devices
                .active_device_id(self.studio.project(), track)
        });
        let mod_bank = self.studio.mod_telemetry_bank();
        let mod_accent = ui.theme().palette.accent_modulation;
        let (device_cards, device_modulators) = current_track
            .map(|track| build_device_cards(self, track, &mod_bank, mod_accent, compile_summary))
            .unwrap_or_default();
        let device_owner = ChainOwner::Track(current_track.map_or(0, |t| t.0));
        let device_epoch = self.studio.revision();
        let graph_v2 = prepared_docks
            .device
            .as_ref()
            .and_then(|dock| build_graph_v2(self, dock, active_device, compile_summary));
        let surface_v2 = prepared_docks
            .device
            .as_ref()
            .map(|dock| build_surface_v2(self, dock, active_device))
            .unwrap_or(OwnedSurfaceV2 {
                epoch: device_epoch,
                columns: 4,
                rows: 3,
                editable: active_device.is_some(),
                has_panel: false,
                slots: Vec::new(),
                tray: Vec::new(),
                slot_addrs: Vec::new(),
                tray_params: Vec::new(),
            });
        let piano_data = dock_clip
            .zip(prepared_docks.note.as_ref())
            .map(|(clip_id, dock)| build_piano_data(self, clip_id, dock));
        let stacked_lanes = prepared_docks
            .automation
            .as_ref()
            .map(|dock| build_stacked_lanes(self, dock, current_track))
            .unwrap_or_default();
        let audio_detail = dock_clip.map(|clip_id| {
            let mix = self.studio.clip_mix_props(clip_id);
            let warp_spec = self.studio.clip_warp_spec(clip_id);
            let selected_warp = self.shell.audio.selected_warp_marker();
            let warp_markers = warp_spec
                .pins
                .iter()
                .enumerate()
                .map(|(idx, pin)| {
                    let marker_id = idx as u64 + 1;
                    WarpMarker {
                        id: marker_id,
                        source_frame: pin.source_frame as i64,
                        tick: pin.song_tick.0,
                        selected: selected_warp == Some(marker_id),
                    }
                })
                .collect();
            OwnedAudioDetail {
                has_audio_clip: self.studio.project().clips().contains_key(&clip_id),
                mix,
                warp_markers,
                stretch_algorithm: to_ui_stretch(warp_spec.mode),
                detected_bpm: Some(
                    self.studio.project().tempo_map().tempo_at(Tick::ZERO).bpm() as f32
                ),
            }
        });
        let pending_proposals: Vec<OwnedProposalSummary> = self
            .studio
            .pending_proposals()
            .iter()
            .map(|(&id, session)| {
                let diff = session.diff_summary();
                let stale = diff.is_stale(current_rev);
                OwnedProposalSummary {
                    id,
                    diff: diff.clone(),
                    stale,
                }
            })
            .collect();

        let inspector = build_inspector_snapshot(self, open);
        let selected_track = self.single_selected_track();
        let track_name = selected_track.and_then(|id| {
            self.studio
                .project()
                .tracks()
                .iter()
                .find(|t| t.id == id)
                .map(|t| names::track_name(&t.name))
        });
        self.frame_state.shown_preview = self.studio.preview();
        let browser_rows = self.browser.rows(
            self.frame_state.shown_preview,
            self.studio.generation(),
            self.studio.preview_request(),
        );
        let browser_target = self
            .browser
            .target_text(selected_track.zip(track_name.as_deref()));
        let browser_can_insert = self.browser.can_insert(selected_track);

        let peeks_meta: Vec<(u64, String, String)> = self
            .nav
            .shell_nav
            .peeks
            .cards()
            .iter()
            .map(|card| (card.id.0, self.peek_title(card), self.peek_summary(card)))
            .collect();

        let owned_pins = self.resolve_top_bar_pins(mac);
        self.frame_state.shown_pins = owned_pins.iter().map(|pin| pin.id.clone()).collect();
        let pin_buttons: Vec<PinButton<'_>> = owned_pins
            .iter()
            .map(|pin| PinButton {
                label: &pin.label,
                shortcut: pin.shortcut.as_deref(),
                glyph: match pin.glyph_icon {
                    Some(icon) => PinGlyph::Icon(icon),
                    None => PinGlyph::Text(&pin.glyph_text),
                },
                enabled: pin.enabled,
                on: pin.on,
            })
            .collect();

        let engine_rate_text = self.studio.audio().map_or_else(
            || "Audio Off".to_owned(),
            |status| {
                status
                    .rate
                    .map_or_else(|| "Audio Ready".to_owned(), format_khz)
            },
        );
        let engine_tone = audio_info.as_ref().map_or(Tone::Info, |(_, tone)| *tone);
        let engine_view = EngineInfoView {
            sample_rate: &engine_rate_text,
            buffer_size: if self.studio.audio().is_some() {
                "Live"
            } else {
                "Idle"
            },
            load_pct: None,
            tone: engine_tone,
        };
        let fallback_hint = busy
            .as_ref()
            .map(|(text, _, _)| text.as_str())
            .or_else(|| note.map(|(text, _)| text));
        let ext_slots: Vec<FooterExtensionSlot<'_>> = self.extension_host.footer_slots();
        let footer_view = FooterView {
            view_word: if open {
                self.footer_view_word()
            } else {
                "Start"
            },
            panels: self.footer_panel_toggles(),
            // When `None`, `footer_bar` automatically reads `ui.current_hint()`; fall back to
            // status note only when no hover hint was set by any widget.
            hint: if ui.current_hint().is_some() {
                None
            } else {
                fallback_hint
            },
            extensions: &ext_slots,
            engine: Some(engine_view),
        };
        let transport_view = open.then(|| self.transport_view(&texts, &record_elapsed, activity));
        let chrome = ShellChrome {
            strip: StripView {
                menus: &menu_titles,
                project: &project_name,
                dirty: self.studio.is_dirty(),
                pins: &pin_buttons,
            },
            transport: transport_view,
            show_breadcrumbs: open,
            footer: Some(footer_view),
            status: None,
        };

        let covered = !self.modals.overlays.is_empty()
            || self.modals.context.is_some()
            || self.nav.shell_nav.strip.open.is_some()
            || self.command_bar.is_open();
        ui.gate_wheel(!covered);

        let note_tools = self
            .detail
            .note_editor
            .view_tools(self.studio.editor().snap.enabled, self.shown_tools());
        let note_viewport = self.detail.note_editor.viewport;
        let auto_viewport = self.detail.automation.viewport;
        let active_tab = self.nav.tab;
        let device_mode = self.detail.devices.mode;

        let mut shell_nav = std::mem::take(&mut self.nav.shell_nav);
        let (nav_output, collected) = {
            let mut host = CommercialPaneHost {
                open,
                dock_clip,
                active_tab,
                device_mode,
                full,
                primary_key,
                opening,
                arrangement_legacy: &arrangement_legacy,
                tracks_v2: &tracks_v2,
                clips_v2: &clips_v2,
                scenes: &scenes,
                launcher_hint,
                mixer_strips: &mixer_strips,
                cue_strip: &cue_strip,
                master_strip: &master_strip,
                prepared_docks: &prepared_docks,
                audio_preview: &audio_preview,
                audio_detail: audio_detail.as_ref(),
                tool_keys: &tool_keys,
                device_cards: &device_cards,
                device_modulators: &device_modulators,
                device_owner,
                device_epoch,
                graph_v2: graph_v2.as_ref(),
                surface_v2: &surface_v2,
                piano_data: piano_data.as_ref(),
                stacked_lanes: &stacked_lanes,
                pending_proposals: &pending_proposals,
                extension_host: &self.extension_host,
                inspector: &inspector,
                browser_rows: &browser_rows,
                browser_target: &browser_target,
                browser_can_insert,
                peeks_meta: &peeks_meta,
                note_tools,
                note_viewport,
                auto_viewport,
                arrangement_state: &mut self.view.state,
                commercial: &mut self.nav.commercial,
                notes_state: &mut self.shell.notes,
                audio_state: &mut self.shell.audio,
                automation_state: &mut self.shell.automation,
                actions: CommercialActions::default(),
            };
            let out = ui.shell_v2(area, &chrome, &mut shell_nav, &mut host);
            (out, host.actions)
        };
        self.nav.shell_nav = shell_nav;
        self.frame_state.shown_chip = audio_info;

        let layout = nav_output.layout.legacy();
        if let Some(arranged) = &collected.arrangement_output {
            self.draw_rename(ui, arranged);
        }

        // Dispatch shell_v2 navigation & chrome actions.
        for nav_action in nav_output.nav {
            match nav_action {
                NavAction::ToggleLeftPane => {
                    self.nav.inspector_open = !self.nav.inspector_open;
                    self.sync_dock_from_flags();
                    self.persist_dock_preferences();
                    self.frame_state.touched += 1;
                }
                NavAction::ToggleBottomPane => {
                    if self.nav.tab.is_some() {
                        self.nav.tab = None;
                        self.nav.full = false;
                    } else if self.current_track().is_some() {
                        self.nav.tab = Some(Tab::Devices);
                    }
                    self.sync_dock_from_flags();
                    self.frame_state.touched += 1;
                }
                NavAction::ToggleRightPane => {
                    self.browser.open = !self.browser.open;
                    self.sync_dock_from_flags();
                    self.persist_dock_preferences();
                    self.frame_state.touched += 1;
                }
                other => self.apply_nav_action(other, area),
            }
        }
        for chrome_action in nav_output.chrome {
            match chrome_action {
                ChromeAction::Menu { menu, item } => {
                    self.shell_action(ShellAction::Menu { menu, item }, arrange_width, layout);
                }
                ChromeAction::Pin(pin) => {
                    self.shell_action(ShellAction::Pin(pin), arrange_width, layout);
                }
                ChromeAction::Transport(tr) => {
                    self.shell_action(ShellAction::Transport(tr), arrange_width, layout);
                }
                ChromeAction::Footer(FooterAction::EngineInfo) => {
                    self.open_preferences(PreferencesTab::AudioMidi);
                }
                ChromeAction::Footer(FooterAction::ExtensionSlot(idx)) => {
                    if let Some(action_id) = self.extension_host.trigger_footer_slot(idx) {
                        let _ = self.run_action_id(&action_id);
                    }
                    self.frame_state.touched += 1;
                }
                ChromeAction::Footer(_) => {}
                ChromeAction::Status(st) => {
                    self.shell_action(ShellAction::Status(st), arrange_width, layout);
                }
            }
        }

        if collected.open_preferences {
            self.open_preferences(PreferencesTab::General);
        }
        if collected.toggle_launcher_dock {
            let next = match self.view.state.launcher().mode {
                LauncherDockMode::Hidden => LauncherDockMode::Columns(3),
                _ => LauncherDockMode::Hidden,
            };
            self.set_launcher_dock_mode(next);
        }
        if let Some(mode) = collected.select_device_mode {
            self.set_device_mode(mode);
        }
        if collected.expand_detail {
            self.shell_action(ShellAction::Dock(DockAction::Expand), arrange_width, layout);
        }
        for action in collected.shell_actions {
            self.shell_action(action, arrange_width, layout);
        }
        for action_id in collected.extension_actions {
            let _ = self.run_action_id(&action_id);
        }
        self.dispatch_proposal_actions(collected.proposals);

        self.dispatch_docked_arrangement(collected.docked_arrangement, arrange_width, area);
        self.dispatch_docked_launcher(collected.docked_launcher);
        self.dispatch_mixer_console(collected.mixer_console, arrange_width);
        self.dispatch_device_rack(collected.device_rack, layout, area);
        self.dispatch_graph_v2(collected.graph_v2, layout);
        self.dispatch_surface(collected.surface, &surface_v2, layout);
        let button_tool =
            self.dispatch_piano_roll(collected.piano_roll, dock_clip, finishing_tool_change);
        self.dispatch_stacked_automation(collected.stacked_automation, &stacked_lanes);
        self.dispatch_audio_clip(collected.audio_clip, dock_clip);

        CommercialFrameOutput {
            arrangement: collected.arrangement_output,
            notes: collected.notes_output,
            layout,
            button_tool,
        }
    }

    fn track_row_of(&self, track: TrackId) -> Option<usize> {
        self.studio
            .project()
            .tracks()
            .iter()
            .position(|candidate| candidate.id == track)
    }

    pub fn launch_launcher_clip(&mut self, track: TrackId, scene: u32) {
        self.dispatch_docked_launcher(vec![DockedLauncherAction::Launch {
            track: track.0,
            scene,
        }]);
    }

    pub fn stop_launcher_track(&mut self, track: TrackId) {
        self.dispatch_docked_launcher(vec![DockedLauncherAction::StopTrack(track.0)]);
    }

    pub fn set_detail_full(&mut self, full: bool) {
        self.nav.full = full;
        self.frame_state.touched += 1;
    }

    pub fn return_all_to_arranger(&mut self) -> usize {
        let restored = self.studio.return_all_to_arranger();
        if restored > 0 {
            self.feedback.note(
                format!("Returned {restored} track(s) to Arranger"),
                Tone::Info,
                self.frame_state.now,
            );
        }
        self.frame_state.touched += 1;
        restored
    }

    pub(crate) fn mod_telemetry_value(&self, slot_id: u64) -> Option<f32> {
        if (slot_id & MOD_TELEMETRY_SLOT_MASK) != MOD_TELEMETRY_SLOT_TAG {
            return None;
        }
        let wire_raw = slot_id & !MOD_TELEMETRY_SLOT_MASK;
        let bank = self.studio.mod_telemetry_bank();
        bank.entries
            .iter()
            .find(|entry| entry.wire_id.0 == wire_raw && entry.active)
            .and_then(|entry| entry.live_value)
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
    }

    fn dispatch_docked_launcher(&mut self, actions: Vec<DockedLauncherAction>) {
        if actions.is_empty() {
            return;
        }
        let grid = launcher::Grid::build(&self.studio);
        for action in actions {
            self.frame_state.touched += 1;
            match action {
                DockedLauncherAction::Launch { track, scene } => {
                    let applied = launcher::act(
                        &mut self.studio,
                        &grid,
                        LauncherAction::Launch { track, scene },
                    );
                    self.after(applied);
                }
                DockedLauncherAction::LaunchScene(scene) => {
                    let applied =
                        launcher::act(&mut self.studio, &grid, LauncherAction::Scene(scene));
                    self.after(applied);
                }
                DockedLauncherAction::StopTrack(track) => {
                    let applied =
                        launcher::act(&mut self.studio, &grid, LauncherAction::Stop(track));
                    self.after(applied);
                }
                DockedLauncherAction::StopAll => {
                    let ids: Vec<u64> = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .map(|t| t.id.0)
                        .collect();
                    for id in ids {
                        let applied =
                            launcher::act(&mut self.studio, &grid, LauncherAction::Stop(id));
                        self.after(applied);
                    }
                }
                DockedLauncherAction::ReturnToArranger(track) => {
                    let applied =
                        launcher::act(&mut self.studio, &grid, LauncherAction::Arranger(track));
                    self.after(applied);
                }
                DockedLauncherAction::ReturnAllToArranger => {
                    let _ = self.return_all_to_arranger();
                }
                DockedLauncherAction::CellMenu { track, scene, at } => {
                    self.open_slot_menu(&grid, (track, scene), at);
                }
                _ => {}
            }
        }
    }

    fn dispatch_docked_arrangement(
        &mut self,
        actions: Vec<DockedArrangementAction>,
        width: f64,
        viewport: Rect,
    ) {
        let mut launcher_actions = Vec::new();
        for action in actions {
            match action {
                DockedArrangementAction::Launcher(act) => launcher_actions.push(act),
                DockedArrangementAction::Zoom { anchor_px, factor } => {
                    self.arrange(ArrangementAction::Zoom { anchor_px, factor }, width);
                }
                DockedArrangementAction::ZoomToSelection | DockedArrangementAction::FitProject => {
                    self.run(AppAction::ZoomFit, width);
                }
                DockedArrangementAction::ScrollTimeline { left_ticks } => {
                    self.arrange(ArrangementAction::ScrollTimeline { left_ticks }, width);
                }
                DockedArrangementAction::ScrollRows { top_px } => {
                    self.view.state.set_scroll_rows(top_px);
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ResizeTrackHeight { track, height } => {
                    self.nav
                        .commercial
                        .track_heights
                        .insert(TrackId(track.0), height);
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ScaleAllTrackHeights { factor } => {
                    let ids: Vec<TrackId> = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .map(|t| t.id)
                        .collect();
                    for id in ids {
                        let cur = self
                            .nav
                            .commercial
                            .track_heights
                            .get(&id)
                            .copied()
                            .unwrap_or(DEFAULT_TRACK_HEIGHT);
                        self.nav
                            .commercial
                            .track_heights
                            .insert(id, purloom_ui::views::clamp_track_height(cur * factor));
                    }
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ResizeLauncherDock { width_px } => {
                    self.view.state.launcher_mut().dock_width = width_px;
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::SetLauncherDockMode(mode) => {
                    self.set_launcher_dock_mode(mode);
                }
                DockedArrangementAction::SetTool(tool) => {
                    self.set_arrange_tool(tool);
                }
                DockedArrangementAction::ClickTrack { track, modifiers } => {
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
                DockedArrangementAction::ToggleFoldGroup { track } => {
                    let id = TrackId(track.0);
                    if !self.nav.commercial.folded_groups.remove(&id) {
                        self.nav.commercial.folded_groups.insert(id);
                    }
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ToggleMute { track } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(ArrangementAction::ToggleMute { track: row }, width);
                    }
                }
                DockedArrangementAction::ToggleSolo { track, modifiers } => {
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
                DockedArrangementAction::ToggleArm { track } => {
                    let id = TrackId(track.0);
                    let next = (self.studio.armed_midi_track() != Some(id)).then_some(id);
                    let applied = self.studio.arm_midi(next);
                    self.frame_state.touched += 1;
                    self.after(applied);
                }
                DockedArrangementAction::ReturnTrackToArranger { track } => {
                    launcher_actions.push(DockedLauncherAction::ReturnToArranger(track.0));
                }
                DockedArrangementAction::ReturnAllToArranger => {
                    launcher_actions.push(DockedLauncherAction::ReturnAllToArranger);
                }
                DockedArrangementAction::ClickClip { clip, modifiers } => {
                    self.arrange(ArrangementAction::ClickClip { clip, modifiers }, width);
                }
                DockedArrangementAction::OpenClip { clip }
                | DockedArrangementAction::StepInsideContainer { clip, .. } => {
                    self.open_detail_clip(ClipId(clip));
                }
                DockedArrangementAction::PeekClip { clip } => {
                    let _ = self.open_peek(PeekTarget::Clip(clip), viewport.center(), viewport);
                }
                DockedArrangementAction::MakeClipUnique { clip } => {
                    let clip_id = ClipId(clip);
                    match self.studio.clip_share_mode(clip_id) {
                        ShareMode::Linked(pool_id) => {
                            match self
                                .studio
                                .begin_pool_stage(pool_id)
                                .and_then(|mut session| {
                                    session.set_member_action(
                                        clip_id,
                                        MemberCommitAction::BranchUnique,
                                    )?;
                                    self.studio.commit_pool_stage(session)
                                }) {
                                Ok(report) => {
                                    self.frame_state.touched += 1;
                                    self.feedback.note(
                                        format!(
                                            "Branched clip #{clip} as unique (pool rev {})",
                                            report.new_revision
                                        ),
                                        Tone::Info,
                                        self.frame_state.now,
                                    );
                                }
                                Err(err) => {
                                    self.feedback.note(
                                        format!("Branch unique refused: {err}"),
                                        Tone::Warning,
                                        self.frame_state.now,
                                    );
                                }
                            }
                        }
                        ShareMode::Independent => {
                            self.feedback.note(
                                format!("Clip #{clip} is already independent."),
                                Tone::Info,
                                self.frame_state.now,
                            );
                        }
                    }
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ClipDrag {
                    clip,
                    mode,
                    phase,
                    delta_ticks,
                    target_track,
                    modifiers,
                } => {
                    let clip_id = ClipId(clip);
                    let source_track = self
                        .studio
                        .project()
                        .clips()
                        .get(&clip_id)
                        .map(|c| c.track)
                        .or_else(|| self.studio.project().note_clip(clip_id).map(|c| c.track));
                    let from_row = source_track
                        .and_then(|id| self.track_row_of(id))
                        .unwrap_or(0) as i32;
                    let to_row = self.track_row_of(TrackId(target_track.0)).unwrap_or(0) as i32;
                    let mut effective_mods = modifiers;
                    if mode == DragChordMode::Copy {
                        effective_mods.alt = true;
                    }
                    self.arrange(
                        ArrangementAction::ClipDrag {
                            clip,
                            phase,
                            delta_ticks,
                            delta_rows: to_row - from_row,
                            modifiers: effective_mods,
                        },
                        width,
                    );
                }
                DockedArrangementAction::Trim {
                    clip,
                    edge,
                    phase,
                    tick,
                    modifiers,
                } => {
                    self.arrange(
                        ArrangementAction::Trim {
                            clip,
                            edge,
                            phase,
                            tick,
                            modifiers,
                        },
                        width,
                    );
                }
                DockedArrangementAction::Fade {
                    clip,
                    edge,
                    ticks,
                    curve_edit,
                    curve_delta,
                    ..
                } => {
                    let clip_id = ClipId(clip);
                    let mut props = self.studio.clip_mix_props(clip_id);
                    match edge {
                        purloom_ui::views::ClipEdge::Start => {
                            if curve_edit {
                                props.fade_in_curve =
                                    (props.fade_in_curve + curve_delta).clamp(-1.0, 1.0);
                            } else {
                                props.fade_in_ticks = Tick(ticks.clamp(0, MAX_TIME));
                            }
                        }
                        purloom_ui::views::ClipEdge::End => {
                            if curve_edit {
                                props.fade_out_curve =
                                    (props.fade_out_curve + curve_delta).clamp(-1.0, 1.0);
                            } else {
                                props.fade_out_ticks = Tick(ticks.clamp(0, MAX_TIME));
                            }
                        }
                    }
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                DockedArrangementAction::LoopLen {
                    clip, loop_ticks, ..
                } => {
                    let clip_id = ClipId(clip);
                    let mut props = self.studio.clip_mix_props(clip_id);
                    if loop_ticks > 0 {
                        props.loop_enabled = true;
                        props.loop_length_ticks = Some(Tick(loop_ticks.min(MAX_TIME)));
                    } else {
                        props.loop_enabled = false;
                        props.loop_length_ticks = None;
                    }
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                DockedArrangementAction::ClipGain { clip, gain_db, .. } => {
                    let clip_id = ClipId(clip);
                    let mut props = self.studio.clip_mix_props(clip_id);
                    props.gain_db = gain_db.clamp(CORE_CLIP_GAIN_MIN_DB, CORE_CLIP_GAIN_MAX_DB);
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                DockedArrangementAction::SetRangeSelection(range) => {
                    self.nav.commercial.range_selection = Some(range);
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ClearRangeSelection => {
                    self.nav.commercial.range_selection = None;
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::RangeAction { action, range } => {
                    self.apply_range_bar_action(action, &range, width);
                }
                DockedArrangementAction::SliceClip { clip, tick } => {
                    self.arrange(
                        ArrangementAction::ClickClip {
                            clip,
                            modifiers: Modifiers::default(),
                        },
                        width,
                    );
                    self.set_play_start(tick);
                    self.run(AppAction::SplitAtPlayStart, width);
                }
                DockedArrangementAction::EraseClip { clip } => {
                    self.arrange(
                        ArrangementAction::ClickClip {
                            clip,
                            modifiers: Modifiers::default(),
                        },
                        width,
                    );
                    self.run(AppAction::DeleteSelection, width);
                }
                DockedArrangementAction::DrawClip {
                    track,
                    start_tick,
                    phase,
                    ..
                } => {
                    if phase == DragPhase::End {
                        self.add_note_clip(
                            Some(TrackId(track.0)),
                            start_tick.round().clamp(0.0, MAX_TIME as f64) as i64,
                            width,
                        );
                    }
                }
                DockedArrangementAction::ContextMenu { target, at } => {
                    self.open_context(target, at);
                }
                DockedArrangementAction::Slip { .. } => {}
            }
        }
        self.dispatch_docked_launcher(launcher_actions);
    }

    fn apply_range_bar_action(
        &mut self,
        action: RangeBarAction,
        range: &RangeSelection,
        width: f64,
    ) {
        match action {
            RangeBarAction::Loop => {
                let start = Tick(range.start_tick.clamp(0, MAX_TIME));
                let end = Tick(range.end_tick.clamp(start.0.saturating_add(1), MAX_TIME));
                let applied = self.commit(Command::SetLoopRange(Some(LoopRange { start, end })));
                self.after(applied);
            }
            RangeBarAction::Split => {
                self.set_play_start(range.start_tick as f64);
                self.run(AppAction::SplitAtPlayStart, width);
            }
            RangeBarAction::Delete | RangeBarAction::Cut => {
                self.run(AppAction::DeleteSelection, width);
                self.nav.commercial.range_selection = None;
            }
            RangeBarAction::Duplicate | RangeBarAction::DuplicateLinked => {
                self.run(AppAction::DuplicateSelection, width);
            }
            _ => {
                self.feedback.note(
                    format!("Range action: {}", action.label()),
                    Tone::Info,
                    self.frame_state.now,
                );
                self.frame_state.touched += 1;
            }
        }
    }

    fn dispatch_mixer_console(&mut self, actions: Vec<MixerConsoleAction>, width: f64) {
        for action in actions {
            match action {
                MixerConsoleAction::SetDensity(density) => {
                    self.set_mixer_density(density);
                }
                MixerConsoleAction::ToggleSection(section) => {
                    self.nav.commercial.mixer.sections.toggle(section);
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
                    if !self.nav.commercial.folded_groups.remove(&id) {
                        self.nav.commercial.folded_groups.insert(id);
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
                MixerConsoleAction::OpenInsert { track, device } => {
                    let track_id = TrackId(track.0);
                    self.select_track(track_id, width);
                    self.detail.devices.active = Some(DeviceId(device.0));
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
                    self.select_track(TrackId(track.0), width);
                    self.open_detail_devices();
                }
                MixerConsoleAction::SetMasterGain { gain, .. } => {
                    self.nav.commercial.master_gain = gain;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleMasterMute => {
                    self.nav.commercial.master_mute = !self.nav.commercial.master_mute;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleMasterDim => {
                    self.nav.commercial.master_dim = !self.nav.commercial.master_dim;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleMasterMono => {
                    self.nav.commercial.master_mono = !self.nav.commercial.master_mono;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::SetCueGain { gain, .. } => {
                    self.nav.commercial.cue_gain = gain;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ToggleCueMute => {
                    self.nav.commercial.cue_mute = !self.nav.commercial.cue_mute;
                    self.frame_state.touched += 1;
                }
                MixerConsoleAction::ClearClip(track) => {
                    self.nav.commercial.mixer.clear_peak_hold(track);
                    self.frame_state.touched += 1;
                }
                _ => {}
            }
        }
    }

    fn dispatch_device_rack(
        &mut self,
        actions: Vec<DeviceRackAction>,
        layout: ShellLayout,
        viewport: Rect,
    ) {
        let Some(track) = self.current_track() else {
            return;
        };
        for action in actions {
            match action {
                DeviceRackAction::SelectDevice { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                    }
                }
                DeviceRackAction::PeekDevice { device, .. } => {
                    let _ =
                        self.open_peek(PeekTarget::Device(device.0), viewport.center(), viewport);
                }
                DeviceRackAction::ToggleBypass { device, .. } => {
                    let dev_id = DeviceId(device.0);
                    if let Some(found) = self.studio.project().device(dev_id) {
                        let applied = self.commit(Command::SetDeviceEnabled {
                            id: dev_id,
                            enabled: !found.enabled,
                        });
                        self.after(applied);
                    }
                }
                DeviceRackAction::ToggleCollapse { device, .. } => {
                    let id = DeviceId(device.0);
                    if !self.nav.commercial.collapsed_devices.remove(&id) {
                        self.nav.commercial.collapsed_devices.insert(id);
                    }
                    self.frame_state.touched += 1;
                }
                DeviceRackAction::DuplicateDevice { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Duplicate, Some(layout));
                    }
                }
                DeviceRackAction::RemoveDevice { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Remove, Some(layout));
                    }
                }
                DeviceRackAction::SetMode { device, mode, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Mode(mode), Some(layout));
                    }
                }
                DeviceRackAction::SaveSuite { device, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::SaveSuite, Some(layout));
                    }
                }
                DeviceRackAction::SelectPreset { device, preset, .. } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        self.devices_action(DeviceAction::Preset(preset), Some(layout));
                    }
                }
                DeviceRackAction::Param {
                    device,
                    param,
                    phase,
                    value,
                    ..
                } => {
                    if let Some(idx) = self.device_index_on(track, DeviceId(device.0)) {
                        self.devices_action(DeviceAction::Select(idx), Some(layout));
                        let control = (param.0 % 1024) as usize;
                        self.devices_action(
                            DeviceAction::Param {
                                control,
                                phase,
                                value,
                            },
                            Some(layout),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn device_index_on(&self, track: TrackId, device: DeviceId) -> Option<usize> {
        self.studio
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == track)?
            .devices
            .iter()
            .position(|d| d.id == device)
    }

    fn dispatch_proposal_actions(&mut self, actions: Vec<ProposalUiAction>) {
        for action in actions {
            match action {
                ProposalUiAction::Select(id) => {
                    self.nav.commercial.active_proposal_id = Some(id);
                    self.frame_state.touched += 1;
                }
                ProposalUiAction::Audition(id) => {
                    if let Some(session) = self.studio.pending_proposals().get(&id) {
                        let pair = session.audition_pair(self.studio.project(), 0.25);
                        self.nav.commercial.active_proposal_id = Some(id);
                        self.nav.commercial.proposal_audition =
                            Some((id, pair.differs(), pair.rms_original, pair.rms_staged));
                        self.nav.commercial.proposal_status = Some(format!(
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
                        if self.nav.commercial.active_proposal_id == Some(id) {
                            self.nav.commercial.active_proposal_id = None;
                        }
                        self.nav.commercial.proposal_audition = None;
                        self.nav.commercial.proposal_status = Some(format!(
                            "Accepted '{}' -> rev {}",
                            report.label, report.new_revision
                        ));
                        self.nav.commercial.cached_compile_summary = None;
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
                        if self.nav.commercial.active_proposal_id == Some(id) {
                            self.nav.commercial.active_proposal_id = None;
                        }
                        self.nav.commercial.proposal_audition = None;
                        self.nav.commercial.proposal_status =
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

    fn ensure_graph_stage(&mut self) -> Option<(TrackId, DeviceId)> {
        let track = self.current_track()?;
        let device_id = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)?;
        let rev = self.studio.revision();
        let needs_new = self
            .nav
            .commercial
            .graph_stages
            .get(&device_id)
            .is_none_or(|stage| stage.is_stale(rev));
        if needs_new {
            match self.studio.begin_graph_stage(track, device_id) {
                Ok(session) => {
                    self.nav.commercial.graph_stages.insert(device_id, session);
                    self.nav.commercial.graph_errors.remove(&device_id);
                }
                Err(err) => {
                    self.nav
                        .commercial
                        .graph_errors
                        .insert(device_id, err.to_string());
                    return None;
                }
            }
        }
        Some((track, device_id))
    }

    fn active_graph_model_for(&self, device_id: DeviceId) -> Option<GraphModel> {
        let owner = self
            .nav
            .commercial
            .graph_stages
            .get(&device_id)
            .filter(|stage| !stage.is_stale(self.studio.revision()))
            .and_then(|stage| stage.editing_scratch().device(device_id))
            .or_else(|| self.studio.project().device(device_id))?;
        GraphModel::build(
            &self.studio,
            owner,
            &self.detail.devices.selection,
            self.detail.devices.session,
        )
    }

    fn stage_graph_command(&mut self, device_id: DeviceId, cmd: Command) -> bool {
        let Some(stage) = self.nav.commercial.graph_stages.get_mut(&device_id) else {
            return false;
        };
        match stage.stage_command(cmd) {
            Ok(()) => {
                self.nav.commercial.graph_errors.remove(&device_id);
                self.frame_state.touched += 1;
                true
            }
            Err(err) => {
                self.nav
                    .commercial
                    .graph_errors
                    .insert(device_id, err.to_string());
                self.frame_state.touched += 1;
                false
            }
        }
    }

    fn mutate_device_surface(
        &mut self,
        layout: ShellLayout,
        mutate: impl FnOnce(&mut SurfaceDef, &Device) -> bool,
    ) {
        let Some(track) = self.current_track() else {
            return;
        };
        let Some(device_id) = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)
        else {
            return;
        };

        let staged_project = self
            .nav
            .commercial
            .graph_stages
            .get(&device_id)
            .filter(|s| !s.is_stale(self.studio.revision()))
            .map(|s| s.editing_scratch());
        let project_ref = staged_project.unwrap_or_else(|| self.studio.project());
        let Some(device) = project_ref.device(device_id).cloned() else {
            return;
        };
        let mut surface = match project_ref.device_surface(device_id).cloned() {
            Some(existing) => existing,
            None => match AutoWeaveSurface::synthesize(project_ref, device_id, 4) {
                Ok(synthesized) => synthesized,
                Err(_) => {
                    self.devices_action(
                        DeviceAction::Layout(purloom_ui::views::LayoutAction::Create),
                        Some(layout),
                    );
                    return;
                }
            },
        };
        if !mutate(&mut surface, &device) {
            return;
        }
        if surface.validate().is_err() {
            return;
        }
        if let Some(stage) = self
            .nav
            .commercial
            .graph_stages
            .get_mut(&device_id)
            .filter(|s| !s.is_stale(self.studio.revision()))
        {
            let _ = stage.stage_command(Command::SetDeviceSurface {
                device: device_id,
                surface: Some(surface),
            });
            self.frame_state.touched += 1;
        } else {
            let applied = self.studio.set_device_surface(device_id, Some(surface));
            self.after(applied);
        }
    }

    fn dispatch_graph_v2(&mut self, actions: Vec<GraphAction2>, layout: ShellLayout) {
        for action in actions {
            match action {
                GraphAction2::SelectNodes { nodes, .. } => {
                    let node = nodes
                        .first()
                        .and_then(|k| k.0.checked_sub(1))
                        .map(|i| i as usize);
                    if let Some((_, device_id)) = self.current_track().and_then(|t| {
                        self.detail
                            .devices
                            .active_device_id(self.studio.project(), t)
                            .map(|d| (t, d))
                    }) {
                        self.detail.devices.selection.node = node.and_then(|idx| {
                            self.active_graph_model_for(device_id)
                                .and_then(|m| m.node_at(idx))
                        });
                    }
                    self.devices_action(
                        DeviceAction::Graph(GraphAction::Select(node)),
                        Some(layout),
                    );
                }
                GraphAction2::SelectWire { wire, .. } => {
                    if let Some(idx) = wire.0.checked_sub(1) {
                        if let Some(device_id) = self.current_track().and_then(|t| {
                            self.detail
                                .devices
                                .active_device_id(self.studio.project(), t)
                        }) {
                            self.detail.devices.selection.wire = self
                                .active_graph_model_for(device_id)
                                .and_then(|m| m.wire_id(idx as usize));
                        }
                        self.devices_action(
                            DeviceAction::Graph(GraphAction::SelectWire(idx as usize)),
                            Some(layout),
                        );
                    }
                }
                GraphAction2::Connect { from, to, .. } => {
                    if let (Some(fn_idx), Some(tn_idx), Some((_, device_id))) = (
                        from.node.0.checked_sub(1),
                        to.node.0.checked_sub(1),
                        self.ensure_graph_stage(),
                    ) {
                        if let Some(cmd) = self.active_graph_model_for(device_id).and_then(|m| {
                            m.connect(
                                device_id,
                                (fn_idx as usize, from.port as usize),
                                (tn_idx as usize, to.port as usize),
                            )
                        }) {
                            self.stage_graph_command(device_id, cmd);
                        }
                    }
                }
                GraphAction2::ConnectAutoInsert {
                    kind,
                    from,
                    to,
                    ghost_pos,
                    ..
                } => {
                    if let (Some(fn_idx), Some(tn_idx), Some((_, device_id))) = (
                        from.node.0.checked_sub(1),
                        to.node.0.checked_sub(1),
                        self.ensure_graph_stage(),
                    ) {
                        if let Some(model) = self.active_graph_model_for(device_id) {
                            let from_end = model.end(fn_idx as usize, from.port as usize, true);
                            let to_end = model.end(tn_idx as usize, to.port as usize, false);
                            let is_audio = model
                                .nodes
                                .get(tn_idx as usize)
                                .and_then(|n| n.inputs.get(to.port as usize))
                                .is_some_and(|p| p.signal == purloom_ui::views::Signal::Audio);
                            let mod_kind = if is_audio {
                                "purloom.audio-math"
                            } else {
                                "purloom.math"
                            };
                            if let (Some(from_end), Some(to_end), Ok(mk)) =
                                (from_end, to_end, ModuleKind::new(mod_kind))
                            {
                                let before_ids: std::collections::BTreeSet<DeviceId> = self
                                    .nav
                                    .commercial
                                    .graph_stages
                                    .get(&device_id)
                                    .and_then(|s| s.editing_scratch().device(device_id))
                                    .and_then(|d| d.inner.as_deref())
                                    .map(|suite| suite.nodes.iter().map(|n| n.id).collect())
                                    .unwrap_or_default();
                                if self.stage_graph_command(
                                    device_id,
                                    Command::AddNode {
                                        owner: device_id,
                                        kind: mk,
                                        module_version: 1,
                                        params: std::collections::BTreeMap::new(),
                                        inner: None,
                                    },
                                ) {
                                    let new_node = self
                                        .nav
                                        .commercial
                                        .graph_stages
                                        .get(&device_id)
                                        .and_then(|s| s.editing_scratch().device(device_id))
                                        .and_then(|d| d.inner.as_deref())
                                        .and_then(|suite| {
                                            suite
                                                .nodes
                                                .iter()
                                                .find(|n| !before_ids.contains(&n.id))
                                                .map(|n| n.id)
                                        });
                                    if let Some(new_node_id) = new_node {
                                        let _ = self.stage_graph_command(
                                            device_id,
                                            Command::SetNodePosition {
                                                owner: device_id,
                                                node: new_node_id,
                                                position: purloom_core::NodePosition::new(
                                                    ghost_pos.x,
                                                    ghost_pos.y,
                                                )
                                                .ok(),
                                            },
                                        );
                                        if let (Ok(ka), Ok(kb), Ok(ko)) = (
                                            ParamKey::new("a"),
                                            ParamKey::new("b"),
                                            ParamKey::new("out"),
                                        ) {
                                            if kind == AutoInsertKind::Sum {
                                                let existing_wire = self
                                                    .nav
                                                    .commercial
                                                    .graph_stages
                                                    .get(&device_id)
                                                    .and_then(|s| {
                                                        s.editing_scratch().device(device_id)
                                                    })
                                                    .and_then(|d| d.inner.as_deref())
                                                    .and_then(|suite| {
                                                        suite
                                                            .wires
                                                            .iter()
                                                            .find(|w| w.to == to_end)
                                                            .map(|w| {
                                                                (w.id, w.from.clone(), w.amount)
                                                            })
                                                    });
                                                if let Some((wid, old_from, old_amt)) =
                                                    existing_wire
                                                {
                                                    let _ = self.stage_graph_command(
                                                        device_id,
                                                        Command::Disconnect { id: wid },
                                                    );
                                                    let _ = self.stage_graph_command(
                                                        device_id,
                                                        Command::Connect {
                                                            owner: device_id,
                                                            from: old_from,
                                                            to: End {
                                                                node: Some(new_node_id),
                                                                key: ka.clone(),
                                                            },
                                                            amount: old_amt,
                                                        },
                                                    );
                                                }
                                                let _ = self.stage_graph_command(
                                                    device_id,
                                                    Command::Connect {
                                                        owner: device_id,
                                                        from: from_end,
                                                        to: End {
                                                            node: Some(new_node_id),
                                                            key: kb,
                                                        },
                                                        amount: 1.0,
                                                    },
                                                );
                                            } else {
                                                let _ = self.stage_graph_command(
                                                    device_id,
                                                    Command::Connect {
                                                        owner: device_id,
                                                        from: from_end,
                                                        to: End {
                                                            node: Some(new_node_id),
                                                            key: ka,
                                                        },
                                                        amount: 1.0,
                                                    },
                                                );
                                            }
                                            let _ = self.stage_graph_command(
                                                device_id,
                                                Command::Connect {
                                                    owner: device_id,
                                                    from: End {
                                                        node: Some(new_node_id),
                                                        key: ko,
                                                    },
                                                    to: to_end,
                                                    amount: 1.0,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                GraphAction2::SetWireDepth {
                    wire,
                    phase,
                    amount,
                    ..
                } => {
                    if let (Some(idx), Some((_, device_id))) =
                        (wire.0.checked_sub(1), self.ensure_graph_stage())
                    {
                        if let Some(wire_id) = self
                            .active_graph_model_for(device_id)
                            .and_then(|m| m.wire_id(idx as usize))
                        {
                            if matches!(phase, ControlPhase::End | ControlPhase::Instant) {
                                let clamped = f64::from(amount).clamp(-1.0, 1.0);
                                self.stage_graph_command(
                                    device_id,
                                    Command::SetWireAmount {
                                        id: wire_id,
                                        amount: clamped,
                                    },
                                );
                            }
                        }
                    }
                }
                GraphAction2::ToggleWireBipolar { wire, .. } => {
                    if let (Some(idx), Some((_, device_id))) =
                        (wire.0.checked_sub(1), self.ensure_graph_stage())
                    {
                        if let Some(wire_id) = self
                            .active_graph_model_for(device_id)
                            .and_then(|m| m.wire_id(idx as usize))
                        {
                            let current = self
                                .nav
                                .commercial
                                .graph_stages
                                .get(&device_id)
                                .and_then(|s| s.editing_scratch().device(device_id))
                                .and_then(|d| d.inner.as_deref())
                                .and_then(|suite| suite.wires.iter().find(|w| w.id == wire_id))
                                .map_or(1.0, |w| w.amount);
                            let next = if current < 0.0 {
                                current.abs().max(0.5)
                            } else {
                                -current.abs().max(0.5)
                            };
                            self.stage_graph_command(
                                device_id,
                                Command::SetWireAmount {
                                    id: wire_id,
                                    amount: next,
                                },
                            );
                        }
                    }
                }
                GraphAction2::Disconnect { wire, .. } => {
                    if let (Some(idx), Some((_, device_id))) =
                        (wire.0.checked_sub(1), self.ensure_graph_stage())
                    {
                        if let Some(wire_id) = self
                            .active_graph_model_for(device_id)
                            .and_then(|m| m.wire_id(idx as usize))
                        {
                            self.stage_graph_command(
                                device_id,
                                Command::Disconnect { id: wire_id },
                            );
                        }
                    }
                }
                GraphAction2::RemoveNodes { nodes, .. } => {
                    if let Some((_, device_id)) = self.ensure_graph_stage() {
                        for key in nodes {
                            if let Some(idx) = key.0.checked_sub(1) {
                                if let Some(node_id) = self
                                    .active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                                {
                                    self.stage_graph_command(
                                        device_id,
                                        Command::RemoveNode { id: node_id },
                                    );
                                }
                            }
                        }
                    }
                }
                GraphAction2::MoveNodes { moves, .. } => {
                    if let Some((_, device_id)) = self.ensure_graph_stage() {
                        for mv in moves {
                            if let Some(idx) = mv.node.0.checked_sub(1) {
                                if let Some(node_id) = self
                                    .active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                                {
                                    self.stage_graph_command(
                                        device_id,
                                        Command::SetNodePosition {
                                            owner: device_id,
                                            node: node_id,
                                            position: purloom_core::NodePosition::new(
                                                mv.to.x, mv.to.y,
                                            )
                                            .ok(),
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                GraphAction2::ResetPositions { nodes, .. } => {
                    if let Some((_, device_id)) = self.ensure_graph_stage() {
                        for key in nodes {
                            if let Some(idx) = key.0.checked_sub(1) {
                                if let Some(node_id) = self
                                    .active_graph_model_for(device_id)
                                    .and_then(|m| m.node_at(idx as usize))
                                {
                                    self.stage_graph_command(
                                        device_id,
                                        Command::SetNodePosition {
                                            owner: device_id,
                                            node: node_id,
                                            position: None,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                GraphAction2::EnterNestedGraph { device, node, .. } => {
                    self.nav.shell_nav.pages.step_into_suite(device.0, node.0);
                    self.frame_state.touched += 1;
                }
                GraphAction2::NavigateCrumb(idx) => {
                    let _ = self.nav.shell_nav.pages.pop_to(idx);
                    self.sync_page_from_crumb();
                    self.frame_state.touched += 1;
                }
                GraphAction2::ApplySwapRevision { .. } => {
                    if let Some(device_id) = self.current_track().and_then(|t| {
                        self.detail
                            .devices
                            .active_device_id(self.studio.project(), t)
                    }) {
                        if let Some(session) = self.nav.commercial.graph_stages.remove(&device_id) {
                            let bar_ticks = self.studio.bar_ticks();
                            let timing = if bar_ticks > 0 {
                                CommitTiming::NextBar {
                                    current_tick: self.studio.playhead_tick(),
                                    bar_ticks,
                                }
                            } else {
                                CommitTiming::Immediate
                            };
                            match self.studio.commit_graph_stage(session, timing) {
                                Ok(report) => {
                                    self.nav
                                        .commercial
                                        .last_swap_tick
                                        .insert(device_id, report.swap_tick.0);
                                    self.nav.commercial.graph_errors.remove(&device_id);
                                    self.nav.commercial.cached_compile_summary = None;
                                    self.frame_state.touched += 1;
                                    self.feedback.note(
                                        format!(
                                            "Swapped graph rev {} at tick {}",
                                            report.new_revision, report.swap_tick.0
                                        ),
                                        Tone::Info,
                                        self.frame_state.now,
                                    );
                                }
                                Err(err) => {
                                    self.nav
                                        .commercial
                                        .graph_errors
                                        .insert(device_id, err.to_string());
                                    self.feedback.note(
                                        format!("Graph swap refused: {err}"),
                                        Tone::Warning,
                                        self.frame_state.now,
                                    );
                                }
                            }
                        }
                    }
                }
                GraphAction2::Param {
                    node,
                    param,
                    phase,
                    value,
                    ..
                } => {
                    if let Some(idx) = node.0.checked_sub(1) {
                        let control = param.0.saturating_sub(1) as usize;
                        self.devices_action(
                            DeviceAction::Graph(GraphAction::Select(Some(idx as usize))),
                            Some(layout),
                        );
                        self.devices_action(
                            DeviceAction::Graph(GraphAction::Param {
                                control,
                                phase,
                                value,
                            }),
                            Some(layout),
                        );
                    }
                }
                GraphAction2::ExposeParam { node, param, .. } => {
                    if let (Some(idx), Some((_, device_id))) =
                        (node.0.checked_sub(1), self.ensure_graph_stage())
                    {
                        if let Some(node_id) = self
                            .active_graph_model_for(device_id)
                            .and_then(|m| m.node_at(idx as usize))
                        {
                            let staged_owner = self
                                .nav
                                .commercial
                                .graph_stages
                                .get(&device_id)
                                .and_then(|s| s.editing_scratch().device(device_id))
                                .cloned();
                            if let Some(owner) = staged_owner {
                                if let Some(target_node) = owner
                                    .inner
                                    .as_deref()
                                    .and_then(|s| s.nodes.iter().find(|n| n.id == node_id))
                                {
                                    let candidates =
                                        collect_device_param_candidates(&self.studio, target_node);
                                    let chosen = param
                                        .0
                                        .checked_sub(1)
                                        .and_then(|p| candidates.get(p as usize))
                                        .or_else(|| candidates.first());
                                    if let Some((key, addr, label, _)) = chosen {
                                        if let Some(cmd) = crate::workbench::graph::expose(
                                            &self.studio,
                                            &owner,
                                            node_id,
                                            addr,
                                            label,
                                        ) {
                                            self.stage_graph_command(device_id, cmd);
                                        } else if let Some(mut suite) = owner.inner.clone() {
                                            if !suite
                                                .exposed
                                                .iter()
                                                .any(|e| e.node == node_id && &e.target == key)
                                            {
                                                suite.exposed.push(purloom_core::Exposed {
                                                    key: key.clone(),
                                                    node: node_id,
                                                    target: key.clone(),
                                                    name: label.clone(),
                                                });
                                                self.stage_graph_command(
                                                    device_id,
                                                    Command::SetExposed {
                                                        owner: device_id,
                                                        exposed: suite.exposed,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                GraphAction2::RestoreAutomation { .. } => {
                    self.frame_state.touched += 1;
                }
                GraphAction2::Mod(mod_action) => {
                    self.dispatch_mod_action(mod_action, layout);
                }
            }
        }
    }

    fn dispatch_mod_action(&mut self, action: ModAction, _layout: ShellLayout) {
        let Some(track) = self.current_track() else {
            return;
        };
        let Some(owner_device) = self
            .detail
            .devices
            .active_device_id(self.studio.project(), track)
        else {
            return;
        };
        match action {
            ModAction::AssignRoute {
                source,
                param,
                depth,
                bipolar,
            } => {
                let effective_depth = if bipolar {
                    -depth.abs().max(0.25)
                } else {
                    depth.abs().max(0.25)
                };
                if let Some(target_dev) = self.studio.project().device(owner_device) {
                    let candidates = collect_device_param_candidates(&self.studio, target_dev);
                    if let Some((_, addr, _, _)) = param
                        .0
                        .checked_sub(1)
                        .and_then(|i| candidates.get(i as usize))
                    {
                        if let Ok(out_key) = ParamKey::new("out") {
                            let applied = self.studio.commit(Command::Connect {
                                owner: owner_device,
                                from: End {
                                    node: Some(DeviceId(source.0)),
                                    key: out_key,
                                },
                                to: End {
                                    node: Some(addr.device),
                                    key: addr.key.clone(),
                                },
                                amount: f64::from(effective_depth),
                            });
                            self.after(applied);
                        }
                    }
                }
            }
            ModAction::SetDepth {
                route,
                phase,
                depth,
            } => {
                if matches!(phase, ControlPhase::End | ControlPhase::Instant) {
                    let applied = self.studio.commit(Command::SetWireAmount {
                        id: purloom_core::WireId(route.0),
                        amount: f64::from(depth).clamp(-1.0, 1.0),
                    });
                    self.after(applied);
                }
            }
            ModAction::TogglePolarity { route } => {
                if let Some(dev) = self.studio.project().device(owner_device) {
                    if let Some(wire) = dev
                        .inner
                        .as_deref()
                        .and_then(|s| s.wires.iter().find(|w| w.id.0 == route.0))
                    {
                        let next = if wire.amount < 0.0 {
                            wire.amount.abs().max(0.25)
                        } else {
                            -wire.amount.abs().max(0.25)
                        };
                        let applied = self.studio.commit(Command::SetWireAmount {
                            id: wire.id,
                            amount: next,
                        });
                        self.after(applied);
                    }
                }
            }
            ModAction::RemoveRoute { route } => {
                let applied = self.studio.commit(Command::Disconnect {
                    id: purloom_core::WireId(route.0),
                });
                self.after(applied);
            }
            ModAction::ToggleAssign { .. }
            | ModAction::CancelAssign
            | ModAction::SelectRoute { .. }
            | ModAction::ToggleRouteEnabled { .. }
            | ModAction::SetCurve { .. } => {
                self.frame_state.touched += 1;
            }
        }
    }

    fn dispatch_surface(
        &mut self,
        actions: Vec<SurfaceAction>,
        surface_v2: &OwnedSurfaceV2,
        layout: ShellLayout,
    ) {
        for action in actions {
            match action {
                SurfaceAction::CreatePanel => {
                    if let Some((_, device_id)) = self.ensure_graph_stage() {
                        if let Some(stage) = self.nav.commercial.graph_stages.get_mut(&device_id) {
                            match stage.auto_weave_surface(4) {
                                Ok(_) => {
                                    self.frame_state.touched += 1;
                                }
                                Err(_) => {
                                    let _ = self.nav.commercial.graph_stages.remove(&device_id);
                                }
                            }
                        }
                    } else if let Some(track) = self.current_track() {
                        if let Some(device_id) = self
                            .detail
                            .devices
                            .active_device_id(self.studio.project(), track)
                        {
                            if let Ok(surface) =
                                AutoWeaveSurface::synthesize(self.studio.project(), device_id, 4)
                            {
                                let applied =
                                    self.studio.set_device_surface(device_id, Some(surface));
                                self.after(applied);
                            }
                        }
                    }
                }
                SurfaceAction::SetMode(mode) => {
                    self.nav.commercial.surface_mode = mode;
                    self.frame_state.touched += 1;
                }
                SurfaceAction::PlaceFromTray {
                    param,
                    col,
                    row,
                    col_span,
                    row_span,
                    kind,
                    ..
                } => {
                    if let Some(spare) = param.0.checked_sub(10_000) {
                        if let Some((key, label)) = surface_v2.tray_params.get(spare as usize) {
                            let key = key.clone();
                            let label = label.clone();
                            self.mutate_device_surface(layout, |surface, _| {
                                let w = col_span.max(1);
                                let h = row_span.max(1);
                                surface.columns = surface.columns.max(col.saturating_add(w));
                                surface.rows = surface.rows.max(row.saturating_add(h));
                                surface.controls.push(SurfaceControlDef {
                                    kind: to_core_widget_kind(kind),
                                    col,
                                    row,
                                    col_span: w,
                                    row_span: h,
                                    target_param: Some(key),
                                    label,
                                });
                                true
                            });
                        }
                    }
                }
                SurfaceAction::MoveSlot { cell, col, row, .. } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            let Some(ctrl) = surface.controls.get_mut(idx as usize) else {
                                return false;
                            };
                            ctrl.col = col;
                            ctrl.row = row;
                            surface.columns =
                                surface.columns.max(ctrl.col.saturating_add(ctrl.col_span));
                            surface.rows = surface.rows.max(ctrl.row.saturating_add(ctrl.row_span));
                            true
                        });
                    }
                }
                SurfaceAction::ResizeSlot {
                    cell,
                    col_span,
                    row_span,
                    ..
                } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            let Some(ctrl) = surface.controls.get_mut(idx as usize) else {
                                return false;
                            };
                            ctrl.col_span = col_span.max(1);
                            ctrl.row_span = row_span.max(1);
                            surface.columns =
                                surface.columns.max(ctrl.col.saturating_add(ctrl.col_span));
                            surface.rows = surface.rows.max(ctrl.row.saturating_add(ctrl.row_span));
                            true
                        });
                    }
                }
                SurfaceAction::SetWidgetKind { cell, kind, .. } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            let Some(ctrl) = surface.controls.get_mut(idx as usize) else {
                                return false;
                            };
                            ctrl.kind = to_core_widget_kind(kind);
                            true
                        });
                    }
                }
                SurfaceAction::RemoveSlot { cell, .. } => {
                    if let Some(idx) = cell.0.checked_sub(1) {
                        self.mutate_device_surface(layout, |surface, _| {
                            if (idx as usize) >= surface.controls.len() {
                                return false;
                            }
                            surface.controls.remove(idx as usize);
                            true
                        });
                    }
                }
                SurfaceAction::Param {
                    param,
                    phase,
                    value,
                    ..
                } => {
                    if let Some(idx) = param.0.checked_sub(1) {
                        if let Some(Some(addr)) = surface_v2.slot_addrs.get(idx as usize) {
                            let applied = self.studio.edit_device_param(
                                addr.clone(),
                                phase,
                                f64::from(value),
                            );
                            self.after(applied);
                        } else {
                            self.devices_action(
                                DeviceAction::Param {
                                    control: idx as usize,
                                    phase,
                                    value,
                                },
                                Some(layout),
                            );
                        }
                    }
                }
                SurfaceAction::XyParam {
                    x_param,
                    y_param,
                    phase,
                    x,
                    y,
                    ..
                } => {
                    if let Some(idx) = x_param.0.checked_sub(1) {
                        if let Some(Some(addr)) = surface_v2.slot_addrs.get(idx as usize) {
                            let applied =
                                self.studio
                                    .edit_device_param(addr.clone(), phase, f64::from(x));
                            self.after(applied);
                        }
                    }
                    if let Some(yp) = y_param {
                        if let Some(idx) = yp.0.checked_sub(1) {
                            if let Some(Some(addr)) = surface_v2.slot_addrs.get(idx as usize) {
                                let applied = self.studio.edit_device_param(
                                    addr.clone(),
                                    phase,
                                    f64::from(y),
                                );
                                self.after(applied);
                            }
                        }
                    }
                }
                SurfaceAction::RestoreAutomation { .. } => {
                    self.frame_state.touched += 1;
                }
                SurfaceAction::Mod(mod_action) => {
                    self.dispatch_mod_action(mod_action, layout);
                }
            }
        }
    }

    fn dispatch_piano_roll(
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
                        button_tool = Some(tool);
                        continue;
                    }
                    self.notes_action(note_action);
                }
                PianoRollAction::SetFold(fold) => {
                    self.nav.commercial.piano_fold = fold;
                    self.frame_state.touched += 1;
                }
                PianoRollAction::SetKeyRowHeight(h) => {
                    self.shell.notes.set_key_row_height(h);
                    self.frame_state.touched += 1;
                }
                PianoRollAction::SelectExprLane(kind) => {
                    self.shell.notes.set_active_expr_lane(kind);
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
                    if !self.nav.commercial.hidden_note_layers.remove(&clip_id) {
                        self.nav.commercial.hidden_note_layers.insert(clip_id);
                    }
                    self.frame_state.touched += 1;
                }
                PianoRollAction::ToggleLayerLock(clip_id) => {
                    if !self.nav.commercial.locked_note_layers.remove(&clip_id) {
                        self.nav.commercial.locked_note_layers.insert(clip_id);
                    }
                    self.frame_state.touched += 1;
                }
                PianoRollAction::ToggleFollowSelection => {
                    self.nav.commercial.piano_follow_selection =
                        !self.nav.commercial.piano_follow_selection;
                    self.frame_state.touched += 1;
                }
            }
        }
        button_tool
    }

    fn dispatch_stacked_automation(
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
                            let new_tick =
                                (pt.tick as f64 + delta_ticks).clamp(0.0, MAX_TIME as f64);
                            let new_unit = (pt.unit + delta_unit).clamp(0.0, 1.0);
                            if lane.is_primary {
                                self.automation_action(AutomationAction::Move {
                                    point: index,
                                    origin: pt.tick,
                                    phase,
                                    tick: new_tick,
                                    unit: new_unit,
                                });
                            } else if phase == DragPhase::End {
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
                    self.nav.commercial.bypassed_auto_lanes.remove(&lane_id);
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::RearmAllOverrides => {
                    self.nav.commercial.bypassed_auto_lanes.clear();
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::ToggleLaneCollapse { lane_id } => {
                    if !self.nav.commercial.collapsed_auto_lanes.remove(&lane_id) {
                        self.nav.commercial.collapsed_auto_lanes.insert(lane_id);
                    }
                    self.frame_state.touched += 1;
                }
                CurvedAutomationAction::ToggleLaneBypass { lane_id } => {
                    if !self.nav.commercial.bypassed_auto_lanes.remove(&lane_id) {
                        self.nav.commercial.bypassed_auto_lanes.insert(lane_id);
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

    fn dispatch_audio_clip(&mut self, actions: Vec<AudioClipAction>, dock_clip: Option<ClipId>) {
        let Some(clip_id) = dock_clip else {
            return;
        };
        for action in actions {
            match action {
                AudioClipAction::Legacy(legacy) => self.audio_action(legacy),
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
                    self.shell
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
                    if self.shell.audio.selected_warp_marker() == Some(id) {
                        self.shell.audio.set_selected_warp_marker(None);
                    }
                    let next = (!spec.is_default()).then_some(spec);
                    let applied = self.studio.set_clip_warp_spec(clip_id, next);
                    self.after(applied);
                }
                AudioClipAction::SelectWarpMarker(marker) => {
                    self.shell.audio.set_selected_warp_marker(marker);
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
            }
        }
    }
}
