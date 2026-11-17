use std::sync::Mutex;

use purloom_devices::modulator::CONTROL_FRAMES;
use purloom_devices::{
    Build, Caps, Curve, Dir, Domain, Event, EventKind, Io, ModuleDef, ModuleDescription,
    ModuleRegistry, ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet, ParameterSpec,
    PortDesc, ScopeCap, Slope, Unit,
};

pub const FRAMES: usize = CONTROL_FRAMES as usize;

type Make = fn(&Build<'_>) -> Box<dyn ModuleRuntime>;

fn ramps(io: &Io<'_>, slope: Slope) -> [f32; FRAMES] {
    let mut ramp = [0.0; FRAMES];
    for (i, value) in ramp.iter_mut().enumerate().take(io.frames()) {
        *value = io.ramp(slope, i);
    }
    ramp
}

macro_rules! module {
    ($name:ident, |$io:ident| $body:block) => {
        struct $name;
        impl ModuleRuntime for $name {
            fn process(&mut self, $io: &mut Io<'_>) $body
            fn reset(&mut self) {}
        }
    };
    ($name:ident($($field:ty),+), |$s:ident, $io:ident| $body:block) => {
        #[derive(Default)]
        struct $name($($field),+);
        impl ModuleRuntime for $name {
            fn process(&mut $s, $io: &mut Io<'_>) $body
            fn reset(&mut self) {
                *self = Self::default();
            }
        }
    };
}

struct Fixed(f32, f32, u64);

impl ModuleRuntime for Fixed {
    fn process(&mut self, io: &mut Io<'_>) {
        match self.2 {
            0 => io.audio_out(0, 0).fill(self.0),
            1 => {
                io.audio_out(0, 0).fill(self.0);
                io.audio_out(0, 1).fill(self.1);
            }
            _ => io.control_out(0, self.0),
        }
    }
    fn reset(&mut self) {}
}

module!(Gain, |io| {
    let ramp = ramps(io, io.param(0));
    for ch in 0..2 {
        let input = io.audio_in(0, ch);
        for ((out, x), g) in io.audio_out(1, ch).iter_mut().zip(input).zip(&ramp) {
            *out = *x * *g;
        }
    }
});

module!(ControlProbe, |io| {
    let (ramp, frames) = (ramps(io, io.control_in(0)), io.frames());
    io.audio_out(1, 0).copy_from_slice(&ramp[..frames]);
});

module!(ParamProbe, |io| {
    let (ramp, frames) = (ramps(io, io.param(0)), io.frames());
    io.audio_out(0, 0).copy_from_slice(&ramp[..frames]);
});

module!(Pass, |io| {
    for ch in 0..2 {
        let input = io.audio_in(0, ch);
        io.audio_out(1, ch).copy_from_slice(input);
    }
});

module!(ControlFallback, |io| {
    io.control_out(1, io.control_in(0).to);
});

module!(ControlMath, |io| {
    let sum = io.control_in(0).to + io.control_in(1).to;
    io.control_out(2, sum * io.param(0).to);
});

module!(BeatSaw, |io| {
    let beats = io.tick().map_or(0.0, |tick| tick.beats);
    io.control_out(0, beats.fract() as f32);
});

module!(Relay, |io| {
    for event in io.events_in(0) {
        io.event_out(
            1,
            Event {
                key: event.key.wrapping_add(12),
                ..*event
            },
        );
    }
});

module!(Intruder, |io| {
    io.audio_out(1, 0).fill(99.0);
    io.audio_out(1, 1).fill(99.0);
});

module!(Burst, |io| {
    let frame = io.grid();
    for _ in 0..600 {
        io.event_out(
            0,
            Event {
                frame,
                kind: EventKind::NoteOn,
                note: 1,
                key: 60,
                value: 1.0,
            },
        );
    }
});

module!(Ticker(f32), |self, io| {
    if let Some(tick) = io.tick() {
        self.0 = tick.beats as f32;
    }
    io.audio_out(0, 0).fill(self.0);
});

module!(Counter(f32), |self, io| {
    self.0 += io.tick().map_or(0.0, |tick| tick.frames as f32);
    io.control_out(0, self.0);
});

module!(EventCount(f32), |self, io| {
    self.0 += io.events_in(0).len() as f32;
    io.control_out(1, self.0);
});

module!(Latch, |io| {
    if let Some(event) = io.events_in(0).last() {
        io.control_out(1, event.value);
    }
});

module!(Gate(f32), |self, io| {
    for event in io.events_in(0) {
        self.0 = if event.kind == EventKind::NoteOn {
            event.value
        } else {
            0.0
        };
    }
    io.audio_out(1, 0).fill(self.0);
});

module!(Decay(f32), |self, io| {
    let input = io.audio_in(0, 0);
    for (out, x) in io.audio_out(1, 0).iter_mut().zip(input) {
        self.0 = self.0 * 0.5 + *x;
        if self.0.abs() < 1e-30 {
            self.0 = 0.0;
        }
        *out = self.0;
    }
});

module!(Poison, |io| {
    let input = io.audio_in(0, 0);
    for (out, x) in io.audio_out(1, 0).iter_mut().zip(input) {
        *out = match *x {
            7.0 => f32::NAN,
            8.0 => f32::INFINITY,
            x => x,
        };
    }
});

#[derive(Default)]
struct OnePole([f32; 2]);

impl ModuleRuntime for OnePole {
    fn process(&mut self, io: &mut Io<'_>) {
        for ch in 0..2 {
            let input = io.audio_in(0, ch);
            for (out, x) in io.audio_out(1, ch).iter_mut().zip(input) {
                self.0[ch] += 0.25 * (*x - self.0[ch]);
                *out = self.0[ch];
            }
        }
    }
    fn reset(&mut self) {
        self.0 = [0.0; 2];
    }
    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let old = previous.as_any_mut().downcast_mut::<OnePole>();
        old.map(|old| self.0 = old.0).is_some()
    }
}

struct Emit(f32, i64);

impl ModuleRuntime for Emit {
    fn process(&mut self, io: &mut Io<'_>) {
        let (frame, value) = (io.grid() + self.1, self.0);
        io.event_out(
            0,
            Event {
                frame,
                kind: EventKind::NoteOn,
                note: 1,
                key: 60,
                value,
            },
        );
    }
    fn reset(&mut self) {}
}

struct Tail(u64);

impl ModuleRuntime for Tail {
    fn process(&mut self, io: &mut Io<'_>) {
        let input = io.audio_in(0, 0);
        io.audio_out(1, 0).copy_from_slice(input);
    }
    fn reset(&mut self) {}
    fn tail_frames(&self) -> u64 {
        self.0
    }
}

struct Logger(u64);

static ORDER: Mutex<Vec<u64>> = Mutex::new(Vec::new());

impl ModuleRuntime for Logger {
    fn process(&mut self, _io: &mut Io<'_>) {
        ORDER.lock().unwrap().push(self.0);
    }
    fn reset(&mut self) {}
}

pub fn logged(ids: &[u64]) -> Vec<u64> {
    let order = ORDER.lock().unwrap();
    order
        .iter()
        .copied()
        .filter(|id| ids.contains(id))
        .collect()
}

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
            fallback: token.ends_with('!'),
        }
    };
    spec.split_whitespace().map(one).collect()
}

fn param_in(id: &str, range: (f32, f32), default: f32, unit: Unit) -> ParameterDefinition {
    let spec = ParameterSpec::new(range.0, range.1, default, Curve::Linear, true).unwrap();
    ParameterDefinition::new(ParameterId::new(id).unwrap(), id, unit, spec).unwrap()
}

fn p(id: &str, max: f32, default: f32) -> ParameterDefinition {
    param_in(id, (0.0, max), default, Unit::Unitless)
}

fn stepped(id: &str, levels: u16) -> ParameterDefinition {
    let spec = ParameterSpec::new(
        0.0,
        f32::from(levels - 1),
        0.0,
        Curve::Stepped { levels },
        true,
    );
    ParameterDefinition::new(
        ParameterId::new(id).unwrap(),
        id,
        Unit::Unitless,
        spec.unwrap(),
    )
    .unwrap()
}

fn m(kind: &'static str, spec: &str, params: Vec<ParameterDefinition>, build: Make) -> ModuleDef {
    let caps = Caps {
        scope: ScopeCap::Global,
        latency_frames: 0,
        cost: 1,
        state_bytes: 64,
    };
    let params = ParameterSet::new(params).unwrap();
    let description = ModuleDescription::new(kind, 1, ports(spec), params, caps).unwrap();
    ModuleDef { description, build }
}

fn scoped(mut def: ModuleDef, scope: ScopeCap, bytes: u32, unit: Unit) -> ModuleDef {
    def.description.caps.scope = scope;
    def.description.caps.state_bytes = bytes;
    def.description
        .ports
        .iter_mut()
        .for_each(|port| port.unit = unit);
    def
}

fn fixed(b: &Build<'_>, kind: u64) -> Box<dyn ModuleRuntime> {
    let (left, right) = (b.instance as u32, (b.instance >> 32) as u32);
    Box::new(Fixed(f32::from_bits(left), f32::from_bits(right), kind))
}

macro_rules! table {
    ($($kind:literal, $spec:literal, [$($param:expr),*], $make:expr;)+) => {
        vec![$(m(concat!("test.", $kind), $spec, vec![$($param),*], $make)),+]
    };
}

macro_rules! special {
    ($($kind:literal, $spec:literal, $make:expr, $scope:ident, $bytes:expr, $unit:ident;)+) => {
        [$(scoped(
            m(concat!("test.", $kind), $spec, vec![], $make),
            ScopeCap::$scope,
            $bytes,
            Unit::$unit,
        )),+]
    };
}

fn defs() -> Vec<ModuleDef> {
    let decibels = param_in("v", (0.0, 1.0), 0.5, Unit::Decibels);
    let mut defs = table! {
        "const", "out:oa1", [], |b| fixed(b, 0);
        "stereo", "out:oa2", [], |b| fixed(b, 1);
        "cconst", "out:oc", [], |b| fixed(b, 2);
        "gain", "in:ia2 out:oa2", [p("g", 4.0, 1.0)], |_| Box::new(Gain);
        "cprobe", "c:ic out:oa1", [], |_| Box::new(ControlProbe);
        "pprobe", "out:oa1", [p("p", 1.0, 0.25)], |_| Box::new(ParamProbe);
        "sprobe", "out:oa1", [stepped("s", 4)], |_| Box::new(ParamProbe);
        "fixed", "out:oa1", [p("p", 1.0, 0.5).rebuilds()], |_| Box::new(ParamProbe);
        "db", "out:oa1", [decibels], |_| Box::new(ParamProbe);
        "pass1", "in:ia1 out:oa1", [], |_| Box::new(Pass);
        "pass2", "in:ia2 out:oa2", [], |_| Box::new(Pass);
        "fbk", "gain:ia1! out:oa1", [p("gain", 2.0, 1.0)], |_| Box::new(Pass);
        "cfb", "v:ic! out:oc", [param_in("v", (-4.0, 4.0), 1.0, Unit::Unitless)], |_| Box::new(ControlFallback);
        "cmath", "a:ic b:ic out:oc", [p("scale", 4.0, 1.0)], |_| Box::new(ControlMath);
        "beat", "out:oc", [], |_| Box::new(BeatSaw);
        "counter", "out:oc", [], |_| Box::new(Counter::default());
        "onepole", "in:ia2 out:oa2", [], |_| Box::new(OnePole::default());
        "gate", "ev:ie out:oa1", [], |_| Box::new(Gate::default());
        "evcount", "ev:ie count:oc", [], |_| Box::new(EventCount::default());
        "latch", "ev:ie out:oc", [], |_| Box::new(Latch);
        "emit", "out:oe", [], |b| Box::new(Emit(f32::from_bits(b.instance as u32), 0));
        "later", "out:oe", [], |b| Box::new(Emit(f32::from_bits(b.instance as u32), 40));
        "ticker", "out:oa1", [], |_| Box::new(Ticker::default());
        "built", "out:oa2", [p("p", 8.0, 2.0)], |b| {
            Box::new(Fixed(b.rate as f32, b.values.first().copied().unwrap_or(-1.0), 1))
        };
        "relay", "ev:ie out:oe", [], |_| Box::new(Relay);
        "burst", "out:oe", [], |_| Box::new(Burst);
        "poison", "in:ia1 out:oa1", [], |_| Box::new(Poison);
        "decay", "in:ia1 out:oa1", [], |_| Box::new(Decay::default());
        "tail", "in:ia1 out:oa1", [], |b| Box::new(Tail(b.instance));
        "tailp", "in:ia1 out:oa1", [p("p", 1.0, 0.0)], |b| Box::new(Tail(b.instance));
        "hzin", "out:oa1", [param_in("v", (0.0, 1.0), 0.5, Unit::Hertz)], |_| Box::new(ParamProbe);
        "logger", "c:ic out:oc", [], |b| Box::new(Logger(b.instance));
    };
    let mut next = m("test.onepole", "in:ia2 out:oa2", vec![], |_| {
        Box::new(OnePole::default())
    });
    next.description.version = 2;
    defs.push(next);
    defs.extend(special! {
        "hz", "out:oc", |b| fixed(b, 2), Global, 64, Hertz;
        "sec", "out:oc", |b| fixed(b, 2), Global, 64, Seconds;
        "reduce", "in:ia2 out:oa2", |_| Box::new(Intruder), Reduce, 64, Unitless;
        "voice", "out:oa1", |_| Box::new(Pass), Voice, 64, Unitless;
        "big", "out:oa1", |_| Box::new(Pass), Global, u32::MAX, Unitless;
        "cap", "out:oa1", |_| Box::new(Pass), Global, 256 << 20, Unitless;
        "bip", "out:oc", |b| fixed(b, 2), Global, 64, Bipolar;
        "any", "out:oc", |b| fixed(b, 2), Global, 64, Any;
        "reduce12", "in:ia1 out:oa2", |_| Box::new(Intruder), Reduce, 64, Unitless;
        "reduce21", "in:ia2 out:oa1", |_| Box::new(Intruder), Reduce, 64, Unitless;
    });
    defs
}

pub fn registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::new();
    for def in defs() {
        registry.register_module(def).unwrap();
    }
    registry
}
