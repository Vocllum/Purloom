use crate::playback_sim;
use crate::route_support;

use playback_sim::{SimPlayback, MS, SECOND};
use purloom_app::{stored_value, BackendEvent, LiveStats, PlaybackPort, PlaybackState};
use purloom_core::{
    Addr, ChangeSet, ClipId, Command, DeviceId, History, LaneId, LanePoint, LoopRange, Shape,
    Target, Tick, TrackId, TrackMix,
};
use route_support::{
    add_gain, bits, counts, differs, equals, fixture, key, mix_of, offline, routed, set_exposed,
    set_level, structural, suite_fixture, Dice, Fixture, Rig, LEVELS, RATE, SETTLED,
};

#[test]
fn a_parameter_edit_is_heard_like_a_fresh_compile_without_a_request_or_a_swap() {
    let mut rig = Rig::new("route-param", false);
    rig.play();
    rig.render(2_048);
    let (stale, before) = (rig.model(), rig.stats());
    let changes = rig.edit(set_level(rig.device, LEVELS[1]));
    assert_eq!(changes.params.len(), 1);
    let after = rig.stats();
    assert_eq!(counts(after), (0, 1, 0, 0));
    rig.render(4_096);
    rig.pb.live.poll();
    let fresh = rig.model();
    let from = 2_048 + SETTLED;
    rig.equals(&fresh, from);
    rig.differs(&stale, from);
    assert_eq!(rig.stats().counters.swaps, before.counters.swaps);
    assert_eq!(rig.stats().requests, 0);
    assert!(!rig.pb.status().compiling);
}

#[test]
fn gain_and_pan_edits_reach_the_bus_through_the_engine_without_a_request_or_a_swap() {
    let mixes = [(0.5, 0.0), (1.0, -0.6), (1.5, 0.75)];
    for (gain, pan) in mixes {
        let mut rig = Rig::new("route-mix", false);
        rig.play();
        rig.render(2_048);
        let (stale, before) = (rig.model(), rig.stats());
        let mix = TrackMix {
            gain,
            pan,
            ..mix_of(&rig)
        };
        let changes = rig.edit(Command::SetTrackMix { id: rig.track, mix });
        let wanted = usize::from(gain != 1.0) + usize::from(pan != 0.0);
        assert_eq!(changes.params.len(), wanted);
        assert_eq!(counts(rig.stats()), (0, 0, wanted as u64, 0));
        rig.render(4_096);
        rig.pb.live.poll();
        let from = 2_048 + SETTLED;
        rig.equals(&rig.model(), from);
        rig.differs(&stale, from);
        assert_eq!(rig.stats().counters.swaps, before.counters.swaps);
    }
}

#[test]
fn a_batch_of_a_parameter_a_gain_and_a_pan_is_routed_entry_by_entry() {
    let mut rig = Rig::new("route-batch", false);
    rig.play();
    rig.render(2_048);
    let mix = TrackMix {
        gain: 0.25,
        pan: 0.5,
        ..mix_of(&rig)
    };
    let batch = Command::Batch(vec![
        set_level(rig.device, LEVELS[2]),
        Command::SetTrackMix { id: rig.track, mix },
    ]);
    let changes = rig.edit(batch);
    assert_eq!(changes.params.len(), 3);
    assert_eq!(counts(rig.stats()), (0, 1, 2, 0));
    rig.render(4_096);
    rig.equals(&rig.model(), 2_048 + SETTLED);
}

#[test]
fn every_other_class_still_makes_exactly_one_throttled_request_and_one_swap() {
    let mut rig = Rig::new("route-classes", false);
    let mix = mix_of(&rig);
    let point = LanePoint {
        tick: Tick(0),
        value: 1.0,
        shape: Shape::Linear,
    };
    let cases = [
        ("global", {
            let mix = TrackMix { mute: true, ..mix };
            Command::SetTrackMix { id: rig.track, mix }
        }),
        ("tracks", {
            let (id, enabled) = (rig.device, false);
            Command::SetDeviceEnabled { id, enabled }
        }),
        ("lanes", {
            let (target, points) = (Target::Gain(rig.track), vec![point]);
            Command::AddLane { target, points }
        }),
    ];
    for (label, command) in cases {
        rig.pb.advance(60 * MS);
        let before = rig.stats();
        let changes = rig.edit(command);
        assert!(!changes.is_empty(), "{label}");
        rig.settle();
        let after = rig.stats();
        assert_eq!(after.requests, before.requests + 1, "{label}");
        assert_eq!(after.counters.swaps, before.counters.swaps + 1, "{label}");
        assert_eq!(routed(after), routed(before), "{label}");
    }
}

#[test]
fn presentation_and_transport_edits_make_no_request_at_all() {
    let mut rig = Rig::new("route-quiet", false);
    rig.pb.advance(60 * MS);
    let before = rig.stats();
    let name = "Renamed".to_owned();
    let renamed = rig.edit(Command::RenameTrack {
        id: rig.track,
        name,
    });
    assert!(renamed.presentation && renamed.params.is_empty() && !renamed.global);
    let range = LoopRange {
        start: Tick(0),
        end: Tick(960),
    };
    let looped = rig.edit(Command::SetLoopRange(Some(range)));
    assert!(looped.transport && !looped.global);
    rig.pb.advance(200 * MS);
    rig.pb.live.poll();
    assert!(!rig.pb.status().compiling);
    assert_eq!(rig.stats(), before);
}

#[test]
fn an_edit_before_any_plan_is_installed_escalates_and_is_still_heard() {
    let mut rig = Rig::start("route-early");
    rig.edit(set_level(rig.device, LEVELS[1]));
    assert_eq!(counts(rig.stats()), (1, 0, 0, 1));
    rig.gate.open_wide();
    rig.pb.running();
    rig.settle();
    rig.play();
    rig.render(4_096);
    rig.equals(&rig.model(), SETTLED);
}

fn in_flight(name: &str) -> Rig {
    let mut rig = Rig::new(name, true);
    rig.play();
    rig.render(2_048);
    rig.edit(structural());
    rig.gate.wait_started();
    rig
}

#[test]
fn an_edit_made_while_a_compile_is_in_flight_is_audible_after_the_swap() {
    let mut rig = Rig::new("route-flight", true);
    rig.play();
    rig.render(2_048);
    let stale = rig.model();
    rig.edit(structural());
    rig.gate.wait_started();
    rig.edit(set_level(rig.device, LEVELS[1]));
    assert_eq!(counts(rig.stats()), (1, 1, 0, 0));
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 1);
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&stale, from);
}

#[test]
fn an_edit_between_the_accept_and_the_swap_reaches_the_new_plan() {
    let mut rig = in_flight("route-window");
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 1);
    let accepted = rig.model();
    rig.edit(set_level(rig.device, LEVELS[2]));
    assert_eq!(rig.stats().bank_writes, 1);
    let written = (LEVELS[2] as f32).to_bits();
    assert_eq!((rig.level_bits(0), rig.level_bits(1)), (written, written));
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&accepted, from);
}

#[test]
fn two_edits_in_a_burst_keep_the_last() {
    let mut rig = in_flight("route-burst");
    rig.edit(set_level(rig.device, LEVELS[1]));
    let middle = rig.model();
    rig.edit(set_level(rig.device, LEVELS[2]));
    assert_eq!(counts(rig.stats()), (1, 2, 0, 0));
    rig.gate.open();
    rig.pb.idle();
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&middle, from);
}

#[test]
fn a_set_that_disagrees_with_the_model_cannot_move_a_bank_or_a_bus() {
    let mut rig = Rig::new("route-model", false);
    rig.play();
    rig.render(2_048);
    let device = Addr {
        device: rig.device,
        key: key("gain_db"),
    };
    let lies = ChangeSet {
        params: vec![
            (Target::Param(device), 0.0),
            (Target::Gain(rig.track), 3.0),
            (Target::Pan(rig.track), -1.0),
        ],
        ..ChangeSet::default()
    };
    rig.pb.live.project_changed(&rig.scene.project, &lies);
    assert_eq!(counts(rig.stats()), (0, 1, 2, 0));
    rig.render(4_096);
    rig.equals(&rig.model(), 2_048 + SETTLED);
}

#[test]
fn a_gain_edited_during_a_compile_is_not_lost_either() {
    let mut rig = in_flight("route-flight-mix");
    let stale = rig.model();
    let mix = TrackMix {
        gain: 0.4,
        pan: -0.5,
        ..mix_of(&rig)
    };
    rig.edit(Command::SetTrackMix { id: rig.track, mix });
    assert_eq!(counts(rig.stats()), (1, 0, 2, 0));
    rig.gate.open();
    rig.pb.idle();
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&stale, from);
}

#[test]
fn the_replaced_banks_are_released_once_the_old_plan_is_retired() {
    let mut rig = in_flight("route-retire");
    let running = rig.held(0);
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.held(0), running);
    rig.render(512);
    rig.pb.live.poll();
    assert_eq!((rig.held(0), rig.held(1)), (1, running));
}

#[test]
fn two_swaps_in_flight_release_their_banks_once_both_are_collected() {
    let mut rig = in_flight("route-retire-two");
    let running = rig.held(0);
    rig.gate.open();
    rig.pb.idle();
    rig.pb.advance(60 * MS);
    rig.edit(structural());
    rig.gate.open();
    rig.pb.idle();
    assert_eq!(rig.stats().counters.swaps, 2);
    assert_eq!((rig.held(0), rig.held(1)), (running, running));
    rig.render(512);
    rig.pb.live.poll();
    assert_eq!(
        (rig.held(0), rig.held(1), rig.held(2)),
        (1, running, running)
    );
    rig.render(512);
    rig.pb.live.poll();
    assert_eq!((rig.held(0), rig.held(1), rig.held(2)), (1, 1, running));
}

#[test]
fn an_edit_of_a_parameter_the_installed_plan_lacks_escalates_and_the_later_plan_has_it() {
    let mut rig = in_flight("route-lacks");
    let added = DeviceId(rig.scene.project.next_id());
    let track = rig.track;
    rig.edit(add_gain(track, 1, LEVELS[0]));
    let changes = rig.edit(set_level(added, LEVELS[1]));
    assert_eq!(changes.params.len(), 1);
    assert_eq!(counts(rig.stats()), (1, 0, 0, 1));
    rig.gate.open();
    rig.until_swaps(1);
    rig.pb.advance(60 * MS);
    rig.gate.open();
    rig.settle();
    assert_eq!(rig.stats().requests, 2);
    rig.render(4_096);
    rig.equals(&rig.model(), rig.frame() - 4_096 + SETTLED);
}

#[test]
fn a_200_step_drag_makes_no_compile_ends_at_the_final_value_and_is_one_undo_step() {
    let mut rig = Rig::new("route-drag", false);
    rig.play();
    rig.render(2_048);
    let (start, original) = (rig.stats(), rig.model());
    rig.history.begin_group().unwrap();
    for step in 0..199_u32 {
        rig.edit(set_level(rig.device, 0.5 + 0.4 * f64::from(step) / 198.0));
        if step % 20 == 0 {
            rig.render(256);
        }
    }
    rig.history.end_group().unwrap();
    let stats = rig.stats();
    assert_eq!((stats.requests, stats.escalated), (start.requests, 0));
    assert_eq!(stats.bank_writes, start.bank_writes + 199);
    assert_eq!(rig.history.undo_len(), 1);
    let (drawn, at) = (rig.model(), rig.frame());
    rig.render(4_096);
    rig.pb.live.poll();
    rig.equals(&drawn, at + SETTLED);
    rig.differs(&original, at + SETTLED);
    let project = &mut rig.scene.project;
    let undone = rig.history.undo_changes(project).unwrap().unwrap();
    assert_eq!(undone.params.len(), 1);
    rig.pb.live.project_changed(&rig.scene.project, &undone);
    assert_eq!(rig.history.undo_len(), 0);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&original, at + SETTLED);
    let project = &mut rig.scene.project;
    let redone = rig.history.redo_changes(project).unwrap().unwrap();
    rig.pb.live.project_changed(&rig.scene.project, &redone);
    let at = rig.frame();
    rig.render(4_096);
    rig.equals(&drawn, at + SETTLED);
    assert_eq!(rig.stats().requests, start.requests);
}

fn hostile(dice: &mut Dice, rig: &Rig) -> ChangeSet {
    const VALUES: [f64; 8] = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -1.0,
        2.0,
        0.5,
        f64::MAX,
        1e-300,
    ];
    const KEYS: [&str; 4] = ["gain_db", "gain-db", "freq", "q"];
    let ids = [rig.track.0, rig.device.0, 0, 1, 7, 999_983, u64::MAX];
    let mut changes = ChangeSet::default();
    for _ in 0..dice.below(9) {
        let id = ids[dice.below(ids.len())];
        let target = match dice.below(3) {
            0 => Target::Param(Addr {
                device: DeviceId(id),
                key: key(KEYS[dice.below(KEYS.len())]),
            }),
            1 => Target::Gain(TrackId(id)),
            _ => Target::Pan(TrackId(id)),
        };
        changes
            .params
            .push((target, VALUES[dice.below(VALUES.len())]));
    }
    changes.global = dice.below(12) == 0;
    changes.transport = dice.below(6) == 0;
    changes.presentation = dice.below(6) == 0;
    if dice.below(10) == 0 {
        changes.tracks.insert(TrackId(ids[dice.below(ids.len())]));
    }
    if dice.below(10) == 0 {
        changes.notes.insert(ClipId(ids[dice.below(ids.len())]));
    }
    if dice.below(10) == 0 {
        changes.lanes.insert(LaneId(ids[dice.below(ids.len())]));
    }
    changes.created = (0..dice.below(4)).map(|_| dice.next()).collect();
    changes
}

fn handled(before: LiveStats, after: LiveStats) -> (u64, u64, u64) {
    let (was, now) = (routed(before), routed(after));
    (now.0 - was.0, now.1 - was.1, now.2 - was.2)
}

fn expected(changes: &ChangeSet, rig: &Rig) -> (u64, u64, u64) {
    let mut sums = (0, 0, 0);
    for (target, _) in &changes.params {
        match target {
            Target::Param(addr) if addr.device == rig.device && addr.key == key("gain_db") => {
                sums.0 += 1;
            }
            Target::Gain(id) | Target::Pan(id) if *id == rig.track => sums.1 += 1,
            _ => sums.2 += 1,
        }
    }
    sums
}

#[test]
fn hostile_changesets_never_panic_and_every_entry_is_applied_or_escalated() {
    for seed in [1_u64, 7, 42, 2_024] {
        let mut rig = Rig::new("route-hostile", false);
        let mut dice = Dice(seed);
        for round in 0..150 {
            let changes = hostile(&mut dice, &rig);
            let before = rig.stats();
            rig.pb.live.project_changed(&rig.scene.project, &changes);
            let handled = handled(before, rig.stats());
            assert_eq!(
                handled,
                expected(&changes, &rig),
                "seed {seed} round {round}"
            );
            rig.render(64);
            if round % 10 == 0 {
                rig.pb.advance(60 * MS);
                rig.pb.live.poll();
            }
        }
        let device = |id| {
            Target::Param(Addr {
                device: DeviceId(id),
                key: key("gain_db"),
            })
        };
        let huge = ChangeSet {
            params: (0..20_000).map(|id| (device(id % 9), f64::NAN)).collect(),
            ..ChangeSet::default()
        };
        let before = rig.stats();
        rig.pb.live.project_changed(&rig.scene.project, &huge);
        assert_eq!(handled(before, rig.stats()), expected(&huge, &rig));
        rig.settle();
        rig.play();
        rig.render(4_096);
        rig.equals(&rig.model(), SETTLED);
        assert!(rig
            .pb
            .notices
            .iter()
            .all(|notice| !notice.contains("panick")));
    }
}

#[test]
fn the_stored_value_of_an_exposed_key_is_the_value_of_the_leaf_that_resolve_names() {
    let Fixture {
        mut scene,
        track,
        device: suite,
    } = suite_fixture("route-resolve");
    let mut history = History::new();
    let leaf = scene.project.tracks()[0].devices[0]
        .inner
        .as_ref()
        .unwrap()
        .nodes[0]
        .id;
    let exposed = Addr {
        device: suite,
        key: key("level"),
    };
    let direct = Addr {
        device: leaf,
        key: key("gain_db"),
    };
    assert_eq!(scene.project.resolve(&exposed), Some(direct.clone()));
    let changes = history
        .do_changes(&mut scene.project, set_exposed(suite, 0.3))
        .unwrap();
    assert_eq!(changes.params, [(Target::Param(direct.clone()), 0.3)]);
    for addr in [exposed, direct.clone()] {
        assert_eq!(
            stored_value(&scene.project, &Target::Param(addr)),
            Some(0.3)
        );
    }
    let ghost = Addr {
        device: DeviceId(u64::MAX),
        key: key("level"),
    };
    let unknown = Addr {
        device: leaf,
        key: key("nope"),
    };
    for addr in [ghost, unknown] {
        assert_eq!(stored_value(&scene.project, &Target::Param(addr)), None);
    }
    let mix = scene.project.tracks()[0].mix;
    let gain = stored_value(&scene.project, &Target::Gain(track));
    assert_eq!(gain, Some(f64::from(mix.gain)));
    assert_eq!(
        stored_value(&scene.project, &Target::Pan(track)),
        Some(f64::from(mix.pan))
    );
    assert_eq!(
        stored_value(&scene.project, &Target::Gain(TrackId(u64::MAX))),
        None
    );
}

#[test]
fn an_exposed_key_edit_is_routed_to_the_leaf_slot_and_heard() {
    let mut rig = Rig::ready(Rig::from(suite_fixture("route-suite")), false);
    rig.play();
    rig.render(2_048);
    let stale = rig.model();
    rig.edit(set_exposed(rig.device, LEVELS[1]));
    assert_eq!(counts(rig.stats()), (0, 1, 0, 0));
    rig.render(4_096);
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&stale, from);
}

#[test]
fn live_param_and_mix_drags_trigger_zero_project_snapshot_clones() {
    let mut rig = Rig::new("route-zero-snapshot", false);
    rig.play();
    rig.render(2_048);
    let (publishes_before, stats_before, stale) =
        (rig.pb.live.publish_count(), rig.stats(), rig.model());
    assert!(!rig.pb.live.published_dirty());
    rig.history.begin_group().unwrap();
    for step in 0..100_u32 {
        let value = 0.25 + 0.65 * f64::from(step) / 99.0;
        rig.edit(set_level(rig.device, value));
        if step % 25 == 0 {
            let k = f32::from((step / 25) as u8) / 3.0;
            let mix = TrackMix {
                gain: 0.5 + 0.4 * k,
                pan: -0.25 + 0.5 * k,
                ..mix_of(&rig)
            };
            rig.edit(Command::SetTrackMix { id: rig.track, mix });
        }
    }
    rig.history.end_group().unwrap();
    assert_eq!(
        rig.pb.live.publish_count(),
        publishes_before,
        "100 consecutive live param/mix drags must trigger 0 Project snapshot clones"
    );
    assert!(rig.pb.live.published_dirty());
    let stats_after = rig.stats();
    assert_eq!(stats_after.requests, stats_before.requests);
    assert_eq!(stats_after.counters.swaps, stats_before.counters.swaps);
    assert_eq!(stats_after.bank_writes, stats_before.bank_writes + 100);
    assert_eq!(stats_after.bus_targets, stats_before.bus_targets + 8);
    rig.render(4_096);
    rig.pb.live.poll();
    let from = 2_048 + SETTLED;
    rig.equals(&rig.model(), from);
    rig.differs(&stale, from);

    rig.pb.advance(60 * MS);
    rig.edit(structural());
    assert_eq!(rig.pb.live.publish_count(), publishes_before + 1);
    assert!(!rig.pb.live.published_dirty());
    rig.settle();
    rig.render(4_096);
    let after_swap = rig.frame() - 4_096 + SETTLED;
    rig.equals(&rig.model(), after_swap);
}

#[test]
fn pending_live_drags_survive_recompiles_and_faulted_drags_fallback_to_snapshot() {
    let Fixture {
        mut scene,
        track,
        device,
    } = fixture("route-pending-live");
    let initial = offline(&scene.project, &scene.dir);
    let mut pb = SimPlayback::new(RATE, &scene);
    pb.running();
    let mut history = History::new();
    let publishes_before = pb.live.publish_count();
    assert!(!pb.live.published_dirty());

    history.begin_group().unwrap();
    for step in 0..100_u32 {
        let value = 0.25 + 0.65 * f64::from(step) / 99.0;
        let changes = history
            .do_changes(&mut scene.project, set_level(device, value))
            .unwrap();
        pb.live.project_changed(&scene.project, &changes);
        if step % 25 == 0 {
            let k = f32::from((step / 25) as u8) / 3.0;
            let mix = TrackMix {
                gain: 0.5 + 0.4 * k,
                pan: -0.25 + 0.5 * k,
                ..scene.project.tracks()[0].mix
            };
            let changes = history
                .do_changes(&mut scene.project, Command::SetTrackMix { id: track, mix })
                .unwrap();
            pb.live.project_changed(&scene.project, &changes);
        }
    }
    history.end_group().unwrap();

    assert_eq!(pb.live.publish_count(), publishes_before);
    assert!(pb.live.published_dirty());
    let expected = offline(&scene.project, &scene.dir);

    let assert_matches_expected = |pb: &mut SimPlayback, expected: &[u32]| {
        pb.live.stop();
        pb.live.play_from(Tick(0));
        let heard = bits(&pb.render(4_096));
        equals(&heard, expected, SETTLED);
        differs(&heard, &initial, SETTLED);
    };

    pb.live.set_dag_workers(2);
    pb.running();
    assert_eq!(pb.live.publish_count(), publishes_before);
    assert!(pb.live.published_dirty());
    assert_matches_expected(&mut pb, &expected);

    pb.sim.emit(BackendEvent::Lost);
    pb.until("rebuilding", |s| s.state == PlaybackState::Rebuilding);
    pb.advance(SECOND);
    pb.running();
    assert_eq!(pb.live.publish_count(), publishes_before);
    assert!(pb.live.published_dirty());
    assert_matches_expected(&mut pb, &expected);

    pb.advance(SECOND);
    pb.live.restart();
    pb.running();
    assert_eq!(pb.live.publish_count(), publishes_before);
    assert!(pb.live.published_dirty());
    assert_matches_expected(&mut pb, &expected);

    pb.sim.render_wrong_sample_type();
    pb.until("faulted", |s| s.state == PlaybackState::Faulted);
    let changes = history
        .do_changes(&mut scene.project, set_level(device, 0.35))
        .unwrap();
    pb.live.project_changed(&scene.project, &changes);
    assert_eq!(pb.live.publish_count(), publishes_before + 1);
    assert!(!pb.live.published_dirty());

    let updated = offline(&scene.project, &scene.dir);
    pb.advance(SECOND);
    pb.live.restart();
    pb.running();
    assert_matches_expected(&mut pb, &updated);
}

#[test]
fn feedback_delay_mode_recompiles_while_delay_and_gain_stay_live() {
    let mut scene = playback_sim::Scene::new("route-feedback-cut");
    let (track, _) = scene.audible("tone", RATE);
    let device = DeviceId(scene.project.next_id());
    scene.run(Command::AddDevice {
        track,
        position: 0,
        kind: purloom_core::ModuleKind::new("purloom.feedback_delay").unwrap(),
        module_version: 1,
        enabled: true,
        params: [
            (key("mode"), 0.0),
            (key("delay"), 0.0),
            (key("gain"), 1.0),
            (key("dry_wet"), 1.0),
        ]
        .into(),
    });
    let mut rig = Rig::ready(
        Rig::from(Fixture {
            scene,
            track,
            device,
        }),
        false,
    );
    let change = |name: &str, value| Command::SetDeviceParam {
        id: device,
        key: key(name),
        value,
    };
    rig.play();
    rig.render(2_048);
    let previous = rig.model();
    let initial = rig.stats();
    let published = rig.pb.live.publish_count();

    rig.edit(change("delay", 4.0 / f64::from(RATE)));
    rig.edit(change("gain", 0.75));
    rig.render(4_096);
    assert_eq!(counts(rig.stats()), (0, 2, 0, 0));
    assert_eq!(rig.stats().counters.swaps, initial.counters.swaps);
    assert_eq!(rig.pb.live.publish_count(), published);
    rig.equals(&rig.model(), 2_048 + SETTLED);
    rig.differs(&previous, 2_048 + SETTLED);

    for mode in [1.0, 0.0] {
        let previous = rig.model();
        let before = rig.stats();
        let published = rig.pb.live.publish_count();
        let at = rig.frame();
        rig.pb.advance(60 * MS);
        rig.edit(change("mode", mode));
        rig.settle();
        let after = rig.stats();
        assert_eq!(
            after.bank_writes, before.bank_writes,
            "mode {mode} wrote a live slot"
        );
        assert_eq!(after.requests, before.requests + 1);
        assert_eq!(after.counters.swaps, before.counters.swaps + 1);
        assert_eq!(rig.pb.live.publish_count(), published + 1);
        rig.render(4_096);
        rig.equals(&rig.model(), at + SETTLED);
        rig.differs(&previous, at + SETTLED);
    }
}
