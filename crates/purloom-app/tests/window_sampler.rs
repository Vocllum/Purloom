mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::Dialog;
use purloom_core::{DeviceId, TrackId};
use purloom_ui::views::{DeviceAction, GraphAction};
use purloom_ui::Key;
use window_rig::{note, Window};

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
    let before = window.wb().studio().history().undo_len();

    let pick = window.sample_button(0, "pick");
    window.click(pick);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(&files[0]);
    window.plain(Key::Enter);
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(asset_count(&mut window, owner, node), 1);
    let shown = window.wb().graph_inspector().unwrap().samples[0]
        .file
        .clone();
    assert!(shown.is_some(), "the slot names its file");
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
    let pick = window.sample_button(0, "pick");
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
