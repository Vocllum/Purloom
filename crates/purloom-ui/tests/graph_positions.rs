mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::SURFACE_RAISED;
use purloom_ui::views::{
    graph_geometry, graph_port, GraphAction, GraphGeometry, GraphState, GraphView, Inspector,
    NodeKind, NodeView, PortView, Signal, WireInspect, WireView,
};
use purloom_ui::{Event, Modifiers};

const AREA: Rect = Rect::new(0.0, 0.0, 1100.0, 420.0);
const PAD: f32 = 16.0;
const NODE_WIDTH: f32 = 150.0;
const LOWPASS: usize = 2;

fn port(label: &str) -> PortView {
    PortView {
        label: label.to_owned(),
        signal: Signal::Audio,
        connected: true,
    }
}

fn node(name: &str, kind: NodeKind, column: usize, inputs: &[&str], outputs: &[&str]) -> NodeView {
    NodeView {
        name: name.to_owned(),
        detail: String::new(),
        kind,
        column,
        inputs: inputs.iter().map(|label| port(label)).collect(),
        outputs: outputs.iter().map(|label| port(label)).collect(),
        selected: false,
        enabled: true,
        position: None,
    }
}

fn wire(from: (usize, usize), to: (usize, usize)) -> WireView {
    WireView {
        from,
        to,
        amount: 1.0,
        selected: false,
        signal: Signal::Audio,
    }
}

struct Sheet {
    rig: Rig,
    state: GraphState,
    nodes: Vec<NodeView>,
    wires: Vec<WireView>,
    inspector: Inspector,
    epoch: u64,
    scene: Option<Scene>,
}

impl Sheet {
    fn new() -> Self {
        let nodes = vec![
            node("Suite inputs", NodeKind::Source, 0, &[], &["notes"]),
            node("Osc", NodeKind::Module, 1, &["Pitch"], &["Output"]),
            node(
                "Lowpass",
                NodeKind::Module,
                2,
                &["Input", "Cutoff"],
                &["Output"],
            ),
            node("Suite outputs", NodeKind::Sink, 3, &["Audio"], &[]),
        ];
        let mut sheet = Self {
            rig: Rig::sized((1100, 420)),
            state: GraphState::default(),
            nodes,
            wires: vec![
                wire((0, 0), (1, 0)),
                wire((1, 0), (2, 0)),
                wire((2, 0), (3, 0)),
            ],
            inspector: Inspector {
                title: "Lowpass".to_owned(),
                can_remove: true,
                ..Inspector::default()
            },
            epoch: 1,
            scene: None,
        };
        sheet.draw(&[]);
        sheet
    }

    fn draw(&mut self, events: &[Event]) -> Vec<GraphAction> {
        let view = GraphView {
            nodes: &self.nodes,
            wires: &self.wires,
            inspector: &self.inspector,
            catalogue: &[],
            assets: &[],
            epoch: self.epoch,
        };
        let state = &mut self.state;
        let (actions, scene) = self
            .rig
            .frame(events, |ui| ui.graph_editor(AREA, &view, state));
        self.scene = Some(scene);
        actions
    }

    fn geometry(&self) -> GraphGeometry {
        graph_geometry(AREA, &self.nodes, self.state.pan)
    }

    fn origin(&self) -> Point {
        let canvas = self.geometry().canvas;
        at(
            canvas.x + PAD + self.state.pan.x,
            canvas.y + PAD + self.state.pan.y,
        )
    }

    fn header(&self, index: usize) -> Point {
        let rect = self.geometry().nodes[index];
        at(rect.center().x, rect.y + 11.0)
    }

    fn body(&self, index: usize) -> Point {
        let rect = self.geometry().nodes[index];
        at(rect.center().x, rect.y + 32.0)
    }

    fn go(&mut self, point: Point) -> Vec<GraphAction> {
        self.draw(&[Event::PointerMoved(point)])
    }

    fn press(&mut self, point: Point) -> Vec<GraphAction> {
        self.go(point);
        self.draw(&[Event::PointerPressed {
            at: point,
            modifiers: Modifiers::default(),
        }])
    }

    fn release(&mut self, point: Point) -> Vec<GraphAction> {
        self.draw(&[Event::PointerReleased { at: point }])
    }

    fn gesture(&mut self, points: &[Point]) -> Vec<GraphAction> {
        let mut all = self.press(points[0]);
        for point in &points[1..] {
            all.extend(self.go(*point));
        }
        all.extend(self.release(*points.last().unwrap()));
        all.extend(self.draw(&[]));
        all
    }

    fn tap(&mut self, point: Point) -> Vec<GraphAction> {
        self.gesture(&[point, point])
    }

    fn wheel(&mut self, dx: f32, dy: f32) {
        let over = self.geometry().canvas.center();
        self.go(over);
        self.draw(&[Event::Wheel {
            at: over,
            dx,
            dy,
            modifiers: Modifiers::default(),
        }]);
        self.draw(&[]);
    }

    fn scene(&self) -> &Scene {
        self.scene.as_ref().expect("a drawn frame")
    }
}

fn circles(scene: &Scene) -> Vec<Point> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Circle { center, radius, .. } if *radius == 4.0 => Some(*center),
            _ => None,
        })
        .collect()
}

fn line_ends(scene: &Scene) -> Vec<Point> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Line { from, to, .. } => Some([*from, *to]),
            _ => None,
        })
        .flatten()
        .collect()
}

fn moves(actions: &[GraphAction]) -> Vec<(usize, Option<Point>, Point)> {
    actions
        .iter()
        .filter_map(|action| match action {
            GraphAction::Move { node, from, to, .. } => Some((*node, *from, *to)),
            _ => None,
        })
        .collect()
}

fn shifted(rect: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height)
}

#[test]
fn a_header_drag_previews_the_node_with_its_ports_and_wires_and_commits_once_on_release() {
    let mut sheet = Sheet::new();
    let rect = sheet.geometry().nodes[LOWPASS];
    let from = sheet.header(LOWPASS);
    let to = at(from.x + 60.0, from.y + 40.0);
    let mut seen = sheet.press(from);
    seen.extend(sheet.go(at(from.x + 30.0, from.y + 20.0)));
    seen.extend(sheet.go(to));
    assert!(sheet.state.moving() && sheet.state.holding());
    assert_eq!(
        sheet.state.preview(),
        Some((LOWPASS, at(412.0 + 60.0, 40.0)))
    );
    assert_eq!(
        seen,
        vec![GraphAction::Select(Some(LOWPASS))],
        "the press selects and nothing is committed while the pointer is down"
    );

    let lifted = shifted(rect, 60.0, 40.0);
    let drawn = circles(sheet.scene());
    for (row, output) in [(0, false), (1, false), (0, true)] {
        assert!(
            drawn.contains(&graph_port(lifted, row, output)),
            "{row} {output}"
        );
        assert!(
            !drawn.contains(&graph_port(rect, row, output)),
            "{row} {output}"
        );
    }
    let ends = line_ends(sheet.scene());
    assert!(
        ends.contains(&graph_port(lifted, 0, false)),
        "the wire into it follows"
    );
    assert!(
        ends.contains(&graph_port(lifted, 0, true)),
        "the wire out of it follows"
    );
    assert!(!ends.contains(&graph_port(rect, 0, false)));

    let released = sheet.release(to);
    assert_eq!(
        released,
        vec![GraphAction::Move {
            node: LOWPASS,
            from: None,
            to: at(472.0, 40.0),
            epoch: 1,
        }]
    );
    assert!(
        circles(sheet.scene()).contains(&graph_port(lifted, 0, true)),
        "the frame of the release still draws the dropped place"
    );
    assert!(sheet.draw(&[]).is_empty());
    assert!(!sheet.state.moving() && !sheet.state.holding());
    assert_eq!(sheet.state.preview(), None);

    sheet.nodes[LOWPASS].position = Some(at(472.0, 40.0));
    sheet.draw(&[]);
    assert_eq!(sheet.geometry().nodes[LOWPASS], lifted);
    assert!(circles(sheet.scene()).contains(&graph_port(lifted, 0, true)));
}

#[test]
fn a_click_in_place_only_selects_and_a_drag_that_returns_to_its_start_commits_nothing() {
    let mut sheet = Sheet::new();
    let header = sheet.header(LOWPASS);
    assert_eq!(sheet.tap(header), vec![GraphAction::Select(Some(LOWPASS))]);

    sheet.nodes[LOWPASS].selected = true;
    sheet.draw(&[]);
    let away = at(header.x + 80.0, header.y + 30.0);
    let seen = sheet.gesture(&[header, away, header]);
    assert!(
        seen.is_empty(),
        "a selected node reselects nothing: {seen:?}"
    );
    assert!(!sheet.state.moving());

    let tiny = at(header.x + 2.0, header.y + 1.0);
    assert_eq!(
        sheet.gesture(&[header, tiny]),
        vec![GraphAction::Select(Some(LOWPASS))],
        "a move below the drag threshold is still a click"
    );
}

#[test]
fn a_press_on_a_boundary_header_or_a_node_body_pans_the_canvas_and_moves_nothing() {
    let mut sheet = Sheet::new();
    for press in [sheet.header(0), sheet.body(LOWPASS), sheet.header(3)] {
        let seen = sheet.gesture(&[press, at(press.x - 30.0, press.y - 20.0)]);
        assert!(seen.is_empty(), "{seen:?}");
        assert!(sheet.state.pan.x < 0.0 && sheet.state.pan.y < 0.0);
        sheet.state.pan = at(0.0, 0.0);
        sheet.draw(&[]);
    }
}

#[test]
fn a_port_drag_still_wires_and_a_stored_position_moves_the_port_with_its_node() {
    let mut sheet = Sheet::new();
    sheet.nodes[1].position = Some(at(300.0, 150.0));
    sheet.draw(&[]);
    let rects = sheet.geometry().nodes;
    let from = graph_port(rects[1], 0, true);
    let to = graph_port(rects[LOWPASS], 1, false);
    let seen = sheet.gesture(&[from, at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0), to]);
    assert_eq!(
        seen,
        vec![GraphAction::Connect {
            from: (1, 0),
            to: (LOWPASS, 1),
            epoch: 1,
        }]
    );
}

#[test]
fn a_stored_position_replaces_the_automatic_place_and_the_rest_keep_theirs() {
    let mut sheet = Sheet::new();
    sheet
        .nodes
        .push(node("Extra", NodeKind::Module, 1, &["In"], &["Out"]));
    let baseline = sheet.geometry();
    sheet.nodes[1].position = Some(at(300.0, 200.0));
    sheet.nodes[0].position = Some(at(5.0, 5.0));
    sheet.nodes[3].position = Some(at(7.0, 7.0));
    let placed = sheet.geometry();
    let origin = sheet.origin();
    assert_eq!(
        placed.nodes[1],
        Rect::new(
            origin.x + 300.0,
            origin.y + 200.0,
            NODE_WIDTH,
            baseline.nodes[1].height
        )
    );
    for index in [0, 2, 3, 4] {
        assert_eq!(
            placed.nodes[index], baseline.nodes[index],
            "node {index}: the boundary groups stay automatic and a positioned node keeps its slot in the stack"
        );
    }
    sheet.state.pan = at(-40.0, -25.0);
    let panned = sheet.geometry();
    assert_eq!(panned.nodes[1], shifted(placed.nodes[1], -40.0, -25.0));
}

#[test]
fn a_drag_keeps_the_node_inside_the_canvas_margin_and_never_further_out_than_it_started() {
    let mut sheet = Sheet::new();
    let canvas = sheet.geometry().canvas;
    let height = sheet.geometry().nodes[LOWPASS].height;
    let farthest = at(
        canvas.width - 2.0 * PAD - NODE_WIDTH,
        canvas.height - 2.0 * PAD - height,
    );

    let header = sheet.header(LOWPASS);
    let seen = sheet.gesture(&[header, at(2_000.0, 2_000.0)]);
    assert_eq!(moves(&seen), vec![(LOWPASS, None, farthest)]);

    sheet.nodes[LOWPASS].position = Some(farthest);
    sheet.draw(&[]);
    let header = sheet.header(LOWPASS);
    let seen = sheet.gesture(&[header, at(-500.0, -500.0)]);
    assert_eq!(moves(&seen), vec![(LOWPASS, Some(farthest), at(0.0, 0.0))]);

    sheet.nodes[LOWPASS].position = Some(at(700.0, 100.0));
    sheet.draw(&[]);
    let header = sheet.header(LOWPASS);
    let outward = sheet.gesture(&[header, at(header.x + 100.0, header.y + 30.0)]);
    assert_eq!(
        moves(&outward),
        vec![(LOWPASS, Some(at(700.0, 100.0)), at(700.0, 130.0))],
        "it stays at x 700 and only follows the pointer on the axis that has room"
    );
    let inward = sheet.gesture(&[header, at(header.x - 50.0, header.y)]);
    assert_eq!(
        moves(&inward),
        vec![(LOWPASS, Some(at(700.0, 100.0)), at(650.0, 100.0))]
    );
}

#[test]
fn stored_positions_widen_the_pan_range_so_every_node_can_be_reached() {
    let mut sheet = Sheet::new();
    let ends = |sheet: &mut Sheet| {
        sheet.wheel(1.0e6, 1.0e6);
        let high = sheet.state.pan;
        sheet.wheel(-1.0e6, -1.0e6);
        (sheet.state.pan, high)
    };
    assert_eq!(
        ends(&mut sheet),
        (at(-20_000.0, -20_000.0), at(0.0, 0.0)),
        "the old limits hold without stored positions"
    );

    sheet.nodes[1].position = Some(at(30_000.0, 25_000.0));
    sheet.nodes[LOWPASS].position = Some(at(-300.0, -150.0));
    sheet.draw(&[]);
    assert_eq!(
        ends(&mut sheet),
        (at(-30_000.0, -25_000.0), at(300.0, 150.0))
    );
    let canvas = sheet.geometry().canvas;
    sheet.wheel(-1.0e6, -1.0e6);
    assert_eq!(sheet.geometry().nodes[1].x, canvas.x + PAD);
    sheet.wheel(1.0e6, 1.0e6);
    assert_eq!(sheet.geometry().nodes[LOWPASS].x, canvas.x + PAD);
    assert_eq!(sheet.geometry().nodes[LOWPASS].y, canvas.y + PAD);
}

#[test]
fn a_wheel_turn_during_a_drag_keeps_the_node_under_the_pointer() {
    let mut sheet = Sheet::new();
    let from = sheet.header(LOWPASS);
    let held = at(from.x + 20.0, from.y + 20.0);
    sheet.press(from);
    sheet.go(held);
    let screen = |sheet: &Sheet| {
        let (node, place) = sheet.state.preview().expect("a node in flight");
        let origin = sheet.origin();
        assert_eq!(node, LOWPASS);
        at(origin.x + place.x, origin.y + place.y)
    };
    let before = screen(&sheet);
    let pan = sheet.state.pan;
    sheet.draw(&[Event::Wheel {
        at: held,
        dx: -3.0,
        dy: -3.0,
        modifiers: Modifiers::default(),
    }]);
    assert_ne!(sheet.state.pan, pan, "the wheel moved the canvas");
    assert_eq!(screen(&sheet), before);
    let seen = sheet.release(held);
    assert_eq!(moves(&seen).len(), 1, "{seen:?}");
}

#[test]
fn a_node_in_flight_is_cancelled_when_the_topology_changes_under_it() {
    let mut sheet = Sheet::new();
    let from = sheet.header(LOWPASS);
    sheet.press(from);
    sheet.go(at(from.x + 40.0, from.y + 30.0));
    assert!(sheet.state.moving());
    sheet.epoch = 2;
    sheet.draw(&[]);
    assert!(!sheet.state.moving() && sheet.state.preview().is_none());
    let mut seen = sheet.go(at(from.x + 80.0, from.y + 60.0));
    seen.extend(sheet.release(at(from.x + 80.0, from.y + 60.0)));
    seen.extend(sheet.draw(&[]));
    assert!(seen.is_empty(), "{seen:?}");
    let header = sheet.header(LOWPASS);
    assert_eq!(
        sheet.gesture(&[header, at(header.x + 10.0, header.y + 10.0)]),
        vec![
            GraphAction::Select(Some(LOWPASS)),
            GraphAction::Move {
                node: LOWPASS,
                from: None,
                to: at(422.0, 10.0),
                epoch: 2,
            }
        ],
        "a later press moves again"
    );
}

#[test]
fn a_release_in_the_frame_of_a_topology_change_commits_nothing() {
    let mut sheet = Sheet::new();
    let from = sheet.header(LOWPASS);
    let to = at(from.x + 40.0, from.y + 30.0);
    sheet.press(from);
    sheet.go(to);
    sheet.epoch = 2;
    let seen = sheet.release(to);
    assert!(seen.is_empty(), "{seen:?}");
    assert!(sheet.draw(&[]).is_empty());
    assert!(!sheet.state.moving());
}

#[test]
fn a_node_in_flight_is_cancelled_when_its_stored_position_changes_under_it() {
    for (before, after) in [
        (None, Some(at(100.0, 100.0))),
        (Some(at(100.0, 100.0)), None),
        (Some(at(100.0, 100.0)), Some(at(120.0, 100.0))),
    ] {
        let mut sheet = Sheet::new();
        sheet.nodes[LOWPASS].position = before;
        sheet.draw(&[]);
        let from = sheet.header(LOWPASS);
        let to = at(from.x + 40.0, from.y + 30.0);
        sheet.press(from);
        sheet.go(to);
        assert!(sheet.state.moving(), "{before:?}");
        sheet.nodes[LOWPASS].position = after;
        sheet.draw(&[]);
        assert!(!sheet.state.moving(), "{before:?} -> {after:?}");
        let mut seen = sheet.release(to);
        seen.extend(sheet.draw(&[]));
        assert!(moves(&seen).is_empty(), "{before:?} -> {after:?}: {seen:?}");
    }
}

#[test]
fn a_change_to_another_node_leaves_the_drag_alone() {
    let mut sheet = Sheet::new();
    let from = sheet.header(LOWPASS);
    let to = at(from.x + 40.0, from.y + 30.0);
    sheet.press(from);
    sheet.go(to);
    sheet.nodes[1].position = Some(at(50.0, 150.0));
    sheet.draw(&[]);
    assert!(sheet.state.moving());
    let seen = sheet.release(to);
    assert_eq!(moves(&seen), vec![(LOWPASS, None, at(452.0, 30.0))]);
}

#[test]
fn losing_the_pointer_focus_or_releasing_the_state_drops_a_node_in_flight() {
    let mut sheet = Sheet::new();
    let from = sheet.header(LOWPASS);
    let to = at(from.x + 40.0, from.y + 30.0);
    sheet.press(from);
    sheet.go(to);
    assert!(sheet.state.moving());
    sheet.draw(&[Event::Focus(false)]);
    assert!(!sheet.state.moving());
    let mut seen = sheet.release(to);
    seen.extend(sheet.draw(&[]));
    assert!(seen.is_empty(), "{seen:?}");

    sheet.press(sheet.header(LOWPASS));
    sheet.go(to);
    assert!(sheet.state.moving());
    sheet.state.release();
    assert!(!sheet.state.moving() && !sheet.state.holding());
    assert_eq!(sheet.state.preview(), None);
    let mut seen = sheet.go(at(to.x + 5.0, to.y + 5.0));
    seen.extend(sheet.release(to));
    assert!(moves(&seen).is_empty(), "{seen:?}");
}

#[test]
fn overlapping_nodes_select_and_move_the_one_drawn_on_top() {
    let mut sheet = Sheet::new();
    sheet.nodes[1].position = Some(at(412.0, 0.0));
    sheet.draw(&[]);
    let rects = sheet.geometry().nodes;
    assert_eq!(
        (rects[1].x, rects[1].y),
        (rects[LOWPASS].x, rects[LOWPASS].y)
    );
    let header = sheet.header(LOWPASS);
    assert_eq!(sheet.tap(header), vec![GraphAction::Select(Some(LOWPASS))]);
    let seen = sheet.gesture(&[header, at(header.x + 30.0, header.y + 30.0)]);
    assert_eq!(
        moves(&seen).iter().map(|found| found.0).collect::<Vec<_>>(),
        [LOWPASS]
    );
}

#[test]
fn the_carried_node_is_drawn_above_the_nodes_it_passes_over() {
    let mut sheet = Sheet::new();
    let rects = sheet.geometry().nodes;
    let from = sheet.header(1);
    let onto = at(rects[LOWPASS].center().x, rects[LOWPASS].y + 30.0);
    sheet.press(from);
    sheet.go(at(from.x + 20.0, from.y + 20.0));
    sheet.go(onto);
    assert_eq!(sheet.state.preview().map(|found| found.0), Some(1));
    let carried = shifted(rects[1], onto.x - from.x, onto.y - from.y);
    let raised = |rect: Rect| {
        sheet.scene().commands().iter().position(|command| {
            matches!(command, Command::Rect { rect: found, color, .. }
                if *found == rect && *color == SURFACE_RAISED)
        })
    };
    let (under, over) = (raised(rects[LOWPASS]), raised(carried));
    assert!(under.is_some() && over > under, "{under:?} {over:?}");
}

#[test]
fn a_port_hidden_under_another_node_is_neither_started_from_nor_landed_on() {
    let mut sheet = Sheet::new();
    sheet.nodes[1].position = Some(at(300.0, 60.0));
    sheet.nodes[LOWPASS].position = Some(at(380.0, 40.0));
    sheet.draw(&[]);
    let rects = sheet.geometry().nodes;
    let hidden = graph_port(rects[1], 0, true);
    assert!(
        rects[LOWPASS].contains(hidden),
        "the port lies under the Lowpass body"
    );
    let seen = sheet.gesture(&[hidden, at(hidden.x - 40.0, hidden.y - 10.0)]);
    assert!(
        seen.is_empty(),
        "no wire starts from a hidden port: {seen:?}"
    );
    assert!(sheet.state.pan.x < 0.0, "the body pans the canvas");
    sheet.state.pan = at(0.0, 0.0);

    sheet
        .nodes
        .push(node("Cover", NodeKind::Module, 4, &["In"], &["Out"]));
    sheet.nodes[4].position = Some(at(360.0, 70.0));
    sheet.draw(&[]);
    let rects = sheet.geometry().nodes;
    let from = graph_port(rects[0], 0, true);
    let under = graph_port(rects[LOWPASS], 0, false);
    assert!(rects[4].contains(under), "the input lies under the cover");
    let seen = sheet.gesture(&[
        from,
        at((from.x + under.x) / 2.0, (from.y + under.y) / 2.0),
        under,
    ]);
    assert!(
        seen.iter()
            .all(|action| !matches!(action, GraphAction::Connect { .. })),
        "no wire lands on a hidden port: {seen:?}"
    );
}

#[test]
fn reset_position_takes_the_slot_of_disconnect_for_a_selected_node_and_needs_a_stored_place() {
    let mut sheet = Sheet::new();
    let inspector = sheet.geometry().inspector;
    let inner_x = inspector.x + 12.0;
    let width = inspector.width - 24.0;
    let slot = at(
        inner_x + width * 0.75 + 4.0,
        inspector.bottom() - 8.0 - 14.0,
    );
    let remove = at(inner_x + 60.0, inspector.bottom() - 8.0 - 14.0);

    assert!(sheet.tap(slot).is_empty(), "nothing is selected");
    sheet.nodes[LOWPASS].selected = true;
    sheet.draw(&[]);
    assert!(
        sheet.tap(slot).is_empty(),
        "an automatic node has nothing to reset"
    );

    sheet.nodes[LOWPASS].position = Some(at(450.0, 60.0));
    sheet.draw(&[]);
    assert_eq!(
        sheet.tap(slot),
        vec![GraphAction::ResetPosition {
            node: LOWPASS,
            epoch: 1,
        }]
    );
    assert_eq!(
        sheet.tap(remove),
        vec![GraphAction::Remove],
        "Remove node keeps its place"
    );

    sheet.inspector.wire = Some(WireInspect {
        from: "a".to_owned(),
        to: "b".to_owned(),
        amount: 1.0,
    });
    sheet.inspector.can_remove = false;
    sheet.draw(&[]);
    assert_eq!(
        sheet.tap(slot),
        vec![GraphAction::Disconnect],
        "a selected wire still disconnects"
    );

    sheet.inspector.wire = None;
    sheet.nodes[LOWPASS].selected = false;
    sheet.draw(&[]);
    assert!(
        sheet.tap(slot).is_empty(),
        "an unselected node offers no reset"
    );
}

#[test]
fn hostile_positions_draw_and_drag_without_panicking() {
    let mut sheet = Sheet::new();
    let hostile = [
        at(f32::NAN, 5.0),
        at(f32::INFINITY, f32::NEG_INFINITY),
        at(1.0e30, -1.0e30),
        at(f32::MAX, f32::MIN),
    ];
    for position in hostile {
        sheet.nodes[1].position = Some(position);
        sheet.nodes[LOWPASS].position = Some(position);
        sheet.nodes[0].position = Some(position);
        for _ in 0..2 {
            sheet.draw(&[]);
        }
        let rects = sheet.geometry().nodes;
        assert!(rects
            .iter()
            .all(|rect| rect.x.is_finite() && rect.y.is_finite()));
        let header = sheet.header(LOWPASS);
        sheet.gesture(&[header, at(header.x + 20.0, header.y + 20.0)]);
        sheet.wheel(1.0e6, -1.0e6);
        assert!(sheet.state.pan.x.is_finite() && sheet.state.pan.y.is_finite());
    }
    let mut tiny = Rig::sized((60, 40));
    let view = GraphView {
        nodes: &sheet.nodes,
        wires: &sheet.wires,
        inspector: &sheet.inspector,
        catalogue: &[],
        assets: &[],
        epoch: 1,
    };
    let area = Rect::new(0.0, 0.0, 60.0, 40.0);
    let mut state = GraphState::default();
    for _ in 0..3 {
        tiny.frame(&[], |ui| ui.graph_editor(area, &view, &mut state));
    }
}
