use std::time::Instant;

use purloom_app::lifecycle::{Choice, PROJECT_FILE};
use purloom_app::studio::Request;
use purloom_core::{
    save_atomic, Addr, Binding, DeviceId, ModuleKind, Panel, PanelId, SuiteInit, SUITE_KIND,
};

use super::*;
use route_support::{bank_bits, gated, key, level_suite};

fn panel_scene(name: &str, use_default: bool) -> (Scene, Addr) {
    let mut scene = Scene::new(name);
    let (track, _) = scene.audible("tone", RATE);
    let mut suite = level_suite();
    if use_default {
        suite.nodes[0].params.clear();
    }
    suite.panels.push(Panel {
        id: PanelId(4),
        name: "Level".to_owned(),
        schema: 1,
        bindings: vec![Binding {
            control: "knob".to_owned(),
            exposed: key("level"),
        }],
        blob: Default::default(),
    });
    let device = DeviceId(scene.project.next_id());
    scene.run(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: BTreeMap::new(),
        inner: SuiteInit(suite),
    });
    let panel = &scene
        .project
        .device(device)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .panels[0];
    let key = panel.bindings[0].exposed.clone();
    (scene, Addr { device, key })
}

fn drag(studio: &mut Studio, addr: &Addr, phase: Phase, value: f64) -> Applied {
    studio.edit_device_param(addr.clone(), phase, value)
}

fn param(studio: &Studio, addr: &Addr) -> f64 {
    studio.device_param_value(addr).unwrap()
}

#[test]
fn a_panel_drag_updates_the_graph_and_playback_and_undoes_in_one_step() {
    let (scene, panel) = panel_scene("studio-param-drag", false);
    let leaf = scene.project.resolve(&panel).unwrap();
    let mut rig = Rig::from_scene(scene);
    let (start, original) = (rig.stats(), rig.model());
    let initial = param(&rig.studio, &leaf);
    assert_eq!(param(&rig.studio, &panel), initial);
    rig.play();
    rig.render(2_048);

    let studio = &mut rig.studio;
    assert_eq!(
        drag(studio, &panel, Phase::Begin, initial),
        Applied::default()
    );
    let applied = drag(studio, &panel, Phase::Update, 0.4);
    assert_eq!(applied.changes.params, [(Target::Param(leaf.clone()), 0.4)]);
    let bytes = studio.history().approx_bytes();
    for step in 1..=64 {
        let value = 0.4 + f64::from(step) / 640.0;
        assert!(drag(studio, &panel, Phase::Update, value).changed);
        assert_eq!(param(studio, &leaf), value);
        assert_eq!(param(studio, &panel), value);
        assert_eq!(studio.history().approx_bytes(), bytes);
    }
    let (during_drag, at) = (rig.model(), rig.frame());
    rig.render(4_096);
    rig.equals(&during_drag, at + SETTLED);
    differs(&rig.heard, &original, at + SETTLED);

    assert!(drag(&mut rig.studio, &panel, Phase::End, 0.7).changed);
    assert_eq!(rig.studio.history().undo_len(), 1);
    assert_eq!(param(&rig.studio, &leaf), 0.7);
    let final_value = rig.model();
    assert!(rig.studio.undo().changed);
    assert_eq!(param(&rig.studio, &panel), initial);
    assert!(!rig.studio.undo().changed);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&original, at + SETTLED);
    assert!(rig.studio.redo().changed);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&final_value, at + SETTLED);
    assert_eq!(rig.stats().bank_writes - start.bank_writes, 68);
    assert_eq!(rig.stats().requests, start.requests);
}

#[test]
fn cancelling_a_drag_restores_an_unstored_default_and_preserves_redo() {
    let (scene, panel) = panel_scene("studio-param-default", true);
    let leaf = scene.project.resolve(&panel).unwrap();
    let mut rig = Rig::from_scene(scene);
    let original = rig.model();
    let initial = param(&rig.studio, &leaf);
    let studio = &mut rig.studio;
    assert_eq!(param(studio, &panel), initial);
    let track = studio.project().tracks()[0].id;
    assert!(
        studio
            .commit(Command::RenameTrack {
                id: track,
                name: "Earlier".to_owned()
            })
            .changed
    );
    assert!(studio.undo().changed);
    let before = studio.project().snapshot();
    rig.play();
    rig.render(2_048);
    let start = rig.stats();
    assert!(!drag(&mut rig.studio, &panel, Phase::Instant, initial).changed);
    assert!(!drag(&mut rig.studio, &panel, Phase::Begin, initial).changed);
    assert!(drag(&mut rig.studio, &panel, Phase::Update, 0.5).changed);
    assert_eq!(rig.studio.history().redo_len(), 0);
    let at = rig.frame();
    rig.render(4_096);
    differs(&rig.heard, &original, at + SETTLED);

    let cancelled = drag(&mut rig.studio, &panel, Phase::Cancel, f64::NAN);
    assert!(cancelled.changed);
    assert_eq!(
        cancelled.changes.params,
        [(Target::Param(leaf.clone()), initial)]
    );
    assert_eq!(rig.studio.project(), &before);
    assert_eq!(param(&rig.studio, &panel), initial);
    assert!(!rig
        .studio
        .project()
        .device(leaf.device)
        .unwrap()
        .params
        .contains_key(&leaf.key));
    assert_eq!(
        (
            rig.studio.history().undo_len(),
            rig.studio.history().redo_len()
        ),
        (0, 1)
    );
    assert!(!rig.studio.is_dirty());
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&original, at + SETTLED);
    assert_eq!(rig.stats().bank_writes - start.bank_writes, 2);
    assert_eq!(rig.stats().requests, start.requests);
    assert!(rig.studio.redo().changed);
    assert_eq!(rig.studio.project().tracks()[0].name, "Earlier");
}

#[test]
fn a_plan_compiled_during_the_drag_cannot_restore_a_cancelled_value() {
    let (scene, panel) = panel_scene("studio-param-compile", true);
    let leaf = scene.project.resolve(&panel).unwrap();
    let track = scene.project.owner_track(leaf.device).unwrap();
    let (mut rig, gate) = {
        let (source, gate) = gated(scene.dir.clone());
        gate.open();
        gate.open();
        let rig = Rig::with_config(scene, |config| config.source = Some(source));
        (rig, gate)
    };
    gate.forget_started();
    let initial = param(&rig.studio, &panel);
    let original = rig.model();
    rig.play();
    rig.render(2_048);
    drag(&mut rig.studio, &panel, Phase::Begin, initial);
    assert!(drag(&mut rig.studio, &panel, Phase::Update, 0.5).changed);
    let swaps = rig.stats().counters.swaps;
    rig.clock.advance(60 * MS);
    rig.studio.attach_playback(Box::new(Port(rig.live.clone())));
    gate.wait_started();
    let cancelled = drag(&mut rig.studio, &panel, Phase::Cancel, 0.5);
    gate.open();
    assert!(cancelled.changed);
    rig.settle();
    assert_eq!(rig.stats().counters.swaps, swaps + 1);
    let synced = {
        let handles = gate.handles.lock().unwrap();
        let handle = &handles.last().unwrap()[&track.0];
        let slot = handle.map.slot(leaf.device.0, leaf.key.as_str()).unwrap();
        bank_bits(handle, slot)
    };
    assert_eq!(synced, (initial as f32).to_bits());
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&original, at + SETTLED);
}

#[test]
fn automation_keeps_overriding_the_manual_base_until_its_lane_is_removed() {
    let (mut scene, panel) = panel_scene("studio-param-automation", true);
    scene.run(Command::AddLane {
        target: Target::Param(panel.clone()),
        points: vec![LanePoint {
            tick: Tick::ZERO,
            value: 0.45,
            shape: Shape::Hold,
        }],
    });
    let id = *scene.project.lanes().keys().next().unwrap();
    let mut rig = Rig::from_scene(scene);
    let initial = param(&rig.studio, &panel);
    let automated = rig.model();
    rig.play();
    rig.render(2_048);
    let start = rig.stats();
    drag(&mut rig.studio, &panel, Phase::Begin, initial);
    assert!(drag(&mut rig.studio, &panel, Phase::Update, 0.7).changed);
    assert_eq!(param(&rig.studio, &panel), 0.7);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&automated, at + SETTLED);
    assert!(drag(&mut rig.studio, &panel, Phase::Cancel, 0.7).changed);
    assert_eq!(param(&rig.studio, &panel), initial);
    assert_eq!(rig.stats().bank_writes - start.bank_writes, 2);
    assert!(rig.studio.commit(Command::RemoveLane { id }).changed);
    rig.clock.advance(60 * MS);
    let live = Rc::clone(&rig.live);
    rig.until(|_| live.borrow().stats().counters.lane_swaps > start.counters.lane_swaps);
    rig.render(512);
    rig.settle();
    let manual = rig.model();
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&manual, at + SETTLED);
    differs(&rig.heard, &automated, at + SETTLED);
    assert_eq!(rig.stats().requests, start.requests);
}

#[test]
fn only_the_captured_address_can_finish_a_drag_and_replacement_drops_the_capture() {
    let (scene, panel) = panel_scene("studio-param-old-project", false);
    let leaf = scene.project.resolve(&panel).unwrap();
    let (mut replacement, same_addr) = panel_scene("studio-param-new-project", false);
    assert_eq!(same_addr, panel);
    let write = |value| Command::SetDeviceParam {
        id: panel.device,
        key: panel.key.clone(),
        value,
    };
    replacement.run(write(0.2));
    save_atomic(&replacement.project, replacement.dir.join(PROJECT_FILE)).unwrap();
    let mut studio = Studio::from_project(
        scene.project.snapshot(),
        BTreeMap::new(),
        scene.dir.clone(),
        Services::headless(),
    );

    let missing = Addr {
        device: leaf.device,
        key: key("unknown"),
    };
    assert_eq!(studio.device_param_value(&missing), None);
    assert!(drag(&mut studio, &missing, Phase::Begin, 0.4)
        .message
        .is_some());
    for value in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
        assert!(drag(&mut studio, &panel, Phase::Begin, value)
            .message
            .is_some());
        assert!(drag(&mut studio, &panel, Phase::Instant, value)
            .message
            .is_some());
    }
    assert!(!studio.editor().busy());
    assert!(drag(&mut studio, &leaf, Phase::Instant, 0.6).changed);
    assert!(studio.commit(write(0.7)).changed);
    assert_eq!(param(&studio, &panel), 0.7);
    assert!(!drag(&mut studio, &panel, Phase::Begin, 0.7).changed);
    assert!(drag(&mut studio, &panel, Phase::Update, 0.4).changed);
    for phase in [Phase::Update, Phase::End, Phase::Cancel] {
        assert_eq!(drag(&mut studio, &leaf, phase, 0.9), Applied::default());
    }
    assert!(!act(&mut studio, slider(0.8, Phase::Cancel)).changed);
    assert!(drag(&mut studio, &panel, Phase::Update, f64::NEG_INFINITY)
        .message
        .is_some());
    assert!(studio.editor().busy());
    assert!(!studio.commit(write(0.8)).changed);
    assert!(!studio.undo().changed);
    assert_eq!(param(&studio, &panel), 0.4);

    let generation = studio.generation();
    assert_eq!(
        studio.request(Request::Open {
            folder: replacement.dir.clone()
        }),
        Applied::default()
    );
    assert!(studio.question().is_some());
    assert_eq!(studio.answer(Choice::Discard), Applied::default());
    let deadline = Instant::now() + workbench_common::PATIENCE;
    while studio.jobs().opening && Instant::now() < deadline {
        studio.poll(0.0);
        std::thread::yield_now();
    }
    assert_ne!(studio.generation(), generation);
    assert_eq!(studio.project(), &replacement.project);
    assert_eq!(param(&studio, &panel), 0.2);
    for phase in [Phase::Update, Phase::End, Phase::Cancel] {
        assert_eq!(drag(&mut studio, &panel, phase, 0.9), Applied::default());
    }
    assert_eq!(studio.project(), &replacement.project);
    assert_eq!((studio.edits(), studio.history().undo_len()), (0, 0));
    assert!(!studio.editor().busy());
}
