#![allow(dead_code)]

use purloom_audio_io::AssetStore;
use purloom_core::{Command, DeviceId, ParamKey, TrackId};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, compile_track, prepare_assets, Budget, Compiled, Engine, PlanBus, Processor,
    RenderPlan, TrackBuild,
};

use super::common::{config_at, noise, Rng};
use super::compile_common::{Studio, BUDGET};
use super::compile_graph_common::{Bench, PORTS};

pub const RATES: [u32; 3] = [44_100, 48_000, 96_000];
pub const FRAMES: usize = 5_000;
pub const SWAP_AT: usize = 2_048;
pub const BOOST: [(&str, f64); 3] = [("freq", 0.55), ("q", 0.3), ("gain_db", 0.9)];

pub fn partitions() -> Vec<Vec<usize>> {
    let mut random = Rng::new(0x5EED_0001);
    let mut all: Vec<Vec<usize>> = [1, 7, 32, 64, 512].map(|size| vec![size]).to_vec();
    all.push((0..64).map(|_| 1 + random.below(300)).collect());
    all
}

pub fn sine(frames: usize, hz: f64, rate: u32) -> Vec<f32> {
    let omega = std::f64::consts::TAU * hz / f64::from(rate);
    let at = |index: usize| (index / 2) as f64 * omega;
    let sample = |index: usize| match index % 2 {
        0 => 0.6 * at(index).sin(),
        _ => 0.5 * (at(index) + 0.9).sin(),
    };
    (0..frames * 2).map(|index| sample(index) as f32).collect()
}

pub fn store(studio: &Studio, rate: u32) -> AssetStore {
    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, rate).unwrap();
    store
}

pub fn legacy_registry() -> ModuleRegistry {
    let builtin = ModuleRegistry::builtin();
    let mut registry = ModuleRegistry::new();
    for kind in ["purloom.gain", "purloom.peq"] {
        let entry = builtin.get(kind, 1).unwrap().clone();
        registry.register(entry).unwrap();
    }
    registry
}

const DEVICES: [(&str, &[(&str, f64)]); 4] = [
    ("purloom.gain", &[("gain_db", 0.6)]),
    (
        "purloom.peq",
        &[("freq", 0.55), ("q", 0.3), ("gain_db", 0.8)],
    ),
    ("x.unknown", &[]),
    ("purloom.peq", &[("freq", 0.2), ("gain_db", 0.3)]),
];

pub fn world(seed: u64, rate: u32) -> Studio {
    let mut random = Rng::new(seed);
    let mut bench = Bench::new();
    if random.below(2) == 0 {
        bench.nested(1, (1.0, 1.0));
    }
    let mut tracks = vec![bench.track];
    let mut studio = bench.studio;
    for _ in 0..2 + random.below(3) {
        tracks.push(studio.track());
    }
    for (index, &track) in tracks.iter().enumerate() {
        let frames = 1_500 + random.below(1_500);
        let samples = noise(frames * 2, seed + index as u64);
        let asset = studio.float(&format!("t{index}.wav"), &samples, 2, rate);
        studio.clip(track, asset, random.below(60) as i64, 0, frames as i64);
        let pan = random.sample();
        let (mute, solo) = (random.below(5) == 0, random.below(8) == 0);
        studio.mix(track, 0.4 + random.unit() as f32, pan, mute, solo);
        for _ in 0..random.below(3) {
            let (kind, params) = DEVICES[random.below(DEVICES.len())];
            studio.device(track, kind, 1, random.below(6) != 0, params);
        }
    }
    studio
}

#[derive(Clone, Copy, Debug)]
pub enum Swap {
    Bus,
    Plan,
}

pub const SWAPS: [Swap; 2] = [Swap::Bus, Swap::Plan];

pub struct Scene {
    pub studio: Studio,
    pub store: AssetStore,
    pub registry: ModuleRegistry,
    pub rate: u32,
    pub tracks: [TrackId; 3],
    pub peq: DeviceId,
}

impl Scene {
    pub fn new(rate: u32) -> Self {
        let mut studio = Studio::new();
        let tracks = [studio.track(), studio.track(), studio.track()];
        let length = FRAMES + 1_000;
        let tone = studio.float("tone.wav", &sine(length, 900.0, rate), 2, rate);
        let hiss = studio.float("hiss.wav", &noise(length * 2, 5), 2, rate);
        let mixes = [(0.9, -1.0), (0.8, 1.0), (1.0, 1.0)];
        for ((&track, asset), (gain, pan)) in tracks.iter().zip([tone, hiss, tone]).zip(mixes) {
            studio.clip(track, asset, 0, 0, length as i64);
            studio.mix(track, gain, pan, false, false);
        }
        let peq = studio.device(tracks[0], "purloom.peq", 1, true, &BOOST);
        studio.device(tracks[1], "purloom.gain", 1, true, &[("gain_db", 0.6)]);
        Self {
            store: store(&studio, rate),
            studio,
            registry: ModuleRegistry::builtin(),
            rate,
            tracks,
            peq,
        }
    }

    pub fn compiled(&self) -> Compiled {
        compile(&self.studio.project, &self.store, &self.registry, self.rate).unwrap()
    }

    pub fn build(&self, track: TrackId) -> TrackBuild {
        let (project, mut budget) = (&self.studio.project, Budget::new());
        let (store, registry) = (&self.store, &self.registry);
        compile_track(project, store, registry, self.rate, track, &mut budget).unwrap()
    }

    pub fn bus(&self, track: TrackId) -> PlanBus {
        self.build(track).bus
    }

    pub fn swept(rate: u32, depth: f64) -> Self {
        let mut scene = Self::new(rate);
        let mut bench = Bench {
            studio: scene.studio,
            track: scene.tracks[0],
        };
        let suite = bench.suite(None, &PORTS);
        let cutoff = [("cutoff", 0.5), ("q", 0.6)];
        let lowpass = bench.leaf(Some(suite), "purloom.lowpass", &cutoff);
        let lfo = bench.leaf(Some(suite), "purloom.lfo", &[("rate", 0.95)]);
        bench.pipe(suite, lowpass, (1.0, 1.0));
        bench.wire(suite, (Some(lfo), "out"), (Some(lowpass), "cutoff"), depth);
        scene.studio = bench.studio;
        scene
    }

    pub fn shaped(rate: u32, shape: usize) -> Self {
        let mut scene = Self::new(rate);
        if shape != 1 && shape != 2 {
            scene.studio.run(Command::RemoveDevice { id: scene.peq });
        }
        if shape >= 2 {
            let gain = [("gain_db", 0.4)];
            scene
                .studio
                .device(scene.tracks[0], "purloom.gain", 1, true, &gain);
        }
        scene
    }

    pub fn swap(&self, kind: Swap) -> Box<dyn FnOnce(&mut Engine)> {
        let rate = self.rate;
        match kind {
            Swap::Bus => {
                let bus = self.bus(self.tracks[0]);
                Box::new(move |engine| engine.swap_bus(rate, bus).unwrap())
            }
            Swap::Plan => {
                let plan = self.compiled().plan;
                Box::new(move |engine| engine.swap_plan(plan).unwrap())
            }
        }
    }

    pub fn set_peq(&mut self, key: &str, value: f64) {
        let key = ParamKey::new(key).unwrap();
        let id = self.peq;
        self.studio.run(Command::SetDeviceParam { id, key, value });
    }
}

pub struct Played {
    pub out: Vec<f32>,
    pub engine: Engine,
    pub processor: Processor,
}

pub fn play(
    plan: RenderPlan,
    rate: u32,
    sizes: &[usize],
    mut hook: impl FnMut(usize, &mut Engine),
) -> Played {
    let (mut engine, mut processor) = Engine::new(config_at(rate), plan).unwrap();
    engine.play().unwrap();
    let mut out = Vec::with_capacity(FRAMES * 2);
    let mut next = 0;
    while out.len() < FRAMES * 2 {
        let now = out.len() / 2;
        hook(now, &mut engine);
        let size = sizes[next % sizes.len()].min(FRAMES - now);
        next += 1;
        let from = out.len();
        out.resize(from + size * 2, 0.0);
        processor.process(&mut out[from..]);
    }
    Played {
        out,
        engine,
        processor,
    }
}

pub fn once(frame: usize, act: impl FnOnce(&mut Engine)) -> impl FnMut(usize, &mut Engine) {
    let mut act = Some(act);
    move |now, engine| {
        if let Some(act) = act.take_if(|_| now >= frame) {
            act(engine);
        }
    }
}

pub fn both(
    mut first: impl FnMut(usize, &mut Engine),
    mut second: impl FnMut(usize, &mut Engine),
) -> impl FnMut(usize, &mut Engine) {
    move |now, engine| {
        first(now, engine);
        second(now, engine);
    }
}
