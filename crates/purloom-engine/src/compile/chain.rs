use purloom_core::Track;
use purloom_devices::{ModuleRegistry, StereoEffect};

use super::{Diagnostic, DiagnosticKind, Subject};

pub(super) struct Chain {
    pub effects: Vec<Box<dyn StereoEffect>>,
    pub tail: u64,
}

pub(super) fn needs_chain(track: &Track, registry: &ModuleRegistry) -> bool {
    track.devices.iter().any(|device| {
        let (kind, version) = (device.kind.as_str(), device.module_version);
        device.enabled
            && device.inner.is_none()
            && registry.module(kind, version).is_none()
            && registry.get(kind, version).is_some()
    })
}

pub(super) fn build(
    track: &Track,
    registry: &ModuleRegistry,
    rate: u32,
    diagnostics: &mut Vec<Diagnostic>,
) -> Chain {
    let mut chain = Chain {
        effects: Vec::new(),
        tail: 0,
    };
    for device in track.devices.iter().filter(|device| device.enabled) {
        let subject = Subject::Device(device.id);
        let Some(entry) = registry.get(device.kind.as_str(), device.module_version) else {
            diagnostics.push(Diagnostic::new(subject, DiagnosticKind::UnknownModule));
            continue;
        };
        let actual = entry.actual_values(
            device
                .params
                .iter()
                .map(|(key, value)| (key.as_str(), *value)),
        );
        for key in actual.unknown {
            diagnostics.push(Diagnostic::new(subject, DiagnosticKind::UnknownParam(key)));
        }
        let effect = (entry.build)(&actual.values, rate);
        chain.tail = chain.tail.saturating_add(effect.tail_frames());
        chain.effects.push(effect);
    }
    chain
}
