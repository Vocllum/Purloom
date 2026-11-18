mod playback_sim;
mod route_support;
mod table_support;

use std::sync::{Arc, Mutex};

use playback_sim::{Scene, SimPlayback, MS};
use purloom_app::{PlaybackPort, Reported, SourceFactory};
use purloom_core::{
    Addr, ClipId, Command, DeviceId, History, LaneId, LanePoint, Target, Tick, TrackId, TrackMix,
};
use purloom_engine::EngineConfig;
use route_support::{
    add_gain, differs, equals, fixture, gated, key, offline, set_level, Fixture, Gate, Rig, LEVELS,
    RATE, SETTLED,
};
use table_support::{
    lane_rig, level, note, point, synth_track, until_lane_swaps, Bench, Lanes, Tally,
};

const WINDOW: u64 = 50 * MS;

fn ramp() -> Vec<LanePoint> {
    vec![point(0, 0.2), point(960, 0.9)]
}

fn emptied(id: LaneId) -> Command {
    Command::EditLane {
        id,
        remove: 0..2,
        insert: Vec::new(),
    }
}

#[test]
fn the_second_table_of_a_burst_goes_out_exactly_when_the_window_is_over() {
    let mut bench = Bench::new("gap-window", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let start = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.add_notes(&[note(1_440, 480, 67)]);
    bench.pb.advance(WINDOW - 1);
    bench.pb.live.poll();
    assert_eq!(bench.tally().since(start).tables, 1);
    bench.pb.advance(1);
    bench.pb.live.poll();
    assert_eq!(bench.tally().since(start).tables, 2);
    bench.pb.idle();
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn a_parameter_lane_edited_down_to_no_points_is_a_removal_and_the_model_value_returns() {
    let mut set = lane_rig("gap-empty-param", 1, |devices, _| {
        vec![(level(devices[0]), ramp())]
    });
    let (rig, id, device) = (&mut set.rig, set.lanes[0], set.devices[0]);
    rig.play();
    rig.render(2_048);
    rig.edit(set_level(device, LEVELS[1]));
    rig.render(512);
    let before = rig.stats();
    rig.edit(emptied(id));
    rig.pb.advance(60 * MS);
    until_lane_swaps(rig, before.counters.lane_swaps + 1);
    let after = rig.stats();
    assert_eq!(after.counters.lane_swaps, before.counters.lane_swaps + 1);
    rig.render(512);
    let stuck = rig.frame();
    rig.render(2_048);
    differs(&rig.heard, &rig.model(), stuck);
    rig.pb.live.poll();
    let written = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), written + 1_024);
    assert_eq!(rig.stats().requests, before.requests);
}

#[test]
fn a_gain_lane_edited_down_to_no_points_hands_the_bus_back_and_new_points_need_a_plan() {
    let mut set = lane_rig("gap-empty-gain", 1, |_, track| {
        vec![(Target::Gain(track), ramp())]
    });
    let (rig, id) = (&mut set.rig, set.lanes[0]);
    rig.play();
    rig.render(2_048);
    let mix = TrackMix {
        gain: 0.5,
        ..rig.scene.project.tracks()[0].mix
    };
    rig.edit(Command::SetTrackMix { id: rig.track, mix });
    rig.settle();
    let before = rig.stats();
    rig.edit(emptied(id));
    rig.settle();
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
    assert_eq!(rig.stats().requests, before.requests);
    rig.edit(Command::EditLane {
        id,
        remove: 0..0,
        insert: ramp(),
    });
    rig.settle();
    assert_eq!(rig.stats().requests, before.requests + 1);
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_hand_back_that_the_full_queue_refuses_asks_for_a_whole_compile() {
    let mut set = lane_rig("gap-handback-full", 1, |_, track| {
        vec![(Target::Gain(track), ramp())]
    });
    let (rig, id) = (&mut set.rig, set.lanes[0]);
    rig.play();
    rig.render(2_048);
    crowd(rig, 1);
    let before = rig.stats();
    rig.edit(Command::RemoveLane { id });
    for _ in 0..200_000 {
        rig.pb.live.poll();
        if rig.stats().requests > before.requests {
            break;
        }
        std::thread::yield_now();
    }
    assert_eq!(rig.stats().requests, before.requests + 1);
    for _ in 0..200_000 {
        rig.pb.live.poll();
        if !rig.pb.status().compiling {
            break;
        }
        rig.render(64);
        std::thread::yield_now();
    }
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 4_096);
}

fn crowd(rig: &mut Rig, free: usize) {
    for step in 0..EngineConfig::new(RATE).commands - free {
        let mix = TrackMix {
            gain: 0.3 + 0.005 * step as f32,
            ..rig.scene.project.tracks()[0].mix
        };
        rig.edit(Command::SetTrackMix { id: rig.track, mix });
    }
    assert_eq!(rig.stats().escalated, 0);
}

fn retarget_cut_short(name: &str, from: usize, to: usize) {
    let mut set = lane_rig(name, 2, |devices, _| vec![(level(devices[from]), ramp())]);
    let (rig, id, target) = (&mut set.rig, set.lanes[0], level(set.devices[to]));
    rig.play();
    rig.render(2_048);
    crowd(rig, 1);
    let before = Tally::of(rig.stats());
    rig.edit(Command::RetargetLane { id, target });
    rig.until_refused();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!(
        (got.tables, got.lanes, got.refused, got.swaps),
        (1, 1, 1, 0)
    );
    let mut bare = rig.scene.project.snapshot();
    History::new()
        .do_(&mut bare, Command::RemoveLane { id })
        .unwrap();
    rig.render(2_048);
    rig.pb.live.poll();
    let written = rig.frame();
    rig.render(8_192);
    equals(
        &rig.heard,
        &offline(&bare, &rig.scene.dir),
        written + SETTLED,
    );
    rig.settle();
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_retarget_to_an_earlier_device_that_the_full_queue_cuts_short_has_emptied_the_old_slot_first() {
    retarget_cut_short("gap-cut-earlier", 1, 0);
}

#[test]
fn a_retarget_to_a_later_device_that_the_full_queue_cuts_short_has_emptied_the_old_slot_first() {
    retarget_cut_short("gap-cut-later", 0, 1);
}

#[test]
fn a_full_queue_that_cuts_an_edit_short_has_sent_its_lane_removal_and_not_its_notes_table() {
    let mut scene = Scene::new("gap-events-last");
    let (track, device, clip) = synth_track(&mut scene, "Synth", 0.25, &[note(0, 480, 60)]);
    let target = Target::Param(Addr {
        device,
        key: key("cutoff"),
    });
    let id = LaneId(scene.project.next_id());
    scene.run(Command::AddLane {
        target,
        points: ramp(),
    });
    let fixture = Fixture {
        scene,
        track,
        device,
    };
    let mut rig = Rig::ready(Rig::from(fixture), false);
    rig.play();
    rig.render(2_048);
    crowd(&mut rig, 1);
    let before = Tally::of(rig.stats());
    let notes = vec![note(240, 480, 64)];
    let both = vec![
        Command::AddNotes { clip, notes },
        Command::RemoveLane { id },
    ];
    rig.edit(Command::Batch(both));
    rig.until_refused();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!(
        (got.tables, got.events, got.lanes, got.refused),
        (1, 0, 1, 1)
    );
}

fn soloed_elsewhere(name: &str) -> (Rig, LaneId) {
    let Fixture {
        mut scene,
        track,
        device,
    } = fixture(name);
    let (second, _) = scene.audible("second", RATE);
    scene.run(add_gain(second, 0, LEVELS[0]));
    let mix = scene.project.tracks()[1].mix;
    let mix = TrackMix { solo: true, ..mix };
    scene.run(Command::SetTrackMix { id: second, mix });
    let lane = LaneId(scene.project.next_id());
    let target = Target::Gain(track);
    let points = ramp();
    scene.run(Command::AddLane { target, points });
    let fixture = Fixture {
        scene,
        track,
        device,
    };
    (Rig::ready(Rig::from(fixture), false), lane)
}

#[test]
fn a_gain_lane_removed_from_a_track_that_a_solo_elsewhere_silences_hands_back_silence() {
    let (mut rig, id) = soloed_elsewhere("gap-solo-handback");
    rig.play();
    rig.render(2_048);
    let before = Tally::of(rig.stats());
    rig.edit(Command::RemoveLane { id });
    rig.settle();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!((got.requests, got.lanes), (0, 1));
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
    let mut project = rig.scene.project.snapshot();
    let second = project.tracks()[1].id;
    let mix = project.tracks()[1].mix;
    let mix = TrackMix { solo: false, ..mix };
    History::new()
        .do_(&mut project, Command::SetTrackMix { id: second, mix })
        .unwrap();
    rig.differs(&offline(&project, &rig.scene.dir), at + 2_048);
}

#[test]
fn a_note_clip_moved_later_releases_its_sounding_note_and_plays_it_from_the_new_start() {
    let mut bench = Bench::new(
        "gap-clip-move",
        48_000,
        &[note(0, 1_920, 60), note(2_400, 480, 64)],
    );
    bench.play();
    bench.render(4_096);
    let before = bench.stats();
    let id = bench.clip;
    bench.edit(Command::MoveNoteClip {
        id,
        start: Tick(480),
    });
    bench.settle();
    let after = bench.stats();
    assert_eq!(after.requests, before.requests);
    assert_eq!(after.counters.swaps, before.counters.swaps);
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 1);
    let at = bench.heard.len() / 2;
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), at + 14_400);
}

#[test]
fn a_note_clip_resized_shorter_cuts_the_notes_it_no_longer_holds_and_keeps_the_rest_sounding() {
    let mut bench = Bench::new(
        "gap-clip-resize",
        48_000,
        &[note(0, 1_920, 60), note(2_400, 480, 64)],
    );
    bench.play();
    bench.render(4_096);
    let before = bench.stats();
    let id = bench.clip;
    bench.edit(Command::ResizeNoteClip {
        id,
        length: Tick(960),
    });
    bench.settle();
    let after = bench.stats();
    assert_eq!(after.requests, before.requests);
    assert_eq!(after.counters.swaps, before.counters.swaps);
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 1);
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

fn two_bus_lanes(name: &str) -> Lanes {
    lane_rig(name, 1, |_, track| {
        vec![(Target::Gain(track), ramp()), (Target::Pan(track), ramp())]
    })
}

fn five_lanes(name: &str) -> Lanes {
    lane_rig(name, 3, |devices, track| {
        let mut targets: Vec<_> = devices.iter().map(|device| level(*device)).collect();
        targets.extend([Target::Gain(track), Target::Pan(track)]);
        targets.into_iter().map(|target| (target, ramp())).collect()
    })
}

fn nudge(ids: &[LaneId], value: f64) -> Command {
    let edit = |id: &LaneId| Command::EditLane {
        id: *id,
        remove: 1..2,
        insert: vec![point(960, value)],
    };
    Command::Batch(ids.iter().map(edit).collect())
}

#[test]
fn removing_one_of_two_bus_lanes_after_a_manual_edit_is_one_whole_compile_and_ends_at_the_model() {
    let mut set = two_bus_lanes("gap-two-bus");
    let (rig, gain) = (&mut set.rig, set.lanes[0]);
    rig.play();
    rig.render(2_048);
    let mix = TrackMix {
        gain: 0.5,
        ..rig.scene.project.tracks()[0].mix
    };
    rig.edit(Command::SetTrackMix { id: rig.track, mix });
    rig.settle();
    let before = Tally::of(rig.stats());
    rig.edit(Command::RemoveLane { id: gain });
    rig.settle();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!(
        (got.requests, got.lanes, got.swaps, got.refused),
        (1, 0, 1, 1)
    );
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_sole_gain_lane_retargeted_to_pan_sends_no_lane_swap_and_one_whole_compile_carries_it() {
    let mut set = lane_rig("gap-retarget-bus", 1, |_, track| {
        vec![(Target::Gain(track), ramp())]
    });
    let (rig, id) = (&mut set.rig, set.lanes[0]);
    rig.play();
    rig.render(2_048);
    let before = Tally::of(rig.stats());
    let target = Target::Pan(rig.track);
    rig.edit(Command::RetargetLane { id, target });
    rig.settle();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!(
        (got.requests, got.lanes, got.swaps, got.refused),
        (1, 0, 1, 1)
    );
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_change_set_with_more_slots_than_the_engine_has_swap_slots_is_one_counted_whole_compile() {
    let Lanes { mut rig, lanes, .. } = five_lanes("gap-five-lanes");
    rig.play();
    rig.render(2_048);
    let before = Tally::of(rig.stats());
    rig.edit(nudge(&lanes, 0.6));
    rig.settle();
    let wanted = Tally {
        requests: 1,
        swaps: 1,
        fallbacks: 5,
        ..Tally::default()
    };
    assert_eq!(Tally::of(rig.stats()).since(before), wanted);
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_change_set_with_exactly_as_many_slots_as_the_engine_has_swap_slots_is_one_table_job() {
    let Lanes { mut rig, lanes, .. } = five_lanes("gap-four-slots");
    rig.play();
    rig.render(2_048);
    let before = Tally::of(rig.stats());
    rig.edit(nudge(&lanes[..4], 0.6));
    rig.settle();
    let wanted = Tally {
        tables: 1,
        lanes: 4,
        edits: 4,
        ..Tally::default()
    };
    assert_eq!(Tally::of(rig.stats()).since(before), wanted);
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_job_that_does_not_fit_the_free_swap_slots_sends_nothing_and_one_whole_compile_carries_it() {
    let Lanes { mut rig, lanes, .. } = five_lanes("gap-free-slots");
    rig.play();
    rig.render(2_048);
    let before = Tally::of(rig.stats());
    for (swaps, value) in [(1, 0.3), (2, 0.4), (3, 0.5)] {
        rig.pb.advance(60 * MS);
        rig.edit(nudge(&lanes[..1], value));
        until_lane_swaps(&mut rig, swaps);
    }
    rig.pb.advance(60 * MS);
    rig.edit(nudge(&lanes[1..3], 0.6));
    rig.until_refused();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!((got.tables, got.lanes, got.refused), (4, 3, 1));
    rig.settle();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!((got.requests, got.swaps), (1, 1));
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_job_that_exactly_fills_the_free_swap_slots_is_sent_whole() {
    let Lanes { mut rig, lanes, .. } = five_lanes("gap-exact-slots");
    rig.play();
    rig.render(2_048);
    let before = Tally::of(rig.stats());
    for (swaps, value) in [(1, 0.3), (2, 0.4)] {
        rig.pb.advance(60 * MS);
        rig.edit(nudge(&lanes[..1], value));
        until_lane_swaps(&mut rig, swaps);
    }
    rig.pb.advance(60 * MS);
    rig.edit(nudge(&lanes[1..3], 0.6));
    rig.pb.idle();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!((got.tables, got.lanes, got.refused), (3, 4, 0));
    rig.settle();
    let got = Tally::of(rig.stats()).since(before);
    assert_eq!((got.requests, got.swaps), (0, 0));
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

#[test]
fn a_bus_lane_edited_after_a_whole_compile_installed_it_takes_the_table_route() {
    let mut set = lane_rig("gap-replace-lanes", 1, |_, _| Vec::new());
    let rig = &mut set.rig;
    rig.play();
    rig.render(2_048);
    let target = Target::Gain(rig.track);
    let id = LaneId(rig.scene.project.next_id());
    rig.edit(Command::AddLane {
        target,
        points: ramp(),
    });
    rig.settle();
    let before = Tally::of(rig.stats());
    rig.edit(Command::EditLane {
        id,
        remove: 1..2,
        insert: vec![point(960, 0.4)],
    });
    rig.settle();
    let wanted = Tally {
        tables: 1,
        lanes: 1,
        edits: 1,
        ..Tally::default()
    };
    assert_eq!(Tally::of(rig.stats()).since(before), wanted);
    let at = rig.frame();
    rig.render(8_192);
    rig.equals(&rig.model(), at + 2_048);
}

fn one_param_lane(name: &str) -> Lanes {
    lane_rig(name, 1, |devices, _| vec![(level(devices[0]), ramp())])
}

#[test]
fn a_parameter_lane_removal_in_flight_keeps_the_session_busy_until_the_model_value_is_written() {
    let mut set = one_param_lane("gap-busy-removal");
    let (rig, id) = (&mut set.rig, set.lanes[0]);
    rig.play();
    rig.render(2_048);
    rig.edit(Command::RemoveLane { id });
    until_lane_swaps(rig, 1);
    assert!(rig.pb.status().compiling);
    rig.render(512);
    rig.pb.live.poll();
    assert!(!rig.pb.status().compiling);
}

#[test]
fn a_faulted_pump_does_not_keep_the_session_busy_for_a_removal_that_cannot_land() {
    let mut set = one_param_lane("gap-fault-removal");
    let (rig, id) = (&mut set.rig, set.lanes[0]);
    rig.play();
    rig.render(2_048);
    rig.edit(Command::RemoveLane { id });
    until_lane_swaps(rig, 1);
    rig.pb.sim.render_wrong_sample_type();
    rig.pb.live.poll();
    assert!(!rig.pb.status().compiling);
}

#[test]
fn a_model_value_edited_between_the_removal_and_its_landing_is_the_one_that_is_heard() {
    let mut set = one_param_lane("gap-edit-between");
    let (rig, id, device) = (&mut set.rig, set.lanes[0], set.devices[0]);
    rig.play();
    rig.render(2_048);
    rig.edit(Command::RemoveLane { id });
    until_lane_swaps(rig, 1);
    rig.edit(set_level(device, LEVELS[2]));
    rig.render(512);
    rig.pb.live.poll();
    let written = rig.frame();
    rig.render(4_096);
    rig.equals(&rig.model(), written + 1_024);
}

const PROBLEM: &str = "asset #0001: broken";

type First = (TrackId, DeviceId, ClipId);

fn assembled(
    scene: Scene,
    first: First,
    (source, gate): (SourceFactory, Gate),
    limit: usize,
) -> Bench {
    let (rate, (track, suite, clip)) = (48_000, first);
    let project = scene.project.snapshot();
    let pb = SimPlayback::with(rate, &project, &scene, |config| {
        config.source = Some(source);
        config.event_limit = limit;
    });
    let mut bench = Bench {
        gate,
        pb,
        scene,
        history: History::new(),
        track,
        suite,
        clip,
        rate,
        heard: Vec::new(),
    };
    bench.gate.open_wide();
    bench.pb.running();
    bench
}

fn synth_row(name: &str, tracks: usize) -> (Bench, Vec<ClipId>) {
    let mut scene = Scene::new(name);
    let made: Vec<First> = (0..tracks)
        .map(|index| {
            let notes = [note(0, 480, 60 + index as u8)];
            synth_track(&mut scene, &format!("S{index}"), 0.05, &notes)
        })
        .collect();
    let clips = made.iter().map(|(_, _, clip)| *clip).collect();
    let source = gated(scene.dir.clone());
    (assembled(scene, made[0], source, 4_000_000), clips)
}

fn reporting(name: &str, limit: usize) -> (Bench, Reported) {
    let mut scene = Scene::new(name);
    let first = synth_track(&mut scene, "Synth", 0.25, &[note(0, 480, 60)]);
    let (mut inner, gate) = gated(scene.dir.clone());
    let slot: Arc<Mutex<Option<Reported>>> = Arc::default();
    let seen = Arc::clone(&slot);
    let source: SourceFactory = Box::new(move |published, reported| {
        *seen.lock().unwrap() = Some(Arc::clone(&reported));
        let mut compile = inner(published, Arc::clone(&reported));
        Box::new(move |rate| {
            let built = compile(rate)?;
            *reported.lock().unwrap() = vec![PROBLEM.to_owned()];
            Ok(built)
        })
    });
    let bench = assembled(scene, first, (source, gate), limit);
    let reported = slot.lock().unwrap().take().unwrap();
    (bench, reported)
}

#[test]
fn a_batch_of_note_edits_on_more_tracks_than_the_engine_has_swap_slots_is_one_counted_whole_compile(
) {
    let (mut bench, clips) = synth_row("gap-five-tracks", 5);
    bench.play();
    bench.render(2_048);
    let before = bench.tally();
    let add = |clip: &ClipId| Command::AddNotes {
        clip: *clip,
        notes: vec![note(120, 480, 72)],
    };
    bench.edit(Command::Batch(clips.iter().map(add).collect()));
    bench.settle();
    let wanted = Tally {
        requests: 1,
        swaps: 1,
        fallbacks: 5,
        ..Tally::default()
    };
    assert_eq!(bench.tally().since(before), wanted);
    let at = bench.heard.len() / 2;
    bench.render(30_000);
    equals(&bench.heard, &bench.model(), at + SETTLED);
}

#[test]
fn a_table_build_keeps_the_problem_lines_of_the_last_whole_compile_and_lists_a_cut_once() {
    let (mut bench, reported) = reporting("gap-lines", 4);
    bench.play();
    bench.render(2_048);
    assert_eq!(*reported.lock().unwrap(), [PROBLEM]);
    bench.add_notes(&[note(960, 240, 64), note(1_440, 240, 67)]);
    bench.settle();
    bench.add_notes(&[note(1_920, 240, 71)]);
    bench.settle();
    let lines = reported.lock().unwrap().clone();
    let cut = |line: &&String| line.contains("holds too many notes");
    assert_eq!(lines.iter().filter(cut).count(), 1);
    assert!(lines.iter().any(|line| line == PROBLEM));
}
