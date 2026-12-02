use crate::playback_sim;
use crate::route_support;

use std::sync::Arc;

use playback_sim::{Scene, SimPlayback, MS};
use purloom_app::{stored_value, LiveConfig, LivePlayback, PlaybackPort, PlaybackState};
use purloom_core::{
    Addr, Command, Device, DeviceId, History, LanePoint, LoopRange, ParamKey, Project, Shape,
    Target, Tick, TrackId, TrackMix,
};
use purloom_engine::ManualClock;
use route_support::{
    add_gain, bank_bits, bits, counts, equals, fixture, offline, plan_only, set_exposed, set_level,
    structural, suite_fixture, Fixture, Rig, LEVELS, RATE, SETTLED,
};

const COMMANDS: usize = 64;

fn mix_command(rig: &Rig, id: TrackId, change: impl Fn(TrackMix) -> TrackMix) -> Command {
    let tracks = rig.scene.project.tracks();
    let mix = tracks.iter().find(|track| track.id == id).unwrap().mix;
    Command::SetTrackMix {
        id,
        mix: change(mix),
    }
}

fn gain(rig: &Rig, id: TrackId, gain: f32) -> Command {
    mix_command(rig, id, |mix| TrackMix { gain, ..mix })
}

fn rendered_with(rig: &Rig, command: Command) -> Vec<u32> {
    let mut project = rig.scene.project.snapshot();
    History::new().do_(&mut project, command).unwrap();
    offline(&project, &rig.scene.dir)
}

fn two_tracks(name: &str, held: bool) -> Rig {
    let Fixture {
        mut scene,
        track,
        device,
    } = fixture(name);
    let (second, _) = scene.audible("second", RATE);
    scene.run(add_gain(second, 0, LEVELS[0]));
    Rig::ready(
        Rig::from(Fixture {
            scene,
            track,
            device,
        }),
        held,
    )
}

fn in_flight(rig: &mut Rig) {
    rig.play();
    rig.render(2_048);
    rig.edit(structural());
    rig.gate.wait_started();
}

#[test]
fn a_gain_edit_keeps_a_track_silent_that_a_solo_elsewhere_silences() {
    let mut rig = two_tracks("edge-solo", false);
    let second = rig.scene.project.tracks()[1].id;
    let solo = mix_command(&rig, second, |mix| TrackMix { solo: true, ..mix });
    rig.edit(solo);
    rig.settle();
    rig.play();
    rig.render(2_048);
    let before = rig.stats();
    let command = gain(&rig, rig.track, 0.5);
    rig.edit(command);
    assert_eq!(counts(rig.stats()), (before.requests, 0, 1, 0));
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    let unsolo = mix_command(&rig, second, |mix| TrackMix { solo: false, ..mix });
    rig.differs(&rendered_with(&rig, unsolo), from);
}

#[test]
fn a_gain_and_pan_edit_keep_a_muted_track_muted() {
    let mut rig = Rig::new("edge-mute", false);
    let mute = mix_command(&rig, rig.track, |mix| TrackMix { mute: true, ..mix });
    rig.edit(mute);
    rig.settle();
    rig.play();
    rig.render(2_048);
    let before = rig.stats();
    let moved = |mix| TrackMix {
        gain: 0.5,
        pan: -0.5,
        ..mix
    };
    let command = mix_command(&rig, rig.track, moved);
    rig.edit(command);
    assert_eq!(counts(rig.stats()), (before.requests, 0, 2, 0));
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    let unmute = mix_command(&rig, rig.track, |mix| TrackMix { mute: false, ..mix });
    rig.differs(&rendered_with(&rig, unmute), from);
}

#[test]
fn a_solo_set_during_a_compile_silences_the_other_track_when_the_plan_lands() {
    let mut rig = two_tracks("edge-solo-flight", true);
    in_flight(&mut rig);
    let second = rig.scene.project.tracks()[1].id;
    let solo = mix_command(&rig, second, |mix| TrackMix { solo: true, ..mix });
    rig.edit(solo);
    rig.gate.open();
    rig.until_swaps(1);
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    let unsolo = mix_command(&rig, second, |mix| TrackMix { solo: false, ..mix });
    rig.differs(&rendered_with(&rig, unsolo), from);
}

#[test]
fn a_stale_lane_plan_receives_manual_mix_edits_on_both_sides_of_accept() {
    let Fixture {
        mut scene,
        track,
        device,
    } = fixture("edge-lane-mix");
    let mix = TrackMix {
        gain: 0.0,
        ..scene.project.tracks()[0].mix
    };
    scene.run(Command::SetTrackMix { id: track, mix });
    scene.run(Command::AddLane {
        target: Target::Gain(track),
        points: vec![LanePoint {
            tick: Tick(0),
            value: 0.75,
            shape: Shape::Hold,
        }],
    });
    let mut rig = Rig::ready(
        Rig::from(Fixture {
            scene,
            track,
            device,
        }),
        true,
    );
    in_flight(&mut rig);
    let pan = |rig: &Rig, pan| mix_command(rig, track, |mix| TrackMix { pan, ..mix });
    rig.edit(pan(&rig, -0.5));
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 1);
    rig.render(4_096);
    rig.equals(&rig.model(), 2_048 + SETTLED);

    rig.pb.advance(60 * MS);
    rig.edit(structural());
    rig.gate.wait_started();
    rig.edit(pan(&rig, -0.25));
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 2);
    rig.edit(pan(&rig, 0.5));
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
    assert_eq!(counts(rig.stats()), (2, 0, 3, 0));
}

#[test]
fn a_gain_edit_of_a_track_the_installed_plan_lacks_escalates_and_is_heard_after_its_plan() {
    let mut rig = Rig::new("edge-new-track", true);
    in_flight(&mut rig);
    let added = TrackId(rig.scene.project.next_id());
    let name = "Added".to_owned();
    rig.edit(Command::AddTrack { name });
    let command = gain(&rig, added, 0.5);
    rig.edit(command);
    assert_eq!(counts(rig.stats()), (1, 0, 0, 1));
    rig.gate.open();
    rig.until_swaps(1);
    rig.pb.advance(60 * MS);
    rig.gate.open();
    rig.settle();
    assert_eq!(rig.stats().requests, 2);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
}

#[test]
fn an_edit_of_a_parameter_that_only_the_replaced_plan_holds_escalates() {
    let mut rig = Rig::new("edge-replaced-slot", true);
    rig.play();
    rig.render(2_048);
    let id = rig.device;
    rig.edit(Command::SetDeviceEnabled { id, enabled: false });
    rig.gate.open();
    rig.until_swaps(1);
    rig.edit(set_level(id, LEVELS[1]));
    assert_eq!(counts(rig.stats()), (1, 0, 0, 1));
    rig.pb.advance(60 * MS);
    rig.gate.open();
    rig.settle();
    assert_eq!(rig.stats().requests, 2);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
}

#[test]
fn a_parameter_edit_keeps_the_compile_that_a_throttled_edit_is_waiting_for() {
    let mut rig = Rig::new("edge-pending", false);
    rig.play();
    rig.render(2_048);
    rig.pb.advance(60 * MS);
    let before = rig.stats();
    let id = rig.device;
    rig.edit(Command::SetDeviceEnabled { id, enabled: false });
    let bypassed = rig.model();
    rig.edit(Command::SetDeviceEnabled { id, enabled: true });
    rig.edit(set_level(id, LEVELS[1]));
    assert_eq!(rig.stats().requests, before.requests + 1);
    rig.pb.advance(60 * MS);
    rig.pb.idle();
    assert_eq!(rig.stats().requests, before.requests + 2);
    rig.render(512);
    rig.pb.live.poll();
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
    rig.differs(&bypassed, at + SETTLED);
}

#[test]
fn an_exposed_key_edited_during_a_compile_reaches_the_leaf_of_the_new_plan() {
    let mut rig = Rig::ready(Rig::from(suite_fixture("edge-suite-flight")), true);
    let stale = rig.model();
    in_flight(&mut rig);
    rig.edit(set_exposed(rig.device, LEVELS[1]));
    assert_eq!(counts(rig.stats()), (1, 1, 0, 0));
    rig.gate.open();
    rig.pb.idle();
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&stale, from);
}

#[test]
fn a_full_command_queue_escalates_the_bus_targets_it_cannot_take_and_nothing_is_lost() {
    let mut rig = Rig::new("edge-full", false);
    rig.play();
    rig.render(2_048);
    rig.pb.advance(60 * MS);
    let before = rig.stats();
    for step in 0..100_u32 {
        let command = gain(&rig, rig.track, 0.25 + 0.5 * step as f32 / 99.0);
        rig.edit(command);
    }
    let after = rig.stats();
    let sent = after.bus_targets - before.bus_targets;
    let refused = after.escalated - before.escalated;
    assert_eq!(sent + refused, 100);
    assert!(sent > 0 && refused > 0);
    assert_eq!(after.requests, before.requests + 1);
    rig.render(4_096);
    rig.pb.advance(60 * MS);
    rig.pb.idle();
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
}

fn fill_the_queue(rig: &mut Rig) {
    for step in 0..=COMMANDS {
        let command = gain(rig, rig.track, 0.25 + 0.5 * step as f32 / COMMANDS as f32);
        rig.edit(command);
    }
}

#[test]
fn a_swap_refused_for_a_full_queue_is_not_compiled_again_until_the_audio_thread_has_run() {
    let mut rig = Rig::new("edge-stall", true);
    rig.play();
    rig.render(2_048);
    fill_the_queue(&mut rig);
    rig.gate.wait_started();
    rig.gate.open();
    rig.until_refused();
    assert_eq!(rig.stats().counters.swaps, 0);
    for _ in 0..50 {
        rig.pb.advance(100 * MS);
        rig.pb.live.poll();
        std::thread::yield_now();
    }
    assert!(rig.pb.status().compiling);
    assert_eq!(rig.gate.starts(), 0);
    rig.render(512);
    rig.pb.live.poll();
    rig.gate.wait_started();
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 1);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
}

#[test]
fn a_faulted_pump_that_never_drains_the_queue_is_not_asked_for_a_plan_on_every_tick() {
    let mut rig = Rig::new("edge-fault", true);
    rig.play();
    rig.render(2_048);
    rig.pb.sim.render_wrong_sample_type();
    rig.pb.live.poll();
    fill_the_queue(&mut rig);
    rig.gate.wait_started();
    rig.gate.open();
    rig.until_quiet();
    for _ in 0..50 {
        rig.pb.advance(100 * MS);
        rig.render(64);
        rig.pb.live.poll();
        assert!(!rig.pb.status().compiling);
    }
    assert_eq!(rig.stats().counters.swaps, 0);
}

#[test]
fn a_gain_edit_made_while_the_first_compile_is_in_flight_is_sent_when_the_host_opens() {
    let mut rig = Rig::start("edge-open");
    rig.gate.wait_started();
    let command = gain(&rig, rig.track, 0.5);
    rig.edit(command);
    rig.gate.open();
    rig.gate.wait_started();
    let command = gain(&rig, rig.track, 0.25);
    rig.edit(command);
    assert_eq!(counts(rig.stats()), (1, 0, 0, 2));
    rig.gate.open();
    rig.pb.until("the host opens", |status| {
        status.state == PlaybackState::Running
    });
    assert_eq!(rig.stats().requests, 1);
    rig.play();
    rig.render(4_096);
    rig.equals(&rig.model(), SETTLED);
}

#[test]
fn a_correction_the_full_queue_refused_is_made_by_the_next_plan() {
    let mut rig = Rig::new("edge-fix-full", true);
    rig.play();
    rig.render(2_048);
    rig.edit(structural());
    rig.gate.wait_started();
    for step in 0..COMMANDS - 1 {
        let command = gain(&rig, rig.track, 0.25 + 0.5 * step as f32 / COMMANDS as f32);
        rig.edit(command);
    }
    assert_eq!(counts(rig.stats()), (1, 0, COMMANDS as u64 - 1, 0));
    rig.gate.open();
    rig.until_swaps(1);
    assert_eq!(rig.stats().counters.swaps, 1);
    assert!(rig.pb.status().compiling);
    let at = rig.frame();
    rig.render(4_096);
    rig.differs(&rig.model(), at + SETTLED);
    rig.pb.live.poll();
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 2);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), at + SETTLED);
}

#[test]
fn edits_of_the_second_track_reach_its_own_bank_and_bus_and_leave_the_first_alone() {
    let mut rig = two_tracks("edge-second", false);
    let (second, leaf) = {
        let track = &rig.scene.project.tracks()[1];
        (track.id, track.devices[0].id)
    };
    rig.play();
    rig.render(2_048);
    let (stale, before) = (rig.model(), rig.stats());
    rig.edit(set_level(leaf, LEVELS[1]));
    let moved = |mix| TrackMix {
        gain: 0.5,
        pan: -0.5,
        ..mix
    };
    let command = mix_command(&rig, second, moved);
    rig.edit(command);
    assert_eq!(counts(rig.stats()), (before.requests, 1, 2, 0));
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&stale, from);
}

fn a_parameter_edit_is_a_bank_write(name: &str, configure: impl FnOnce(&mut LiveConfig, &Scene)) {
    let Fixture {
        mut scene, device, ..
    } = fixture(name);
    let project = scene.project.snapshot();
    let mut pb = SimPlayback::with(RATE, &project, &scene, |config| configure(config, &scene));
    pb.running();
    pb.live.play_from(Tick(0));
    let mut heard = bits(&pb.render(2_048));
    let edit = set_level(device, LEVELS[1]);
    let changes = History::new().do_changes(&mut scene.project, edit).unwrap();
    pb.live.project_changed(&scene.project, &changes);
    assert_eq!(counts(pb.live.stats()), (0, 1, 0, 0));
    heard.extend(bits(&pb.render(4_096)));
    equals(
        &heard,
        &offline(&scene.project, &scene.dir),
        2_048 + SETTLED,
    );
}

#[test]
fn a_parameter_edit_through_the_production_compile_source_is_a_bank_write() {
    a_parameter_edit_is_a_bank_write("edge-production", |_, _| {});
}

#[test]
fn a_source_that_returns_only_the_plan_still_reaches_the_banks() {
    a_parameter_edit_is_a_bank_write("edge-plan-only", |config, scene| {
        config.source = Some(plan_only(scene.dir.clone()));
    });
}

fn slots(project: &Project) -> Vec<(DeviceId, ParamKey)> {
    fn walk(device: &Device, found: &mut Vec<(DeviceId, ParamKey)>) {
        found.extend(device.params.keys().map(|key| (device.id, key.clone())));
        if let Some(suite) = &device.inner {
            found.extend(suite.exposed.iter().map(|e| (device.id, e.key.clone())));
            suite.nodes.iter().for_each(|node| walk(node, found));
        }
    }
    let mut found = Vec::new();
    for track in project.tracks() {
        track
            .devices
            .iter()
            .for_each(|device| walk(device, &mut found));
    }
    found
}

#[test]
fn the_values_synced_into_an_accepted_plan_are_the_stored_values_slot_by_slot() {
    let Fixture {
        mut scene,
        track,
        device,
    } = suite_fixture("edge-sync");
    scene.run(add_gain(track, 1, LEVELS[1]));
    let fixture = Fixture {
        scene,
        track,
        device,
    };
    let mut rig = Rig::ready(Rig::from(fixture), true);
    rig.play();
    rig.render(2_048);
    rig.edit(structural());
    rig.gate.wait_started();
    rig.edit(set_exposed(rig.device, 0.3));
    let plain = rig.scene.project.tracks()[0].devices[1].id;
    rig.edit(set_level(plain, LEVELS[2]));
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 1);
    let handles = rig.gate.handles.lock().unwrap();
    let handle = &handles[1][&track.0];
    let (project, mut checked) = (&rig.scene.project, 0);
    for (device, key) in slots(project) {
        let Some(slot) = handle.map.slot(device.0, key.as_str()) else {
            continue;
        };
        let stored = stored_value(project, &Target::Param(Addr { device, key }));
        assert_eq!(bank_bits(handle, slot), (stored.unwrap() as f32).to_bits());
        checked += 1;
    }
    assert_eq!(checked, 3);
}

#[test]
fn without_a_session_a_presentation_or_transport_commit_makes_no_request() {
    let mut scene = Scene::new("edge-unavailable");
    let (track, _) = scene.audible("tone", RATE);
    let clock = Arc::new(ManualClock::new(0));
    let backend = Box::new(|| Err("no device".to_owned()));
    let config = LiveConfig::new(backend, clock, scene.dir.clone());
    let mut live = LivePlayback::start(config, &scene.project);
    let mut history = History::new();
    let mut commit = |scene: &mut Scene, command| {
        let changes = history.do_changes(&mut scene.project, command).unwrap();
        live.project_changed(&scene.project, &changes);
        live.stats()
    };
    let name = "Lead".to_owned();
    commit(&mut scene, Command::RenameTrack { id: track, name });
    let range = LoopRange {
        start: Tick(0),
        end: Tick(960),
    };
    let stats = commit(&mut scene, Command::SetLoopRange(Some(range)));
    assert_eq!((stats.requests, stats.escalated), (0, 0));
    let mix = TrackMix {
        gain: 0.5,
        ..scene.project.tracks()[0].mix
    };
    let stats = commit(&mut scene, Command::SetTrackMix { id: track, mix });
    assert_eq!((stats.requests, stats.escalated), (1, 1));
}

#[test]
fn without_a_session_each_structural_class_makes_one_request() {
    let mut scene = Scene::new("edge-unavailable-classes");
    let (track, _) = scene.audible("tone", RATE);
    let clock = Arc::new(ManualClock::new(0));
    let backend = Box::new(|| Err("no device".to_owned()));
    let config = LiveConfig::new(backend, clock.clone(), scene.dir.clone());
    let mut live = LivePlayback::start(config, &scene.project);
    let mut history = History::new();
    let mix = scene.project.tracks()[0].mix;
    let point = LanePoint {
        tick: Tick(0),
        value: 1.0,
        shape: Shape::Linear,
    };
    let commands = [
        Command::SetTrackMix {
            id: track,
            mix: TrackMix { mute: true, ..mix },
        },
        Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        },
        Command::AddLane {
            target: Target::Gain(track),
            points: vec![point],
        },
        Command::AddTrack {
            name: "Other".to_owned(),
        },
    ];
    for (index, command) in commands.into_iter().enumerate() {
        clock.advance(60 * MS);
        let changes = history.do_changes(&mut scene.project, command).unwrap();
        live.project_changed(&scene.project, &changes);
        let stats = live.stats();
        assert_eq!((stats.requests, stats.escalated), (index as u64 + 1, 0));
    }
}
