use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{DeviceId, Project, RateMap, Track, TrackId, PPQ};
use purloom_devices::{Domain, Event, ModuleDef, ModuleRegistry, StereoEffect};

use super::flatten::flatten;
use super::{chain, Diagnostic, DiagnosticKind, Subject};
use crate::graph::{
    BeatMap, BeatSegment, FlatGraph, GraphDiag, GraphPlan, LiveHandle, EVENT_CAP_GLOBAL,
    MAX_PLAN_BYTES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT,
};

const ROOT_NODE: u64 = u64::MAX;
const NODE_BYTES: u64 = 12 << 10;
const EVENT_PORT_BYTES: u64 = (EVENT_CAP_GLOBAL * std::mem::size_of::<Event>()) as u64;

pub(super) struct Effects {
    pub chain: Vec<Box<dyn StereoEffect>>,
    pub graph: Option<(Box<GraphPlan>, LiveHandle)>,
    pub tail: u64,
    pub cost: u64,
}

impl Effects {
    fn bypass() -> Self {
        Self {
            chain: Vec::new(),
            graph: None,
            tail: 0,
            cost: 0,
        }
    }
}

/// Bytes of module state that graph buses may still be charged for; a refused bus charges nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget(u64);

impl Default for Budget {
    fn default() -> Self {
        Self::new()
    }
}

fn node_bytes(def: &ModuleDef) -> u64 {
    let description = &def.description;
    let ports = description.ports.iter();
    let events = ports.filter(|port| port.domain == Domain::Event).count() as u64;
    NODE_BYTES + u64::from(description.caps.state_bytes) + events * EVENT_PORT_BYTES
}

impl Budget {
    pub fn new() -> Self {
        Self(MAX_PLAN_BYTES)
    }

    /// What is left when other graph buses have already been charged `spent` bytes.
    pub fn remaining(spent: u64) -> Self {
        Self(MAX_PLAN_BYTES.saturating_sub(spent))
    }

    fn admit(&mut self, flat: &FlatGraph, registry: &ModuleRegistry) -> Option<u64> {
        let defs = flat
            .nodes
            .iter()
            .filter_map(|node| registry.module(&node.kind, node.version));
        let cost: u64 = defs.map(node_bytes).sum();
        self.0 = self.0.checked_sub(cost)?;
        Some(cost)
    }
}

pub(super) fn effects(
    track: &Track,
    registry: &ModuleRegistry,
    rate: u32,
    budget: &mut Budget,
    diagnostics: &mut Vec<Diagnostic>,
) -> Effects {
    if chain::needs_chain(track, registry) {
        let built = chain::build(track, registry, rate, diagnostics);
        return Effects {
            chain: built.effects,
            graph: None,
            tail: built.tail,
            cost: 0,
        };
    }
    let flat = flatten(track, registry, diagnostics);
    if is_identity(&flat) {
        return Effects::bypass();
    }
    let Some(cost) = budget.admit(&flat, registry) else {
        let kind = DiagnosticKind::Graph(GraphDiag::TooLarge("project"));
        diagnostics.push(Diagnostic::new(Subject::Track(track.id), kind));
        return Effects::bypass();
    };
    let built = GraphPlan::build(&flat, registry, rate);
    diagnostics.extend(
        built
            .diagnostics
            .into_iter()
            .map(|diag| report(track.id, diag)),
    );
    let tail = built.plan.tail_frames();
    Effects {
        chain: Vec::new(),
        graph: Some((Box::new(built.plan), built.live)),
        tail,
        cost,
    }
}

fn is_identity(flat: &FlatGraph) -> bool {
    let [wire] = flat.wires.as_slice() else {
        return false;
    };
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
