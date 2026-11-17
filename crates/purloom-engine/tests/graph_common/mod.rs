#![allow(dead_code)]

mod modules;

#[allow(unused_imports)]
pub use modules::{logged, registry, FRAMES};

use purloom_devices::{Event, EventKind, ModuleRegistry};
use purloom_engine::{
    BeatMap, BeatSegment, FlatEnd, FlatGraph, FlatNode, FlatWire, GraphPlan, LiveHandle, RunAt,
};

pub const RATE: u32 = 48_000;
pub const ROOT: Option<u64> = None;

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    pub fn signal(&mut self) -> f32 {
        ((self.next() >> 40) as f32 / (1 << 23) as f32) - 1.0
    }
}

pub fn bits(value: f32) -> u64 {
    u64::from(value.to_bits())
}

pub fn flat(nodes: Vec<FlatNode>, wires: Vec<FlatWire>) -> FlatGraph {
    FlatGraph {
        nodes,
        wires,
        aliases: Vec::new(),
    }
}

pub fn node(id: u64, kind: &str) -> FlatNode {
    FlatNode {
        id,
        kind: kind.into(),
        version: 1,
        params: Vec::new(),
    }
}

pub fn with(mut node: FlatNode, key: &str, normalized: f64) -> FlatNode {
    node.params.push((key.into(), normalized));
    node
}

pub fn end(node: Option<u64>, key: &str) -> FlatEnd {
    FlatEnd {
        node,
        key: key.into(),
    }
}

pub fn wire(id: u64, from: (Option<u64>, &str), to: (Option<u64>, &str), amount: f32) -> FlatWire {
    FlatWire {
        id,
        from: end(from.0, from.1),
        to: end(to.0, to.1),
        amount,
    }
}

pub fn note_on(frame: i64, key: u8, velocity: f32) -> Event {
    Event {
        frame,
        kind: EventKind::NoteOn,
        note: u64::from(key),
        key,
        value: velocity,
    }
}

pub fn note_off(frame: i64, key: u8) -> Event {
    Event {
        kind: EventKind::NoteOff,
        value: 0.0,
        ..note_on(frame, key, 0.0)
    }
}

pub fn beat_map(rate: u32) -> BeatMap {
    BeatMap::new(vec![BeatSegment {
        frame: 0,
        beats: 0.0,
        per_frame: 2.0 / f64::from(rate),
    }])
}

pub struct Host {
    pub plan: GraphPlan,
    pub frame: i64,
    pub timeline: i64,
    pub playing: bool,
    pub restart: bool,
    pub beats: BeatMap,
}

impl Host {
    pub fn new(plan: GraphPlan, rate: u32) -> Self {
        Self {
            plan,
            frame: 0,
            timeline: 0,
            playing: true,
            restart: true,
            beats: beat_map(rate),
        }
    }

    pub fn seek(&mut self, frame: i64) {
        self.frame = frame;
        self.timeline = frame;
        self.restart = true;
    }

    pub fn block(&mut self, left: &mut [f32], right: &mut [f32], events: &[Event]) {
        let at = RunAt {
            frame: self.frame,
            timeline: self.timeline,
            playing: self.playing,
            restart: self.restart,
            anchor_end: i64::MAX,
            beats: &self.beats,
        };
        self.plan.run(at, events, left, right);
        self.restart = false;
        self.frame += left.len() as i64;
        self.timeline += i64::from(self.playing) * left.len() as i64;
    }

    pub fn render(
        &mut self,
        input: &[[f32; 2]],
        events: &[Event],
        sizes: &[usize],
    ) -> Vec<[f32; 2]> {
        let (mut out, mut at) = (Vec::new(), 0);
        for &size in sizes {
            let size = size.min(input.len() - at);
            let (mut l, mut r): (Vec<f32>, Vec<f32>) =
                input[at..at + size].iter().map(|s| (s[0], s[1])).unzip();
            let (from, to) = (self.frame, self.frame + size as i64);
            let due: Vec<Event> = (events.iter())
                .filter(|e| (from..to).contains(&e.frame))
                .copied()
                .collect();
            self.block(&mut l, &mut r, &due);
            out.extend(l.iter().zip(&r).map(|(l, r)| [*l, *r]));
            at += size;
        }
        out
    }
}

pub fn fixed(size: usize, total: usize) -> Vec<usize> {
    vec![size; total.div_ceil(size)]
}

pub fn random_sizes(seed: u64, total: usize, boundary: usize) -> Vec<usize> {
    let mut rng = SplitMix64(seed);
    let (mut sizes, mut at) = (Vec::new(), 0);
    while at < total {
        let next_boundary = (at / boundary + 1) * boundary;
        let size = (1 + rng.below(700) as usize)
            .min(next_boundary - at)
            .min(total - at);
        sizes.push(size);
        at += size;
    }
    sizes
}

pub fn noise(seed: u64, frames: usize) -> Vec<[f32; 2]> {
    let mut rng = SplitMix64(seed);
    (0..frames).map(|_| [rng.signal(), rng.signal()]).collect()
}

pub fn build(graph: &FlatGraph, registry: &ModuleRegistry, rate: u32) -> Host {
    let built = GraphPlan::build(graph, registry, rate);
    Host::new(built.plan, rate)
}

pub fn build_live(graph: &FlatGraph, rate: u32) -> (Host, LiveHandle) {
    let built = GraphPlan::build(graph, &registry(), rate);
    (Host::new(built.plan, rate), built.live)
}

pub fn stereo_id(left: f32, right: f32) -> u64 {
    bits(left) | (bits(right) << 32)
}

pub fn silence(frames: usize) -> Vec<[f32; 2]> {
    vec![[0.0; 2]; frames]
}

pub fn render(graph: &FlatGraph, input: &[[f32; 2]], block: usize) -> Vec<[f32; 2]> {
    build(graph, &registry(), RATE).render(input, &[], &fixed(block, input.len()))
}

pub fn to_out(id: u64, from: u64, key: &str) -> Vec<FlatWire> {
    vec![wire(id, (Some(from), key), (ROOT, "audio_out"), 1.0)]
}

pub const SINK: u64 = 2;

pub fn through(source: FlatNode, kind: &str, port: &str, amount: f32) -> FlatGraph {
    let feed = wire(1, (Some(source.id), "out"), (Some(SINK), port), amount);
    let wires = [vec![feed], to_out(2, SINK, "out")].concat();
    flat(vec![source, node(SINK, kind)], wires)
}
