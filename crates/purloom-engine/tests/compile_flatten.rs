mod compile_common;
mod compile_graph_common;

use compile_graph_common::{
    flat_track, h, hops, ids, sorted, Bench, AUDIO_IN, AUDIO_OUT, IN, NOTES_IN, OUT, PORTS,
};
use purloom_core::{Command, Device, DeviceId, IdMode, ParamKey, PortDir, PortDomain};
use purloom_engine::{Diagnostic, DiagnosticKind, FlatEnd, FlatGraph, FlatKey, FlatWire, Subject};

fn flat(bench: &Bench) -> (FlatGraph, Vec<Diagnostic>) {
    flat_track(&bench.studio.project.tracks()[0])
}

fn device_error(device: DeviceId, kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(Subject::Device(device), kind)
}

#[test]
fn leaf_chains_flatten_to_straight_wires_with_their_stored_values() {
    let mut bench = Bench::new();
    let (graph, diagnostics) = flat(&bench);
    assert!(diagnostics.is_empty() && graph.nodes.is_empty() && graph.aliases.is_empty());
    assert_eq!(hops(&graph), [h(None, IN, None, OUT, 1.0)]);
    let gain = bench.leaf(None, "purloom.gain", &[("gain_db", 0.25)]);
    let peq = bench.leaf(
        None,
        "purloom.peq",
        &[("freq", 0.5), ("gain_db", 0.75), ("q", 0.125)],
    );
    let (graph, diagnostics) = flat(&bench);
    assert!(diagnostics.is_empty());
    assert_eq!(ids(&graph), [gain.0, peq.0]);
    assert_eq!(
        (graph.nodes[0].kind.as_str(), graph.nodes[0].version),
        ("purloom.gain", 1)
    );
    assert_eq!(graph.nodes[0].params, [("gain_db".to_owned(), 0.25)]);
    let values = [("freq", 0.5), ("gain_db", 0.75), ("q", 0.125)];
    assert_eq!(
        graph.nodes[1].params,
        values.map(|(key, value)| (key.to_owned(), value))
    );
    let (g, p) = (Some(gain.0), Some(peq.0));
    let expected = [
        h(None, IN, g, "in", 1.0),
        h(g, "out", p, "in", 1.0),
        h(p, "out", None, OUT, 1.0),
    ];
    assert_eq!(hops(&graph), sorted(expected));
    let mut wire_ids: Vec<u64> = graph.wires.iter().map(|wire| wire.id).collect();
    wire_ids.sort_unstable();
    wire_ids.dedup();
    assert_eq!(wire_ids.len(), 3);
    assert!(wire_ids.iter().all(|id| *id != gain.0 && *id != peq.0));
}

#[test]
fn disabled_and_unknown_devices_leave_the_chain_and_bad_values_follow_the_legacy_rules() {
    let mut bench = Bench::new();
    let mystery = bench.leaf(None, "vendor.mystery", &[("gain_db", 0.2)]);
    let old = bench
        .studio
        .device(bench.track, "purloom.gain", 2, true, &[]);
    let gain = bench.leaf(
        None,
        "purloom.gain",
        &[("gain_db", 0.5), ("zeta", 0.1), ("alpha", 0.2)],
    );
    let off = bench.leaf(None, "purloom.peq", &[]);
    bench.enabled(off, false);
    let (graph, diagnostics) = flat(&bench);
    assert_eq!(ids(&graph), [gain.0]);
    assert_eq!(graph.nodes[0].params, [("gain_db".to_owned(), 0.5)]);
    let g = Some(gain.0);
    assert_eq!(
        hops(&graph),
        sorted([h(None, IN, g, "in", 1.0), h(g, "out", None, OUT, 1.0)])
    );
    let unknown = |device| device_error(device, DiagnosticKind::UnknownModule);
    let key = |key: &str| device_error(gain, DiagnosticKind::UnknownParam(key.to_owned()));
    assert_eq!(
        diagnostics,
        [unknown(mystery), unknown(old), key("alpha"), key("zeta")]
    );
    let mut hostile = bench.studio.project.tracks()[0].clone();
    hostile.devices.retain(|device| device.id == gain);
    for (value, expected) in [
        (7.5, Some(1.0)),
        (-2.0, Some(0.0)),
        (f64::NAN, None),
        (f64::INFINITY, None),
    ] {
        hostile.devices[0]
            .params
            .insert(ParamKey::new("gain_db").unwrap(), value);
        let params = flat_track(&hostile).0.nodes[0].params.clone();
        assert_eq!(
            params.iter().find(|(key, _)| key == "gain_db").map(|p| p.1),
            expected
        );
    }
}

#[test]
fn flattening_is_pure_and_survives_a_copy_of_the_project_and_undo_with_redo() {
    let mut bench = Bench::new();
    let (suites, gain, _) = bench.nested(3, (0.5, 0.5));
    bench.expose(suites[2], "level", gain, "gain_db");
    bench.expose(suites[1], "level", suites[2], "level");
    bench.expose(suites[0], "level", suites[1], "level");
    let first = flat(&bench);
    assert_eq!(first.0.aliases.len(), 3);
    assert_eq!(flat(&bench), first);
    assert_eq!(
        flat_track(&bench.studio.project.snapshot().tracks()[0]),
        first
    );
    let steps = bench.studio.history.undo_len() - 1;
    for _ in 0..steps {
        assert!(bench
            .studio
            .history
            .undo(&mut bench.studio.project)
            .unwrap());
    }
    assert!(flat(&bench).0.nodes.is_empty());
    for _ in 0..steps {
        assert!(bench
            .studio
            .history
            .redo(&mut bench.studio.project)
            .unwrap());
    }
    assert_eq!(flat(&bench), first);
}

type Wires = Vec<(Option<usize>, String, Option<usize>, String, f32)>;

type Nodes = Vec<(String, Vec<(String, f64)>)>;

fn shape(graph: &FlatGraph) -> (Wires, Nodes) {
    let index = |end: &FlatEnd| {
        end.node
            .and_then(|id| graph.nodes.iter().position(|n| n.id == id))
    };
    let wire = |w: &FlatWire| {
        (
            index(&w.from),
            w.from.key.clone(),
            index(&w.to),
            w.to.key.clone(),
            w.amount,
        )
    };
    let wires = graph.wires.iter().map(wire).collect();
    (
        wires,
        graph
            .nodes
            .iter()
            .map(|n| (n.kind.clone(), n.params.clone()))
            .collect(),
    )
}

#[test]
fn a_copy_with_fresh_ids_flattens_to_the_same_graph_up_to_the_renaming() {
    let mut bench = Bench::new();
    let (suites, gain, _) = bench.nested(2, (0.5, 0.25));
    bench.expose(suites[1], "level", gain, "gain_db");
    let source = bench.studio.project.tracks()[0].clone();
    let top = &source.devices[0];
    let mut next = 10_000;
    let mut alloc = || -> purloom_core::Result<u64> {
        next += 1;
        Ok(next)
    };
    let (inner, _) = top
        .inner
        .as_ref()
        .unwrap()
        .instantiate(&mut alloc, IdMode::Copy)
        .unwrap();
    let mut copy = source.clone();
    copy.devices[0] = Device {
        id: DeviceId(20_000),
        inner: Some(Box::new(inner)),
        ..top.clone()
    };
    let (original, copied) = (flat_track(&source), flat_track(&copy));
    assert!(original.1.is_empty() && copied.1.is_empty());
    assert_eq!(shape(&copied.0), shape(&original.0));
    assert_ne!(copied.0.nodes[0].id, original.0.nodes[0].id);
    assert_eq!(copied.0.aliases.len(), 1);
}

#[test]
fn boundary_ports_collapse_into_the_joined_endpoints_and_amounts_multiply_to_four_levels() {
    for depth in 1..=4 {
        let mut bench = Bench::new();
        let (_, gain, innermost_in) = bench.nested(depth, (0.5, 0.25));
        let (graph, diagnostics) = flat(&bench);
        assert!(
            diagnostics.is_empty() && graph.aliases.is_empty(),
            "depth {depth}"
        );
        assert_eq!(ids(&graph), [gain.0], "depth {depth}");
        let (through_in, through_out) = (0.5f32.powi(depth as i32), 0.25f32.powi(depth as i32));
        let g = Some(gain.0);
        let expected = [
            h(None, IN, g, "in", through_in),
            h(g, "out", None, OUT, through_out),
        ];
        assert_eq!(hops(&graph), sorted(expected), "depth {depth}");
        let last_hop = graph.wires.iter().find(|wire| wire.to.node.is_some());
        assert_eq!(last_hop.unwrap().id, innermost_in, "depth {depth}");
    }
}

#[test]
fn exposed_keys_alias_their_final_leaf_key_and_lost_or_switched_off_leaves_get_none() {
    let mut bench = Bench::new();
    let (suites, gain, _) = bench.nested(2, (1.0, 1.0));
    let (outer, inner) = (suites[0], suites[1]);
    let peq = bench.leaf(Some(outer), "purloom.peq", &[]);
    bench.expose(inner, "level", gain, "gain_db");
    bench.expose(outer, "master", inner, "level");
    bench.expose(outer, "freq", peq, "freq");
    let key = |node: DeviceId, key: &str| FlatKey {
        node: node.0,
        key: key.to_owned(),
    };
    let expected = [
        (key(inner, "level"), key(gain, "gain_db")),
        (key(outer, "master"), key(gain, "gain_db")),
        (key(outer, "freq"), key(peq, "freq")),
    ];
    assert_eq!(flat(&bench).0.aliases, expected);
    bench.enabled(peq, false);
    bench.studio.run(Command::RemoveNode { id: gain });
    assert!(flat(&bench).0.aliases.is_empty());
}

#[test]
fn disabled_nodes_pass_one_audio_in_to_one_audio_out_and_others_vanish_with_their_wires() {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    let gain = bench.leaf(Some(suite), "purloom.gain", &[]);
    bench.pipe(suite, gain, (0.5, 0.5));
    bench.enabled(gain, false);
    let (graph, diagnostics) = flat(&bench);
    assert!(diagnostics.is_empty() && graph.nodes.is_empty());
    assert_eq!(hops(&graph), [h(None, IN, None, OUT, 0.25)]);
    let mut bench = Bench::new();
    let outer = bench.suite(None, &PORTS);
    let inner = bench.suite(Some(outer), &PORTS);
    bench.leaf(Some(inner), "purloom.gain", &[]);
    bench.pipe(outer, inner, (0.5, 1.0));
    bench.enabled(inner, false);
    assert_eq!(hops(&flat(&bench).0), [h(None, IN, None, OUT, 0.5)]);
    bench.enabled(outer, false);
    assert_eq!(hops(&flat(&bench).0), [h(None, IN, None, OUT, 1.0)]);
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    let mystery = bench.leaf(Some(suite), "vendor.mystery", &[]);
    bench.pipe(suite, mystery, (1.0, 1.0));
    let (graph, diagnostics) = flat(&bench);
    assert!(graph.nodes.is_empty() && graph.wires.is_empty());
    assert_eq!(
        diagnostics,
        [device_error(mystery, DiagnosticKind::UnknownModule)]
    );
}

#[test]
fn a_removed_node_passes_audio_on_only_with_one_audio_input_and_one_audio_output() {
    let shapes: [&[(&str, (PortDomain, PortDir))]; 4] = [
        &PORTS,
        &[("a", AUDIO_IN), ("b", AUDIO_IN), ("out", AUDIO_OUT)],
        &[("in", AUDIO_IN), ("a", AUDIO_OUT), ("b", AUDIO_OUT)],
        &[("out", AUDIO_OUT)],
    ];
    for (index, ports) in shapes.into_iter().enumerate() {
        let mut bench = Bench::new();
        let suite = bench.suite(None, &PORTS);
        let node = bench.suite(Some(suite), ports);
        let first = |wanted| {
            ports
                .iter()
                .find(|port| port.1 == wanted)
                .map(|port| port.0)
        };
        if let Some(key) = first(AUDIO_IN) {
            bench.wire(suite, (None, "in"), (Some(node), key), 1.0);
        }
        if let Some(key) = first(AUDIO_OUT) {
            bench.wire(suite, (Some(node), key), (None, "out"), 1.0);
        }
        bench.enabled(node, false);
        let (graph, diagnostics) = flat(&bench);
        let expected = [h(None, IN, None, OUT, 1.0)];
        let expected = if index == 0 { &expected[..] } else { &[] };
        assert!(diagnostics.is_empty(), "shape {index}");
        assert_eq!(hops(&graph), expected, "shape {index}");
    }
}

#[test]
fn generators_add_to_the_signal_effects_take_its_sum_and_notes_reach_every_listener() {
    let mut bench = Bench::new();
    let first = bench.leaf(None, "test.source", &[]);
    let gain = bench.leaf(None, "purloom.gain", &[]);
    let second = bench.leaf(None, "test.source", &[]);
    let peq = bench.leaf(None, "purloom.peq", &[]);
    bench.suite(None, &[("in", AUDIO_IN)]);
    let last = bench.leaf(None, "test.source", &[]);
    let voice = bench.leaf(None, "test.voice", &[]);
    let suite = bench.suite(None, &[("notes", NOTES_IN), ("out", AUDIO_OUT)]);
    let inner = bench.leaf(Some(suite), "test.voice", &[]);
    bench.wire(suite, (None, "notes"), (Some(inner), "notes"), 1.0);
    bench.wire(suite, (Some(inner), "out"), (None, "out"), 1.0);
    let (graph, diagnostics) = flat(&bench);
    assert!(diagnostics.is_empty());
    let n = |device: DeviceId| Some(device.0);
    let expected = [
        h(None, IN, n(gain), "in", 1.0),
        h(n(first), "out", n(gain), "in", 1.0),
        h(n(gain), "out", n(peq), "in", 1.0),
        h(n(second), "out", n(peq), "in", 1.0),
        h(n(peq), "out", None, OUT, 1.0),
        h(n(last), "out", None, OUT, 1.0),
        h(n(voice), "out", None, OUT, 1.0),
        h(n(inner), "out", None, OUT, 1.0),
        h(None, "notes", n(voice), "notes", 1.0),
        h(None, "notes", n(inner), "notes", 1.0),
    ];
    assert_eq!(hops(&graph), sorted(expected));
}

#[test]
fn the_chain_wires_the_first_audio_ports_and_only_an_event_input_named_notes() {
    let mut bench = Bench::new();
    let dual = Some(bench.leaf(None, "test.dual", &[]).0);
    let (graph, diagnostics) = flat(&bench);
    assert!(diagnostics.is_empty());
    let expected = [h(None, IN, dual, "a", 1.0), h(dual, "x", None, OUT, 1.0)];
    assert_eq!(hops(&graph), sorted(expected));
}

#[test]
fn a_suite_listens_to_the_notes_only_through_an_event_input_named_notes() {
    let mut bench = Bench::new();
    let ports = [("notes", AUDIO_IN), ("trig", NOTES_IN), ("out", AUDIO_OUT)];
    let suite = bench.suite(None, &ports);
    let gain = bench.leaf(Some(suite), "purloom.gain", &[]);
    bench.wire(suite, (None, "notes"), (Some(gain), "in"), 1.0);
    bench.wire(suite, (Some(gain), "out"), (None, "out"), 1.0);
    let (graph, diagnostics) = flat(&bench);
    assert!(diagnostics.is_empty());
    let gain = Some(gain.0);
    let expected = [h(None, IN, gain, "in", 1.0), h(gain, "out", None, OUT, 1.0)];
    assert_eq!(hops(&graph), sorted(expected));
}
