mod compile_common;
mod compile_graph_common;

use std::collections::BTreeMap;

use compile_common::{samples, BUDGET};
use compile_graph_common::{flat_track, h, hops, ids, registry, sorted, Bench, IN, OUT, PORTS};
use purloom_core::{
    Binding, Command, Device, DeviceId, End, Exposed, Panel, PanelId, ParamKey, Preset, PresetId,
    Suite, Track, Wire, WireId,
};
use purloom_devices::WireError;
use purloom_engine::{
    audible_errors, compile, flatten, prepare_assets, Compiled, Diagnostic, DiagnosticKind,
    GraphDiag, Severity, Subject,
};

fn track(bench: &Bench) -> Track {
    bench.studio.project.tracks()[0].clone()
}

fn too_large(bench: &Bench, reason: &'static str) -> Diagnostic {
    let kind = DiagnosticKind::Graph(GraphDiag::TooLarge(reason));
    Diagnostic::new(Subject::Track(bench.track), kind)
}

fn hostile_wire(suite: &mut Suite, from: (Option<u64>, &str), to: (Option<u64>, &str)) {
    let end = |(node, key): (Option<u64>, &str)| End {
        node: node.map(DeviceId),
        key: ParamKey::new(key).unwrap(),
    };
    let id = WireId(9_000 + suite.wires.len() as u64);
    suite.wires.push(Wire {
        id,
        from: end(from),
        to: end(to),
        amount: 1.0,
    });
}

#[test]
fn a_suite_nested_past_four_levels_is_too_deep_skipped_and_passed_through() {
    let mut bench = Bench::new();
    let (_, gain, _) = bench.nested(4, (1.0, 1.0));
    let mut deeper = track(&bench);
    let (graph, diagnostics) = flat_track(&deeper);
    assert!(diagnostics.is_empty() && ids(&graph) == [gain.0]);
    let mut copy = deeper.devices[0].clone();
    copy.id = DeviceId(9_999);
    let mut deepest = &mut deeper.devices[0];
    for _ in 0..3 {
        deepest = &mut deepest.inner.as_mut().unwrap().nodes[0];
    }
    let inner = deepest.inner.as_mut().unwrap();
    inner.wires.clear();
    inner.nodes.push(copy);
    hostile_wire(inner, (None, "in"), (Some(9_999), "in"));
    hostile_wire(inner, (Some(9_999), "out"), (None, "out"));
    let (graph, diagnostics) = flat_track(&deeper);
    assert_eq!(hops(&graph), [h(None, IN, None, OUT, 1.0)]);
    let expected = Diagnostic::new(Subject::Device(DeviceId(9_999)), DiagnosticKind::TooDeep);
    assert_eq!(diagnostics, [expected]);
    assert_eq!(diagnostics[0].severity, Severity::Error);
}

#[test]
fn boundary_cycles_and_wires_to_missing_nodes_end_quietly() {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    let gain = bench.leaf(Some(suite), "purloom.gain", &[]);
    bench.pipe(suite, gain, (1.0, 1.0));
    let mut hostile = track(&bench);
    let inner = hostile.devices[0].inner.as_mut().unwrap();
    hostile_wire(inner, (None, "out"), (None, "in"));
    hostile_wire(inner, (None, "in"), (Some(999), "in"));
    hostile_wire(inner, (Some(998), "out"), (Some(gain.0), "in"));
    let (key, target) = (
        ParamKey::new("ghost").unwrap(),
        ParamKey::new("gain_db").unwrap(),
    );
    let ghost = Exposed {
        name: "ghost".to_owned(),
        key,
        node: DeviceId(999),
        target,
    };
    inner.exposed.push(ghost);
    let (graph, diagnostics) = flat_track(&hostile);
    assert!(diagnostics.is_empty() && graph.aliases.is_empty());
    let g = Some(gain.0);
    let expected = [
        h(None, IN, g, "in", 1.0),
        h(g, "out", g, "in", 1.0),
        h(g, "out", None, OUT, 1.0),
    ];
    assert_eq!(hops(&graph), sorted(expected));
}

#[test]
fn a_loop_made_of_boundary_ports_alone_is_cut_where_it_closes() {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    bench.wire(suite, (None, "in"), (None, "out"), 0.5);
    let mut hostile = track(&bench);
    let inner = hostile.devices[0].inner.as_mut().unwrap();
    hostile_wire(inner, (None, "out"), (None, "in"));
    let (graph, diagnostics) = flat_track(&hostile);
    assert!(diagnostics.is_empty() && graph.nodes.is_empty());
    assert_eq!(hops(&graph), [h(None, IN, None, OUT, 0.5)]);
}

fn series(suites: u64, nodes: u64) -> Track {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    let gain = bench.leaf(Some(suite), "purloom.gain", &[]);
    bench.enabled(gain, false);
    let mut deep = track(&bench);
    let template = deep.devices.remove(0);
    let node = template.inner.as_ref().unwrap().nodes[0].clone();
    let build = |index: u64| {
        let base = 100_000 + index * 1_000;
        let mut suite = Device {
            id: DeviceId(base),
            ..template.clone()
        };
        let inner = suite.inner.as_mut().unwrap();
        inner.wires.clear();
        inner.nodes = (1..=nodes)
            .map(|at| Device {
                id: DeviceId(base + at),
                ..node.clone()
            })
            .collect();
        hostile_wire(inner, (None, "in"), (Some(base + 1), "in"));
        for at in 1..nodes {
            hostile_wire(inner, (Some(base + at), "out"), (Some(base + at + 1), "in"));
        }
        hostile_wire(inner, (Some(base + nodes), "out"), (None, "out"));
        suite
    };
    deep.devices = (0..suites).map(build).collect();
    deep
}

#[test]
fn a_chain_of_junctions_at_the_core_limits_flattens_on_a_small_stack() {
    let deep = series(256, 32);
    let registry = registry();
    let (graph, diagnostics) = std::thread::scope(|scope| {
        let work = || {
            let mut diagnostics = Vec::new();
            (flatten(&deep, &registry, &mut diagnostics), diagnostics)
        };
        let small = std::thread::Builder::new().stack_size(256 << 10);
        small.spawn_scoped(scope, work).unwrap().join().unwrap()
    });
    assert!(diagnostics.is_empty() && graph.nodes.is_empty());
    assert_eq!(hops(&graph), [h(None, IN, None, OUT, 1.0)]);
}

#[test]
fn paths_that_multiply_and_nodes_past_the_executor_limits_give_the_pass_through() {
    let parallel = |count: usize, extra: fn(&mut Bench)| {
        let mut bench = Bench::new();
        for _ in 0..count {
            let suite = bench.suite(None, &PORTS);
            for _ in 0..2 {
                bench.wire(suite, (None, "in"), (None, "out"), 1.0);
            }
        }
        extra(&mut bench);
        let (graph, diagnostics) = flat_track(&track(&bench));
        (graph, diagnostics, too_large(&bench, "wires"))
    };
    let none: fn(&mut Bench) = |_| {};
    let source: fn(&mut Bench) = |bench| {
        bench.leaf(None, "test.source", &[]);
    };
    let dead_end: fn(&mut Bench) = |bench| {
        let suite = bench.suite(None, &PORTS);
        let node = bench.leaf(Some(suite), "vendor.mystery", &[]);
        bench.wire(suite, (None, "in"), (Some(node), "in"), 1.0);
    };
    assert_eq!(parallel(9, none).0.wires.len(), 512);
    let (graph, diagnostics, _) = parallel(10, none);
    assert!(diagnostics.is_empty() && graph.wires.len() == 1_024);
    for (count, extra) in [(10, source), (12, none)] {
        let (graph, diagnostics, expected) = parallel(count, extra);
        assert_eq!(diagnostics, [expected]);
        assert!(graph.nodes.is_empty() && graph.aliases.is_empty());
        assert_eq!(hops(&graph), [h(None, IN, None, OUT, 1.0)]);
    }
    let (_, diagnostics, expected) = parallel(60, dead_end);
    assert!(diagnostics.contains(&expected));
    let mut bench = Bench::new();
    bench.leaf(None, "purloom.gain", &[]);
    let mut many = track(&bench);
    let gain = many.devices[0].clone();
    let chain = |many: &mut Track, count: u64| {
        many.devices = (1..=count)
            .map(|id| Device {
                id: DeviceId(id),
                ..gain.clone()
            })
            .collect();
        flat_track(many)
    };
    let (graph, diagnostics) = chain(&mut many, 256);
    assert!(diagnostics.is_empty() && (graph.nodes.len(), graph.wires.len()) == (256, 257));
    assert_eq!(chain(&mut many, 257).1, [too_large(&bench, "nodes")]);
}

fn doubled_suites_before_a_dead_end_are_too_large(doubled: usize) -> bool {
    let mut bench = Bench::new();
    for _ in 0..doubled {
        let suite = bench.suite(None, &PORTS);
        for _ in 0..2 {
            bench.wire(suite, (None, "in"), (None, "out"), 1.0);
        }
    }
    let suite = bench.suite(None, &PORTS);
    let node = bench.leaf(Some(suite), "vendor.mystery", &[]);
    bench.wire(suite, (None, "in"), (Some(node), "in"), 1.0);
    let (_, diagnostics) = flat_track(&track(&bench));
    diagnostics.contains(&too_large(&bench, "wires"))
}

#[test]
fn a_search_of_more_than_65536_steps_gives_the_pass_through() {
    let hops = |doubled: u32| 5 * (1_u64 << doubled) - 3;
    assert!(hops(13) <= 65_536 && hops(14) > 65_536);
    assert!(!doubled_suites_before_a_dead_end_are_too_large(13));
    assert!(doubled_suites_before_a_dead_end_are_too_large(14));
}

#[test]
fn only_unknown_keys_unit_mismatches_and_crowded_inputs_are_graph_warnings() {
    let key = || "k".to_owned();
    let warnings = [
        GraphDiag::UnknownKey {
            node: 1,
            key: key(),
        },
        GraphDiag::UnitMismatch { wire: 2 },
        GraphDiag::FanIn {
            node: 3,
            key: key(),
        },
    ];
    let errors = [
        GraphDiag::UnknownModule(1),
        GraphDiag::BadWire {
            wire: 2,
            error: WireError::Domain,
        },
        GraphDiag::VoiceIntoGlobal { wire: 3 },
        GraphDiag::RegionConflict { node: 4 },
        GraphDiag::Cycle(vec![5, 6]),
        GraphDiag::TooLarge("nodes"),
    ];
    let severity = |diag| DiagnosticKind::Graph(diag).severity();
    assert!(warnings
        .into_iter()
        .all(|diag| severity(diag) == Severity::Warning));
    assert!(errors
        .into_iter()
        .all(|diag| severity(diag) == Severity::Error));
}

fn compiled(bench: &Bench) -> Compiled {
    let mut store = bench.studio.store(BUDGET);
    prepare_assets(&bench.studio.project, &mut store, 48_000).unwrap();
    compile(&bench.studio.project, &store, &registry(), 48_000).unwrap()
}

fn only(compiled: &Compiled, keep: fn(&DiagnosticKind) -> bool) -> Vec<Diagnostic> {
    let all = compiled.diagnostics.iter();
    all.filter(|diagnostic| keep(&diagnostic.kind))
        .cloned()
        .collect()
}

fn graph_kind(kind: &DiagnosticKind) -> bool {
    matches!(kind, DiagnosticKind::Graph(_))
}

#[test]
fn a_key_that_lost_its_node_is_reported_once_per_device_as_a_warning() {
    let mut bench = Bench::new();
    let (suites, gain, _) = bench.nested(2, (1.0, 1.0));
    let (outer, inner) = (suites[0], suites[1]);
    let peq = bench.leaf(Some(outer), "purloom.peq", &[]);
    for key in ["level", "other"] {
        bench.expose(inner, key, gain, "gain_db");
    }
    bench.expose(outer, "master", inner, "level");
    bench.expose(outer, "fine", peq, "freq");
    let dangling = |kind: &DiagnosticKind| *kind == DiagnosticKind::DanglingTarget;
    assert!(only(&compiled(&bench), dangling).is_empty());
    bench.studio.run(Command::RemoveNode { id: gain });
    let warning = |device| Diagnostic::new(Subject::Device(device), DiagnosticKind::DanglingTarget);
    assert_eq!(
        only(&compiled(&bench), dangling),
        [warning(outer), warning(inner)]
    );
    assert_eq!(warning(outer).severity, Severity::Warning);
    assert_eq!(DiagnosticKind::LaneConflict.severity(), Severity::Warning);
}

#[test]
fn a_lost_binding_or_preset_value_is_reported_for_its_device_even_when_the_device_is_off() {
    let mut bench = Bench::new();
    let (suites, gain, _) = bench.nested(1, (1.0, 1.0));
    let owner = suites[0];
    bench.expose(owner, "level", gain, "gain_db");
    let key = ParamKey::new("level").unwrap();
    let binding = Binding {
        control: "knob".to_owned(),
        exposed: key.clone(),
    };
    let id = bench.studio.project.next_id();
    let panel = Panel {
        id: PanelId(id),
        name: "panel".to_owned(),
        schema: 1,
        bindings: vec![binding],
        blob: Default::default(),
    };
    bench.studio.run(Command::SetPanel { owner, panel });
    let id = bench.studio.project.next_id();
    let preset = Preset {
        id: PresetId(id),
        name: "preset".to_owned(),
        values: BTreeMap::from([(key, 0.5)]),
    };
    bench.studio.run(Command::SetPresets {
        owner,
        presets: vec![preset],
    });
    bench.enabled(owner, false);
    let dangling = |kind: &DiagnosticKind| *kind == DiagnosticKind::DanglingTarget;
    assert!(only(&compiled(&bench), dangling).is_empty());
    bench.studio.run(Command::SetExposed {
        owner,
        exposed: Vec::new(),
    });
    let warning = Diagnostic::new(Subject::Device(owner), DiagnosticKind::DanglingTarget);
    assert_eq!(only(&compiled(&bench), dangling), [warning]);
}

#[test]
fn the_new_kinds_sort_after_the_old_ones_and_graph_diagnostics_by_their_text() {
    use DiagnosticKind::{DanglingTarget, Graph, LaneConflict, TooDeep, UnknownModule};
    let ordered = [
        UnknownModule,
        DiagnosticKind::UnknownParam("k".to_owned()),
        Graph(GraphDiag::Cycle(vec![1])),
        Graph(GraphDiag::TooLarge("wires")),
        TooDeep,
        DanglingTarget,
        LaneConflict,
    ];
    let mut shuffled = [6, 3, 0, 5, 1, 4, 2].map(|at| ordered[at].clone());
    shuffled.sort();
    assert_eq!(shuffled, ordered);
}

#[test]
fn a_cycle_a_bad_wire_and_an_unknown_key_are_reported_by_the_executor_without_a_panic() {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    let first = bench.leaf(Some(suite), "purloom.gain", &[]);
    let second = bench.leaf(Some(suite), "purloom.gain", &[]);
    bench.wire(suite, (None, "in"), (Some(first), "in"), 1.0);
    bench.wire(suite, (Some(first), "out"), (Some(second), "in"), 1.0);
    bench.wire(suite, (Some(second), "out"), (Some(first), "in"), 1.0);
    bench.wire(suite, (Some(second), "out"), (None, "out"), 1.0);
    let bad = bench.wire(suite, (Some(first), "in"), (Some(second), "in"), 1.0);
    bench.wire(suite, (Some(first), "out"), (Some(second), "nope"), 1.0);
    let compiled = compiled(&bench);
    let found = only(&compiled, graph_kind);
    let on_track = |diag: &&Diagnostic| diag.subject == Subject::Track(bench.track);
    let on_track = found.iter().filter(on_track).map(|diag| &diag.kind);
    let kinds: Vec<&DiagnosticKind> = on_track.collect();
    let cycle = |kind: &&DiagnosticKind| {
        matches!(kind, DiagnosticKind::Graph(GraphDiag::Cycle(nodes))
            if nodes.contains(&first.0) && nodes.contains(&second.0))
    };
    let bad_wire = |kind: &&DiagnosticKind| matches!(kind, DiagnosticKind::Graph(GraphDiag::BadWire { wire, .. }) if *wire == bad);
    assert!(kinds.iter().any(cycle) && kinds.iter().any(bad_wire));
    let unknown = GraphDiag::UnknownKey {
        node: second.0,
        key: "nope".to_owned(),
    };
    let warning = Diagnostic::new(Subject::Device(second), DiagnosticKind::Graph(unknown));
    assert!(found.contains(&warning) && warning.severity == Severity::Warning);
    assert!(samples(compiled, 48_000, 0, 256, 64)
        .iter()
        .all(|sample| sample.is_finite()));
}

#[test]
fn a_full_output_names_the_track_and_too_many_nodes_pass_through_with_an_error() {
    let mut bench = Bench::new();
    for _ in 0..33 {
        bench.leaf(None, "test.source", &[]);
    }
    let fan_in = GraphDiag::FanIn {
        node: u64::MAX,
        key: "audio_out".to_owned(),
    };
    let expected = Diagnostic::new(Subject::Track(bench.track), DiagnosticKind::Graph(fan_in));
    assert_eq!(only(&compiled(&bench), graph_kind), [expected.clone()]);
    assert_eq!(expected.severity, Severity::Warning);
    let gain = bench.leaf(None, "purloom.gain", &[]);
    let fan_in = GraphDiag::FanIn {
        node: gain.0,
        key: "in".to_owned(),
    };
    let on_device = Diagnostic::new(Subject::Device(gain), DiagnosticKind::Graph(fan_in));
    assert_eq!(only(&compiled(&bench), graph_kind), [on_device]);
    let mut bench = Bench::new();
    for _ in 0..3 {
        let suite = bench.suite(None, &PORTS);
        for _ in 0..100 {
            bench.leaf(Some(suite), "purloom.gain", &[]);
        }
    }
    let compiled = compiled(&bench);
    assert_eq!(compiled.diagnostics, [too_large(&bench, "nodes")]);
    assert_eq!(compiled.diagnostics[0].severity, Severity::Error);
    assert!(compiled.plan.buses()[0].graph.is_none());
}

#[test]
fn an_error_inside_a_nested_suite_is_audible_exactly_when_its_track_is() {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &PORTS);
    bench.leaf(Some(suite), "vendor.mystery", &[]);
    let audible = |bench: &Bench| {
        let compiled = compiled(bench);
        audible_errors(&bench.studio.project, &compiled.diagnostics).len()
    };
    assert_eq!(audible(&bench), 1);
    bench.studio.mix(bench.track, 1.0, 0.0, true, false);
    assert_eq!(audible(&bench), 0);
}
