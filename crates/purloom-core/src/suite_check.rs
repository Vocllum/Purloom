use std::collections::BTreeSet;
use std::io;

use serde_json::Value;

use crate::model::{validate_device_params, validate_param_value, MAX_DEVICE_ASSET_SLOTS};
use crate::names::is_direction_or_zero_width;
use crate::suite::{PortDir, PortDomain, Suite, SUITE_KIND};
use crate::{
    Device, DeviceId, Error, InvariantViolation, ModuleKind, Result, MAX_LEAF_NODES_PER_DEVICE,
    MAX_NAME_BYTES, MAX_NESTING, MAX_PANEL_BINDINGS, MAX_PANEL_BLOB_BYTES, MAX_PANEL_BLOB_DEPTH,
    MAX_SUITE_EXPOSED, MAX_SUITE_NODES, MAX_SUITE_PANELS, MAX_SUITE_PORTS, MAX_SUITE_PRESETS,
    MAX_SUITE_WIRES,
};

fn check(ok: bool, violation: InvariantViolation) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::InvariantViolation(violation))
    }
}

fn limit(ok: bool, what: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::LimitExceeded(what))
    }
}

pub(crate) fn check_leaf_kind(kind: &ModuleKind) -> Result<()> {
    check(kind.as_str() != SUITE_KIND, InvariantViolation::SuiteDevice)
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    check(
        name.len() <= MAX_NAME_BYTES
            && !name
                .chars()
                .any(|character| character.is_control() || is_direction_or_zero_width(character)),
        InvariantViolation::SuiteName,
    )
}

fn leaf_nodes(suite: &Suite) -> usize {
    suite
        .nodes
        .iter()
        .map(|node| node.inner.as_deref().map_or(1, leaf_nodes))
        .sum()
}

pub(crate) fn validate_device_at(device: &Device, level: usize) -> Result<()> {
    validate_device_params(device)?;
    limit(
        device.assets.len() <= MAX_DEVICE_ASSET_SLOTS,
        "device asset slots",
    )?;
    check(
        (device.kind.as_str() == SUITE_KIND) == device.inner.is_some(),
        InvariantViolation::SuiteDevice,
    )?;
    if let Some(inner) = &device.inner {
        check(
            device.params.is_empty() && device.assets.is_empty(),
            InvariantViolation::SuiteDevice,
        )?;
        validate_suite(inner, level + 1)?;
        if level == 0 {
            limit(
                leaf_nodes(inner) <= MAX_LEAF_NODES_PER_DEVICE,
                "leaf nodes per device",
            )?;
        }
    }
    Ok(())
}

pub(crate) fn check_counts(
    nodes: usize,
    wires: usize,
    ports: usize,
    exposed: usize,
    panels: usize,
    presets: usize,
) -> Result<()> {
    limit(nodes <= MAX_SUITE_NODES, "suite nodes")?;
    limit(wires <= MAX_SUITE_WIRES, "suite wires")?;
    limit(ports <= MAX_SUITE_PORTS, "suite ports")?;
    limit(exposed <= MAX_SUITE_EXPOSED, "suite exposed keys")?;
    limit(panels <= MAX_SUITE_PANELS, "suite panels")?;
    limit(presets <= MAX_SUITE_PRESETS, "suite presets")
}

pub(crate) fn check_nesting(suite: &Suite, depth: usize) -> Result<()> {
    limit(depth <= MAX_NESTING, "suite nesting")?;
    suite
        .nodes
        .iter()
        .filter_map(|node| node.inner.as_deref())
        .try_for_each(|inner| check_nesting(inner, depth + 1))
}

pub(crate) fn validate_suite(suite: &Suite, depth: usize) -> Result<()> {
    limit(depth <= MAX_NESTING, "suite nesting")?;
    validate_name(&suite.name)?;
    check_counts(
        suite.nodes.len(),
        suite.wires.len(),
        suite.ports.len(),
        suite.exposed.len(),
        suite.panels.len(),
        suite.presets.len(),
    )?;
    let mut defs = BTreeSet::new();
    for node in &suite.nodes {
        check(
            node.def == 0 || defs.insert(node.def),
            InvariantViolation::DefDuplicate,
        )?;
        validate_device_at(node, depth)?;
    }
    validate_keys(suite)?;
    validate_node_references(suite)?;
    validate_panels(suite)?;
    validate_presets(suite)
}

fn validate_keys(suite: &Suite) -> Result<()> {
    let mut keys = BTreeSet::new();
    for port in &suite.ports {
        check(keys.insert(&port.key), InvariantViolation::SuiteKey)?;
        let channels = match port.domain {
            PortDomain::Audio => (1..=2).contains(&port.channels),
            PortDomain::Control | PortDomain::Event => port.channels == 1,
        };
        check(channels, InvariantViolation::PortChannels)?;
    }
    for exposed in &suite.exposed {
        check(keys.insert(&exposed.key), InvariantViolation::SuiteKey)?;
        validate_name(&exposed.name)?;
    }
    Ok(())
}

pub(crate) fn validate_amount(amount: f64) -> Result<f64> {
    check(
        amount.is_finite() && amount.abs() <= 1.0,
        InvariantViolation::WireAmount,
    )?;
    Ok(if amount == 0.0 { 0.0 } else { amount })
}

fn validate_node_references(suite: &Suite) -> Result<()> {
    let nodes: BTreeSet<DeviceId> = suite.nodes.iter().map(|node| node.id).collect();
    for &node in suite.node_positions.keys() {
        if !nodes.contains(&node) {
            return Err(Error::MissingDevice(node));
        }
    }
    let end_ok = |end: &crate::suite::End, boundary: PortDir| match end.node {
        Some(node) => nodes.contains(&node),
        None => suite
            .ports
            .iter()
            .any(|port| port.key == end.key && port.dir == boundary),
    };
    for wire in &suite.wires {
        check(
            validate_amount(wire.amount)?.to_bits() == wire.amount.to_bits(),
            InvariantViolation::WireAmount,
        )?;
        check(
            end_ok(&wire.from, PortDir::In) && end_ok(&wire.to, PortDir::Out),
            InvariantViolation::WireEnd,
        )?;
    }
    Ok(())
}

struct Counter(usize);

impl io::Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        if self.0 > MAX_PANEL_BLOB_BYTES {
            Err(io::ErrorKind::OutOfMemory.into())
        } else {
            Ok(bytes.len())
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn blob_depth(blob: &Value) -> usize {
    let mut deepest = 0;
    let mut stack = vec![(blob, 0_usize)];
    while let Some((value, depth)) = stack.pop() {
        let depth = depth + usize::from(value.is_array() || value.is_object());
        deepest = deepest.max(depth);
        if deepest > MAX_PANEL_BLOB_DEPTH {
            break;
        }
        match value {
            Value::Array(items) => stack.extend(items.iter().map(|item| (item, depth))),
            Value::Object(map) => stack.extend(map.values().map(|item| (item, depth))),
            _ => {}
        }
    }
    deepest
}

pub(crate) fn check_blob(blob: &Value) -> Result<()> {
    limit(blob_depth(blob) <= MAX_PANEL_BLOB_DEPTH, "panel blob depth")?;
    limit(
        serde_json::to_writer(Counter(0), blob).is_ok(),
        "panel blob bytes",
    )
}

pub(crate) fn check_blobs(suite: &Suite) -> Result<()> {
    for panel in &suite.panels {
        check_blob(&panel.blob)?;
    }
    suite
        .nodes
        .iter()
        .filter_map(|node| node.inner.as_deref())
        .try_for_each(check_blobs)
}

pub(crate) fn validate_device_full(device: &Device) -> Result<()> {
    validate_device_at(device, 0)?;
    device.inner.as_deref().map_or(Ok(()), check_blobs)
}

fn validate_panels(suite: &Suite) -> Result<()> {
    for panel in &suite.panels {
        validate_name(&panel.name)?;
        limit(panel.bindings.len() <= MAX_PANEL_BINDINGS, "panel bindings")?;
        panel
            .bindings
            .iter()
            .try_for_each(|binding| validate_name(&binding.control))?;
    }
    Ok(())
}

fn validate_presets(suite: &Suite) -> Result<()> {
    for preset in &suite.presets {
        validate_name(&preset.name)?;
        limit(preset.values.len() <= MAX_SUITE_EXPOSED, "preset values")?;
        for value in preset.values.values() {
            check(
                validate_param_value(*value)?.to_bits() == value.to_bits(),
                InvariantViolation::ParamValue,
            )?;
        }
    }
    Ok(())
}
