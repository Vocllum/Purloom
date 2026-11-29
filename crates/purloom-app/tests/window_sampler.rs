mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::path::{Path, PathBuf};
use std::time::Instant;

use purloom_app::Dialog;
use purloom_audio_io::OutputFormat;
use purloom_core::{AssetId, Command, DeviceId, ModuleKind, ParamKey, TrackId, SUITE_KIND};
use purloom_engine::factory_def;
use purloom_gfx::Point;
use purloom_ui::views::{DeviceAction, DeviceGraphAction, DeviceMode};
use purloom_ui::{Event, Key};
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::Add(module)));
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
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn browser_row(window: &mut Window, name: &str) -> Point {
    let layout = window.layout();
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no browser row named {name}"));
    let top = layout.browser.y + 28.0 + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    let body_bottom = layout.browser.bottom() - 110.0;
    let list_center = Point::new(layout.browser.x + 70.0, (top + body_bottom) * 0.5);
    for _ in 0..24 {
        let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
        if y <= body_bottom - 18.0 {
            return Point::new(layout.browser.x + 70.0, y);
        }
        window.frame(&[
            purloom_ui::Event::PointerMoved(list_center),
            purloom_ui::Event::Wheel {
                at: list_center,
                dx: 0.0,
                dy: -3.0,
                modifiers: purloom_ui::Modifiers::default(),
            },
        ]);
    }
    let y = top + 22.0 + 44.0 * index as f32 - window.wb().browser_scroll();
    Point::new(layout.browser.x + 70.0, y)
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::UseAsset {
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
        .device_action(DeviceAction::Graph(DeviceGraphAction::UseAsset {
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

const KICK: &str = "Kick";
const SNARE: &str = "Snare";

fn add_kit(window: &mut Window, track: TrackId) -> DeviceId {
    let def = factory_def("purloom.drum-kit", 1).unwrap().unwrap();
    let insert = Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    };
    DeviceId(window.edit(insert).changes.created[0])
}

fn pad_suite(window: &mut Window, rack: DeviceId, pad: &str) -> DeviceId {
    window
        .wb()
        .project()
        .device(rack)
        .and_then(|device| device.inner.as_deref())
        .and_then(|kit| {
            kit.nodes
                .iter()
                .find(|node| node.inner.as_deref().is_some_and(|suite| suite.name == pad))
        })
        .map(|node| node.id)
        .unwrap_or_else(|| panic!("no {pad} pad in the kit"))
}

fn sampler_in_pad(window: &mut Window, rack: DeviceId, pad: &str) -> DeviceId {
    let suite = pad_suite(window, rack, pad);
    window
        .wb()
        .project()
        .device(suite)
        .and_then(|device| device.inner.as_deref())
        .and_then(|inner| {
            inner
                .nodes
                .iter()
                .find(|leaf| leaf.kind.as_str() == "purloom.sampler")
        })
        .map(|leaf| leaf.id)
        .unwrap_or_else(|| panic!("no sampler inside the {pad} pad"))
}

fn kit_window(tag: &str) -> (Window, DeviceId, DeviceId) {
    let mut window = Window::new(tag);
    window.create_project("Kit");
    let track = window.add_track("Drums");
    let rack = add_kit(&mut window, track);
    window.open_devices();
    window.set_device_mode("graph");
    window.expand_dock();
    let kick = sampler_in_pad(&mut window, rack, KICK);
    let snare = sampler_in_pad(&mut window, rack, SNARE);
    (window, kick, snare)
}

fn leaf_asset(window: &mut Window, leaf: DeviceId) -> Option<AssetId> {
    window
        .wb()
        .project()
        .device(leaf)
        .and_then(|device| device.assets.values().next().copied())
}

fn history(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

fn select_pad(window: &mut Window, pad: &str) {
    let header = window.graph_header(pad);
    window.click(header);
    window.frame(&[]);
}

fn back_to_the_kit(window: &mut Window, pad: &str) {
    window.select_track_row(0);
    window.frame(&[]);
    select_pad(window, pad);
}

fn node_index(window: &mut Window, name: &str) -> usize {
    window.graph_node(name).0
}

fn write_hit(dir: &Path, name: &str, seed: u64) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    let bytes = lifecycle_support::wav(4_800, 1, 48_000, OutputFormat::Pcm16, seed);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn pick_chooser_row(window: &mut Window, index: usize) {
    let (width, height) = window_rig::SIZE;
    let x = (width as f32 - 700.0) / 2.0 + 110.0;
    let top = (height as f32 - 500.0) / 2.0 + 40.0 + 28.0 + 8.0;
    window.click(Point::new(x, top + 28.0 * index as f32 + 14.0 + 12.0));
}

fn confirm_chooser(window: &mut Window) {
    let (width, height) = window_rig::SIZE;
    let x = (width as f32 + 700.0) / 2.0 - 16.0 - 76.0;
    let y = (height as f32 + 500.0) / 2.0 - 16.0 - 16.0;
    window.click(Point::new(x, y));
}

fn bind_through_the_project_menu(window: &mut Window, slot: usize, row: usize) {
    let menu = window.sample_button(slot, "project");
    window.click(menu);
    for _ in 0..=row {
        window.plain(Key::Down);
    }
    window.plain(Key::Enter);
    window.frame(&[]);
}

fn bind_through_the_file_chooser(window: &mut Window, folder: &Path) {
    let pick = window.sample_button(0, "file");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(folder);
    pick_chooser_row(window, 0);
    confirm_chooser(window);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
}

#[test]
fn the_inspector_of_a_real_drum_kit_pad_offers_the_slot_of_the_sampler_inside_it() {
    let (mut window, kick, snare) = kit_window("kit-inspector");
    assert_ne!(kick, snare);
    for pad in [KICK, SNARE] {
        select_pad(&mut window, pad);
        let inspector = window.wb().graph_inspector().expect("an inspector");
        assert_eq!(inspector.title, pad);
        assert_eq!(inspector.samples.len(), 1, "{inspector:?}");
        assert_eq!(inspector.samples[0].label, "sample");
        assert_eq!(inspector.samples[0].file, None);
        let knobs: Vec<_> = inspector
            .controls
            .iter()
            .map(|item| item.control.label.as_str())
            .collect();
        assert_eq!(knobs, ["Gain"], "the pad keeps its panel knob");
        assert!(inspector.can_remove);
    }
    let inputs = window.graph_header("Suite inputs");
    window.click(inputs);
    window.frame(&[]);
    let inspector = window.wb().graph_inspector().expect("an inspector");
    assert!(inspector.samples.is_empty(), "{inspector:?}");
}

#[test]
fn a_real_drum_kit_binds_kick_from_the_project_and_snare_from_a_file_then_clears_undoes_and_reopens(
) {
    let (mut window, kick, snare) = kit_window("kit-flow");
    window.import_three();
    let hits = path_in(&window, "hits");
    write_hit(&hits, "snare-hit.wav", 9);

    back_to_the_kit(&mut window, KICK);
    let before = history(&mut window);
    bind_through_the_project_menu(&mut window, 0, 0);
    let kick_asset = leaf_asset(&mut window, kick).expect("the Kick sampler is bound");
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(history(&mut window), before + 1);
    let shown = window.wb().graph_inspector().unwrap().samples[0].clone();
    assert!(shown.file.is_some() && !shown.missing, "{shown:?}");

    select_pad(&mut window, SNARE);
    assert_eq!(window.wb().graph_inspector().unwrap().samples[0].file, None);
    let before = history(&mut window);
    bind_through_the_file_chooser(&mut window, &hits);
    let snare_asset = leaf_asset(&mut window, snare).expect("the Snare sampler is bound");
    assert_ne!(snare_asset, kick_asset);
    assert_eq!(leaf_asset(&mut window, kick), Some(kick_asset));
    assert_eq!(history(&mut window), before + 1);
    let shown = window.wb().graph_inspector().unwrap().samples[0].clone();
    assert_eq!(shown.file.as_deref(), Some("snare-hit.wav"), "{shown:?}");

    select_pad(&mut window, KICK);
    let shown = window.wb().graph_inspector().unwrap().samples[0].clone();
    assert!(shown.file.is_some() && shown.file.as_deref() != Some("snare-hit.wav"));

    let before = history(&mut window);
    let clear = window.sample_button(0, "clear");
    window.click(clear);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), Some(snare_asset));
    assert_eq!(history(&mut window), before + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(leaf_asset(&mut window, kick), Some(kick_asset));
    assert_eq!(leaf_asset(&mut window, snare), Some(snare_asset));
    assert_eq!(history(&mut window), before);

    window.key(Key::S, primary());
    window.settle();
    let folder = path_in(&window, "Kit");
    let mut reopened = Window::new("kit-flow-reopen");
    reopened.frame(&[Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    let rack = reopened
        .wb()
        .project()
        .tracks()
        .iter()
        .find(|track| track.name == "Drums")
        .and_then(|track| track.devices.first())
        .map(|device| device.id)
        .expect("the Drums track keeps its kit");
    let kick = sampler_in_pad(&mut reopened, rack, KICK);
    let snare = sampler_in_pad(&mut reopened, rack, SNARE);
    assert_eq!(leaf_asset(&mut reopened, kick), Some(kick_asset));
    assert_eq!(leaf_asset(&mut reopened, snare), Some(snare_asset));

    reopened.select_track_row(0);
    reopened.click_detail_tab("Devices");
    reopened.frame(&[]);
    reopened.set_device_mode("graph");
    reopened.expand_dock();
    for (pad, name) in [(KICK, None), (SNARE, Some("snare-hit.wav"))] {
        select_pad(&mut reopened, pad);
        let shown = reopened.wb().graph_inspector().unwrap().samples[0].clone();
        assert!(shown.file.is_some() && !shown.missing, "{pad}: {shown:?}");
        if let Some(name) = name {
            assert_eq!(shown.file.as_deref(), Some(name));
        }
    }
}

#[test]
fn an_action_aimed_at_one_pad_never_lands_on_the_pad_selected_after_it() {
    let (mut window, kick, snare) = kit_window("kit-stale-action");
    window.import_three();
    back_to_the_kit(&mut window, KICK);
    bind_through_the_project_menu(&mut window, 0, 0);
    let kick_asset = leaf_asset(&mut window, kick).expect("the Kick sampler is bound");

    let to_snare = node_index(&mut window, SNARE);
    let before = history(&mut window);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::Select(Some(
            to_snare,
        ))));
    for stale in [
        DeviceGraphAction::UseAsset { slot: 0, asset: 1 },
        DeviceGraphAction::ClearSample(0),
        DeviceGraphAction::PickSample(0),
    ] {
        window.wb().device_action(DeviceAction::Graph(stale));
    }
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(leaf_asset(&mut window, kick), Some(kick_asset));
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(history(&mut window), before);

    window.frame(&[]);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::UseAsset {
            slot: 0,
            asset: 1,
        }));
    window.frame(&[]);
    assert!(leaf_asset(&mut window, snare).is_some_and(|asset| asset != kick_asset));
    assert_eq!(leaf_asset(&mut window, kick), Some(kick_asset));
    assert_eq!(history(&mut window), before + 1);
}

#[test]
fn a_file_chooser_opened_for_one_pad_binds_that_pad_even_when_the_selection_moves_meanwhile() {
    let (mut window, kick, snare) = kit_window("kit-stale-chooser");
    let hits = path_in(&window, "hits");
    write_hit(&hits, "kick-hit.wav", 3);
    select_pad(&mut window, KICK);
    let pick = window.sample_button(0, "file");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);

    let to_snare = node_index(&mut window, SNARE);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::Select(Some(
            to_snare,
        ))));
    window.frame(&[]);
    window.chooser_goto(&hits);
    pick_chooser_row(&mut window, 0);
    confirm_chooser(&mut window);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(leaf_asset(&mut window, kick).is_some());
    assert_eq!(leaf_asset(&mut window, snare), None);
}

#[test]
fn a_project_menu_left_open_while_audio_is_dropped_in_closes_instead_of_choosing_from_the_new_list()
{
    let (mut window, kick, snare) = kit_window("kit-stale-menu");
    window.import_three();
    back_to_the_kit(&mut window, KICK);
    let menu = window.sample_button(0, "project");
    window.click(menu);
    window.plain(Key::Down);
    assert!(window.ui.wants_keyboard(), "the menu is open");
    let late = write_hit(&path_in(&window, "late"), "a-late-hit.wav", 5);
    window.frame(&[Event::FilesDropped(vec![late])]);
    window.settle();
    assert!(
        !window.ui.wants_keyboard(),
        "the menu closed when the audio list changed under it"
    );
    let before = history(&mut window);
    window.plain(Key::Enter);
    window.frame(&[]);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(history(&mut window), before);
}

#[test]
fn a_project_menu_left_open_while_another_project_finishes_opening_does_not_come_back() {
    let (mut window, _, _) = kit_window("kit-switch-menu");
    window.import_three();
    window.key(Key::S, primary());
    window.settle();

    let mut other = Window::new("kit-switch-other");
    other.create_project("Other");
    let track = other.add_track("Drums");
    add_kit(&mut other, track);
    other.import_three();
    other.key(Key::S, primary());
    other.settle();
    let target = path_in(&other, "Other");

    let generation = window.wb().studio().generation();
    window.key(Key::O, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(&target);
    confirm_chooser(&mut window);
    assert_eq!(window.wb().dialog(), Dialog::None);

    back_to_the_kit(&mut window, KICK);
    let menu = window.sample_button(0, "project");
    window.click(menu);
    window.plain(Key::Down);
    assert!(window.ui.wants_keyboard(), "the menu is open");
    let deadline = Instant::now() + window_rig::WATCHDOG;
    while window.wb().studio().folder() != Some(target.as_path()) {
        window.poll();
        assert!(Instant::now() < deadline, "the other project never opened");
        std::thread::yield_now();
    }
    assert_ne!(window.wb().studio().generation(), generation);

    window.frame(&[]);
    window.select_track_row(0);
    window.click_detail_tab("Devices");
    window.frame(&[]);
    window.set_device_mode("graph");
    window.expand_dock();
    select_pad(&mut window, KICK);
    assert!(
        !window.ui.wants_keyboard(),
        "the menu of the old project did not come back"
    );
    let before = history(&mut window);
    window.plain(Key::Enter);
    window.frame(&[]);
    let rack = window
        .wb()
        .project()
        .tracks()
        .iter()
        .find(|track| track.name == "Drums")
        .and_then(|track| track.devices.first())
        .map(|device| device.id)
        .expect("the other project keeps its kit");
    let kick = sampler_in_pad(&mut window, rack, KICK);
    let snare = sampler_in_pad(&mut window, rack, SNARE);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(history(&mut window), before);
}

#[test]
fn a_project_menu_left_open_while_the_device_mode_changes_does_not_come_back_or_bind_anything() {
    let (mut window, kick, snare) = kit_window("kit-mode-menu");
    window.import_three();
    back_to_the_kit(&mut window, KICK);
    let menu = window.sample_button(0, "project");
    window.click(menu);
    window.plain(Key::Down);
    assert!(window.ui.wants_keyboard(), "the menu is open");
    window
        .wb()
        .device_action(DeviceAction::Mode(DeviceMode::Panel));
    window.frame(&[]);
    window
        .wb()
        .device_action(DeviceAction::Mode(DeviceMode::Graph));
    window.frame(&[]);
    window.frame(&[]);
    assert!(
        !window.ui.wants_keyboard(),
        "the menu did not come back with the graph"
    );
    let before = history(&mut window);
    window.plain(Key::Enter);
    window.frame(&[]);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(history(&mut window), before);
}

#[test]
fn a_press_that_began_on_one_pads_clear_button_does_not_clear_the_pad_shown_at_its_release() {
    let (mut window, kick, snare) = kit_window("kit-stale-press");
    window.import_three();
    back_to_the_kit(&mut window, KICK);
    bind_through_the_project_menu(&mut window, 0, 0);
    select_pad(&mut window, SNARE);
    bind_through_the_project_menu(&mut window, 0, 1);
    let kick_asset = leaf_asset(&mut window, kick).expect("the Kick sampler is bound");
    let snare_asset = leaf_asset(&mut window, snare).expect("the Snare sampler is bound");
    assert_ne!(kick_asset, snare_asset);

    select_pad(&mut window, KICK);
    let clear = window.sample_button(0, "clear");
    window.press_at(clear);
    let to_snare = node_index(&mut window, SNARE);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::Select(Some(
            to_snare,
        ))));
    window.frame(&[]);
    window.release_at(clear);
    assert_eq!(leaf_asset(&mut window, kick), Some(kick_asset));
    assert_eq!(leaf_asset(&mut window, snare), Some(snare_asset));
}

#[test]
fn the_browser_binds_a_project_audio_file_to_the_selected_drum_pad_only() {
    let (mut window, kick, snare) = kit_window("kit-browser");
    window.import_three();
    back_to_the_kit(&mut window, SNARE);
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
    let before = history(&mut window);
    window.click(button);
    assert!(leaf_asset(&mut window, snare).is_some());
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(history(&mut window), before + 1);
}

#[test]
fn a_selection_with_two_sampler_slots_names_each_row_and_the_browser_never_guesses_between_them() {
    let mut window = Window::new("kit-nested");
    window.create_project("Nested");
    let track = window.add_track("Synth");
    let owner = window.add_synth(track);
    window.open_devices();
    window.set_device_mode("graph");
    window.expand_dock();
    let kit = window
        .wb()
        .graph_catalogue()
        .iter()
        .position(|label| label.trim() == "Drum Kit")
        .expect("the factory Drum Kit in the catalogue");
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::Add(kit)));
    window.frame(&[]);
    window.frame(&[]);
    let rack = window
        .wb()
        .project()
        .device(owner)
        .and_then(|found| found.inner.as_deref())
        .and_then(|suite| suite.nodes.last())
        .map(|node| node.id)
        .expect("the nested kit");
    let kick = sampler_in_pad(&mut window, rack, KICK);
    let snare = sampler_in_pad(&mut window, rack, SNARE);

    let inspector = window.wb().graph_inspector().expect("an inspector");
    assert_eq!(inspector.title, "Drum Kit");
    let labels: Vec<_> = inspector
        .samples
        .iter()
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(labels, ["Kick / sample", "Snare / sample"]);

    window.import_three();
    window.select_track_row(0);
    window.frame(&[]);
    select_pad(&mut window, "Drum Kit");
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
    let before = history(&mut window);
    window.click(button);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(history(&mut window), before);

    bind_through_the_project_menu(&mut window, 1, 0);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert!(leaf_asset(&mut window, snare).is_some());
    assert_eq!(history(&mut window), before + 1);
}

#[test]
fn two_samplers_inside_one_pad_are_numbered_apart_and_each_row_binds_its_own_sampler() {
    let (mut window, kick, _) = kit_window("kit-twin");
    let rack = window
        .wb()
        .project()
        .tracks()
        .iter()
        .find(|track| track.name == "Drums")
        .and_then(|track| track.devices.first())
        .map(|device| device.id)
        .expect("the kit");
    let pad = pad_suite(&mut window, rack, KICK);
    let twin = window.edit(Command::AddNode {
        owner: pad,
        kind: ModuleKind::new("purloom.sampler").unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: None,
    });
    let twin = DeviceId(twin.changes.created[0]);
    window.import_three();
    back_to_the_kit(&mut window, KICK);
    let inspector = window.wb().graph_inspector().expect("an inspector");
    let labels: Vec<_> = inspector
        .samples
        .iter()
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(labels, ["sample 1", "sample 2"]);

    bind_through_the_project_menu(&mut window, 1, 0);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert!(leaf_asset(&mut window, twin).is_some());
}

#[test]
fn an_action_for_a_row_whose_neighbour_vanished_is_refused_until_the_inspector_refreshes() {
    let (mut window, kick, _) = kit_window("kit-twin-gone");
    let rack = window
        .wb()
        .project()
        .tracks()
        .iter()
        .find(|track| track.name == "Drums")
        .and_then(|track| track.devices.first())
        .map(|device| device.id)
        .expect("the kit");
    let pad = pad_suite(&mut window, rack, KICK);
    let twin = window.edit(Command::AddNode {
        owner: pad,
        kind: ModuleKind::new("purloom.sampler").unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: None,
    });
    let twin = DeviceId(twin.changes.created[0]);
    window.import_three();
    back_to_the_kit(&mut window, KICK);
    bind_through_the_project_menu(&mut window, 1, 0);
    let bound = leaf_asset(&mut window, twin).expect("the second sampler is bound");

    let removed = window.wb().commit(Command::RemoveNode { id: kick });
    assert!(removed.changed, "{removed:?}");
    let before = history(&mut window);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::ClearSample(1)));
    assert_eq!(leaf_asset(&mut window, twin), Some(bound));
    assert_eq!(history(&mut window), before);

    window.frame(&[]);
    window
        .wb()
        .device_action(DeviceAction::Graph(DeviceGraphAction::ClearSample(0)));
    assert_eq!(leaf_asset(&mut window, twin), None);
}

fn counts(window: &mut Window) -> (usize, usize, usize) {
    let project = window.wb().project();
    (
        project.tracks().len(),
        project.clips().len(),
        project.assets().len(),
    )
}

fn open_chooser_for(window: &mut Window, pad: &str) {
    select_pad(window, pad);
    let pick = window.sample_button(0, "file");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
}

fn pick_the_hit(window: &mut Window, folder: &Path) {
    window.chooser_goto(folder);
    pick_chooser_row(window, 0);
    confirm_chooser(window);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
}

#[test]
fn a_file_chooser_left_open_while_another_project_with_the_same_ids_opens_binds_nothing_there() {
    let (mut window, kick, snare) = kit_window("kit-switch-chooser");
    window.key(Key::S, primary());
    window.settle();
    let mut other = Window::new("kit-switch-chooser-other");
    other.create_project("Other");
    let track = other.add_track("Drums");
    let other_rack = add_kit(&mut other, track);
    other.key(Key::S, primary());
    other.settle();
    let target = path_in(&other, "Other");
    let hits = path_in(&window, "hits");
    write_hit(&hits, "late-hit.wav", 4);

    open_chooser_for(&mut window, KICK);
    let generation = window.wb().studio().generation();
    window.wb().open_in_background(target.clone());
    let deadline = Instant::now() + window_rig::WATCHDOG;
    while window.wb().studio().folder() != Some(target.as_path()) {
        window.poll();
        assert!(Instant::now() < deadline, "the other project never opened");
        std::thread::yield_now();
    }
    assert_ne!(window.wb().studio().generation(), generation);
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    assert_eq!(sampler_in_pad(&mut window, other_rack, KICK), kick);
    assert_eq!(sampler_in_pad(&mut window, other_rack, SNARE), snare);

    let before = counts(&mut window);
    pick_the_hit(&mut window, &hits);
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), None);
    assert_eq!(counts(&mut window), before);
}

#[test]
fn a_file_chooser_whose_slot_was_rebound_while_it_was_open_refuses_the_late_pick() {
    let (mut window, kick, _) = kit_window("kit-rebound-chooser");
    window.import_three();
    let hits = path_in(&window, "hits");
    write_hit(&hits, "late-hit.wav", 6);
    back_to_the_kit(&mut window, KICK);
    let first = *window
        .wb()
        .project()
        .assets()
        .keys()
        .next()
        .expect("an imported asset");
    let pick = window.sample_button(0, "file");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    let rebound = window.wb().commit(Command::SetDeviceAsset {
        id: kick,
        slot: ParamKey::new("sample").unwrap(),
        asset: Some(first),
    });
    assert!(rebound.changed, "{rebound:?}");

    let before = counts(&mut window);
    pick_the_hit(&mut window, &hits);
    assert_eq!(leaf_asset(&mut window, kick), Some(first));
    assert_eq!(counts(&mut window), before);
}

#[test]
fn a_file_chooser_whose_sampler_was_removed_while_it_was_open_imports_nothing() {
    let (mut window, kick, _) = kit_window("kit-removed-chooser");
    let hits = path_in(&window, "hits");
    write_hit(&hits, "late-hit.wav", 7);
    open_chooser_for(&mut window, KICK);
    let removed = window.wb().commit(Command::RemoveNode { id: kick });
    assert!(removed.changed, "{removed:?}");

    let before = counts(&mut window);
    pick_the_hit(&mut window, &hits);
    assert!(window.wb().project().device(kick).is_none());
    assert_eq!(counts(&mut window), before);
}

#[test]
fn an_ordinary_import_after_a_cancelled_close_never_binds_the_pad_of_the_closed_chooser() {
    let (mut window, kick, snare) = kit_window("kit-close-chooser");
    let hits = path_in(&window, "hits");
    write_hit(&hits, "late-hit.wav", 8);
    assert!(window.wb().studio().is_dirty());
    open_chooser_for(&mut window, KICK);
    assert!(!window.content.close_requested());
    assert_eq!(window.wb().dialog(), Dialog::Question);
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().studio().is_open());

    let before = counts(&mut window);
    window.menu_item(24.0, 132.0);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    pick_the_hit(&mut window, &hits);
    let after = counts(&mut window);
    assert_eq!(after.1, before.1 + 1, "the file went to the arrangement");
    assert_eq!(leaf_asset(&mut window, kick), None);
    assert_eq!(leaf_asset(&mut window, snare), None);
}
