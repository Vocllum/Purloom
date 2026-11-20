#![allow(dead_code)]

use std::mem;

use crate::common::heap_events;
use purloom_devices::modulator::Tick;
use purloom_devices::{
    partition_mismatch, Build, Curve, Dir, Domain, Event, EventBuf, EventKind, Frame, Io,
    ModuleDef, ModuleDescription, ModuleRegistry, ModuleRuntime, ParameterDefinition, PortIn,
    PortOut, Rig, ScopeCap, Slope,
};

pub const RATES: [u32; 3] = [44_100, 48_000, 96_000];
const SEEDS: [u64; 8] = [1, 2, 3, 0x9E37, 0xBEEF, 0xC0_FFEE, 77, 12_345];

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn sample(&mut self) -> f32 {
        (self.unit() * 2.0 - 1.0) as f32
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.unit() * bound as f64) as usize
    }
}

pub fn def(kind: &str) -> ModuleDef {
    ModuleRegistry::builtin().module(kind, 1).unwrap().clone()
}

pub fn defaults(def: &ModuleDef) -> Vec<f32> {
    let params = def.description.params.definitions();
    params.iter().map(|p| p.spec().default_value()).collect()
}

pub fn build(def: &ModuleDef, rate: u32, values: &[f32]) -> Box<dyn ModuleRuntime> {
    (def.build)(&Build {
        rate,
        values,
        instance: 0,
        voice: 0,
        assets: &[],
    })
}

pub fn flat(value: f32) -> Slope {
    Slope {
        from: value,
        to: value,
    }
}

pub fn silent<'a>() -> PortIn<'a> {
    PortIn {
        audio: [&[], &[]],
        control: Slope::default(),
        events: &[],
    }
}

pub fn control_in<'a>(control: Slope) -> PortIn<'a> {
    PortIn {
        control,
        ..silent()
    }
}

pub fn period(grid: i64) -> Frame {
    Frame {
        frames: 32,
        offset: 0,
        length: 32,
        tick: Some(Tick::free(32)),
        grid,
    }
}

pub fn note(frame: i64, kind: EventKind, key: u8, value: f32) -> Event {
    Event {
        frame,
        kind,
        note: u64::from(key),
        key,
        value,
    }
}

pub struct Out {
    pub audio: Vec<Vec<f32>>,
    pub control: Vec<f32>,
}

pub fn call(m: &mut dyn ModuleRuntime, frame: Frame, ins: &[PortIn<'_>], params: &[Slope]) -> Out {
    let (ports, frames) = (ins.len(), frame.frames as usize);
    let mut audio = vec![[vec![0.0; frames], vec![0.0; frames]]; ports];
    let mut events: Vec<EventBuf> = (0..ports).map(|_| EventBuf::new(16)).collect();
    let mut outs: Vec<PortOut<'_>> = audio
        .iter_mut()
        .zip(&mut events)
        .map(|([left, right], events)| PortOut {
            audio: [left, right],
            control: 0.0,
            events,
        })
        .collect();
    let mut io = Io::new(frame, ins, &mut outs, params);
    m.process(&mut io);
    let control = (0..ports).map(|port| io.control_written(port)).collect();
    Out {
        audio: audio.into_iter().map(|[left, _]| left).collect(),
        control,
    }
}

pub type PortRow<'a> = (&'a str, Domain, Dir, bool);
pub type ParamRow<'a> = (&'a str, f32, f32, f32, Curve);

pub fn expect_description(
    m: &ModuleDef,
    kind: &str,
    scope: ScopeCap,
    ports: &[PortRow<'_>],
    params: &[ParamRow<'_>],
) {
    let d = &m.description;
    assert_eq!(
        (d.kind, d.version, d.caps.scope, d.caps.latency_frames),
        (kind, 1, scope, 0)
    );
    let found: Vec<PortRow<'_>> = d
        .ports
        .iter()
        .map(|p| (p.id.as_str(), p.domain, p.dir, p.fallback))
        .collect();
    assert_eq!(found, ports, "{kind} ports");
    assert!(d.ports.iter().all(|p| p.channels == 1));
    fn row(p: &ParameterDefinition) -> ParamRow<'_> {
        let s = p.spec();
        (
            p.id().as_str(),
            s.min(),
            s.max(),
            s.default_value(),
            s.curve(),
        )
    }
    let found: Vec<ParamRow<'_>> = d.params.definitions().iter().map(row).collect();
    assert_eq!(found, params, "{kind} parameters");
}

struct Tape {
    module: Box<dyn ModuleRuntime>,
    ports: Vec<usize>,
    control: Vec<Vec<u32>>,
    heap: usize,
}

impl Tape {
    fn new(module: Box<dyn ModuleRuntime>, d: &ModuleDescription) -> Self {
        let control_out =
            |i: &usize| d.ports[*i].dir == Dir::Out && d.ports[*i].domain == Domain::Control;
        let ports: Vec<usize> = (0..d.ports.len()).filter(control_out).collect();
        Self {
            module,
            control: vec![Vec::new(); ports.len()],
            ports,
            heap: 0,
        }
    }
}

impl ModuleRuntime for Tape {
    fn process(&mut self, io: &mut Io<'_>) {
        self.heap += heap_events(|| self.module.process(io));
        let end = io.grid() as usize + io.frames();
        for (seen, port) in self.control.iter_mut().zip(&self.ports) {
            seen.resize(end, io.control_written(*port).to_bits());
        }
    }

    fn reset(&mut self) {
        self.heap += heap_events(|| self.module.reset());
    }
}

type Bits = Vec<Vec<u32>>;
type Feed<'a> = &'a dyn Fn(&mut Rig);

pub struct Case<'a> {
    def: ModuleDef,
    frames: usize,
    setup: Feed<'a>,
    burst: Option<(Feed<'a>, usize)>,
    stateful: bool,
}

impl<'a> Case<'a> {
    pub fn new(def: ModuleDef, frames: usize, setup: Feed<'a>) -> Self {
        Self {
            def,
            frames,
            setup,
            burst: None,
            stateful: false,
        }
    }

    pub fn burst(mut self, burst: Feed<'a>, ends_at: usize) -> Self {
        self.burst = Some((burst, ends_at));
        self
    }

    pub fn stateful(mut self) -> Self {
        self.stateful = true;
        self
    }

    fn rig(&self, rate: u32, seed: u64) -> Rig {
        let mut rig = Rig::new(&self.def.description, rate).cuts(seed);
        (self.setup)(&mut rig);
        rig
    }

    fn fresh(&self, rate: u32) -> Box<dyn ModuleRuntime> {
        build(&self.def, rate, &defaults(&self.def))
    }

    fn tape(&self, module: Box<dyn ModuleRuntime>) -> Tape {
        Tape::new(module, &self.def.description)
    }

    fn bits(&self, rig: &Rig, tape: &mut Tape, from: usize) -> Bits {
        let ports = &self.def.description.ports;
        let is_audio_out =
            |i: &usize| ports[*i].dir == Dir::Out && ports[*i].domain == Domain::Audio;
        let samples = |i: usize| {
            rig.audio_out(i, 0)[from..self.frames]
                .iter()
                .map(|x| x.to_bits())
                .collect()
        };
        let control = tape
            .control
            .iter_mut()
            .map(|seen| mem::take(seen)[from..self.frames].to_vec());
        (0..ports.len())
            .filter(is_audio_out)
            .map(samples)
            .chain(control)
            .collect()
    }

    fn exec(&self, rig: &mut Rig, from: usize) -> Bits {
        let mut tape = self.tape(rig.build(self.def.build));
        rig.run(&mut tape, self.frames);
        self.bits(rig, &mut tape, from)
    }

    fn render(&self, rate: u32, seed: u64, tape: &mut Tape) -> Bits {
        let mut rig = self.rig(rate, seed);
        rig.run(tape, self.frames);
        self.bits(&rig, tape, 0)
    }

    fn adopted(&self, rate: u32, adopt: bool, split: usize) -> Bits {
        let (mut donor_rig, mut rig) = (self.rig(rate, 1), self.rig(rate, 2));
        let (mut donor, mut next) = (self.fresh(rate), self.fresh(rate));
        donor_rig.run(donor.as_mut(), split);
        rig.run(self.fresh(rate).as_mut(), split);
        assert!(
            !adopt || next.adopt(&mut *donor),
            "{} adopts its own type",
            self.def.description.kind
        );
        let mut tape = self.tape(next);
        rig.run(&mut tape, self.frames - split);
        self.bits(&rig, &mut tape, split)
    }

    fn finite(&self, bits: &Bits, what: &str) {
        let bad = bits
            .iter()
            .flatten()
            .any(|b| !f32::from_bits(*b).is_finite());
        assert!(!bad, "{} {what}", self.def.description.kind);
    }

    pub fn check(&self) {
        let (ctor, d) = (self.def.build, &self.def.description);
        let split = self.frames / 2 / 32 * 32;
        for rate in RATES {
            let mismatch = partition_mismatch(d, rate, ctor, self.setup, self.frames, &SEEDS);
            assert_eq!(mismatch, None, "{} {rate}", d.kind);
            let reference = self.render(rate, 5, &mut self.tape(self.fresh(rate)));
            let mut used = self.tape(self.fresh(rate));
            self.render(rate, 6, &mut used);
            used.reset();
            assert!(
                self.render(rate, 7, &mut used) == reference,
                "{} reset",
                d.kind
            );
            let tails: Bits = reference.iter().map(|o| o[split..].to_vec()).collect();
            let warm = self.adopted(rate, true, split);
            assert!(warm == tails, "{} adopt carries the state", d.kind);
            assert_eq!(
                self.adopted(rate, false, split) != warm,
                self.stateful,
                "{} cold start",
                d.kind
            );
            let mut meter = self.tape(self.fresh(rate));
            self.rig(rate, 9).run(&mut meter, self.frames);
            meter.reset();
            let (mut previous, mut next) = (self.fresh(rate), self.fresh(rate));
            let adopt = heap_events(|| assert!(next.adopt(&mut *previous)));
            assert_eq!((meter.heap, adopt), (0, 0), "{} heap events", d.kind);
            let mut other = build(&def("purloom.gain"), rate, &[0.0]);
            assert!(
                !next.adopt(&mut *other),
                "{} adopts only its own type",
                d.kind
            );
        }
        for rate in [0, 1, u32::MAX] {
            let mut rig = self.rig(rate, 3);
            let bits = self.exec(&mut rig, 0);
            self.finite(&bits, &format!("rate {rate}"));
        }
        let at = |rate: u32| self.exec(&mut self.rig(rate, 3), 0);
        assert!(at(0) == at(48_000), "{} rate 0 reads as 48 kHz", d.kind);
        let (zero, standard) = (self.fresh(0), self.fresh(48_000));
        assert_eq!(
            (zero.tail_frames(), zero.active()),
            (standard.tail_frames(), standard.active()),
            "{} rate 0 reads as 48 kHz",
            d.kind
        );
        let params = d.params.definitions();
        let hostile = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30, 0.0];
        for (index, p) in params.iter().enumerate() {
            let (min, max) = (p.spec().min(), p.spec().max());
            for value in [min, max, min - 1.0, max + 1.0].into_iter().chain(hostile) {
                let mut rig = self.rig(48_000, 3);
                rig.set_param(index, &[value]);
                let bits = self.exec(&mut rig, 0);
                self.finite(&bits, &format!("parameter {index} = {value}"));
            }
        }
        for (index, p) in params.iter().enumerate() {
            let spec = p.spec();
            let (min, max, default) = (spec.min(), spec.max(), spec.default_value());
            let render_with = |value: f32| {
                let mut rig = self.rig(48_000, 3);
                rig.set_param(index, &[value]);
                self.exec(&mut rig, 0)
            };
            let inf = f32::INFINITY;
            let reads_as = [
                (max + 1.0, max),
                (min - 1.0, min),
                (1e30, max),
                (-1e30, min),
                (f32::NAN, default),
                (inf, default),
                (-inf, default),
            ];
            for (value, same) in reads_as {
                let message = format!("{} parameter {index}: {value} reads as {same}", d.kind);
                assert!(render_with(value) == render_with(same), "{message}");
            }
        }
        for corner in 0..1u32 << params.len() {
            let mut rig = self.rig(44_100, 4);
            for (index, p) in params.iter().enumerate() {
                let at = if (corner >> index) & 1 == 1 {
                    p.spec().max()
                } else {
                    p.spec().min()
                };
                rig.set_param(index, &[at]);
            }
            let bits = self.exec(&mut rig, 0);
            self.finite(&bits, &format!("corner {corner}"));
        }
        if let Some((burst, ends_at)) = self.burst {
            let mut rig = Rig::new(d, 48_000).cuts(8);
            burst(&mut rig);
            let bits = self.exec(&mut rig, ends_at);
            self.finite(&bits, "after the burst");
        }
    }
}
