#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use purloom_core::{
    Command, DeviceId, End, Exposed, ModuleKind, ParamKey, PortDir, PortDomain, Suite, SuiteInit,
    SuitePort, Track, TrackId, SUITE_KIND,
};
use purloom_devices::{
    Build, Caps, Dir, Domain, Event, EventKind, Io, ModuleDef, ModuleDescription, ModuleRegistry,
    ModuleRuntime, ParameterId, ParameterSet, PortDesc, ScopeCap,
};
use purloom_engine::{flatten, Diagnostic, FlatGraph, MAX_PLAN_BYTES};

use super::compile_common::Studio;

struct Probe(f32);

impl ModuleRuntime for Probe {
    fn process(&mut self, io: &mut Io<'_>) {
        if let Some(tick) = io.tick() {
            self.0 = tick.beats as f32;
        }
        let grid = io.grid();
        for (i, sample) in io.audio_out(0, 0).iter_mut().enumerate() {
            *sample = (grid + i as i64) as f32;
        }
        io.audio_out(0, 1).fill(self.0);
    }

    fn reset(&mut self) {
        self.0 = 0.0;
    }
}

struct Nan;

impl ModuleRuntime for Nan {
    fn process(&mut self, io: &mut Io<'_>) {
        io.audio_out(0, 0).fill(f32::NAN);
        io.audio_out(0, 1).fill(f32::NAN);
    }

    fn reset(&mut self) {}
}

struct Emit(bool);

impl ModuleRuntime for Emit {
    fn process(&mut self, io: &mut Io<'_>) {
        if !self.0 {
            self.0 = true;
            let frame = io.grid() + 1_000;
            let kind = EventKind::Trigger;
            io.event_out(
                1,
                Event {
                    frame,
                    kind,
                    note: 0,
                    key: 0,
                    value: 1.0,
                },
            );
        }
    }

    fn reset(&mut self) {
        self.0 = false;
    }
}

struct Hear(f32);

impl ModuleRuntime for Hear {
    fn process(&mut self, io: &mut Io<'_>) {
        self.0 += io.events_in(0).len() as f32;
        io.audio_out(1, 0).fill(self.0);
        io.audio_out(1, 1).fill(self.0);
    }

    fn reset(&mut self) {
        self.0 = 0.0;
    }
}

type Builder = fn(&Build<'_>) -> Box<dyn ModuleRuntime>;

pub fn registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::builtin();
    let base = registry
        .module("purloom.gain", 1)
        .unwrap()
        .description
        .clone();
    let (audio_in, out) = (base.ports[0].clone(), base.ports[1].clone());
    let named = |key: &str, template: &PortDesc| PortDesc {
        id: ParameterId::new(key).unwrap(),
        name: key.into(),
        ..template.clone()
    };
    let event = |key: &str| PortDesc {
        domain: Domain::Event,
        channels: 1,
        ..named(key, &audio_in)
    };
    let (source, voice) = (vec![out.clone()], vec![event("notes"), out.clone()]);
    let dual = vec![
        named("a", &audio_in),
        named("b", &audio_in),
        named("x", &out),
        named("y", &out),
        event("trig"),
    ];
    let event_out = |key: &str| PortDesc {
        dir: Dir::Out,
        ..event(key)
    };
    let emit_ports = vec![out.clone(), event_out("ev")];
    let hear_ports = vec![event("ev"), out.clone()];
    let probe: Builder = |_| Box::new(Probe(0.0));
    let nan: Builder = |_| Box::new(Nan);
    let emit: Builder = |_| Box::new(Emit(false));
    let hear: Builder = |_| Box::new(Hear(0.0));
    for (kind, ports, build) in [
        ("test.source", source.clone(), probe),
        ("test.voice", voice, probe),
        ("test.probe", source.clone(), probe),
        ("test.nan", source, nan),
        ("test.dual", dual, probe),
        ("test.emit", emit_ports, emit),
        ("test.hear", hear_ports, hear),
    ] {
        let params = ParameterSet::new(Vec::new()).unwrap();
        let description = ModuleDescription {
            kind,
            ports: ports.into(),
            params,
            ..base.clone()
        };
        registry
            .register_module(ModuleDef { description, build })
            .unwrap();
    }
    registry
}

pub fn heavy(state_bytes: u32, events: bool) -> ModuleRegistry {
    let mut registry = registry();
    let base = registry
        .module("test.probe", 1)
        .unwrap()
        .description
        .clone();
    let listener = registry.module("test.hear", 1).unwrap().description.ports[0].clone();
    let mut ports = base.ports.to_vec();
    ports.extend(events.then_some(listener));
    let description = ModuleDescription {
        kind: "test.heavy",
        ports: ports.into(),
        caps: Caps {
            state_bytes,
            ..base.caps
        },
        ..base
    };
    let build: Builder = |_| Box::new(Probe(0.0));
    let def = ModuleDef { description, build };
    registry.register_module(def).unwrap();
    registry
}

pub const POLY_VOICES: usize = 16;
pub const POLY_STATE: u32 = (MAX_PLAN_BYTES / (3 * POLY_VOICES as u64)) as u32;
pub static POLY_BUILDS: AtomicUsize = AtomicUsize::new(0);

pub fn poly_budget_project() -> (Studio, [TrackId; 6], ModuleRegistry) {
    let mut registry = registry();
    let voice = registry
        .module("test.voice", 1)
        .unwrap()
        .description
        .clone();
    let note = &registry.module("purloom.note", 1).unwrap().description;
    let params = note.params.clone();
    let voices = params
        .get("voices")
        .unwrap()
        .spec()
        .normalize(POLY_VOICES as f32)
        .unwrap();
    let starter = "test.poly-start";
    let notes = voice.ports[0].clone();
    registry
        .register_module(ModuleDef {
            description: ModuleDescription {
                kind: starter,
                params,
                caps: Caps {
                    scope: ScopeCap::Voice,
                    state_bytes: 0,
                    ..voice.caps
                },
                ..voice
            },
            build: |_| Box::new(Probe(0.0)),
        })
        .unwrap();
    let base = registry
        .module("purloom.gain", 1)
        .unwrap()
        .description
        .clone();
    let ports = base.ports.iter().cloned().chain([notes]).collect();
    let kind = "test.poly-budget";
    let description = ModuleDescription {
        kind,
        ports,
        caps: Caps {
            scope: ScopeCap::Either,
            state_bytes: POLY_STATE,
            ..base.caps
        },
        ..base
    };
    let build: Builder = |_| {
        POLY_BUILDS.fetch_add(1, Ordering::Relaxed);
        Box::new(Probe(0.0))
    };
    registry
        .register_module(ModuleDef { description, build })
        .unwrap();
    let mut studio = Studio::new();
    let tracks = std::array::from_fn(|_| studio.track());
    for (track, count) in tracks.into_iter().zip([1, 1, 0, 4, 1, 0]) {
        if count > 0 {
            studio.device(
                track,
                starter,
                1,
                true,
                &[("voices", f64::from(voices.value()))],
            );
        }
        for _ in 0..count {
            studio.device(track, kind, 1, true, &[]);
        }
    }
    studio.device(tracks[5], "purloom.gain", 1, true, &[]);
    (studio, tracks, registry)
}

pub const AUDIO_IN: (PortDomain, PortDir) = (PortDomain::Audio, PortDir::In);
pub const AUDIO_OUT: (PortDomain, PortDir) = (PortDomain::Audio, PortDir::Out);
pub const NOTES_IN: (PortDomain, PortDir) = (PortDomain::Event, PortDir::In);
pub const PORTS: [(&str, (PortDomain, PortDir)); 2] = [("in", AUDIO_IN), ("out", AUDIO_OUT)];

pub type Ends<'a> = (Option<DeviceId>, &'a str);

fn end((node, key): Ends<'_>) -> End {
    let key = ParamKey::new(key).unwrap();
    End { node, key }
}

pub struct Bench {
    pub studio: Studio,
    pub track: TrackId,
}

impl Bench {
    pub fn new() -> Self {
        let mut studio = Studio::new();
        let track = studio.track();
        Self { studio, track }
    }

    pub fn leaf(
        &mut self,
        owner: Option<DeviceId>,
        kind: &str,
        params: &[(&str, f64)],
    ) -> DeviceId {
        let Some(owner) = owner else {
            return self.studio.device(self.track, kind, 1, true, params);
        };
        let id = DeviceId(self.studio.project.next_id());
        let kind = ModuleKind::new(kind).unwrap();
        let params = params
            .iter()
            .map(|&(k, v)| (ParamKey::new(k).unwrap(), v))
            .collect();
        let command = Command::AddNode {
            owner,
            kind,
            module_version: 1,
            params,
            inner: None,
        };
        self.studio.run(command);
        id
    }

    pub fn suite(
        &mut self,
        owner: Option<DeviceId>,
        ports: &[(&str, (PortDomain, PortDir))],
    ) -> DeviceId {
        let id = DeviceId(self.studio.project.next_id());
        let ports = ports.iter().map(|&(key, (domain, dir))| SuitePort {
            key: ParamKey::new(key).unwrap(),
            domain,
            dir,
            channels: if domain == PortDomain::Audio { 2 } else { 1 },
        });
        let inner = SuiteInit(Suite {
            ports: ports.collect(),
            ..Suite::default()
        });
        let (kind, params) = (ModuleKind::new(SUITE_KIND).unwrap(), BTreeMap::new());
        let command = match owner {
            None => {
                let position = self.studio.project.tracks()[0].devices.len();
                let track = self.track;
                Command::AddSuiteDevice {
                    track,
                    position,
                    kind,
                    module_version: 1,
                    params,
                    inner,
                }
            }
            Some(owner) => {
                let inner = Some(inner);
                Command::AddNode {
                    owner,
                    kind,
                    module_version: 1,
                    params,
                    inner,
                }
            }
        };
        self.studio.run(command);
        id
    }

    pub fn wire(&mut self, owner: DeviceId, from: Ends<'_>, to: Ends<'_>, amount: f64) -> u64 {
        let id = self.studio.project.next_id();
        let (from, to) = (end(from), end(to));
        self.studio.run(Command::Connect {
            owner,
            from,
            to,
            amount,
        });
        id
    }

    pub fn pipe(&mut self, suite: DeviceId, child: DeviceId, amounts: (f64, f64)) -> (u64, u64) {
        let first = self.wire(suite, (None, "in"), (Some(child), "in"), amounts.0);
        (
            first,
            self.wire(suite, (Some(child), "out"), (None, "out"), amounts.1),
        )
    }

    pub fn nested(&mut self, depth: usize, amounts: (f64, f64)) -> (Vec<DeviceId>, DeviceId, u64) {
        let mut suites: Vec<DeviceId> = Vec::new();
        for _ in 0..depth {
            suites.push(self.suite(suites.last().copied(), &PORTS));
        }
        let gain = self.leaf(suites.last().copied(), "purloom.gain", &[]);
        let mut wires = (0, 0);
        for (level, &suite) in suites.iter().enumerate() {
            let child = suites.get(level + 1).copied().unwrap_or(gain);
            wires = self.pipe(suite, child, amounts);
        }
        (suites, gain, wires.0)
    }

    pub fn expose(&mut self, owner: DeviceId, key: &str, node: DeviceId, target: &str) {
        let device = self.studio.project.device(owner).unwrap();
        let mut exposed = device.inner.as_ref().unwrap().exposed.clone();
        let (key, target) = (ParamKey::new(key).unwrap(), ParamKey::new(target).unwrap());
        exposed.push(Exposed {
            name: key.as_str().to_owned(),
            key,
            node,
            target,
        });
        self.studio.run(Command::SetExposed { owner, exposed });
    }

    pub fn enabled(&mut self, id: DeviceId, enabled: bool) {
        self.studio.run(Command::SetDeviceEnabled { id, enabled });
    }
}

pub const IN: &str = "audio_in";
pub const OUT: &str = "audio_out";

pub type Hop = (Option<u64>, String, Option<u64>, String, f32);

pub fn h(from: Option<u64>, from_key: &str, to: Option<u64>, to_key: &str, amount: f32) -> Hop {
    (from, from_key.to_owned(), to, to_key.to_owned(), amount)
}

pub fn sorted(hops: impl IntoIterator<Item = Hop>) -> Vec<Hop> {
    let mut hops: Vec<Hop> = hops.into_iter().collect();
    hops.sort_by(|a, b| a.partial_cmp(b).unwrap());
    hops
}

pub fn hops(graph: &FlatGraph) -> Vec<Hop> {
    let wire =
        |w: &purloom_engine::FlatWire| h(w.from.node, &w.from.key, w.to.node, &w.to.key, w.amount);
    sorted(graph.wires.iter().map(wire))
}

pub fn flat_track(track: &Track) -> (FlatGraph, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let graph = flatten(track, &registry(), &mut diagnostics);
    (graph, diagnostics)
}

pub fn ids(graph: &FlatGraph) -> Vec<u64> {
    graph.nodes.iter().map(|node| node.id).collect()
}
