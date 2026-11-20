mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{open_project, Addr, DeviceId, ParamKey, TrackId};
use purloom_gfx::Point;
use window_rig::{note, path_in, primary, read_wav, Window};

const BAR: i64 = 3_840;

fn synth_window(tag: &str) -> (Window, TrackId, DeviceId) {
    let mut window = Window::new(tag);
    window.create_project("Rack");
    let track = window.add_track("Synth");
    let device = window.add_synth(track);
    let notes = vec![note(0, 960, 60), note(960, 960, 64), note(1_920, 960, 67)];
    window.add_phrase(track, 0, 2 * BAR, notes);
    window.open_devices();
    (window, track, device)
}

fn cutoff(device: DeviceId) -> Addr {
    Addr {
        device,
        key: ParamKey::new("cutoff").unwrap(),
    }
}

fn value(window: &mut Window, addr: &Addr) -> f64 {
    window
        .wb()
        .studio()
        .device_param_value(addr)
        .expect("a stored or default value")
}

#[test]
fn the_factory_synth_shows_its_panel_with_real_values_and_units() {
    let (mut window, _, device) = synth_window("panel-shows");
    let controls = window.wb().device_controls();
    let labels: Vec<&str> = controls
        .iter()
        .map(|(label, _, _)| label.as_str())
        .collect();
    assert_eq!(labels, ["Cutoff", "Attack", "Release"], "{controls:?}");
    assert!(
        controls
            .iter()
            .all(|(_, display, ok)| *ok && !display.is_empty()),
        "{controls:?}"
    );
    assert!(controls[0].1.contains("Hz"), "{controls:?}");
    assert!(
        controls[1].1.contains("ms") || controls[1].1.contains(" s"),
        "{controls:?}"
    );
    let stored = value(&mut window, &cutoff(device));
    assert!((0.0..=1.0).contains(&stored));
}

#[test]
fn dragging_the_cutoff_knob_is_one_undo_step_and_the_graph_leaf_holds_the_same_value() {
    let (mut window, _, device) = synth_window("panel-drag");
    let addr = cutoff(device);
    let before = value(&mut window, &addr);
    let steps = window.wb().studio().history().undo_len();
    let from = window.knob_center(0);
    window.drag(from, Point::new(from.x, from.y - 40.0));
    let after = value(&mut window, &addr);
    assert!(after > before + 0.1, "{before} -> {after}");
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    let leaf = window
        .wb()
        .project()
        .resolve(&addr)
        .expect("an exposed leaf");
    assert_ne!(leaf.device, device);
    let leaf_value = window
        .wb()
        .project()
        .device(leaf.device)
        .unwrap()
        .params
        .get(&leaf.key)
        .copied();
    assert_eq!(leaf_value, Some(after));
    assert!(window.wb().undo().changed);
    assert_eq!(value(&mut window, &addr), before);
    assert!(window.wb().redo().changed);
    assert_eq!(value(&mut window, &addr), after);
}

#[test]
fn a_double_click_resets_the_knob_to_its_default() {
    let (mut window, _, device) = synth_window("panel-reset");
    let addr = cutoff(device);
    let from = window.knob_center(0);
    window.drag(from, Point::new(from.x, from.y + 50.0));
    let moved = value(&mut window, &addr);
    window.double_click(from);
    let reset = value(&mut window, &addr);
    assert_ne!(moved, reset);
    assert!((reset - 0.5663233399391174).abs() < 1.0e-6, "{reset}");
}

#[test]
fn the_cutoff_change_is_heard_in_the_export_and_undo_restores_the_exact_file() {
    let (mut window, _, device) = synth_window("panel-export");
    window.audio_ready();
    let export = |window: &mut Window, name: &str| {
        assert_eq!(
            window.export_through_the_file_menu(),
            purloom_app::Dialog::Export
        );
        let (title, _) = window.finish_export();
        assert_eq!(title, "Export finished");
        window.plain(purloom_ui::Key::Enter);
        let path = path_in(window, "Rack/mixdown.wav");
        let copy = path_in(window, name);
        std::fs::rename(&path, &copy).unwrap();
        read_wav(&copy)
    };
    let first = export(&mut window, "first.wav");
    let from = window.knob_center(0);
    window.drag(from, Point::new(from.x, from.y + 90.0));
    assert!(value(&mut window, &cutoff(device)) < 0.3);
    let darker = export(&mut window, "darker.wav");
    assert_ne!(first, darker);
    let energy = |samples: &[f32]| samples.iter().map(|s| f64::from(*s).abs()).sum::<f64>();
    assert!(
        energy(&darker) < energy(&first),
        "{} {}",
        energy(&darker),
        energy(&first)
    );
    assert!(window.wb().undo().changed);
    let restored = export(&mut window, "restored.wav");
    assert_eq!(first, restored);
}

#[test]
fn the_cutoff_survives_save_and_reopen() {
    let (mut window, _, device) = synth_window("panel-reopen");
    let addr = cutoff(device);
    let from = window.knob_center(0);
    window.drag(from, Point::new(from.x, from.y - 60.0));
    let changed = value(&mut window, &addr);
    window.key(purloom_ui::Key::S, primary());
    window.settle();
    let file = path_in(&window, "Rack/project.purloom");
    let reopened = open_project(&file)
        .expect("the saved project opens")
        .project;
    let leaf = reopened.resolve(&addr).expect("the exposed leaf survives");
    let stored = reopened
        .device(leaf.device)
        .unwrap()
        .params
        .get(&leaf.key)
        .copied();
    assert_eq!(stored, Some(changed));
}

#[test]
fn bypass_duplicate_move_and_remove_act_on_the_chosen_device() {
    let (mut window, track, first) = synth_window("chain-actions");
    let second = window.add_synth(track);
    window.frame(&[]);
    let order = |window: &mut Window| -> Vec<DeviceId> {
        window
            .wb()
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == track)
            .unwrap()
            .devices
            .iter()
            .map(|d| d.id)
            .collect()
    };
    assert_eq!(order(&mut window), vec![second, first]);
    let chip = window.device_chip(1);
    window.click(chip);
    let bypass = window.device_button("bypass");
    window.click(bypass);
    let devices = window
        .wb()
        .project()
        .tracks()
        .iter()
        .find(|t| t.id == track)
        .unwrap()
        .devices
        .clone();
    assert!(!devices[1].enabled && devices[0].enabled);
    assert!(window.wb().undo().changed);

    let left = window.device_button("left");
    window.click(left);
    assert_eq!(order(&mut window), vec![first, second]);
    assert!(window.wb().undo().changed);

    let duplicate = window.device_button("duplicate");
    window.click(duplicate);
    assert_eq!(order(&mut window).len(), 3);
    let remove = window.device_button("remove");
    window.click(remove);
    assert_eq!(order(&mut window).len(), 2);
    assert!(window.wb().undo().changed);
    assert_eq!(order(&mut window).len(), 3);
}

#[test]
fn a_preset_applies_in_one_undo_step() {
    let (mut window, _, device) = synth_window("preset");
    let addr = cutoff(device);
    let from = window.knob_center(0);
    window.drag(from, Point::new(from.x, from.y - 60.0));
    let moved = value(&mut window, &addr);
    let steps = window.wb().studio().history().undo_len();
    let preset = window.device_button("preset");
    window.click(preset);
    let applied = value(&mut window, &addr);
    assert!((applied - 0.5663233399391174).abs() < 1.0e-6, "{applied}");
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(value(&mut window, &addr), moved);
}
