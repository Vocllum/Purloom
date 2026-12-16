mod memory;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_devices::modulator::CONTROL_FRAMES;
use purloom_devices::{
    check_port_wire, check_wire, Build, Conversion, Dir, Domain, Event, EventBuf, FeedbackDomain,
    FeedbackPair, ModuleDef, ModuleDescriptor, ModuleOrigin, ModuleRegistry, ModuleRuntime,
    Normalized, Param, ParameterId, PortDesc, PortSchema, ScopeCap, SignalConversion, Slope, Unit,
    WireError, MAX_MODULE_PORTS,
};

use super::flat::{FlatEnd, FlatGraph, FlatWire, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES};
use super::params::{LiveHandle, ParamBank, ParamMap, Slot};
use super::regions::{infer, open_regions, Layout, RouteAlloc, Site, Wiring};
use super::scc::{analyze_cycles, CycleAnalysis};
use super::voices::{AllocLink, Region, VoiceAt};
use super::{
    EVENT_CAP_GLOBAL, EVENT_CAP_VOICE, MAX_FAN_IN, MAX_PLAN_BYTES, MAX_PLAN_COST, MAX_PLAN_NODES,
    MAX_PLAN_WIRES,
};
use crate::pdc::{
    solve_dag_pdc, BypassPolicy, DagPdcEdge, GraphCompileSummary, NodeCompileSummary,
    MAX_PDC_FRAMES,
};
use crate::pdc_delay::PdcDelay;

pub(super) const PERIOD: usize = CONTROL_FRAMES as usize;
const ROOT_ID: u64 = u64::MAX;
const ROOT: usize = usize::MAX;

pub(crate) type AssetBindings = BTreeMap<u64, Vec<(&'static str, Arc<Pcm>)>>;

fn event_input_capacity(limit: usize) -> usize {
    let scratch = if limit == EVENT_CAP_VOICE {
        super::voices::ATTACK_LANES
    } else {
        0
    };
    limit + 1 + scratch
}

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
    pub audio_rate_mod: bool,
    pub temporal_block: Option<u32>,
    pub temporal_sample: Option<u32>,
    pub pdc_delay: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) enum TemporalTarget {
    Block(u32),
    Sample(u32),
}

pub(super) struct TemporalBlockBuf {
    pub src_node: u32,
    pub src_port: u16,
    pub src_id: u64,
    pub dst_id: u64,
    pub is_control: bool,
    pub read_audio: [[f32; PERIOD]; 2],
    pub write_audio: [[f32; PERIOD]; 2],
    pub read_control: f32,
    pub write_control: f32,
}

impl TemporalBlockBuf {
    pub(super) fn new(
        src_node: u32,
        src_port: u16,
        src_id: u64,
        dst_id: u64,
        is_control: bool,
    ) -> Self {
        Self {
            src_node,
            src_port,
            src_id,
            dst_id,
            is_control,
            read_audio: [[0.0; PERIOD]; 2],
            write_audio: [[0.0; PERIOD]; 2],
            read_control: 0.0,
            write_control: 0.0,
        }
    }

    pub(super) fn reset(&mut self) {
        self.read_audio = [[0.0; PERIOD]; 2];
        self.write_audio = [[0.0; PERIOD]; 2];
        self.read_control = 0.0;
        self.write_control = 0.0;
    }

    pub(super) fn adopt(&mut self, previous: &mut Self) -> bool {
        if self.src_id != previous.src_id
            || self.dst_id != previous.dst_id
            || self.src_port != previous.src_port
        {
            return false;
        }
        self.read_audio = previous.read_audio;
        self.write_audio = previous.write_audio;
        self.read_control = previous.read_control;
        self.write_control = previous.write_control;
        true
    }
}

pub(super) struct TemporalSampleBuf {
    pub src_node: u32,
    pub src_port: u16,
    pub src_id: u64,
    pub dst_id: u64,
    pub prev_audio: [f32; 2],
    pub prev_control: f32,
}

impl TemporalSampleBuf {
    pub(super) fn new(src_node: u32, src_port: u16, src_id: u64, dst_id: u64) -> Self {
        Self {
            src_node,
            src_port,
            src_id,
            dst_id,
            prev_audio: [0.0; 2],
            prev_control: 0.0,
        }
    }

    pub(super) fn reset(&mut self) {
        self.prev_audio = [0.0; 2];
        self.prev_control = 0.0;
    }

    pub(super) fn adopt(&mut self, previous: &mut Self) -> bool {
        if self.src_id != previous.src_id
            || self.dst_id != previous.dst_id
            || self.src_port != previous.src_port
        {
            return false;
        }
        self.prev_audio = previous.prev_audio;
        self.prev_control = previous.prev_control;
        true
    }
}

pub(super) enum ExecUnit {
    Block { node: usize },
    SampleNode { node: usize },
    SampleScc { nodes: Box<[usize]> },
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
    pub audio_rate_mod: bool,
    pub reduce: Option<(u16, u16)>,
    pub voice: Option<VoiceAt>,
    pub ports: Box<[PortInfo]>,
    pub inputs: Box<[InPort; MAX_MODULE_PORTS]>,
    pub outputs: Box<[OutPort; MAX_MODULE_PORTS]>,
    pub params: Box<[Slope]>,
    pub period_params: Box<[Slope]>,
    pub slot0: usize,
    pub routes: Box<[Route]>,
    pub route_spans: [(usize, usize); MAX_MODULE_PORTS],
    pub sinks: Box<[Route]>,
    pub sink_spans: Box<[(usize, usize)]>,
    pub temporal_writes: Box<[(u16, TemporalTarget)]>,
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
    pub(super) node_order: Box<[u32]>,
    pub(super) slots: Box<[Slot]>,
    pub(super) bank: Arc<ParamBank>,
    pub(super) sink: Box<[Route]>,
    pub(super) sink_in: InPort,
    pub(super) notes: Box<[(u32, u16)]>,
    pub(super) links: Box<[Link]>,
    pub(super) watch: Box<[(u32, u16)]>,
    pub(super) regions: Box<[Region]>,
    pub(super) region_order: Box<[u32]>,
    pub(super) alloc: Box<[AllocLink]>,
    pub(super) exec_units: Box<[ExecUnit]>,
    pub(super) has_sample_exec: bool,
    pub(super) temporal_blocks: Box<[TemporalBlockBuf]>,
    pub(super) temporal_block_order: Box<[u32]>,
    pub(super) temporal_samples: Box<[TemporalSampleBuf]>,
    pub(super) temporal_sample_order: Box<[u32]>,
    pub(super) pdc_delays: Box<[PdcDelay]>,
    pub(super) pdc_keys: Box<[(u64, u64, u32)]>,
    pub(super) pdc_order: Box<[u32]>,
    pub(super) root_in_delay: Option<PdcDelay>,
    pub(super) pdc_latency_frames: u32,
    pub(super) summary: GraphCompileSummary,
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
            queue: Vec::with_capacity(if events {
                event_input_capacity(limit)
            } else {
                0
            }),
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

    pub fn latency_samples(&self) -> u32 {
        self.pdc_latency_frames
    }

    pub fn summary(&self) -> &GraphCompileSummary {
        &self.summary
    }

    fn assemble(rate: u32, nodes: Vec<Node>, slots: Vec<Slot>, sink: Vec<Route>) -> Self {
        Self {
            rate,
            bank: Arc::new(ParamBank::new(slots.len())),
            nodes: nodes.into_boxed_slice(),
            node_order: Box::default(),
            slots: slots.into_boxed_slice(),
            sink: sink.into_boxed_slice(),
            sink_in: InPort::new(root_port(ROOT_AUDIO_OUT).as_ref(), false, EVENT_CAP_GLOBAL),
            notes: Box::default(),
            links: Box::default(),
            watch: Box::default(),
            regions: Box::default(),
            region_order: Box::default(),
            alloc: Box::default(),
            exec_units: Box::default(),
            has_sample_exec: false,
            temporal_blocks: Box::default(),
            temporal_block_order: Box::default(),
            temporal_samples: Box::default(),
            temporal_sample_order: Box::default(),
            pdc_delays: Box::default(),
            pdc_keys: Box::default(),
            pdc_order: Box::default(),
            root_in_delay: None,
            pdc_latency_frames: 0,
            summary: GraphCompileSummary::default(),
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
            audio_rate_mod: false,
            temporal_block: None,
            temporal_sample: None,
            pdc_delay: None,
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
    pub src_node_id: u64,
    pub dst: usize,
    target: Target,
    key: String,
    pub conv: Conversion,
    pub amount: f32,
    pub audio: bool,
    pub audio_rate_mod: bool,
    pub temporal: Option<FeedbackDomain>,
    pub bypass_latency: u32,
    pub pdc_delay: u32,
    edited: bool,
}

pub(super) struct Proto<'r> {
    pub id: u64,
    pub def: &'r ModuleDef,
    pub descriptor: ModuleDescriptor,
    pub params: Vec<Param>,
    pub is_sample_cut: bool,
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
            let descriptor = def.description.descriptor(ModuleOrigin::BuiltinModule);
            let is_sample_cut = descriptor.is_cycle_cut()
                && params
                    .first()
                    .is_some_and(|p| p.spec().denormalize(p.normalized()) < 0.5);
            resolver.index.insert(node.id, resolver.protos.len());
            resolver.protos.push(Proto {
                id: node.id,
                def,
                descriptor,
                params,
                is_sample_cut,
            });
        }
        resolver
    }

    fn locate(
        &self,
        end: &FlatEnd,
        wire: u64,
    ) -> Result<(PortDesc, PortSchema, Loc), Option<GraphDiag>> {
        let Some(id) = end.node else {
            let error = GraphDiag::BadWire {
                wire,
                error: WireError::UnknownPort,
            };
            return root_port(&end.key)
                .map(|port| {
                    let schema = PortSchema::from_desc(&port);
                    (port, schema, Loc::Root)
                })
                .ok_or(Some(error));
        };
        let Some(&at) = self.index.get(&id) else {
            let dangling = !self.known.contains(&id);
            return Err(dangling.then(|| GraphDiag::UnknownKey {
                node: id,
                key: end.key.clone(),
            }));
        };
        let proto = &self.protos[at];
        let description = &proto.def.description;
        let unknown = || {
            Some(GraphDiag::UnknownKey {
                node: id,
                key: end.key.clone(),
            })
        };
        let port = description.port(&end.key).ok_or_else(unknown)?;
        let schema = proto
            .descriptor
            .port(&end.key)
            .unwrap_or_else(|| PortSchema::from_desc(&port));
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
        Ok((port, schema, loc))
    }
}

fn resolve_wire(
    wire: &FlatWire,
    resolver: &Resolver<'_>,
    diag: &mut Vec<GraphDiag>,
    edited: bool,
    bypass_latency: u32,
) -> Option<Edge> {
    let ends = (
        resolver.locate(&wire.from, wire.id),
        resolver.locate(&wire.to, wire.id),
    );
    let ((from, from_schema, from_loc), (to, to_schema, to_loc)) = match ends {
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
    let audio_rate_mod = check_port_wire(&from_schema, &to_schema)
        .is_ok_and(|compat| compat.conversion == SignalConversion::AudioRateMod);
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
        src_node_id: wire.from.node.unwrap_or(ROOT_ID),
        dst,
        target,
        key: wire.to.key.clone(),
        conv,
        amount,
        audio: from.domain == Domain::Audio && to.domain == Domain::Audio,
        audio_rate_mod,
        temporal: None,
        bypass_latency,
        pdc_delay: 0,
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

fn between_acyclic(edges: &[Edge]) -> Vec<(usize, usize)> {
    edges
        .iter()
        .filter(|edge| edge.temporal.is_none())
        .filter_map(dependency)
        .collect()
}

fn condensed_kahn(
    ids: &[u64],
    alive: &[bool],
    acyclic_links: &[(usize, usize)],
    node_scc: &[Option<u16>],
    sample_sccs: &[Vec<usize>],
) -> Vec<usize> {
    if sample_sccs.is_empty() {
        return kahn(ids, alive, acyclic_links);
    }
    let n = ids.len();
    let mut unit_of = vec![usize::MAX; n];
    let mut unit_keys = Vec::new();
    let mut unit_members: Vec<Vec<usize>> = Vec::new();

    for (scc_id, members) in sample_sccs.iter().enumerate() {
        let alive_members: Vec<usize> = members.iter().copied().filter(|&u| alive[u]).collect();
        if alive_members.is_empty() {
            continue;
        }
        let unit_idx = unit_keys.len();
        let min_key = alive_members.iter().map(|&u| ids[u]).min().unwrap_or(0);
        for &u in &alive_members {
            unit_of[u] = unit_idx;
        }
        unit_keys.push(min_key);
        unit_members.push(alive_members);
        let _ = scc_id;
    }
    for u in 0..n {
        if alive[u] && node_scc[u].is_none() && unit_of[u] == usize::MAX {
            let unit_idx = unit_keys.len();
            unit_of[u] = unit_idx;
            unit_keys.push(ids[u]);
            unit_members.push(vec![u]);
        }
    }

    let mut unit_links = Vec::new();
    for &(from, to) in acyclic_links {
        if alive[from] && alive[to] {
            let uf = unit_of[from];
            let ut = unit_of[to];
            if uf != ut && uf != usize::MAX && ut != usize::MAX && !unit_links.contains(&(uf, ut)) {
                unit_links.push((uf, ut));
            }
        }
    }
    let unit_alive = vec![true; unit_keys.len()];
    let unit_order = kahn(&unit_keys, &unit_alive, &unit_links);
    let mut order = Vec::with_capacity(n);
    for unit_idx in unit_order {
        order.extend_from_slice(&unit_members[unit_idx]);
    }
    order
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

#[allow(clippy::too_many_arguments)]
fn make_node(
    proto: &Proto<'_>,
    module: Option<Box<dyn ModuleRuntime>>,
    reduce: Option<(u16, u16)>,
    site: &Site<'_>,
    edges: &[&Edge],
    wiring: &mut Wiring,
    alloc: &mut RouteAlloc,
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
    let audio = description.ports.iter().any(|p| p.domain == Domain::Audio);
    let limit = event_limit(voice.is_some());
    let (mut routes, mut sinks) = (Vec::new(), Vec::new());
    let mut route_spans = [(0, 0); MAX_MODULE_PORTS];
    let mut sink_spans = vec![(0, 0); actual.len()];
    let mut audio_rate_mod = false;
    for edge in edges {
        audio_rate_mod |= edge.audio_rate_mod;
        let (spans, list, is_control) = match edge.target {
            Target::Param(index) => (sink_spans.get_mut(usize::from(index)), &mut sinks, true),
            Target::Port(port) => {
                let domain = ports.get(usize::from(port)).map(|info| info.domain);
                if domain == Some(Domain::Event) {
                    site.wire_events(edge, port, wiring);
                    if audio && wiring.watch.last() != Some(&(at as u32, port)) {
                        wiring.watch.push((at as u32, port));
                    }
                    continue;
                }
                (
                    route_spans.get_mut(usize::from(port)),
                    &mut routes,
                    domain == Some(Domain::Control),
                )
            }
        };
        if let Some(span) = spans {
            if span.0 == span.1 {
                span.0 = list.len();
            }
            layout.routes(edge, pos, voice, (proto.id, is_control), list, alloc);
            span.1 = list.len();
        }
    }
    let initial_slopes: Box<[Slope]> = actual.iter().map(|&to| Slope { from: to, to }).collect();
    Node {
        id: proto.id,
        kind: description.kind,
        version: description.version,
        module,
        audio,
        audio_rate_mod,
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
        params: initial_slopes.clone(),
        period_params: initial_slopes,
        slot0,
        routes: routes.into_boxed_slice(),
        route_spans,
        sinks: sinks.into_boxed_slice(),
        sink_spans: sink_spans.into_boxed_slice(),
        temporal_writes: Box::default(),
    }
}

fn solve_graph_pdc(
    proto_count: usize,
    alive: &[bool],
    intrinsic_proto: &[u32],
    edges: &mut [Edge],
) -> (u32, u32, Vec<u32>, Vec<u32>, bool) {
    let root_in = proto_count;
    let mut intrinsic = vec![0u32; proto_count + 1];
    for p in 0..proto_count {
        if alive[p] {
            intrinsic[p] = intrinsic_proto[p];
        }
    }
    let sink = proto_count + 1;
    let mut pdc_edges = Vec::new();
    let mut edge_indices = Vec::new();
    for (idx, edge) in edges.iter().enumerate() {
        if edge.temporal.is_some() {
            continue;
        }
        let include = edge.audio
            || (edge.dst == ROOT && matches!(edge.src, Source::Node(..)))
            || edge.bypass_latency > 0;
        if !include {
            continue;
        }
        let from = match edge.src {
            Source::Node(p, _) if alive[p] => p,
            Source::RootAudio => root_in,
            _ => continue,
        };
        let to = if edge.dst == ROOT {
            sink
        } else if alive[edge.dst] {
            edge.dst
        } else {
            continue;
        };
        edge_indices.push(idx);
        pdc_edges.push(DagPdcEdge {
            from,
            to,
            extra_latency: edge.bypass_latency,
        });
    }
    if pdc_edges.is_empty() {
        for edge in edges.iter_mut() {
            edge.pdc_delay = 0;
        }
        return (0, 0, vec![0; proto_count], vec![0; proto_count], false);
    }
    let mut can_be_root = vec![false; proto_count + 1];
    can_be_root[..proto_count].copy_from_slice(alive);
    can_be_root[root_in] = true;
    let solved = solve_dag_pdc(proto_count + 1, &intrinsic, &pdc_edges, &can_be_root);
    let mut exceeded = solved.exceeded;
    let mut proto_pdc_delay = vec![0u32; proto_count];
    for (pdc_idx, &edge_idx) in edge_indices.iter().enumerate() {
        let edge = &mut edges[edge_idx];
        let align = match edge.src {
            Source::Node(p, _) => solved.root_align[p],
            Source::RootAudio => 0,
            _ => 0,
        };
        let d = align.saturating_add(solved.edge_delays[pdc_idx]);
        if d > MAX_PDC_FRAMES {
            exceeded = true;
        }
        edge.pdc_delay = d;
        if let Source::Node(p, _) = edge.src {
            proto_pdc_delay[p] = proto_pdc_delay[p].max(d);
        }
    }
    for (dst, &align) in proto_pdc_delay
        .iter_mut()
        .zip(&solved.root_align[..proto_count])
    {
        *dst = (*dst).max(align);
    }
    let root_in_align = solved.root_align[root_in];
    let downstream = solved.downstream[..proto_count].to_vec();
    (
        solved.total_latency,
        root_in_align,
        proto_pdc_delay,
        downstream,
        exceeded,
    )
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
    alive: Vec<bool>,
    ids: Vec<u64>,
    analysis: CycleAnalysis,
    bypass_policy: BypassPolicy,
    root_in_align: u32,
}

fn run_cycle_analysis(resolver: &Resolver<'_>, ids: &[u64], edges: &mut [Edge]) -> CycleAnalysis {
    let links: Vec<Option<(usize, usize)>> = edges.iter().map(dependency).collect();
    let analysis = analyze_cycles(
        ids,
        &links,
        |p| resolver.protos[p].descriptor.is_cycle_cut(),
        |p| resolver.protos[p].is_sample_cut,
        |e| edges[e].audio_rate_mod,
    );
    for (edge, &temporal) in edges.iter_mut().zip(&analysis.edge_temporal) {
        edge.temporal = temporal;
    }
    analysis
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
            let edge = resolve_wire(wire, &resolver, &mut diagnostics, edited, 0);
            if edited && edge.is_none() {
                return Err(diagnostics.pop().unwrap_or(GraphDiag::BadWire {
                    wire: wire.id,
                    error: WireError::UnknownPort,
                }));
            }
            edges.extend(edge);
        }
        let ids: Vec<u64> = resolver.protos.iter().map(|proto| proto.id).collect();
        let (mut edges, rejected) = cap_fan_in(edges, &ids, &mut diagnostics);
        if let Some(rejected) = rejected {
            return Err(rejected);
        }
        let analysis = run_cycle_analysis(&resolver, &ids, &mut edges);
        if analysis.uncut_cycle_ids.is_empty() {
            return Ok(());
        }
        let cycle = GraphDiag::Cycle(analysis.uncut_cycle_ids);
        let alive = &analysis.alive;
        let links = between_acyclic(&edges);
        let mut outgoing = vec![Vec::new(); ids.len()];
        for (from, to) in links {
            outgoing[from].push(to);
        }
        for (from, to) in edges
            .iter()
            .filter(|edge| edge.edited && edge.temporal.is_none())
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
        static EMPTY: BTreeMap<u64, u32> = BTreeMap::new();
        Self::prepare_build_with_policy(
            graph,
            registry,
            &EMPTY,
            BypassPolicy::LatencyPreservingBypass,
        )
    }

    pub(crate) fn prepare_build_with_policy<'a>(
        graph: &'a FlatGraph,
        registry: &'a ModuleRegistry,
        bypass_latencies: &BTreeMap<u64, u32>,
        bypass_policy: BypassPolicy,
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
            .filter_map(|wire| {
                let lat = if bypass_policy == BypassPolicy::LatencyPreservingBypass {
                    bypass_latencies.get(&wire.id).copied().unwrap_or(0)
                } else {
                    0
                };
                resolve_wire(wire, &resolver, &mut diagnostics, false, lat)
            })
            .collect();
        let (mut edges, _) = cap_fan_in(edges, &ids, &mut diagnostics);
        let mut analysis = run_cycle_analysis(&resolver, &ids, &mut edges);
        if !analysis.uncut_cycle_ids.is_empty() {
            diagnostics.push(GraphDiag::Cycle(std::mem::take(
                &mut analysis.uncut_cycle_ids,
            )));
        }
        let alive = analysis.alive.clone();
        let edges: Vec<Edge> = (edges.into_iter())
            .filter(|edge| edge.dst == ROOT || alive[edge.dst])
            .filter(|edge| !matches!(edge.src, Source::Node(from, _) if !alive[from]))
            .collect();
        let (layout, mut edges) = infer(&resolver.protos, &alive, edges, &mut diagnostics);
        let acyclic_links = between_acyclic(&edges);
        let order = condensed_kahn(
            &ids,
            &alive,
            &acyclic_links,
            &analysis.node_scc,
            &analysis.sample_sccs,
        );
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
        let intrinsic_proto: Vec<u32> = resolver
            .protos
            .iter()
            .map(|proto| proto.descriptor.latency_samples)
            .collect();
        let (_, root_in_align, _, _, exceeded) =
            solve_graph_pdc(ids.len(), &alive, &intrinsic_proto, &mut edges);
        if exceeded {
            return Err("latency");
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
            alive,
            ids,
            analysis,
            bypass_policy,
            root_in_align,
        })
    }
}

impl PreparedGraph<'_> {
    pub(crate) fn build(self, rate: u32) -> Built {
        self.build_with_assets(rate, &AssetBindings::new())
    }

    pub(crate) fn global_node_index(&self, id: u64) -> Option<u16> {
        let &proto = self.resolver.index.get(&id)?;
        if !self.alive[proto] || self.layout.region_of(proto).is_some() {
            return None;
        }
        u16::try_from(self.pos[proto]).ok()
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
            mut edges,
            order,
            pos,
            total,
            state_bytes,
            alive,
            ids,
            analysis,
            bypass_policy,
            ..
        } = self;

        // Build module runtimes first so runtime latency_samples() participates in PDC.
        type BuiltModuleSlot = (Option<Box<dyn ModuleRuntime>>, Option<(u16, u16)>);
        let mut built_modules: Vec<Vec<BuiltModuleSlot>> =
            (0..resolver.protos.len()).map(|_| Vec::new()).collect();
        let mut runtime_proto_latency: Vec<u32> = resolver
            .protos
            .iter()
            .map(|proto| proto.descriptor.latency_samples)
            .collect();
        for &index in &order {
            let proto = &resolver.protos[index];
            let description = &proto.def.description;
            let bound = assets.get(&proto.id).map_or(&[][..], Vec::as_slice);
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
            let count = layout.count(index);
            let mut instances = Vec::with_capacity(count);
            for voice in 0..count {
                let build = Build {
                    rate,
                    values: &actual,
                    instance: proto.id,
                    voice: if layout.region_of(index).is_some() {
                        voice as u16
                    } else {
                        0
                    },
                    assets: bound,
                };
                let module = reduce.is_none().then(|| (proto.def.build)(&build));
                if let Some(m) = module.as_ref() {
                    runtime_proto_latency[index] =
                        runtime_proto_latency[index].max(m.latency_samples());
                }
                instances.push((module, reduce));
            }
            built_modules[index] = instances;
        }

        let (pdc_total, root_in_align, proto_pdc_delay, proto_downstream, pdc_exceeded) =
            solve_graph_pdc(ids.len(), &alive, &runtime_proto_latency, &mut edges);
        let mut pdc_bytes = PdcDelay::estimate_bytes(root_in_align);
        for edge in &edges {
            if edge.pdc_delay > 0 {
                let copies = if edge.dst == ROOT {
                    match edge.src {
                        Source::Node(from, _) => layout.count(from),
                        _ => 1,
                    }
                } else {
                    layout.count(edge.dst)
                };
                pdc_bytes = pdc_bytes
                    .saturating_add(copies as u64 * PdcDelay::estimate_bytes(edge.pdc_delay));
            }
        }
        if pdc_exceeded || state_bytes.saturating_add(pdc_bytes) > MAX_PLAN_BYTES {
            let mut pt = GraphPlan::pass_through(rate, "latency");
            diagnostics.extend(pt.diagnostics);
            pt.diagnostics = diagnostics;
            return pt;
        }

        let (mut nodes, mut slots) = (Vec::with_capacity(total), Vec::new());
        let mut wiring = Wiring::default();
        let mut route_alloc = RouteAlloc::default();
        for &index in &order {
            let mine: Vec<&Edge> = edges.iter().filter(|edge| edge.dst == index).collect();
            let proto = &resolver.protos[index];
            let region = layout.region_of(index);
            let instances = std::mem::take(&mut built_modules[index]);
            for (voice, (module, reduce)) in instances.into_iter().enumerate() {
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
                nodes.push(make_node(
                    proto,
                    module,
                    reduce,
                    &site,
                    &mine,
                    &mut wiring,
                    &mut route_alloc,
                ));
            }
            slots.extend(proto.params.iter().map(|&param| Slot::new(param)));
        }
        let mut sink = Vec::new();
        for edge in edges.iter().filter(|edge| edge.dst == ROOT) {
            layout.routes(
                edge,
                &pos,
                None,
                (ROOT_ID, false),
                &mut sink,
                &mut route_alloc,
            );
        }

        // Attach temporal write targets to source nodes.
        let mut temporal_write_lists: Vec<Vec<(u16, TemporalTarget)>> =
            vec![Vec::new(); nodes.len()];
        for (idx, tb) in route_alloc.temporal_blocks.iter().enumerate() {
            if let Some(list) = temporal_write_lists.get_mut(tb.src_node as usize) {
                list.push((tb.src_port, TemporalTarget::Block(idx as u32)));
            }
        }
        for (idx, ts) in route_alloc.temporal_samples.iter().enumerate() {
            if let Some(list) = temporal_write_lists.get_mut(ts.src_node as usize) {
                list.push((ts.src_port, TemporalTarget::Sample(idx as u32)));
            }
        }
        for (node, writes) in nodes.iter_mut().zip(temporal_write_lists) {
            node.temporal_writes = writes.into_boxed_slice();
        }

        // Build ExecUnit schedule over compiled nodes.
        let mut exec_units = Vec::with_capacity(nodes.len());
        let mut emitted_scc = vec![false; analysis.sample_sccs.len()];
        for &proto_idx in &order {
            if let Some(scc_id) = analysis.node_scc[proto_idx] {
                let scc_slot = usize::from(scc_id);
                if emitted_scc[scc_slot] {
                    continue;
                }
                emitted_scc[scc_slot] = true;
                let members = &analysis.sample_sccs[scc_slot];
                let first_region = members.first().and_then(|&p| layout.region_of(p));
                let uniform_region = first_region.is_some()
                    && members.iter().all(|&p| layout.region_of(p) == first_region);
                if uniform_region {
                    let count = layout.count(members[0]);
                    for voice in 0..count {
                        let scc_nodes: Box<[usize]> =
                            members.iter().map(|&p| pos[p] + voice).collect();
                        exec_units.push(ExecUnit::SampleScc { nodes: scc_nodes });
                    }
                } else {
                    let mut scc_nodes = Vec::new();
                    for &p in members {
                        for voice in 0..layout.count(p) {
                            scc_nodes.push(pos[p] + voice);
                        }
                    }
                    exec_units.push(ExecUnit::SampleScc {
                        nodes: scc_nodes.into_boxed_slice(),
                    });
                }
            } else {
                for voice in 0..layout.count(proto_idx) {
                    let node_idx = pos[proto_idx] + voice;
                    if nodes[node_idx].audio_rate_mod {
                        exec_units.push(ExecUnit::SampleNode { node: node_idx });
                    } else {
                        exec_units.push(ExecUnit::Block { node: node_idx });
                    }
                }
            }
        }
        let has_sample_exec = exec_units
            .iter()
            .any(|u| !matches!(u, ExecUnit::Block { .. }));

        // Populate GraphCompileSummary.
        let mut node_summaries = BTreeMap::new();
        let feedback_pairs: Vec<FeedbackPair> = analysis
            .feedback_pairs
            .iter()
            .map(|pair| FeedbackPair {
                write_id: ids[pair.write_id as usize] as u32,
                read_id: ids[pair.read_id as usize] as u32,
                domain: pair.domain,
            })
            .collect();
        for &p in &order {
            let domain = analysis.node_scc[p]
                .map(|scc_id| FeedbackDomain::SampleCut { scc_id })
                .or_else(|| {
                    analysis
                        .feedback_pairs
                        .iter()
                        .find(|pair| pair.write_id as usize == p || pair.read_id as usize == p)
                        .map(|pair| pair.domain)
                });
            let audio_rate = nodes
                .get(pos[p])
                .is_some_and(|n| n.audio_rate_mod || analysis.node_scc[p].is_some());
            node_summaries.insert(
                ids[p],
                NodeCompileSummary {
                    node_id: ids[p],
                    intrinsic_latency_frames: runtime_proto_latency[p],
                    pdc_delay_frames: proto_pdc_delay[p],
                    feedback_domain: domain,
                    audio_rate,
                },
            );
        }
        let _ = proto_downstream;
        let summary = GraphCompileSummary {
            total_latency_frames: pdc_total,
            bypass_policy,
            has_audio_rate_subgraphs: has_sample_exec,
            feedback_scc_count: analysis.feedback_scc_count,
            feedback_pairs,
            buses: BTreeMap::new(),
            nodes: node_summaries,
            edge_delays: Vec::new(),
        };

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
        plan.exec_units = exec_units.into_boxed_slice();
        plan.has_sample_exec = has_sample_exec;
        plan.temporal_blocks = route_alloc.temporal_blocks.into_boxed_slice();
        plan.temporal_samples = route_alloc.temporal_samples.into_boxed_slice();
        plan.pdc_delays = route_alloc.pdc_delays.into_boxed_slice();
        plan.pdc_keys = route_alloc.pdc_keys.into_boxed_slice();
        let mut node_order: Vec<u32> = (0..plan.nodes.len() as u32).collect();
        node_order.sort_unstable_by_key(|&i| {
            let node = &plan.nodes[i as usize];
            (node.id, node.voice.map(|at| at.voice))
        });
        let mut region_order: Vec<u32> = (0..plan.regions.len() as u32).collect();
        region_order.sort_unstable_by_key(|&i| plan.regions[i as usize].id);
        let mut temporal_block_order: Vec<u32> = (0..plan.temporal_blocks.len() as u32).collect();
        temporal_block_order.sort_unstable_by_key(|&i| {
            let tb = &plan.temporal_blocks[i as usize];
            (tb.src_id, tb.dst_id, tb.src_port, i)
        });
        let mut temporal_sample_order: Vec<u32> = (0..plan.temporal_samples.len() as u32).collect();
        temporal_sample_order.sort_unstable_by_key(|&i| {
            let ts = &plan.temporal_samples[i as usize];
            (ts.src_id, ts.dst_id, ts.src_port, i)
        });
        let mut pdc_order: Vec<u32> = (0..plan.pdc_keys.len() as u32).collect();
        pdc_order.sort_unstable_by_key(|&i| {
            let key = plan.pdc_keys[i as usize];
            (key.0, key.1, i)
        });
        plan.node_order = node_order.into_boxed_slice();
        plan.region_order = region_order.into_boxed_slice();
        plan.temporal_block_order = temporal_block_order.into_boxed_slice();
        plan.temporal_sample_order = temporal_sample_order.into_boxed_slice();
        plan.pdc_order = pdc_order.into_boxed_slice();
        plan.root_in_delay = (root_in_align > 0).then(|| PdcDelay::new(root_in_align));
        plan.pdc_latency_frames = pdc_total;
        plan.summary = summary;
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
