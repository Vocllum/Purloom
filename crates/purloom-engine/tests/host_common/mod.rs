#![allow(dead_code)]

use std::cmp::Ordering as Compare;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle, ThreadId};

use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_engine::{Clock, DeviceSample, Engine, ManualClock, Pump, PumpConfig, RenderPlan};

use crate::common::{self, Feedback, HardClip, Scale};

pub struct ScriptedClock {
    values: Vec<u64>,
    reads: AtomicUsize,
}

impl ScriptedClock {
    pub fn new(values: Vec<u64>) -> Self {
        Self {
            values,
            reads: AtomicUsize::new(0),
        }
    }

    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl Clock for ScriptedClock {
    fn now_ns(&self) -> u64 {
        let index = self.reads.fetch_add(1, Ordering::SeqCst);
        self.values
            .get(index)
            .or(self.values.last())
            .copied()
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Callback {
    pub frames: usize,
    pub extra: usize,
}

impl Callback {
    pub fn frames(frames: usize) -> Self {
        Self { frames, extra: 0 }
    }

    pub fn ragged(frames: usize, extra: usize) -> Self {
        Self { frames, extra }
    }
}

pub fn cycle(pattern: &[usize], total: usize) -> Vec<Callback> {
    let mut script = Vec::new();
    let mut done = 0;
    while done < total {
        let frames = pattern[script.len() % pattern.len()].min(total - done);
        script.push(Callback::frames(frames));
        done += frames;
    }
    script
}

pub struct Run<T> {
    pub output: Vec<T>,
    pub heap_events: usize,
    pub thread: ThreadId,
}

pub struct SimDriver<T: DeviceSample + Send + 'static> {
    requests: mpsc::Sender<Vec<Callback>>,
    replies: mpsc::Receiver<Run<T>>,
    handle: JoinHandle<Pump>,
}

impl<T: DeviceSample + Send + 'static> SimDriver<T> {
    pub fn start(
        pump: Pump,
        channels: usize,
        rate: u32,
        poison: T,
        clock: Option<Arc<ManualClock>>,
        heap_events: Option<fn() -> usize>,
    ) -> Self {
        let (requests, script_queue) = mpsc::channel::<Vec<Callback>>();
        let (reply_queue, replies) = mpsc::channel::<Run<T>>();
        let handle = thread::spawn(move || {
            let mut pump = pump;
            let probe = heap_events.unwrap_or(|| 0);
            let mut buffer: Vec<T> = Vec::new();
            let mut previous: Option<usize> = None;
            while let Ok(script) = script_queue.recv() {
                let lengths: Vec<usize> = script
                    .iter()
                    .map(|callback| callback.frames * channels + callback.extra)
                    .collect();
                buffer.clear();
                buffer.resize(lengths.iter().copied().max().unwrap_or(0), poison);
                let mut output = Vec::with_capacity(lengths.iter().sum());
                let mut events = 0;
                for (callback, &len) in script.iter().zip(&lengths) {
                    if let (Some(clock), Some(frames)) = (&clock, previous) {
                        clock.advance(frames as u64 * 1_000_000_000 / u64::from(rate));
                    }
                    let samples = &mut buffer[..len];
                    samples.fill(poison);
                    let before = probe();
                    pump.render(samples);
                    events += probe() - before;
                    output.extend_from_slice(samples);
                    previous = Some(callback.frames);
                }
                let run = Run {
                    output,
                    heap_events: events,
                    thread: thread::current().id(),
                };
                reply_queue.send(run).unwrap();
            }
            pump
        });
        Self {
            requests,
            replies,
            handle,
        }
    }

    pub fn run(&self, script: &[Callback]) -> Run<T> {
        self.requests.send(script.to_vec()).unwrap();
        self.replies.recv().unwrap()
    }

    pub fn run_frames(&self, pattern: &[usize], frames: usize) -> Run<T> {
        self.run(&cycle(pattern, frames))
    }

    pub fn finish(self) -> Pump {
        drop(self.requests);
        self.handle.join().unwrap()
    }
}

pub fn plan_one() -> RenderPlan {
    let stereo = common::stereo(&common::noise(6_000, 11), &common::noise(6_000, 12));
    let mono = common::mono(&common::noise(5_000, 13));
    let buses = vec![
        common::bus_with(
            1,
            vec![
                common::whole(&stereo, 0),
                common::clip(&stereo, 3_000, 500, 4_000),
            ],
            vec![Box::new(HardClip(0.3))],
            [0.4, 0.4],
        ),
        common::bus_with(
            2,
            vec![common::whole(&mono, 700), common::whole(&mono, 6_800)],
            vec![Box::new(Feedback::new(0.5))],
            [0.15, 0.1],
        ),
    ];
    common::notes_plan()
        .with_buses(common::RATE, buses)
        .unwrap()
}

pub fn plan_two() -> RenderPlan {
    let stereo = common::stereo(&common::noise(6_000, 11), &common::noise(6_000, 12));
    let mono = common::mono(&common::noise(5_000, 13));
    let buses = vec![
        common::bus_with(
            1,
            vec![
                common::whole(&stereo, 0),
                common::clip(&stereo, 3_000, 500, 4_000),
            ],
            vec![Box::new(HardClip(0.3))],
            [0.4, 0.0],
        ),
        common::bus_with(
            2,
            vec![common::whole(&mono, 700), common::whole(&mono, 6_800)],
            vec![Box::new(Feedback::new(0.5))],
            [0.0, 0.0],
        ),
        common::bus_with(
            3,
            vec![common::clip(&stereo, 2_000, 100, 3_000)],
            vec![Box::new(Scale(0.5))],
            [0.2, 0.3],
        ),
    ];
    common::notes_plan()
        .with_buses(common::RATE, buses)
        .unwrap()
}

pub enum Edit {
    Loop(Option<Range<i64>>),
    Seek(i64),
    Swap(fn() -> RenderPlan),
    Stop,
    Play,
}

pub struct Phase {
    pub edits: Vec<Edit>,
    pub frames: usize,
}

pub fn scenario() -> Vec<Phase> {
    vec![
        Phase {
            edits: vec![Edit::Loop(Some(1_000..9_000)), Edit::Play],
            frames: 12_000,
        },
        Phase {
            edits: vec![Edit::Seek(5_500)],
            frames: 4_000,
        },
        Phase {
            edits: vec![Edit::Swap(plan_two)],
            frames: 5_000,
        },
        Phase {
            edits: vec![Edit::Stop],
            frames: 700,
        },
        Phase {
            edits: vec![Edit::Play, Edit::Loop(None)],
            frames: 3_000,
        },
    ]
}

pub fn apply(engine: &mut Engine, edits: &[Edit]) {
    for edit in edits {
        match edit {
            Edit::Loop(range) => engine.set_loop(range.clone()).unwrap(),
            Edit::Seek(frame) => engine.seek(*frame).unwrap(),
            Edit::Swap(plan) => engine.swap_plan(plan()).unwrap(),
            Edit::Stop => engine.stop().unwrap(),
            Edit::Play => engine.play().unwrap(),
        }
    }
}

pub struct Reference {
    pub stream: Vec<f32>,
    pub positions: Vec<i64>,
}

pub fn reference(phases: &[Phase]) -> Reference {
    let (mut engine, mut processor) = Engine::new(common::config(), plan_one()).unwrap();
    let mut stream = Vec::new();
    let mut positions = Vec::new();
    for phase in phases {
        apply(&mut engine, &phase.edits);
        let mut chunk = vec![0.0_f32; phase.frames * 2];
        processor.process(&mut chunk);
        stream.extend_from_slice(&chunk);
        positions.push(processor.position());
    }
    Reference { stream, positions }
}

pub fn pump_on(plan: RenderPlan, config: PumpConfig, clock: Arc<dyn Clock>) -> (Engine, Pump) {
    let (engine, processor) = Engine::new(common::config(), plan).unwrap();
    let pump = Pump::new(processor, common::RATE, config, clock).unwrap();
    (engine, pump)
}

pub fn render_all<T: DeviceSample>(
    pump: &mut Pump,
    channels: usize,
    script: &[Callback],
    poison: T,
) -> Vec<T> {
    let mut output = Vec::new();
    for callback in script {
        let mut samples = vec![poison; callback.frames * channels + callback.extra];
        pump.render(&mut samples);
        output.extend_from_slice(&samples);
    }
    output
}

pub fn decompose(x: f32) -> (bool, u32, i32) {
    assert!(x.is_finite());
    let bits = x.to_bits();
    let negative = bits >> 31 == 1;
    let field = (bits >> 23) & 0xFF;
    let fraction = bits & 0x7F_FFFF;
    if field == 0 {
        (negative, fraction, -149)
    } else {
        (negative, fraction | 0x80_0000, field as i32 - 150)
    }
}

fn round_half_even(value: i128, bits: u32) -> i128 {
    let unit = 1_i128 << bits;
    let floor = value.div_euclid(unit);
    match value.rem_euclid(unit).cmp(&(unit / 2)) {
        Compare::Less => floor,
        Compare::Greater => floor + 1,
        Compare::Equal => floor + (floor & 1),
    }
}

pub fn exact_code(x: f32, scale_bits: i32, numerator: i64) -> i128 {
    let (negative, mantissa, exponent) = decompose(x);
    if mantissa == 0 {
        return round_half_even(i128::from(numerator), 32);
    }
    let sign = if negative { -1 } else { 1 };
    let power = exponent + scale_bits + 32;
    let (extra, term) = if power >= 0 {
        (0, i128::from(mantissa) << power)
    } else if -power > 90 {
        (90, 1)
    } else {
        (-power, i128::from(mantissa))
    };
    let total = sign * term + (i128::from(numerator) << extra);
    round_half_even(total, 32 + extra as u32)
}

pub fn i16_code(x: f32, numerator: i64) -> i16 {
    exact_code(x, 15, numerator).clamp(-32_768, 32_767) as i16
}

pub fn i32_code(x: f32) -> i32 {
    exact_code(x, 31, 0).clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

fn mix(value: u64) -> u64 {
    let step = |value: u64, shift: u32, factor: u64| {
        let folded = value ^ (value >> shift);
        ((u128::from(folded) * u128::from(factor)) & u128::from(u64::MAX)) as u64
    };
    let once = step(value, 30, 0xBF58_476D_1CE4_E5B9);
    let twice = step(once, 27, 0x94D0_49BB_1331_11EB);
    twice ^ (twice >> 31)
}

pub fn tpdf_numerator(counter: u64) -> i64 {
    let scrambled =
        0x7075_726C_6F6F_6D31_u64 ^ ((u128::from(counter) * 0x9E37_79B9_7F4A_7C15_u128) as u64);
    let bits = mix(scrambled);
    i64::from((bits >> 32) as u32) - i64::from((bits & 0xFFFF_FFFF) as u32)
}

pub fn clamp_oracle(stream: &[f32]) -> Vec<f32> {
    stream
        .iter()
        .map(|&x| {
            if x.abs() > 1.0 {
                1.0_f32.copysign(x)
            } else {
                x
            }
        })
        .collect()
}

pub fn clipped_frames(stream: &[f32]) -> u64 {
    stream
        .chunks_exact(2)
        .filter(|frame| frame.iter().any(|x| x.abs() > 1.0))
        .count() as u64
}

pub fn peaks_of(clamped: &[f32]) -> [f32; 2] {
    let mut peaks = [0.0_f32; 2];
    for frame in clamped.chunks_exact(2) {
        for side in 0..2 {
            if frame[side].abs() > peaks[side] {
                peaks[side] = frame[side].abs();
            }
        }
    }
    peaks
}

pub fn mono_of(left: f32, right: f32) -> f32 {
    let mixed = ((f64::from(left) + f64::from(right)) * 0.5) as f32;
    if mixed == 0.0 {
        0.0
    } else {
        mixed
    }
}

pub fn map_f32(clamped: &[f32], channels: usize) -> Vec<f32> {
    let mut mapped = Vec::new();
    for frame in clamped.chunks_exact(2) {
        match channels {
            1 => mapped.push(mono_of(frame[0], frame[1])),
            _ => {
                mapped.push(frame[0]);
                mapped.push(frame[1]);
                mapped.extend(std::iter::repeat(0.0).take(channels - 2));
            }
        }
    }
    mapped
}

pub fn map_i16(clamped: &[f32], channels: usize, first_frame: u64) -> Vec<i16> {
    let code = |x: f32, frame: u64, channel: usize| {
        let counter = frame * channels as u64 + channel as u64;
        i16_code(x, tpdf_numerator(counter))
    };
    let mut mapped = Vec::new();
    for (index, frame) in clamped.chunks_exact(2).enumerate() {
        let at = first_frame + index as u64;
        match channels {
            1 => mapped.push(code(mono_of(frame[0], frame[1]), at, 0)),
            _ => {
                mapped.push(code(frame[0], at, 0));
                mapped.push(code(frame[1], at, 1));
                mapped.extend(std::iter::repeat(0).take(channels - 2));
            }
        }
    }
    mapped
}

pub fn map_i32(clamped: &[f32], channels: usize) -> Vec<i32> {
    let mut mapped = Vec::new();
    for frame in clamped.chunks_exact(2) {
        match channels {
            1 => mapped.push(i32_code(mono_of(frame[0], frame[1]))),
            _ => {
                mapped.push(i32_code(frame[0]));
                mapped.push(i32_code(frame[1]));
                mapped.extend(std::iter::repeat(0).take(channels - 2));
            }
        }
    }
    mapped
}

pub fn wav_data(bytes: &[u8]) -> &[u8] {
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if &bytes[at..at + 4] == b"data" {
            return &bytes[at + 8..at + 8 + size];
        }
        at += 8 + size + (size & 1);
    }
    panic!("a WAV file without a data chunk");
}

pub fn wav_codes(samples: &[f32], channels: u16, rate: u32) -> Vec<i16> {
    let bytes = encode_wav(samples, channels, rate, OutputFormat::Pcm16, Dither::Tpdf).unwrap();
    wav_data(&bytes)
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

pub fn wav_codes_24(samples: &[f32], channels: u16, rate: u32) -> Vec<i32> {
    let bytes = encode_wav(samples, channels, rate, OutputFormat::Pcm24, Dither::None).unwrap();
    wav_data(&bytes)
        .chunks_exact(3)
        .map(|triple| i32::from_le_bytes([triple[0], triple[1], triple[2], 0]) << 8 >> 8)
        .collect()
}

pub fn first_difference<T: PartialEq + std::fmt::Debug>(expected: &[T], actual: &[T]) -> String {
    if expected.len() != actual.len() {
        return format!(
            "lengths differ: expected {}, got {}",
            expected.len(),
            actual.len()
        );
    }
    match expected.iter().zip(actual).position(|(a, b)| a != b) {
        Some(index) => format!(
            "first difference at sample {index}: expected {:?}, got {:?}",
            expected[index], actual[index]
        ),
        None => String::new(),
    }
}

pub fn assert_same<T: PartialEq + std::fmt::Debug>(label: &str, expected: &[T], actual: &[T]) {
    let difference = first_difference(expected, actual);
    assert!(difference.is_empty(), "{label}: {difference}");
}
