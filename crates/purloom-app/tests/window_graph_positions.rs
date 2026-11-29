mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::Path;

use purloom_app::Dialog;
use purloom_core::{
    load_suite, open_project, Command, DeviceId, EdgeFades, NodePosition, Suite, TrackId,
};
use purloom_gfx::Point;
use purloom_ui::views::{DeviceAction, DeviceGraphAction, DeviceMode};
use purloom_ui::{Event, Key, Modifiers};
use window_rig::{note, path_in, primary, Window};

const BAR: i64 = 3_840;
const DELTA: (f32, f32) = (60.0, 40.0);

fn snapped_move(place: Point) -> (f32, f32) {
    let dest =
        purloom_ui::views::snap_world_point(Point::new(place.x + DELTA.0, place.y + DELTA.1), true);
    (dest.x, dest.y)
}

fn graph_window(tag: &str, expanded: bool) -> (Window, TrackId, DeviceId) {
    let mut window = Window::new(tag);
    window.hide_inspector();
    window.create_project("Graph");
    let track = window.add_track("Synth");
    let device = window.add_synth(track);
    window.add_phrase(
        track,
        0,
        2 * BAR,
        vec![note(0, 960, 60), note(960, 960, 64)],
    );
    window.open_devices();
    window.set_device_mode("graph");
    if expanded {
        window.expand_dock();
    }
    (window, track, device)
}

fn suite_of(window: &mut Window, device: DeviceId) -> Suite {
    window
        .wb()
        .project()
        .device(device)
        .and_then(|found| found.inner.as_deref().cloned())
        .expect("a suite device")
}

fn node_of(window: &mut Window, device: DeviceId, kind: &str) -> DeviceId {
    suite_of(window, device)
        .nodes
        .iter()
        .find(|node| node.kind.as_str() == kind)
        .map(|node| node.id)
        .unwrap_or_else(|| panic!("no node of kind {kind}"))
}

fn stored(window: &mut Window, device: DeviceId, node: DeviceId) -> Option<(f32, f32)> {
    window
        .wb()
        .project()
        .node_position(device, node)
        .expect("a direct node of the suite")
        .map(|at| (at.x(), at.y()))
}

fn steps(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

fn redo_steps(window: &mut Window) -> usize {
    window.wb().studio().history().redo_len()
}

fn position(x: f32, y: f32) -> Option<NodePosition> {
    Some(NodePosition::new(x, y).expect("a valid position"))
}

fn place_command(device: DeviceId, node: DeviceId, x: f32, y: f32) -> Command {
    Command::SetNodePosition {
        owner: device,
        node,
        position: position(x, y),
    }
}

fn drag_header(window: &mut Window, name: &str, dx: f32, dy: f32) -> (Point, Point) {
    let from = window.graph_header(name);
    let to = Point::new(from.x + dx, from.y + dy);
    window.drag(from, to);
    (from, to)
}

fn assert_place_is_stored(window: &mut Window, device: DeviceId, node: DeviceId) {
    let place = window.graph_place("Lowpass");
    assert_eq!(
        stored(window, device, node),
        Some((place.x, place.y)),
        "the rect on screen is the stored place"
    );
}

fn dragging_a_header_stores_one_position(tag: &str, expanded: bool) {
    let (mut window, _, device) = graph_window(tag, expanded);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    assert!(
        suite_of(&mut window, device).node_positions.is_empty(),
        "a fresh synth lays out automatically"
    );
    let before = window.graph_node("Lowpass").1;
    let place = window.graph_place("Lowpass");
    let neighbours: Vec<_> = ["Osc", "Adsr", "Lfo", "Note"]
        .iter()
        .map(|name| (*name, window.graph_node(name).1))
        .collect();
    let start = steps(&mut window);

    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    assert_eq!(steps(&mut window), start + 1, "one undo step per move");
    let moved = snapped_move(place);
    assert_eq!(stored(&mut window, device, lowpass), Some(moved));
    let after = window.graph_node("Lowpass").1;
    assert_eq!(
        after,
        purloom_gfx::Rect::new(
            before.x + (moved.0 - place.x),
            before.y + (moved.1 - place.y),
            before.width,
            before.height
        )
    );
    assert_place_is_stored(&mut window, device, lowpass);
    for (name, rect) in &neighbours {
        assert_eq!(window.graph_node(name).1, *rect, "{name} keeps its place");
    }
    assert_eq!(window.wb().graph_inspector().unwrap().title, "Lowpass");
    assert!(!window.wb().device_gesture_active());

    assert!(window.wb().undo().changed);
    window.frame(&[]);
    assert_eq!(stored(&mut window, device, lowpass), None);
    assert_eq!(window.graph_node("Lowpass").1, before);
    assert!(window.wb().redo().changed);
    window.frame(&[]);
    assert_eq!(stored(&mut window, device, lowpass), Some(moved));
    assert_eq!(window.graph_node("Lowpass").1, after);
}

#[test]
fn dragging_a_header_in_the_embedded_dock_is_one_undo_step_and_undo_and_redo_read_the_model() {
    dragging_a_header_stores_one_position("positions-embedded", false);
}

#[test]
fn dragging_a_header_in_the_expanded_page_is_one_undo_step_and_undo_and_redo_read_the_model() {
    dragging_a_header_stores_one_position("positions-expanded", true);
}

#[test]
fn an_in_place_click_or_a_jitter_on_a_header_only_selects() {
    let (mut window, _, device) = graph_window("positions-click", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let start = steps(&mut window);
    let header = window.graph_header("Lowpass");
    window.click(header);
    assert_eq!(window.wb().graph_inspector().unwrap().title, "Lowpass");
    let osc = window.graph_header("Osc");
    window.click(osc);
    assert_eq!(window.wb().graph_inspector().unwrap().title, "Osc");
    window.drag(header, Point::new(header.x + 2.0, header.y + 1.0));
    assert_eq!(window.wb().graph_inspector().unwrap().title, "Lowpass");
    assert_eq!(steps(&mut window), start);
    assert_eq!(stored(&mut window, device, lowpass), None);
}

#[test]
fn a_drag_that_ends_where_it_started_commits_nothing_and_keeps_the_redo_stack() {
    let (mut window, _, device) = graph_window("positions-return", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    let (start, redo) = (steps(&mut window), redo_steps(&mut window));
    assert_eq!(redo, 1);

    let from = window.graph_header("Lowpass");
    window.press_at(from);
    window.move_to(Point::new(from.x + 50.0, from.y + 30.0));
    window.move_to(Point::new(from.x + 5.0, from.y + 5.0));
    window.move_to(from);
    window.release_at(from);
    assert_eq!(steps(&mut window), start);
    assert_eq!(redo_steps(&mut window), redo, "the redo stack survives");
    assert_eq!(stored(&mut window, device, lowpass), None);
    assert!(window.wb().redo().changed);
}

#[test]
fn reset_position_commits_none_once_and_only_while_a_position_is_stored() {
    let (mut window, _, device) = graph_window("positions-reset", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let automatic = window.graph_node("Lowpass").1;
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    let moved = stored(&mut window, device, lowpass);
    assert!(moved.is_some());
    let reset = window.inspector_button("reset");
    let start = steps(&mut window);
    window.click(reset);
    assert_eq!(steps(&mut window), start + 1, "one commit of None");
    assert_eq!(stored(&mut window, device, lowpass), None);
    assert_eq!(window.graph_node("Lowpass").1, automatic);

    assert!(window.wb().undo().changed);
    window.frame(&[]);
    assert_eq!(stored(&mut window, device, lowpass), moved);
    assert!(window.wb().redo().changed);
    window.frame(&[]);
    assert_eq!(stored(&mut window, device, lowpass), None);
}

#[test]
fn reset_acts_on_the_selected_node_only() {
    let (mut window, _, device) = graph_window("positions-reset-one", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let adsr = node_of(&mut window, device, "purloom.adsr");
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    drag_header(&mut window, "Adsr", -40.0, -20.0);
    let (low, env) = (
        stored(&mut window, device, lowpass),
        stored(&mut window, device, adsr),
    );
    assert!(low.is_some() && env.is_some());
    let header = window.graph_header("Lowpass");
    window.click(header);
    let reset = window.inspector_button("reset");
    window.click(reset);
    assert_eq!(stored(&mut window, device, lowpass), None);
    assert_eq!(stored(&mut window, device, adsr), env);
}

#[test]
fn the_inspector_knobs_and_the_wires_still_work_on_a_positioned_node() {
    let (mut window, _, device) = graph_window("positions-panel", false);
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    let inspector = window.wb().graph_inspector().unwrap();
    let index = inspector
        .controls
        .iter()
        .position(|item| item.control.label == "Cutoff")
        .expect("a cutoff knob");
    let addr = purloom_core::Addr {
        device,
        key: purloom_core::ParamKey::new("cutoff").unwrap(),
    };
    let before = window.wb().studio().device_param_value(&addr).unwrap();
    let start = steps(&mut window);
    let knob = window.inspector_knob(index);
    window.drag(knob, Point::new(knob.x, knob.y + 60.0));
    let after = window.wb().studio().device_param_value(&addr).unwrap();
    assert!(after < before - 0.1, "{before} -> {after}");
    assert_eq!(steps(&mut window), start + 1);

    let wires = suite_of(&mut window, device).wires.len();
    let over = window.graph_canvas().center();
    window.frame(&[Event::PointerMoved(over)]);
    window.frame(&[Event::Wheel {
        at: over,
        dx: 0.0,
        dy: -100.0 / purloom_ui::SCROLL_LINE_PIXELS,
        modifiers: Modifiers::default(),
    }]);
    window.frame(&[]);
    drag_header(&mut window, "Lfo", 20.0, 0.0);
    let from = window.graph_port_point("Lfo", "Output", true);
    let to = window.graph_port_point("Adsr", "Release", false);
    window.drag(from, to);
    assert_eq!(suite_of(&mut window, device).wires.len(), wires + 1);
}

#[test]
fn saving_and_reopening_read_the_positions_from_the_project_and_the_suite_file() {
    let (mut window, _, device) = graph_window("positions-save", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let adsr = node_of(&mut window, device, "purloom.adsr");
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    drag_header(&mut window, "Adsr", -40.0, -20.0);
    let (low, env) = (
        stored(&mut window, device, lowpass),
        stored(&mut window, device, adsr),
    );
    let (low_rect, env_rect) = (window.graph_node("Lowpass").1, window.graph_node("Adsr").1);
    window.edit(Command::SetEdgeFades(EdgeFades::LEGACY));

    window.key(Key::S, primary());
    window.settle();
    let folder = path_in(&window, "Graph");
    let file = folder.join("project.purloom");
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(header_number(&text, "version"), Some(5), "{text:.200}");
    assert_eq!(header_number(&text, "min_reader"), Some(5));
    assert!(text.contains("\"node_positions\""));
    let saved = open_project(&file)
        .expect("the saved project opens")
        .project;
    let inner = saved.device(device).unwrap().inner.as_deref().unwrap();
    let read = |node: DeviceId| inner.node_position(node).map(|at| (at.x(), at.y()));
    assert_eq!((read(lowpass), read(adsr)), (low, env));
    assert_eq!(inner.node_positions.len(), 2);

    let button = window.device_button("save");
    window.click(button);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.plain(Key::Enter);
    window.settle();
    let suite_file = window.temp.join("basic-synth.purloom-suite");
    let suite_text = fs::read_to_string(&suite_file).unwrap();
    assert_eq!(
        header_number(&suite_text, "version"),
        Some(2),
        "{suite_text:.200}"
    );
    assert_eq!(header_number(&suite_text, "min_reader"), Some(2));
    let def = load_suite(&suite_file).expect("the saved suite loads");
    assert_eq!(def.suite.0.node_positions.len(), 2);
    keep_for_the_old_reader(&file, &suite_file);

    let mut reopened = Window::new("positions-save-reopen");
    reopened.hide_inspector();
    reopened.frame(&[Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    reopened.select_track_row(0);
    reopened.open_devices();
    reopened.set_device_mode("graph");
    assert_eq!(
        steps(&mut reopened),
        0,
        "the reopened window starts a fresh history"
    );
    assert_eq!(reopened.graph_node("Lowpass").1, low_rect);
    assert_eq!(reopened.graph_node("Adsr").1, env_rect);
    assert_eq!(stored(&mut reopened, device, lowpass), low);
}

fn header_number(text: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\":");
    let line = text.lines().find(|line| line.contains(&needle))?;
    let digits: String = line
        .split(&needle)
        .nth(1)?
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn keep_for_the_old_reader(project: &Path, suite: &Path) {
    let Some(folder) = std::env::var_os("PLUTO_NODE_POSITIONS_OUT") else {
        return;
    };
    let folder = Path::new(&folder);
    fs::create_dir_all(folder).unwrap();
    fs::copy(project, folder.join("project-v5.purloom")).unwrap();
    fs::copy(suite, folder.join("suite-v2.purloom-suite")).unwrap();
}

fn begin_node_drag(window: &mut Window) -> (Point, Point) {
    window.wait(2.0);
    let from = window.graph_header("Lowpass");
    let held = Point::new(from.x + DELTA.0, from.y + DELTA.1);
    window.press_at(from);
    window.move_to(held);
    window.frame(&[]);
    assert!(window.wb().device_gesture_active());
    (from, held)
}

fn assert_nothing_moved(window: &mut Window, devices: &[DeviceId], steps_before: usize) {
    assert!(!window.wb().device_gesture_active());
    assert_eq!(steps(window), steps_before);
    for device in devices {
        assert!(
            suite_of(window, *device).node_positions.is_empty(),
            "{device:?} holds a position"
        );
    }
}

fn assert_let_go(window: &mut Window, devices: &[DeviceId], steps_before: usize) {
    assert_nothing_moved(window, devices, steps_before);
    assert!(!window.ui.is_dragging());
}

fn assert_next_drag_is_one_step(window: &mut Window, device: DeviceId, steps_before: usize) {
    window.wait(2.0);
    let lowpass = node_of(window, device, "purloom.lowpass");
    let place = window.graph_place("Lowpass");
    drag_header(window, "Lowpass", DELTA.0, DELTA.1);
    assert_eq!(steps(window), steps_before + 1);
    assert_eq!(stored(window, device, lowpass), Some(snapped_move(place)));
}

#[test]
fn hiding_the_dock_under_a_node_drag_cancels_it_and_leaves_editing_free() {
    let (mut window, _, device) = graph_window("positions-hidden", false);
    let start = steps(&mut window);
    let (_, held) = begin_node_drag(&mut window);
    window.frame_in((800, 200), &[]);
    window.frame(&[]);
    assert_nothing_moved(&mut window, &[device], start);
    window.release_at(held);
    assert_let_go(&mut window, &[device], start);
    assert_next_drag_is_one_step(&mut window, device, start);
}

#[test]
fn another_tab_under_a_node_drag_cancels_it() {
    let (mut window, _, device) = graph_window("positions-tab", false);
    let start = steps(&mut window);
    let (_, held) = begin_node_drag(&mut window);
    assert!(window.wb().run_menu_item("Add", "Note clip"));
    window.frame(&[]);
    assert!(!window.wb().devices_open());
    assert_nothing_moved(&mut window, &[device], start + 1);
    window.release_at(held);
    assert_let_go(&mut window, &[device], start + 1);
    window.open_devices();
    window.set_device_mode("graph");
    assert_next_drag_is_one_step(&mut window, device, start + 1);
}

#[test]
fn switching_the_mode_or_the_device_under_a_node_drag_cancels_it() {
    let (mut window, track, first) = graph_window("positions-switch", false);
    let second = window.add_synth(track);
    window.frame(&[]);
    let start = steps(&mut window);

    let (_, held) = begin_node_drag(&mut window);
    window
        .wb()
        .device_action(DeviceAction::Mode(DeviceMode::Layout));
    window.frame(&[]);
    assert_nothing_moved(&mut window, &[first, second], start);
    window.release_at(held);
    assert_let_go(&mut window, &[first, second], start);
    window
        .wb()
        .device_action(DeviceAction::Mode(DeviceMode::Graph));
    window.frame(&[]);

    let (_, held) = begin_node_drag(&mut window);
    window.wb().device_action(DeviceAction::Select(0));
    window.frame(&[]);
    assert_nothing_moved(&mut window, &[first, second], start);
    window.release_at(held);
    assert_let_go(&mut window, &[first, second], start);

    window.wb().device_action(DeviceAction::Select(1));
    window.frame(&[]);
    assert_next_drag_is_one_step(&mut window, first, start);
    assert!(
        suite_of(&mut window, second).node_positions.is_empty(),
        "the other device was never touched"
    );
}

#[test]
fn escape_and_focus_loss_under_a_node_drag_commit_nothing_for_the_rest_of_the_pointer_sequence() {
    let (mut window, _, device) = graph_window("positions-escape", false);
    let start = steps(&mut window);

    let (_, held) = begin_node_drag(&mut window);
    window.frame_whole(&[Event::Key {
        key: Key::Escape,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }]);
    window.frame_whole(&[Event::PointerReleased { at: held }]);
    window.frame_whole(&[]);
    assert_let_go(&mut window, &[device], start);

    let (_, held) = begin_node_drag(&mut window);
    window.plain(Key::Escape);
    window.move_to(Point::new(held.x + 30.0, held.y + 10.0));
    window.release_at(held);
    assert_let_go(&mut window, &[device], start);

    let (_, held) = begin_node_drag(&mut window);
    window.frame(&[Event::Focus(false)]);
    window.move_to(Point::new(held.x + 20.0, held.y));
    window.release_at(held);
    assert_let_go(&mut window, &[device], start);
    assert_next_drag_is_one_step(&mut window, device, start);
}

#[test]
fn a_new_project_under_a_node_drag_drops_the_old_capture() {
    let (mut window, _, _) = graph_window("positions-project", false);
    let (_, held) = begin_node_drag(&mut window);
    window.key(Key::N, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.text("Second");
    window.plain(Key::Enter);
    if window.wb().dialog() == Dialog::Question {
        window.plain(Key::D);
    }
    window.settle();
    window.release_at(held);
    assert!(window.wb().studio().is_open());
    assert!(!window.wb().device_gesture_active());
    assert_eq!(steps(&mut window), 0);

    let track = window.add_track("Synth");
    let second = window.add_synth(track);
    window.open_devices();
    window.set_device_mode("graph");
    let start = steps(&mut window);
    assert_next_drag_is_one_step(&mut window, second, start);
}

#[test]
fn removing_a_node_under_a_drag_never_moves_the_node_that_took_its_index() {
    let (mut window, _, device) = graph_window("positions-stale-remove", false);
    let osc = node_of(&mut window, device, "purloom.osc");
    let nodes = window.wb().graph_nodes().len();
    let (_, held) = begin_node_drag(&mut window);
    window.edit(Command::RemoveNode { id: osc });
    window.frame(&[]);
    assert_eq!(window.wb().graph_nodes().len(), nodes - 1);
    let start = steps(&mut window);
    window.release_at(held);
    assert_eq!(
        steps(&mut window),
        start,
        "the stale release commits nothing"
    );
    assert!(suite_of(&mut window, device).node_positions.is_empty());
    assert!(!window.wb().device_gesture_active());
}

#[test]
fn adding_a_node_under_a_drag_cancels_it() {
    let (mut window, _, device) = graph_window("positions-stale-add", false);
    let module = window
        .wb()
        .graph_catalogue()
        .iter()
        .position(|label| label.trim() == "gain")
        .expect("a gain module");
    let (_, held) = begin_node_drag(&mut window);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::Add(module)));
    window.frame(&[]);
    let start = steps(&mut window);
    window.release_at(held);
    assert_eq!(steps(&mut window), start);
    assert!(suite_of(&mut window, device).node_positions.is_empty());
}

#[test]
fn an_undo_under_a_drag_is_not_overwritten_by_the_release() {
    let (mut window, _, device) = graph_window("positions-stale-undo", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    let first = stored(&mut window, device, lowpass);
    assert!(first.is_some());

    let (_, held) = begin_node_drag(&mut window);
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    let start = steps(&mut window);
    window.release_at(held);
    assert_eq!(steps(&mut window), start, "no new step");
    assert_eq!(
        stored(&mut window, device, lowpass),
        None,
        "the undo stands"
    );
    assert_eq!(redo_steps(&mut window), 1);
    assert!(window.wb().redo().changed);
    assert_eq!(stored(&mut window, device, lowpass), first);
}

#[test]
fn an_undo_in_the_same_batch_as_the_release_keeps_the_order_of_the_events() {
    let (mut window, _, device) = graph_window("positions-batch", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let undo = Event::Key {
        key: Key::Z,
        pressed: true,
        repeat: false,
        modifiers: primary(),
    };
    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    let first = stored(&mut window, device, lowpass);
    assert!(first.is_some());
    let base = steps(&mut window);

    let (_, held) = begin_node_drag(&mut window);
    window.frame(&[undo.clone(), Event::PointerReleased { at: held }]);
    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
    assert_eq!(
        steps(&mut window),
        base - 1,
        "the undo came first and stands"
    );
    assert_eq!(stored(&mut window, device, lowpass), None);
    assert_eq!(redo_steps(&mut window), 1);
    assert!(!window.wb().device_gesture_active());

    assert!(window.wb().redo().changed);
    window.frame(&[]);
    assert_eq!(stored(&mut window, device, lowpass), first);
    let (_, held) = begin_node_drag(&mut window);
    window.frame(&[Event::PointerReleased { at: held }, undo]);
    window.frame(&[Event::ModifiersChanged(Modifiers::default())]);
    assert_eq!(
        steps(&mut window),
        base,
        "the release committed, then the undo took it back"
    );
    assert_eq!(stored(&mut window, device, lowpass), first);
    assert_eq!(redo_steps(&mut window), 1);
}

#[test]
fn a_lost_focus_in_the_same_batch_as_the_release_commits_nothing() {
    let (mut window, _, device) = graph_window("positions-focus-batch", false);
    let start = steps(&mut window);
    let (_, held) = begin_node_drag(&mut window);
    window.frame(&[Event::Focus(false), Event::PointerReleased { at: held }]);
    window.frame(&[]);
    assert_let_go(&mut window, &[device], start);
    assert_next_drag_is_one_step(&mut window, device, start);
}

#[test]
fn a_command_that_moves_the_same_node_under_a_drag_wins_over_the_release() {
    let (mut window, _, device) = graph_window("positions-stale-edit", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let (_, held) = begin_node_drag(&mut window);
    window.edit(place_command(device, lowpass, 5.0, 7.0));
    window.frame(&[]);
    let start = steps(&mut window);
    window.release_at(held);
    assert_eq!(steps(&mut window), start);
    assert_eq!(stored(&mut window, device, lowpass), Some((5.0, 7.0)));
}

#[test]
fn a_change_to_another_node_under_a_drag_does_not_disturb_it() {
    let (mut window, _, device) = graph_window("positions-other", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let osc = node_of(&mut window, device, "purloom.osc");
    let place = window.graph_place("Lowpass");
    let (_, held) = begin_node_drag(&mut window);
    window.edit(place_command(device, osc, 300.0, 20.0));
    window.frame(&[]);
    assert!(window.wb().device_gesture_active());
    window.release_at(held);
    assert_eq!(
        stored(&mut window, device, lowpass),
        Some(snapped_move(place))
    );
    assert_eq!(stored(&mut window, device, osc), Some((300.0, 20.0)));
}

#[test]
fn the_app_refuses_a_stale_foreign_or_malformed_move_and_reset_and_takes_the_right_one() {
    let (mut window, _, device) = graph_window("positions-inject", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let (index, _) = window.graph_node("Lowpass");
    let last = window.wb().graph_nodes().len() - 1;
    let epoch = window.wb().graph_epoch().expect("a graph model");
    let start = steps(&mut window);
    let to = Point::new(700.0, 20.0);
    let send = |window: &mut Window, action: DeviceGraphAction| {
        window.wb().device_action(DeviceAction::Graph(action));
        window.frame(&[]);
    };
    let refused = [
        DeviceGraphAction::Move {
            node: index,
            from: None,
            to,
            epoch: epoch ^ 1,
        },
        DeviceGraphAction::Move {
            node: index,
            from: Some(Point::new(1.0, 1.0)),
            to,
            epoch,
        },
        DeviceGraphAction::Move {
            node: 0,
            from: None,
            to,
            epoch,
        },
        DeviceGraphAction::Move {
            node: last,
            from: None,
            to,
            epoch,
        },
        DeviceGraphAction::Move {
            node: 9_999,
            from: None,
            to,
            epoch,
        },
        DeviceGraphAction::Move {
            node: index,
            from: None,
            to: Point::new(f32::NAN, 0.0),
            epoch,
        },
        DeviceGraphAction::Move {
            node: index,
            from: None,
            to: Point::new(2.0e9, 0.0),
            epoch,
        },
        DeviceGraphAction::ResetPosition {
            node: index,
            epoch: epoch ^ 1,
        },
        DeviceGraphAction::ResetPosition { node: 0, epoch },
    ];
    for action in refused {
        send(&mut window, action);
        assert_eq!(steps(&mut window), start, "{action:?}");
        assert!(
            suite_of(&mut window, device).node_positions.is_empty(),
            "{action:?}"
        );
    }

    send(
        &mut window,
        DeviceGraphAction::Move {
            node: index,
            from: None,
            to,
            epoch,
        },
    );
    assert_eq!(steps(&mut window), start + 1);
    assert_eq!(stored(&mut window, device, lowpass), Some((700.0, 20.0)));
    assert_eq!(
        window.wb().graph_epoch(),
        Some(epoch),
        "a position never changes the epoch"
    );

    let again = DeviceGraphAction::Move {
        node: index,
        from: None,
        to: Point::new(10.0, 10.0),
        epoch,
    };
    send(&mut window, again);
    assert_eq!(
        steps(&mut window),
        start + 1,
        "the old origin no longer matches"
    );
    assert_eq!(stored(&mut window, device, lowpass), Some((700.0, 20.0)));

    send(
        &mut window,
        DeviceGraphAction::ResetPosition { node: index, epoch },
    );
    assert_eq!(steps(&mut window), start + 2);
    assert_eq!(stored(&mut window, device, lowpass), None);
    send(
        &mut window,
        DeviceGraphAction::ResetPosition { node: index, epoch },
    );
    assert_eq!(
        steps(&mut window),
        start + 2,
        "a reset of an automatic node is no step"
    );
}

#[test]
fn a_move_built_for_the_device_shown_before_a_switch_is_dropped_without_a_word() {
    let (mut window, track, first) = graph_window("positions-owner", false);
    let second = window.add_synth(track);
    window.frame(&[]);
    let (index, _) = window.graph_node("Lowpass");
    let epoch = window.wb().graph_epoch().expect("a graph model");
    let (start, said) = (steps(&mut window), window.wb().status_message());
    window.wb().device_action(DeviceAction::Select(0));
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::Move {
            node: index,
            from: None,
            to: Point::new(700.0, 20.0),
            epoch,
        }));
    window.frame(&[]);
    assert_eq!(steps(&mut window), start);
    assert_eq!(
        window.wb().status_message(),
        said,
        "no refusal reached the user"
    );
    assert!(suite_of(&mut window, first).node_positions.is_empty());
    assert!(suite_of(&mut window, second).node_positions.is_empty());
}

#[test]
fn the_same_logical_gesture_stores_the_same_position_at_any_display_scale() {
    let mut found = Vec::new();
    for scale in [1.0_f32, 1.5, 2.0] {
        let (mut window, _, device) = graph_window("positions-scale", false);
        window.scale = scale;
        window.frame(&[]);
        let lowpass = node_of(&mut window, device, "purloom.lowpass");
        drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
        found.push(stored(&mut window, device, lowpass));
    }
    assert_eq!(found[0], Some((680.0, 40.0)));
    assert_eq!(found[1], found[0], "scale 1.5");
    assert_eq!(found[2], found[0], "scale 2");
}

#[test]
fn a_drag_past_the_edges_of_the_canvas_stops_at_the_margin_in_both_docks() {
    for expanded in [false, true] {
        let (mut window, _, device) = graph_window("positions-edges", expanded);
        let lowpass = node_of(&mut window, device, "purloom.lowpass");
        let canvas = window.graph_canvas();
        let far = Point::new(canvas.right() - 20.0, canvas.bottom() - 20.0);
        let header = window.graph_header("Lowpass");
        window.drag(header, far);
        let placed = stored(&mut window, device, lowpass).expect("stored far position");
        assert!(placed.0 > 700.0 && placed.1 > 40.0, "{placed:?}");
        assert!(
            placed.0.abs() <= purloom_ui::views::POSITION_LIMIT
                && placed.1.abs() <= purloom_ui::views::POSITION_LIMIT
        );

        let header = window.graph_header("Lowpass");
        window.drag(header, Point::new(-5_000.0, -5_000.0));
        let back = stored(&mut window, device, lowpass).expect("stored negative position");
        assert!(back.0 < 0.0 && back.1 < 0.0, "{back:?}");
    }
}

#[test]
fn panning_never_changes_a_stored_place_and_a_drag_after_panning_stores_the_logical_place() {
    let (mut window, _, device) = graph_window("positions-pan", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let place = window.graph_place("Lowpass");
    let canvas = window.graph_canvas();
    let empty = Point::new(canvas.x + 40.0, canvas.bottom() - 20.0);
    let start = steps(&mut window);
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let alt_drag = |window: &mut Window, from: Point, to: Point| {
        window.frame(&[Event::PointerMoved(from)]);
        window.frame(&[Event::PointerPressed {
            at: from,
            modifiers: alt,
        }]);
        window.frame(&[Event::PointerMoved(to)]);
        window.frame(&[Event::PointerReleased { at: to }]);
        window.frame(&[]);
    };
    alt_drag(&mut window, empty, Point::new(empty.x + 90.0, empty.y));
    assert_eq!(window.wb().graph_pan(), Point::new(90.0, 0.0));
    alt_drag(&mut window, empty, Point::new(empty.x - 190.0, empty.y));
    assert_eq!(window.wb().graph_pan(), Point::new(-100.0, 0.0));
    assert_eq!(steps(&mut window), start, "a pan is not an edit");
    assert_eq!(window.graph_place("Lowpass"), place);

    drag_header(&mut window, "Lowpass", DELTA.0, DELTA.1);
    let moved = snapped_move(place);
    assert_eq!(stored(&mut window, device, lowpass), Some(moved));
    alt_drag(&mut window, empty, Point::new(empty.x - 50.0, empty.y));
    assert_eq!(window.wb().graph_pan(), Point::new(-150.0, 0.0));
    assert_eq!(
        stored(&mut window, device, lowpass),
        Some(moved),
        "the stored place does not follow the pan"
    );
    assert_eq!(steps(&mut window), start + 1);
}

#[test]
fn a_stored_position_outside_the_old_pan_range_can_still_be_reached() {
    let (mut window, _, device) = graph_window("positions-reach", false);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let canvas = window.graph_canvas();
    let over = canvas.center();
    let turn = |window: &mut Window, dx_px: f32, dy_px: f32| {
        let lines_x = dx_px / purloom_ui::SCROLL_LINE_PIXELS;
        let lines_y = dy_px / purloom_ui::SCROLL_LINE_PIXELS;
        window.frame(&[Event::PointerMoved(over)]);
        window.frame(&[Event::Wheel {
            at: over,
            dx: lines_x,
            dy: lines_y,
            modifiers: Modifiers::default(),
        }]);
        window.frame(&[]);
    };
    window.edit(place_command(device, lowpass, 30_000.0, 25_000.0));
    window.frame(&[]);
    turn(&mut window, -30_000.0, -25_000.0);
    assert_eq!(window.wb().graph_pan(), Point::new(-30_000.0, -25_000.0));
    let rect = window.graph_node("Lowpass").1;
    assert_eq!((rect.x, rect.y), (canvas.x + 16.0, canvas.y + 16.0));

    window.edit(place_command(device, lowpass, -300.0, -150.0));
    window.frame(&[]);
    turn(&mut window, 30_300.0, 25_150.0);
    assert_eq!(window.wb().graph_pan(), Point::new(300.0, 150.0));
    let rect = window.graph_node("Lowpass").1;
    assert_eq!((rect.x, rect.y), (canvas.x + 16.0, canvas.y + 16.0));
    let header = window.graph_header("Lowpass");
    window.click(header);
    assert_eq!(window.wb().graph_inspector().unwrap().title, "Lowpass");
}

#[test]
fn a_position_command_for_a_missing_or_foreign_node_changes_nothing_and_says_so() {
    let (mut window, track, device) = graph_window("positions-foreign", false);
    let second = window.add_synth(track);
    let lowpass = node_of(&mut window, device, "purloom.lowpass");
    let foreign = node_of(&mut window, second, "purloom.lowpass");
    let start = steps(&mut window);
    for (owner, node) in [
        (device, foreign),
        (second, lowpass),
        (device, DeviceId(u64::MAX)),
    ] {
        let applied = window.wb().commit(place_command(owner, node, 10.0, 10.0));
        assert!(!applied.changed && applied.message.is_some(), "{applied:?}");
    }
    assert_eq!(steps(&mut window), start);
    assert!(suite_of(&mut window, device).node_positions.is_empty());
    assert!(suite_of(&mut window, second).node_positions.is_empty());
}
