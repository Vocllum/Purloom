#![allow(dead_code)]

use std::sync::Mutex;

use purloom_devices::{
    Build, Caps, Curve, Dir, Domain, Event, EventKind, Io, ModuleDef, ModuleDescription,
    ModuleRegistry, ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet, ParameterSpec,
    PortDesc, ScopeCap, Unit,
};
use purloom_engine::{FlatGraph, FlatWire, GraphPlan, ROOT_AUDIO_OUT, ROOT_NOTES};

pub use super::graph_common::{flat, node, wire, with, Host, ROOT};

pub type Row = (u64, u16, &'static str, i64, f64, f64);

static LOG: Mutex<Vec<Row>> = Mutex::new(Vec::new());

pub fn logged(instance: u64) -> Vec<Row> {
    let log = LOG.lock().unwrap();
    log.iter()
        .copied()
        .filter(|row| row.0 == instance)
        .collect()
}

fn record(instance: u64, voice: u16, what: &'static str, frame: i64, a: f64, b: f64) {
    LOG.lock()
        .unwrap()
        .push((instance, voice, what, frame, a, b));
}

pub fn link(id: u64, from: (u64, &str), to: (u64, &str)) -> FlatWire {
    wire(id, (Some(from.0), from.1), (Some(to.0), to.1), 1.0)
}

pub fn event(kind: EventKind, frame: i64, note: u64, key: u8, value: f32) -> Event {
    Event {
        frame,
        kind,
        note,
        key,
        value,
    }
}

pub fn on(frame: i64, note: u64, key: u8) -> Event {
    event(EventKind::NoteOn, frame, note, key, 0.8)
}

pub fn off(frame: i64, note: u64) -> Event {
    event(EventKind::NoteOff, frame, note, 0, 0.0)
}

pub fn pedal(frame: i64, down: bool) -> Event {
    event(EventKind::Sustain, frame, 0, 0, f32::from(u8::from(down)))
}

pub fn all_notes_off(frame: i64) -> Event {
    event(EventKind::AllNotesOff, frame, 0, 0, 0.0)
}

pub fn all_sound_off(frame: i64) -> Event {
    event(EventKind::AllSoundOff, frame, 0, 0, 0.0)
}

pub fn trigger(frame: i64) -> Event {
    event(EventKind::Trigger, frame, 0, 0, 1.0)
}

#[derive(Default)]
struct Note {
    key: f32,
    vel: f32,
    on: bool,
    log: Option<(u64, u16)>,
}

impl ModuleRuntime for Note {
    fn process(&mut self, io: &mut Io<'_>) {
        for e in io.events_in(0) {
            if let Some((instance, voice)) = self.log {
                let (what, payload) = match e.kind {
                    EventKind::NoteOn => ("on", io.grid() as f64),
                    EventKind::NoteOff => ("off", io.grid() as f64),
                    EventKind::PitchBend => ("bend", f64::from(e.value)),
                    EventKind::Timbre => ("timbre", f64::from(e.value)),
                    EventKind::Pressure => ("pressure", f64::from(e.value)),
                    _ => ("other", io.grid() as f64),
                };
                record(instance, voice, what, e.frame, e.note as f64, payload);
            }
            match e.kind {
                EventKind::NoteOn => {
                    (self.key, self.vel, self.on) = (f32::from(e.key), e.value, true);
                }
                EventKind::NoteOff => self.on = false,
                _ => {}
            }
        }
        io.audio_out(3, 0).fill(f32::from(u8::from(self.on)));
        io.control_out(1, self.key);
        io.control_out(2, self.vel);
    }

    fn reset(&mut self) {
        *self = Self {
            log: self.log,
            ..Self::default()
        };
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(old) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        (self.key, self.vel, self.on) = (old.key, old.vel, old.on);
        true
    }
}

struct Dc;

impl ModuleRuntime for Dc {
    fn process(&mut self, io: &mut Io<'_>) {
        let level = io.control_in(1).to;
        io.audio_out(2, 0).fill(level);
    }

    fn reset(&mut self) {}
}

struct Vca {
    env: f32,
    release: f32,
    tail: u64,
    amp: f32,
}

impl ModuleRuntime for Vca {
    fn process(&mut self, io: &mut Io<'_>) {
        self.amp = io.param(2).to;
        let (input, gate) = (io.audio_in(0, 0), io.audio_in(1, 0));
        for (i, (out, gate)) in io.audio_out(2, 0).iter_mut().zip(gate).enumerate() {
            self.env = if *gate > 0.5 {
                1.0
            } else {
                self.env * self.release
            };
            *out = input.get(i).copied().unwrap_or(0.0) * self.env * self.amp;
        }
    }

    fn reset(&mut self) {
        self.env = 0.0;
    }

    fn active(&self) -> bool {
        self.env > 1e-3
    }

    fn tail_frames(&self) -> u64 {
        self.tail
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(old) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        self.env = old.env;
        true
    }
}

struct Sine {
    phase: f64,
    rate: f64,
}

impl ModuleRuntime for Sine {
    fn process(&mut self, io: &mut Io<'_>) {
        let pitch = io.control_in(0);
        for i in 0..io.frames() {
            let hz = 440.0 * 2f64.powf((f64::from(io.ramp(pitch, i)) - 69.0) / 12.0);
            self.phase = (self.phase + hz / self.rate).fract();
            io.audio_out(1, 0)[i] = (self.phase * std::f64::consts::TAU).sin() as f32;
        }
    }

    fn reset(&mut self) {
        self.phase = 0.0;
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(old) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        self.phase = old.phase;
        true
    }
}

struct Const(f32, u8);

impl ModuleRuntime for Const {
    fn process(&mut self, io: &mut Io<'_>) {
        match self.1 {
            0 => io.audio_out(0, 0).fill(self.0),
            1 => io.control_out(0, self.0),
            _ => {
                let at = io.grid();
                io.event_out(0, event(EventKind::Trigger, at, 0, 0, self.0));
            }
        }
    }

    fn reset(&mut self) {}
}

struct Gain(f32);

impl ModuleRuntime for Gain {
    fn process(&mut self, io: &mut Io<'_>) {
        for ch in 0..2 {
            let input = io.audio_in(0, ch);
            for (out, x) in io.audio_out(1, ch).iter_mut().zip(input) {
                *out = *x * self.0;
            }
        }
    }

    fn reset(&mut self) {}
}

struct Relay(usize, usize);

impl ModuleRuntime for Relay {
    fn process(&mut self, io: &mut Io<'_>) {
        for e in io.events_in(self.0) {
            io.event_out(self.1, *e);
        }
    }

    fn reset(&mut self) {}
}

struct Wide;

impl ModuleRuntime for Wide {
    fn process(&mut self, io: &mut Io<'_>) {
        for (channel, scale) in [(0, 1.0), (1, -0.5)] {
            let input = io.audio_in(0, 0);
            for (out, x) in io.audio_out(1, channel).iter_mut().zip(input) {
                *out = *x * scale;
            }
        }
    }

    fn reset(&mut self) {}
}

struct Ahead;

impl ModuleRuntime for Ahead {
    fn process(&mut self, io: &mut Io<'_>) {
        for e in io.events_in(0) {
            io.event_out(
                1,
                Event {
                    frame: e.frame + 10_000,
                    ..*e
                },
            );
        }
    }

    fn reset(&mut self) {}
}

struct Probe {
    log: (u64, u16),
    audio: bool,
}

impl ModuleRuntime for Probe {
    fn process(&mut self, io: &mut Io<'_>) {
        let c = io.control_in(0);
        let tag = match (self.audio, io.tick().is_some()) {
            (true, true) => "aprobe+",
            (true, false) => "aprobe",
            (false, _) => "cprobe",
        };
        let (instance, voice) = self.log;
        record(
            instance,
            voice,
            tag,
            io.grid(),
            f64::from(c.from),
            f64::from(c.to),
        );
        if self.audio {
            io.audio_out(1, 0).fill(c.to);
        } else {
            io.control_out(1, c.to);
        }
    }

    fn reset(&mut self) {}
}

struct Poison;

impl ModuleRuntime for Poison {
    fn process(&mut self, io: &mut Io<'_>) {
        let loud = io.control_in(0).to > 0.9;
        io.audio_out(1, 0).fill(if loud { f32::NAN } else { 0.25 });
    }

    fn reset(&mut self) {}
}

type Make = fn(&Build<'_>) -> Box<dyn ModuleRuntime>;

fn ports(spec: &str) -> Vec<PortDesc> {
    let one = |token: &str| {
        let (name, code) = token.split_once(':').unwrap();
        let code = code.as_bytes();
        let domain = match code[1] {
            b'a' => Domain::Audio,
            b'c' => Domain::Control,
            _ => Domain::Event,
        };
        PortDesc {
            id: ParameterId::new(name).unwrap(),
            name: name.into(),
            domain,
            dir: if code[0] == b'i' { Dir::In } else { Dir::Out },
            unit: Unit::Unitless,
            channels: if domain == Domain::Audio {
                code[2] - b'0'
            } else {
                1
            },
            fallback: false,
        }
    };
    spec.split_whitespace().map(one).collect()
}

fn param(id: &str, range: (f32, f32), default: f32) -> ParameterDefinition {
    let spec = ParameterSpec::new(range.0, range.1, default, Curve::Linear, true).unwrap();
    ParameterDefinition::new(ParameterId::new(id).unwrap(), id, Unit::Unitless, spec).unwrap()
}

fn voices_param() -> ParameterDefinition {
    let spec = ParameterSpec::new(1.0, 64.0, 8.0, Curve::Stepped { levels: 64 }, true).unwrap();
    let id = ParameterId::new("voices").unwrap();
    ParameterDefinition::new(id, "voices", Unit::Unitless, spec)
        .unwrap()
        .rebuilds()
}

fn module(
    kind: &'static str,
    scope: ScopeCap,
    spec: &str,
    params: Vec<ParameterDefinition>,
    build: Make,
) -> ModuleDef {
    let caps = Caps {
        scope,
        latency_frames: 0,
        cost: 1,
        state_bytes: if kind == "vt.big" { 1 << 23 } else { 64 },
    };
    let params = ParameterSet::new(params).unwrap();
    let description = ModuleDescription::new(kind, 1, ports(spec), params, caps).unwrap();
    ModuleDef { description, build }
}

macro_rules! table {
    ($($kind:literal, $scope:ident, $spec:literal, [$($param:expr),*], $make:expr;)+) => {
        [$(module($kind, ScopeCap::$scope, $spec, vec![$($param),*], $make)),+]
    };
}

pub fn registry() -> ModuleRegistry {
    let (log, level) = (
        param("log", (0.0, 1.0), 0.0).rebuilds(),
        param("v", (0.0, 4.0), 1.0),
    );
    let vca = [
        param("rel", (0.0, 1.0), 0.9).rebuilds(),
        param("tail", (0.0, 1e6), 0.0).rebuilds(),
        param("amp", (0.0, 1.0), 1.0),
    ];
    let [rel, tail, amp] = vca;
    let defs = table! {
        "vt.note", Voice, "ev:ie pitch:oc vel:oc gate:oa1", [voices_param(), log], |b| Box::new(Note { log: (b.values[1] > 0.5).then_some((b.instance, b.voice)), ..Note::default() });
        "vt.dc", Either, "gate:ia1 lvl:ic out:oa1", [], |_| Box::new(Dc);
        "vt.vca", Either, "in:ia1 gate:ia1 out:oa1", [rel, tail, amp], |b| Box::new(Vca { env: 0.0, release: b.values[0], tail: b.values[1].round() as u64, amp: 1.0 });
        "vt.sine", Either, "pitch:ic out:oa1", [], |b| Box::new(Sine { phase: 0.0, rate: f64::from(b.rate) });
        "vt.sum", Reduce, "in:ia2 out:oa2", [], |_| Box::new(Gain(1.0));
        "vt.glob", Global, "in:ia2 out:oa2", [param("g", (0.0, 4.0), 1.0).rebuilds()], |b| Box::new(Gain(b.values[0]));
        "vt.asrc", Global, "out:oa1", [level.clone().rebuilds()], |b| Box::new(Const(b.values[0], 0));
        "vt.csrc", Global, "out:oc", [level.rebuilds()], |b| Box::new(Const(b.values[0], 1));
        "vt.trig", Global, "out:oe", [], |_| Box::new(Const(1.0, 2));
        "vt.vrelay", Either, "c:ic ev:ie out:oe", [], |_| Box::new(Relay(1, 2));
        "vt.relay", Global, "ev:ie out:oe", [], |_| Box::new(Relay(0, 1));
        "vt.ahead", Global, "ev:ie out:oe", [], |_| Box::new(Ahead);
        "vt.wide", Either, "in:ia1 out:oa2", [], |_| Box::new(Wide);
        "vt.sum1", Reduce, "in:ia1 out:oa1", [], |_| Box::new(Gain(1.0));
        "vt.aprobe", Either, "c:ic out:oa1", [], |b| Box::new(Probe { log: (b.instance, b.voice), audio: true });
        "vt.cprobe", Either, "c:ic out:oc", [], |b| Box::new(Probe { log: (b.instance, b.voice), audio: false });
        "vt.poison", Either, "p:ic out:oa1", [], |_| Box::new(Poison);
        "vt.lone", Voice, "out:oa1", [], |_| Box::new(Gain(1.0));
        "vt.big", Either, "gate:ia1 out:oa1", [], |_| Box::new(Gain(1.0));
    };
    let mut registry = ModuleRegistry::new();
    for def in defs {
        registry.register_module(def).unwrap();
    }
    registry
}

pub fn poly(id: u64, voices: u32) -> purloom_engine::FlatNode {
    let normalized = f64::from(voices - 1) / 63.0;
    with(node(id, "vt.note"), "voices", normalized)
}

pub fn logging(id: u64, voices: u32) -> purloom_engine::FlatNode {
    with(poly(id, voices), "log", 1.0)
}

pub fn host(graph: &FlatGraph, rate: u32) -> Host {
    Host::new(GraphPlan::build(graph, &registry(), rate).plan, rate)
}

pub fn notes(id: u64, to: u64, key: &str) -> FlatWire {
    wire(id, (ROOT, ROOT_NOTES), (Some(to), key), 1.0)
}

pub fn out(id: u64, from: u64) -> FlatWire {
    wire(id, (Some(from), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0)
}

pub fn instrument(note: purloom_engine::FlatNode, release: f64, tail_frames: f64) -> FlatGraph {
    let id = note.id;
    let vca = with(
        with(node(id + 2, "vt.vca"), "rel", release),
        "tail",
        tail_frames / 1e6,
    );
    flat(
        vec![note, node(id + 1, "vt.dc"), vca],
        vec![
            notes(id * 10, id, "ev"),
            link(id * 10 + 1, (id, "gate"), (id + 1, "gate")),
            wire(
                id * 10 + 2,
                (Some(id), "pitch"),
                (Some(id + 1), "lvl"),
                0.01,
            ),
            link(id * 10 + 3, (id + 1, "out"), (id + 2, "in")),
            link(id * 10 + 4, (id, "gate"), (id + 2, "gate")),
            out(id * 10 + 5, id + 2),
        ],
    )
}

pub fn render_mono(host: &mut Host, events: &[Event], frames: usize, block: usize) -> Vec<f32> {
    let input = vec![[0.0f32; 2]; frames];
    let sizes = vec![block; frames.div_ceil(block)];
    host.render(&input, events, &sizes)
        .iter()
        .map(|s| s[0])
        .collect()
}
