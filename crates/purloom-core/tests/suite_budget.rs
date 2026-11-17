mod suite_common;

use std::collections::BTreeMap;

use purloom_core::*;
use serde_json::json;
use suite_common::*;

fn estimate(command: Command) -> usize {
    let (mut project, _, _, _) = project_with_synth();
    let mut history = History::new();
    history.do_(&mut project, command).unwrap();
    history.approx_bytes()
}

fn long_key(index: usize) -> String {
    format!("{index:0>100}")
}

fn params(count: usize) -> BTreeMap<ParamKey, f64> {
    (0..count)
        .map(|index| (key(&long_key(index)), 0.5))
        .collect()
}

fn heavy(first: u64, count: u64, per_node: usize) -> Suite {
    let nodes = (first..first + count).map(|id| Device {
        params: params(per_node),
        ..leaf(id, "osc", &[])
    });
    Suite {
        nodes: nodes.collect(),
        ..Suite::default()
    }
}

fn wrapped(inner: Suite) -> Suite {
    Suite {
        nodes: vec![suite_node(1_000, inner)],
        ..Suite::default()
    }
}

fn node(count: usize, inner: Option<Suite>) -> Command {
    Command::AddNode {
        owner: TOP,
        kind: kind(if inner.is_some() { SUITE_KIND } else { "osc" }),
        module_version: 1,
        params: params(count),
        inner: inner.map(SuiteInit),
    }
}

fn ports(extra: usize) -> Command {
    let mut ports = synth().ports;
    ports.extend(
        (0..extra).map(|index| port(&long_key(index), PortDomain::Control, PortDir::In, 1)),
    );
    set_ports(TOP, ports)
}

fn exposed_keys(count: usize) -> Command {
    let entry = |index: usize| Exposed {
        key: key(&long_key(index)),
        name: long_key(index),
        node: DeviceId(3),
        target: key(&long_key(index)),
    };
    set_exposed(TOP, (0..count).map(entry).collect())
}

fn presets(count: usize) -> Command {
    let entry = |index: usize| Preset {
        id: PresetId(0),
        name: long_key(index),
        values: params(20),
    };
    set_presets(TOP, (0..count).map(entry).collect())
}

fn wired(name: &str) -> Command {
    connect(end(Some(4), name), end(Some(5), name), 0.5)
}

fn panel_with(bindings: usize, blob: serde_json::Value) -> Command {
    let binding = (long_key(1), "k".repeat(50));
    let bound: Vec<(&str, &str)> = vec![(binding.0.as_str(), binding.1.as_str()); bindings];
    set_panel(TOP, panel(0, "p", &bound, blob))
}

#[test]
#[rustfmt::skip]
fn the_estimate_covers_the_payload_of_every_suite_edit_without_being_wild() {
    let long = "k".repeat(128);
    let text = json!("a".repeat(100_000));
    let cases: Vec<(&str, Command, Command, usize)> = vec![
        ("suite device", add_suite(TRACK, 1, heavy(1, 1, 0)), add_suite(TRACK, 1, heavy(1, 100, 10)), 100 * 10 * 108),
        ("suite inside a suite device", add_suite(TRACK, 1, wrapped(Suite::default())), add_suite(TRACK, 1, wrapped(heavy(1, 50, 10))), 50 * 10 * 108),
        ("leaf node", node(0, None), node(500, None), 500 * 108),
        ("suite node", node(0, Some(Suite::default())), node(0, Some(heavy(1, 50, 10))), 50 * 10 * 108),
        ("ports", ports(0), ports(60), 60 * 100),
        ("exposed keys", exposed_keys(0), exposed_keys(200), 200 * 300),
        ("presets", presets(0), presets(60), 60 * (100 + 20 * 108)),
        ("wire", wired("o"), wired(&long), 2 * 127),
        ("panel blob", panel_with(0, json!(null)), panel_with(0, text), 100_000),
        ("panel bindings", panel_with(0, json!(null)), panel_with(1_000, json!(null)), 1_000 * 150),
    ];
    for (label, small, big, payload) in cases {
        let (low, high) = (estimate(small), estimate(big));
        assert!(
            high >= low + payload && high <= low + 2 * payload + 2_048,
            "{label}: {low} -> {high} for {payload}"
        );
    }
}
