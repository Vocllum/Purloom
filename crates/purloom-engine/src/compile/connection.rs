use purloom_core::{DeviceId, End, PortDir, PortDomain, Project, Suite, Wire};
use purloom_devices::{check_wire, Dir, Domain, ModuleRegistry, ParameterId, PortDesc, Unit};

use super::flatten::flatten_with;
use super::pdc::BypassPolicy;
use crate::graph::{GraphDiag, GraphPlan};

fn port(suite: &Suite, end: &End, registry: &ModuleRegistry) -> Option<PortDesc> {
    let key = end.key.as_str();
    let interface = match end.node {
        Some(id) => {
            let child = suite.nodes.iter().find(|node| node.id == id)?;
            match child.inner.as_deref() {
                Some(inner) => inner,
                None => {
                    return registry
                        .module(child.kind.as_str(), child.module_version)?
                        .description
                        .port(key)
                }
            }
        }
        None => suite,
    };
    let port = interface.ports.iter().find(|port| port.key == end.key)?;
    let domain = match port.domain {
        PortDomain::Audio => Domain::Audio,
        PortDomain::Control => Domain::Control,
        PortDomain::Event => Domain::Event,
    };
    let dir = match (port.dir, end.node.is_some()) {
        (PortDir::In, true) | (PortDir::Out, false) => Dir::In,
        (PortDir::Out, true) | (PortDir::In, false) => Dir::Out,
    };
    Some(PortDesc {
        id: ParameterId::new(key).ok()?,
        name: key.into(),
        domain,
        dir,
        unit: Unit::Any,
        channels: port.channels,
        fallback: false,
    })
}

/// Checks a proposed wire's signal path when its owner is an existing suite.
pub fn check_connection(
    project: &Project,
    registry: &ModuleRegistry,
    owner: DeviceId,
    wire: &Wire,
) -> Result<(), GraphDiag> {
    let Some(suite) = project
        .device(owner)
        .and_then(|device| device.inner.as_deref())
    else {
        return Ok(());
    };
    let resolve = |end: &End| {
        port(suite, end, registry).ok_or_else(|| GraphDiag::UnknownKey {
            node: end.node.unwrap_or(owner).0,
            key: end.key.as_str().to_owned(),
        })
    };
    let from = resolve(&wire.from)?;
    let to = resolve(&wire.to)?;
    check_wire(&from, &to).map_err(|error| GraphDiag::BadWire {
        wire: wire.id.0,
        error,
    })?;

    let Some(track) = project.owner_track(owner) else {
        return Ok(());
    };
    let Some(track) = project
        .tracks()
        .iter()
        .find(|candidate| candidate.id == track)
    else {
        return Ok(());
    };
    let (flat, edited, _) = flatten_with(
        track,
        registry,
        &mut Vec::new(),
        Some((owner, wire)),
        BypassPolicy::LatencyPreservingBypass,
    )?;
    GraphPlan::check_wires(&flat, registry, &edited)
}
