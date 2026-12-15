mod graph_common;
mod graph_voices_common;

use graph_voices_common::{
    all_sound_off, event, flat, host, instrument, link, logged, logging, node, notes, off, on, out,
    pedal, poly, registry, render_mono, trigger, wire, with, Host,
};
use purloom_devices::{Event, EventKind};
use purloom_engine::{FlatGraph, GraphDiag, GraphPlan};

#[test]
fn the_lowest_wire_id_wins_a_region_conflict_whatever_its_port_order() {
    let graph = flat(
        vec![poly(1, 2), poly(2, 2), node(3, "vt.dc")],
        vec![
            notes(1, 1, "ev"),
            notes(2, 2, "ev"),
            wire(10, (Some(2), "pitch"), (Some(3), "lvl"), 0.01),
            link(11, (1, "gate"), (3, "gate")),
            out(12, 3),
        ],
    );
    let built = GraphPlan::build(&graph, &registry(), 48_000);
    assert_eq!(built.diagnostics, [GraphDiag::RegionConflict { node: 3 }]);
    let heard = render_mono(&mut Host::new(built.plan, 48_000), &[on(0, 1, 60)], 64, 64);
    assert!((heard[40] - 0.6).abs() < 1e-6);
}

#[test]
fn the_sustain_pedal_is_down_from_one_half_up() {
    let level = |value: f32| {
        let events = [
            event(EventKind::Sustain, 2, 0, 0, value),
            on(4, 1, 60),
            off(40, 1),
        ];
        let mut host = host(&instrument(poly(1, 2), 0.9, 0.0), 48_000);
        render_mono(&mut host, &events, 400, 400)[300]
    };
    assert!((level(0.5) - 0.6).abs() < 1e-6);
    assert_eq!(level(0.499), 0.0);
}

#[test]
fn a_trigger_reaches_held_and_released_voices_but_not_a_fading_one() {
    let heard_by = |instance: u64, voices: u32, events: &[Event]| -> Vec<u16> {
        let graph = instrument(logging(instance, voices), 0.9, 100_000.0);
        render_mono(&mut host(&graph, 48_000), events, 200, 200);
        let rows = logged(instance);
        rows.iter()
            .filter(|r| r.2 == "other")
            .map(|r| r.1)
            .collect()
    };
    let released = [on(10, 1, 60), off(50, 1), trigger(60)];
    assert_eq!(heard_by(601, 2, &released), [0]);
    let fading = [on(10, 1, 60), on(20, 2, 62), trigger(40)];
    assert_eq!(heard_by(602, 1, &fading), Vec::<u16>::new());
}

#[test]
fn a_note_on_and_off_relayed_by_a_global_module_in_one_period_leave_no_stuck_voice() {
    let mut graph = instrument(logging(701, 2), 0.9, 0.0);
    graph.nodes.push(node(500, "vt.relay"));
    graph.wires.retain(|w| w.id != 7010);
    graph.wires.push(notes(500, 500, "ev"));
    graph.wires.push(link(501, (500, "out"), (701, "ev")));
    let events = [on(5, 1, 60), off(15, 1)];
    let heard = render_mono(&mut host(&graph, 48_000), &events, 300, 300);
    assert!(logged(701).iter().any(|r| r.2 == "on"));
    assert!(heard.iter().all(|x| *x == 0.0));
}

#[test]
fn a_note_on_repeating_the_id_of_a_pending_note_is_ignored() {
    let mut host = host(&instrument(poly(1, 1), 0.9, 0.0), 48_000);
    render_mono(
        &mut host,
        &[on(10, 1, 60), on(20, 2, 70), on(30, 2, 70)],
        200,
        200,
    );
    let stats = host.plan.stats();
    assert_eq!((stats.steals, stats.dropped_events), (1, 0));
}

#[test]
fn a_starter_without_a_voices_parameter_counts_eight_voices_against_the_cost_cap() {
    let diagnose = |lones: u64| {
        let mut nodes = vec![poly(1, 64)];
        let mut wires = vec![notes(1, 1, "ev")];
        for i in 0..30 {
            nodes.push(node(100 + i, "vt.dc"));
            wires.push(link(10 + i, (1, "gate"), (100 + i, "gate")));
        }
        nodes.extend((0..lones).map(|i| node(500 + i, "vt.lone")));
        GraphPlan::build(&flat(nodes, wires), &registry(), 48_000).diagnostics
    };
    assert_eq!(diagnose(8), []);
    assert_eq!(diagnose(9), [GraphDiag::TooLarge("cost")]);
}

#[test]
fn a_note_id_replayed_while_its_old_voice_is_released_starts_a_new_note() {
    let graph = instrument(logging(901, 2), 1.0, 100_000.0);
    let mut host = host(&graph, 48_000);
    render_mono(
        &mut host,
        &[on(10, 1, 60), off(50, 1), on(100, 1, 62)],
        300,
        300,
    );
    let rows: Vec<_> = logged(901).iter().map(|r| (r.1, r.2, r.3)).collect();
    assert_eq!(rows, [(0, "on", 10), (0, "off", 50), (1, "on", 100)]);
    assert_eq!(host.plan.stats().steals, 0);
}

fn audio_into_control(id: u64) -> FlatGraph {
    flat(
        vec![
            poly(id, 2),
            node(id + 1, "vt.sine"),
            node(id + 2, "vt.cprobe"),
        ],
        vec![
            notes(id * 10, id, "ev"),
            link(id * 10 + 1, (id, "pitch"), (id + 1, "pitch")),
            link(id * 10 + 2, (id + 1, "out"), (id + 2, "c")),
        ],
    )
}

fn control_rows(id: u64, block: usize) -> Vec<(u16, &'static str, i64, f64, f64)> {
    let mut host = host(&audio_into_control(id), 48_000);
    render_mono(&mut host, &[on(45, 1, 60)], 200, block);
    (logged(id + 2).iter())
        .map(|r| (r.1, r.2, r.3, r.4, r.5))
        .collect()
}

#[test]
fn an_audio_output_read_as_a_control_value_by_a_fresh_voice_does_not_depend_on_the_block_cut() {
    let whole = control_rows(801, 200);
    assert_eq!(whole[0], (0, "cprobe", 32, 0.0, 0.0));
    assert!(whole.len() > 3 && whole[1].2 == 64 && whole[1].3 == 0.0);
    for (id, block) in [(811, 50), (821, 7), (831, 1)] {
        assert_eq!(control_rows(id, block), whole, "block {block}");
    }
}

#[test]
fn a_fade_in_progress_continues_across_a_seek_and_ends_after_the_remaining_frames() {
    let graph = instrument(poly(1, 1), 0.9, 0.0);
    for target in [0i64, 5_000] {
        let mut host = host(&graph, 48_000);
        render_mono(&mut host, &[on(10, 1, 50), on(100, 2, 70)], 130, 130);
        host.seek(target);
        let heard = render_mono(&mut host, &[], 100, 100);
        for (i, x) in heard.iter().enumerate() {
            let k = 30 + i as i64;
            let expected = if k < 64 {
                0.5 * (63 - k) as f32 / 64.0
            } else {
                0.0
            };
            assert!((x - expected).abs() < 1e-6, "target {target}, frame {i}");
        }
    }
}

#[test]
fn a_release_tail_in_progress_ends_on_schedule_after_a_seek() {
    let graph = instrument(poly(1, 2), 1.0, 2_000.0);
    for target in [0i64, 9_000] {
        let mut host = host(&graph, 48_000);
        render_mono(&mut host, &[on(0, 1, 60), off(3_000, 1)], 3_500, 500);
        host.seek(target);
        let heard = render_mono(&mut host, &[], 3_000, 500);
        let freed = ((target + 1_500 + 31) / 32 * 32 - target) as usize;
        assert!((heard[freed - 1] - 0.6).abs() < 1e-6, "target {target}");
        assert!(heard[freed..].iter().all(|x| *x == 0.0), "target {target}");
    }
}

#[test]
fn a_note_on_and_a_note_off_of_one_id_at_one_frame_leave_no_stuck_voice() {
    let play = |events: &[Event]| {
        let mut host = host(&instrument(poly(1, 2), 0.9, 0.0), 48_000);
        let heard = render_mono(&mut host, events, 500, 500);
        (heard, host.plan.stats())
    };
    let (heard, stats) = play(&[on(100, 1, 60), off(100, 1), on(200, 2, 62)]);
    assert!(heard[..200].iter().all(|x| *x == 0.0));
    assert!((heard[250] - 0.62).abs() < 1e-6 && stats.steals == 0);
    let pedal_down = [
        pedal(5, true),
        on(100, 1, 60),
        off(100, 1),
        pedal(300, false),
    ];
    let (heard, _) = play(&pedal_down);
    assert!((heard[250] - 0.6).abs() < 1e-6 && heard[499] == 0.0);
    let (heard, _) = play(&[on(10, 1, 60), off(100, 1), on(100, 1, 62)]);
    assert!((heard[300] - 0.62).abs() < 1e-6);
}

#[test]
fn a_cycle_removes_the_region_a_node_joined_through_the_dropped_starter() {
    let graph = flat(
        vec![
            poly(1, 2),
            node(2, "vt.vrelay"),
            node(3, "vt.dc"),
            with(node(4, "vt.csrc"), "v", 0.125),
        ],
        vec![
            notes(1, 1, "ev"),
            link(2, (1, "pitch"), (2, "c")),
            link(3, (2, "out"), (1, "ev")),
            link(4, (1, "gate"), (3, "gate")),
            link(5, (4, "out"), (3, "lvl")),
            out(6, 3),
        ],
    );
    let built = GraphPlan::build(&graph, &registry(), 48_000);
    assert_eq!(built.diagnostics, [GraphDiag::Cycle(vec![1, 2])]);
    let heard = render_mono(
        &mut Host::new(built.plan, 48_000),
        &[on(0, 1, 60)],
        200,
        200,
    );
    assert!((heard[100] - 0.5).abs() < 1e-6);
}

#[test]
fn a_note_off_is_never_dropped_by_a_full_voice_queue() {
    let mut events = vec![on(0, 1, 60)];
    events.extend((0..10).map(|_| trigger(100)));
    events.push(off(100, 1));
    let mut host = host(&instrument(poly(1, 1), 0.9, 100_000.0), 48_000);
    let heard = render_mono(&mut host, &events, 600, 600);
    assert!((heard[99] - 0.6).abs() < 1e-6 && heard[500] == 0.0);
    assert_eq!(host.plan.stats().dropped_events, 2);
}

#[test]
fn replacing_the_pending_note_of_a_fading_voice_counts_only_a_note_that_was_pending() {
    let mut host = host(&instrument(poly(1, 1), 0.9, 0.0), 48_000);
    let events = [on(10, 1, 50), all_sound_off(20), on(30, 2, 70)];
    let heard = render_mono(&mut host, &events, 200, 200);
    let stats = host.plan.stats();
    assert_eq!((stats.steals, stats.dropped_events), (0, 0));
    assert!((heard[100] - 0.7).abs() < 1e-6);
    let again = [on(10, 1, 50), on(20, 2, 60), on(30, 3, 70)];
    let mut host = graph_voices_common::host(&instrument(poly(1, 1), 0.9, 0.0), 48_000);
    render_mono(&mut host, &again, 200, 200);
    let stats = host.plan.stats();
    assert_eq!((stats.steals, stats.dropped_events), (1, 1));
}

#[test]
fn a_note_off_under_the_pedal_holds_a_pending_note_until_the_pedal_goes_up() {
    let play = |events: &[Event]| {
        let mut host = host(&instrument(poly(1, 1), 0.9, 0.0), 48_000);
        render_mono(&mut host, events, 1_400, 1_400)
    };
    let held = [pedal(5, true), on(10, 1, 50), on(100, 2, 70), off(110, 2)];
    let heard = play(&[&held[..], &[pedal(1_000, false)]].concat());
    assert!((heard[164] - 0.7).abs() < 1e-6 && (heard[999] - 0.7).abs() < 1e-6);
    assert!(heard[1_200..].iter().all(|x| *x == 0.0));
    let early = play(&[&held[..], &[pedal(130, false)]].concat());
    assert!((early[100] - 0.5 * 63.0 / 64.0).abs() < 1e-6);
    assert!((early[140] - 0.5 * 23.0 / 64.0).abs() < 1e-6);
    assert!(early[164..].iter().all(|x| *x == 0.0));
    let free = play(&[on(10, 1, 50), on(100, 2, 70), off(110, 2)]);
    assert!(free[164..].iter().all(|x| *x == 0.0));
}

fn relayed(id: u64, kind: &str) -> FlatGraph {
    let mut graph = instrument(poly(id, 2), 0.9, 0.0);
    graph.nodes.push(node(id + 500, kind));
    graph.wires.retain(|w| w.id != id * 10);
    graph.wires.push(notes(id * 10 + 6, id + 500, "ev"));
    graph
        .wires
        .push(link(id * 10 + 7, (id + 500, "out"), (id, "ev")));
    graph
}

#[test]
fn adopt_carries_the_events_a_producer_wrote_or_a_queue_held_before_the_swap() {
    let graph = relayed(1, "vt.relay");
    for swap_at in [50, 70] {
        let mut kept = host(&graph, 48_000);
        render_mono(&mut kept, &[on(40, 1, 60)], swap_at, swap_at);
        let mut swapped = host(&graph, 48_000);
        swapped.plan.adopt(&mut kept.plan);
        (swapped.frame, swapped.timeline, swapped.restart) = (kept.frame, kept.timeline, false);
        let a = render_mono(&mut kept, &[], 300, 300);
        let b = render_mono(&mut swapped, &[], 300, 300);
        assert!(a[200] != 0.0, "swap at {swap_at}");
        assert!(
            a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()),
            "swap at {swap_at}"
        );
    }
}

#[test]
fn a_pair_dated_ahead_by_a_global_module_and_clamped_to_one_frame_leaves_no_stuck_voice() {
    let mut host = host(&relayed(1, "vt.ahead"), 48_000);
    let heard = render_mono(&mut host, &[on(5, 1, 60), off(15, 1)], 400, 400);
    assert!(heard.iter().all(|x| *x == 0.0));
}

#[test]
fn a_module_that_is_active_but_reports_no_tail_does_not_hold_a_released_voice() {
    let mut host = host(&instrument(poly(1, 1), 1.0, 0.0), 48_000);
    let events = [on(0, 1, 60), off(100, 1), on(200, 2, 70)];
    let heard = render_mono(&mut host, &events, 300, 300);
    assert!((heard[127] - 0.6).abs() < 1e-6);
    assert!(heard[128..200].iter().all(|x| *x == 0.0));
    assert!((heard[250] - 0.7).abs() < 1e-6 && host.plan.stats().steals == 0);
}

fn probed(id: u64, voices: u32) -> purloom_engine::FlatGraph {
    flat(
        vec![
            logging(id, voices),
            node(id + 1, "vt.cprobe"),
            node(id + 2, "vt.aprobe"),
        ],
        vec![
            notes(id * 10, id, "ev"),
            link(id * 10 + 1, (id, "pitch"), (id + 1, "c")),
            link(id * 10 + 2, (id, "pitch"), (id + 2, "c")),
            out(id * 10 + 3, id + 2),
        ],
    )
}

fn since(id: u64, frame: i64) -> Vec<(i64, f64, f64)> {
    let rows = logged(id);
    rows.iter()
        .filter(|r| r.3 >= frame)
        .map(|r| (r.3, r.4, r.5))
        .collect()
}

fn first_seen(id: u64, voice: u16, tag: &str, after: i64) -> (i64, f64, f64) {
    let rows = logged(id);
    let row = rows
        .iter()
        .find(|r| r.1 == voice && r.2 == tag && r.3 >= after)
        .unwrap();
    (row.3, row.4, row.5)
}

#[test]
fn a_fresh_voice_sees_flat_slopes_at_its_first_period() {
    let mut host = host(&probed(501, 2), 48_000);
    render_mono(&mut host, &[on(45, 1, 60), on(100, 2, 72)], 200, 200);
    assert_eq!(first_seen(502, 0, "cprobe", 0), (32, 60.0, 60.0));
    assert_eq!(first_seen(503, 0, "aprobe+", 0), (45, 60.0, 60.0));
    assert_eq!(first_seen(503, 0, "aprobe", 46), (100, 60.0, 60.0));
    assert_eq!(first_seen(502, 1, "cprobe", 0), (96, 72.0, 72.0));
    assert_eq!(first_seen(503, 1, "aprobe+", 0), (100, 72.0, 72.0));
}

#[test]
fn a_stolen_voice_restarts_with_flat_slopes_of_the_new_note_and_nothing_stale() {
    let mut host = host(&probed(511, 1), 48_000);
    render_mono(&mut host, &[on(0, 1, 90), on(100, 2, 33)], 400, 400);
    let control = since(512, 160);
    assert_eq!(
        control[..3],
        [(160, 90.0, 90.0), (160, 33.0, 33.0), (192, 33.0, 33.0)]
    );
    assert_eq!(first_seen(513, 0, "aprobe+", 164), (164, 33.0, 33.0));
    assert!(logged(513)
        .iter()
        .filter(|r| r.3 >= 164)
        .all(|r| r.4 == 33.0 && r.5 == 33.0));
}

#[test]
fn a_restart_on_a_period_boundary_runs_the_control_nodes_once_with_flat_slopes() {
    let mut host = host(&probed(521, 1), 48_000);
    render_mono(&mut host, &[on(0, 1, 90), on(96, 2, 33)], 400, 400);
    assert_eq!(since(522, 160)[..2], [(160, 33.0, 33.0), (192, 33.0, 33.0)]);
}

fn swapped_into(graph: &FlatGraph, kept: &mut Host) -> Host {
    let mut next = host(graph, 48_000);
    next.plan.adopt(&mut kept.plan);
    (next.frame, next.timeline, next.restart) = (kept.frame, kept.timeline, false);
    next
}

fn bit_equal(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

#[test]
fn a_restart_right_after_a_swap_moves_the_release_tail_by_the_frame_the_old_plan_stopped_at() {
    let graph = instrument(poly(1, 2), 1.0, 2_000.0);
    for target in [0i64, 7_000] {
        let mut kept = host(&graph, 48_000);
        render_mono(&mut kept, &[on(0, 1, 60), off(100, 1)], 500, 500);
        let mut next = swapped_into(&graph, &mut kept);
        kept.seek(target);
        next.seek(target);
        let a = render_mono(&mut kept, &[], 3_000, 500);
        let b = render_mono(&mut next, &[], 3_000, 500);
        let freed = ((target + 1_600 + 31) / 32 * 32 - target) as usize;
        assert!((a[freed - 1] - 0.6).abs() < 1e-6, "target {target}");
        assert!(a[freed..].iter().all(|x| *x == 0.0), "target {target}");
        assert!(bit_equal(&a, &b), "target {target}");
    }
}

#[test]
fn pending_mpe_starts_after_the_fade_with_the_last_values_even_across_a_swap() {
    let graph = instrument(logging(4431, 1), 0.9, 0.0);
    let mut first = host(&graph, 48_000);
    let events = [
        on(0, 1, 50),
        pedal(5, true),
        event(EventKind::PitchBend, 20, 2, 69, -200.0),
        on(20, 2, 69),
        event(EventKind::Timbre, 20, 2, 69, 0.5),
        event(EventKind::Pressure, 20, 2, 69, 0.875),
        event(EventKind::PitchBend, 40, 2, 69, 700.0),
        off(50, 2),
        event(EventKind::Timbre, 62, 2, 69, 0.75),
        event(EventKind::Pressure, 80, 2, 69, 0.0),
        event(EventKind::PitchBend, 83, 1, 50, 300.0),
        event(EventKind::PitchBend, 85, 2, 69, -100.0),
        pedal(116, false),
    ];
    render_mono(&mut first, &events, 48, 17);
    let mut next = swapped_into(&graph, &mut first);
    render_mono(&mut next, &events, 120, 17);

    let rows = logged(4431);
    let history: Vec<_> = rows.iter().map(|r| (r.2, r.3, r.4)).collect();
    assert_eq!(
        history,
        [
            ("on", 0, 1.0),
            ("on", 84, 2.0),
            ("bend", 84, 2.0),
            ("timbre", 84, 2.0),
            ("pressure", 84, 2.0),
            ("bend", 85, 2.0),
            ("off", 116, 2.0),
        ]
    );
    let values: Vec<_> = rows[2..6].iter().map(|r| r.5).collect();
    assert_eq!(values, [700.0, 0.75, 0.0, -100.0]);
    assert_eq!(next.plan.stats().dropped_events, 0);
}

#[test]
fn pending_mpe_merges_same_sample_updates_without_losing_the_last_value_or_triggers() {
    let graph = instrument(logging(4434, 1), 0.9, 0.0);
    let mut h = host(&graph, 48_000);
    let mut events = vec![
        on(0, 1, 50),
        on(20, 2, 69),
        event(EventKind::PitchBend, 20, 2, 69, 700.0),
        event(EventKind::Timbre, 25, 2, 69, 0.25),
        event(EventKind::Pressure, 61, 2, 69, 0.5),
    ];
    for value in [100., 200., 300., 400., 500.] {
        events.push(event(EventKind::PitchBend, 84, 2, 69, value));
    }
    events.push(event(EventKind::Pressure, 84, 2, 69, 0.875));
    events.extend([trigger(84); 4]);
    events.push(off(116, 2));
    render_mono(&mut h, &events, 180, 15);

    let rows = logged(4434);
    assert_eq!((rows[1].2, rows[1].3, rows[1].4), ("on", 84, 2.0));
    let values: Vec<_> = rows
        .iter()
        .filter(|r| r.3 == 84 && r.2 != "other" && r.2 != "on")
        .map(|r| (r.2, r.5))
        .collect();
    assert_eq!(
        values,
        [("bend", 500.0), ("timbre", 0.25), ("pressure", 0.875)]
    );
    assert_eq!(rows.iter().filter(|r| r.2 == "other").count(), 4);
    assert_eq!(rows.last().map(|r| (r.2, r.3)), Some(("off", 116)));
    assert_eq!(h.plan.stats().dropped_events, 0);
}

#[test]
fn initial_expression_does_not_take_space_from_the_ordinary_input_or_release_budget() {
    for (test_id, count, delayed_bend) in [(4436, 5, false), (4437, 7, true), (4438, 9, true)] {
        let graph = instrument(logging(test_id, 1), 0.9, 0.0);
        let mut h = host(&graph, 48_000);
        let mut events = vec![
            on(0, 1, 50),
            on(20, 2, 69),
            event(EventKind::Timbre, 23, 2, 69, 0.25),
            event(EventKind::Pressure, 24, 2, 69, 0.75),
        ];
        if delayed_bend {
            events.push(event(EventKind::PitchBend, 55, 2, 69, 1200.0));
        }
        events.extend(vec![trigger(84); count]);
        if delayed_bend {
            events.push(off(84, 2));
        } else {
            events.push(event(EventKind::PitchBend, 84, 2, 69, 1200.0));
            events.push(off(90, 2));
        }
        render_mono(&mut h, &events, 160, 17);
        let rows = logged(test_id);
        let values: Vec<_> = rows
            .iter()
            .filter(|r| r.4 == 2.0 && matches!(r.2, "bend" | "timbre" | "pressure"))
            .map(|r| (r.2, r.5))
            .collect();
        assert_eq!(
            values,
            [("bend", 1200.0), ("timbre", 0.25), ("pressure", 0.75)],
            "{rows:?}"
        );
        assert_eq!(rows.iter().filter(|r| r.2 == "other").count(), count.min(7));
        assert_eq!(rows.last().map(|r| (r.2, r.4)), Some(("off", 2.0)));
        assert_eq!(
            h.plan.stats().dropped_events,
            count.saturating_sub(7) as u64
        );
    }
}

#[test]
fn pending_mpe_from_a_relay_lands_after_the_actual_delayed_onset() {
    let id = 4435;
    let mut graph = relayed(id, "vt.relay");
    graph.nodes[0] = logging(id, 1);
    let mut h = host(&graph, 48_000);
    let events = [
        on(0, 1, 50),
        on(33, 2, 69),
        event(EventKind::PitchBend, 40, 2, 69, 700.0),
        event(EventKind::PitchBend, 120, 2, 69, 1200.0),
        event(EventKind::Pressure, 120, 2, 69, 0.5),
    ];
    render_mono(&mut h, &events, 240, 15);
    let rows = logged(id);
    let new: Vec<_> = rows.iter().filter(|r| r.4 == 2.0).collect();
    let start = new.iter().find(|r| r.2 == "on").unwrap().3;
    assert!(start > 120, "{rows:?}");
    let history: Vec<_> = new.iter().map(|r| (r.2, r.3)).collect();
    assert_eq!(
        history,
        [("on", start), ("bend", start), ("pressure", start)],
        "{rows:?}"
    );
    assert_eq!((new[1].5, new[2].5), (1200.0, 0.5));
    assert_eq!(h.plan.stats().dropped_events, 0);
}

#[test]
fn pending_mpe_does_not_survive_replacement_or_a_cancel_then_reuse_of_the_note_id() {
    for (instance, cancel, new_note) in [(4432, false, 3), (4433, true, 2)] {
        let graph = instrument(logging(instance, 1), 0.9, 0.0);
        let mut h = host(&graph, 48_000);
        let mut events = vec![
            on(0, 1, 48),
            on(20, 2, 60),
            event(EventKind::PitchBend, 20, 2, 60, -500.0),
            event(EventKind::Timbre, 25, 2, 60, 0.75),
        ];
        if cancel {
            events.push(off(30, 2));
        }
        events.push(on(35, new_note, 64));
        events.push(event(EventKind::Pressure, 36, new_note, 64, 0.125));
        render_mono(&mut h, &events, 120, 13);
        let history: Vec<_> = logged(instance)
            .into_iter()
            .map(|r| (r.2, r.3, r.4))
            .collect();
        assert_eq!(
            history,
            [
                ("on", 0, 1.0),
                ("on", 84, new_note as f64),
                ("pressure", 84, new_note as f64),
            ]
        );
        assert_eq!(h.plan.stats().dropped_events, u64::from(!cancel));
    }
}

#[test]
fn a_swap_in_the_middle_of_a_fade_or_a_release_tail_lets_both_end_on_schedule() {
    let graph = instrument(poly(1, 1), 0.9, 300.0);
    let cases: [(&[Event], usize, usize, f32); 2] = [
        (&[on(10, 1, 50), on(100, 2, 70)], 128, 200, 0.7),
        (&[on(0, 1, 60), off(50, 1)], 96, 710, 0.8),
    ];
    for (before, until, probe, level) in cases {
        let mut kept = host(&graph, 48_000);
        render_mono(&mut kept, before, until, until);
        let mut next = swapped_into(&graph, &mut kept);
        let later = [on(700, 3, 80)];
        let a = render_mono(&mut kept, &later, 900 - until, 50);
        let b = render_mono(&mut next, &later, 900 - until, 50);
        assert!((a[probe - until] - level).abs() < 1e-6, "until {until}");
        assert!(bit_equal(&a, &b), "until {until}");
    }
}

#[test]
fn a_pending_note_replaced_after_the_pedal_marked_it_is_not_released_by_the_pedal() {
    let events = [
        pedal(5, true),
        on(10, 1, 50),
        on(20, 2, 52),
        off(30, 2),
        on(40, 3, 60),
        pedal(100, false),
    ];
    let mut host = host(&instrument(poly(1, 1), 0.9, 0.0), 48_000);
    let heard = render_mono(&mut host, &events, 400, 400);
    let stats = host.plan.stats();
    assert_eq!((stats.steals, stats.dropped_events), (1, 1));
    assert!((heard[300] - 0.6).abs() < 1e-6);
}

#[test]
fn a_release_all_acts_once_and_a_note_played_after_it_keeps_sounding() {
    let mut host = host(&instrument(poly(1, 2), 0.9, 0.0), 48_000);
    render_mono(&mut host, &[on(0, 1, 60)], 200, 200);
    host.plan.release_all();
    let released = render_mono(&mut host, &[], 200, 200);
    let later = render_mono(&mut host, &[on(500, 2, 62)], 600, 100);
    assert!(released[199] == 0.0);
    assert!((later[599] - 0.62).abs() < 1e-6);
}

#[test]
fn a_swap_between_period_starts_keeps_the_control_inputs_of_a_sounding_voice() {
    let graph = instrument(poly(1, 1), 0.9, 0.0);
    for swap_at in [33, 50, 95] {
        let mut kept = host(&graph, 48_000);
        render_mono(&mut kept, &[on(0, 1, 60)], swap_at, swap_at);
        let mut next = swapped_into(&graph, &mut kept);
        let a = render_mono(&mut kept, &[], 200, 200);
        let b = render_mono(&mut next, &[], 200, 200);
        assert!((b[0] - 0.6).abs() < 1e-6, "swap at {swap_at}");
        assert!(bit_equal(&a, &b), "swap at {swap_at}");
    }
}
