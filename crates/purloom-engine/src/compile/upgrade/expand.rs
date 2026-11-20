use std::collections::BTreeMap;

use purloom_core::{
    Command, Device, DeviceId, End, Error, Exposed, ModuleKind, ParamKey, PortDir, PortDomain,
    Project, Suite, SuitePort, Wire, WireId, SUITE_KIND,
};
use purloom_devices::{Dir, Domain, ModuleRegistry};

use super::{Fresh, Planned, UpgradeError};

const SUITE_MODULE_VERSION: u32 = 1;

fn domain(domain: Domain) -> PortDomain {
    match domain {
        Domain::Audio => PortDomain::Audio,
        Domain::Control => PortDomain::Control,
        Domain::Event => PortDomain::Event,
    }
}

pub(super) fn expand(
    project: &Project,
    device: &Device,
    registry: &ModuleRegistry,
) -> Result<Planned, UpgradeError> {
    if device.inner.is_some() {
        return Err(UpgradeError::NotASuite);
    }
    let module = registry
        .module(device.kind.as_str(), device.module_version)
        .ok_or(UpgradeError::UnknownKind)?;
    let mut fresh = Fresh::after(project);
    let node = DeviceId(fresh.take()?);
    let mut ports = Vec::new();
    let mut wires = Vec::new();
    for port in module
        .description
        .ports
        .iter()
        .filter(|port| !port.fallback)
    {
        let key = ParamKey::new(port.id.as_str())?;
        let boundary = End {
            node: None,
            key: key.clone(),
        };
        let inside = End {
            node: Some(node),
            key: key.clone(),
        };
        let (dir, from, to) = match port.dir {
            Dir::In => (PortDir::In, boundary, inside),
            Dir::Out => (PortDir::Out, inside, boundary),
        };
        ports.push(SuitePort {
            key,
            domain: domain(port.domain),
            dir,
            channels: port.channels,
        });
        wires.push(Wire {
            id: WireId(fresh.take()?),
            from,
            to,
            amount: 1.0,
        });
    }
    let exposed = module
        .description
        .params
        .definitions()
        .iter()
        .map(|definition| {
            let key = ParamKey::new(definition.id().as_str())?;
            Ok(Exposed {
                key: key.clone(),
                name: definition.name().to_owned(),
                node,
                target: key,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let inner = Suite {
        name: device.kind.to_string(),
        nodes: vec![Device {
            id: node,
            kind: device.kind.clone(),
            module_version: device.module_version,
            enabled: true,
            params: device.params.clone(),
            assets: device.assets.clone(),
            def: 0,
            inner: None,
        }],
        wires,
        ports,
        exposed,
        panels: Vec::new(),
        presets: Vec::new(),
        origin: None,
    };
    Ok(Planned {
        command: Command::ReplaceInstance {
            id: device.id,
            kind: ModuleKind::new(SUITE_KIND)?,
            module_version: SUITE_MODULE_VERSION,
            params: BTreeMap::new(),
            inner: Some(Box::new(inner)),
        },
        dropped: Vec::new(),
    })
}
