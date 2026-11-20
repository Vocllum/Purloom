#![allow(dead_code)]

use crate::common::heap_events;
use purloom_devices::modulator::{Polarity, Rate, Tick, CONTROL_FRAMES};
use purloom_devices::{
    Build, Curve, Dir, Domain, EventBuf, Frame, Io, ModuleDef, ModuleRegistry, ModuleRuntime,
    Normalized, PortDesc, PortIn, PortOut, Rig, ScopeCap, Slope, Unit,
};

pub const RATES: [u32; 3] = [44_100, 48_000, 96_000];
pub const PERIODS: usize = 2_000;
const PERIOD: usize = CONTROL_FRAMES as usize;
const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;
const HOSTILE: [f32; 9] = [NAN, INF, -INF, 1.0, -1.0, 1e-40, 1e30, f32::MAX, 63.9];

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }
}

pub fn same(label: &str, got: &[f32], want: &[f32]) {
    let diff = |(a, b): (&f32, &f32)| a.to_bits() != b.to_bits();
    let at = got.iter().zip(want).position(diff);
    assert!(
        got.len() == want.len() && at.is_none(),
        "{label}: differs at {at:?}"
    );
}

pub fn rate_of(v: &[f32]) -> Rate {
    match v[1] >= 0.5 {
        true => Rate::Beats(v[2]),
        false => Rate::Hz(v[0]),
    }
}

pub fn polarity_of(value: f32) -> Polarity {
    match value >= 0.5 {
        true => Polarity::Bipolar,
        false => Polarity::Unipolar,
    }
}

pub fn module(kind: &str) -> ModuleDef {
    ModuleRegistry::builtin().module(kind, 1).unwrap().clone()
}

pub fn build_as(
    def: &ModuleDef,
    rate: u32,
    values: &[f32],
    id: (u64, u16),
) -> Box<dyn ModuleRuntime> {
    (def.build)(&Build {
        rate,
        values,
        instance: id.0,
        voice: id.1,
        assets: &[],
    })
}

pub fn build(def: &ModuleDef, rate: u32, values: &[f32]) -> Box<dyn ModuleRuntime> {
    build_as(def, rate, values, (0, 0))
}

#[derive(Clone)]
pub struct Plan {
    pub values: Vec<Vec<f32>>,
    pub beats: Vec<f64>,
    pub audio: Vec<f32>,
}

fn advancing(rate: u32, periods: usize) -> Vec<f64> {
    let step = PERIOD as f64 / f64::from(rate) * 2.0;
    (1..=periods).map(|n| n as f64 * step).collect()
}

pub fn fixed(def: &ModuleDef, rate: u32, periods: usize, set: &[(&str, f32)]) -> Plan {
    let defs = def.description.params.definitions();
    let mut row: Vec<f32> = defs.iter().map(|d| d.spec().default_value()).collect();
    for (id, value) in set {
        row[defs.iter().position(|d| d.id().as_str() == *id).unwrap()] = *value;
    }
    Plan {
        values: vec![row; periods],
        beats: advancing(rate, periods),
        audio: Vec::new(),
    }
}

pub fn plan(def: &ModuleDef, rate: u32, periods: usize, seed: u64, audio: bool) -> Plan {
    let mut rng = SplitMix64(seed);
    let defs = def.description.params.definitions();
    let (mut row, mut values) = (vec![0.0; defs.len()], Vec::new());
    for period in 0..periods {
        for (slot, d) in row.iter_mut().zip(defs) {
            if period == 0 || rng.below(40) == 0 {
                *slot = d.spec().denormalize(Normalized::new(rng.unit()).unwrap());
            }
        }
        values.push(row.clone());
    }
    let mut beats = advancing(rate, periods);
    for period in (300..periods).step_by(300) {
        let jump = f64::from(rng.unit()) * 64.0 - beats[period];
        beats[period..].iter_mut().for_each(|beat| *beat += jump);
    }
    let mut samples = Vec::new();
    for _ in 0..if audio { periods } else { 0 } {
        let amplitude = if rng.below(4) == 0 { 0.0 } else { rng.unit() };
        samples.extend((0..PERIOD).map(|_| amplitude * (rng.unit() * 2.0 - 1.0)));
    }
    Plan {
        values,
        beats,
        audio: samples,
    }
}

fn out_port(def: &ModuleDef) -> usize {
    let ports = &def.description.ports;
    ports.iter().position(|p| p.id.as_str() == "out").unwrap()
}

pub fn drive(
    m: &mut dyn ModuleRuntime,
    def: &ModuleDef,
    plan: &Plan,
    cuts: Option<u64>,
) -> Vec<f32> {
    let (ports, out, none): (usize, usize, &[f32]) =
        (def.description.ports.len(), out_port(def), &[]);
    let mut rng = SplitMix64(cuts.unwrap_or(0));
    let mut buffers: Vec<EventBuf> = (0..ports).map(|_| EventBuf::new(1)).collect();
    let mut ends = Vec::new();
    for (period, row) in plan.values.iter().enumerate() {
        let before = &plan.values[period.saturating_sub(1)];
        let real: Vec<Slope> = before
            .iter()
            .zip(row)
            .map(|(&from, &to)| Slope { from, to })
            .collect();
        let stale = vec![Slope::default(); row.len()];
        let mut at = 0;
        while at < PERIOD {
            let count = if cuts.is_some() {
                (1 + rng.below(PERIOD)).min(PERIOD - at)
            } else {
                PERIOD
            };
            let start = period * PERIOD + at;
            let audio = plan.audio.get(start..start + count).unwrap_or(none);
            let beats = plan.beats.get(period).filter(|_| at == 0);
            let frame = Frame {
                frames: count as u32,
                offset: at as u32,
                length: PERIOD as u32,
                tick: beats.map(|&beats| Tick::new(PERIOD as u32, beats)),
                grid: start as i64,
            };
            let silent = PortIn {
                audio: [none, none],
                control: Slope::default(),
                events: &[],
            };
            let mut ins = vec![silent; ports];
            ins[0].audio[0] = audio;
            let mut outs: Vec<PortOut<'_>> = buffers
                .iter_mut()
                .map(|events| PortOut {
                    audio: [&mut [], &mut []],
                    control: 0.0,
                    events,
                })
                .collect();
            let mut io = Io::new(frame, &ins, &mut outs, if at == 0 { &real } else { &stale });
            assert_eq!(heap_events(|| m.process(&mut io)), 0);
            if at + count == PERIOD {
                ends.push(io.control_written(out));
            }
            at += count;
        }
    }
    ends
}

pub fn run(def: &ModuleDef, rate: u32, plan: &Plan) -> Vec<f32> {
    drive(build(def, rate, &plan.values[0]).as_mut(), def, plan, None)
}

struct Tap {
    inner: Box<dyn ModuleRuntime>,
    out: usize,
    ends: Vec<f32>,
}

impl ModuleRuntime for Tap {
    fn process(&mut self, io: &mut Io<'_>) {
        self.inner.process(io);
        if (io.grid() + io.frames() as i64) % PERIOD as i64 == 0 {
            self.ends.push(io.control_written(self.out));
        }
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

fn rig_ends(def: &ModuleDef, rate: u32, plan: &Plan, cuts: Option<u64>) -> Vec<f32> {
    let mut rig = Rig::new(&def.description, rate);
    if let Some(seed) = cuts {
        rig = rig.cuts(seed);
    }
    let column = |index: usize| plan.values.iter().map(|row| row[index]).collect::<Vec<_>>();
    for index in 0..plan.values[0].len() {
        rig.set_param(index, &column(index));
    }
    rig.feed_audio(0, 0, &plan.audio);
    let mut tap = Tap {
        inner: rig.build(def.build),
        out: out_port(def),
        ends: Vec::new(),
    };
    rig.run(&mut tap, plan.values.len() * PERIOD);
    tap.ends
}

type Direct<'a> = &'a dyn Fn(u32, &Plan) -> Vec<f32>;

pub fn equals_direct(kind: &str, id: (u64, u16), audio: bool, direct: Direct<'_>) {
    let def = module(kind);
    for rate in RATES {
        let plan = plan(&def, rate, PERIODS, 1 + u64::from(rate), audio);
        let mut module = build_as(&def, rate, &plan.values[0], id);
        let got = drive(module.as_mut(), &def, &plan, None);
        same(&format!("{kind} {rate}"), &got, &direct(rate, &plan));
    }
}

pub fn partition(kind: &str, audio: bool) {
    let def = module(kind);
    for rate in RATES {
        let plan = plan(&def, rate, 300, u64::from(rate), audio);
        let single = rig_ends(&def, rate, &plan, None);
        let whole = run(&def, rate, &plan);
        assert_eq!((single.len(), whole.len()), (300, 300));
        for seed in 1..=6 {
            let tag = format!("{kind} {rate} {seed}");
            same(&tag, &single, &rig_ends(&def, rate, &plan, Some(seed)));
            let mut cut = build(&def, rate, &plan.values[0]);
            same(&tag, &whole, &drive(cut.as_mut(), &def, &plan, Some(seed)));
        }
    }
}

pub fn reset_equals_fresh(kind: &str, audio: bool) {
    let def = module(kind);
    let plan = plan(&def, 48_000, 2_000, 3, audio);
    let mut used = build(&def, 48_000, &plan.values[0]);
    let first = drive(used.as_mut(), &def, &plan, None);
    assert_eq!(heap_events(|| used.reset()), 0);
    same(kind, &first, &drive(used.as_mut(), &def, &plan, None));
}

pub fn adoption(kind: &str, other: &str, audio: bool) {
    let def = module(kind);
    let head = plan(&def, 48_000, 150, 5, audio);
    let tail = plan(&def, 48_000, 150, 6, audio);
    let mut whole = build(&def, 48_000, &head.values[0]);
    drive(whole.as_mut(), &def, &head, None);
    let expect = drive(whole.as_mut(), &def, &tail, None);
    let mut old = build(&def, 48_000, &head.values[0]);
    drive(old.as_mut(), &def, &head, None);
    let mut new = build(&def, 48_000, &tail.values[0]);
    assert_eq!(heap_events(|| assert!(new.adopt(&mut *old), "{kind}")), 0);
    same(kind, &drive(new.as_mut(), &def, &tail, None), &expect);
    let mut stranger = build(&module(other), 48_000, &[]);
    assert!(!build(&def, 48_000, &[]).adopt(&mut *stranger));
    assert!(!build(&def, 48_000, &[]).adopt(&mut *build(&def, 44_100, &[])));
    assert!(!build(&def, 44_100, &[]).adopt(&mut *build(&def, 48_000, &[])));
}

pub fn short_values(kind: &str, audio: bool) {
    let def = module(kind);
    let plan = plan(&def, 48_000, 60, 21, audio);
    let run = |values: &[f32]| drive(build(&def, 48_000, values).as_mut(), &def, &plan, None);
    same(kind, &run(&[]), &run(&plan.values[0]));
}

pub fn hostile(kind: &str, audio: bool) {
    let def = module(kind);
    let count = def.description.params.definitions().len();
    let mut rng = SplitMix64(11);
    let mut pick = |len: usize| -> Vec<f32> { (0..len).map(|_| HOSTILE[rng.below(9)]).collect() };
    for round in 0..24 {
        let rate = [44_100, 48_000, 96_000, 0, 1, u32::MAX][round % 6];
        let mut module = build(&def, rate, &pick([0, 1, count, count + 3][round % 4]));
        let mut plan = fixed(&def, 48_000, 64, &[]);
        plan.values = (0..64).map(|_| pick(count)).collect();
        plan.beats = pick(64).iter().map(|&b| f64::from(b) * 1e290).collect();
        plan.audio = pick(if audio { 64 * PERIOD } else { 0 });
        for value in drive(module.as_mut(), &def, &plan, Some(round as u64)) {
            assert!(value.is_finite() && value.abs() <= 1.0, "{kind} {value}");
        }
        module.reset();
    }
}

pub const EXP: Curve = Curve::Exponential;
pub const LIN: Curve = Curve::Linear;

pub fn stepped(levels: u16) -> Curve {
    Curve::Stepped { levels }
}

pub type Row = (String, Unit, f32, f32, f32, Curve);

pub fn row(id: &str, unit: Unit, min: f32, max: f32, default: f32, curve: Curve) -> Row {
    (id.to_string(), unit, min, max, default, curve)
}

fn shape(p: &PortDesc) -> (&str, Domain, Dir, Unit) {
    (p.id.as_str(), p.domain, p.dir, p.unit)
}

pub fn table(
    kind: &str,
    scope: ScopeCap,
    cost: u32,
    ports: &[(&str, Domain, Dir, Unit)],
    rows: &[Row],
) {
    let d = module(kind).description;
    let caps = (d.kind, d.version, d.caps.scope, d.caps.latency_frames);
    assert_eq!((caps, d.caps.cost), ((kind, 1, scope, 0), cost));
    let runtime = std::mem::size_of_val(&*build(&module(kind), 48_000, &[]));
    assert_eq!(d.caps.state_bytes as usize, runtime + 4 * rows.len());
    assert_eq!(d.ports.iter().map(shape).collect::<Vec<_>>(), ports);
    assert!(d.ports.iter().all(|p| p.channels == 1 && !p.fallback));
    assert_eq!(d.params.definitions().len(), rows.len());
    for (def, expected) in d.params.definitions().iter().zip(rows) {
        let s = def.spec();
        let found = (
            def.id().to_string(),
            def.unit(),
            s.min(),
            s.max(),
            s.default_value(),
            s.curve(),
        );
        assert_eq!(&found, expected);
        assert!(s.is_modulatable() && def.is_live());
    }
}

pub fn decodes(kind: &str, set: &[(&str, f32)], keys: &[(&str, f32)]) {
    let def = module(kind);
    let at = |key: &str, value: f32| {
        let plan = fixed(&def, 48_000, 400, &[set, &[(key, value)]].concat());
        run(&def, 48_000, &plan)
    };
    for &(key, top) in keys {
        assert_ne!(at(key, 0.0), at(key, top), "{kind} {key} has no effect");
        let near = [(0.49, 0.0), (0.5, 1.0), (1.49, 1.0), (1.5, 2.0f32.min(top))];
        for (raw, level) in near
            .into_iter()
            .chain([(f32::NAN, 0.0), (-7.0, 0.0), (top + 5.0, top)])
        {
            same(&format!("{key} {raw}"), &at(key, raw), &at(key, level));
        }
    }
}

macro_rules! rule {
    ($name:ident, $call:expr) => {
        #[test]
        fn $name() {
            $call
        }
    };
}
pub(crate) use rule;

macro_rules! rules {
    ($name:ident, $kind:expr, $other:expr, $audio:expr) => {
        mod $name {
            use $crate::wrap_support::*;
            rule!(blocks_of_any_size_agree, partition($kind, $audio));
            rule!(resets_to_a_fresh_build, reset_equals_fresh($kind, $audio));
            rule!(adopt_continues_the_state, adoption($kind, $other, $audio));
            rule!(short_values_equal_full_ones, short_values($kind, $audio));
            rule!(hostile_values_stay_in_range, hostile($kind, $audio));
        }
    };
}
pub(crate) use rules;

pub fn free_phases(hz: f64, rate: u32, periods: usize) -> Vec<(u64, f64)> {
    let increment = ((hz / f64::from(rate)).min(0.5) * 4_294_967_296.0).round() as u64;
    let turns = |n: u64| n * PERIOD as u64 * increment;
    (1..=periods as u64)
        .map(|n| {
            (
                turns(n) >> 32,
                (turns(n) & 0xFFFF_FFFF) as f64 / 4_294_967_296.0,
            )
        })
        .collect()
}
