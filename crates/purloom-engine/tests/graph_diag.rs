mod graph_common;

use graph_common::{
    bits, build, flat, node, noise, note_off, note_on, random_sizes, registry, render, silence,
    to_out, wire, with, Host, SplitMix64, RATE, ROOT,
};
use purloom_devices::WireError;
use purloom_engine::{
    FlatGraph, FlatKey, GraphDiag, GraphPlan, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};

const SHAPES: [(&str, &[&str], &[&str]); 12] = [
    ("test.gain", &["in", "g"], &["out"]),
    ("test.pass2", &["in"], &["out"]),
    ("test.pass1", &["in"], &["out"]),
    ("test.stereo", &[], &["out"]),
    ("test.const", &[], &["out"]),
    ("test.cconst", &[], &["out"]),
    ("test.cprobe", &["c"], &["out"]),
    ("test.cmath", &["a", "b", "scale"], &["out"]),
    ("test.beat", &[], &["out"]),
    ("test.gate", &["ev"], &["out"]),
    ("test.relay", &["ev"], &["out"]),
    ("test.emit", &[], &["out"]),
];

#[test]
fn random_graphs_with_real_wires_build_deterministically_and_ignore_the_block_cut() {
    let mut rng = SplitMix64(0xC0FFEE);
    let events = [note_on(10, 60, 0.5), note_off(130, 60)];
    let (mut loud, mut cyclic, mut refused) = (0, 0, 0);
    for round in 0..60 {
        let picks: Vec<usize> = (0..2 + rng.below(10))
            .map(|_| rng.below(SHAPES.len() as u64) as usize)
            .collect();
        let id = |k: usize| bits((k + 1) as f32 * 0.125);
        let pick = |rng: &mut SplitMix64, source: bool| {
            if rng.below(6) == 0 {
                let roots = [[ROOT_AUDIO_OUT; 2], [ROOT_AUDIO_IN, ROOT_NOTES]];
                return (ROOT, roots[usize::from(source)][rng.below(2) as usize]);
            }
            let k = rng.below(picks.len() as u64) as usize;
            let keys = if source {
                SHAPES[picks[k]].2
            } else {
                SHAPES[picks[k]].1
            };
            let key = keys.get(rng.below(keys.len() as u64 + 1) as usize);
            (Some(id(k)), key.copied().unwrap_or("nokey"))
        };
        let wires = (1..=rng.below(40))
            .map(|w| {
                let (from, to) = (pick(&mut rng, true), pick(&mut rng, false));
                wire(w, from, to, rng.signal() * 2.0)
            })
            .collect();
        let nodes = (picks.iter().enumerate())
            .map(|(k, &shape)| node(id(k), SHAPES[shape].0))
            .collect();
        let graph = flat(nodes, wires);
        let (first, second) = (
            GraphPlan::build(&graph, &registry(), RATE),
            GraphPlan::build(&graph, &registry(), RATE),
        );
        assert_eq!(first.diagnostics, second.diagnostics, "round {round}");
        let input = noise(round, 300);
        let whole = Host::new(first.plan, RATE).render(&input, &events, &[300]);
        let cuts = random_sizes(round, 300, 300);
        let cut = Host::new(second.plan, RATE).render(&input, &events, &cuts);
        assert!(whole == cut, "round {round}");
        assert!(
            whole.iter().flatten().all(|x| x.is_finite()),
            "round {round}"
        );
        loud += usize::from(whole.iter().any(|s| *s != [0.0; 2]));
        let found = |matches: fn(&GraphDiag) -> bool| first.diagnostics.iter().any(matches);
        cyclic += usize::from(found(|d| matches!(d, GraphDiag::Cycle(_))));
        refused += usize::from(found(|d| matches!(d, GraphDiag::BadWire { .. })));
    }
    let reached = loud >= 15 && cyclic >= 8 && refused >= 25;
    assert!(reached, "{loud} {cyclic} {refused}");
}

fn diagnose(graph: &FlatGraph) -> Vec<GraphDiag> {
    GraphPlan::build(graph, &registry(), RATE).diagnostics
}

#[test]
fn an_unknown_module_is_skipped_with_its_wires_and_the_rest_builds() {
    let (known, ghost) = (bits(0.5), 5);
    let mut wires = to_out(1, known, "out");
    wires.extend(to_out(2, ghost, "out"));
    wires.push(wire(3, (Some(known), "out"), (Some(ghost), "in"), 1.0));
    let graph = flat(
        vec![node(known, "test.const"), node(ghost, "test.unknown")],
        wires,
    );
    assert_eq!(diagnose(&graph), [GraphDiag::UnknownModule(ghost)]);
    assert!(render(&graph, &silence(64), 64)
        .iter()
        .all(|s| *s == [0.5, 0.5]));
    let twin = flat(
        vec![node(known, "test.const"), node(known, "test.pass1")],
        to_out(1, known, "out"),
    );
    assert!(diagnose(&twin).is_empty());
    assert!(render(&twin, &silence(32), 32).iter().all(|s| s[0] == 0.5));
    let mut other_version = node(known, "test.const");
    other_version.version = 2;
    let graph = flat(vec![other_version], vec![]);
    assert_eq!(diagnose(&graph), [GraphDiag::UnknownModule(known)]);
}

#[test]
fn unknown_keys_are_reported_for_parameters_wire_ends_and_aliases() {
    let mut graph = flat(
        vec![
            with(node(2, "test.gain"), "nokey", 0.5),
            node(3, "test.pass2"),
        ],
        vec![
            wire(1, (Some(3), "out"), (Some(2), "bogus"), 1.0),
            wire(2, (Some(99), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(3), "out"), (Some(2), "in"), 1.0),
        ],
    );
    let key = |node, key: &str| FlatKey {
        node,
        key: key.into(),
    };
    graph.aliases = vec![
        (key(50, "cut"), key(2, "missing")),
        (key(51, "ok"), key(2, "g")),
    ];
    let unknown = |node, key: &str| GraphDiag::UnknownKey {
        node,
        key: key.into(),
    };
    assert_eq!(
        diagnose(&graph),
        [
            unknown(2, "nokey"),
            unknown(2, "bogus"),
            unknown(99, "out"),
            unknown(2, "missing")
        ]
    );
}

#[test]
fn a_bad_wire_names_which_rule_it_breaks() {
    let (c, other) = (bits(0.5), bits(0.25));
    let graph = flat(
        vec![
            node(c, "test.cconst"),
            node(other, "test.const"),
            node(3, "test.relay"),
            node(4, "test.pass1"),
        ],
        vec![
            wire(1, (Some(4), "in"), (Some(4), "out"), 1.0),
            wire(2, (Some(3), "out"), (Some(4), "in"), 1.0),
            wire(3, (Some(c), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(4, (ROOT, "bogus"), (Some(4), "in"), 1.0),
            wire(5, (ROOT, ROOT_AUDIO_OUT), (Some(4), "in"), 1.0),
            wire(6, (Some(other), "out"), (ROOT, ROOT_AUDIO_IN), 1.0),
        ],
    );
    let bad = |wire, error| GraphDiag::BadWire { wire, error };
    assert_eq!(
        diagnose(&graph),
        [
            bad(1, WireError::Direction),
            bad(2, WireError::Domain),
            bad(3, WireError::Channels),
            bad(4, WireError::UnknownPort),
            bad(5, WireError::Direction),
            bad(6, WireError::Direction),
        ]
    );
}

#[test]
fn a_wire_between_different_physical_units_warns_and_still_connects() {
    let (hz, sec, plain) = (bits(0.25), bits(0.125), bits(0.5));
    let graph = flat(
        vec![
            node(hz, "test.hz"),
            node(sec, "test.sec"),
            node(plain, "test.cconst"),
            node(4, "test.db"),
        ],
        vec![
            wire(1, (Some(hz), "out"), (Some(4), "v"), 1.0),
            wire(2, (Some(sec), "out"), (Some(4), "v"), 1.0),
            wire(3, (Some(plain), "out"), (Some(4), "v"), -1.0),
            wire(4, (Some(4), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let warn = |wire| GraphDiag::UnitMismatch { wire };
    assert_eq!(diagnose(&graph), [warn(1), warn(2)]);
    let out = render(&graph, &silence(64), 64);
    assert!(
        out.iter().all(|s| (s[0] - 0.375).abs() < 1e-6),
        "{:?}",
        out[40]
    );
}

#[test]
fn a_voice_scoped_module_is_a_region_conflict_until_voices_exist() {
    let graph = flat(
        vec![node(1, "test.voice"), node(bits(0.5), "test.const")],
        vec![
            wire(1, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(2, (Some(bits(0.5)), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    assert_eq!(diagnose(&graph), [GraphDiag::RegionConflict { node: 1 }]);
    assert!(render(&graph, &silence(32), 32).iter().all(|s| s[0] == 0.5));
}

#[test]
fn a_cycle_removes_the_nodes_on_it_and_keeps_the_nodes_after_it() {
    let source = bits(0.5);
    let graph = flat(
        vec![
            node(1, "test.pass1"),
            node(2, "test.pass1"),
            node(3, "test.pass1"),
            node(4, "test.pass1"),
            node(source, "test.const"),
        ],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(2, (Some(2), "out"), (Some(1), "in"), 1.0),
            wire(3, (Some(2), "out"), (Some(3), "in"), 1.0),
            wire(4, (Some(4), "out"), (Some(4), "in"), 1.0),
            wire(5, (Some(3), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(6, (Some(source), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    assert_eq!(diagnose(&graph), [GraphDiag::Cycle(vec![1, 2, 4])]);
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&silence(32), &[], &[32]);
    assert!(out.iter().all(|s| s[0] == 0.5));
    assert_eq!(host.plan.stats().module_calls, 2);
}

#[test]
fn more_wires_than_the_fan_in_limit_keep_the_first_ones() {
    let source = bits(1.0);
    let mut wires = vec![wire(100, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0)];
    wires.extend((1..=33).map(|id| wire(id, (Some(source), "out"), (Some(2), "in"), 1.0)));
    wires
        .extend((101..=133).map(|id| wire(id, (Some(source), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0)));
    let graph = flat(
        vec![node(source, "test.const"), node(2, "test.pass1")],
        wires,
    );
    let fan_in = |node, key: &str| GraphDiag::FanIn {
        node,
        key: key.into(),
    };
    assert_eq!(
        diagnose(&graph),
        [fan_in(2, "in"), fan_in(u64::MAX, "audio_out")]
    );
    let out = render(&graph, &silence(32), 32);
    assert!(out.iter().all(|s| s[0] == 32.0 + 31.0));
}

#[test]
fn a_plan_over_a_limit_becomes_a_pass_through_with_too_large() {
    let input = noise(9, 200);
    let nodes = |count: u64| {
        (1..=count)
            .map(|id| node(id, "test.pass2"))
            .collect::<Vec<_>>()
    };
    let wires = |count: u64| {
        (1..=count)
            .map(|id| wire(id, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0))
            .collect::<Vec<_>>()
    };
    let cases = [
        (flat(nodes(257), vec![]), "nodes"),
        (flat(nodes(10_000), vec![]), "nodes"),
        (flat(nodes(1), wires(1025)), "wires"),
        (flat(vec![node(1, "test.big")], vec![]), "bytes"),
    ];
    for (graph, reason) in cases {
        assert_eq!(diagnose(&graph), [GraphDiag::TooLarge(reason)]);
        assert_eq!(render(&graph, &input, 64), input, "{reason}");
    }
    assert!(diagnose(&flat(nodes(256), vec![])).is_empty());
    assert!(
        diagnose(&flat(nodes(1), wires(1024))).len() == 1,
        "wires at the limit only exceed the fan in"
    );
}

#[test]
fn module_state_bytes_add_up_and_the_limit_itself_still_builds() {
    let caps = |count: u64| flat((1..=count).map(|id| node(id, "test.cap")).collect(), vec![]);
    assert!(diagnose(&caps(1)).is_empty());
    assert_eq!(diagnose(&caps(2)), [GraphDiag::TooLarge("bytes")]);
}

#[test]
fn equal_units_and_the_open_units_do_not_warn() {
    let (hz, bipolar, any) = (bits(0.25), bits(0.125), bits(0.5));
    let graph = flat(
        vec![
            node(hz, "test.hz"),
            node(bipolar, "test.bip"),
            node(any, "test.any"),
            node(4, "test.db"),
            node(5, "test.hzin"),
        ],
        vec![
            wire(1, (Some(bipolar), "out"), (Some(4), "v"), 1.0),
            wire(2, (Some(any), "out"), (Some(4), "v"), 1.0),
            wire(3, (Some(hz), "out"), (Some(5), "v"), 1.0),
        ],
    );
    assert!(diagnose(&graph).is_empty());
}
