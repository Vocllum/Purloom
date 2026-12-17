use crate::playback_sim::{
    sim::{Log, Sim, SimMidi},
    Scene, SimPlayback, MS,
};
use purloom_app::{studio::Services, BackendEvent, MidiRouting, V2HeadlessApp};
use purloom_core::{
    Command, ModuleKind, Tempo, TempoMap, Tick, TrackId, MAX_TIME, PPQ, SUITE_KIND,
};
use purloom_engine::{factory_def, ManualClock};
use purloom_features::V2Action;
use purloom_ui_core::{InputEvent, Modifiers, PointerButton};
use std::sync::Arc;

struct Rig {
    app: V2HeadlessApp,
    track: TrackId,
    other: TrackId,
    midi: SimMidi,
    sim: Sim,
    clock: Arc<ManualClock>,
    scene: Scene,
}

impl Rig {
    fn new(rate: u32, tempo_change: bool) -> Self {
        let mut scene = Scene::new("capture-midi-action");
        if tempo_change {
            scene.run(Command::SetTempoMap {
                tempo_map: TempoMap::new(
                    Tempo::DEFAULT,
                    &[(Tick(PPQ), Tempo::from_bpm(60).unwrap())],
                )
                .unwrap(),
            });
        }
        let track = TrackId(scene.project.next_id());
        scene.run(Command::AddTrack {
            name: "Keys".into(),
        });
        let preset = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
        scene.run(Command::AddSuiteDevice {
            track,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: preset.suite_version,
            params: Default::default(),
            inner: preset.suite,
        });
        let other = TrackId(scene.project.next_id());
        scene.run(Command::AddTrack {
            name: "Empty".into(),
        });
        purloom_core::save_atomic(&scene.project, scene.dir.join("project.purloom")).unwrap();
        let mut app = V2HeadlessApp::open_folder(&scene.dir, Services::headless()).unwrap();
        let midi = SimMidi::new(Log::default());
        midi.add_port("midi:a", "Keys");
        let device = midi.clone();
        let mut pb = SimPlayback::with(rate, &scene.project, &scene, |cfg| {
            cfg.midi = Box::new(move || Some(Box::new(Greeting(device.backend()))))
        });
        pb.running();
        assert_eq!(midi.open_ids(), ["midi:a"]);
        app.studio_mut().attach_playback(Box::new(pb.live));
        app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
        assert!(app.studio_mut().arm_midi(Some(track)).changed);
        pb.sim.render(64).unwrap();
        assert_eq!(app.studio().midi_routing(), MidiRouting::Routed);
        Self {
            app,
            track,
            other,
            midi,
            sim: pb.sim,
            clock: pb.clock,
            scene,
        }
    }

    fn play(&self, key: u8, duration_ms: u64) {
        self.clock.advance(2 * MS);
        self.midi.send("midi:a", &[0x92, key, 101]);
        self.clock.advance(MS);
        let played = self.sim.render(512).unwrap();
        assert!(
            played.iter().any(|v| v.abs() > 0.0001),
            "the armed instrument must sound before capture"
        );
        self.clock.advance((duration_ms / 2 - 1) * MS);
        self.midi.send("midi:a", &[0xe2, 0, 96]);
        self.midi.send("midi:a", &[0xd2, 78]);
        self.midi.send("midi:a", &[0xb2, 74, 95]);
        self.clock.advance(duration_ms / 2 * MS);
        self.midi.send("midi:a", &[0x82, key, 117]);
        self.sim.render(512).unwrap();
    }

    fn click(&mut self) {
        self.app.tick(1440, 900, 1.0, 1.0 / 60.0, &[], 1.0);
        let pos = self
            .app
            .workbench()
            .hit_stack()
            .get(purloom_features::topbar::ID_CAPTURE_MIDI)
            .unwrap()
            .rect
            .center();
        let clicks = [
            InputEvent::PointerMove { pos, time: 1.01 },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 1.02,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 1.04,
            },
        ];
        self.app.tick(1440, 900, 1.0, 1.0 / 60.0, &clicks, 1.05);
    }

    fn reject(&mut self) {
        let before = purloom_core::save_to_string(self.app.studio().project());
        let history = self.app.studio().history().undo_len();
        self.app.dispatch_actions(&[V2Action::CaptureMidi]);
        assert_eq!(
            purloom_core::save_to_string(self.app.studio().project()),
            before
        );
        assert_eq!(self.app.studio().history().undo_len(), history);
    }
}

#[test]
fn capture_armed_performance_from_the_device_to_arrange_and_undo() {
    let mut rig = Rig::new(48_000, false);
    rig.play(69, 500);
    let track = rig.track;
    let app = &mut rig.app;
    let history = app.studio().history().undo_len();
    assert_eq!(app.studio().project().track_note_clips(track).count(), 0);
    app.dispatch_actions(&[V2Action::CaptureMidi]);
    let project = app.studio().project();
    let clip = project
        .track_note_clips(track)
        .next()
        .expect("Capture MIDI discarded the audible performance");
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert_eq!(clip.id.0, app.vm().selected_clip_id);
    assert_eq!(clip.notes().len(), 1);
    let note = clip.notes()[0];
    assert_eq!(
        (note.key, note.velocity, note.start, note.length),
        (69, 101, Tick(0), Tick(PPQ))
    );
    let e = project
        .note_expression(note.id)
        .expect("note expression and release velocity");
    assert_eq!(e.release_velocity, 117);
    assert!(
        !e.pitch_envelope.is_empty()
            && !e.pressure_envelope.is_empty()
            && !e.timbre_envelope.is_empty()
    );
    assert_eq!(e.pitch_envelope.last().unwrap().offset_ticks, Tick(PPQ / 2));
    let saved = rig.scene.dir.join("recalled.lotus");
    purloom_core::save_atomic(project, &saved).unwrap();
    let reopened = purloom_core::open_project(&saved).unwrap().project;
    assert_eq!(reopened.note_clip(clip.id), Some(clip));
    assert_eq!(reopened.note_expression(note.id), Some(e));
    let expected = purloom_core::save_to_string(project);
    app.dispatch_actions(&[V2Action::CaptureMidi]);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().project().track_note_clips(track).count(), 0);
    assert!(app.studio().project().note_expression(note.id).is_none());
    assert_eq!(app.studio().history().undo_len(), history);
    app.dispatch_actions(&[V2Action::Redo]);
    assert_eq!(
        purloom_core::save_to_string(app.studio().project()),
        expected
    );
}

#[test]
fn topbar_click_keeps_the_armed_track_and_obeys_the_device_clock_and_tempo_map() {
    let mut rig = Rig::new(44_100, true);
    rig.play(64, 500);
    rig.app.dispatch_actions(&[
        V2Action::SelectTrack(rig.other.0),
        V2Action::SetPlayheadTick(720.0),
    ]);
    assert_eq!(rig.app.studio().armed_midi_track(), Some(rig.track));
    assert_eq!(rig.app.studio().playhead_tick(), Tick(720));
    rig.click();
    let p = rig.app.studio().project();
    let clip = p
        .track_note_clips(rig.track)
        .next()
        .expect("Capture button did not reach the armed instrument");
    assert_eq!(clip.start, Tick(720));
    assert_eq!(clip.notes().len(), 1);
    assert_eq!(clip.notes()[0].length, Tick(600));
    let note = &clip.notes()[0];
    assert_eq!(
        p.note_expression(note.id)
            .unwrap()
            .pitch_envelope
            .last()
            .unwrap()
            .offset_ticks,
        Tick(360)
    );
    assert_eq!(p.track_note_clips(rig.other).count(), 0);
    assert_eq!(rig.app.vm().selected_track_id, rig.track.0);
}

#[test]
fn old_midi_cannot_survive_disarm_or_a_change_of_target() {
    let mut rig = Rig::new(48_000, false);
    rig.play(50, 100);
    assert!(rig.app.studio_mut().arm_midi(None).changed);
    rig.reject();
    assert!(rig.app.studio_mut().arm_midi(Some(rig.track)).changed);
    rig.reject();
    rig.play(60, 100);
    assert!(rig.app.studio_mut().arm_midi(Some(rig.other)).changed);
    rig.reject();
    assert!(rig.app.studio_mut().arm_midi(Some(rig.track)).changed);
    rig.reject();
    rig.play(65, 100);
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let clip = rig
        .app
        .studio()
        .project()
        .track_note_clips(rig.track)
        .next()
        .unwrap();
    assert_eq!(clip.notes().len(), 1);
    assert_eq!(clip.notes()[0].key, 65);
}

#[test]
fn output_loss_or_hard_fault_before_the_next_poll_cannot_print_stale_midi() {
    for state in 0..3 {
        let mut rig = Rig::new(48_000, false);
        rig.play(53, 100);
        match state {
            0 => rig.sim.render_wrong_sample_type(),
            1 => rig.sim.emit(BackendEvent::Lost),
            _ => rig.sim.release_callback(),
        }
        rig.reject();
    }
}

#[test]
fn reuse_of_a_disconnected_input_slot_clears_the_old_performance() {
    let mut rig = Rig::new(48_000, false);
    rig.play(57, 100);
    rig.midi.remove_port("midi:a");
    rig.midi.add_port("midi:b", "Keys");
    rig.clock.advance(2_000 * MS);
    rig.app.poll_and_sync(3.0);
    assert_eq!(rig.midi.open_ids(), ["midi:b"]);
    rig.reject();
    rig.midi.send("midi:b", &[0x91, 68, 110]);
    rig.clock.advance(100 * MS);
    rig.midi.send("midi:b", &[0x81, 68, 95]);
    rig.sim.render(256).unwrap();
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let clip = rig
        .app
        .studio()
        .project()
        .track_note_clips(rig.track)
        .next()
        .unwrap();
    assert_eq!(clip.notes().len(), 1);
    assert_eq!(clip.notes()[0].key, 68);
}

#[test]
fn unrepresentable_position_does_not_consume_the_window_or_create_a_partial_clip() {
    let mut rig = Rig::new(48_000, false);
    rig.play(64, 500);
    rig.app.studio_mut().set_play_start((MAX_TIME - 2) as f64);
    assert_eq!(rig.app.studio().playhead_tick(), Tick(MAX_TIME - 2));
    rig.reject();
    rig.app.studio_mut().set_play_start(480.);
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let clip = rig
        .app
        .studio()
        .project()
        .track_note_clips(rig.track)
        .next()
        .unwrap();
    assert_eq!(clip.start, Tick(480));
    assert_eq!(clip.notes().len(), 1);
    assert_eq!(clip.notes()[0].length, Tick(PPQ));
    rig.reject();
}

#[test]
fn simultaneous_keys_and_velocity_release_remain_linked_to_the_right_new_ids() {
    let mut rig = Rig::new(48_000, false);
    for key in [76, 61, 67] {
        rig.midi.send("midi:a", &[0x93, key, 100]);
    }
    rig.clock.advance(100 * MS);
    for key in [67, 76, 61] {
        rig.midi.send("midi:a", &[0x83, key, key + 7]);
    }
    rig.sim.render(512).unwrap();
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let project = rig.app.studio().project();
    let clip = project.track_note_clips(rig.track).next().unwrap();
    assert_eq!(clip.notes().len(), 3);
    for key in [61, 67, 76] {
        let note = clip.notes().iter().find(|note| note.key == key).unwrap();
        assert_eq!(
            project.note_expression(note.id).unwrap().release_velocity,
            key + 7
        );
    }
}

struct Greeting(Box<dyn purloom_app::MidiBackend>);

impl purloom_app::MidiBackend for Greeting {
    fn ports(&mut self) -> Result<Vec<purloom_app::PortInfo>, purloom_app::MidiError> {
        self.0.ports()
    }

    fn connect(
        &mut self,
        id: &str,
        mut sender: purloom_engine::MidiSender,
    ) -> Result<
        Box<dyn purloom_app::MidiConnection>,
        (purloom_app::MidiError, purloom_engine::MidiSender),
    > {
        if id == "midi:hot" {
            sender.push_raw(&[0x91, 70, 107]);
        }
        self.0.connect(id, sender)
    }
}

#[test]
fn hotplug_first_note_during_connect_belongs_to_the_new_input() {
    let mut rig = Rig::new(48_000, false);
    rig.play(57, 100);
    rig.midi.remove_port("midi:a");
    rig.midi.add_port("midi:hot", "Keys");
    rig.clock.advance(2_000 * MS);
    rig.app.poll_and_sync(3.0);
    assert_eq!(rig.midi.open_ids(), ["midi:hot"]);
    rig.clock.advance(MS);
    let played = rig.sim.render(512).unwrap();
    assert!(played.iter().any(|v| v.abs() > 1e-5));
    rig.clock.advance(99 * MS);
    rig.midi.send("midi:hot", &[0x81, 70, 91]);
    rig.sim.render(512).unwrap();
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let p = rig.app.studio().project();
    let clip = p
        .track_note_clips(rig.track)
        .next()
        .expect("the callback inside connect was discarded");
    assert_eq!(clip.notes().len(), 1);
    let note = &clip.notes()[0];
    assert_eq!((note.key, note.velocity, note.length), (70, 107, Tick(192)));
    assert_eq!(p.note_expression(note.id).unwrap().release_velocity, 91);
}

#[test]
fn hotplug_adding_an_input_does_not_break_the_existing_performance() {
    let mut rig = Rig::new(48_000, false);
    rig.clock.advance(1_980 * MS);
    rig.midi.send("midi:a", &[0x91, 74, 105]);
    rig.sim.render(256).unwrap();
    rig.midi.add_port("midi:extra", "Other");
    rig.clock.advance(20 * MS);
    rig.app.poll_and_sync(3.0);
    assert_eq!(rig.midi.open_ids(), ["midi:a", "midi:extra"]);
    rig.clock.advance(80 * MS);
    rig.midi.send("midi:a", &[0x81, 74, 78]);
    rig.sim.render(256).unwrap();
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let clip = rig
        .app
        .studio()
        .project()
        .track_note_clips(rig.track)
        .next()
        .expect("an unrelated input erased the held note");
    assert_eq!(clip.notes().len(), 1);
    assert_eq!(
        (clip.notes()[0].key, clip.notes()[0].length),
        (74, Tick(192))
    );
}

#[test]
fn hotplug_an_overdue_scan_cannot_print_a_removed_input_before_the_next_tick() {
    let mut rig = Rig::new(48_000, false);
    rig.play(50, 100);
    rig.midi.remove_port("midi:a");
    rig.clock.advance(2_000 * MS);
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    assert_eq!(
        rig.app
            .studio()
            .project()
            .track_note_clips(rig.track)
            .count(),
        0,
        "stale input printed before rescan"
    );
    assert!(rig.midi.open_ids().is_empty());
}

#[test]
fn hotplug_idle_wakes_drain_dense_messages_without_requesting_frames_or_rescanning() {
    let mut rig = Rig::new(48_000, false);
    rig.app.poll_and_sync(0.1);
    let mut wake = rig.app.poll_and_sync(0.2);
    let scans = rig.midi.lists();
    let mut elapsed = 0.;
    for _ in 0..17 {
        for _ in 0..256 {
            rig.midi.send("midi:a", &[0xd2, 97]);
        }
        rig.clock.advance(5_333_333);
        rig.sim.render(256).unwrap();
        elapsed += 256. / 48_000.;
        if wake.wake_at.is_some_and(|at| 0.2 + elapsed >= at) {
            wake = rig.app.poll_and_sync(0.2 + elapsed);
            assert!(!wake.wants_frame);
        }
    }
    assert_eq!(rig.midi.lists(), scans);
    rig.play(72, 20);
    rig.app.dispatch_actions(&[V2Action::CaptureMidi]);
    let clip = rig
        .app
        .studio()
        .project()
        .track_note_clips(rig.track)
        .next()
        .expect("the idle capture queue overflowed during a normal burst");
    assert_eq!(clip.notes().len(), 1);
    assert_eq!(clip.notes()[0].key, 72);
    assert_eq!(rig.midi.lists(), scans);
}
