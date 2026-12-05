#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_core::{
    Addr, ClipId, Command, DeviceId, End, LaneId, LanePoint, ModuleKind, NewNote, Note, NoteId,
    ParamKey, PortDir, PortDomain, Project, Shape, Suite, SuiteInit, SuitePort, Target, Tempo,
    TempoMap, Tick, TrackId, SUITE_KIND,
};
use purloom_devices::testing::tap_def;
use purloom_devices::{EventKind, ModuleRegistry};
use purloom_engine::{
    Compiled, Engine, EngineConfig, LiveEvent, PlanNoteEvent, Processor, RenderPlan,
};

use super::compile_common::{build_with, reference_start, Studio, BUDGET};

pub type Gate = (i64, i64, u8, u8);

pub const RATE: u32 = 48_000;
pub type Script = Vec<(usize, LiveEvent)>;

pub fn on(offset: usize, pitch: u8) -> (usize, LiveEvent) {
    on_with(offset, pitch, 100)
}

pub fn on_with(offset: usize, pitch: u8, velocity: u8) -> (usize, LiveEvent) {
    let event = LiveEvent::NoteOn {
        channel: 0,
        pitch,
        velocity,
    };
    (offset, event)
}

pub fn off(offset: usize, pitch: u8) -> (usize, LiveEvent) {
    (offset, LiveEvent::NoteOff { channel: 0, pitch })
}

pub fn pedal(offset: usize, down: bool) -> (usize, LiveEvent) {
    (offset, LiveEvent::Sustain { channel: 0, down })
}

pub fn studio_with(waves: &[f32]) -> (Studio, Vec<TrackId>) {
    let mut studio = Studio::new();
    let tracks: Vec<TrackId> = waves
        .iter()
        .map(|&wave| {
            let track = studio.track();
            hand_synth(&mut studio, track, 4.0, wave, true);
            track
        })
        .collect();
    (studio, tracks)
}

pub fn start(studio: &Studio) -> (Engine, Processor) {
    Engine::new(EngineConfig::new(RATE), compiled(studio, RATE).plan).unwrap()
}

pub fn run(processor: &mut Processor, frames: usize, script: &Script) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    processor.process_with(&mut out, script);
    out
}

pub fn silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

pub fn note_clip(studio: &mut Studio, track: TrackId, start: i64, length: i64) -> ClipId {
    let id = ClipId(studio.project.next_id());
    studio.run(Command::AddNoteClip {
        track,
        start: Tick(start),
        length: Tick(length),
    });
    id
}

pub fn add_notes(studio: &mut Studio, clip: ClipId, gates: &[Gate]) -> Vec<NoteId> {
    let first = studio.project.next_id();
    let notes = gates
        .iter()
        .map(|&(start, length, key, velocity)| NewNote {
            start: Tick(start),
            length: Tick(length),
            key,
            velocity,
        })
        .collect();
    studio.run(Command::AddNotes { clip, notes });
    let rows: BTreeMap<NoteId, &Note> = studio
        .project
        .note_clip(clip)
        .unwrap()
        .notes()
        .iter()
        .map(|row| (row.id, row))
        .collect();
    (0..gates.len() as u64)
        .map(|index| {
            let id = NoteId(first + index);
            let row = rows[&id];
            let gate = gates[index as usize];
            assert_eq!((row.start.0, row.length.0, row.key, row.velocity), gate);
            id
        })
        .collect()
}

pub fn set_tempo(studio: &mut Studio, initial: u32, changes: &[(i64, u32)]) {
    let changes: Vec<(Tick, Tempo)> = changes
        .iter()
        .map(|&(tick, milli)| (Tick(tick), Tempo::from_milli_bpm(milli).unwrap()))
        .collect();
    let initial = Tempo::from_milli_bpm(initial).unwrap();
    let tempo_map = TempoMap::new(initial, &changes).unwrap();
    studio.run(Command::SetTempoMap { tempo_map });
}

pub fn frame_of(tick: i64, rate: u32, tempos: &[(i64, u32)]) -> i64 {
    let (&(_, initial), changes) = tempos.split_first().expect("a tempo map has a first tempo");
    i64::try_from(reference_start(initial, changes, tick, rate)).unwrap_or(i64::MAX)
}

pub fn gate_events(id: NoteId, (key, velocity): (u8, u8), on: i64, off: i64) -> [PlanNoteEvent; 2] {
    [
        PlanNoteEvent {
            frame: on,
            kind: EventKind::NoteOn,
            note: id.0,
            key,
            velocity: f32::from(velocity) / 127.0,
        },
        PlanNoteEvent {
            frame: off,
            kind: EventKind::NoteOff,
            note: id.0,
            key,
            velocity: 0.0,
        },
    ]
}

pub fn sorted(mut events: Vec<PlanNoteEvent>) -> Vec<PlanNoteEvent> {
    events.sort_by(|a, b| {
        let rank = |event: &PlanNoteEvent| (event.frame, event.kind == EventKind::NoteOn);
        rank(a).cmp(&rank(b)).then(a.note.cmp(&b.note))
    });
    events
}

pub fn table_of(project: &Project, track: TrackId, rate: u32) -> purloom_engine::EventTable {
    let rates = project.tempo_map().at_rate(rate).unwrap();
    purloom_engine::compile_events(project, &rates, track)
}

pub fn registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::builtin();
    registry.register_module(tap_def().unwrap()).unwrap();
    registry
}

pub fn unit(kind: &str, key: &str, value: f32) -> f64 {
    let registry = ModuleRegistry::builtin();
    let spec = registry
        .module(kind, 1)
        .unwrap()
        .description
        .params
        .get(key)
        .unwrap()
        .spec();
    f64::from(spec.normalize(value).unwrap().value())
}

pub fn node(studio: &mut Studio, owner: DeviceId, kind: &str, params: &[(&str, f64)]) -> DeviceId {
    let id = DeviceId(studio.project.next_id());
    studio.run(Command::AddNode {
        owner,
        kind: ModuleKind::new(kind).unwrap(),
        module_version: 1,
        params: params
            .iter()
            .map(|&(key, value)| (ParamKey::new(key).unwrap(), value))
            .collect(),
        inner: None,
    });
    id
}

pub type Ends<'a> = (Option<DeviceId>, &'a str);

pub fn wire(studio: &mut Studio, owner: DeviceId, from: Ends<'_>, to: Ends<'_>) {
    let end = |(node, key): Ends<'_>| End {
        node,
        key: ParamKey::new(key).unwrap(),
    };
    studio.run(Command::Connect {
        owner,
        from: end(from),
        to: end(to),
        amount: 1.0,
    });
}

pub fn suite_device(
    studio: &mut Studio,
    track: TrackId,
    ports: &[(&str, PortDomain, PortDir)],
) -> DeviceId {
    let id = DeviceId(studio.project.next_id());
    let ports = ports.iter().map(|&(key, domain, dir)| SuitePort {
        key: ParamKey::new(key).unwrap(),
        domain,
        dir,
        channels: if domain == PortDomain::Audio { 2 } else { 1 },
    });
    let position = studio
        .project
        .tracks()
        .iter()
        .find(|t| t.id == track)
        .unwrap()
        .devices
        .len();
    studio.run(Command::AddSuiteDevice {
        track,
        position,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: SuiteInit(Suite {
            ports: ports.collect(),
            ..Suite::default()
        }),
    });
    id
}

pub const ADSR: [f32; 4] = [0.005, 0.1, 0.7, 0.2];

pub struct Hand {
    pub suite: DeviceId,
    pub note: DeviceId,
    pub osc: DeviceId,
    pub adsr: DeviceId,
    pub vca: DeviceId,
}

pub fn hand_synth(studio: &mut Studio, track: TrackId, voices: f32, wave: f32, sum: bool) -> Hand {
    hand_synth_with(studio, track, voices, wave, sum, None)
}

pub struct Filtered {
    pub hand: Hand,
    pub filter: DeviceId,
}

pub fn filtered_synth(studio: &mut Studio, track: TrackId, low: f32, high: f32) -> Filtered {
    let hand = hand_synth_with(studio, track, 4.0, 0.0, true, Some((low, high)));
    let suite = studio.project.device(hand.suite).unwrap();
    let nodes = &suite.inner.as_ref().unwrap().nodes;
    let filter = nodes
        .iter()
        .find(|node| node.kind.as_str() == "purloom.keyfilter")
        .unwrap()
        .id;
    Filtered { hand, filter }
}

fn hand_synth_with(
    studio: &mut Studio,
    track: TrackId,
    voices: f32,
    wave: f32,
    sum: bool,
    filter: Option<(f32, f32)>,
) -> Hand {
    let ports = [
        ("notes", PortDomain::Event, PortDir::In),
        ("out", PortDomain::Audio, PortDir::Out),
    ];
    let suite = suite_device(studio, track, &ports);
    let note = node(
        studio,
        suite,
        "purloom.note",
        &[("voices", unit("purloom.note", "voices", voices))],
    );
    let osc = node(
        studio,
        suite,
        "purloom.osc",
        &[("wave", unit("purloom.osc", "wave", wave))],
    );
    let [attack, decay, sustain, release] = ADSR;
    let adsr = node(
        studio,
        suite,
        "purloom.adsr",
        &[
            ("attack", unit("purloom.adsr", "attack", attack)),
            ("decay", unit("purloom.adsr", "decay", decay)),
            ("sustain", unit("purloom.adsr", "sustain", sustain)),
            ("release", unit("purloom.adsr", "release", release)),
        ],
    );
    let vca = node(studio, suite, "purloom.vca", &[]);
    match filter {
        None => wire(studio, suite, (None, "notes"), (Some(note), "events")),
        Some((low, high)) => {
            let keys = [
                ("low", unit("purloom.keyfilter", "low", low)),
                ("high", unit("purloom.keyfilter", "high", high)),
            ];
            let filter = node(studio, suite, "purloom.keyfilter", &keys);
            wire(studio, suite, (None, "notes"), (Some(filter), "events"));
            wire(studio, suite, (Some(filter), "out"), (Some(note), "events"));
        }
    }
    wire(studio, suite, (Some(note), "pitch"), (Some(osc), "pitch"));
    wire(studio, suite, (Some(note), "gate"), (Some(adsr), "gate"));
    wire(studio, suite, (Some(osc), "out"), (Some(vca), "in"));
    wire(studio, suite, (Some(adsr), "env"), (Some(vca), "gain"));
    if sum {
        let sum = node(studio, suite, "purloom.voice-sum", &[]);
        wire(studio, suite, (Some(vca), "out"), (Some(sum), "in"));
        wire(studio, suite, (Some(sum), "out"), (None, "out"));
    } else {
        wire(studio, suite, (Some(vca), "out"), (None, "out"));
    }
    Hand {
        suite,
        note,
        osc,
        adsr,
        vca,
    }
}

pub fn velocity_synth(studio: &mut Studio, track: TrackId) {
    let ports = [
        ("notes", PortDomain::Event, PortDir::In),
        ("out", PortDomain::Audio, PortDir::Out),
    ];
    let suite = suite_device(studio, track, &ports);
    let voices = [("voices", unit("purloom.note", "voices", 4.0))];
    let note = node(studio, suite, "purloom.note", &voices);
    let wave = [("wave", unit("purloom.osc", "wave", 0.0))];
    let osc = node(studio, suite, "purloom.osc", &wave);
    let vca = node(studio, suite, "purloom.vca", &[]);
    let sum = node(studio, suite, "purloom.voice-sum", &[]);
    wire(studio, suite, (None, "notes"), (Some(note), "events"));
    wire(studio, suite, (Some(note), "pitch"), (Some(osc), "pitch"));
    wire(studio, suite, (Some(osc), "out"), (Some(vca), "in"));
    wire(studio, suite, (Some(note), "velocity"), (Some(vca), "gain"));
    wire(studio, suite, (Some(vca), "out"), (Some(sum), "in"));
    wire(studio, suite, (Some(sum), "out"), (None, "out"));
}

pub fn tone(key: u8, gain: f64, since_on: i64, rate: u32) -> f64 {
    let hz = 440.0 * ((f64::from(key) - 69.0) / 12.0).exp2();
    gain * (std::f64::consts::TAU * hz / f64::from(rate) * since_on as f64).sin()
}

pub fn compiled(studio: &Studio, rate: u32) -> Compiled {
    build_with(
        &studio.project,
        &mut studio.store(BUDGET),
        &registry(),
        rate,
    )
}

pub fn render_sizes(plan: RenderPlan, rate: u32, start: i64, sizes: &[usize]) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), plan).unwrap();
    engine.seek(start).unwrap();
    processor.process(&mut []);
    engine.play().unwrap();
    let mut out = Vec::new();
    for &size in sizes {
        let mut chunk = vec![0.0; size * 2];
        processor.process(&mut chunk);
        out.extend_from_slice(&chunk);
    }
    out
}

pub fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

pub fn decode_float(bytes: &[u8]) -> Vec<f32> {
    let mut reader = purloom_audio_io::WavReader::new(bytes).unwrap();
    let mut all = Vec::new();
    let mut buffer = vec![0.0; 2_000];
    loop {
        let frames = reader.read_frames(&mut buffer).unwrap();
        if frames == 0 {
            return all;
        }
        all.extend_from_slice(&buffer[..frames * 2]);
    }
}

pub struct Probe {
    pub suite: DeviceId,
    pub math: DeviceId,
    pub tap: DeviceId,
}

pub fn math_probe(studio: &mut Studio, track: TrackId) -> Probe {
    let suite = suite_device(studio, track, &[]);
    let math = node(studio, suite, "purloom.math", &[]);
    let tap = node(studio, suite, "test.tap", &[]);
    wire(studio, suite, (Some(math), "out"), (Some(tap), "in"));
    Probe { suite, math, tap }
}

pub fn lane_point(tick: i64, value: f64, hold: bool) -> LanePoint {
    let shape = if hold { Shape::Hold } else { Shape::Linear };
    LanePoint {
        tick: Tick(tick),
        value,
        shape,
    }
}

pub fn add_lane(studio: &mut Studio, target: Target, points: Vec<LanePoint>) -> LaneId {
    let id = LaneId(studio.project.next_id());
    studio.run(Command::AddLane { target, points });
    id
}

pub fn param(device: DeviceId, key: &str) -> Target {
    Target::Param(Addr {
        device,
        key: ParamKey::new(key).unwrap(),
    })
}

pub fn lane_oracle(points: &[(i64, f64, bool)], frame: i64) -> f64 {
    let Some(&(first_frame, first, _)) = points.first() else {
        return 0.0;
    };
    if frame < first_frame {
        return first;
    }
    let at = points.iter().rposition(|point| point.0 <= frame).unwrap();
    let (f0, v0, hold) = points[at];
    match points.get(at + 1) {
        None => v0,
        Some(_) if hold => v0,
        Some(&(f1, v1, _)) if f1 > f0 => v0 + (v1 - v0) * (frame - f0) as f64 / (f1 - f0) as f64,
        Some(_) => v0,
    }
}

pub fn ramp_step(before: f32, target: f32, position: usize, length: usize) -> f32 {
    if position + 1 >= length {
        return target;
    }
    let step = (target - before) / length as f32;
    (0..=position).fold(before, |value, _| value + step)
}

pub fn ideal_bus(
    frames: usize,
    swaps: &[usize],
    target_at: impl Fn(usize, usize) -> [f64; 2],
) -> Vec<[f64; 2]> {
    let mut out = Vec::with_capacity(frames);
    let mut value = [0.0_f64; 2];
    let (mut goal, mut start) = ([0.0_f64; 2], [0.0_f64; 2]);
    let (mut from, mut until) = (0_usize, 0_usize);
    for frame in 0..frames {
        if frame % 32 == 0 || swaps.contains(&frame) {
            let end = (frame / 32 + 1) * 32;
            let target = target_at(frame, end);
            if frame == 0 {
                goal = target;
            } else if target != goal {
                (goal, start, from, until) = (target, value, frame, end);
            }
        }
        if frame < until {
            let along = (frame + 1 - from) as f64 / (until - from) as f64;
            value = [0, 1].map(|side| start[side] + (goal[side] - start[side]) * along);
        } else {
            value = goal;
        }
        out.push(value);
    }
    out
}
