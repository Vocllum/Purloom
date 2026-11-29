#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_devices::{ModuleRegistry, StereoEffect};
use purloom_engine::{
    Engine, EngineConfig, Instrument, PlanBus, PlanClip, PlanNote, PlanTrack, ProcessStats,
    RenderPlan,
};

pub const RATE: u32 = 48_000;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn sample(&mut self) -> f32 {
        (self.unit() * 2.0 - 1.0) as f32
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }
}

pub fn noise(frames: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    (0..frames).map(|_| rng.sample()).collect()
}

pub fn counting(frames: usize) -> Vec<f32> {
    (0..frames).map(|index| index as f32 + 1.0).collect()
}

pub fn mono(samples: &[f32]) -> Arc<Pcm> {
    Arc::new(Pcm::new(1, samples.into()).unwrap())
}

pub fn stereo(left: &[f32], right: &[f32]) -> Arc<Pcm> {
    assert_eq!(left.len(), right.len());
    let interleaved: Vec<f32> = left.iter().zip(right).flat_map(|(&l, &r)| [l, r]).collect();
    Arc::new(Pcm::new(2, interleaved.into()).unwrap())
}

pub fn clip(pcm: &Arc<Pcm>, start: i64, pcm_start: u64, frames: u64) -> PlanClip {
    PlanClip {
        pcm: Arc::clone(pcm),
        start,
        pcm_start,
        frames,
        fade_in: 0,
        fade_out: 0,
        gain: 1.0,
        fade_in_curve: 0.0,
        fade_out_curve: 0.0,
        reverse: false,
        loop_frames: None,
        pitch_semitones: 0.0,
    }
}

pub fn whole(pcm: &Arc<Pcm>, start: i64) -> PlanClip {
    clip(pcm, start, 0, pcm.frames)
}

pub fn bus(id: u64, clips: Vec<PlanClip>, target: [f32; 2]) -> PlanBus {
    bus_with(id, clips, Vec::new(), target)
}

pub fn bus_with(
    id: u64,
    clips: Vec<PlanClip>,
    chain: Vec<Box<dyn StereoEffect>>,
    target: [f32; 2],
) -> PlanBus {
    PlanBus::new(id, clips, chain, target).unwrap()
}

pub fn plan_at(rate: u32, buses: Vec<PlanBus>) -> RenderPlan {
    RenderPlan::empty().with_buses(rate, buses).unwrap()
}

pub fn plan(buses: Vec<PlanBus>) -> RenderPlan {
    plan_at(RATE, buses)
}

pub fn config_at(rate: u32) -> EngineConfig {
    EngineConfig {
        voices: 4,
        ..EngineConfig::new(rate)
    }
}

pub fn config() -> EngineConfig {
    config_at(RATE)
}

pub fn render(plan: RenderPlan, frames: usize, block: usize) -> Vec<f32> {
    let rate = plan.rate().unwrap_or(RATE);
    let (mut engine, mut processor) = Engine::new(config_at(rate), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        processor.process(chunk);
    }
    out
}

pub fn render_stats(plan: RenderPlan, frames: usize, block: usize) -> (Vec<f32>, ProcessStats) {
    let rate = plan.rate().unwrap_or(RATE);
    let (mut engine, mut processor) = Engine::new(config_at(rate), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        processor.process(chunk);
    }
    (out, processor.stats())
}

pub fn render_with(
    plan: RenderPlan,
    frames: usize,
    block: usize,
    setup: impl FnOnce(&mut Engine),
) -> Vec<f32> {
    let rate = plan.rate().unwrap_or(RATE);
    let (mut engine, mut processor) = Engine::new(config_at(rate), plan).unwrap();
    setup(&mut engine);
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        processor.process(chunk);
    }
    out
}

pub fn left(out: &[f32]) -> Vec<f32> {
    out.iter().step_by(2).copied().collect()
}

pub fn right(out: &[f32]) -> Vec<f32> {
    out.iter().skip(1).step_by(2).copied().collect()
}

pub fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

pub fn assert_same_bits(label: &str, expected: &[f32], actual: &[f32]) {
    assert_eq!(expected.len(), actual.len(), "{label}: lengths differ");
    if let Some(index) = expected
        .iter()
        .zip(actual)
        .position(|(a, b)| a.to_bits() != b.to_bits())
    {
        panic!(
            "{label}: sample {index} (frame {}) is {:e} (bits {:#x}), expected {:e} (bits {:#x})",
            index / 2,
            actual[index],
            actual[index].to_bits(),
            expected[index],
            expected[index].to_bits()
        );
    }
}

pub struct HardClip(pub f32);

impl StereoEffect for HardClip {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample = sample.clamp(-self.0, self.0);
        }
    }
}

pub struct Scale(pub f32);

impl StereoEffect for Scale {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample *= self.0;
        }
    }
}

pub struct Feedback {
    coefficient: f32,
    state: [f32; 2],
}

impl Feedback {
    pub fn new(coefficient: f32) -> Self {
        Self {
            coefficient,
            state: [0.0; 2],
        }
    }
}

impl StereoEffect for Feedback {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (channel, samples) in [left, right].into_iter().enumerate() {
            for sample in samples {
                self.state[channel] = *sample + self.coefficient * self.state[channel];
                *sample = self.state[channel];
            }
        }
    }
}

pub struct Emit(pub f32);

impl StereoEffect for Emit {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.fill(self.0);
        right.fill(self.0);
    }
}

pub struct Probe {
    pcm: Arc<Pcm>,
    seen: Arc<AtomicUsize>,
    lowest: Arc<AtomicUsize>,
}

impl Probe {
    pub fn sharing(pcm: &Arc<Pcm>, seen: &Arc<AtomicUsize>, lowest: &Arc<AtomicUsize>) -> Self {
        Self {
            pcm: Arc::clone(pcm),
            seen: Arc::clone(seen),
            lowest: Arc::clone(lowest),
        }
    }

    pub fn new(pcm: &Arc<Pcm>) -> (Self, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let seen = Arc::new(AtomicUsize::new(0));
        let lowest = Arc::new(AtomicUsize::new(usize::MAX));
        let probe = Self {
            pcm: Arc::clone(pcm),
            seen: Arc::clone(&seen),
            lowest: Arc::clone(&lowest),
        };
        (probe, seen, lowest)
    }
}

impl StereoEffect for Probe {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        let count = Arc::strong_count(&self.pcm);
        self.seen.fetch_max(count, Ordering::Relaxed);
        self.lowest.fetch_min(count, Ordering::Relaxed);
    }
}

pub fn peq(rate: u32) -> Box<dyn StereoEffect> {
    let registry = ModuleRegistry::builtin();
    let entry = registry.get("purloom.peq", 1).unwrap();
    let values = entry
        .actual_values([("freq", 0.5), ("q", 0.5), ("gain_db", 0.75)])
        .values;
    (entry.build)(&values, rate)
}

pub fn notes_plan() -> RenderPlan {
    RenderPlan::new(vec![PlanTrack {
        instrument: Instrument::Pluck,
        gain: 0.5,
        pan: 0.2,
        notes: (0..6)
            .map(|index| PlanNote {
                start: 300 + index * 1_500,
                length: 800,
                pitch: 48 + 5 * index as u8,
                velocity: 0.7,
            })
            .collect(),
    }])
    .unwrap()
}
