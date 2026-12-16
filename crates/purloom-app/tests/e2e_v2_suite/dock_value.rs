use purloom_core::TrackId;
use purloom_features::{device_dock, DeviceParamVm, TrackKindVm, V2Action};
use purloom_ui_core::{Key, Modifiers};

use crate::harness::SilentE2eApp;

fn card(kind: &str) -> SilentE2eApp {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: Some("Bus".into()),
    }]);
    app.dispatch(&[V2Action::AddDevice {
        track_id: app.vm().selected_track_id,
        kind: kind.into(),
    }]);
    app.tick();
    app
}

fn knob<'a>(app: &'a SilentE2eApp, key: &str) -> &'a DeviceParamVm {
    app.vm().devices[0]
        .params
        .iter()
        .find(|p| p.key.rsplit('.').next() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}: {:?}", app.vm().devices[0].params))
}

fn open(app: &mut SilentE2eApp, key: &str) {
    let id = device_dock::ID_DEV_PARAM_BASE.child(knob(app, key).id);
    assert!(app.hit_rect(id).is_some(), "missing knob {key}");
    app.click_widget_mods(
        id,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    app.tick();
}

fn enter(app: &mut SilentE2eApp) {
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
}

fn type_and_check(app: &mut SilentE2eApp, key: &str, text: &str, norm: f32, readout: &str) {
    let history = app.studio().history().undo_len();
    let old = knob(app, key).value;
    open(app, key);
    app.type_text(text);
    enter(app);
    let actual = &app
        .studio()
        .track_devices_rich(TrackId(app.vm().selected_track_id))[0];
    let param = actual.params.iter().find(|p| p.target_key == key).unwrap();
    assert!(
        (param.value - norm).abs() < 1e-6,
        "{key}: {text} gave {} instead of {readout}",
        param.formatted
    );
    assert_eq!(knob(app, key).readout, readout);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(knob(app, key).value, old);
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(knob(app, key).readout, readout);
}

#[test]
fn ratio_uses_the_same_curve_as_the_audio_processor() {
    let mut app = card("purloom.compressor");
    type_and_check(&mut app, "ratio", "8:1", 8_f32.ln() / 20_f32.ln(), "8.0:1");
}

#[test]
fn compressor_durations_accept_seconds_and_milliseconds() {
    let mut app = card("purloom.compressor");
    type_and_check(
        &mut app,
        "attack_ms",
        "0.025 s",
        250_f32.ln() / 2000_f32.ln(),
        "25.0 ms",
    );
    type_and_check(
        &mut app,
        "release_ms",
        "250 ms",
        50_f32.ln() / 400_f32.ln(),
        "250 ms",
    );
}

#[test]
fn eq_q_is_not_a_percentage_and_preserves_unedited_precision() {
    let mut app = card("purloom.peak-eq");
    let original = knob(&app, "q").value;
    let before = app.studio().edits();
    open(&mut app, "q");
    enter(&mut app);
    assert_eq!(knob(&app, "q").value, original);
    assert_eq!(app.studio().edits(), before);
    type_and_check(&mut app, "q", "2", 0.5, "2.00");
    type_and_check(
        &mut app,
        "freq",
        "A4",
        22_f32.ln() / 1000_f32.ln(),
        "440 Hz",
    );
}

#[test]
fn stale_text_cannot_replace_a_more_recent_parameter_edit() {
    let mut app = card("purloom.compressor");
    open(&mut app, "ratio");
    app.type_text("7:1");
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: app.vm().devices[0].id,
        param_id: knob(&app, "ratio").id,
        param_key: knob(&app, "ratio").key.clone(),
        value: 0.8,
        phase: purloom_features::ControlPhase::End,
    }]);
    let before = app.studio().edits();
    enter(&mut app);
    assert_eq!(knob(&app, "ratio").value, 0.8);
    assert_eq!(app.studio().edits(), before);
}

#[test]
fn bipolar_feedback_and_percent_preserve_the_declared_scale() {
    let mut app = card("purloom.chorus");
    type_and_check(&mut app, "feedback", "-50%", 0.45 / 1.9, "-50%");
    type_and_check(&mut app, "depth", "15%", 0.15, "15%");
}

#[test]
fn reverb_time_accepts_milliseconds_and_keeps_its_exponential_scale() {
    let mut app = card("purloom.reverb");
    type_and_check(
        &mut app,
        "decay_s",
        "500 ms",
        5_f32.ln() / 200_f32.ln(),
        "500 ms",
    );
    type_and_check(
        &mut app,
        "decay_s",
        "1.25 s",
        12.5_f32.ln() / 200_f32.ln(),
        "1.25 s",
    );
}

#[test]
fn named_switch_does_not_require_a_numeric_value_to_dismiss() {
    let mut app = card("purloom.delay");
    let before = app.studio().edits();
    open(&mut app, "sync");
    enter(&mut app);
    assert_eq!(app.studio().edits(), before);
    type_and_check(&mut app, "sync", "0", 0., "Off");
}

#[test]
fn unitless_q_rejects_an_accidental_frequency_suffix_and_escape_is_lossless() {
    let mut app = card("purloom.peak-eq");
    let before = app.studio().edits();
    open(&mut app, "q");
    app.type_text("2 kHz");
    enter(&mut app);
    assert_eq!(app.studio().edits(), before);
    app.press_key(Key::Escape, Modifiers::default());
    assert_eq!(app.studio().edits(), before);
}

#[test]
fn inline_feedback_follows_the_edited_knob_without_changing_audio_before_enter() {
    let mut app = card("purloom.compressor");
    let before = app.studio().edits();
    let id = device_dock::ID_DEV_PARAM_BASE.child(knob(&app, "ratio").id);
    open(&mut app, "ratio");
    app.type_text("8:1");
    app.tick();
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or("");
    assert!(
        hint.contains("Ratio") && hint.contains("8.0:1") && hint.contains("Esc"),
        "{hint}"
    );
    assert_eq!(knob(&app, "ratio").readout, "4.0:1");
    assert_eq!(app.studio().edits(), before);
    app.press_key(Key::Escape, Modifiers::default());
    app.tick();
    let current = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or("");
    assert!(!current.contains("8.0:1"), "{current}");
    assert_eq!(app.workbench().focused_widget(), Some(id));
    assert_eq!(app.studio().edits(), before);
}

#[test]
fn projected_fields_match_their_source_across_all_factory_devices() {
    let app = crate::tier4::app_with_every_factory_device_on_one_track();
    let vm = app.vm();
    let devices = app
        .studio()
        .track_devices_rich(TrackId(vm.selected_track_id));
    let mut count = 0;
    for d in devices {
        let card = vm.devices.iter().find(|c| c.id == d.id.0).unwrap();
        for source in d.params {
            let knob = card.params.iter().find(|p| p.key == source.key).unwrap();
            let unit = &vm.device_units[&(card.id, knob.id)];
            assert_eq!(unit.address().leaf, source.target_device.0);
            let leaf = app.studio().project().device(source.target_device).unwrap();
            assert_eq!(unit.address().kind, leaf.kind.as_str());
            assert_eq!(unit.address().version, leaf.module_version);
            assert_eq!(unit.address().key, source.target_key);
            assert_eq!(unit.reading(knob.value), source.formatted);
            for value in [0., 0.177, knob.default, knob.value, 0.939, 1.] {
                let (_, displayed) = unit.entry(value);
                let norm = unit.normalize(displayed).unwrap();
                let expected = source.stepped_levels.map_or(value, |levels| {
                    let n = f32::from(levels - 1);
                    (value * n).round() / n
                });
                assert!(
                    (norm - expected).abs() < 0.00001,
                    "{}: {} {value} -> {displayed} -> {norm}",
                    d.name,
                    source.name
                );
            }
            count += 1;
        }
    }
    assert_eq!(vm.device_units.len(), count);
    assert!(count > 20);
    eprintln!("Registered controls checked: {count}");
}

#[test]
fn open_q_editor_cannot_retarget_another_module_with_identical_id_key_and_value() {
    use purloom_core::{Command, DeviceId, ModuleKind, ParamKey};
    use std::collections::BTreeMap;

    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: Some("Bus".into()),
    }]);
    let track = TrackId(app.vm().selected_track_id);
    let params = BTreeMap::from([(ParamKey::new("q").unwrap(), 0.5)]);
    let added = app.studio_mut().commit(Command::AddDevice {
        track,
        position: 0,
        kind: ModuleKind::new("purloom.lowpass").unwrap(),
        module_version: 1,
        enabled: true,
        params: params.clone(),
    });
    assert!(added.changed, "{:?}", added.message);
    app.tick();
    let id = DeviceId(app.vm().devices[0].id);
    let q = knob(&app, "q").id;
    assert_eq!(knob(&app, "q").value, 0.5);
    open(&mut app, "q");
    app.type_text("8");
    let swap = app.studio_mut().commit(Command::ReplaceInstance {
        id,
        kind: ModuleKind::new("purloom.peq").unwrap(),
        module_version: 1,
        params,
        inner: None,
    });
    assert!(swap.changed, "{:?}", swap.message);
    app.tick();
    assert_eq!(app.vm().devices[0].id, id.0);
    assert_eq!(knob(&app, "q").id, q);
    assert_eq!(knob(&app, "q").value, 0.5);
    let before = app.studio().history().undo_len();
    enter(&mut app);
    assert_eq!(
        knob(&app, "q").value,
        0.5,
        "old editor wrote into replacement module"
    );
    assert_eq!(app.studio().history().undo_len(), before);
}
