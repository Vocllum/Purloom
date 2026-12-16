use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::FRAC_PI_2;

use purloom_core::{
    Device, DeviceId, End, PortDir, PortDomain, Project, Suite, Track, TrackId, TrackInputSource,
    TrackKind, TrackOutputDest, Wire, MAX_NESTING,
};
use purloom_devices::{Dir, Domain, ModuleDef, ModuleRegistry};

use super::pdc::{solve_dag_pdc, BypassPolicy, DagPdcEdge};
use super::{Diagnostic, DiagnosticKind, Subject};
use crate::graph::{
    reaches, FlatEnd, FlatGraph, FlatKey, FlatNode, FlatWire, GraphDiag, MAX_PLAN_NODES,
    MAX_PLAN_WIRES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};
use crate::scheduler::{DagError, DagLevels};

type FlattenedWires = (Vec<FlatWire>, Vec<usize>, BTreeMap<u64, u32>);
pub(super) type FlattenedGraph = (FlatGraph, Vec<usize>, BTreeMap<u64, u32>);

#[derive(Clone, Debug, Default)]
pub(crate) struct BypassLatency {
    #[allow(dead_code)]
    pub wire_latencies: BTreeMap<u64, u32>,
    pub chain_latency_frames: u32,
}

const SYNTHETIC: u64 = 1 << 63;
const MAX_STEPS: usize = 1 << 16;
const FX_LAYER_KIND: &str = "purloom.fx-layer";
const INSTRUMENT_LAYER_KIND: &str = "purloom.instrument-layer";
const FX_SELECTOR_KIND: &str = "purloom.fx-selector";
const NOTE_FX_KIND: &str = "purloom.note-fx";
const KEYFILTER_KIND: &str = "purloom.keyfilter";
#[allow(dead_code)]
const MACRO_KIND: &str = "purloom.macro";
const GAIN_KIND: &str = "purloom.gain";
const FOLLOWER_KIND: &str = "purloom.follower";
pub(super) const COMPRESSOR_KIND: &str = "purloom.compressor";
const NOTE_OUT_KEY: &str = "notes_out";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContainerKind {
    FxLayer,
    InstrumentLayer,
    FxSelector,
    NoteFx,
}

impl ContainerKind {
    fn from_str(kind: &str) -> Option<Self> {
        match kind {
            FX_LAYER_KIND => Some(Self::FxLayer),
            INSTRUMENT_LAYER_KIND => Some(Self::InstrumentLayer),
            FX_SELECTOR_KIND => Some(Self::FxSelector),
            NOTE_FX_KIND => Some(Self::NoteFx),
            _ => None,
        }
    }

    fn detect(device: &Device, suite: &Suite) -> Option<Self> {
        Self::from_str(device.kind.as_str()).or_else(|| {
            suite
                .origin
                .as_ref()
                .and_then(|origin| Self::from_str(origin.kind.as_str()))
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum MixerModTarget {
    Volume,
    Pan,
    Send(usize),
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct CrossDeviceModRoute {
    pub source_device: DeviceId,
    pub source_port: String,
    pub target_device: Option<DeviceId>,
    pub target_param: String,
    pub mixer_target: Option<MixerModTarget>,
    pub amount: f64,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct CompiledMixerMod {
    pub source_node: u64,
    pub source_port: String,
    pub target: MixerModTarget,
    pub amount: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)]
pub struct CrossModFlattenResult {
    pub graph: FlatGraph,
    pub mixer_mods: Vec<CompiledMixerMod>,
    pub bypass_latencies: BTreeMap<u64, u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct FlatPdcPlan {
    pub total_latency_frames: u32,
    pub node_intrinsic_latency: BTreeMap<u64, u32>,
    pub node_downstream_latency: BTreeMap<u64, u32>,
    pub wire_pdc_delay: Vec<(u64, u32)>,
    pub root_align_frames: BTreeMap<u64, u32>,
    pub exceeded: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SidechainTap {
    PreFader,
    #[default]
    PostFader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SidechainTargetKind {
    Compressor,
    Gate,
    Modulator,
    TrackBus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct SidechainTapOverride {
    pub target_track: TrackId,
    pub target_device: Option<DeviceId>,
    pub tap: SidechainTap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct CompiledSidechainRoute {
    pub source_track: TrackId,
    pub source_bus_index: usize,
    pub target_track: TrackId,
    pub target_bus_index: usize,
    pub target_device: Option<DeviceId>,
    pub target_kind: SidechainTargetKind,
    pub tap: SidechainTap,
    pub source_tap_latency_frames: u32,
    pub target_input_latency_frames: u32,
    pub sidechain_pdc_delay_frames: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct TrackPdcBreakdown {
    pub track_id: TrackId,
    pub intrinsic_latency_frames: u32,
    pub downstream_latency_frames: u32,
    pub total_path_latency_frames: u32,
    pub root_align_frames: u32,
    pub audio_input_align_frames: u32,
    pub parallel_flat_pdc_frames: u32,
    pub pre_fader_tap_latency_frames: u32,
    pub post_fader_tap_latency_frames: u32,
}

impl Default for TrackPdcBreakdown {
    fn default() -> Self {
        Self {
            track_id: TrackId(0),
            intrinsic_latency_frames: 0,
            downstream_latency_frames: 0,
            total_path_latency_frames: 0,
            root_align_frames: 0,
            audio_input_align_frames: 0,
            parallel_flat_pdc_frames: 0,
            pre_fader_tap_latency_frames: 0,
            post_fader_tap_latency_frames: 0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct CompiledSidechainPlan {
    pub dag_waves: Vec<Vec<TrackId>>,
    pub topo_order: Vec<TrackId>,
    pub sidechain_routes: Vec<CompiledSidechainRoute>,
    pub track_pdc: BTreeMap<TrackId, TrackPdcBreakdown>,
    pub total_project_latency_frames: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Point {
    Root(&'static str),
    Leaf(u64, String),
    Joint(u64, String),
}

struct Raw {
    id: u64,
    from: Point,
    to: Point,
    amount: f64,
    edited: bool,
    bypass_latency: u32,
}

#[derive(Clone, Default)]
struct Iface {
    audio_in: Vec<String>,
    audio_out: Vec<String>,
    control_out: Vec<String>,
    event_in: Vec<String>,
    event_out: Vec<String>,
    notes: bool,
    is_note_fx: bool,
}

impl Iface {
    fn of_module(def: &ModuleDef) -> Self {
        let mut iface = Self::default();
        for port in def.description.ports.iter() {
            let key = port.id.as_str().to_owned();
            match (port.domain, port.dir) {
                (Domain::Audio, Dir::In) => iface.audio_in.push(key),
                (Domain::Audio, Dir::Out) => iface.audio_out.push(key),
                (Domain::Control, Dir::Out) => iface.control_out.push(key),
                (Domain::Event, Dir::In) => {
                    iface.notes |= key == ROOT_NOTES;
                    iface.event_in.push(key);
                }
                (Domain::Event, Dir::Out) => iface.event_out.push(key),
                _ => {}
            }
        }
        iface.is_note_fx = def.description.kind == KEYFILTER_KIND
            && !iface.event_in.is_empty()
            && !iface.event_out.is_empty();
        iface
    }

    fn of_suite(suite: &Suite) -> Self {
        let mut iface = Self::default();
        for port in &suite.ports {
            let key = port.key.as_str().to_owned();
            match (port.domain, port.dir) {
                (PortDomain::Audio, PortDir::In) => iface.audio_in.push(key),
                (PortDomain::Audio, PortDir::Out) => iface.audio_out.push(key),
                (PortDomain::Control, PortDir::Out) => iface.control_out.push(key),
                (PortDomain::Event, PortDir::In) => {
                    iface.notes |= key == ROOT_NOTES;
                    iface.event_in.push(key);
                }
                (PortDomain::Event, PortDir::Out) => iface.event_out.push(key),
                _ => {}
            }
        }
        iface.is_note_fx = suite
            .origin
            .as_ref()
            .is_some_and(|origin| origin.kind.as_str() == NOTE_FX_KIND)
            && !iface.event_in.is_empty()
            && !iface.event_out.is_empty();
        iface
    }
}

struct PendingCrossWire {
    source_device: u64,
    from: Point,
    target_device: Option<u64>,
    target_param: String,
    mixer_target: Option<MixerModTarget>,
    amount: f64,
}

struct Flattener<'a> {
    registry: &'a ModuleRegistry,
    diagnostics: &'a mut Vec<Diagnostic>,
    bypass_policy: BypassPolicy,
    nodes: Vec<FlatNode>,
    wires: Vec<Raw>,
    aliases: Vec<(FlatKey, FlatKey)>,
    leaves: BTreeSet<u64>,
    device_ifaces: BTreeMap<u64, Iface>,
    pending_cross_wires: Vec<PendingCrossWire>,
    mixer_mods: Vec<CompiledMixerMod>,
    spare: u64,
    connection: Option<(DeviceId, &'a Wire)>,
    parents: Vec<DeviceId>,
}

fn suite_declared_latency(suite: &Suite, registry: &ModuleRegistry, depth: usize) -> u32 {
    if depth >= MAX_NESTING || suite.nodes.is_empty() {
        return 0;
    }
    let n = suite.nodes.len();
    let mut id_map = BTreeMap::new();
    let mut intrinsic = vec![0u32; n];
    for (idx, node) in suite.nodes.iter().enumerate() {
        id_map.insert(node.id.0, idx);
        if !node.enabled {
            intrinsic[idx] = if let Some(inner) = node.inner.as_deref() {
                suite_declared_latency(inner, registry, depth + 1)
            } else {
                registry
                    .module(node.kind.as_str(), node.module_version)
                    .map_or(0, |def| def.description.latency_samples())
            };
        } else if let Some(inner) = node.inner.as_deref() {
            intrinsic[idx] = suite_declared_latency(inner, registry, depth + 1);
        } else if let Some(def) = registry.module(node.kind.as_str(), node.module_version) {
            intrinsic[idx] = def.description.latency_samples();
        }
    }
    let root_in = n;
    let sink = n + 1;
    let mut lat_with_root = vec![0u32; n + 1];
    lat_with_root[..n].copy_from_slice(&intrinsic);
    let mut edges = Vec::new();
    for wire in &suite.wires {
        let from = match wire.from.node {
            Some(id) => match id_map.get(&id.0) {
                Some(&idx) => idx,
                None => continue,
            },
            None => root_in,
        };
        let to = match wire.to.node {
            Some(id) => match id_map.get(&id.0) {
                Some(&idx) => idx,
                None => continue,
            },
            None => sink,
        };
        if from != to {
            edges.push(DagPdcEdge {
                from,
                to,
                extra_latency: 0,
            });
        }
    }
    if edges.is_empty() {
        return intrinsic.into_iter().max().unwrap_or(0);
    }
    let mut can_be_root = vec![true; n + 1];
    can_be_root[root_in] = true;
    solve_dag_pdc(n + 1, &lat_with_root, &edges, &can_be_root).total_latency
}

impl<'a> Flattener<'a> {
    fn report(&mut self, device: &Device, kind: DiagnosticKind) {
        let subject = Subject::Device(device.id);
        self.diagnostics.push(Diagnostic::new(subject, kind));
    }

    fn point(&self, node: u64, key: &str) -> Point {
        if self.leaves.contains(&node) {
            Point::Leaf(node, key.to_owned())
        } else {
            Point::Joint(node, key.to_owned())
        }
    }

    fn link(&mut self, from: Point, to: Point) {
        self.link_with_latency(from, to, 0);
    }

    fn link_with_latency(&mut self, from: Point, to: Point, bypass_latency: u32) {
        let id = SYNTHETIC + self.spare;
        self.spare += 1;
        self.wires.push(Raw {
            id,
            from,
            to,
            amount: 1.0,
            edited: false,
            bypass_latency,
        });
    }

    fn bypass(&mut self, node: u64, iface: &Iface, latency: u32) {
        let bypass_latency = if self.bypass_policy == BypassPolicy::LatencyPreservingBypass {
            latency
        } else {
            0
        };
        if let ([from], [to]) = (iface.audio_in.as_slice(), iface.audio_out.as_slice()) {
            self.link_with_latency(
                Point::Joint(node, from.clone()),
                Point::Joint(node, to.clone()),
                bypass_latency,
            );
        }
    }

    fn device(&mut self, device: &Device, level: usize) -> Option<Iface> {
        let Some(inner) = device.inner.as_deref() else {
            return self.leaf(device);
        };
        let mut iface = Iface::of_suite(inner);
        if device.kind.as_str() == NOTE_FX_KIND
            && !iface.event_in.is_empty()
            && !iface.event_out.is_empty()
        {
            iface.is_note_fx = true;
        }
        if !device.enabled && !self.parents.contains(&device.id) {
            let lat = if self.bypass_policy == BypassPolicy::LatencyPreservingBypass {
                suite_declared_latency(inner, self.registry, level)
            } else {
                0
            };
            self.bypass(device.id.0, &iface, lat);
            return None;
        }
        if level >= MAX_NESTING {
            self.report(device, DiagnosticKind::TooDeep);
            self.bypass(device.id.0, &iface, 0);
            return None;
        }
        self.expand(device, inner, level + 1);
        Some(iface)
    }

    fn leaf(&mut self, device: &Device) -> Option<Iface> {
        let registry: &'a ModuleRegistry = self.registry;
        let def = registry.module(device.kind.as_str(), device.module_version);
        if !device.enabled {
            if let Some(def) = def {
                self.bypass(
                    device.id.0,
                    &Iface::of_module(def),
                    def.description.latency_samples(),
                );
            }
            return None;
        }
        let Some(def) = def else {
            self.report(device, DiagnosticKind::UnknownModule);
            return None;
        };
        if !self.leaves.insert(device.id.0) {
            return None;
        }
        let mut params = Vec::new();
        for (key, value) in &device.params {
            if def.description.params.get(key.as_str()).is_none() {
                let kind = DiagnosticKind::UnknownParam(key.as_str().to_owned());
                self.report(device, kind);
            } else if value.is_finite() {
                params.push((key.as_str().to_owned(), value.clamp(0.0, 1.0)));
            }
        }
        for key in device.assets.keys() {
            if !def.description.asset_slots.contains(&key.as_str()) {
                let kind = DiagnosticKind::UnknownAssetSlot(key.as_str().to_owned());
                self.report(device, kind);
            }
        }
        self.nodes.push(FlatNode {
            id: device.id.0,
            kind: device.kind.as_str().to_owned(),
            version: device.module_version,
            params,
        });
        Some(Iface::of_module(def))
    }

    fn disabled_bypass_iface(&self, device: &Device) -> Option<Iface> {
        if device.enabled || self.bypass_policy != BypassPolicy::LatencyPreservingBypass {
            return None;
        }
        let (iface, lat) = if let Some(inner) = device.inner.as_deref() {
            (
                Iface::of_suite(inner),
                suite_declared_latency(inner, self.registry, 0),
            )
        } else {
            let def = self
                .registry
                .module(device.kind.as_str(), device.module_version)?;
            (Iface::of_module(def), def.description.latency_samples())
        };
        if lat > 0 && iface.audio_in.len() == 1 && iface.audio_out.len() == 1 {
            Some(iface)
        } else {
            None
        }
    }

    fn chain(&mut self, track: &Track, cross_mods: &[CrossDeviceModRoute]) {
        let mut signals = vec![Point::Root(ROOT_AUDIO_IN)];
        let mut note_signals = vec![Point::Root(ROOT_NOTES)];
        let track_device_ids: BTreeSet<u64> = track.devices.iter().map(|d| d.id.0).collect();

        for device in &track.devices {
            let iface = match self.device(device, 0) {
                Some(iface) => iface,
                None => {
                    if let Some(bypass_iface) = self.disabled_bypass_iface(device) {
                        let id = device.id.0;
                        let to = Point::Joint(id, bypass_iface.audio_in[0].clone());
                        for from in signals {
                            self.link(from, to.clone());
                        }
                        signals = vec![Point::Joint(id, bypass_iface.audio_out[0].clone())];
                    }
                    continue;
                }
            };
            let id = device.id.0;
            self.device_ifaces.insert(id, iface.clone());

            if let Some(input) = iface.audio_in.first() {
                let to = self.point(id, input);
                for from in signals.clone() {
                    self.link(from, to.clone());
                }
                if let Some(output) = iface.audio_out.first() {
                    signals = vec![self.point(id, output)];
                }
            } else if let Some(output) = iface.audio_out.first() {
                signals.push(self.point(id, output));
            }

            if iface.is_note_fx {
                if let (Some(note_in), Some(note_out)) =
                    (iface.event_in.first(), iface.event_out.first())
                {
                    let to = self.point(id, note_in);
                    for from in note_signals.clone() {
                        self.link(from, to.clone());
                    }
                    note_signals = vec![self.point(id, note_out)];
                }
            } else if iface.notes {
                let to = self.point(id, ROOT_NOTES);
                for from in note_signals.clone() {
                    self.link(from, to.clone());
                }
            }

            // Collect implicit sibling wires written inside top-level suite devices targeting sibling device IDs.
            if let Some(inner) = device.inner.as_deref() {
                for wire in &inner.wires {
                    if let (Some(target_node), Some(from_node)) = (wire.to.node, wire.from.node) {
                        if !inner.nodes.iter().any(|n| n.id == target_node)
                            && track_device_ids.contains(&target_node.0)
                            && target_node != device.id
                        {
                            let from_point = if inner.nodes.iter().any(|n| n.id == from_node) {
                                self.point(from_node.0, wire.from.key.as_str())
                            } else {
                                self.point(id, wire.from.key.as_str())
                            };
                            self.pending_cross_wires.push(PendingCrossWire {
                                source_device: id,
                                from: from_point,
                                target_device: Some(target_node.0),
                                target_param: wire.to.key.as_str().to_owned(),
                                mixer_target: None,
                                amount: wire.amount,
                            });
                        }
                    }
                }
            }

            // Collect declarative cross-device / mixer modulation from Control Out port keys (`mod.<dev>.<key>` / `mod.track.<target>`).
            for port_key in &iface.control_out {
                if let Some(parsed) = parse_mod_port_target(port_key) {
                    let from = self.point(id, port_key);
                    match parsed {
                        ParsedModTarget::Device {
                            target_device,
                            param_key,
                        } => {
                            if track_device_ids.contains(&target_device) {
                                self.pending_cross_wires.push(PendingCrossWire {
                                    source_device: id,
                                    from,
                                    target_device: Some(target_device),
                                    target_param: param_key,
                                    mixer_target: None,
                                    amount: 1.0,
                                });
                            }
                        }
                        ParsedModTarget::Mixer(mixer_target) => {
                            self.pending_cross_wires.push(PendingCrossWire {
                                source_device: id,
                                from,
                                target_device: None,
                                target_param: port_key.clone(),
                                mixer_target: Some(mixer_target),
                                amount: 1.0,
                            });
                        }
                    }
                }
            }
        }

        for from in signals {
            self.link(from, Point::Root(ROOT_AUDIO_OUT));
        }

        // Add explicit cross-device / track-mixer modulation routes supplied by caller.
        for route in cross_mods {
            if let Some(src_iface) = self.device_ifaces.get(&route.source_device.0) {
                let port = if route.source_port.is_empty() {
                    src_iface
                        .control_out
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "out".to_owned())
                } else {
                    route.source_port.clone()
                };
                let from = self.point(route.source_device.0, &port);
                self.pending_cross_wires.push(PendingCrossWire {
                    source_device: route.source_device.0,
                    from,
                    target_device: route.target_device.map(|d| d.0),
                    target_param: route.target_param.clone(),
                    mixer_target: route.mixer_target.clone(),
                    amount: route.amount,
                });
            }
        }
    }

    fn resolve_cross_mods(&mut self, track: &Track) -> Result<(), GraphDiag> {
        let pending = std::mem::take(&mut self.pending_cross_wires);
        for cross in pending {
            if !cross.amount.is_finite() {
                continue;
            }
            if let Some(mixer_target) = cross.mixer_target {
                let (source_node, source_port) =
                    self.resolve_source_leaf(&cross.from, cross.source_device);
                self.mixer_mods.push(CompiledMixerMod {
                    source_node,
                    source_port,
                    target: mixer_target,
                    amount: cross.amount as f32,
                });
                continue;
            }
            let Some(target_dev_id) = cross.target_device else {
                continue;
            };
            let Some(target_device) = track.devices.iter().find(|d| d.id.0 == target_dev_id) else {
                continue;
            };
            if !target_device.enabled {
                continue;
            }
            let to = match target_device.inner.as_deref() {
                None => {
                    if !self.leaves.contains(&target_dev_id) {
                        continue;
                    }
                    Point::Leaf(target_dev_id, cross.target_param.clone())
                }
                Some(inner) => {
                    if let Some(flat_key) =
                        self.resolve_device_param(target_device.id.0, inner, &cross.target_param)
                    {
                        Point::Leaf(flat_key.node, flat_key.key)
                    } else {
                        Point::Joint(target_dev_id, cross.target_param.clone())
                    }
                }
            };
            if self.would_create_cross_cycle(&cross.from, &to) {
                return Err(GraphDiag::Cycle(vec![cross.source_device, target_dev_id]));
            }
            let id = SYNTHETIC + self.spare;
            self.spare += 1;
            self.wires.push(Raw {
                id,
                from: cross.from,
                to,
                amount: cross.amount,
                edited: false,
                bypass_latency: 0,
            });
        }
        Ok(())
    }

    fn resolve_source_leaf(&self, from: &Point, fallback_device: u64) -> (u64, String) {
        match from {
            Point::Leaf(node, key) => (*node, key.clone()),
            Point::Joint(..) => {
                // Walk backward through `self.wires` to locate an originating leaf output.
                let mut cursor = from.clone();
                for _ in 0..MAX_NESTING {
                    if let Some(wire) = self.wires.iter().find(|w| w.to == cursor) {
                        match &wire.from {
                            Point::Leaf(node, key) => return (*node, key.clone()),
                            Point::Joint(..) => cursor = wire.from.clone(),
                            Point::Root(_) => break,
                        }
                    } else {
                        break;
                    }
                }
                match from {
                    Point::Joint(node, key) => (*node, key.clone()),
                    _ => (fallback_device, "out".to_owned()),
                }
            }
            Point::Root(key) => (fallback_device, (*key).to_owned()),
        }
    }

    fn resolve_device_param(&self, owner: u64, suite: &Suite, key: &str) -> Option<FlatKey> {
        if let Some(exposed) = suite.exposed.iter().find(|e| e.key.as_str() == key) {
            return self.resolve(suite, exposed.node.0, exposed.target.as_str(), MAX_NESTING);
        }
        // Fallback: check existing `aliases` populated when `owner` was expanded.
        self.aliases
            .iter()
            .find(|(fk, _)| fk.node == owner && fk.key == key)
            .map(|(_, target)| target.clone())
    }

    fn would_create_cross_cycle(&self, from: &Point, to: &Point) -> bool {
        if from == to {
            return true;
        }
        if let (Point::Leaf(f, _), Point::Leaf(t, _)) = (from, to) {
            if f == t {
                return true;
            }
        }
        // Check if `from` is already reachable from `to` following directed wires + intra-leaf propagation.
        let mut out_wires: BTreeMap<&Point, Vec<&Point>> = BTreeMap::new();
        let mut leaf_outputs: BTreeMap<u64, Vec<&Point>> = BTreeMap::new();
        for raw in &self.wires {
            out_wires.entry(&raw.from).or_default().push(&raw.to);
            if let Point::Leaf(id, _) = &raw.from {
                leaf_outputs.entry(*id).or_default().push(&raw.from);
            }
        }
        let from_leaf = match from {
            Point::Leaf(id, _) => Some(*id),
            _ => None,
        };
        reaches(to, from, |at, next| {
            if let Some(targets) = out_wires.get(at) {
                next.extend(targets.iter().copied());
            }
            if let Point::Leaf(id, _) = at {
                if from_leaf == Some(*id) {
                    next.push(from);
                }
                if let Some(outs) = leaf_outputs.get(id) {
                    for &out_pt in outs {
                        if let Some(targets) = out_wires.get(out_pt) {
                            next.extend(targets.iter().copied());
                        }
                    }
                }
            }
        })
    }

    fn expand(&mut self, device: &Device, suite: &Suite, level: usize) {
        let owner = device.id.0;
        match ContainerKind::detect(device, suite) {
            Some(ContainerKind::FxLayer) => self.expand_fx_layer(device, owner, suite, level),
            Some(ContainerKind::InstrumentLayer) => {
                self.expand_instrument_layer(owner, suite, level)
            }
            Some(ContainerKind::FxSelector) => self.expand_fx_selector(device, owner, suite, level),
            Some(ContainerKind::NoteFx) => self.expand_note_fx(owner, suite, level),
            None => self.expand_generic(owner, suite, level),
        }
    }

    fn expand_generic(&mut self, owner: u64, suite: &Suite, level: usize) {
        let mut present = BTreeSet::new();
        for node in &suite.nodes {
            present.insert(node.id.0);
            self.device(node, level);
        }
        let added = self
            .connection
            .filter(|(id, _)| id.0 == owner)
            .map(|(_, wire)| wire);
        for wire in suite.wires.iter().chain(added) {
            let from = self.end(owner, &present, &wire.from);
            let to = self.end(owner, &present, &wire.to);
            if let (Some(from), Some(to)) = (from, to) {
                self.wires.push(Raw {
                    id: wire.id.0,
                    from,
                    to,
                    amount: wire.amount,
                    edited: added.is_some_and(|new| std::ptr::eq(new, wire)),
                    bypass_latency: 0,
                });
            }
        }
        self.emit_exposed_aliases(owner, suite);
    }

    fn emit_exposed_aliases(&mut self, owner: u64, suite: &Suite) {
        for exposed in &suite.exposed {
            let target = exposed.target.as_str();
            if let Some(leaf) = self.resolve(suite, exposed.node.0, target, MAX_NESTING) {
                let key = exposed.key.as_str().to_owned();
                self.aliases.push((FlatKey { node: owner, key }, leaf));
            }
        }
    }

    fn container_param_value(&self, device: &Device, suite: &Suite, keys: &[&str]) -> Option<f64> {
        for &key in keys {
            if let Some((_, &val)) = device.params.iter().find(|(k, _)| k.as_str() == key) {
                if val.is_finite() {
                    return Some(val.clamp(0.0, 1.0));
                }
            }
        }
        for exposed in &suite.exposed {
            if keys.contains(&exposed.key.as_str()) {
                if let Some(child) = suite.nodes.iter().find(|n| n.id == exposed.node) {
                    if let Some((_, &val)) = child
                        .params
                        .iter()
                        .find(|(k, _)| k.as_str() == exposed.target.as_str())
                    {
                        if val.is_finite() {
                            return Some(val.clamp(0.0, 1.0));
                        }
                    }
                }
            }
        }
        None
    }

    fn child_audio_iface(&self, node: &Device) -> Iface {
        if let Some(inner) = node.inner.as_deref() {
            Iface::of_suite(inner)
        } else if let Some(def) = self
            .registry
            .module(node.kind.as_str(), node.module_version)
        {
            Iface::of_module(def)
        } else {
            Iface::default()
        }
    }

    fn child_declared_latency(&self, node: &Device, level: usize) -> u32 {
        if let Some(inner) = node.inner.as_deref() {
            suite_declared_latency(inner, self.registry, level)
        } else {
            self.registry
                .module(node.kind.as_str(), node.module_version)
                .map_or(0, |def| def.description.latency_samples())
        }
    }

    fn expand_fx_layer(&mut self, device: &Device, owner: u64, suite: &Suite, level: usize) {
        let mix_opt = self.container_param_value(device, suite, &["mix", "wet_mix"]);
        let mut present = BTreeSet::new();
        let mut audio_nodes: Vec<(u64, Iface)> = Vec::new();
        let mut enabled_any = false;
        for node in &suite.nodes {
            present.insert(node.id.0);
            let child_iface = self.device(node, level);
            if let Some(iface) = child_iface {
                if !iface.audio_out.is_empty() {
                    enabled_any = true;
                    audio_nodes.push((node.id.0, iface));
                }
            }
        }

        // Identify explicit parallel dry-gain leg (`purloom.gain` leaf wired directly audio_in -> node -> audio_out).
        let dry_gain_nodes: BTreeSet<u64> = suite
            .nodes
            .iter()
            .filter(|n| n.inner.is_none() && n.kind.as_str() == GAIN_KIND)
            .map(|n| n.id.0)
            .filter(|id| {
                let has_in = suite
                    .wires
                    .iter()
                    .any(|w| w.from.node.is_none() && w.to.node.map(|n| n.0) == Some(*id));
                let has_out = suite
                    .wires
                    .iter()
                    .any(|w| w.from.node.map(|n| n.0) == Some(*id) && w.to.node.is_none());
                has_in && has_out
            })
            .collect();

        let added = self
            .connection
            .filter(|(id, _)| id.0 == owner)
            .map(|(_, wire)| wire);

        let mut emitted_audio_out = false;
        if suite.wires.is_empty() && added.is_none() {
            // Auto-synthesize parallel split/sum across all enabled audio child chains.
            for (child_id, child_iface) in &audio_nodes {
                if let (Some(in_key), Some(out_key)) =
                    (child_iface.audio_in.first(), child_iface.audio_out.first())
                {
                    self.link(
                        Point::Joint(owner, ROOT_AUDIO_IN.to_owned()),
                        self.point(*child_id, in_key),
                    );
                    let amount = mix_opt.unwrap_or(1.0);
                    let wire_id = SYNTHETIC + self.spare;
                    self.spare += 1;
                    self.wires.push(Raw {
                        id: wire_id,
                        from: self.point(*child_id, out_key),
                        to: Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
                        amount,
                        edited: false,
                        bypass_latency: 0,
                    });
                    emitted_audio_out = true;
                }
            }
            if let Some(mix) = mix_opt {
                let dry = (1.0 - mix).clamp(0.0, 1.0);
                if dry > 1e-6 {
                    let wire_id = SYNTHETIC + self.spare;
                    self.spare += 1;
                    self.wires.push(Raw {
                        id: wire_id,
                        from: Point::Joint(owner, ROOT_AUDIO_IN.to_owned()),
                        to: Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
                        amount: dry,
                        edited: false,
                        bypass_latency: 0,
                    });
                    emitted_audio_out = true;
                }
            }
        } else {
            for wire in suite.wires.iter().chain(added) {
                let from = self.end(owner, &present, &wire.from);
                let to = self.end(owner, &present, &wire.to);
                if let (Some(from), Some(to)) = (from, to) {
                    let mut amount = wire.amount;
                    let is_audio_out =
                        wire.to.node.is_none() && wire.to.key.as_str() == ROOT_AUDIO_OUT;
                    if is_audio_out {
                        if let Some(mix) = mix_opt {
                            let wet = mix.clamp(0.0, 1.0);
                            let dry = (1.0 - wet).clamp(0.0, 1.0);
                            if wire
                                .from
                                .node
                                .is_some_and(|n| dry_gain_nodes.contains(&n.0))
                            {
                                amount *= dry;
                            } else if wire.from.node.is_some() {
                                amount *= wet;
                            }
                        }
                        if self.is_wire_source_active(&wire.from, &audio_nodes) {
                            emitted_audio_out = true;
                        }
                    }
                    self.wires.push(Raw {
                        id: wire.id.0,
                        from,
                        to,
                        amount,
                        edited: added.is_some_and(|new| std::ptr::eq(new, wire)),
                        bypass_latency: 0,
                    });
                }
            }
            if let Some(mix) = mix_opt {
                let dry = (1.0 - mix).clamp(0.0, 1.0);
                if dry_gain_nodes.is_empty() && dry > 1e-6 {
                    let wire_id = SYNTHETIC + self.spare;
                    self.spare += 1;
                    self.wires.push(Raw {
                        id: wire_id,
                        from: Point::Joint(owner, ROOT_AUDIO_IN.to_owned()),
                        to: Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
                        amount: dry,
                        edited: false,
                        bypass_latency: 0,
                    });
                    emitted_audio_out = true;
                }
            }
        }

        if !enabled_any || !emitted_audio_out {
            self.link(
                Point::Joint(owner, ROOT_AUDIO_IN.to_owned()),
                Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
            );
        }
        self.emit_exposed_aliases(owner, suite);
    }

    fn is_wire_source_active(&self, end: &End, active_nodes: &[(u64, Iface)]) -> bool {
        match end.node {
            None => true,
            Some(id) => active_nodes.iter().any(|(node_id, _)| *node_id == id.0),
        }
    }

    fn expand_instrument_layer(&mut self, owner: u64, suite: &Suite, level: usize) {
        let mut present = BTreeSet::new();
        let mut active_instruments = Vec::new();
        for node in &suite.nodes {
            present.insert(node.id.0);
            if let Some(iface) = self.device(node, level) {
                if !iface.audio_out.is_empty() && !iface.event_in.is_empty() {
                    active_instruments.push((node, iface));
                }
            }
        }
        let added = self
            .connection
            .filter(|(id, _)| id.0 == owner)
            .map(|(_, wire)| wire);
        for wire in suite.wires.iter().chain(added) {
            let from = self.end(owner, &present, &wire.from);
            let to = self.end(owner, &present, &wire.to);
            if let (Some(from), Some(to)) = (from, to) {
                self.wires.push(Raw {
                    id: wire.id.0,
                    from,
                    to,
                    amount: wire.amount,
                    edited: added.is_some_and(|new| std::ptr::eq(new, wire)),
                    bypass_latency: 0,
                });
            }
        }
        for (node, child_iface) in active_instruments {
            let child = Some(node.id);
            let has_event_in = suite.wires.iter().chain(added).any(|w| {
                w.to.node == child
                    && child_iface
                        .event_in
                        .iter()
                        .any(|key| key == w.to.key.as_str())
            });
            if !has_event_in {
                if let Some(ev_key) = child_iface
                    .event_in
                    .iter()
                    .find(|k| k.as_str() == ROOT_NOTES)
                    .or_else(|| child_iface.event_in.first())
                {
                    self.link(
                        Point::Joint(owner, ROOT_NOTES.to_owned()),
                        self.point(node.id.0, ev_key),
                    );
                }
            }
            if node.kind.as_str() == "purloom.note" {
                continue;
            }
            let has_audio_out = suite.wires.iter().chain(added).any(|w| {
                w.from.node == child
                    && child_iface
                        .audio_out
                        .iter()
                        .any(|key| key == w.from.key.as_str())
            });
            if !has_audio_out {
                if let Some(out_key) = child_iface.audio_out.first() {
                    self.link(
                        self.point(node.id.0, out_key),
                        Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
                    );
                }
            }
        }
        self.emit_exposed_aliases(owner, suite);
    }

    fn expand_fx_selector(&mut self, device: &Device, owner: u64, suite: &Suite, level: usize) {
        let mut chain_indices = Vec::new();
        let mut control_indices = Vec::new();
        for (idx, node) in suite.nodes.iter().enumerate() {
            let iface = self.child_audio_iface(node);
            if !iface.audio_out.is_empty() {
                chain_indices.push(idx);
            } else {
                control_indices.push(idx);
            }
        }

        let pos = self
            .container_param_value(
                device,
                suite,
                &["index", "selector", "active_chain", "chain"],
            )
            .unwrap_or(0.0);
        let chain_count = chain_indices.len();
        let weights = selector_weights_for_count(chain_count, pos);

        let mut active_weights: BTreeMap<u64, f64> = BTreeMap::new();
        let mut active_max_lat = 0u32;
        let mut unselected_max_lat = 0u32;
        for (&node_idx, &w) in chain_indices.iter().zip(&weights) {
            let node = &suite.nodes[node_idx];
            let node_lat = self.child_declared_latency(node, level);
            if w > 0.0 {
                active_weights.insert(node.id.0, w);
                if node.enabled {
                    active_max_lat = active_max_lat.max(node_lat);
                }
            } else if node.enabled {
                unselected_max_lat = unselected_max_lat.max(node_lat);
            }
        }
        let extra_bypass_lat = if self.bypass_policy == BypassPolicy::LatencyPreservingBypass {
            unselected_max_lat.saturating_sub(active_max_lat)
        } else {
            0
        };

        let mut present = BTreeSet::new();
        for &idx in &control_indices {
            let node = &suite.nodes[idx];
            present.insert(node.id.0);
            self.device(node, level);
        }
        let mut active_ifaces: Vec<(u64, Iface, f64)> = Vec::new();
        for (&node_idx, &w) in chain_indices.iter().zip(&weights) {
            if w <= 0.0 {
                continue;
            }
            let node = &suite.nodes[node_idx];
            present.insert(node.id.0);
            if let Some(iface) = self.device(node, level) {
                active_ifaces.push((node.id.0, iface, w));
            }
        }

        let added = self
            .connection
            .filter(|(id, _)| id.0 == owner)
            .map(|(_, wire)| wire);
        let mut emitted_out = false;
        if suite.wires.is_empty() && added.is_none() {
            for (child_id, iface, w) in &active_ifaces {
                if let (Some(in_key), Some(out_key)) =
                    (iface.audio_in.first(), iface.audio_out.first())
                {
                    self.link(
                        Point::Joint(owner, ROOT_AUDIO_IN.to_owned()),
                        self.point(*child_id, in_key),
                    );
                    let wire_id = SYNTHETIC + self.spare;
                    self.spare += 1;
                    self.wires.push(Raw {
                        id: wire_id,
                        from: self.point(*child_id, out_key),
                        to: Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
                        amount: *w,
                        edited: false,
                        bypass_latency: extra_bypass_lat,
                    });
                    emitted_out = true;
                }
            }
        } else {
            for wire in suite.wires.iter().chain(added) {
                let from = self.end(owner, &present, &wire.from);
                let to = self.end(owner, &present, &wire.to);
                if let (Some(from), Some(to)) = (from, to) {
                    let mut amount = wire.amount;
                    let mut bypass_lat = 0u32;
                    if wire.to.node.is_none() && wire.to.key.as_str() == ROOT_AUDIO_OUT {
                        if let Some(src_node) = wire.from.node {
                            if let Some(&w) = active_weights.get(&src_node.0) {
                                amount *= w;
                                bypass_lat = extra_bypass_lat;
                                if active_ifaces.iter().any(|(id, _, _)| *id == src_node.0) {
                                    emitted_out = true;
                                }
                            } else {
                                continue;
                            }
                        }
                    }
                    self.wires.push(Raw {
                        id: wire.id.0,
                        from,
                        to,
                        amount,
                        edited: added.is_some_and(|new| std::ptr::eq(new, wire)),
                        bypass_latency: bypass_lat,
                    });
                }
            }
        }

        if active_ifaces.is_empty() || !emitted_out {
            self.link_with_latency(
                Point::Joint(owner, ROOT_AUDIO_IN.to_owned()),
                Point::Joint(owner, ROOT_AUDIO_OUT.to_owned()),
                if self.bypass_policy == BypassPolicy::LatencyPreservingBypass {
                    unselected_max_lat.max(active_max_lat)
                } else {
                    0
                },
            );
        }
        self.emit_exposed_aliases(owner, suite);
    }

    fn expand_note_fx(&mut self, owner: u64, suite: &Suite, level: usize) {
        let mut present = BTreeSet::new();
        let mut note_children: Vec<(u64, String, String)> = Vec::new();
        for node in &suite.nodes {
            present.insert(node.id.0);
            if let Some(mut iface) = self.device(node, level) {
                if node.kind.as_str() == NOTE_FX_KIND
                    && !iface.event_in.is_empty()
                    && !iface.event_out.is_empty()
                {
                    iface.is_note_fx = true;
                }
                if !iface.event_in.is_empty() && !iface.event_out.is_empty() {
                    note_children.push((
                        node.id.0,
                        iface.event_in[0].clone(),
                        iface.event_out[0].clone(),
                    ));
                }
            }
        }

        let added = self
            .connection
            .filter(|(id, _)| id.0 == owner)
            .map(|(_, wire)| wire);
        if suite.wires.is_empty() && added.is_none() {
            let mut cur = Point::Joint(owner, ROOT_NOTES.to_owned());
            for (child_id, ev_in, ev_out) in &note_children {
                let to = self.point(*child_id, ev_in);
                self.link(cur, to);
                cur = self.point(*child_id, ev_out);
            }
            self.link(cur, Point::Joint(owner, NOTE_OUT_KEY.to_owned()));
        } else {
            for wire in suite.wires.iter().chain(added) {
                let from = self.end(owner, &present, &wire.from);
                let to = self.end(owner, &present, &wire.to);
                if let (Some(from), Some(to)) = (from, to) {
                    self.wires.push(Raw {
                        id: wire.id.0,
                        from,
                        to,
                        amount: wire.amount,
                        edited: added.is_some_and(|new| std::ptr::eq(new, wire)),
                        bypass_latency: 0,
                    });
                }
            }
        }
        self.emit_exposed_aliases(owner, suite);
    }

    fn end(&self, owner: u64, present: &BTreeSet<u64>, end: &End) -> Option<Point> {
        match end.node {
            None => Some(Point::Joint(owner, end.key.as_str().to_owned())),
            Some(node) => present
                .contains(&node.0)
                .then(|| self.point(node.0, end.key.as_str())),
        }
    }

    fn resolve(&self, suite: &Suite, node: u64, key: &str, left: usize) -> Option<FlatKey> {
        let child = suite.nodes.iter().find(|child| child.id.0 == node)?;
        match child.inner.as_deref() {
            None => self.leaves.contains(&node).then(|| FlatKey {
                node,
                key: key.to_owned(),
            }),
            Some(inner) => {
                let exposed = (inner.exposed.iter()).find(|exposed| exposed.key.as_str() == key)?;
                let target = exposed.target.as_str();
                self.resolve(inner, exposed.node.0, target, left.checked_sub(1)?)
            }
        }
    }
}

enum ParsedModTarget {
    Device {
        target_device: u64,
        param_key: String,
    },
    Mixer(MixerModTarget),
}

fn parse_mod_port_target(key: &str) -> Option<ParsedModTarget> {
    let rest = key.strip_prefix("mod.")?;
    if let Some(track_rest) = rest.strip_prefix("track.") {
        return match track_rest {
            "volume" | "gain" => Some(ParsedModTarget::Mixer(MixerModTarget::Volume)),
            "pan" => Some(ParsedModTarget::Mixer(MixerModTarget::Pan)),
            other => other
                .strip_prefix("send.")
                .and_then(|idx| idx.parse::<usize>().ok())
                .map(|idx| ParsedModTarget::Mixer(MixerModTarget::Send(idx))),
        };
    }
    let (dev_str, param_key) = rest.split_once('.')?;
    let target_device = dev_str.parse::<u64>().ok()?;
    if param_key.is_empty() {
        return None;
    }
    Some(ParsedModTarget::Device {
        target_device,
        param_key: param_key.to_owned(),
    })
}

fn selector_weights_for_count(count: usize, pos: f64) -> Vec<f64> {
    let mut weights = vec![0.0; count];
    if count == 0 {
        return weights;
    }
    if count == 1 {
        weights[0] = 1.0;
        return weights;
    }
    let f = pos.clamp(0.0, 1.0) * (count - 1) as f64;
    let lo = (f.floor() as usize).min(count - 1);
    let hi = (lo + 1).min(count - 1);
    let frac = (f - lo as f64).clamp(0.0, 1.0);
    if lo == hi || frac <= 1e-4 {
        weights[lo] = 1.0;
    } else if frac >= 1.0 - 1e-4 {
        weights[hi] = 1.0;
    } else {
        let theta = frac * FRAC_PI_2;
        weights[lo] = theta.cos();
        weights[hi] = theta.sin();
    }
    weights
}

struct Frame<'w> {
    at: &'w Point,
    amount: f64,
    next: usize,
    edited: bool,
    bypass_latency: u32,
}

struct Walk<'w> {
    wires: &'w [Raw],
    out_of: BTreeMap<&'w Point, Vec<usize>>,
    trail: BTreeSet<&'w Point>,
    stack: Vec<Frame<'w>>,
    flat: Vec<FlatWire>,
    edited: Vec<usize>,
    bypass_latencies: BTreeMap<u64, u32>,
    steps: usize,
}

impl<'w> Walk<'w> {
    fn new(wires: &'w [Raw]) -> Self {
        let mut out_of: BTreeMap<&Point, Vec<usize>> = BTreeMap::new();
        for (index, raw) in wires.iter().enumerate() {
            if matches!(raw.from, Point::Joint(..)) {
                out_of.entry(&raw.from).or_default().push(index);
            }
        }
        Self {
            wires,
            out_of,
            trail: BTreeSet::new(),
            stack: Vec::new(),
            flat: Vec::new(),
            edited: Vec::new(),
            bypass_latencies: BTreeMap::new(),
            steps: 0,
        }
    }

    fn run(mut self) -> Result<FlattenedWires, GraphDiag> {
        if let Some(wire) = self.wires.iter().find(|wire| wire.edited) {
            if let (Point::Joint(from, _), Point::Joint(to, _)) = (&wire.from, &wire.to) {
                if reaches(&wire.to, &wire.from, |at, next| {
                    next.extend(
                        self.out_of
                            .get(at)
                            .into_iter()
                            .flatten()
                            .filter_map(|&index| {
                                let point = &self.wires[index].to;
                                matches!(point, Point::Joint(..)).then_some(point)
                            }),
                    );
                }) {
                    return Err(GraphDiag::Cycle(vec![*from, *to]));
                }
            }
        }
        let wires = self.wires;
        for raw in wires
            .iter()
            .filter(|raw| !matches!(raw.from, Point::Joint(..)))
        {
            self.follow(&raw.from, raw)
                .ok_or(GraphDiag::TooLarge("wires"))?;
        }
        Ok((self.flat, self.edited, self.bypass_latencies))
    }

    fn follow(&mut self, source: &'w Point, first: &'w Raw) -> Option<()> {
        let wires = self.wires;
        let mut hop = Some((first, first.amount, false, first.bypass_latency));
        loop {
            if let Some((wire, amount, edited, bypass_latency)) = hop.take() {
                self.steps += 1;
                if self.steps > MAX_STEPS {
                    return None;
                }
                let at = &wire.to;
                let edited = edited || wire.edited;
                if !matches!(at, Point::Joint(..)) {
                    if self.flat.len() >= MAX_PLAN_WIRES {
                        return None;
                    }
                    if edited {
                        self.edited.push(self.flat.len());
                    }
                    if bypass_latency > 0 {
                        self.bypass_latencies
                            .entry(wire.id)
                            .and_modify(|prev| *prev = (*prev).max(bypass_latency))
                            .or_insert(bypass_latency);
                    }
                    self.flat.push(FlatWire {
                        id: wire.id,
                        from: end_of(source),
                        to: end_of(at),
                        amount: amount as f32,
                    });
                } else if self.trail.insert(at) {
                    self.stack.push(Frame {
                        at,
                        amount,
                        next: 0,
                        edited,
                        bypass_latency,
                    });
                }
            }
            let Some(frame) = self.stack.last_mut() else {
                return Some(());
            };
            let outgoing = self.out_of.get(frame.at);
            match outgoing.and_then(|indices| indices.get(frame.next)) {
                Some(&index) => {
                    frame.next += 1;
                    let wire = &wires[index];
                    hop = Some((
                        wire,
                        frame.amount * wire.amount,
                        frame.edited,
                        frame.bypass_latency.saturating_add(wire.bypass_latency),
                    ));
                }
                None => {
                    self.trail.remove(frame.at);
                    self.stack.pop();
                }
            }
        }
    }
}

fn end_of(point: &Point) -> FlatEnd {
    match point {
        Point::Root(key) => FlatEnd {
            node: None,
            key: (*key).to_owned(),
        },
        Point::Leaf(node, key) | Point::Joint(node, key) => FlatEnd {
            node: Some(*node),
            key: key.clone(),
        },
    }
}

fn pass_through() -> FlatGraph {
    let wire = FlatWire {
        id: SYNTHETIC,
        from: end_of(&Point::Root(ROOT_AUDIO_IN)),
        to: end_of(&Point::Root(ROOT_AUDIO_OUT)),
        amount: 1.0,
    };
    FlatGraph {
        nodes: Vec::new(),
        wires: vec![wire],
        aliases: Vec::new(),
    }
}

pub fn flatten(
    track: &Track,
    registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> FlatGraph {
    flatten_with_policy(
        track,
        registry,
        diagnostics,
        BypassPolicy::LatencyPreservingBypass,
    )
    .0
}

pub(super) fn flatten_with_policy(
    track: &Track,
    registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
    bypass_policy: BypassPolicy,
) -> (FlatGraph, BTreeMap<u64, u32>) {
    match flatten_with(track, registry, diagnostics, None, bypass_policy) {
        Ok((flat, _, bypass_latencies)) => (flat, bypass_latencies),
        Err(diag) => {
            diagnostics.push(Diagnostic::new(
                Subject::Track(track.id),
                DiagnosticKind::Graph(diag),
            ));
            (pass_through(), BTreeMap::new())
        }
    }
}

fn owner_path(devices: &[Device], owner: DeviceId, path: &mut Vec<DeviceId>) -> bool {
    for (device, inner) in devices
        .iter()
        .filter_map(|device| Some((device, device.inner.as_deref()?)))
    {
        path.push(device.id);
        if device.id == owner || owner_path(&inner.nodes, owner, path) {
            return true;
        }
        path.pop();
    }
    false
}

pub(super) fn flatten_with(
    track: &Track,
    registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
    connection: Option<(DeviceId, &Wire)>,
    bypass_policy: BypassPolicy,
) -> Result<FlattenedGraph, GraphDiag> {
    let (flat, edited, bypass_latencies, _) =
        flatten_core(track, &[], registry, diagnostics, connection, bypass_policy)?;
    Ok((flat, edited, bypass_latencies))
}

#[allow(dead_code)]
pub fn flatten_with_cross_mod(
    track: &Track,
    cross_mods: &[CrossDeviceModRoute],
    registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
    bypass_policy: BypassPolicy,
) -> CrossModFlattenResult {
    match flatten_core(
        track,
        cross_mods,
        registry,
        diagnostics,
        None,
        bypass_policy,
    ) {
        Ok((graph, _, bypass_latencies, mixer_mods)) => CrossModFlattenResult {
            graph,
            mixer_mods,
            bypass_latencies,
        },
        Err(diag) => {
            diagnostics.push(Diagnostic::new(
                Subject::Track(track.id),
                DiagnosticKind::Graph(diag),
            ));
            CrossModFlattenResult {
                graph: pass_through(),
                mixer_mods: Vec::new(),
                bypass_latencies: BTreeMap::new(),
            }
        }
    }
}

#[allow(clippy::type_complexity)]
fn flatten_core(
    track: &Track,
    cross_mods: &[CrossDeviceModRoute],
    registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
    connection: Option<(DeviceId, &Wire)>,
    bypass_policy: BypassPolicy,
) -> Result<
    (
        FlatGraph,
        Vec<usize>,
        BTreeMap<u64, u32>,
        Vec<CompiledMixerMod>,
    ),
    GraphDiag,
> {
    let mut parents = Vec::new();
    if let Some((owner, _)) = connection {
        owner_path(&track.devices, owner, &mut parents);
    }
    let mut flattener = Flattener {
        registry,
        diagnostics,
        bypass_policy,
        nodes: Vec::new(),
        wires: Vec::new(),
        aliases: Vec::new(),
        leaves: BTreeSet::new(),
        device_ifaces: BTreeMap::new(),
        pending_cross_wires: Vec::new(),
        mixer_mods: Vec::new(),
        spare: 0,
        connection,
        parents,
    };
    flattener.chain(track, cross_mods);
    flattener.resolve_cross_mods(track)?;
    let Flattener {
        nodes,
        wires,
        aliases,
        mixer_mods,
        ..
    } = flattener;
    if nodes.len() > MAX_PLAN_NODES {
        return Err(GraphDiag::TooLarge("nodes"));
    }
    let (wires, edited, bypass_latencies) = Walk::new(&wires).run()?;
    Ok((
        FlatGraph {
            nodes,
            wires,
            aliases,
        },
        edited,
        bypass_latencies,
        mixer_mods,
    ))
}

#[allow(dead_code)]
pub fn compute_flat_pdc(
    graph: &FlatGraph,
    registry: &ModuleRegistry,
    bypass_latencies: &BTreeMap<u64, u32>,
    policy: BypassPolicy,
) -> FlatPdcPlan {
    let n = graph.nodes.len();
    let mut node_to_idx = BTreeMap::new();
    let mut intrinsic = vec![0u32; n + 1];
    let mut node_intrinsic_latency = BTreeMap::new();
    for (idx, node) in graph.nodes.iter().enumerate() {
        node_to_idx.insert(node.id, idx);
        let lat = registry
            .module(node.kind.as_str(), node.version)
            .map_or(0, |def| def.description.latency_samples());
        intrinsic[idx] = lat;
        node_intrinsic_latency.insert(node.id, lat);
    }

    let root_in = n;
    let sink = n + 1;
    let mut edges = Vec::with_capacity(graph.wires.len());
    let mut wire_edge_indices: Vec<Option<usize>> = vec![None; graph.wires.len()];
    let mut can_be_root = vec![true; n + 1];
    can_be_root[root_in] = true;

    for (w_idx, wire) in graph.wires.iter().enumerate() {
        let from = match wire.from.node {
            None => {
                if wire.from.key == ROOT_NOTES {
                    continue;
                }
                root_in
            }
            Some(id) => match node_to_idx.get(&id).copied() {
                Some(idx) => idx,
                None => continue,
            },
        };
        let to = match wire.to.node {
            None => sink,
            Some(id) => match node_to_idx.get(&id).copied() {
                Some(idx) => idx,
                None => continue,
            },
        };
        if from == to {
            continue;
        }
        let extra = if policy == BypassPolicy::LatencyPreservingBypass {
            bypass_latencies.get(&wire.id).copied().unwrap_or(0)
        } else {
            0
        };
        wire_edge_indices[w_idx] = Some(edges.len());
        edges.push(DagPdcEdge {
            from,
            to,
            extra_latency: extra,
        });
    }

    let result = solve_dag_pdc(n + 1, &intrinsic, &edges, &can_be_root);

    let mut node_downstream_latency = BTreeMap::new();
    let mut root_align_frames = BTreeMap::new();
    for (idx, node) in graph.nodes.iter().enumerate() {
        node_downstream_latency.insert(node.id, result.downstream[idx]);
        if result.root_align[idx] > 0 {
            root_align_frames.insert(node.id, result.root_align[idx]);
        }
    }

    let mut wire_pdc_delay = Vec::with_capacity(graph.wires.len());
    for (w_idx, wire) in graph.wires.iter().enumerate() {
        let delay = wire_edge_indices[w_idx]
            .and_then(|edge_idx| result.edge_delays.get(edge_idx).copied())
            .unwrap_or(0);
        wire_pdc_delay.push((wire.id, delay));
    }

    FlatPdcPlan {
        total_latency_frames: result.total_latency,
        node_intrinsic_latency,
        node_downstream_latency,
        wire_pdc_delay,
        root_align_frames,
        exceeded: result.exceeded,
    }
}

fn classify_sidechain_target(
    track: &Track,
    registry: &ModuleRegistry,
) -> (Option<DeviceId>, SidechainTargetKind, u32) {
    let mut pre_latency = 0u32;
    for device in &track.devices {
        if !device.enabled {
            continue;
        }
        let dev_lat = if let Some(inner) = device.inner.as_deref() {
            suite_declared_latency(inner, registry, 0)
        } else {
            registry
                .module(device.kind.as_str(), device.module_version)
                .map_or(0, |def| def.description.latency_samples())
        };
        let kind_str = device.kind.as_str();
        let origin_str = device
            .inner
            .as_deref()
            .and_then(|s| s.origin.as_ref())
            .map(|o| o.kind.as_str())
            .unwrap_or("");
        if kind_str == COMPRESSOR_KIND
            || origin_str == "purloom.compressor-effect"
            || device.inner.as_deref().is_some_and(|s| {
                s.nodes
                    .iter()
                    .any(|n| n.enabled && n.kind.as_str() == COMPRESSOR_KIND)
            })
        {
            return (
                Some(device.id),
                SidechainTargetKind::Compressor,
                pre_latency,
            );
        }
        if kind_str.contains("gate")
            || origin_str.contains("gate")
            || device.inner.as_deref().is_some_and(|s| {
                s.ports.iter().any(|p| {
                    p.domain == PortDomain::Audio
                        && p.dir == PortDir::In
                        && p.key.as_str() == "sidechain"
                })
            })
        {
            return (Some(device.id), SidechainTargetKind::Gate, pre_latency);
        }
        if kind_str == FOLLOWER_KIND
            || origin_str == FOLLOWER_KIND
            || device.inner.as_deref().is_some_and(|s| {
                s.nodes
                    .iter()
                    .any(|n| n.enabled && n.kind.as_str() == FOLLOWER_KIND)
            })
        {
            return (Some(device.id), SidechainTargetKind::Modulator, pre_latency);
        }
        pre_latency = pre_latency.saturating_add(dev_lat);
    }
    (None, SidechainTargetKind::TrackBus, 0)
}

#[allow(dead_code)]
pub fn compile_sidechain_plan(
    project: &Project,
    registry: &ModuleRegistry,
    bypass_policy: BypassPolicy,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<CompiledSidechainPlan, GraphDiag> {
    compile_sidechain_plan_with_taps(project, &[], registry, bypass_policy, diagnostics)
}

#[allow(dead_code)]
pub fn compile_sidechain_plan_with_taps(
    project: &Project,
    tap_overrides: &[SidechainTapOverride],
    registry: &ModuleRegistry,
    bypass_policy: BypassPolicy,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<CompiledSidechainPlan, GraphDiag> {
    let tracks = project.tracks();
    let n = tracks.len();
    let track_ids: Vec<u64> = tracks.iter().map(|t| t.id.0).collect();
    let id_to_idx: BTreeMap<TrackId, usize> =
        tracks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();

    let mut intrinsic = vec![0u32; n];
    let mut flat_pdc_totals = vec![0u32; n];
    for (idx, track) in tracks.iter().enumerate() {
        let (flat, bypass_lats) = flatten_with_policy(track, registry, diagnostics, bypass_policy);
        let flat_pdc = compute_flat_pdc(&flat, registry, &bypass_lats, bypass_policy);
        flat_pdc_totals[idx] = flat_pdc.total_latency_frames;
        intrinsic[idx] = flat_pdc.total_latency_frames;
    }

    let master_idx = tracks.iter().position(|t| t.kind == TrackKind::Master);
    let mut dag_edges: Vec<(usize, usize)> = Vec::new();
    let mut pdc_edges: Vec<DagPdcEdge> = Vec::new();
    let mut edge_set: BTreeSet<(usize, usize)> = BTreeSet::new();

    let mut push_edge = |from: usize, to: usize| {
        if from != to && edge_set.insert((from, to)) {
            dag_edges.push((from, to));
            pdc_edges.push(DagPdcEdge {
                from,
                to,
                extra_latency: 0,
            });
        }
    };

    let mut pending_sc: Vec<(usize, usize)> = Vec::new();
    for (idx, track) in tracks.iter().enumerate() {
        let io = project.track_io_route(track.id);
        match io.map(|r| r.output).unwrap_or_default() {
            TrackOutputDest::ParentOrMaster => {
                if let Some(parent) = track
                    .parent_group
                    .and_then(|id| id_to_idx.get(&id).copied())
                {
                    push_edge(idx, parent);
                } else if track.kind != TrackKind::Master {
                    if let Some(m) = master_idx {
                        push_edge(idx, m);
                    }
                }
            }
            TrackOutputDest::Master => {
                if track.kind != TrackKind::Master {
                    if let Some(m) = master_idx {
                        push_edge(idx, m);
                    }
                }
            }
            TrackOutputDest::Track(dst) => {
                if let Some(&dst_idx) = id_to_idx.get(&dst) {
                    push_edge(idx, dst_idx);
                }
            }
            TrackOutputDest::HardwareStereo { .. } | TrackOutputDest::None => {}
        }

        if let Some(TrackInputSource::TrackOutput { track: src }) = io.map(|r| r.input) {
            if let Some(&src_idx) = id_to_idx.get(&src) {
                push_edge(src_idx, idx);
            }
        }

        for send in track.sends.iter().filter(|s| s.enabled) {
            if let Some(&dst_idx) = id_to_idx.get(&send.target) {
                push_edge(idx, dst_idx);
            }
        }

        if let Some(src_track) = io.and_then(|r| r.sidechain_source) {
            if let Some(&src_idx) = id_to_idx.get(&src_track) {
                push_edge(src_idx, idx);
                pending_sc.push((src_idx, idx));
            }
        }
    }

    // Virtual sink edges for terminal tracks so solve_dag_pdc propagates total latency.
    let mut has_out = vec![false; n];
    for &(from, _) in &dag_edges {
        has_out[from] = true;
    }
    for (idx, has) in has_out.iter().enumerate() {
        if !has {
            pdc_edges.push(DagPdcEdge {
                from: idx,
                to: n,
                extra_latency: 0,
            });
        }
    }

    let levels = match DagLevels::build(&track_ids, &dag_edges) {
        Ok(levels) => levels,
        Err(DagError::CycleDetected) => {
            let cycle_ids = pending_sc
                .first()
                .map(|&(s, t)| vec![tracks[s].id.0, tracks[t].id.0])
                .unwrap_or_default();
            let subj_track = pending_sc
                .first()
                .map(|&(_, t)| tracks[t].id)
                .unwrap_or_else(|| tracks.first().map_or(TrackId(0), |tr| tr.id));
            diagnostics.push(Diagnostic::new(
                Subject::Track(subj_track),
                DiagnosticKind::Graph(GraphDiag::Cycle(cycle_ids.clone())),
            ));
            return Err(GraphDiag::Cycle(cycle_ids));
        }
        Err(_) => {
            return Err(GraphDiag::TooLarge("tracks"));
        }
    };

    let can_be_root = vec![true; n];
    let pdc_res = solve_dag_pdc(n, &intrinsic, &pdc_edges, &can_be_root);

    let topo_indices = levels.canonical_topo_order();
    let mut arrival = vec![0u32; n];
    let mut finish = vec![0u32; n];
    for &idx in &topo_indices {
        finish[idx] = arrival[idx].saturating_add(intrinsic[idx]);
        for &(from, to) in &dag_edges {
            if from == idx {
                arrival[to] = arrival[to].max(finish[idx]);
            }
        }
    }

    let dag_waves = levels
        .waves()
        .iter()
        .map(|wave| wave.iter().map(|&idx| tracks[idx].id).collect())
        .collect();
    let topo_order = topo_indices.iter().map(|&idx| tracks[idx].id).collect();

    let mut track_pdc = BTreeMap::new();
    for (idx, track) in tracks.iter().enumerate() {
        let post_fader_tap = arrival[idx].saturating_add(intrinsic[idx]);
        track_pdc.insert(
            track.id,
            TrackPdcBreakdown {
                track_id: track.id,
                intrinsic_latency_frames: intrinsic[idx],
                downstream_latency_frames: pdc_res.downstream[idx],
                total_path_latency_frames: pdc_res.total_latency,
                root_align_frames: pdc_res.root_align[idx],
                audio_input_align_frames: arrival[idx],
                parallel_flat_pdc_frames: flat_pdc_totals[idx],
                pre_fader_tap_latency_frames: post_fader_tap,
                post_fader_tap_latency_frames: post_fader_tap,
            },
        );
    }

    let mut sidechain_routes = Vec::with_capacity(pending_sc.len());
    for (src_idx, dst_idx) in pending_sc {
        let src_track = &tracks[src_idx];
        let dst_track = &tracks[dst_idx];
        let (target_device, target_kind, pre_sc_lat) =
            classify_sidechain_target(dst_track, registry);
        let tap = tap_overrides
            .iter()
            .find(|ovr| {
                ovr.target_track == dst_track.id
                    && (ovr.target_device.is_none() || ovr.target_device == target_device)
            })
            .map(|ovr| ovr.tap)
            .unwrap_or(SidechainTap::PostFader);
        let source_tap_latency_frames = match tap {
            SidechainTap::PreFader | SidechainTap::PostFader => {
                arrival[src_idx].saturating_add(intrinsic[src_idx])
            }
        };
        let target_input_latency_frames = arrival[dst_idx].saturating_add(pre_sc_lat);
        let sidechain_pdc_delay_frames =
            target_input_latency_frames.saturating_sub(source_tap_latency_frames);
        sidechain_routes.push(CompiledSidechainRoute {
            source_track: src_track.id,
            source_bus_index: src_idx,
            target_track: dst_track.id,
            target_bus_index: dst_idx,
            target_device,
            target_kind,
            tap,
            source_tap_latency_frames,
            target_input_latency_frames,
            sidechain_pdc_delay_frames,
        });
    }

    Ok(CompiledSidechainPlan {
        dag_waves,
        topo_order,
        sidechain_routes,
        track_pdc,
        total_project_latency_frames: pdc_res.total_latency,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_core::{Command, ModuleKind, ParamKey, SuiteRef, TrackIoRoute, TrackMix, WireId};
    use purloom_devices::{
        Build, Caps, Io, ModuleDescription, ModuleRuntime, ParameterSet, PortDesc, ScopeCap, Unit,
    };

    struct DummyLatencyRuntime;
    impl ModuleRuntime for DummyLatencyRuntime {
        fn process(&mut self, _io: &mut Io<'_>) {}
        fn reset(&mut self) {}
    }

    fn mk_kind(s: &str) -> ModuleKind {
        ModuleKind::new(s).unwrap()
    }

    fn mk_key(s: &str) -> ParamKey {
        ParamKey::new(s).unwrap()
    }

    fn register_latency_effect(registry: &mut ModuleRegistry, kind: &'static str, latency: u32) {
        let port_in = PortDesc {
            id: purloom_devices::ParameterId::new("in").unwrap(),
            name: "In".into(),
            domain: Domain::Audio,
            dir: Dir::In,
            unit: Unit::Unitless,
            channels: 2,
            fallback: false,
        };
        let port_out = PortDesc {
            id: purloom_devices::ParameterId::new("out").unwrap(),
            name: "Out".into(),
            domain: Domain::Audio,
            dir: Dir::Out,
            unit: Unit::Unitless,
            channels: 2,
            fallback: false,
        };
        let desc = ModuleDescription::new(
            kind,
            1,
            vec![port_in, port_out],
            ParameterSet::new(vec![]).unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: latency,
                cost: 4,
                state_bytes: 0,
            },
        )
        .unwrap();
        registry
            .register_module(ModuleDef {
                description: desc,
                build: |_: &Build<'_>| Box::new(DummyLatencyRuntime),
            })
            .unwrap();
    }

    fn leaf_device(id: u64, kind: &str, params: &[(&str, f64)]) -> Device {
        Device {
            id: DeviceId(id),
            kind: mk_kind(kind),
            module_version: 1,
            enabled: true,
            params: params.iter().map(|(k, v)| (mk_key(k), *v)).collect(),
            assets: BTreeMap::new(),
            def: id as u32,
            inner: None,
        }
    }

    fn dummy_track(id: u64, devices: Vec<Device>) -> Track {
        Track {
            id: TrackId(id),
            name: format!("Track {id}"),
            mix: TrackMix::default(),
            devices,
            kind: TrackKind::AudioOrInstrument,
            parent_group: None,
            sends: Vec::new(),
        }
    }

    fn wire(id: u64, from: (Option<u64>, &str), to: (Option<u64>, &str), amount: f64) -> Wire {
        Wire {
            id: WireId(id),
            from: End {
                node: from.0.map(DeviceId),
                key: mk_key(from.1),
            },
            to: End {
                node: to.0.map(DeviceId),
                key: mk_key(to.1),
            },
            amount,
        }
    }

    #[test]
    fn cross_device_modulation_routes_cycle_free_and_rejects_feedback_cycles() {
        let registry = ModuleRegistry::builtin();
        let lfo = leaf_device(1, "purloom.lfo", &[("rate", 0.5)]);
        let peq = leaf_device(2, "purloom.peq", &[("freq", 0.5)]);
        let track = dummy_track(10, vec![lfo, peq]);

        let mut diags = Vec::new();
        let result = flatten_with_cross_mod(
            &track,
            &[
                CrossDeviceModRoute {
                    source_device: DeviceId(1),
                    source_port: "out".to_owned(),
                    target_device: Some(DeviceId(2)),
                    target_param: "freq".to_owned(),
                    mixer_target: None,
                    amount: 0.45,
                },
                CrossDeviceModRoute {
                    source_device: DeviceId(1),
                    source_port: "out".to_owned(),
                    target_device: None,
                    target_param: "volume".to_owned(),
                    mixer_target: Some(MixerModTarget::Volume),
                    amount: -0.25,
                },
            ],
            &registry,
            &mut diags,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert!(diags.is_empty());
        assert!(result.graph.wires.iter().any(|w| {
            w.from.node == Some(1)
                && w.from.key == "out"
                && w.to.node == Some(2)
                && w.to.key == "freq"
                && (w.amount - 0.45).abs() < 1e-6
        }));
        assert_eq!(result.mixer_mods.len(), 1);
        assert_eq!(result.mixer_mods[0].target, MixerModTarget::Volume);
        assert!((result.mixer_mods[0].amount + 0.25).abs() < 1e-6);

        // Downstream independent LFO on Device B modulating upstream Device A MUST remain cycle-free.
        let mut upstream_peq = leaf_device(11, "purloom.peq", &[("freq", 0.5)]);
        let downstream_lfo = leaf_device(12, "purloom.lfo", &[("rate", 0.4)]);
        upstream_peq.enabled = true;
        let track_rev = dummy_track(11, vec![upstream_peq, downstream_lfo]);
        let mut rev_diags = Vec::new();
        let rev_res = flatten_with_cross_mod(
            &track_rev,
            &[CrossDeviceModRoute {
                source_device: DeviceId(12),
                source_port: "out".to_owned(),
                target_device: Some(DeviceId(11)),
                target_param: "freq".to_owned(),
                mixer_target: None,
                amount: 0.5,
            }],
            &registry,
            &mut rev_diags,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert!(rev_diags.is_empty());
        assert!(rev_res
            .graph
            .wires
            .iter()
            .any(|w| w.from.node == Some(12) && w.to.node == Some(11) && w.to.key == "freq"));

        // Audio -> Follower -> upstream PEQ forms a real feedback cycle and MUST emit Cycle diagnostic.
        let track_cycle = dummy_track(
            12,
            vec![
                leaf_device(21, "purloom.peq", &[]),
                leaf_device(22, "purloom.follower", &[]),
            ],
        );
        let mut cyc_diags = Vec::new();
        let _ = flatten_with_cross_mod(
            &track_cycle,
            &[CrossDeviceModRoute {
                source_device: DeviceId(22),
                source_port: "out".to_owned(),
                target_device: Some(DeviceId(21)),
                target_param: "freq".to_owned(),
                mixer_target: None,
                amount: 0.7,
            }],
            &registry,
            &mut cyc_diags,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert!(cyc_diags
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::Graph(GraphDiag::Cycle(_)))));
    }

    #[test]
    fn fx_layer_parallel_wet_dry_and_pdc_sample_alignment() {
        let mut registry = ModuleRegistry::builtin();
        register_latency_effect(&mut registry, "test.lat128", 128);

        let dry = leaf_device(101, "purloom.gain", &[("gain_db", 0.8333333)]);
        let wet = leaf_device(102, "test.lat128", &[]);
        let suite = Suite {
            name: "FX Layer".to_owned(),
            nodes: vec![dry, wet],
            wires: vec![
                wire(1, (None, "audio_in"), (Some(101), "in"), 1.0),
                wire(2, (None, "audio_in"), (Some(102), "in"), 1.0),
                wire(3, (Some(101), "out"), (None, "audio_out"), 1.0),
                wire(4, (Some(102), "out"), (None, "audio_out"), 1.0),
            ],
            ports: vec![
                purloom_core::SuitePort {
                    key: mk_key("audio_in"),
                    domain: PortDomain::Audio,
                    dir: PortDir::In,
                    channels: 2,
                },
                purloom_core::SuitePort {
                    key: mk_key("audio_out"),
                    domain: PortDomain::Audio,
                    dir: PortDir::Out,
                    channels: 2,
                },
            ],
            origin: Some(SuiteRef {
                kind: mk_kind(FX_LAYER_KIND),
                version: 1,
            }),
            ..Suite::default()
        };
        let layer_dev = Device {
            id: DeviceId(100),
            kind: mk_kind(FX_LAYER_KIND),
            module_version: 1,
            enabled: true,
            params: BTreeMap::from([(mk_key("mix"), 0.25)]),
            assets: BTreeMap::new(),
            def: 1,
            inner: Some(Box::new(suite)),
        };

        let track = dummy_track(1, vec![layer_dev]);
        let mut diags = Vec::new();
        let (graph, bypass_lats) = flatten_with_policy(
            &track,
            &registry,
            &mut diags,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert!(diags.is_empty());

        let dry_wire = graph
            .wires
            .iter()
            .find(|w| w.from.node == Some(101) && w.to.node.is_none())
            .expect("dry wire present");
        let wet_wire = graph
            .wires
            .iter()
            .find(|w| w.from.node == Some(102) && w.to.node.is_none())
            .expect("wet wire present");
        assert!((dry_wire.amount - 0.75).abs() < 1e-6);
        assert!((wet_wire.amount - 0.25).abs() < 1e-6);

        let pdc = compute_flat_pdc(
            &graph,
            &registry,
            &bypass_lats,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert_eq!(pdc.total_latency_frames, 128);
        let in_to_dry = graph
            .wires
            .iter()
            .find(|w| w.from.node.is_none() && w.to.node == Some(101))
            .unwrap()
            .id;
        let in_to_wet = graph
            .wires
            .iter()
            .find(|w| w.from.node.is_none() && w.to.node == Some(102))
            .unwrap()
            .id;
        let delay_dry = pdc
            .wire_pdc_delay
            .iter()
            .find(|(id, _)| *id == in_to_dry)
            .unwrap()
            .1;
        let delay_wet = pdc
            .wire_pdc_delay
            .iter()
            .find(|(id, _)| *id == in_to_wet)
            .unwrap()
            .1;
        assert_eq!(delay_dry, 128);
        assert_eq!(delay_wet, 0);
    }

    #[test]
    fn fx_selector_crossfades_mutes_and_preserves_latency() {
        let mut registry = ModuleRegistry::builtin();
        register_latency_effect(&mut registry, "test.lat64", 64);

        let make_selector = |index: f64| -> Track {
            let c1 = leaf_device(201, "purloom.peq", &[]);
            let c2 = leaf_device(202, "test.lat64", &[]);
            let c3 = leaf_device(203, "purloom.chorus", &[]);
            let suite = Suite {
                name: "FX Selector".to_owned(),
                nodes: vec![c1, c2, c3],
                wires: vec![
                    wire(10, (None, "audio_in"), (Some(201), "in"), 1.0),
                    wire(11, (None, "audio_in"), (Some(202), "in"), 1.0),
                    wire(12, (None, "audio_in"), (Some(203), "in"), 1.0),
                    wire(13, (Some(201), "out"), (None, "audio_out"), 1.0),
                    wire(14, (Some(202), "out"), (None, "audio_out"), 1.0),
                    wire(15, (Some(203), "out"), (None, "audio_out"), 1.0),
                ],
                ports: vec![
                    purloom_core::SuitePort {
                        key: mk_key("audio_in"),
                        domain: PortDomain::Audio,
                        dir: PortDir::In,
                        channels: 2,
                    },
                    purloom_core::SuitePort {
                        key: mk_key("audio_out"),
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
                origin: Some(SuiteRef {
                    kind: mk_kind(FX_SELECTOR_KIND),
                    version: 1,
                }),
                ..Suite::default()
            };
            let dev = Device {
                id: DeviceId(200),
                kind: mk_kind(FX_SELECTOR_KIND),
                module_version: 1,
                enabled: true,
                params: BTreeMap::from([(mk_key("index"), index)]),
                assets: BTreeMap::new(),
                def: 1,
                inner: Some(Box::new(suite)),
            };
            dummy_track(2, vec![dev])
        };

        // Discrete chain 0 active: chain 1 & 2 muted; LatencyPreservingBypass retains 64 frames.
        let mut d0 = Vec::new();
        let (g0, b0) = flatten_with_policy(
            &make_selector(0.0),
            &registry,
            &mut d0,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert!(d0.is_empty());
        assert_eq!(g0.nodes.len(), 1);
        assert_eq!(g0.nodes[0].id, 201);
        let pdc0 = compute_flat_pdc(&g0, &registry, &b0, BypassPolicy::LatencyPreservingBypass);
        assert_eq!(pdc0.total_latency_frames, 64);

        // Equal-power midpoint between chain 0 and chain 1 (index = 0.25 on 3 chains -> pos 0.5).
        let mut d_mid = Vec::new();
        let (g_mid, _) = flatten_with_policy(
            &make_selector(0.25),
            &registry,
            &mut d_mid,
            BypassPolicy::LatencyPreservingBypass,
        );
        assert!(d_mid.is_empty());
        assert_eq!(g_mid.nodes.len(), 2);
        let w201 = g_mid
            .wires
            .iter()
            .find(|w| w.from.node == Some(201))
            .unwrap();
        let w202 = g_mid
            .wires
            .iter()
            .find(|w| w.from.node == Some(202))
            .unwrap();
        let expected = std::f32::consts::FRAC_1_SQRT_2;
        assert!((w201.amount - expected).abs() < 1e-5);
        assert!((w202.amount - expected).abs() < 1e-5);
    }

    #[test]
    fn instrument_layer_and_nested_note_fx_flatten_cleanly() {
        let registry = ModuleRegistry::builtin();

        // Nested Note FX (depth 2: outer Note FX -> inner Note FX -> keyfilter)
        let kf = leaf_device(302, "purloom.keyfilter", &[("low", 0.0), ("high", 0.5)]);
        let inner_nfx = Device {
            id: DeviceId(301),
            kind: mk_kind(NOTE_FX_KIND),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
            assets: BTreeMap::new(),
            def: 1,
            inner: Some(Box::new(Suite {
                name: "Inner Note FX".to_owned(),
                nodes: vec![kf],
                ports: vec![
                    purloom_core::SuitePort {
                        key: mk_key("notes"),
                        domain: PortDomain::Event,
                        dir: PortDir::In,
                        channels: 1,
                    },
                    purloom_core::SuitePort {
                        key: mk_key("notes_out"),
                        domain: PortDomain::Event,
                        dir: PortDir::Out,
                        channels: 1,
                    },
                ],
                origin: Some(SuiteRef {
                    kind: mk_kind(NOTE_FX_KIND),
                    version: 1,
                }),
                ..Suite::default()
            })),
        };
        let outer_nfx = Device {
            id: DeviceId(300),
            kind: mk_kind(NOTE_FX_KIND),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
            assets: BTreeMap::new(),
            def: 1,
            inner: Some(Box::new(Suite {
                name: "Outer Note FX".to_owned(),
                nodes: vec![inner_nfx],
                ports: vec![
                    purloom_core::SuitePort {
                        key: mk_key("notes"),
                        domain: PortDomain::Event,
                        dir: PortDir::In,
                        channels: 1,
                    },
                    purloom_core::SuitePort {
                        key: mk_key("notes_out"),
                        domain: PortDomain::Event,
                        dir: PortDir::Out,
                        channels: 1,
                    },
                ],
                origin: Some(SuiteRef {
                    kind: mk_kind(NOTE_FX_KIND),
                    version: 1,
                }),
                ..Suite::default()
            })),
        };

        // Instrument Layer with two bare inner suites (auto MIDI split + audio sum)
        let make_synth = |sid: u64, nid: u64| Device {
            id: DeviceId(sid),
            kind: mk_kind("purloom.suite"),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
            assets: BTreeMap::new(),
            def: sid as u32,
            inner: Some(Box::new(Suite {
                name: format!("Synth {sid}"),
                nodes: vec![
                    leaf_device(nid, "purloom.note", &[]),
                    leaf_device(nid + 10, "purloom.osc", &[]),
                ],
                wires: vec![
                    wire(sid * 10, (None, "notes"), (Some(nid), "events"), 1.0),
                    wire(
                        sid * 10 + 1,
                        (Some(nid), "pitch"),
                        (Some(nid + 10), "pitch"),
                        1.0,
                    ),
                    wire(
                        sid * 10 + 2,
                        (Some(nid + 10), "out"),
                        (None, "audio_out"),
                        1.0,
                    ),
                ],
                ports: vec![
                    purloom_core::SuitePort {
                        key: mk_key("notes"),
                        domain: PortDomain::Event,
                        dir: PortDir::In,
                        channels: 1,
                    },
                    purloom_core::SuitePort {
                        key: mk_key("audio_out"),
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
                ..Suite::default()
            })),
        };
        let inst_layer = Device {
            id: DeviceId(310),
            kind: mk_kind(INSTRUMENT_LAYER_KIND),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
            assets: BTreeMap::new(),
            def: 2,
            inner: Some(Box::new(Suite {
                name: "Inst Layer".to_owned(),
                nodes: vec![make_synth(311, 321), make_synth(312, 322)],
                ports: vec![
                    purloom_core::SuitePort {
                        key: mk_key("notes"),
                        domain: PortDomain::Event,
                        dir: PortDir::In,
                        channels: 1,
                    },
                    purloom_core::SuitePort {
                        key: mk_key("audio_out"),
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
                origin: Some(SuiteRef {
                    kind: mk_kind(INSTRUMENT_LAYER_KIND),
                    version: 1,
                }),
                ..Suite::default()
            })),
        };

        let mut track = dummy_track(3, vec![outer_nfx, inst_layer]);
        let mut diags = Vec::new();
        let flat = flatten(&track, &registry, &mut diags);
        assert!(diags.is_empty());
        // ROOT_NOTES enters nested keyfilter 302, then fans out to both note modules 321 & 322.
        assert!(flat
            .wires
            .iter()
            .any(|w| w.from.node.is_none() && w.from.key == ROOT_NOTES && w.to.node == Some(302)));
        assert!(flat
            .wires
            .iter()
            .any(|w| w.from.node == Some(302) && w.to.node == Some(321)));
        assert!(flat
            .wires
            .iter()
            .any(|w| w.from.node == Some(302) && w.to.node == Some(322)));
        let outputs = |graph: &FlatGraph| {
            graph
                .wires
                .iter()
                .filter(|w| w.to.node.is_none() && w.to.key == ROOT_AUDIO_OUT)
                .filter_map(|w| w.from.node)
                .collect::<Vec<_>>()
        };
        let mut bare = outputs(&flat);
        bare.sort_unstable();
        assert_eq!(bare, [331, 332]);

        let layer = track.devices[1].inner.as_mut().unwrap();
        layer
            .nodes
            .push(leaf_device(340, "purloom.gain", &[("gain_db", 0.5)]));
        layer.nodes.push(leaf_device(341, "purloom.note", &[]));
        layer.wires.extend([
            wire(352, (None, "notes"), (Some(341), "events"), 1.0),
            wire(350, (Some(311), "audio_out"), (Some(340), "in"), 1.0),
            wire(351, (Some(340), "out"), (None, "audio_out"), 1.0),
        ]);
        let routed = flatten(&track, &registry, &mut diags);
        assert!(diags.is_empty());
        let mut explicit = outputs(&routed);
        explicit.sort_unstable();
        assert_eq!(
            explicit,
            [332, 340],
            "an explicitly routed synth must not also feed the output directly"
        );
        assert!(routed
            .wires
            .iter()
            .any(|w| w.from.node == Some(331) && w.to.node == Some(340)));
    }

    #[test]
    fn sidechain_source_compiles_dag_order_pdc_alignment_and_rejects_cycles() {
        let mut registry = ModuleRegistry::builtin();
        register_latency_effect(&mut registry, "test.lat96", 96);
        register_latency_effect(&mut registry, "test.lat32", 32);

        let mut project = Project::default();
        let kick = project.add_track("Kick").unwrap();
        let bass = project.add_track("Bass").unwrap();
        let master = project
            .add_track_with_kind("Master", TrackKind::Master, None)
            .unwrap();

        // Kick has 32-sample plugin; Bass has 96-sample pre-compressor plugin + compressor.
        project
            .apply(Command::AddDevice {
                track: kick,
                position: 0,
                kind: mk_kind("test.lat32"),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            })
            .unwrap();
        project
            .apply(Command::AddDevice {
                track: bass,
                position: 0,
                kind: mk_kind("test.lat96"),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            })
            .unwrap();
        let comp_applied = project
            .apply(Command::AddDevice {
                track: bass,
                position: 1,
                kind: mk_kind(COMPRESSOR_KIND),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            })
            .unwrap();
        let _ = comp_applied;

        project
            .set_track_io_route(
                bass,
                Some(TrackIoRoute {
                    sidechain_source: Some(kick),
                    ..Default::default()
                }),
            )
            .unwrap();

        let mut diags = Vec::new();
        let plan = compile_sidechain_plan(
            &project,
            &registry,
            BypassPolicy::LatencyPreservingBypass,
            &mut diags,
        )
        .expect("acyclic sidechain project must compile");
        assert!(diags.is_empty());
        assert_eq!(plan.sidechain_routes.len(), 1);
        let route = &plan.sidechain_routes[0];
        assert_eq!(route.source_track, kick);
        assert_eq!(route.target_track, bass);
        assert_eq!(route.target_kind, SidechainTargetKind::Compressor);
        // Kick finishes at 32; Bass starts at arrival=32 + pre_sc_lat=96 => target sc input = 128;
        // sidechain tap must be delayed by 128 - 32 = 96 samples to align at compressor!
        assert_eq!(route.source_tap_latency_frames, 32);
        assert_eq!(route.target_input_latency_frames, 128);
        assert_eq!(route.sidechain_pdc_delay_frames, 96);

        let kick_pos = plan.topo_order.iter().position(|&id| id == kick).unwrap();
        let bass_pos = plan.topo_order.iter().position(|&id| id == bass).unwrap();
        let master_pos = plan.topo_order.iter().position(|&id| id == master).unwrap();
        assert!(kick_pos < bass_pos && bass_pos < master_pos);

        // Adding reciprocal sidechain (kick <- bass) creates a DAG cycle and must fail cleanly.
        project
            .set_track_io_route(
                kick,
                Some(TrackIoRoute {
                    sidechain_source: Some(bass),
                    ..Default::default()
                }),
            )
            .unwrap();
        let mut cyc_diags = Vec::new();
        let err = compile_sidechain_plan(
            &project,
            &registry,
            BypassPolicy::LatencyPreservingBypass,
            &mut cyc_diags,
        )
        .unwrap_err();
        assert!(matches!(err, GraphDiag::Cycle(_)));
    }
}
