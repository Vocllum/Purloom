use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

use super::touch::{finite, Pad, Stroke};
use super::DragPhase;
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, TEXT_10, TEXT_11, TEXT_12};
use crate::timeline::{ruler, snap, MeterEntry, RulerLevel, SnapSettings, Viewport, MAX_TICK};
use crate::{Align, Axis, Scroll, Ui, WidgetId};

const AUTO: WidgetId = WidgetId::new("automation");
const HBAR: WidgetId = AUTO.child(3);
const REARM_ALL: WidgetId = AUTO.child(8);
const STACK_VBAR: WidgetId = AUTO.child(9);
const STACK_LANE_CANVAS_BASE: u64 = 10_000;
const STACK_LANE_COLLAPSE_BASE: u64 = 20_000;
const STACK_LANE_REARM_BASE: u64 = 30_000;
const STACK_LANE_BYPASS_BASE: u64 = 40_000;

const LIST_WIDTH: f32 = 224.0;
pub const AUTOMATION_ROW: f32 = 26.0;
pub const STACKED_LANE_HEADER_HEIGHT: f32 = 24.0;
pub const STACKED_LANE_MIN_HEIGHT: f32 = 64.0;
pub const REARM_LABEL: &str = "Re-arm";
const RULER_HEIGHT: f32 = 22.0;
const BAR: f32 = 12.0;
const HOLD_WIDTH: f32 = 64.0;
const HOLD_MIN_WIDTH: f32 = 52.0;
const POINT_RADIUS: f32 = 5.0;
const PICK_RADIUS: f32 = 10.0;
const TENSION_PICK_RADIUS: f32 = 9.0;
const TENSION_HANDLE_RADIUS: f32 = 4.0;
const TENSION_MIN_SPAN_PX: f32 = 28.0;
const TENSION_DRAG_PIXELS: f32 = 120.0;
const AREA_FILL_ALPHA: f32 = 0.14;
const OVERRIDE_DIM_ALPHA: f32 = 0.45;
const MARGIN: f32 = 12.0;
const WHEEL_ZOOM: f64 = 1.2;
const LIMIT: f64 = 1.0e12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetView {
    pub name: String,
    pub automated: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointView {
    pub tick: i64,
    pub unit: f32,
    pub hold: bool,
    pub selected: bool,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneLook<'a> {
    pub points: &'a [PointView],
    pub base_unit: f32,
    pub base_text: &'a str,
    pub top: &'a str,
    pub bottom: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomationView<'a> {
    pub targets: &'a [TargetView],
    pub lane: Option<LaneLook<'a>>,
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub playhead: Option<i64>,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AutomationAction {
    Target(usize),
    Select(Option<usize>),
    Add {
        tick: f64,
        unit: f32,
    },
    Move {
        point: usize,
        origin: i64,
        phase: DragPhase,
        tick: f64,
        unit: f32,
    },
    Remove {
        point: usize,
        origin: i64,
    },
    ToggleHold {
        point: usize,
        origin: i64,
    },
    Clear,
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomationLayout {
    pub list: Rect,
    pub ruler: Rect,
    pub canvas: Rect,
    pub hbar: Rect,
    pub hold: Rect,
    pub clear: Rect,
}

/// Segment interpolation shape between point `i` and point `i + 1`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SegmentCurve {
    #[default]
    Linear,
    Hold,
    /// Smooth exponential/power curve with tension in `[-1.0, 1.0]`.
    /// `0.0` is linear, positive bows upward toward the end value, negative bows downward.
    Curve {
        tension: f32,
    },
    /// Symmetric S-curve easing with tension in `[-1.0, 1.0]`.
    /// `0.0` is linear, positive steepens the midpoint slope, negative flattens the midpoint.
    SCurve {
        tension: f32,
    },
}

impl SegmentCurve {
    pub fn tension(self) -> f32 {
        match self {
            Self::Linear | Self::Hold => 0.0,
            Self::Curve { tension } | Self::SCurve { tension } => clamp_tension(tension),
        }
    }

    pub fn with_tension(self, tension: f32) -> Self {
        let clamped = clamp_tension(tension);
        match self {
            Self::Hold => Self::Hold,
            Self::SCurve { .. } => {
                if clamped.abs() <= 1.0e-4 {
                    Self::Linear
                } else {
                    Self::SCurve { tension: clamped }
                }
            }
            Self::Linear | Self::Curve { .. } => {
                if clamped.abs() <= 1.0e-4 {
                    Self::Linear
                } else {
                    Self::Curve { tension: clamped }
                }
            }
        }
    }

    pub fn is_curved(self) -> bool {
        matches!(self, Self::Curve { .. } | Self::SCurve { .. }) && self.tension().abs() > 1.0e-4
    }
}

pub fn clamp_tension(tension: f32) -> f32 {
    if tension.is_finite() {
        tension.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Evaluates normalized curve progress `u ∈ [0, 1]` at normalized segment position `t ∈ [0, 1]`.
pub fn eval_segment(curve: SegmentCurve, t: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match curve {
        SegmentCurve::Linear => t,
        SegmentCurve::Hold => {
            if t < 1.0 {
                0.0
            } else {
                1.0
            }
        }
        SegmentCurve::Curve { tension } => {
            let k = clamp_tension(tension);
            if k.abs() <= 1.0e-6 {
                return t;
            }
            let exp = 2.0_f32.powf(-3.0 * k);
            t.powf(exp).clamp(0.0, 1.0)
        }
        SegmentCurve::SCurve { tension } => {
            let k = clamp_tension(tension);
            if k.abs() <= 1.0e-6 {
                return t;
            }
            let p = 2.0_f32.powf(3.0 * k);
            if t <= 0.5 {
                (0.5 * (2.0 * t).powf(p)).clamp(0.0, 1.0)
            } else {
                (1.0 - 0.5 * (2.0 * (1.0 - t)).powf(p)).clamp(0.0, 1.0)
            }
        }
    }
}

/// Evaluates the interpolated normalized lane value (`0.0..=1.0`) between two points.
#[allow(dead_code)]
pub fn eval_segment_unit(curve: SegmentCurve, from_unit: f32, to_unit: f32, t: f32) -> f32 {
    let a = if from_unit.is_finite() {
        from_unit.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let b = if to_unit.is_finite() {
        to_unit.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match curve {
        SegmentCurve::Hold => {
            if t.is_finite() && t >= 1.0 {
                b
            } else {
                a
            }
        }
        _ => (a + (b - a) * eval_segment(curve, t)).clamp(0.0, 1.0),
    }
}

/// Computes the screen position of a segment's mid-point tension drag handle (`t = 0.5`).
pub fn segment_tension_handle(from: Point, to: Point, curve: SegmentCurve) -> Point {
    let mid_u = eval_segment(curve, 0.5);
    Point::new((from.x + to.x) * 0.5, from.y + (to.y - from.y) * mid_u)
}

/// Samples polyline vertices for painting a segment between `from` and `to`.
pub fn sample_segment_points(from: Point, to: Point, curve: SegmentCurve) -> Vec<Point> {
    match curve {
        SegmentCurve::Hold => vec![from, Point::new(to.x, from.y), to],
        SegmentCurve::Linear => vec![from, to],
        SegmentCurve::Curve { .. } | SegmentCurve::SCurve { .. } => {
            if !curve.is_curved() || (to.x - from.x).abs() < 2.0 {
                return vec![from, to];
            }
            let steps = ((to.x - from.x).abs() / 4.0).clamp(8.0, 48.0) as usize;
            let mut pts = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let u = eval_segment(curve, t);
                pts.push(Point::new(
                    from.x + (to.x - from.x) * t,
                    from.y + (to.y - from.y) * u,
                ));
            }
            pts
        }
    }
}

/// Snaps a newly-added automation tick to `grid_step` unless `bypass` (Shift/Alt) is active.
pub fn snap_automation_tick(raw_tick: f64, grid_step: i64, bypass: bool) -> f64 {
    let clamped = sane(raw_tick).clamp(0.0, MAX_TICK as f64);
    if bypass || grid_step <= 0 {
        return clamped;
    }
    let settings = SnapSettings {
        enabled: true,
        to_edges: false,
    };
    snap(clamped.round() as i64, grid_step, &[], settings, false) as f64
}

/// Manual Automation Override Latch status (R2 §4.5 / Figma latch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AutomationOverrideState {
    #[default]
    Active,
    /// Parameter was adjusted manually while automation write was off.
    /// Existing points remain intact; lane dims and exposes `↺ Re-arm`.
    Overridden,
    /// Automation lane is explicitly muted/bypassed.
    Bypassed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CurvedPointView {
    pub id: u64,
    pub tick: i64,
    pub unit: f32,
    pub curve: SegmentCurve,
    pub selected: bool,
    pub text: String,
}

/// One lane inside a stacked multi-lane automation editor or arrangement sub-lane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackedLaneView<'a> {
    pub id: u64,
    pub name: &'a str,
    pub color: Color,
    pub points: &'a [CurvedPointView],
    pub base_unit: f32,
    pub base_text: &'a str,
    pub top: &'a str,
    pub bottom: &'a str,
    pub height: f32,
    pub collapsed: bool,
    pub override_state: AutomationOverrideState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackedAutomationView<'a> {
    pub lanes: &'a [StackedLaneView<'a>],
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub meters: &'a [MeterEntry],
    pub grid_step: i64,
    pub playhead: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CurvedAutomationAction {
    SelectPoints {
        lane_id: u64,
        point_ids: Vec<u64>,
        additive: bool,
    },
    AddPoint {
        lane_id: u64,
        tick: f64,
        unit: f32,
    },
    MovePoints {
        lane_id: u64,
        point_ids: Vec<u64>,
        delta_ticks: f64,
        delta_unit: f32,
        phase: DragPhase,
    },
    RemovePoint {
        lane_id: u64,
        point_id: u64,
    },
    SetSegmentCurve {
        lane_id: u64,
        point_id: u64,
        curve: SegmentCurve,
        phase: DragPhase,
    },
    RearmOverride {
        lane_id: u64,
    },
    RearmAllOverrides,
    ToggleLaneCollapse {
        lane_id: u64,
    },
    ToggleLaneBypass {
        lane_id: u64,
    },
    Zoom {
        anchor_px: f32,
        factor: f64,
    },
    ScrollTimeline {
        left_ticks: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ShownPoint {
    index: usize,
    id: u64,
    center: Point,
    tick: i64,
    unit: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ShownTension {
    point_id: u64,
    origin_tick: i64,
    handle: Point,
    from: Point,
    to: Point,
    curve: SegmentCurve,
}

#[derive(Clone, Debug, PartialEq)]
enum AutoDrag {
    MultiPoints {
        start_tick: f64,
        start_unit: f32,
        members: Vec<(usize, u64, i64, f32)>,
    },
    Tension {
        point_id: u64,
        origin_tick: i64,
        start_y: f32,
        start_curve: SegmentCurve,
        sign: f32,
    },
    Marquee {
        from: Point,
        current: Point,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
struct StackLaneState {
    pad: Pad,
    drag: Option<AutoDrag>,
    shown: Vec<ShownPoint>,
    tensions: Vec<ShownTension>,
    selected_ids: BTreeSet<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutomationState {
    pad: Pad,
    list: Scroll,
    horizontal: Scroll,
    stack_scroll: Scroll,
    drag: Option<AutoDrag>,
    shown: Vec<ShownPoint>,
    tensions: Vec<ShownTension>,
    selected_indices: BTreeSet<usize>,
    local_curves: BTreeMap<i64, SegmentCurve>,
    override_state: AutomationOverrideState,
    rearm_requested: bool,
    stacked_lanes: BTreeMap<u64, StackLaneState>,
}

pub fn automation_point(canvas: Rect, viewport: Viewport, tick: i64, unit: f32) -> Point {
    let inner = inset(canvas, 0.0, MARGIN);
    let unit = if unit.is_nan() {
        0.0
    } else {
        unit.clamp(0.0, 1.0)
    };
    Point::new(
        canvas.x + viewport.tick_to_px(tick as f64),
        inner.bottom() - unit * inner.height,
    )
}

pub fn automation_layout(rect: Rect) -> AutomationLayout {
    let rect = tidy(rect);
    let (list, main) = split_left(rect, LIST_WIDTH.min((rect.width / 3.0).floor()));
    let main = Rect::new(
        main.x + SPACE_2,
        main.y,
        (main.width - SPACE_2).max(0.0),
        main.height,
    );
    let (bar_row, rest) = split_bottom(main, BAR);
    let (ruler_row, canvas) = split_top(rest, RULER_HEIGHT);
    let clear = Rect::new(
        (ruler_row.right() - 92.0).max(ruler_row.x),
        ruler_row.y,
        92.0_f32.min(ruler_row.width),
        RULER_HEIGHT,
    );
    let hold_right = (clear.x - SPACE_1).max(ruler_row.x);
    let room = hold_right - ruler_row.x;
    let hold_width = if room < HOLD_MIN_WIDTH {
        0.0
    } else {
        room.min(HOLD_WIDTH)
    };
    let hold = Rect::new(
        hold_right - hold_width,
        ruler_row.y,
        hold_width,
        RULER_HEIGHT,
    );
    AutomationLayout {
        list,
        ruler: ruler_row,
        canvas,
        hbar: bar_row,
        hold,
        clear,
    }
}

fn fill(ui: &mut Ui, rect: Rect, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        ui.scene().push(Command::Rect {
            rect,
            radius: 0.0,
            color,
        });
    }
}

#[allow(dead_code)]
fn outline(ui: &mut Ui, rect: Rect, width: f32, color: Color) {
    let edges = [
        Rect::new(rect.x, rect.y, rect.width, width),
        Rect::new(rect.x, rect.bottom() - width, rect.width, width),
        Rect::new(rect.x, rect.y, width, rect.height),
        Rect::new(rect.right() - width, rect.y, width, rect.height),
    ];
    for edge in edges {
        fill(ui, edge, color);
    }
}

fn diamond(center: Point, radius: f32) -> Vec<Point> {
    vec![
        Point::new(center.x, center.y - radius),
        Point::new(center.x + radius, center.y),
        Point::new(center.x, center.y + radius),
        Point::new(center.x - radius, center.y),
    ]
}

fn sane(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-LIMIT, LIMIT)
    }
}

fn marquee_rect(a: Point, b: Point) -> Rect {
    Rect::new(
        a.x.min(b.x),
        a.y.min(b.y),
        (a.x - b.x).abs(),
        (a.y - b.y).abs(),
    )
}

fn canvas_y(canvas: Rect, unit: f32) -> f32 {
    let inner = inset(canvas, 0.0, MARGIN);
    let unit = if unit.is_nan() {
        0.0
    } else {
        unit.clamp(0.0, 1.0)
    };
    inner.bottom() - unit * inner.height
}

fn canvas_unit_at(canvas: Rect, y: f32) -> f32 {
    let inner = inset(canvas, 0.0, MARGIN);
    let fraction = f64::from(inner.bottom() - y) / f64::from(inner.height.max(1.0));
    sane(fraction).clamp(0.0, 1.0) as f32
}

fn pick_point(shown: &[ShownPoint], at: Point) -> Option<ShownPoint> {
    shown
        .iter()
        .rev()
        .find(|pt| {
            f64::from(pt.center.x - at.x).hypot(f64::from(pt.center.y - at.y))
                <= f64::from(PICK_RADIUS)
        })
        .copied()
}

fn pick_tension(tensions: &[ShownTension], at: Point) -> Option<ShownTension> {
    tensions
        .iter()
        .rev()
        .find(|seg| {
            f64::from(seg.handle.x - at.x).hypot(f64::from(seg.handle.y - at.y))
                <= f64::from(TENSION_PICK_RADIUS)
        })
        .copied()
}

fn tension_drag_delta(from: Point, to: Point, start_y: f32, at_y: f32, fine: bool) -> f32 {
    let sign = if to.y <= from.y { -1.0 } else { 1.0 };
    let scale = if fine {
        TENSION_DRAG_PIXELS * 4.0
    } else {
        TENSION_DRAG_PIXELS
    };
    sign * (at_y - start_y) / scale
}

impl Ui {
    /// Reusable curved automation lane body painter (usable both in standalone dock and
    /// embedded arrangement sub-lanes).
    pub fn automation_lane_body(
        &mut self,
        canvas: Rect,
        viewport: Viewport,
        points: &[CurvedPointView],
        base: (f32, &str),
        color: Color,
        override_state: AutomationOverrideState,
    ) {
        let p = self.theme().palette;
        let lane_alpha = match override_state {
            AutomationOverrideState::Active => 1.0,
            AutomationOverrideState::Overridden => OVERRIDE_DIM_ALPHA,
            AutomationOverrideState::Bypassed => 0.35,
        };
        let stroke_color = match override_state {
            AutomationOverrideState::Overridden => color
                .mix(p.accent_automation_override, 0.35)
                .with_alpha(lane_alpha),
            _ => color.with_alpha(lane_alpha),
        };
        let mut shown = Vec::new();
        let mut tensions = Vec::new();
        self.push_clip(canvas);
        if points.is_empty() {
            let y = canvas_y(canvas, base.0).round();
            for step in 0..((canvas.width / 10.0) as usize) {
                fill(
                    self,
                    Rect::new(canvas.x + step as f32 * 10.0, y, 5.0, 1.0),
                    stroke_color,
                );
            }
            if !base.1.is_empty() {
                self.label(
                    Rect::new(canvas.x + 6.0, y - 16.0, 360.0, 14.0),
                    base.1,
                    TEXT_11,
                    p.text_secondary,
                    Align::Start,
                );
            }
        } else {
            self.draw_curved_points(
                canvas,
                viewport,
                points,
                stroke_color,
                override_state == AutomationOverrideState::Active,
                None,
                &mut shown,
                &mut tensions,
            );
        }
        self.pop_clip();
    }

    /// Commercial stacked multi-lane curved automation editor with per-lane headers,
    /// tension handles, marquee selection, multi-point drag, and `↺ Re-arm` override latches.
    pub fn stacked_automation_editor(
        &mut self,
        rect: Rect,
        view: &StackedAutomationView,
        state: &mut AutomationState,
    ) -> Vec<CurvedAutomationAction> {
        let rect = tidy(rect);
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let header_w = LIST_WIDTH.min((rect.width / 3.0).floor());
        let (top_row, body) = split_top(rect, RULER_HEIGHT);
        let (hbar_row, body) = split_bottom(body, BAR);
        let (vbar_rect, body) = split_right(body, BAR);
        let (corner, ruler_rect) = split_left(top_row, header_w);
        let ruler_rect = Rect::new(
            ruler_rect.x,
            ruler_rect.y,
            (ruler_rect.width - BAR).max(0.0),
            ruler_rect.height,
        );

        fill(self, corner, p.ruler_background);
        fill(self, ruler_rect, p.ruler_background);
        fill(
            self,
            Rect::new(rect.x, top_row.bottom() - 1.0, rect.width, 1.0),
            p.border_subtle.with_alpha(if dark { 0.65 } else { 0.85 }),
        );

        let overridden_count = view
            .lanes
            .iter()
            .filter(|lane| lane.override_state == AutomationOverrideState::Overridden)
            .count();
        if overridden_count > 0 && corner.width >= 80.0 {
            let text = format!("{REARM_LABEL} ({overridden_count})");
            let pill = inset(corner, SPACE_1, 2.0);
            let hit = self.interact(REARM_ALL, pill);
            self.scene().push(Command::Rect {
                rect: pill,
                radius: RADIUS_PILL,
                color: if hit.hovered {
                    p.accent_automation_override.with_alpha(0.28)
                } else {
                    p.accent_automation_override.with_alpha(0.18)
                },
            });
            self.scene().push(Command::Outline {
                rect: pill,
                radius: RADIUS_PILL,
                width: 1.0,
                color: p.accent_automation_override.with_alpha(0.75),
            });
            self.label(pill, &text, TEXT_10.medium(), p.text_primary, Align::Center);
            if hit.clicked {
                actions.push(CurvedAutomationAction::RearmAllOverrides);
            }
        } else {
            self.label(
                inset(corner, SPACE_2, 0.0),
                "Automation Lanes",
                TEXT_11.medium(),
                p.text_muted,
                Align::Start,
            );
        }

        // Properly clipped ruler (never +400.0 bleed!).
        let marks = ruler(view.viewport, f64::from(ruler_rect.width), view.meters);
        self.push_clip(ruler_rect);
        for mark in &marks {
            let x = (ruler_rect.x + view.viewport.tick_to_px(mark.tick as f64)).round();
            let (height, color) = match mark.level {
                RulerLevel::Bar => (
                    (ruler_rect.height * 0.72).floor(),
                    p.border_strong.with_alpha(0.72),
                ),
                RulerLevel::Beat => (
                    (ruler_rect.height * 0.38).floor(),
                    p.border_subtle.with_alpha(0.85),
                ),
                RulerLevel::Tick => (
                    (ruler_rect.height * 0.24).floor(),
                    p.border_subtle.with_alpha(0.60),
                ),
            };
            fill(
                self,
                Rect::new(x, ruler_rect.bottom() - height, 1.0, height),
                color,
            );
            if let Some(text) = &mark.label {
                self.label(
                    Rect::new(x + 4.0, ruler_rect.y + 2.0, 80.0, 14.0),
                    text,
                    TEXT_10.mono(),
                    p.text_secondary,
                    Align::Start,
                );
            }
        }
        self.pop_clip();

        let total_height: f32 = view
            .lanes
            .iter()
            .map(|lane| {
                if lane.collapsed {
                    STACKED_LANE_HEADER_HEIGHT
                } else {
                    lane.height.max(STACKED_LANE_MIN_HEIGHT)
                }
            })
            .sum();
        let wheel = self.wheel_over(body);
        let wheel_modifies_timeline = self.events().iter().any(|ev| {
            matches!(
                ev,
                crate::Event::Wheel { modifiers, .. }
                    if modifiers.primary() || modifiers.control || modifiers.shift
            )
        });
        if wheel != 0.0 && !wheel_modifies_timeline {
            state.stack_scroll.offset =
                crate::wheel_offset(total_height, body.height, state.stack_scroll.offset, wheel);
        }
        state.stack_scroll.offset = state
            .stack_scroll
            .offset
            .clamp(0.0, (total_height - body.height).max(0.0));

        self.push_clip(body);
        let mut cursor_y = body.y - state.stack_scroll.offset;
        for lane in view.lanes {
            let row_h = if lane.collapsed {
                STACKED_LANE_HEADER_HEIGHT
            } else {
                lane.height.max(STACKED_LANE_MIN_HEIGHT)
            };
            let row = Rect::new(body.x, cursor_y, body.width, row_h);
            cursor_y += row_h;
            if row.bottom() < body.y || row.y > body.bottom() {
                continue;
            }
            let (head, canvas) = split_left(row, header_w);
            self.draw_stacked_lane_header(head, lane, &mut actions);
            if !lane.collapsed {
                self.draw_stacked_lane_canvas(canvas, view, lane, &marks, state, &mut actions);
            } else {
                fill(self, canvas, p.shell_inset);
                self.label(
                    inset(canvas, SPACE_2, 0.0),
                    lane.base_text,
                    TEXT_10,
                    p.text_muted,
                    Align::Start,
                );
            }
            fill(
                self,
                Rect::new(row.x, row.bottom() - 1.0, row.width, 1.0),
                p.border_subtle,
            );
        }
        self.pop_clip();

        self.scrollbar(
            STACK_VBAR,
            vbar_rect,
            Axis::Vertical,
            total_height,
            body.height,
            &mut state.stack_scroll,
        );
        let hbar = Rect::new(ruler_rect.x, hbar_row.y, ruler_rect.width, hbar_row.height);
        fill(self, hbar_row, p.shell_inset);
        let scale = view.viewport.scale.max(f64::MIN_POSITIVE);
        let content_px = (view.content_ticks.max(0.0) * scale).min(LIMIT) as f32;
        state.horizontal.offset = (view.viewport.px_to_tick(0.0) * scale).clamp(0.0, LIMIT) as f32;
        let moved = self.scrollbar(
            HBAR,
            hbar,
            Axis::Horizontal,
            content_px,
            ruler_rect.width,
            &mut state.horizontal,
        );
        if let Some(offset) = moved.changed {
            actions.push(CurvedAutomationAction::ScrollTimeline {
                left_ticks: f64::from(offset) / scale,
            });
        }
        actions
    }

    fn draw_stacked_lane_header(
        &mut self,
        head: Rect,
        lane: &StackedLaneView,
        actions: &mut Vec<CurvedAutomationAction>,
    ) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        fill(self, head, p.surface_panel);
        let pill_h = (head.height - 8.0).max(8.0);
        self.scene().push(Command::Rect {
            rect: Rect::new(head.x + 3.0, head.y + 4.0, 4.0, pill_h),
            radius: 2.0,
            color: lane.color,
        });
        fill(
            self,
            Rect::new(head.right() - 1.0, head.y, 1.0, head.height),
            p.border_subtle.with_alpha(if dark { 0.55 } else { 0.72 }),
        );

        let top_line = Rect::new(
            head.x + 8.0,
            head.y,
            (head.width - 10.0).max(0.0),
            STACKED_LANE_HEADER_HEIGHT.min(head.height),
        );
        let chevron = Rect::new(top_line.x, top_line.y, 20.0, top_line.height);
        let col_hit = self.interact_with_slop(
            AUTO.child(STACK_LANE_COLLAPSE_BASE + lane.id),
            chevron,
            24.0,
        );
        {
            let c = chevron.center();
            let mut chev = PathData::new();
            if lane.collapsed {
                chev.move_to(Point::new(c.x - 2.0, c.y - 3.5));
                chev.line_to(Point::new(c.x + 2.5, c.y));
                chev.line_to(Point::new(c.x - 2.0, c.y + 3.5));
            } else {
                chev.move_to(Point::new(c.x - 3.5, c.y - 2.0));
                chev.line_to(Point::new(c.x, c.y + 2.5));
                chev.line_to(Point::new(c.x + 3.5, c.y - 2.0));
            }
            self.scene().push(Command::Path {
                path: Arc::new(chev),
                fill: None,
                stroke: Some(StrokeStyle {
                    width: 1.5,
                    cap: LineCapStyle::Round,
                    join: LineJoinStyle::Round,
                    dash: None,
                    color: if col_hit.hovered {
                        p.text_primary
                    } else {
                        p.text_secondary
                    },
                }),
            });
        }
        if col_hit.clicked {
            actions.push(CurvedAutomationAction::ToggleLaneCollapse { lane_id: lane.id });
        }

        let bypass_rect = Rect::new(
            (top_line.right() - 26.0).max(chevron.right()),
            top_line.y + 3.0,
            24.0_f32.min((top_line.right() - chevron.right()).max(0.0)),
            (top_line.height - 6.0).max(0.0),
        );
        if bypass_rect.width >= 16.0 {
            let byp_hit = self.interact_with_slop(
                AUTO.child(STACK_LANE_BYPASS_BASE + lane.id),
                bypass_rect,
                24.0,
            );
            let bypassed = lane.override_state == AutomationOverrideState::Bypassed;
            self.scene().push(Command::Rect {
                rect: bypass_rect,
                radius: RADIUS_PILL,
                color: if bypassed {
                    p.shell_inset
                } else if byp_hit.hovered {
                    p.surface_hover
                } else {
                    lane.color.with_alpha(if dark { 0.22 } else { 0.16 })
                },
            });
            self.scene().push(Command::Outline {
                rect: bypass_rect,
                radius: RADIUS_PILL,
                width: 1.0,
                color: if bypassed {
                    p.border_subtle.with_alpha(0.65)
                } else {
                    lane.color.with_alpha(0.55)
                },
            });
            self.label(
                bypass_rect,
                if bypassed { "Off" } else { "On" },
                TEXT_10.medium(),
                if bypassed {
                    p.text_disabled
                } else {
                    p.text_primary
                },
                Align::Center,
            );
            if byp_hit.clicked {
                actions.push(CurvedAutomationAction::ToggleLaneBypass { lane_id: lane.id });
            }
        }

        let name_rect = Rect::new(
            chevron.right() + 2.0,
            top_line.y,
            (bypass_rect.x - chevron.right() - 4.0).max(0.0),
            top_line.height,
        );
        self.label(
            name_rect,
            lane.name,
            TEXT_12.medium(),
            p.text_primary,
            Align::Start,
        );

        if !lane.collapsed && head.height >= STACKED_LANE_HEADER_HEIGHT + 24.0 {
            let sub = Rect::new(
                head.x + 10.0,
                top_line.bottom() + 2.0,
                (head.width - 16.0).max(0.0),
                24.0,
            );
            if lane.override_state == AutomationOverrideState::Overridden {
                let rearm_w = 68.0_f32.min(sub.width);
                let rearm_rect = Rect::new(sub.right() - rearm_w, sub.y, rearm_w, sub.height);
                let pill_rect = Rect::new(
                    sub.x,
                    sub.y + 3.0,
                    (rearm_rect.x - sub.x - SPACE_1).max(0.0),
                    (sub.height - 6.0).max(0.0),
                );
                if pill_rect.width >= 36.0 {
                    self.scene().push(Command::Rect {
                        rect: pill_rect,
                        radius: RADIUS_PILL,
                        color: p.accent_automation_override.with_alpha(0.16),
                    });
                    self.label(
                        pill_rect,
                        "Overridden",
                        TEXT_10.medium(),
                        p.accent_automation_override,
                        Align::Center,
                    );
                }
                let hit = self.interact_with_slop(
                    AUTO.child(STACK_LANE_REARM_BASE + lane.id),
                    rearm_rect,
                    24.0,
                );
                let rearm_r = self.theme().radius(RADIUS_CONTROL);
                self.scene().push(Command::Rect {
                    rect: rearm_rect,
                    radius: rearm_r,
                    color: if hit.hovered {
                        p.accent_automation_override.with_alpha(0.28)
                    } else {
                        p.accent_automation_override.with_alpha(0.18)
                    },
                });
                self.scene().push(Command::Outline {
                    rect: rearm_rect,
                    radius: rearm_r,
                    width: 1.0,
                    color: p.accent_automation_override.with_alpha(0.75),
                });
                self.label(
                    rearm_rect,
                    REARM_LABEL,
                    TEXT_10.medium(),
                    p.text_primary,
                    Align::Center,
                );
                if hit.clicked {
                    actions.push(CurvedAutomationAction::RearmOverride { lane_id: lane.id });
                }
            } else {
                self.label(
                    sub,
                    lane.base_text,
                    TEXT_10.mono(),
                    p.text_muted,
                    Align::Start,
                );
            }
        }
    }

    fn draw_stacked_lane_canvas(
        &mut self,
        canvas: Rect,
        view: &StackedAutomationView,
        lane: &StackedLaneView,
        marks: &[crate::timeline::RulerMark],
        state: &mut AutomationState,
        actions: &mut Vec<CurvedAutomationAction>,
    ) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        fill(self, canvas, p.surface_canvas);
        self.push_clip(canvas);
        draw_auto_alternating_bars(self, canvas, view.viewport, view.meters, marks);
        let inner = inset(canvas, 0.0, MARGIN);
        let h_line = p.grid_line.with_alpha(if dark { 0.16 } else { 0.22 });
        let h_mid = p.grid_bar_line.with_alpha(if dark { 0.24 } else { 0.28 });
        for step in 0..=4 {
            let y = inner.y + inner.height * step as f32 / 4.0;
            fill(
                self,
                Rect::new(canvas.x, y.round(), canvas.width, 1.0),
                if step == 2 { h_mid } else { h_line },
            );
        }
        let bar_col = p.grid_bar_line.with_alpha(if dark { 0.40 } else { 0.42 });
        let beat_col = p.grid_line.with_alpha(if dark { 0.20 } else { 0.24 });
        for mark in marks {
            let x = (canvas.x + view.viewport.tick_to_px(mark.tick as f64)).round();
            let color = if mark.level == RulerLevel::Bar {
                bar_col
            } else {
                beat_col
            };
            fill(self, Rect::new(x, canvas.y, 1.0, canvas.height), color);
        }

        let lane_alpha = match lane.override_state {
            AutomationOverrideState::Active => 1.0,
            AutomationOverrideState::Overridden => OVERRIDE_DIM_ALPHA,
            AutomationOverrideState::Bypassed => 0.35,
        };
        let stroke_color = match lane.override_state {
            AutomationOverrideState::Overridden => lane
                .color
                .mix(p.accent_automation_override, 0.35)
                .with_alpha(lane_alpha),
            _ => lane.color.with_alpha(lane_alpha),
        };

        let mut shown = Vec::new();
        let mut tensions = Vec::new();
        if lane.points.is_empty() {
            let y = canvas_y(canvas, lane.base_unit).round();
            let mut dash_path = PathData::new();
            dash_path.move_to(Point::new(canvas.x, y));
            dash_path.line_to(Point::new(canvas.right(), y));
            self.scene().push(Command::Path {
                path: Arc::new(dash_path),
                fill: None,
                stroke: Some(StrokeStyle {
                    width: 1.5,
                    cap: LineCapStyle::Round,
                    join: LineJoinStyle::Round,
                    dash: Some(Arc::from([5.0, 5.0])),
                    color: stroke_color.with_alpha(stroke_color.a * 0.72),
                }),
            });
        } else {
            let hover_pt = self.pointer().and_then(finite);
            self.draw_curved_points(
                canvas,
                view.viewport,
                lane.points,
                stroke_color,
                lane.override_state == AutomationOverrideState::Active,
                hover_pt,
                &mut shown,
                &mut tensions,
            );
        }

        if let Some(tick) = view.playhead {
            let x = (canvas.x + view.viewport.tick_to_px(tick as f64)).round();
            fill(
                self,
                Rect::new(x - 2.0, canvas.y, 5.0, canvas.height),
                p.playhead_glow.with_alpha(p.playhead_glow.a * 0.55),
            );
            fill(
                self,
                Rect::new(x - 1.0, canvas.y, 3.0, canvas.height),
                p.playhead_glow,
            );
            fill(
                self,
                Rect::new(x, canvas.y, 1.5, canvas.height),
                p.accent_playhead,
            );
        }

        let lane_state = state.stacked_lanes.entry(lane.id).or_default();
        let esc_pressed = self.events().iter().any(|ev| {
            matches!(
                ev,
                crate::Event::Key {
                    key: crate::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        });
        if esc_pressed {
            match lane_state.drag.take() {
                Some(AutoDrag::MultiPoints { members, .. }) => {
                    actions.push(CurvedAutomationAction::MovePoints {
                        lane_id: lane.id,
                        point_ids: members.iter().map(|m| m.1).collect(),
                        delta_ticks: 0.0,
                        delta_unit: 0.0,
                        phase: DragPhase::Cancel,
                    });
                }
                Some(AutoDrag::Tension {
                    point_id,
                    start_curve,
                    ..
                }) => {
                    actions.push(CurvedAutomationAction::SetSegmentCurve {
                        lane_id: lane.id,
                        point_id,
                        curve: start_curve,
                        phase: DragPhase::Cancel,
                    });
                }
                _ => {}
            }
        }
        let strokes =
            lane_state
                .pad
                .run(self, AUTO.child(STACK_LANE_CANVAS_BASE + lane.id), canvas);
        let wheel = lane_state.pad.wheel();
        let held = lane_state.pad.modifiers();
        if (wheel.x != 0.0 || wheel.y != 0.0)
            && (held.primary() || held.control || held.shift || wheel.x != 0.0)
        {
            let scale = view.viewport.scale.max(f64::MIN_POSITIVE);
            if held.primary() || held.control {
                let anchor = self
                    .pointer()
                    .map_or(canvas.width / 2.0, |at| (at.x - canvas.x).max(0.0));
                actions.push(CurvedAutomationAction::Zoom {
                    anchor_px: anchor,
                    factor: WHEEL_ZOOM.powf(f64::from(wheel.y).clamp(-8.0, 8.0)),
                });
            } else {
                let pan = f64::from(wheel.x) + if held.shift { f64::from(wheel.y) } else { 0.0 };
                let left = view.viewport.px_to_tick(0.0)
                    - pan * f64::from(crate::SCROLL_LINE_PIXELS) / scale;
                actions.push(CurvedAutomationAction::ScrollTimeline {
                    left_ticks: left.clamp(0.0, LIMIT),
                });
            }
        }
        let tick_at = |x: f32| view.viewport.px_to_tick(f64::from(x) - f64::from(canvas.x));
        for stroke in strokes {
            match stroke {
                Stroke::Tap {
                    at,
                    double,
                    modifiers,
                } => {
                    if let Some(pt) = pick_point(&lane_state.shown, at) {
                        if double {
                            actions.push(CurvedAutomationAction::RemovePoint {
                                lane_id: lane.id,
                                point_id: pt.id,
                            });
                        } else {
                            if !modifiers.shift {
                                lane_state.selected_ids.clear();
                            }
                            lane_state.selected_ids.insert(pt.id);
                            actions.push(CurvedAutomationAction::SelectPoints {
                                lane_id: lane.id,
                                point_ids: vec![pt.id],
                                additive: modifiers.shift,
                            });
                        }
                    } else if let Some(seg) = pick_tension(&lane_state.tensions, at) {
                        if double {
                            actions.push(CurvedAutomationAction::SetSegmentCurve {
                                lane_id: lane.id,
                                point_id: seg.point_id,
                                curve: SegmentCurve::Linear,
                                phase: DragPhase::End,
                            });
                        }
                    } else {
                        let bypass = modifiers.shift || modifiers.alt;
                        actions.push(CurvedAutomationAction::AddPoint {
                            lane_id: lane.id,
                            tick: snap_automation_tick(tick_at(at.x), view.grid_step, bypass),
                            unit: canvas_unit_at(canvas, at.y),
                        });
                    }
                }
                Stroke::Begin {
                    from,
                    at,
                    modifiers,
                } => {
                    if let Some(pt) = pick_point(&lane_state.shown, from) {
                        let multi = lane.points.iter().filter(|p| p.selected).count() > 1
                            && lane.points.iter().any(|p| p.id == pt.id && p.selected);
                        let members: Vec<(usize, u64, i64, f32)> = if multi {
                            lane.points
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| p.selected)
                                .map(|(i, p)| (i, p.id, p.tick, p.unit))
                                .collect()
                        } else {
                            vec![(pt.index, pt.id, pt.tick, pt.unit)]
                        };
                        let ids: Vec<u64> = members.iter().map(|m| m.1).collect();
                        let start_tick = tick_at(from.x);
                        let start_unit = canvas_unit_at(canvas, from.y);
                        let dt = tick_at(at.x) - start_tick;
                        let du = (canvas_unit_at(canvas, at.y) - start_unit)
                            * if modifiers.shift { 0.25 } else { 1.0 };
                        lane_state.drag = Some(AutoDrag::MultiPoints {
                            start_tick,
                            start_unit,
                            members,
                        });
                        actions.push(CurvedAutomationAction::MovePoints {
                            lane_id: lane.id,
                            point_ids: ids,
                            delta_ticks: dt,
                            delta_unit: du,
                            phase: DragPhase::Begin,
                        });
                    } else if let Some(seg) = pick_tension(&lane_state.tensions, from) {
                        let sign = if seg.to.y <= seg.from.y { -1.0 } else { 1.0 };
                        let dt =
                            tension_drag_delta(seg.from, seg.to, from.y, at.y, modifiers.shift);
                        let next = seg.curve.with_tension(seg.curve.tension() + dt);
                        lane_state.drag = Some(AutoDrag::Tension {
                            point_id: seg.point_id,
                            origin_tick: seg.origin_tick,
                            start_y: from.y,
                            start_curve: seg.curve,
                            sign,
                        });
                        actions.push(CurvedAutomationAction::SetSegmentCurve {
                            lane_id: lane.id,
                            point_id: seg.point_id,
                            curve: next,
                            phase: DragPhase::Begin,
                        });
                    } else {
                        lane_state.drag = Some(AutoDrag::Marquee { from, current: at });
                    }
                }
                Stroke::Update { at, modifiers, .. } => match &mut lane_state.drag {
                    Some(AutoDrag::MultiPoints {
                        start_tick,
                        start_unit,
                        members,
                        ..
                    }) => {
                        let ids: Vec<u64> = members.iter().map(|m| m.1).collect();
                        let dt = tick_at(at.x) - *start_tick;
                        let du = (canvas_unit_at(canvas, at.y) - *start_unit)
                            * if modifiers.shift { 0.25 } else { 1.0 };
                        actions.push(CurvedAutomationAction::MovePoints {
                            lane_id: lane.id,
                            point_ids: ids,
                            delta_ticks: dt,
                            delta_unit: du,
                            phase: DragPhase::Update,
                        });
                    }
                    Some(AutoDrag::Tension {
                        point_id,
                        start_y,
                        start_curve,
                        sign,
                        ..
                    }) => {
                        let scale = if modifiers.shift {
                            TENSION_DRAG_PIXELS * 4.0
                        } else {
                            TENSION_DRAG_PIXELS
                        };
                        let next = start_curve.with_tension(
                            start_curve.tension() + *sign * (at.y - *start_y) / scale,
                        );
                        actions.push(CurvedAutomationAction::SetSegmentCurve {
                            lane_id: lane.id,
                            point_id: *point_id,
                            curve: next,
                            phase: DragPhase::Update,
                        });
                    }
                    Some(AutoDrag::Marquee { current, .. }) => {
                        *current = at;
                    }
                    _ => {}
                },
                Stroke::End { at, modifiers, .. } => match lane_state.drag.take() {
                    Some(AutoDrag::MultiPoints {
                        start_tick,
                        start_unit,
                        members,
                        ..
                    }) => {
                        let ids: Vec<u64> = members.iter().map(|m| m.1).collect();
                        let dt = tick_at(at.x) - start_tick;
                        let du = (canvas_unit_at(canvas, at.y) - start_unit)
                            * if modifiers.shift { 0.25 } else { 1.0 };
                        actions.push(CurvedAutomationAction::MovePoints {
                            lane_id: lane.id,
                            point_ids: ids,
                            delta_ticks: dt,
                            delta_unit: du,
                            phase: DragPhase::End,
                        });
                    }
                    Some(AutoDrag::Tension {
                        point_id,
                        start_y,
                        start_curve,
                        sign,
                        ..
                    }) => {
                        let scale = if modifiers.shift {
                            TENSION_DRAG_PIXELS * 4.0
                        } else {
                            TENSION_DRAG_PIXELS
                        };
                        let next = start_curve
                            .with_tension(start_curve.tension() + sign * (at.y - start_y) / scale);
                        actions.push(CurvedAutomationAction::SetSegmentCurve {
                            lane_id: lane.id,
                            point_id,
                            curve: next,
                            phase: DragPhase::End,
                        });
                    }
                    Some(AutoDrag::Marquee { from, .. }) => {
                        let box_rect = marquee_rect(from, at);
                        let hit_ids: Vec<u64> = lane_state
                            .shown
                            .iter()
                            .filter(|pt| box_rect.contains(pt.center))
                            .map(|pt| pt.id)
                            .collect();
                        if !modifiers.shift {
                            lane_state.selected_ids.clear();
                        }
                        lane_state.selected_ids.extend(&hit_ids);
                        actions.push(CurvedAutomationAction::SelectPoints {
                            lane_id: lane.id,
                            point_ids: hit_ids,
                            additive: modifiers.shift,
                        });
                    }
                    _ => {}
                },
                Stroke::Cancel { .. } => match lane_state.drag.take() {
                    Some(AutoDrag::MultiPoints { members, .. }) => {
                        actions.push(CurvedAutomationAction::MovePoints {
                            lane_id: lane.id,
                            point_ids: members.iter().map(|m| m.1).collect(),
                            delta_ticks: 0.0,
                            delta_unit: 0.0,
                            phase: DragPhase::Cancel,
                        });
                    }
                    Some(AutoDrag::Tension {
                        point_id,
                        start_curve,
                        ..
                    }) => {
                        actions.push(CurvedAutomationAction::SetSegmentCurve {
                            lane_id: lane.id,
                            point_id,
                            curve: start_curve,
                            phase: DragPhase::Cancel,
                        });
                    }
                    _ => {}
                },
                Stroke::Menu { .. } => {}
            }
        }

        if let Some(AutoDrag::Marquee { from, current }) = lane_state.drag {
            let area = marquee_rect(from, current);
            let m_r = self.theme().radius(4.0);
            self.scene().push(Command::Rect {
                rect: area,
                radius: m_r,
                color: p.marquee_fill,
            });
            self.scene().push(Command::Outline {
                rect: area,
                radius: m_r,
                width: 1.0,
                color: p.marquee_border,
            });
        }

        lane_state.shown = shown;
        lane_state.tensions = tensions;
        self.pop_clip();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_curved_points(
        &mut self,
        canvas: Rect,
        viewport: Viewport,
        points: &[CurvedPointView],
        color: Color,
        interactive_handles: bool,
        pointer: Option<Point>,
        shown: &mut Vec<ShownPoint>,
        tensions: &mut Vec<ShownTension>,
    ) {
        let p = self.theme().palette;
        let dark = self.theme().is_dark();
        let x_of = |tick: i64| canvas.x + viewport.tick_to_px(tick as f64);
        let y_of = |unit: f32| canvas_y(canvas, unit);
        let bottom = canvas.bottom();

        let first = &points[0];
        let first_pt = Point::new(x_of(first.tick), y_of(first.unit));
        let lead_start = Point::new(canvas.x, first_pt.y);

        // Build one seamless anti-aliased stroke PathData and one closed wash PathData under the curve.
        let mut stroke_path = PathData::new();
        let mut fill_path = PathData::new();

        if first_pt.x > canvas.x {
            stroke_path.move_to(lead_start);
            stroke_path.line_to(first_pt);
            fill_path.move_to(Point::new(canvas.x, bottom));
            fill_path.line_to(lead_start);
            fill_path.line_to(first_pt);
        } else {
            stroke_path.move_to(first_pt);
            fill_path.move_to(Point::new(first_pt.x, bottom));
            fill_path.line_to(first_pt);
        }

        let mut handle_draws: Vec<(Point, bool, bool)> = Vec::new();
        for pair in points.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let from = Point::new(x_of(a.tick), y_of(a.unit));
            let to = Point::new(x_of(b.tick), y_of(b.unit));
            let poly_pts = sample_segment_points(from, to, a.curve);
            for &pt in poly_pts.iter().skip(1) {
                stroke_path.line_to(pt);
                fill_path.line_to(pt);
            }
            if interactive_handles
                && !matches!(a.curve, SegmentCurve::Hold)
                && (to.x - from.x).abs() >= TENSION_MIN_SPAN_PX
            {
                let handle = segment_tension_handle(from, to, a.curve);
                let near = pointer.is_some_and(|pt| {
                    f64::from(pt.x - handle.x).hypot(f64::from(pt.y - handle.y))
                        <= f64::from(TENSION_PICK_RADIUS * 1.5)
                });
                handle_draws.push((handle, near, a.curve.is_curved()));
                tensions.push(ShownTension {
                    point_id: a.id,
                    origin_tick: a.tick,
                    handle,
                    from,
                    to,
                    curve: a.curve,
                });
            }
        }

        if let Some(last) = points.last() {
            let last_pt = Point::new(x_of(last.tick), y_of(last.unit));
            let tail_end = Point::new(canvas.right(), last_pt.y);
            if tail_end.x > last_pt.x {
                stroke_path.line_to(tail_end);
                fill_path.line_to(tail_end);
                fill_path.line_to(Point::new(tail_end.x, bottom));
            } else {
                fill_path.line_to(Point::new(last_pt.x, bottom));
            }
        }
        fill_path.close();

        // Translucent layered gradient-style wash beneath the automation curve.
        let fill_arc = Arc::new(fill_path);
        self.scene().push(Command::Path {
            path: fill_arc,
            fill: Some(color.with_alpha(
                color.a
                    * if dark {
                        AREA_FILL_ALPHA * 1.15
                    } else {
                        AREA_FILL_ALPHA
                    },
            )),
            stroke: None,
        });

        // Soft outer glow + crisp 2px anti-aliased Bezier curve line.
        let stroke_arc = Arc::new(stroke_path);
        self.scene().push(Command::Path {
            path: Arc::clone(&stroke_arc),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 5.0,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color: color.with_alpha(color.a * if dark { 0.22 } else { 0.16 }),
            }),
        });
        self.scene().push(Command::Path {
            path: stroke_arc,
            fill: None,
            stroke: Some(StrokeStyle {
                width: 2.0,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color,
            }),
        });

        // Subtle diamond midpoint bend handles (glowing when hovered or curved).
        for (handle, near, curved) in handle_draws {
            if near {
                self.scene().push(Command::Polygon {
                    points: diamond(handle, TENSION_HANDLE_RADIUS + 2.5),
                    color: p.accent_selection.with_alpha(0.26),
                });
            }
            let handle_color = if near {
                p.accent_selection
            } else if curved {
                color.mix(p.text_primary, 0.28).with_alpha(0.86)
            } else {
                color.with_alpha(if dark { 0.42 } else { 0.36 })
            };
            let radius = if near {
                TENSION_HANDLE_RADIUS + 0.5
            } else if curved {
                TENSION_HANDLE_RADIUS
            } else {
                TENSION_HANDLE_RADIUS - 0.8
            };
            self.scene().push(Command::Polygon {
                points: diamond(handle, radius),
                color: handle_color,
            });
            if near || curved {
                self.scene().push(Command::Polygon {
                    points: diamond(handle, (radius - 1.8).max(1.0)),
                    color: p.surface_canvas,
                });
            }
        }

        // Luminous circular control nodes: hollow ring idle, glowing filled center on hover/select.
        for (index, point) in points.iter().enumerate() {
            let center = Point::new(x_of(point.tick), y_of(point.unit));
            let hovered = pointer.is_some_and(|pt| {
                f64::from(pt.x - center.x).hypot(f64::from(pt.y - center.y))
                    <= f64::from(PICK_RADIUS)
            });
            let active = point.selected || hovered;
            let ring_color = if point.selected {
                p.accent_selection
            } else {
                color
            };
            let outer_r = if point.selected {
                POINT_RADIUS + 1.0
            } else if hovered {
                POINT_RADIUS + 0.5
            } else {
                POINT_RADIUS - 0.5
            };
            if active {
                self.scene().push(Command::Circle {
                    center,
                    radius: outer_r + 4.0,
                    color: ring_color.with_alpha(if dark { 0.30 } else { 0.22 }),
                });
            }
            self.scene().push(Command::Circle {
                center,
                radius: outer_r,
                color: ring_color,
            });
            self.scene().push(Command::Circle {
                center,
                radius: (outer_r - 1.8).max(1.5),
                color: if active {
                    p.surface_panel
                } else {
                    p.surface_canvas
                },
            });
            if active {
                self.scene().push(Command::Circle {
                    center,
                    radius: (outer_r - 3.0).max(1.5),
                    color: ring_color,
                });
            }
            if active && !point.text.is_empty() {
                let text_w = self
                    .text()
                    .layout(&point.text, TEXT_10.mono(), None)
                    .width();
                let pill_w = (text_w + 12.0).max(34.0);
                let pill_x =
                    (center.x + 8.0).min((canvas.right() - pill_w - 4.0).max(canvas.x + 4.0));
                let pill_y = (center.y - 22.0).max(canvas.y + 3.0);
                let pill = Rect::new(pill_x.round(), pill_y.round(), pill_w, 16.0);
                self.scene().push(Command::Shadow {
                    rect: pill,
                    radius: RADIUS_PILL,
                    offset: Point::new(0.0, 1.0),
                    blur: 4.0,
                    spread: 0.0,
                    color: p.shadow.with_alpha(if dark { 0.34 } else { 0.12 }),
                });
                self.scene().push(Command::Rect {
                    rect: pill,
                    radius: RADIUS_PILL,
                    color: p.surface_panel.with_alpha(0.95),
                });
                self.scene().push(Command::Outline {
                    rect: pill,
                    radius: RADIUS_PILL,
                    width: 1.0,
                    color: ring_color.with_alpha(0.65),
                });
                self.label(
                    pill,
                    &point.text,
                    TEXT_10.mono(),
                    p.text_primary,
                    Align::Center,
                );
            }
            shown.push(ShownPoint {
                index,
                id: point.id,
                center,
                tick: point.tick,
                unit: point.unit,
            });
        }
    }
}

fn auto_bar_index_at(tick: i64, meters: &[MeterEntry]) -> i64 {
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

fn draw_auto_alternating_bars(
    ui: &mut Ui,
    area: Rect,
    viewport: Viewport,
    meters: &[MeterEntry],
    marks: &[crate::timeline::RulerMark],
) {
    if area.is_empty() {
        return;
    }
    let p = ui.theme().palette;
    let dark = ui.theme().is_dark();
    let odd_bg = p
        .surface_canvas
        .mix(p.shell_inset, if dark { 0.44 } else { 0.35 });
    let bar_ticks: Vec<i64> = marks
        .iter()
        .filter(|m| m.level == RulerLevel::Bar)
        .map(|m| m.tick)
        .collect();
    if bar_ticks.is_empty() {
        let left_tick = viewport.left.max(0.0).floor() as i64;
        if auto_bar_index_at(left_tick, meters).rem_euclid(2) == 1 {
            fill(ui, area, odd_bg);
        }
        return;
    }
    let stride = if bar_ticks.len() >= 2 {
        (auto_bar_index_at(bar_ticks[1], meters) - auto_bar_index_at(bar_ticks[0], meters)).max(1)
    } else {
        1
    };
    let first_x = (area.x + viewport.tick_to_px(bar_ticks[0] as f64))
        .round()
        .min(area.right());
    if first_x > area.x {
        let lead_group = (auto_bar_index_at(bar_ticks[0], meters) / stride) - 1;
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
        if x1 > x0 && (auto_bar_index_at(t0, meters) / stride).rem_euclid(2) == 1 {
            fill(ui, Rect::new(x0, area.y, x1 - x0, area.height), odd_bg);
        }
    }
}

impl AutomationState {
    pub fn release(&mut self) {
        self.drag = None;
        for lane in self.stacked_lanes.values_mut() {
            lane.drag = None;
        }
    }

    pub fn holding(&self) -> bool {
        matches!(
            self.drag,
            Some(AutoDrag::MultiPoints { .. } | AutoDrag::Tension { .. })
        ) || self.stacked_lanes.values().any(|lane| {
            matches!(
                lane.drag,
                Some(AutoDrag::MultiPoints { .. } | AutoDrag::Tension { .. })
            )
        })
    }

    pub fn selected_points(&self) -> &BTreeSet<usize> {
        &self.selected_indices
    }

    pub fn set_selected_points(&mut self, indices: impl IntoIterator<Item = usize>) {
        self.selected_indices = indices.into_iter().collect();
    }

    pub fn segment_curve(&self, origin_tick: i64) -> SegmentCurve {
        self.local_curves
            .get(&origin_tick)
            .copied()
            .unwrap_or(SegmentCurve::Linear)
    }

    pub fn set_segment_curve(&mut self, origin_tick: i64, curve: SegmentCurve) {
        if matches!(curve, SegmentCurve::Linear) {
            self.local_curves.remove(&origin_tick);
        } else {
            self.local_curves.insert(origin_tick, curve);
        }
    }

    pub fn override_state(&self) -> AutomationOverrideState {
        self.override_state
    }

    pub fn set_override_state(&mut self, state: AutomationOverrideState) {
        self.override_state = state;
    }

    pub fn take_rearm_requested(&mut self) -> bool {
        std::mem::take(&mut self.rearm_requested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::TRACK_INSTRUMENTS;
    use crate::{Event, Modifiers, TextSystem};

    #[test]
    fn segment_curve_evaluation_is_exact_monotonic_and_nan_safe() {
        assert_eq!(eval_segment(SegmentCurve::Linear, 0.0), 0.0);
        assert_eq!(eval_segment(SegmentCurve::Linear, 0.5), 0.5);
        assert_eq!(eval_segment(SegmentCurve::Linear, 1.0), 1.0);

        assert_eq!(eval_segment(SegmentCurve::Hold, 0.0), 0.0);
        assert_eq!(eval_segment(SegmentCurve::Hold, 0.999), 0.0);
        assert_eq!(eval_segment(SegmentCurve::Hold, 1.0), 1.0);
        assert_eq!(eval_segment_unit(SegmentCurve::Hold, 0.25, 0.9, 0.5), 0.25);
        assert_eq!(eval_segment_unit(SegmentCurve::Hold, 0.25, 0.9, 1.0), 0.9);

        // Curve(tension): positive bows above 0.5 at midpoint, negative bows below 0.5
        let pos = eval_segment(SegmentCurve::Curve { tension: 0.6 }, 0.5);
        let neg = eval_segment(SegmentCurve::Curve { tension: -0.6 }, 0.5);
        assert!(pos > 0.7 && pos < 1.0, "pos={pos}");
        assert!(neg > 0.0 && neg < 0.3, "neg={neg}");
        assert!((eval_segment(SegmentCurve::Curve { tension: 0.0 }, 0.37) - 0.37).abs() < 1e-6);

        // SCurve(tension): midpoint stays 0.5; positive tension eases slowly at ends, steeply at center
        let s_pos_q1 = eval_segment(SegmentCurve::SCurve { tension: 0.7 }, 0.25);
        let s_pos_mid = eval_segment(SegmentCurve::SCurve { tension: 0.7 }, 0.5);
        let s_pos_q3 = eval_segment(SegmentCurve::SCurve { tension: 0.7 }, 0.75);
        assert!(s_pos_q1 < 0.25, "q1={s_pos_q1}");
        assert!((s_pos_mid - 0.5).abs() < 1e-6, "mid={s_pos_mid}");
        assert!(s_pos_q3 > 0.75, "q3={s_pos_q3}");
        assert!((s_pos_q1 + s_pos_q3 - 1.0).abs() < 1e-5);

        assert_eq!(
            eval_segment(SegmentCurve::Curve { tension: f32::NAN }, 0.5),
            0.5
        );
        assert_eq!(eval_segment(SegmentCurve::Linear, f32::NAN), 0.0);
    }

    #[test]
    fn stacked_lanes_render_override_latch_and_emit_rearm() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = AutomationState::default();
        let pts = vec![
            CurvedPointView {
                id: 1,
                tick: 0,
                unit: 0.2,
                curve: SegmentCurve::Curve { tension: 0.5 },
                selected: false,
                text: "20%".into(),
            },
            CurvedPointView {
                id: 2,
                tick: 1_920,
                unit: 0.85,
                curve: SegmentCurve::Linear,
                selected: false,
                text: "85%".into(),
            },
        ];
        let lanes = vec![StackedLaneView {
            id: 77,
            name: "Filter Cutoff",
            color: TRACK_INSTRUMENTS,
            points: &pts,
            base_unit: 0.5,
            base_text: "2.4 kHz",
            top: "20 kHz",
            bottom: "20 Hz",
            height: 96.0,
            collapsed: false,
            override_state: AutomationOverrideState::Overridden,
        }];
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = StackedAutomationView {
            lanes: &lanes,
            viewport: Viewport {
                left: 0.0,
                scale: 0.1,
            },
            content_ticks: 20_000.0,
            meters: &meters,
            grid_step: 240,
            playhead: Some(960),
        };
        let area = Rect::new(0.0, 0.0, 900.0, 260.0);
        ui.begin_frame(900, 260, 0.0, &[]);
        ui.stacked_automation_editor(area, &view, &mut state);
        ui.end_frame();

        // Click the `↺ Re-arm` button in lane 77 header (located at right side of second row of header).
        let header_w = LIST_WIDTH.min((area.width / 3.0).floor());
        let rearm_btn = Point::new(
            header_w - 30.0,
            RULER_HEIGHT + STACKED_LANE_HEADER_HEIGHT + 12.0,
        );
        ui.begin_frame(
            900,
            260,
            0.016,
            &[
                Event::PointerMoved(rearm_btn),
                Event::PointerPressed {
                    at: rearm_btn,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: rearm_btn },
            ],
        );
        let actions = ui.stacked_automation_editor(area, &view, &mut state);
        ui.end_frame();
        assert!(
            actions.contains(&CurvedAutomationAction::RearmOverride { lane_id: 77 }),
            "{actions:?}"
        );
    }

    #[test]
    fn stacked_automation_wheel_zooms_and_pans_timeline_and_zero_missing_glyphs() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = AutomationState::default();
        let lanes = vec![
            StackedLaneView {
                id: 1,
                name: "Cutoff",
                color: TRACK_INSTRUMENTS,
                points: &[],
                base_unit: 0.5,
                base_text: "1 kHz",
                top: "20 kHz",
                bottom: "20 Hz",
                height: 120.0,
                collapsed: false,
                override_state: AutomationOverrideState::Active,
            },
            StackedLaneView {
                id: 2,
                name: "Reso",
                color: TRACK_INSTRUMENTS,
                points: &[],
                base_unit: 0.2,
                base_text: "20%",
                top: "100%",
                bottom: "0%",
                height: 120.0,
                collapsed: false,
                override_state: AutomationOverrideState::Overridden,
            },
        ];
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = StackedAutomationView {
            lanes: &lanes,
            viewport: Viewport {
                left: 1000.0,
                scale: 0.1,
            },
            content_ticks: 40_000.0,
            meters: &meters,
            grid_step: 240,
            playhead: None,
        };
        let area = Rect::new(0.0, 0.0, 900.0, 180.0);

        ui.begin_frame(900, 180, 0.0, &[]);
        ui.stacked_automation_editor(area, &view, &mut state);
        ui.end_frame();

        let canvas_pt = Point::new(500.0, RULER_HEIGHT + 50.0);
        // Ctrl+wheel zooms timeline without scrolling vertical stack.
        ui.begin_frame(
            900,
            180,
            0.05,
            &[
                Event::PointerMoved(canvas_pt),
                Event::Wheel {
                    at: canvas_pt,
                    dx: 0.0,
                    dy: 2.0,
                    modifiers: Modifiers {
                        control: true,
                        ..Modifiers::default()
                    },
                },
            ],
        );
        let zoom_actions = ui.stacked_automation_editor(area, &view, &mut state);
        ui.end_frame();
        assert!(
            zoom_actions
                .iter()
                .any(|a| matches!(a, CurvedAutomationAction::Zoom { factor, .. } if *factor > 1.0)),
            "expected Zoom action on Ctrl+wheel, got {zoom_actions:?}"
        );
        assert_eq!(state.stack_scroll.offset, 0.0);

        // Shift+wheel pans timeline horizontally without scrolling vertical stack.
        ui.begin_frame(
            900,
            180,
            0.1,
            &[Event::Wheel {
                at: canvas_pt,
                dx: 0.0,
                dy: -2.0,
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            }],
        );
        let pan_actions = ui.stacked_automation_editor(area, &view, &mut state);
        ui.end_frame();
        assert!(
            pan_actions
                .iter()
                .any(|a| matches!(a, CurvedAutomationAction::ScrollTimeline { .. })),
            "expected ScrollTimeline on Shift+wheel, got {pan_actions:?}"
        );
        assert_eq!(state.stack_scroll.offset, 0.0);

        // Zero missing glyphs in bundled Geist for re-arm labels.
        let mut text = TextSystem::bundled();
        for s in [
            REARM_LABEL,
            &format!("Overridden \u{00B7} {REARM_LABEL}"),
            &format!("{REARM_LABEL} (2)"),
        ] {
            assert_eq!(
                text.layout(s, TEXT_10, None).missing_glyphs(),
                0,
                "missing glyph in automation label {s:?}"
            );
        }
    }
}
