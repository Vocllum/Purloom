mod graph_common;

use graph_common::{
    bits, build, build_live, fixed, flat, node, noise, registry, render, silence, stereo_id,
    through, to_out, wire, with, FRAMES, RATE, ROOT, SINK,
};
use purloom_engine::{BeatMap, BeatSegment, FlatGraph, GraphPlan, ROOT_AUDIO_IN, ROOT_AUDIO_OUT};

fn left(out: &[[f32; 2]]) -> Vec<f32> {
    out.iter().map(|s| s[0]).collect()
}

fn ramp(from: f64, to: f64, offset: usize, length: usize, i: usize) -> f32 {
    let step = (offset + i + 1).min(length) as f64;
    (from + (to - from) * step / length as f64) as f32
}

#[test]
fn a_root_audio_in_to_audio_out_wire_is_a_bit_equal_pass_through() {
    let graph = flat(
        vec![],
        vec![wire(1, (ROOT, ROOT_AUDIO_IN), (ROOT, ROOT_AUDIO_OUT), 1.0)],
    );
    let input = noise(1, 1000);
    for block in [1, 7, 100, 1000] {
        assert_eq!(render(&graph, &input, block), input, "block {block}");
    }
}

#[test]
fn a_diamond_runs_its_branches_before_the_join_and_sums_in_wire_order() {
    let source = stereo_id(0.5, -0.25);
    let graph = flat(
        vec![
            node(source, "test.stereo"),
            with(node(2, "test.gain"), "g", 0.125),
            with(node(3, "test.gain"), "g", 0.5),
            node(4, "test.pass2"),
        ],
        vec![
            wire(5, (Some(4), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(4, (Some(3), "out"), (Some(4), "in"), 1.0),
            wire(3, (Some(2), "out"), (Some(4), "in"), 1.0),
            wire(2, (Some(source), "out"), (Some(3), "in"), 1.0),
            wire(1, (Some(source), "out"), (Some(2), "in"), 1.0),
        ],
    );
    let out = render(&graph, &silence(96), 32);
    assert!(out.iter().all(|s| *s == [0.25 + 1.0, -0.125 + -0.5]));
}

fn fan_in_graph(order: [u64; 3]) -> FlatGraph {
    let values = [1.0e8f32, 1.0, -1.0e8];
    let nodes = values
        .iter()
        .map(|v| node(bits(*v), "test.const"))
        .collect();
    let mut wires = vec![wire(9, (Some(7), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0)];
    for (value, wire_id) in values.iter().zip(order) {
        wires.push(wire(
            wire_id,
            (Some(bits(*value)), "out"),
            (Some(7), "in"),
            1.0,
        ));
    }
    wires.reverse();
    let mut graph = flat(nodes, wires);
    graph.nodes.push(node(7, "test.pass1"));
    graph
}

#[test]
fn fan_in_sums_in_wire_id_order_whatever_the_order_of_the_lists() {
    let values = [1.0e8f32, 1.0, -1.0e8];
    for order in [[1, 2, 3], [1, 3, 2], [3, 1, 2], [2, 3, 1]] {
        let mut ranked: Vec<(u64, f32)> = order.into_iter().zip(values).collect();
        ranked.sort_by_key(|(wire_id, _)| *wire_id);
        let expected = ranked.iter().fold(0.0f32, |sum, (_, value)| sum + value);
        let out = render(&fan_in_graph(order), &silence(64), 64);
        assert!(
            out.iter().all(|s| s[0] == expected && s[1] == expected),
            "{order:?}"
        );
    }
    let sums: Vec<f32> = [[1, 2, 3], [1, 3, 2]]
        .into_iter()
        .map(|order| render(&fan_in_graph(order), &silence(32), 32)[0][0])
        .collect();
    assert_eq!(sums, [0.0, 1.0]);
}

#[test]
fn fan_out_copies_one_output_to_every_destination() {
    let source = stereo_id(0.5, -0.25);
    let mut nodes = vec![node(source, "test.stereo")];
    let mut wires = Vec::new();
    for (k, id) in [11u64, 12, 13].into_iter().enumerate() {
        nodes.push(node(id, "test.pass2"));
        wires.push(wire(
            10 + k as u64,
            (Some(source), "out"),
            (Some(id), "in"),
            1.0,
        ));
        wires.push(wire(
            20 + k as u64,
            (Some(id), "out"),
            (ROOT, ROOT_AUDIO_OUT),
            1.0,
        ));
    }
    let out = render(&flat(nodes, wires), &silence(64), 7);
    assert!(out.iter().all(|s| *s == [1.5, -0.75]));
}

#[test]
fn nodes_without_wires_still_run_once_per_period_or_segment() {
    let graph = flat(vec![node(1, "test.counter"), node(2, "test.tail")], vec![]);
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&noise(2, 320), &[], &fixed(320, 320));
    assert_eq!(out, silence(320));
    assert_eq!(host.plan.stats().module_calls, 10 + 10);
    assert_eq!(host.plan.stats().sanitized, 0);
}

#[test]
fn a_wire_amount_scales_clamps_to_one_and_is_zero_when_not_finite() {
    let graph = |amount| {
        let wire = wire(1, (Some(bits(0.5)), "out"), (ROOT, ROOT_AUDIO_OUT), amount);
        flat(vec![node(bits(0.5), "test.const")], vec![wire])
    };
    let (inf, nan) = (f32::INFINITY, f32::NAN);
    let cases = [(0.5, 0.25), (-1.0, -0.5), (7.0, 0.5), (-7.0, -0.5)];
    for (amount, expected) in cases
        .into_iter()
        .chain([(nan, 0.0), (inf, 0.0), (-inf, 0.0)])
    {
        let out = render(&graph(amount), &silence(32), 32);
        assert!(out.iter().all(|s| s[0] == expected), "{amount}");
    }
}

#[test]
fn a_wire_amount_multiplies_after_each_conversion_and_on_each_port_domain() {
    let a = -0.5f32;
    let (stereo, half, quarter) = (stereo_id(0.5, -0.25), bits(0.5), bits(0.25));
    let mut fan = through(node(half, "test.cconst"), "test.cprobe", "c", 1.0);
    fan.nodes.push(node(quarter, "test.cconst"));
    fan.wires
        .push(wire(3, (Some(quarter), "out"), (Some(SINK), "c"), a));
    let cases = [
        (
            through(node(stereo, "test.stereo"), "test.pass2", "in", a),
            [0.5 * a, -0.25 * a],
        ),
        (
            through(node(half, "test.const"), "test.pass2", "in", a),
            [0.5 * a; 2],
        ),
        (
            through(node(half, "test.const"), "test.pass1", "in", a),
            [0.5 * a; 2],
        ),
        (
            through(node(stereo, "test.stereo"), "test.pass1", "in", a),
            [0.125 * a; 2],
        ),
        (
            through(node(half, "test.cconst"), "test.pass1", "in", a),
            [0.5 * a; 2],
        ),
        (
            through(node(half, "test.cconst"), "test.cprobe", "c", a),
            [0.5 * a; 2],
        ),
        (
            through(node(half, "test.const"), "test.cprobe", "c", a),
            [0.5 * a; 2],
        ),
        (fan, [0.5 + 0.25 * a; 2]),
    ];
    for (n, (graph, expected)) in cases.into_iter().enumerate() {
        let out = render(&graph, &silence(3 * FRAMES), 32);
        assert_eq!(out[3 * FRAMES - 1], expected, "case {n}");
    }
    let counting = through(node(1, "test.counter"), "test.cprobe", "c", a);
    let out = render(&counting, &silence(3 * FRAMES), 32);
    assert_eq!(
        (out[2 * FRAMES][0], out[3 * FRAMES - 1][0]),
        (65.0 * a, 96.0 * a)
    );
}

#[test]
fn a_control_into_an_audio_input_ramps_across_each_period() {
    let graph = flat(
        vec![node(1, "test.beat"), node(2, "test.pass1")],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let out = left(&render(&graph, &silence(5 * FRAMES), 7));
    let saw = |period: usize| ((period + 1) as f64 * FRAMES as f64 * 2.0 / f64::from(RATE)).fract();
    for period in 0..5 {
        let from = if period == 0 { saw(0) } else { saw(period - 1) };
        for i in 0..FRAMES {
            let expected = ramp(from, saw(period), 0, FRAMES, i);
            assert!(
                (out[period * FRAMES + i] - expected).abs() < 1e-6,
                "{period} {i}"
            );
        }
    }
}

#[test]
fn an_audio_output_sampled_into_a_control_input_lags_by_one_period() {
    let graph = flat(
        vec![node(bits(0.5), "test.const"), node(2, "test.cprobe")],
        vec![
            wire(1, (Some(bits(0.5)), "out"), (Some(2), "c"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let out = left(&render(&graph, &silence(3 * FRAMES), 32));
    assert!(out[..FRAMES].iter().all(|x| *x == 0.0));
    for i in 0..FRAMES {
        assert_eq!(out[FRAMES + i], ramp(0.0, 0.5, 0, FRAMES, i));
    }
    assert!(out[2 * FRAMES..].iter().all(|x| *x == 0.5));
}

#[test]
fn the_unbounded_math_case_is_clamped_once_by_the_sink() {
    let (a, b) = (bits(0.75), bits(0.75) | (1 << 32));
    let mut nodes = vec![node(a, "test.cconst"), node(b, "test.cconst")];
    nodes.push(with(node(3, "test.cmath"), "scale", 0.125));
    nodes.push(with(node(4, "test.pprobe"), "p", 0.0));
    nodes.push(node(5, "test.cprobe"));
    let wires = vec![
        wire(1, (Some(a), "out"), (Some(3), "a"), 1.0),
        wire(2, (Some(b), "out"), (Some(3), "b"), 1.0),
        wire(3, (Some(3), "out"), (Some(4), "p"), 1.0),
        wire(4, (Some(3), "out"), (Some(5), "c"), 1.0),
        wire(5, (Some(4), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        wire(6, (Some(5), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
    ];
    let out = left(&render(&flat(nodes, wires), &silence(2 * FRAMES), 32));
    assert_eq!(out[FRAMES], 0.75 + 0.75);
}

#[test]
fn a_reduce_module_copies_its_first_audio_input_repeating_a_mono_one_and_is_never_called() {
    let cases = [
        (bits(0.5), "test.const", "test.reduce", [0.5, 0.5]),
        (bits(0.375), "test.const", "test.reduce12", [0.375, 0.375]),
        (
            stereo_id(0.5, -0.25),
            "test.stereo",
            "test.reduce21",
            [0.5, 0.5],
        ),
    ];
    for (source, from, kind, expected) in cases {
        let graph = through(node(source, from), kind, "in", 1.0);
        let mut host = build(&graph, &registry(), RATE);
        assert_eq!(host.render(&silence(32), &[], &[32])[31], expected);
        assert_eq!(host.plan.stats().module_calls, 1);
    }
}

#[test]
fn an_input_port_with_a_fallback_reads_its_parameter_only_while_unwired() {
    let (gain, level) = (node(2, "test.fbk"), bits(0.25));
    let unwired = flat(vec![with(gain.clone(), "gain", 0.375)], to_out(1, 2, "out"));
    assert!(render(&unwired, &silence(64), 64)
        .iter()
        .all(|s| s[0] == 0.75));
    let (mut host, live) = build_live(&unwired, RATE);
    live.bank.set(live.map.slot(2, "gain").unwrap(), 1.0);
    let moving = host.render(&silence(2 * FRAMES), &[], &[2 * FRAMES]);
    let step = FRAMES as f64 / (f64::from(RATE) * 0.01);
    let value = |k: f64| 2.0 * (0.375 + k * step);
    for i in 0..FRAMES {
        let expected = value(1.0) + (value(2.0) - value(1.0)) * (i + 1) as f64 / FRAMES as f64;
        assert!(
            (f64::from(moving[FRAMES + i][0]) - expected).abs() < 1e-5,
            "{i}"
        );
    }
    let wires = [
        to_out(1, 2, "out"),
        vec![wire(2, (Some(level), "out"), (Some(2), "gain"), 1.0)],
    ]
    .concat();
    let wired = flat(
        vec![with(gain, "gain", 0.375), node(level, "test.const")],
        wires,
    );
    assert!(render(&wired, &silence(64), 64)
        .iter()
        .all(|s| s[0] == 0.25));
}

#[test]
fn a_control_port_with_a_fallback_reads_its_parameter_while_unwired() {
    let graph = flat(
        vec![with(node(2, "test.cfb"), "v", 0.75), node(3, "test.cprobe")],
        vec![
            wire(1, (Some(2), "out"), (Some(3), "c"), 1.0),
            wire(2, (Some(3), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    assert!(render(&graph, &silence(64), 64).iter().all(|s| s[0] == 2.0));
}

#[test]
fn explicit_ports_are_unclamped_and_a_parameter_sink_clamps_once() {
    let big = bits(2.5);
    let nodes = vec![
        node(big, "test.cconst"),
        with(node(2, "test.cfb"), "v", 0.0),
        node(3, "test.cprobe"),
        with(node(4, "test.pprobe"), "p", 0.25),
        with(node(5, "test.pprobe"), "p", 0.25),
    ];
    let wires = vec![
        wire(1, (Some(big), "out"), (Some(2), "v"), 1.0),
        wire(2, (Some(2), "out"), (Some(3), "c"), 1.0),
        wire(3, (Some(3), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        wire(4, (Some(big), "out"), (Some(4), "p"), 1.0),
        wire(5, (Some(4), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        wire(6, (Some(big), "out"), (Some(5), "p"), 0.5),
        wire(7, (Some(5), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
    ];
    let out = left(&render(&flat(nodes, wires), &silence(2 * FRAMES), 32));
    assert_eq!(out[FRAMES], 2.5 + 1.0 + 0.75);
}

#[test]
fn nodes_run_in_kahn_order_with_ties_broken_by_id() {
    let ids = [1004, 1002, 1001, 1003];
    let graph = flat(
        ids.iter().map(|id| node(*id, "test.logger")).collect(),
        vec![wire(1, (Some(1004), "out"), (Some(1002), "c"), 1.0)],
    );
    let mut host = build(&graph, &registry(), RATE);
    host.render(&silence(32), &[], &[32]);
    assert_eq!(graph_common::logged(&ids), [1001, 1003, 1004, 1002]);
}

#[test]
fn a_module_is_built_with_the_rate_and_the_parameter_values_of_its_node() {
    let graph = flat(
        vec![with(node(1, "test.built"), "p", 0.5)],
        to_out(1, 1, "out"),
    );
    for rate in [44_100, 48_000, 96_000] {
        let out = build(&graph, &registry(), rate).render(&silence(32), &[], &[32]);
        assert!(out.iter().all(|s| *s == [rate as f32, 4.0]), "rate {rate}");
    }
}

#[test]
fn the_tail_of_a_plan_is_the_longest_path_of_module_tails_over_wires_and_parameters() {
    let tail = |ids: &[u64], links: &[(u64, u64, &str)]| {
        let kind = |id: &u64| {
            if *id == 900 {
                "test.tailp"
            } else {
                "test.tail"
            }
        };
        let wires = (1..)
            .zip(links)
            .map(|(id, (from, to, key))| wire(id, (Some(*from), "out"), (Some(*to), key), 1.0));
        let nodes = ids.iter().map(|id| node(*id, kind(id))).collect();
        let plan = GraphPlan::build(&flat(nodes, wires.collect()), &registry(), RATE).plan;
        plan.tail_frames()
    };
    assert_eq!(tail(&[100, 200, 50], &[(100, 200, "in")]), 300);
    assert_eq!(
        tail(&[100, 400, 50], &[(100, 50, "in"), (400, 50, "in")]),
        450
    );
    assert_eq!(tail(&[300, 900], &[(300, 900, "p")]), 1200);
}

#[test]
fn a_beat_map_orders_its_segments_extends_the_first_backwards_and_stays_finite() {
    let segment = |frame, beats, per_frame| BeatSegment {
        frame,
        beats,
        per_frame,
    };
    let jump = segment(3000, 8.5, 0.001);
    let map = BeatMap::new(vec![
        jump,
        segment(0, 0.0, 0.004),
        segment(1000, 4.0, 0.002),
    ]);
    let cases = [
        (-500, -2.0),
        (0, 0.0),
        (999, 3.996),
        (1000, 4.0),
        (2999, 7.998),
        (3000, 8.5),
        (5000, 10.5),
    ];
    for (frame, beats) in cases {
        assert!((map.at(frame) - beats).abs() < 1e-9, "{frame}");
    }
    assert_eq!(BeatMap::new(vec![]).at(123), 0.0);
    let nan = segment(0, f64::NAN, 1.0);
    let broken = BeatMap::new(vec![nan, segment(100, 0.0, f64::INFINITY)]);
    assert_eq!((broken.at(50), broken.at(200)), (0.0, 0.0));
}
