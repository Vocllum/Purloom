use purloom_devices::{FeedbackDomain, ScopeCap};

use super::build::{
    kahn, Edge, Link, Proto, Route, Source, Src, TemporalBlockBuf, TemporalSampleBuf,
};
use super::voices::{AllocLink, Region, State, VoiceAt, VoiceSlot};
use super::{GraphDiag, MAX_VOICES};
use crate::pdc_delay::PdcDelay;

const DEFAULT_VOICES: usize = 8;
const VOICES_KEY: &str = "voices";

pub(super) struct Layout {
    region: Vec<Option<u16>>,
    starter: Vec<usize>,
    voices: Vec<usize>,
}

pub(super) struct Input {
    pub region: u16,
    pub first: u32,
    pub port: u16,
    pub root: bool,
}

#[derive(Default)]
pub(super) struct Wiring {
    pub notes: Vec<(u32, u16)>,
    pub links: Vec<Link>,
    pub watch: Vec<(u32, u16)>,
    pub alloc: Vec<AllocLink>,
    pub inputs: Vec<Input>,
}

#[derive(Clone, Copy)]
pub(super) struct Site<'a> {
    pub at: usize,
    pub slot0: usize,
    pub voice: Option<VoiceAt>,
    pub pos: &'a [usize],
    pub layout: &'a Layout,
}

impl Site<'_> {
    pub(super) fn wire_events(&self, edge: &Edge, port: u16, wiring: &mut Wiring) {
        let (at, pos) = (self.at as u32, self.pos);
        let input = |voice: VoiceAt, root: bool| Input {
            region: voice.region,
            first: at,
            port,
            root,
        };
        match (edge.src, self.voice) {
            (Source::RootNotes, None) => wiring.notes.push((at, port)),
            (Source::RootNotes, Some(voice)) if voice.voice == 0 => {
                wiring.inputs.push(input(voice, true));
            }
            (Source::Node(from, src_port), None) if self.layout.region_of(from).is_none() => {
                let src = pos[from] as u32;
                wiring.links.push(Link {
                    dst: at,
                    port,
                    src,
                    src_port,
                });
            }
            (Source::Node(from, src_port), Some(voice)) => match self.layout.region_of(from) {
                None if voice.voice == 0 => {
                    wiring.inputs.push(input(voice, false));
                    let link = AllocLink {
                        src: pos[from] as u32,
                        port: src_port,
                        region: voice.region,
                    };
                    if !wiring.alloc.contains(&link) {
                        wiring.alloc.push(link);
                    }
                }
                Some(region) if region == voice.region => {
                    let src = (pos[from] + usize::from(voice.voice)) as u32;
                    wiring.links.push(Link {
                        dst: at,
                        port,
                        src,
                        src_port,
                    });
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct RouteAlloc {
    pub temporal_blocks: Vec<TemporalBlockBuf>,
    pub temporal_samples: Vec<TemporalSampleBuf>,
    pub pdc_delays: Vec<PdcDelay>,
    pub pdc_keys: Vec<(u64, u64, u32)>,
}

impl Layout {
    pub(super) fn region_of(&self, proto: usize) -> Option<u16> {
        self.region.get(proto).copied().flatten()
    }

    fn size(&self, region: u16) -> usize {
        self.voices.get(usize::from(region)).copied().unwrap_or(1)
    }

    pub(super) fn count(&self, proto: usize) -> usize {
        self.region_of(proto).map_or(1, |region| self.size(region))
    }

    pub(super) fn voice_counts(&self) -> &[usize] {
        &self.voices
    }

    pub(super) fn routes(
        &self,
        edge: &Edge,
        pos: &[usize],
        voice: Option<VoiceAt>,
        (dst_id, dst_is_control): (u64, bool),
        into: &mut Vec<Route>,
        alloc: &mut RouteAlloc,
    ) {
        let mut push_route = |src: Src, cross: bool, src_id: u64| {
            let mut temporal_block = None;
            let mut temporal_sample = None;
            if let (Some(domain), Src::Node(src_node, src_port)) = (edge.temporal, src) {
                match domain {
                    FeedbackDomain::BlockCut { .. } => {
                        let idx = alloc.temporal_blocks.len() as u32;
                        alloc.temporal_blocks.push(TemporalBlockBuf::new(
                            src_node,
                            src_port,
                            src_id,
                            dst_id,
                            dst_is_control,
                        ));
                        temporal_block = Some(idx);
                    }
                    FeedbackDomain::SampleCut { .. } => {
                        let idx = alloc.temporal_samples.len() as u32;
                        alloc
                            .temporal_samples
                            .push(TemporalSampleBuf::new(src_node, src_port, src_id, dst_id));
                        temporal_sample = Some(idx);
                    }
                }
            }
            let pdc_delay = if edge.pdc_delay > 0 {
                let idx = alloc.pdc_delays.len() as u32;
                alloc.pdc_delays.push(PdcDelay::new(edge.pdc_delay));
                alloc.pdc_keys.push((src_id, dst_id, edge.pdc_delay));
                Some(idx)
            } else {
                None
            };
            into.push(Route {
                src,
                conv: edge.conv,
                amount: edge.amount,
                cross,
                audio_rate_mod: edge.audio_rate_mod,
                temporal_block,
                temporal_sample,
                pdc_delay,
            });
        };
        let Source::Node(node, port) = edge.src else {
            push_route(Src::RootAudio, false, u64::MAX);
            return;
        };
        let first = pos[node];
        let src_id = edge.src_node_id;
        match (self.region_of(node), voice) {
            (None, _) => push_route(Src::Node(first as u32, port), false, src_id),
            (Some(region), Some(at)) if at.region == region => {
                let own = Src::Node((first + usize::from(at.voice)) as u32, port);
                push_route(own, false, src_id);
            }
            (Some(region), _) => {
                for voice in 0..self.size(region) {
                    push_route(Src::Node((first + voice) as u32, port), true, src_id);
                }
            }
        }
    }

    fn open(&mut self, starter: usize, voices: usize) -> u16 {
        self.starter.push(starter);
        self.voices.push(voices);
        (self.voices.len() - 1) as u16
    }
}

fn parameter(proto: &Proto<'_>, key: &str) -> Option<f32> {
    let definitions = proto.def.description.params.definitions();
    let index = definitions
        .iter()
        .position(|definition| definition.id().as_str() == key)?;
    let (definition, param) = definitions.get(index).zip(proto.params.get(index))?;
    let value = definition.spec().denormalize(param.normalized());
    value.is_finite().then_some(value)
}

fn voice_count(proto: &Proto<'_>) -> usize {
    parameter(proto, VOICES_KEY).map_or(DEFAULT_VOICES, |value| {
        value.round().clamp(1.0, MAX_VOICES as f32) as usize
    })
}

fn note_keys(proto: &Proto<'_>) -> [u8; 2] {
    let Some([low, high]) = proto.def.description.note_range else {
        return [0, u8::MAX];
    };
    let key = |name, default| {
        parameter(proto, name).map_or(default, |value| value.round().clamp(0.0, 127.0) as u8)
    };
    [key(low, 0), key(high, 127)]
}

pub(super) fn infer(
    protos: &[Proto<'_>],
    alive: &[bool],
    edges: Vec<Edge>,
    diag: &mut Vec<GraphDiag>,
) -> (Layout, Vec<Edge>) {
    let ids: Vec<u64> = protos.iter().map(|proto| proto.id).collect();
    let links: Vec<(usize, usize)> = (edges.iter())
        .filter(|edge| edge.temporal.is_none())
        .filter_map(|edge| match edge.src {
            Source::Node(from, _) if edge.dst < protos.len() => Some((from, edge.dst)),
            _ => None,
        })
        .collect();
    let order = kahn(&ids, alive, &links);
    let mut layout = Layout {
        region: vec![None; protos.len()],
        starter: Vec::new(),
        voices: Vec::new(),
    };
    let mut keep = vec![true; edges.len()];
    for &dst in &order {
        let scope = protos[dst].def.description.caps.scope;
        let mut incoming: Vec<usize> = (0..edges.len())
            .filter(|&e| edges[e].dst == dst && matches!(edges[e].src, Source::Node(..)))
            .collect();
        incoming.sort_by_key(|&e| edges[e].wire);
        let (mut joined, mut conflict) = (None, false);
        for e in incoming {
            let Source::Node(from, _) = edges[e].src else {
                continue;
            };
            let Some(region) = layout.region_of(from) else {
                continue;
            };
            match scope {
                ScopeCap::Voice | ScopeCap::Either => match joined {
                    None => joined = Some(region),
                    Some(first) if first == region => {}
                    Some(_) => {
                        keep[e] = false;
                        conflict = true;
                    }
                },
                ScopeCap::Reduce if edges[e].audio => {}
                ScopeCap::Reduce | ScopeCap::Global => {
                    keep[e] = false;
                    diag.push(GraphDiag::VoiceIntoGlobal {
                        wire: edges[e].wire,
                    });
                }
            }
        }
        if conflict {
            diag.push(GraphDiag::RegionConflict { node: ids[dst] });
        }
        layout.region[dst] = joined.or_else(|| {
            (scope == ScopeCap::Voice).then(|| layout.open(dst, voice_count(&protos[dst])))
        });
    }
    let mut keep = keep.into_iter();
    let edges = edges.into_iter().filter(|_| keep.next() == Some(true));
    (layout, edges.collect())
}

pub(super) fn open_regions(
    protos: &[Proto<'_>],
    layout: &Layout,
    order: &[usize],
    pos: &[usize],
    inputs: &[Input],
) -> Vec<Region> {
    (0..layout.voices.len())
        .map(|index| {
            let region = index as u16;
            let starter = &protos[layout.starter[index]];
            let members = order
                .iter()
                .filter(|&&p| layout.region_of(p) == Some(region));
            let mine = inputs.iter().filter(|input| input.region == region);
            let mut destinations: Vec<(u32, u16)> = Vec::new();
            for input in mine.clone() {
                if !destinations.contains(&(input.first, input.port)) {
                    destinations.push((input.first, input.port));
                }
            }
            Region {
                id: starter.id,
                kind: starter.def.description.kind,
                version: starter.def.description.version,
                voices: vec![FREE; layout.size(region)].into_boxed_slice(),
                members: members.map(|&p| pos[p] as u32).collect(),
                inputs: destinations.into_boxed_slice(),
                root: mine.clone().any(|input| input.root),
                note_keys: note_keys(starter),
                pedal: false,
                serial: 0,
                accepted: 0,
                busy: 0,
                fading: 0,
                fresh: 0,
            }
        })
        .collect()
}

const FREE: VoiceSlot = VoiceSlot {
    state: State::Free,
    note: 0,
    key: 0,
    serial: 0,
    sustained: false,
    fresh: false,
    attack: None,
    pending: None,
    since: 0,
};
