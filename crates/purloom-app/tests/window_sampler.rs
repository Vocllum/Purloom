mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::Dialog;
use purloom_core::{DeviceId, TrackId};
use purloom_gfx::Point;
use purloom_ui::views::{DeviceAction, GraphAction};
use purloom_ui::Key;
use window_rig::{note, path_in, primary, Window};

const BAR: i64 = 3_840;

fn sampler_window(tag: &str) -> (Window, DeviceId, DeviceId) {
    let mut window = Window::new(tag);
    window.create_project("Sampler");
    let track: TrackId = window.add_track("Synth");
    let owner = window.add_synth(track);
    window.add_phrase(track, 0, 2 * BAR, vec![note(0, 480, 60)]);
    window.open_devices();
    window.set_device_mode("graph");
    window.expand_dock();
    let module = window
        .wb()
        .graph_catalogue()
        .iter()
        .position(|label| label.trim() == "sampler")
        .expect("a sampler module in the catalogue");
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::Add(module)));
    window.frame(&[]);
    window.frame(&[]);
    let node = window
        .wb()
        .project()
        .device(owner)
        .and_then(|found| found.inner.as_deref())
        .and_then(|suite| suite.nodes.last())
        .map(|node| node.id)
        .expect("the added node");
    (window, owner, node)
}

fn asset_count(window: &mut Window, owner: DeviceId, node: DeviceId) -> usize {
    window
        .wb()
        .project()
        .device(owner)
        .and_then(|found| found.inner.as_deref())
        .and_then(|suite| suite.nodes.iter().find(|candidate| candidate.id == node))
        .map_or(0, |found| found.assets.len())
}

#[test]
fn the_inspector_of_a_sampler_node_shows_its_empty_slot() {
    let (mut window, _, _) = sampler_window("sampler-empty");
    let inspector = window.wb().graph_inspector().expect("an inspector");
    assert_eq!(inspector.samples.len(), 1, "{inspector:?}");
    assert_eq!(inspector.samples[0].file, None);
}

#[test]
fn choose_binds_a_wav_to_the_slot_and_clear_and_undo_move_it_back_and_forth() {
    let (mut window, owner, node) = sampler_window("sampler-choose");
    let files = window.write_wavs();
    let folder = path_in(&window, "samples");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(&files[0], folder.join("kick.wav")).unwrap();
    let before = window.wb().studio().history().undo_len();

    let pick = window.sample_button(0, "file");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(&folder);
    window.chooser_row(0);
    window.chooser_confirm();
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(asset_count(&mut window, owner, node), 1);
    let shown = window.wb().graph_inspector().unwrap().samples[0]
        .file
        .clone();
    assert_eq!(
        shown.as_deref(),
        Some("kick.wav"),
        "the slot names its file"
    );
    assert!(window.wb().studio().history().undo_len() > before);

    let clear = window.sample_button(0, "clear");
    window.click(clear);
    assert_eq!(asset_count(&mut window, owner, node), 0);
    assert!(window.wb().undo().changed);
    assert_eq!(asset_count(&mut window, owner, node), 1);
}

#[test]
fn cancelling_the_chooser_leaves_the_slot_alone_and_the_next_import_goes_to_the_arrangement() {
    let (mut window, owner, node) = sampler_window("sampler-cancel");
    let pick = window.sample_button(0, "file");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(asset_count(&mut window, owner, node), 0);

    let clips = window.wb().project().clips().len();
    window.import_three();
    assert!(window.wb().project().clips().len() > clips);
    assert_eq!(asset_count(&mut window, owner, node), 0);
}

fn node_asset(
    window: &mut Window,
    owner: DeviceId,
    node: DeviceId,
) -> Option<purloom_core::AssetId> {
    window
        .wb()
        .project()
        .device(owner)
        .and_then(|found| found.inner.as_deref())
        .and_then(|suite| suite.nodes.iter().find(|candidate| candidate.id == node))
        .and_then(|found| found.assets.values().next().copied())
}

fn reselect_the_sampler(window: &mut Window) {
    window.select_track_row(0);
    window.frame(&[]);
    let header = window.graph_header("Sampler");
    window.click(header);
}

fn open_browser(window: &mut Window) {
    let band = window.layout().pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    assert!(window.layout().browser.width > 0.0, "the browser opened");
    window.frame(&[]);
}

fn browser_row(window: &mut Window, name: &str) -> Point {
    let layout = window.layout();
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no browser row named {name}"));
    let top = layout.browser.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    Point::new(layout.browser.x + 70.0, top + 22.0 + 44.0 * index as f32)
}

#[test]
fn a_project_audio_file_binds_through_the_project_menu_and_the_slot_names_it() {
    let (mut window, owner, node) = sampler_window("sampler-project");
    window.import_three();
    reselect_the_sampler(&mut window);
    let assets = window.wb().project().assets().len();
    assert!(assets >= 3);
    let menu = window.sample_button(0, "project");
    window.click(menu);
    window.plain(Key::Escape);
    assert_eq!(asset_count(&mut window, owner, node), 0);

    let before = window.wb().studio().history().undo_len();
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::UseAsset {
            slot: 0,
            asset: 0,
        }));
    window.frame(&[]);
    assert_eq!(asset_count(&mut window, owner, node), 1);
    assert_eq!(window.wb().studio().history().undo_len(), before + 1);
    let shown = window.wb().graph_inspector().unwrap().samples[0].clone();
    assert!(shown.file.is_some() && !shown.missing, "{shown:?}");
    assert!(window.wb().undo().changed);
    assert_eq!(asset_count(&mut window, owner, node), 0);
}

#[test]
fn the_browser_binds_a_project_audio_file_to_the_selected_slot() {
    let (mut window, owner, node) = sampler_window("sampler-browser");
    window.import_three();
    reselect_the_sampler(&mut window);
    open_browser(&mut window);
    let name = window
        .wb()
        .browser_entries()
        .iter()
        .find(|entry| matches!(entry.id, purloom_app::studio::BrowserId::Asset(_)))
        .map(|entry| entry.name.clone())
        .expect("a project audio entry");
    let row = browser_row(&mut window, &name);
    window.click(row);
    let layout = window.layout();
    let button = Point::new(
        layout.browser.right() - 12.0 - 96.0 - 4.0 - 44.0,
        layout.browser.bottom() - 8.0 - 14.0,
    );
    let before = window.wb().studio().history().undo_len();
    window.click(button);
    assert_eq!(asset_count(&mut window, owner, node), 1);
    assert_eq!(window.wb().studio().history().undo_len(), before + 1);
    assert!(node_asset(&mut window, owner, node).is_some());
}

#[test]
fn a_bound_file_that_went_missing_is_marked_in_the_slot_after_reopening() {
    let (mut window, owner, node) = sampler_window("sampler-missing");
    window.import_three();
    window
        .wb()
        .device_action(DeviceAction::Graph(GraphAction::UseAsset {
            slot: 0,
            asset: 0,
        }));
    window.frame(&[]);
    let asset = node_asset(&mut window, owner, node).expect("a bound asset");
    let rel = window.wb().project().assets()[&asset].rel_path.clone();
    window.key(Key::S, primary());
    window.settle();
    let folder = path_in(&window, "Sampler");
    std::fs::remove_file(folder.join(&rel)).expect("the asset file exists in the project");

    let mut reopened = Window::new("sampler-missing-reopen");
    reopened.frame(&[purloom_ui::Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    reopened.select_track_row(0);
    reopened.click_detail_tab("Devices");
    reopened.frame(&[]);
    reopened.set_device_mode("graph");
    reopened.expand_dock();
    let header = reopened.graph_header("Sampler");
    reopened.click(header);
    let shown = reopened.wb().graph_inspector().unwrap().samples[0].clone();
    assert!(shown.file.is_some(), "{shown:?}");
    assert!(shown.missing, "{shown:?}");
}
