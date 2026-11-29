use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{Device, DeviceId, End, PortDir, PortDomain, Suite, Track, Wire, MAX_NESTING};
use purloom_devices::{Dir, Domain, ModuleDef, ModuleRegistry};

use super::pdc::{solve_dag_pdc, BypassPolicy, DagPdcEdge};
use super::{Diagnostic, DiagnosticKind, Subject};
use crate::graph::{
    reaches, FlatEnd, FlatGraph, FlatKey, FlatNode, FlatWire, GraphDiag, MAX_PLAN_NODES,
    MAX_PLAN_WIRES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};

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

#[derive(Default)]
struct Iface {
    audio_in: Vec<String>,
    audio_out: Vec<String>,
    notes: bool,
}

impl Iface {
    fn of_module(def: &ModuleDef) -> Self {
        let mut iface = Self::default();
        for port in def.description.ports.iter() {
            let key = port.id.as_str().to_owned();
            match (port.domain, port.dir) {
                (Domain::Audio, Dir::In) => iface.audio_in.push(key),
                (Domain::Audio, Dir::Out) => iface.audio_out.push(key),
                (Domain::Event, Dir::In) => iface.notes |= key == ROOT_NOTES,
                _ => {}
            }
        }
        iface
    }

    fn of_suite(suite: &Suite) -> Self {
        let mut iface = Self::default();
        for port in &suite.ports {
            let key = port.key.as_str().to_owned();
            match (port.domain, port.dir) {
                (PortDomain::Audio, PortDir::In) => iface.audio_in.push(key),
                (PortDomain::Audio, PortDir::Out) => iface.audio_out.push(key),
                (PortDomain::Event, PortDir::In) => iface.notes |= key == ROOT_NOTES,
                _ => {}
            }
        }
        iface
    }
}

struct Flattener<'a> {
    registry: &'a ModuleRegistry,
    diagnostics: &'a mut Vec<Diagnostic>,
    bypass_policy: BypassPolicy,
    nodes: Vec<FlatNode>,
    wires: Vec<Raw>,
    aliases: Vec<(FlatKey, FlatKey)>,
    leaves: BTreeSet<u64>,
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
        let iface = Iface::of_suite(inner);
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
        self.expand(device.id.0, inner, level + 1);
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

    fn chain(&mut self, track: &Track) {
        let mut signals = vec![Point::Root(ROOT_AUDIO_IN)];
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
            if iface.notes {
                let to = self.point(id, ROOT_NOTES);
                self.link(Point::Root(ROOT_NOTES), to);
            }
        }
        for from in signals {
            self.link(from, Point::Root(ROOT_AUDIO_OUT));
        }
    }

    fn expand(&mut self, owner: u64, suite: &Suite, level: usize) {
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
        for exposed in &suite.exposed {
            let target = exposed.target.as_str();
            if let Some(leaf) = self.resolve(suite, exposed.node.0, target, MAX_NESTING) {
                let key = exposed.key.as_str().to_owned();
                self.aliases.push((FlatKey { node: owner, key }, leaf));
            }
        }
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
        spare: 0,
        connection,
        parents,
    };
    flattener.chain(track);
    let Flattener {
        nodes,
        wires,
        aliases,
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
    ))
}
