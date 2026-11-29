mod graph_common;

use graph_common::{
    bits, build, build_live, fixed, flat, node, noise, note_off, note_on, random_sizes, registry,
    silence, through, to_out, wire, with, FRAMES, ROOT,
};
use purloom_devices::{Event, EventKind};
use purloom_engine::{
    FlatGraph, GraphPlan, LaneTable, PlanPoint, RunAt, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};

const TOTAL: usize = 8000;
const CHUNK: usize = 3584;
const RATES: [u32; 3] = [44_100, 48_000, 96_000];

enum Cut {
    Fixed(usize),
    Random(u64),
}

fn cuts(kind: &Cut, len: usize) -> Vec<usize> {
    match kind {
        Cut::Fixed(size) => fixed(*size, len),
        Cut::Random(seed) => random_sizes(*seed, len, len),
    }
}

fn run(
    graph: &FlatGraph,
    rate: u32,
    cut: &Cut,
    input: &[[f32; 2]],
    events: &[Event],
) -> Vec<[f32; 2]> {
    let mut host = build(graph, &registry(), rate);
    let mut out = Vec::new();
    for chunk in input.chunks(CHUNK) {
        out.extend(host.render(chunk, events, &cuts(cut, chunk.len())));
    }
    out
}

fn audio_chain() -> FlatGraph {
    flat(
        vec![
            node(1, "test.onepole"),
            with(node(2, "test.gain"), "g", 0.125),
        ],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    )
}

fn control_chain() -> FlatGraph {
    flat(
        vec![node(1, "test.beat"), with(node(2, "test.gain"), "g", 0.25)],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(2), "in"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "g"), 0.5),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    )
}

fn event_chain() -> FlatGraph {
    let ev = |from: u64, to: u64, id| wire(id, (Some(from), "out"), (Some(to), "ev"), 1.0);
    flat(
        vec![
            node(1, "test.gate"),
            node(2, "test.cprobe"),
            node(3, "test.evcount"),
            node(4, "test.relay"),
            node(5, "test.gate"),
        ],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(2, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(3, (ROOT, ROOT_NOTES), (Some(3), "ev"), 1.0),
            wire(4, (Some(3), "count"), (Some(2), "c"), 1.0),
            wire(5, (ROOT, ROOT_NOTES), (Some(4), "ev"), 1.0),
            ev(4, 5, 6),
            wire(7, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(8, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(9, (Some(5), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    )
}

fn notes() -> Vec<Event> {
    vec![
        note_on(0, 60, 0.5),
        note_on(5, 62, 0.25),
        note_off(40, 62),
        note_on(64, 64, 0.75),
        note_off(100, 64),
        note_on(3583, 65, 0.5),
        note_off(3584, 65),
        note_on(3600, 67, 0.375),
        note_off(7000, 67),
        note_on(7100, 60, 0.5),
        note_on(7100, 61, 0.125),
    ]
}

fn level(events: &[Event], on_frame: impl Fn(i64) -> i64, n: usize) -> f32 {
    let latest = events
        .iter()
        .filter(|e| on_frame(e.frame) <= n as i64)
        .last();
    latest.map_or(0.0, |e| {
        if e.kind == EventKind::NoteOn {
            e.value
        } else {
            0.0
        }
    })
}

fn lerp(from: f64, to: f64, step: usize, length: usize) -> f64 {
    from + (to - from) * step.min(length) as f64 / length as f64
}

fn audio_chain_oracle(input: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut memory = [0.0f32; 2];
    input
        .iter()
        .map(|x| {
            let mut out = [0.0; 2];
            for ch in 0..2 {
                memory[ch] += 0.25 * (x[ch] - memory[ch]);
                out[ch] = memory[ch] * 0.5;
            }
            out
        })
        .collect()
}

fn control_chain_oracle(input: &[[f32; 2]], rate: u32) -> Vec<[f32; 2]> {
    let gain = |period: usize| {
        let beats = ((period + 1) * FRAMES) as f64 * 2.0 / f64::from(rate);
        4.0 * (0.25 + 0.5 * beats.fract()).clamp(0.0, 1.0)
    };
    let mut out = Vec::new();
    for (n, x) in input.iter().enumerate() {
        let (period, offset) = (n / FRAMES, n % FRAMES);
        let from = gain(period.saturating_sub(1));
        let g = if period == 0 {
            gain(0)
        } else {
            lerp(from, gain(period), offset + 1, FRAMES)
        };
        out.push([(f64::from(x[0]) * g) as f32, (f64::from(x[1]) * g) as f32]);
    }
    out
}

fn event_oracle(input: &[[f32; 2]], events: &[Event]) -> Vec<[f32; 2]> {
    let count = |period: usize| {
        events
            .iter()
            .filter(|e| e.frame <= (period * FRAMES) as i64)
            .count() as f64
    };
    let delayed =
        |frame: i64| (frame + FRAMES as i64 - 1) / FRAMES as i64 * FRAMES as i64 + FRAMES as i64;
    let mut out = Vec::new();
    for (n, x) in input.iter().enumerate() {
        let (period, offset) = (n / FRAMES, n % FRAMES);
        let from = if period == 0 {
            count(0)
        } else {
            count(period - 1)
        };
        let counted = lerp(from, count(period), offset + 1, FRAMES) as f32;
        let (gate, gate2) = (level(events, |f| f, n), level(events, delayed, n));
        out.push([0, 1].map(|ch| ((x[ch] + gate) + counted) + gate2));
    }
    out
}

#[test]
fn every_host_block_size_gives_the_bits_of_one_pass_for_each_graph_and_rate() {
    let input = noise(77, TOTAL);
    let events = notes();
    for rate in RATES {
        for (graph, events) in [
            (audio_chain(), vec![]),
            (control_chain(), vec![]),
            (event_chain(), events.clone()),
        ] {
            let reference = run(&graph, rate, &Cut::Fixed(TOTAL), &input, &events);
            let partitions = [
                Cut::Fixed(1),
                Cut::Fixed(7),
                Cut::Fixed(32),
                Cut::Fixed(64),
                Cut::Fixed(512),
                Cut::Random(5),
                Cut::Random(99),
            ];
            for cut in partitions {
                assert!(
                    run(&graph, rate, &cut, &input, &events) == reference,
                    "rate {rate}"
                );
            }
        }
    }
}

#[test]
fn the_one_pass_output_of_each_graph_matches_an_independent_model() {
    let input = noise(78, TOTAL);
    let chain = run(&audio_chain(), 48_000, &Cut::Fixed(512), &input, &[]);
    assert!(chain == audio_chain_oracle(&input));
    for rate in RATES {
        let out = run(&control_chain(), rate, &Cut::Fixed(64), &input, &[]);
        let model = control_chain_oracle(&input, rate);
        let worst = out
            .iter()
            .zip(&model)
            .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs()]);
        assert!(worst.fold(0.0f32, f32::max) < 1e-5, "rate {rate}");
    }
    let events = notes();
    let out = run(&event_chain(), 48_000, &Cut::Random(3), &input, &events);
    assert!(out == event_oracle(&input, &events));
}

#[test]
fn a_command_at_every_multiple_of_3584_frames_keeps_the_partitions_equal() {
    let (input, events) = (noise(79, TOTAL), notes());
    let play = |cut: &Cut| {
        let mut host = build(&event_chain(), &registry(), 48_000);
        let mut out = Vec::new();
        for (index, chunk) in input.chunks(CHUNK).enumerate() {
            if index > 0 {
                host.plan.release_all();
            }
            out.extend(host.render(chunk, &events, &cuts(cut, chunk.len())));
        }
        out
    };
    let reference = play(&Cut::Fixed(512));
    assert!(reference != run(&event_chain(), 48_000, &Cut::Fixed(512), &input, &events));
    for cut in [
        Cut::Fixed(1),
        Cut::Fixed(7),
        Cut::Fixed(32),
        Cut::Fixed(64),
        Cut::Random(8),
    ] {
        assert!(play(&cut) == reference);
    }
}

#[test]
fn bank_lane_and_swap_commands_at_multiples_of_3584_frames_keep_the_partitions_equal() {
    let input = noise(82, TOTAL);
    let point = |frame, value| PlanPoint {
        frame,
        value,
        hold: false,
        curve: purloom_engine::PlanCurve::Linear,
    };
    let play = |cut: &Cut, commands: bool| {
        let (mut host, live) = build_live(&control_chain(), 48_000);
        let slot = live.map.slot(2, "g").unwrap();
        let mut out = Vec::new();
        for (index, chunk) in input.chunks(CHUNK).enumerate() {
            if commands && index == 1 {
                live.bank.set(slot, 0.8);
            }
            if commands && index == 2 {
                let mut next = GraphPlan::build(&control_chain(), &registry(), 48_000).plan;
                next.adopt(&mut host.plan);
                host.plan = next;
                let points = [point(0, 0.9), point(9000, 0.1)];
                host.plan.set_lane(
                    slot,
                    Some(Box::new(LaneTable {
                        points: points.into(),
                    })),
                );
            }
            out.extend(host.render(chunk, &[], &cuts(cut, chunk.len())));
        }
        out
    };
    let reference = play(&Cut::Fixed(512), true);
    assert!(reference != play(&Cut::Fixed(512), false));
    for cut in [
        Cut::Fixed(1),
        Cut::Fixed(7),
        Cut::Fixed(32),
        Cut::Fixed(64),
        Cut::Random(8),
    ] {
        assert!(play(&cut, true) == reference);
    }
}

fn after_restart(
    graph: &FlatGraph,
    (prefix, position): (usize, i64),
    frames: usize,
    rate: u32,
) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let input = noise(80, frames);
    let mut moved = build(graph, &registry(), rate);
    moved.render(&noise(81, prefix), &[], &fixed(100, prefix));
    moved.seek(position);
    let first = moved.render(&input, &[], &fixed(77, frames));
    let mut fresh = build(graph, &registry(), rate);
    fresh.seek(position);
    (first, fresh.render(&input, &[], &fixed(512, frames)))
}

#[test]
fn after_a_restart_at_p_the_output_equals_a_fresh_plan_started_at_p() {
    let sampled = through(node(bits(0.25), "test.const"), "test.cprobe", "c", 1.0);
    for graph in [control_chain(), sampled] {
        for position in [0, 32, 1000, 5000 + 13, 123_457] {
            for rate in RATES {
                let (moved, fresh) = after_restart(&graph, (3000, position), 700, rate);
                assert!(moved == fresh, "position {position} rate {rate}");
            }
        }
    }
}

#[test]
fn a_period_is_cut_at_the_loop_end_and_the_wrap_restarts_like_a_fresh_start() {
    let rate = 48_000;
    let beats = graph_common::beat_map(rate);
    let mut host = build(&control_chain(), &registry(), rate);
    let (mut l, mut r) = (vec![1.0f32; 100], vec![1.0f32; 100]);
    host.frame = 900;
    host.timeline = 900;
    let at = |restart| RunAt {
        frame: 900,
        timeline: 900,
        playing: true,
        restart,
        anchor_end: 1000,
        beats: &beats,
    };
    host.plan.run(at(true), &[], &mut l, &mut r);
    let gain = |end: i64| {
        4.0 * (0.25 + 0.5 * (end as f64 * 2.0 / f64::from(rate)).fract()).clamp(0.0, 1.0)
    };
    let (from, to) = (gain(992), gain(1000));
    for i in 0..8 {
        let expected = lerp(from, to, i + 1, 8);
        assert!((f64::from(l[92 + i]) - expected).abs() < 1e-5, "{i}");
    }
    assert_eq!(host.plan.stats().module_calls, 4 + 4);
    host.seek(100);
    let wrapped = host.render(&noise(5, 200), &[], &[200]);
    let mut fresh = build(&control_chain(), &registry(), rate);
    fresh.seek(100);
    assert!(wrapped == fresh.render(&noise(5, 200), &[], &[200]));
}

#[test]
fn a_restart_does_not_reset_the_modules() {
    let graph = through(node(1, "test.counter"), "test.cprobe", "c", 1.0);
    let mut host = build(&graph, &registry(), 48_000);
    host.render(&silence(320), &[], &[320]);
    host.seek(1024);
    let out = host.render(&silence(64), &[], &[64]);
    assert_eq!((out[0][0], out[63][0]), (352.0, 384.0));
}

#[test]
fn a_restart_clears_the_value_a_control_output_holds_between_calls() {
    let graph = flat(
        vec![node(1, "test.latch"), node(2, "test.cprobe")],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "c"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let mut host = build(&graph, &registry(), 48_000);
    let held = host.render(&silence(96), &[note_on(5, 60, 0.5)], &[96]);
    assert_eq!((held[63][0], held[95][0]), (0.5, 0.5));
    host.seek(96);
    let after = host.render(&silence(96), &[], &[96]);
    assert!(after.iter().all(|s| *s == [0.0; 2]));
}

#[test]
fn periods_sit_on_multiples_of_32_for_negative_frames_too() {
    let mut host = build(
        &flat(vec![node(1, "test.counter")], vec![]),
        &registry(),
        48_000,
    );
    host.seek(-45);
    host.render(&silence(77), &[], &[77]);
    assert_eq!(host.plan.stats().module_calls, 3);
}

#[test]
fn an_audio_node_gets_the_tick_on_the_first_segment_of_each_period_whatever_the_blocks() {
    let graph = flat(vec![node(1, "test.ticker")], to_out(1, 1, "out"));
    let model = |n: usize| (((n / FRAMES + 1) * FRAMES) as f64 * 2.0 / 48_000.0) as f32;
    for sizes in [
        fixed(1, 200),
        fixed(7, 200),
        fixed(33, 200),
        random_sizes(4, 200, 200),
    ] {
        let out = build(&graph, &registry(), 48_000).render(&silence(200), &[], &sizes);
        let worst = out.iter().enumerate().map(|(n, s)| (s[0] - model(n)).abs());
        assert!(worst.fold(0.0, f32::max) < 1e-6);
    }
}

#[test]
fn a_stopped_transport_keeps_the_grid_running_and_freezes_the_beats() {
    let counter = || {
        flat(
            vec![node(1, "test.counter"), node(2, "test.cprobe")],
            vec![
                wire(1, (Some(1), "out"), (Some(2), "c"), 1.0),
                wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            ],
        )
    };
    let silent = vec![[0.0; 2]; 10 * FRAMES];
    let mut playing = build(&counter(), &registry(), 48_000);
    let mut stopped = build(&counter(), &registry(), 48_000);
    stopped.playing = false;
    let (a, b) = (
        playing.render(&silent, &[], &[320]),
        stopped.render(&silent, &[], &[64, 256]),
    );
    assert!(a == b);
    assert_eq!(a[319][0], 320.0);
    let saw = || {
        let graph = flat(
            vec![node(1, "test.beat"), node(2, "test.cprobe")],
            vec![
                wire(1, (Some(1), "out"), (Some(2), "c"), 1.0),
                wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            ],
        );
        let mut host = build(&graph, &registry(), 48_000);
        host.seek(12_345);
        host
    };
    let mut frozen = saw();
    frozen.playing = false;
    let out = frozen.render(&silent, &[], &[320]);
    let per_frame = 2.0 / 48_000.0f64;
    let beats = 12_345.0 * per_frame;
    assert!(out.iter().all(|s| s[0] == beats.fract() as f32));
    let moving = saw().render(&silent, &[], &[320]);
    assert!(moving[200][0] != moving[0][0]);
}

#[test]
fn an_anchor_at_or_before_the_frame_is_ignored_and_keeps_full_periods() {
    let beats = graph_common::beat_map(48_000);
    let graph = flat(vec![node(1, "test.counter")], vec![]);
    let mut host = build(&graph, &registry(), 48_000);
    let (mut l, mut r) = (vec![0.0f32; 1024], vec![0.0f32; 1024]);
    let at = RunAt {
        frame: 0,
        timeline: 0,
        playing: true,
        restart: true,
        anchor_end: 100,
        beats: &beats,
    };
    host.plan.run(at, &[], &mut l, &mut r);
    assert_eq!(host.plan.stats().module_calls, 4 + 1 + 28);
}
