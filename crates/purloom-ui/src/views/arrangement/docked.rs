#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

use crate::icons::draw_icon;
use crate::layout::split_top;
use crate::theme::{
    best_text_on, composite_over, CLIP_INSET, CLIP_NAME_HEIGHT, DIMMED_ALPHA, DRAG_THRESHOLD_PX,
    MIN_CLIP_LABEL_PX, MIN_HIT_SLOP, RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, TEXT_10,
    TEXT_11, TEXT_13, WAVE_MIX,
};
use crate::timeline::{ruler, MeterEntry, RulerLevel, Viewport};
use crate::ui::{SlotId, TelemetrySlotKind};
use crate::views::launcher::{
    DockedLauncherAction, DockedLauncherOutput, DockedLauncherView, DockedTrackInfo,
    LauncherDockMode, SceneColumn, TrackPlaybackArbitration, DOCKED_SCENE_WIDTH, DOCKED_STOP_WIDTH,
};
use crate::{
    Align, Axis, Button, CursorIcon, Event, Icon, Interaction, Key, Modifiers, Ui, WidgetId,
};

use super::badges::{
    draw_back_to_arranger_pill, draw_container_frame, draw_fade_overlays, draw_gain_strip,
    draw_global_restore_cue, draw_latency_chip, draw_link_decorations, draw_loop_seams,
    draw_make_unique_banner, draw_override_scrim, ClipLinkBadge, ContainerLook, FadeView,
    LatencyBadgeView, ShareView,
};
use super::bands::{
    LaneKind, TrackBand, TrackBands, TrackKey, TrackKindView, DEFAULT_TRACK_HEIGHT,
};
use super::frame::{bottom_line, fill, one_line, right_line};
use super::gesture::{finite, travel};
use super::layout::{docked_arrangement_layout, DockedArrangementLayout};
use super::model::{
    ArrangementAction, ArrangementState, ClipEdge, ClipLook, ClipView, ContextTarget, DragPhase,
    LoopGrab, TrackView, WaveLook,
};
use super::nav_motion::{classify_wheel_nav, WheelNavIntent, WheelSource, PLAYHEAD_ZOOM_STEP};
use super::range::{draw_range_action_bar, draw_range_overlay, RangeBarAction, RangeSelection};
use super::tools::{
    draw_tool_bar, is_peek_click, resolve_body_drag_chord, ArrangeTool, DragChordMode,
};
use super::zones::{pick_clip_zone, y_to_gain_db, ClipZone, ClipZoneGeometry};

const DOCKED_ROOT: WidgetId = WidgetId::new("arrangement_docked");
const DOCKED_ROWS: WidgetId = DOCKED_ROOT.child(1);
const DOCKED_SPLITTER: WidgetId = DOCKED_ROOT.child(2);
const DOCKED_VBAR: WidgetId = DOCKED_ROOT.child(3);
const DOCKED_HBAR: WidgetId = DOCKED_ROOT.child(4);
const DOCKED_TOOLBAR: WidgetId = DOCKED_ROOT.child(5);
const DOCKED_MAKE_UNIQUE: WidgetId = DOCKED_ROOT.child(6);
const DOCKED_GLOBAL_RESTORE: WidgetId = DOCKED_ROOT.child(7);
const DOCKED_HEADER_ROOT: WidgetId = DOCKED_ROOT.child(20);
const DOCKED_FOLD_ROOT: WidgetId = DOCKED_ROOT.child(21);
const DOCKED_MUTE_ROOT: WidgetId = DOCKED_ROOT.child(22);
const DOCKED_SOLO_ROOT: WidgetId = DOCKED_ROOT.child(23);
const DOCKED_ARM_ROOT: WidgetId = DOCKED_ROOT.child(24);
const DOCKED_BACK_ROOT: WidgetId = DOCKED_ROOT.child(25);
const DOCKED_FREEZE_ROOT: WidgetId = DOCKED_ROOT.child(26);
const DOCKED_FLATTEN_ROOT: WidgetId = DOCKED_ROOT.child(27);
const DOCKED_TAKE_AUD_ROOT: WidgetId = DOCKED_ROOT.child(28);

const TOOLBAR_HEIGHT: f32 = 30.0;
const COLOR_RAIL_WIDTH: f32 = 4.0;
const MIN_STEP_PX: f64 = 12.0;
const MIN_CLIP_TITLE_PX: f32 = 34.0;
const MIN_CLIP_DETAIL_PX: f32 = 18.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MonitorModeView {
    #[default]
    Off,
    Auto,
    In,
}

impl MonitorModeView {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Auto => "Auto",
            Self::In => "In",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TakeLaneView {
    pub lane_index: usize,
    pub lane_id: u64,
    pub name: String,
    pub start: i64,
    pub end: i64,
    pub auditioned: bool,
    pub active_ranges: Vec<(i64, i64)>,
    pub color: Color,
}

/// Commercial R2 track view model with variable height, group folder hierarchy,
/// sub-lanes, PDC latency, and 3-fact playback arbitration.
#[derive(Clone, Debug, PartialEq)]
pub struct DockedTrackView {
    pub key: TrackKey,
    pub name: String,
    pub color: Color,
    pub color_label: String,
    pub selected: bool,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub monitor: MonitorModeView,
    pub gain: f32,
    pub pan: f32,
    pub kind: TrackKindView,
    pub group_depth: u16,
    pub folded: bool,
    pub height: f32,
    pub lanes: Vec<(LaneKind, f32)>,
    pub take_lanes: Vec<TakeLaneView>,
    pub latency: Option<LatencyBadgeView>,
    pub arbitration: TrackPlaybackArbitration,
    pub meter_db: Option<[f32; 2]>,
    pub frozen: bool,
}

impl DockedTrackView {
    pub fn from_track_view(track: &TrackView, color_label: impl Into<String>) -> Self {
        Self {
            key: TrackKey(track.id),
            name: track.name.clone(),
            color: track.color,
            color_label: color_label.into(),
            selected: track.selected,
            mute: track.mute,
            solo: track.solo,
            arm: false,
            monitor: MonitorModeView::Off,
            gain: track.gain,
            pan: track.pan,
            kind: TrackKindView::Audio,
            group_depth: 0,
            folded: false,
            height: DEFAULT_TRACK_HEIGHT,
            lanes: Vec::new(),
            take_lanes: Vec::new(),
            latency: None,
            arbitration: TrackPlaybackArbitration::arranger(),
            meter_db: None,
            frozen: false,
        }
    }

    pub fn to_track_band(&self) -> TrackBand {
        TrackBand {
            key: self.key,
            kind: self.kind,
            group_depth: self.group_depth,
            folded: self.folded,
            height: self.height,
            lanes: self.lanes.clone(),
        }
    }

    pub fn to_docked_track_info(&self) -> DockedTrackInfo {
        DockedTrackInfo {
            id: self.key.0,
            name: self.name.clone(),
            color: self.color,
            color_label: self.color_label.clone(),
            armed: self.arm,
            arbitration: self.arbitration,
        }
    }
}

/// Commercial R2 clip view model supporting `LINK`/`COPY`/`UNIQUE`, `ContainerClip`,
/// fades, loop length seams, clip gain, slip source window, and per-clip color (D31).
#[derive(Clone, Debug, PartialEq)]
pub struct DockedClipView {
    pub id: u64,
    pub track: TrackKey,
    pub lane: Option<LaneKind>,
    pub start: i64,
    pub end: i64,
    pub name: String,
    pub color: Color,
    pub color_label: String,
    pub selected: bool,
    pub look: ClipLook,
    pub wave: WaveLook,
    pub dimmed: bool,
    pub muted: bool,
    pub share: ShareView,
    pub pool_color: Option<Color>,
    pub container: Option<ContainerLook>,
    pub fade_in: FadeView,
    pub fade_out: FadeView,
    pub gain_db: f32,
    pub loop_len: Option<i64>,
    pub source_window: Option<(i64, i64)>,
}

impl DockedClipView {
    pub fn from_clip_view(
        clip: &ClipView,
        track: TrackKey,
        color: Color,
        color_label: impl Into<String>,
    ) -> Self {
        Self {
            id: clip.id,
            track,
            lane: None,
            start: clip.start,
            end: clip.end,
            name: clip.name.clone(),
            color,
            color_label: color_label.into(),
            selected: clip.selected,
            look: clip.look,
            wave: clip.wave.clone(),
            dimmed: clip.dimmed,
            muted: false,
            share: ShareView::Independent,
            pool_color: None,
            container: None,
            fade_in: FadeView::default(),
            fade_out: FadeView::default(),
            gain_db: 0.0,
            loop_len: None,
            source_window: None,
        }
    }
}

/// Borrowed view model for the integrated commercial Arranger + docked `Scene = Column` Launcher.
#[derive(Clone, Debug, PartialEq)]
pub struct DockedArrangementView<'a> {
    pub tracks: &'a [DockedTrackView],
    pub clips: &'a [DockedClipView],
    pub scenes: &'a [SceneColumn],
    pub viewport: Viewport,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub playhead: Option<i64>,
    pub play_start: i64,
    pub loop_range: Option<(i64, i64)>,
    pub loop_enabled: bool,
    pub content_ticks: f64,
    pub range_selection: Option<RangeSelection>,
    pub highlighted_pool: Option<u64>,
    pub show_toolbar: bool,
    pub header_width: f32,
    pub hint: Option<&'a str>,
}

/// Key-based actions emitted by `Ui::arrangement_docked`.
#[derive(Clone, Debug, PartialEq)]
pub enum DockedArrangementAction {
    Launcher(DockedLauncherAction),
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ZoomToSelection,
    FitProject,
    ScrollTimeline {
        left_ticks: f64,
    },
    ScrollRows {
        top_px: f32,
    },
    ResizeTrackHeight {
        track: TrackKey,
        height: f32,
    },
    ScaleAllTrackHeights {
        factor: f32,
    },
    ResizeLauncherDock {
        width_px: f32,
    },
    SetLauncherDockMode(LauncherDockMode),
    SetTool(ArrangeTool),
    ClickTrack {
        track: TrackKey,
        modifiers: Modifiers,
    },
    ToggleFoldGroup {
        track: TrackKey,
    },
    ToggleMute {
        track: TrackKey,
    },
    ToggleSolo {
        track: TrackKey,
        modifiers: Modifiers,
    },
    ToggleArm {
        track: TrackKey,
    },
    ReturnTrackToArranger {
        track: TrackKey,
    },
    ReturnAllToArranger,
    ClickClip {
        clip: u64,
        modifiers: Modifiers,
    },
    ClickEmpty {
        track: Option<usize>,
        tick: f64,
        modifiers: Modifiers,
    },
    Marquee {
        tick_from: f64,
        tick_to: f64,
        row_from: usize,
        row_to: usize,
        modifiers: Modifiers,
    },
    OpenClip {
        clip: u64,
    },
    StepInsideContainer {
        container_id: u64,
        clip: u64,
    },
    PeekClip {
        clip: u64,
    },
    MakeClipUnique {
        clip: u64,
    },
    ClipDrag {
        clip: u64,
        mode: DragChordMode,
        phase: DragPhase,
        delta_ticks: f64,
        target_track: TrackKey,
        modifiers: Modifiers,
    },
    Trim {
        clip: u64,
        edge: ClipEdge,
        phase: DragPhase,
        tick: f64,
        modifiers: Modifiers,
    },
    Fade {
        clip: u64,
        edge: ClipEdge,
        phase: DragPhase,
        ticks: i64,
        curve_edit: bool,
        curve_delta: f32,
    },
    LoopLen {
        clip: u64,
        phase: DragPhase,
        loop_ticks: i64,
    },
    Slip {
        clip: u64,
        phase: DragPhase,
        delta_ticks: f64,
    },
    ClipGain {
        clip: u64,
        phase: DragPhase,
        gain_db: f32,
    },
    SetRangeSelection(RangeSelection),
    ClearRangeSelection,
    RangeAction {
        action: RangeBarAction,
        range: RangeSelection,
    },
    SliceClip {
        clip: u64,
        tick: f64,
    },
    EraseClip {
        clip: u64,
    },
    DrawClip {
        track: TrackKey,
        start_tick: f64,
        end_tick: f64,
        phase: DragPhase,
    },
    ContextMenu {
        target: ContextTarget,
        at: Point,
    },
    RenameTrack {
        track: TrackKey,
    },
    Loop {
        grab: LoopGrab,
        phase: DragPhase,
        from_tick: f64,
        to_tick: f64,
        modifiers: Modifiers,
    },
    ToggleFreezeTrack {
        track: TrackKey,
    },
    SwipeCompRange {
        track: TrackKey,
        lane_index: usize,
        start_tick: i64,
        end_tick: i64,
    },
    SetAuditionTakeLane {
        track: TrackKey,
        lane_index: Option<usize>,
    },
    FlattenComp {
        track: TrackKey,
    },
}

/// Rendered geometry and emitted actions from `Ui::arrangement_docked`.
#[derive(Clone, Debug, PartialEq)]
pub struct DockedArrangementOutput {
    pub actions: Vec<DockedArrangementAction>,
    pub layout: DockedArrangementLayout,
    pub bands: TrackBands,
    pub header_rects: Vec<(TrackKey, Rect)>,
    pub launcher_output: DockedLauncherOutput,
    pub clip_rects: Vec<(u64, Rect)>,
    pub lane_rects: Vec<(TrackKey, LaneKind, Rect)>,
    pub override_scrim_rects: Vec<(TrackKey, Rect)>,
    pub back_to_arranger_rects: Vec<(TrackKey, Rect)>,
    pub range_rect: Option<Rect>,
    pub range_bar_rect: Option<Rect>,
    pub make_unique_rect: Option<Rect>,
    pub overridden_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DrawnClipHit {
    id: u64,
    track: TrackKey,
    band: usize,
    start: i64,
    end: i64,
    container_id: Option<u64>,
    loop_len: Option<i64>,
    selected: bool,
    geom: ClipZoneGeometry,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DrawnTakeLaneHit {
    track: TrackKey,
    lane_index: usize,
    rect: Rect,
    start: i64,
    end: i64,
}

#[derive(Clone, Debug, PartialEq)]
enum ActiveDockedDrag {
    TakeSwipe {
        track: TrackKey,
        lane_index: usize,
        from_tick: f64,
        start_clamp: i64,
        end_clamp: i64,
        press_at: Point,
        seen: Point,
        began: bool,
    },
    Clip {
        clip: u64,
        track: TrackKey,
        start: i64,
        end: i64,
        container_id: Option<u64>,
        zone: ClipZone,
        rect: Rect,
        press_at: Point,
        press_tick: f64,
        seen: Point,
        began: bool,
        double_clicked: bool,
        opened_on_press: bool,
        last_chord: DragChordMode,
    },
    Empty {
        press_tick: f64,
        press_at: Point,
        seen: Point,
        began: bool,
    },
    Range {
        from_tick: f64,
        from_band: usize,
        press_at: Point,
        seen: Point,
        began: bool,
    },
    Draw {
        track: TrackKey,
        from_tick: f64,
        press_at: Point,
        seen: Point,
        began: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct DockedGestureState {
    shown: Vec<DrawnClipHit>,
    active: Option<ActiveDockedDrag>,
    splitter_start_x: Option<(f32, f32)>,
    last_now: Option<f64>,
}

impl Ui {
    /// Renders the full commercial Bitwig-style Arrangement page with integrated
    /// docked `Scene = Column` Clip Launcher sharing `TrackBands` and `scroll_rows()` 1:1.
    pub fn arrangement_docked(
        &mut self,
        rect: Rect,
        view: &DockedArrangementView,
        state: &mut ArrangementState,
    ) -> DockedArrangementOutput {
        let mut actions = Vec::new();
        let palette = self.theme().palette;
        let rect = crate::layout::tidy(rect);

        let raw_bands: Vec<TrackBand> = view
            .tracks
            .iter()
            .map(DockedTrackView::to_track_band)
            .collect();
        let bands = TrackBands::from_hierarchy(&raw_bands);
        let overridden_count = view
            .tracks
            .iter()
            .filter(|t| t.arbitration.is_overridden())
            .count();

        let body_rect = if view.show_toolbar && rect.height > TOOLBAR_HEIGHT + 60.0 {
            let (bar, rest) = split_top(rect, TOOLBAR_HEIGHT);
            fill(self, bar, palette.surface_panel);
            fill(self, bottom_line(bar), palette.border_subtle);
            let tool_w = 270.0_f32.min((bar.width - 16.0).max(0.0));
            let tool_rect = Rect::new(bar.x + SPACE_2, bar.y + 3.0, tool_w, 24.0);
            if let Some(next_tool) = draw_tool_bar(self, DOCKED_TOOLBAR, tool_rect, state.tool) {
                state.tool = next_tool;
                actions.push(DockedArrangementAction::SetTool(next_tool));
            }
            if overridden_count > 0 && bar.width > tool_w + 150.0 {
                let restore_w = 180.0_f32.min((bar.width - tool_w - 24.0).max(0.0));
                let restore_rect = Rect::new(
                    (bar.right() - restore_w - SPACE_2).round(),
                    bar.y + 3.0,
                    restore_w,
                    24.0,
                );
                if let Some(resp) = draw_global_restore_cue(
                    self,
                    DOCKED_GLOBAL_RESTORE,
                    restore_rect,
                    overridden_count,
                ) {
                    if resp.clicked {
                        actions.push(DockedArrangementAction::ReturnAllToArranger);
                    }
                }
            }
            rest
        } else {
            rect
        };

        let header_w = if view.header_width.is_finite() && view.header_width > 0.0 {
            view.header_width
        } else {
            self.theme().layout.track_header_width
        };
        let layout = docked_arrangement_layout(
            body_rect,
            header_w,
            state.launcher.mode,
            state.launcher.dock_width,
        );

        if !layout.splitter.is_empty() {
            let split_hit = self.interact(DOCKED_SPLITTER, layout.splitter);
            if split_hit.hovered || split_hit.active {
                self.request_cursor(CursorIcon::ResizeHorizontal);
            }
            if split_hit.pressed {
                if let Some(pt) = self.pointer().and_then(finite) {
                    state.docked_gesture.splitter_start_x = Some((pt.x, state.launcher.dock_width));
                }
            } else if split_hit.active {
                if let (Some((start_x, start_w)), Some(pt)) = (
                    state.docked_gesture.splitter_start_x,
                    self.pointer().and_then(finite),
                ) {
                    let min_w = DOCKED_SCENE_WIDTH + DOCKED_STOP_WIDTH;
                    let next_w = (start_w + (pt.x - start_x)).max(min_w).round();
                    if (next_w - state.launcher.dock_width).abs() >= 1.0 {
                        state.launcher.dock_width = next_w;
                        actions
                            .push(DockedArrangementAction::ResizeLauncherDock { width_px: next_w });
                    }
                }
            } else if split_hit.released || split_hit.cancelled {
                state.docked_gesture.splitter_start_x = None;
            }
        }

        self.process_docked_shortcuts(view, &layout, state, &mut actions);

        let total_rows_h = bands.total();
        let max_scroll_y = (total_rows_h - layout.rows.height).max(0.0);
        if !state.vertical.offset.is_finite() {
            state.vertical.offset = 0.0;
        } else {
            state.vertical.offset = state.vertical.offset.clamp(0.0, max_scroll_y);
        }

        // Register DOCKED_ROWS ONCE before any floating overlays (range bar / make-unique banner)
        // so overlay buttons sit above DOCKED_ROWS in hit-region z-order.
        let timeline_hit = self.interact(DOCKED_ROWS, layout.rows);
        let timeline_menu = self.interact_button(DOCKED_ROWS, layout.rows, Button::Secondary);
        let mac = cfg!(target_os = "macos");
        if timeline_hit.wheel != 0.0 || timeline_hit.wheel_x != 0.0 {
            let intent = classify_wheel_nav(
                timeline_hit.wheel_x,
                timeline_hit.wheel,
                timeline_hit.modifiers,
                mac,
                WheelSource::Line,
            );
            match intent {
                WheelNavIntent::ZoomAtCursor { log_factor } => {
                    let anchor = self
                        .pointer()
                        .and_then(finite)
                        .map_or(layout.rows.width * 0.5, |p| p.x - layout.rows.x);
                    let factor = log_factor.exp();
                    actions.push(DockedArrangementAction::Zoom {
                        anchor_px: anchor,
                        factor,
                    });
                }
                WheelNavIntent::TrackHeightZoom { factor, all_tracks } => {
                    if all_tracks {
                        actions.push(DockedArrangementAction::ScaleAllTrackHeights { factor });
                    } else if let Some(pt) = self.pointer().and_then(finite) {
                        let cy = pt.y - layout.rows.y + state.vertical.offset;
                        if let Some((band_idx, _)) = bands.row_at(cy) {
                            if let Some(metric) = bands.metrics_at(band_idx) {
                                let next_h =
                                    super::bands::clamp_track_height(metric.height * factor);
                                actions.push(DockedArrangementAction::ResizeTrackHeight {
                                    track: metric.track_id,
                                    height: next_h,
                                });
                            }
                        }
                    }
                }
                WheelNavIntent::PanHorizontal { dx_px } => {
                    let moved = view.viewport.scroll_px(
                        dx_px,
                        view.content_ticks,
                        f64::from(layout.rows.width),
                    );
                    if moved.left != view.viewport.left {
                        actions.push(DockedArrangementAction::ScrollTimeline {
                            left_ticks: moved.left,
                        });
                    }
                }
                WheelNavIntent::ScrollRows { dy_px } => {
                    let next = (state.vertical.offset + dy_px as f32).clamp(0.0, max_scroll_y);
                    if (next - state.vertical.offset).abs() >= 0.5 {
                        state.vertical.offset = next;
                        actions.push(DockedArrangementAction::ScrollRows { top_px: next });
                    }
                }
                WheelNavIntent::None => {}
            }
        }

        let now = self.now();
        let dt = state
            .docked_gesture
            .last_now
            .map_or(0.0, |prev| (now - prev).max(0.0));
        state.docked_gesture.last_now = Some(now);
        if state.nav_motion.is_active() && dt > 0.0 {
            let step = state.nav_motion.step(dt);
            if step.dx_px != 0.0 {
                let moved = view.viewport.scroll_px(
                    step.dx_px,
                    view.content_ticks,
                    f64::from(layout.rows.width),
                );
                if moved.left != view.viewport.left {
                    actions.push(DockedArrangementAction::ScrollTimeline {
                        left_ticks: moved.left,
                    });
                }
            }
            if step.dy_px != 0.0 {
                let next = (state.vertical.offset + step.dy_px as f32).clamp(0.0, max_scroll_y);
                if (next - state.vertical.offset).abs() >= 0.5 {
                    state.vertical.offset = next;
                    actions.push(DockedArrangementAction::ScrollRows { top_px: next });
                }
            }
            if (step.zoom_factor - 1.0).abs() > 1.0e-6 {
                actions.push(DockedArrangementAction::Zoom {
                    anchor_px: step.zoom_anchor_px,
                    factor: step.zoom_factor,
                });
            }
        }

        let vbar_resp = self.scrollbar(
            DOCKED_VBAR,
            layout.vbar,
            Axis::Vertical,
            total_rows_h,
            layout.rows.height,
            &mut state.vertical,
        );
        if let Some(top_px) = vbar_resp.changed {
            actions.push(DockedArrangementAction::ScrollRows { top_px });
        }

        let scale = super::frame::sane_scale(view.viewport);
        state.horizontal.offset = super::frame::pixels(view.viewport.px_to_tick(0.0) * scale);
        let hbar_resp = self.scrollbar(
            DOCKED_HBAR,
            layout.hbar,
            Axis::Horizontal,
            super::frame::pixels(view.content_ticks * scale),
            layout.rows.width,
            &mut state.horizontal,
        );
        if let Some(offset) = hbar_resp.changed {
            actions.push(DockedArrangementAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }

        let scroll_y = state.scroll_rows().round();
        let visible_bands = bands.visible(scroll_y, layout.rows.height);

        let dark = self.theme().is_dark();
        fill(self, layout.headers, palette.surface_panel);
        fill(self, layout.rows, palette.surface_canvas);
        fill(self, layout.ruler, palette.ruler_background);
        fill(
            self,
            layout.loop_bar,
            palette
                .shell_inset
                .with_alpha(if dark { 0.85 } else { 0.72 }),
        );
        if let Some((a, b)) = view.loop_range {
            let (start, end) = (a.min(b), a.max(b));
            if start != end && !layout.loop_bar.is_empty() {
                let x0 = (layout.rows.x + view.viewport.tick_to_px(start as f64)).round();
                let x1 = (layout.rows.x + view.viewport.tick_to_px(end as f64)).round();
                let (fill_color, edge_color) = if view.loop_enabled {
                    (
                        palette.loop_edge.with_alpha(if dark { 0.28 } else { 0.24 }),
                        palette.loop_edge,
                    )
                } else {
                    (palette.loop_fill_off, palette.loop_edge_off)
                };
                let bar_clip = Rect::new(
                    layout.rows.x,
                    layout.loop_bar.y,
                    layout.rows.width,
                    layout.loop_bar.height,
                );
                let brace = Rect::new(
                    x0,
                    layout.loop_bar.y + 1.5,
                    (x1 - x0).max(2.0),
                    (layout.loop_bar.height - 3.0).max(4.0),
                );
                if !brace.intersect(bar_clip).is_empty() {
                    self.push_clip(bar_clip);
                    let br = (brace.height * 0.5).min(4.0);
                    self.scene().push(Command::Rect {
                        rect: brace,
                        radius: br,
                        color: fill_color,
                    });
                    if brace.width > 8.0 {
                        self.scene().push(Command::Rect {
                            rect: Rect::new(
                                brace.x + br,
                                brace.y + 0.5,
                                (brace.width - 2.0 * br).max(0.0),
                                1.0,
                            ),
                            radius: 0.0,
                            color: palette.highlight.with_alpha(if dark { 0.16 } else { 0.55 }),
                        });
                    }
                    self.scene().push(Command::Outline {
                        rect: brace,
                        radius: br,
                        width: 1.0,
                        color: edge_color.with_alpha(0.85),
                    });
                    for cap_x in [brace.x, (brace.right() - 2.5).max(brace.x)] {
                        self.scene().push(Command::Rect {
                            rect: Rect::new(cap_x, brace.y, 2.5_f32.min(brace.width), brace.height),
                            radius: 1.25,
                            color: edge_color,
                        });
                    }
                    self.pop_clip();
                }
            }
        }
        fill(self, layout.corner, palette.ruler_background);
        fill(
            self,
            right_line(layout.headers),
            palette
                .border_subtle
                .with_alpha(if dark { 0.55 } else { 0.65 }),
        );
        fill(
            self,
            bottom_line(layout.ruler),
            palette.border_subtle.with_alpha(0.45),
        );
        fill(
            self,
            bottom_line(layout.loop_bar),
            palette
                .border_subtle
                .with_alpha(if dark { 0.72 } else { 0.80 }),
        );

        if !layout.loop_bar.is_empty() {
            let loop_ctx = super::loops::LoopBarContext {
                loop_bar: layout.loop_bar,
                rows: layout.rows,
                viewport: view.viewport,
                loop_range: view.loop_range,
            };
            for act in super::loops::run_ctx(self, &loop_ctx, state) {
                if let ArrangementAction::Loop {
                    grab,
                    phase,
                    from_tick,
                    to_tick,
                    modifiers,
                } = act
                {
                    actions.push(DockedArrangementAction::Loop {
                        grab,
                        phase,
                        from_tick,
                        to_tick,
                        modifiers,
                    });
                }
            }
        }

        if !layout.splitter.is_empty() {
            fill(
                self,
                layout.splitter,
                palette
                    .shell_base
                    .with_alpha(if dark { 0.85 } else { 0.75 }),
            );
            let grip_h = 28.0_f32.min((layout.splitter.height - 16.0).max(0.0));
            if grip_h >= 6.0 {
                let grip = Rect::new(
                    (layout.splitter.center().x - 1.5).round(),
                    (layout.splitter.center().y - grip_h * 0.5).round(),
                    3.0,
                    grip_h,
                );
                self.scene().push(Command::Rect {
                    rect: grip,
                    radius: RADIUS_PILL,
                    color: palette.border_strong.with_alpha(0.55),
                });
            }
        }

        let track_map: HashMap<TrackKey, &DockedTrackView> =
            view.tracks.iter().map(|t| (t.key, t)).collect();

        let active_pool = view.highlighted_pool.or_else(|| {
            view.clips
                .iter()
                .find(|c| c.selected && c.share.is_linked())
                .and_then(|c| c.share.pool_id())
        });

        let docked_tracks: Vec<DockedTrackInfo> = view
            .tracks
            .iter()
            .map(DockedTrackView::to_docked_track_info)
            .collect();
        let launcher_view = DockedLauncherView {
            tracks: &docked_tracks,
            scenes: view.scenes,
            bands: &bands,
            vertical_offset: scroll_y,
            header_height: layout.launcher_header.height,
            highlighted_pool: active_pool,
            hint: view.hint,
        };
        let launcher_output = if !layout.launcher_rows.is_empty() {
            self.docked_launcher(
                layout.launcher_header,
                layout.launcher_rows,
                Some(layout.launcher_hbar),
                &launcher_view,
                &mut state.launcher,
            )
        } else {
            DockedLauncherOutput {
                overridden_count,
                ..DockedLauncherOutput::default()
            }
        };
        for act in &launcher_output.actions {
            match *act {
                DockedLauncherAction::ScrollVertical { delta_px } => {
                    let next = (state.vertical.offset + delta_px).clamp(0.0, max_scroll_y);
                    if (next - state.vertical.offset).abs() >= 0.5 {
                        state.vertical.offset = next;
                        actions.push(DockedArrangementAction::ScrollRows { top_px: next });
                    }
                }
                DockedLauncherAction::ReturnAllToArranger => {
                    actions.push(DockedArrangementAction::ReturnAllToArranger);
                }
                DockedLauncherAction::ReturnToArranger(track_id) => {
                    actions.push(DockedArrangementAction::ReturnTrackToArranger {
                        track: TrackKey(track_id),
                    });
                }
                other => actions.push(DockedArrangementAction::Launcher(other)),
            }
        }

        let mut header_rects = Vec::new();
        let mut back_to_arranger_rects = Vec::new();
        let mut lane_rects = Vec::new();
        let header_clip = Rect::new(
            layout.headers.x,
            layout.rows.y,
            layout.headers.width,
            layout.rows.height,
        );
        if !visible_bands.is_empty() && !header_clip.is_empty() {
            self.push_clip(header_clip);
            for band_idx in visible_bands.clone() {
                if let Some(band) = bands.band(band_idx) {
                    if band.kind.is_group() {
                        if let Some(track) = track_map.get(&band.key) {
                            let indent = self.theme().group_indent(band.group_depth);
                            if let Some(span) = bands.group_span_rect(
                                band_idx,
                                layout.headers.x + indent,
                                3.0,
                                scroll_y,
                                layout.rows.y,
                            ) {
                                fill(
                                    self,
                                    span.intersect(header_clip),
                                    track.color.with_alpha(0.6),
                                );
                            }
                        }
                    }
                }
            }
            for band_idx in visible_bands.clone() {
                let Some(metric) = bands.metrics_at(band_idx) else {
                    continue;
                };
                let Some(track) = track_map.get(&metric.track_id) else {
                    continue;
                };
                let h_rect = bands.band_rect(
                    band_idx,
                    layout.headers.x,
                    layout.headers.width,
                    scroll_y,
                    layout.rows.y,
                );
                header_rects.push((track.key, h_rect));
                let back_rect =
                    self.draw_docked_track_header(h_rect, band_idx, track, &metric, &mut actions);
                if let Some(r) = back_rect {
                    back_to_arranger_rects.push((track.key, r));
                }
                for (lane_idx, &(lane_kind, _)) in track.lanes.iter().enumerate() {
                    if let Some(l_rect) = bands.lane_rect(
                        band_idx,
                        lane_idx,
                        layout.headers.x,
                        layout.headers.width,
                        scroll_y,
                        layout.rows.y,
                    ) {
                        fill(self, l_rect, palette.shell_inset);
                        fill(self, bottom_line(l_rect), palette.border_subtle);
                        let indent = self.theme().group_indent(metric.group_depth + 1);
                        let lbl = Rect::new(
                            l_rect.x + indent + SPACE_2,
                            l_rect.y,
                            (l_rect.width - indent - 2.0 * SPACE_2).max(0.0),
                            l_rect.height,
                        );
                        if let LaneKind::Take(take_id) = lane_kind {
                            if let Some(take) =
                                track.take_lanes.iter().find(|t| t.lane_id == take_id)
                            {
                                let aud_w = 34.0_f32.min(lbl.width);
                                let name_r = Rect::new(
                                    lbl.x,
                                    lbl.y,
                                    (lbl.width - aud_w - SPACE_1).max(0.0),
                                    lbl.height,
                                );
                                self.label(
                                    name_r,
                                    &take.name,
                                    TEXT_10,
                                    palette.text_secondary,
                                    Align::Start,
                                );
                                if aud_w >= 24.0 && l_rect.height >= 18.0 {
                                    let aud_r = Rect::new(
                                        lbl.right() - aud_w,
                                        l_rect.y + 3.0,
                                        aud_w,
                                        (l_rect.height - 6.0).min(18.0),
                                    );
                                    if self
                                        .toggle(
                                            DOCKED_TAKE_AUD_ROOT.keyed(take.lane_id),
                                            aud_r,
                                            "Aud",
                                            take.auditioned,
                                        )
                                        .clicked
                                    {
                                        actions.push(
                                            DockedArrangementAction::SetAuditionTakeLane {
                                                track: track.key,
                                                lane_index: if take.auditioned {
                                                    None
                                                } else {
                                                    Some(take.lane_index)
                                                },
                                            },
                                        );
                                    }
                                }
                                continue;
                            }
                        }
                        let caption = format!("{} #{}", lane_kind.kind_label(), lane_kind.id());
                        self.label(lbl, &caption, TEXT_10, palette.text_muted, Align::Start);
                    }
                }
            }
            self.pop_clip();
        }

        let mut clip_rects = Vec::new();
        let mut override_scrim_rects = Vec::new();
        let mut drawn_hits = Vec::new();
        let mut drawn_take_lanes = Vec::new();
        let marks = ruler(view.viewport, f64::from(layout.rows.width), view.meters);

        if !layout.rows.is_empty() {
            self.push_clip(layout.rows);
            draw_alternating_bars(self, layout.rows, view.viewport, view.meters, &marks);
            let bar_line_color = palette
                .grid_bar_line
                .with_alpha(if dark { 0.42 } else { 0.44 });
            let beat_line_color = palette.grid_line.with_alpha(if dark { 0.22 } else { 0.26 });
            for mark in &marks {
                let x = (layout.rows.x + view.viewport.tick_to_px(mark.tick as f64)).round();
                if x >= layout.rows.x && x + 1.0 <= layout.rows.right() {
                    let color = if mark.level == RulerLevel::Bar {
                        bar_line_color
                    } else {
                        beat_line_color
                    };
                    fill(
                        self,
                        Rect::new(x, layout.rows.y, 1.0, layout.rows.height),
                        color,
                    );
                }
            }
            let row_sep = palette
                .border_subtle
                .with_alpha(if dark { 0.36 } else { 0.48 });
            for band_idx in visible_bands.clone() {
                let Some(metric) = bands.metrics_at(band_idx) else {
                    continue;
                };
                let main_rect = bands.band_rect(
                    band_idx,
                    layout.rows.x,
                    layout.rows.width,
                    scroll_y,
                    layout.rows.y,
                );
                fill(self, bottom_line(main_rect), row_sep);
                if let Some(track) = track_map.get(&metric.track_id) {
                    for (lane_idx, &(lane_kind, _)) in track.lanes.iter().enumerate() {
                        if let Some(l_rect) = bands.lane_rect(
                            band_idx,
                            lane_idx,
                            layout.rows.x,
                            layout.rows.width,
                            scroll_y,
                            layout.rows.y,
                        ) {
                            fill(self, l_rect, palette.shell_inset.with_alpha(0.38));
                            fill(self, bottom_line(l_rect), row_sep);
                            lane_rects.push((track.key, lane_kind, l_rect));
                            if let LaneKind::Take(take_id) = lane_kind {
                                if let Some(take) =
                                    track.take_lanes.iter().find(|t| t.lane_id == take_id)
                                {
                                    let x0 = (layout.rows.x
                                        + view.viewport.tick_to_px(take.start as f64))
                                    .round();
                                    let x1 = (layout.rows.x
                                        + view.viewport.tick_to_px(take.end as f64))
                                    .round()
                                    .max(x0 + 1.0);
                                    let full_bar = Rect::new(
                                        x0,
                                        l_rect.y + 3.0,
                                        x1 - x0,
                                        (l_rect.height - 6.0).max(6.0),
                                    )
                                    .intersect(l_rect);
                                    if !full_bar.is_empty() {
                                        let tr = 4.0_f32
                                            .min(full_bar.height * 0.4)
                                            .min(full_bar.width * 0.5);
                                        self.scene().push(Command::Rect {
                                            rect: full_bar,
                                            radius: tr,
                                            color: take.color.with_alpha(0.18),
                                        });
                                        self.scene().push(Command::Outline {
                                            rect: full_bar,
                                            radius: tr,
                                            width: 1.0,
                                            color: take.color.with_alpha(0.36),
                                        });
                                    }
                                    for &(seg_s, seg_e) in &take.active_ranges {
                                        let sx0 = (layout.rows.x
                                            + view.viewport.tick_to_px(seg_s as f64))
                                        .round();
                                        let sx1 = (layout.rows.x
                                            + view.viewport.tick_to_px(seg_e as f64))
                                        .round()
                                        .max(sx0 + 1.0);
                                        let seg_r = Rect::new(
                                            sx0,
                                            l_rect.y + 2.0,
                                            sx1 - sx0,
                                            (l_rect.height - 4.0).max(6.0),
                                        )
                                        .intersect(l_rect);
                                        if !seg_r.is_empty() {
                                            let sr = 4.0_f32
                                                .min(seg_r.height * 0.4)
                                                .min(seg_r.width * 0.5);
                                            self.scene().push(Command::Rect {
                                                rect: seg_r,
                                                radius: sr,
                                                color: take.color.with_alpha(0.68),
                                            });
                                            self.scene().push(Command::Rect {
                                                rect: Rect::new(
                                                    seg_r.x + 1.0,
                                                    seg_r.y,
                                                    (seg_r.width - 2.0).max(0.0),
                                                    2.0,
                                                ),
                                                radius: 1.0,
                                                color: take.color,
                                            });
                                            self.scene().push(Command::Outline {
                                                rect: seg_r,
                                                radius: sr,
                                                width: 1.0,
                                                color: palette.highlight.with_alpha(0.42),
                                            });
                                        }
                                    }
                                    drawn_take_lanes.push(DrawnTakeLaneHit {
                                        track: track.key,
                                        lane_index: take.lane_index,
                                        rect: l_rect,
                                        start: take.start,
                                        end: take.end,
                                    });
                                }
                            }
                        }
                    }
                }
            }

            let pointer = self.pointer().and_then(finite);
            for (clip_idx, clip) in view.clips.iter().enumerate() {
                if clip.start >= clip.end {
                    continue;
                }
                let Some(band_idx) = bands.index_of(clip.track) else {
                    continue;
                };
                if !visible_bands.contains(&band_idx) {
                    continue;
                }
                let band_rect = bands.band_rect(
                    band_idx,
                    layout.rows.x,
                    layout.rows.width,
                    scroll_y,
                    layout.rows.y,
                );
                let left = (layout.rows.x + view.viewport.tick_to_px(clip.start as f64)).round();
                let right = (layout.rows.x + view.viewport.tick_to_px(clip.end as f64))
                    .round()
                    .max(left + 1.0);
                let clip_rect = Rect::new(
                    left,
                    band_rect.y + CLIP_INSET,
                    right - left,
                    (band_rect.height - 2.0 * CLIP_INSET).max(8.0),
                );
                let visible = clip_rect.intersect(layout.rows);
                if visible.is_empty() {
                    continue;
                }
                // Compute unoccluded width before any subsequent overlapping clip on the same track.
                let mut exposed_right = visible.right();
                for later in &view.clips[clip_idx + 1..] {
                    if later.track == clip.track
                        && later.start > clip.start
                        && later.start < clip.end
                    {
                        let next_left =
                            (layout.rows.x + view.viewport.tick_to_px(later.start as f64)).round();
                        if next_left > visible.x {
                            exposed_right = exposed_right.min(next_left);
                        }
                    }
                }
                let exposed_w = (exposed_right - visible.x).max(0.0);
                let show_detail =
                    visible.width >= MIN_CLIP_DETAIL_PX && exposed_w >= MIN_CLIP_DETAIL_PX;

                let track_overridden = track_map
                    .get(&clip.track)
                    .is_some_and(|t| t.arbitration.is_overridden());
                let effective_dim = clip.dimmed || track_overridden;
                let dim_mul = if effective_dim { DIMMED_ALPHA } else { 1.0 };
                let base_color = if clip.muted {
                    clip.color.mix(palette.shell_base, 0.55)
                } else {
                    clip.color
                };
                let clip_radius = self
                    .theme()
                    .radius(RADIUS_CONTROL)
                    .min(clip_rect.width * 0.5)
                    .min(clip_rect.height * 0.5);

                if clip.selected && !effective_dim && clip_rect.width >= 6.0 {
                    self.scene().push(Command::Shadow {
                        rect: clip_rect,
                        radius: clip_radius,
                        blur: 7.0,
                        spread: 1.0,
                        offset: Point::new(0.0, 0.0),
                        color: palette
                            .accent_selection
                            .with_alpha(if dark { 0.36 } else { 0.24 }),
                    });
                } else if clip.look == ClipLook::Normal && !effective_dim && clip_rect.width >= 6.0
                {
                    self.scene().push(Command::Shadow {
                        rect: clip_rect,
                        radius: clip_radius,
                        blur: 3.0,
                        spread: 0.0,
                        offset: Point::new(0.0, 1.0),
                        color: palette.shadow.with_alpha(if dark { 0.26 } else { 0.06 }),
                    });
                }

                let (body_fill, header_top, header_bot) = match clip.look {
                    ClipLook::Normal => (
                        base_color.with_alpha(0.18 * dim_mul),
                        base_color.with_alpha((if dark { 0.40 } else { 0.38 }) * dim_mul),
                        base_color.with_alpha((if dark { 0.30 } else { 0.28 }) * dim_mul),
                    ),
                    ClipLook::Missing => (
                        palette
                            .missing_fill
                            .with_alpha(palette.missing_fill.a * dim_mul),
                        palette.missing_fill.with_alpha(0.32 * dim_mul),
                        palette.missing_fill.with_alpha(0.22 * dim_mul),
                    ),
                };

                self.scene().push(Command::PushRoundedClip {
                    rect: clip_rect,
                    radius: clip_radius,
                });

                if clip.look == ClipLook::Normal {
                    self.scene().push(Command::Rect {
                        rect: visible,
                        radius: 0.0,
                        color: palette
                            .surface_panel
                            .with_alpha((if dark { 0.52 } else { 0.62 }) * dim_mul),
                    });
                }
                fill(self, visible, body_fill);

                if clip.container.is_none() {
                    let header_h = CLIP_NAME_HEIGHT.min(clip_rect.height);
                    let header_bar = Rect::new(clip_rect.x, clip_rect.y, clip_rect.width, header_h);
                    if !header_bar.intersect(visible).is_empty() {
                        self.scene().push(Command::Gradient {
                            rect: header_bar,
                            radius: 0.0,
                            top: header_top,
                            bottom: header_bot,
                        });
                        fill(
                            self,
                            Rect::new(visible.x, clip_rect.y + header_h - 1.0, visible.width, 1.0)
                                .intersect(visible),
                            base_color.with_alpha(0.24 * dim_mul),
                        );
                    }
                    if clip_rect.width >= 6.0 {
                        let strip = Rect::new(clip_rect.x, clip_rect.y, 3.0, clip_rect.height)
                            .intersect(visible);
                        fill(self, strip, base_color.with_alpha(0.92 * dim_mul));
                    }
                    if visible.width > 4.0 {
                        fill(
                            self,
                            Rect::new(visible.x, clip_rect.y + 0.5, visible.width, 1.0),
                            palette
                                .highlight
                                .with_alpha((if dark { 0.14 } else { 0.48 }) * dim_mul),
                        );
                    }
                }

                if let Some(container) = &clip.container {
                    draw_container_frame(self, clip_rect, visible, container, clip.selected);
                } else if clip.look == ClipLook::Normal && show_detail {
                    let ink = base_color.mix(
                        palette.text_primary,
                        if dark { 0.24 } else { WAVE_MIX * 0.85 },
                    );
                    let ink = ink.with_alpha(ink.a * dim_mul);
                    self.draw_docked_clip_wave(layout.rows, clip, clip_rect, view.viewport, ink);
                }

                if show_detail {
                    if let Some(loop_len) = clip.loop_len {
                        draw_loop_seams(
                            self, clip_rect, visible, clip.start, clip.end, loop_len, scale,
                        );
                    }
                }
                let hovered = pointer.is_some_and(|p| visible.contains(p));
                if show_detail {
                    draw_fade_overlays(
                        self,
                        clip_rect,
                        visible,
                        clip.fade_in,
                        clip.fade_out,
                        scale,
                        hovered || clip.selected,
                    );
                    draw_gain_strip(self, clip_rect, visible, clip.gain_db, false);
                }

                self.scene().push(Command::PopClip);

                if clip.container.is_none() {
                    let edge = if clip.selected {
                        palette.accent_selection
                    } else if clip.look == ClipLook::Missing {
                        palette.text_disabled
                    } else {
                        base_color.with_alpha(if dark { 0.56 } else { 0.50 })
                    };
                    self.scene().push(Command::Outline {
                        rect: clip_rect,
                        radius: clip_radius,
                        width: if clip.selected { 2.0 } else { 1.0 },
                        color: edge.with_alpha(edge.a * dim_mul),
                    });
                }

                let alias_highlighted =
                    active_pool.is_some() && clip.share.pool_id() == active_pool;
                let badge = ClipLinkBadge {
                    share: clip.share,
                    pool_color: clip.pool_color,
                    alias_highlighted,
                };
                let badge_w = if show_detail {
                    draw_link_decorations(self, clip_rect, visible, &badge, clip.color)
                } else {
                    0.0
                };

                // Suppress cramped 2-letter stubs on narrow or occluded clips (readable threshold >= 34px).
                let title_min = MIN_CLIP_LABEL_PX.max(MIN_CLIP_TITLE_PX);
                if visible.width >= title_min && exposed_w >= title_min {
                    let mut title = one_line(&clip.name);
                    if clip.muted {
                        title.push_str(" [M]");
                    }
                    if let Some(container) = &clip.container {
                        title = format!("{title} ({})", container.child_count);
                    }
                    let left_pad = if visible.x <= clip_rect.x + 1.0 {
                        SPACE_1 + 3.0
                    } else {
                        SPACE_1
                    };
                    let usable_w = visible.width.min(exposed_w);
                    let label_w = (usable_w - left_pad - SPACE_1 - badge_w).max(0.0);
                    if label_w >= 24.0 {
                        let label_rect = Rect::new(
                            visible.x + left_pad,
                            clip_rect.y + 1.0,
                            label_w,
                            CLIP_NAME_HEIGHT - 1.0,
                        )
                        .intersect(visible);
                        let header_bg = composite_over(
                            header_top,
                            composite_over(body_fill, palette.surface_canvas),
                        );
                        let base_ink = best_text_on(
                            header_bg,
                            Color::rgb(0xFF, 0xFF, 0xFF),
                            Color::rgb(0x11, 0x14, 0x18),
                        );
                        let ink = base_ink.with_alpha(dim_mul);
                        self.label(label_rect, &title, TEXT_11.medium(), ink, Align::Start);
                    }
                }

                let fade_in_px = ((clip.fade_in.ticks as f64) * scale)
                    .clamp(0.0, f64::from(clip_rect.width * 0.5))
                    as f32;
                let fade_out_px = ((clip.fade_out.ticks as f64) * scale)
                    .clamp(0.0, f64::from(clip_rect.width * 0.5))
                    as f32;

                clip_rects.push((clip.id, clip_rect));
                drawn_hits.push(DrawnClipHit {
                    id: clip.id,
                    track: clip.track,
                    band: band_idx,
                    start: clip.start,
                    end: clip.end,
                    container_id: clip.container.as_ref().map(|c| c.container_id),
                    loop_len: clip.loop_len,
                    selected: clip.selected,
                    geom: ClipZoneGeometry {
                        rect: clip_rect,
                        visible,
                        fade_in_px,
                        fade_out_px,
                        gain_db: clip.gain_db,
                        has_loop: clip.loop_len.is_some(),
                        show_handles: hovered || clip.selected,
                    },
                });
            }

            for band_idx in visible_bands.clone() {
                let Some(metric) = bands.metrics_at(band_idx) else {
                    continue;
                };
                if let Some(track) = track_map.get(&metric.track_id) {
                    if track.arbitration.is_overridden() {
                        let lane = bands.band_total_rect(
                            band_idx,
                            layout.rows.x,
                            layout.rows.width,
                            scroll_y,
                            layout.rows.y,
                        );
                        let visible_lane = lane.intersect(layout.rows);
                        if !visible_lane.is_empty() {
                            draw_override_scrim(self, visible_lane);
                            override_scrim_rects.push((track.key, visible_lane));
                        }
                    }
                }
            }

            if let Some(tick) = view.playhead {
                let x = (layout.rows.x + view.viewport.tick_to_px(tick as f64)).round();
                if x >= layout.rows.x && x + 1.0 <= layout.rows.right() {
                    let ph_rect = Rect::new(x, layout.rows.y, 1.0, layout.rows.height);
                    self.register_telemetry_slot(
                        SlotId::new(0xA001),
                        ph_rect,
                        TelemetrySlotKind::Playhead,
                    );
                    for band_idx in visible_bands.clone() {
                        let Some(metric) = bands.metrics_at(band_idx) else {
                            continue;
                        };
                        let lane = bands.band_total_rect(band_idx, x, 1.0, scroll_y, layout.rows.y);
                        let overridden = track_map
                            .get(&metric.track_id)
                            .is_some_and(|t| t.arbitration.is_overridden());
                        if !overridden {
                            let outer_glow =
                                Rect::new(x - 2.0, lane.y, 5.0, lane.height).intersect(layout.rows);
                            fill(self, outer_glow, palette.playhead_glow.with_alpha(0.11));
                            let inner_glow =
                                Rect::new(x - 1.0, lane.y, 3.0, lane.height).intersect(layout.rows);
                            fill(self, inner_glow, palette.playhead_glow);
                        }
                        let color = if overridden {
                            palette.accent_playhead.with_alpha(0.32)
                        } else {
                            palette.accent_playhead
                        };
                        fill(
                            self,
                            Rect::new(x, lane.y, 1.5, lane.height).intersect(layout.rows),
                            color,
                        );
                    }
                }
            }

            let mut range_rect = None;
            let mut range_bar_rect = None;
            if let Some(range) = &view.range_selection {
                if let Some(r_rect) =
                    range.bounds_rect(&bands, view.viewport, layout.rows, scroll_y)
                {
                    draw_range_overlay(self, layout.rows, r_rect);
                    let (bar, clicked) =
                        draw_range_action_bar(self, r_rect, layout.rows, &RangeBarAction::PRIMARY);
                    if let Some(action) = clicked {
                        actions.push(DockedArrangementAction::RangeAction {
                            action,
                            range: range.clone(),
                        });
                    }
                    range_rect = Some(r_rect);
                    if !bar.is_empty() {
                        range_bar_rect = Some(bar);
                    }
                }
            }

            let mut make_unique_rect = None;
            if let Some(linked_clip) = view.clips.iter().find(|c| {
                c.selected && matches!(c.share, ShareView::Linked { count, .. } if count > 1)
            }) {
                if let ShareView::Linked { count, .. } = linked_clip.share {
                    let banner_w = 280.0_f32.min((layout.rows.width - 16.0).max(0.0));
                    if banner_w >= 140.0 {
                        let banner = Rect::new(
                            (layout.rows.right() - banner_w - SPACE_2).round(),
                            (layout.rows.y + SPACE_2).round(),
                            banner_w,
                            28.0,
                        );
                        let resp = draw_make_unique_banner(self, DOCKED_MAKE_UNIQUE, banner, count);
                        if resp.clicked {
                            actions.push(DockedArrangementAction::MakeClipUnique {
                                clip: linked_clip.id,
                            });
                        }
                        make_unique_rect = Some(banner);
                    }
                }
            }

            self.pop_clip();

            self.run_docked_gestures(
                view,
                &layout,
                &bands,
                scroll_y,
                state,
                timeline_hit,
                timeline_menu,
                drawn_hits,
                &drawn_take_lanes,
                &mut actions,
            );

            self.draw_docked_ruler(&layout, view, &marks);

            return DockedArrangementOutput {
                actions,
                layout,
                bands,
                header_rects,
                launcher_output,
                clip_rects,
                lane_rects,
                override_scrim_rects,
                back_to_arranger_rects,
                range_rect,
                range_bar_rect,
                make_unique_rect,
                overridden_count,
            };
        }

        DockedArrangementOutput {
            actions,
            layout,
            bands,
            header_rects,
            launcher_output,
            clip_rects,
            lane_rects,
            override_scrim_rects,
            back_to_arranger_rects,
            range_rect: None,
            range_bar_rect: None,
            make_unique_rect: None,
            overridden_count,
        }
    }

    fn process_docked_shortcuts(
        &self,
        view: &DockedArrangementView,
        layout: &DockedArrangementLayout,
        state: &mut ArrangementState,
        actions: &mut Vec<DockedArrangementAction>,
    ) {
        for (idx, event) in self.events().iter().enumerate() {
            if !self.keyboard_free_at(idx) {
                continue;
            }
            if let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if !modifiers.control && !modifiers.alt && !modifiers.meta {
                    if !modifiers.shift {
                        if let Some(tool) = ArrangeTool::from_key(*key) {
                            if state.tool != tool {
                                state.tool = tool;
                                actions.push(DockedArrangementAction::SetTool(tool));
                            }
                            continue;
                        }
                    }
                    match key {
                        Key::Z if modifiers.shift => {
                            actions.push(DockedArrangementAction::FitProject);
                        }
                        Key::Z if !modifiers.shift => {
                            actions.push(DockedArrangementAction::ZoomToSelection);
                        }
                        Key::Plus if !modifiers.shift => {
                            let anchor = view
                                .viewport
                                .tick_to_px(view.playhead.unwrap_or(view.play_start) as f64);
                            actions.push(DockedArrangementAction::Zoom {
                                anchor_px: anchor.clamp(0.0, layout.rows.width.max(1.0)),
                                factor: PLAYHEAD_ZOOM_STEP,
                            });
                        }
                        Key::Minus if !modifiers.shift => {
                            let anchor = view
                                .viewport
                                .tick_to_px(view.playhead.unwrap_or(view.play_start) as f64);
                            actions.push(DockedArrangementAction::Zoom {
                                anchor_px: anchor.clamp(0.0, layout.rows.width.max(1.0)),
                                factor: 1.0 / PLAYHEAD_ZOOM_STEP,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn draw_docked_track_header(
        &mut self,
        rect: Rect,
        row: usize,
        track: &DockedTrackView,
        metric: &super::bands::TrackBandMetrics,
        actions: &mut Vec<DockedArrangementAction>,
    ) -> Option<Rect> {
        let palette = self.theme().palette;
        let dark = self.theme().is_dark();

        // Register outer header hit first so Fold / M / S / R / Back-to-Arranger sit ON TOP.
        let header_id = DOCKED_HEADER_ROOT.keyed(track.key.0);
        let secondary = self.interact_button(header_id, rect, Button::Secondary);
        let hdr_hit = self.interact(header_id, rect);
        if secondary.pressed {
            let at = self
                .pointer()
                .unwrap_or_else(|| Point::new(rect.x + 20.0, rect.center().y));
            actions.push(DockedArrangementAction::ContextMenu {
                target: ContextTarget::Track(row),
                at,
            });
        }
        if hdr_hit.clicked {
            actions.push(DockedArrangementAction::ClickTrack {
                track: track.key,
                modifiers: hdr_hit.modifiers,
            });
        }

        fill(self, rect, palette.surface_panel);
        let card = Rect::new(
            rect.x + 2.0,
            rect.y + 2.0,
            (rect.width - 5.0).max(0.0),
            (rect.height - 4.0).max(0.0),
        );
        if track.selected && card.width > 4.0 && card.height > 4.0 {
            let sel_bg = palette
                .surface_active
                .mix(track.color, if dark { 0.12 } else { 0.08 });
            self.scene().push(Command::Rect {
                rect: card,
                radius: RADIUS_CONTROL,
                color: sel_bg,
            });
            self.scene().push(Command::Outline {
                rect: card,
                radius: RADIUS_CONTROL,
                width: 1.0,
                color: track.color.with_alpha(if dark { 0.40 } else { 0.34 }),
            });
        } else if hdr_hit.hovered && card.width > 4.0 && card.height > 4.0 {
            self.scene().push(Command::Rect {
                rect: card,
                radius: RADIUS_CONTROL,
                color: palette
                    .surface_hover
                    .with_alpha(if dark { 0.72 } else { 0.80 }),
            });
        }
        fill(
            self,
            bottom_line(rect),
            palette
                .border_subtle
                .with_alpha(if dark { 0.36 } else { 0.48 }),
        );

        let indent = self.theme().group_indent(metric.group_depth);
        let pill_h = (rect.height - 10.0).max(8.0);
        let bar = Rect::new(
            rect.x + indent + 4.0,
            rect.y + ((rect.height - pill_h) * 0.5).round(),
            COLOR_RAIL_WIDTH,
            pill_h,
        );
        self.scene().push(Command::Rect {
            rect: bar,
            radius: 2.0,
            color: track.color,
        });

        let body_x = rect.x + indent + COLOR_RAIL_WIDTH + 9.0;
        let body_w = (rect.right() - body_x - 10.0).max(0.0);

        let mut title_x = body_x;
        if track.kind.is_group() {
            let chev_rect = Rect::new(body_x, rect.y + 5.0, 16.0, 16.0);
            let hit = self.interact_with_slop(
                DOCKED_FOLD_ROOT.keyed(track.key.0),
                chev_rect,
                MIN_HIT_SLOP,
            );
            let chev_color = if hit.hovered {
                palette.text_primary
            } else {
                palette.text_secondary
            };
            if track.folded {
                draw_icon(self.scene(), Icon::ChevronRight, chev_rect, chev_color);
            } else {
                let mut p = PathData::new();
                let cx = chev_rect.center().x;
                let cy = chev_rect.center().y;
                p.move_to(Point::new(cx - 3.6, cy - 1.8));
                p.line_to(Point::new(cx, cy + 2.2));
                p.line_to(Point::new(cx + 3.6, cy - 1.8));
                self.scene().push(Command::Path {
                    path: Arc::new(p),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 1.5,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: chev_color,
                    }),
                });
            }
            if hit.clicked {
                actions.push(DockedArrangementAction::ToggleFoldGroup { track: track.key });
            }
            title_x += 18.0;
        }

        let btn_w = 22.0;
        let toggles_w = 3.0 * btn_w + 2.0 * 2.0;
        let name_w = (rect.right() - title_x - toggles_w - SPACE_2 - 4.0).max(0.0);
        let name_rect = Rect::new(title_x, rect.y + 4.0, name_w, 20.0);
        if self.double_click_released(header_id)
            && self.pointer().is_some_and(|at| name_rect.contains(at))
        {
            actions.push(DockedArrangementAction::RenameTrack { track: track.key });
        }
        self.label(
            name_rect,
            &one_line(&track.name),
            TEXT_13.medium(),
            palette.text_primary,
            Align::Start,
        );

        let tx0 = (rect.right() - toggles_w - 6.0).max(title_x);
        let mute_r = Rect::new(tx0, rect.y + 5.0, btn_w, 18.0);
        let solo_r = Rect::new(tx0 + btn_w + 2.0, rect.y + 5.0, btn_w, 18.0);
        let arm_r = Rect::new(tx0 + 2.0 * (btn_w + 2.0), rect.y + 5.0, btn_w, 18.0);

        if draw_header_msr_pill(
            self,
            DOCKED_MUTE_ROOT.keyed(track.key.0),
            mute_r,
            "M",
            track.mute,
            palette.state_warn,
        )
        .clicked
        {
            actions.push(DockedArrangementAction::ToggleMute { track: track.key });
        }
        let solo_resp = draw_header_msr_pill(
            self,
            DOCKED_SOLO_ROOT.keyed(track.key.0),
            solo_r,
            "S",
            track.solo,
            palette.accent_selection,
        );
        if solo_resp.clicked {
            actions.push(DockedArrangementAction::ToggleSolo {
                track: track.key,
                modifiers: hdr_hit.modifiers,
            });
        }
        if draw_header_msr_pill(
            self,
            DOCKED_ARM_ROOT.keyed(track.key.0),
            arm_r,
            "R",
            track.arm,
            palette.accent_record,
        )
        .clicked
        {
            actions.push(DockedArrangementAction::ToggleArm { track: track.key });
        }

        let mut back_rect_out = None;
        if rect.height >= 44.0 {
            let sub_y = rect.y + 27.0;
            let mut sub_x = body_x;
            if track.arbitration.is_overridden() {
                let pill_w = 82.0_f32.min(body_w);
                let pill = Rect::new(sub_x, sub_y, pill_w, 18.0);
                let resp = draw_back_to_arranger_pill(
                    self,
                    DOCKED_BACK_ROOT.keyed(track.key.0),
                    pill,
                    track.arbitration.pending_return_progress(),
                );
                if resp.clicked {
                    actions
                        .push(DockedArrangementAction::ReturnTrackToArranger { track: track.key });
                }
                back_rect_out = Some(pill);
                sub_x += pill_w + SPACE_1;
            }
            if let Some(latency) = &track.latency {
                if latency.is_visible() {
                    let chip_w = 60.0_f32.min((rect.right() - sub_x - 10.0).max(0.0));
                    if chip_w >= 34.0 {
                        let chip = Rect::new(sub_x, sub_y + 1.0, chip_w, 16.0);
                        draw_latency_chip(self, chip, latency);
                        sub_x += chip_w + SPACE_1;
                    }
                }
            }
            if track.frozen {
                let badge_w = 64.0_f32.min((rect.right() - sub_x - 10.0).max(0.0));
                if badge_w >= 36.0 {
                    let badge = Rect::new(sub_x, sub_y + 1.0, badge_w, 16.0);
                    let freeze_hit = self.interact(DOCKED_FREEZE_ROOT.keyed(track.key.0), badge);
                    let bg = palette.accent_info.with_alpha(if freeze_hit.hovered {
                        0.28
                    } else {
                        0.18
                    });
                    self.scene().push(Command::Rect {
                        rect: badge,
                        radius: RADIUS_PILL,
                        color: bg,
                    });
                    self.scene().push(Command::Outline {
                        rect: badge,
                        radius: RADIUS_PILL,
                        width: 1.0,
                        color: palette.accent_info.with_alpha(0.50),
                    });
                    let icon_rect = Rect::new(badge.x + 4.0, badge.y + 3.0, 10.0, 10.0);
                    draw_icon(
                        self.scene(),
                        Icon::Snowflake,
                        icon_rect,
                        palette.accent_info,
                    );
                    let text_rect = Rect::new(
                        badge.x + 15.0,
                        badge.y,
                        (badge.width - 18.0).max(0.0),
                        badge.height,
                    );
                    self.label(
                        text_rect,
                        "FROZEN",
                        TEXT_10.medium(),
                        palette.accent_info,
                        Align::Start,
                    );
                    if freeze_hit.clicked {
                        actions
                            .push(DockedArrangementAction::ToggleFreezeTrack { track: track.key });
                    }
                    sub_x += badge_w + SPACE_1;
                }
            }
            if !track.take_lanes.is_empty() {
                let flat_w = 52.0_f32.min((rect.right() - sub_x - 10.0).max(0.0));
                if flat_w >= 36.0 {
                    let flat_r = Rect::new(sub_x, sub_y + 1.0, flat_w, 16.0);
                    if self
                        .action_button(
                            DOCKED_FLATTEN_ROOT.keyed(track.key.0),
                            flat_r,
                            "Flatten",
                            crate::ButtonKind::Plain,
                            true,
                        )
                        .clicked
                    {
                        actions.push(DockedArrangementAction::FlattenComp { track: track.key });
                    }
                }
            }
        }

        // Sleek inline horizontal Gain & Pan micro-bars on standard/tall track headers.
        if rect.height >= 60.0 && body_w >= 96.0 {
            let micro_y = rect.bottom() - 14.0;
            let gap = 8.0;
            let bar_w = ((body_w - gap) * 0.5).floor().max(24.0);
            let gain_track = Rect::new(body_x, micro_y + 2.0, bar_w, 5.0);
            let pan_track = Rect::new(body_x + bar_w + gap, micro_y + 2.0, bar_w, 5.0);

            self.scene().push(Command::Rect {
                rect: gain_track,
                radius: 2.5,
                color: palette.shell_inset,
            });
            let gain_unit = if track.gain.is_finite() {
                (track.gain / 4.0).clamp(0.0, 1.0)
            } else {
                0.25
            };
            let gain_fill_w = (gain_track.width * gain_unit).round();
            if gain_fill_w >= 1.5 {
                self.scene().push(Command::Rect {
                    rect: Rect::new(gain_track.x, gain_track.y, gain_fill_w, gain_track.height),
                    radius: 2.5,
                    color: track.color.with_alpha(if track.mute { 0.32 } else { 0.82 }),
                });
            }
            let unity_x = (gain_track.x + gain_track.width * 0.25).round();
            fill(
                self,
                Rect::new(unity_x, gain_track.y - 1.0, 1.0, gain_track.height + 2.0),
                palette.border_strong.with_alpha(0.65),
            );

            self.scene().push(Command::Rect {
                rect: pan_track,
                radius: 2.5,
                color: palette.shell_inset,
            });
            let pan = if track.pan.is_finite() {
                track.pan.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let pan_cx = pan_track.center().x;
            if pan.abs() > 0.02 {
                let half_w = pan_track.width * 0.5;
                let span_w = (pan.abs() * half_w).max(2.0);
                let fill_x = if pan < 0.0 { pan_cx - span_w } else { pan_cx };
                self.scene().push(Command::Rect {
                    rect: Rect::new(fill_x, pan_track.y, span_w, pan_track.height),
                    radius: 2.5,
                    color: track.color.with_alpha(if track.mute { 0.32 } else { 0.78 }),
                });
            }
            fill(
                self,
                Rect::new(
                    pan_cx.round(),
                    pan_track.y - 1.0,
                    1.0,
                    pan_track.height + 2.0,
                ),
                palette.border_strong.with_alpha(0.75),
            );
        }

        if rect.height >= 40.0 && rect.width >= 80.0 {
            let meter_slot = Rect::new(
                rect.right() - 8.0,
                rect.y + 28.0,
                4.5,
                (rect.height - 34.0).max(8.0),
            );
            self.scene().push(Command::Rect {
                rect: meter_slot,
                radius: 2.25,
                color: palette.shell_inset.with_alpha(0.85),
            });
            self.register_telemetry_slot(
                SlotId::new(track.key.0),
                meter_slot,
                TelemetrySlotKind::MeterVertical,
            );
        }

        back_rect_out
    }

    fn draw_docked_clip_wave(
        &mut self,
        rows_area: Rect,
        clip: &DockedClipView,
        clip_rect: Rect,
        viewport: Viewport,
        color: Color,
    ) {
        let inner = Rect::new(
            clip_rect.x + 3.0,
            clip_rect.y + CLIP_NAME_HEIGHT + 1.0,
            (clip_rect.width - 4.0).max(0.0),
            (clip_rect.height - CLIP_NAME_HEIGHT - 2.0).max(0.0),
        );
        if inner.width <= 0.0 || inner.height <= 0.0 {
            return;
        }
        let palette = self.theme().palette;
        match &clip.wave {
            WaveLook::Absent => {}
            WaveLook::Loading => {
                let mid = (inner.y + inner.height * 0.5).round();
                fill(
                    self,
                    Rect::new(inner.x, mid, inner.width, 1.0).intersect(rows_area),
                    color.with_alpha(color.a * 0.45),
                );
            }
            WaveLook::Notes(look) => {
                let Some(low) = look.marks.iter().map(|m| m.key).min() else {
                    return;
                };
                let high = look.marks.iter().map(|m| m.key).max().unwrap_or(low);
                let span = f32::from(high - low) + 1.0;
                let step = inner.height / span;
                let h = step.clamp(1.5, 4.5).floor().max(1.5);
                let area = rows_area.intersect(inner);
                for mark in &look.marks {
                    let left = (rows_area.x + viewport.tick_to_px(mark.start as f64)).round();
                    let right = (rows_area.x + viewport.tick_to_px(mark.end as f64))
                        .round()
                        .max(left + 2.0);
                    if right < area.x || left > area.right() {
                        continue;
                    }
                    let top =
                        inner.y + (f32::from(high - mark.key) * step).floor() + (step - h) * 0.5;
                    let note_bar = Rect::new(left, top.round(), right - left, h).intersect(area);
                    if note_bar.width > 0.0 && note_bar.height > 0.0 {
                        self.scene().push(Command::Rect {
                            rect: note_bar,
                            radius: 1.5_f32.min(note_bar.height * 0.5),
                            color,
                        });
                    }
                }
            }
            WaveLook::Columns { first, values } => {
                let (mid, half) = (inner.y + inner.height * 0.5, inner.height * 0.48);
                fill(
                    self,
                    Rect::new(inner.x, mid.round(), inner.width, 1.0).intersect(rows_area),
                    color.with_alpha(color.a * 0.22),
                );
                let peak_color = color.with_alpha(color.a * 0.72);
                let core_color = color
                    .mix(
                        palette.highlight,
                        if self.theme().is_dark() { 0.16 } else { 0.0 },
                    )
                    .with_alpha((color.a * 0.96).min(1.0));
                let first = i64::from(*first);
                let from = ((inner.x - rows_area.x).ceil() as i64).max(0).max(first);
                let to = ((inner.right() - rows_area.x).floor() as i64)
                    .min(rows_area.width.floor() as i64)
                    .min(first + values.len() as i64);
                for col in from..to {
                    if let Some((min, max)) = values[(col - first) as usize] {
                        let lo = min.clamp(-1.0, 1.0).min(max.clamp(-1.0, 1.0));
                        let hi = min.clamp(-1.0, 1.0).max(max.clamp(-1.0, 1.0));
                        let top = (mid - hi * half).round();
                        let bot = (mid - lo * half).round().max(top + 1.0);
                        let x = rows_area.x + col as f32;
                        fill(
                            self,
                            Rect::new(x, top, 1.0, bot - top).intersect(rows_area),
                            peak_color,
                        );
                        let core_h = ((bot - top) * 0.55).round();
                        if core_h >= 2.0 {
                            let ctop = (mid - core_h * 0.5).round().max(top);
                            let cbot = (ctop + core_h).min(bot);
                            fill(
                                self,
                                Rect::new(x, ctop, 1.0, cbot - ctop).intersect(rows_area),
                                core_color,
                            );
                        }
                    }
                }
            }
        }
    }

    fn draw_docked_ruler(
        &mut self,
        layout: &DockedArrangementLayout,
        view: &DockedArrangementView,
        marks: &[crate::timeline::RulerMark],
    ) {
        let palette = self.theme().palette;
        let band = layout.ruler;
        if band.is_empty() {
            return;
        }
        self.push_clip(band);
        for mark in marks {
            let x = (layout.rows.x + view.viewport.tick_to_px(mark.tick as f64)).round();
            if x < band.x || x >= band.right() {
                continue;
            }
            let (h, color) = match mark.level {
                RulerLevel::Bar => (
                    (band.height * 0.72).floor(),
                    palette.border_strong.with_alpha(0.70),
                ),
                RulerLevel::Beat => (
                    (band.height * 0.36).floor(),
                    palette.border_subtle.with_alpha(0.85),
                ),
                RulerLevel::Tick => (
                    (band.height * 0.24).floor(),
                    palette.border_subtle.with_alpha(0.60),
                ),
            };
            fill(self, Rect::new(x, band.bottom() - h, 1.0, h), color);
            if let Some(text) = &mark.label {
                let lbl = Rect::new(
                    x + 4.0,
                    band.y + 3.0,
                    (band.right() - x - 5.0).max(0.0),
                    band.height - 4.0,
                );
                self.label(
                    lbl,
                    text,
                    TEXT_10.mono(),
                    palette.text_secondary,
                    Align::Start,
                );
            }
        }
        if let Some(tick) = view.playhead {
            let x = (layout.rows.x + view.viewport.tick_to_px(tick as f64)).round();
            if x >= band.x - 6.0 && x <= band.right() + 6.0 {
                fill(
                    self,
                    Rect::new(x - 1.0, band.y + 8.0, 3.0, (band.height - 8.0).max(0.0)),
                    palette.playhead_glow,
                );
                fill(
                    self,
                    Rect::new(x, band.y + 8.0, 1.5, (band.height - 8.0).max(0.0)),
                    palette.accent_playhead,
                );
                let cx = x + 0.75;
                let mut cap = PathData::new();
                cap.move_to(Point::new(cx - 5.5, band.y + 1.0));
                cap.line_to(Point::new(cx + 5.5, band.y + 1.0));
                cap.line_to(Point::new(cx + 5.5, band.y + 6.0));
                cap.line_to(Point::new(cx, band.y + 11.5));
                cap.line_to(Point::new(cx - 5.5, band.y + 6.0));
                cap.close();
                self.scene().push(Command::Path {
                    path: Arc::new(cap),
                    fill: Some(palette.accent_playhead),
                    stroke: None,
                });
                fill(
                    self,
                    Rect::new(cx - 4.0, band.y + 1.5, 8.0, 1.0),
                    palette.highlight.with_alpha(0.50),
                );
            }
        }
        self.pop_clip();
        let _ = MIN_STEP_PX;
    }

    #[allow(clippy::too_many_arguments)]
    fn run_docked_gestures(
        &mut self,
        view: &DockedArrangementView,
        layout: &DockedArrangementLayout,
        bands: &TrackBands,
        scroll_y: f32,
        state: &mut ArrangementState,
        touch: Interaction,
        menu: Interaction,
        drawn_hits: Vec<DrawnClipHit>,
        drawn_take_lanes: &[DrawnTakeLaneHit],
        actions: &mut Vec<DockedArrangementAction>,
    ) {
        let rows = layout.rows;
        let pointer = self.pointer().and_then(finite);
        let (mut press_pt, mut release_pt, mut menu_pt) = (None, None, None);
        for ev in self.events() {
            match ev {
                Event::PointerPressed { at, .. }
                | Event::ButtonPressed {
                    button: Button::Primary,
                    at,
                    ..
                } => press_pt = finite(*at).or(press_pt),
                Event::PointerReleased { at }
                | Event::ButtonReleased {
                    button: Button::Primary,
                    at,
                } => release_pt = finite(*at).or(release_pt),
                Event::ButtonPressed {
                    button: Button::Secondary,
                    at,
                    ..
                } => menu_pt = finite(*at).filter(|p| rows.contains(*p)).or(menu_pt),
                _ => {}
            }
        }
        let mods = touch.modifiers;
        let mac = cfg!(target_os = "macos");
        let tool = state.tool;

        let tick_at = |x: f32| view.viewport.px_to_tick(f64::from(x) - f64::from(rows.x));
        let band_at = |y: f32| bands.clamped_band_at(y - rows.y + scroll_y);
        let pick = |shown: &[DrawnClipHit], at: Point, m: Modifiers| {
            shown
                .iter()
                .rev()
                .filter(|hit| hit.selected)
                .find_map(|hit| pick_clip_zone(&hit.geom, at, tool, m).map(|zone| (*hit, zone)))
                .or_else(|| {
                    shown.iter().rev().find_map(|hit| {
                        pick_clip_zone(&hit.geom, at, tool, m).map(|zone| (*hit, zone))
                    })
                })
        };

        if menu.pressed {
            let at = menu_pt.or(pointer).unwrap_or_else(|| rows.center());
            let target = match pick(&state.docked_gesture.shown, at, mods)
                .filter(|(hit, _)| hit.geom.visible.contains(at))
            {
                Some((hit, _)) => ContextTarget::Clip(hit.id),
                None => ContextTarget::Empty {
                    track: bands.row_at(at.y - rows.y + scroll_y).map(|(b, _)| b),
                    tick: tick_at(at.x),
                },
            };
            actions.push(DockedArrangementAction::ContextMenu { target, at });
        }

        let mut active = state.docked_gesture.active.take();
        if let Some(mut drag) = active.take() {
            let esc_pressed = self.events().iter().any(|e| {
                matches!(
                    e,
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        ..
                    }
                )
            });
            if touch.cancelled || esc_pressed {
                emit_docked_cancel(&drag, actions);
            } else if touch.active && !touch.pressed {
                let at = pointer.unwrap_or_else(|| drag_seen(&drag));
                update_docked_drag(
                    &mut drag,
                    at,
                    mods,
                    mac,
                    bands,
                    rows,
                    scroll_y,
                    view.viewport,
                    actions,
                );
                active = Some(drag);
            } else if touch.released {
                let at = release_pt.or(pointer).unwrap_or_else(|| drag_seen(&drag));
                let was_double = matches!(
                    drag,
                    ActiveDockedDrag::Clip {
                        double_clicked: true,
                        ..
                    }
                ) || touch.double_clicked
                    || self.double_click_released(DOCKED_ROWS);
                finish_docked_drag(
                    drag,
                    at,
                    mods,
                    mac,
                    was_double,
                    bands,
                    rows,
                    scroll_y,
                    view.viewport,
                    actions,
                );
            } else {
                emit_docked_cancel(&drag, actions);
            }
        }

        if touch.pressed {
            if let Some(start_at) = press_pt.or(pointer).filter(|p| rows.contains(*p)) {
                let end_at = release_pt.or(pointer).unwrap_or(start_at);
                let tick = tick_at(start_at.x);
                if let Some(take_hit) = drawn_take_lanes
                    .iter()
                    .find(|t| t.rect.contains(start_at))
                    .copied()
                    .filter(|_| tool == ArrangeTool::Pointer)
                {
                    let new_drag = ActiveDockedDrag::TakeSwipe {
                        track: take_hit.track,
                        lane_index: take_hit.lane_index,
                        from_tick: tick,
                        start_clamp: take_hit.start,
                        end_clamp: take_hit.end,
                        press_at: start_at,
                        seen: start_at,
                        began: false,
                    };
                    if touch.released {
                        finish_docked_drag(
                            new_drag,
                            end_at,
                            mods,
                            mac,
                            false,
                            bands,
                            rows,
                            scroll_y,
                            view.viewport,
                            actions,
                        );
                    } else if touch.active {
                        active = Some(new_drag);
                    }
                } else if let Some((hit, zone)) = pick(&state.docked_gesture.shown, start_at, mods)
                {
                    match tool {
                        ArrangeTool::Slice => {
                            actions.push(DockedArrangementAction::SliceClip { clip: hit.id, tick });
                        }
                        ArrangeTool::Erase => {
                            actions.push(DockedArrangementAction::EraseClip { clip: hit.id });
                        }
                        ArrangeTool::Pointer => {
                            let opened_on_press = !touch.released
                                && touch.double_clicked
                                && !is_peek_click(mods, mac, false)
                                && hit.container_id.is_none();
                            if opened_on_press {
                                actions.push(DockedArrangementAction::OpenClip { clip: hit.id });
                            }
                            let mut new_drag = ActiveDockedDrag::Clip {
                                clip: hit.id,
                                track: hit.track,
                                start: hit.start,
                                end: hit.end,
                                container_id: hit.container_id,
                                zone,
                                rect: hit.geom.rect,
                                press_at: start_at,
                                press_tick: tick,
                                seen: start_at,
                                began: false,
                                double_clicked: touch.double_clicked,
                                opened_on_press,
                                last_chord: resolve_body_drag_chord(mods, mac),
                            };
                            if touch.released {
                                finish_docked_drag(
                                    new_drag,
                                    end_at,
                                    mods,
                                    mac,
                                    touch.double_clicked || self.double_click_released(DOCKED_ROWS),
                                    bands,
                                    rows,
                                    scroll_y,
                                    view.viewport,
                                    actions,
                                );
                            } else if touch.active {
                                if end_at != start_at {
                                    update_docked_drag(
                                        &mut new_drag,
                                        end_at,
                                        mods,
                                        mac,
                                        bands,
                                        rows,
                                        scroll_y,
                                        view.viewport,
                                        actions,
                                    );
                                }
                                active = Some(new_drag);
                            }
                        }
                        ArrangeTool::Range | ArrangeTool::Draw => {}
                    }
                } else if tool == ArrangeTool::Range || mods.shift {
                    if let Some(from_band) = band_at(start_at.y) {
                        let new_drag = ActiveDockedDrag::Range {
                            from_tick: tick,
                            from_band,
                            press_at: start_at,
                            seen: start_at,
                            began: false,
                        };
                        if touch.released {
                            finish_docked_drag(
                                new_drag,
                                end_at,
                                mods,
                                mac,
                                false,
                                bands,
                                rows,
                                scroll_y,
                                view.viewport,
                                actions,
                            );
                        } else if touch.active {
                            active = Some(new_drag);
                        }
                    }
                } else if tool == ArrangeTool::Draw {
                    if let Some(b) = band_at(start_at.y) {
                        if let Some(m) = bands.metrics_at(b) {
                            let new_drag = ActiveDockedDrag::Draw {
                                track: m.track_id,
                                from_tick: tick,
                                press_at: start_at,
                                seen: start_at,
                                began: false,
                            };
                            if touch.released {
                                finish_docked_drag(
                                    new_drag,
                                    end_at,
                                    mods,
                                    mac,
                                    false,
                                    bands,
                                    rows,
                                    scroll_y,
                                    view.viewport,
                                    actions,
                                );
                            } else if touch.active {
                                active = Some(new_drag);
                            }
                        }
                    }
                } else {
                    let new_drag = ActiveDockedDrag::Empty {
                        press_tick: tick,
                        press_at: start_at,
                        seen: start_at,
                        began: false,
                    };
                    if touch.released {
                        finish_docked_drag(
                            new_drag,
                            end_at,
                            mods,
                            mac,
                            false,
                            bands,
                            rows,
                            scroll_y,
                            view.viewport,
                            actions,
                        );
                    } else if touch.active {
                        active = Some(new_drag);
                    }
                }
            }
        }

        if let Some(at) = pointer {
            if let Some(ActiveDockedDrag::Clip { zone, .. }) = &active {
                if let Some(icon) = zone.cursor(true, tool) {
                    self.request_cursor(icon);
                }
            } else if touch.hovered && !self.is_dragging() {
                if let Some((_, zone)) = pick(&state.docked_gesture.shown, at, mods) {
                    if let Some(icon) = zone.cursor(false, tool) {
                        self.request_cursor(icon);
                    }
                }
            }
        }

        state.docked_gesture.active = active;
        state.docked_gesture.shown = drawn_hits;
    }
}

fn drag_seen(drag: &ActiveDockedDrag) -> Point {
    match *drag {
        ActiveDockedDrag::TakeSwipe { seen, .. }
        | ActiveDockedDrag::Clip { seen, .. }
        | ActiveDockedDrag::Empty { seen, .. }
        | ActiveDockedDrag::Range { seen, .. }
        | ActiveDockedDrag::Draw { seen, .. } => seen,
    }
}

#[allow(clippy::too_many_arguments)]
fn update_docked_drag(
    drag: &mut ActiveDockedDrag,
    at: Point,
    mods: Modifiers,
    mac: bool,
    bands: &TrackBands,
    rows: Rect,
    scroll_y: f32,
    viewport: Viewport,
    actions: &mut Vec<DockedArrangementAction>,
) {
    let tick_now = viewport.px_to_tick(f64::from(at.x) - f64::from(rows.x));
    match drag {
        ActiveDockedDrag::TakeSwipe {
            press_at,
            seen,
            began,
            ..
        } => {
            *seen = at;
            if !*began && travel(*press_at, at) >= f64::from(DRAG_THRESHOLD_PX) {
                *began = true;
            }
        }
        ActiveDockedDrag::Clip {
            clip,
            track,
            start,
            end,
            zone,
            rect,
            press_at,
            press_tick,
            seen,
            began,
            last_chord,
            ..
        } => {
            *seen = at;
            if !*began && travel(*press_at, at) < f64::from(DRAG_THRESHOLD_PX) {
                return;
            }
            let phase = if *began {
                DragPhase::Update
            } else {
                *began = true;
                DragPhase::Begin
            };
            let chord = resolve_body_drag_chord(mods, mac);
            *last_chord = chord;
            emit_clip_zone_action(
                *clip,
                *track,
                *start,
                *end,
                *zone,
                *rect,
                *press_at,
                *press_tick,
                at,
                tick_now,
                chord,
                phase,
                mods,
                bands,
                rows,
                scroll_y,
                actions,
            );
        }
        ActiveDockedDrag::Empty {
            press_tick,
            press_at,
            seen,
            began,
        } => {
            *seen = at;
            if !*began && travel(*press_at, at) < f64::from(DRAG_THRESHOLD_PX) {
                return;
            }
            *began = true;
            let row_from = bands
                .clamped_band_at(press_at.y - rows.y + scroll_y)
                .unwrap_or(0);
            let row_to = bands
                .clamped_band_at(at.y - rows.y + scroll_y)
                .unwrap_or(row_from);
            actions.push(DockedArrangementAction::Marquee {
                tick_from: *press_tick,
                tick_to: tick_now,
                row_from,
                row_to,
                modifiers: mods,
            });
        }
        ActiveDockedDrag::Range {
            from_tick,
            from_band,
            press_at,
            seen,
            began,
        } => {
            *seen = at;
            if !*began && travel(*press_at, at) < f64::from(DRAG_THRESHOLD_PX) {
                return;
            }
            *began = true;
            if let Some(sel) = build_range_selection(
                *from_tick, tick_now, *from_band, at.y, bands, rows, scroll_y,
            ) {
                actions.push(DockedArrangementAction::SetRangeSelection(sel));
            }
        }
        ActiveDockedDrag::Draw {
            track,
            from_tick,
            press_at,
            seen,
            began,
        } => {
            *seen = at;
            if !*began && travel(*press_at, at) < f64::from(DRAG_THRESHOLD_PX) {
                return;
            }
            let phase = if *began {
                DragPhase::Update
            } else {
                *began = true;
                DragPhase::Begin
            };
            actions.push(DockedArrangementAction::DrawClip {
                track: *track,
                start_tick: from_tick.min(tick_now),
                end_tick: from_tick.max(tick_now),
                phase,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_docked_drag(
    drag: ActiveDockedDrag,
    at: Point,
    mods: Modifiers,
    mac: bool,
    double_clicked: bool,
    bands: &TrackBands,
    rows: Rect,
    scroll_y: f32,
    viewport: Viewport,
    actions: &mut Vec<DockedArrangementAction>,
) {
    let tick_now = viewport.px_to_tick(f64::from(at.x) - f64::from(rows.x));
    match drag {
        ActiveDockedDrag::TakeSwipe {
            track,
            lane_index,
            from_tick,
            start_clamp,
            end_clamp,
            press_at,
            began,
            ..
        } => {
            let dragged = began || travel(press_at, at) >= f64::from(DRAG_THRESHOLD_PX);
            let (s, e) = if dragged {
                let a = (from_tick.min(tick_now).round() as i64).clamp(start_clamp, end_clamp);
                let b = (from_tick.max(tick_now).round() as i64).clamp(start_clamp, end_clamp);
                if b > a {
                    (a, b)
                } else {
                    (start_clamp, end_clamp)
                }
            } else {
                (start_clamp, end_clamp)
            };
            if e > s {
                actions.push(DockedArrangementAction::SwipeCompRange {
                    track,
                    lane_index,
                    start_tick: s,
                    end_tick: e,
                });
            }
        }
        ActiveDockedDrag::Clip {
            clip,
            track,
            start,
            end,
            container_id,
            zone,
            rect,
            press_at,
            press_tick,
            began,
            opened_on_press,
            ..
        } => {
            let dragged = began || travel(press_at, at) >= f64::from(DRAG_THRESHOLD_PX);
            if !dragged {
                if opened_on_press {
                    return;
                }
                // Alt-click without crossing DRAG_THRESHOLD_PX opens Peek (vs Alt-drag Slip!).
                if is_peek_click(mods, mac, false) {
                    actions.push(DockedArrangementAction::PeekClip { clip });
                } else if double_clicked {
                    if let Some(cid) = container_id {
                        actions.push(DockedArrangementAction::StepInsideContainer {
                            container_id: cid,
                            clip,
                        });
                    } else {
                        actions.push(DockedArrangementAction::OpenClip { clip });
                    }
                } else {
                    actions.push(DockedArrangementAction::ClickClip {
                        clip,
                        modifiers: mods,
                    });
                }
                return;
            }
            let chord = resolve_body_drag_chord(mods, mac);
            if !began {
                emit_clip_zone_action(
                    clip,
                    track,
                    start,
                    end,
                    zone,
                    rect,
                    press_at,
                    press_tick,
                    at,
                    tick_now,
                    chord,
                    DragPhase::Begin,
                    mods,
                    bands,
                    rows,
                    scroll_y,
                    actions,
                );
            }
            emit_clip_zone_action(
                clip,
                track,
                start,
                end,
                zone,
                rect,
                press_at,
                press_tick,
                at,
                tick_now,
                chord,
                DragPhase::End,
                mods,
                bands,
                rows,
                scroll_y,
                actions,
            );
        }
        ActiveDockedDrag::Empty {
            press_tick,
            press_at,
            began,
            ..
        } => {
            let dragged = began || travel(press_at, at) >= f64::from(DRAG_THRESHOLD_PX);
            if !dragged {
                actions.push(DockedArrangementAction::ClickEmpty {
                    track: bands.row_at(press_at.y - rows.y + scroll_y).map(|(b, _)| b),
                    tick: press_tick,
                    modifiers: mods,
                });
            } else {
                let row_from = bands
                    .clamped_band_at(press_at.y - rows.y + scroll_y)
                    .unwrap_or(0);
                let row_to = bands
                    .clamped_band_at(at.y - rows.y + scroll_y)
                    .unwrap_or(row_from);
                actions.push(DockedArrangementAction::Marquee {
                    tick_from: press_tick,
                    tick_to: tick_now,
                    row_from,
                    row_to,
                    modifiers: mods,
                });
            }
        }
        ActiveDockedDrag::Range {
            from_tick,
            from_band,
            press_at,
            began,
            ..
        } => {
            let dragged = began || travel(press_at, at) >= f64::from(DRAG_THRESHOLD_PX);
            if !dragged {
                actions.push(DockedArrangementAction::ClearRangeSelection);
            } else if let Some(sel) =
                build_range_selection(from_tick, tick_now, from_band, at.y, bands, rows, scroll_y)
            {
                actions.push(DockedArrangementAction::SetRangeSelection(sel));
            }
        }
        ActiveDockedDrag::Draw {
            track,
            from_tick,
            press_at,
            began,
            ..
        } => {
            let dragged = began || travel(press_at, at) >= f64::from(DRAG_THRESHOLD_PX);
            if dragged {
                if !began {
                    actions.push(DockedArrangementAction::DrawClip {
                        track,
                        start_tick: from_tick.min(tick_now),
                        end_tick: from_tick.max(tick_now),
                        phase: DragPhase::Begin,
                    });
                }
                actions.push(DockedArrangementAction::DrawClip {
                    track,
                    start_tick: from_tick.min(tick_now),
                    end_tick: from_tick.max(tick_now),
                    phase: DragPhase::End,
                });
            }
        }
    }
}

fn emit_docked_cancel(drag: &ActiveDockedDrag, actions: &mut Vec<DockedArrangementAction>) {
    match *drag {
        ActiveDockedDrag::Clip {
            clip,
            track,
            zone,
            began: true,
            last_chord,
            ..
        } => match zone {
            ClipZone::TrimStart => actions.push(DockedArrangementAction::Trim {
                clip,
                edge: ClipEdge::Start,
                phase: DragPhase::Cancel,
                tick: 0.0,
                modifiers: Modifiers::default(),
            }),
            ClipZone::TrimEnd => actions.push(DockedArrangementAction::Trim {
                clip,
                edge: ClipEdge::End,
                phase: DragPhase::Cancel,
                tick: 0.0,
                modifiers: Modifiers::default(),
            }),
            ClipZone::FadeIn => actions.push(DockedArrangementAction::Fade {
                clip,
                edge: ClipEdge::Start,
                phase: DragPhase::Cancel,
                ticks: 0,
                curve_edit: false,
                curve_delta: 0.0,
            }),
            ClipZone::FadeOut => actions.push(DockedArrangementAction::Fade {
                clip,
                edge: ClipEdge::End,
                phase: DragPhase::Cancel,
                ticks: 0,
                curve_edit: false,
                curve_delta: 0.0,
            }),
            ClipZone::LoopLen => actions.push(DockedArrangementAction::LoopLen {
                clip,
                phase: DragPhase::Cancel,
                loop_ticks: 0,
            }),
            ClipZone::Gain => actions.push(DockedArrangementAction::ClipGain {
                clip,
                phase: DragPhase::Cancel,
                gain_db: 0.0,
            }),
            ClipZone::Body | ClipZone::Header => {
                if last_chord == DragChordMode::Slip {
                    actions.push(DockedArrangementAction::Slip {
                        clip,
                        phase: DragPhase::Cancel,
                        delta_ticks: 0.0,
                    });
                } else {
                    actions.push(DockedArrangementAction::ClipDrag {
                        clip,
                        mode: last_chord,
                        phase: DragPhase::Cancel,
                        delta_ticks: 0.0,
                        target_track: track,
                        modifiers: Modifiers::default(),
                    });
                }
            }
        },
        ActiveDockedDrag::Draw {
            track,
            from_tick,
            began: true,
            ..
        } => {
            actions.push(DockedArrangementAction::DrawClip {
                track,
                start_tick: from_tick,
                end_tick: from_tick,
                phase: DragPhase::Cancel,
            });
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_clip_zone_action(
    clip: u64,
    origin_track: TrackKey,
    clip_start: i64,
    clip_end: i64,
    zone: ClipZone,
    rect: Rect,
    press_at: Point,
    press_tick: f64,
    at: Point,
    tick_now: f64,
    chord: DragChordMode,
    phase: DragPhase,
    mods: Modifiers,
    bands: &TrackBands,
    rows: Rect,
    scroll_y: f32,
    actions: &mut Vec<DockedArrangementAction>,
) {
    match zone {
        ClipZone::TrimStart => actions.push(DockedArrangementAction::Trim {
            clip,
            edge: ClipEdge::Start,
            phase,
            tick: tick_now,
            modifiers: mods,
        }),
        ClipZone::TrimEnd => actions.push(DockedArrangementAction::Trim {
            clip,
            edge: ClipEdge::End,
            phase,
            tick: tick_now,
            modifiers: mods,
        }),
        ClipZone::FadeIn => {
            let max_fade = ((clip_end - clip_start) / 2).max(0);
            let ticks = ((tick_now - clip_start as f64).round() as i64).clamp(0, max_fade);
            let curve_delta = ((press_at.y - at.y) / 60.0).clamp(-1.0, 1.0);
            actions.push(DockedArrangementAction::Fade {
                clip,
                edge: ClipEdge::Start,
                phase,
                ticks,
                curve_edit: mods.alt,
                curve_delta,
            });
        }
        ClipZone::FadeOut => {
            let max_fade = ((clip_end - clip_start) / 2).max(0);
            let ticks = ((clip_end as f64 - tick_now).round() as i64).clamp(0, max_fade);
            let curve_delta = ((press_at.y - at.y) / 60.0).clamp(-1.0, 1.0);
            actions.push(DockedArrangementAction::Fade {
                clip,
                edge: ClipEdge::End,
                phase,
                ticks,
                curve_edit: mods.alt,
                curve_delta,
            });
        }
        ClipZone::LoopLen => {
            let loop_ticks = ((tick_now - clip_start as f64).round() as i64).max(1);
            actions.push(DockedArrangementAction::LoopLen {
                clip,
                phase,
                loop_ticks,
            });
        }
        ClipZone::Gain => {
            let gain_db = y_to_gain_db(rect, at.y);
            actions.push(DockedArrangementAction::ClipGain {
                clip,
                phase,
                gain_db,
            });
        }
        ClipZone::Body | ClipZone::Header => {
            if chord == DragChordMode::Slip {
                actions.push(DockedArrangementAction::Slip {
                    clip,
                    phase,
                    delta_ticks: tick_now - press_tick,
                });
            } else {
                let target_track = bands
                    .clamped_band_at(at.y - rows.y + scroll_y)
                    .and_then(|idx| bands.metrics_at(idx))
                    .map_or(origin_track, |m| m.track_id);
                actions.push(DockedArrangementAction::ClipDrag {
                    clip,
                    mode: chord,
                    phase,
                    delta_ticks: tick_now - press_tick,
                    target_track,
                    modifiers: mods,
                });
            }
        }
    }
}

fn build_range_selection(
    from_tick: f64,
    to_tick: f64,
    from_band: usize,
    to_y: f32,
    bands: &TrackBands,
    rows: Rect,
    scroll_y: f32,
) -> Option<RangeSelection> {
    let to_band = bands.clamped_band_at(to_y - rows.y + scroll_y)?;
    let lo_band = from_band.min(to_band);
    let hi_band = from_band.max(to_band);
    let mut tracks = Vec::with_capacity(hi_band - lo_band + 1);
    for idx in lo_band..=hi_band {
        if let Some(m) = bands.metrics_at(idx) {
            tracks.push(m.track_id);
        }
    }
    let a = from_tick.round() as i64;
    let b = to_tick.round() as i64;
    let sel = RangeSelection::new(a, b, tracks);
    (!sel.is_empty()).then_some(sel)
}

fn bar_index_at(tick: i64, meters: &[MeterEntry]) -> i64 {
    let tick = tick.max(0);
    let mut bar_idx: i64 = 0;
    let mut seg_start: i64 = 0;
    let mut seg_bar: i64 = 3840;
    for m in meters
        .iter()
        .filter(|m| m.beats_per_bar > 0 && m.beat_ticks > 0)
    {
        let m_start = m.start.max(0);
        if m_start > tick {
            break;
        }
        if m_start > seg_start {
            bar_idx = bar_idx.saturating_add((m_start - seg_start + seg_bar - 1) / seg_bar);
            seg_start = m_start;
        }
        seg_bar = i64::from(m.beats_per_bar)
            .saturating_mul(m.beat_ticks)
            .max(1);
    }
    bar_idx.saturating_add((tick - seg_start) / seg_bar)
}

fn draw_alternating_bars(
    ui: &mut Ui,
    area: Rect,
    viewport: Viewport,
    meters: &[MeterEntry],
    marks: &[crate::timeline::RulerMark],
) {
    if area.is_empty() {
        return;
    }
    let palette = ui.theme().palette;
    let dark = ui.theme().is_dark();
    let odd_bg = palette
        .surface_canvas
        .mix(palette.shell_inset, if dark { 0.44 } else { 0.35 });
    let bar_ticks: Vec<i64> = marks
        .iter()
        .filter(|m| m.level == RulerLevel::Bar)
        .map(|m| m.tick)
        .collect();
    if bar_ticks.is_empty() {
        let left_tick = viewport.left.max(0.0).floor() as i64;
        if bar_index_at(left_tick, meters).rem_euclid(2) == 1 {
            fill(ui, area, odd_bg);
        }
        return;
    }
    let stride = if bar_ticks.len() >= 2 {
        (bar_index_at(bar_ticks[1], meters) - bar_index_at(bar_ticks[0], meters)).max(1)
    } else {
        1
    };
    let first_x = (area.x + viewport.tick_to_px(bar_ticks[0] as f64))
        .round()
        .min(area.right());
    if first_x > area.x {
        let lead_group = (bar_index_at(bar_ticks[0], meters) / stride) - 1;
        if lead_group.rem_euclid(2) == 1 {
            fill(
                ui,
                Rect::new(area.x, area.y, first_x - area.x, area.height),
                odd_bg,
            );
        }
    }
    for (i, &t0) in bar_ticks.iter().enumerate() {
        let x0 = (area.x + viewport.tick_to_px(t0 as f64))
            .round()
            .max(area.x);
        let x1 = bar_ticks.get(i + 1).map_or(area.right(), |&t1| {
            (area.x + viewport.tick_to_px(t1 as f64))
                .round()
                .min(area.right())
        });
        if x1 > x0 && (bar_index_at(t0, meters) / stride).rem_euclid(2) == 1 {
            fill(ui, Rect::new(x0, area.y, x1 - x0, area.height), odd_bg);
        }
    }
}

fn draw_header_msr_pill(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    label: &str,
    active: bool,
    active_color: Color,
) -> Interaction {
    let hit = ui.interact(id, rect);
    let palette = ui.theme().palette;
    let dark = ui.theme().is_dark();
    let radius = ui.theme().radius(5.0);
    if active {
        ui.scene().push(Command::Shadow {
            rect,
            radius,
            offset: Point::new(0.0, 0.0),
            blur: 5.0,
            spread: 0.0,
            color: active_color.with_alpha(if dark { 0.34 } else { 0.24 }),
        });
        let bg = if hit.hovered {
            active_color.mix(palette.highlight, 0.14)
        } else {
            active_color
        };
        ui.scene().push(Command::Rect {
            rect,
            radius,
            color: bg,
        });
        let ink = best_text_on(
            bg,
            Color::rgb(0xFF, 0xFF, 0xFF),
            Color::rgb(0x11, 0x14, 0x18),
        );
        ui.label(rect, label, TEXT_10.medium(), ink, Align::Center);
    } else {
        let bg = if hit.hovered {
            palette.surface_hover
        } else {
            palette
                .surface_raised
                .with_alpha(if dark { 0.72 } else { 0.86 })
        };
        ui.scene().push(Command::Rect {
            rect,
            radius,
            color: bg,
        });
        ui.scene().push(Command::Outline {
            rect,
            radius,
            width: 1.0,
            color: if hit.hovered {
                palette.border_strong.with_alpha(0.75)
            } else {
                palette.border_subtle.with_alpha(0.70)
            },
        });
        let ink = if hit.hovered {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        ui.label(rect, label, TEXT_10.medium(), ink, Align::Center);
    }
    hit
}
