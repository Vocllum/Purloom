mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{open_project, Addr, Command, DeviceId, ParamKey, TrackId};
use purloom_ui::views::{DeviceAction, GraphAction, LayoutAction};
use purloom_ui::Key;
use window_rig::{note, path_in, primary, Window};

const BAR: i64 = 3_840;

fn graph_window(tag: &str) -> (Window, TrackId, DeviceId) {
    let mut window = Window::new(tag);
    window.create_project("Graph");
    let track = window.add_track("Synth");
    let device = window.add_synth(track);
    let notes = vec![note(0, 960, 60), note(960, 960, 64)];
    window.add_phrase(track, 0, 2 * BAR, notes);
    window.open_devices();
    window.set_device_mode("graph");
    window.expand_dock();
    (window, track, device)
}

fn suite_of(window: &mut Window, device: DeviceId) -> purloom_core::Suite {
    window
        .wb()
        .project()
        .device(device)
        .and_then(|found| found.inner.as_deref().cloned())
        .expect("a suite device")
}

fn cutoff(device: DeviceId) -> Addr {
    Addr {
        device,
        key: ParamKey::new("cutoff").unwrap(),
    }
}

fn value(window: &mut Window, addr: &Addr) -> f64 {
    window.wb().studio().device_param_value(addr).unwrap()
}

fn labels(window: &mut Window) -> Vec<String> {
    window
        .wb()
        .device_controls()
        .into_iter()
        .map(|(label, _, _)| label)
        .collect()
}

#[test]
fn the_graph_shows_the_factory_synth_with_its_modules_ports_and_boundaries() {
    let (mut window, _, _) = graph_window("graph-shows");
    let nodes = window.wb().graph_nodes();
    let names: Vec<&str> = nodes.iter().map(|node| node.name.as_str()).collect();
    for expected in [
        "Note",
        "Osc",
        "Lowpass",
        "Vca",
        "Adsr",
        "Lfo",
        "Math",
        "Voice-sum",
    ] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }
    assert_eq!(nodes.len(), 11, "{names:?}");
    assert_eq!(nodes.first().unwrap().name, "Suite inputs");
    assert_eq!(nodes.last().unwrap().name, "Suite outputs");
    let lowpass = nodes.iter().find(|node| node.name == "Lowpass").unwrap();
    assert!(lowpass
        .inputs
        .iter()
        .any(|port| port.label == "Cutoff" && port.connected));
    assert!(lowpass.column > nodes.first().unwrap().column);
    assert!(nodes.last().unwrap().column >= lowpass.column);
}

#[test]
fn the_lowpass_inspector_shows_the_panel_cutoff_and_a_drag_edits_the_same_value_in_one_step() {
    let (mut window, _, device) = graph_window("graph-same");
    let header = window.graph_header("Lowpass");
    window.click(header);
    let inspector = window.wb().graph_inspector().expect("an inspector");
    assert_eq!(inspector.title, "Lowpass");
    let index = inspector
        .controls
        .iter()
        .position(|item| item.control.label == "Cutoff")
        .expect("a cutoff knob");
    assert!(inspector.controls[index].on_panel);
    let panel = window.wb().device_controls();
    assert_eq!(panel[0].1, inspector.controls[index].control.display);

    let addr = cutoff(device);
    let before = value(&mut window, &addr);
    let steps = window.wb().studio().history().undo_len();
    let knob = window.inspector_knob(index);
    window.drag(knob, purloom_gfx::Point::new(knob.x, knob.y + 60.0));
    let after = value(&mut window, &addr);
    assert!(after < before - 0.1, "{before} -> {after}");
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    let panel = window.wb().device_controls();
    let shown = window.wb().graph_inspector().unwrap().controls[index]
        .control
        .display
        .clone();
    assert_eq!(panel[0].1, shown);
    assert!(window.wb().undo().changed);
    assert_eq!(value(&mut window, &addr), before);
}

#[test]
fn dragging_between_ports_connects_and_the_connection_is_selected_amount_edited_and_disconnected() {
    let (mut window, _, device) = graph_window("graph-wire");
    let before = suite_of(&mut window, device).wires.len();
    let from = window.graph_port_point("Lfo", "Output", true);
    let to = window.graph_port_point("Adsr", "Release", false);
    window.drag(from, to);
    let wires = suite_of(&mut window, device).wires;
    assert_eq!(wires.len(), before + 1, "{wires:?}");
    let made = wires.last().unwrap().clone();
    assert_eq!(made.amount, 1.0);

    let a = window.graph_port_point("Lfo", "Output", true);
    let b = window.graph_port_point("Adsr", "Release", false);
    let middle = purloom_gfx::Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    window.click(middle);
    let inspector = window.wb().graph_inspector().unwrap();
    assert!(inspector.wire.is_some(), "{inspector:?}");

    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Amount {
            phase: purloom_ui::views::ControlPhase::Instant,
            value: 0.25,
        }));
    let amount = suite_of(&mut window, device)
        .wires
        .iter()
        .find(|wire| wire.id == made.id)
        .unwrap()
        .amount;
    assert_eq!(amount, 0.25);

    let disconnect = window.inspector_button("disconnect");
    window.click(disconnect);
    assert_eq!(suite_of(&mut window, device).wires.len(), before);
    assert!(window.wb().undo().changed);
    assert_eq!(suite_of(&mut window, device).wires.len(), before + 1);
}

#[test]
fn a_module_is_added_from_the_catalogue_selected_and_removed_and_a_suite_nests() {
    let (mut window, _, device) = graph_window("graph-add");
    let nodes_before = suite_of(&mut window, device).nodes.len();
    let catalogue = window.wb().graph_catalogue();
    assert!(
        catalogue.iter().any(|label| label.trim() == "gain"),
        "{catalogue:?}"
    );
    let module = catalogue
        .iter()
        .position(|label| label.trim() == "gain")
        .unwrap();
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Add(module)));
    window.frame(&[]);
    assert_eq!(suite_of(&mut window, device).nodes.len(), nodes_before + 1);
    let inspector = window.wb().graph_inspector().unwrap();
    assert!(inspector.can_remove);

    let remove = window.inspector_button("remove");
    window.click(remove);
    assert_eq!(suite_of(&mut window, device).nodes.len(), nodes_before);

    let nest = catalogue
        .iter()
        .position(|label| label.trim() == "Gain")
        .expect("a nestable factory effect");
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Add(nest)));
    window.frame(&[]);
    let suite = suite_of(&mut window, device);
    assert_eq!(suite.nodes.len(), nodes_before + 1);
    assert!(
        suite.nodes.last().unwrap().inner.is_some(),
        "a nested suite"
    );
}

#[test]
fn a_parameter_goes_to_the_panel_and_the_controls_are_rearranged_removed_and_added_back() {
    let (mut window, _, device) = graph_window("graph-layout");
    assert_eq!(labels(&mut window), ["Cutoff", "Attack", "Release"]);
    let header = window.graph_header("Adsr");
    window.click(header);
    let inspector = window.wb().graph_inspector().unwrap();
    let decay = inspector
        .controls
        .iter()
        .position(|item| item.control.label == "Decay")
        .expect("a decay knob");
    assert!(!inspector.controls[decay].on_panel);
    let steps = window.wb().studio().history().undo_len();
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Expose(decay)));
    window.frame(&[]);
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert_eq!(
        labels(&mut window),
        ["Cutoff", "Attack", "Release", "Decay"]
    );
    assert!(window.wb().graph_inspector().unwrap().controls[decay].on_panel);

    window.set_device_mode("layout");
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Move {
            slot: 3,
            forward: false,
        }));
    assert_eq!(
        labels(&mut window),
        ["Cutoff", "Attack", "Decay", "Release"]
    );
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Remove(0)));
    assert_eq!(labels(&mut window), ["Attack", "Decay", "Release"]);
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Add(0)));
    assert_eq!(
        labels(&mut window),
        ["Attack", "Decay", "Release", "Cutoff"]
    );
    let addr = cutoff(device);
    assert!(window.wb().studio().device_param_value(&addr).is_some());

    window.key(Key::S, primary());
    window.settle();
    let file = path_in(&window, "Graph/project.purloom");
    let reopened = open_project(&file)
        .expect("the saved project opens")
        .project;
    let panel = reopened
        .device(device)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .panels[0]
        .clone();
    let order: Vec<&str> = panel.bindings.iter().map(|b| b.control.as_str()).collect();
    assert_eq!(order, ["attack", "decay", "release", "cutoff"]);
}

#[test]
fn removing_a_node_marks_its_panel_control_missing_and_undo_brings_it_back() {
    let (mut window, _, _) = graph_window("graph-missing");
    let header = window.graph_header("Lowpass");
    window.click(header);
    let remove = window.inspector_button("remove");
    window.click(remove);
    let controls = window.wb().device_controls();
    let cutoff = controls
        .iter()
        .find(|(label, _, _)| label == "Cutoff")
        .unwrap();
    assert!(!cutoff.2, "{controls:?}");
    assert!(window.wb().undo().changed);
    let controls = window.wb().device_controls();
    assert!(
        controls
            .iter()
            .find(|(label, _, _)| label == "Cutoff")
            .unwrap()
            .2
    );
}

#[test]
fn a_panel_can_be_created_for_a_suite_without_one() {
    let (mut window, _, device) = graph_window("graph-create");
    window.set_device_mode("layout");
    for _ in 0..3 {
        window
            .wb()
            .device_action(DeviceAction::Layout(LayoutAction::Remove(0)));
    }
    assert!(labels(&mut window).is_empty());
    let panels = suite_of(&mut window, device).panels.len();
    assert_eq!(panels, 1);
}

fn gain_nodes(window: &mut Window) -> Vec<usize> {
    window
        .wb()
        .graph_nodes()
        .iter()
        .enumerate()
        .filter(|(_, node)| node.name == "Gain")
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn an_undo_during_a_wire_drag_cancels_it_instead_of_wiring_the_node_that_took_the_index() {
    let (mut window, _, device) = graph_window("graph-stale-undo");
    let module = window
        .wb()
        .graph_catalogue()
        .iter()
        .position(|label| label.trim() == "gain")
        .expect("a gain module");
    for _ in 0..3 {
        window
            .wb()
            .device_action(DeviceAction::Graph(GraphAction::Add(module)));
        window.frame(&[]);
    }
    let nodes = suite_of(&mut window, device).nodes;
    let first_added = nodes[nodes.len() - 3].id;
    window.edit(Command::RemoveNode { id: first_added });
    window.frame(&[]);
    assert_eq!(gain_nodes(&mut window).len(), 2);
    let wires = suite_of(&mut window, device).wires.len();

    let source = *gain_nodes(&mut window).last().unwrap();
    let output = window.wb().graph_nodes()[source].outputs[0].label.clone();
    let from = window.graph_port_of(source, &output, true);
    window.press_at(from);
    window.move_to(purloom_gfx::Point::new(from.x + 40.0, from.y + 30.0));
    window.frame(&[]);
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    assert_eq!(gain_nodes(&mut window).len(), 3);

    let landing = gain_nodes(&mut window)[0];
    let input = window.wb().graph_nodes()[landing].inputs[0].label.clone();
    let to = window.graph_port_of(landing, &input, false);
    window.move_to(to);
    window.release_at(to);
    assert_eq!(
        suite_of(&mut window, device).wires.len(),
        wires,
        "a stale source index created a wire"
    );
}

#[test]
fn switching_the_device_during_a_wire_drag_creates_no_wire_in_the_other_device() {
    let (mut window, track, first) = graph_window("graph-stale-switch");
    let second = window.add_synth(track);
    window.frame(&[]);
    let before_first = suite_of(&mut window, first).wires.len();
    let before_second = suite_of(&mut window, second).wires.len();

    let nodes = window.wb().graph_nodes();
    let lfo = nodes.iter().position(|node| node.name == "Lfo").unwrap();
    let adsr = nodes.iter().position(|node| node.name == "Adsr").unwrap();
    let from = window.graph_port_of(lfo, "Output", true);
    window.press_at(from);
    window.move_to(purloom_gfx::Point::new(from.x + 40.0, from.y + 30.0));
    window.wb().device_action(DeviceAction::Select(0));
    window.frame(&[]);
    window.frame(&[]);
    let to = window.graph_port_of(adsr, "Release", false);
    window.move_to(to);
    window.release_at(to);

    assert_eq!(suite_of(&mut window, first).wires.len(), before_first);
    assert_eq!(suite_of(&mut window, second).wires.len(), before_second);
    assert!(!window.wb().studio().editor().busy());
}

#[test]
fn a_normal_drag_still_connects_after_a_topology_change_elsewhere() {
    let (mut window, _, device) = graph_window("graph-stale-control");
    let module = window
        .wb()
        .graph_catalogue()
        .iter()
        .position(|label| label.trim() == "gain")
        .expect("a gain module");
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Add(module)));
    window.frame(&[]);
    window.frame(&[]);
    let before = suite_of(&mut window, device).wires.len();
    let from = window.graph_port_point("Lfo", "Output", true);
    let to = window.graph_port_point("Adsr", "Release", false);
    window.drag(from, to);
    assert_eq!(suite_of(&mut window, device).wires.len(), before + 1);
}
