mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{open_project, Addr, Command, DeviceId, ParamKey, TrackId};
use purloom_ui::views::{DeviceAction, DeviceGraphAction, LayoutAction};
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::Amount {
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::Add(module)));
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::Add(nest)));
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::Expose(decay)));
    window.frame(&[]);
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert_eq!(
        labels(&mut window),
        ["Cutoff", "Attack", "Release", "Decay"]
    );
    assert!(window.wb().graph_inspector().unwrap().controls[decay].on_panel);

    window.set_device_mode("layout");
    let columns = window.wb().layout_view().unwrap().columns;
    assert_eq!(columns, 0, "the factory row layout is still automatic");
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Step {
            slot: 3,
            dx: -1,
            dy: 0,
            columns: 12,
        }));
    assert_eq!(
        labels(&mut window),
        ["Cutoff", "Attack", "Release", "Decay"],
        "moving a control never reorders the stable bindings"
    );
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Remove(0)));
    assert_eq!(labels(&mut window), ["Attack", "Release", "Decay"]);
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Add(0)));
    assert_eq!(
        labels(&mut window),
        ["Attack", "Release", "Decay", "Cutoff"]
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
    assert_eq!(order, ["attack", "release", "decay", "cutoff"]);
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
            .device_action(DeviceAction::Graph(DeviceGraphAction::Add(module)));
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::Add(module)));
    window.frame(&[]);
    window.frame(&[]);
    let before = suite_of(&mut window, device).wires.len();
    let from = window.graph_port_point("Lfo", "Output", true);
    let to = window.graph_port_point("Adsr", "Release", false);
    window.drag(from, to);
    assert_eq!(suite_of(&mut window, device).wires.len(), before + 1);
}

fn layout_geometry(window: &mut Window) -> purloom_ui::views::SurfaceGeometry {
    let rect = window.graph_rect();
    let wb = window.wb();
    let view = wb.layout_view().expect("the layout view");
    let slots: Vec<purloom_ui::views::SurfaceSlot> = view
        .slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let (col, row) = s.cell.unwrap_or((0, 0));
            purloom_ui::views::SurfaceSlot {
                key: purloom_ui::views::SurfaceCellKey(i as u64 + 1),
                param: Some(purloom_ui::views::ParamKeyView(i as u64 + 1)),
                label: s.label.clone(),
                target: s.target.clone(),
                available: s.available,
                kind: purloom_ui::views::SurfaceWidgetKind::Knob,
                span: purloom_ui::views::CellSpan::new(col, row, 1, 1),
                telemetry: purloom_ui::views::SurfaceTelemetry::default(),
            }
        })
        .collect();
    let tray: Vec<purloom_ui::views::ExposeTrayItem> = view
        .spare
        .iter()
        .enumerate()
        .map(|(i, s)| purloom_ui::views::ExposeTrayItem {
            param: purloom_ui::views::ParamKeyView(10_000 + i as u64),
            label: s.label.clone(),
            target: s.target.clone(),
            bipolar: false,
            suggested_kind: purloom_ui::views::SurfaceWidgetKind::Knob,
        })
        .collect();
    let surface_view = purloom_ui::views::SurfaceDesignerView {
        epoch: 1,
        mode: purloom_ui::views::DesignerMode::Edit,
        columns: view.columns,
        rows: 4,
        editable: view.editable,
        has_panel: view.has_panel,
        accent: purloom_ui::theme::TRACK_INSTRUMENTS,
        slots: &slots,
        tray: &tray,
    };
    purloom_ui::views::surface_geometry(rect, &surface_view)
}

fn layout_cell(window: &mut Window, x: u16, y: u16) -> purloom_gfx::Point {
    let rect = layout_geometry(window).span_rect(purloom_ui::views::CellSpan::new(x, y, 1, 1));
    purloom_gfx::Point::new(rect.center().x, rect.center().y)
}

fn grid_cell(window: &mut Window, device: DeviceId, control: &str) -> Option<(u64, u64)> {
    let suite = suite_of(window, device);
    let cell = &suite.panels[0].blob["grid"]["cells"][control];
    Some((cell["x"].as_u64()?, cell["y"].as_u64()?))
}

fn drag_the_cutoff_knob(window: &mut Window, device: DeviceId) {
    let addr = cutoff(device);
    let before = value(window, &addr);
    let steps = window.wb().studio().history().undo_len();
    let knob = window.knob_center(0);
    window.drag(knob, purloom_gfx::Point::new(knob.x, knob.y + 60.0));
    assert!(
        (value(window, &addr) - before).abs() > 0.05,
        "the knob at {knob:?} did not edit cutoff"
    );
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert!(window.wb().undo().changed);
}

#[test]
fn a_dragged_control_lands_in_its_cell_on_the_performance_panel_and_survives_undo_save_and_reopen()
{
    let (mut window, _, device) = graph_window("layout-grid");
    window.set_device_mode("panel");
    let automatic: Vec<_> = (0..3).map(|index| window.knob_center(index)).collect();
    assert!(window.wb().device_cells().is_none());
    let original = suite_of(&mut window, device).panels[0].clone();

    window.set_device_mode("layout");
    let geometry = layout_geometry(&mut window);
    assert!(geometry.columns >= 3);
    let from = layout_cell(&mut window, 0, 0);
    let to = layout_cell(&mut window, 1, 1);
    let steps = window.wb().studio().history().undo_len();
    window.drag(from, to);
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert_eq!(grid_cell(&mut window, device, "cutoff"), Some((1, 1)));
    assert_eq!(grid_cell(&mut window, device, "attack"), Some((1, 0)));
    assert_eq!(grid_cell(&mut window, device, "release"), Some((2, 0)));
    let moved = suite_of(&mut window, device).panels[0].clone();
    assert_eq!(moved.bindings, original.bindings, "bindings stay put");
    assert!(
        moved.blob["layout"] == original.blob["layout"],
        "other blob keys survive"
    );

    window.set_device_mode("panel");
    let (columns, cells) = window.wb().device_cells().expect("a declared grid");
    assert!(columns >= 3);
    assert_eq!(cells, [(1, 1), (1, 0), (2, 0)]);
    assert_eq!(labels(&mut window), ["Cutoff", "Attack", "Release"]);
    let now: Vec<_> = (0..3).map(|index| window.knob_center(index)).collect();
    assert_eq!(now[0].x, automatic[1].x, "cutoff sits in the second column");
    assert!(now[0].y > automatic[0].y + 50.0, "and one row down");
    assert_eq!((now[1], now[2]), (automatic[1], automatic[2]));
    drag_the_cutoff_knob(&mut window, device);

    assert!(window.wb().undo().changed);
    assert_eq!(suite_of(&mut window, device).panels[0], original);
    assert!(window.wb().device_cells().is_none());
    assert_eq!(window.knob_center(0), automatic[0]);
    assert!(window.wb().redo().changed);
    assert_eq!(grid_cell(&mut window, device, "cutoff"), Some((1, 1)));

    window.key(Key::S, primary());
    window.settle();
    let folder = path_in(&window, "Graph");
    let file = folder.join("project.purloom");
    let saved = open_project(&file)
        .expect("the saved project opens")
        .project;
    let panel = saved.device(device).unwrap().inner.as_ref().unwrap().panels[0].clone();
    assert_eq!(panel, suite_of(&mut window, device).panels[0]);
    let order: Vec<&str> = panel.bindings.iter().map(|b| b.control.as_str()).collect();
    assert_eq!(order, ["cutoff", "attack", "release"]);

    let mut reopened = Window::new("layout-grid-reopen");
    reopened.frame(&[purloom_ui::Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    reopened.select_track_row(0);
    reopened.open_devices();
    let (columns, cells) = reopened.wb().device_cells().expect("the grid came back");
    assert!(columns >= 3);
    assert_eq!(cells, [(1, 1), (1, 0), (2, 0)]);
    drag_the_cutoff_knob(&mut reopened, device);
}

#[test]
fn an_unknown_or_over_full_layout_stays_automatic_is_kept_and_refuses_edits() {
    let (mut window, _, device) = graph_window("layout-unknown");
    let mut panel = suite_of(&mut window, device).panels[0].clone();
    panel.blob = r#"{"layout":"row","grid":{"v":9,"keep":[1,2,3]}}"#.parse().unwrap();
    window.edit(Command::SetPanel {
        owner: device,
        panel: panel.clone(),
    });
    window.set_device_mode("panel");
    assert!(
        window.wb().device_cells().is_none(),
        "unknown data flows automatically"
    );
    window.set_device_mode("layout");
    assert!(!window.wb().layout_view().unwrap().editable);

    let steps = window.wb().studio().history().undo_len();
    window
        .wb()
        .device_action(DeviceAction::Layout(LayoutAction::Place {
            slot: 0,
            x: 2,
            y: 1,
            columns: 6,
        }));
    window.frame(&[]);
    assert_eq!(window.wb().studio().history().undo_len(), steps);
    let said = window.wb().status_message().unwrap_or_default();
    assert!(
        said.contains("newer format"),
        "the refusal is explained: {said:?}"
    );
    assert_eq!(suite_of(&mut window, device).panels[0].blob, panel.blob);

    let from = layout_cell(&mut window, 0, 0);
    let to = layout_cell(&mut window, 3, 1);
    window.drag(from, to);
    assert_eq!(window.wb().studio().history().undo_len(), steps);
    assert_eq!(suite_of(&mut window, device).panels[0].blob, panel.blob);
}
