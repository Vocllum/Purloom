mod graph_common;

use std::sync::atomic::{AtomicBool, Ordering};

use graph_common::{
    bits, build_live, fixed, flat, node, noise, note_off, note_on, registry, through, wire, with,
    Host, SplitMix64, FRAMES, RATE, ROOT,
};
use purloom_devices::Event;
use purloom_engine::{
    FlatGraph, FlatKey, GraphDiag, GraphPlan, LaneTable, LiveHandle, PlanPoint, ROOT_AUDIO_IN,
    ROOT_AUDIO_OUT, ROOT_NOTES,
};

fn probe(kind: &str, p: f64) -> FlatGraph {
    flat(
        vec![with(
            node(1, kind),
            if kind == "test.sprobe" { "s" } else { "p" },
            p,
        )],
        vec![wire(1, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0)],
    )
}

fn period(host: &mut Host) -> Vec<f32> {
    let silent = [[0.0; 2]; FRAMES];
    host.render(&silent, &[], &[FRAMES])
        .iter()
        .map(|s| s[0])
        .collect()
}

fn ends(host: &mut Host, count: usize) -> Vec<f32> {
    (0..count).map(|_| period(host)[FRAMES - 1]).collect()
}

fn lane(points: &[(i64, f32, bool)]) -> Box<LaneTable> {
    let points = points.iter().map(|&(frame, value, hold)| PlanPoint {
        frame,
        value,
        hold,
        curve: if hold {
            purloom_engine::PlanCurve::Hold
        } else {
            purloom_engine::PlanCurve::Linear
        },
    });
    Box::new(LaneTable {
        points: points.collect(),
    })
}

fn slot(live: &LiveHandle, device: u64, key: &str) -> u32 {
    live.map.slot(device, key).unwrap()
}

#[test]
fn a_burst_of_bank_writes_keeps_the_latest_value_and_slews_ten_milliseconds_full_scale() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    let target = slot(&live, 1, "p");
    for value in [0.1, 0.9, 0.3, 0.7] {
        live.bank.set(target, value);
    }
    let step = FRAMES as f64 / (f64::from(RATE) * 0.01);
    let mut expected = 0.25f64;
    for value in ends(&mut host, 12) {
        expected = (expected + step).min(0.7);
        assert!(
            (f64::from(value) - expected).abs() < 1e-6,
            "{value} {expected}"
        );
    }
    let (mut host, live) = build_live(&probe("test.pprobe", 0.0), RATE);
    live.bank.set(slot(&live, 1, "p"), 1.0);
    let ramp = ends(&mut host, 16);
    assert!(ramp[13] < 1.0 && ramp[15] == 1.0, "{ramp:?}");
}

#[test]
fn a_stepped_parameter_jumps_to_its_level_at_the_next_period() {
    let (mut host, live) = build_live(&probe("test.sprobe", 0.0), RATE);
    let target = slot(&live, 1, "s");
    assert_eq!(period(&mut host)[FRAMES - 1], 0.0);
    live.bank.set(target, 1.0);
    let jump = period(&mut host);
    for (i, value) in jump.iter().enumerate() {
        assert_eq!(*value, 3.0 * (i + 1) as f32 / FRAMES as f32);
    }
    assert!(period(&mut host).iter().all(|v| *v == 3.0));
    live.bank.set(target, 0.4);
    assert_eq!(period(&mut host)[FRAMES - 1], 1.0);
}

#[test]
fn a_modulated_parameter_adds_its_routes_to_the_slewed_value() {
    let source = bits(0.5);
    let mut graph = probe("test.pprobe", 0.25);
    graph.nodes.push(node(source, "test.cconst"));
    graph
        .wires
        .push(wire(2, (Some(source), "out"), (Some(1), "p"), 0.5));
    let (mut host, live) = build_live(&graph, RATE);
    live.bank.set(slot(&live, 1, "p"), 0.5);
    let step = FRAMES as f64 / (f64::from(RATE) * 0.01);
    let mut base = 0.25f64;
    for value in ends(&mut host, 8) {
        base = (base + step).min(0.5);
        assert!((f64::from(value) - (base + 0.25).min(1.0)).abs() < 1e-6);
    }
}

fn lane_end(points: &[(i64, f32, bool)], at: i64) -> f64 {
    let after = points.iter().position(|p| p.0 > at);
    let value = |i: usize| f64::from(points[i].1);
    match after {
        None => value(points.len() - 1),
        Some(0) => value(0),
        Some(next) if points[next - 1].2 => value(next - 1),
        Some(next) => {
            let (a, b) = (points[next - 1].0 as f64, points[next].0 as f64);
            value(next - 1) + (value(next) - value(next - 1)) * (at as f64 - a) / (b - a)
        }
    }
}

#[test]
fn a_lane_overrides_the_manual_value_and_is_read_at_the_end_of_each_period() {
    let lanes: [&[(i64, f32, bool)]; 4] = [
        &[(0, 0.2, false), (960, 0.8, false)],
        &[(0, 0.1, true), (100, 0.9, false), (200, 0.3, false)],
        &[(40, 1.0, false), (40, 0.0, true), (900, 0.5, false)],
        &[(0, 0.1, true), (96, 0.9, true)],
    ];
    for points in lanes {
        let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
        let target = slot(&live, 1, "p");
        assert!(host.plan.set_lane(target, Some(lane(points))).is_none());
        live.bank.set(target, 0.99);
        for (k, value) in ends(&mut host, 40).into_iter().enumerate() {
            let expected = lane_end(points, ((k + 1) * FRAMES) as i64);
            assert!(
                (f64::from(value) - expected).abs() < 1e-6,
                "{points:?} {k}: {value} {expected}"
            );
        }
    }
}

#[test]
fn a_lane_swap_returns_the_old_table_and_removing_it_keeps_the_last_value() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    let target = slot(&live, 1, "p");
    let (first, second) = (lane(&[(0, 0.5, true)]), lane(&[(0, 0.75, true)]));
    live.bank.set(target, 0.1);
    assert!(host.plan.set_lane(target, Some(first.clone())).is_none());
    assert_eq!(
        host.plan.set_lane(target, Some(second.clone())),
        Some(first)
    );
    assert_eq!(ends(&mut host, 2), [0.75, 0.75]);
    assert_eq!(host.plan.set_lane(target, None), Some(second.clone()));
    assert!(host.plan.set_lane(target, None).is_none());
    assert_eq!(ends(&mut host, 2), [0.75, 0.75]);
    live.bank.set(target, 1.0);
    let rising = ends(&mut host, 3);
    assert!(rising[0] > 0.75 && rising[0] < 0.85 && rising[2] > rising[0]);
    assert_eq!(host.plan.set_lane(9999, Some(second.clone())), Some(second));
    assert!(host.plan.set_lane(u32::MAX, None).is_none());
}

#[test]
fn a_lane_without_points_or_with_a_value_that_is_not_finite_has_no_effect() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    let target = slot(&live, 1, "p");
    let tables: [&[(i64, f32, bool)]; 3] = [
        &[],
        &[(0, f32::NAN, true)],
        &[(0, f32::INFINITY, false), (500, 1.0, false)],
    ];
    for points in tables {
        host.plan.set_lane(target, Some(lane(points)));
        assert_eq!(ends(&mut host, 3), [0.25; 3], "{points:?}");
    }
}

#[test]
fn a_lane_follows_the_frozen_playhead_while_stopped_and_the_period_end_while_playing() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    let target = slot(&live, 1, "p");
    host.plan
        .set_lane(target, Some(lane(&[(0, 0.0, false), (1000, 1.0, false)])));
    host.seek(500);
    host.playing = false;
    assert!(ends(&mut host, 4).iter().all(|v| (v - 0.5).abs() < 1e-6));
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    host.plan.set_lane(
        slot(&live, 1, "p"),
        Some(lane(&[(0, 0.0, true), (40, 1.0, true)])),
    );
    assert_eq!(ends(&mut host, 3), [0.0, 1.0, 1.0]);
}

fn chain(g: f64, onepole: u64) -> FlatGraph {
    flat(
        vec![
            node(onepole, "test.onepole"),
            with(node(2, "test.gain"), "g", g),
        ],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(onepole), "in"), 1.0),
            wire(2, (Some(onepole), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    )
}

fn swap_between(
    at: usize,
    (old, new): (&FlatGraph, &FlatGraph),
    input: &[[f32; 2]],
    events: &[Event],
) -> Vec<[f32; 2]> {
    let (mut host, _) = build_live(old, RATE);
    let mut out = host.render(&input[..at], events, &fixed(512, at));
    let mut next = GraphPlan::build(new, &registry(), RATE).plan;
    next.adopt(&mut host.plan);
    host.plan = next;
    out.extend(host.render(&input[at..], events, &fixed(512, input.len() - at)));
    out
}

fn swapped(at: usize, graph: &FlatGraph, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
    swap_between(at, (&chain(0.125, 1), graph), input, &[])
}

#[test]
fn a_bank_edit_equals_a_recompiled_plan_with_that_value_at_the_same_frame() {
    let input = noise(21, 8000);
    let mut shifted = chain(0.6, 1);
    shifted.nodes.push(node(0, "test.pprobe"));
    for at in [3584, 3584 + 13] {
        let (mut host, live) = build_live(&chain(0.125, 1), RATE);
        let mut edited = host.render(&input[..at], &[], &fixed(512, at));
        live.bank.set(slot(&live, 2, "g"), 0.6);
        edited.extend(host.render(&input[at..], &[], &fixed(512, 8000 - at)));
        assert!(swapped(at, &chain(0.6, 1), &input) == edited, "at {at}");
        assert!(swapped(at, &shifted, &input) == edited, "shifted at {at}");
    }
}

#[test]
fn swapping_an_identical_recompiled_plan_equals_no_swap_and_a_renamed_node_differs() {
    let input = noise(22, 8000);
    let (mut host, _) = build_live(&chain(0.125, 1), RATE);
    let plain = host.render(&input, &[], &fixed(512, 8000));
    for at in [3584, 3584 + 13] {
        assert!(swapped(at, &chain(0.125, 1), &input) == plain, "at {at}");
        assert!(
            swapped(at, &chain(0.125, 7), &input) != plain,
            "renamed at {at}"
        );
    }
}

#[test]
fn a_module_that_cannot_adopt_restarts_cold_while_the_slopes_carry_over() {
    let graph = flat(
        vec![node(1, "test.counter"), node(2, "test.cprobe")],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "c"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let (mut old, _) = build_live(&graph, RATE);
    assert_eq!(ends(&mut old, 10)[9], 320.0);
    let mut next = GraphPlan::build(&graph, &registry(), RATE).plan;
    next.adopt(&mut old.plan);
    old.plan = next;
    let first = period(&mut old);
    assert_eq!(first[0], 320.0 + (32.0 - 320.0) / 32.0);
    assert_eq!(first[FRAMES - 1], 32.0);
}

fn plain(graph: &FlatGraph, input: &[[f32; 2]], events: &[Event]) -> Vec<[f32; 2]> {
    let (mut host, _) = build_live(graph, RATE);
    host.render(input, events, &fixed(512, input.len()))
}

#[test]
fn a_swap_inside_a_period_keeps_control_inputs_and_events_in_flight() {
    let input = noise(23, 256);
    let events = [
        note_on(20, 60, 0.5),
        note_on(40, 61, 0.75),
        note_off(70, 61),
    ];
    let relay = flat(
        vec![node(1, "test.relay"), node(2, "test.gate")],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "ev"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let held = through(node(bits(0.5), "test.cconst"), "test.cprobe", "c", 1.0);
    let ramping = through(node(1, "test.beat"), "test.cprobe", "c", 1.0);
    let sampled = through(node(bits(0.5), "test.const"), "test.cprobe", "c", 1.0);
    let saw = |period: f64| (period * 32.0 * (2.0 / f64::from(RATE))) as f32;
    let cases: [(FlatGraph, &[(usize, f32)]); 4] = [
        (relay, &[(10, 0.0), (64, 0.5), (96, 0.75), (128, 0.0)]),
        (held, &[(0, 0.5), (45, 0.5), (63, 0.5), (200, 0.5)]),
        (ramping, &[(0, saw(1.0)), (63, saw(2.0))]),
        (sampled, &[(10, 0.0), (63, 0.5), (200, 0.5)]),
    ];
    for (graph, pinned) in cases {
        let expected = plain(&graph, &input, &events);
        for &(frame, value) in pinned {
            assert_eq!(expected[frame][0], value, "frame {frame}");
        }
        for at in [33, 45, 63, 64] {
            let swapped = swap_between(at, (&graph, &graph), &input, &events);
            assert!(swapped == expected, "at {at}");
        }
    }
}

#[test]
fn a_port_the_new_graph_does_not_wire_takes_none_of_the_queued_events() {
    let later = bits(0.5);
    let out = wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0);
    let wired = wire(1, (Some(later), "out"), (Some(2), "ev"), 1.0);
    let old = flat(
        vec![node(later, "test.later"), node(2, "test.gate")],
        vec![wired, out.clone()],
    );
    let new = flat(vec![node(2, "test.gate")], vec![out]);
    let input = noise(25, 128);
    assert_eq!(plain(&old, &input, &[])[40][0], 0.5);
    let swapped = swap_between(33, (&old, &new), &input, &[]);
    assert!(swapped.iter().all(|s| *s == [0.0; 2]));
}

#[test]
fn a_node_whose_kind_or_version_changed_is_not_paired_and_starts_cold() {
    let input = noise(24, 1024);
    let mut v2 = chain(0.125, 1);
    v2.nodes[0].version = 2;
    let cases = [
        (chain(0.125, 1), v2),
        (probe("test.pprobe", 0.75), probe("test.sprobe", 0.0)),
    ];
    for (old, new) in cases {
        let swap = swap_between(512, (&old, &new), &input, &[]);
        assert!(swap[512..] == plain(&new, &input[512..], &[]));
    }
}

#[test]
fn a_stored_parameter_outside_0_to_1_clamps_and_not_a_number_keeps_the_default() {
    let level = |value: f64| {
        let (mut host, _) = build_live(&probe("test.pprobe", value), RATE);
        ends(&mut host, 1)[0]
    };
    let (inf, nan) = (f64::INFINITY, f64::NAN);
    let stored = [1e39, -1e39, 1e30, inf, -inf, 0.5, nan];
    assert_eq!(stored.map(level), [1.0, 0.0, 1.0, 1.0, 0.0, 0.5, 0.25]);
}

#[test]
fn the_map_resolves_live_leaf_keys_and_exposed_aliases_only() {
    let mut graph = flat(
        vec![
            node(1, "test.pprobe"),
            node(2, "test.fixed"),
            node(3, "test.gain"),
        ],
        vec![],
    );
    let key = |node, key: &str| FlatKey {
        node,
        key: key.into(),
    };
    graph.aliases = vec![
        (key(900, "level"), key(1, "p")),
        (key(900, "level"), key(3, "g")),
        (key(901, "frozen"), key(2, "p")),
        (key(902, "ghost"), key(1, "none")),
        (key(903, "lost"), key(77, "p")),
    ];
    let built = GraphPlan::build(&graph, &registry(), RATE);
    let map = &built.live.map;
    let (p, g) = (map.slot(1, "p"), map.slot(3, "g"));
    assert!(p.is_some() && g.is_some() && p != g);
    assert_eq!(map.slot(900, "level"), p);
    assert_eq!((map.slot(2, "p"), map.slot(901, "frozen")), (None, None));
    assert_eq!(
        (map.slot(1, "out"), map.slot(5, "p"), map.slot(900, "p")),
        (None, None, None)
    );
    assert_eq!(
        (map.slot(902, "ghost"), map.slot(903, "lost")),
        (None, None)
    );
    let unknown = |node, key: &str| GraphDiag::UnknownKey {
        node,
        key: key.into(),
    };
    assert_eq!(built.diagnostics, [unknown(1, "none"), unknown(77, "p")]);
}

#[test]
fn a_hostile_bank_write_is_ignored_or_clamped() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    let target = slot(&live, 1, "p");
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        live.bank.set(target, value);
    }
    live.bank.set(u32::MAX, 0.5);
    live.bank.set(target + 1, 0.5);
    assert_eq!(ends(&mut host, 2), [0.25, 0.25]);
    live.bank.set(target, 7.0);
    assert!(ends(&mut host, 20).last() == Some(&1.0));
    live.bank.set(target, -3.0);
    assert!(ends(&mut host, 20).last() == Some(&0.0));
    for rate in [0, 1, 8_000, u32::MAX] {
        let (mut host, live) = build_live(&probe("test.pprobe", 0.25), rate);
        live.bank.set(slot(&live, 1, "p"), 1.0);
        assert!(
            ends(&mut host, 3).iter().all(|v| (0.25..=1.0).contains(v)),
            "rate {rate}"
        );
    }
}

#[test]
fn a_writer_thread_never_loses_the_final_value() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.25), RATE);
    let target = slot(&live, 1, "p");
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut rng = SplitMix64(5);
            for _ in 0..200_000 {
                live.bank.set(target, rng.signal().abs());
            }
            live.bank.set(target, 0.8);
            done.store(true, Ordering::Release);
        });
        while !done.load(Ordering::Acquire) {
            period(&mut host);
        }
    });
    assert_eq!(ends(&mut host, 30).last(), Some(&0.8));
}

#[test]
fn bank_writes_reach_slots_in_every_word_of_the_dirty_bitmap() {
    let ids = [1u64, 64, 65, 66, 128, 129, 150];
    let nodes = (1..=150).map(|id| node(id, "test.pprobe")).collect();
    let wires = ids
        .iter()
        .map(|&id| wire(id, (Some(id), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0))
        .collect();
    let (mut host, live) = build_live(&flat(nodes, wires), RATE);
    let mut expected = ids.len() as f32 * 0.25;
    for id in ids {
        live.bank.set(slot(&live, id, "p"), 1.0);
        expected += 0.75;
        assert_eq!(ends(&mut host, 14)[13], expected, "node {id}");
    }
}

#[test]
fn the_slew_step_follows_the_length_of_a_cut_period() {
    let (mut host, live) = build_live(&probe("test.pprobe", 0.0), RATE);
    live.bank.set(slot(&live, 1, "p"), 1.0);
    host.seek(13);
    let out = host.render(&[[0.0; 2]; 51], &[], &[19, 32]);
    let full_scale = f64::from(RATE) * 0.01;
    assert!((f64::from(out[18][0]) - 19.0 / full_scale).abs() < 1e-6);
    assert!((f64::from(out[50][0]) - 51.0 / full_scale).abs() < 1e-6);
}
