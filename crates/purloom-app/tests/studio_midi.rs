mod lifecycle_support;
mod playback_sim;
mod route_support;
mod studio_e2e_support;
#[path = "studio_midi/track_peaks.rs"]
mod track_peaks;

use playback_sim::sim::{Log, SimMidi};
use playback_sim::{range, silent, Scene, SimPlayback, MS, SECOND};
use purloom_app::lifecycle::Choice;
use purloom_app::studio::{Request, Services, Studio};
use purloom_app::{Applied, BackendEvent, MidiRouting, PlaybackPort, PlaybackState};
use purloom_core::{Command, DeviceId, ModuleKind, TrackId, TrackMix, SUITE_KIND};
use purloom_engine::{factory_def, EngineConfig};
use purloom_ui::views::ArrangementAction;
use studio_e2e_support::device::Device;
use studio_e2e_support::gestures::NONE;
use studio_e2e_support::Session;

const RATE: u32 = 48_000;
const PORT: &str = "keys";
const NOTE: &[u8] = &[0x90, 60, 100];
const LEFT: usize = 0;
const RIGHT: usize = 1;

fn pan(track: TrackId, pan: f32) -> Command {
    Command::SetTrackMix {
        id: track,
        mix: TrackMix {
            pan,
            ..TrackMix::default()
        },
    }
}

fn add_synth(track: TrackId) -> Command {
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    }
}

fn commit(studio: &mut Studio, command: Command) -> Applied {
    let applied = studio.commit(command);
    assert!(applied.changed && applied.message.is_none(), "{applied:?}");
    applied
}

fn add_track(studio: &mut Studio, name: &str) -> TrackId {
    TrackId(
        commit(
            studio,
            Command::AddTrack {
                name: name.to_owned(),
            },
        )
        .changes
        .created[0],
    )
}

fn create(name: &str) -> Session {
    let mut song = Session::new(name, RATE);
    let folder = song.path("song");
    assert_eq!(
        song.studio.request(Request::New { folder }),
        Applied::default()
    );
    song.device().midi.add_port(PORT, "Keyboard");
    song
}

fn two_synths(name: &str) -> (Session, TrackId, TrackId) {
    let mut song = create(name);
    let left = add_track(&mut song.studio, "Left");
    let right = add_track(&mut song.studio, "Right");
    for (track, position) in [(left, -1.0), (right, 1.0)] {
        commit(&mut song.studio, add_synth(track));
        commit(&mut song.studio, pan(track, position));
    }
    (song, left, right)
}

fn arm(studio: &mut Studio, target: Option<TrackId>) {
    let applied = studio.arm_midi(target);
    assert_eq!(
        applied,
        Applied {
            changed: true,
            ..Applied::default()
        }
    );
    assert_eq!(studio.armed_midi_track(), target);
    assert_eq!(studio.arm_midi(target), Applied::default());
}

fn hit(device: &Device) -> Vec<f32> {
    device.render(64);
    device.midi.send(PORT, NOTE);
    device.render(4_096)
}

fn peak(samples: &[f32], channel: usize) -> f32 {
    samples
        .iter()
        .skip(channel)
        .step_by(2)
        .fold(0.0, |max, sample| max.max(sample.abs()))
}

fn only(samples: &[f32], channel: usize) {
    assert!(peak(samples, channel) > 1e-3, "channel {channel} is silent");
    assert_eq!(
        peak(samples, 1 - channel),
        0.0,
        "the other channel is audible"
    );
}

#[test]
fn the_explicit_route_uses_stable_ids_and_survives_selection_reorder_and_undo() {
    let (mut song, left, right) = two_synths("midi-stable-id");
    song.settle();
    let device = song.device();
    assert_eq!(song.studio.midi_routing(), MidiRouting::Unarmed);
    assert!(silent(&hit(&device)));

    assert_eq!(song.studio.request(Request::Save), Applied::default());
    song.idle();
    assert!(!song.studio.is_dirty());
    let (edits, undo, requests) = (
        song.studio.edits(),
        song.studio.history().undo_len(),
        device.requests(),
    );
    arm(&mut song.studio, Some(left));
    song.act(ArrangementAction::ClickTrack {
        track: 1,
        modifiers: NONE,
    });
    assert_eq!(song.studio.editor().selection().tracks, [right].into());
    assert_eq!(song.studio.armed_midi_track(), Some(left));
    assert_eq!(song.studio.midi_routing(), MidiRouting::Routed);
    assert_eq!(
        (
            song.studio.edits(),
            song.studio.history().undo_len(),
            device.requests()
        ),
        (edits, undo, requests)
    );
    assert!(!song.studio.is_dirty());
    only(&hit(&device), LEFT);

    commit(
        &mut song.studio,
        Command::MoveTrack {
            id: left,
            position: 1,
        },
    );
    song.settle();
    assert_eq!(song.studio.project().tracks()[1].id, left);
    assert_eq!(song.studio.armed_midi_track(), Some(left));
    only(&device.render(4_096), LEFT);
    only(&hit(&device), LEFT);
    assert!(song.studio.undo().changed);
    song.settle();
    assert_eq!(song.studio.project().tracks()[0].id, left);
    only(&hit(&device), LEFT);
}

#[test]
fn switching_releases_old_live_keys_and_pedal_and_disarming_is_silent() {
    let (mut song, left, right) = two_synths("midi-release");
    song.settle();
    let device = song.device();
    arm(&mut song.studio, Some(left));
    only(&hit(&device), LEFT);
    device.midi.send(PORT, &[0xb0, 64, 127]);
    device.midi.send(PORT, &[0x90, 67, 100]);
    device.render(512);
    device.midi.send(PORT, &[0x80, 67, 0]);
    device.render(512);

    arm(&mut song.studio, Some(right));
    hit(&device);
    device.render(RATE as usize);
    only(&device.render(4_096), RIGHT);
    arm(&mut song.studio, None);
    device.render(RATE as usize);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Unarmed);
    assert!(silent(&hit(&device)));
}

#[test]
fn a_graph_without_note_inputs_is_silent_until_a_new_plan_has_an_instrument() {
    let mut song = create("midi-instrument");
    let track = add_track(&mut song.studio, "Audio");
    commit(&mut song.studio, route_support::add_gain(track, 0, 0.5));
    song.settle();
    let device = song.device();
    arm(&mut song.studio, Some(track));
    assert_eq!(song.studio.midi_routing(), MidiRouting::NoInstrument);
    assert!(silent(&hit(&device)));

    let synth = DeviceId(commit(&mut song.studio, add_synth(track)).changes.created[0]);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Pending);
    song.settle();
    assert_eq!(song.studio.midi_routing(), MidiRouting::Routed);
    assert!(peak(&hit(&device), LEFT) > 1e-3);

    commit(&mut song.studio, Command::RemoveDevice { id: synth });
    song.settle();
    assert_eq!(song.studio.midi_routing(), MidiRouting::NoInstrument);
    assert!(silent(&hit(&device)));
}

#[test]
fn backpressure_retries_only_the_latest_arm_and_rejects_a_stale_track_id() {
    let (mut song, left, right) = two_synths("midi-queue");
    song.settle();
    let device = song.device();
    arm(&mut song.studio, Some(left));
    only(&hit(&device), LEFT);
    for i in 0..EngineConfig::new(RATE).commands {
        let looping = (i % 2 == 0).then(|| range(0, 1_920));
        device.live.borrow_mut().set_loop(looping);
    }
    arm(&mut song.studio, Some(right));
    assert_eq!(song.studio.midi_routing(), MidiRouting::Pending);
    arm(&mut song.studio, None);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Pending);
    arm(&mut song.studio, Some(right));
    let stale = song.studio.arm_midi(Some(TrackId(u64::MAX)));
    assert!(!stale.changed && stale.message.is_some());
    assert_eq!(song.studio.armed_midi_track(), Some(right));
    for _ in 0..10 {
        assert!(song.poll().wake_at.is_some());
        assert_eq!(song.studio.midi_routing(), MidiRouting::Pending);
    }
    only(&device.render(512), LEFT);
    assert!(song.poll().wants_frame);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Routed);
    hit(&device);
    device.render(RATE as usize);
    only(&device.render(4_096), RIGHT);
}

#[test]
fn a_rebuild_reapplies_a_route_and_uses_only_the_latest_choice_while_it_is_down() {
    let (mut song, left, right) = two_synths("midi-rebuild");
    arm(&mut song.studio, Some(left));
    assert_eq!(song.studio.midi_routing(), MidiRouting::Pending);
    song.settle();
    let device = song.device();
    only(&hit(&device), LEFT);

    device.sim.set_rate(44_100);
    device.sim.emit(BackendEvent::Rerouted);
    song.settle();
    assert_eq!(song.status().rate, Some(44_100));
    assert_eq!(song.studio.armed_midi_track(), Some(left));
    assert!(silent(&device.render(512)));
    only(&hit(&device), LEFT);

    device.sim.emit(BackendEvent::Lost);
    song.poll();
    assert_eq!(song.status().state, PlaybackState::Rebuilding);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Pending);
    arm(&mut song.studio, None);
    arm(&mut song.studio, Some(right));
    device.advance(SECOND);
    song.settle();
    assert_eq!(device.midi.connects(), [PORT; 3]);
    assert_eq!(song.studio.armed_midi_track(), Some(right));
    assert!(silent(&device.render(512)));
    only(&hit(&device), RIGHT);

    song.studio.restart_audio();
    song.settle();
    assert_eq!(device.midi.connects(), [PORT; 4]);
    assert_eq!(song.studio.armed_midi_track(), Some(right));
    assert!(silent(&device.render(512)));
    only(&hit(&device), RIGHT);
}

#[test]
fn removing_the_target_and_replacing_the_document_clear_the_choice() {
    let (mut song, left, right) = two_synths("midi-lifecycle");
    song.settle();
    let device = song.device();
    arm(&mut song.studio, Some(left));
    only(&hit(&device), LEFT);
    assert!(song.studio.remove_tracks(&[left]).changed);
    assert_eq!(song.studio.armed_midi_track(), None);
    device.render(RATE as usize);
    assert!(silent(&hit(&device)));
    assert!(song.studio.undo().changed);
    assert_eq!(song.studio.armed_midi_track(), None);
    song.settle();
    assert!(silent(&hit(&device)));

    assert_eq!(song.studio.request(Request::Save), Applied::default());
    song.idle();
    arm(&mut song.studio, Some(right));
    let folder = song.path("song");
    assert_eq!(
        song.studio.request(Request::Open { folder }),
        Applied::default()
    );
    song.idle();
    assert_eq!(song.studio.armed_midi_track(), None);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Unarmed);
    assert!(song
        .studio
        .project()
        .tracks()
        .iter()
        .any(|track| track.id == right));
    assert_eq!(song.devices.count(), 2);

    arm(&mut song.studio, Some(right));
    let folder = song.path("new");
    assert_eq!(
        song.studio.request(Request::New { folder }),
        Applied::default()
    );
    assert!(song.studio.question().is_none());
    assert_eq!(song.studio.armed_midi_track(), None);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Unarmed);
    assert_eq!(song.devices.count(), 3);
}

#[test]
fn an_outdated_plan_cannot_supply_the_route_of_a_newer_midi_choice() {
    let mut scene = Scene::new("midi-stale-plan");
    let left = TrackId(scene.project.next_id());
    scene.run(Command::AddTrack {
        name: "Left".to_owned(),
    });
    let right = TrackId(scene.project.next_id());
    scene.run(Command::AddTrack {
        name: "Right".to_owned(),
    });
    scene.run(pan(left, -1.0));
    scene.run(pan(right, 1.0));

    let midi = SimMidi::new(Log::default());
    midi.add_port(PORT, "Keyboard");
    let (mut playback, gate) = {
        let (source, gate) = route_support::gated(scene.dir.clone());
        let playback = SimPlayback::with(RATE, &scene.project, &scene, |config| {
            config.source = Some(source);
            let backend = midi.clone();
            config.midi = Box::new(move || Some(backend.backend()));
        });
        (playback, gate)
    };
    gate.wait_started();
    gate.open();
    playback.running();

    scene.run(add_synth(left));
    playback.commit(&scene.project);
    playback.live.arm_midi(Some(left));
    assert_eq!(playback.live.midi_routing(), MidiRouting::Pending);
    gate.wait_started();

    playback.advance(60 * MS);
    scene.run(add_synth(right));
    playback.commit(&scene.project);
    playback.live.arm_midi(Some(right));
    gate.open();
    gate.wait_started();
    playback.live.poll();
    let stale = playback.live.stats();
    assert_eq!((stale.counters.stale_dropped, stale.counters.swaps), (1, 0));
    assert_eq!(playback.live.midi_routing(), MidiRouting::Pending);
    midi.send(PORT, NOTE);
    assert!(silent(&playback.render(4_096)));

    gate.open();
    playback.idle();
    assert_eq!(playback.live.stats().counters.swaps, 1);
    assert_eq!(playback.live.midi_routing(), MidiRouting::Routed);
    midi.send(PORT, NOTE);
    only(&playback.render(4_096), RIGHT);
}

#[test]
fn arming_requires_a_document_and_remains_explicit_without_an_audio_port() {
    let mut studio = Studio::empty(Services::headless());
    assert!(studio.arm_midi(None).message.is_some());

    let scene = Scene::new("midi-headless");
    let folder = scene.dir.join("project");
    assert_eq!(studio.request(Request::New { folder }), Applied::default());
    let track = add_track(&mut studio, "Headless");
    arm(&mut studio, Some(track));
    assert_eq!(studio.midi_routing(), MidiRouting::Unavailable);
    studio.request(Request::Close);
    studio.answer(Choice::Discard);
    assert_eq!(studio.armed_midi_track(), None);
}
