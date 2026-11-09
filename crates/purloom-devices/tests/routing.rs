mod common;

use std::collections::HashSet;
use std::error::Error;
use std::fmt::Debug;
use std::hint::black_box;

use purloom_devices::routing::{
    GatherError, NodeId, OutputId, Route, RoutingBuilder, RoutingError, RoutingPlan, Scope, Target,
    MAX_FAN_IN, MAX_NODES, MAX_OUTPUTS, MAX_ROUTES, MAX_SLOTS,
};
use purloom_devices::{
    Curve, Modulation, Normalized, Param, ParameterDefinition, ParameterId, ParameterSpec, Unit,
};

type GraphCase = (usize, Vec<(usize, usize)>, Vec<usize>);

const GLOBAL: Scope = Scope::Global;
const VOICE: Scope = Scope::Voice;

fn node(id: NodeId) -> Target {
    Target::Node(id, 0)
}

fn with_scopes(scopes: &[Scope]) -> (RoutingBuilder, Vec<NodeId>) {
    let mut builder = RoutingBuilder::new();
    let nodes = scopes
        .iter()
        .map(|&scope| builder.add_node(scope).unwrap())
        .collect();
    (builder, nodes)
}

fn globals(count: usize) -> (RoutingBuilder, Vec<NodeId>) {
    with_scopes(&vec![GLOBAL; count])
}

fn link(builder: &mut RoutingBuilder, from: NodeId, to: NodeId) -> usize {
    builder.add_route(Route::new(from, node(to), 0.5)).unwrap()
}

fn indices(ids: &[NodeId]) -> Vec<usize> {
    ids.iter().map(|id| id.index()).collect()
}

fn graph(count: usize, edges: &[(usize, usize)]) -> RoutingBuilder {
    let (mut builder, nodes) = globals(count);
    for &(from, to) in edges {
        link(&mut builder, nodes[from], nodes[to]);
    }
    builder
}

fn order_of(builder: &RoutingBuilder) -> Vec<usize> {
    indices(builder.compile().unwrap().order())
}

fn cycle_of(builder: &RoutingBuilder) -> Vec<usize> {
    match builder.compile() {
        Err(RoutingError::Cycle { path }) => indices(&path),
        other => panic!("expected a cycle, got {other:?}"),
    }
}

fn foreign(nodes: usize, outputs: usize) -> (Vec<NodeId>, Vec<OutputId>) {
    let mut builder = RoutingBuilder::new();
    let nodes = (0..nodes)
        .map(|_| builder.add_node(GLOBAL).unwrap())
        .collect();
    let outputs = (0..outputs)
        .map(|_| builder.add_output(GLOBAL).unwrap())
        .collect();
    (nodes, outputs)
}

fn assert_atomic<T: Debug>(
    builder: &mut RoutingBuilder,
    expected: RoutingError,
    call: impl FnOnce(&mut RoutingBuilder) -> Result<T, RoutingError>,
) {
    let before = builder.clone();
    assert_eq!(call(builder).unwrap_err(), expected);
    assert_eq!(*builder, before);
}

#[derive(Clone, Copy, PartialEq)]
enum Dest {
    Node(usize, u8),
    Output(usize),
}

fn resolve(dest: Dest, nodes: &[NodeId], outputs: &[OutputId]) -> Target {
    match dest {
        Dest::Node(node, slot) => Target::Node(nodes[node], slot),
        Dest::Output(output) => Target::Output(outputs[output]),
    }
}

fn wide() -> (RoutingBuilder, Vec<NodeId>, Vec<OutputId>) {
    let mut builder = RoutingBuilder::new();
    let nodes = (0..40)
        .map(|_| builder.add_node(GLOBAL).unwrap())
        .collect::<Vec<_>>();
    let outputs = (0..3)
        .map(|_| builder.add_output(GLOBAL).unwrap())
        .collect::<Vec<_>>();
    (builder, nodes, outputs)
}

fn fan_into(builder: &mut RoutingBuilder, sources: &[NodeId], target: Target, count: usize) {
    for &source in &sources[..count] {
        builder.add_route(Route::new(source, target, 0.25)).unwrap();
    }
}

fn modulation(source: f32, amount: f32) -> Modulation {
    Modulation { source, amount }
}

const SENTINEL: Modulation = Modulation {
    source: 9.0,
    amount: 9.0,
};

struct Gathering {
    plan: RoutingPlan,
    nodes: Vec<NodeId>,
    outputs: Vec<OutputId>,
}

fn gathering() -> Gathering {
    let (mut builder, nodes) = with_scopes(&[GLOBAL, GLOBAL, VOICE, VOICE]);
    let voice_out = builder.add_output(VOICE).unwrap();
    let global_out = builder.add_output(GLOBAL).unwrap();
    let routes = [
        (0, node(nodes[2]), 0.5, true),
        (1, Target::Output(voice_out), -0.25, true),
        (3, node(nodes[2]), 1.0, true),
        (0, Target::Node(nodes[2], 1), 0.75, true),
        (1, node(nodes[2]), -1.0, false),
        (3, Target::Output(voice_out), 0.125, true),
        (0, node(nodes[2]), 0.25, true),
        (0, Target::Output(global_out), 0.9, true),
    ];
    for (source, target, amount, enabled) in routes {
        builder
            .add_route(Route {
                enabled,
                ..Route::new(nodes[source], target, amount)
            })
            .unwrap();
    }
    Gathering {
        plan: builder.compile().unwrap(),
        nodes,
        outputs: vec![voice_out, global_out],
    }
}

fn collect(plan: &RoutingPlan, target: Target, node_outputs: &[f32]) -> Vec<Modulation> {
    let mut out = [SENTINEL; MAX_FAN_IN + 4];
    let written = plan.gather(target, node_outputs, &mut out).unwrap();
    assert_eq!(written, plan.fan_in(target));
    assert!(out[written..].iter().all(|entry| *entry == SENTINEL));
    out[..written].to_vec()
}

#[test]
fn limits_match_the_documented_values() {
    assert_eq!(MAX_NODES, 64);
    assert_eq!(MAX_OUTPUTS, 256);
    assert_eq!(MAX_ROUTES, 512);
    assert_eq!(MAX_FAN_IN, 32);
    assert_eq!(MAX_SLOTS, 16);
}

#[test]
fn builders_issue_sequential_ids_and_remember_scopes() {
    let mut builder = RoutingBuilder::new();
    assert_eq!((builder.node_count(), builder.output_count()), (0, 0));
    let first = builder.add_node(GLOBAL).unwrap();
    let second = builder.add_node(VOICE).unwrap();
    let output = builder.add_output(VOICE).unwrap();
    let other_output = builder.add_output(GLOBAL).unwrap();
    assert_eq!((first.index(), second.index()), (0, 1));
    assert_eq!((output.index(), other_output.index()), (0, 1));
    assert!(first < second && output < other_output);
    assert_ne!(first, second);
    assert_eq!(HashSet::from([first, second, first]).len(), 2);
    assert_eq!((builder.node_count(), builder.output_count()), (2, 2));
    assert_eq!(builder.scope_of_node(first), Some(GLOBAL));
    assert_eq!(builder.scope_of_node(second), Some(VOICE));
    let (strangers, _) = foreign(5, 0);
    assert_eq!(builder.scope_of_node(strangers[0]), Some(GLOBAL));
    assert_eq!(builder.scope_of_node(strangers[1]), Some(VOICE));
    assert_eq!(builder.scope_of_node(strangers[2]), None);
    assert_eq!(builder.scope_of_node(strangers[4]), None);
}

#[test]
fn new_routes_are_enabled_unnamed_and_keep_their_fields() {
    let (_, nodes) = globals(2);
    let route = Route::new(nodes[0], Target::Node(nodes[1], 3), -0.5);
    assert_eq!(route.source, nodes[0]);
    assert_eq!(route.target, Target::Node(nodes[1], 3));
    assert_eq!(route.amount, -0.5);
    assert!(route.enabled);
    assert_eq!(route.name, "");
    assert_eq!(route.clone(), route);
    assert_eq!(Target::Node(nodes[1], 3), Target::Node(nodes[1], 3));
    assert_ne!(Target::Node(nodes[1], 3), Target::Node(nodes[1], 4));
    assert_ne!(Target::Node(nodes[1], 3), Target::Node(nodes[0], 3));
    assert_eq!(
        HashSet::from([node(nodes[0]), node(nodes[0]), node(nodes[1])]).len(),
        2
    );
}

#[test]
fn errors_display_and_convert_to_error_objects() {
    let (_, nodes) = globals(3);
    let errors = [
        RoutingError::TooManyNodes,
        RoutingError::TooManyOutputs,
        RoutingError::TooManyRoutes,
        RoutingError::UnknownNode,
        RoutingError::UnknownOutput,
        RoutingError::InvalidSlot,
        RoutingError::InvalidAmount,
        RoutingError::ScopeMismatch { route: 4 },
        RoutingError::FanInExceeded {
            target: node(nodes[1]),
        },
        RoutingError::Cycle {
            path: vec![nodes[0], nodes[2]],
        },
        RoutingError::UnknownRoute,
    ];
    let messages: Vec<String> = errors.iter().map(|error| error.to_string()).collect();
    assert!(messages.iter().all(|message| !message.is_empty()));
    assert_eq!(messages.iter().collect::<HashSet<_>>().len(), errors.len());
    assert!(messages[9].contains("cycle"));
    assert_eq!(errors[7].clone(), errors[7]);
    for error in errors {
        let boxed: Box<dyn Error> = Box::new(error.clone());
        assert_eq!(boxed.to_string(), error.to_string());
    }
}

#[test]
fn error_messages_state_the_limit_the_route_and_the_cycle() {
    let (_, nodes) = globals(3);
    let cases = [
        (
            RoutingError::TooManyNodes,
            "a routing plan holds at most 64 nodes",
        ),
        (
            RoutingError::TooManyOutputs,
            "a routing plan holds at most 256 outputs",
        ),
        (
            RoutingError::TooManyRoutes,
            "a routing plan holds at most 512 routes",
        ),
        (
            RoutingError::UnknownNode,
            "a route names a node this builder did not issue",
        ),
        (
            RoutingError::UnknownOutput,
            "a route names an output this builder did not issue",
        ),
        (RoutingError::InvalidSlot, "a node slot must be below 16"),
        (
            RoutingError::InvalidAmount,
            "a route amount must be finite and within -1..=1",
        ),
        (
            RoutingError::ScopeMismatch { route: 4 },
            "route 4 would send a voice source to a global target",
        ),
        (
            RoutingError::FanInExceeded {
                target: node(nodes[1]),
            },
            "Node(NodeId(1), 0) receives more than 32 enabled routes",
        ),
        (
            RoutingError::Cycle {
                path: vec![nodes[0], nodes[2]],
            },
            "enabled routes form a cycle through nodes 0 -> 2 -> 0",
        ),
        (RoutingError::UnknownRoute, "no route exists at this index"),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message);
    }
    let error = graph(3, &[(0, 1), (1, 2), (2, 0)]).compile().unwrap_err();
    assert_eq!(
        error.to_string(),
        "enabled routes form a cycle through nodes 0 -> 1 -> 2 -> 0"
    );
}

#[test]
fn the_gather_error_says_how_much_room_is_missing() {
    let error = GatherError {
        required: 3,
        provided: 1,
    };
    assert_eq!(
        error.to_string(),
        "a gather needs room for 3 modulations but the buffer holds 1"
    );
    let copy = error;
    assert_eq!(copy, error);
    assert_ne!(
        error,
        GatherError {
            required: 1,
            provided: 3
        }
    );
    let boxed: Box<dyn Error> = Box::new(error);
    assert_eq!(boxed.to_string(), error.to_string());
}

#[test]
fn node_limit_is_exactly_max_nodes() {
    let mut builder = RoutingBuilder::new();
    for expected in 0..MAX_NODES {
        let id = builder
            .add_node(if expected % 2 == 0 { GLOBAL } else { VOICE })
            .unwrap();
        assert_eq!(id.index(), expected);
    }
    assert_eq!(builder.node_count(), MAX_NODES);
    for scope in [GLOBAL, VOICE] {
        assert_atomic(&mut builder, RoutingError::TooManyNodes, |builder| {
            builder.add_node(scope)
        });
    }
    assert_eq!(builder.node_count(), MAX_NODES);
    let (ids, _) = foreign(MAX_NODES, 0);
    assert_eq!(builder.scope_of_node(ids[MAX_NODES - 1]), Some(VOICE));
    assert_eq!(builder.scope_of_node(ids[MAX_NODES - 2]), Some(GLOBAL));
}

#[test]
fn output_limit_is_exactly_max_outputs() {
    let mut builder = RoutingBuilder::new();
    for expected in 0..MAX_OUTPUTS {
        let id = builder.add_output(GLOBAL).unwrap();
        assert_eq!(id.index(), expected);
    }
    assert_eq!(builder.output_count(), MAX_OUTPUTS);
    assert_atomic(&mut builder, RoutingError::TooManyOutputs, |builder| {
        builder.add_output(VOICE)
    });
    assert_eq!(builder.output_count(), MAX_OUTPUTS);
    assert_eq!(builder.node_count(), 0);
}

#[test]
fn route_limit_is_exactly_max_routes_and_counts_disabled_routes() {
    let (mut builder, nodes) = globals(2);
    let output = builder.add_output(GLOBAL).unwrap();
    for expected in 0..MAX_ROUTES {
        let route = Route {
            enabled: expected % 3 != 0,
            ..Route::new(nodes[0], Target::Output(output), 0.5)
        };
        assert_eq!(builder.add_route(route), Ok(expected));
    }
    assert_eq!(builder.routes().len(), MAX_ROUTES);
    let overflow = Route::new(nodes[0], Target::Output(output), 0.5);
    assert_atomic(&mut builder, RoutingError::TooManyRoutes, |builder| {
        builder.add_route(overflow.clone())
    });
    let disabled = Route {
        enabled: false,
        ..overflow
    };
    assert_atomic(&mut builder, RoutingError::TooManyRoutes, |builder| {
        builder.add_route(disabled)
    });
    builder.remove_route(7).unwrap();
    assert_eq!(
        builder.add_route(Route::new(nodes[1], Target::Output(output), 0.5)),
        Ok(MAX_ROUTES - 1)
    );
    assert_eq!(builder.routes().len(), MAX_ROUTES);
}

#[test]
fn routes_limit_error_outranks_every_other_validation_error() {
    let (mut builder, nodes) = globals(2);
    let output = builder.add_output(GLOBAL).unwrap();
    for _ in 0..MAX_ROUTES {
        builder
            .add_route(Route {
                enabled: false,
                ..Route::new(nodes[0], Target::Output(output), 0.5)
            })
            .unwrap();
    }
    let (strangers, stranger_outputs) = foreign(9, 9);
    for route in [
        Route::new(strangers[8], node(nodes[0]), 0.5),
        Route::new(nodes[0], Target::Output(stranger_outputs[8]), 0.5),
        Route::new(nodes[0], Target::Node(nodes[1], 16), 0.5),
        Route::new(nodes[0], node(nodes[1]), f32::NAN),
    ] {
        assert_atomic(&mut builder, RoutingError::TooManyRoutes, |builder| {
            builder.add_route(route)
        });
    }
}

#[test]
fn a_full_size_plan_compiles_and_reads_back() {
    let mut builder = RoutingBuilder::new();
    let nodes = (0..MAX_NODES)
        .map(|_| builder.add_node(GLOBAL).unwrap())
        .collect::<Vec<_>>();
    let outputs = (0..MAX_OUTPUTS)
        .map(|_| builder.add_output(GLOBAL).unwrap())
        .collect::<Vec<_>>();
    for &output in &outputs {
        builder
            .add_route(Route::new(nodes[0], Target::Output(output), 0.5))
            .unwrap();
    }
    for index in 0..256 {
        builder
            .add_route(Route::new(
                nodes[index / 16],
                Target::Node(nodes[16 + index / 16], (index % 16) as u8),
                0.5,
            ))
            .unwrap();
    }
    assert_eq!(builder.routes().len(), MAX_ROUTES);
    let plan = builder.compile().unwrap();
    assert_eq!(plan.node_count(), MAX_NODES);
    assert_eq!(plan.output_count(), MAX_OUTPUTS);
    assert_eq!(plan.route_count(), MAX_ROUTES);
    assert_eq!(plan.cost(), MAX_NODES + MAX_ROUTES);
    assert_eq!(indices(plan.order()), (0..MAX_NODES).collect::<Vec<_>>());
    for &output in &outputs {
        assert_eq!(plan.fan_in(Target::Output(output)), 1);
    }
    for index in 0..256usize {
        let target = Target::Node(nodes[16 + index / 16], (index % 16) as u8);
        assert_eq!(plan.fan_in(target), 1);
    }
    assert_eq!(plan.fan_in(node(nodes[63])), 0);
}

#[test]
fn validation_runs_in_the_documented_order() {
    let mut builder = RoutingBuilder::new();
    let global = builder.add_node(GLOBAL).unwrap();
    let voice = builder.add_node(VOICE).unwrap();
    let global_out = builder.add_output(GLOBAL).unwrap();
    let voice_out = builder.add_output(VOICE).unwrap();
    let (strangers, stranger_outputs) = foreign(5, 5);
    let (stranger, stranger_output) = (strangers[4], stranger_outputs[4]);
    let nan = f32::NAN;

    let cases = [
        (
            Route::new(stranger, Target::Output(stranger_output), nan),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(stranger, Target::Node(stranger, 99), nan),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(voice, Target::Node(stranger, 99), nan),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(global, node(stranger), 0.5),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(stranger, node(global), 0.5),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(voice, Target::Output(stranger_output), nan),
            RoutingError::UnknownOutput,
        ),
        (
            Route::new(global, Target::Output(stranger_output), 0.5),
            RoutingError::UnknownOutput,
        ),
        (
            Route::new(voice, Target::Node(global, 16), nan),
            RoutingError::InvalidSlot,
        ),
        (
            Route::new(global, Target::Node(voice, 255), 0.5),
            RoutingError::InvalidSlot,
        ),
        (
            Route::new(voice, node(global), 2.0),
            RoutingError::InvalidAmount,
        ),
        (
            Route::new(voice, Target::Output(global_out), f32::INFINITY),
            RoutingError::InvalidAmount,
        ),
        (
            Route::new(voice, node(global), 0.5),
            RoutingError::ScopeMismatch { route: 0 },
        ),
        (
            Route::new(voice, Target::Output(global_out), 0.5),
            RoutingError::ScopeMismatch { route: 0 },
        ),
    ];
    for (route, expected) in cases {
        assert_atomic(&mut builder, expected, |builder| builder.add_route(route));
    }

    link(&mut builder, global, voice);
    builder
        .add_route(Route::new(voice, Target::Output(voice_out), 0.5))
        .unwrap();
    assert_atomic(
        &mut builder,
        RoutingError::ScopeMismatch { route: 2 },
        |builder| builder.add_route(Route::new(voice, node(global), 0.5)),
    );
    builder
        .add_route(Route::new(voice, node(voice), 0.5))
        .unwrap();
    assert_atomic(
        &mut builder,
        RoutingError::ScopeMismatch { route: 3 },
        |builder| builder.add_route(Route::new(voice, Target::Output(global_out), 0.5)),
    );
    assert_eq!(builder.routes().len(), 3);
}

#[test]
fn slot_numbers_are_valid_below_max_slots_only() {
    for slot in 0..=u8::MAX {
        let (mut builder, nodes) = globals(2);
        let result = builder.add_route(Route::new(nodes[0], Target::Node(nodes[1], slot), 0.5));
        if usize::from(slot) < MAX_SLOTS {
            assert_eq!(result, Ok(0), "slot {slot}");
            assert_eq!(builder.routes()[0].target, Target::Node(nodes[1], slot));
        } else {
            let before = builder.clone();
            assert_eq!(result, Err(RoutingError::InvalidSlot), "slot {slot}");
            assert_eq!(builder, before);
            assert!(builder.routes().is_empty());
        }
    }
    let (mut builder, nodes) = globals(2);
    for slot in [0u8, 15] {
        assert!(builder
            .add_route(Route::new(nodes[0], Target::Node(nodes[1], slot), 0.5))
            .is_ok());
    }
    for slot in [16u8, 255] {
        assert_atomic(&mut builder, RoutingError::InvalidSlot, |builder| {
            builder.add_route(Route::new(nodes[0], Target::Node(nodes[1], slot), 0.5))
        });
    }
}

#[test]
fn amounts_are_accepted_only_when_finite_and_within_unit_range() {
    let accepted = [
        -1.0,
        1.0,
        0.0,
        -0.0,
        0.5,
        -0.5,
        f32::MIN_POSITIVE,
        1.0 - f32::EPSILON / 2.0,
        -1.0 + f32::EPSILON / 2.0,
    ];
    let rejected = [
        1.0000001,
        -1.0000001,
        1.0 + f32::EPSILON,
        -1.0 - f32::EPSILON,
        2.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
    ];
    let (mut builder, nodes) = globals(2);
    let index = link(&mut builder, nodes[0], nodes[1]);
    for amount in accepted {
        let route = Route::new(nodes[0], node(nodes[1]), amount);
        let added = builder.add_route(route).unwrap();
        assert_eq!(builder.routes()[added].amount.to_bits(), amount.to_bits());
        builder.set_route_amount(index, amount).unwrap();
        assert_eq!(builder.routes()[index].amount.to_bits(), amount.to_bits());
    }
    for amount in rejected {
        assert_atomic(&mut builder, RoutingError::InvalidAmount, |builder| {
            builder.add_route(Route::new(nodes[0], node(nodes[1]), amount))
        });
        assert_atomic(&mut builder, RoutingError::InvalidAmount, |builder| {
            builder.set_route_amount(index, amount)
        });
    }
}

#[test]
fn voice_sources_may_only_drive_voice_targets() {
    for (source_scope, target_scope, allowed) in [
        (GLOBAL, GLOBAL, true),
        (GLOBAL, VOICE, true),
        (VOICE, VOICE, true),
        (VOICE, GLOBAL, false),
    ] {
        let mut builder = RoutingBuilder::new();
        let source = builder.add_node(source_scope).unwrap();
        let target = builder.add_node(target_scope).unwrap();
        let output = builder.add_output(target_scope).unwrap();

        let to_node = builder.add_route(Route::new(source, Target::Node(target, 4), 0.5));
        let expected_index = builder.routes().len();
        let to_output = builder.add_route(Route::new(source, Target::Output(output), 0.5));
        if allowed {
            assert_eq!(to_node, Ok(0), "{source_scope:?} -> {target_scope:?}");
            assert_eq!(to_output, Ok(1), "{source_scope:?} -> {target_scope:?}");
        } else {
            assert_eq!(to_node, Err(RoutingError::ScopeMismatch { route: 0 }));
            assert_eq!(
                to_output,
                Err(RoutingError::ScopeMismatch {
                    route: expected_index
                })
            );
            assert!(builder.routes().is_empty());
        }
        assert!(builder.compile().is_ok());
    }
}

#[test]
fn scope_mismatch_applies_to_disabled_routes_and_node_self_routes_are_fine() {
    let (mut builder, nodes) = with_scopes(&[GLOBAL, VOICE]);
    let global_out = builder.add_output(GLOBAL).unwrap();
    assert_atomic(
        &mut builder,
        RoutingError::ScopeMismatch { route: 0 },
        |builder| {
            builder.add_route(Route {
                enabled: false,
                ..Route::new(nodes[1], node(nodes[0]), 0.5)
            })
        },
    );
    assert_atomic(
        &mut builder,
        RoutingError::ScopeMismatch { route: 0 },
        |builder| {
            builder.add_route(Route {
                enabled: false,
                ..Route::new(nodes[1], Target::Output(global_out), 0.5)
            })
        },
    );
    for node_id in nodes {
        assert!(builder
            .add_route(Route::new(node_id, node(node_id), 0.5))
            .is_ok());
    }
}

#[test]
fn disabled_routes_are_validated_when_added() {
    let (mut builder, nodes) = with_scopes(&[GLOBAL, VOICE]);
    let output = builder.add_output(GLOBAL).unwrap();
    let (strangers, stranger_outputs) = foreign(6, 6);
    let disabled = |route: Route| Route {
        enabled: false,
        ..route
    };
    let cases = [
        (
            Route::new(strangers[5], node(nodes[0]), 0.5),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(nodes[0], node(strangers[5]), 0.5),
            RoutingError::UnknownNode,
        ),
        (
            Route::new(nodes[0], Target::Output(stranger_outputs[5]), 0.5),
            RoutingError::UnknownOutput,
        ),
        (
            Route::new(nodes[0], Target::Node(nodes[1], 16), 0.5),
            RoutingError::InvalidSlot,
        ),
        (
            Route::new(nodes[0], node(nodes[1]), 1.5),
            RoutingError::InvalidAmount,
        ),
        (
            Route::new(nodes[1], Target::Output(output), 0.5),
            RoutingError::ScopeMismatch { route: 0 },
        ),
    ];
    for (route, expected) in cases {
        assert_atomic(&mut builder, expected.clone(), |builder| {
            builder.add_route(route.clone())
        });
        assert_atomic(&mut builder, expected, |builder| {
            builder.add_route(disabled(route))
        });
    }
    let accepted = disabled(Route::new(nodes[0], node(nodes[1]), 0.5));
    assert_eq!(builder.add_route(accepted.clone()), Ok(0));
    assert_eq!(builder.routes()[0], accepted);
}

#[test]
fn route_editing_calls_update_remove_and_reject_unknown_indices() {
    let (mut builder, nodes) = globals(3);
    link(&mut builder, nodes[0], nodes[1]);
    link(&mut builder, nodes[1], nodes[2]);
    link(&mut builder, nodes[0], nodes[2]);

    builder.set_route_enabled(1, false).unwrap();
    assert!(!builder.routes()[1].enabled);
    builder.set_route_enabled(1, true).unwrap();
    assert!(builder.routes()[1].enabled);
    builder.set_route_amount(2, -0.75).unwrap();
    assert_eq!(builder.routes()[2].amount, -0.75);
    builder.set_route_name(0, "first").unwrap();
    builder.set_route_name(1, String::from("second")).unwrap();
    assert_eq!(builder.routes()[0].name, "first");
    assert_eq!(builder.routes()[1].name, "second");
    assert_eq!(builder.routes()[2].name, "");

    let removed = builder.remove_route(0).unwrap();
    assert_eq!(removed.name, "first");
    assert_eq!(removed.source, nodes[0]);
    assert_eq!(removed.target, node(nodes[1]));
    assert_eq!(removed.amount, 0.5);
    assert_eq!(builder.routes().len(), 2);
    assert_eq!(builder.routes()[0].name, "second");
    assert_eq!(builder.routes()[0].source, nodes[1]);
    assert_eq!(builder.routes()[1].amount, -0.75);

    let len = builder.routes().len();
    for index in [len, len + 1, usize::MAX] {
        assert_atomic(&mut builder, RoutingError::UnknownRoute, |builder| {
            builder.set_route_enabled(index, false)
        });
        assert_atomic(&mut builder, RoutingError::UnknownRoute, |builder| {
            builder.set_route_amount(index, 0.5)
        });
        assert_atomic(&mut builder, RoutingError::UnknownRoute, |builder| {
            builder.set_route_amount(index, f32::NAN)
        });
        assert_atomic(&mut builder, RoutingError::UnknownRoute, |builder| {
            builder.set_route_name(index, "x")
        });
        assert_atomic(&mut builder, RoutingError::UnknownRoute, |builder| {
            builder.remove_route(index)
        });
    }
    let mut empty = RoutingBuilder::new();
    assert_atomic(&mut empty, RoutingError::UnknownRoute, |builder| {
        builder.remove_route(0)
    });
}

#[test]
fn removing_a_route_shifts_later_routes_down_and_new_routes_append() {
    let (mut builder, nodes) = globals(4);
    for target in 1..4 {
        link(&mut builder, nodes[0], nodes[target]);
    }
    builder.remove_route(1).unwrap();
    let targets: Vec<Target> = builder.routes().iter().map(|route| route.target).collect();
    assert_eq!(targets, vec![node(nodes[1]), node(nodes[3])]);
    assert_eq!(link(&mut builder, nodes[1], nodes[2]), 2);
    builder.remove_route(2).unwrap();
    builder.remove_route(0).unwrap();
    assert_eq!(builder.routes().len(), 1);
    assert_eq!(builder.routes()[0].target, node(nodes[3]));
}

#[test]
fn fan_in_limit_is_exactly_max_fan_in_enabled_routes() {
    let (mut builder, nodes, outputs) = wide();
    for target in [node(nodes[35]), Target::Output(outputs[1])] {
        let mut builder = builder.clone();
        fan_into(&mut builder, &nodes, target, MAX_FAN_IN);
        assert_eq!(builder.compile().unwrap().fan_in(target), MAX_FAN_IN);
        builder
            .add_route(Route::new(nodes[MAX_FAN_IN], target, 0.25))
            .unwrap();
        assert_atomic(
            &mut builder,
            RoutingError::FanInExceeded { target },
            |builder| builder.compile(),
        );
        builder.set_route_enabled(0, false).unwrap();
        assert_eq!(builder.compile().unwrap().fan_in(target), MAX_FAN_IN);
        builder.set_route_enabled(0, true).unwrap();
        builder.remove_route(MAX_FAN_IN).unwrap();
        assert_eq!(builder.compile().unwrap().fan_in(target), MAX_FAN_IN);
    }
    fan_into(&mut builder, &nodes, node(nodes[35]), MAX_FAN_IN);
    assert!(builder.compile().is_ok());
}

#[test]
fn fan_in_counts_duplicates_but_not_other_slots_or_disabled_routes() {
    let (mut builder, nodes, outputs) = wide();
    let slot_zero = Target::Node(nodes[36], 0);
    let slot_one = Target::Node(nodes[36], 1);
    for target in [slot_zero, slot_one, Target::Output(outputs[0])] {
        for _ in 0..MAX_FAN_IN {
            builder
                .add_route(Route::new(nodes[0], target, 0.25))
                .unwrap();
        }
    }
    let plan = builder.compile().unwrap();
    assert_eq!(plan.fan_in(slot_zero), MAX_FAN_IN);
    assert_eq!(plan.fan_in(slot_one), MAX_FAN_IN);
    assert_eq!(plan.fan_in(Target::Output(outputs[0])), MAX_FAN_IN);
    assert_eq!(plan.fan_in(Target::Node(nodes[36], 2)), 0);

    let first = builder.routes().len();
    builder
        .add_route(Route::new(nodes[1], slot_zero, 0.25))
        .unwrap();
    assert_eq!(
        builder.compile(),
        Err(RoutingError::FanInExceeded { target: slot_zero })
    );
    builder.set_route_enabled(first, false).unwrap();
    assert!(builder.compile().is_ok());
}

#[test]
fn the_smallest_exceeding_target_is_reported() {
    let cases = [
        (
            vec![Dest::Node(35, 3), Dest::Node(35, 2)],
            Dest::Node(35, 2),
        ),
        (
            vec![Dest::Node(36, 0), Dest::Node(35, 15)],
            Dest::Node(35, 15),
        ),
        (vec![Dest::Output(0), Dest::Node(39, 0)], Dest::Node(39, 0)),
        (vec![Dest::Output(2), Dest::Output(1)], Dest::Output(1)),
        (
            vec![Dest::Output(1), Dest::Node(34, 5), Dest::Output(0)],
            Dest::Node(34, 5),
        ),
    ];
    for (exceeding, expected) in cases {
        let (mut builder, nodes, outputs) = wide();
        for dest in exceeding {
            let target = resolve(dest, &nodes, &outputs);
            fan_into(&mut builder, &nodes, target, MAX_FAN_IN + 1);
        }
        assert_eq!(
            builder.compile(),
            Err(RoutingError::FanInExceeded {
                target: resolve(expected, &nodes, &outputs)
            })
        );
    }
}

#[test]
fn fan_in_is_reported_before_cycles() {
    let (mut builder, nodes, _) = wide();
    link(&mut builder, nodes[0], nodes[1]);
    link(&mut builder, nodes[1], nodes[0]);
    assert_eq!(cycle_of(&builder), vec![0, 1]);
    let target = Target::Node(nodes[35], 0);
    fan_into(&mut builder, &nodes, target, MAX_FAN_IN + 1);
    assert_atomic(
        &mut builder,
        RoutingError::FanInExceeded { target },
        |builder| builder.compile(),
    );
}

#[test]
fn cycles_report_the_exact_path_from_the_smallest_node() {
    let ring = |count: usize, step: usize| -> Vec<(usize, usize)> {
        (0..count)
            .map(|from| (from, (from + step) % count))
            .collect()
    };
    let cases: Vec<GraphCase> = vec![
        (4, vec![(2, 2)], vec![2]),
        (4, vec![(3, 1), (1, 3)], vec![1, 3]),
        (4, vec![(1, 3), (3, 1)], vec![1, 3]),
        (6, vec![(4, 2), (2, 5), (5, 4)], vec![2, 5, 4]),
        (3, vec![(0, 1), (1, 2), (2, 0)], vec![0, 1, 2]),
        (3, vec![(0, 2), (2, 1), (1, 0)], vec![0, 2, 1]),
        (
            8,
            vec![
                (0, 3),
                (3, 1),
                (1, 5),
                (5, 2),
                (2, 4),
                (4, 0),
                (6, 0),
                (4, 7),
            ],
            vec![0, 3, 1, 5, 2, 4],
        ),
        (
            6,
            vec![(0, 1), (1, 3), (3, 5), (5, 4), (4, 3), (2, 3)],
            vec![3, 5, 4],
        ),
        (5, vec![(3, 4), (4, 3), (4, 0), (0, 1)], vec![3, 4]),
        (6, vec![(1, 2), (2, 1), (0, 4), (4, 0)], vec![0, 4]),
        (6, vec![(5, 3), (3, 5), (2, 4), (4, 2)], vec![2, 4]),
        (3, vec![(0, 1), (1, 2), (2, 0), (0, 2)], vec![0, 2]),
        (3, vec![(0, 1), (1, 0), (0, 2), (2, 0)], vec![0, 1]),
        (4, vec![(3, 3), (0, 1), (1, 0)], vec![0, 1]),
        (4, vec![(0, 0), (1, 2), (2, 1)], vec![0]),
        (
            4,
            vec![(0, 1), (1, 2), (2, 3), (3, 0), (1, 3)],
            vec![0, 1, 3],
        ),
        (
            MAX_NODES,
            vec![(MAX_NODES - 1, MAX_NODES - 1)],
            vec![MAX_NODES - 1],
        ),
        (MAX_NODES, ring(MAX_NODES, 1), (0..MAX_NODES).collect()),
        (
            MAX_NODES,
            ring(MAX_NODES, MAX_NODES - 1),
            std::iter::once(0).chain((1..MAX_NODES).rev()).collect(),
        ),
    ];
    for (count, edges, expected) in cases {
        let builder = graph(count, &edges);
        assert_eq!(cycle_of(&builder), expected, "{edges:?}");
    }
}

#[test]
fn cycle_paths_follow_enabled_routes_in_both_directions_of_the_pair() {
    let (mut builder, nodes) = globals(3);
    link(&mut builder, nodes[0], nodes[1]);
    link(&mut builder, nodes[1], nodes[2]);
    link(&mut builder, nodes[2], nodes[0]);
    let Err(RoutingError::Cycle { path }) = builder.compile() else {
        panic!("expected a cycle");
    };
    assert_eq!(path, vec![nodes[0], nodes[1], nodes[2]]);
    for pair in 0..path.len() {
        let (from, to) = (path[pair], path[(pair + 1) % path.len()]);
        assert!(builder
            .routes()
            .iter()
            .any(|route| route.source == from && route.target == Target::Node(to, 0)));
    }
}

#[test]
fn cycles_ignore_slots_and_stacked_routes() {
    let (mut builder, nodes) = globals(3);
    for slot in [0u8, 7, 15] {
        builder
            .add_route(Route::new(nodes[2], Target::Node(nodes[1], slot), 0.5))
            .unwrap();
        builder
            .add_route(Route::new(nodes[1], Target::Node(nodes[2], slot), 0.5))
            .unwrap();
    }
    assert_eq!(cycle_of(&builder), vec![1, 2]);
    let (mut builder, nodes) = globals(2);
    builder
        .add_route(Route::new(nodes[1], Target::Node(nodes[1], 15), 0.5))
        .unwrap();
    assert_eq!(cycle_of(&builder), vec![1]);
}

#[test]
fn output_routes_never_create_dependencies() {
    let (mut builder, nodes) = globals(4);
    let outputs: Vec<OutputId> = (0..3)
        .map(|_| builder.add_output(GLOBAL).unwrap())
        .collect();
    for (&source, &output) in nodes.iter().rev().zip(&outputs) {
        builder
            .add_route(Route::new(source, Target::Output(output), 0.5))
            .unwrap();
    }
    for &source in &nodes {
        builder
            .add_route(Route::new(source, Target::Output(outputs[0]), 0.5))
            .unwrap();
    }
    link(&mut builder, nodes[3], nodes[0]);
    let plan = builder.compile().unwrap();
    assert_eq!(indices(plan.order()), vec![1, 2, 3, 0]);
    assert_eq!(plan.route_count(), 8);
}

#[test]
fn disabled_routes_do_not_take_part_in_cycles_order_or_counts() {
    let (mut builder, nodes) = globals(4);
    link(&mut builder, nodes[0], nodes[1]);
    let back = builder
        .add_route(Route {
            enabled: false,
            ..Route::new(nodes[1], node(nodes[0]), 0.5)
        })
        .unwrap();
    let reorder = builder
        .add_route(Route {
            enabled: false,
            ..Route::new(nodes[3], node(nodes[0]), 0.5)
        })
        .unwrap();
    let own = builder
        .add_route(Route {
            enabled: false,
            ..Route::new(nodes[2], node(nodes[2]), 0.5)
        })
        .unwrap();
    let plan = builder.compile().unwrap();
    assert_eq!(indices(plan.order()), vec![0, 1, 2, 3]);
    assert_eq!(plan.route_count(), 1);
    assert_eq!(plan.cost(), 5);
    assert_eq!(plan.fan_in(node(nodes[0])), 0);
    assert_eq!(plan.fan_in(node(nodes[2])), 0);
    let mut out = [SENTINEL; 4];
    assert_eq!(plan.gather(node(nodes[0]), &[1.0; 4], &mut out), Ok(0));
    assert_eq!(out, [SENTINEL; 4]);

    builder.set_route_enabled(reorder, true).unwrap();
    assert_eq!(order_of(&builder), vec![2, 3, 0, 1]);
    assert_eq!(builder.compile().unwrap().route_count(), 2);
    builder.set_route_enabled(own, true).unwrap();
    assert_eq!(cycle_of(&builder), vec![2]);
    builder.set_route_enabled(own, false).unwrap();
    builder.set_route_enabled(back, true).unwrap();
    assert_eq!(cycle_of(&builder), vec![0, 1]);
}

#[test]
fn enabling_a_route_that_closes_a_cycle_fails_until_it_is_disabled_again() {
    let (mut builder, nodes) = globals(3);
    link(&mut builder, nodes[0], nodes[1]);
    link(&mut builder, nodes[1], nodes[2]);
    let closing = builder
        .add_route(Route {
            enabled: false,
            ..Route::new(nodes[2], node(nodes[0]), 0.5)
        })
        .unwrap();
    let open = builder.compile().unwrap();
    assert_eq!(indices(open.order()), vec![0, 1, 2]);
    builder.set_route_enabled(closing, true).unwrap();
    assert_atomic(
        &mut builder,
        RoutingError::Cycle {
            path: nodes.clone(),
        },
        |builder| builder.compile(),
    );
    builder.set_route_enabled(closing, false).unwrap();
    assert_eq!(builder.compile().unwrap(), open);
    builder.set_route_enabled(closing, true).unwrap();
    assert!(builder.compile().is_err());
    builder.remove_route(closing).unwrap();
    assert_eq!(builder.compile().unwrap(), open);
}

#[test]
fn evaluation_order_matches_hand_computed_graphs() {
    let cases: Vec<GraphCase> = vec![
        (0, vec![], vec![]),
        (1, vec![], vec![0]),
        (5, vec![], vec![0, 1, 2, 3, 4]),
        (5, vec![(4, 3), (3, 2), (2, 1), (1, 0)], vec![4, 3, 2, 1, 0]),
        (5, vec![(0, 1), (1, 2), (2, 3), (3, 4)], vec![0, 1, 2, 3, 4]),
        (4, vec![(0, 1), (0, 2), (1, 3), (2, 3)], vec![0, 1, 2, 3]),
        (4, vec![(3, 1), (3, 2), (1, 0), (2, 0)], vec![3, 1, 2, 0]),
        (4, vec![(2, 0), (2, 3), (0, 1), (3, 1)], vec![2, 0, 3, 1]),
        (6, vec![(3, 0)], vec![1, 2, 3, 0, 4, 5]),
        (6, vec![(5, 1), (4, 2)], vec![0, 3, 4, 2, 5, 1]),
        (5, vec![(1, 0), (2, 0), (3, 0), (4, 0)], vec![1, 2, 3, 4, 0]),
        (5, vec![(4, 0), (4, 1), (4, 2), (4, 3)], vec![4, 0, 1, 2, 3]),
        (6, vec![(2, 0), (3, 1), (5, 4)], vec![2, 0, 3, 1, 5, 4]),
        (5, vec![(4, 1), (1, 2)], vec![0, 3, 4, 1, 2]),
        (3, vec![(2, 0), (2, 0), (2, 0)], vec![1, 2, 0]),
        (
            MAX_NODES,
            (0..MAX_NODES - 1).map(|from| (from + 1, from)).collect(),
            (0..MAX_NODES).rev().collect(),
        ),
    ];
    for (count, edges, expected) in cases {
        let builder = graph(count, &edges);
        let plan = builder.compile().unwrap();
        assert_eq!(indices(plan.order()), expected, "{edges:?}");
        assert_eq!(indices(plan.global_order()), expected);
        assert!(plan.voice_order().is_empty());
        assert_eq!(plan.node_count(), count);
    }
}

#[test]
fn order_ignores_route_insertion_order_slots_and_names() {
    let edges = [(2, 0), (2, 3), (0, 1), (3, 1), (5, 4)];
    let expected = vec![2, 0, 3, 1, 5, 4];
    let mut reversed = edges;
    reversed.reverse();
    assert_eq!(order_of(&graph(6, &edges)), expected);
    assert_eq!(order_of(&graph(6, &reversed)), expected);

    let (mut builder, nodes) = globals(6);
    for (index, &(from, to)) in edges.iter().enumerate() {
        builder
            .add_route(Route {
                name: format!("route {index}"),
                ..Route::new(nodes[from], Target::Node(nodes[to], (index * 3) as u8), 0.5)
            })
            .unwrap();
    }
    assert_eq!(order_of(&builder), expected);
}

#[test]
fn order_by_scope_splits_into_exact_subsequences() {
    let (mut builder, nodes) = with_scopes(&[GLOBAL, VOICE, GLOBAL, VOICE, GLOBAL]);
    link(&mut builder, nodes[4], nodes[1]);
    link(&mut builder, nodes[1], nodes[3]);
    link(&mut builder, nodes[2], nodes[0]);
    let plan = builder.compile().unwrap();
    assert_eq!(indices(plan.order()), vec![2, 0, 4, 1, 3]);
    assert_eq!(indices(plan.global_order()), vec![2, 0, 4]);
    assert_eq!(indices(plan.voice_order()), vec![1, 3]);
    for (index, scope) in [GLOBAL, VOICE, GLOBAL, VOICE, GLOBAL]
        .into_iter()
        .enumerate()
    {
        assert_eq!(plan.scope_of_node(nodes[index]), Some(scope));
    }

    let (mut builder, nodes) = with_scopes(&[VOICE, VOICE, GLOBAL, GLOBAL]);
    link(&mut builder, nodes[2], nodes[0]);
    link(&mut builder, nodes[3], nodes[1]);
    let plan = builder.compile().unwrap();
    assert_eq!(indices(plan.order()), vec![2, 0, 3, 1]);
    assert_eq!(indices(plan.global_order()), vec![2, 3]);
    assert_eq!(indices(plan.voice_order()), vec![0, 1]);

    let (builder, _) = with_scopes(&[VOICE, VOICE, VOICE]);
    let plan = builder.compile().unwrap();
    assert!(plan.global_order().is_empty());
    assert_eq!(indices(plan.voice_order()), vec![0, 1, 2]);
}

#[test]
fn an_empty_builder_compiles_to_an_empty_plan() {
    let plan = RoutingBuilder::new().compile().unwrap();
    assert_eq!(
        (
            plan.node_count(),
            plan.output_count(),
            plan.route_count(),
            plan.cost()
        ),
        (0, 0, 0, 0)
    );
    assert!(plan.order().is_empty());
    assert!(plan.global_order().is_empty());
    assert!(plan.voice_order().is_empty());
    let (strangers, stranger_outputs) = foreign(2, 2);
    assert_eq!(plan.scope_of_node(strangers[0]), None);
    assert_eq!(plan.fan_in(node(strangers[0])), 0);
    assert_eq!(plan.fan_in(Target::Output(stranger_outputs[0])), 0);
    assert_eq!(plan, RoutingBuilder::new().compile().unwrap());
}

#[test]
fn plan_counts_follow_enabled_routes_and_declared_nodes_and_outputs() {
    let (mut builder, nodes) = with_scopes(&[GLOBAL, VOICE, GLOBAL]);
    let outputs: Vec<OutputId> = (0..2).map(|_| builder.add_output(VOICE).unwrap()).collect();
    link(&mut builder, nodes[0], nodes[1]);
    builder
        .add_route(Route::new(nodes[1], Target::Output(outputs[1]), 0.5))
        .unwrap();
    builder
        .add_route(Route {
            enabled: false,
            ..Route::new(nodes[0], Target::Output(outputs[0]), 0.5)
        })
        .unwrap();
    let plan = builder.compile().unwrap();
    assert_eq!(plan.node_count(), 3);
    assert_eq!(plan.output_count(), 2);
    assert_eq!(plan.route_count(), 2);
    assert_eq!(plan.cost(), 5);
    assert_eq!(plan.fan_in(Target::Output(outputs[0])), 0);
    assert_eq!(plan.fan_in(Target::Output(outputs[1])), 1);
    assert_eq!(plan.fan_in(node(nodes[1])), 1);
    assert_eq!(plan.fan_in(node(nodes[2])), 0);
}

#[test]
fn gather_returns_enabled_routes_in_insertion_order_with_their_source_values() {
    let Gathering {
        plan,
        nodes,
        outputs,
    } = gathering();
    assert_eq!(indices(plan.order()), vec![0, 1, 3, 2]);
    assert_eq!(plan.route_count(), 7);
    assert_eq!(plan.cost(), 11);
    let values = [0.1, 0.2, 0.3, 0.4];
    assert_eq!(
        collect(&plan, node(nodes[2]), &values),
        vec![
            modulation(0.1, 0.5),
            modulation(0.4, 1.0),
            modulation(0.1, 0.25)
        ]
    );
    assert_eq!(
        collect(&plan, Target::Node(nodes[2], 1), &values),
        vec![modulation(0.1, 0.75)]
    );
    assert_eq!(
        collect(&plan, Target::Output(outputs[0]), &values),
        vec![modulation(0.2, -0.25), modulation(0.4, 0.125)]
    );
    assert_eq!(
        collect(&plan, Target::Output(outputs[1]), &values),
        vec![modulation(0.1, 0.9)]
    );
    for target in [
        node(nodes[0]),
        node(nodes[3]),
        Target::Node(nodes[2], 2),
        Target::Node(nodes[2], 15),
    ] {
        assert!(collect(&plan, target, &values).is_empty());
        assert_eq!(plan.fan_in(target), 0);
    }
    assert_eq!(plan.fan_in(node(nodes[2])), 3);
    assert_eq!(plan.fan_in(Target::Output(outputs[0])), 2);
}

#[test]
fn gather_reads_missing_node_outputs_as_zero() {
    let Gathering { plan, nodes, .. } = gathering();
    let target = node(nodes[2]);
    assert_eq!(
        collect(&plan, target, &[0.1]),
        vec![
            modulation(0.1, 0.5),
            modulation(0.0, 1.0),
            modulation(0.1, 0.25)
        ]
    );
    assert_eq!(
        collect(&plan, target, &[0.1, 0.2, 0.3]),
        vec![
            modulation(0.1, 0.5),
            modulation(0.0, 1.0),
            modulation(0.1, 0.25)
        ]
    );
    assert_eq!(
        collect(&plan, target, &[]),
        vec![
            modulation(0.0, 0.5),
            modulation(0.0, 1.0),
            modulation(0.0, 0.25)
        ]
    );
    assert_eq!(
        collect(&plan, target, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]),
        collect(&plan, target, &[0.1, 0.2, 0.3, 0.4])
    );
}

#[test]
fn gather_refuses_a_buffer_that_cannot_hold_every_route() {
    let Gathering {
        plan,
        nodes,
        outputs,
    } = gathering();
    let target = node(nodes[2]);
    assert_eq!(plan.fan_in(target), 3);
    let values = [0.1, 0.2, 0.3, 0.4];
    let all = [
        modulation(0.1, 0.5),
        modulation(0.4, 1.0),
        modulation(0.1, 0.25),
    ];

    for capacity in 0..3 {
        let mut buffer = [SENTINEL; 5];
        assert_eq!(
            plan.gather(target, &values, &mut buffer[..capacity]),
            Err(GatherError {
                required: 3,
                provided: capacity
            }),
            "capacity {capacity}"
        );
        assert_eq!(buffer, [SENTINEL; 5], "capacity {capacity}");
    }

    let mut exact = [SENTINEL; 3];
    assert_eq!(plan.gather(target, &values, &mut exact), Ok(3));
    assert_eq!(exact, all);

    let mut roomy = [SENTINEL; 5];
    assert_eq!(plan.gather(target, &values, &mut roomy), Ok(3));
    assert_eq!(roomy[..3], all);
    assert!(roomy[3..].iter().all(|entry| *entry == SENTINEL));

    let mut two = [SENTINEL; 2];
    assert_eq!(
        plan.gather(Target::Output(outputs[0]), &values, &mut two),
        Ok(2)
    );
    assert_eq!(
        plan.gather(Target::Output(outputs[0]), &values, &mut two[..1]),
        Err(GatherError {
            required: 2,
            provided: 1
        })
    );

    let idle = node(nodes[0]);
    assert_eq!(plan.fan_in(idle), 0);
    assert_eq!(plan.gather(idle, &values, &mut []), Ok(0));
}

#[test]
fn gather_ignores_targets_outside_the_plan() {
    let Gathering { plan, nodes, .. } = gathering();
    let (strangers, stranger_outputs) = foreign(12, 12);
    let outside = [
        node(strangers[4]),
        Target::Node(strangers[11], 0),
        Target::Node(nodes[2], 16),
        Target::Node(nodes[2], 255),
        Target::Node(nodes[0], 200),
        Target::Output(stranger_outputs[2]),
        Target::Output(stranger_outputs[11]),
    ];
    for target in outside {
        let mut buffer = [SENTINEL; 4];
        assert_eq!(plan.fan_in(target), 0, "{target:?}");
        assert_eq!(
            plan.gather(target, &[0.5; 4], &mut buffer),
            Ok(0),
            "{target:?}"
        );
        assert_eq!(buffer, [SENTINEL; 4]);
        assert_eq!(plan.gather(target, &[0.5; 4], &mut []), Ok(0), "{target:?}");
    }
    assert_eq!(plan.scope_of_node(strangers[4]), None);
    assert_eq!(plan.scope_of_node(nodes[3]), Some(VOICE));
}

#[test]
fn gather_passes_values_and_amounts_through_unchanged() {
    let Gathering { plan, nodes, .. } = gathering();
    let gathered = collect(
        &plan,
        node(nodes[2]),
        &[f32::NAN, f32::INFINITY, -5.0, f32::NEG_INFINITY],
    );
    assert!(gathered[0].source.is_nan());
    assert_eq!(gathered[0].amount, 0.5);
    assert_eq!(gathered[1], modulation(f32::NEG_INFINITY, 1.0));
    assert!(gathered[2].source.is_nan());
    assert_eq!(
        collect(&plan, node(nodes[2]), &[7.5, 0.0, 0.0, -3.25]),
        vec![
            modulation(7.5, 0.5),
            modulation(-3.25, 1.0),
            modulation(7.5, 0.25)
        ]
    );
}

#[test]
fn a_full_fan_in_gathers_every_route_in_order() {
    let (mut builder, nodes, outputs) = wide();
    let target = Target::Output(outputs[2]);
    for (index, &source) in nodes[..MAX_FAN_IN].iter().enumerate() {
        builder
            .add_route(Route::new(source, target, index as f32 / 64.0))
            .unwrap();
    }
    let plan = builder.compile().unwrap();
    let values: Vec<f32> = (0..40).map(|index| index as f32 * 2.0).collect();
    let expected: Vec<Modulation> = (0..MAX_FAN_IN)
        .map(|index| modulation(index as f32 * 2.0, index as f32 / 64.0))
        .collect();
    assert_eq!(collect(&plan, target, &values), expected);
    let mut exact = [SENTINEL; MAX_FAN_IN];
    assert_eq!(plan.gather(target, &values, &mut exact), Ok(MAX_FAN_IN));
    assert_eq!(exact.to_vec(), expected);
    let mut short = [SENTINEL; MAX_FAN_IN - 1];
    assert_eq!(
        plan.gather(target, &values, &mut short),
        Err(GatherError {
            required: MAX_FAN_IN,
            provided: MAX_FAN_IN - 1
        })
    );
    assert_eq!(short, [SENTINEL; MAX_FAN_IN - 1]);
}

#[test]
fn duplicate_routes_between_the_same_pair_stack() {
    let (mut builder, nodes) = globals(3);
    let output = builder.add_output(GLOBAL).unwrap();
    for amount in [0.5, 0.5, -0.25] {
        builder
            .add_route(Route::new(nodes[0], node(nodes[2]), amount))
            .unwrap();
        builder
            .add_route(Route::new(nodes[0], Target::Output(output), amount))
            .unwrap();
    }
    let plan = builder.compile().unwrap();
    assert_eq!(plan.route_count(), 6);
    assert_eq!(plan.fan_in(node(nodes[2])), 3);
    assert_eq!(plan.fan_in(Target::Output(output)), 3);
    let values = [0.8, 0.0, 0.0];
    let expected = vec![
        modulation(0.8, 0.5),
        modulation(0.8, 0.5),
        modulation(0.8, -0.25),
    ];
    assert_eq!(collect(&plan, node(nodes[2]), &values), expected);
    assert_eq!(collect(&plan, Target::Output(output), &values), expected);
    assert_eq!(indices(plan.order()), vec![0, 1, 2]);
}

fn level_definition(modulatable: bool) -> ParameterDefinition {
    ParameterDefinition::new(
        ParameterId::new("level").unwrap(),
        "Level",
        Unit::Unitless,
        ParameterSpec::new(0.0, 100.0, 50.0, Curve::Linear, modulatable).unwrap(),
    )
    .unwrap()
}

#[test]
fn gathered_modulations_drive_a_parameter_like_the_sum_of_their_products() {
    let Gathering { plan, nodes, .. } = gathering();
    let param = Param::new(level_definition(true).spec());
    let mut out = [SENTINEL; MAX_FAN_IN];
    let written = plan
        .gather(node(nodes[2]), &[0.1, 0.2, 0.3, 0.4], &mut out)
        .unwrap();
    let effective = param.effective_normalized(&out[..written]).value();
    assert!((effective - 0.975).abs() < 1e-6, "{effective}");
    let value = param.effective_value(&out[..written]);
    assert!((value - 97.5).abs() < 1e-4, "{value}");
    let written = plan
        .gather(node(nodes[2]), &[1.0, 0.0, 0.0, 1.0], &mut out)
        .unwrap();
    assert_eq!(param.effective_normalized(&out[..written]), Normalized::ONE);
}

#[test]
fn the_parameter_not_the_plan_drops_non_finite_outputs_and_clamps_the_rest() {
    let Gathering { plan, nodes, .. } = gathering();
    let param = Param::new(level_definition(true).spec());
    let mut out = [SENTINEL; MAX_FAN_IN];
    for (values, expected) in [
        ([f32::NAN, 0.2, 0.3, 0.25], 0.75),
        ([0.1, 0.0, 0.0, f32::INFINITY], 0.575),
        ([0.1, 0.0, 0.0, -7.0], 0.0),
    ] {
        let written = plan.gather(node(nodes[2]), &values, &mut out).unwrap();
        assert_eq!(written, 3);
        assert_eq!(out[0].source.to_bits(), values[0].to_bits());
        assert_eq!(out[1].source.to_bits(), values[3].to_bits());
        let effective = param.effective_normalized(&out[..written]).value();
        assert!(
            (effective - expected).abs() < 1e-6,
            "{values:?}: {effective} vs {expected}"
        );
    }
}

#[test]
fn a_parameter_that_is_not_modulatable_ignores_what_the_plan_gathers() {
    let Gathering { plan, nodes, .. } = gathering();
    let param = Param::new(level_definition(false).spec());
    let mut out = [SENTINEL; MAX_FAN_IN];
    let written = plan
        .gather(node(nodes[2]), &[1.0, 1.0, 1.0, 1.0], &mut out)
        .unwrap();
    assert_eq!(written, 3);
    assert_eq!(
        param.effective_normalized(&out[..written]),
        param.normalized()
    );
    assert_eq!(param.effective_value(&out[..written]), param.value());
}

#[test]
fn a_short_buffer_can_no_longer_change_what_the_parameter_receives() {
    for positive_first in [true, false] {
        let (mut builder, nodes) = globals(3);
        let (first, second) = if positive_first {
            (1.0, -1.0)
        } else {
            (-1.0, 1.0)
        };
        builder
            .add_route(Route::new(nodes[0], node(nodes[2]), first))
            .unwrap();
        builder
            .add_route(Route::new(nodes[1], node(nodes[2]), second))
            .unwrap();
        let plan = builder.compile().unwrap();
        let param = Param::new(level_definition(true).spec());
        let target = node(nodes[2]);
        let values = [1.0, 1.0, 0.0];

        let mut full = [SENTINEL; 2];
        let written = plan.gather(target, &values, &mut full).unwrap();
        assert_eq!(written, 2);
        assert_eq!(param.effective_normalized(&full[..written]).value(), 0.5);

        for capacity in [1usize, 0] {
            let mut short = vec![SENTINEL; capacity];
            assert_eq!(
                plan.gather(target, &values, &mut short),
                Err(GatherError {
                    required: 2,
                    provided: capacity
                }),
                "positive first {positive_first}, capacity {capacity}"
            );
            assert!(short.iter().all(|entry| *entry == SENTINEL));
        }
    }
}

#[test]
fn names_live_on_the_builder_and_do_not_reach_the_plan() {
    let (mut builder, nodes) = globals(3);
    let first = builder
        .add_route(Route {
            name: String::from("cutoff sweep"),
            ..Route::new(nodes[0], node(nodes[1]), 0.5)
        })
        .unwrap();
    let second = link(&mut builder, nodes[1], nodes[2]);
    builder.set_route_name(second, "depth").unwrap();
    assert_eq!(builder.routes()[first].name, "cutoff sweep");
    assert_eq!(builder.routes()[second].name, "depth");
    let named = builder.compile().unwrap();

    builder.set_route_name(first, "").unwrap();
    builder.set_route_name(second, "renamed").unwrap();
    assert_eq!(builder.compile().unwrap(), named);

    builder.set_route_enabled(first, false).unwrap();
    assert_eq!(builder.routes()[first].name, "");
    builder.set_route_amount(second, -0.5).unwrap();
    assert_eq!(builder.routes()[second].name, "renamed");
    let removed = builder.remove_route(second).unwrap();
    assert_eq!(removed.name, "renamed");
}

#[test]
fn compiling_twice_gives_equal_plans_and_leaves_the_builder_alone() {
    let (mut builder, nodes) = with_scopes(&[GLOBAL, VOICE, GLOBAL, VOICE]);
    let output = builder.add_output(VOICE).unwrap();
    link(&mut builder, nodes[2], nodes[1]);
    link(&mut builder, nodes[1], nodes[3]);
    builder
        .add_route(Route::new(nodes[3], Target::Output(output), -0.5))
        .unwrap();
    builder
        .add_route(Route {
            enabled: false,
            ..Route::new(nodes[0], node(nodes[1]), 0.5)
        })
        .unwrap();
    let before = builder.clone();
    let first = builder.compile().unwrap();
    let second = builder.compile().unwrap();
    assert_eq!(first, second);
    assert_eq!(builder, before);
    assert_eq!(first, before.compile().unwrap());
    assert_eq!(first.clone(), first);
}

#[test]
fn plans_are_snapshots_and_differ_when_the_graph_differs() {
    let (mut builder, nodes) = globals(3);
    let index = link(&mut builder, nodes[0], nodes[1]);
    let snapshot = builder.compile().unwrap();

    builder.set_route_amount(index, -0.5).unwrap();
    let amount_changed = builder.compile().unwrap();
    assert_ne!(amount_changed, snapshot);
    builder.set_route_amount(index, 0.5).unwrap();
    assert_eq!(builder.compile().unwrap(), snapshot);

    builder.set_route_enabled(index, false).unwrap();
    assert_ne!(builder.compile().unwrap(), snapshot);
    builder.set_route_enabled(index, true).unwrap();

    link(&mut builder, nodes[1], nodes[2]);
    assert_ne!(builder.compile().unwrap(), snapshot);

    let (mut other, other_nodes) = globals(3);
    other
        .add_route(Route::new(
            other_nodes[0],
            Target::Node(other_nodes[1], 1),
            0.5,
        ))
        .unwrap();
    assert_ne!(other.compile().unwrap(), snapshot);
}

#[test]
fn compile_failures_never_modify_the_builder() {
    let (mut builder, nodes, _) = wide();
    link(&mut builder, nodes[5], nodes[6]);
    link(&mut builder, nodes[6], nodes[5]);
    assert_atomic(
        &mut builder,
        RoutingError::Cycle {
            path: vec![nodes[5], nodes[6]],
        },
        |builder| builder.compile(),
    );
    let target = node(nodes[30]);
    fan_into(&mut builder, &nodes, target, MAX_FAN_IN + 1);
    assert_atomic(
        &mut builder,
        RoutingError::FanInExceeded { target },
        |builder| builder.compile(),
    );
}

#[test]
fn reading_a_plan_never_touches_the_heap() {
    let Gathering {
        plan,
        nodes,
        outputs,
    } = gathering();
    let (strangers, stranger_outputs) = foreign(9, 9);
    let targets = [
        (node(nodes[2]), 3usize),
        (Target::Node(nodes[2], 1), 1),
        (Target::Output(outputs[0]), 2),
        (Target::Output(outputs[1]), 1),
        (node(nodes[0]), 0),
        (Target::Node(nodes[2], 200), 0),
        (node(strangers[8]), 0),
        (Target::Output(stranger_outputs[8]), 0),
    ];
    let values = [0.1f32, 0.2, 0.3, 0.4];
    let mut out = [SENTINEL; 2];
    let mut wide_out = [SENTINEL; MAX_FAN_IN];
    let mut total = 0usize;
    let mut refused = 0usize;
    let mut expected = 0usize;
    let mut expected_refused = 0usize;
    let events = common::heap_events(|| {
        for iteration in 0..100_000usize {
            let (target, _) = targets[iteration % targets.len()];
            total += plan
                .gather(black_box(target), black_box(&values), &mut wide_out)
                .unwrap();
            match plan.gather(black_box(target), black_box(&values[..1]), &mut out) {
                Ok(written) => total += written,
                Err(_) => refused += 1,
            }
            total += plan.fan_in(black_box(target));
            total += plan.node_count() + plan.output_count() + plan.route_count() + plan.cost();
            total += plan.order().len() + plan.global_order().len() + plan.voice_order().len();
            total += usize::from(
                plan.scope_of_node(black_box(nodes[iteration % 4]))
                    .is_some(),
            );
        }
    });
    for iteration in 0..100_000usize {
        let (_, fan_in) = targets[iteration % targets.len()];
        let fits = fan_in <= 2;
        expected +=
            fan_in + if fits { fan_in } else { 0 } + fan_in + (4 + 2 + 7 + 11) + (4 + 2 + 2) + 1;
        expected_refused += usize::from(!fits);
    }
    assert_eq!(events, 0);
    assert_eq!(total, expected);
    assert_eq!(refused, expected_refused);
    assert!(refused > 0);
    assert!(common::heap_events(|| drop(black_box(vec![1u8, 2, 3]))) > 0);
}

struct Rng(u64);

impl Rng {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.draw() % bound as u64) as usize
    }

    fn scope(&mut self) -> Scope {
        if self.below(2) == 0 {
            GLOBAL
        } else {
            VOICE
        }
    }

    fn unit(&mut self) -> f32 {
        (self.below(2001) as f32 - 1000.0) / 1000.0
    }
}

#[derive(Clone, Copy)]
struct Record {
    source: usize,
    dest: Dest,
    amount: f32,
    enabled: bool,
}

struct Random {
    builder: RoutingBuilder,
    nodes: Vec<NodeId>,
    outputs: Vec<OutputId>,
    scopes: Vec<Scope>,
    records: Vec<Record>,
}

impl Random {
    fn new(rng: &mut Rng, max_nodes: usize) -> Random {
        let count = 1 + rng.below(max_nodes);
        let scopes: Vec<Scope> = (0..count).map(|_| rng.scope()).collect();
        let output_scopes: Vec<Scope> = (0..rng.below(4)).map(|_| rng.scope()).collect();
        let mut builder = RoutingBuilder::new();
        let nodes: Vec<NodeId> = scopes
            .iter()
            .map(|&scope| builder.add_node(scope).unwrap())
            .collect();
        let outputs: Vec<OutputId> = output_scopes
            .iter()
            .map(|&scope| builder.add_output(scope).unwrap())
            .collect();
        let mut rank: Vec<usize> = (0..count).collect();
        for index in (1..count).rev() {
            rank.swap(index, rng.below(index + 1));
        }
        let forward_only = rng.below(2) == 0;
        let mut random = Random {
            builder,
            nodes,
            outputs,
            scopes,
            records: Vec::new(),
        };
        for _ in 0..rng.below(3 * count + 1) {
            let source = rng.below(count);
            let dest = if !output_scopes.is_empty() && rng.below(4) == 0 {
                Dest::Output(rng.below(output_scopes.len()))
            } else {
                Dest::Node(rng.below(count), rng.below(3) as u8)
            };
            if let Dest::Node(target, _) = dest {
                if forward_only && rank[source] >= rank[target] {
                    continue;
                }
            }
            let amount = rng.unit();
            let enabled = rng.below(10) < 7;
            let target_scope = match dest {
                Dest::Node(target, _) => random.scopes[target],
                Dest::Output(output) => output_scopes[output],
            };
            let route = Route {
                enabled,
                ..Route::new(
                    random.nodes[source],
                    resolve(dest, &random.nodes, &random.outputs),
                    amount,
                )
            };
            let result = random.builder.add_route(route);
            if random.scopes[source] == VOICE && target_scope == GLOBAL {
                assert_eq!(
                    result,
                    Err(RoutingError::ScopeMismatch {
                        route: random.records.len()
                    })
                );
            } else {
                assert_eq!(result, Ok(random.records.len()));
                random.records.push(Record {
                    source,
                    dest,
                    amount,
                    enabled,
                });
            }
        }
        random
    }

    fn target(&self, dest: Dest) -> Target {
        resolve(dest, &self.nodes, &self.outputs)
    }

    fn edges(&self) -> Vec<(usize, usize)> {
        self.records
            .iter()
            .filter(|record| record.enabled)
            .filter_map(|record| match record.dest {
                Dest::Node(target, _) => Some((record.source, target)),
                Dest::Output(_) => None,
            })
            .collect()
    }
}

fn closure(edges: &[(usize, usize)]) -> HashSet<(usize, usize)> {
    let mut reach: HashSet<(usize, usize)> = edges.iter().copied().collect();
    loop {
        let before = reach.len();
        let extra: Vec<(usize, usize)> = reach
            .iter()
            .flat_map(|&(from, via)| {
                edges
                    .iter()
                    .filter(move |&&(start, _)| start == via)
                    .map(move |&(_, to)| (from, to))
            })
            .collect();
        reach.extend(extra);
        if reach.len() == before {
            return reach;
        }
    }
}

fn has_cycle(count: usize, edges: &[(usize, usize)]) -> bool {
    let reach = closure(edges);
    (0..count).any(|node| reach.contains(&(node, node)))
}

fn smallest_valid_permutation(count: usize, edges: &[(usize, usize)]) -> Option<Vec<usize>> {
    fn extend(count: usize, edges: &[(usize, usize)], prefix: &mut Vec<usize>) -> bool {
        if prefix.len() == count {
            let position = |node: usize| prefix.iter().position(|&other| other == node).unwrap();
            return edges
                .iter()
                .all(|&(from, to)| position(from) < position(to));
        }
        for node in 0..count {
            if !prefix.contains(&node) {
                prefix.push(node);
                if extend(count, edges, prefix) {
                    return true;
                }
                prefix.pop();
            }
        }
        false
    }
    let mut prefix = Vec::new();
    extend(count, edges, &mut prefix).then_some(prefix)
}

fn reference_order(count: usize, edges: &[(usize, usize)]) -> Option<Vec<usize>> {
    let mut placed: Vec<usize> = Vec::new();
    while placed.len() < count {
        let next = (0..count).find(|node| {
            !placed.contains(node)
                && edges
                    .iter()
                    .all(|&(from, to)| to != *node || placed.contains(&from))
        });
        placed.push(next?);
    }
    Some(placed)
}

fn assert_reported_cycle(path: &[usize], edges: &[(usize, usize)]) {
    assert!(!path.is_empty());
    assert_eq!(path.iter().collect::<HashSet<_>>().len(), path.len());
    assert_eq!(path[0], *path.iter().min().unwrap());
    for (index, &from) in path.iter().enumerate() {
        let to = path[(index + 1) % path.len()];
        assert!(edges.contains(&(from, to)), "{from} -> {to} in {edges:?}");
    }
}

#[test]
fn small_random_graphs_match_a_brute_force_search_over_all_permutations() {
    let mut rng = Rng(0x5EED_0001);
    let (mut acyclic, mut cyclic) = (0, 0);
    for _ in 0..800 {
        let graph = Random::new(&mut rng, 6);
        let count = graph.nodes.len();
        let edges = graph.edges();
        match (
            smallest_valid_permutation(count, &edges),
            graph.builder.compile(),
        ) {
            (Some(expected), Ok(plan)) => {
                acyclic += 1;
                assert_eq!(indices(plan.order()), expected, "{edges:?}");
            }
            (None, Err(RoutingError::Cycle { path })) => {
                cyclic += 1;
                assert_reported_cycle(&indices(&path), &edges);
            }
            (expected, result) => panic!("{edges:?}: {expected:?} versus {result:?}"),
        }
    }
    assert!(acyclic > 100 && cyclic > 100, "{acyclic} {cyclic}");
}

#[test]
fn larger_random_graphs_match_the_reference_order_cycles_and_gathers() {
    let mut rng = Rng(0x5EED_0002);
    let (mut acyclic, mut cyclic) = (0, 0);
    for _ in 0..300 {
        let graph = Random::new(&mut rng, 24);
        let count = graph.nodes.len();
        let edges = graph.edges();
        let compiled = graph.builder.compile();
        assert_eq!(compiled, graph.builder.compile());
        if has_cycle(count, &edges) {
            cyclic += 1;
            let Err(RoutingError::Cycle { path }) = compiled else {
                panic!("expected a cycle for {edges:?}");
            };
            assert_reported_cycle(&indices(&path), &edges);
            continue;
        }
        acyclic += 1;
        let plan = compiled.unwrap();
        let order = indices(plan.order());
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..count).collect::<Vec<_>>());
        let position = |node: usize| order.iter().position(|&other| other == node).unwrap();
        assert!(edges
            .iter()
            .all(|&(from, to)| position(from) < position(to)));
        assert_eq!(Some(order.clone()), reference_order(count, &edges));
        for (scope, subsequence) in [(GLOBAL, plan.global_order()), (VOICE, plan.voice_order())] {
            let expected: Vec<usize> = order
                .iter()
                .copied()
                .filter(|&node| graph.scopes[node] == scope)
                .collect();
            assert_eq!(indices(subsequence), expected);
        }

        let enabled: Vec<Record> = graph
            .records
            .iter()
            .copied()
            .filter(|record| record.enabled)
            .collect();
        assert_eq!(plan.route_count(), enabled.len());
        assert_eq!(plan.cost(), count + enabled.len());
        assert_eq!(plan.node_count(), count);
        assert_eq!(plan.output_count(), graph.outputs.len());

        let values: Vec<f32> = (0..count).map(|_| rng.unit()).collect();
        let mut dests: Vec<Dest> = (0..count)
            .flat_map(|node| (0..4u8).map(move |slot| Dest::Node(node, slot)))
            .collect();
        dests.extend((0..graph.outputs.len()).map(Dest::Output));
        for dest in dests {
            let target = graph.target(dest);
            for node_outputs in [&values[..], &values[..count / 2]] {
                let expected: Vec<Modulation> = enabled
                    .iter()
                    .filter(|record| record.dest == dest)
                    .map(|record| {
                        modulation(
                            node_outputs.get(record.source).copied().unwrap_or(0.0),
                            record.amount,
                        )
                    })
                    .collect();
                assert_eq!(plan.fan_in(target), expected.len());
                assert_eq!(collect(&plan, target, node_outputs), expected);
            }
        }
    }
    assert!(acyclic > 60 && cyclic > 60, "{acyclic} {cyclic}");
}
