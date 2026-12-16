use purloom_core::Track;
use purloom_devices::{ModuleRegistry, StereoEffect};

use super::flatten::COMPRESSOR_KIND;
use super::pdc::BypassPolicy;
use super::{Diagnostic, DiagnosticKind, Subject};
use crate::plan::CompressorTap;

pub(super) struct Chain {
    pub effects: Vec<Box<dyn StereoEffect>>,
    pub compressor_taps: Vec<CompressorTap>,
    pub tail: u64,
    pub latency: u32,
    pub bypass_latency: u32,
}

pub(super) fn needs_chain(track: &Track, registry: &ModuleRegistry) -> bool {
    track.devices.iter().any(|device| {
        let (kind, version) = (device.kind.as_str(), device.module_version);
        device.inner.is_none()
            && registry.module(kind, version).is_none()
            && registry.get(kind, version).is_some()
    })
}

pub(super) fn build(
    track: &Track,
    registry: &ModuleRegistry,
    rate: u32,
    bypass_policy: BypassPolicy,
    diagnostics: &mut Vec<Diagnostic>,
) -> Chain {
    let mut chain = Chain {
        effects: Vec::new(),
        compressor_taps: Vec::new(),
        tail: 0,
        latency: 0,
        bypass_latency: 0,
    };
    for (device_idx, device) in track.devices.iter().enumerate() {
        let subject = Subject::Device(device.id);
        let Some(entry) = registry.get(device.kind.as_str(), device.module_version) else {
            if device.enabled {
                diagnostics.push(Diagnostic::new(subject, DiagnosticKind::UnknownModule));
            }
            continue;
        };
        let actual = entry.actual_values(
            device
                .params
                .iter()
                .map(|(key, value)| (key.as_str(), *value)),
        );
        if device.enabled {
            for key in actual.unknown {
                diagnostics.push(Diagnostic::new(subject, DiagnosticKind::UnknownParam(key)));
            }
            let effect = (entry.build)(&actual.values, rate);
            chain.tail = chain.tail.saturating_add(effect.tail_frames());
            chain.latency = chain.latency.saturating_add(effect.latency_samples());
            if entry.kind == COMPRESSOR_KIND {
                chain.compressor_taps.push(CompressorTap {
                    device_idx: device_idx as u16,
                    device_id: device.id.0,
                    source_idx: chain.effects.len() as u16,
                });
            }
            chain.effects.push(effect);
        } else if bypass_policy == BypassPolicy::LatencyPreservingBypass {
            let effect = (entry.build)(&actual.values, rate);
            let lat = effect.latency_samples();
            if lat > 0 {
                chain.bypass_latency = chain.bypass_latency.saturating_add(lat);
            }
        }
    }
    chain
}
