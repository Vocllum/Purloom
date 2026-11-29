use purloom_gfx::{Color, Command, Point, Rect};

use super::device_chain::{DeviceKey, ModAction, ParamKeyView};
use super::devices::{CompileStateView, LatencyView};
use super::graph_move::{
    limit_pan, movable, pan_range, room, sanitize_position, stored, Carry, GraphCamera, GraphLod,
    MarqueeRect, MultiCarry, MultiCarryEntry,
};
use super::grip::{grip_steps, Held};
use super::touch::{Pad, Stroke};
use super::{ControlPhase, ControlView};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    RADIUS_CONTROL, RADIUS_MARK, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11,
    TEXT_12, TEXT_13,
};
use crate::{
    Align, Button, ButtonKind, CursorIcon, Key, Knob, MenuItem, MenuState, Slider, Ui, WidgetId,
};

const GRAPH: WidgetId = WidgetId::new("graph");
const CANVAS: WidgetId = GRAPH.child(1);
const ADD: WidgetId = GRAPH.child(2);
const ADD_MENU: WidgetId = GRAPH.child(3);
const REMOVE: WidgetId = GRAPH.child(4);
const DISCONNECT: WidgetId = GRAPH.child(5);
const AMOUNT: WidgetId = GRAPH.child(6);
const KNOB: u64 = 1_000;
const EXPOSE: u64 = 2_000;
const PICK: u64 = 3_000;
const USE: u64 = 5_000;
const ASSET_MENU: WidgetId = GRAPH.child(7);
const RESET: WidgetId = GRAPH.child(8);
const CLEAR: u64 = 4_000;
const SAMPLE_ROW: f32 = 54.0;

const GRAPH2: WidgetId = WidgetId::new("graph-v2");
const CANVAS2: WidgetId = GRAPH2.child(1);
const CRUMB_BASE: u64 = 100;
const FIT_BTN2: WidgetId = GRAPH2.child(2);
const SWAP_BTN2: WidgetId = GRAPH2.child(3);
const WIRE_DEPTH_DRAG_PIXELS: f32 = 140.0;

pub(super) const NODE_WIDTH: f32 = 150.0;
const HEADER: f32 = 22.0;
const PORT_ROW: f32 = 16.0;
const PORT_RADIUS: f32 = 4.0;
const PORT_REACH: f32 = 9.0;
pub(super) const PAD: f32 = 16.0;
const COLUMN_GAP: f32 = 56.0;
const ROW_GAP: f32 = 18.0;
const INSPECTOR_WIDTH: f32 = 272.0;
const KNOB_WIDTH: f32 = 84.0;
const KNOB_HEIGHT: f32 = 100.0;
const WIRE_STEPS: usize = 20;
const WIRE_REACH: f64 = 6.0;
const BUTTON: f32 = 28.0;
const TOOLBAR2: f32 = 28.0;
pub(super) const PAN_LIMIT: f32 = 20_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Signal {
    Audio,
    Control,
    Event,
}

impl Signal {
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Audio => "~",
            Self::Control => "C",
            Self::Event => "E",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Module,
    Suite,
    Source,
    Sink,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PortView {
    pub label: String,
    pub signal: Signal,
    pub connected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeView {
    pub name: String,
    pub detail: String,
    pub kind: NodeKind,
    pub column: usize,
    pub inputs: Vec<PortView>,
    pub outputs: Vec<PortView>,
    pub selected: bool,
    pub enabled: bool,
    pub position: Option<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireView {
    pub from: (usize, usize),
    pub to: (usize, usize),
    pub amount: f32,
    pub selected: bool,
    pub signal: Signal,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InspectorControl {
    pub control: ControlView,
    pub on_panel: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WireInspect {
    pub from: String,
    pub to: String,
    pub amount: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SampleSlot {
    pub label: String,
    pub file: Option<String>,
    pub missing: bool,
    pub identity: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inspector {
    pub title: String,
    pub samples: Vec<SampleSlot>,
    pub controls: Vec<InspectorControl>,
    pub wire: Option<WireInspect>,
    pub can_remove: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphView<'a> {
    pub nodes: &'a [NodeView],
    pub wires: &'a [WireView],
    pub inspector: &'a Inspector,
    pub catalogue: &'a [MenuItem],
    pub assets: &'a [MenuItem],
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GraphAction {
    Select(Option<usize>),
    SelectWire(usize),
    Connect {
        from: (usize, usize),
        to: (usize, usize),
        epoch: u64,
    },
    Move {
        node: usize,
        from: Option<Point>,
        to: Point,
        epoch: u64,
    },
    ResetPosition {
        node: usize,
        epoch: u64,
    },
    Disconnect,
    Remove,
    Add(usize),
    Amount {
        phase: ControlPhase,
        value: f32,
    },
    Param {
        control: usize,
        phase: ControlPhase,
        value: f32,
    },
    Expose(usize),
    PickSample(usize),
    UseAsset {
        slot: usize,
        asset: usize,
    },
    ClearSample(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WireKey(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PortRef {
    pub node: NodeKey,
    pub port: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PortDir {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RateView {
    #[default]
    ControlBlock,
    AudioRate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConversionBadge {
    AudioRateMod,
    SampleAndHold,
}

impl ConversionBadge {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AudioRateMod => "AR",
            Self::SampleAndHold => "S&H",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphNodeKind {
    Module,
    Suite,
    Rack,
    Source,
    Sink,
    Sum,
    Split,
    FeedbackDelay,
}

impl GraphNodeKind {
    /// Only nested containers (`Suite`, `Rack`) enter a nested graph on double-click.
    pub const fn is_nestable(self) -> bool {
        matches!(self, Self::Suite | Self::Rack)
    }

    pub const fn is_movable(self) -> bool {
        !matches!(self, Self::Source | Self::Sink)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteCrumb {
    pub device: DeviceKey,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PortView2 {
    pub port: u32,
    pub label: String,
    pub dir: PortDir,
    pub signal: Signal,
    pub rate: RateView,
    pub poly: bool,
    pub connected_count: u16,
    /// `Some(1)` for single-source audio inputs that trigger `N1` Auto-Sum on fan-in.
    pub max_inputs: Option<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeView2 {
    pub key: NodeKey,
    pub name: String,
    pub detail: String,
    pub kind: GraphNodeKind,
    pub column: usize,
    pub inputs: Vec<PortView2>,
    pub outputs: Vec<PortView2>,
    pub selected: bool,
    pub enabled: bool,
    pub position: Option<Point>,
    pub audio_rate: bool,
    pub sample_and_hold: bool,
    pub latency: Option<LatencyView>,
    /// True on explicit `FeedbackDelay` cycle-cut nodes (`⟲` badge per D6 / M2 §2.4).
    pub cycle_cut: bool,
    pub cycle_cut_samples: Option<u32>,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireView2 {
    pub key: WireKey,
    pub from: PortRef,
    pub to: PortRef,
    pub signal: Signal,
    pub rate: RateView,
    pub amount: f32,
    pub bipolar: bool,
    pub selected: bool,
    pub conversion: Option<ConversionBadge>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphCompileSummaryView {
    pub state: CompileStateView,
    pub editing_rev: u64,
    pub playing_rev: u64,
    pub total_latency_frames: u32,
    pub sample_rate: u32,
    pub diagnostics: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoInsertKind {
    Sum,
    Split,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortCompat {
    Ok,
    /// Dropping a second wire onto an occupied single-input port previews & inserts a visible `Sum` node (`N1`).
    OkInsertSum {
        target_node: NodeKey,
        target_port: u32,
        existing_wires: usize,
    },
    /// Dropping a branch with split requested onto an occupied output previews & inserts a visible `Split` node (`N1`).
    OkInsertSplit {
        source_node: NodeKey,
        source_port: u32,
        existing_wires: usize,
    },
    OkConvert(ConversionBadge),
    Rejected(&'static str),
}

impl PortCompat {
    #[allow(dead_code)]
    pub const fn is_allowed(self) -> bool {
        !matches!(self, Self::Rejected(_))
    }
}

/// Inline ghost preview rendered on the canvas when a wire drop triggers `N1` Auto-Sum / Auto-Split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoInsertPreview {
    pub kind: AutoInsertKind,
    pub from: PortRef,
    pub to: PortRef,
    pub ghost_world_pos: Point,
    pub label: &'static str,
}

/// Single node movement record emitted inside `GraphAction2::MoveNodes`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeMove {
    pub node: NodeKey,
    pub from: Option<Point>,
    pub to: Point,
}

/// Evaluates signal-domain compatibility and `N1` inline Auto-Sum / Auto-Split insertion rules.
pub fn evaluate_port_compat(
    nodes: &[NodeView2],
    wires: &[WireView2],
    from: PortRef,
    to: PortRef,
    request_split: bool,
) -> PortCompat {
    let Some(from_node) = nodes.iter().find(|n| n.key == from.node) else {
        return PortCompat::Rejected("Missing source node");
    };
    let Some(to_node) = nodes.iter().find(|n| n.key == to.node) else {
        return PortCompat::Rejected("Missing target node");
    };
    let Some(from_port) = from_node.outputs.iter().find(|p| p.port == from.port) else {
        return PortCompat::Rejected("Missing output port");
    };
    let Some(to_port) = to_node.inputs.iter().find(|p| p.port == to.port) else {
        return PortCompat::Rejected("Missing input port");
    };

    if from.node == to.node && !to_node.cycle_cut && to_node.kind != GraphNodeKind::FeedbackDelay {
        return PortCompat::Rejected("Self-loop requires a cycle-cut FeedbackDelay node");
    }
    if wires.iter().any(|w| w.from == from && w.to == to) {
        return PortCompat::Rejected("Ports are already connected");
    }

    let wire_in_count = wires.iter().filter(|w| w.to == to).count();
    let existing_in = wire_in_count.max(usize::from(to_port.connected_count));
    let wire_out_count = wires.iter().filter(|w| w.from == from).count();
    let existing_out = wire_out_count.max(usize::from(from_port.connected_count));

    match (from_port.signal, to_port.signal) {
        (Signal::Audio, Signal::Audio) => {
            let max_in = usize::from(to_port.max_inputs.unwrap_or(1));
            if to_node.kind != GraphNodeKind::Sum && max_in > 0 && existing_in >= max_in {
                PortCompat::OkInsertSum {
                    target_node: to.node,
                    target_port: to.port,
                    existing_wires: existing_in,
                }
            } else if request_split && from_node.kind != GraphNodeKind::Split && existing_out >= 1 {
                PortCompat::OkInsertSplit {
                    source_node: from.node,
                    source_port: from.port,
                    existing_wires: existing_out,
                }
            } else {
                PortCompat::Ok
            }
        }
        (Signal::Audio, Signal::Control) => PortCompat::OkConvert(ConversionBadge::AudioRateMod),
        (Signal::Control, Signal::Control) => {
            if from_port.rate == RateView::AudioRate && to_port.rate == RateView::ControlBlock {
                PortCompat::OkConvert(ConversionBadge::SampleAndHold)
            } else if to_port.max_inputs == Some(1)
                && to_node.kind != GraphNodeKind::Sum
                && existing_in >= 1
            {
                PortCompat::OkInsertSum {
                    target_node: to.node,
                    target_port: to.port,
                    existing_wires: existing_in,
                }
            } else if request_split && from_node.kind != GraphNodeKind::Split && existing_out >= 1 {
                PortCompat::OkInsertSplit {
                    source_node: from.node,
                    source_port: from.port,
                    existing_wires: existing_out,
                }
            } else {
                PortCompat::Ok
            }
        }
        (Signal::Event, Signal::Event) => {
            if request_split && from_node.kind != GraphNodeKind::Split && existing_out >= 1 {
                PortCompat::OkInsertSplit {
                    source_node: from.node,
                    source_port: from.port,
                    existing_wires: existing_out,
                }
            } else {
                PortCompat::Ok
            }
        }
        _ => PortCompat::Rejected("Incompatible signal domain"),
    }
}

/// Builds an inline ghost node preview when `compat` triggers `N1` Auto-Sum or Auto-Split.
pub fn auto_insert_preview(
    from_world: Point,
    to_world: Point,
    from: PortRef,
    to: PortRef,
    compat: PortCompat,
) -> Option<AutoInsertPreview> {
    match compat {
        PortCompat::OkInsertSum { .. } => Some(AutoInsertPreview {
            kind: AutoInsertKind::Sum,
            from,
            to,
            ghost_world_pos: Point::new(
                from_world.x + (to_world.x - from_world.x) * 0.65,
                from_world.y + (to_world.y - from_world.y) * 0.65,
            ),
            label: "Will insert Sum",
        }),
        PortCompat::OkInsertSplit { .. } => Some(AutoInsertPreview {
            kind: AutoInsertKind::Split,
            from,
            to,
            ghost_world_pos: Point::new(
                from_world.x + (to_world.x - from_world.x) * 0.35,
                from_world.y + (to_world.y - from_world.y) * 0.35,
            ),
            label: "Will insert Split",
        }),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphView2<'a> {
    pub epoch: u64,
    pub device: DeviceKey,
    pub suite_path: &'a [NodeKey],
    pub crumbs: &'a [SuiteCrumb],
    pub nodes: &'a [NodeView2],
    pub wires: &'a [WireView2],
    pub summary: Option<&'a GraphCompileSummaryView>,
}

/// Key-based, epoch-fenced actions emitted by `Ui::graph_editor_v2`.
#[derive(Clone, Debug, PartialEq)]
pub enum GraphAction2 {
    SelectNodes {
        nodes: Vec<NodeKey>,
        additive: bool,
        epoch: u64,
    },
    SelectWire {
        wire: WireKey,
        epoch: u64,
    },
    Connect {
        from: PortRef,
        to: PortRef,
        epoch: u64,
    },
    /// Emitted when dropping a wire triggers `N1` Auto-Sum or Auto-Split insertion (commits as 1 batch).
    ConnectAutoInsert {
        kind: AutoInsertKind,
        from: PortRef,
        to: PortRef,
        ghost_pos: Point,
        epoch: u64,
    },
    MoveNodes {
        moves: Vec<NodeMove>,
        epoch: u64,
    },
    ResetPositions {
        nodes: Vec<NodeKey>,
        epoch: u64,
    },
    SetWireDepth {
        wire: WireKey,
        phase: ControlPhase,
        amount: f32,
        epoch: u64,
    },
    ToggleWireBipolar {
        wire: WireKey,
        epoch: u64,
    },
    Disconnect {
        wire: WireKey,
        epoch: u64,
    },
    RemoveNodes {
        nodes: Vec<NodeKey>,
        epoch: u64,
    },
    /// Double-clicking a `Suite` or `Rack` node steps inside (`PageCrumb::DeviceGraph`).
    EnterNestedGraph {
        device: DeviceKey,
        node: NodeKey,
        suite_path: Vec<NodeKey>,
        epoch: u64,
    },
    NavigateCrumb(usize),
    ApplySwapRevision {
        target_rev: u64,
        epoch: u64,
    },
    Param {
        node: NodeKey,
        param: ParamKeyView,
        phase: ControlPhase,
        value: f32,
        epoch: u64,
    },
    ExposeParam {
        node: NodeKey,
        param: ParamKeyView,
        epoch: u64,
    },
    RestoreAutomation {
        node: NodeKey,
        param: ParamKeyView,
        epoch: u64,
    },
    Mod(ModAction),
}

#[derive(Clone, Debug, PartialEq)]
enum Grab2 {
    Pan {
        last: Point,
    },
    Marquee(MarqueeRect),
    MoveNodes(MultiCarry),
    Wire {
        from: PortRef,
        hover: Option<(PortRef, PortCompat)>,
    },
    WireDepth {
        wire: WireKey,
        start_amount: f32,
        last_amount: f32,
        bipolar: bool,
        anchor_y: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PortHit2 {
    port_ref: PortRef,
    dir: PortDir,
    center: Point,
    world_center: Point,
}

#[derive(Clone, Debug, PartialEq)]
struct WireHit2 {
    key: WireKey,
    line: Vec<Point>,
    pill: Option<Rect>,
    amount: f32,
    bipolar: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphGeometry2 {
    pub toolbar: Rect,
    pub canvas: Rect,
    pub nodes: Vec<(NodeKey, Rect)>,
    pub ports: Vec<(PortRef, PortDir, Point)>,
    pub wire_pills: Vec<(WireKey, Rect)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphOutput2 {
    pub actions: Vec<GraphAction2>,
    pub geometry: GraphGeometry2,
    pub auto_insert_preview: Option<AutoInsertPreview>,
    pub marquee: Option<Rect>,
}

/// Interactive state for `Ui::graph_editor_v2`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphState2 {
    pad: Pad,
    pub camera: GraphCamera,
    grab: Option<Grab2>,
    rubber: Option<Point>,
    nodes: Vec<(NodeKey, Rect)>,
    ports: Vec<PortHit2>,
    wires: Vec<WireHit2>,
    epoch: u64,
    discard: bool,
    lifted: Vec<(NodeKey, Point)>,
    landed: Vec<(NodeKey, Point)>,
    active_preview: Option<AutoInsertPreview>,
}

impl GraphState2 {
    pub fn release(&mut self) {
        self.grab = None;
        self.rubber = None;
        self.discard = false;
        self.lifted.clear();
        self.landed.clear();
        self.active_preview = None;
    }

    pub fn holding(&self) -> bool {
        self.grab.is_some()
    }

    pub fn wiring(&self) -> bool {
        matches!(self.grab, Some(Grab2::Wire { .. }))
    }

    pub fn moving(&self) -> bool {
        matches!(self.grab, Some(Grab2::MoveNodes(_)))
    }

    pub fn marquee_rect(&self) -> Option<Rect> {
        match self.grab {
            Some(Grab2::Marquee(m)) => Some(m.normalized()),
            _ => None,
        }
    }

    pub fn auto_insert_preview(&self) -> Option<AutoInsertPreview> {
        self.active_preview
    }

    pub fn lifted_positions(&self) -> &[(NodeKey, Point)] {
        &self.lifted
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Port(usize, usize),
    Canvas,
    Node(Carry),
}

struct Surface<'a> {
    canvas: Rect,
    nodes: &'a [NodeView],
    places: &'a [Point],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PortHit {
    node: usize,
    port: usize,
    output: bool,
    center: Point,
}

#[derive(Clone, Debug, PartialEq)]
struct WireHit {
    wire: usize,
    line: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphState {
    pad: Pad,
    pub pan: Point,
    zoom: f32,
    grab: Option<Grab>,
    nodes: Vec<(usize, Rect)>,
    ports: Vec<PortHit>,
    wires: Vec<WireHit>,
    rubber: Option<Point>,
    last: Option<Point>,
    add: MenuState,
    assets: MenuState,
    asset_slot: usize,
    asset_identity: u64,
    grip: Option<Held<usize>>,
    amount_grip: Option<Held<()>>,
    epoch: u64,
    discard: bool,
    lifted: Option<(usize, Point)>,
    landed: Option<(usize, Point)>,
}

impl Default for GraphState {
    fn default() -> Self {
        Self {
            pad: Pad::default(),
            pan: Point::default(),
            zoom: 1.0,
            grab: None,
            nodes: Vec::new(),
            ports: Vec::new(),
            wires: Vec::new(),
            rubber: None,
            last: None,
            add: MenuState::default(),
            assets: MenuState::default(),
            asset_slot: 0,
            asset_identity: 0,
            grip: None,
            amount_grip: None,
            epoch: 0,
            discard: false,
            lifted: None,
            landed: None,
        }
    }
}

impl GraphState {
    pub fn zoom(&self) -> f32 {
        GraphCamera::clamped_zoom(self.zoom)
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = GraphCamera::clamped_zoom(zoom);
    }

    pub fn camera(&self) -> GraphCamera {
        GraphCamera::new(self.pan, self.zoom)
    }

    pub fn zoom_at(&mut self, canvas: Rect, anchor_screen: Point, factor: f32) {
        let mut cam = self.camera();
        cam.zoom_at(canvas, anchor_screen, factor);
        self.pan = cam.pan;
        self.zoom = cam.zoom;
    }

    pub fn release(&mut self) {
        self.grab = None;
        self.rubber = None;
        self.last = None;
        self.grip = None;
        self.amount_grip = None;
        self.discard = false;
        self.asset_identity = 0;
        self.lifted = None;
        self.landed = None;
    }

    pub fn close_menus(&mut self, ui: &mut Ui) {
        self.add = MenuState::default();
        self.assets = MenuState::default();
        ui.menu(ADD_MENU, &[], &mut self.add);
        ui.menu(ASSET_MENU, &[], &mut self.assets);
    }

    pub fn holding(&self) -> bool {
        self.grab.is_some() || self.grip.is_some() || self.amount_grip.is_some()
    }

    pub fn wiring(&self) -> bool {
        matches!(self.grab, Some(Grab::Port(..)))
    }

    pub fn moving(&self) -> bool {
        matches!(self.grab, Some(Grab::Node(_)))
    }

    pub fn preview(&self) -> Option<(usize, Point)> {
        self.lifted
    }
}

fn signal_color(ui: &Ui, signal: Signal, audio_rate_mod: bool) -> Color {
    let palette = ui.theme().palette;
    if audio_rate_mod {
        return palette.signal_audio_rate_mod;
    }
    match signal {
        Signal::Audio => palette.signal_audio,
        Signal::Control => palette.signal_control,
        Signal::Event => palette.signal_event,
    }
}

fn kind_color(ui: &Ui, kind: NodeKind) -> Color {
    let palette = ui.theme().palette;
    match kind {
        NodeKind::Module => palette.accent_selection,
        NodeKind::Suite => palette.signal_event,
        NodeKind::Source | NodeKind::Sink => palette.border_strong,
    }
}

fn kind_color_v2(ui: &Ui, kind: GraphNodeKind) -> Color {
    let palette = ui.theme().palette;
    match kind {
        GraphNodeKind::Module => palette.accent_selection,
        GraphNodeKind::Suite | GraphNodeKind::Rack => palette.signal_event,
        GraphNodeKind::Sum | GraphNodeKind::Split => palette.signal_audio,
        GraphNodeKind::FeedbackDelay => palette.state_warn,
        GraphNodeKind::Source | GraphNodeKind::Sink => palette.border_strong,
    }
}

fn node_height(node: &NodeView) -> f32 {
    let rows = node.inputs.len().max(node.outputs.len()).max(1);
    HEADER + rows as f32 * PORT_ROW + 8.0
}

fn node_height_v2(node: &NodeView2) -> f32 {
    let rows = node.inputs.len().max(node.outputs.len()).max(1);
    let badge_row = if has_node_badges(node) { 16.0 } else { 0.0 };
    HEADER + rows as f32 * PORT_ROW + badge_row + 8.0
}

fn has_node_badges(node: &NodeView2) -> bool {
    node.audio_rate
        || node.sample_and_hold
        || node.cycle_cut
        || node.diagnostic.is_some()
        || node.latency.as_ref().is_some_and(LatencyView::is_nonzero)
}

fn arrange(nodes: &[NodeView]) -> Vec<Point> {
    let mut heights: Vec<f32> = Vec::new();
    let mut places = Vec::with_capacity(nodes.len());
    for node in nodes {
        if heights.len() <= node.column {
            heights.resize(node.column + 1, 0.0);
        }
        let automatic = Point::new(
            node.column as f32 * (NODE_WIDTH + COLUMN_GAP),
            heights[node.column],
        );
        heights[node.column] += node_height(node) + ROW_GAP;
        places.push(stored(node).unwrap_or(automatic));
    }
    places
}

fn arrange_v2(nodes: &[NodeView2]) -> Vec<Point> {
    let mut heights: Vec<f32> = Vec::new();
    let mut places = Vec::with_capacity(nodes.len());
    for node in nodes {
        if heights.len() <= node.column {
            heights.resize(node.column + 1, 0.0);
        }
        let automatic = Point::new(
            node.column as f32 * (NODE_WIDTH + COLUMN_GAP),
            heights[node.column],
        );
        heights[node.column] += node_height_v2(node) + ROW_GAP;
        let persisted = node
            .position
            .filter(|_| node.kind.is_movable())
            .and_then(sanitize_position);
        places.push(persisted.unwrap_or(automatic));
    }
    places
}

fn node_rect(origin: Point, nodes: &[NodeView], places: &[Point], index: usize) -> Rect {
    Rect::new(
        origin.x + places[index].x,
        origin.y + places[index].y,
        NODE_WIDTH,
        node_height(&nodes[index]),
    )
}

fn node_world_rect_v2(nodes: &[NodeView2], places: &[Point], index: usize) -> Rect {
    Rect::new(
        places[index].x,
        places[index].y,
        NODE_WIDTH,
        node_height_v2(&nodes[index]),
    )
}

fn port_center(rect: Rect, row: usize, output: bool) -> Point {
    let y = rect.y + HEADER + row as f32 * PORT_ROW + PORT_ROW / 2.0 + 2.0;
    let x = if output { rect.right() } else { rect.x };
    Point::new(x, y)
}

fn port_center_scaled(rect: Rect, row: usize, output: bool, zoom: f32) -> Point {
    let y = rect.y + (HEADER + row as f32 * PORT_ROW + PORT_ROW / 2.0 + 2.0) * zoom;
    let x = if output { rect.right() } else { rect.x };
    Point::new(x, y)
}

fn bezier(from: Point, to: Point) -> Vec<Point> {
    let reach = ((to.x - from.x).abs() / 2.0).max(40.0);
    let (c1, c2) = (
        Point::new(from.x + reach, from.y),
        Point::new(to.x - reach, to.y),
    );
    (0..=WIRE_STEPS)
        .map(|step| {
            let t = step as f32 / WIRE_STEPS as f32;
            let u = 1.0 - t;
            let weight = |a: f32, b: f32, c: f32, d: f32| {
                u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
            };
            Point::new(
                weight(from.x, c1.x, c2.x, to.x),
                weight(from.y, c1.y, c2.y, to.y),
            )
        })
        .collect()
}

const MAX_POLYLINE_DASH_ITERS: usize = 2048;

fn clip_segment_to_rect(a: Point, b: Point, bounds: Rect) -> Option<(Point, Point, f64)> {
    if !a.x.is_finite()
        || !a.y.is_finite()
        || !b.x.is_finite()
        || !b.y.is_finite()
        || !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.width <= 0.0
        || bounds.height <= 0.0
    {
        return None;
    }
    let (x0, y0) = (f64::from(a.x), f64::from(a.y));
    let (x1, y1) = (f64::from(b.x), f64::from(b.y));
    let (dx, dy) = (x1 - x0, y1 - y0);
    let min_x = f64::from(bounds.x);
    let max_x = f64::from(bounds.right());
    let min_y = f64::from(bounds.y);
    let max_y = f64::from(bounds.bottom());
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let checks = [
        (-dx, x0 - min_x),
        (dx, max_x - x0),
        (-dy, y0 - min_y),
        (dy, max_y - y0),
    ];
    for (p, q) in checks {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    let ca = Point::new((x0 + t0 * dx) as f32, (y0 + t0 * dy) as f32);
    let cb = Point::new((x0 + t1 * dx) as f32, (y0 + t1 * dy) as f32);
    if !ca.x.is_finite() || !ca.y.is_finite() || !cb.x.is_finite() || !cb.y.is_finite() {
        return None;
    }
    Some((ca, cb, t0))
}

/// Emits a polyline as solid, dashed (`[7, 5]` for MIDI/Event), or dotted (`[2, 5]` for Modulation).
fn push_styled_polyline(
    ui: &mut Ui,
    line: &[Point],
    width: f32,
    color: Color,
    pattern: Option<(f32, f32)>,
    clip: Rect,
) {
    if !width.is_finite()
        || width <= 0.0
        || !clip.x.is_finite()
        || !clip.y.is_finite()
        || !clip.width.is_finite()
        || !clip.height.is_finite()
        || clip.width <= 0.0
        || clip.height <= 0.0
    {
        return;
    }
    let pad = width + 2.0;
    let clip_padded = Rect::new(
        clip.x - pad,
        clip.y - pad,
        clip.width + 2.0 * pad,
        clip.height + 2.0 * pad,
    );
    let scene = ui.scene();
    let Some((dash_len, gap_len)) = pattern else {
        for pair in line.windows(2) {
            if let Some((ca, cb, _)) = clip_segment_to_rect(pair[0], pair[1], clip_padded) {
                scene.push(Command::Line {
                    from: ca,
                    to: cb,
                    width,
                    color,
                });
            }
        }
        return;
    };
    if !dash_len.is_finite() || !gap_len.is_finite() || dash_len <= 0.0 {
        return;
    }
    let dash_len = f64::from(dash_len);
    let period = (dash_len + f64::from(gap_len.max(0.0))).max(1.0);
    let mut dist = 0.0_f64;
    let mut iters = 0_usize;
    for pair in line.windows(2) {
        if iters >= MAX_POLYLINE_DASH_ITERS {
            break;
        }
        let (orig_a, orig_b) = (pair[0], pair[1]);
        if !orig_a.x.is_finite()
            || !orig_a.y.is_finite()
            || !orig_b.x.is_finite()
            || !orig_b.y.is_finite()
        {
            continue;
        }
        let full_len = (f64::from(orig_b.x) - f64::from(orig_a.x))
            .hypot(f64::from(orig_b.y) - f64::from(orig_a.y));
        if !full_len.is_finite() || full_len <= 1.0e-4 {
            continue;
        }
        if let Some((a, b, t0)) = clip_segment_to_rect(orig_a, orig_b, clip_padded) {
            let seg_len = (f64::from(b.x) - f64::from(a.x)).hypot(f64::from(b.y) - f64::from(a.y));
            if seg_len.is_finite() && seg_len > 1.0e-4 {
                let start_phase = (dist + t0 * full_len).rem_euclid(period);
                let mut cursor = 0.0_f64;
                while cursor < seg_len && iters < MAX_POLYLINE_DASH_ITERS {
                    let phase = (start_phase + cursor).rem_euclid(period);
                    let step = if phase < dash_len {
                        let remain_dash = dash_len - phase;
                        let step = remain_dash.min(seg_len - cursor);
                        let u0 = cursor / seg_len;
                        let u1 = (cursor + step) / seg_len;
                        let p0 = Point::new(
                            (f64::from(a.x) + (f64::from(b.x) - f64::from(a.x)) * u0) as f32,
                            (f64::from(a.y) + (f64::from(b.y) - f64::from(a.y)) * u0) as f32,
                        );
                        let p1 = Point::new(
                            (f64::from(a.x) + (f64::from(b.x) - f64::from(a.x)) * u1) as f32,
                            (f64::from(a.y) + (f64::from(b.y) - f64::from(a.y)) * u1) as f32,
                        );
                        scene.push(Command::Line {
                            from: p0,
                            to: p1,
                            width,
                            color,
                        });
                        step
                    } else {
                        let remain_gap = period - phase;
                        remain_gap.min(seg_len - cursor)
                    };
                    let next = cursor + step;
                    if !next.is_finite() || next <= cursor {
                        break;
                    }
                    cursor = next;
                    iters += 1;
                }
            }
        }
        dist = (dist + full_len).rem_euclid(period);
    }
}

fn wire_pattern(signal: Signal) -> Option<(f32, f32)> {
    match signal {
        Signal::Audio => None,
        Signal::Event => Some((7.0, 5.0)),
        Signal::Control => Some((2.5, 4.5)),
    }
}

fn distance(point: Point, a: Point, b: Point) -> f64 {
    let (px, py) = (f64::from(point.x), f64::from(point.y));
    let (ax, ay) = (f64::from(a.x), f64::from(a.y));
    let (bx, by) = (f64::from(b.x), f64::from(b.y));
    let (dx, dy) = (bx - ax, by - ay);
    let span = dx * dx + dy * dy;
    let t = if span > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - (ax + t * dx)).hypot(py - (ay + t * dy))
}

fn rotated_square_points(center: Point, radius: f32) -> Vec<Point> {
    vec![
        Point::new(center.x, center.y - radius),
        Point::new(center.x + radius, center.y),
        Point::new(center.x, center.y + radius),
        Point::new(center.x - radius, center.y),
    ]
}

fn format_wire_depth_pill(amount: f32, bipolar: bool, signal: Signal) -> String {
    let val = if amount.is_nan() {
        0.0
    } else if bipolar {
        amount.clamp(-1.0, 1.0)
    } else {
        amount.clamp(0.0, 1.0)
    };
    match signal {
        Signal::Control => {
            if bipolar {
                format!("\u{00B1}{:.0}%", val.abs() * 100.0)
            } else {
                format!("{:+.0}%", val * 100.0)
            }
        }
        Signal::Audio | Signal::Event => format!("{val:.2}"),
    }
}

fn clamp_wire_depth(amount: f32, bipolar: bool) -> f32 {
    if amount.is_nan() {
        0.0
    } else if bipolar {
        amount.clamp(-1.0, 1.0)
    } else {
        amount.clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphGeometry {
    pub canvas: Rect,
    pub inspector: Rect,
    pub nodes: Vec<Rect>,
}

pub fn graph_geometry(rect: Rect, nodes: &[NodeView], pan: Point) -> GraphGeometry {
    let rect = tidy(rect);
    let (inspector, canvas) = split_right(rect, INSPECTOR_WIDTH.min((rect.width / 2.0).floor()));
    let origin = Point::new(canvas.x + PAD + pan.x, canvas.y + PAD + pan.y);
    let places = arrange(nodes);
    GraphGeometry {
        canvas,
        inspector,
        nodes: (0..nodes.len())
            .map(|index| node_rect(origin, nodes, &places, index))
            .collect(),
    }
}

pub fn graph_port(node: Rect, row: usize, output: bool) -> Point {
    port_center(node, row, output)
}

/// Computes transformed screen-space geometry for `GraphView2` under `camera`.
#[allow(dead_code)]
pub fn graph_geometry_v2(rect: Rect, nodes: &[NodeView2], camera: GraphCamera) -> GraphGeometry2 {
    let rect = tidy(rect);
    let (toolbar, canvas) = split_top(rect, TOOLBAR2);
    let places = arrange_v2(nodes);
    let zoom = GraphCamera::clamped_zoom(camera.zoom);
    let mut node_rects = Vec::with_capacity(nodes.len());
    let mut ports = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let world_rect = node_world_rect_v2(nodes, &places, index);
        let screen_rect = camera.world_rect_to_screen(canvas, world_rect);
        node_rects.push((node.key, screen_rect));
        for (row, port) in node.inputs.iter().enumerate() {
            ports.push((
                PortRef {
                    node: node.key,
                    port: port.port,
                },
                PortDir::Input,
                port_center_scaled(screen_rect, row, false, zoom),
            ));
        }
        for (row, port) in node.outputs.iter().enumerate() {
            ports.push((
                PortRef {
                    node: node.key,
                    port: port.port,
                },
                PortDir::Output,
                port_center_scaled(screen_rect, row, true, zoom),
            ));
        }
    }
    GraphGeometry2 {
        toolbar,
        canvas,
        nodes: node_rects,
        ports,
        wire_pills: Vec::new(),
    }
}

impl Ui {
    pub fn graph_editor_v2(
        &mut self,
        rect: Rect,
        view: &GraphView2<'_>,
        state: &mut GraphState2,
    ) -> GraphOutput2 {
        let rect = tidy(rect);
        let (toolbar, canvas) = split_top(rect, TOOLBAR2);
        let mut actions = Vec::new();
        let empty_geom = GraphGeometry2 {
            toolbar,
            canvas,
            nodes: Vec::new(),
            ports: Vec::new(),
            wire_pills: Vec::new(),
        };
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return GraphOutput2 {
                actions,
                geometry: empty_geom,
                auto_insert_preview: None,
                marquee: None,
            };
        }

        let palette = self.theme().palette;

        self.graph_toolbar_v2(toolbar, canvas, view, state, &mut actions);

        self.scene().push(Command::Rect {
            rect: canvas,
            radius: RADIUS_CONTROL,
            color: palette.shell_inset,
        });

        let stale = state.epoch != view.epoch;
        if stale {
            state.grab = None;
            state.rubber = None;
            state.active_preview = None;
        }
        let strokes = state.pad.run(self, CANVAS2, canvas);
        let middle_hit = self.interact_button(CANVAS2, canvas, Button::Middle);
        let sequence = state.pad.origin().is_some();
        let dropped = stale || state.discard;
        state.discard = if stale {
            sequence
        } else {
            state.discard && sequence
        };

        state.camera.pan = GraphCamera::clamp_pan(state.camera.pan);
        state.camera.zoom = GraphCamera::clamped_zoom(state.camera.zoom);

        // Cursor-anchored Ctrl/Cmd+wheel zoom, or regular pan wheel.
        let wheel = state.pad.wheel();
        let mods = state.pad.modifiers();
        if wheel.x != 0.0 || wheel.y != 0.0 {
            if mods.primary() {
                let anchor = self.pointer().unwrap_or_else(|| canvas.center());
                state.camera.zoom_wheel(canvas, anchor, wheel.y);
            } else {
                state.camera.pan = GraphCamera::clamp_pan(Point::new(
                    state.camera.pan.x + wheel.x * crate::SCROLL_LINE_PIXELS,
                    state.camera.pan.y + wheel.y * crate::SCROLL_LINE_PIXELS,
                ));
            }
        }

        // Keyboard `F` frames all nodes (or selected nodes) cleanly inside the canvas.
        if state.pad.hovered()
            && self.events().iter().enumerate().any(|(idx, ev)| {
                self.keyboard_free_at(idx)
                    && matches!(
                        ev,
                        crate::Event::Key {
                            key: Key::F,
                            pressed: true,
                            repeat: false,
                            modifiers,
                        } if !modifiers.control
                            && !modifiers.meta
                            && !modifiers.alt
                            && !modifiers.shift
                    )
            })
        {
            self.frame_graph_nodes(canvas, view.nodes, &mut state.camera);
        }

        if middle_hit.active && (middle_hit.drag.x != 0.0 || middle_hit.drag.y != 0.0) {
            state.camera.pan = GraphCamera::clamp_pan(Point::new(
                state.camera.pan.x + middle_hit.drag.x,
                state.camera.pan.y + middle_hit.drag.y,
            ));
        }

        let mut places = arrange_v2(view.nodes);
        if !dropped {
            for stroke in strokes {
                self.graph_stroke_v2(stroke, canvas, view, &places, state, &mut actions);
            }
        }
        state.epoch = view.epoch;

        state.lifted = match &state.grab {
            Some(Grab2::MoveNodes(carry)) => carry
                .targets(canvas, state.camera)
                .into_iter()
                .map(|(k, _, _, pt)| (NodeKey(k), pt))
                .collect(),
            _ => std::mem::take(&mut state.landed),
        };
        for &(key, at) in &state.lifted {
            if let Some(index) = view.nodes.iter().position(|n| n.key == key) {
                places[index] = at;
            }
        }

        let zoom = GraphCamera::clamped_zoom(state.camera.zoom);
        let lod = state.camera.semantic_lod();
        self.push_clip(canvas);
        self.draw_dot_grid(canvas, state.camera);

        let mut drawn_nodes = Vec::with_capacity(view.nodes.len());
        let mut drawn_ports = Vec::new();
        let mut drawn_wires = Vec::new();
        let mut wire_pills = Vec::new();

        let world_rects: Vec<Rect> = (0..view.nodes.len())
            .map(|i| node_world_rect_v2(view.nodes, &places, i))
            .collect();
        let screen_rects: Vec<Rect> = world_rects
            .iter()
            .map(|r| state.camera.world_rect_to_screen(canvas, *r))
            .collect();

        let find_port_screen = |port_ref: PortRef, dir: PortDir| -> Option<(Point, Point)> {
            let idx = view.nodes.iter().position(|n| n.key == port_ref.node)?;
            let node = &view.nodes[idx];
            let list = match dir {
                PortDir::Input => &node.inputs,
                PortDir::Output => &node.outputs,
            };
            let row = list.iter().position(|p| p.port == port_ref.port)?;
            let output = dir == PortDir::Output;
            let screen = port_center_scaled(screen_rects[idx], row, output, zoom);
            let world = port_center(world_rects[idx], row, output);
            Some((screen, world))
        };

        for wire in view.wires {
            let (Some((from_s, _)), Some((to_s, _))) = (
                find_port_screen(wire.from, PortDir::Output),
                find_port_screen(wire.to, PortDir::Input),
            ) else {
                continue;
            };
            let line = bezier(from_s, to_s);
            let live_amount = match &state.grab {
                Some(Grab2::WireDepth {
                    wire: active_key,
                    last_amount,
                    ..
                }) if *active_key == wire.key => *last_amount,
                _ => wire.amount,
            };
            let pill = self.draw_wire_v2(&line, wire, live_amount, lod, zoom, canvas);
            if let Some(p) = pill {
                wire_pills.push((wire.key, p));
            }
            drawn_wires.push(WireHit2 {
                key: wire.key,
                line,
                pill,
                amount: live_amount,
                bipolar: wire.bipolar,
            });
        }

        // 4) Draw nodes (lifted nodes last so they float above peers).
        let order: Vec<usize> = (0..view.nodes.len())
            .filter(|i| !state.lifted.iter().any(|(k, _)| *k == view.nodes[*i].key))
            .chain(
                (0..view.nodes.len())
                    .filter(|i| state.lifted.iter().any(|(k, _)| *k == view.nodes[*i].key)),
            )
            .collect();

        for index in order {
            let node = &view.nodes[index];
            let srect = screen_rects[index];
            let wrect = world_rects[index];
            self.draw_node_v2(srect, node, lod, zoom);
            drawn_nodes.push((node.key, srect));
            if lod != GraphLod::ChipOnly {
                for (row, port) in node.inputs.iter().enumerate() {
                    let center = port_center_scaled(srect, row, false, zoom);
                    let world_center = port_center(wrect, row, false);
                    self.draw_port_v2(center, port, false, srect, lod, zoom);
                    drawn_ports.push(PortHit2 {
                        port_ref: PortRef {
                            node: node.key,
                            port: port.port,
                        },
                        dir: PortDir::Input,
                        center,
                        world_center,
                    });
                }
                for (row, port) in node.outputs.iter().enumerate() {
                    let center = port_center_scaled(srect, row, true, zoom);
                    let world_center = port_center(wrect, row, true);
                    self.draw_port_v2(center, port, true, srect, lod, zoom);
                    drawn_ports.push(PortHit2 {
                        port_ref: PortRef {
                            node: node.key,
                            port: port.port,
                        },
                        dir: PortDir::Output,
                        center,
                        world_center,
                    });
                }
            }
        }

        let mut current_preview = None;
        if let (Some(Grab2::Wire { from, hover }), Some(cursor)) = (&state.grab, state.rubber) {
            if let Some(src_hit) = drawn_ports
                .iter()
                .find(|h| h.dir == PortDir::Output && h.port_ref == *from)
            {
                let (target_pt, compat) = match hover {
                    Some((to_ref, compat)) => {
                        let dst = drawn_ports
                            .iter()
                            .find(|h| h.dir == PortDir::Input && h.port_ref == *to_ref);
                        if let Some(d) = dst {
                            current_preview = auto_insert_preview(
                                src_hit.world_center,
                                d.world_center,
                                *from,
                                *to_ref,
                                *compat,
                            );
                            (d.center, Some(*compat))
                        } else {
                            (cursor, Some(*compat))
                        }
                    }
                    None => (cursor, None),
                };
                let color = match compat {
                    Some(PortCompat::Rejected(_)) => palette.accent_record,
                    Some(PortCompat::OkInsertSum { .. } | PortCompat::OkInsertSplit { .. }) => {
                        palette.state_run
                    }
                    _ => palette.accent_selection,
                };
                let line = bezier(src_hit.center, target_pt);
                push_styled_polyline(self, &line, 2.0, color, None, canvas);
                if let Some(preview) = current_preview {
                    let ghost_screen = state
                        .camera
                        .world_to_screen(canvas, preview.ghost_world_pos);
                    let ghost_rect =
                        Rect::new(ghost_screen.x - 58.0, ghost_screen.y - 16.0, 116.0, 32.0);
                    self.scene().push(Command::Rect {
                        rect: ghost_rect,
                        radius: RADIUS_CONTROL,
                        color: palette.state_run.with_alpha(0.22),
                    });
                    self.scene().push(Command::Outline {
                        rect: ghost_rect,
                        radius: RADIUS_CONTROL,
                        width: 1.5,
                        color: palette.state_run,
                    });
                    self.label(
                        ghost_rect,
                        preview.label,
                        TEXT_10.medium(),
                        palette.text_primary,
                        Align::Center,
                    );
                    self.hint(preview.label);
                } else if let Some(PortCompat::Rejected(reason)) = compat {
                    self.hint(reason);
                }
            }
        }
        state.active_preview = current_preview;

        let marquee_rect = state.marquee_rect();
        if let Some(m) = marquee_rect {
            self.scene().push(Command::Rect {
                rect: m,
                radius: 2.0,
                color: palette.marquee_fill,
            });
            self.scene().push(Command::Outline {
                rect: m,
                radius: 2.0,
                width: 1.0,
                color: palette.marquee_border,
            });
        }

        self.pop_clip();

        let geometry = GraphGeometry2 {
            toolbar,
            canvas,
            nodes: drawn_nodes.clone(),
            ports: drawn_ports
                .iter()
                .map(|p| (p.port_ref, p.dir, p.center))
                .collect(),
            wire_pills,
        };
        state.nodes = drawn_nodes;
        state.ports = drawn_ports;
        state.wires = drawn_wires;

        GraphOutput2 {
            actions,
            geometry,
            auto_insert_preview: current_preview,
            marquee: marquee_rect,
        }
    }

    fn graph_toolbar_v2(
        &mut self,
        toolbar: Rect,
        canvas: Rect,
        view: &GraphView2<'_>,
        state: &mut GraphState2,
        actions: &mut Vec<GraphAction2>,
    ) {
        let palette = self.theme().palette;
        self.scene().push(Command::Rect {
            rect: toolbar,
            radius: 0.0,
            color: palette.surface_panel,
        });
        let inner = inset(toolbar, SPACE_2, 2.0);
        let (right_tools, left_crumbs) = split_right(inner, 240.0_f32.min(inner.width * 0.55));

        let mut x = left_crumbs.x;
        for (idx, crumb) in view.crumbs.iter().enumerate() {
            let label = if idx + 1 < view.crumbs.len() {
                format!("{} \u{203A}", crumb.label)
            } else {
                crumb.label.clone()
            };
            let w = (self.text().layout(&label, TEXT_11.medium(), None).width() + 10.0).max(32.0);
            let cell = Rect::new(
                x,
                left_crumbs.y,
                w.min((left_crumbs.right() - x).max(0.0)),
                left_crumbs.height,
            );
            x += cell.width + SPACE_1;
            if cell.width <= 0.0 {
                break;
            }
            let active = idx + 1 == view.crumbs.len();
            if self
                .interact(GRAPH2.child(CRUMB_BASE + idx as u64), cell)
                .clicked
                && !active
            {
                actions.push(GraphAction2::NavigateCrumb(idx));
            }
            self.label(
                cell,
                &label,
                if active { TEXT_11.medium() } else { TEXT_11 },
                if active {
                    palette.text_primary
                } else {
                    palette.text_secondary
                },
                Align::Start,
            );
        }

        let (fit_rect, rest) = split_right(right_tools, 38.0);
        if self
            .action_button(
                FIT_BTN2,
                fit_rect,
                "Fit",
                ButtonKind::Plain,
                !view.nodes.is_empty(),
            )
            .clicked
        {
            self.frame_graph_nodes(canvas, view.nodes, &mut state.camera);
        }
        let (zoom_rect, summary_rect) = split_right(rest, 48.0);
        let zoom_text = format!("{:.0}%", state.camera.zoom * 100.0);
        self.label(
            zoom_rect,
            &zoom_text,
            TEXT_10.mono(),
            palette.text_muted,
            Align::Center,
        );

        if let Some(summary) = view.summary {
            let dirty = summary.editing_rev != summary.playing_rev;
            let text = if dirty {
                format!(
                    "Play r{}/Edit r{}",
                    summary.playing_rev, summary.editing_rev
                )
            } else {
                format!("r{} {}", summary.playing_rev, summary.state.label())
            };
            let chip = inset(summary_rect, 2.0, 1.0);
            let col = if summary.state == CompileStateView::Failed {
                palette.accent_record
            } else if dirty {
                palette.state_warn
            } else {
                palette.state_run
            };
            self.scene().push(Command::Rect {
                rect: chip,
                radius: RADIUS_MARK,
                color: col.with_alpha(0.16),
            });
            self.label(chip, &text, TEXT_10.mono(), col, Align::Center);
            if dirty && self.interact(SWAP_BTN2, chip).clicked {
                actions.push(GraphAction2::ApplySwapRevision {
                    target_rev: summary.editing_rev,
                    epoch: view.epoch,
                });
            }
        }
    }

    fn frame_graph_nodes(&self, canvas: Rect, nodes: &[NodeView2], camera: &mut GraphCamera) {
        if nodes.is_empty() {
            return;
        }
        let places = arrange_v2(nodes);
        let selected_any = nodes.iter().any(|n| n.selected);
        let mut bounds: Option<Rect> = None;
        for (i, node) in nodes.iter().enumerate() {
            if selected_any && !node.selected {
                continue;
            }
            let r = node_world_rect_v2(nodes, &places, i);
            bounds = Some(match bounds {
                Some(acc) => acc.union(r),
                None => r,
            });
        }
        if let Some(b) = bounds {
            camera.frame_world_bounds(canvas, b);
        }
    }

    fn draw_dot_grid(&mut self, canvas: Rect, camera: GraphCamera) {
        if !canvas.x.is_finite()
            || !canvas.y.is_finite()
            || !canvas.width.is_finite()
            || !canvas.height.is_finite()
            || canvas.width <= 0.0
            || canvas.height <= 0.0
        {
            return;
        }
        const MAX_GRID_DOTS: usize = 1200;
        let zoom = GraphCamera::clamped_zoom(camera.zoom);
        let mut spacing = (20.0 * zoom).max(10.0);
        while ((canvas.width / spacing).ceil() + 1.0) * ((canvas.height / spacing).ceil() + 1.0)
            > MAX_GRID_DOTS as f32
        {
            spacing *= 2.0;
            if !spacing.is_finite() {
                return;
            }
        }
        let palette = self.theme().palette;
        let dot_color = palette.border_subtle.with_alpha(0.55);
        let origin = camera.origin(canvas);
        let start_x = canvas.x + (origin.x - canvas.x).rem_euclid(spacing);
        let start_y = canvas.y + (origin.y - canvas.y).rem_euclid(spacing);
        let scene = self.scene();
        let mut y = start_y;
        let mut count = 0_usize;
        while y < canvas.bottom() && count < MAX_GRID_DOTS {
            let mut x = start_x;
            while x < canvas.right() && count < MAX_GRID_DOTS {
                scene.push(Command::Rect {
                    rect: Rect::new(x - 0.5, y - 0.5, 1.5, 1.5),
                    radius: 0.75,
                    color: dot_color,
                });
                x += spacing;
                count += 1;
            }
            y += spacing;
        }
    }

    fn graph_stroke_v2(
        &mut self,
        stroke: Stroke,
        canvas: Rect,
        view: &GraphView2<'_>,
        places: &[Point],
        state: &mut GraphState2,
        actions: &mut Vec<GraphAction2>,
    ) {
        let zoom = GraphCamera::clamped_zoom(state.camera.zoom);
        let port_reach = (PORT_REACH * zoom).max(6.0);
        let header_h = HEADER * zoom;

        let port_at = |ports: &[PortHit2], at: Point, dir: PortDir| -> Option<PortHit2> {
            ports
                .iter()
                .rev()
                .filter(|hit| hit.dir == dir)
                .find(|hit| {
                    f64::from(hit.center.x - at.x).hypot(f64::from(hit.center.y - at.y))
                        <= f64::from(port_reach)
                })
                .copied()
        };
        let pill_at = |state: &GraphState2, at: Point| -> Option<(WireKey, f32, bool)> {
            state
                .wires
                .iter()
                .rev()
                .find(|w| w.pill.is_some_and(|r| r.contains(at)))
                .map(|w| (w.key, w.amount, w.bipolar))
        };
        let node_at = |state: &GraphState2, at: Point| -> Option<(NodeKey, Rect)> {
            state
                .nodes
                .iter()
                .rev()
                .find(|(_, rect)| rect.contains(at))
                .copied()
        };

        match stroke {
            Stroke::Tap {
                at,
                double,
                modifiers,
            } => {
                if let Some((wire, _, bipolar)) = pill_at(state, at) {
                    if double {
                        let wire_sig = view
                            .wires
                            .iter()
                            .find(|w| w.key == wire)
                            .map_or(Signal::Control, |w| w.signal);
                        let reset = if wire_sig == Signal::Control {
                            0.0
                        } else {
                            1.0
                        };
                        actions.push(GraphAction2::SetWireDepth {
                            wire,
                            phase: ControlPhase::Instant,
                            amount: clamp_wire_depth(reset, bipolar),
                            epoch: view.epoch,
                        });
                    } else if modifiers.alt {
                        actions.push(GraphAction2::ToggleWireBipolar {
                            wire,
                            epoch: view.epoch,
                        });
                    } else {
                        actions.push(GraphAction2::SelectWire {
                            wire,
                            epoch: view.epoch,
                        });
                    }
                    return;
                }
                if port_at(&state.ports, at, PortDir::Output)
                    .or_else(|| port_at(&state.ports, at, PortDir::Input))
                    .is_some()
                {
                    return;
                }
                if let Some((key, _)) = node_at(state, at) {
                    if double {
                        if let Some(node) = view.nodes.iter().find(|n| n.key == key) {
                            if node.kind.is_nestable() {
                                let mut path = view.suite_path.to_vec();
                                path.push(node.key);
                                actions.push(GraphAction2::EnterNestedGraph {
                                    device: view.device,
                                    node: node.key,
                                    suite_path: path,
                                    epoch: view.epoch,
                                });
                                return;
                            }
                        }
                    }
                    actions.push(GraphAction2::SelectNodes {
                        nodes: vec![key],
                        additive: modifiers.shift,
                        epoch: view.epoch,
                    });
                    return;
                }
                let wire = state.wires.iter().find(|hit| {
                    hit.line
                        .windows(2)
                        .any(|pair| distance(at, pair[0], pair[1]) <= WIRE_REACH)
                });
                match wire {
                    Some(hit) => actions.push(GraphAction2::SelectWire {
                        wire: hit.key,
                        epoch: view.epoch,
                    }),
                    None => actions.push(GraphAction2::SelectNodes {
                        nodes: Vec::new(),
                        additive: false,
                        epoch: view.epoch,
                    }),
                }
            }
            Stroke::Begin {
                from,
                at,
                modifiers,
            } => {
                if let Some((wire, amount, bipolar)) = pill_at(state, from) {
                    actions.push(GraphAction2::SetWireDepth {
                        wire,
                        phase: ControlPhase::Begin,
                        amount,
                        epoch: view.epoch,
                    });
                    let scale = if modifiers.shift { 0.1 } else { 1.0 };
                    let delta = -(at.y - from.y) * scale / WIRE_DEPTH_DRAG_PIXELS;
                    let next = clamp_wire_depth(amount + delta, bipolar);
                    if (next - amount).abs() > 1.0e-5 {
                        actions.push(GraphAction2::SetWireDepth {
                            wire,
                            phase: ControlPhase::Update,
                            amount: next,
                            epoch: view.epoch,
                        });
                    }
                    state.grab = Some(Grab2::WireDepth {
                        wire,
                        start_amount: amount,
                        last_amount: next,
                        bipolar,
                        anchor_y: from.y,
                    });
                    return;
                }

                if let Some(hit) = port_at(&state.ports, from, PortDir::Output) {
                    state.rubber = Some(at);
                    let hover = port_at(&state.ports, at, PortDir::Input).map(|dst| {
                        let compat = evaluate_port_compat(
                            view.nodes,
                            view.wires,
                            hit.port_ref,
                            dst.port_ref,
                            modifiers.alt,
                        );
                        (dst.port_ref, compat)
                    });
                    state.grab = Some(Grab2::Wire {
                        from: hit.port_ref,
                        hover,
                    });
                    return;
                }

                if let Some((key, rect)) = node_at(state, from) {
                    let header = Rect::new(rect.x, rect.y, rect.width, header_h);
                    if let Some(node) = view.nodes.iter().find(|n| n.key == key) {
                        if node.kind.is_movable() && header.contains(from) {
                            let mut group: Vec<MultiCarryEntry> = if node.selected {
                                view.nodes
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, n)| n.selected && n.kind.is_movable())
                                    .map(|(i, n)| MultiCarryEntry {
                                        key: n.key.0,
                                        index: i,
                                        stored: n.position.and_then(sanitize_position),
                                        start: places[i],
                                    })
                                    .collect()
                            } else {
                                actions.push(GraphAction2::SelectNodes {
                                    nodes: vec![key],
                                    additive: modifiers.shift,
                                    epoch: view.epoch,
                                });
                                view.nodes
                                    .iter()
                                    .enumerate()
                                    .find(|(_, n)| n.key == key)
                                    .map(|(i, n)| {
                                        vec![MultiCarryEntry {
                                            key: n.key.0,
                                            index: i,
                                            stored: n.position.and_then(sanitize_position),
                                            start: places[i],
                                        }]
                                    })
                                    .unwrap_or_default()
                            };
                            if !group.is_empty() {
                                let press_world = state.camera.screen_to_world(canvas, from);
                                let mut carry = MultiCarry::new(
                                    std::mem::take(&mut group),
                                    key.0,
                                    press_world,
                                    from,
                                    !modifiers.shift,
                                );
                                carry.update(at, !modifiers.shift);
                                state.grab = Some(Grab2::MoveNodes(carry));
                                return;
                            }
                        }
                    }
                }

                // 4) Alt+drag pans canvas; plain empty drag starts Marquee multi-select!
                if modifiers.alt {
                    state.grab = Some(Grab2::Pan { last: at });
                    state.camera.pan = GraphCamera::clamp_pan(Point::new(
                        state.camera.pan.x + (at.x - from.x),
                        state.camera.pan.y + (at.y - from.y),
                    ));
                } else {
                    state.grab = Some(Grab2::Marquee(MarqueeRect::new(from, at)));
                }
            }
            Stroke::Update { at, modifiers, .. } => match state.grab.as_mut() {
                Some(Grab2::Pan { last }) => {
                    state.camera.pan = GraphCamera::clamp_pan(Point::new(
                        state.camera.pan.x + (at.x - last.x),
                        state.camera.pan.y + (at.y - last.y),
                    ));
                    *last = at;
                }
                Some(Grab2::Marquee(marquee)) => {
                    marquee.to = at;
                }
                Some(Grab2::MoveNodes(carry)) => {
                    carry.update(at, !modifiers.shift);
                }
                Some(Grab2::Wire { from, hover }) => {
                    state.rubber = Some(at);
                    let from_ref = *from;
                    *hover = port_at(&state.ports, at, PortDir::Input).map(|dst| {
                        let compat = evaluate_port_compat(
                            view.nodes,
                            view.wires,
                            from_ref,
                            dst.port_ref,
                            modifiers.alt,
                        );
                        (dst.port_ref, compat)
                    });
                }
                Some(Grab2::WireDepth {
                    wire,
                    start_amount,
                    last_amount,
                    bipolar,
                    anchor_y,
                }) => {
                    let scale = if modifiers.shift { 0.1 } else { 1.0 };
                    let delta = -(at.y - *anchor_y) * scale / WIRE_DEPTH_DRAG_PIXELS;
                    let next = clamp_wire_depth(*start_amount + delta, *bipolar);
                    if (next - *last_amount).abs() > 1.0e-5 {
                        *last_amount = next;
                        actions.push(GraphAction2::SetWireDepth {
                            wire: *wire,
                            phase: ControlPhase::Update,
                            amount: next,
                            epoch: view.epoch,
                        });
                    }
                }
                None => {}
            },
            Stroke::End { at, modifiers, .. } => {
                match state.grab.take() {
                    Some(Grab2::Marquee(mut marquee)) => {
                        marquee.to = at;
                        let hit = marquee.hit_keys(&state.nodes);
                        let movable_hits: Vec<NodeKey> = hit
                            .into_iter()
                            .filter(|k| {
                                view.nodes
                                    .iter()
                                    .find(|n| n.key == *k)
                                    .is_some_and(|n| n.kind.is_movable())
                            })
                            .collect();
                        actions.push(GraphAction2::SelectNodes {
                            nodes: movable_hits,
                            additive: modifiers.shift,
                            epoch: view.epoch,
                        });
                    }
                    Some(Grab2::MoveNodes(mut carry)) => {
                        carry.update(at, !modifiers.shift);
                        let targets = carry.targets(canvas, state.camera);
                        let mut moves = Vec::new();
                        state.landed.clear();
                        for (k, idx, stored_pos, dest) in targets {
                            let key = NodeKey(k);
                            state.landed.push((key, dest));
                            if let Some(orig) = places.get(idx) {
                                if dest != *orig {
                                    moves.push(NodeMove {
                                        node: key,
                                        from: stored_pos,
                                        to: dest,
                                    });
                                }
                            }
                        }
                        if !moves.is_empty() {
                            actions.push(GraphAction2::MoveNodes {
                                moves,
                                epoch: view.epoch,
                            });
                        }
                    }
                    Some(Grab2::Wire { from, .. }) => {
                        if let Some(dst) = port_at(&state.ports, at, PortDir::Input) {
                            let compat = evaluate_port_compat(
                                view.nodes,
                                view.wires,
                                from,
                                dst.port_ref,
                                modifiers.alt,
                            );
                            match compat {
                                PortCompat::Ok | PortCompat::OkConvert(_) => {
                                    actions.push(GraphAction2::Connect {
                                        from,
                                        to: dst.port_ref,
                                        epoch: view.epoch,
                                    });
                                }
                                PortCompat::OkInsertSum { .. }
                                | PortCompat::OkInsertSplit { .. } => {
                                    let src_world = state
                                        .ports
                                        .iter()
                                        .find(|h| h.dir == PortDir::Output && h.port_ref == from)
                                        .map_or(dst.world_center, |h| h.world_center);
                                    if let Some(preview) = auto_insert_preview(
                                        src_world,
                                        dst.world_center,
                                        from,
                                        dst.port_ref,
                                        compat,
                                    ) {
                                        actions.push(GraphAction2::ConnectAutoInsert {
                                            kind: preview.kind,
                                            from,
                                            to: dst.port_ref,
                                            ghost_pos: preview.ghost_world_pos,
                                            epoch: view.epoch,
                                        });
                                    }
                                }
                                PortCompat::Rejected(_) => {}
                            }
                        }
                    }
                    Some(Grab2::WireDepth {
                        wire,
                        start_amount,
                        bipolar,
                        anchor_y,
                        ..
                    }) => {
                        let scale = if modifiers.shift { 0.1 } else { 1.0 };
                        let delta = -(at.y - anchor_y) * scale / WIRE_DEPTH_DRAG_PIXELS;
                        let end = clamp_wire_depth(start_amount + delta, bipolar);
                        actions.push(GraphAction2::SetWireDepth {
                            wire,
                            phase: ControlPhase::End,
                            amount: end,
                            epoch: view.epoch,
                        });
                    }
                    Some(Grab2::Pan { .. }) | None => {}
                }
                state.rubber = None;
                state.active_preview = None;
            }
            Stroke::Cancel { .. } => {
                if let Some(Grab2::WireDepth {
                    wire, start_amount, ..
                }) = state.grab.take()
                {
                    actions.push(GraphAction2::SetWireDepth {
                        wire,
                        phase: ControlPhase::Cancel,
                        amount: start_amount,
                        epoch: view.epoch,
                    });
                }
                state.grab = None;
                state.rubber = None;
                state.active_preview = None;
            }
            Stroke::Menu { .. } => {}
        }
    }

    fn draw_wire_v2(
        &mut self,
        line: &[Point],
        wire: &WireView2,
        live_amount: f32,
        lod: GraphLod,
        zoom: f32,
        canvas: Rect,
    ) -> Option<Rect> {
        let palette = self.theme().palette;
        let is_ar_mod = wire.conversion == Some(ConversionBadge::AudioRateMod)
            || (wire.signal == Signal::Control && wire.rate == RateView::AudioRate);
        let color = signal_color(self, wire.signal, is_ar_mod);
        let base_w = if wire.selected { 2.5 } else { 1.8 } * if is_ar_mod { 1.5 } else { 1.0 };
        let width = (base_w * zoom.sqrt()).clamp(1.2, 5.0);
        if wire.selected {
            push_styled_polyline(
                self,
                line,
                width + 3.0,
                palette.accent_selection.with_alpha(0.32),
                None,
                canvas,
            );
        }
        push_styled_polyline(self, line, width, color, wire_pattern(wire.signal), canvas);

        if lod == GraphLod::ChipOnly {
            return None;
        }
        let show_pill = wire.signal == Signal::Control
            || (live_amount - 1.0).abs() > 1.0e-3
            || wire.conversion.is_some();
        if !show_pill || line.is_empty() {
            return None;
        }
        let mid = line[line.len() / 2];
        let depth_text = format_wire_depth_pill(live_amount, wire.bipolar, wire.signal);
        let label = match wire.conversion {
            Some(conv) => format!("{} {}", conv.label(), depth_text),
            None => depth_text,
        };
        let text_w = self.text().layout(&label, TEXT_10.mono(), None).width();
        let pill = Rect::new(
            mid.x - text_w / 2.0 - 5.0,
            mid.y - 8.0,
            (text_w + 10.0).max(28.0),
            16.0,
        );
        self.scene().push(Command::Rect {
            rect: pill,
            radius: RADIUS_MARK,
            color: palette.surface_panel,
        });
        self.scene().push(Command::Outline {
            rect: pill,
            radius: RADIUS_MARK,
            width: if wire.selected { 1.5 } else { 1.0 },
            color: if wire.selected {
                palette.accent_selection
            } else {
                color
            },
        });
        self.label(
            pill,
            &label,
            TEXT_10.mono(),
            palette.text_primary,
            Align::Center,
        );
        Some(pill)
    }

    fn draw_node_v2(&mut self, rect: Rect, node: &NodeView2, lod: GraphLod, zoom: f32) {
        let palette = self.theme().palette;
        let accent = kind_color_v2(self, node.kind);
        let header_h = if lod == GraphLod::ChipOnly {
            rect.height
        } else {
            (HEADER * zoom).min(rect.height)
        };
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: RADIUS_PANEL,
            color: palette.surface_raised,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, header_h),
            radius: RADIUS_PANEL,
            color: palette.shell_base.mix(accent, 0.45),
        });
        if node.kind.is_nestable() {
            scene.push(Command::Outline {
                rect: inset(rect, 2.0, 2.0),
                radius: (RADIUS_PANEL - 2.0).max(2.0),
                width: 1.0,
                color: accent.with_alpha(0.6),
            });
        }
        scene.push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width: if node.selected { 2.0 } else { 1.0 },
            color: if node.selected {
                palette.accent_selection
            } else if node.diagnostic.is_some() {
                palette.accent_record
            } else {
                palette.border_strong
            },
        });
        let ink = if node.enabled {
            palette.text_primary
        } else {
            palette.text_disabled
        };
        let mut title_x = rect.x + SPACE_2;
        if node.kind.is_nestable() && rect.width >= 36.0 && header_h >= 12.0 {
            let icon = 8.0_f32.min((header_h - 4.0).max(4.0));
            let icon_rect = Rect::new(title_x, rect.y + (header_h - icon) * 0.5, icon, icon);
            self.scene().push(Command::Outline {
                rect: icon_rect,
                radius: 1.0,
                width: 1.0,
                color: ink,
            });
            self.scene().push(Command::Rect {
                rect: inset(icon_rect, 2.5, 2.5),
                radius: 0.5,
                color: ink,
            });
            title_x += icon + SPACE_1;
        }
        self.label(
            Rect::new(
                title_x,
                rect.y,
                (rect.right() - SPACE_2 - title_x).max(0.0),
                header_h,
            ),
            &node.name,
            TEXT_12.medium(),
            ink,
            Align::Start,
        );

        if lod != GraphLod::Full || !has_node_badges(node) {
            return;
        }
        let badge_y = rect.bottom() - 16.0;
        let mut bx = rect.x + 4.0;
        let mut push_badge = |ui: &mut Ui, text: &str, color: Color| {
            let w = (ui.text().layout(text, TEXT_10.mono(), None).width() + 6.0).max(18.0);
            let avail = (rect.right() - 4.0 - bx).max(0.0);
            if avail < 14.0 {
                return;
            }
            let chip = Rect::new(bx, badge_y, w.min(avail), 13.0);
            bx += chip.width + 3.0;
            ui.scene().push(Command::Rect {
                rect: chip,
                radius: RADIUS_MARK,
                color: color.with_alpha(0.18),
            });
            ui.label(chip, text, TEXT_10.mono(), color, Align::Center);
        };
        if node.audio_rate {
            push_badge(self, "AR", palette.signal_audio_rate_mod);
        }
        if node.sample_and_hold {
            push_badge(self, "S&H", palette.signal_control);
        }
        if node.cycle_cut {
            let cut_label = match node.cycle_cut_samples {
                Some(samples) => format!("Cut {samples}s"),
                None => "Cut".to_owned(),
            };
            push_badge(self, &cut_label, palette.state_warn);
        }
        if let Some(lat) = node.latency.as_ref().filter(|l| l.is_nonzero()) {
            let color = if lat.constrained {
                palette.latency_warn
            } else {
                palette.latency_ok
            };
            push_badge(self, &lat.chip_label(), color);
        }
        if node.diagnostic.is_some() {
            push_badge(self, "!", palette.accent_record);
        }
    }

    fn draw_port_v2(
        &mut self,
        center: Point,
        port: &PortView2,
        output: bool,
        node: Rect,
        lod: GraphLod,
        zoom: f32,
    ) {
        let palette = self.theme().palette;
        let color = signal_color(
            self,
            port.signal,
            port.rate == RateView::AudioRate && port.signal == Signal::Control,
        );
        let r = (PORT_RADIUS * zoom).clamp(2.5, 7.0);
        let connected = port.connected_count > 0;
        // Signal port shape grammar: input = circle, output = rotated square (diamond).
        if output {
            self.scene().push(Command::Polygon {
                points: rotated_square_points(center, r + 0.5),
                color,
            });
            if !connected {
                self.scene().push(Command::Polygon {
                    points: rotated_square_points(center, (r - 1.4).max(1.0)),
                    color: palette.surface_raised,
                });
            }
        } else {
            self.scene().push(Command::Circle {
                center,
                radius: r,
                color,
            });
            if !connected {
                self.scene().push(Command::Circle {
                    center,
                    radius: (r - 1.5).max(1.0),
                    color: palette.surface_raised,
                });
            }
        }
        if lod != GraphLod::Full {
            return;
        }
        let width = (node.width / 2.0 - 12.0).max(0.0);
        let text = if output {
            format!("{} {}", port.label, port.signal.glyph())
        } else {
            format!("{} {}", port.signal.glyph(), port.label)
        };
        let label = if output {
            Rect::new(center.x - 10.0 - width, center.y - 7.0, width, 14.0)
        } else {
            Rect::new(center.x + 10.0, center.y - 7.0, width, 14.0)
        };
        let align = if output { Align::End } else { Align::Start };
        self.label(label, &text, TEXT_10, palette.text_secondary, align);
    }

    pub fn graph_editor(
        &mut self,
        rect: Rect,
        view: &GraphView,
        state: &mut GraphState,
    ) -> Vec<GraphAction> {
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let (inspector, canvas) =
            split_right(rect, INSPECTOR_WIDTH.min((rect.width / 2.0).floor()));
        self.graph_canvas(canvas, view, state, &mut actions);
        self.graph_inspector(inspector, view, state, &mut actions);
        actions
    }

    fn graph_canvas(
        &mut self,
        canvas: Rect,
        view: &GraphView,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) {
        let palette = self.theme().palette;
        self.scene().push(Command::Rect {
            rect: canvas,
            radius: RADIUS_CONTROL,
            color: palette.shell_inset,
        });
        let range = pan_range(view.nodes);
        let stale = state.epoch != view.epoch;
        if stale {
            state.grab = None;
            state.rubber = None;
            state.last = None;
        }
        if let Some(Grab::Node(carry)) = state.grab {
            if !carry.holds(view.nodes) {
                state.grab = None;
                state.last = None;
            }
        }
        let strokes = state.pad.run(self, CANVAS, canvas);
        let sequence = state.pad.origin().is_some();
        let dropped = stale || state.discard;
        state.discard = if stale {
            sequence
        } else {
            state.discard && sequence
        };
        let wheel = state.pad.wheel();
        if wheel.x != 0.0 || wheel.y != 0.0 {
            if state.pad.modifiers().primary() {
                let anchor = self.pointer().unwrap_or_else(|| canvas.center());
                let mut cam = state.camera();
                cam.zoom_wheel(canvas, anchor, wheel.y);
                state.pan = limit_pan(cam.pan, range);
                state.zoom = cam.zoom;
            } else {
                state.pan.x += wheel.x * crate::SCROLL_LINE_PIXELS;
                state.pan.y += wheel.y * crate::SCROLL_LINE_PIXELS;
                state.pan = limit_pan(state.pan, range);
            }
        }
        let mut places = arrange(view.nodes);
        if !dropped {
            let surface = Surface {
                canvas,
                nodes: view.nodes,
                places: &places,
            };
            for stroke in strokes {
                self.graph_stroke(stroke, state, &surface, actions);
            }
        }
        state.epoch = view.epoch;
        state.pan = limit_pan(state.pan, range);
        let origin = Point::new(canvas.x + PAD + state.pan.x, canvas.y + PAD + state.pan.y);
        state.lifted = match state.grab {
            Some(Grab::Node(carry)) => view.nodes.get(carry.node).map(|node| {
                let fit = room(canvas, state.pan, node_height(node));
                (carry.node, carry.target(state.pan, fit))
            }),
            _ => state.landed,
        };
        state.landed = None;
        if let Some((node, at)) = state.lifted {
            if let Some(place) = places.get_mut(node) {
                *place = at;
            }
        }
        let lifted = state.lifted.map(|(node, _)| node);
        let order: Vec<usize> = (0..view.nodes.len())
            .filter(|index| Some(*index) != lifted)
            .chain(lifted)
            .collect();
        self.push_clip(canvas);
        let mut ports = Vec::new();
        let mut nodes = Vec::new();
        let mut wires = Vec::new();
        for (index, wire) in view.wires.iter().enumerate() {
            let (Some(from), Some(to)) = (
                view.nodes
                    .get(wire.from.0)
                    .map(|_| node_rect(origin, view.nodes, &places, wire.from.0)),
                view.nodes
                    .get(wire.to.0)
                    .map(|_| node_rect(origin, view.nodes, &places, wire.to.0)),
            ) else {
                continue;
            };
            let line = bezier(
                port_center(from, wire.from.1, true),
                port_center(to, wire.to.1, false),
            );
            self.draw_wire(&line, wire, canvas);
            wires.push(WireHit { wire: index, line });
        }
        for index in order {
            let node = &view.nodes[index];
            let rect = node_rect(origin, view.nodes, &places, index);
            self.draw_node(rect, node);
            nodes.push((index, rect));
            for (row, port) in node.inputs.iter().enumerate() {
                let center = port_center(rect, row, false);
                self.draw_port(center, port, false, rect);
                ports.push(PortHit {
                    node: index,
                    port: row,
                    output: false,
                    center,
                });
            }
            for (row, port) in node.outputs.iter().enumerate() {
                let center = port_center(rect, row, true);
                self.draw_port(center, port, true, rect);
                ports.push(PortHit {
                    node: index,
                    port: row,
                    output: true,
                    center,
                });
            }
        }
        if let (Some(Grab::Port(node, port)), Some(to)) = (state.grab, state.rubber) {
            if let Some(hit) = ports
                .iter()
                .find(|hit| hit.output && hit.node == node && hit.port == port)
            {
                let line = bezier(hit.center, to);
                for pair in line.windows(2) {
                    self.scene().push(Command::Line {
                        from: pair[0],
                        to: pair[1],
                        width: 2.0,
                        color: palette.accent_selection,
                    });
                }
            }
        }
        if view.nodes.is_empty() {
            self.label(
                canvas,
                "This suite has no modules yet",
                TEXT_12,
                palette.text_muted,
                Align::Center,
            );
        }
        self.pop_clip();
        state.nodes = nodes;
        state.ports = ports;
        state.wires = wires;
        let cursor = state.pad.dragging().then_some(match state.grab {
            Some(Grab::Canvas | Grab::Node(_)) => CursorIcon::Grabbing,
            _ => CursorIcon::Default,
        });
        if let Some(icon) = cursor {
            self.request_cursor(icon);
        }
    }

    fn graph_stroke(
        &mut self,
        stroke: Stroke,
        state: &mut GraphState,
        surface: &Surface,
        actions: &mut Vec<GraphAction>,
    ) {
        let covered = |state: &GraphState, node: usize, at: Point| {
            let own = state.nodes.iter().position(|(found, _)| *found == node);
            state
                .nodes
                .iter()
                .enumerate()
                .any(|(order, (_, rect))| Some(order) > own && rect.contains(at))
        };
        let port_at = |state: &GraphState, at: Point, output: bool| {
            state
                .ports
                .iter()
                .rev()
                .filter(|hit| hit.output == output)
                .find(|hit| {
                    f64::from(hit.center.x - at.x).hypot(f64::from(hit.center.y - at.y))
                        <= f64::from(PORT_REACH)
                        && !covered(state, hit.node, at)
                })
                .copied()
        };
        let header_at = |state: &GraphState, at: Point| {
            let (index, rect) = state
                .nodes
                .iter()
                .rev()
                .find(|(_, rect)| rect.contains(at))?;
            let node = surface.nodes.get(*index)?;
            let header = Rect::new(rect.x, rect.y, rect.width, HEADER);
            (movable(node) && header.contains(at)).then_some(*index)
        };
        match stroke {
            Stroke::Tap { at, .. } => {
                if port_at(state, at, true)
                    .or(port_at(state, at, false))
                    .is_some()
                {
                    return;
                }
                if let Some((index, _)) =
                    state.nodes.iter().rev().find(|(_, rect)| rect.contains(at))
                {
                    actions.push(GraphAction::Select(Some(*index)));
                    return;
                }
                let wire = state.wires.iter().find(|hit| {
                    hit.line
                        .windows(2)
                        .any(|pair| distance(at, pair[0], pair[1]) <= WIRE_REACH)
                });
                match wire {
                    Some(hit) => actions.push(GraphAction::SelectWire(hit.wire)),
                    None => actions.push(GraphAction::Select(None)),
                }
            }
            Stroke::Begin { from, at, .. } => {
                state.last = Some(from);
                state.rubber = Some(at);
                let port = port_at(state, from, true);
                let header = header_at(state, from).filter(|_| port.is_none());
                state.grab = Some(match (port, header) {
                    (Some(hit), _) => Grab::Port(hit.node, hit.port),
                    (None, Some(index)) => {
                        state.rubber = None;
                        let node = &surface.nodes[index];
                        if !node.selected {
                            actions.push(GraphAction::Select(Some(index)));
                        }
                        let carry = Carry::new(index, node, surface.places[index], from, state.pan);
                        Grab::Node(carry.to(at))
                    }
                    (None, None) => Grab::Canvas,
                });
            }
            Stroke::Update { at, .. } => {
                match state.grab {
                    Some(Grab::Canvas) => {
                        if let Some(last) = state.last {
                            state.pan.x += at.x - last.x;
                            state.pan.y += at.y - last.y;
                        }
                    }
                    Some(Grab::Port(..)) => state.rubber = Some(at),
                    Some(Grab::Node(carry)) => state.grab = Some(Grab::Node(carry.to(at))),
                    None => {}
                }
                state.last = Some(at);
            }
            Stroke::End { at, .. } => {
                match state.grab {
                    Some(Grab::Port(node, port)) => {
                        if let Some(target) = port_at(state, at, false) {
                            actions.push(GraphAction::Connect {
                                from: (node, port),
                                to: (target.node, target.port),
                                epoch: state.epoch,
                            });
                        }
                    }
                    Some(Grab::Node(carry)) => {
                        let carry = carry.to(at);
                        if let Some(node) = surface.nodes.get(carry.node) {
                            let fit = room(surface.canvas, state.pan, node_height(node));
                            let target = carry.target(state.pan, fit);
                            state.landed = Some((carry.node, target));
                            if target != carry.start {
                                actions.push(GraphAction::Move {
                                    node: carry.node,
                                    from: carry.stored,
                                    to: target,
                                    epoch: state.epoch,
                                });
                            }
                        }
                    }
                    Some(Grab::Canvas) | None => {}
                }
                state.grab = None;
                state.rubber = None;
                state.last = None;
            }
            Stroke::Cancel { .. } => {
                state.grab = None;
                state.rubber = None;
                state.last = None;
            }
            Stroke::Menu { .. } => {}
        }
    }

    fn draw_wire(&mut self, line: &[Point], wire: &WireView, canvas: Rect) {
        let palette = self.theme().palette;
        let color = signal_color(self, wire.signal, false);
        if wire.selected {
            push_styled_polyline(
                self,
                line,
                5.0,
                palette.accent_selection.with_alpha(0.35),
                None,
                canvas,
            );
        }
        push_styled_polyline(
            self,
            line,
            if wire.selected { 2.5 } else { 1.8 },
            color,
            wire_pattern(wire.signal),
            canvas,
        );
        if (wire.amount - 1.0).abs() > 1.0e-3 {
            let middle = line[line.len() / 2];
            let text = format!("{:.2}", wire.amount);
            let width = self.text().layout(&text, TEXT_10, None).width();
            let plate = Rect::new(
                middle.x - width / 2.0 - 3.0,
                middle.y - 7.0,
                width + 6.0,
                14.0,
            );
            self.scene().push(Command::Rect {
                rect: plate,
                radius: 3.0,
                color: palette.surface_panel,
            });
            self.label(plate, &text, TEXT_10, palette.text_secondary, Align::Center);
        }
    }

    fn draw_node(&mut self, rect: Rect, node: &NodeView) {
        let palette = self.theme().palette;
        let accent = kind_color(self, node.kind);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: RADIUS_PANEL,
            color: palette.surface_raised,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, HEADER),
            radius: RADIUS_PANEL,
            color: palette.shell_base.mix(accent, 0.45),
        });
        scene.push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width: if node.selected { 2.0 } else { 1.0 },
            color: if node.selected {
                palette.accent_selection
            } else {
                palette.border_strong
            },
        });
        let ink = if node.enabled {
            palette.text_primary
        } else {
            palette.text_disabled
        };
        self.label(
            Rect::new(rect.x + SPACE_2, rect.y, rect.width - 2.0 * SPACE_2, HEADER),
            &node.name,
            TEXT_12.medium(),
            ink,
            Align::Start,
        );
    }

    fn draw_port(&mut self, center: Point, port: &PortView, output: bool, node: Rect) {
        let palette = self.theme().palette;
        let color = signal_color(self, port.signal, false);
        self.scene().push(Command::Circle {
            center,
            radius: PORT_RADIUS,
            color,
        });
        if !port.connected {
            self.scene().push(Command::Circle {
                center,
                radius: PORT_RADIUS - 1.5,
                color: palette.surface_raised,
            });
        }
        let width = (node.width / 2.0 - 12.0).max(0.0);
        let label = if output {
            Rect::new(center.x - 10.0 - width, center.y - 7.0, width, 14.0)
        } else {
            Rect::new(center.x + 10.0, center.y - 7.0, width, 14.0)
        };
        let align = if output { Align::End } else { Align::Start };
        self.label(label, &port.label, TEXT_10, palette.text_secondary, align);
    }

    fn graph_inspector(
        &mut self,
        rect: Rect,
        view: &GraphView,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) {
        let palette = self.theme().palette;
        let held = view
            .inspector
            .samples
            .get(state.asset_slot)
            .map(|row| row.identity);
        if state.assets.open && held != Some(state.asset_identity) {
            state.assets.open = false;
            self.menu(ASSET_MENU, view.assets, &mut state.assets);
        }
        let inner = inset(rect, SPACE_3, 0.0);
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, 1.0, rect.height),
            radius: 0.0,
            color: palette.border_subtle,
        });
        let (head, rest) = split_top(inner, BUTTON);
        let (add, title) = split_right(head, 84.0);
        self.label(
            title,
            &view.inspector.title,
            TEXT_13.medium(),
            palette.text_primary,
            Align::Start,
        );
        if self
            .action_button(
                ADD,
                add,
                "Add...",
                ButtonKind::Primary,
                !view.catalogue.is_empty(),
            )
            .clicked
        {
            state.add.open = true;
            state.add.anchor = add;
        }
        if state.add.open {
            let response = self.menu(ADD_MENU, view.catalogue, &mut state.add);
            if let Some(item) = response.chosen {
                actions.push(GraphAction::Add(item));
            }
            if response.chosen.is_some() || response.dismissed {
                state.add.open = false;
            }
        }
        let rest = inset(rest, 0.0, SPACE_2);
        let (foot, body) = split_bottom(rest, BUTTON);
        if let Some(wire) = &view.inspector.wire {
            self.wire_inspector(body, wire, state, actions);
        } else {
            self.node_controls(body, view, state, actions);
        }
        let (remove, disconnect) = split_left(foot, (foot.width / 2.0).floor() - SPACE_1);
        let disconnect = Rect::new(
            disconnect.x + 2.0 * SPACE_1,
            disconnect.y,
            (disconnect.width - 2.0 * SPACE_1).max(0.0),
            disconnect.height,
        );
        let wire_selected = view.inspector.wire.is_some();
        if self
            .action_button(
                REMOVE,
                remove,
                "Remove node",
                ButtonKind::Plain,
                view.inspector.can_remove && !wire_selected,
            )
            .clicked
        {
            actions.push(GraphAction::Remove);
        }
        let carried = view
            .nodes
            .iter()
            .position(|node| node.selected && movable(node))
            .filter(|_| !wire_selected);
        match carried {
            Some(node) => {
                let placed = stored(&view.nodes[node]).is_some();
                let reset = self.action_button(
                    RESET,
                    disconnect,
                    "Reset position",
                    ButtonKind::Plain,
                    placed,
                );
                if reset.clicked {
                    actions.push(GraphAction::ResetPosition {
                        node,
                        epoch: view.epoch,
                    });
                }
            }
            None => {
                let button = self.action_button(
                    DISCONNECT,
                    disconnect,
                    "Disconnect",
                    ButtonKind::Plain,
                    wire_selected,
                );
                if button.clicked {
                    actions.push(GraphAction::Disconnect);
                }
            }
        }
    }

    fn wire_inspector(
        &mut self,
        body: Rect,
        wire: &WireInspect,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) {
        let palette = self.theme().palette;
        let (line, rest) = split_top(body, TEXT_12.line_height);
        self.label(
            line,
            &format!("{}  to  {}", wire.from, wire.to),
            TEXT_12,
            palette.text_secondary,
            Align::Start,
        );
        let (caption, rest) = split_top(inset(rest, 0.0, SPACE_2), TEXT_11.line_height);
        self.label(caption, "Amount", TEXT_11, palette.text_muted, Align::Start);
        let (slider, rest) = split_top(inset(rest, 0.0, SPACE_1), 28.0);
        let unit = ((wire.amount.clamp(-1.0, 1.0)) + 1.0) / 2.0;
        let reply = self.slider(
            AMOUNT,
            slider,
            &Slider {
                value: unit,
                default: 1.0,
                bipolar: true,
                color: palette.accent_selection,
            },
        );
        for (phase, next_unit) in grip_steps(&mut state.amount_grip, (), unit, &reply) {
            actions.push(GraphAction::Amount {
                phase,
                value: (next_unit * 2.0 - 1.0).clamp(-1.0, 1.0),
            });
        }
        let shown = format!("{:+.2}", wire.amount);
        let (text, _) = split_top(rest, TEXT_12.line_height);
        self.label(
            text,
            &shown,
            TEXT_12.mono(),
            palette.text_primary,
            Align::Start,
        );
    }

    fn sample_slots(
        &mut self,
        body: Rect,
        view: &GraphView,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) -> Rect {
        let palette = self.theme().palette;
        let samples = &view.inspector.samples;
        if samples.is_empty() {
            return body;
        }
        let height = (samples.len() as f32 * SAMPLE_ROW).min(body.height);
        let (rows, rest) = split_top(body, height);
        self.push_clip(rows);
        for (index, sample) in samples.iter().enumerate() {
            let button = |base: u64| GRAPH.child(base + index as u64).child(sample.identity);
            let row = Rect::new(
                rows.x,
                rows.y + index as f32 * SAMPLE_ROW,
                rows.width,
                SAMPLE_ROW,
            );
            let (line, buttons) = split_top(row, TEXT_11.line_height + SPACE_1);
            let (name, ink) = match (&sample.file, sample.missing) {
                (Some(file), true) => (format!("{file} (file missing)"), palette.accent_record),
                (Some(file), false) => (file.clone(), palette.text_primary),
                (None, _) => ("empty".to_owned(), palette.text_muted),
            };
            self.label(
                line,
                &format!("{}: {name}", sample.label),
                TEXT_11,
                ink,
                Align::Start,
            );
            let third = ((buttons.width - 2.0 * SPACE_1) / 3.0).floor();
            let cell = |slot: f32| {
                inset(
                    Rect::new(
                        buttons.x + slot * (third + SPACE_1),
                        buttons.y,
                        third,
                        buttons.height,
                    ),
                    0.0,
                    2.0,
                )
            };
            let project = cell(0.0);
            if self
                .action_button(
                    button(USE),
                    project,
                    "Project...",
                    ButtonKind::Plain,
                    !view.assets.is_empty(),
                )
                .clicked
            {
                state.assets.open = true;
                state.assets.anchor = project;
                state.asset_slot = index;
                state.asset_identity = sample.identity;
            }
            if self
                .action_button(button(PICK), cell(1.0), "File...", ButtonKind::Plain, true)
                .clicked
            {
                actions.push(GraphAction::PickSample(index));
            }
            if self
                .action_button(
                    button(CLEAR),
                    cell(2.0),
                    "Clear",
                    ButtonKind::Plain,
                    sample.file.is_some(),
                )
                .clicked
            {
                actions.push(GraphAction::ClearSample(index));
            }
        }
        self.pop_clip();
        if state.assets.open {
            let response = self.menu(ASSET_MENU, view.assets, &mut state.assets);
            if let Some(asset) = response.chosen {
                actions.push(GraphAction::UseAsset {
                    slot: state.asset_slot,
                    asset,
                });
            }
            if response.chosen.is_some() || response.dismissed {
                state.assets.open = false;
            }
        }
        inset(rest, 0.0, SPACE_1)
    }

    fn node_controls(
        &mut self,
        body: Rect,
        view: &GraphView,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) {
        let palette = self.theme().palette;
        let body = self.sample_slots(body, view, state, actions);
        if view.inspector.controls.is_empty() {
            if view.inspector.samples.is_empty() {
                self.label(
                    body,
                    "Select a module to edit its parameters",
                    TEXT_12,
                    palette.text_muted,
                    Align::Center,
                );
            }
            return;
        }
        let per_row = ((body.width / KNOB_WIDTH).floor() as usize).max(1);
        self.push_clip(body);
        for (index, item) in view.inspector.controls.iter().enumerate() {
            let (column, line) = (index % per_row, index / per_row);
            let cell = Rect::new(
                body.x + column as f32 * KNOB_WIDTH,
                body.y + line as f32 * (KNOB_HEIGHT + 22.0),
                KNOB_WIDTH,
                KNOB_HEIGHT,
            );
            if cell.y > body.bottom() {
                break;
            }
            let control = &item.control;
            let knob = Knob {
                label: &control.label,
                value: control.value.clamp(0.0, 1.0),
                default: control.default.clamp(0.0, 1.0),
                bipolar: control.bipolar,
                modulation: None,
                display: &control.display,
                color: palette.accent_selection,
            };
            let reply = self.knob(GRAPH.child(KNOB + index as u64), cell, &knob);
            for (phase, value) in grip_steps(&mut state.grip, index, control.value, &reply) {
                actions.push(GraphAction::Param {
                    control: index,
                    phase,
                    value,
                });
            }
            let tag = Rect::new(cell.x + 6.0, cell.bottom() + 2.0, cell.width - 12.0, 18.0);
            if item.on_panel {
                self.label(tag, "On panel", TEXT_10, palette.text_muted, Align::Center);
            } else if self
                .action_button(
                    GRAPH.child(EXPOSE + index as u64),
                    tag,
                    "To panel",
                    ButtonKind::Plain,
                    true,
                )
                .clicked
            {
                actions.push(GraphAction::Expose(index));
            }
        }
        self.pop_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Modifiers, TextSystem};

    fn make_port(
        port: u32,
        label: &str,
        dir: PortDir,
        signal: Signal,
        connected_count: u16,
    ) -> PortView2 {
        PortView2 {
            port,
            label: label.to_owned(),
            dir,
            signal,
            rate: RateView::ControlBlock,
            poly: false,
            connected_count,
            max_inputs: Some(1),
        }
    }

    fn make_node(key: u64, name: &str, kind: GraphNodeKind, column: usize) -> NodeView2 {
        NodeView2 {
            key: NodeKey(key),
            name: name.to_owned(),
            detail: String::new(),
            kind,
            column,
            inputs: vec![make_port(0, "In", PortDir::Input, Signal::Audio, 0)],
            outputs: vec![make_port(0, "Out", PortDir::Output, Signal::Audio, 0)],
            selected: false,
            enabled: true,
            position: None,
            audio_rate: false,
            sample_and_hold: false,
            latency: None,
            cycle_cut: kind == GraphNodeKind::FeedbackDelay,
            cycle_cut_samples: (kind == GraphNodeKind::FeedbackDelay).then_some(32),
            diagnostic: None,
        }
    }

    #[test]
    fn n1_auto_sum_and_auto_split_detection_and_domain_guards() {
        let mut osc1 = make_node(1, "Osc A", GraphNodeKind::Module, 0);
        osc1.outputs[0].connected_count = 1;
        let osc2 = make_node(2, "Osc B", GraphNodeKind::Module, 0);
        let mut filter = make_node(3, "Filter", GraphNodeKind::Module, 1);
        filter.inputs[0].connected_count = 1;
        filter.inputs.push(PortView2 {
            port: 1,
            label: "Cutoff".to_owned(),
            dir: PortDir::Input,
            signal: Signal::Control,
            rate: RateView::ControlBlock,
            poly: false,
            connected_count: 0,
            max_inputs: None,
        });
        let midi_node = NodeView2 {
            inputs: vec![make_port(0, "MIDI", PortDir::Input, Signal::Event, 0)],
            outputs: vec![make_port(0, "MIDI", PortDir::Output, Signal::Event, 0)],
            ..make_node(4, "Arp", GraphNodeKind::Module, 0)
        };
        let fb = make_node(5, "Feedback", GraphNodeKind::FeedbackDelay, 1);
        let nodes = vec![osc1, osc2, filter, midi_node, fb];
        let wires = vec![WireView2 {
            key: WireKey(10),
            from: PortRef {
                node: NodeKey(1),
                port: 0,
            },
            to: PortRef {
                node: NodeKey(3),
                port: 0,
            },
            signal: Signal::Audio,
            rate: RateView::AudioRate,
            amount: 1.0,
            bipolar: false,
            selected: false,
            conversion: None,
        }];

        // Dropping Osc B -> occupied Filter Audio In triggers N1 Auto-Sum!
        let sum = evaluate_port_compat(
            &nodes,
            &wires,
            PortRef {
                node: NodeKey(2),
                port: 0,
            },
            PortRef {
                node: NodeKey(3),
                port: 0,
            },
            false,
        );
        assert_eq!(
            sum,
            PortCompat::OkInsertSum {
                target_node: NodeKey(3),
                target_port: 0,
                existing_wires: 1
            }
        );
        let preview = auto_insert_preview(
            Point::new(100.0, 50.0),
            Point::new(300.0, 50.0),
            PortRef {
                node: NodeKey(2),
                port: 0,
            },
            PortRef {
                node: NodeKey(3),
                port: 0,
            },
            sum,
        )
        .expect("Sum preview");
        assert_eq!(preview.kind, AutoInsertKind::Sum);
        assert_eq!(preview.label, "Will insert Sum");

        // Requesting split from occupied Osc A -> empty Feedback Audio In triggers N1 Auto-Split!
        let split = evaluate_port_compat(
            &nodes,
            &wires,
            PortRef {
                node: NodeKey(1),
                port: 0,
            },
            PortRef {
                node: NodeKey(5),
                port: 0,
            },
            true,
        );
        assert_eq!(
            split,
            PortCompat::OkInsertSplit {
                source_node: NodeKey(1),
                source_port: 0,
                existing_wires: 1
            }
        );

        // Audio -> Control auto-converts to AudioRateMod
        let ar = evaluate_port_compat(
            &nodes,
            &wires,
            PortRef {
                node: NodeKey(2),
                port: 0,
            },
            PortRef {
                node: NodeKey(3),
                port: 1,
            },
            false,
        );
        assert_eq!(ar, PortCompat::OkConvert(ConversionBadge::AudioRateMod));

        // Event -> Audio rejected
        let bad = evaluate_port_compat(
            &nodes,
            &wires,
            PortRef {
                node: NodeKey(4),
                port: 0,
            },
            PortRef {
                node: NodeKey(5),
                port: 0,
            },
            false,
        );
        assert!(!bad.is_allowed());

        // Self-loop rejected on regular module, allowed on cycle-cut FeedbackDelay
        assert!(!evaluate_port_compat(
            &nodes,
            &wires,
            PortRef {
                node: NodeKey(2),
                port: 0
            },
            PortRef {
                node: NodeKey(2),
                port: 0
            },
            false,
        )
        .is_allowed());
        assert!(evaluate_port_compat(
            &nodes,
            &wires,
            PortRef {
                node: NodeKey(5),
                port: 0
            },
            PortRef {
                node: NodeKey(5),
                port: 0
            },
            false,
        )
        .is_allowed());
    }

    #[test]
    fn graph_v2_double_click_suite_enters_nested_graph_while_module_only_selects() {
        let mut ui = Ui::new(TextSystem::bundled());
        let suite = make_node(10, "Warm Sub-Suite", GraphNodeKind::Suite, 0);
        let module = make_node(20, "Lowpass", GraphNodeKind::Module, 1);
        let nodes = vec![suite, module];
        let crumbs = vec![SuiteCrumb {
            device: DeviceKey(1),
            label: "Root Suite".to_owned(),
        }];
        let view = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &crumbs,
            nodes: &nodes,
            wires: &[],
            summary: None,
        };
        let mut state = GraphState2::default();
        let area = Rect::new(0.0, 0.0, 1000.0, 420.0);

        ui.begin_frame(1000, 420, 0.0, &[]);
        let first = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();

        // Double-click the Suite node -> emits EnterNestedGraph (`PageCrumb::DeviceGraph`)!
        let suite_pt = first.geometry.nodes[0].1.center();
        let click = |pt: Point| {
            [
                Event::PointerMoved(pt),
                Event::PointerPressed {
                    at: pt,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: pt },
            ]
        };
        ui.begin_frame(1000, 420, 0.1, &click(suite_pt));
        let tap1 = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            tap1.actions,
            vec![GraphAction2::SelectNodes {
                nodes: vec![NodeKey(10)],
                additive: false,
                epoch: 1
            }]
        );

        ui.begin_frame(1000, 420, 0.25, &click(suite_pt));
        let tap2 = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            tap2.actions,
            vec![GraphAction2::EnterNestedGraph {
                device: DeviceKey(1),
                node: NodeKey(10),
                suite_path: vec![NodeKey(10)],
                epoch: 1
            }]
        );

        // Double-click the leaf Module node -> stays SelectNodes (never EnterNestedGraph)
        let mod_pt = first.geometry.nodes[1].1.center();
        ui.begin_frame(1000, 420, 0.8, &click(mod_pt));
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        ui.begin_frame(1000, 420, 0.95, &click(mod_pt));
        let mod_dbl = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            mod_dbl.actions,
            vec![GraphAction2::SelectNodes {
                nodes: vec![NodeKey(20)],
                additive: false,
                epoch: 1
            }]
        );
    }

    #[test]
    fn graph_v2_marquee_select_multi_drag_and_wire_depth_pill_drag() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut n1 = make_node(1, "LFO", GraphNodeKind::Module, 0);
        n1.outputs[0].signal = Signal::Control;
        n1.outputs[0].connected_count = 1;
        n1.position = Some(Point::new(40.0, 40.0));
        let mut n2 = make_node(2, "Filter", GraphNodeKind::Module, 1);
        n2.inputs[0].signal = Signal::Control;
        n2.inputs[0].connected_count = 1;
        n2.position = Some(Point::new(260.0, 40.0));
        let mut nodes = vec![n1, n2];
        let wires = vec![WireView2 {
            key: WireKey(99),
            from: PortRef {
                node: NodeKey(1),
                port: 0,
            },
            to: PortRef {
                node: NodeKey(2),
                port: 0,
            },
            signal: Signal::Control,
            rate: RateView::ControlBlock,
            amount: 0.4,
            bipolar: true,
            selected: false,
            conversion: None,
        }];
        let mut state = GraphState2::default();
        let area = Rect::new(0.0, 0.0, 1000.0, 420.0);

        let view = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &nodes,
            wires: &wires,
            summary: None,
        };
        ui.begin_frame(1000, 420, 0.0, &[]);
        let first = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(first.geometry.wire_pills.len(), 1);

        // 1) Drag wire depth pill upward to increase modulation depth!
        let pill_center = first.geometry.wire_pills[0].1.center();
        let pill_up = Point::new(pill_center.x, pill_center.y - 28.0);
        ui.begin_frame(
            1000,
            420,
            0.1,
            &[
                Event::PointerMoved(pill_center),
                Event::PointerPressed {
                    at: pill_center,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();

        ui.begin_frame(1000, 420, 0.2, &[Event::PointerMoved(pill_up)]);
        let mid = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert!(mid.actions.iter().any(|a| matches!(
            a,
            GraphAction2::SetWireDepth {
                wire: WireKey(99),
                phase: ControlPhase::Begin | ControlPhase::Update,
                ..
            }
        )));

        ui.begin_frame(1000, 420, 0.3, &[Event::PointerReleased { at: pill_up }]);
        let ended = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert!(ended.actions.iter().any(|a| matches!(
            a,
            GraphAction2::SetWireDepth {
                wire: WireKey(99),
                phase: ControlPhase::End,
                amount,
                ..
            } if (*amount - 0.6).abs() < 1e-3
        )));

        // 2) Marquee drag across both nodes selects both!
        let m_from = Point::new(10.0, 40.0);
        let m_to = Point::new(500.0, 220.0);
        ui.begin_frame(
            1000,
            420,
            0.4,
            &[
                Event::PointerMoved(m_from),
                Event::PointerPressed {
                    at: m_from,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        ui.begin_frame(1000, 420, 0.5, &[Event::PointerMoved(m_to)]);
        let dragging = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert!(dragging.marquee.is_some());
        ui.begin_frame(1000, 420, 0.6, &[Event::PointerReleased { at: m_to }]);
        let selected = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(
            selected.actions,
            vec![GraphAction2::SelectNodes {
                nodes: vec![NodeKey(1), NodeKey(2)],
                additive: false,
                epoch: 1
            }]
        );

        // 3) Mark both selected and drag node 1 header -> moves BOTH nodes together!
        nodes[0].selected = true;
        nodes[1].selected = true;
        let view_sel = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &nodes,
            wires: &wires,
            summary: None,
        };
        ui.begin_frame(1000, 420, 0.7, &[]);
        let frame_sel = ui.graph_editor_v2(area, &view_sel, &mut state);
        ui.end_frame();
        let h1 = Point::new(
            frame_sel.geometry.nodes[0].1.center().x,
            frame_sel.geometry.nodes[0].1.y + 10.0,
        );
        let h1_dest = Point::new(h1.x + 32.0, h1.y + 16.0);
        ui.begin_frame(
            1000,
            420,
            0.8,
            &[
                Event::PointerMoved(h1),
                Event::PointerPressed {
                    at: h1,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.graph_editor_v2(area, &view_sel, &mut state);
        ui.end_frame();
        ui.begin_frame(1000, 420, 0.9, &[Event::PointerMoved(h1_dest)]);
        ui.graph_editor_v2(area, &view_sel, &mut state);
        ui.end_frame();
        ui.begin_frame(1000, 420, 1.0, &[Event::PointerReleased { at: h1_dest }]);
        let moved = ui.graph_editor_v2(area, &view_sel, &mut state);
        ui.end_frame();
        assert_eq!(
            moved.actions,
            vec![GraphAction2::MoveNodes {
                moves: vec![
                    NodeMove {
                        node: NodeKey(1),
                        from: Some(Point::new(40.0, 40.0)),
                        to: Point::new(72.0, 56.0),
                    },
                    NodeMove {
                        node: NodeKey(2),
                        from: Some(Point::new(260.0, 40.0)),
                        to: Point::new(292.0, 56.0),
                    },
                ],
                epoch: 1,
            }]
        );
    }

    #[test]
    fn graph_v2_ctrl_wheel_zooms_anchored_at_cursor() {
        let mut ui = Ui::new(TextSystem::bundled());
        let nodes = vec![make_node(1, "Osc", GraphNodeKind::Module, 0)];
        let view = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &nodes,
            wires: &[],
            summary: None,
        };
        let mut state = GraphState2::default();
        let area = Rect::new(0.0, 0.0, 1000.0, 420.0);

        ui.begin_frame(1000, 420, 0.0, &[]);
        let first = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        let canvas = first.geometry.canvas;
        let cursor = Point::new(canvas.x + 300.0, canvas.y + 180.0);
        let world_before = state.camera.screen_to_world(canvas, cursor);

        let ctrl = Modifiers {
            control: true,
            meta: cfg!(target_os = "macos"),
            ..Modifiers::default()
        };
        ui.begin_frame(
            1000,
            420,
            0.1,
            &[
                Event::PointerMoved(cursor),
                Event::Wheel {
                    at: cursor,
                    dx: 0.0,
                    dy: 3.0,
                    modifiers: ctrl,
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();

        assert!(state.camera.zoom > 1.3, "zoom={}", state.camera.zoom);
        let screen_after = state.camera.world_to_screen(canvas, world_before);
        assert!(
            (screen_after.x - cursor.x).abs() < 1e-2 && (screen_after.y - cursor.y).abs() < 1e-2,
            "cursor anchor drifted: before={cursor:?} after={screen_after:?}"
        );
        let geom = graph_geometry_v2(area, &nodes, state.camera);
        assert_eq!(geom.nodes.len(), 1);
        assert!((geom.nodes[0].1.width - NODE_WIDTH * state.camera.zoom).abs() < 1e-3);
    }

    #[test]
    fn graph_v2_wire_drop_onto_occupied_audio_input_previews_and_emits_auto_sum() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut osc1 = make_node(1, "Osc 1", GraphNodeKind::Module, 0);
        osc1.outputs[0].connected_count = 1;
        osc1.position = Some(Point::new(20.0, 20.0));
        let mut osc2 = make_node(2, "Osc 2", GraphNodeKind::Module, 0);
        osc2.position = Some(Point::new(20.0, 120.0));
        let mut filter = make_node(3, "Filter", GraphNodeKind::Module, 1);
        filter.inputs[0].connected_count = 1;
        filter.position = Some(Point::new(260.0, 70.0));
        let nodes = vec![osc1, osc2, filter];
        let wires = vec![WireView2 {
            key: WireKey(1),
            from: PortRef {
                node: NodeKey(1),
                port: 0,
            },
            to: PortRef {
                node: NodeKey(3),
                port: 0,
            },
            signal: Signal::Audio,
            rate: RateView::AudioRate,
            amount: 1.0,
            bipolar: false,
            selected: false,
            conversion: None,
        }];
        let view = GraphView2 {
            epoch: 4,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &nodes,
            wires: &wires,
            summary: None,
        };
        let mut state = GraphState2::default();
        let area = Rect::new(0.0, 0.0, 1000.0, 420.0);

        ui.begin_frame(1000, 420, 0.0, &[]);
        let first = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();

        let from_pt = first
            .geometry
            .ports
            .iter()
            .find(|(r, d, _)| {
                *d == PortDir::Output
                    && *r
                        == PortRef {
                            node: NodeKey(2),
                            port: 0,
                        }
            })
            .expect("osc2 out")
            .2;
        let to_pt = first
            .geometry
            .ports
            .iter()
            .find(|(r, d, _)| {
                *d == PortDir::Input
                    && *r
                        == PortRef {
                            node: NodeKey(3),
                            port: 0,
                        }
            })
            .expect("filter in")
            .2;

        // Drag from Osc 2 output over occupied Filter audio input -> live N1 Sum preview!
        ui.begin_frame(
            1000,
            420,
            0.1,
            &[
                Event::PointerMoved(from_pt),
                Event::PointerPressed {
                    at: from_pt,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();

        ui.begin_frame(1000, 420, 0.2, &[Event::PointerMoved(to_pt)]);
        let hovering = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        let preview = hovering
            .auto_insert_preview
            .expect("expected inline N1 Sum ghost preview");
        assert_eq!(preview.kind, AutoInsertKind::Sum);
        assert_eq!(preview.label, "Will insert Sum");

        ui.begin_frame(1000, 420, 0.3, &[Event::PointerReleased { at: to_pt }]);
        let dropped = ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert!(matches!(
            dropped.actions.as_slice(),
            [GraphAction2::ConnectAutoInsert {
                kind: AutoInsertKind::Sum,
                from: PortRef {
                    node: NodeKey(2),
                    port: 0
                },
                to: PortRef {
                    node: NodeKey(3),
                    port: 0
                },
                epoch: 4,
                ..
            }]
        ));
    }

    #[test]
    fn push_styled_polyline_clips_extreme_nodes_and_guards_non_finite_pan() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut left = make_node(1, "FarLeft", GraphNodeKind::Module, 0);
        left.outputs[0].signal = Signal::Control;
        left.position = Some(Point::new(-crate::views::graph_move::POSITION_LIMIT, 0.0));
        let mut right = make_node(2, "FarRight", GraphNodeKind::Module, 1);
        right.inputs[0].signal = Signal::Control;
        right.position = Some(Point::new(crate::views::graph_move::POSITION_LIMIT, 0.0));
        let nodes = vec![left, right];
        let wires = vec![WireView2 {
            key: WireKey(1),
            from: PortRef {
                node: NodeKey(1),
                port: 0,
            },
            to: PortRef {
                node: NodeKey(2),
                port: 0,
            },
            signal: Signal::Control,
            rate: RateView::ControlBlock,
            amount: 0.5,
            bipolar: true,
            selected: false,
            conversion: None,
        }];
        let view = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &nodes,
            wires: &wires,
            summary: None,
        };
        let mut state = GraphState2::default();
        state.camera.zoom = 2.0;
        state.camera.pan = Point::new(f32::INFINITY, f32::NAN);
        let area = Rect::new(0.0, 0.0, 1000.0, 420.0);

        ui.begin_frame(1000, 420, 0.0, &[]);
        let _ = ui.graph_editor_v2(area, &view, &mut state);
        // Direct non-finite polyline must also return immediately without looping.
        push_styled_polyline(
            &mut ui,
            &[Point::new(0.0, 0.0), Point::new(f32::INFINITY, 10.0)],
            2.0,
            Color::rgb(0xFF, 0xFF, 0xFF),
            Some((2.5, 4.5)),
            area,
        );
        let scene = ui.end_frame();
        assert!(state.camera.pan.x.is_finite() && state.camera.pan.y.is_finite());
        assert!(
            scene.commands().len() < 4000,
            "wire polyline command count exploded: {}",
            scene.commands().len()
        );
    }

    #[test]
    fn graph_v2_f_shortcut_respects_keyboard_focus_and_modifiers() {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut n1 = make_node(1, "Osc", GraphNodeKind::Module, 0);
        n1.position = Some(Point::new(300.0, 200.0));
        let nodes = vec![n1];
        let view = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &nodes,
            wires: &[],
            summary: None,
        };
        let mut state = GraphState2::default();
        state.camera.pan = Point::new(-500.0, -500.0);
        state.camera.zoom = 0.5;
        let area = Rect::new(0.0, 0.0, 1000.0, 420.0);

        let center = Point::new(500.0, 210.0);
        ui.begin_frame(1000, 420, 0.0, &[Event::PointerMoved(center)]);
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        let initial_cam = state.camera;

        // Ctrl+F must NOT hijack camera!
        ui.begin_frame(
            1000,
            420,
            0.1,
            &[
                Event::PointerMoved(center),
                Event::Key {
                    key: Key::F,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers {
                        control: true,
                        ..Modifiers::default()
                    },
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(state.camera, initial_cam, "Ctrl+F must not reframe graph");

        // Plain F while another widget holds keyboard focus must NOT hijack camera!
        let text_field = WidgetId::new("search-field");
        ui.focus(text_field);
        ui.begin_frame(
            1000,
            420,
            0.2,
            &[
                Event::PointerMoved(center),
                Event::Key {
                    key: Key::F,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_eq!(state.camera, initial_cam, "focused text input must block F");

        // Blur focus -> plain F while hovered reframes the graph!
        ui.blur();
        ui.begin_frame(
            1000,
            420,
            0.3,
            &[
                Event::PointerMoved(center),
                Event::Key {
                    key: Key::F,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        ui.graph_editor_v2(area, &view, &mut state);
        ui.end_frame();
        assert_ne!(
            state.camera, initial_cam,
            "plain F when free must frame nodes"
        );
    }

    #[test]
    fn graph_v2_dot_grid_scales_spacing_without_mid_canvas_truncation() {
        let mut ui = Ui::new(TextSystem::bundled());
        let view = GraphView2 {
            epoch: 1,
            device: DeviceKey(1),
            suite_path: &[],
            crumbs: &[],
            nodes: &[],
            wires: &[],
            summary: None,
        };
        let mut state = GraphState2::default();
        let area = Rect::new(0.0, 0.0, 1280.0, 720.0);
        ui.begin_frame(1280, 720, 0.0, &[]);
        let out = ui.graph_editor_v2(area, &view, &mut state);
        let scene = ui.end_frame();

        let dot_rects: Vec<Rect> = scene
            .commands()
            .iter()
            .filter_map(|cmd| match cmd {
                Command::Rect { rect, .. }
                    if (rect.width - 1.5).abs() < 1e-3 && (rect.height - 1.5).abs() < 1e-3 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert!(!dot_rects.is_empty());
        assert!(dot_rects.len() <= 1200);
        let max_y = dot_rects
            .iter()
            .map(|r| r.y)
            .fold(f32::NEG_INFINITY, f32::max);
        let max_x = dot_rects
            .iter()
            .map(|r| r.x)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_y > out.geometry.canvas.bottom() - 80.0,
            "dot grid truncated vertically at y={max_y} (bottom={})",
            out.geometry.canvas.bottom()
        );
        assert!(
            max_x > out.geometry.canvas.right() - 80.0,
            "dot grid truncated horizontally at x={max_x} (right={})",
            out.geometry.canvas.right()
        );
    }

    #[test]
    fn graph_bundled_geist_glyphs_have_zero_missing_glyphs() {
        let mut text = TextSystem::bundled();
        for sample in [
            Signal::Audio.glyph(),
            Signal::Control.glyph(),
            Signal::Event.glyph(),
            "Cut",
            "Cut 64s",
            &format_wire_depth_pill(0.5, true, Signal::Control),
            &format_wire_depth_pill(0.5, false, Signal::Control),
            "Root Suite \u{203A}",
        ] {
            for style in [TEXT_10, TEXT_10.mono(), TEXT_12.medium()] {
                let layout = text.layout(sample, style, None);
                assert_eq!(
                    layout.missing_glyphs(),
                    0,
                    "missing glyph in graph sample {sample:?} under {style:?}"
                );
            }
        }
    }
}
