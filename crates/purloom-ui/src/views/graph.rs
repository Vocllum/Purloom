use purloom_gfx::{Color, Command, Point, Rect};

use super::graph_move::{limit_pan, movable, pan_range, room, stored, Carry};
use super::touch::{Pad, Stroke};
use super::{ControlPhase, ControlView};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{
    ACCENT_RECORD, ACCENT_SELECTION, BORDER_STRONG, BORDER_SUBTLE, RADIUS_CONTROL, RADIUS_PANEL,
    SHELL_BASE, SHELL_INSET, SPACE_1, SPACE_2, SPACE_3, SURFACE_PANEL, SURFACE_RAISED, TEXT_10,
    TEXT_11, TEXT_12, TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    TRACK_DRUMS, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_MASTER, TRACK_TEXTURE, TRACK_VOCAL,
};
use crate::{
    Align, ButtonKind, CursorIcon, Knob, MenuItem, MenuState, Response, Slider, Ui, WidgetId,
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
pub(super) const PAN_LIMIT: f32 = 20_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Audio,
    Control,
    Event,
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

#[derive(Clone, Copy, Debug, PartialEq)]
struct Grip {
    control: usize,
    last: f32,
    reset: bool,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphState {
    pad: Pad,
    pub pan: Point,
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
    grip: Option<Grip>,
    amount_held: bool,
    epoch: u64,
    discard: bool,
    lifted: Option<(usize, Point)>,
    landed: Option<(usize, Point)>,
}

impl GraphState {
    pub fn release(&mut self) {
        self.grab = None;
        self.rubber = None;
        self.last = None;
        self.grip = None;
        self.amount_held = false;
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
        self.grab.is_some() || self.grip.is_some() || self.amount_held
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

fn signal_color(signal: Signal) -> Color {
    match signal {
        Signal::Audio => TRACK_DRUMS,
        Signal::Control => TRACK_GUITAR,
        Signal::Event => TRACK_VOCAL,
    }
}

fn kind_color(kind: NodeKind) -> Color {
    match kind {
        NodeKind::Module => TRACK_INSTRUMENTS,
        NodeKind::Suite => TRACK_TEXTURE,
        NodeKind::Source | NodeKind::Sink => TRACK_MASTER,
    }
}

fn node_height(node: &NodeView) -> f32 {
    let rows = node.inputs.len().max(node.outputs.len()).max(1);
    HEADER + rows as f32 * PORT_ROW + 8.0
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

fn node_rect(origin: Point, nodes: &[NodeView], places: &[Point], index: usize) -> Rect {
    Rect::new(
        origin.x + places[index].x,
        origin.y + places[index].y,
        NODE_WIDTH,
        node_height(&nodes[index]),
    )
}

fn port_center(rect: Rect, row: usize, output: bool) -> Point {
    let y = rect.y + HEADER + row as f32 * PORT_ROW + PORT_ROW / 2.0 + 2.0;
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

fn knob_phase(
    grip: &mut Option<Grip>,
    index: usize,
    current: f32,
    reply: &Response,
    out: &mut Vec<GraphAction>,
) {
    let param = |phase, value| GraphAction::Param {
        control: index,
        phase,
        value,
    };
    if let Some(held) = grip.filter(|held| held.control == index) {
        let end = reply.changed.unwrap_or(held.last);
        if reply.drag_cancelled || (!reply.active && !reply.drag_started && !reply.drag_ended) {
            if !held.reset {
                out.push(param(ControlPhase::Cancel, held.last));
            }
            *grip = None;
        } else if reply.drag_ended {
            if !held.reset {
                out.push(param(ControlPhase::End, end));
            }
            *grip = None;
        } else if let Some(value) = reply.changed.filter(|_| !held.reset) {
            *grip = Some(Grip {
                last: value,
                ..held
            });
            out.push(param(ControlPhase::Update, value));
        }
        return;
    }
    if grip.is_some() {
        return;
    }
    if reply.drag_started {
        if reply.double_clicked {
            if let Some(value) = reply.changed {
                out.push(param(ControlPhase::Instant, value));
            }
            if reply.active && !reply.drag_ended {
                *grip = Some(Grip {
                    control: index,
                    last: current,
                    reset: true,
                });
            }
            return;
        }
        out.push(param(ControlPhase::Begin, current));
        if reply.drag_cancelled {
            out.push(param(ControlPhase::Cancel, current));
        } else if reply.drag_ended && !reply.active {
            out.push(param(ControlPhase::End, reply.changed.unwrap_or(current)));
        } else {
            if let Some(value) = reply.changed {
                out.push(param(ControlPhase::Update, value));
            }
            *grip = Some(Grip {
                control: index,
                last: reply.changed.unwrap_or(current),
                reset: false,
            });
        }
        return;
    }
    if let Some(value) = reply.changed {
        out.push(param(ControlPhase::Instant, value));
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

impl Ui {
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
        self.scene().push(Command::Rect {
            rect: canvas,
            radius: RADIUS_CONTROL,
            color: SHELL_INSET,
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
            state.pan.x += wheel.x * crate::SCROLL_LINE_PIXELS;
            state.pan.y += wheel.y * crate::SCROLL_LINE_PIXELS;
            state.pan = limit_pan(state.pan, range);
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
            self.draw_wire(&line, wire);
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
                        color: ACCENT_SELECTION,
                    });
                }
            }
        }
        if view.nodes.is_empty() {
            self.label(
                canvas,
                "This suite has no modules yet",
                TEXT_12,
                TEXT_MUTED,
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

    fn draw_wire(&mut self, line: &[Point], wire: &WireView) {
        let color = signal_color(wire.signal);
        for pair in line.windows(2) {
            if wire.selected {
                self.scene().push(Command::Line {
                    from: pair[0],
                    to: pair[1],
                    width: 5.0,
                    color: ACCENT_SELECTION.with_alpha(0.35),
                });
            }
            self.scene().push(Command::Line {
                from: pair[0],
                to: pair[1],
                width: if wire.selected { 2.5 } else { 1.8 },
                color,
            });
        }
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
                color: SURFACE_PANEL,
            });
            self.label(plate, &text, TEXT_10, TEXT_SECONDARY, Align::Center);
        }
    }

    fn draw_node(&mut self, rect: Rect, node: &NodeView) {
        let accent = kind_color(node.kind);
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: RADIUS_PANEL,
            color: SURFACE_RAISED,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, rect.width, HEADER),
            radius: RADIUS_PANEL,
            color: SHELL_BASE.mix(accent, 0.45),
        });
        scene.push(Command::Outline {
            rect,
            radius: RADIUS_PANEL,
            width: if node.selected { 2.0 } else { 1.0 },
            color: if node.selected {
                ACCENT_SELECTION
            } else {
                BORDER_STRONG
            },
        });
        let ink = if node.enabled {
            TEXT_PRIMARY
        } else {
            TEXT_DISABLED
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
        let color = signal_color(port.signal);
        self.scene().push(Command::Circle {
            center,
            radius: PORT_RADIUS,
            color,
        });
        if !port.connected {
            self.scene().push(Command::Circle {
                center,
                radius: PORT_RADIUS - 1.5,
                color: SURFACE_RAISED,
            });
        }
        let width = (node.width / 2.0 - 12.0).max(0.0);
        let label = if output {
            Rect::new(center.x - 10.0 - width, center.y - 7.0, width, 14.0)
        } else {
            Rect::new(center.x + 10.0, center.y - 7.0, width, 14.0)
        };
        let align = if output { Align::End } else { Align::Start };
        self.label(label, &port.label, TEXT_10, TEXT_SECONDARY, align);
    }

    fn graph_inspector(
        &mut self,
        rect: Rect,
        view: &GraphView,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) {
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
            color: BORDER_SUBTLE,
        });
        let (head, rest) = split_top(inner, BUTTON);
        let (add, title) = split_right(head, 84.0);
        self.label(
            title,
            &view.inspector.title,
            TEXT_13.medium(),
            TEXT_PRIMARY,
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
        let (line, rest) = split_top(body, TEXT_12.line_height);
        self.label(
            line,
            &format!("{}  to  {}", wire.from, wire.to),
            TEXT_12,
            TEXT_SECONDARY,
            Align::Start,
        );
        let (caption, rest) = split_top(inset(rest, 0.0, SPACE_2), TEXT_11.line_height);
        self.label(caption, "Amount", TEXT_11, TEXT_MUTED, Align::Start);
        let (slider, rest) = split_top(inset(rest, 0.0, SPACE_1), 28.0);
        let unit = ((wire.amount.clamp(-1.0, 1.0)) + 1.0) / 2.0;
        let reply = self.slider(
            AMOUNT,
            slider,
            &Slider {
                value: unit,
                default: 1.0,
                bipolar: true,
                color: ACCENT_SELECTION,
            },
        );
        let mut found = Vec::new();
        amount_phase(&mut state.amount_held, wire.amount, &reply, &mut found);
        actions.extend(found);
        let shown = format!("{:+.2}", wire.amount);
        let (text, _) = split_top(rest, TEXT_12.line_height);
        self.label(text, &shown, TEXT_12.mono(), TEXT_PRIMARY, Align::Start);
    }

    fn sample_slots(
        &mut self,
        body: Rect,
        view: &GraphView,
        state: &mut GraphState,
        actions: &mut Vec<GraphAction>,
    ) -> Rect {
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
                (Some(file), true) => (format!("{file} (file missing)"), ACCENT_RECORD),
                (Some(file), false) => (file.clone(), TEXT_PRIMARY),
                (None, _) => ("empty".to_owned(), TEXT_MUTED),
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
        let body = self.sample_slots(body, view, state, actions);
        if view.inspector.controls.is_empty() {
            if view.inspector.samples.is_empty() {
                self.label(
                    body,
                    "Select a module to edit its parameters",
                    TEXT_12,
                    TEXT_MUTED,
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
                color: ACCENT_SELECTION,
            };
            let reply = self.knob(GRAPH.child(KNOB + index as u64), cell, &knob);
            knob_phase(&mut state.grip, index, control.value, &reply, actions);
            let tag = Rect::new(cell.x + 6.0, cell.bottom() + 2.0, cell.width - 12.0, 18.0);
            if item.on_panel {
                self.label(tag, "On panel", TEXT_10, TEXT_MUTED, Align::Center);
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

fn amount_phase(held: &mut bool, current: f32, reply: &Response, out: &mut Vec<GraphAction>) {
    let value = |unit: f32| unit * 2.0 - 1.0;
    let action = |phase, value| GraphAction::Amount { phase, value };
    if reply.drag_started && reply.double_clicked {
        if let Some(unit) = reply.changed {
            out.push(action(ControlPhase::Instant, value(unit)));
        }
        return;
    }
    if reply.drag_started {
        out.push(action(ControlPhase::Begin, current));
        *held = true;
    }
    if *held {
        if reply.drag_cancelled {
            out.push(action(ControlPhase::Cancel, current));
            *held = false;
        } else if reply.drag_ended || !reply.active {
            let end = reply.changed.map_or(current, value);
            out.push(action(ControlPhase::End, end));
            *held = false;
        } else if let Some(unit) = reply.changed {
            out.push(action(ControlPhase::Update, value(unit)));
        }
    } else if let Some(unit) = reply.changed {
        out.push(action(ControlPhase::Instant, value(unit)));
    }
}
