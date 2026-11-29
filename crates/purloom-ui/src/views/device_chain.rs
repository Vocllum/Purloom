use purloom_gfx::{Color, Command, Point, Rect, RibbonPoint};

use super::grip::{grip_steps, Held};
use super::ControlPhase;
use crate::layout::{
    column, inset, row, split_bottom, split_left, split_right, split_top, tidy, Size,
};
use crate::paint;
use crate::theme::{
    RADIUS_CONTROL, RADIUS_MARK, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11, TEXT_12, TEXT_13,
};
use crate::ui::{SlotId, TelemetrySlotKind};
use crate::{
    dial_angle, wheel_offset, Align, Button, Event, Fader, Key, Knob, Material, Response, Scroll,
    Ui, WidgetId, KNOB_DRAG_PIXELS,
};

const HEADER: f32 = 36.0;
const PANEL_HEADER: f32 = 32.0;
const KNOB_WIDTH: f32 = 64.0;
const KNOB_HEIGHT: f32 = 88.0;
const MODULATOR_LANE: f32 = 72.0;
const CHIP_WIDTH: f32 = 176.0;
const STRIP_WIDTH: f32 = 112.0;
const DIAL_START: f32 = 0.75 * std::f32::consts::PI;
const DIAL_SWEEP: f32 = 1.5 * std::f32::consts::PI;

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

#[derive(Clone, Debug, PartialEq)]
pub struct DataParamSlot {
    pub key: ParamKeyView,
    pub label: String,
    pub base: f32,
    pub default: f32,
    pub bipolar: bool,
    pub display: String,
    pub routes: Vec<ModRingView>,
    pub live_effective: Option<f32>,
    pub telemetry_slot: Option<TelemetrySlot>,
    pub latch: AutoLatch,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataDevicePanel {
    pub key: DeviceKey,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub columns: usize,
    pub params: Vec<DataParamSlot>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataDeviceChainView<'a> {
    pub owner: &'a ChainOwner,
    pub track_name: &'a str,
    pub color: Color,
    pub epoch: u64,
    pub devices: &'a [DataDevicePanel],
    pub modulators: &'a [ModSourceSlot],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DataChainAction {
    Param {
        device: DeviceKey,
        param: ParamKeyView,
        phase: ControlPhase,
        value: f32,
        epoch: u64,
    },
    RestoreAutomation {
        device: DeviceKey,
        param: ParamKeyView,
        epoch: u64,
    },
    ToggleDevice {
        device: DeviceKey,
        epoch: u64,
    },
    PeekDevice {
        device: DeviceKey,
        epoch: u64,
    },
    Mod(ModAction),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataChainState {
    pub assign_mode: ModAssignMode,
    pub grip: Option<Held<(DeviceKey, ParamKeyView)>>,
    pub depth_drag: Option<ModDepthDrag>,
    pub selected_modulator: Option<ModSourceKey>,
    pub scroll_x: Scroll,
    pub epoch: u64,
}

impl DataChainState {
    pub fn release(&mut self) {
        self.grip = None;
        self.depth_drag = None;
    }

    pub fn holding(&self) -> bool {
        self.grip.is_some() || self.depth_drag.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataChainOutput {
    pub actions: Vec<DataChainAction>,
    pub param_rects: Vec<(ParamKeyView, Rect)>,
    pub modulator_rects: Vec<(ModSourceKey, Rect)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamView {
    pub label: String,
    pub value: f32,
    pub default: f32,
    pub bipolar: bool,
    pub modulation: Option<(f32, f32)>,
    pub display: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceView {
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub columns: usize,
    pub params: Vec<ParamView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulatorShape {
    Sine,
    Envelope,
    Random,
    Steps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Param { device: usize, param: usize },
    Macro(usize),
    Morph,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModulatorView {
    pub name: String,
    pub detail: String,
    pub shape: ModulatorShape,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentView {
    pub name: String,
    pub variations: Vec<String>,
    pub selected: usize,
    pub morph: ParamView,
    pub macros: Vec<ParamView>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelView {
    pub volume: f32,
    pub volume_default: f32,
    pub volume_display: String,
    pub pan: ParamView,
    pub meter_db: [f32; 2],
}

/// Legacy prototype device-chain view kept for compatibility with existing snapshot & UI tests.
/// New callers should bind host-owned parameters via `DataDeviceChainView` or `DeviceRackView`.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChainView {
    pub track: String,
    pub color: Color,
    pub component: Option<ComponentView>,
    pub devices: Vec<DeviceView>,
    pub modulators: Vec<ModulatorView>,
    pub selected_modulator: Option<usize>,
    pub channel: ChannelView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Param { device: usize, param: usize },
    Macro(usize),
    Morph,
    Pan,
    Volume,
}

/// One edit gesture on a continuous control; `began` opens an undo group, `ended` commits it and `cancelled` abandons it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    pub control: Control,
    pub value: Option<f32>,
    pub began: bool,
    pub ended: bool,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChainAction {
    Edit(Edit),
    SelectVariation(usize),
    ToggleDevice(usize),
    SelectModulator(usize),
}

/// Actions from this frame's input and where each interactive part was drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChainOutput {
    pub actions: Vec<ChainAction>,
    pub controls: Vec<(Control, Rect)>,
    pub variations: Vec<Rect>,
    pub power_buttons: Vec<Rect>,
    pub modulators: Vec<Rect>,
}

impl Target {
    fn control(self) -> Control {
        match self {
            Self::Param { device, param } => Control::Param { device, param },
            Self::Macro(index) => Control::Macro(index),
            Self::Morph => Control::Morph,
        }
    }
}

fn base_id() -> WidgetId {
    WidgetId::new("device-chain")
}

fn data_chain_id() -> WidgetId {
    WidgetId::new("data-device-chain")
}

fn control_id(control: Control) -> WidgetId {
    let base = base_id();
    match control {
        Control::Param { device, param } => base.child(1).child(device as u64).child(param as u64),
        Control::Macro(index) => base.child(2).child(index as u64),
        Control::Morph => base.child(3),
        Control::Pan => base.child(4),
        Control::Volume => base.child(5),
    }
}

fn record(output: &mut ChainOutput, control: Control, cell: Rect, response: Response) {
    output.controls.push((control, cell));
    let closed = response.drag_ended || response.drag_cancelled;
    if response.drag_started || closed || response.changed.is_some() {
        output.actions.push(ChainAction::Edit(Edit {
            control,
            value: response.changed,
            began: response.drag_started,
            ended: response.drag_ended,
            cancelled: response.drag_cancelled,
        }));
    }
}

fn below_header(rect: Rect) -> Rect {
    let (_, content) = split_top(rect, PANEL_HEADER);
    inset(content, SPACE_3, SPACE_3)
}

fn centered_knob(area: Rect) -> Rect {
    Rect::new(
        area.center().x - KNOB_WIDTH / 2.0,
        area.y,
        KNOB_WIDTH,
        KNOB_HEIGHT,
    )
}

fn knob_cells(area: Rect, count: usize, columns: usize) -> Vec<Rect> {
    let columns = columns.max(1);
    let rows = count.div_ceil(columns);
    column(area, &vec![Size::Fixed(KNOB_HEIGHT); rows], SPACE_2)
        .into_iter()
        .flat_map(|line| row(line, &vec![Size::Fixed(KNOB_WIDTH); columns], SPACE_2))
        .take(count)
        .collect()
}

fn grid_width(columns: usize) -> f32 {
    let columns = columns.max(1) as f32;
    columns * KNOB_WIDTH + (columns - 1.0) * SPACE_2
}

pub(crate) fn dial_inlet(cell: Rect) -> Point {
    let diameter = cell.width.min(cell.height - 2.0 * TEXT_11.line_height);
    let center = Point::new(cell.center().x.round(), (cell.y + diameter / 2.0).round());
    Point::new(center.x, center.y + diameter / 2.0 - 4.0)
}

impl Ui {
    /// Renders Knob v2 with up to 3 uni/bipolar modulation rings, `+n` overflow chip,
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
        let palette = self.theme().palette;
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

        let compact = rect.height < 84.0;
        let (label_style, value_style) = if compact {
            (TEXT_10, TEXT_10.mono())
        } else {
            (TEXT_11, TEXT_11.mono())
        };
        let line = label_style.line_height;
        let (text, dial_area) = split_bottom(rect, 2.0 * line);
        let diameter = dial_area.width.min(dial_area.height).max(0.0);
        let center = Point::new(dial_area.center().x.round(), dial_area.center().y.round());
        let dial_inset = if compact { 3.5 } else { 7.0 };
        let radius = (diameter / 2.0 - dial_inset).max(2.0);
        let arc_width = if compact { 2.4 } else { 3.0 };

        if let Some(slot) = spec.telemetry_slot {
            let dot_rect = Rect::new(
                center.x - radius - 4.0,
                center.y - radius - 4.0,
                (radius + 4.0) * 2.0,
                (radius + 4.0) * 2.0,
            );
            self.register_telemetry_slot(SlotId::new(slot.0), dot_rect, TelemetrySlotKind::ModDot);
        }

        let active_arc_color = match spec.latch {
            AutoLatch::Overridden => palette.accent_automation_override,
            AutoLatch::Active | AutoLatch::None => spec.color,
        };
        let scene = self.scene();

        if spec.assign_source.is_some() {
            scene.push(Command::Arc {
                center,
                radius: radius + 6.0,
                start: DIAL_START,
                sweep: DIAL_SWEEP,
                width: 1.5,
                color: palette.accent_modulation.with_alpha(0.55),
            });
        }

        for (ring_idx, span) in rings.iter().enumerate() {
            let ring_radius = radius + 2.8 + ring_idx as f32 * 2.2;
            let start = dial_angle(span.low);
            let sweep = dial_angle(span.high) - start;
            if sweep.abs() > 1.0e-4 {
                scene.push(Command::Arc {
                    center,
                    radius: ring_radius,
                    start,
                    sweep,
                    width: if span.selected { 2.2 } else { 1.6 },
                    color: if span.selected {
                        span.color
                    } else {
                        span.color.with_alpha(0.82)
                    },
                });
            }
        }

        scene.push(Command::Arc {
            center,
            radius,
            start: DIAL_START,
            sweep: DIAL_SWEEP,
            width: arc_width,
            color: palette.border_strong,
        });
        let origin = if spec.bipolar { 0.5 } else { 0.0 };
        scene.push(Command::Arc {
            center,
            radius,
            start: dial_angle(origin),
            sweep: dial_angle(shown_base) - dial_angle(origin),
            width: arc_width,
            color: active_arc_color,
        });

        if spec.live_effective.is_some() || !rings.is_empty() {
            let eff_angle = dial_angle(live_value);
            let dot_pos = Point::new(
                center.x + eff_angle.cos() * radius,
                center.y + eff_angle.sin() * radius,
            );
            scene.push(Command::Circle {
                center: dot_pos,
                radius: 3.2,
                color: palette.surface_raised,
            });
            scene.push(Command::Circle {
                center: dot_pos,
                radius: 2.2,
                color: palette.accent_modulation,
            });
        }

        let body = (radius - if compact { 3.5 } else { 4.5 }).max(0.0);
        let border_col = if interaction.hovered {
            palette.border_strong
        } else {
            palette.border_subtle
        };
        let face_col = if interaction.hovered {
            palette.surface_hover
        } else {
            palette.surface_raised
        };
        scene.push(Command::Circle {
            center,
            radius: body,
            color: border_col,
        });
        scene.push(Command::Circle {
            center,
            radius: (body - 1.0).max(0.0),
            color: face_col,
        });
        let angle = dial_angle(shown_base);
        let reach = (body - 2.5).max(0.0);
        scene.push(Command::Line {
            from: Point::new(
                center.x + angle.cos() * reach * 0.32,
                center.y + angle.sin() * reach * 0.32,
            ),
            to: Point::new(
                center.x + angle.cos() * reach,
                center.y + angle.sin() * reach,
            ),
            width: 2.0,
            color: palette.text_primary,
        });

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
                TEXT_10.mono(),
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
        let emphasis = if interaction.hovered || interaction.active {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        self.label(
            label_row,
            spec.label,
            label_style,
            palette.text_secondary,
            Align::Center,
        );
        self.label(
            value_row,
            spec.display,
            value_style,
            emphasis,
            Align::Center,
        );
        out
    }

    /// Data-driven modulator strip shared by `DevicesView` (`device_rack`) and `device_chain_v2`.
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

        let palette = self.theme().palette;
        self.scene().push(Command::Rect {
            rect,
            radius: RADIUS_CONTROL,
            color: palette.shell_inset,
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

            let face = if armed {
                palette.surface_active
            } else if card_hit.hovered {
                palette.surface_hover
            } else {
                palette.surface_raised
            };
            self.scene().push(Command::Rect {
                rect: chip,
                radius: RADIUS_CONTROL,
                color: face,
            });
            self.scene().push(Command::Outline {
                rect: chip,
                radius: RADIUS_CONTROL,
                width: if selected { 1.8 } else { 1.0 },
                color: if selected {
                    slot.color
                } else {
                    palette.border_subtle
                },
            });

            let inner = inset(chip, SPACE_2, 4.0);
            let (glyph_area, rest) = split_left(inner, 36.0);
            let stroke = if slot.enabled {
                slot.color
            } else {
                palette.text_disabled
            };
            shape_glyph(self, inset(glyph_area, 2.0, 6.0), slot.shape, stroke);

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
                TEXT_10.mono(),
                palette.text_secondary,
                Align::Start,
            );

            if let Some(level) = slot.live_output.filter(|v| v.is_finite()) {
                let frac = level.clamp(0.0, 1.0);
                let bar_y = chip.bottom() - 3.0;
                let bar_rect = Rect::new(chip.x + 4.0, bar_y, (chip.width - 8.0) * frac, 2.0);
                self.scene().push(Command::Rect {
                    rect: bar_rect,
                    radius: 1.0,
                    color: slot.color,
                });
                if let Some(ts) = slot.telemetry_slot {
                    self.register_telemetry_slot(
                        SlotId::new(ts.0),
                        Rect::new(chip.x + 4.0, bar_y, (chip.width - 8.0).max(0.0), 2.0),
                        TelemetrySlotKind::MeterHorizontal,
                    );
                }
            }

            self.scene().push(Command::Rect {
                rect: assign_rect,
                radius: RADIUS_CONTROL,
                color: if armed {
                    slot.color
                } else {
                    palette.surface_panel
                },
            });
            self.scene().push(Command::Outline {
                rect: assign_rect,
                radius: RADIUS_CONTROL,
                width: 1.0,
                color: if armed {
                    slot.color
                } else {
                    palette.border_strong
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

    /// Data-driven device chain with real modulator slots, modulation rings, live telemetry,
    /// and Bézier modulation threads — completely decoupled from mock data.
    pub fn device_chain_v2(
        &mut self,
        rect: Rect,
        view: &DataDeviceChainView<'_>,
        state: &mut DataChainState,
    ) -> DataChainOutput {
        let rect = tidy(rect);
        let mut output = DataChainOutput::default();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return output;
        }
        if state.epoch != view.epoch {
            state.release();
            state.epoch = view.epoch;
        }
        let palette = self.theme().palette;
        let (header, body) = split_top(rect, HEADER);
        self.scene().push(Command::Rect {
            rect: header,
            radius: 0.0,
            color: palette.surface_raised,
        });
        let (bottom_rule, _) = split_bottom(header, 1.0);
        self.scene().push(Command::Rect {
            rect: bottom_rule,
            radius: 0.0,
            color: palette.border_subtle,
        });
        let head_inner = inset(header, SPACE_3, 0.0);
        let (swatch, rest) = split_left(head_inner, 3.0);
        self.scene().push(Command::Rect {
            rect: inset(swatch, 0.0, 10.0),
            radius: 1.5,
            color: view.color,
        });
        let (title_rect, _) = split_left(rest, 200.0);
        self.label(
            inset(title_rect, SPACE_2, 0.0),
            view.track_name,
            TEXT_13.medium(),
            palette.text_primary,
            Align::Start,
        );

        let body = inset(body, SPACE_3, SPACE_2);
        let (mod_lane, devices_area) = split_bottom(body, MODULATOR_LANE);
        let devices_area = Rect::new(
            devices_area.x,
            devices_area.y,
            devices_area.width,
            (devices_area.height - SPACE_2).max(0.0),
        );

        let panel_widths: Vec<f32> = view
            .devices
            .iter()
            .map(|device| grid_width(device.columns) + 2.0 * SPACE_3)
            .collect();
        let total_width = panel_widths.iter().sum::<f32>()
            + view.devices.len().saturating_sub(1) as f32 * SPACE_3;
        if !state.scroll_x.offset.is_finite() {
            state.scroll_x.offset = 0.0;
        }
        let wheel_x = self.wheel_over(devices_area);
        if wheel_x != 0.0 && total_width > devices_area.width {
            state.scroll_x.offset = wheel_offset(
                total_width,
                devices_area.width,
                state.scroll_x.offset,
                wheel_x,
            );
        }
        let max_scroll = (total_width - devices_area.width).max(0.0);
        state.scroll_x.offset = state.scroll_x.offset.clamp(0.0, max_scroll);
        let assign_source = state.assign_mode.armed_source();
        let selected_route = state.assign_mode.selected_route();

        self.push_clip(devices_area);
        let mut cursor_x = devices_area.x - state.scroll_x.offset;
        for (width, device) in panel_widths.into_iter().zip(view.devices) {
            let panel_rect = Rect::new(cursor_x, devices_area.y, width, devices_area.height);
            cursor_x += width + SPACE_3;
            if panel_rect.right() < devices_area.x || panel_rect.x > devices_area.right() {
                continue;
            }
            self.scene().push(Command::Rect {
                rect: panel_rect,
                radius: crate::theme::RADIUS_PANEL,
                color: palette.surface_panel,
            });
            self.scene().push(Command::Outline {
                rect: panel_rect,
                radius: crate::theme::RADIUS_PANEL,
                width: 1.0,
                color: palette.border_subtle,
            });
            let (card_header, _) = split_top(panel_rect, PANEL_HEADER);
            let header_id = data_chain_id().child(1).keyed(device.key.0);
            let power_id = data_chain_id().child(2).keyed(device.key.0);
            let header_content = inset(card_header, SPACE_3, 0.0);
            let (dot_area, title_area) = split_left(header_content, 18.0);
            let header_hit = self.interact(header_id, title_area);
            let power_hit = self.interact_with_slop(power_id, dot_area, 24.0);
            if power_hit.clicked {
                output.actions.push(DataChainAction::ToggleDevice {
                    device: device.key,
                    epoch: view.epoch,
                });
            } else if self.double_click_released(header_id)
                || (header_hit.clicked && header_hit.modifiers.alt)
            {
                output.actions.push(DataChainAction::PeekDevice {
                    device: device.key,
                    epoch: view.epoch,
                });
            }
            self.scene().push(Command::Circle {
                center: dot_area.center(),
                radius: 4.0,
                color: if device.enabled {
                    palette.accent_selection
                } else {
                    palette.text_disabled
                },
            });
            self.label(
                title_area,
                &device.name,
                TEXT_13.medium(),
                palette.text_primary,
                Align::Start,
            );
            let content = below_header(panel_rect);
            let tint = if device.enabled {
                view.color
            } else {
                palette.text_disabled
            };
            self.push_clip(content);
            for (cell, param) in knob_cells(content, device.params.len(), device.columns)
                .into_iter()
                .zip(&device.params)
            {
                output.param_rects.push((param.key, cell));
                let knob_id = data_chain_id()
                    .child(3)
                    .keyed_pair(device.key.0, param.key.0);
                let reply = self.mod_knob(
                    knob_id,
                    cell,
                    &ModKnobSpec {
                        param: param.key,
                        label: &param.label,
                        base: param.base,
                        default: param.default,
                        bipolar: param.bipolar,
                        display: &param.display,
                        color: tint,
                        routes: &param.routes,
                        live_effective: param.live_effective,
                        telemetry_slot: param.telemetry_slot,
                        latch: param.latch,
                        assign_source,
                        selected_route,
                    },
                    &mut state.grip,
                    (device.key, param.key),
                    &mut state.depth_drag,
                );
                for (phase, value) in reply.base_steps {
                    output.actions.push(DataChainAction::Param {
                        device: device.key,
                        param: param.key,
                        phase,
                        value,
                        epoch: view.epoch,
                    });
                }
                if reply.restore_automation {
                    output.actions.push(DataChainAction::RestoreAutomation {
                        device: device.key,
                        param: param.key,
                        epoch: view.epoch,
                    });
                }
                for action in reply.mod_actions {
                    output.actions.push(DataChainAction::Mod(action));
                }
            }
            self.pop_clip();
        }
        self.pop_clip();

        let (mod_actions, clicked_mod) = self.modulator_rack(
            data_chain_id().child(4),
            mod_lane,
            view.modulators,
            &mut state.assign_mode,
            state.selected_modulator,
            &mut output.modulator_rects,
        );
        if let Some(key) = clicked_mod {
            state.selected_modulator = if state.selected_modulator == Some(key) {
                None
            } else {
                Some(key)
            };
        }
        output
            .actions
            .extend(mod_actions.into_iter().map(DataChainAction::Mod));

        let active_mod = state
            .assign_mode
            .armed_source()
            .or(state.selected_modulator);
        if let Some(mod_key) = active_mod {
            if let (Some(slot), Some((_, chip_rect))) = (
                view.modulators.iter().find(|m| m.key == mod_key),
                output
                    .modulator_rects
                    .iter()
                    .find(|(key, _)| *key == mod_key)
                    .copied(),
            ) {
                let from = Point::new(chip_rect.center().x, chip_rect.y);
                for route in slot.routes.iter().filter(|r| r.enabled) {
                    if let Some((_, param_rect)) = output
                        .param_rects
                        .iter()
                        .find(|(key, _)| *key == route.target)
                        .copied()
                    {
                        thread(self, from, dial_inlet(param_rect), slot.color);
                    }
                }
            }
        }
        output
    }

    pub fn device_chain(&mut self, rect: Rect, view: &DeviceChainView) -> ChainOutput {
        let mut output = ChainOutput::default();
        let (header, body) = split_top(rect, HEADER);
        self.chain_header(header, view);

        let body = inset(body, SPACE_3, SPACE_3);
        let (strip, body) = split_right(body, STRIP_WIDTH);
        let (lane, devices_area) = split_bottom(body, MODULATOR_LANE);
        let devices_area = Rect::new(
            devices_area.x,
            devices_area.y,
            devices_area.width - SPACE_3,
            devices_area.height - SPACE_3,
        );

        let mut widths = Vec::new();
        if view.component.is_some() {
            widths.push(Size::Fixed(grid_width(3) + 2.0 * SPACE_3));
        }
        widths.extend(
            view.devices
                .iter()
                .map(|device| Size::Fixed(grid_width(device.columns) + 2.0 * SPACE_3)),
        );
        let mut panels = row(devices_area, &widths, SPACE_3).into_iter();

        if let Some(component) = &view.component {
            let panel = panels.next().unwrap_or(devices_area);
            self.component_panel(panel, component, view.color, &mut output);
        }
        for (index, device) in view.devices.iter().enumerate() {
            let Some(panel) = panels.next() else { break };
            self.device_panel(panel, index, device, view.color, &mut output);
        }

        self.channel_strip(strip, &view.channel, view.color, &mut output);
        self.modulator_lane(lane, view, &mut output);

        let selected = view
            .selected_modulator
            .and_then(|index| Some((view.modulators.get(index)?, *output.modulators.get(index)?)));
        if let Some((modulator, chip)) = selected {
            let from = Point::new(chip.center().x, chip.y);
            for target in &modulator.targets {
                let drawn = output
                    .controls
                    .iter()
                    .find(|(control, _)| *control == target.control());
                if let Some((_, cell)) = drawn {
                    thread(self, from, dial_inlet(*cell), view.color);
                }
            }
        }
        output
    }

    fn chain_header(&mut self, rect: Rect, view: &DeviceChainView) {
        let p = self.theme().palette;
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_raised,
        });
        let (bottom, _) = split_bottom(rect, 1.0);
        scene.push(Command::Rect {
            rect: bottom,
            radius: 0.0,
            color: p.border_subtle,
        });
        let content = inset(rect, SPACE_3, 0.0);
        let (swatch, rest) = split_left(content, 3.0);
        self.scene().push(Command::Rect {
            rect: inset(swatch, 0.0, 10.0),
            radius: 1.5,
            color: view.color,
        });
        let (name, rest) = split_left(rest, 120.0);
        self.label(
            inset(name, SPACE_2, 0.0),
            &view.track,
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        self.label(rest, "Device chain", TEXT_12, p.text_muted, Align::Start);
    }

    fn chain_panel_header(
        &mut self,
        rect: Rect,
        title: &str,
        kind: &str,
        power: Option<(WidgetId, bool)>,
    ) -> Option<(Rect, bool)> {
        let p = self.theme().palette;
        let (header, _) = split_top(rect, PANEL_HEADER);
        let content = inset(header, SPACE_3, 0.0);
        let (button, content) = match power {
            Some((id, on)) => {
                let (dot, rest) = split_left(content, 16.0);
                let hit = Rect::new(dot.x - 4.0, dot.y + 4.0, 20.0, PANEL_HEADER - 8.0);
                let clicked = self.interact(id, hit).clicked;
                self.scene().push(Command::Circle {
                    center: Point::new(dot.x + 5.0, dot.center().y),
                    radius: 4.0,
                    color: if on {
                        p.accent_selection
                    } else {
                        p.text_disabled
                    },
                });
                (Some((hit, clicked)), rest)
            }
            None => (None, content),
        };
        let kind_width = if kind.is_empty() {
            0.0
        } else {
            self.text().layout(kind, TEXT_11, None).width().ceil() + SPACE_2
        };
        let (kind_rect, title_rect) = split_right(content, kind_width.min(content.width / 2.0));
        self.label(
            title_rect,
            title,
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        self.label(kind_rect, kind, TEXT_11, p.text_muted, Align::End);
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.y + PANEL_HEADER, rect.width, 1.0),
            radius: 0.0,
            color: p.border_subtle,
        });
        button
    }

    fn param_knob(
        &mut self,
        cell: Rect,
        control: Control,
        param: &ParamView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        let response = self.knob(
            control_id(control),
            cell,
            &Knob {
                label: &param.label,
                value: param.value,
                default: param.default,
                bipolar: param.bipolar,
                modulation: param.modulation,
                display: &param.display,
                color,
            },
        );
        record(output, control, cell, response);
    }

    fn component_panel(
        &mut self,
        rect: Rect,
        component: &ComponentView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        self.panel(rect, Material::Base);
        self.chain_panel_header(rect, &component.name, "Component", None);
        let (variation_row, rest) = split_top(below_header(rect), 24.0);
        let chips = row(
            variation_row,
            &vec![Size::Fill(1.0); component.variations.len()],
            4.0,
        );
        for (index, (chip, name)) in chips.into_iter().zip(&component.variations).enumerate() {
            let id = base_id().child(6).child(index as u64);
            output.variations.push(chip);
            if self
                .toggle(id, chip, name, index == component.selected)
                .clicked
            {
                output.actions.push(ChainAction::SelectVariation(index));
            }
        }
        let (_, rest) = split_top(rest, SPACE_2);
        let (morph_row, macro_area) = split_top(rest, KNOB_HEIGHT);
        self.param_knob(
            centered_knob(morph_row),
            Control::Morph,
            &component.morph,
            color,
            output,
        );
        let (_, macro_area) = split_top(macro_area, SPACE_2);
        for (index, (cell, param)) in knob_cells(macro_area, component.macros.len(), 3)
            .into_iter()
            .zip(&component.macros)
            .enumerate()
        {
            self.param_knob(cell, Control::Macro(index), param, color, output);
        }
    }

    fn device_panel(
        &mut self,
        rect: Rect,
        index: usize,
        device: &DeviceView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        self.panel(rect, Material::Base);
        let power = base_id().child(7).child(index as u64);
        let header = self.chain_panel_header(
            rect,
            &device.name,
            &device.kind,
            Some((power, device.enabled)),
        );
        if let Some((hit, clicked)) = header {
            output.power_buttons.push(hit);
            if clicked {
                output.actions.push(ChainAction::ToggleDevice(index));
            }
        }
        let content = below_header(rect);
        let tint = if device.enabled {
            color
        } else {
            self.theme().palette.text_disabled
        };
        self.push_clip(content);
        for (param, (cell, view)) in knob_cells(content, device.params.len(), device.columns)
            .into_iter()
            .zip(&device.params)
            .enumerate()
        {
            let control = Control::Param {
                device: index,
                param,
            };
            self.param_knob(cell, control, view, tint, output);
        }
        self.pop_clip();
    }

    fn channel_strip(
        &mut self,
        rect: Rect,
        channel: &ChannelView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        self.panel(rect, Material::Base);
        self.chain_panel_header(rect, "Channel", "", None);
        let (pan_row, rest) = split_top(below_header(rect), KNOB_HEIGHT);
        self.param_knob(
            centered_knob(pan_row),
            Control::Pan,
            &channel.pan,
            color,
            output,
        );
        let (_, rest) = split_top(rest, SPACE_2);
        let (fader_area, meter_area) = split_left(rest, rest.width - 22.0);
        let response = self.fader(
            control_id(Control::Volume),
            fader_area,
            &Fader {
                value: channel.volume,
                default: channel.volume_default,
                display: &channel.volume_display,
                color,
            },
        );
        record(output, Control::Volume, fader_area, response);
        let meter = Rect::new(
            meter_area.x + 6.0,
            meter_area.y + 6.0,
            12.0,
            meter_area.height - TEXT_11.line_height - 16.0,
        );
        self.meter(meter, channel.meter_db);
    }

    fn modulator_lane(&mut self, rect: Rect, view: &DeviceChainView, output: &mut ChainOutput) {
        let p = self.theme().palette;
        self.panel(
            Rect::new(rect.x, rect.y, rect.width - SPACE_3, rect.height),
            Material::Recessed,
        );
        let content = inset(rect, SPACE_2, SPACE_2);
        let (title, content) = split_left(content, 92.0);
        self.label(
            inset(title, SPACE_2, 0.0),
            "Modulators",
            TEXT_11.medium(),
            p.text_muted,
            Align::Start,
        );
        let chips = row(
            content,
            &vec![Size::Fixed(CHIP_WIDTH); view.modulators.len()],
            SPACE_2,
        );
        for (index, (chip, modulator)) in chips.into_iter().zip(&view.modulators).enumerate() {
            let id = base_id().child(8).child(index as u64);
            output.modulators.push(chip);
            let interaction = self.interact(id, chip);
            if interaction.clicked {
                output.actions.push(ChainAction::SelectModulator(index));
            }
            let selected = view.selected_modulator == Some(index);
            self.panel(chip, Material::Raised);
            if selected || interaction.hovered {
                self.scene().push(Command::Outline {
                    rect: chip,
                    radius: 4.0,
                    width: if selected { 2.0 } else { 1.0 },
                    color: if selected {
                        view.color
                    } else {
                        p.border_subtle
                    },
                });
            }
            let inner = inset(chip, SPACE_2, 6.0);
            let (glyph, text) = split_left(inner, 44.0);
            let stroke = if selected {
                view.color
            } else {
                p.text_secondary
            };
            shape_glyph(self, inset(glyph, 2.0, 8.0), modulator.shape, stroke);
            let (name_row, detail_row) = split_top(inset(text, SPACE_2, 2.0), TEXT_12.line_height);
            self.label(
                name_row,
                &modulator.name,
                TEXT_12.medium(),
                p.text_primary,
                Align::Start,
            );
            let detail = format!("{} \u{2192} {}", modulator.detail, modulator.targets.len());
            self.label(
                detail_row,
                &detail,
                TEXT_11.mono(),
                p.text_secondary,
                Align::Start,
            );
        }
    }
}

pub(crate) fn shape_glyph(ui: &mut Ui, rect: Rect, shape: ModulatorShape, color: Color) {
    let samples = 24;
    let points: Vec<Point> = (0..=samples)
        .map(|step| {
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
            Point::new(rect.x + t * rect.width, rect.y + level * rect.height)
        })
        .collect();
    let scene = ui.scene();
    for pair in points.windows(2) {
        scene.push(Command::Line {
            from: pair[0],
            to: pair[1],
            width: 1.5,
            color,
        });
    }
}

pub(crate) fn thread(ui: &mut Ui, from: Point, to: Point, color: Color) {
    let lift = ((from.y - to.y) * 0.5).max(24.0);
    let (c1, c2) = (
        Point::new(from.x, from.y - lift),
        Point::new(to.x, to.y + lift),
    );
    let points: Vec<RibbonPoint> = (0..=32)
        .map(|step| {
            let t = step as f32 / 32.0;
            let u = 1.0 - t;
            let x = u * u * u * from.x
                + 3.0 * u * u * t * c1.x
                + 3.0 * u * t * t * c2.x
                + t * t * t * to.x;
            let y = u * u * u * from.y
                + 3.0 * u * u * t * c1.y
                + 3.0 * u * t * t * c2.y
                + t * t * t * to.y;
            RibbonPoint {
                at: Point::new(x, y),
                width: 1.5,
            }
        })
        .collect();
    let scene = ui.scene();
    scene.push(Command::Ribbon {
        points,
        color: color.with_alpha(0.55),
    });
    for (center, radius) in [(from, 3.0), (to, 2.5)] {
        scene.push(Command::Circle {
            center,
            radius,
            color,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ACCENT_SELECTION;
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
    fn data_chain_v2_assign_mode_and_escape_cancel() {
        let mut ui = Ui::new(TextSystem::bundled());
        let owner = ChainOwner::Track(1);
        let mods = vec![ModSourceSlot {
            key: ModSourceKey(11),
            name: "LFO 1".to_owned(),
            detail: "1/4".to_owned(),
            shape: ModulatorShape::Sine,
            color: Color::rgb(0x1B, 0x7A, 0x78),
            scope: ModScope::Global,
            rate: ModRate::AudioRate,
            aggregation: VoiceAggregation::MeanContributing,
            enabled: true,
            live_output: Some(0.6),
            telemetry_slot: Some(TelemetrySlot(11)),
            routes: vec![ModRouteRef {
                route: ModRouteKey(100),
                target: ParamKeyView(1),
                depth: 0.25,
                bipolar: false,
                enabled: true,
            }],
        }];
        let devices = vec![DataDevicePanel {
            key: DeviceKey(1),
            name: "Filter".to_owned(),
            kind: "Module".to_owned(),
            enabled: true,
            columns: 2,
            params: vec![DataParamSlot {
                key: ParamKeyView(1),
                label: "Cutoff".to_owned(),
                base: 0.5,
                default: 0.5,
                bipolar: false,
                display: "1.0 kHz".to_owned(),
                routes: vec![ModRingView::new(
                    ModRouteKey(100),
                    ModSourceKey(11),
                    Color::rgb(0x1B, 0x7A, 0x78),
                    0.25,
                )],
                live_effective: Some(0.62),
                telemetry_slot: Some(TelemetrySlot(101)),
                latch: AutoLatch::None,
            }],
        }];
        let view = DataDeviceChainView {
            owner: &owner,
            track_name: "Lead",
            color: ACCENT_SELECTION,
            epoch: 1,
            devices: &devices,
            modulators: &mods,
        };
        let mut state = DataChainState::default();
        let area = Rect::new(0.0, 0.0, 900.0, 360.0);

        ui.begin_frame(900, 360, 0.0, &[]);
        let first = ui.device_chain_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(first.modulator_rects.len(), 1);
        assert_eq!(first.param_rects.len(), 1);

        let chip = first.modulator_rects[0].1;
        let assign_btn = Point::new(chip.right() - 15.0, chip.y + 15.0);
        ui.begin_frame(
            900,
            360,
            0.1,
            &[
                Event::PointerMoved(assign_btn),
                Event::PointerPressed {
                    at: assign_btn,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: assign_btn },
            ],
        );
        let armed = ui.device_chain_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(state.assign_mode.armed_source(), Some(ModSourceKey(11)));
        assert!(armed
            .actions
            .contains(&DataChainAction::Mod(ModAction::ToggleAssign {
                source: ModSourceKey(11)
            })));

        ui.begin_frame(
            900,
            360,
            0.2,
            &[Event::Key {
                key: Key::Escape,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            }],
        );
        let cancelled = ui.device_chain_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(state.assign_mode, ModAssignMode::Inactive);
        assert!(cancelled
            .actions
            .contains(&DataChainAction::Mod(ModAction::CancelAssign)));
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
    fn device_chain_legacy_uses_night_theme_and_v2_scrolls_overflowing_devices() {
        let mut ui = Ui::new(TextSystem::bundled());
        ui.set_theme(crate::theme::Theme::from_preset(
            crate::theme::ThemePreset::Night,
        ));
        let night = ui.theme().palette;
        let legacy = DeviceChainView {
            track: "Lead".into(),
            color: night.accent_selection,
            component: None,
            devices: vec![DeviceView {
                name: "EQ".into(),
                kind: "Module".into(),
                enabled: true,
                columns: 2,
                params: Vec::new(),
            }],
            channel: ChannelView {
                pan: ParamView {
                    label: "Pan".into(),
                    value: 0.5,
                    default: 0.5,
                    bipolar: true,
                    modulation: None,
                    display: "C".into(),
                },
                volume: 0.7,
                volume_default: 0.7,
                volume_display: "0.0 dB".into(),
                meter_db: [-12.0, -12.0],
            },
            modulators: vec![ModulatorView {
                name: "LFO".into(),
                detail: "1 Hz".into(),
                shape: ModulatorShape::Sine,
                targets: Vec::new(),
            }],
            selected_modulator: None,
        };
        ui.begin_frame(900, 360, 0.0, &[]);
        ui.device_chain(Rect::new(0.0, 0.0, 900.0, 360.0), &legacy);
        let scene = ui.end_frame();
        assert!(scene.commands().iter().any(|cmd| matches!(
            cmd,
            Command::Rect { color, .. } if *color == night.surface_raised
        )));
        assert!(!scene.commands().iter().any(|cmd| matches!(
            cmd,
            Command::Rect { color, .. } if *color == crate::theme::SURFACE_RAISED
        )));

        // Verify device_chain_v2 clips and scrolls when devices exceed viewport width.
        let owner = ChainOwner::Track(1);
        let devices: Vec<DataDevicePanel> = (1..=6)
            .map(|i| DataDevicePanel {
                key: DeviceKey(i),
                name: format!("Device {i}"),
                kind: "Module".into(),
                enabled: true,
                columns: 3,
                params: Vec::new(),
            })
            .collect();
        let v2_view = DataDeviceChainView {
            owner: &owner,
            track_name: "Lead",
            color: night.accent_selection,
            epoch: 1,
            devices: &devices,
            modulators: &[],
        };
        let mut state = DataChainState::default();
        let area = Rect::new(0.0, 0.0, 420.0, 320.0);
        ui.begin_frame(
            420,
            320,
            0.1,
            &[Event::Wheel {
                at: Point::new(200.0, 120.0),
                dx: 0.0,
                dy: -3.0,
                modifiers: Modifiers::default(),
            }],
        );
        ui.device_chain_v2(area, &v2_view, &mut state);
        let v2_scene = ui.end_frame();
        assert!(
            state.scroll_x.offset > 0.0,
            "expected horizontal scroll offset > 0"
        );
        assert!(v2_scene
            .commands()
            .iter()
            .any(|cmd| matches!(cmd, Command::PushClip(_))));

        // Zero missing glyphs in modulator details under bundled Geist.
        let mut text = TextSystem::bundled();
        for sample in ["V\u{00B7}AR 1/4 \u{2192}2", "G 1 Hz \u{2192} 1", "+3"] {
            for style in [TEXT_10.mono(), TEXT_11.mono()] {
                assert_eq!(text.layout(sample, style, None).missing_glyphs(), 0);
            }
        }
    }
}
