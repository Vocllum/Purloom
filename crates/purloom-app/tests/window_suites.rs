mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::Dialog;
use purloom_core::{load_suite, DeviceId, TrackId};
use purloom_ui::views::{DeviceAction, GraphAction};
use purloom_ui::Key;
use window_rig::{note, Window};

const BAR: i64 = 3_840;

fn rack(tag: &str) -> (Window, TrackId, DeviceId) {
    let mut window = Window::new(tag);
    window.create_project("Suites");
    let track = window.add_track("Synth");
    let device = window.add_synth(track);
    window.add_phrase(track, 0, 2 * BAR, vec![note(0, 960, 60)]);
    window.open_devices();
    (window, track, device)
}

fn device_count(window: &mut Window, track: TrackId) -> usize {
    window
        .wb()
        .project()
        .tracks()
        .iter()
        .find(|candidate| candidate.id == track)
        .map_or(0, |found| found.devices.len())
}

fn save(window: &mut Window) -> std::path::PathBuf {
    let button = window.device_button("save");
    window.click(button);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.plain(Key::Enter);
    window.settle();
    window.temp.join("basic-synth.purloom-suite")
}

#[test]
fn save_suite_goes_through_the_chooser_and_the_file_holds_the_graph_panel_and_presets() {
    let (mut window, _, _) = rack("suite-save");
    let path = save(&mut window);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(path.is_file(), "{path:?}");
    let def = load_suite(&path).expect("the saved file loads");
    let suite = def.suite.0;
    assert_eq!(suite.nodes.len(), 9);
    assert_eq!(suite.panels.len(), 1);
    assert_eq!(suite.presets.len(), 1);
    assert!(window.wb().toast_count() > 0);
}

#[test]
fn a_saved_suite_is_inserted_on_the_selected_track_from_the_browser_in_one_undo_step() {
    let (mut window, track, _) = rack("suite-insert");
    let path = save(&mut window);
    let toggle = window_rig_browser_toggle(&mut window);
    window.click(toggle);
    window.select_track_row(0);
    let before = device_count(&mut window, track);
    let steps = window.wb().studio().history().undo_len();
    let button = window.browser_suite_button();
    window.click(button);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(&path);
    window.plain(Key::Enter);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(device_count(&mut window, track), before + 1);
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(device_count(&mut window, track), before);
}

#[test]
fn a_saved_suite_nests_inside_the_graph_of_another_device() {
    let (mut window, track, device) = rack("suite-nest");
    let path = save(&mut window);
    window.set_device_mode("graph");
    let nodes = |window: &mut Window| {
        window
            .wb()
            .project()
            .device(device)
            .and_then(|found| found.inner.as_deref())
            .map_or(0, |suite| suite.nodes.len())
    };
    let before = nodes(&mut window);
    let catalogue = window.wb().graph_catalogue();
    assert_eq!(catalogue[0].trim(), "From file...");
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Add(0)));
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(&path);
    window.plain(Key::Enter);
    window.settle();
    assert_eq!(nodes(&mut window), before + 1);
    let suite = window
        .wb()
        .project()
        .device(device)
        .and_then(|found| found.inner.as_deref().cloned())
        .unwrap();
    assert!(suite.nodes.last().unwrap().inner.is_some());
    assert_eq!(device_count(&mut window, track), 1);
}

#[test]
fn cancelling_the_suite_chooser_changes_nothing() {
    let (mut window, track, _) = rack("suite-cancel");
    let before = window.wb().project().snapshot();
    let button = window.device_button("save");
    window.click(button);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(*window.wb().project() == before);
    assert!(!window.temp.join("basic-synth.purloom-suite").exists());
    assert_eq!(device_count(&mut window, track), 1);
}

fn window_rig_browser_toggle(window: &mut Window) -> purloom_gfx::Point {
    let layout = window.layout();
    let band = layout.pages;
    purloom_gfx::Point::new(band.right() - 12.0 - 42.0, band.center().y)
}
