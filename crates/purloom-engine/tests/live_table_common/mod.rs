#![allow(dead_code)]

use purloom_core::{NoteId, TrackId};
use purloom_engine::{
    compile_track, Budget, Engine, EngineConfig, EventTable, LiveEvent, PlanBus, ProcessStats,
    RenderPlan,
};

use super::compile_common::{SplitMix, Studio, BUDGET};
use super::instrument_common::{gate_events, hand_synth, registry, sorted, Hand};

pub const RATE: u32 = 48_000;

pub type Note = (u64, i64, i64, u8);
pub type Act<'a> = Box<dyn FnOnce(&mut Engine) + 'a>;

pub fn table(notes: &[Note]) -> EventTable {
    let gates = notes
        .iter()
        .flat_map(|&(id, on, off, key)| gate_events(NoteId(id), (key, 100), on, off));
    let mut offs: Vec<(u64, i64)> = notes.iter().map(|&(id, _, off, _)| (id, off)).collect();
    offs.sort_unstable();
    EventTable {
        events: sorted(gates.collect()).into_boxed_slice(),
        offs: offs.into_boxed_slice(),
    }
}

pub struct Rig {
    pub studio: Studio,
    pub track: TrackId,
    pub hand: Hand,
}

pub fn rig(voices: f32) -> Rig {
    let mut studio = Studio::new();
    let track = studio.track();
    let hand = hand_synth(&mut studio, track, voices, 0.0, true);
    Rig {
        studio,
        track,
        hand,
    }
}

impl Rig {
    pub fn id(&self) -> u64 {
        self.track.0
    }

    pub fn bus_of(&self, events: EventTable) -> PlanBus {
        let store = self.studio.store(BUDGET);
        let mut budget = Budget::new();
        let project = &self.studio.project;
        let built = compile_track(project, &store, &registry(), RATE, self.track, &mut budget);
        let mut bus = built.unwrap().bus;
        bus.events = events;
        bus
    }

    pub fn plan_of(&self, events: EventTable) -> RenderPlan {
        let buses = vec![self.bus_of(events)];
        RenderPlan::empty().with_buses(RATE, buses).unwrap()
    }

    pub fn plan(&self, notes: &[Note]) -> RenderPlan {
        self.plan_of(table(notes))
    }
}

pub fn inert() -> Act<'static> {
    Box::new(|_| {})
}

pub fn arm(bus: u64) -> Act<'static> {
    Box::new(move |engine| engine.arm(Some(bus)).unwrap())
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Events,
    Bus,
    Plan,
}

pub const KINDS: [Kind; 3] = [Kind::Events, Kind::Bus, Kind::Plan];

pub fn swap_table(kind: Kind, rig: &Rig, events: EventTable) -> Act<'_> {
    Box::new(move |engine| match kind {
        Kind::Events => engine.swap_events(rig.id(), events).unwrap(),
        Kind::Bus => engine.swap_bus(RATE, rig.bus_of(events)).unwrap(),
        Kind::Plan => engine.swap_plan(rig.plan_of(events)).unwrap(),
    })
}

pub fn swap<'a>(kind: Kind, rig: &'a Rig, notes: &[Note]) -> Act<'a> {
    swap_table(kind, rig, table(notes))
}

#[derive(Clone, Copy)]
pub enum Cut {
    Fixed(usize),
    Seeded(u64),
}

pub fn sizes(cut: Cut, marks: &[usize], frames: usize) -> Vec<usize> {
    let mut random = SplitMix(match cut {
        Cut::Seeded(seed) => seed,
        Cut::Fixed(_) => 0,
    });
    let (mut sizes, mut from) = (Vec::new(), 0);
    for &mark in marks.iter().chain([&frames]) {
        let mut left = mark - from;
        while left > 0 {
            let size = match cut {
                Cut::Fixed(block) => block,
                Cut::Seeded(_) => random.below(900) as usize + 1,
            };
            sizes.push(size.min(left));
            left -= size.min(left);
        }
        from = mark;
    }
    sizes
}

pub struct Run {
    pub out: Vec<f32>,
    pub stats: ProcessStats,
}

pub fn play(
    plan: RenderPlan,
    cut: Cut,
    frames: usize,
    acts: Vec<(usize, Act<'_>)>,
    script: &[(usize, LiveEvent)],
) -> Run {
    play_at(RATE, plan, cut, frames, acts, script)
}

pub fn play_at(
    rate: u32,
    plan: RenderPlan,
    cut: Cut,
    frames: usize,
    mut acts: Vec<(usize, Act<'_>)>,
    script: &[(usize, LiveEvent)],
) -> Run {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), plan).unwrap();
    let marks: Vec<usize> = acts.iter().map(|(frame, _)| *frame).collect();
    engine.play().unwrap();
    let mut out: Vec<f32> = Vec::new();
    for size in sizes(cut, &marks, frames) {
        let at = out.len() / 2;
        while acts.first().is_some_and(|(frame, _)| *frame == at) {
            let (_, act) = acts.remove(0);
            act(&mut engine);
        }
        let local: Vec<(usize, LiveEvent)> = script
            .iter()
            .filter(|(frame, _)| (at..at + size).contains(frame))
            .map(|&(frame, event)| (frame - at, event))
            .collect();
        let mut chunk = vec![0.0; size * 2];
        processor.process_with(&mut chunk, &local);
        out.extend_from_slice(&chunk);
    }
    Run {
        out,
        stats: processor.stats(),
    }
}

pub fn peak(frames: &[f32]) -> f32 {
    frames
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}
