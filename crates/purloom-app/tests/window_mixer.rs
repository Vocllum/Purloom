mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::TrackId;
use purloom_gfx::Point;
use window_rig::{note, Window};

const BAR: i64 = 3_840;

fn mixer_window(tag: &str) -> (Window, TrackId) {
    let mut window = Window::new(tag);
    window.create_project("Mix");
    window.import_three();
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    window.add_phrase(synth, 0, 2 * BAR, vec![note(0, 480, 60)]);
    window.frame(&[]);
    window.click_page(1);
    assert!(window.wb().mixer_open());
    (window, synth)
}

fn tracks(window: &mut Window) -> Vec<purloom_core::Track> {
    window.wb().project().tracks().to_vec()
}

fn steps(window: &mut Window) -> usize {
    window.wb().studio().history().undo_len()
}

#[test]
fn the_mixer_page_shows_every_track_with_its_real_mix_and_devices() {
    let (mut window, synth) = mixer_window("mixer-shows");
    let strips = window.wb().mixer_strips();
    let rows = tracks(&mut window);
    assert_eq!(strips.len(), rows.len());
    for (strip, track) in strips.iter().zip(&rows) {
        assert_eq!(strip.gain, track.mix.gain);
        assert_eq!(strip.mute, track.mix.mute);
    }
    let last = rows.iter().position(|track| track.id == synth).unwrap();
    assert!(strips[last].can_arm, "the synth track takes MIDI");
    assert!(!strips[0].can_arm, "an audio track does not");
    assert!(!strips[last].devices.is_empty());
    assert!(strips[0].devices.is_empty());
    window.click_page(0);
    assert!(!window.wb().mixer_open());
}

#[test]
fn mute_solo_fader_and_pan_edit_the_same_project_one_undo_step_each() {
    let (mut window, _) = mixer_window("mixer-edit");
    let before = tracks(&mut window)[0].mix;
    let start = steps(&mut window);

    let mute = window.strip_point(0, "mute");
    window.click(mute);
    assert!(tracks(&mut window)[0].mix.mute);
    assert_eq!(steps(&mut window), start + 1);
    let solo = window.strip_point(0, "solo");
    window.click(solo);
    assert!(tracks(&mut window)[0].mix.solo);
    assert_eq!(steps(&mut window), start + 2);

    let fader = window.strip_point(0, "fader");
    window.drag(fader, Point::new(fader.x, fader.y - 50.0));
    let raised = tracks(&mut window)[0].mix.gain;
    assert!(raised != before.gain, "{raised} vs {}", before.gain);
    assert_eq!(steps(&mut window), start + 3);

    let pan = window.strip_point(0, "pan");
    window.drag(pan, Point::new(pan.x + 30.0, pan.y));
    assert!(tracks(&mut window)[0].mix.pan > 0.05);
    assert_eq!(steps(&mut window), start + 4);

    for _ in 0..4 {
        assert!(window.wb().undo().changed);
    }
    let after = tracks(&mut window)[0].mix;
    assert_eq!(after, before);
}

#[test]
fn a_fader_drag_cancelled_by_escape_leaves_the_gain_alone() {
    let (mut window, _) = mixer_window("mixer-cancel");
    let before = tracks(&mut window)[0].mix.gain;
    let start = steps(&mut window);
    let fader = window.strip_point(0, "fader");
    window.press_at(fader);
    window.move_to(Point::new(fader.x, fader.y - 50.0));
    window.move_to(Point::new(fader.x, fader.y - 60.0));
    window.plain(purloom_ui::Key::Escape);
    window.release_at(Point::new(fader.x, fader.y - 60.0));
    assert_eq!(tracks(&mut window)[0].mix.gain, before);
    assert_eq!(steps(&mut window), start);
    assert!(!window.wb().studio().editor().busy());
}

#[test]
fn arming_routes_midi_to_an_instrument_track_and_only_one_track_is_armed() {
    let (mut window, synth) = mixer_window("mixer-arm");
    let row = tracks(&mut window)
        .iter()
        .position(|track| track.id == synth)
        .unwrap();
    assert_eq!(window.wb().studio().armed_midi_track(), None);
    let arm = window.strip_point(row, "arm");
    window.click(arm);
    assert_eq!(window.wb().studio().armed_midi_track(), Some(synth));
    let strips = window.wb().mixer_strips();
    assert!(strips[row].armed);
    assert!(strips[row].arm_note.is_some(), "the arm state is explained");
    window.click(arm);
    assert_eq!(window.wb().studio().armed_midi_track(), None);
    assert!(window.wb().mixer_strips()[row].arm_note.is_none());

    let audio = window.strip_point(0, "arm");
    window.click(audio);
    assert_eq!(
        window.wb().studio().armed_midi_track(),
        None,
        "an audio track cannot be armed"
    );
}

#[test]
fn a_strips_device_list_opens_its_devices_in_the_dock() {
    let (mut window, synth) = mixer_window("mixer-devices");
    let row = tracks(&mut window)
        .iter()
        .position(|track| track.id == synth)
        .unwrap();
    let list = window.strip_point(row, "devices");
    window.click(list);
    assert!(!window.wb().mixer_open());
    assert!(window.wb().devices_open());
    assert_eq!(window.wb().device_controls().len(), 3);
}

#[test]
fn selecting_a_strip_selects_the_track_everywhere() {
    let (mut window, _) = mixer_window("mixer-select");
    let name = window.strip_point(1, "name");
    window.click(name);
    let rows = tracks(&mut window);
    let selected = window.wb().editor().selection().tracks.clone();
    assert!(selected.contains(&rows[1].id));
    assert!(window.wb().mixer_strips()[1].selected);
}

fn export_to(window: &mut Window, name: &str) -> Vec<f32> {
    assert_eq!(
        window.export_through_the_file_menu(),
        purloom_app::Dialog::Export
    );
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    let from = window_rig::path_in(window, "Heard/mixdown.wav");
    let to = window_rig::path_in(window, &format!("Heard/{name}.wav"));
    std::fs::rename(&from, &to).expect("the mixdown was written");
    window_rig::read_wav(&to)
}

fn peak(samples: &[f32], channel: usize) -> f32 {
    samples
        .iter()
        .skip(channel)
        .step_by(2)
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

#[test]
fn the_mixer_changes_what_the_exported_wav_sounds_like() {
    let mut window = Window::new("mixer-export");
    window.create_project("Heard");
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    window.add_phrase(synth, 0, BAR, vec![note(0, 1_920, 60)]);
    window.frame(&[]);
    window.audio_ready();
    window.click_page(1);
    assert!(window.wb().mixer_open());

    let open = export_to(&mut window, "open");
    let (left, right) = (peak(&open, 0), peak(&open, 1));
    assert!(left > 0.05 && right > 0.05, "{left} {right}");

    let mute = window.strip_point(0, "mute");
    window.click(mute);
    assert!(tracks(&mut window)[0].mix.mute);
    let muted = export_to(&mut window, "muted");
    assert!(
        peak(&muted, 0) < 1.0e-4 && peak(&muted, 1) < 1.0e-4,
        "a muted track must export silence"
    );
    window.click(mute);
    assert!(!tracks(&mut window)[0].mix.mute);

    let pan = window.strip_point(0, "pan");
    window.drag(pan, Point::new(pan.x - 200.0, pan.y));
    assert!(tracks(&mut window)[0].mix.pan < -0.9);
    let panned = export_to(&mut window, "panned");
    let (left, right) = (peak(&panned, 0), peak(&panned, 1));
    assert!(left > 0.05, "{left}");
    assert!(
        right < left * 0.05,
        "hard left must keep the right channel quiet: {left} {right}"
    );
}
