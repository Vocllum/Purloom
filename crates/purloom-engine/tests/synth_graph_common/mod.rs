#![allow(dead_code)]

pub mod model;

use purloom_core::{
    Command, DeviceId, End, LaneId, LanePoint, ModuleKind, ParamKey, Project, SuiteDef, TrackId,
    Wire, WireId, SUITE_KIND,
};
use purloom_devices::{ModuleRegistry, Normalized};
use purloom_engine::factory_def;

use super::compile_common::{build_with, samples, Studio, BUDGET};
use super::instrument_common::{
    add_lane, add_notes, frame_of, lane_oracle, lane_point, note_clip, param, registry, set_tempo,
    unit, Gate,
};

pub const KIND: &str = "purloom.basic-synth";
pub const RATES: [u32; 3] = [44_100, 48_000, 96_000];
pub const SECONDS: usize = 3;
pub const START: i64 = 480;
pub const TEMPO: [(i64, u32); 1] = [(0, 120_000)];
pub const GATES: [Gate; 3] = [(0, 960, 60, 100), (960, 960, 64, 90), (1445, 1920, 67, 80)];
pub const LANE: [(i64, f64); 2] = [(0, 0.05), (5_760, 0.95)];

pub const NOTE: u32 = 1;
pub const OSC: u32 = 2;
pub const LOWPASS: u32 = 3;
pub const VCA: u32 = 4;
pub const ENVELOPE: u32 = 5;
pub const LFO: u32 = 6;
pub const MATH: u32 = 7;
pub const LEVEL: u32 = 8;
pub const SUM: u32 = 9;

pub struct Synth {
    pub studio: Studio,
    pub track: TrackId,
    pub suite: DeviceId,
    pub lane: LaneId,
}

pub fn node_of(project: &Project, suite: DeviceId, def: u32) -> DeviceId {
    let inner = project.device(suite).unwrap().inner.as_ref().unwrap();
    inner.nodes.iter().find(|node| node.def == def).unwrap().id
}

pub fn end_of(project: &Project, suite: DeviceId, (def, name): (u32, &str)) -> End {
    End {
        node: (def != 0).then(|| node_of(project, suite, def)),
        key: key(name),
    }
}

fn wire_between<'a>(
    project: &'a Project,
    suite: DeviceId,
    from: (u32, &str),
    to: (u32, &str),
) -> &'a Wire {
    let inner = project.device(suite).unwrap().inner.as_ref().unwrap();
    let (from, to) = (end_of(project, suite, from), end_of(project, suite, to));
    let found = inner
        .wires
        .iter()
        .find(|wire| wire.from == from && wire.to == to);
    found.unwrap()
}

pub fn wire_of(project: &Project, suite: DeviceId, from: (u32, &str), to: (u32, &str)) -> WireId {
    wire_between(project, suite, from, to).id
}

pub fn amount_of(project: &Project, suite: DeviceId, from: (u32, &str), to: (u32, &str)) -> f64 {
    wire_between(project, suite, from, to).amount
}

pub fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

pub fn add_suite(track: TrackId, def: SuiteDef) -> Command {
    Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    }
}

pub fn instantiate(studio: &mut Studio, track: TrackId) -> DeviceId {
    let def = factory_def(KIND, 1).unwrap().unwrap();
    let suite = DeviceId(studio.project.next_id());
    studio.run(add_suite(track, def));
    suite
}

pub fn lane_points() -> Vec<LanePoint> {
    let point = |&(tick, value): &(i64, f64)| lane_point(tick, value, false);
    LANE.iter().map(point).collect()
}

pub fn basic_synth_project() -> Synth {
    synth_with_voices(Some(4.0))
}

pub fn synth_with_voices(voices: Option<f32>) -> Synth {
    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 120_000, &[]);
    let suite = instantiate(&mut studio, track);
    if let Some(voices) = voices {
        let note = node_of(&studio.project, suite, NOTE);
        studio.run(Command::SetDeviceParam {
            id: note,
            key: key("voices"),
            value: unit("purloom.note", "voices", voices),
        });
    }
    let lane = add_lane(&mut studio, param(suite, "cutoff"), lane_points());
    let clip = note_clip(&mut studio, track, START, 5_760);
    add_notes(&mut studio, clip, &GATES);
    Synth {
        studio,
        track,
        suite,
        lane,
    }
}

impl Synth {
    pub fn node(&self, def: u32) -> DeviceId {
        node_of(&self.studio.project, self.suite, def)
    }

    pub fn set(&mut self, def: u32, name: &str, value: f64) {
        let id = self.node(def);
        let key = key(name);
        self.studio.run(Command::SetDeviceParam { id, key, value });
    }

    pub fn connect(
        &mut self,
        from: (Option<DeviceId>, &str),
        to: (Option<DeviceId>, &str),
        amount: f64,
    ) {
        let end = |(node, name): (Option<DeviceId>, &str)| End {
            node,
            key: key(name),
        };
        self.studio.run(Command::Connect {
            owner: self.suite,
            from: end(from),
            to: end(to),
            amount,
        });
    }

    pub fn cut(&mut self, from: (u32, &str), to: (u32, &str)) {
        let id = wire_of(&self.studio.project, self.suite, from, to);
        self.studio.run(Command::Disconnect { id });
    }

    pub fn envelope_only(&mut self) {
        self.cut((VCA, "out"), (LEVEL, "in"));
        let (adsr, level) = (self.node(ENVELOPE), self.node(LEVEL));
        self.connect((Some(adsr), "env"), (Some(level), "in"), 1.0);
    }

    pub fn render(&self, rate: u32, block: usize) -> Vec<f32> {
        render_with(&self.studio, &registry(), rate, block)
    }
}

pub fn frame(tick: i64, rate: u32) -> i64 {
    frame_of(tick, rate, &TEMPO)
}

#[derive(Clone, Copy, Debug)]
pub struct Voice {
    pub on: i64,
    pub off: i64,
    pub key: u8,
    pub velocity: f32,
}

pub fn voices(rate: u32) -> Vec<Voice> {
    let voice = |&(start, length, key, velocity): &Gate| Voice {
        on: frame(START + start, rate),
        off: frame(START + start + length, rate),
        key,
        velocity: f32::from(velocity) / 127.0,
    };
    GATES.iter().map(voice).collect()
}

pub fn silent_before_the_first_note(left: &[f32], rate: u32) {
    let first = voices(rate)[0].on as usize;
    assert_eq!(first, rate as usize / 4, "rate {rate}");
    assert!(
        left[..first].iter().all(|sample| sample.to_bits() == 0),
        "rate {rate}"
    );
    let onset = &left[first..first + 400];
    assert!(onset.iter().any(|sample| *sample != 0.0), "rate {rate}");
}

pub fn silent_after_the_last_voice(left: &[f32], expected: &[f64], rate: u32) {
    let last = expected.iter().rposition(|level| *level != 0.0).unwrap();
    let idle = &left[last + 1..];
    assert!(idle.len() >= rate as usize / 2, "rate {rate}");
    assert!(
        idle.iter().all(|sample| sample.to_bits() == 0),
        "rate {rate}"
    );
}

pub fn actual(kind: &str, name: &str, stored: f64) -> f32 {
    let registry = ModuleRegistry::builtin();
    let definition = registry
        .module(kind, 1)
        .unwrap()
        .description
        .params
        .get(name);
    let spec = definition.unwrap().spec();
    spec.denormalize(Normalized::new(stored as f32).unwrap())
}

pub fn stored(project: &Project, id: DeviceId, name: &str) -> f64 {
    project.device(id).unwrap().params[&key(name)]
}

pub fn left_right(interleaved: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let pick = |offset: usize| {
        interleaved
            .iter()
            .skip(offset)
            .step_by(2)
            .copied()
            .collect()
    };
    (pick(0), pick(1))
}

pub fn adsr_actual(project: &Project, suite: DeviceId) -> [f32; 4] {
    let id = node_of(project, suite, ENVELOPE);
    ["attack", "decay", "sustain", "release"]
        .map(|name| actual("purloom.adsr", name, stored(project, id, name)))
}

pub fn peak_error(heard: &[f32], expected: &[f64]) -> (f64, f64) {
    let peak = expected
        .iter()
        .fold(0.0_f64, |peak, value| peak.max(value.abs()));
    let worst = heard
        .iter()
        .zip(expected)
        .fold(0.0_f64, |worst, (heard, wanted)| {
            worst.max((f64::from(*heard) - wanted).abs())
        });
    (worst, peak)
}

pub fn render_span(
    studio: &Studio,
    registry: &ModuleRegistry,
    rate: u32,
    block: usize,
    frames: u64,
) -> Vec<f32> {
    let built = build_with(&studio.project, &mut studio.store(BUDGET), registry, rate);
    samples(built, rate, 0, frames, block)
}

pub fn render_with(
    studio: &Studio,
    registry: &ModuleRegistry,
    rate: u32,
    block: usize,
) -> Vec<f32> {
    render_span(studio, registry, rate, block, rate as u64 * SECONDS as u64)
}

pub fn same_modulo_next_id(left: &Project, right: &Project) -> bool {
    left.tracks() == right.tracks()
        && left.note_clips() == right.note_clips()
        && left.lanes() == right.lanes()
        && left.tempo_map() == right.tempo_map()
        && left.meter_map() == right.meter_map()
        && left.loop_range() == right.loop_range()
        && left.preferred_sample_rate() == right.preferred_sample_rate()
        && left.assets() == right.assets()
        && left.clips() == right.clips()
}

pub fn lfo_increment(project: &Project, suite: DeviceId, rate: u32) -> u64 {
    let rate_value = stored(project, node_of(project, suite, LFO), "rate");
    let hertz = f64::from(actual("purloom.lfo", "rate", rate_value));
    ((hertz / f64::from(rate)).min(0.5) * 4_294_967_296.0).round() as u64
}

pub fn lane_frames(rate: u32) -> Vec<(i64, f64, bool)> {
    let point = |&(tick, value): &(i64, f64)| (frame(tick, rate), f64::from(value as f32), false);
    LANE.iter().map(point).collect()
}

pub fn cutoff_at(points: &[(i64, f64, bool)], increment: u64, end: i64) -> f64 {
    let lane = lane_oracle(points, end);
    let turns = (end as u64 * increment) & 0xFFFF_FFFF;
    let sine = (std::f64::consts::TAU * turns as f64 / 4_294_967_296.0).sin();
    (lane + 0.4 * 0.5 * sine).clamp(0.0, 1.0)
}
