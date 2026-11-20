use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{Device, End, PortDir, PortDomain, Suite, Track, MAX_NESTING};
use purloom_devices::{Dir, Domain, ModuleDef, ModuleRegistry};

use super::{Diagnostic, DiagnosticKind, Subject};
use crate::graph::{
    FlatEnd, FlatGraph, FlatKey, FlatNode, FlatWire, GraphDiag, MAX_PLAN_NODES, MAX_PLAN_WIRES,
    ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};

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
    nodes: Vec<FlatNode>,
    wires: Vec<Raw>,
    aliases: Vec<(FlatKey, FlatKey)>,
    leaves: BTreeSet<u64>,
    spare: u64,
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
        let id = SYNTHETIC + self.spare;
        self.spare += 1;
        self.wires.push(Raw {
            id,
            from,
            to,
            amount: 1.0,
        });
    }

    fn bypass(&mut self, node: u64, iface: &Iface) {
        if let ([from], [to]) = (iface.audio_in.as_slice(), iface.audio_out.as_slice()) {
            self.link(
                Point::Joint(node, from.clone()),
                Point::Joint(node, to.clone()),
            );
        }
    }

    fn device(&mut self, device: &Device, level: usize) -> Option<Iface> {
        let Some(inner) = device.inner.as_deref() else {
            return self.leaf(device);
        };
        let iface = Iface::of_suite(inner);
        if !device.enabled {
            self.bypass(device.id.0, &iface);
            return None;
        }
        if level >= MAX_NESTING {
            self.report(device, DiagnosticKind::TooDeep);
            self.bypass(device.id.0, &iface);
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
                self.bypass(device.id.0, &Iface::of_module(def));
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

    fn chain(&mut self, track: &Track) {
        let mut signals = vec![Point::Root(ROOT_AUDIO_IN)];
        for device in &track.devices {
            let Some(iface) = self.device(device, 0) else {
                continue;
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
        for wire in &suite.wires {
            let from = self.end(owner, &present, &wire.from);
            let to = self.end(owner, &present, &wire.to);
            if let (Some(from), Some(to)) = (from, to) {
                self.wires.push(Raw {
                    id: wire.id.0,
                    from,
                    to,
                    amount: wire.amount,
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
}

struct Walk<'w> {
    wires: &'w [Raw],
    out_of: BTreeMap<&'w Point, Vec<usize>>,
    trail: BTreeSet<&'w Point>,
    stack: Vec<Frame<'w>>,
    flat: Vec<FlatWire>,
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
            steps: 0,
        }
    }

    fn run(mut self) -> Option<Vec<FlatWire>> {
        let wires = self.wires;
        for raw in wires
            .iter()
            .filter(|raw| !matches!(raw.from, Point::Joint(..)))
        {
            self.follow(&raw.from, raw)?;
        }
        Some(self.flat)
    }

    fn follow(&mut self, source: &'w Point, first: &'w Raw) -> Option<()> {
        let wires = self.wires;
        let mut hop = Some((&first.to, first.id, first.amount));
        loop {
            if let Some((at, id, amount)) = hop.take() {
                self.steps += 1;
                if self.steps > MAX_STEPS {
                    return None;
                }
                if !matches!(at, Point::Joint(..)) {
                    if self.flat.len() >= MAX_PLAN_WIRES {
                        return None;
                    }
                    self.flat.push(FlatWire {
                        id,
                        from: end_of(source),
                        to: end_of(at),
                        amount: amount as f32,
                    });
                } else if self.trail.insert(at) {
                    self.stack.push(Frame {
                        at,
                        amount,
                        next: 0,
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
                    hop = Some((&wire.to, wire.id, frame.amount * wire.amount));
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
    let mut flattener = Flattener {
        registry,
        diagnostics,
        nodes: Vec::new(),
        wires: Vec::new(),
        aliases: Vec::new(),
        leaves: BTreeSet::new(),
        spare: 0,
    };
    flattener.chain(track);
    let Flattener {
        nodes,
        wires,
        aliases,
        ..
    } = flattener;
    let (reason, flat) = match nodes.len() > MAX_PLAN_NODES {
        true => ("nodes", None),
        false => ("wires", Walk::new(&wires).run()),
    };
    match flat {
        Some(wires) => FlatGraph {
            nodes,
            wires,
            aliases,
        },
        None => {
            let kind = DiagnosticKind::Graph(GraphDiag::TooLarge(reason));
            diagnostics.push(Diagnostic::new(Subject::Track(track.id), kind));
            pass_through()
        }
    }
}
