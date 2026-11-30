use std::f32::consts::PI;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

use super::grip::{grip_steps, Held};
use super::ControlPhase;
use crate::layout::{inset, row, split_bottom, split_left, split_top, tidy, Size};
use crate::paint;
use crate::theme::{
    ControlCraft, RADIUS_CONTROL, RADIUS_MARK, SPACE_1, SPACE_2, TEXT_10, TEXT_11, TEXT_12,
};
use crate::ui::{SlotId, TelemetrySlotKind};
use crate::{dial_angle, Align, Button, Event, Key, Response, Ui, WidgetId, KNOB_DRAG_PIXELS};

const CHIP_WIDTH: f32 = 176.0;
const DIAL_START: f32 = 0.75 * PI;
const DIAL_SWEEP: f32 = 1.5 * PI;
const MICRO_TICK_COUNT: usize = 11;

fn arc_path(center: Point, radius: f32, start: f32, sweep: f32) -> PathData {
    let mut path = PathData::new();
    let steps = ((sweep.abs() / (PI / 18.0)).ceil() as usize).clamp(4, 36);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start + sweep * t;
        let pt = Point::new(center.x + a.cos() * radius, center.y + a.sin() * radius);
        if i == 0 {
            path.move_to(pt);
        } else {
            path.line_to(pt);
        }
    }
    path
}

fn dot_rect(center: Point, radius: f32) -> Rect {
    Rect::new(
        center.x - radius,
        center.y - radius,
        radius * 2.0,
        radius * 2.0,
    )
}

/// Maximum number of per-route modulation depth arcs painted around a single dial before `+n`.
pub const MAX_VISIBLE_MOD_RINGS: usize = 3;
/// Vertical drag distance in logical pixels corresponding to a full `1.0` modulation depth sweep.
pub const MOD_DEPTH_DRAG_PIXELS: f32 = 160.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceKey(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ParamKeyView(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModSourceKey(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModRouteKey(pub u64);

/// Handle for registering high-frequency telemetry slots (`ModDot`, meters) without rebuilding layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TelemetrySlot(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainOwner {
    Track(u64),
    Clip(u64),
    Nested { device: DeviceKey, path: Vec<u64> },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModTransferCurve {
    #[default]
    Linear,
    UnipolarPositive,
    UnipolarNegative,
    Abs,
    OneMinusAbs,
    Cubic,
}

impl ModTransferCurve {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::UnipolarPositive => "Uni+",
            Self::UnipolarNegative => "Uni-",
            Self::Abs => "Abs",
            Self::OneMinusAbs => "1-|x|",
            Self::Cubic => "Cubic",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModScope {
    #[default]
    Global,
    Voice,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModRate {
    #[default]
    ControlBlock,
    AudioRate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VoiceAggregation {
    #[default]
    MeanContributing,
    Sum,
    Max,
    Min,
    Latest,
}

/// Automation override latch status for a parameter (M2b §4.5 / Figma latch KEEP).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AutoLatch {
    #[default]
    None,
    Active,
    Overridden,
}

/// Single modulation route projected onto a target parameter control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModRingView {
    pub route: ModRouteKey,
    pub source: ModSourceKey,
    pub color: Color,
    /// Normalized modulation depth in `[-1.0, 1.0]`.
    pub depth: f32,
    pub bipolar: bool,
    pub enabled: bool,
    pub selected: bool,
    pub curve: ModTransferCurve,
    pub rate: ModRate,
}

impl ModRingView {
    pub fn new(route: ModRouteKey, source: ModSourceKey, color: Color, depth: f32) -> Self {
        Self {
            route,
            source,
            color,
            depth: sanitize_depth(depth),
            bipolar: false,
            enabled: true,
            selected: false,
            curve: ModTransferCurve::Linear,
            rate: ModRate::ControlBlock,
        }
    }
}

/// Computed normalized arc span `[low, high]` for one visible modulation ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModArcSpan {
    pub route: ModRouteKey,
    pub source: ModSourceKey,
    pub color: Color,
    pub anchor: f32,
    pub low: f32,
    pub high: f32,
    pub bipolar: bool,
    pub selected: bool,
}

/// Outgoing modulation route reference owned by a modulator slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModRouteRef {
    pub route: ModRouteKey,
    pub target: ParamKeyView,
    pub depth: f32,
    pub bipolar: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulatorShape {
    Sine,
    Envelope,
    Random,
    Steps,
}

/// Real data-driven modulator slot (decoupled from any mock/snapshot state).
#[derive(Clone, Debug, PartialEq)]
pub struct ModSourceSlot {
    pub key: ModSourceKey,
    pub name: String,
    pub detail: String,
    pub shape: ModulatorShape,
    pub color: Color,
    pub scope: ModScope,
    pub rate: ModRate,
    pub aggregation: VoiceAggregation,
    pub enabled: bool,
    /// Live telemetry readout from `ModTelemetryBank` (`None` when engine is idle/silent).
    pub live_output: Option<f32>,
    pub telemetry_slot: Option<TelemetrySlot>,
    pub routes: Vec<ModRouteRef>,
}

/// Interactive assign / route-focus state for modulation mapping (`⊙` Target-Capture mode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModAssignMode {
    #[default]
    Inactive,
    Armed {
        source: ModSourceKey,
        selected_route: Option<ModRouteKey>,
    },
}

impl ModAssignMode {
    pub fn armed_source(self) -> Option<ModSourceKey> {
        match self {
            Self::Inactive => None,
            Self::Armed { source, .. } => Some(source),
        }
    }

    pub fn selected_route(self) -> Option<ModRouteKey> {
        match self {
            Self::Inactive => None,
            Self::Armed { selected_route, .. } => selected_route,
        }
    }
}

/// Active depth-drag state for Alt-drag, selected-route drag, or assign-mode depth editing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModDepthDrag {
    pub route: ModRouteKey,
    pub param: ParamKeyView,
    pub start_depth: f32,
    pub last_depth: f32,
    pub bipolar: bool,
    pub(crate) suppress_base_only: bool,
}

/// Host-bound modulation edit actions emitted by device chain, rack, graph, and surface views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModAction {
    ToggleAssign {
        source: ModSourceKey,
    },
    CancelAssign,
    AssignRoute {
        source: ModSourceKey,
        param: ParamKeyView,
        depth: f32,
        bipolar: bool,
    },
    SelectRoute {
        route: Option<ModRouteKey>,
    },
    SetDepth {
        route: ModRouteKey,
        phase: ControlPhase,
        depth: f32,
    },
    TogglePolarity {
        route: ModRouteKey,
    },
    ToggleRouteEnabled {
        route: ModRouteKey,
    },
    SetCurve {
        route: ModRouteKey,
        curve: ModTransferCurve,
    },
    RemoveRoute {
        route: ModRouteKey,
    },
}

pub fn sanitize_unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

pub fn sanitize_depth(depth: f32) -> f32 {
    if depth.is_nan() {
        0.0
    } else {
        depth.clamp(-1.0, 1.0)
    }
}

/// Computes the clamped normalized `[low, high]` sweep of a single modulation route.
///
/// - Unipolar routes sweep one-sided from `base` toward `(base + depth).clamp(0.0, 1.0)`.
/// - Bipolar routes sweep symmetrically around `base` across `[base - |depth|, base + |depth|]`,
///   clamped to `[0.0, 1.0]`.
pub fn mod_ring_span(base: f32, depth: f32, bipolar: bool) -> (f32, f32) {
    let base = sanitize_unit(base);
    let depth = sanitize_depth(depth);
    if bipolar {
        let half = depth.abs();
        let low = (base - half).clamp(0.0, 1.0);
        let high = (base + half).clamp(0.0, 1.0);
        (low, high)
    } else {
        let target = (base + depth).clamp(0.0, 1.0);
        (base.min(target), base.max(target))
    }
}

/// Selects up to `MAX_VISIBLE_MOD_RINGS` (3) enabled routes to draw around a knob,
/// prioritizing any selected route first, and returns `(visible_spans, overflow_count)`.
pub fn visible_mod_rings(base: f32, routes: &[ModRingView]) -> (Vec<ModArcSpan>, usize) {
    let base = sanitize_unit(base);
    let mut enabled: Vec<&ModRingView> = routes.iter().filter(|r| r.enabled).collect();
    let total = enabled.len();
    // Stable partition: selected routes come first so they are never hidden behind overflow.
    enabled.sort_by_key(|route| !route.selected);
    let overflow = total.saturating_sub(MAX_VISIBLE_MOD_RINGS);
    let spans = enabled
        .into_iter()
        .take(MAX_VISIBLE_MOD_RINGS)
        .map(|route| {
            let (low, high) = mod_ring_span(base, route.depth, route.bipolar);
            ModArcSpan {
                route: route.route,
                source: route.source,
                color: route.color,
                anchor: base,
                low,
                high,
                bipolar: route.bipolar,
                selected: route.selected,
            }
        })
        .collect();
    (spans, overflow)
}

/// Computes the combined clamped modulation envelope across all enabled routes on a parameter.
#[allow(dead_code)]
pub fn combined_mod_range(base: f32, routes: &[ModRingView]) -> Option<(f32, f32)> {
    let base = sanitize_unit(base);
    let mut min_delta = 0.0_f32;
    let mut max_delta = 0.0_f32;
    let mut any = false;
    for route in routes.iter().filter(|r| r.enabled) {
        let d = sanitize_depth(route.depth);
        if d.abs() <= 1.0e-6 {
            continue;
        }
        any = true;
        if route.bipolar {
            let mag = d.abs();
            min_delta -= mag;
            max_delta += mag;
        } else if d > 0.0 {
            max_delta += d;
        } else {
            min_delta += d;
        }
    }
    any.then(|| {
        (
            (base + min_delta).clamp(0.0, 1.0),
            (base + max_delta).clamp(0.0, 1.0),
        )
    })
}

/// Resolves the normalized effective telemetry position for the live modulation dot.
pub fn effective_telemetry_value(base: f32, live_effective: Option<f32>) -> f32 {
    match live_effective {
        Some(v) if v.is_finite() => v.clamp(0.0, 1.0),
        _ => sanitize_unit(base),
    }
}

/// Evaluates a cleanroom modulation transfer curve on a bipolar or unipolar source sample in `[-1, 1]`.
#[allow(dead_code)]
pub fn apply_transfer_curve(input: f32, curve: ModTransferCurve) -> f32 {
    let x = if input.is_nan() {
        0.0
    } else {
        input.clamp(-1.0, 1.0)
    };
    match curve {
        ModTransferCurve::Linear => x,
        ModTransferCurve::UnipolarPositive => x.max(0.0),
        ModTransferCurve::UnipolarNegative => x.min(0.0),
        ModTransferCurve::Abs => x.abs(),
        ModTransferCurve::OneMinusAbs => (1.0 - x.abs()).clamp(0.0, 1.0),
        ModTransferCurve::Cubic => x * x * x,
    }
}

/// Input specification for `Ui::mod_knob`, shared across device rack, chain, graph, and surface views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModKnobSpec<'a> {
    pub param: ParamKeyView,
    pub label: &'a str,
    pub base: f32,
    pub default: f32,
    pub bipolar: bool,
    pub display: &'a str,
    pub color: Color,
    pub routes: &'a [ModRingView],
    pub live_effective: Option<f32>,
    pub telemetry_slot: Option<TelemetrySlot>,
    pub latch: AutoLatch,
    pub assign_source: Option<ModSourceKey>,
    pub selected_route: Option<ModRouteKey>,
}

/// Interaction reply produced by `Ui::mod_knob`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModKnobReply {
    pub base_steps: Vec<(ControlPhase, f32)>,
    pub mod_actions: Vec<ModAction>,
    pub restore_automation: bool,
    pub menu_at: Option<Point>,
    pub hovered: bool,
    pub active: bool,
}

fn pick_depth_target(
    routes: &[ModRingView],
    assign_source: Option<ModSourceKey>,
    selected_route: Option<ModRouteKey>,
    alt_held: bool,
) -> Option<&ModRingView> {
    if let Some(source) = assign_source {
        if let Some(found) = routes.iter().find(|r| r.source == source) {
            return Some(found);
        }
    }
    if let Some(sel) = selected_route {
        if let Some(found) = routes.iter().find(|r| r.route == sel) {
            return Some(found);
        }
    }
    if let Some(found) = routes.iter().find(|r| r.selected) {
        return Some(found);
    }
    if alt_held {
        return routes.iter().find(|r| r.enabled).or_else(|| routes.first());
    }
    None
}

impl Ui {
    /// Renders modulation-ring knob with up to 3 uni/bipolar modulation rings, `+n` overflow chip,
    /// live effective telemetry dot, automation override latch (`↺`), and assign/Alt-drag
    /// depth editing backed by `super::grip::grip_steps`.
    pub fn mod_knob<K: Copy + PartialEq>(
        &mut self,
        id: WidgetId,
        rect: Rect,
        spec: &ModKnobSpec<'_>,
        grip: &mut Option<Held<K>>,
        grip_key: K,
        depth_drag: &mut Option<ModDepthDrag>,
    ) -> ModKnobReply {
        let rect = tidy(rect);
        let mut out = ModKnobReply::default();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return out;
        }
        let base = sanitize_unit(spec.base);
        let default = sanitize_unit(spec.default);

        let secondary = self.interact_button(id, rect, Button::Secondary);
        if secondary.pressed {
            out.menu_at = self.pointer().or_else(|| Some(rect.center()));
        }

        let interaction = self.interact(id, rect);
        out.hovered = interaction.hovered;
        out.active = interaction.active;

        // Optional automation override latch button (`↺`) in top-right corner of the knob cell.
        // Registered AFTER the knob body so it is topmost in hit-testing.
        let latch_rect = Rect::new(rect.right() - 18.0, rect.y + 1.0, 17.0, 15.0);
        if spec.latch == AutoLatch::Overridden {
            let latch_id = id.child(0x4C41_5443);
            let hit = self.interact_with_slop(latch_id, latch_rect, 24.0);
            if hit.clicked {
                out.restore_automation = true;
            }
        }

        let active_depth_for_this = depth_drag.filter(|drag| drag.param == spec.param);
        let route_target = pick_depth_target(
            spec.routes,
            spec.assign_source,
            spec.selected_route,
            interaction.modifiers.alt,
        );
        let wants_depth_mode = active_depth_for_this.is_some()
            || (interaction.pressed
                && (spec.assign_source.is_some()
                    || (interaction.modifiers.alt && route_target.is_some())
                    || route_target
                        .is_some_and(|r| r.selected || Some(r.route) == spec.selected_route)));

        let mut shown_base = base;
        let mut preview_depth_override: Option<(ModRouteKey, f32)> = None;

        if wants_depth_mode {
            if let Some(mut drag) = active_depth_for_this {
                if drag.suppress_base_only {
                    if interaction.released
                        || interaction.cancelled
                        || (!interaction.active && !interaction.pressed)
                    {
                        *depth_drag = None;
                    }
                } else if interaction.cancelled
                    || (!interaction.active && !interaction.pressed && !interaction.released)
                {
                    out.mod_actions.push(ModAction::SetDepth {
                        route: drag.route,
                        phase: ControlPhase::Cancel,
                        depth: drag.start_depth,
                    });
                    *depth_drag = None;
                } else {
                    let delta = if interaction.drag.y.is_finite() {
                        -interaction.drag.y / MOD_DEPTH_DRAG_PIXELS
                    } else {
                        0.0
                    };
                    let next = sanitize_depth(drag.last_depth + delta);
                    if interaction.released {
                        out.mod_actions.push(ModAction::SetDepth {
                            route: drag.route,
                            phase: ControlPhase::End,
                            depth: next,
                        });
                        preview_depth_override = Some((drag.route, next));
                        *depth_drag = None;
                    } else if (next - drag.last_depth).abs() > 1.0e-5 {
                        drag.last_depth = next;
                        *depth_drag = Some(drag);
                        preview_depth_override = Some((drag.route, next));
                        out.mod_actions.push(ModAction::SetDepth {
                            route: drag.route,
                            phase: ControlPhase::Update,
                            depth: next,
                        });
                    } else {
                        preview_depth_override = Some((drag.route, drag.last_depth));
                    }
                }
            } else if interaction.pressed {
                if let Some(route) = route_target {
                    if interaction.double_clicked {
                        out.mod_actions.push(ModAction::SetDepth {
                            route: route.route,
                            phase: ControlPhase::Instant,
                            depth: 0.0,
                        });
                        preview_depth_override = Some((route.route, 0.0));
                        if interaction.active && !interaction.released && !interaction.cancelled {
                            *depth_drag = Some(ModDepthDrag {
                                route: route.route,
                                param: spec.param,
                                start_depth: 0.0,
                                last_depth: 0.0,
                                bipolar: route.bipolar,
                                suppress_base_only: true,
                            });
                        }
                    } else {
                        let start = sanitize_depth(route.depth);
                        out.mod_actions.push(ModAction::SetDepth {
                            route: route.route,
                            phase: ControlPhase::Begin,
                            depth: start,
                        });
                        let delta = if interaction.drag.y.is_finite() {
                            -interaction.drag.y / MOD_DEPTH_DRAG_PIXELS
                        } else {
                            0.0
                        };
                        let next = sanitize_depth(start + delta);
                        if interaction.cancelled {
                            out.mod_actions.push(ModAction::SetDepth {
                                route: route.route,
                                phase: ControlPhase::Cancel,
                                depth: start,
                            });
                        } else if interaction.released && !interaction.active {
                            out.mod_actions.push(ModAction::SetDepth {
                                route: route.route,
                                phase: ControlPhase::End,
                                depth: next,
                            });
                        } else {
                            if (next - start).abs() > 1.0e-5 {
                                out.mod_actions.push(ModAction::SetDepth {
                                    route: route.route,
                                    phase: ControlPhase::Update,
                                    depth: next,
                                });
                            }
                            *depth_drag = Some(ModDepthDrag {
                                route: route.route,
                                param: spec.param,
                                start_depth: start,
                                last_depth: next,
                                bipolar: route.bipolar,
                                suppress_base_only: false,
                            });
                        }
                        preview_depth_override = Some((route.route, next));
                    }
                } else if let Some(source) = spec.assign_source {
                    let initial_depth =
                        if interaction.drag.y.is_finite() && interaction.drag.y.abs() > 1.0 {
                            sanitize_depth(-interaction.drag.y / MOD_DEPTH_DRAG_PIXELS)
                        } else {
                            0.25
                        };
                    out.mod_actions.push(ModAction::AssignRoute {
                        source,
                        param: spec.param,
                        depth: initial_depth,
                        bipolar: spec.bipolar,
                    });
                    if interaction.active && !interaction.released && !interaction.cancelled {
                        *depth_drag = Some(ModDepthDrag {
                            route: ModRouteKey(0),
                            param: spec.param,
                            start_depth: initial_depth,
                            last_depth: initial_depth,
                            bipolar: spec.bipolar,
                            suppress_base_only: true,
                        });
                    }
                }
            }
        } else {
            let drag = if interaction.drag.y.is_finite() {
                -interaction.drag.y
            } else {
                0.0
            };
            let wheel_step = if interaction.modifiers.shift {
                crate::FINE_WHEEL_STEP
            } else {
                crate::WHEEL_STEP
            };
            let next = if interaction.double_clicked {
                default
            } else {
                base + drag / KNOB_DRAG_PIXELS + interaction.wheel * wheel_step
            }
            .clamp(0.0, 1.0);
            let reply = Response {
                hovered: interaction.hovered,
                active: interaction.active,
                clicked: interaction.clicked,
                drag_started: interaction.pressed,
                drag_ended: interaction.released,
                drag_cancelled: interaction.cancelled,
                double_clicked: interaction.double_clicked,
                changed: (next != base).then_some(next),
            };
            shown_base = reply.changed.unwrap_or(base);
            out.base_steps = grip_steps(grip, grip_key, base, &reply);
        }

        let adjusted_routes: Vec<ModRingView> = spec
            .routes
            .iter()
            .map(|r| {
                let mut copy = *r;
                if let Some((route_key, depth)) = preview_depth_override {
                    if copy.route == route_key {
                        copy.depth = depth;
                    }
                }
                copy
            })
            .collect();
        let (rings, overflow) = visible_mod_rings(shown_base, &adjusted_routes);
        let live_value = effective_telemetry_value(shown_base, spec.live_effective);

        if interaction.hovered || interaction.active {
            let hint = if let Some(first) = adjusted_routes.iter().find(|r| r.enabled) {
                let sign = if first.bipolar {
                    "±"
                } else if first.depth >= 0.0 {
                    "+"
                } else {
                    ""
                };
                let pct = if first.bipolar {
                    first.depth.abs() * 100.0
                } else {
                    first.depth * 100.0
                };
                format!(
                    "{}: {}  ·  Mod: {}{:.0}%  (Alt-drag for depth)",
                    spec.label, spec.display, sign, pct
                )
            } else if spec.assign_source.is_some() {
                format!("{}: click/drag to assign modulation", spec.label)
            } else {
                format!("{}: {}", spec.label, spec.display)
            };
            self.hint(&hint);
        }

        let theme = self.theme().clone();
        let palette = theme.palette;
        let components = theme.components;
        let dark = theme.is_dark();
        let hover = if interaction.hovered || interaction.active {
            1.0_f32
        } else {
            0.0
        };

        let compact = rect.height < 84.0;
        let label_style = if compact {
            TEXT_10.medium()
        } else {
            TEXT_11.medium()
        };
        let value_style = TEXT_10.mono().tabular();
        let line = label_style.line_height;
        let val_line = value_style.line_height;
        let (text, dial_area) = split_bottom(rect, (line + val_line).min(rect.height));
        let diameter = dial_area.width.min(dial_area.height).max(0.0);
        let center = Point::new(dial_area.center().x.round(), dial_area.center().y.round());
        let has_routes = !rings.is_empty() || spec.assign_source.is_some();
        let dial_inset = if compact {
            4.5
        } else if has_routes {
            8.0
        } else {
            5.5
        };
        let radius = (diameter / 2.0 - dial_inset).max(2.0);
        let arc_width = if compact { 2.2 } else { 2.5 };

        if let Some(slot) = spec.telemetry_slot {
            let dot_rect_slot = Rect::new(
                center.x - radius - 4.0,
                center.y - radius - 4.0,
                (radius + 4.0) * 2.0,
                (radius + 4.0) * 2.0,
            );
            self.register_telemetry_slot(
                SlotId::new(slot.0),
                dot_rect_slot,
                TelemetrySlotKind::ModDot,
            );
        }

        let active_arc_color = match spec.latch {
            AutoLatch::Overridden => palette.accent_automation_override,
            AutoLatch::Active | AutoLatch::None => spec.color,
        };
        let scene = self.scene();

        // 11 crisp radial micro-tick dots around the 270-degree sweep with lit/subtle contrast.
        if radius >= 8.0 {
            let tick_r = radius + if compact { 2.5 } else { 3.3 };
            let origin: f32 = if spec.bipolar { 0.5 } else { 0.0 };
            let lo = origin.min(shown_base);
            let hi = origin.max(shown_base);
            for i in 0..MICRO_TICK_COUNT {
                let t = i as f32 / (MICRO_TICK_COUNT - 1) as f32;
                let a = dial_angle(t);
                let is_center = spec.bipolar && i == MICRO_TICK_COUNT / 2;
                let lit = if spec.bipolar {
                    is_center || (t >= lo - 0.015 && t <= hi + 0.015 && (hi - lo) > 0.01)
                } else {
                    shown_base > 0.008 && t <= shown_base + 0.015
                };
                let dot_r = if is_center {
                    1.2
                } else if i == 0 || i + 1 == MICRO_TICK_COUNT {
                    0.95
                } else {
                    0.8
                };
                let tick_color = if lit {
                    active_arc_color.with_alpha(if dark { 0.88 } else { 0.84 })
                } else if is_center {
                    palette.text_secondary.with_alpha(0.54)
                } else {
                    palette
                        .text_muted
                        .with_alpha(if dark { 0.34 } else { 0.32 })
                };
                let pt = Point::new(center.x + a.cos() * tick_r, center.y + a.sin() * tick_r);
                scene.push(Command::Rect {
                    rect: dot_rect(pt, dot_r),
                    radius: dot_r,
                    color: tick_color,
                });
            }
        }

        if spec.assign_source.is_some() {
            scene.push(Command::Path {
                path: Arc::new(arc_path(center, radius + 5.5, DIAL_START, DIAL_SWEEP)),
                fill: None,
                stroke: Some(StrokeStyle {
                    width: 2.0,
                    cap: LineCapStyle::Round,
                    join: LineJoinStyle::Round,
                    dash: None,
                    color: palette.accent_modulation.with_alpha(0.62),
                }),
            });
        }

        for (ring_idx, span) in rings.iter().enumerate() {
            let ring_radius = radius + 2.8 + ring_idx as f32 * 2.1;
            let start = dial_angle(span.low);
            let sweep = dial_angle(span.high) - start;
            if sweep.abs() > 1.0e-4 {
                if span.selected {
                    scene.push(Command::Path {
                        path: Arc::new(arc_path(center, ring_radius, start, sweep)),
                        fill: None,
                        stroke: Some(StrokeStyle {
                            width: 4.2,
                            cap: LineCapStyle::Round,
                            join: LineJoinStyle::Round,
                            dash: None,
                            color: span.color.with_alpha(0.26),
                        }),
                    });
                }
                scene.push(Command::Arc {
                    center,
                    radius: ring_radius,
                    start,
                    sweep,
                    width: if span.selected { 2.2 } else { 1.6 },
                    color: if span.selected {
                        span.color
                    } else {
                        span.color.with_alpha(0.84)
                    },
                });
            }
        }

        // Recessed base 270-degree sweep track
        let track_color = match theme.craft {
            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                palette.border_subtle.mix(palette.border_strong, 0.45)
            }
            ControlCraft::MoonlitGlass | ControlCraft::SeaGlass => {
                palette.shell_inset.mix(palette.border_strong, 0.54)
            }
            ControlCraft::AnodizedAluminum => {
                palette.shadow.with_alpha(if dark { 0.48 } else { 0.26 })
            }
        };
        scene.push(Command::Arc {
            center,
            radius,
            start: DIAL_START,
            sweep: DIAL_SWEEP,
            width: arc_width,
            color: track_color,
        });

        let origin = if spec.bipolar { 0.5 } else { 0.0 };
        let value_start = dial_angle(origin);
        let value_sweep = dial_angle(shown_base) - value_start;
        if value_sweep.abs() > 1.0e-4 {
            let glow_alpha = match theme.craft {
                ControlCraft::MoonlitGlass | ControlCraft::SeaGlass => 0.22 + 0.08 * hover,
                ControlCraft::AnodizedAluminum => 0.18 + 0.07 * hover,
                ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                    0.13 + 0.06 * hover
                }
            };
            scene.push(Command::Path {
                path: Arc::new(arc_path(center, radius, value_start, value_sweep)),
                fill: None,
                stroke: Some(StrokeStyle {
                    width: arc_width + 3.0,
                    cap: LineCapStyle::Round,
                    join: LineJoinStyle::Round,
                    dash: None,
                    color: active_arc_color.with_alpha(glow_alpha),
                }),
            });
            scene.push(Command::Arc {
                center,
                radius,
                start: value_start,
                sweep: value_sweep,
                width: arc_width,
                color: active_arc_color,
            });
            let end_r = arc_width * 0.5;
            for end_a in [value_start, value_start + value_sweep] {
                let pt = Point::new(
                    center.x + end_a.cos() * radius,
                    center.y + end_a.sin() * radius,
                );
                scene.push(Command::Rect {
                    rect: dot_rect(pt, end_r),
                    radius: end_r,
                    color: active_arc_color,
                });
            }
        }

        if spec.live_effective.is_some() || !rings.is_empty() {
            let eff_angle = dial_angle(live_value);
            let dot_pos = Point::new(
                center.x + eff_angle.cos() * radius,
                center.y + eff_angle.sin() * radius,
            );
            scene.push(Command::Circle {
                center: dot_pos,
                radius: 3.6,
                color: palette.accent_modulation.with_alpha(0.28),
            });
            scene.push(Command::Circle {
                center: dot_pos,
                radius: 2.3,
                color: palette.accent_modulation,
            });
        }

        // Soft contact shadow + tactile 5-craft sculpted hardware dial cap.
        let body = (radius - if compact { 3.6 } else { 4.2 }).max(0.0);
        if body > 0.5 {
            scene.push(Command::Shadow {
                rect: dot_rect(center, body),
                radius: body,
                blur: if dark { 5.0 } else { 3.5 },
                spread: 0.0,
                offset: Point::new(0.0, 1.5),
                color: palette.shadow.with_alpha(if dark { 0.56 } else { 0.20 }),
            });

            let (rim_col, cap_top, cap_bottom, rim_catch_alpha) = match theme.craft {
                ControlCraft::ArchitecturalPaper => (
                    palette
                        .border_subtle
                        .mix(palette.border_strong, 0.35 + 0.45 * hover),
                    palette
                        .highlight
                        .mix(components.control_fill, 0.28)
                        .mix(palette.surface_hover, 0.25 * hover),
                    palette.raised_bottom.mix(palette.shell_inset, 0.36),
                    0.85,
                ),
                ControlCraft::MoonlitGlass => (
                    palette
                        .border_strong
                        .mix(palette.highlight, 0.14 + 0.20 * hover),
                    palette
                        .raised_top
                        .mix(palette.highlight, 0.08 + 0.07 * hover)
                        .mix(palette.surface_hover, 0.35 * hover),
                    palette.shell_inset.mix(palette.surface_panel, 0.42),
                    0.24 + 0.10 * hover,
                ),
                ControlCraft::OrganicBotanical => (
                    palette
                        .border_subtle
                        .mix(palette.accent_run, 0.25 + 0.35 * hover),
                    palette
                        .highlight
                        .mix(palette.surface_panel, 0.35)
                        .mix(palette.surface_hover, 0.25 * hover),
                    palette.raised_bottom.mix(palette.shell_base, 0.32),
                    0.72,
                ),
                ControlCraft::SeaGlass => (
                    palette
                        .border_strong
                        .mix(palette.accent_selection, 0.34 + 0.36 * hover),
                    palette
                        .raised_top
                        .mix(palette.accent_selection, 0.14 + 0.10 * hover)
                        .mix(palette.highlight, 0.06),
                    palette.surface_canvas.mix(palette.surface_panel, 0.48),
                    0.30 + 0.12 * hover,
                ),
                ControlCraft::AnodizedAluminum => (
                    palette
                        .border_strong
                        .mix(palette.highlight, 0.44 + 0.22 * hover),
                    palette
                        .raised_top
                        .mix(palette.highlight, 0.30 + 0.10 * hover),
                    palette.border_strong.mix(palette.raised_bottom, 0.52),
                    0.48 + 0.12 * hover,
                ),
            };

            scene.push(Command::Circle {
                center,
                radius: body,
                color: rim_col,
            });
            let inner_r = (body - 1.0).max(0.0);
            if inner_r > 0.5 {
                scene.push(Command::Gradient {
                    rect: dot_rect(center, inner_r),
                    radius: inner_r,
                    top: cap_top,
                    bottom: cap_bottom,
                });
                if theme.craft == ControlCraft::AnodizedAluminum && inner_r >= 5.0 {
                    let chamfer_r = inner_r - 2.2;
                    scene.push(Command::Outline {
                        rect: dot_rect(center, chamfer_r),
                        radius: chamfer_r,
                        width: 1.0,
                        color: palette.highlight.with_alpha(if dark { 0.24 } else { 0.55 }),
                    });
                }
                if inner_r >= 4.0 {
                    let catch_r = (inner_r - 0.8).max(1.0);
                    scene.push(Command::Path {
                        path: Arc::new(arc_path(center, catch_r, -0.82 * PI, 0.64 * PI)),
                        fill: None,
                        stroke: Some(StrokeStyle {
                            width: 1.0,
                            cap: LineCapStyle::Round,
                            join: LineJoinStyle::Round,
                            dash: None,
                            color: palette.highlight.with_alpha(rim_catch_alpha),
                        }),
                    });
                }
            }

            let angle = dial_angle(shown_base);
            let r_start = body * 0.25;
            let r_end = body * 0.82;
            if r_end > r_start + 0.5 {
                let from = Point::new(
                    center.x + angle.cos() * r_start,
                    center.y + angle.sin() * r_start,
                );
                let to = Point::new(
                    center.x + angle.cos() * r_end,
                    center.y + angle.sin() * r_end,
                );
                let mut shadow_path = PathData::new();
                shadow_path.move_to(Point::new(from.x, from.y + 0.7));
                shadow_path.line_to(Point::new(to.x, to.y + 0.7));
                scene.push(Command::Path {
                    path: Arc::new(shadow_path),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 2.1,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: palette.shadow.with_alpha(if dark { 0.44 } else { 0.16 }),
                    }),
                });
                let needle_col = match theme.craft {
                    ControlCraft::MoonlitGlass | ControlCraft::SeaGlass => {
                        palette.highlight.mix(active_arc_color, 0.22 * hover)
                    }
                    _ => components.control_ink.mix(active_arc_color, 0.18 * hover),
                };
                let mut needle = PathData::new();
                needle.move_to(from);
                needle.line_to(to);
                scene.push(Command::Path {
                    path: Arc::new(needle),
                    fill: None,
                    stroke: Some(StrokeStyle {
                        width: 1.9,
                        cap: LineCapStyle::Round,
                        join: LineJoinStyle::Round,
                        dash: None,
                        color: needle_col,
                    }),
                });
            }
        }

        if overflow > 0 {
            let badge = Rect::new(rect.x + 1.0, rect.y + 1.0, 20.0, 13.0);
            self.scene().push(Command::Rect {
                rect: badge,
                radius: RADIUS_MARK,
                color: palette.surface_panel,
            });
            self.scene().push(Command::Outline {
                rect: badge,
                radius: RADIUS_MARK,
                width: 1.0,
                color: palette.accent_modulation,
            });
            self.label(
                badge,
                &format!("+{overflow}"),
                TEXT_10.mono().tabular(),
                palette.accent_modulation,
                Align::Center,
            );
        }

        if spec.latch == AutoLatch::Overridden {
            self.scene().push(Command::Rect {
                rect: latch_rect,
                radius: RADIUS_MARK,
                color: palette.accent_automation_override.with_alpha(0.18),
            });
            self.scene().push(Command::Outline {
                rect: latch_rect,
                radius: RADIUS_MARK,
                width: 1.0,
                color: palette.accent_automation_override,
            });
            paint::undo_arrow(
                self.scene(),
                latch_rect.center(),
                10.0,
                1.5,
                palette.accent_automation_override,
            );
        }

        let (label_row, value_row) = split_top(text, line);
        let label_ink = if interaction.hovered || interaction.active {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        let value_ink = if interaction.hovered || interaction.active {
            palette.text_primary
        } else {
            palette.text_muted
        };
        self.label(label_row, spec.label, label_style, label_ink, Align::Center);
        self.label(
            value_row,
            spec.display,
            value_style,
            value_ink,
            Align::Center,
        );
        out
    }

    /// Data-driven modulator strip shared by `DevicesView` (`device_rack`) and `DeviceChainView`.
    /// Supports `⊙` assign-mode arming, `Esc` to exit assign mode, live output telemetry bar, and route counts.
    pub fn modulator_rack(
        &mut self,
        id: WidgetId,
        rect: Rect,
        modulators: &[ModSourceSlot],
        assign_mode: &mut ModAssignMode,
        selected_modulator: Option<ModSourceKey>,
        out_rects: &mut Vec<(ModSourceKey, Rect)>,
    ) -> (Vec<ModAction>, Option<ModSourceKey>) {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        let mut newly_selected = None;
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return (actions, newly_selected);
        }

        if assign_mode.armed_source().is_some()
            && self.events().iter().any(|ev| {
                matches!(
                    ev,
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
        {
            *assign_mode = ModAssignMode::Inactive;
            actions.push(ModAction::CancelAssign);
        }

        let theme = self.theme().clone();
        let palette = theme.palette;
        let dark = theme.is_dark();
        let bay_r = theme.radius(8.0);
        self.scene().push(Command::Gradient {
            rect,
            radius: bay_r,
            top: palette.shell_inset,
            bottom: palette.surface_canvas.mix(palette.shell_inset, 0.55),
        });
        self.scene().push(Command::Outline {
            rect,
            radius: bay_r,
            width: 1.0,
            color: palette
                .border_subtle
                .with_alpha(if dark { 0.45 } else { 0.60 }),
        });
        let content = inset(rect, SPACE_2, SPACE_1);
        let (title, list_area) = split_left(content, 86.0);
        self.label(
            inset(title, SPACE_1, 0.0),
            "Modulators",
            TEXT_11.medium(),
            palette.text_muted,
            Align::Start,
        );
        if modulators.is_empty() {
            self.label(
                list_area,
                "No modulators in chain",
                TEXT_11,
                palette.text_muted,
                Align::Start,
            );
            return (actions, newly_selected);
        }
        self.push_clip(list_area);
        let chips = row(
            list_area,
            &vec![Size::Fixed(CHIP_WIDTH); modulators.len()],
            SPACE_2,
        );
        let card_r = theme.radius(8.0);
        for (chip, slot) in chips.into_iter().zip(modulators) {
            if chip.x > list_area.right() {
                break;
            }
            out_rects.push((slot.key, chip));
            let chip_id = id.keyed(slot.key.0);
            let armed = assign_mode.armed_source() == Some(slot.key);
            let selected = selected_modulator == Some(slot.key) || armed;

            // Target-assign button (`⊙`) at right edge of the modulator chip (min 24px slop).
            // Register the outer card first so the assign pill is topmost in hit-testing.
            let assign_rect = Rect::new(chip.right() - 26.0, chip.y + 4.0, 22.0, 22.0);
            let card_hit = self.interact(chip_id, chip);
            let assign_hit = self.interact_with_slop(chip_id.child(1), assign_rect, 24.0);

            if assign_hit.clicked {
                if armed {
                    *assign_mode = ModAssignMode::Inactive;
                } else {
                    *assign_mode = ModAssignMode::Armed {
                        source: slot.key,
                        selected_route: slot.routes.first().map(|r| r.route),
                    };
                }
                actions.push(ModAction::ToggleAssign { source: slot.key });
            } else if card_hit.clicked {
                newly_selected = Some(slot.key);
            }

            let hover_mix = if card_hit.hovered { 0.45 } else { 0.0 };
            let (top_col, bot_col) = if armed {
                (
                    palette.surface_active.mix(slot.color, 0.14),
                    palette.surface_active,
                )
            } else {
                (
                    palette.raised_top.mix(palette.surface_hover, hover_mix),
                    palette.raised_bottom.mix(palette.surface_hover, hover_mix),
                )
            };
            self.scene().push(Command::Shadow {
                rect: chip,
                radius: card_r,
                blur: if dark { 8.0 } else { 5.0 },
                spread: 0.0,
                offset: Point::new(0.0, 1.5),
                color: if selected {
                    slot.color.with_alpha(if dark { 0.28 } else { 0.16 })
                } else {
                    palette.shadow.with_alpha(if dark { 0.36 } else { 0.07 })
                },
            });
            self.scene().push(Command::Gradient {
                rect: chip,
                radius: card_r,
                top: top_col,
                bottom: bot_col,
            });
            // Subtle category-colored left pill bar on each modulator module card
            self.scene().push(Command::Rect {
                rect: Rect::new(
                    chip.x + 3.0,
                    chip.y + 6.0,
                    2.5,
                    (chip.height - 12.0).max(4.0),
                ),
                radius: 1.25,
                color: if slot.enabled {
                    slot.color
                } else {
                    palette.text_disabled
                },
            });
            self.scene().push(Command::Outline {
                rect: chip,
                radius: card_r,
                width: if selected { 1.5 } else { 1.0 },
                color: if selected {
                    slot.color
                } else {
                    palette
                        .border_subtle
                        .with_alpha(if dark { 0.50 } else { 0.65 })
                },
            });

            let inner = inset(chip, SPACE_2, 4.0);
            let (glyph_area, rest) = split_left(inner, 36.0);
            let stroke = if slot.enabled {
                slot.color
            } else {
                palette.text_disabled
            };
            shape_glyph(self, inset(glyph_area, 3.0, 6.0), slot.shape, stroke);

            let text_area = Rect::new(
                rest.x + SPACE_1,
                rest.y,
                (rest.width - 28.0).max(0.0),
                rest.height,
            );
            let (top_row, bottom_row) = split_top(text_area, TEXT_12.line_height);
            self.label(
                top_row,
                &slot.name,
                TEXT_12.medium(),
                if slot.enabled {
                    palette.text_primary
                } else {
                    palette.text_disabled
                },
                Align::Start,
            );
            let tag = match (slot.scope, slot.rate) {
                (ModScope::Voice, ModRate::AudioRate) => "V·AR",
                (ModScope::Voice, ModRate::ControlBlock) => "V",
                (ModScope::Global, ModRate::AudioRate) => "AR",
                (ModScope::Global, ModRate::ControlBlock) => "G",
            };
            let detail = format!("{} {} \u{2192}{}", tag, slot.detail, slot.routes.len());
            self.label(
                bottom_row,
                &detail,
                TEXT_10.mono().tabular(),
                palette.text_secondary,
                Align::Start,
            );

            if let Some(level) = slot.live_output.filter(|v| v.is_finite()) {
                let frac = level.clamp(0.0, 1.0);
                let bar_y = chip.bottom() - 4.0;
                let bar_w = (chip.width - 12.0).max(0.0);
                self.scene().push(Command::Rect {
                    rect: Rect::new(chip.x + 6.0, bar_y, bar_w, 2.0),
                    radius: 1.0,
                    color: palette.shell_inset,
                });
                let bar_rect = Rect::new(chip.x + 6.0, bar_y, bar_w * frac, 2.0);
                self.scene().push(Command::Rect {
                    rect: bar_rect,
                    radius: 1.0,
                    color: slot.color,
                });
                if let Some(ts) = slot.telemetry_slot {
                    self.register_telemetry_slot(
                        SlotId::new(ts.0),
                        Rect::new(chip.x + 6.0, bar_y, bar_w, 2.0),
                        TelemetrySlotKind::MeterHorizontal,
                    );
                }
            }

            let assign_r = theme.radius(RADIUS_CONTROL);
            if armed {
                self.scene().push(Command::Shadow {
                    rect: assign_rect,
                    radius: assign_r,
                    blur: 6.0,
                    spread: 0.0,
                    offset: Point::new(0.0, 0.0),
                    color: slot.color.with_alpha(0.42),
                });
            }
            self.scene().push(Command::Rect {
                rect: assign_rect,
                radius: assign_r,
                color: if armed {
                    slot.color
                } else if assign_hit.hovered {
                    palette.surface_hover
                } else {
                    palette.surface_panel
                },
            });
            self.scene().push(Command::Outline {
                rect: assign_rect,
                radius: assign_r,
                width: 1.0,
                color: if armed {
                    slot.color
                } else {
                    palette.border_subtle.with_alpha(0.75)
                },
            });
            let ink = if armed {
                palette.text_on_selection
            } else {
                slot.color
            };
            let center = assign_rect.center();
            self.scene().push(Command::Arc {
                center,
                radius: 5.5,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: 1.5,
                color: ink,
            });
            self.scene().push(Command::Circle {
                center,
                radius: 2.0,
                color: ink,
            });
        }
        self.pop_clip();
        (actions, newly_selected)
    }
}

pub(crate) fn shape_glyph(ui: &mut Ui, rect: Rect, shape: ModulatorShape, color: Color) {
    if rect.width <= 1.0 || rect.height <= 1.0 {
        return;
    }
    let samples = 24;
    let mut path = PathData::new();
    for step in 0..=samples {
        let t = step as f32 / samples as f32;
        let level = match shape {
            ModulatorShape::Sine => 0.5 - 0.5 * (t * std::f32::consts::TAU).sin(),
            ModulatorShape::Envelope => {
                if t < 0.15 {
                    1.0 - t / 0.15
                } else if t < 0.4 {
                    0.35 * (t - 0.15) / 0.25
                } else if t < 0.8 {
                    0.35
                } else {
                    0.35 + 0.65 * (t - 0.8) / 0.2
                }
            }
            ModulatorShape::Random => {
                [0.3, 0.8, 0.1, 0.6, 0.45, 0.9][((t * 5.999) as usize).min(5)]
            }
            ModulatorShape::Steps => [0.7, 0.2, 0.5, 0.9][((t * 3.999) as usize).min(3)],
        };
        let pt = Point::new(rect.x + t * rect.width, rect.y + level * rect.height);
        if step == 0 {
            path.move_to(pt);
        } else {
            path.line_to(pt);
        }
    }
    let shared = Arc::new(path);
    let scene = ui.scene();
    scene.push(Command::Path {
        path: Arc::clone(&shared),
        fill: None,
        stroke: Some(StrokeStyle {
            width: 3.5,
            cap: LineCapStyle::Round,
            join: LineJoinStyle::Round,
            dash: None,
            color: color.with_alpha(0.18),
        }),
    });
    scene.push(Command::Path {
        path: shared,
        fill: None,
        stroke: Some(StrokeStyle {
            width: 1.5,
            cap: LineCapStyle::Round,
            join: LineJoinStyle::Round,
            dash: None,
            color,
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Modifiers, TextSystem};

    #[test]
    fn modulation_ring_clamping_and_bipolar_math() {
        assert_eq!(mod_ring_span(0.5, 0.3, false), (0.5, 0.8));
        assert_eq!(mod_ring_span(0.8, 0.5, false), (0.8, 1.0));
        assert_eq!(mod_ring_span(0.2, -0.5, false), (0.0, 0.2));

        let (lo, hi) = mod_ring_span(0.5, 0.25, true);
        assert!((lo - 0.25).abs() < 1e-6 && (hi - 0.75).abs() < 1e-6);
        let (lo_neg, hi_neg) = mod_ring_span(0.5, -0.25, true);
        assert!((lo_neg - 0.25).abs() < 1e-6 && (hi_neg - 0.75).abs() < 1e-6);
        let (lo_hi, hi_hi) = mod_ring_span(0.9, 0.4, true);
        assert!((lo_hi - 0.5).abs() < 1e-6 && (hi_hi - 1.0).abs() < 1e-6);
        let (lo_lo, hi_lo) = mod_ring_span(0.1, 0.4, true);
        assert!((lo_lo - 0.0).abs() < 1e-6 && (hi_lo - 0.5).abs() < 1e-6);

        // Hostile NaN / Infinity inputs never produce NaN
        assert_eq!(mod_ring_span(f32::NAN, f32::NAN, false), (0.0, 0.0));
        assert_eq!(mod_ring_span(f32::INFINITY, 5.0, true), (0.0, 1.0));
    }

    #[test]
    fn visible_mod_rings_caps_at_three_and_prioritizes_selected_route() {
        let color = Color::rgb(0x2C, 0x6A, 0x82);
        let mut r1 = ModRingView::new(ModRouteKey(1), ModSourceKey(10), color, 0.2);
        let r2 = ModRingView::new(ModRouteKey(2), ModSourceKey(11), color, 0.3);
        let mut r3 = ModRingView::new(ModRouteKey(3), ModSourceKey(12), color, 0.15);
        r3.enabled = false;
        let r4 = ModRingView::new(ModRouteKey(4), ModSourceKey(13), color, -0.2);
        let mut r5 = ModRingView::new(ModRouteKey(5), ModSourceKey(14), color, 0.4);
        r5.selected = true;
        r1.bipolar = true;

        let (visible, overflow) = visible_mod_rings(0.5, &[r1, r2, r3, r4, r5]);
        assert_eq!(visible.len(), MAX_VISIBLE_MOD_RINGS);
        assert_eq!(overflow, 1, "4 enabled routes -> 3 visible + 1 overflow");
        assert_eq!(
            visible[0].route,
            ModRouteKey(5),
            "selected route comes first"
        );
    }

    #[test]
    fn combined_mod_range_and_transfer_curves() {
        let color = Color::rgb(0x1B, 0x7A, 0x78);
        let mut a = ModRingView::new(ModRouteKey(1), ModSourceKey(1), color, 0.3);
        a.bipolar = true;
        let b = ModRingView::new(ModRouteKey(2), ModSourceKey(2), color, 0.4);
        let range = combined_mod_range(0.5, &[a, b]).expect("non-empty envelope");
        assert!((range.0 - 0.2).abs() < 1e-6);
        assert!((range.1 - 1.0).abs() < 1e-6);

        assert_eq!(
            apply_transfer_curve(-0.5, ModTransferCurve::UnipolarPositive),
            0.0
        );
        assert_eq!(
            apply_transfer_curve(-0.5, ModTransferCurve::UnipolarNegative),
            -0.5
        );
        assert_eq!(apply_transfer_curve(-0.5, ModTransferCurve::Abs), 0.5);
        assert_eq!(
            apply_transfer_curve(-0.5, ModTransferCurve::OneMinusAbs),
            0.5
        );
        assert!((apply_transfer_curve(0.5, ModTransferCurve::Cubic) - 0.125).abs() < 1e-6);
    }

    #[test]
    fn alt_drag_edits_modulation_depth_without_mutating_base_value() {
        let mut ui = Ui::new(TextSystem::bundled());
        let rect = Rect::new(0.0, 0.0, 84.0, 100.0);
        let color = Color::rgb(0x1B, 0x7A, 0x78);
        let route = ModRingView::new(ModRouteKey(7), ModSourceKey(2), color, 0.2);
        let routes = [route];
        let spec = ModKnobSpec {
            param: ParamKeyView(42),
            label: "Cutoff",
            base: 0.5,
            default: 0.5,
            bipolar: false,
            display: "1.2 kHz",
            color,
            routes: &routes,
            live_effective: Some(0.65),
            telemetry_slot: Some(TelemetrySlot(99)),
            latch: AutoLatch::Overridden,
            assign_source: None,
            selected_route: None,
        };
        let mut grip = None;
        let mut depth_drag = None;
        let id = WidgetId::new("test-mod-knob");

        ui.begin_frame(200, 200, 0.0, &[]);
        ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        assert_eq!(ui.telemetry_slots().len(), 1);
        ui.end_frame();

        let start = Point::new(42.0, 40.0);
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        ui.begin_frame(
            200,
            200,
            0.1,
            &[
                Event::PointerMoved(start),
                Event::PointerPressed {
                    at: start,
                    modifiers: alt,
                },
            ],
        );
        let began = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(
            began.base_steps.is_empty(),
            "base must stay untouched on Alt-drag"
        );
        assert!(matches!(
            began.mod_actions.as_slice(),
            [ModAction::SetDepth {
                route: ModRouteKey(7),
                phase: ControlPhase::Begin,
                ..
            }]
        ));

        let moved_to = Point::new(42.0, 40.0 - 40.0);
        ui.begin_frame(200, 200, 0.2, &[Event::PointerMoved(moved_to)]);
        let updated = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(updated.base_steps.is_empty());
        assert!(matches!(
            updated.mod_actions.as_slice(),
            [ModAction::SetDepth {
                route: ModRouteKey(7),
                phase: ControlPhase::Update,
                depth,
            }] if (*depth - 0.45).abs() < 1e-4
        ));

        ui.begin_frame(200, 200, 0.3, &[Event::PointerReleased { at: moved_to }]);
        let ended = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(matches!(
            ended.mod_actions.as_slice(),
            [ModAction::SetDepth {
                route: ModRouteKey(7),
                phase: ControlPhase::End,
                ..
            }]
        ));
        assert!(depth_drag.is_none());
    }

    #[test]
    fn override_latch_click_emits_restore_automation() {
        let mut ui = Ui::new(TextSystem::bundled());
        let rect = Rect::new(0.0, 0.0, 84.0, 100.0);
        let color = Color::rgb(0x1B, 0x7A, 0x78);
        let spec = ModKnobSpec {
            param: ParamKeyView(5),
            label: "Gain",
            base: 0.7,
            default: 0.5,
            bipolar: false,
            display: "-3.0 dB",
            color,
            routes: &[],
            live_effective: None,
            telemetry_slot: None,
            latch: AutoLatch::Overridden,
            assign_source: None,
            selected_route: None,
        };
        let mut grip = None;
        let mut depth_drag = None;
        let id = WidgetId::new("latch-knob");
        ui.begin_frame(200, 200, 0.0, &[]);
        ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();

        let latch_center = Point::new(rect.right() - 9.0, rect.y + 8.0);
        ui.begin_frame(
            200,
            200,
            0.1,
            &[
                Event::PointerMoved(latch_center),
                Event::PointerPressed {
                    at: latch_center,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: latch_center },
            ],
        );
        let reply = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(reply.restore_automation);
    }

    #[test]
    fn assign_mode_drag_on_unrouted_knob_does_not_leak_into_base_param() {
        let mut ui = Ui::new(TextSystem::bundled());
        let rect = Rect::new(0.0, 0.0, 84.0, 100.0);
        let color = Color::rgb(0x1B, 0x7A, 0x78);
        let spec = ModKnobSpec {
            param: ParamKeyView(77),
            label: "Cutoff",
            base: 0.5,
            default: 0.5,
            bipolar: false,
            display: "1.0 kHz",
            color,
            routes: &[],
            live_effective: None,
            telemetry_slot: None,
            latch: AutoLatch::None,
            assign_source: Some(ModSourceKey(11)),
            selected_route: None,
        };
        let mut grip = None;
        let mut depth_drag = None;
        let id = WidgetId::new("assign-leak-knob");

        ui.begin_frame(200, 200, 0.0, &[]);
        ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();

        // Frame 1: press in Assign mode on unrouted knob -> emits AssignRoute, no base edit.
        let start = Point::new(42.0, 40.0);
        ui.begin_frame(
            200,
            200,
            0.1,
            &[
                Event::PointerMoved(start),
                Event::PointerPressed {
                    at: start,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        let press_reply = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(press_reply.base_steps.is_empty());
        assert!(matches!(
            press_reply.mod_actions.as_slice(),
            [ModAction::AssignRoute {
                source: ModSourceKey(11),
                param: ParamKeyView(77),
                ..
            }]
        ));
        assert!(depth_drag.is_some());

        // Frame 2: drag while still held -> MUST NOT leak into base_steps or SetDepth!
        let dragged = Point::new(42.0, 10.0);
        ui.begin_frame(200, 200, 0.2, &[Event::PointerMoved(dragged)]);
        let drag_reply = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(
            drag_reply.base_steps.is_empty(),
            "Assign-mode drag leaked into base_steps: {:?}",
            drag_reply.base_steps
        );
        assert!(drag_reply.mod_actions.is_empty());

        // Frame 3: release -> still no base leak, and suppression clears.
        ui.begin_frame(200, 200, 0.3, &[Event::PointerReleased { at: dragged }]);
        let rel_reply = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(rel_reply.base_steps.is_empty());
        assert!(depth_drag.is_none());
    }

    #[test]
    fn alt_double_click_depth_reset_release_jitter_does_not_leak_into_base_param() {
        let mut ui = Ui::new(TextSystem::bundled());
        let rect = Rect::new(0.0, 0.0, 84.0, 100.0);
        let color = Color::rgb(0x1B, 0x7A, 0x78);
        let routes = [ModRingView::new(
            ModRouteKey(9),
            ModSourceKey(2),
            color,
            0.4,
        )];
        let spec = ModKnobSpec {
            param: ParamKeyView(88),
            label: "Resonance",
            base: 0.6,
            default: 0.5,
            bipolar: false,
            display: "60%",
            color,
            routes: &routes,
            live_effective: None,
            telemetry_slot: None,
            latch: AutoLatch::None,
            assign_source: None,
            selected_route: None,
        };
        let mut grip = None;
        let mut depth_drag = None;
        let id = WidgetId::new("alt-dbl-knob");

        ui.begin_frame(200, 200, 0.0, &[]);
        ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();

        let pt = Point::new(42.0, 40.0);
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        // First click (press + release).
        ui.begin_frame(
            200,
            200,
            0.1,
            &[
                Event::PointerMoved(pt),
                Event::PointerPressed {
                    at: pt,
                    modifiers: alt,
                },
                Event::PointerReleased { at: pt },
            ],
        );
        ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();

        // Second click press (double-click!) without release yet -> Instant reset to 0.0.
        ui.begin_frame(
            200,
            200,
            0.2,
            &[Event::PointerPressed {
                at: pt,
                modifiers: alt,
            }],
        );
        let dbl_press = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(dbl_press.base_steps.is_empty());
        assert_eq!(
            dbl_press.mod_actions,
            vec![ModAction::SetDepth {
                route: ModRouteKey(9),
                phase: ControlPhase::Instant,
                depth: 0.0,
            }]
        );

        // Next frame: slight mouse jitter before release -> MUST NOT leak into base_steps!
        let jitter = Point::new(42.0, 35.0);
        ui.begin_frame(
            200,
            200,
            0.25,
            &[
                Event::PointerMoved(jitter),
                Event::PointerReleased { at: jitter },
            ],
        );
        let dbl_rel = ui.mod_knob(id, rect, &spec, &mut grip, 0_usize, &mut depth_drag);
        ui.end_frame();
        assert!(
            dbl_rel.base_steps.is_empty(),
            "Alt+double-click release jitter leaked into base_steps: {:?}",
            dbl_rel.base_steps
        );
        assert!(depth_drag.is_none());
    }

    #[test]
    fn modulator_details_zero_missing_glyphs() {
        let mut text = TextSystem::bundled();
        for sample in ["V\u{00B7}AR 1/4 \u{2192}2", "G 1 Hz \u{2192} 1", "+3"] {
            for style in [TEXT_10.mono(), TEXT_11.mono()] {
                assert_eq!(text.layout(sample, style, None).missing_glyphs(), 0);
            }
        }
    }
}
