use std::collections::{BTreeMap, BTreeSet};
use std::mem::{size_of, size_of_val};

use purloom_audio_io::{channels_dropped, AssetFailure};
use purloom_core::{Device, DeviceId, Project, RateMap, Track, TrackId, PPQ};
use purloom_devices::{Event, ModuleRegistry, StereoEffect};

use super::flatten::{flatten_with_policy, COMPRESSOR_KIND};
use super::pdc::{BypassPolicy, GraphCompileSummary};
use super::{chain, Diagnostic, DiagnosticKind, Sources, Subject};
use crate::graph::{
    AssetBindings, BeatMap, BeatSegment, FlatGraph, GraphDiag, GraphPlan, LiveHandle,
    PreparedGraph, EVENT_CAP_GLOBAL, MAX_PLAN_BYTES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT,
};
use crate::plan::CompressorTap;

const ROOT_NODE: u64 = u64::MAX;
const BUS_EVENT_BYTES: u64 = (2 * EVENT_CAP_GLOBAL * size_of::<Event>()) as u64;

pub(super) struct Effects {
    pub chain: Vec<Box<dyn StereoEffect>>,
    pub compressor_taps: Box<[CompressorTap]>,
    pub graph: Option<(Box<GraphPlan>, LiveHandle)>,
    pub chain_tail: u64,
    pub cost: u64,
    pub bypass_chain_latency: u32,
    pub summary: GraphCompileSummary,
}

impl Effects {
    fn bypass(bypass_policy: BypassPolicy) -> Self {
        Self {
            chain: Vec::new(),
            compressor_taps: Box::default(),
            graph: None,
            chain_tail: 0,
            cost: 0,
            bypass_chain_latency: 0,
            summary: GraphCompileSummary {
                bypass_policy,
                ..GraphCompileSummary::default()
            },
        }
    }
}

/// Remaining budget for estimated graph runtime storage and declared module state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget(u64);

impl Default for Budget {
    fn default() -> Self {
        Self::new()
    }
}

impl Budget {
    pub fn new() -> Self {
        Self(MAX_PLAN_BYTES)
    }

    /// What is left when other graph buses have already been charged `spent` bytes.
    pub fn remaining(spent: u64) -> Self {
        Self(MAX_PLAN_BYTES.saturating_sub(spent))
    }

    pub(crate) fn admit_bytes(&mut self, cost: u64) -> Result<(), &'static str> {
        self.admit(cost)
    }

    fn admit(&mut self, cost: u64) -> Result<(), &'static str> {
        self.0 = self.0.checked_sub(cost).ok_or("project")?;
        Ok(())
    }
}

pub(super) fn effects(
    track: &Track,
    registry: &ModuleRegistry,
    sources: &Sources<'_>,
    budget: &mut Budget,
    bypass_policy: BypassPolicy,
    diagnostics: &mut Vec<Diagnostic>,
) -> Effects {
    let rate = sources.rate;
    if chain::needs_chain(track, registry) {
        let built = chain::build(track, registry, rate, bypass_policy, diagnostics);
        return Effects {
            chain: built.effects,
            compressor_taps: built.compressor_taps.into_boxed_slice(),
            graph: None,
            chain_tail: built.tail,
            cost: 0,
            bypass_chain_latency: built.bypass_latency,
            summary: GraphCompileSummary {
                total_latency_frames: built.latency.saturating_add(built.bypass_latency),
                bypass_policy,
                ..GraphCompileSummary::default()
            },
        };
    }
    let (flat, bypass_latencies) = flatten_with_policy(track, registry, diagnostics, bypass_policy);
    if is_identity(&flat, &bypass_latencies) {
        return Effects::bypass(bypass_policy);
    }
    let admitted =
        GraphPlan::prepare_build_with_policy(&flat, registry, &bypass_latencies, bypass_policy)
            .and_then(|prepared| {
                let compressor_taps: Box<[_]> = track
                    .devices
                    .iter()
                    .enumerate()
                    .filter_map(|(device_idx, device)| {
                        Some(CompressorTap {
                            device_idx: device_idx as u16,
                            device_id: device.id.0,
                            source_idx: compressor_source(device, &prepared)?,
                        })
                    })
                    .collect();
                let cost = prepared.estimated_runtime_bytes()
                    + BUS_EVENT_BYTES
                    + size_of_val(compressor_taps.as_ref()) as u64;
                budget.admit(cost)?;
                Ok((prepared, cost, compressor_taps))
            });
    let (prepared, cost, compressor_taps) = match admitted {
        Ok(admitted) => admitted,
        Err(reason) => {
            diagnostics.push(report(track.id, GraphDiag::TooLarge(reason)));
            return Effects::bypass(bypass_policy);
        }
    };
    let assets = bind_assets(sources, prepared.asset_slots(), diagnostics);
    let built = prepared.build_with_assets(rate, &assets);
    diagnostics.extend(
        built
            .diagnostics
            .into_iter()
            .map(|diag| report(track.id, diag)),
    );
    let summary = built.plan.summary().clone();
    Effects {
        chain: Vec::new(),
        compressor_taps,
        graph: Some((Box::new(built.plan), built.live)),
        chain_tail: 0,
        cost,
        bypass_chain_latency: 0,
        summary,
    }
}

fn compressor_source(device: &Device, plan: &PreparedGraph<'_>) -> Option<u16> {
    if !device.enabled {
        return None;
    }
    match device.inner.as_deref() {
        Some(suite) => suite
            .nodes
            .iter()
            .find_map(|node| compressor_source(node, plan)),
        None if device.kind.as_str() == COMPRESSOR_KIND => plan.global_node_index(device.id.0),
        None => None,
    }
}

fn bind_assets(
    sources: &Sources<'_>,
    slots: impl Iterator<Item = (u64, &'static str)>,
    diagnostics: &mut Vec<Diagnostic>,
) -> AssetBindings {
    let mut assets = AssetBindings::new();
    for (node, slot) in slots {
        let id = DeviceId(node);
        let Some(asset) = sources.project.device(id).and_then(|device| {
            device
                .assets
                .iter()
                .find(|(key, _)| key.as_str() == slot)
                .map(|(_, &asset)| asset)
        }) else {
            continue;
        };
        let subject = Subject::Device(id);
        let record = sources.project.assets().get(&asset);
        let pcm = record
            .ok_or(AssetFailure::Missing)
            .and_then(|record| sources.store.get_verified(record, sources.rate));
        match pcm {
            Ok(pcm) => {
                assets.entry(node).or_default().push((slot, pcm));
                if record.is_some_and(channels_dropped) {
                    diagnostics.push(Diagnostic::new(
                        subject,
                        DiagnosticKind::SampleChannelsDropped { slot, asset },
                    ));
                }
            }
            Err(failure) => diagnostics.push(Diagnostic::new(
                subject,
                DiagnosticKind::SampleUnavailable {
                    slot,
                    asset,
                    failure,
                },
            )),
        }
    }
    assets
}

fn is_identity(flat: &FlatGraph, bypass_latencies: &BTreeMap<u64, u32>) -> bool {
    let [wire] = flat.wires.as_slice() else {
        return false;
    };
    if bypass_latencies.get(&wire.id).copied().unwrap_or(0) > 0 {
        return false;
    }
    let ends = (
        (wire.from.node, wire.from.key.as_str()),
        (wire.to.node, wire.to.key.as_str()),
    );
    flat.nodes.is_empty()
        && ends == ((None, ROOT_AUDIO_IN), (None, ROOT_AUDIO_OUT))
        && wire.amount == 1.0
}

fn report(track: TrackId, diag: GraphDiag) -> Diagnostic {
    let subject = match &diag {
        GraphDiag::UnknownModule(node)
        | GraphDiag::UnknownKey { node, .. }
        | GraphDiag::RegionConflict { node }
        | GraphDiag::FanIn { node, .. }
            if *node != ROOT_NODE =>
        {
            Subject::Device(DeviceId(*node))
        }
        _ => Subject::Track(track),
    };
    Diagnostic::new(subject, DiagnosticKind::Graph(diag))
}

pub(super) fn beat_map(project: &Project, view: &RateMap) -> BeatMap {
    let rate = f64::from(view.rate());
    let segments = (project.tempo_map().changes())
        .map(|(tick, tempo)| BeatSegment {
            frame: view.frame_at(tick),
            beats: tick.0 as f64 / PPQ as f64,
            per_frame: tempo.bpm() / 60.0 / rate,
        })
        .collect();
    BeatMap::new(segments)
}

pub(super) fn dangling(project: &Project) -> BTreeMap<TrackId, BTreeSet<DeviceId>> {
    let mut found: BTreeMap<TrackId, BTreeSet<DeviceId>> = BTreeMap::new();
    for item in project.dangling() {
        if let Some(track) = project.owner_track(item.owner) {
            found.entry(track).or_default().insert(item.owner);
        }
    }
    found
}
