mod common;

use purloom_devices::routing::{
    GatherError, NodeId, OutputId, Route, RoutingBuilder, RoutingError, RoutingPlan, Scope, Target,
    MAX_FAN_IN, MAX_NODES, MAX_OUTPUTS, MAX_ROUTES, MAX_SLOTS,
};
use purloom_devices::Modulation;
use std::collections::HashSet;
use std::fmt::Debug;
use std::hint::black_box;

fn pool() -> (Vec<NodeId>, Vec<OutputId>) {
    let mut builder = RoutingBuilder::new();
    let nodes = (0..MAX_NODES)
        .map(|_| builder.add_node(Scope::Global).unwrap())
        .collect();
    let outputs = (0..MAX_OUTPUTS)
        .map(|_| builder.add_output(Scope::Global).unwrap())
        .collect();
    (nodes, outputs)
}

struct World {
    b: RoutingBuilder,
    n: Vec<NodeId>,
    o: Vec<OutputId>,
}

fn world(nodes: &[Scope], outputs: &[Scope]) -> World {
    let mut b = RoutingBuilder::new();
    let n = nodes.iter().map(|s| b.add_node(*s).unwrap()).collect();
    let o = outputs.iter().map(|s| b.add_output(*s).unwrap()).collect();
    World { b, n, o }
}

fn globals(count: usize) -> World {
    world(&vec![Scope::Global; count], &[Scope::Global; 4])
}

impl World {
    fn link(&mut self, source: usize, target: usize) -> usize {
        self.link_slot(source, target, 0)
    }

    fn link_slot(&mut self, source: usize, target: usize, slot: u8) -> usize {
        self.b
            .add_route(Route::new(
                self.n[source],
                Target::Node(self.n[target], slot),
                0.5,
            ))
            .unwrap()
    }

    fn link_output(&mut self, source: usize, output: usize) -> usize {
        self.b
            .add_route(Route::new(
                self.n[source],
                Target::Output(self.o[output]),
                0.5,
            ))
            .unwrap()
    }

    fn edges(&mut self, edges: &[(usize, usize)]) {
        for (source, target) in edges {
            self.link(*source, *target);
        }
    }

    fn plan(&self) -> RoutingPlan {
        self.b.compile().unwrap()
    }

    fn order(&self) -> Vec<usize> {
        indices(self.plan().order())
    }

    fn cycle(&self) -> Vec<usize> {
        match self.b.compile() {
            Err(RoutingError::Cycle { path }) => indices(&path),
            other => panic!("expected a cycle, got {other:?}"),
        }
    }
}

type Case = (usize, Vec<(usize, usize)>, Vec<usize>);
type AnyCase = (usize, Vec<(usize, usize)>, Vec<Vec<usize>>);

fn indices(ids: &[NodeId]) -> Vec<usize> {
    ids.iter().map(|id| id.index()).collect()
}

fn order_of(count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut w = globals(count);
    w.edges(edges);
    w.order()
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    routes: Vec<Route>,
    nodes: usize,
    outputs: usize,
    scopes: Vec<Option<Scope>>,
    plan: Result<RoutingPlan, RoutingError>,
}

fn snapshot(builder: &RoutingBuilder, probe: &[NodeId]) -> Snapshot {
    Snapshot {
        routes: builder.routes().to_vec(),
        nodes: builder.node_count(),
        outputs: builder.output_count(),
        scopes: probe.iter().map(|id| builder.scope_of_node(*id)).collect(),
        plan: builder.compile(),
    }
}

fn expect_atomic_failure<T: Debug>(
    builder: &mut RoutingBuilder,
    probe: &[NodeId],
    expected: RoutingError,
    call: impl FnOnce(&mut RoutingBuilder) -> Result<T, RoutingError>,
) {
    let before = snapshot(builder, probe);
    let result = call(builder);
    assert_eq!(result.unwrap_err(), expected);
    assert_eq!(snapshot(builder, probe), before);
}

fn sentinel() -> Modulation {
    Modulation {
        source: 7.0,
        amount: 7.0,
    }
}

#[derive(Clone, Copy)]
enum Tgt {
    N(usize, u8),
    O(usize),
}

impl World {
    fn target(&self, target: Tgt) -> Target {
        match target {
            Tgt::N(node, slot) => Target::Node(self.n[node], slot),
            Tgt::O(output) => Target::Output(self.o[output]),
        }
    }
}

fn fill_to_fan_in(w: &mut World, source: usize, target: Tgt, count: usize) {
    let target = w.target(target);
    fill_target(w, source, target, count);
}

fn fill_target(w: &mut World, source: usize, target: Target, count: usize) {
    for _ in 0..count {
        w.b.add_route(Route::new(w.n[source], target, 0.25))
            .unwrap();
    }
}

#[test]
fn constants_have_the_specified_values() {
    assert_eq!(MAX_NODES, 64);
    assert_eq!(MAX_OUTPUTS, 256);
    assert_eq!(MAX_ROUTES, 512);
    assert_eq!(MAX_FAN_IN, 32);
    assert_eq!(MAX_SLOTS, 16);
}

#[test]
fn trait_surface_matches_the_specification() {
    fn copy_hash_ord<T: Copy + Clone + Debug + PartialEq + Eq + std::hash::Hash + Ord>() {}
    fn copy_hash<T: Copy + Clone + Debug + PartialEq + Eq + std::hash::Hash>() {}
    fn clone_eq<T: Clone + Debug + PartialEq + Eq + std::error::Error>() {}
    fn clone_partial<T: Clone + Debug + PartialEq>() {}
    fn send_sync<T: Send + Sync>() {}
    copy_hash_ord::<NodeId>();
    copy_hash_ord::<OutputId>();
    copy_hash::<Scope>();
    copy_hash::<Target>();
    clone_eq::<RoutingError>();
    clone_partial::<Route>();
    clone_partial::<RoutingPlan>();
    send_sync::<RoutingPlan>();
    let _ = RoutingBuilder::default();
}

#[test]
fn ids_are_dense_sequential_and_ordered() {
    let mut b = RoutingBuilder::new();
    let nodes: Vec<NodeId> = (0..5).map(|_| b.add_node(Scope::Voice).unwrap()).collect();
    let outputs: Vec<OutputId> = (0..3)
        .map(|_| b.add_output(Scope::Global).unwrap())
        .collect();
    assert_eq!(indices(&nodes), vec![0, 1, 2, 3, 4]);
    assert_eq!(
        outputs.iter().map(|o| o.index()).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert!(nodes[1] < nodes[2]);
    assert!(outputs[2] > outputs[0]);
    assert_eq!(nodes[3], nodes[3]);
    assert_ne!(nodes[3], nodes[4]);
    let set: HashSet<NodeId> = nodes.iter().copied().collect();
    assert_eq!(set.len(), 5);
    let targets: HashSet<Target> = [
        Target::Node(nodes[0], 0),
        Target::Node(nodes[0], 1),
        Target::Node(nodes[1], 0),
        Target::Output(outputs[0]),
        Target::Output(outputs[0]),
    ]
    .into_iter()
    .collect();
    assert_eq!(targets.len(), 4);
}

#[test]
fn route_new_defaults_and_public_fields() {
    let (nodes, outputs) = pool();
    let route = Route::new(nodes[3], Target::Output(outputs[7]), -0.75);
    assert_eq!(route.source, nodes[3]);
    assert_eq!(route.target, Target::Output(outputs[7]));
    assert_eq!(route.amount, -0.75);
    assert!(route.enabled);
    assert_eq!(route.name, "");
    let node_route = Route::new(nodes[1], Target::Node(nodes[2], 9), 0.5);
    assert_eq!(node_route.target, Target::Node(nodes[2], 9));
}

#[test]
fn every_error_variant_displays_and_boxes() {
    let (nodes, outputs) = pool();
    let all = [
        RoutingError::TooManyNodes,
        RoutingError::TooManyOutputs,
        RoutingError::TooManyRoutes,
        RoutingError::UnknownNode,
        RoutingError::UnknownOutput,
        RoutingError::InvalidSlot,
        RoutingError::InvalidAmount,
        RoutingError::ScopeMismatch { route: 4 },
        RoutingError::FanInExceeded {
            target: Target::Output(outputs[0]),
        },
        RoutingError::Cycle {
            path: vec![nodes[0], nodes[1]],
        },
        RoutingError::UnknownRoute,
    ];
    for error in &all {
        assert!(!error.to_string().is_empty());
        let boxed: Box<dyn std::error::Error> = Box::new(error.clone());
        assert_eq!(boxed.to_string(), error.to_string());
    }
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(a == b, i == j);
        }
    }
}

#[test]
fn node_limit_is_exactly_max_nodes() {
    let mut b = RoutingBuilder::new();
    for i in 0..MAX_NODES {
        let id = b.add_node(Scope::Global).unwrap();
        assert_eq!(id.index(), i);
    }
    let (probe, _) = pool();
    expect_atomic_failure(&mut b, &probe, RoutingError::TooManyNodes, |b| {
        b.add_node(Scope::Voice)
    });
    expect_atomic_failure(&mut b, &probe, RoutingError::TooManyNodes, |b| {
        b.add_node(Scope::Global)
    });
    assert_eq!(b.node_count(), MAX_NODES);
    assert!(b.add_output(Scope::Voice).is_ok());
}

#[test]
fn output_limit_is_exactly_max_outputs() {
    let mut b = RoutingBuilder::new();
    for i in 0..MAX_OUTPUTS {
        let id = b.add_output(Scope::Voice).unwrap();
        assert_eq!(id.index(), i);
    }
    let (probe, _) = pool();
    expect_atomic_failure(&mut b, &probe, RoutingError::TooManyOutputs, |b| {
        b.add_output(Scope::Global)
    });
    assert_eq!(b.output_count(), MAX_OUTPUTS);
    assert!(b.add_node(Scope::Global).is_ok());
}

#[test]
fn route_limit_is_exactly_max_routes_and_frees_on_removal() {
    let mut w = globals(40);
    let (probe, _) = pool();
    for i in 0..MAX_ROUTES {
        let source = i % 40;
        let target = Target::Node(w.n[(i * 7 + 1) % 40], (i % MAX_SLOTS) as u8);
        let index = w.b.add_route(Route::new(w.n[source], target, 0.5)).unwrap();
        assert_eq!(index, i);
    }
    assert_eq!(w.b.routes().len(), MAX_ROUTES);
    let valid = Route::new(w.n[0], Target::Output(w.o[0]), 0.5);
    expect_atomic_failure(&mut w.b, &probe, RoutingError::TooManyRoutes, |b| {
        b.add_route(valid.clone())
    });
    let invalid = Route::new(probe[63], Target::Output(w.o[0]), f32::NAN);
    expect_atomic_failure(&mut w.b, &probe, RoutingError::TooManyRoutes, |b| {
        b.add_route(invalid)
    });
    w.b.remove_route(100).unwrap();
    assert_eq!(w.b.add_route(valid.clone()), Ok(MAX_ROUTES - 1));
    expect_atomic_failure(&mut w.b, &probe, RoutingError::TooManyRoutes, |b| {
        b.add_route(valid)
    });
}

#[test]
fn full_size_graph_compiles_with_hand_computed_order_and_costs() {
    let mut w = globals(MAX_NODES);
    for target in 0..16 {
        fill_to_fan_in(&mut w, 63, Tgt::N(target, 0), MAX_FAN_IN);
    }
    assert_eq!(w.b.routes().len(), MAX_ROUTES);
    let plan = w.plan();
    assert_eq!(plan.node_count(), 64);
    assert_eq!(plan.route_count(), 512);
    assert_eq!(plan.cost(), 576);
    let mut expected: Vec<usize> = (16..64).collect();
    expected.extend(0..16);
    assert_eq!(indices(plan.order()), expected);
    assert_eq!(plan.fan_in(Target::Node(w.n[15], 0)), 32);
    assert_eq!(plan.fan_in(Target::Node(w.n[16], 0)), 0);
}

#[test]
fn fan_in_limit_is_exactly_max_fan_in_for_node_slots_and_outputs() {
    let mut w = globals(4);
    let slot_target = Target::Node(w.n[1], 3);
    fill_target(&mut w, 0, slot_target, MAX_FAN_IN);
    assert!(w.b.compile().is_ok());
    assert_eq!(w.plan().fan_in(slot_target), 32);
    w.b.add_route(Route::new(w.n[2], slot_target, 0.5)).unwrap();
    assert_eq!(
        w.b.compile(),
        Err(RoutingError::FanInExceeded {
            target: slot_target
        })
    );
    w.b.set_route_enabled(MAX_FAN_IN, false).unwrap();
    assert!(w.b.compile().is_ok());

    let mut w = globals(4);
    let output_target = Target::Output(w.o[2]);
    fill_target(&mut w, 3, output_target, MAX_FAN_IN);
    assert!(w.b.compile().is_ok());
    w.b.add_route(Route::new(w.n[0], output_target, 0.5))
        .unwrap();
    assert_eq!(
        w.b.compile(),
        Err(RoutingError::FanInExceeded {
            target: output_target
        })
    );
}

#[test]
fn fan_in_is_counted_per_target_not_per_node() {
    let mut w = globals(4);
    for slot in 0..4 {
        fill_to_fan_in(&mut w, 0, Tgt::N(1, slot), MAX_FAN_IN);
    }
    fill_to_fan_in(&mut w, 0, Tgt::N(2, 0), MAX_FAN_IN);
    fill_to_fan_in(&mut w, 0, Tgt::O(1), MAX_FAN_IN);
    fill_to_fan_in(&mut w, 0, Tgt::O(2), MAX_FAN_IN);
    let plan = w.plan();
    for slot in 0..4 {
        assert_eq!(plan.fan_in(Target::Node(w.n[1], slot)), 32);
    }
    assert_eq!(plan.fan_in(Target::Node(w.n[1], 4)), 0);
    assert_eq!(plan.fan_in(Target::Output(w.o[1])), 32);
    assert_eq!(plan.fan_in(Target::Output(w.o[0])), 0);
    assert_eq!(plan.route_count(), 7 * 32);
}

#[test]
fn fan_in_error_reports_the_smallest_target_regardless_of_insertion_order() {
    let mut w = globals(10);
    let targets = [
        Target::Output(w.o[1]),
        Target::Output(w.o[0]),
        Target::Node(w.n[7], 0),
        Target::Node(w.n[3], 5),
        Target::Node(w.n[3], 2),
    ];
    for target in targets {
        fill_target(&mut w, 9, target, MAX_FAN_IN + 1);
    }
    let expectations = [
        Target::Node(w.n[3], 2),
        Target::Node(w.n[3], 5),
        Target::Node(w.n[7], 0),
        Target::Output(w.o[0]),
        Target::Output(w.o[1]),
    ];
    for expected in expectations {
        assert_eq!(
            w.b.compile(),
            Err(RoutingError::FanInExceeded { target: expected })
        );
        let victim: Vec<usize> =
            w.b.routes()
                .iter()
                .enumerate()
                .filter(|(_, r)| r.target == expected)
                .map(|(i, _)| i)
                .collect();
        for index in victim {
            w.b.set_route_enabled(index, false).unwrap();
        }
    }
    assert!(w.b.compile().is_ok());
}

#[test]
fn fan_in_is_checked_before_cycles() {
    let mut w = globals(4);
    w.edges(&[(0, 1), (1, 0)]);
    fill_to_fan_in(&mut w, 3, Tgt::O(3), MAX_FAN_IN + 1);
    assert_eq!(
        w.b.compile(),
        Err(RoutingError::FanInExceeded {
            target: Target::Output(w.o[3])
        })
    );
    let last = w.b.routes().len() - 1;
    w.b.set_route_enabled(last, false).unwrap();
    assert_eq!(w.cycle(), vec![0, 1]);
}

#[test]
fn add_route_validation_order_is_exact() {
    let (probe, probe_outputs) = pool();
    let mut w = world(
        &[Scope::Global, Scope::Voice],
        &[Scope::Global, Scope::Voice],
    );
    let g = w.n[0];
    let v = w.n[1];
    let unknown_node = probe[2];
    let unknown_output = probe_outputs[1 + 1];
    let cases: Vec<(Route, RoutingError)> = vec![
        (
            Route::new(unknown_node, Target::Output(unknown_output), f32::NAN),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(g, Target::Node(unknown_node, 255), f32::NAN),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(v, Target::Node(unknown_node, 16), 5.0),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(g, Target::Output(unknown_output), f32::NAN),
            RoutingError::UnknownOutput,
        ),
        (
            Route::new(v, Target::Output(unknown_output), 2.0),
            RoutingError::UnknownOutput,
        ),
        (
            Route::new(g, Target::Node(v, 16), f32::NAN),
            RoutingError::InvalidSlot,
        ),
        (
            Route::new(v, Target::Node(g, 255), 0.5),
            RoutingError::InvalidSlot,
        ),
        (
            Route::new(v, Target::Node(g, 16), 9.0),
            RoutingError::InvalidSlot,
        ),
        (
            Route::new(v, Target::Node(g, 0), 1.5),
            RoutingError::InvalidAmount,
        ),
        (
            Route::new(v, Target::Output(w.o[0]), f32::INFINITY),
            RoutingError::InvalidAmount,
        ),
        (
            Route::new(v, Target::Output(w.o[0]), 0.5),
            RoutingError::ScopeMismatch { route: 0 },
        ),
    ];
    for (route, expected) in cases {
        expect_atomic_failure(&mut w.b, &probe, expected, |b| b.add_route(route));
    }
}

#[test]
fn unknown_source_and_unknown_target_node_are_both_unknown_node() {
    let (probe, _) = pool();
    let mut w = world(&[Scope::Global; 3], &[Scope::Global]);
    let ok_source = w.n[2];
    let foreign_high = probe[3];
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownNode, |b| {
        b.add_route(Route::new(foreign_high, Target::Node(ok_source, 0), 0.1))
    });
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownNode, |b| {
        b.add_route(Route::new(ok_source, Target::Node(foreign_high, 0), 0.1))
    });
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownNode, |b| {
        b.add_route(Route::new(probe[63], Target::Node(probe[63], 0), 0.1))
    });
    assert!(w
        .b
        .add_route(Route::new(probe[2], Target::Node(probe[1], 0), 0.1))
        .is_ok());
}

#[test]
fn unknown_output_boundary_is_the_output_count() {
    let (probe, probe_outputs) = pool();
    let mut w = world(&[Scope::Global], &[Scope::Global, Scope::Global]);
    let source = w.n[0];
    assert_eq!(
        w.b.add_route(Route::new(source, Target::Output(probe_outputs[1]), 0.0)),
        Ok(0)
    );
    for index in [2, 3, 255] {
        expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownOutput, |b| {
            b.add_route(Route::new(
                source,
                Target::Output(probe_outputs[index]),
                0.0,
            ))
        });
    }
}

#[test]
fn slot_bounds_are_zero_to_fifteen() {
    let (probe, _) = pool();
    let mut w = world(&[Scope::Global, Scope::Global], &[Scope::Global]);
    let (a, b) = (w.n[0], w.n[1]);
    assert_eq!(w.b.add_route(Route::new(a, Target::Node(b, 0), 0.5)), Ok(0));
    assert_eq!(
        w.b.add_route(Route::new(a, Target::Node(b, 15), 0.5)),
        Ok(1)
    );
    for slot in [16u8, 17, 31, 128, 255] {
        expect_atomic_failure(&mut w.b, &probe, RoutingError::InvalidSlot, |builder| {
            builder.add_route(Route::new(a, Target::Node(b, slot), 0.5))
        });
    }
    let plan = w.plan();
    assert_eq!(plan.fan_in(Target::Node(b, 0)), 1);
    assert_eq!(plan.fan_in(Target::Node(b, 15)), 1);
    assert_eq!(plan.fan_in(Target::Node(b, 16)), 0);
    assert_eq!(plan.fan_in(Target::Node(b, 255)), 0);
    let mut out = [Modulation {
        source: 9.0,
        amount: 9.0,
    }; 2];
    assert_eq!(
        plan.gather(Target::Node(b, 16), &[1.0, 1.0], &mut out),
        Ok(0)
    );
    assert_eq!(
        plan.gather(Target::Node(b, 255), &[1.0, 1.0], &mut out),
        Ok(0)
    );
    assert_eq!(out[0].source, 9.0);
}

#[test]
fn amount_bounds_are_minus_one_to_one_and_finite() {
    let (probe, _) = pool();
    let mut w = world(&[Scope::Global, Scope::Global], &[Scope::Global]);
    let (a, b) = (w.n[0], w.n[1]);
    let valid = [
        -1.0,
        1.0,
        0.0,
        -0.0,
        0.999_999_9,
        -0.999_999_9,
        f32::EPSILON,
        f32::MIN_POSITIVE,
        -f32::MIN_POSITIVE,
        f32::from_bits(1),
        -f32::from_bits(1),
        f32::from_bits(0x007f_ffff),
    ];
    for amount in valid {
        assert!(
            w.b.add_route(Route::new(a, Target::Node(b, 0), amount))
                .is_ok(),
            "{amount}"
        );
        assert!(
            w.b.add_route(Route::new(a, Target::Output(w.o[0]), amount))
                .is_ok(),
            "{amount}"
        );
    }
    let invalid = [
        1.000_000_1,
        -1.000_000_1,
        f32::from_bits(1.0f32.to_bits() + 1),
        f32::from_bits((-1.0f32).to_bits() + 1),
        2.0,
        -2.0,
        f32::MAX,
        f32::MIN,
        f32::NAN,
        -f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x7fc0_0001),
    ];
    for amount in invalid {
        expect_atomic_failure(&mut w.b, &probe, RoutingError::InvalidAmount, |builder| {
            builder.add_route(Route::new(a, Target::Node(b, 0), amount))
        });
        expect_atomic_failure(&mut w.b, &probe, RoutingError::InvalidAmount, |builder| {
            builder.add_route(Route::new(a, Target::Output(w.o[0]), amount))
        });
    }
}

#[test]
fn set_route_amount_uses_the_same_bounds_and_is_atomic() {
    let (probe, _) = pool();
    let mut w = globals(2);
    let index = w.link(0, 1);
    for amount in [-1.0, 1.0, 0.0, 0.3] {
        assert_eq!(w.b.set_route_amount(index, amount), Ok(()));
        assert_eq!(w.b.routes()[index].amount, amount);
    }
    for amount in [
        1.000_000_1,
        -1.000_000_1,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        3.0,
    ] {
        expect_atomic_failure(&mut w.b, &probe, RoutingError::InvalidAmount, |b| {
            b.set_route_amount(index, amount)
        });
    }
    for bad_index in [1, 2, 100, usize::MAX] {
        expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownRoute, |b| {
            b.set_route_amount(bad_index, 0.5)
        });
        expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownRoute, |b| {
            b.set_route_enabled(bad_index, false)
        });
        expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownRoute, |b| {
            b.set_route_name(bad_index, "x")
        });
        expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownRoute, |b| {
            b.remove_route(bad_index)
        });
    }
}

#[test]
fn scope_rules_for_all_four_combinations_on_nodes_and_outputs() {
    let (probe, _) = pool();
    let mut w = world(
        &[Scope::Global, Scope::Voice, Scope::Global, Scope::Voice],
        &[Scope::Global, Scope::Voice],
    );
    let (g, v, g2, v2) = (w.n[0], w.n[1], w.n[2], w.n[3]);
    let (og, ov) = (w.o[0], w.o[1]);
    assert_eq!(
        w.b.add_route(Route::new(g, Target::Node(g2, 0), 0.5)),
        Ok(0)
    );
    assert_eq!(w.b.add_route(Route::new(g, Target::Node(v, 0), 0.5)), Ok(1));
    assert_eq!(w.b.add_route(Route::new(g, Target::Output(og), 0.5)), Ok(2));
    assert_eq!(w.b.add_route(Route::new(g, Target::Output(ov), 0.5)), Ok(3));
    assert_eq!(
        w.b.add_route(Route::new(v, Target::Node(v2, 0), 0.5)),
        Ok(4)
    );
    assert_eq!(w.b.add_route(Route::new(v, Target::Node(v, 3), 0.5)), Ok(5));
    assert_eq!(w.b.add_route(Route::new(v, Target::Output(ov), 0.5)), Ok(6));
    expect_atomic_failure(
        &mut w.b,
        &probe,
        RoutingError::ScopeMismatch { route: 7 },
        |b| b.add_route(Route::new(v, Target::Node(g, 0), 0.5)),
    );
    expect_atomic_failure(
        &mut w.b,
        &probe,
        RoutingError::ScopeMismatch { route: 7 },
        |b| b.add_route(Route::new(v2, Target::Node(g2, 5), 0.5)),
    );
    expect_atomic_failure(
        &mut w.b,
        &probe,
        RoutingError::ScopeMismatch { route: 7 },
        |b| b.add_route(Route::new(v, Target::Output(og), 0.5)),
    );
    let mut disabled = Route::new(v, Target::Output(og), 0.5);
    disabled.enabled = false;
    expect_atomic_failure(
        &mut w.b,
        &probe,
        RoutingError::ScopeMismatch { route: 7 },
        |b| b.add_route(disabled),
    );
    w.b.remove_route(0).unwrap();
    expect_atomic_failure(
        &mut w.b,
        &probe,
        RoutingError::ScopeMismatch { route: 6 },
        |b| b.add_route(Route::new(v, Target::Node(g, 0), 0.5)),
    );
    assert_eq!(w.b.scope_of_node(g), Some(Scope::Global));
    assert_eq!(w.b.scope_of_node(v), Some(Scope::Voice));
    assert_eq!(w.b.scope_of_node(probe[4]), None);
    assert_eq!(w.b.scope_of_node(probe[63]), None);
}

#[test]
fn disabled_routes_are_validated_at_add_time() {
    let (probe, _) = pool();
    let mut w = globals(2);
    let (a, b) = (w.n[0], w.n[1]);
    let make = |target: Target, amount: f32| {
        let mut route = Route::new(a, target, amount);
        route.enabled = false;
        route
    };
    expect_atomic_failure(&mut w.b, &probe, RoutingError::InvalidSlot, |builder| {
        builder.add_route(make(Target::Node(b, 16), 0.5))
    });
    expect_atomic_failure(&mut w.b, &probe, RoutingError::InvalidAmount, |builder| {
        builder.add_route(make(Target::Node(b, 0), f32::NAN))
    });
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownNode, |builder| {
        builder.add_route(make(Target::Node(probe[9], 0), 0.5))
    });
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownOutput, |builder| {
        builder.add_route(make(Target::Output(pool().1[200]), 0.5))
    });
    assert_eq!(w.b.add_route(make(Target::Node(b, 0), 0.5)), Ok(0));
    assert!(!w.b.routes()[0].enabled);
}

#[test]
fn disabled_routes_do_not_count_anywhere_in_the_plan() {
    let mut w = globals(5);
    w.edges(&[(0, 1), (1, 0), (4, 2)]);
    w.link_output(3, 0);
    let (cycle_a, cycle_b) = (0, 1);
    w.b.set_route_enabled(cycle_a, false).unwrap();
    let plan = w.plan();
    assert_eq!(plan.route_count(), 3);
    assert_eq!(plan.cost(), 8);
    assert_eq!(indices(plan.order()), vec![1, 0, 3, 4, 2]);
    assert_eq!(plan.fan_in(Target::Node(w.n[1], 0)), 0);
    assert_eq!(plan.fan_in(Target::Node(w.n[0], 0)), 1);
    let mut out = [sentinel(); 4];
    assert_eq!(
        plan.gather(Target::Node(w.n[1], 0), &[0.5; 5], &mut out),
        Ok(0)
    );
    w.b.set_route_enabled(cycle_a, true).unwrap();
    assert_eq!(w.cycle(), vec![0, 1]);
    w.b.set_route_enabled(cycle_b, false).unwrap();
    assert_eq!(w.plan().route_count(), 3);
}

#[test]
fn enabling_a_cycle_closing_route_breaks_compile_until_disabled_again() {
    let mut w = globals(4);
    w.edges(&[(0, 1), (1, 2), (2, 3)]);
    let closing = w.link(3, 0);
    w.b.set_route_enabled(closing, false).unwrap();
    let before = w.plan();
    assert_eq!(indices(before.order()), vec![0, 1, 2, 3]);
    for _ in 0..3 {
        w.b.set_route_enabled(closing, true).unwrap();
        assert_eq!(w.cycle(), vec![0, 1, 2, 3]);
        w.b.set_route_enabled(closing, false).unwrap();
        assert_eq!(w.plan(), before);
    }
    assert_eq!(w.b.routes().len(), 4);
}

#[test]
fn set_route_enabled_and_amount_do_not_reorder_routes() {
    let mut w = globals(3);
    let a = w.link(0, 2);
    let b = w.link(1, 2);
    w.b.set_route_enabled(a, false).unwrap();
    w.b.set_route_enabled(a, true).unwrap();
    w.b.set_route_amount(a, -0.5).unwrap();
    let mut out = [sentinel(); 4];
    let n = w
        .plan()
        .gather(Target::Node(w.n[2], 0), &[0.1, 0.2, 0.3], &mut out)
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!((out[0].source, out[0].amount), (0.1, -0.5));
    assert_eq!((out[1].source, out[1].amount), (0.2, 0.5));
    assert_eq!((a, b), (0, 1));
}

#[test]
fn remove_route_returns_the_route_and_shifts_later_routes_down() {
    let (probe, _) = pool();
    let mut w = globals(4);
    w.link(0, 1);
    w.link(1, 2);
    w.link(2, 3);
    w.b.set_route_name(1, "middle").unwrap();
    let removed = w.b.remove_route(1).unwrap();
    assert_eq!(removed.source, w.n[1]);
    assert_eq!(removed.target, Target::Node(w.n[2], 0));
    assert_eq!(removed.name, "middle");
    assert_eq!(w.b.routes().len(), 2);
    assert_eq!(w.b.routes()[0].source, w.n[0]);
    assert_eq!(w.b.routes()[1].source, w.n[2]);
    assert_eq!(w.order(), vec![0, 1, 2, 3]);
    assert_eq!(w.plan().route_count(), 2);
    let last = w.b.remove_route(1).unwrap();
    assert_eq!(last.source, w.n[2]);
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownRoute, |b| {
        b.remove_route(1)
    });
    assert!(w.b.remove_route(0).is_ok());
    expect_atomic_failure(&mut w.b, &probe, RoutingError::UnknownRoute, |b| {
        b.remove_route(0)
    });
    assert_eq!(w.b.add_route(removed), Ok(0));
}

#[test]
fn removing_from_the_middle_preserves_the_order_of_all_other_routes() {
    let mut w = globals(6);
    for target in 1..6 {
        let index = w.link(0, target);
        w.b.set_route_name(index, format!("r{index}")).unwrap();
    }
    let removed = w.b.remove_route(1).unwrap();
    assert_eq!(removed.name, "r1");
    let names: Vec<&str> = w.b.routes().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["r0", "r2", "r3", "r4"]);
    let removed = w.b.remove_route(0).unwrap();
    assert_eq!(removed.name, "r0");
    let names: Vec<&str> = w.b.routes().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["r2", "r3", "r4"]);
    let removed = w.b.remove_route(2).unwrap();
    assert_eq!(removed.name, "r4");
    let names: Vec<&str> = w.b.routes().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["r2", "r3"]);
}

#[test]
fn removing_a_cycle_route_and_readding_it_reproduces_the_failure() {
    let mut w = globals(3);
    w.edges(&[(0, 1), (1, 2)]);
    let closing = w.link(2, 0);
    assert_eq!(w.cycle(), vec![0, 1, 2]);
    let route = w.b.remove_route(closing).unwrap();
    assert_eq!(w.order(), vec![0, 1, 2]);
    w.b.add_route(route).unwrap();
    assert_eq!(w.cycle(), vec![0, 1, 2]);
}

#[test]
fn builder_accessors_report_counts_and_scopes() {
    let (probe, _) = pool();
    let mut w = world(
        &[Scope::Voice, Scope::Global, Scope::Voice],
        &[Scope::Voice],
    );
    assert_eq!(w.b.node_count(), 3);
    assert_eq!(w.b.output_count(), 1);
    assert_eq!(w.b.scope_of_node(w.n[0]), Some(Scope::Voice));
    assert_eq!(w.b.scope_of_node(w.n[1]), Some(Scope::Global));
    assert_eq!(w.b.scope_of_node(w.n[2]), Some(Scope::Voice));
    assert_eq!(w.b.scope_of_node(probe[3]), None);
    w.b.add_node(Scope::Global).unwrap();
    assert_eq!(w.b.node_count(), 4);
    w.b.add_output(Scope::Global).unwrap();
    assert_eq!(w.b.output_count(), 2);
    assert!(w.b.routes().is_empty());
}

#[test]
fn route_names_live_on_the_builder_and_do_not_affect_the_plan() {
    let mut w = globals(3);
    w.edges(&[(0, 1), (1, 2)]);
    let baseline = w.plan();
    assert_eq!(w.b.routes()[0].name, "");
    w.b.set_route_name(0, "vibrato").unwrap();
    w.b.set_route_name(1, String::from("pad")).unwrap();
    assert_eq!(w.b.routes()[0].name, "vibrato");
    assert_eq!(w.b.routes()[1].name, "pad");
    assert_eq!(w.plan(), baseline);
    w.b.set_route_name(0, "").unwrap();
    assert_eq!(w.b.routes()[0].name, "");
    let mut named = Route::new(w.n[0], Target::Output(w.o[0]), 0.5);
    named.name = "carried".to_string();
    let index = w.b.add_route(named).unwrap();
    assert_eq!(w.b.routes()[index].name, "carried");
    assert_eq!(w.plan().route_count(), 3);
}

#[test]
fn compile_never_mutates_the_builder_and_is_repeatable() {
    let (probe, _) = pool();
    let mut w = world(
        &[Scope::Global, Scope::Voice, Scope::Voice, Scope::Global],
        &[Scope::Voice, Scope::Global],
    );
    w.edges(&[(0, 1), (1, 2), (3, 0), (3, 2)]);
    w.link_output(1, 0);
    w.b.set_route_enabled(2, false).unwrap();
    let before = snapshot(&w.b, &probe);
    let first = w.b.compile();
    let second = w.b.compile();
    assert_eq!(first, second);
    assert_eq!(snapshot(&w.b, &probe), before);
    w.link(2, 1);
    w.link(1, 2);
    let c1 = w.b.compile();
    let c2 = w.b.compile();
    assert_eq!(c1, c2);
    assert!(matches!(c1, Err(RoutingError::Cycle { .. })));
}

#[test]
fn a_plan_is_a_snapshot_independent_of_later_builder_edits() {
    let mut w = globals(3);
    w.edges(&[(0, 1), (1, 2)]);
    let plan = w.plan();
    let copy = plan.clone();
    w.b.set_route_amount(0, -0.25).unwrap();
    w.b.set_route_enabled(1, false).unwrap();
    w.b.remove_route(0).unwrap();
    w.b.add_node(Scope::Global).unwrap();
    assert_eq!(plan, copy);
    assert_eq!(plan.route_count(), 2);
    let mut out = [sentinel(); 2];
    assert_eq!(
        plan.gather(Target::Node(w.n[1], 0), &[0.9, 0.0, 0.0], &mut out),
        Ok(1)
    );
    assert_eq!((out[0].source, out[0].amount), (0.9, 0.5));
    assert_ne!(w.plan(), plan);
}

#[test]
fn empty_builder_compiles_to_an_empty_plan() {
    let plan = RoutingBuilder::new().compile().unwrap();
    assert_eq!(plan.node_count(), 0);
    assert_eq!(plan.output_count(), 0);
    assert_eq!(plan.route_count(), 0);
    assert_eq!(plan.cost(), 0);
    assert!(plan.order().is_empty());
    assert!(plan.global_order().is_empty());
    assert!(plan.voice_order().is_empty());
    let (nodes, outputs) = pool();
    assert_eq!(plan.scope_of_node(nodes[0]), None);
    assert_eq!(plan.fan_in(Target::Node(nodes[0], 0)), 0);
    assert_eq!(plan.fan_in(Target::Output(outputs[0])), 0);
    let mut out = [sentinel(); 1];
    assert_eq!(
        plan.gather(Target::Output(outputs[0]), &[], &mut out),
        Ok(0)
    );
}

#[test]
fn plan_counts_include_isolated_nodes_and_outputs() {
    let mut w = world(
        &[Scope::Global, Scope::Voice, Scope::Voice],
        &[Scope::Global, Scope::Voice, Scope::Voice],
    );
    w.link(0, 1);
    let plan = w.plan();
    assert_eq!(plan.node_count(), 3);
    assert_eq!(plan.output_count(), 3);
    assert_eq!(plan.route_count(), 1);
    assert_eq!(plan.cost(), 4);
    assert_eq!(plan.scope_of_node(w.n[0]), Some(Scope::Global));
    assert_eq!(plan.scope_of_node(w.n[1]), Some(Scope::Voice));
    let (nodes, _) = pool();
    assert_eq!(plan.scope_of_node(nodes[3]), None);
}

#[test]
fn order_table_matches_hand_computed_kahn_smallest_first() {
    let table: Vec<Case> = vec![
        (1, vec![], vec![0]),
        (5, vec![], vec![0, 1, 2, 3, 4]),
        (3, vec![(0, 1), (1, 2)], vec![0, 1, 2]),
        (5, vec![(4, 3), (3, 2), (2, 1), (1, 0)], vec![4, 3, 2, 1, 0]),
        (4, vec![(0, 1), (0, 2), (1, 3), (2, 3)], vec![0, 1, 2, 3]),
        (4, vec![(3, 1), (3, 2), (1, 0), (2, 0)], vec![3, 1, 2, 0]),
        (4, vec![(0, 3), (0, 1), (3, 2), (1, 2)], vec![0, 1, 3, 2]),
        (4, vec![(3, 0), (1, 2)], vec![1, 2, 3, 0]),
        (6, vec![(5, 0), (4, 1), (3, 2)], vec![3, 2, 4, 1, 5, 0]),
        (5, vec![(4, 0)], vec![1, 2, 3, 4, 0]),
        (6, vec![(2, 5), (5, 1), (0, 4)], vec![0, 2, 3, 4, 5, 1]),
        (3, vec![(2, 0), (2, 0), (2, 0)], vec![1, 2, 0]),
        (
            8,
            vec![(7, 0), (7, 1), (7, 2), (7, 3), (7, 4), (7, 5), (7, 6)],
            vec![7, 0, 1, 2, 3, 4, 5, 6],
        ),
        (6, vec![(3, 0), (3, 1), (2, 3)], vec![2, 3, 0, 1, 4, 5]),
        (6, vec![(5, 4), (4, 3), (1, 0)], vec![1, 0, 2, 5, 4, 3]),
        (
            7,
            vec![(6, 2), (6, 4), (4, 1), (2, 1), (0, 3)],
            vec![0, 3, 5, 6, 2, 4, 1],
        ),
    ];
    for (count, edges, expected) in table {
        assert_eq!(order_of(count, &edges), expected, "{count} {edges:?}");
    }
}

#[test]
fn order_is_insertion_order_independent() {
    let edges = [(6, 2), (6, 4), (4, 1), (2, 1), (0, 3)];
    let expected = vec![0, 3, 5, 6, 2, 4, 1];
    let mut reversed = edges;
    reversed.reverse();
    assert_eq!(order_of(7, &reversed), expected);
    let rotated = [edges[2], edges[4], edges[0], edges[3], edges[1]];
    assert_eq!(order_of(7, &rotated), expected);
}

#[test]
fn order_uses_greedy_smallest_not_layered_levels() {
    assert_eq!(order_of(4, &[(3, 0), (1, 2)]), vec![1, 2, 3, 0]);
    assert_eq!(order_of(5, &[(4, 0), (3, 1)]), vec![2, 3, 1, 4, 0]);
}

#[test]
fn different_slots_of_one_node_and_duplicates_do_not_change_order() {
    let mut w = globals(3);
    w.link_slot(2, 0, 3);
    w.link_slot(2, 0, 7);
    w.link_slot(2, 0, 3);
    w.link_slot(1, 0, 15);
    assert_eq!(w.order(), vec![1, 2, 0]);
    assert_eq!(w.plan().fan_in(Target::Node(w.n[0], 3)), 2);
    assert_eq!(w.plan().fan_in(Target::Node(w.n[0], 7)), 1);
    assert_eq!(w.plan().fan_in(Target::Node(w.n[0], 15)), 1);
}

#[test]
fn output_routes_never_constrain_order_or_create_cycles() {
    let mut w = globals(4);
    w.link_output(3, 0);
    w.link_output(3, 1);
    w.link_output(0, 0);
    w.link_output(2, 2);
    w.link_output(2, 0);
    assert_eq!(w.order(), vec![0, 1, 2, 3]);
    assert_eq!(w.plan().route_count(), 5);
    assert_eq!(w.plan().fan_in(Target::Output(w.o[0])), 3);
}

#[test]
fn order_is_a_permutation_with_scope_subsequences() {
    let mut w = world(
        &[
            Scope::Voice,
            Scope::Global,
            Scope::Voice,
            Scope::Global,
            Scope::Voice,
            Scope::Global,
        ],
        &[Scope::Global, Scope::Voice],
    );
    w.edges(&[(1, 0), (3, 2), (5, 4), (3, 5), (0, 2)]);
    let plan = w.plan();
    let order = indices(plan.order());
    assert_eq!(order, vec![1, 0, 3, 2, 5, 4]);
    assert_eq!(indices(plan.global_order()), vec![1, 3, 5]);
    assert_eq!(indices(plan.voice_order()), vec![0, 2, 4]);
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn scope_subsequences_follow_dependencies_not_indices() {
    let mut w = world(
        &[Scope::Voice, Scope::Voice, Scope::Global, Scope::Global],
        &[Scope::Voice],
    );
    w.edges(&[(1, 0), (3, 2)]);
    let plan = w.plan();
    assert_eq!(indices(plan.order()), vec![1, 0, 3, 2]);
    assert_eq!(indices(plan.voice_order()), vec![1, 0]);
    assert_eq!(indices(plan.global_order()), vec![3, 2]);
    let all_voice = world(&[Scope::Voice; 3], &[]);
    let p = all_voice.plan();
    assert!(p.global_order().is_empty());
    assert_eq!(indices(p.voice_order()), vec![0, 1, 2]);
    let all_global = world(&[Scope::Global; 3], &[]);
    let p = all_global.plan();
    assert!(p.voice_order().is_empty());
    assert_eq!(indices(p.global_order()), vec![0, 1, 2]);
}

#[test]
fn cycle_paths_are_exact_for_unique_cycles() {
    let table: Vec<Case> = vec![
        (1, vec![(0, 0)], vec![0]),
        (4, vec![(0, 1), (3, 3)], vec![3]),
        (5, vec![(4, 4), (0, 1)], vec![4]),
        (2, vec![(1, 0), (0, 1)], vec![0, 1]),
        (2, vec![(0, 1), (1, 0)], vec![0, 1]),
        (2, vec![(0, 1), (0, 1), (1, 0)], vec![0, 1]),
        (3, vec![(0, 1), (1, 2), (2, 0)], vec![0, 1, 2]),
        (3, vec![(0, 2), (2, 1), (1, 0)], vec![0, 2, 1]),
        (3, vec![(2, 0), (1, 2), (0, 1)], vec![0, 1, 2]),
        (4, vec![(3, 1), (1, 2), (2, 3)], vec![1, 2, 3]),
        (6, vec![(0, 3), (3, 5), (5, 4), (4, 3)], vec![3, 5, 4]),
        (
            6,
            vec![(2, 4), (4, 3), (3, 2), (0, 2), (4, 5)],
            vec![2, 4, 3],
        ),
        (
            5,
            vec![(0, 4), (1, 4), (4, 3), (3, 2), (2, 4)],
            vec![2, 4, 3],
        ),
        (
            8,
            vec![
                (0, 5),
                (5, 2),
                (2, 7),
                (7, 1),
                (1, 6),
                (6, 3),
                (3, 4),
                (4, 0),
            ],
            vec![0, 5, 2, 7, 1, 6, 3, 4],
        ),
        (
            8,
            vec![
                (4, 0),
                (3, 4),
                (6, 3),
                (1, 6),
                (7, 1),
                (2, 7),
                (5, 2),
                (0, 5),
            ],
            vec![0, 5, 2, 7, 1, 6, 3, 4],
        ),
        (
            5,
            vec![(4, 3), (3, 2), (2, 1), (1, 0), (0, 4)],
            vec![0, 4, 3, 2, 1],
        ),
    ];
    for (count, edges, expected) in table {
        let mut w = globals(count);
        w.edges(&edges);
        assert_eq!(w.cycle(), expected, "{count} {edges:?}");
        assert_eq!(w.cycle(), expected);
    }
}

#[test]
fn maximal_rings_report_the_full_path() {
    let mut w = globals(MAX_NODES);
    for i in 0..MAX_NODES {
        w.link(i, (i + 1) % MAX_NODES);
    }
    assert_eq!(w.cycle(), (0..MAX_NODES).collect::<Vec<_>>());
    let mut w = globals(MAX_NODES);
    for i in 0..MAX_NODES {
        w.link((i + 1) % MAX_NODES, i);
    }
    let mut expected = vec![0];
    expected.extend((1..MAX_NODES).rev());
    assert_eq!(w.cycle(), expected);
    let mut w = globals(MAX_NODES);
    for i in (1..MAX_NODES).rev() {
        w.link(i, i - 1);
    }
    assert_eq!(w.order(), (0..MAX_NODES).rev().collect::<Vec<_>>());
}

#[test]
fn cycle_with_several_candidates_reports_a_valid_one_starting_at_its_minimum() {
    let cases: Vec<AnyCase> = vec![
        (
            3,
            vec![(0, 1), (1, 0), (1, 2), (2, 1)],
            vec![vec![0, 1], vec![1, 2]],
        ),
        (3, vec![(0, 1), (1, 0), (2, 2)], vec![vec![0, 1], vec![2]]),
        (
            3,
            vec![(0, 1), (1, 2), (2, 0), (0, 2)],
            vec![vec![0, 1, 2], vec![0, 2]],
        ),
        (
            4,
            vec![(2, 3), (3, 2), (0, 1), (1, 0)],
            vec![vec![0, 1], vec![2, 3]],
        ),
    ];
    for (count, edges, allowed) in cases {
        let mut w = globals(count);
        w.edges(&edges);
        let first = w.cycle();
        assert!(allowed.contains(&first), "{first:?} not in {allowed:?}");
        assert_eq!(w.cycle(), first);
    }
}

#[test]
fn cycles_through_distinct_slots_and_scopes_are_still_cycles() {
    let mut w = world(&[Scope::Voice, Scope::Voice, Scope::Voice], &[Scope::Voice]);
    w.link_slot(0, 1, 5);
    w.link_slot(1, 2, 15);
    w.link_slot(2, 0, 0);
    assert_eq!(w.cycle(), vec![0, 1, 2]);
}

#[test]
fn disabled_back_edge_in_a_long_chain_is_ignored_everywhere() {
    let mut w = globals(10);
    for i in 0..9 {
        w.link(i, i + 1);
    }
    let back = w.link(9, 0);
    assert_eq!(w.cycle(), (0..10).collect::<Vec<_>>());
    w.b.set_route_enabled(back, false).unwrap();
    let plan = w.plan();
    assert_eq!(indices(plan.order()), (0..10).collect::<Vec<_>>());
    assert_eq!(plan.route_count(), 9);
    assert_eq!(plan.fan_in(Target::Node(w.n[0], 0)), 0);
}

#[test]
fn gather_writes_enabled_routes_in_insertion_order_with_values() {
    let mut w = globals(4);
    let t = Target::Node(w.n[3], 1);
    let add = |w: &mut World, source: usize, target: Target, amount: f32, enabled: bool| {
        let mut route = Route::new(w.n[source], target, amount);
        route.enabled = enabled;
        w.b.add_route(route).unwrap();
    };
    add(&mut w, 0, t, 0.25, true);
    let slot0 = Target::Node(w.n[3], 0);
    add(&mut w, 2, slot0, 0.9, true);
    add(&mut w, 2, t, -0.5, true);
    add(&mut w, 1, t, 0.75, false);
    add(&mut w, 0, t, 1.0, true);
    let out0 = Target::Output(w.o[0]);
    add(&mut w, 2, out0, 0.1, true);
    add(&mut w, 2, t, 0.125, true);
    let plan = w.plan();
    let outputs = [0.1, 0.2, 0.3, 0.4];
    let mut out = [sentinel(); 8];
    let n = plan.gather(t, &outputs, &mut out).unwrap();
    assert_eq!(n, 4);
    assert_eq!(plan.fan_in(t), 4);
    let expected = [(0.1, 0.25), (0.3, -0.5), (0.1, 1.0), (0.3, 0.125)];
    for (got, want) in out.iter().zip(expected) {
        assert_eq!((got.source, got.amount), want);
    }
    for untouched in &out[4..] {
        assert_eq!((untouched.source, untouched.amount), (7.0, 7.0));
    }
    let mut out = [sentinel(); 2];
    assert_eq!(
        plan.gather(Target::Node(w.n[3], 0), &outputs, &mut out),
        Ok(1)
    );
    assert_eq!((out[0].source, out[0].amount), (0.3, 0.9));
    assert_eq!(
        plan.gather(Target::Output(w.o[0]), &outputs, &mut out),
        Ok(1)
    );
    assert_eq!((out[0].source, out[0].amount), (0.3, 0.1));
    assert_eq!(
        plan.gather(Target::Output(w.o[1]), &outputs, &mut out),
        Ok(0)
    );
    assert_eq!(
        plan.gather(Target::Node(w.n[0], 0), &outputs, &mut out),
        Ok(0)
    );
}

#[test]
fn gather_with_short_node_outputs_reads_zero_for_missing_sources() {
    let mut w = globals(5);
    let t = Target::Node(w.n[0], 2);
    for source in [4, 1, 3, 2] {
        w.b.add_route(Route::new(w.n[source], t, 0.5)).unwrap();
    }
    let plan = w.plan();
    let mut out = [sentinel(); 4];
    let cases: [(&[f32], [f32; 4]); 5] = [
        (&[], [0.0, 0.0, 0.0, 0.0]),
        (&[0.9], [0.0, 0.0, 0.0, 0.0]),
        (&[0.9, 0.8], [0.0, 0.8, 0.0, 0.0]),
        (&[0.9, 0.8, 0.7, 0.6], [0.0, 0.8, 0.6, 0.7]),
        (&[0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3], [0.5, 0.8, 0.6, 0.7]),
    ];
    for (outputs, expected) in cases {
        out.fill(sentinel());
        assert_eq!(plan.gather(t, outputs, &mut out), Ok(4));
        let got: Vec<f32> = out.iter().map(|m| m.source).collect();
        assert_eq!(got, expected, "{outputs:?}");
        assert!(out.iter().all(|m| m.amount == 0.5));
    }
}

#[test]
fn gather_with_a_short_out_is_refused_and_leaves_the_slice_alone() {
    let mut w = globals(4);
    let t = Target::Output(w.o[1]);
    for (source, amount) in [(0, 0.1), (1, 0.2), (2, 0.3), (3, 0.4)] {
        w.b.add_route(Route::new(w.n[source], t, amount)).unwrap();
    }
    let plan = w.plan();
    let outputs = [1.0, 2.0, 3.0, 4.0];
    let mut none: [Modulation; 0] = [];
    assert_eq!(
        plan.gather(t, &outputs, &mut none),
        Err(GatherError {
            required: 4,
            provided: 0
        })
    );
    for len in 1..=6usize {
        let mut out = vec![sentinel(); len];
        let result = plan.gather(t, &outputs, &mut out);
        if len < 4 {
            assert_eq!(
                result,
                Err(GatherError {
                    required: 4,
                    provided: len
                })
            );
            assert!(out.iter().all(|m| *m == sentinel()), "{len}");
            continue;
        }
        let n = result.unwrap();
        assert_eq!(n, 4);
        for i in 0..n {
            assert_eq!(out[i].source, outputs[i]);
            assert_eq!(out[i].amount, [0.1, 0.2, 0.3, 0.4][i]);
        }
        for untouched in &out[n..] {
            assert_eq!(untouched.source, 7.0);
        }
    }
}

#[test]
fn gather_and_fan_in_return_zero_for_out_of_range_targets() {
    let (probe_nodes, probe_outputs) = pool();
    let mut w = world(&[Scope::Global; 3], &[Scope::Global; 2]);
    w.link(0, 1);
    w.link_output(0, 1);
    let plan = w.plan();
    let mut out = [sentinel(); 3];
    let hostile = [
        Target::Node(probe_nodes[3], 0),
        Target::Node(probe_nodes[63], 15),
        Target::Node(w.n[1], 16),
        Target::Node(w.n[1], 255),
        Target::Node(probe_nodes[40], 255),
        Target::Output(probe_outputs[2]),
        Target::Output(probe_outputs[255]),
    ];
    for target in hostile {
        assert_eq!(plan.fan_in(target), 0, "{target:?}");
        assert_eq!(plan.gather(target, &[1.0, 1.0, 1.0], &mut out), Ok(0));
    }
    assert!(out.iter().all(|m| m.source == 7.0));
    assert_eq!(plan.fan_in(Target::Node(w.n[1], 0)), 1);
    assert_eq!(plan.fan_in(Target::Output(w.o[1])), 1);
}

#[test]
fn out_of_range_targets_never_alias_neighbouring_targets() {
    let (probe_nodes, probe_outputs) = pool();
    let mut w = world(&[Scope::Global; 3], &[Scope::Global; 3]);
    w.link_slot(0, 1, 0);
    w.link_slot(0, 2, 0);
    w.link_output(0, 0);
    w.link_output(1, 1);
    w.link_output(0, 2);
    let plan = w.plan();
    let mut hostile = Vec::new();
    for node in 0..3 {
        for slot in [16u8, 17, 31, 32, 48, 255] {
            hostile.push(Target::Node(w.n[node], slot));
        }
    }
    for node in [3, 4, 10, 63] {
        for slot in 0..4u8 {
            hostile.push(Target::Node(probe_nodes[node], slot));
        }
    }
    for output in [3, 4, 100, 255] {
        hostile.push(Target::Output(probe_outputs[output]));
    }
    let mut out = [sentinel(); 4];
    for target in hostile {
        assert_eq!(plan.fan_in(target), 0, "{target:?}");
        assert_eq!(
            plan.gather(target, &[0.5; 3], &mut out),
            Ok(0),
            "{target:?}"
        );
    }
    assert!(out.iter().all(|m| *m == sentinel()));
    assert_eq!(plan.fan_in(Target::Node(w.n[1], 0)), 1);
    assert_eq!(plan.fan_in(Target::Node(w.n[2], 0)), 1);
    assert_eq!(plan.fan_in(Target::Output(w.o[0])), 1);
    assert_eq!(plan.fan_in(Target::Output(w.o[2])), 1);
}

#[test]
fn gather_passes_values_through_without_clamping_or_sanitising() {
    let mut w = globals(5);
    let t = Target::Output(w.o[0]);
    for source in 0..5 {
        w.b.add_route(Route::new(w.n[source], t, -1.0)).unwrap();
    }
    w.b.add_route(Route::new(w.n[0], t, -0.0)).unwrap();
    let plan = w.plan();
    let values = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 37.5, -0.0];
    let mut out = [sentinel(); 6];
    assert_eq!(plan.gather(t, &values, &mut out), Ok(6));
    for i in 0..5 {
        assert_eq!(out[i].source.to_bits(), values[i].to_bits());
        assert_eq!(out[i].amount.to_bits(), (-1.0f32).to_bits());
    }
    assert_eq!(out[5].source.to_bits(), f32::NAN.to_bits());
    assert_eq!(out[5].amount.to_bits(), (-0.0f32).to_bits());
}

#[test]
fn duplicate_routes_between_the_same_pair_stack() {
    let mut w = globals(2);
    let t = Target::Node(w.n[1], 0);
    for amount in [0.5, 0.5, -0.25] {
        w.b.add_route(Route::new(w.n[0], t, amount)).unwrap();
    }
    let plan = w.plan();
    assert_eq!(plan.fan_in(t), 3);
    assert_eq!(plan.route_count(), 3);
    assert_eq!(plan.cost(), 5);
    let mut out = [sentinel(); 3];
    assert_eq!(plan.gather(t, &[0.6, 0.0], &mut out), Ok(3));
    let amounts: Vec<f32> = out.iter().map(|m| m.amount).collect();
    assert_eq!(amounts, vec![0.5, 0.5, -0.25]);
    assert!(out.iter().all(|m| m.source == 0.6));
}

#[test]
fn compile_twice_gives_equal_plans_and_equal_errors() {
    let mut w = world(
        &[Scope::Global, Scope::Voice, Scope::Voice, Scope::Global],
        &[Scope::Voice],
    );
    w.edges(&[(3, 1), (0, 1), (1, 2), (0, 3)]);
    w.link_output(2, 0);
    assert_eq!(w.b.compile(), w.b.compile());
    w.link(2, 1);
    let first = w.b.compile();
    assert_eq!(first, w.b.compile());
    assert!(matches!(first, Err(RoutingError::Cycle { .. })));
    let mut f = globals(2);
    fill_to_fan_in(&mut f, 0, Tgt::N(1, 0), MAX_FAN_IN + 3);
    assert_eq!(f.b.compile(), f.b.compile());
}

#[test]
fn identical_builders_compile_to_equal_plans_and_different_graphs_do_not() {
    let build = |edges: &[(usize, usize)]| {
        let mut w = globals(4);
        w.edges(edges);
        w.plan()
    };
    assert_eq!(build(&[(0, 1), (2, 3)]), build(&[(0, 1), (2, 3)]));
    assert_ne!(build(&[(0, 1), (2, 3)]), build(&[(0, 1)]));
    assert_ne!(build(&[(0, 1)]), build(&[(1, 0)]));
    assert_ne!(build(&[(0, 1)]), build(&[(0, 2)]));
}

#[test]
fn plan_distinguishes_amounts_and_targets_even_with_equal_order() {
    let build = |amount: f32, slot: u8| {
        let mut w = globals(2);
        w.b.add_route(Route::new(w.n[0], Target::Node(w.n[1], slot), amount))
            .unwrap();
        w.plan()
    };
    assert_eq!(build(0.5, 1), build(0.5, 1));
    assert_ne!(build(0.5, 1), build(0.25, 1));
    assert_ne!(build(0.5, 1), build(0.5, 2));
}

#[test]
fn foreign_ids_inside_the_node_count_are_resolved_by_index() {
    let mut foreign = RoutingBuilder::new();
    let foreign_voice = foreign.add_node(Scope::Voice).unwrap();
    let foreign_global = foreign.add_node(Scope::Global).unwrap();
    let mut b = RoutingBuilder::new();
    let own_global = b.add_node(Scope::Global).unwrap();
    let own_voice = b.add_node(Scope::Voice).unwrap();
    assert_eq!(b.scope_of_node(foreign_voice), Some(Scope::Global));
    assert_eq!(b.scope_of_node(foreign_global), Some(Scope::Voice));
    assert_eq!(b.scope_of_node(own_global), Some(Scope::Global));
    assert_eq!(
        b.add_route(Route::new(
            foreign_voice,
            Target::Node(foreign_global, 0),
            0.5
        )),
        Ok(0)
    );
    assert_eq!(own_voice.index(), foreign_global.index());
}

#[test]
fn sequences_of_failures_never_change_the_builder() {
    let (probe, probe_outputs) = pool();
    let mut w = world(
        &[Scope::Global, Scope::Voice, Scope::Voice],
        &[Scope::Global, Scope::Voice],
    );
    w.edges(&[(0, 1), (1, 2)]);
    w.link_output(2, 1);
    w.b.set_route_name(1, "keep").unwrap();
    w.b.set_route_enabled(0, false).unwrap();
    let before = snapshot(&w.b, &probe);
    let bad = [
        Route::new(probe[10], Target::Node(w.n[0], 0), 0.1),
        Route::new(w.n[0], Target::Output(probe_outputs[9]), 0.1),
        Route::new(w.n[0], Target::Node(w.n[1], 16), 0.1),
        Route::new(w.n[0], Target::Node(w.n[1], 0), f32::NAN),
        Route::new(w.n[1], Target::Node(w.n[0], 0), 0.1),
        Route::new(w.n[1], Target::Output(w.o[0]), 0.1),
    ];
    for route in bad {
        assert!(w.b.add_route(route).is_err());
        assert_eq!(snapshot(&w.b, &probe), before);
    }
    assert!(w.b.set_route_amount(0, 2.0).is_err());
    assert!(w.b.set_route_amount(50, 0.2).is_err());
    assert!(w.b.set_route_enabled(50, true).is_err());
    assert!(w.b.set_route_name(50, "nope").is_err());
    assert!(w.b.remove_route(50).is_err());
    assert_eq!(snapshot(&w.b, &probe), before);
}

#[test]
fn zero_heap_events_for_gather_fan_in_and_accessors() {
    let (probe_nodes, probe_outputs) = pool();
    let mut w = world(
        &[
            Scope::Global,
            Scope::Voice,
            Scope::Global,
            Scope::Voice,
            Scope::Voice,
            Scope::Global,
        ],
        &[Scope::Global, Scope::Voice],
    );
    w.edges(&[(0, 1), (2, 1), (1, 3), (5, 4), (3, 4)]);
    w.link_output(1, 1);
    w.link_output(3, 1);
    w.link_output(0, 0);
    let plan = w.plan();
    let targets = [
        Target::Node(w.n[1], 0),
        Target::Node(w.n[4], 0),
        Target::Output(w.o[1]),
        Target::Output(w.o[0]),
        Target::Node(probe_nodes[50], 3),
        Target::Node(w.n[1], 255),
        Target::Output(probe_outputs[200]),
    ];
    let node_outputs = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
    let short_outputs = [0.1, 0.2];
    let mut out = [sentinel(); 4];
    let mut small = [sentinel(); 1];
    let mut total = 0usize;
    let mut refused = 0usize;
    let events = common::heap_events(|| {
        for round in 0..100_000usize {
            let target = targets[round % targets.len()];
            let outputs: &[f32] = if round % 3 == 0 {
                &short_outputs
            } else {
                &node_outputs
            };
            for result in [
                plan.gather(black_box(target), black_box(outputs), &mut out),
                plan.gather(black_box(target), black_box(outputs), &mut small),
                plan.gather(black_box(target), black_box(outputs), &mut []),
            ] {
                match result {
                    Ok(written) => total += written,
                    Err(_) => refused += 1,
                }
            }
            total += plan.fan_in(black_box(target));
            total += plan.node_count() + plan.output_count() + plan.route_count() + plan.cost();
            total += plan.order().len() + plan.global_order().len() + plan.voice_order().len();
            total += black_box(plan.scope_of_node(probe_nodes[round % 64]))
                .map_or(0, |s| s as usize + 1);
        }
    });
    assert_eq!(events, 0);
    assert!(total > 0);
    assert!(refused > 0);
}

#[test]
fn heap_event_counter_detects_allocation() {
    let events = common::heap_events(|| {
        let boxed = black_box(Box::new([0u8; 64]));
        drop(boxed);
    });
    assert!(events >= 2);
}
