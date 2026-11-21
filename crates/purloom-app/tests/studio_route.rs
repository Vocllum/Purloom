mod editor_common;
#[path = "studio_route/params.rs"]
mod params;
mod playback_sim;
mod route_support;
mod studio_port;
mod workbench_common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use playback_sim::sim::Sim;
use playback_sim::{Scene, SimPlayback, MS};
use purloom_app::studio::{Services, Studio};
use purloom_app::{AppAction as A, Applied, LiveConfig, LivePlayback, LiveStats, PlaybackPort};
use purloom_app::{PlaybackState, PlaybackStatus};
use purloom_core::{
    ChangeSet, Command, LanePoint, LoopRange, NodePosition, Project, Shape, Target, Tick, TrackMix,
};
use purloom_engine::ManualClock;
use purloom_ui::views::{ArrangementAction as Act, ControlPhase as Phase};
use route_support::{add_gain, bits, differs, equals, fixture, offline, Fixture, RATE, SETTLED};
use studio_port::{act, attached, ctx, Handle};

const COMMANDS: u32 = 64;

fn reported(handle: &Handle) -> Vec<ChangeSet> {
    std::mem::take(&mut handle.0.borrow_mut().reported)
}

fn gain_of(studio: &Studio, row: usize) -> f64 {
    f64::from(studio.project().tracks()[row].mix.gain)
}

fn mix_command(studio: &Studio, row: usize, edit: impl Fn(TrackMix) -> TrackMix) -> Command {
    let track = &studio.project().tracks()[row];
    Command::SetTrackMix {
        id: track.id,
        mix: edit(track.mix),
    }
}

fn slider(gain: f32, phase: Phase) -> Act {
    Act::SetGain {
        track: 0,
        gain,
        phase,
    }
}

#[test]
fn attaching_reports_the_whole_project_as_global() {
    let handle = Handle::new();
    let mut studio = studio_port::open(Services::headless());
    studio.attach_playback(Box::new(studio_port::Recorder(handle.clone())));
    let global = ChangeSet {
        global: true,
        ..ChangeSet::default()
    };
    assert_eq!(reported(&handle), [global]);
}

#[test]
fn every_commit_reports_the_classes_of_its_edit_in_one_call() {
    let (mut studio, handle) = attached();
    reported(&handle);
    let track = studio.project().tracks()[0].id;
    let command = mix_command(&studio, 0, |mix| TrackMix { gain: 0.5, ..mix });
    assert!(studio.commit(command).changed);
    let gain = ChangeSet {
        params: vec![(Target::Gain(track), 0.5)],
        ..ChangeSet::default()
    };
    assert_eq!(reported(&handle), [gain]);
    let muted = mix_command(&studio, 0, |mix| TrackMix { mute: true, ..mix });
    studio.commit(muted);
    assert!(reported(&handle)[0].global);
    studio.commit(Command::RenameTrack {
        id: track,
        name: "Lead".to_owned(),
    });
    let renamed = reported(&handle);
    assert!(renamed[0].presentation && renamed[0].params.is_empty() && !renamed[0].global);
    studio.commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(960),
    })));
    assert!(reported(&handle)[0].transport);
    let batch = Command::Batch(vec![
        mix_command(&studio, 0, |mix| TrackMix { gain: 0.25, ..mix }),
        mix_command(&studio, 0, |mix| TrackMix { pan: 0.5, ..mix }),
        add_gain(track, 0, 0.5),
    ]);
    studio.commit(batch);
    let calls = reported(&handle);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].params.len(), 2);
    assert_eq!(calls[0].tracks.len(), 1);
}

#[test]
fn undo_and_redo_report_the_values_they_replay() {
    let (mut studio, handle) = attached();
    let (track, before) = (studio.project().tracks()[0].id, gain_of(&studio, 0));
    studio.commit(mix_command(&studio, 0, |mix| TrackMix { gain: 0.5, ..mix }));
    reported(&handle);
    assert!(studio.undo().changed);
    assert_eq!(reported(&handle)[0].params, [(Target::Gain(track), before)]);
    assert!(studio.redo().changed);
    assert_eq!(reported(&handle)[0].params, [(Target::Gain(track), 0.5)]);
    assert!(!studio.redo().changed && reported(&handle).is_empty());
}

#[test]
fn a_slider_drag_reports_each_update_and_is_one_undo_step() {
    let (mut studio, handle) = attached();
    let (track, before) = (studio.project().tracks()[0].id, gain_of(&studio, 0));
    reported(&handle);
    assert!(!act(&mut studio, slider(1.0, Phase::Begin)).changed);
    assert!(reported(&handle).is_empty());
    for step in 1..=198_u32 {
        let gain = 0.25 + 0.5 * step as f32 / 198.0;
        assert!(act(&mut studio, slider(gain, Phase::Update)).changed);
        let calls = reported(&handle);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].params, [(Target::Gain(track), f64::from(gain))]);
    }
    assert!(act(&mut studio, slider(0.8, Phase::End)).changed);
    assert_eq!(reported(&handle).len(), 1);
    assert_eq!(studio.history().undo_len(), 1);
    assert!(studio.undo().changed);
    assert_eq!(reported(&handle)[0].params, [(Target::Gain(track), before)]);
    assert_eq!(gain_of(&studio, 0), before);
}

#[test]
fn a_cancelled_or_abandoned_drag_reports_the_values_it_restored() {
    let (mut studio, handle) = attached();
    let (track, before) = (studio.project().tracks()[0].id, gain_of(&studio, 0));
    let abandon = editor_common::empty(editor_common::NONE);
    for end in [slider(0.1, Phase::Cancel), abandon] {
        act(&mut studio, slider(1.0, Phase::Begin));
        act(&mut studio, slider(0.3, Phase::Update));
        act(&mut studio, slider(0.2, Phase::Update));
        reported(&handle);
        let applied = act(&mut studio, end);
        assert!(applied.changed);
        let calls = reported(&handle);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].params, [(Target::Gain(track), before)]);
        assert!(!calls[0].global);
        assert_eq!(applied.changes, calls[0]);
        assert_eq!(gain_of(&studio, 0), before);
    }
}

#[test]
fn a_mute_pressed_during_a_drag_reports_the_restored_gain_and_the_mute_in_one_call() {
    let (mut studio, handle) = attached();
    let (track, before) = (studio.project().tracks()[0].id, gain_of(&studio, 0));
    act(&mut studio, slider(1.0, Phase::Begin));
    act(&mut studio, slider(0.3, Phase::Update));
    reported(&handle);
    let applied = act(&mut studio, Act::ToggleMute { track: 0 });
    assert!(applied.changed);
    let calls = reported(&handle);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].params, [(Target::Gain(track), before)]);
    assert!(calls[0].global);
    assert_eq!(applied.changes, calls[0]);
    assert!(studio.project().tracks()[0].mix.mute);
    assert_eq!(gain_of(&studio, 0), before);
}

struct Port(Rc<RefCell<LivePlayback>>);

impl PlaybackPort for Port {
    fn play_from(&mut self, tick: Tick) {
        self.0.borrow_mut().play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.0.borrow_mut().stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.0.borrow_mut().seek(tick);
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.0.borrow_mut().set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.0.borrow_mut().project_changed(project, changes);
    }

    fn poll(&mut self) {
        self.0.borrow_mut().poll();
    }

    fn status(&mut self) -> PlaybackStatus {
        self.0.borrow_mut().status()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.0.borrow_mut().take_peaks()
    }
}

struct Rig {
    studio: Studio,
    live: Rc<RefCell<LivePlayback>>,
    sim: Sim,
    clock: Arc<ManualClock>,
    heard: Vec<u32>,
    scene: Scene,
}

impl Rig {
    fn new(name: &str) -> Self {
        let Fixture { scene, .. } = fixture(name);
        Self::from_scene(scene)
    }

    fn from_scene(scene: Scene) -> Self {
        Self::with_config(scene, |_| {})
    }

    fn with_config(scene: Scene, configure: impl FnOnce(&mut LiveConfig)) -> Self {
        let project = scene.project.snapshot();
        let folder = scene.dir.clone();
        let SimPlayback {
            live, clock, sim, ..
        } = SimPlayback::with(RATE, &project, &scene, configure);
        let live = Rc::new(RefCell::new(live));
        let mut studio =
            Studio::from_project(project, BTreeMap::new(), folder, Services::headless());
        studio.attach_playback(Box::new(Port(Rc::clone(&live))));
        let heard = Vec::new();
        let mut rig = Self {
            studio,
            live,
            sim,
            clock,
            heard,
            scene,
        };
        rig.settle();
        rig
    }

    fn until(&mut self, done: impl Fn(&PlaybackStatus) -> bool) {
        for _ in 0..2_000_000 {
            self.live.borrow_mut().poll();
            let status = self.live.borrow_mut().status();
            if done(&status) {
                return;
            }
            std::thread::yield_now();
        }
        panic!("gave up waiting");
    }

    fn until_refused(&mut self) {
        for _ in 0..2_000_000 {
            self.live.borrow_mut().poll();
            if self.stats().counters.refused_swaps > 0 {
                return;
            }
            std::thread::yield_now();
        }
        panic!("no swap was refused");
    }

    fn settle(&mut self) {
        self.clock.advance(60 * MS);
        self.until(|status| !status.compiling && status.state == PlaybackState::Running);
        self.render(512);
        self.until(|status| !status.compiling);
    }

    fn render(&mut self, frames: usize) {
        let out = self.sim.render(frames).expect("a stream is open");
        self.heard.extend(bits(&out));
    }

    fn play(&mut self) {
        assert_eq!(self.studio.perform(A::PlayStop, ctx()), Applied::default());
        self.heard.clear();
    }

    fn stats(&self) -> LiveStats {
        self.live.borrow().stats()
    }

    fn model(&self) -> Vec<u32> {
        offline(self.studio.project(), &self.scene.dir)
    }

    fn frame(&self) -> usize {
        self.heard.len() / 2
    }

    fn equals(&self, expected: &[u32], from: usize) {
        equals(&self.heard, expected, from);
    }
}

#[test]
fn a_200_step_slider_drag_makes_no_compile_ends_at_the_final_value_and_is_one_undo_step() {
    let mut rig = Rig::new("studio-drag");
    rig.play();
    rig.render(2_048);
    let (start, original) = (rig.stats(), rig.model());
    let drag = |rig: &mut Rig, gain, phase| rig.studio.apply(slider(gain, phase), ctx());
    drag(&mut rig, 1.0, Phase::Begin);
    for step in 1..=198_u32 {
        let gain = 0.25 + 0.5 * step as f32 / 198.0;
        assert!(drag(&mut rig, gain, Phase::Update).changed);
        if step % 20 == 0 {
            rig.render(256);
        }
    }
    drag(&mut rig, 0.75, Phase::End);
    let stats = rig.stats();
    assert_eq!((stats.requests, stats.escalated), (start.requests, 0));
    assert_eq!(stats.bus_targets, start.bus_targets + 198);
    assert_eq!(rig.studio.history().undo_len(), 1);
    let (drawn, at) = (rig.model(), rig.frame());
    rig.render(4_096);
    rig.equals(&drawn, at + SETTLED);
    differs(&rig.heard, &original, at + SETTLED);
    assert!(rig.studio.undo().changed);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&original, at + SETTLED);
    assert!(rig.studio.redo().changed);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&drawn, at + SETTLED);
    assert_eq!(rig.stats().requests, start.requests);
}

#[test]
fn gain_and_pan_drags_with_the_other_axis_automated_are_heard_and_undoable() {
    for automate_pan in [false, true] {
        let Fixture {
            mut scene, track, ..
        } = fixture("studio-mix-with-lane");
        let (target, manual) = if automate_pan {
            (Target::Pan(track), Target::Gain(track))
        } else {
            (Target::Gain(track), Target::Pan(track))
        };
        let points = vec![
            LanePoint {
                tick: Tick(0),
                value: 0.7,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(960),
                value: 0.2,
                shape: Shape::Linear,
            },
        ];
        scene.run(Command::AddLane { target, points });
        let mut rig = Rig::from_scene(scene);
        rig.play();
        rig.render(2_048);
        let (before, original) = (rig.stats(), rig.model());
        let drag = |rig: &mut Rig, value, phase| {
            let action = if automate_pan {
                slider(value, phase)
            } else {
                Act::SetPan {
                    track: 0,
                    pan: value,
                    phase,
                }
            };
            rig.studio.apply(action, ctx())
        };
        drag(&mut rig, 0.0, Phase::Begin);
        assert!(drag(&mut rig, 0.35, Phase::Update).changed);
        let applied = drag(&mut rig, 0.5, Phase::End);
        assert_eq!(applied.changes.params, [(manual, 0.5)]);
        assert!(!applied.changes.global);
        assert_eq!(rig.studio.history().undo_len(), 1);
        let changed = rig.model();
        let at = rig.frame();
        rig.render(4_096);
        rig.equals(&changed, at + SETTLED);
        differs(&rig.heard, &original, at + SETTLED);

        assert!(rig.studio.undo().changed);
        let at = rig.frame();
        rig.render(4_096);
        rig.equals(&original, at + SETTLED);
        assert!(rig.studio.redo().changed);
        let at = rig.frame();
        rig.render(4_096);
        rig.equals(&changed, at + SETTLED);
        rig.live.borrow_mut().poll();
        let after = rig.stats();
        assert_eq!(after.bus_targets - before.bus_targets, 4);
        assert_eq!(after.requests, before.requests);
        assert_eq!(after.counters.swaps, before.counters.swaps);
    }
}

#[test]
fn a_structural_commit_costs_one_request_and_a_presentation_commit_none() {
    let mut rig = Rig::new("studio-classes");
    rig.clock.advance(60 * MS);
    let before = rig.stats();
    let clip = *rig.studio.project().clips().keys().next().unwrap();
    let track = rig.studio.project().tracks()[0].id;
    let start = Tick(960);
    assert!(
        rig.studio
            .commit(Command::MoveClip {
                id: clip,
                track,
                start
            })
            .changed
    );
    rig.settle();
    let after = rig.stats();
    assert_eq!(after.requests, before.requests + 1);
    assert_eq!(after.counters.swaps, before.counters.swaps + 1);
    rig.clock.advance(60 * MS);
    let name = "Lead".to_owned();
    assert!(
        rig.studio
            .commit(Command::RenameTrack { id: track, name })
            .changed
    );
    let looped = LoopRange {
        start: Tick(0),
        end: Tick(960),
    };
    assert!(
        rig.studio
            .commit(Command::SetLoopRange(Some(looped)))
            .changed
    );
    rig.settle();
    assert_eq!(rig.stats(), after);
}

#[test]
fn moving_resetting_and_replaying_a_node_position_leave_the_running_plan_alone() {
    let Fixture {
        scene,
        device: owner,
        ..
    } = route_support::suite_fixture("studio-node-position");
    let node = scene
        .project
        .device(owner)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .nodes[0]
        .id;
    let (mut rig, gate) = {
        let (source, gate) = route_support::gated(scene.dir.clone());
        gate.open();
        gate.open();
        (
            Rig::with_config(scene, |config| config.source = Some(source)),
            gate,
        )
    };
    gate.forget_started();
    rig.play();
    rig.settle();
    let before = rig.stats();
    let before_render = rig.model();
    let point = Some(NodePosition::new(300.5, -120.0).unwrap());
    let presentation = ChangeSet {
        presentation: true,
        ..ChangeSet::default()
    };

    assert_eq!(
        rig.studio.set_node_position(owner, node, None),
        Applied::default()
    );
    assert_eq!(rig.studio.history().undo_len(), 0);
    assert!(!rig.studio.is_dirty());
    let moved = rig.studio.set_node_position(owner, node, point);
    assert!(moved.changed);
    assert_eq!(moved.changes, presentation);
    assert_eq!(rig.studio.history().undo_len(), 1);
    assert!(rig.studio.is_dirty());
    assert_eq!(
        rig.studio.set_node_position(owner, node, point),
        Applied::default()
    );
    assert_eq!(rig.studio.history().undo_len(), 1);
    let edits = rig.studio.edits();
    let bad = rig.studio.set_node_position(owner, owner, point);
    assert!(!bad.changed && bad.message.is_some());
    assert_eq!(rig.studio.edits(), edits);
    rig.settle();
    assert_eq!(rig.stats(), before);
    assert_eq!(rig.model(), before_render);

    let reset = rig.studio.set_node_position(owner, node, None);
    assert!(reset.changed);
    assert_eq!(reset.changes, presentation);
    assert_eq!(rig.studio.history().undo_len(), 2);
    let replay: [(fn(&mut Studio) -> Applied, _); 4] = [
        (Studio::undo, point),
        (Studio::undo, None),
        (Studio::redo, point),
        (Studio::redo, None),
    ];
    for (edit, expected) in replay {
        let applied = edit(&mut rig.studio);
        assert!(applied.changed);
        assert_eq!(applied.changes, presentation);
        assert_eq!(
            rig.studio.project().node_position(owner, node).unwrap(),
            expected
        );
        rig.settle();
        assert_eq!(rig.stats(), before);
    }

    assert!(
        rig.studio
            .commit(Command::SetDeviceEnabled {
                id: node,
                enabled: false
            })
            .changed
    );
    gate.wait_started();
    assert!(rig.live.borrow_mut().status().compiling);
    let pending = rig.stats();
    assert_eq!(pending.requests, before.requests + 1);
    assert_eq!(pending.counters.swaps, before.counters.swaps);
    assert!(rig.studio.set_node_position(owner, node, point).changed);
    assert!(rig.studio.undo().changed);
    assert!(rig.studio.redo().changed);
    assert_eq!(rig.stats(), pending);
    assert!(rig.live.borrow_mut().status().compiling);
    gate.open_wide();
    rig.settle();
    let after = rig.stats();
    assert_eq!(after.requests, before.requests + 1);
    assert_eq!(after.counters.swaps, before.counters.swaps + 1);
    assert_eq!(after.plan_version, before.plan_version + 1);
    assert_eq!(after.counters.stale_dropped, before.counters.stale_dropped);
    assert_eq!(gate.starts(), 0);
    assert_ne!(rig.model(), before_render);
}

#[test]
fn a_stopped_studio_is_woken_until_the_swap_the_engine_refused_is_made() {
    let mut rig = Rig::new("studio-stall");
    rig.clock.advance(60 * MS);
    let before = rig.stats();
    for step in 0..=COMMANDS {
        let gain = 0.25 + 0.5 * step as f32 / COMMANDS as f32;
        let command = mix_command(&rig.studio, 0, |mix| TrackMix { gain, ..mix });
        assert!(rig.studio.commit(command).changed);
    }
    rig.until_refused();
    assert_eq!(rig.stats().counters.swaps, before.counters.swaps);
    let polled = rig.studio.poll(1.0);
    assert!(polled.wants_frame);
    assert_eq!(polled.wake_at, Some(1.0 + 0.1));
    rig.render(512);
    let mut now = 1.0;
    for _ in 0..2_000_000 {
        match rig.studio.poll(now).wake_at {
            Some(at) => now = at,
            None => break,
        }
        std::thread::yield_now();
    }
    assert_eq!(rig.stats().counters.swaps, before.counters.swaps + 1);
    assert!(!rig.studio.wants_frame());
}
