mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{BORDER_STRONG, RADIUS_PANEL};
use purloom_ui::views::{
    graph_geometry, graph_port, ControlPhase, ControlView, GraphAction, GraphState, GraphView,
    Inspector, InspectorControl, NodeKind, NodeView, PortView, Signal, WireInspect, WireView,
};
use purloom_ui::{Event, MenuItem, Modifiers, WidgetId};

const AREA: Rect = Rect::new(0.0, 0.0, 1100.0, 420.0);

fn popup_over(scene: &Scene, point: Point) -> bool {
    scene.commands().iter().any(|command| {
        matches!(
            command,
            Command::Outline { rect, radius, color, .. }
                if *color == BORDER_STRONG && *radius == RADIUS_PANEL && rect.contains(point)
        )
    })
}

#[derive(Debug, PartialEq)]
struct Held {
    pan: Point,
    holding: bool,
    moving: bool,
    wiring: bool,
}

fn port(label: &str, signal: Signal) -> PortView {
    PortView {
        label: label.to_owned(),
        signal,
        connected: true,
    }
}

fn node(name: &str, kind: NodeKind, column: usize, inputs: &[&str], outputs: &[&str]) -> NodeView {
    NodeView {
        name: name.to_owned(),
        detail: String::new(),
        kind,
        column,
        inputs: inputs.iter().map(|l| port(l, Signal::Audio)).collect(),
        outputs: outputs.iter().map(|l| port(l, Signal::Audio)).collect(),
        selected: false,
        enabled: true,
        position: None,
    }
}

fn nodes() -> Vec<NodeView> {
    vec![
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
    ]
}

fn wires() -> Vec<WireView> {
    let wire = |from: (usize, usize), to: (usize, usize)| WireView {
        from,
        to,
        amount: 1.0,
        selected: false,
        signal: Signal::Audio,
    };
    vec![
        wire((0, 0), (1, 0)),
        wire((1, 0), (2, 0)),
        wire((2, 0), (3, 0)),
    ]
}

struct Editor {
    rig: Rig,
    state: GraphState,
    nodes: Vec<NodeView>,
    wires: Vec<WireView>,
    inspector: Inspector,
    catalogue: Vec<MenuItem>,
    epoch: u64,
}

impl Editor {
    fn new() -> Self {
        let mut editor = Self {
            rig: Rig::sized((1100, 420)),
            state: GraphState::default(),
            nodes: nodes(),
            wires: wires(),
            epoch: 1,
            inspector: Inspector {
                title: "Lowpass".to_owned(),
                samples: Vec::new(),
                controls: vec![
                    InspectorControl {
                        control: ControlView {
                            label: "Cutoff".to_owned(),
                            value: 0.5,
                            default: 0.5,
                            display: "1 kHz".to_owned(),
                            bipolar: false,
                            available: true,
                        },
                        on_panel: true,
                    },
                    InspectorControl {
                        control: ControlView {
                            label: "Resonance".to_owned(),
                            value: 0.2,
                            default: 0.2,
                            display: "0.2".to_owned(),
                            bipolar: false,
                            available: true,
                        },
                        on_panel: false,
                    },
                ],
                wire: None,
                can_remove: true,
            },
            catalogue: vec![MenuItem {
                label: "gain".to_owned(),
                shortcut: None,
                enabled: true,
                checked: None,
                separator_after: false,
            }],
        };
        editor.draw(&[]);
        editor
    }

    fn frame(&mut self, events: &[Event]) -> (Vec<GraphAction>, Scene) {
        let Self {
            rig,
            state,
            nodes,
            wires,
            inspector,
            catalogue,
            epoch,
        } = self;
        let view = GraphView {
            nodes,
            wires,
            inspector,
            catalogue,
            assets: &[],
            epoch: *epoch,
        };
        rig.frame(events, |ui| ui.graph_editor(AREA, &view, state))
    }

    fn draw(&mut self, events: &[Event]) -> Vec<GraphAction> {
        self.frame(events).0
    }

    fn held(&self) -> Held {
        Held {
            pan: self.state.pan,
            holding: self.state.holding(),
            moving: self.state.moving(),
            wiring: self.state.wiring(),
        }
    }

    fn add_button(&self) -> Point {
        let inspector = self.geometry().inspector;
        at(inspector.right() - 12.0 - 42.0, inspector.y + 14.0)
    }

    fn add_row(&self) -> Point {
        let inspector = self.geometry().inspector;
        at(inspector.right() - 12.0 - 42.0, inspector.y + 28.0 + 12.0)
    }

    fn geometry(&self) -> purloom_ui::views::GraphGeometry {
        graph_geometry(AREA, &self.nodes, self.state.pan)
    }

    fn node_header(&self, index: usize) -> Point {
        let rect = self.geometry().nodes[index];
        at(rect.center().x, rect.y + 11.0)
    }

    fn port(&self, node: usize, row: usize, output: bool) -> Point {
        graph_port(self.geometry().nodes[node], row, output)
    }

    fn press(&mut self, point: Point) -> Vec<GraphAction> {
        self.draw(&[Event::PointerMoved(point)]);
        self.draw(&[Event::PointerPressed {
            at: point,
            modifiers: Modifiers::default(),
        }])
    }

    fn tap(&mut self, point: Point) -> Vec<GraphAction> {
        let mut all = self.press(point);
        all.extend(self.draw(&[Event::PointerReleased { at: point }]));
        all.extend(self.draw(&[]));
        all
    }

    fn drag(&mut self, from: Point, to: Point) -> Vec<GraphAction> {
        let mut all = self.press(from);
        let middle = at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        all.extend(self.draw(&[Event::PointerMoved(middle)]));
        all.extend(self.draw(&[Event::PointerMoved(to)]));
        all.extend(self.draw(&[Event::PointerReleased { at: to }]));
        all.extend(self.draw(&[]));
        all
    }
}

#[test]
fn a_tap_selects_a_node_a_wire_or_clears() {
    let mut editor = Editor::new();
    let header = editor.node_header(2);
    assert_eq!(editor.tap(header), vec![GraphAction::Select(Some(2))]);
    let a = editor.port(1, 0, true);
    let b = editor.port(2, 0, false);
    let middle = at((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    assert_eq!(editor.tap(middle), vec![GraphAction::SelectWire(1)]);
    let rect = editor.geometry().canvas;
    let empty = at(rect.x + 40.0, rect.bottom() - 30.0);
    assert_eq!(editor.tap(empty), vec![GraphAction::Select(None)]);
    let on_port = editor.port(1, 0, true);
    assert!(editor.tap(on_port).is_empty());
}

#[test]
fn dragging_from_an_output_to_an_input_connects_them_and_to_nothing_does_nothing() {
    let mut editor = Editor::new();
    let from = editor.port(1, 0, true);
    let to = editor.port(2, 1, false);
    let actions = editor.drag(from, to);
    assert_eq!(
        actions,
        vec![GraphAction::Connect {
            from: (1, 0),
            to: (2, 1),
            epoch: 1,
        }]
    );
    let nowhere = at(from.x + 20.0, from.y + 150.0);
    assert!(editor.drag(from, nowhere).is_empty());
    let backwards = editor.drag(editor.port(2, 0, false), editor.port(1, 0, true));
    assert!(backwards
        .iter()
        .all(|a| !matches!(a, GraphAction::Connect { .. })));
}

#[test]
fn dragging_empty_canvas_pans_and_the_nodes_follow() {
    let mut editor = Editor::new();
    let before = editor.node_header(1);
    let rect = editor.geometry().canvas;
    let from = at(rect.x + 60.0, rect.bottom() - 40.0);
    let actions = editor.drag(from, at(from.x - 30.0, from.y - 20.0));
    assert!(actions.is_empty(), "{actions:?}");
    assert!(
        editor.state.pan.x < 0.0 && editor.state.pan.y < 0.0,
        "{:?}",
        editor.state.pan
    );
    let after = editor.node_header(1);
    assert!(after.x < before.x && after.y < before.y);
}

#[test]
fn an_inspector_knob_reports_a_gesture_and_the_panel_button_asks_to_expose() {
    let mut editor = Editor::new();
    let inspector = editor.geometry().inspector;
    let body = Rect::new(
        inspector.x + 12.0,
        inspector.y + 36.0,
        inspector.width - 24.0,
        200.0,
    );
    let knob = at(body.x + 42.0, body.y + 35.0);
    let mut all = editor.press(knob);
    all.extend(editor.draw(&[Event::PointerMoved(at(knob.x, knob.y - 30.0))]));
    all.extend(editor.draw(&[Event::PointerReleased {
        at: at(knob.x, knob.y - 30.0),
    }]));
    let phases: Vec<ControlPhase> = all
        .iter()
        .filter_map(|a| match a {
            GraphAction::Param {
                control: 0, phase, ..
            } => Some(*phase),
            _ => None,
        })
        .collect();
    assert_eq!(phases.first(), Some(&ControlPhase::Begin), "{all:?}");
    assert_eq!(phases.last(), Some(&ControlPhase::End), "{all:?}");
    let expose = at(body.x + 84.0 + 42.0, body.y + 100.0 + 2.0 + 9.0);
    assert_eq!(editor.tap(expose), vec![GraphAction::Expose(1)]);
}

#[test]
fn a_selected_wire_shows_its_amount_and_the_slider_drags_it() {
    let mut editor = Editor::new();
    editor.inspector = Inspector {
        title: "Connection".to_owned(),
        samples: Vec::new(),
        controls: Vec::new(),
        wire: Some(WireInspect {
            from: "Osc Output".to_owned(),
            to: "Lowpass Input".to_owned(),
            amount: 0.0,
        }),
        can_remove: false,
    };
    editor.draw(&[]);
    let inspector = editor.geometry().inspector;
    let inner_x = inspector.x + 12.0;
    let width = inspector.width - 24.0;
    let y = inspector.y + 28.0 + 8.0 + 16.0 + 8.0 + 15.0 + 4.0 + 14.0;
    let from = at(inner_x + width / 2.0, y);
    let to = at(inner_x + width * 0.9, y);
    let all = editor.drag(from, to);
    let amounts: Vec<(ControlPhase, f32)> = all
        .iter()
        .filter_map(|a| match a {
            GraphAction::Amount { phase, value } => Some((*phase, *value)),
            _ => None,
        })
        .collect();
    assert_eq!(
        amounts.first().map(|a| a.0),
        Some(ControlPhase::Begin),
        "{all:?}"
    );
    assert_eq!(
        amounts.last().map(|a| a.0),
        Some(ControlPhase::End),
        "{all:?}"
    );
    assert!(amounts.iter().all(|(_, v)| (-1.0..=1.0).contains(v)));
}

#[test]
fn the_remove_and_disconnect_buttons_follow_the_selection() {
    let mut editor = Editor::new();
    let inspector = editor.geometry().inspector;
    let inner_x = inspector.x + 12.0;
    let width = inspector.width - 24.0;
    let foot = inspector.bottom() - 8.0 - 14.0;
    let remove = at(inner_x + 60.0, foot);
    let disconnect = at(inner_x + width * 0.75 + 4.0, foot);
    assert_eq!(editor.tap(remove), vec![GraphAction::Remove]);
    assert!(editor.tap(disconnect).is_empty(), "no wire is selected");
    editor.inspector.wire = Some(WireInspect {
        from: "a".to_owned(),
        to: "b".to_owned(),
        amount: 1.0,
    });
    editor.inspector.can_remove = false;
    editor.draw(&[]);
    assert_eq!(editor.tap(disconnect), vec![GraphAction::Disconnect]);
    assert!(editor.tap(remove).is_empty());
}

#[test]
fn hostile_graphs_draw_without_panicking() {
    let mut editor = Editor::new();
    editor.nodes = (0..400)
        .map(|index| {
            let inputs: Vec<&str> = vec!["in"; index % 40];
            node(
                &"n".repeat(300),
                NodeKind::Module,
                index % 90,
                &inputs,
                &["out"; 3],
            )
        })
        .collect();
    editor.wires = (0..2_000)
        .map(|index| WireView {
            from: (index % 450, index % 5),
            to: ((index * 7) % 450, index % 50),
            amount: [f32::NAN, 9.0, -9.0, 0.5][index % 4],
            selected: index % 11 == 0,
            signal: Signal::Event,
        })
        .collect();
    for _ in 0..3 {
        editor.draw(&[]);
    }
    editor.nodes.clear();
    editor.wires.clear();
    editor.draw(&[]);
    for (width, height) in [(1_u32, 1_u32), (60, 40), (300, 100)] {
        let mut small = Rig::sized((width, height));
        let view = GraphView {
            nodes: &nodes(),
            wires: &wires(),
            inspector: &editor.inspector,
            catalogue: &editor.catalogue,
            assets: &[],
            epoch: 1,
        };
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        let mut state = GraphState::default();
        small.frame(&[], |ui| ui.graph_editor(area, &view, &mut state));
    }
}

#[test]
fn a_wire_in_flight_is_cancelled_when_the_topology_changes_under_it() {
    let mut editor = Editor::new();
    let source = editor.port(1, 0, true);
    editor.draw(&[Event::PointerMoved(source)]);
    editor.draw(&[Event::PointerPressed {
        at: source,
        modifiers: Modifiers::default(),
    }]);
    editor.draw(&[Event::PointerMoved(at(source.x + 30.0, source.y + 20.0))]);
    assert!(editor.state.wiring());
    editor.nodes.remove(1);
    editor.wires.clear();
    editor.epoch = 2;
    editor.draw(&[]);
    assert!(!editor.state.wiring(), "the drag outlived its source");
    let landing = editor.port(1, 1, false);
    let mut all = editor.draw(&[Event::PointerMoved(landing)]);
    all.extend(editor.draw(&[Event::PointerReleased { at: landing }]));
    all.extend(editor.draw(&[]));
    assert!(all.is_empty(), "{all:?}");
}

#[test]
fn a_new_press_after_the_change_wires_from_the_new_indices() {
    let mut editor = Editor::new();
    editor.nodes.remove(1);
    editor.wires.clear();
    editor.epoch = 2;
    editor.draw(&[]);
    let from = editor.port(1, 0, true);
    let to = editor.port(1, 1, false);
    let actions = editor.drag(from, to);
    assert_eq!(
        actions,
        vec![GraphAction::Connect {
            from: (1, 0),
            to: (1, 1),
            epoch: 2,
        }]
    );
}

#[test]
fn input_in_the_frame_after_a_change_is_dropped_instead_of_hitting_new_geometry() {
    let mut editor = Editor::new();
    let header = editor.node_header(2);
    editor.draw(&[Event::PointerMoved(header)]);
    editor.nodes.remove(1);
    editor.wires.clear();
    editor.epoch = 2;
    let pressed = editor.draw(&[Event::PointerPressed {
        at: header,
        modifiers: Modifiers::default(),
    }]);
    let released = editor.draw(&[Event::PointerReleased { at: header }]);
    editor.draw(&[]);
    assert!(
        pressed.is_empty() && released.is_empty(),
        "{pressed:?} {released:?}"
    );
    let node = editor.node_header(1);
    assert_eq!(editor.tap(node), vec![GraphAction::Select(Some(1))]);
}

#[test]
fn a_press_before_the_change_loses_its_release_and_a_later_press_works() {
    let mut editor = Editor::new();
    let header = editor.node_header(2);
    editor.draw(&[Event::PointerMoved(header)]);
    let pressed = editor.draw(&[Event::PointerPressed {
        at: header,
        modifiers: Modifiers::default(),
    }]);
    assert!(pressed.is_empty());
    editor.nodes.remove(1);
    editor.wires.clear();
    editor.epoch = 2;
    editor.draw(&[]);
    let released = editor.draw(&[Event::PointerReleased { at: header }]);
    editor.draw(&[]);
    assert!(released.is_empty(), "{released:?}");
    let node = editor.node_header(1);
    assert_eq!(editor.tap(node), vec![GraphAction::Select(Some(1))]);
}

#[test]
fn releasing_the_state_drops_a_wire_in_flight() {
    let mut editor = Editor::new();
    let source = editor.port(1, 0, true);
    editor.draw(&[Event::PointerMoved(source)]);
    editor.draw(&[Event::PointerPressed {
        at: source,
        modifiers: Modifiers::default(),
    }]);
    editor.draw(&[Event::PointerMoved(at(source.x + 30.0, source.y + 20.0))]);
    assert!(editor.state.wiring() && editor.state.holding());
    editor.state.release();
    assert!(!editor.state.wiring() && !editor.state.holding());
}

type Pick = fn(&Editor) -> (Point, Point);

fn interrupted_drag(pick: Pick, close: bool) -> (Held, Held, Vec<GraphAction>) {
    let mut editor = Editor::new();
    editor.state.pan = at(-24.0, -6.0);
    editor.draw(&[]);
    let (from, to) = pick(&editor);
    let middle = at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
    editor.press(from);
    editor.draw(&[Event::PointerMoved(middle)]);
    editor.draw(&[Event::PointerMoved(to)]);
    let before = editor.held();
    if close {
        editor.state.close_menus(&mut editor.rig.ui);
    }
    let after = editor.held();
    let mut actions = editor.draw(&[Event::PointerReleased { at: to }]);
    actions.extend(editor.draw(&[]));
    (before, after, actions)
}

#[test]
fn closing_the_menus_takes_the_open_add_menu_off_the_screen_and_gives_the_focus_back() {
    let mut editor = Editor::new();
    let (button, first) = (editor.add_button(), editor.add_row());
    assert!(editor.tap(button).is_empty());
    assert!(popup_over(&editor.frame(&[]).1, first));
    assert_eq!(editor.tap(first), vec![GraphAction::Add(0)]);
    assert!(!popup_over(&editor.frame(&[]).1, first));

    editor.tap(button);
    assert!(editor.rig.ui.wants_keyboard());
    assert!(popup_over(&editor.frame(&[]).1, first));
    editor.state.close_menus(&mut editor.rig.ui);
    assert!(!editor.rig.ui.wants_keyboard());
    assert_eq!(editor.rig.ui.focused(), None);
    assert!(!popup_over(&editor.frame(&[]).1, first));
    let clicked = editor.tap(first);
    assert!(
        clicked
            .iter()
            .all(|action| !matches!(action, GraphAction::Add(_))),
        "{clicked:?}"
    );
}

#[test]
fn closing_the_menus_leaves_the_pan_and_a_drag_in_flight_alone() {
    let wire: Pick = |editor| (editor.port(1, 0, true), editor.port(2, 1, false));
    let node: Pick = |editor| {
        let header = editor.node_header(2);
        (header, at(header.x + 60.0, header.y + 40.0))
    };
    for (pick, wiring, moving) in [(wire, true, false), (node, false, true)] {
        let (before, after, actions) = interrupted_drag(pick, true);
        let (_, _, control) = interrupted_drag(pick, false);
        assert_eq!(after, before);
        assert!(after.holding && after.pan != at(0.0, 0.0), "{after:?}");
        assert_eq!((after.wiring, after.moving), (wiring, moving), "{after:?}");
        assert!(!actions.is_empty(), "{actions:?}");
        assert_eq!(actions, control);
    }
}

#[test]
fn closing_menus_that_are_already_closed_changes_nothing() {
    let mut called = Editor::new();
    let mut plain = Editor::new();
    called.state.close_menus(&mut called.rig.ui);
    called.state.close_menus(&mut called.rig.ui);
    assert_eq!(called.state, plain.state);
    assert_eq!(called.rig.ui.focused(), plain.rig.ui.focused());
    let (called_actions, called_scene) = called.frame(&[]);
    let (plain_actions, plain_scene) = plain.frame(&[]);
    assert_eq!(called_actions, plain_actions);
    assert_eq!(called_scene.commands(), plain_scene.commands());
}

#[test]
fn closing_the_menus_keeps_the_focus_of_another_widget() {
    let mut editor = Editor::new();
    let elsewhere = WidgetId::new("elsewhere");
    editor.rig.ui.focus(elsewhere);
    editor.state.close_menus(&mut editor.rig.ui);
    assert_eq!(editor.rig.ui.focused(), Some(elsewhere));
    editor.draw(&[]);
    assert_eq!(editor.rig.ui.focused(), Some(elsewhere));
}
