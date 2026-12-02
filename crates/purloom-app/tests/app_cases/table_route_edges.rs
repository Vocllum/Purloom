use crate::playback_sim;
use crate::route_support;
use crate::table_support;

use playback_sim::MS;
use purloom_app::{BackendEvent, PlaybackPort};
use purloom_core::{Addr, Command};
use route_support::{key, structural, Dice, SETTLED};
use table_support::{equals, note, point, Bench, Tally};

fn heard_after(bench: &mut Bench, settle: usize) {
    bench.play();
    bench.render(settle + 40_000);
    equals(&bench.heard, &bench.model(), SETTLED.max(settle));
}

#[test]
fn an_edit_before_any_plan_is_installed_is_a_counted_fallback_and_is_heard_after_the_plan() {
    let mut bench = Bench::held("edge-early", 48_000, &[note(0, 480, 60)]);
    let before = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    let wanted = Tally {
        requests: 1,
        fallbacks: 1,
        ..Tally::default()
    };
    assert_eq!(bench.tally().since(before), wanted);
    bench.gate.open_wide();
    bench.pb.running();
    assert_eq!(bench.tally().since(before).tables, 0);
    heard_after(&mut bench, 0);
}

#[test]
#[should_panic(expected = "a failing assert")]
fn a_failing_assert_while_a_compile_waits_at_the_gate_unwinds_instead_of_hanging() {
    let _bench = Bench::held("edge-unwind", 48_000, &[note(0, 480, 60)]);
    panic!("a failing assert");
}

#[test]
fn an_edit_made_while_a_whole_compile_is_in_flight_rides_the_next_whole_compile() {
    let mut bench = Bench::stepped("edge-flight", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let before = bench.tally();
    bench.edit(structural());
    bench.gate.wait_started();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.pb.advance(60 * MS);
    bench.pb.live.poll();
    bench.gate.open_wide();
    bench.pb.idle();
    let got = bench.tally().since(before);
    assert_eq!((got.tables, got.fallbacks, got.requests), (0, 1, 2));
    bench.render(8_192);
    bench.render(30_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn an_edit_made_while_a_whole_compile_is_requested_but_not_started_makes_no_table() {
    let mut bench = Bench::new("edge-pending", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let before = bench.tally();
    bench.edit(structural());
    bench.pb.idle();
    bench.edit(structural());
    bench.add_notes(&[note(960, 480, 64)]);
    let got = bench.tally().since(before);
    assert_eq!((got.tables, got.fallbacks, got.edits), (0, 1, 0));
    bench.settle();
    bench.render(40_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn a_faulted_pump_makes_a_counted_fallback_and_one_compile_but_no_retry_storm() {
    let mut bench = Bench::stepped("edge-fault", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    bench.pb.sim.render_wrong_sample_type();
    bench.pb.live.poll();
    let before = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.gate.wait_started();
    bench.gate.open();
    bench.pb.idle();
    for _ in 0..50 {
        bench.pb.advance(100 * MS);
        bench.pb.live.poll();
        assert!(!bench.pb.status().compiling);
    }
    let got = bench.tally().since(before);
    assert_eq!((got.tables, got.fallbacks, got.requests), (0, 1, 1));
    assert_eq!(bench.gate.starts(), 0);
}

#[test]
fn a_command_queue_that_is_full_refuses_the_table_and_the_next_plan_carries_the_edit() {
    let mut bench = Bench::stepped("edge-full", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    bench.fill_the_queue();
    let before = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.until_refused();
    let got = bench.tally().since(before);
    assert_eq!(
        (got.tables, got.events, got.refused, got.swaps),
        (1, 0, 1, 0)
    );
    assert!(bench.pb.status().compiling);
    assert!(bench.pb.notices.is_empty());
    bench.render(512);
    bench.pb.live.poll();
    bench.gate.wait_started();
    bench.gate.open();
    bench.pb.idle();
    assert_eq!(bench.tally().since(before).swaps, 1);
    let at = bench.heard.len() / 2;
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), at + SETTLED);
}

#[test]
fn a_notes_edit_made_while_a_refused_swap_waits_is_a_counted_fallback_and_no_table() {
    let mut bench = Bench::new("edge-refused-wait", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    bench.fill_the_queue();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.until_refused();
    let before = bench.tally();
    bench.add_notes(&[note(1_440, 480, 67)]);
    let got = bench.tally().since(before);
    assert_eq!((got.edits, got.fallbacks, got.tables), (0, 1, 0));
    bench.render(512);
    for _ in 0..200_000 {
        bench.pb.live.poll();
        if !bench.pb.status().compiling {
            break;
        }
        bench.render(64);
        std::thread::yield_now();
    }
    let at = bench.heard.len() / 2;
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), at + SETTLED);
}

#[test]
fn a_lane_without_a_live_slot_and_the_first_bus_lane_fall_back_and_are_counted() {
    let mut bench = Bench::new("edge-lanes", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let voices = Addr {
        device: bench.node(1),
        key: key("voices"),
    };
    let first_gain = purloom_core::Target::Gain(bench.track);
    for (target, points) in [
        (purloom_core::Target::Param(voices), vec![point(0, 0.5)]),
        (first_gain, vec![point(0, 1.0), point(480, 0.5)]),
    ] {
        let before = bench.tally();
        bench.edit(Command::AddLane { target, points });
        let got = bench.tally().since(before);
        assert_eq!((got.requests, got.fallbacks, got.tables), (1, 1, 0));
        bench.settle();
        bench.pb.advance(60 * MS);
    }
    bench.render(30_000);
    equals(&bench.heard, &bench.model(), 8_192);
}

#[test]
fn the_edits_after_the_first_in_a_throttle_window_go_in_one_more_table_and_end_at_the_model() {
    let mut bench = Bench::new("edge-burst", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let start = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.add_notes(&[note(1_440, 480, 67)]);
    bench.remove_notes(&[1]);
    bench.settle();
    let got = bench.tally().since(start);
    assert_eq!(
        (got.tables, got.events, got.edits, got.fallbacks),
        (2, 2, 3, 0)
    );
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn an_edit_then_undo_then_redo_each_routed_end_at_the_model() {
    let mut bench = Bench::new("edge-undo", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let start = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.settle();
    assert!(!bench.undo().notes.is_empty());
    bench.settle();
    assert!(!bench.redo().notes.is_empty());
    bench.settle();
    let got = bench.tally().since(start);
    assert_eq!(
        (got.tables, got.events, got.edits, got.requests),
        (3, 3, 3, 0)
    );
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn a_table_requested_before_a_whole_compile_is_dropped_and_the_compile_carries_the_edit() {
    let mut bench = Bench::new("edge-drop", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let before = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.add_notes(&[note(1_440, 480, 67)]);
    bench.edit(structural());
    bench.settle();
    let got = bench.tally().since(before);
    assert_eq!(
        (got.tables, got.events, got.dropped, got.swaps),
        (1, 0, 2, 1)
    );
    let at = bench.heard.len() / 2;
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), at + SETTLED);
}

#[test]
fn the_banks_of_a_replaced_plan_stay_while_a_plan_and_a_table_are_in_flight_and_go_when_both_land()
{
    let mut bench = Bench::stepped("edge-window", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let running = bench.held_by(0);
    bench.edit(structural());
    bench.gate.wait_started();
    bench.gate.open();
    bench.pb.idle();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.pb.idle();
    let got = bench.tally();
    assert_eq!((got.swaps, got.events), (1, 1));
    bench.pb.live.poll();
    assert_eq!((bench.held_by(0), bench.held_by(1)), (running, running));
    bench.render(512);
    bench.pb.live.poll();
    assert_eq!((bench.held_by(0), bench.held_by(1)), (1, running));
}

#[test]
fn the_banks_survive_a_refused_table_and_the_retry_plan_replaces_them_once() {
    let mut bench = Bench::stepped("edge-window-full", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let running = bench.held_by(0);
    bench.fill_the_queue();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.until_refused();
    assert_eq!(bench.held_by(0), running);
    bench.render(512);
    bench.pb.live.poll();
    bench.gate.wait_started();
    bench.gate.open();
    bench.pb.idle();
    assert_eq!(bench.held_by(0), running);
    bench.render(512);
    bench.pb.live.poll();
    assert_eq!((bench.held_by(0), bench.held_by(1)), (1, running));
}

#[test]
fn a_table_over_the_event_limit_keeps_the_earliest_notes_and_reports_it_once() {
    let mut bench = Bench::limited("edge-limit", 48_000, &[note(0, 480, 60)], 4);
    let kept = Bench::new("edge-kept", 48_000, &[note(0, 480, 60), note(960, 240, 64)]);
    bench.play();
    bench.render(2_048);
    bench.add_notes(&[note(960, 240, 64), note(1_440, 240, 67)]);
    bench.add_notes(&[note(1_920, 240, 71)]);
    bench.settle();
    bench.add_notes(&[note(2_400, 240, 72)]);
    bench.settle();
    bench.render(60_000);
    equals(&bench.heard, &kept.model(), SETTLED);
    let cut = |line: &&String| line.contains("holds too many notes");
    assert_eq!(bench.pb.notices.iter().filter(cut).count(), 1);
    assert!(bench
        .pb
        .notices
        .iter()
        .filter(cut)
        .all(|line| line.contains("Synth")));
}

fn discarded_table_is_quiet(name: &str, rate: Option<u32>) {
    let mut bench = Bench::held_with(name, 48_000, &[note(0, 480, 60)], 4);
    bench.gate.open();
    bench.pb.running();
    bench.gate.forget_started();
    bench.add_notes(&[note(960, 240, 64), note(1_440, 240, 67)]);
    assert_eq!(bench.tally().tables, 1);
    let notices: &[&str] = if let Some(rate) = rate {
        bench.pb.sim.set_rate(rate);
        bench.pb.sim.emit(BackendEvent::Rerouted);
        bench.pb.live.poll();
        &["the device sample rate changed; reopening"]
    } else {
        bench.edit(structural());
        &[]
    };
    bench.gate.wait_started();
    bench.pb.live.poll();
    let got = bench.tally();
    assert_eq!((got.dropped, got.events), (1, 0));
    assert_eq!(bench.pb.notices, notices);
    bench.gate.open();
    assert_eq!(bench.pb.running().rate, Some(rate.unwrap_or(48_000)));
}

#[test]
fn a_discarded_table_from_an_old_generation_does_not_report_its_cut() {
    discarded_table_is_quiet("edge-stale-generation", None);
}

#[test]
fn a_discarded_table_from_an_old_rate_does_not_report_its_cut() {
    discarded_table_is_quiet("edge-stale-rate", Some(44_100));
}

#[test]
fn a_refused_event_table_does_not_report_its_cut() {
    let mut bench = Bench::limited("edge-refused-cut", 48_000, &[note(0, 480, 60)], 4);
    bench.fill_the_queue();
    bench.add_notes(&[note(960, 240, 64), note(1_440, 240, 67)]);
    bench.until_refused();
    let counters = bench.stats().counters;
    assert_eq!((counters.table_requests, counters.event_swaps), (1, 0));
    assert!(bench.pb.status().compiling);
    assert!(bench.pb.notices.is_empty(), "{:?}", bench.pb.notices);
    bench.render(512);
    bench.pb.idle();
    assert_eq!(bench.stats().counters.swaps, 1);
    assert!(bench.pb.notices.is_empty(), "{:?}", bench.pb.notices);
}

#[test]
fn a_removed_note_clip_is_a_table_edit_and_a_notes_edit_on_a_bus_without_a_graph_falls_back() {
    let mut bench = Bench::new("edge-graphless", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let before = bench.tally();
    bench.edit(Command::RemoveNoteClip { id: bench.clip });
    bench.settle();
    let got = bench.tally().since(before);
    assert_eq!(
        (got.tables, got.events, got.requests, got.fallbacks),
        (1, 1, 0, 0)
    );
    let at = bench.heard.len() / 2;
    bench.render(24_000);
    assert!(!table_support::silent(&bench.heard, at - 512));
    assert!(table_support::silent(&bench.heard, at + 14_400));
    bench.undo();
    bench.settle();
    assert_eq!(bench.tally().since(before).requests, 0);
    let track = purloom_core::TrackId(bench.scene.project.next_id());
    bench.edit(Command::AddTrack {
        name: "Bare".to_owned(),
    });
    bench.settle();
    let clip = purloom_core::ClipId(bench.scene.project.next_id());
    bench.edit(Command::AddNoteClip {
        track,
        start: purloom_core::Tick(0),
        length: purloom_core::Tick(960),
    });
    bench.settle();
    let before = bench.tally();
    let notes = vec![note(480, 240, 60)];
    bench.edit(Command::AddNotes { clip, notes });
    let got = bench.tally().since(before);
    assert_eq!((got.requests, got.fallbacks, got.tables), (1, 1, 0));
}

fn hostile(dice: &mut Dice, ids: &[u64]) -> purloom_core::ChangeSet {
    use purloom_core::{ChangeSet, ClipId, DeviceId, LaneId, Target, TrackId};
    let pick = |dice: &mut Dice| ids[dice.below(ids.len())];
    let target = |id: u64, kind: usize| match kind {
        0 => Target::Gain(TrackId(id)),
        1 => Target::Pan(TrackId(id)),
        _ => Target::Param(Addr {
            device: DeviceId(id),
            key: key(["cutoff", "voices", "nothing"][kind - 2]),
        }),
    };
    let (notes, lanes, tracks) = (dice.below(4), dice.below(4), dice.below(2));
    let params = dice.below(3);
    ChangeSet {
        notes: (0..notes).map(|_| ClipId(pick(dice))).collect(),
        lanes: (0..lanes).map(|_| LaneId(pick(dice))).collect(),
        tracks: (0..tracks).map(|_| TrackId(pick(dice))).collect(),
        params: (0..params)
            .map(|_| (target(pick(dice), dice.below(5)), f64::NAN))
            .collect(),
        global: dice.below(25) == 0,
        ..ChangeSet::default()
    }
}

#[test]
fn hostile_change_sets_never_panic_and_each_entry_is_counted_exactly_once() {
    let mut bench = Bench::new(
        "edge-hostile",
        48_000,
        &[note(0, 480, 60), note(960, 240, 64)],
    );
    let (target, points) = (bench.param("cutoff"), [point(0, 0.3), point(960, 0.8)]);
    let lane = bench.add_lane(target, &points);
    bench.pb.advance(60 * MS);
    bench.pb.idle();
    let ids = [
        bench.clip.0,
        lane.0,
        bench.track.0,
        bench.suite.0,
        0,
        1,
        u64::MAX,
        999_999,
    ];
    bench.play();
    bench.render(2_048);
    let mut dice = Dice(0xBAD_5EED);
    for _ in 0..300 {
        let set = hostile(&mut dice, &ids);
        let before = bench.stats();
        bench.report(&set);
        let after = bench.stats();
        let tabled = (after.table_edits + after.table_fallbacks)
            - (before.table_edits + before.table_fallbacks);
        assert_eq!(tabled, (set.notes.len() + set.lanes.len()) as u64);
        let routed =
            |stats: purloom_app::LiveStats| stats.bank_writes + stats.bus_targets + stats.escalated;
        assert_eq!(routed(after) - routed(before), set.params.len() as u64);
        match dice.below(4) {
            0 => bench.pb.advance(dice.below(70) as u64 * MS),
            1 => bench.render(1 + dice.below(64)),
            2 => bench.pb.live.poll(),
            _ => {}
        }
    }
    bench.settle();
    let before = bench.tally();
    for _ in 0..200 {
        let mut set = hostile(&mut dice, &ids);
        set.tracks.clear();
        set.params.clear();
        set.global = false;
        let known = dice.below(10) < 7;
        let keep = |id: u64| !known || id == bench.clip.0 || id == lane.0;
        set.notes.retain(|clip| keep(clip.0));
        set.lanes.retain(|id| keep(id.0));
        bench.report(&set);
        bench.settle();
    }
    let got = bench.tally().since(before);
    assert!(got.edits > 0 && got.fallbacks > 0 && got.events + got.lanes > 0);
    bench.render(30_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn a_pending_table_is_discarded_by_a_structural_edit_that_waits_for_its_own_window() {
    let mut bench = Bench::new("edge-discard", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    bench.edit(structural());
    bench.pb.idle();
    let before = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.pb.idle();
    bench.add_notes(&[note(1_440, 480, 67)]);
    bench.edit(structural());
    bench.settle();
    let got = bench.tally().since(before);
    assert_eq!(
        (got.tables, got.events, got.dropped, got.swaps),
        (1, 1, 1, 1)
    );
    let at = bench.heard.len() / 2;
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), at + SETTLED);
}

#[test]
fn a_table_that_waits_for_its_window_is_dropped_when_a_fallback_asks_for_a_whole_compile() {
    let mut bench = Bench::new("edge-fallback-drop", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let before = bench.tally();
    bench.add_notes(&[note(960, 480, 64)]);
    bench.add_notes(&[note(1_440, 480, 67)]);
    let voices = Addr {
        device: bench.node(1),
        key: key("voices"),
    };
    let target = purloom_core::Target::Param(voices);
    let points = vec![point(0, 0.5)];
    bench.edit(Command::AddLane { target, points });
    let got = bench.tally().since(before);
    assert_eq!(
        (
            got.tables,
            got.edits,
            got.fallbacks,
            got.requests,
            got.dropped
        ),
        (1, 2, 1, 1, 1)
    );
    bench.settle();
    let at = bench.heard.len() / 2;
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), at + SETTLED);
}

#[test]
fn without_a_session_every_notes_and_lanes_entry_is_a_counted_fallback_and_a_request() {
    let mut scene = playback_sim::Scene::new("edge-unrouted");
    let (track, _) = scene.audible("tone", route_support::RATE);
    let clock = std::sync::Arc::new(purloom_engine::ManualClock::new(0));
    let backend = Box::new(|| Err("no device".to_owned()));
    let config = purloom_app::LiveConfig::new(backend, clock.clone(), scene.dir.clone());
    let mut live = purloom_app::LivePlayback::start(config, &scene.project);
    let mut history = purloom_core::History::new();
    let clip = purloom_core::ClipId(scene.project.next_id());
    let commands = [
        Command::AddNoteClip {
            track,
            start: purloom_core::Tick(0),
            length: purloom_core::Tick(960),
        },
        Command::AddLane {
            target: purloom_core::Target::Gain(track),
            points: vec![point(0, 1.0)],
        },
        Command::AddNotes {
            clip,
            notes: vec![note(0, 100, 60)],
        },
    ];
    for (index, command) in commands.into_iter().enumerate() {
        clock.advance(60 * MS);
        let changes = history.do_changes(&mut scene.project, command).unwrap();
        live.project_changed(&scene.project, &changes);
        let stats = live.stats();
        assert_eq!(
            (stats.table_edits, stats.table_fallbacks),
            (0, index as u64 + 1)
        );
        assert_eq!((stats.requests, stats.escalated), (index as u64 + 1, 0));
    }
}
