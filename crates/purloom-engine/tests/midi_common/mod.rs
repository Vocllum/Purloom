#![allow(dead_code)]

use std::sync::Arc;

use purloom_engine::{
    DeviceFormat, Engine, EngineConfig, Instrument, LiveConfig, LiveEvent, ManualClock, MidiPorts,
    MidiSender, PlanNote, PlanTrack, Processor, Pump, PumpConfig, RenderPlan, Telemetry,
};

use crate::common;
use crate::host_common::{Callback, SimDriver};

pub const NANOS: u64 = 1_000_000_000;

pub fn on(channel: u8, pitch: u8, velocity: u8) -> LiveEvent {
    LiveEvent::NoteOn {
        channel,
        pitch,
        velocity,
    }
}

pub fn off(channel: u8, pitch: u8) -> LiveEvent {
    LiveEvent::NoteOff { channel, pitch }
}

pub fn pedal(channel: u8, down: bool) -> LiveEvent {
    LiveEvent::Sustain { channel, down }
}

pub fn notes_off(channel: u8) -> LiveEvent {
    LiveEvent::AllNotesOff { channel }
}

pub fn velocity_of(value: u8) -> f32 {
    f32::from(value) / 127.0
}

pub fn pad_config(voices: usize) -> EngineConfig {
    EngineConfig {
        voices,
        live: LiveConfig {
            instrument: Instrument::Pad,
            ..LiveConfig::default()
        },
        ..EngineConfig::new(common::RATE)
    }
}

pub fn pluck_config(voices: usize) -> EngineConfig {
    pluck_config_at(common::RATE, voices)
}

pub fn pluck_config_at(rate: u32, voices: usize) -> EngineConfig {
    EngineConfig {
        voices,
        ..EngineConfig::new(rate)
    }
}

pub fn live_processor(config: EngineConfig) -> (Engine, Processor) {
    Engine::new(config, RenderPlan::empty()).unwrap()
}

pub fn live_render(config: EngineConfig, frames: usize, events: &[(usize, LiveEvent)]) -> Vec<f32> {
    let (_engine, mut processor) = live_processor(config);
    let mut out = vec![0.0; frames * 2];
    processor.process_with(&mut out, events);
    out
}

pub fn events_for_block(
    events: &[(usize, LiveEvent)],
    start: usize,
    len: usize,
) -> Vec<(usize, LiveEvent)> {
    events
        .iter()
        .filter(|(frame, _)| (start..start + len).contains(frame))
        .map(|&(frame, event)| (frame - start, event))
        .collect()
}

pub fn note(start: i64, length: i64, pitch: u8, velocity: f32) -> PlanNote {
    PlanNote {
        start,
        length,
        pitch,
        velocity,
    }
}

pub fn track(instrument: Instrument, gain: f32, pan: f32, notes: Vec<PlanNote>) -> PlanTrack {
    PlanTrack {
        instrument,
        gain,
        pan,
        notes,
    }
}

pub fn plan_render(config: EngineConfig, tracks: Vec<PlanTrack>, frames: usize) -> Vec<f32> {
    let plan = RenderPlan::new(tracks).unwrap();
    let (mut engine, mut processor) = Engine::new(config, plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    processor.process(&mut out);
    out
}

pub fn held_to_the_end(frames: usize) -> i64 {
    frames as i64 * 4
}

pub fn pad_note(
    config: EngineConfig,
    start: i64,
    length: i64,
    pitch: u8,
    v: u8,
    frames: usize,
) -> Vec<f32> {
    plan_render(
        config,
        vec![track(
            config.live.instrument,
            config.live.gain,
            config.live.pan,
            vec![note(start, length, pitch, velocity_of(v))],
        )],
        frames,
    )
}

pub fn sum_in_order(parts: &[&[f32]]) -> Vec<f32> {
    let mut sum = vec![0.0_f32; parts[0].len()];
    for part in parts {
        assert_eq!(part.len(), sum.len());
        for (total, sample) in sum.iter_mut().zip(*part) {
            *total += sample;
        }
    }
    sum
}

pub fn zeroed_from(signal: &[f32], frame: usize) -> Vec<f32> {
    let mut copy = signal.to_vec();
    copy[frame * 2..].fill(0.0);
    copy
}

pub fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

pub fn brute_offset(delay_ns: u64, rate: u32) -> usize {
    let reaches =
        |frames: u128| frames * u128::from(NANOS) <= u128::from(delay_ns) * u128::from(rate);
    let (mut low, mut high) = (0_u128, 1_u128 << 60);
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if reaches(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    usize::try_from(low).unwrap_or(usize::MAX)
}

#[derive(Clone, Debug)]
pub struct Timeline {
    pub rate: u32,
    pub start_ns: u64,
    pub sizes: Vec<usize>,
    starts: Vec<u64>,
    firsts: Vec<usize>,
}

impl Timeline {
    pub fn new(rate: u32, start_ns: u64, sizes: Vec<usize>) -> Self {
        let mut starts = Vec::with_capacity(sizes.len());
        let mut firsts = Vec::with_capacity(sizes.len());
        let (mut now, mut frame) = (start_ns, 0_usize);
        for &size in &sizes {
            starts.push(now);
            firsts.push(frame);
            now += size as u64 * NANOS / u64::from(rate);
            frame += size;
        }
        Self {
            rate,
            start_ns,
            sizes,
            starts,
            firsts,
        }
    }

    pub fn uniform(rate: u32, start_ns: u64, size: usize, total_frames: usize) -> Self {
        assert_eq!(total_frames % size, 0);
        Self::new(rate, start_ns, vec![size; total_frames / size])
    }

    pub fn total_frames(&self) -> usize {
        self.sizes.iter().sum()
    }

    pub fn script(&self) -> Vec<Callback> {
        self.sizes
            .iter()
            .map(|&size| Callback::frames(size))
            .collect()
    }

    pub fn callback_start(&self, index: usize) -> u64 {
        self.starts[index]
    }

    pub fn first_frame(&self, index: usize) -> usize {
        self.firsts[index]
    }

    pub fn frame_of(&self, time_ns: u64) -> Option<usize> {
        let index = self.starts.partition_point(|&start| start < time_ns);
        if index == self.sizes.len() {
            return None;
        }
        let offset = if index == 0 {
            0
        } else {
            brute_offset(time_ns - self.starts[index - 1], self.rate).min(self.sizes[index] - 1)
        };
        Some(self.firsts[index] + offset)
    }

    pub fn stamp_for(&self, frame: usize) -> u64 {
        let index = self
            .firsts
            .partition_point(|&first| first <= frame)
            .checked_sub(1)
            .expect("frame before the script");
        assert!(
            frame < self.firsts[index] + self.sizes[index],
            "frame beyond the script"
        );
        assert!(index >= 1, "frame {frame} falls into the first callback");
        let offset = (frame - self.firsts[index]) as u64;
        let delay = if offset == 0 {
            1
        } else {
            (offset * NANOS).div_ceil(u64::from(self.rate))
        };
        let time = self.starts[index - 1] + delay;
        assert!(time <= self.starts[index], "frame {frame} is out of reach");
        assert_eq!(self.frame_of(time), Some(frame));
        time
    }
}

pub fn bytes_of(event: LiveEvent) -> Vec<u8> {
    match event {
        LiveEvent::NoteOn {
            channel,
            pitch,
            velocity,
        } => bytes_on(channel, pitch, velocity).to_vec(),
        LiveEvent::NoteOff { channel, pitch } => bytes_off(channel, pitch).to_vec(),
        LiveEvent::Sustain { channel, down } => {
            bytes_pedal(channel, if down { 127 } else { 0 }).to_vec()
        }
        LiveEvent::AllNotesOff { channel } => bytes_all_notes_off(channel).to_vec(),
        LiveEvent::AllSoundOff => bytes_all_sound_off(0).to_vec(),
    }
}

pub struct MidiRig {
    pub engine: Engine,
    pub pump: Pump,
    pub ports: MidiPorts,
    pub telemetry: Arc<Telemetry>,
    pub clock: Arc<ManualClock>,
}

pub fn midi_rig(config: EngineConfig, plan: RenderPlan, pump_config: PumpConfig) -> MidiRig {
    let clock = Arc::new(ManualClock::new(0));
    let (engine, processor) = Engine::new(config, plan).unwrap();
    let pump = Pump::new(processor, config.sample_rate, pump_config, clock.clone()).unwrap();
    let telemetry = pump.telemetry();
    let (ports, consumers) = MidiPorts::new(clock.clone(), telemetry.clone());
    MidiRig {
        engine,
        pump: pump.with_midi(consumers),
        ports,
        telemetry,
        clock,
    }
}

pub fn stereo_rig(config: EngineConfig) -> MidiRig {
    midi_rig(
        config,
        RenderPlan::empty(),
        PumpConfig::new(DeviceFormat::F32, 2),
    )
}

impl MidiRig {
    pub fn sender(&mut self, slot: usize) -> MidiSender {
        self.ports.take_sender(slot).unwrap()
    }

    pub fn render(&mut self, now_ns: u64, frames: usize) -> Vec<f32> {
        self.clock.set(now_ns);
        let mut out = vec![0.3333_f32; frames * 2];
        self.pump.render(&mut out);
        out
    }
}

pub fn send_at(clock: &ManualClock, sender: &mut MidiSender, time_ns: u64, bytes: &[u8]) {
    clock.set(time_ns);
    sender.push_raw(bytes);
}

pub fn bytes_on(channel: u8, pitch: u8, velocity: u8) -> [u8; 3] {
    [0x90 | channel, pitch, velocity]
}

pub fn bytes_off(channel: u8, pitch: u8) -> [u8; 3] {
    [0x80 | channel, pitch, 64]
}

pub fn bytes_pedal(channel: u8, value: u8) -> [u8; 3] {
    [0xB0 | channel, 64, value]
}

pub fn bytes_all_notes_off(channel: u8) -> [u8; 3] {
    [0xB0 | channel, 123, 0]
}

pub fn bytes_all_sound_off(channel: u8) -> [u8; 3] {
    [0xB0 | channel, 120, 0]
}

pub struct SimRun {
    pub output: Vec<f32>,
    pub telemetry: Arc<Telemetry>,
}

pub fn sim_run(
    config: EngineConfig,
    timeline: &Timeline,
    messages: &[(u64, usize, Vec<u8>)],
) -> SimRun {
    let mut rig = stereo_rig(config);
    let mut senders: Vec<Option<MidiSender>> = (0..8).map(|_| None).collect();
    for (time_ns, port, bytes) in messages {
        let sender = senders[*port].get_or_insert_with(|| rig.ports.take_sender(*port).unwrap());
        send_at(&rig.clock, sender, *time_ns, bytes);
    }
    rig.clock.set(timeline.start_ns);
    let driver = SimDriver::start(
        rig.pump,
        2,
        timeline.rate,
        0.3333_f32,
        Some(rig.clock.clone()),
        None,
    );
    let output = driver.run(&timeline.script()).output;
    drop(driver.finish());
    SimRun {
        output,
        telemetry: rig.telemetry,
    }
}
