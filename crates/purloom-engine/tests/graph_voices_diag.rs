mod graph_common;
mod graph_voices_common;

use graph_voices_common::{
    flat, host, instrument, link, logged, logging, node, notes, off, on, out, poly, registry,
    render_mono, trigger, wire, with, ROOT,
};
use purloom_engine::{FlatGraph, FlatNode, FlatWire, GraphDiag, GraphPlan, ROOT_AUDIO_OUT};

fn diagnose(graph: &FlatGraph) -> Vec<GraphDiag> {
    GraphPlan::build(graph, &registry(), 48_000).diagnostics
}

fn play(graph: &FlatGraph, events: &[purloom_devices::Event], frames: usize) -> Vec<f32> {
    render_mono(&mut host(graph, 48_000), events, frames, frames)
}

#[test]
fn a_voice_wire_into_a_global_node_is_voice_into_global_and_is_skipped() {
    let graph = flat(
        vec![
            poly(1, 2),
            node(2, "vt.glob"),
            node(3, "vt.vrelay"),
            node(4, "vt.relay"),
        ],
        vec![
            notes(1, 1, "ev"),
            link(10, (1, "gate"), (2, "in")),
            link(11, (1, "vel"), (2, "g")),
            link(12, (1, "pitch"), (3, "c")),
            link(13, (3, "out"), (4, "ev")),
            out(14, 2),
        ],
    );
    let wires = [10, 11, 13].map(|wire| GraphDiag::VoiceIntoGlobal { wire });
    assert_eq!(diagnose(&graph), wires);
    let heard = play(&graph, &[on(0, 1, 60)], 64);
    assert!(heard.iter().all(|x| *x == 0.0));
}

#[test]
fn a_control_wire_from_a_voice_into_a_reduce_module_is_voice_into_global_and_is_skipped() {
    let graph = flat(
        vec![poly(1, 2), node(2, "vt.sum1")],
        vec![
            notes(1, 1, "ev"),
            link(10, (1, "pitch"), (2, "in")),
            out(11, 2),
        ],
    );
    assert_eq!(diagnose(&graph), [GraphDiag::VoiceIntoGlobal { wire: 10 }]);
    assert!(play(&graph, &[on(0, 1, 60)], 64).iter().all(|x| *x == 0.0));
}

#[test]
fn voices_cross_through_a_reduce_module_exactly_like_the_root_sum() {
    let direct = instrument(poly(1, 4), 0.9, 0.0);
    let mut reduced = instrument(poly(1, 4), 0.9, 0.0);
    reduced.nodes.push(node(9, "vt.sum"));
    reduced.wires.retain(|w| w.id != 15);
    reduced.wires.push(link(16, (3, "out"), (9, "in")));
    reduced.wires.push(out(17, 9));
    assert_eq!(diagnose(&reduced), []);
    let events = [on(3, 1, 60), on(40, 2, 64), on(41, 3, 67), off(90, 2)];
    let (a, b) = (play(&direct, &events, 256), play(&reduced, &events, 256));
    assert!(a.iter().any(|x| *x != 0.0));
    assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
}

#[test]
fn a_node_with_wires_from_two_regions_keeps_the_first_and_skips_the_later_wire() {
    let graph = flat(
        vec![poly(1, 2), poly(2, 2), node(3, "vt.dc")],
        vec![
            notes(1, 1, "ev"),
            notes(2, 2, "ev"),
            link(10, (1, "gate"), (3, "gate")),
            wire(11, (Some(2), "pitch"), (Some(3), "lvl"), 0.01),
            out(12, 3),
        ],
    );
    assert_eq!(diagnose(&graph), [GraphDiag::RegionConflict { node: 3 }]);
    assert!(play(&graph, &[on(0, 1, 60)], 64).iter().all(|x| *x == 0.0));
}

#[test]
fn the_cost_is_global_nodes_plus_voices_times_voice_nodes() {
    let build = |dcs: u64| {
        let mut nodes = vec![poly(1, 64)];
        let mut wires = vec![notes(1, 1, "ev")];
        for i in 0..dcs {
            nodes.push(node(100 + i, "vt.dc"));
            wires.push(link(10 + i, (1, "gate"), (100 + i, "gate")));
        }
        flat(nodes, wires)
    };
    assert_eq!(diagnose(&build(31)), []);
    assert_eq!(diagnose(&build(32)), [GraphDiag::TooLarge("cost")]);
    let mut over = build(31);
    over.nodes.push(node(900, "vt.glob"));
    assert_eq!(diagnose(&over), [GraphDiag::TooLarge("cost")]);
}

#[test]
fn state_bytes_count_once_per_voice_instance_and_the_tail_is_the_longest_not_the_sum() {
    let big = |voices| {
        let wire = link(10, (1, "gate"), (2, "gate"));
        flat(vec![poly(1, voices), node(2, "vt.big")], vec![wire])
    };
    assert_eq!(diagnose(&big(8)), []);
    assert_eq!(diagnose(&big(64)), [GraphDiag::TooLarge("bytes")]);
    let graph = instrument(poly(1, 8), 0.9, 300.0);
    assert_eq!(
        GraphPlan::build(&graph, &registry(), 48_000)
            .plan
            .tail_frames(),
        300
    );
}

#[test]
fn global_audio_and_control_values_are_broadcast_to_every_active_voice() {
    let graph = flat(
        vec![
            poly(1, 4),
            node(2, "vt.vca"),
            with(node(3, "vt.asrc"), "v", 0.0625),
            with(node(4, "vt.csrc"), "v", 0.125),
            node(5, "vt.dc"),
        ],
        vec![
            notes(1, 1, "ev"),
            link(2, (3, "out"), (2, "in")),
            link(3, (1, "gate"), (2, "gate")),
            link(4, (1, "gate"), (5, "gate")),
            link(5, (4, "out"), (5, "lvl")),
            out(6, 2),
            out(7, 5),
        ],
    );
    let heard = play(&graph, &[on(40, 1, 60), on(50, 2, 61), on(60, 3, 62)], 200);
    assert_eq!(heard[39], 0.0);
    assert!((heard[45] - (0.25 + 0.5)).abs() < 1e-6);
    assert!((heard[55] - 2.0 * (0.25 + 0.5)).abs() < 1e-6);
    assert!((heard[150] - 3.0 * (0.25 + 0.5)).abs() < 1e-6);
}

#[test]
fn trigger_events_are_broadcast_and_note_events_go_through_the_allocator() {
    let graph = {
        let mut graph = instrument(logging(201, 3), 0.9, 0.0);
        graph.nodes.push(node(300, "vt.trig"));
        graph.wires.push(link(300, (300, "out"), (201, "ev")));
        graph
    };
    let mut host = host(&graph, 48_000);
    let events = [on(10, 1, 60), on(20, 2, 62), trigger(25), off(100, 1)];
    render_mono(&mut host, &events, 200, 200);
    let rows = logged(201);
    let voices_of = |what: &str| -> Vec<u16> {
        let mut seen: Vec<u16> = rows.iter().filter(|r| r.2 == what).map(|r| r.1).collect();
        seen.sort_unstable();
        seen.dedup();
        seen
    };
    assert_eq!(voices_of("on"), [0, 1]);
    assert_eq!(voices_of("off"), [0]);
    assert_eq!(voices_of("other"), [0, 1]);
}

#[test]
fn notes_relayed_by_a_global_module_reach_the_allocator_one_period_later() {
    let graph = {
        let mut graph = instrument(logging(401, 3), 0.9, 0.0);
        graph.nodes.push(node(500, "vt.relay"));
        graph.wires.retain(|w| w.id != 4010);
        graph.wires.push(notes(500, 500, "ev"));
        graph.wires.push(link(501, (500, "out"), (401, "ev")));
        graph
    };
    let mut host = host(&graph, 48_000);
    render_mono(
        &mut host,
        &[on(40, 1, 60), on(41, 2, 62), off(70, 1)],
        200,
        200,
    );
    let rows: Vec<_> = logged(401)
        .iter()
        .map(|r| (r.1, r.2, r.3, r.4, r.5))
        .collect();
    let expected = [
        (0, "on", 40, 1.0, 96.0),
        (1, "on", 41, 2.0, 96.0),
        (0, "off", 128, 1.0, 128.0),
    ];
    assert_eq!(rows, expected);
}

#[test]
fn a_relayed_event_dated_ahead_reaches_the_allocator_at_the_period_start() {
    let graph = {
        let mut graph = instrument(logging(901, 3), 0.9, 0.0);
        graph.nodes.push(node(500, "vt.ahead"));
        graph.wires.retain(|w| w.id != 9010);
        graph.wires.push(notes(500, 500, "ev"));
        graph.wires.push(link(501, (500, "out"), (901, "ev")));
        graph
    };
    render_mono(&mut host(&graph, 48_000), &[on(40, 1, 60)], 200, 200);
    let rows: Vec<_> = logged(901)
        .iter()
        .map(|r| (r.1, r.2, r.3, r.4, r.5))
        .collect();
    assert_eq!(rows, [(0, "on", 96, 1.0, 96.0)]);
}

#[test]
fn event_wires_between_region_nodes_link_the_same_voice_with_one_period_per_hop() {
    let graph = {
        let mut graph = instrument(poly(1, 3), 1.0, 2_000.0);
        graph
            .nodes
            .extend([node(4, "vt.vrelay"), node(5, "vt.vrelay"), logging(801, 3)]);
        graph.wires.extend([
            notes(20, 4, "ev"),
            link(21, (1, "pitch"), (4, "c")),
            link(22, (4, "out"), (5, "ev")),
            link(23, (5, "out"), (801, "ev")),
        ]);
        graph
    };
    assert_eq!(diagnose(&graph), []);
    let events = [on(5, 1, 60), on(6, 2, 62), on(7, 3, 64), off(70, 2)];
    render_mono(&mut host(&graph, 48_000), &events, 300, 300);
    let rows: Vec<_> = logged(801)
        .iter()
        .map(|r| (r.1, r.2, r.3, r.4, r.5))
        .collect();
    let expected = [
        (0, "on", 5, 1.0, 96.0),
        (1, "on", 6, 2.0, 96.0),
        (2, "on", 7, 3.0, 96.0),
        (1, "off", 70, 2.0, 160.0),
    ];
    assert_eq!(rows, expected);
}

fn dc_voice() -> (Vec<FlatNode>, Vec<FlatWire>) {
    let nodes = vec![poly(1, 1), node(2, "vt.dc")];
    let wires = vec![
        notes(1, 1, "ev"),
        link(2, (1, "gate"), (2, "gate")),
        wire(3, (Some(1), "pitch"), (Some(2), "lvl"), 0.01),
    ];
    (nodes, wires)
}

fn to_root(from: u64, amount: f32) -> FlatWire {
    wire(90, (Some(from), "out"), (ROOT, ROOT_AUDIO_OUT), amount)
}

fn assert_fade(graph: &FlatGraph, full: [f32; 2], restarted: [f32; 2]) {
    let mut player = host(graph, 48_000);
    let events = [on(10, 1, 50), on(100, 2, 70)];
    let heard = player.render(&vec![[0.0; 2]; 200], &events, &[200]);
    let close = |at: usize, expected: [f32; 2]| {
        let [a, b] = heard[at];
        assert!(
            (a - expected[0]).abs() < 1e-6 && (b - expected[1]).abs() < 1e-6,
            "frame {at}"
        );
    };
    close(99, full);
    for k in 0..64usize {
        let gain = (63 - k) as f32 / 64.0;
        close(100 + k, [full[0] * gain, full[1] * gain]);
    }
    close(164, restarted);
}

#[test]
fn the_steal_fade_scales_both_channels_and_the_wire_amount_on_every_crossing_conversion() {
    let (mut nodes, mut wires) = dc_voice();
    nodes.push(node(3, "vt.wide"));
    wires.extend([link(4, (2, "out"), (3, "in")), to_root(3, 0.5)]);
    assert_fade(&flat(nodes, wires), [0.25, -0.125], [0.35, -0.175]);
    let (mut nodes, mut wires) = dc_voice();
    nodes.extend([node(3, "vt.wide"), node(4, "vt.sum1")]);
    wires.extend([
        link(4, (2, "out"), (3, "in")),
        wire(5, (Some(3), "out"), (Some(4), "in"), 0.5),
        to_root(4, 1.0),
    ]);
    assert_fade(&flat(nodes, wires), [0.0625, 0.0625], [0.0875, 0.0875]);
    let (nodes, mut wires) = dc_voice();
    wires.push(to_root(2, 0.25));
    assert_fade(&flat(nodes, wires), [0.125, 0.125], [0.175, 0.175]);
}

#[test]
fn the_voices_parameter_sizes_the_region_and_free_voices_cost_nothing() {
    for (voices, expected) in [(1, 1), (5, 5), (64, 64)] {
        let mut host = host(&instrument(poly(1, voices), 0.9, 0.0), 48_000);
        let events: Vec<_> = (0..100).map(|i| on(i, 1 + i as u64, 40)).collect();
        render_mono(&mut host, &events, 128, 128);
        assert_eq!(host.plan.stats().max_active_voices, expected);
    }
    let default = instrument(node(1, "vt.note"), 0.9, 0.0);
    let mut host = host(&default, 48_000);
    let events: Vec<_> = (0..20).map(|i| on(i, 1 + i as u64, 40)).collect();
    render_mono(&mut host, &events, 64, 64);
    assert_eq!(host.plan.stats().max_active_voices, 8);
    let mut idle = graph_voices_common::host(&instrument(poly(1, 8), 0.9, 0.0), 48_000);
    render_mono(&mut idle, &[], 64, 32);
    assert_eq!(idle.plan.stats().module_calls, 0);
    render_mono(&mut idle, &[on(64, 1, 60)], 32, 32);
    assert_eq!(idle.plan.stats().module_calls, 3);
}

#[test]
fn an_either_node_without_a_region_wire_stays_global_with_one_instance() {
    let mut host = host(&flat(vec![node(1, "vt.dc")], vec![out(1, 1)]), 48_000);
    render_mono(&mut host, &[], 32, 32);
    assert_eq!(host.plan.stats().module_calls, 1);
}

#[test]
fn a_live_parameter_is_one_slot_for_every_voice() {
    let graph = instrument(poly(1, 4), 0.9, 0.0);
    let built = GraphPlan::build(&graph, &registry(), 48_000);
    let slot = built.live.map.slot(3, "amp").unwrap();
    let mut host = graph_voices_common::Host::new(built.plan, 48_000);
    let events = [on(0, 1, 60), on(0, 2, 40)];
    let before = render_mono(&mut host, &events, 64, 64);
    built.live.bank.set(slot, 0.5);
    let after = render_mono(&mut host, &[], 512, 512);
    assert!((before[63] - 1.0).abs() < 1e-6);
    assert!((after[511] - 0.5).abs() < 1e-6);
}

#[test]
fn a_voice_started_after_a_parameter_change_uses_the_new_value() {
    let graph = instrument(poly(1, 4), 0.9, 0.0);
    let built = GraphPlan::build(&graph, &registry(), 48_000);
    let slot = built.live.map.slot(3, "amp").unwrap();
    let mut host = graph_voices_common::Host::new(built.plan, 48_000);
    built.live.bank.set(slot, 0.25);
    render_mono(&mut host, &[], 1_000, 1_000);
    let heard = render_mono(&mut host, &[on(1_000, 1, 60)], 100, 100);
    assert!((heard[50] - 0.15).abs() < 1e-6);
}
