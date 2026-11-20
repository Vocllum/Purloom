mod memory;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_devices::modulator::CONTROL_FRAMES;
use purloom_devices::{
    check_wire, Build, Conversion, Dir, Domain, Event, EventBuf, ModuleDef, ModuleRegistry,
    ModuleRuntime, Normalized, Param, ParameterId, PortDesc, ScopeCap, Slope, Unit, WireError,
    MAX_MODULE_PORTS,
};

use super::flat::{FlatEnd, FlatGraph, FlatWire, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES};
use super::params::{LiveHandle, ParamBank, ParamMap, Slot};
use super::regions::{infer, open_regions, Layout, Site, Wiring};
use super::voices::{AllocLink, Region, VoiceAt};
use super::{
    EVENT_CAP_GLOBAL, EVENT_CAP_VOICE, MAX_FAN_IN, MAX_PLAN_BYTES, MAX_PLAN_COST, MAX_PLAN_NODES,
    MAX_PLAN_WIRES,
};

pub(super) const PERIOD: usize = CONTROL_FRAMES as usize;
const ROOT_ID: u64 = u64::MAX;
const ROOT: usize = usize::MAX;

pub(crate) type AssetBindings = BTreeMap<u64, Vec<(&'static str, Arc<Pcm>)>>;

fn event_limit(voiced: bool) -> usize {
    if voiced {
        EVENT_CAP_VOICE
    } else {
        EVENT_CAP_GLOBAL
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphDiag {
    UnknownModule(u64),
    UnknownKey { node: u64, key: String },
    BadWire { wire: u64, error: WireError },
    UnitMismatch { wire: u64 },
    VoiceIntoGlobal { wire: u64 },
    RegionConflict { node: u64 },
    Cycle(Vec<u64>),
    FanIn { node: u64, key: String },
    TooLarge(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphStats {
    pub sanitized: u64,
    pub resets: u64,
    pub dropped_events: u64,
    pub steals: u64,
    pub max_active_voices: u32,
    pub module_calls: u64,
}

pub struct Built {
    pub plan: GraphPlan,
    pub live: LiveHandle,
    pub diagnostics: Vec<GraphDiag>,
}

#[derive(Clone, Copy)]
pub(super) enum Src {
    RootAudio,
    Node(u32, u16),
}

#[derive(Clone, Copy)]
pub(super) struct Route {
    pub src: Src,
    pub conv: Conversion,
    pub amount: f32,
    pub cross: bool,
}

pub(super) struct Link {
    pub dst: u32,
    pub port: u16,
    pub src: u32,
    pub src_port: u16,
}

pub(super) struct PortInfo {
    pub domain: Domain,
    pub dir: Dir,
    pub fallback: Option<u16>,
}

pub(super) struct InPort {
    pub audio: [[f32; PERIOD]; 2],
    pub channels: u8,
    pub slope: Slope,
    pub queue: Vec<Event>,
    pub due: usize,
    pub limit: usize,
}

pub(super) struct OutPort {
    pub audio: [[f32; PERIOD]; 2],
    pub channels: u8,
    pub slope: Slope,
    pub last: f32,
    pub events: EventBuf,
}

pub(super) struct Node {
    pub id: u64,
    pub kind: &'static str,
    pub version: u32,
    pub module: Option<Box<dyn ModuleRuntime>>,
    pub audio: bool,
    pub reduce: Option<(u16, u16)>,
    pub voice: Option<VoiceAt>,
    pub ports: Box<[PortInfo]>,
    pub inputs: Box<[InPort; MAX_MODULE_PORTS]>,
    pub outputs: Box<[OutPort; MAX_MODULE_PORTS]>,
    pub params: Box<[Slope]>,
    pub slot0: usize,
    pub routes: Box<[Route]>,
    pub route_spans: [(usize, usize); MAX_MODULE_PORTS],
    pub sinks: Box<[Route]>,
    pub sink_spans: Box<[(usize, usize)]>,
}

#[derive(Clone, Copy)]
pub(super) struct Period {
    pub start: i64,
    pub end: i64,
    pub len: u32,
    pub beats: f64,
    pub jump: bool,
}

pub struct GraphPlan {
    pub(super) rate: u32,
    pub(super) nodes: Box<[Node]>,
    pub(super) slots: Box<[Slot]>,
    pub(super) bank: Arc<ParamBank>,
    pub(super) sink: Box<[Route]>,
    pub(super) sink_in: InPort,
    pub(super) notes: Box<[(u32, u16)]>,
    pub(super) links: Box<[Link]>,
    pub(super) watch: Box<[(u32, u16)]>,
    pub(super) regions: Box<[Region]>,
    pub(super) alloc: Box<[AllocLink]>,
    pub(super) batch: Vec<Event>,
    pub(super) release_due: bool,
    pub(super) cursor: i64,
    pub(super) root_in: [[f32; PERIOD]; 2],
    pub(super) period: Period,
    pub(super) stats: GraphStats,
}

impl InPort {
    fn new(port: Option<&PortDesc>, wired_events: bool, limit: usize) -> Self {
        let audio = port.filter(|port| port.domain == Domain::Audio);
        let events = port.is_some_and(|port| port.domain == Domain::Event) && wired_events;
        Self {
            audio: [[0.0; PERIOD]; 2],
            channels: audio.map_or(0, |port| port.channels.min(2)),
            slope: Slope::default(),
            queue: Vec::with_capacity(if events { limit + 1 } else { 0 }),
            due: 0,
            limit,
        }
    }
}

impl OutPort {
    fn new(port: Option<&PortDesc>, limit: usize) -> Self {
        let audio = port.filter(|port| port.domain == Domain::Audio);
        let events = port.is_some_and(|port| port.domain == Domain::Event);
        Self {
            audio: [[0.0; PERIOD]; 2],
            channels: audio.map_or(0, |port| port.channels.min(2)),
            slope: Slope::default(),
            last: 0.0,
            events: EventBuf::new(if events { limit } else { 0 }),
        }
    }
}

impl GraphPlan {
    pub fn accepts_notes(&self) -> bool {
        !self.notes.is_empty() || self.regions.iter().any(|region| region.root)
    }

    fn assemble(rate: u32, nodes: Vec<Node>, slots: Vec<Slot>, sink: Vec<Route>) -> Self {
        Self {
            rate,
            bank: Arc::new(ParamBank::new(slots.len())),
            nodes: nodes.into_boxed_slice(),
            slots: slots.into_boxed_slice(),
            sink: sink.into_boxed_slice(),
            sink_in: InPort::new(root_port(ROOT_AUDIO_OUT).as_ref(), false, EVENT_CAP_GLOBAL),
            notes: Box::default(),
            links: Box::default(),
            watch: Box::default(),
            regions: Box::default(),
            alloc: Box::default(),
            batch: Vec::with_capacity(EVENT_CAP_GLOBAL),
            release_due: false,
            cursor: 0,
            root_in: [[0.0; PERIOD]; 2],
            period: Period {
                start: 0,
                end: 0,
                len: CONTROL_FRAMES,
                beats: 0.0,
                jump: true,
            },
            stats: GraphStats::default(),
        }
    }

    fn pass_through(rate: u32, reason: &'static str) -> Built {
        let route = Route {
            src: Src::RootAudio,
            conv: Conversion::Direct,
            amount: 1.0,
            cross: false,
        };
        let plan = Self::assemble(rate, Vec::new(), Vec::new(), vec![route]);
        Built {
            live: LiveHandle {
                map: ParamMap::new(Vec::new()),
                bank: plan.bank.clone(),
            },
            plan,
            diagnostics: vec![GraphDiag::TooLarge(reason)],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    RootAudio,
    RootNotes,
    Node(usize, u16),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Port(u16),
    Param(u16),
}

enum Loc {
    Root,
    Port(usize, u16),
    Param(usize, u16),
}

pub(super) struct Edge {
    pub wire: u64,
    pub src: Source,
    pub dst: usize,
    target: Target,
    key: String,
    pub conv: Conversion,
    pub amount: f32,
    pub audio: bool,
    edited: bool,
}

pub(super) struct Proto<'r> {
    pub id: u64,
    pub def: &'r ModuleDef,
    pub params: Vec<Param>,
}

struct Resolver<'r> {
    protos: Vec<Proto<'r>>,
    index: BTreeMap<u64, usize>,
    known: BTreeSet<u64>,
}

fn root_port(key: &str) -> Option<PortDesc> {
    let (domain, dir, channels) = match key {
        ROOT_AUDIO_IN => (Domain::Audio, Dir::Out, 2),
        ROOT_NOTES => (Domain::Event, Dir::Out, 1),
        ROOT_AUDIO_OUT => (Domain::Audio, Dir::In, 2),
        _ => return None,
    };
    Some(PortDesc {
        id: ParameterId::new(key).ok()?,
        name: key.into(),
        domain,
        dir,
        unit: Unit::Any,
        channels,
        fallback: false,
    })
}

fn units_clash(a: Unit, b: Unit) -> bool {
    let physical = |unit: Unit| !matches!(unit, Unit::Unitless | Unit::Bipolar | Unit::Any);
    a != b && physical(a) && physical(b)
}

impl<'r> Resolver<'r> {
    fn new(graph: &FlatGraph, registry: &'r ModuleRegistry, diag: &mut Vec<GraphDiag>) -> Self {
        let mut resolver = Self {
            protos: Vec::new(),
            index: BTreeMap::new(),
            known: BTreeSet::new(),
        };
        for node in &graph.nodes {
            if !resolver.known.insert(node.id) {
                continue;
            }
            let Some(def) = registry.module(&node.kind, node.version) else {
                diag.push(GraphDiag::UnknownModule(node.id));
                continue;
            };
            let definitions = def.description.params.definitions();
            let mut params: Vec<Param> = definitions.iter().map(|d| Param::new(d.spec())).collect();
            for (key, value) in &node.params {
                let index = definitions.iter().position(|d| d.id().as_str() == key);
                match index.and_then(|index| params.get_mut(index)) {
                    Some(param) => {
                        if let Ok(value) = Normalized::new(value.clamp(0.0, 1.0) as f32) {
                            param.set_normalized(value);
                        }
                    }
                    None => diag.push(GraphDiag::UnknownKey {
                        node: node.id,
                        key: key.clone(),
                    }),
                }
            }
            resolver.index.insert(node.id, resolver.protos.len());
            resolver.protos.push(Proto {
                id: node.id,
                def,
                params,
            });
        }
        resolver
    }

    fn locate(&self, end: &FlatEnd, wire: u64) -> Result<(PortDesc, Loc), Option<GraphDiag>> {
        let Some(id) = end.node else {
            let error = GraphDiag::BadWire {
                wire,
                error: WireError::UnknownPort,
            };
            return root_port(&end.key)
                .map(|port| (port, Loc::Root))
                .ok_or(Some(error));
        };
        let Some(&at) = self.index.get(&id) else {
            let dangling = !self.known.contains(&id);
            return Err(dangling.then(|| GraphDiag::UnknownKey {
                node: id,
                key: end.key.clone(),
            }));
        };
        let description = &self.protos[at].def.description;
        let unknown = || {
            Some(GraphDiag::UnknownKey {
                node: id,
                key: end.key.clone(),
            })
        };
        let port = description.port(&end.key).ok_or_else(unknown)?;
        let mut explicit = description.ports.iter().take(MAX_MODULE_PORTS);
        let loc = match explicit.position(|p| p.id.as_str() == end.key) {
            Some(index) => Loc::Port(at, index as u16),
            None => {
                let definitions = description.params.definitions();
                let index = definitions.iter().position(|d| d.id().as_str() == end.key);
                let index = index.filter(|&i| i <= usize::from(u16::MAX));
                Loc::Param(at, index.ok_or_else(unknown)? as u16)
            }
        };
        Ok((port, loc))
    }
}

fn resolve_wire(
    wire: &FlatWire,
    resolver: &Resolver<'_>,
    diag: &mut Vec<GraphDiag>,
    edited: bool,
) -> Option<Edge> {
    let ends = (
        resolver.locate(&wire.from, wire.id),
        resolver.locate(&wire.to, wire.id),
    );
    let ((from, from_loc), (to, to_loc)) = match ends {
        (Ok(from), Ok(to)) => (from, to),
        (from, to) => {
            diag.extend(from.err().flatten());
            diag.extend(to.err().flatten());
            return None;
        }
    };
    let conv = match check_wire(&from, &to) {
        Ok(conv) => conv,
        Err(error) => {
            diag.push(GraphDiag::BadWire {
                wire: wire.id,
                error,
            });
            return None;
        }
    };
    if units_clash(from.unit, to.unit) {
        diag.push(GraphDiag::UnitMismatch { wire: wire.id });
    }
    let src = match from_loc {
        Loc::Root if from.id.as_str() == ROOT_NOTES => Source::RootNotes,
        Loc::Root => Source::RootAudio,
        Loc::Port(node, port) => Source::Node(node, port),
        Loc::Param(..) => return None,
    };
    let (dst, target) = match to_loc {
        Loc::Root => (ROOT, Target::Port(0)),
        Loc::Port(node, port) => (node, Target::Port(port)),
        Loc::Param(node, index) => (node, Target::Param(index)),
    };
    let amount = if wire.amount.is_finite() {
        wire.amount.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    Some(Edge {
        wire: wire.id,
        src,
        dst,
        target,
        key: wire.to.key.clone(),
        conv,
        amount,
        audio: from.domain == Domain::Audio && to.domain == Domain::Audio,
        edited,
    })
}

fn cap_fan_in(
    mut edges: Vec<Edge>,
    ids: &[u64],
    diag: &mut Vec<GraphDiag>,
) -> (Vec<Edge>, Option<GraphDiag>) {
    edges.sort_by_key(|edge| (edge.dst, edge.target, edge.wire));
    let mut kept = Vec::with_capacity(edges.len());
    let mut rejected = None;
    let (mut group, mut count) = (None, 0);
    for edge in edges {
        if group == Some((edge.dst, edge.target)) {
            count += 1;
        } else {
            group = Some((edge.dst, edge.target));
            count = 1;
        }
        if count <= MAX_FAN_IN {
            kept.push(edge);
        } else {
            let fan_in = || GraphDiag::FanIn {
                node: ids.get(edge.dst).copied().unwrap_or(ROOT_ID),
                key: edge.key.clone(),
            };
            if count == MAX_FAN_IN + 1 {
                diag.push(fan_in());
            }
            if edge.edited && rejected.is_none() {
                rejected = Some(fan_in());
            }
        }
    }
    (kept, rejected)
}

fn dependency(edge: &Edge) -> Option<(usize, usize)> {
    match edge.src {
        Source::Node(from, _) if edge.dst != ROOT => Some((from, edge.dst)),
        _ => None,
    }
}

fn between(edges: &[Edge]) -> Vec<(usize, usize)> {
    edges.iter().filter_map(dependency).collect()
}

pub(crate) fn reaches<N: Copy + Ord>(
    start: N,
    target: N,
    mut successors: impl FnMut(N, &mut Vec<N>),
) -> bool {
    let mut todo = vec![start];
    let mut visited = BTreeSet::new();
    while let Some(node) = todo.pop() {
        if node == target {
            return true;
        }
        if visited.insert(node) {
            successors(node, &mut todo);
        }
    }
    false
}

pub(super) fn kahn(ids: &[u64], alive: &[bool], links: &[(usize, usize)]) -> Vec<usize> {
    let mut indegree = vec![0usize; ids.len()];
    for &(from, to) in links {
        if alive[from] && alive[to] {
            indegree[to] += 1;
        }
    }
    let (mut order, mut done) = (Vec::new(), vec![false; ids.len()]);
    let ready = |done: &[bool], indegree: &[usize]| {
        (0..ids.len())
            .filter(|&n| alive[n] && !done[n] && indegree[n] == 0)
            .min_by_key(|&n| ids[n])
    };
    while let Some(next) = ready(&done, &indegree) {
        done[next] = true;
        order.push(next);
        for &(from, to) in links {
            if from == next && alive[to] {
                indegree[to] -= 1;
            }
        }
    }
    order
}

fn plan_order(
    ids: &[u64],
    links: &[(usize, usize)],
    diag: &mut Vec<GraphDiag>,
) -> (Vec<usize>, Vec<bool>) {
    let mut alive = vec![true; ids.len()];
    let order = kahn(ids, &alive, links);
    if order.len() == ids.len() {
        return (order, alive);
    }
    let mut stuck: Vec<bool> = (0..ids.len()).map(|n| !order.contains(&n)).collect();
    loop {
        let sinks: Vec<usize> = (0..ids.len())
            .filter(|&n| stuck[n] && !links.iter().any(|&(from, to)| from == n && stuck[to]))
            .collect();
        if sinks.is_empty() {
            break;
        }
        for n in sinks {
            stuck[n] = false;
        }
    }
    let mut cycle: Vec<u64> = (0..ids.len())
        .filter(|&n| stuck[n])
        .map(|n| ids[n])
        .collect();
    cycle.sort_unstable();
    diag.push(GraphDiag::Cycle(cycle));
    for (flag, &gone) in alive.iter_mut().zip(&stuck) {
        *flag = !gone;
    }
    (kahn(ids, &alive, links), alive)
}

fn make_node(
    proto: &Proto<'_>,
    rate: u32,
    site: &Site<'_>,
    edges: &[&Edge],
    wiring: &mut Wiring,
    assets: &[(&'static str, Arc<Pcm>)],
) -> Node {
    let Site {
        at,
        slot0,
        voice,
        pos,
        layout,
    } = *site;
    let description = &proto.def.description;
    let definitions = description.params.definitions();
    let mut wired = [false; MAX_MODULE_PORTS];
    for edge in edges {
        if let Target::Port(port) = edge.target {
            if let Some(flag) = wired.get_mut(usize::from(port)) {
                *flag = true;
            }
        }
    }
    let ports: Box<[PortInfo]> = description
        .ports
        .iter()
        .take(MAX_MODULE_PORTS)
        .map(|port| PortInfo {
            domain: port.domain,
            dir: port.dir,
            fallback: if port.fallback {
                definitions.iter().position(|d| d.id() == &port.id)
            } else {
                None
            }
            .map(|index| index as u16),
        })
        .collect();
    let actual: Vec<f32> = proto
        .params
        .iter()
        .map(|param| param.spec().denormalize(param.normalized()))
        .collect();
    let first_audio = |dir: Dir| {
        let mut audio = description.ports.iter().take(MAX_MODULE_PORTS);
        audio.position(|port| port.dir == dir && port.domain == Domain::Audio)
    };
    let reduce = (description.caps.scope == ScopeCap::Reduce)
        .then(|| first_audio(Dir::In).zip(first_audio(Dir::Out)))
        .flatten()
        .map(|(input, output)| (input as u16, output as u16));
    let build = Build {
        rate,
        values: &actual,
        instance: proto.id,
        voice: voice.map_or(0, |voice| voice.voice),
        assets,
    };
    let module = reduce.is_none().then(|| (proto.def.build)(&build));
    let audio = description.ports.iter().any(|p| p.domain == Domain::Audio);
    let limit = event_limit(voice.is_some());
    let (mut routes, mut sinks) = (Vec::new(), Vec::new());
    let mut route_spans = [(0, 0); MAX_MODULE_PORTS];
    let mut sink_spans = vec![(0, 0); actual.len()];
    for edge in edges {
        let (spans, list) = match edge.target {
            Target::Param(index) => (sink_spans.get_mut(usize::from(index)), &mut sinks),
            Target::Port(port) => {
                let events =
                    ports.get(usize::from(port)).map(|info| info.domain) == Some(Domain::Event);
                if events {
                    site.wire_events(edge, port, wiring);
                    if audio && wiring.watch.last() != Some(&(at as u32, port)) {
                        wiring.watch.push((at as u32, port));
                    }
                    continue;
                }
                (route_spans.get_mut(usize::from(port)), &mut routes)
            }
        };
        if let Some(span) = spans {
            if span.0 == span.1 {
                span.0 = list.len();
            }
            layout.routes(edge, pos, voice, list);
            span.1 = list.len();
        }
    }
    Node {
        id: proto.id,
        kind: description.kind,
        version: description.version,
        module,
        audio,
        reduce,
        voice,
        inputs: Box::new(std::array::from_fn(|i| {
            let port = description.ports.get(i).filter(|p| p.dir == Dir::In);
            InPort::new(port, wired[i], limit)
        })),
        outputs: Box::new(std::array::from_fn(|i| {
            OutPort::new(
                description.ports.get(i).filter(|p| p.dir == Dir::Out),
                limit,
            )
        })),
        ports,
        params: actual.iter().map(|&to| Slope { from: to, to }).collect(),
        slot0,
        routes: routes.into_boxed_slice(),
        route_spans,
        sinks: sinks.into_boxed_slice(),
        sink_spans: sink_spans.into_boxed_slice(),
    }
}

pub(crate) struct PreparedGraph<'a> {
    graph: &'a FlatGraph,
    resolver: Resolver<'a>,
    diagnostics: Vec<GraphDiag>,
    layout: Layout,
    edges: Vec<Edge>,
    order: Vec<usize>,
    pos: Vec<usize>,
    total: usize,
    state_bytes: u64,
}

impl GraphPlan {
    pub(crate) fn check_wires(
        graph: &FlatGraph,
        registry: &ModuleRegistry,
        edited: &[usize],
    ) -> Result<(), GraphDiag> {
        if edited.is_empty() {
            return Ok(());
        }
        let mut diagnostics = Vec::new();
        let resolver = Resolver::new(graph, registry, &mut diagnostics);
        let mut edges = Vec::new();
        for (index, wire) in graph.wires.iter().enumerate() {
            let edited = edited.binary_search(&index).is_ok();
            diagnostics.clear();
            let edge = resolve_wire(wire, &resolver, &mut diagnostics, edited);
            if edited && edge.is_none() {
                return Err(diagnostics.pop().unwrap_or(GraphDiag::BadWire {
                    wire: wire.id,
                    error: WireError::UnknownPort,
                }));
            }
            edges.extend(edge);
        }
        let ids: Vec<u64> = resolver.protos.iter().map(|proto| proto.id).collect();
        let (edges, rejected) = cap_fan_in(edges, &ids, &mut diagnostics);
        if let Some(rejected) = rejected {
            return Err(rejected);
        }
        let links = between(&edges);
        diagnostics.clear();
        let (_, alive) = plan_order(&ids, &links, &mut diagnostics);
        let Some(cycle) = diagnostics.pop() else {
            return Ok(());
        };
        let mut outgoing = vec![Vec::new(); ids.len()];
        for (from, to) in links {
            outgoing[from].push(to);
        }
        for (from, to) in edges
            .iter()
            .filter(|edge| edge.edited)
            .filter_map(dependency)
        {
            if !alive[from]
                && !alive[to]
                && reaches(to, from, |at, todo| todo.extend(&outgoing[at]))
            {
                return Err(cycle);
            }
        }
        Ok(())
    }

    pub fn build(graph: &FlatGraph, registry: &ModuleRegistry, rate: u32) -> Built {
        match Self::prepare_build(graph, registry) {
            Ok(prepared) => prepared.build(rate),
            Err(reason) => Self::pass_through(rate, reason),
        }
    }

    pub(crate) fn prepare_build<'a>(
        graph: &'a FlatGraph,
        registry: &'a ModuleRegistry,
    ) -> Result<PreparedGraph<'a>, &'static str> {
        if graph.nodes.len() > MAX_PLAN_NODES {
            return Err("nodes");
        }
        if graph.wires.len() > MAX_PLAN_WIRES {
            return Err("wires");
        }
        let mut diagnostics = Vec::new();
        let resolver = Resolver::new(graph, registry, &mut diagnostics);
        let state_bytes: u64 = (resolver.protos.iter())
            .map(|proto| u64::from(proto.def.description.caps.state_bytes))
            .sum();
        if state_bytes > MAX_PLAN_BYTES {
            return Err("bytes");
        }
        let ids: Vec<u64> = resolver.protos.iter().map(|proto| proto.id).collect();
        let edges = graph
            .wires
            .iter()
            .filter_map(|wire| resolve_wire(wire, &resolver, &mut diagnostics, false))
            .collect();
        let (edges, _) = cap_fan_in(edges, &ids, &mut diagnostics);
        let (_, alive) = plan_order(&ids, &between(&edges), &mut diagnostics);
        let edges: Vec<Edge> = (edges.into_iter())
            .filter(|edge| edge.dst == ROOT || alive[edge.dst])
            .filter(|edge| !matches!(edge.src, Source::Node(from, _) if !alive[from]))
            .collect();
        let (layout, edges) = infer(&resolver.protos, &alive, edges, &mut diagnostics);
        let order = kahn(&ids, &alive, &between(&edges));
        let mut pos = vec![usize::MAX; ids.len()];
        let (mut total, mut expanded_state_bytes) = (0, 0u64);
        for &proto in &order {
            let caps = resolver.protos[proto].def.description.caps;
            let copies = layout.count(proto);
            pos[proto] = total;
            total += copies;
            expanded_state_bytes += copies as u64 * u64::from(caps.state_bytes);
        }
        if total > MAX_PLAN_COST {
            return Err("cost");
        }
        if expanded_state_bytes > MAX_PLAN_BYTES {
            return Err("bytes");
        }
        Ok(PreparedGraph {
            graph,
            resolver,
            diagnostics,
            layout,
            edges,
            order,
            pos,
            total,
            state_bytes: expanded_state_bytes,
        })
    }
}

impl PreparedGraph<'_> {
    pub(crate) fn build(self, rate: u32) -> Built {
        self.build_with_assets(rate, &AssetBindings::new())
    }

    pub(crate) fn asset_slots(&self) -> impl Iterator<Item = (u64, &'static str)> + '_ {
        self.order.iter().flat_map(|&index| {
            let proto = &self.resolver.protos[index];
            proto
                .def
                .description
                .asset_slots
                .iter()
                .map(move |&slot| (proto.id, slot))
        })
    }

    pub(crate) fn build_with_assets(self, rate: u32, assets: &AssetBindings) -> Built {
        let Self {
            graph,
            resolver,
            mut diagnostics,
            layout,
            edges,
            order,
            pos,
            total,
            ..
        } = self;
        let (mut nodes, mut slots) = (Vec::with_capacity(total), Vec::new());
        let mut wiring = Wiring::default();
        for &index in &order {
            let mine: Vec<&Edge> = edges.iter().filter(|edge| edge.dst == index).collect();
            let proto = &resolver.protos[index];
            let bound = assets.get(&proto.id).map_or(&[][..], Vec::as_slice);
            let region = layout.region_of(index);
            for voice in 0..layout.count(index) {
                let site = Site {
                    at: nodes.len(),
                    slot0: slots.len(),
                    voice: region.map(|region| VoiceAt {
                        region,
                        voice: voice as u16,
                    }),
                    pos: &pos,
                    layout: &layout,
                };
                nodes.push(make_node(proto, rate, &site, &mine, &mut wiring, bound));
            }
            slots.extend(proto.params.iter().map(|&param| Slot::new(param)));
        }
        let mut sink = Vec::new();
        for edge in edges.iter().filter(|edge| edge.dst == ROOT) {
            layout.routes(edge, &pos, None, &mut sink);
        }
        let mut entries = Vec::new();
        for &index in &order {
            let Some(node) = nodes.get(pos[index]) else {
                continue;
            };
            let definitions = resolver.protos[index].def.description.params.definitions();
            for (i, definition) in definitions.iter().enumerate().filter(|(_, d)| d.is_live()) {
                let key = Box::<str>::from(definition.id().as_str());
                entries.push((node.id, key, (node.slot0 + i) as u32));
            }
        }
        for (exposed, leaf) in &graph.aliases {
            let Some(&index) = resolver.index.get(&leaf.node) else {
                if !resolver.known.contains(&leaf.node) {
                    diagnostics.push(GraphDiag::UnknownKey {
                        node: leaf.node,
                        key: leaf.key.clone(),
                    });
                }
                continue;
            };
            let definitions = resolver.protos[index].def.description.params.definitions();
            let found = definitions.iter().position(|d| d.id().as_str() == leaf.key);
            match (found, nodes.get(pos[index])) {
                (Some(i), Some(node)) if definitions[i].is_live() => {
                    entries.push((
                        exposed.node,
                        exposed.key.as_str().into(),
                        (node.slot0 + i) as u32,
                    ));
                }
                (None, Some(_)) => diagnostics.push(GraphDiag::UnknownKey {
                    node: leaf.node,
                    key: leaf.key.clone(),
                }),
                _ => {}
            }
        }
        let regions = open_regions(&resolver.protos, &layout, &order, &pos, &wiring.inputs);
        let mut plan = GraphPlan::assemble(rate, nodes, slots, sink);
        plan.notes = wiring.notes.into_boxed_slice();
        plan.links = wiring.links.into_boxed_slice();
        plan.watch = wiring.watch.into_boxed_slice();
        plan.alloc = wiring.alloc.into_boxed_slice();
        plan.regions = regions.into_boxed_slice();
        Built {
            live: LiveHandle {
                map: ParamMap::new(entries),
                bank: plan.bank.clone(),
            },
            plan,
            diagnostics,
        }
    }
}
