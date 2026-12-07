mod compile_common;
mod export_common;
mod instrument_common;

use std::f64::consts::TAU;

use compile_common::{bits, channel, samples, Studio, Synthetic, BUDGET};
use export_common::decode;
use instrument_common::{add_lane, frame_of, lane_oracle, lane_point, param};
use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{Command, LanePoint, ParamKey, Target};
use purloom_engine::{
    bus_target, export_project, Engine, EngineConfig, ExportRate, ExportSettings, ModuleRegistry,
    Processor, RenderPlan,
};

const RATE: u32 = 48_000;
const PERIOD: i64 = 32;
const TEMPOS: [(i64, u32); 1] = [(0, 120_000)];
const MANUAL_GAIN: f32 = 0.8;
const MANUAL_PAN: f32 = -0.25;
const BUS_TOLERANCE: f64 = 5e-6;
const CHAIN_TOLERANCE: f64 = 2e-4;
const FRAMES: usize = 9_600;
const GUARD: usize = 256;
const GAIN_BASE: f64 = 0.833_333_3;
const PEQ_FREQ: f64 = 0.55;
const PEQ_Q: f64 = 0.5;
const PEQ_BASE: f64 = 0.5;

type Ticks = &'static [(i64, f64, bool)];
type Point = (i64, f64, bool);
type Lane = Option<Ticks>;

const NONE: Ticks = &[];
const RAMP: Ticks = &[(0, 0.0, false), (192, 1.0, false)];
const SWING: Ticks = &[(0, -1.0, false), (192, 1.0, false)];
const HOLD: Ticks = &[(0, 0.2, true), (1_000, 1.0, false)];
const BUS_LANE: Ticks = &[(0, 0.1, false), (192, 1.0, false)];
const GAIN_LANE: Ticks = &[(0, 0.666_666_7, false), (192, 0.833_333_3, false)];
const PEQ_LANE: Ticks = &[(0, 0.5, false), (192, 1.0, false)];

fn on_frames(ticks: &[(i64, f64, bool)]) -> Vec<Point> {
    ticks
        .iter()
        .map(|&(tick, value, hold)| (frame_of(tick, RATE, &TEMPOS), f64::from(value as f32), hold))
        .collect()
}

fn lane_points(ticks: &[(i64, f64, bool)]) -> Vec<LanePoint> {
    ticks
        .iter()
        .map(|&(tick, value, hold)| lane_point(tick, value, hold))
        .collect()
}

fn lane_at(lane: &[Point], end: i64) -> Option<f32> {
    (!lane.is_empty()).then(|| lane_oracle(lane, end) as f32)
}

fn bus_ends(gain: &[Point], pan: &[Point], end: i64) -> [f64; 2] {
    let g = lane_at(gain, end).unwrap_or(MANUAL_GAIN);
    let p = lane_at(pan, end).unwrap_or(MANUAL_PAN);
    bus_target(f64::from(g), f64::from(p), true).map(f64::from)
}

fn ramped(before: f64, target: f64, frame: usize) -> f64 {
    let fraction = ((frame as i64 % PERIOD) + 1) as f64 / PERIOD as f64;
    before * (1.0 - fraction) + target * fraction
}

fn wanted_bus(gain: &[Point], pan: &[Point], frame: usize) -> [f64; 2] {
    let period = frame as i64 / PERIOD;
    let target = bus_ends(gain, pan, (period + 1) * PERIOD);
    if period == 0 {
        return target;
    }
    let before = bus_ends(gain, pan, period * PERIOD);
    [0, 1].map(|side| ramped(before[side], target[side], frame))
}

fn constant_source() -> Synthetic {
    let mut synth = Synthetic::new(RATE);
    let asset = synth.constant(1, RATE, i64::from(RATE) * 3, 1.0);
    synth.clip(asset, 0, 0, i64::from(RATE) * 3);
    let track = synth.track;
    synth
        .studio
        .mix(track, MANUAL_GAIN, MANUAL_PAN, false, false);
    synth
}

fn with_lanes(gain: &[(i64, f64, bool)], pan: &[(i64, f64, bool)]) -> Synthetic {
    let mut synth = constant_source();
    let track = synth.track;
    if !gain.is_empty() {
        add_lane(&mut synth.studio, Target::Gain(track), lane_points(gain));
    }
    if !pan.is_empty() {
        add_lane(&mut synth.studio, Target::Pan(track), lane_points(pan));
    }
    synth
}

fn render(synth: &mut Synthetic, block: usize, frames: u64) -> Vec<f32> {
    let built = synth.compile(false);
    samples(built, RATE, 0, frames, block)
}

fn deviation(out: &[f32], gain: &[Point], pan: &[Point]) -> (f64, usize, usize) {
    let mut worst = (0.0_f64, 0, 0);
    for side in 0..2 {
        for (frame, &heard) in channel(out, side).iter().enumerate() {
            let miss = (f64::from(heard) - wanted_bus(gain, pan, frame)[side]).abs();
            if miss > worst.0 {
                worst = (miss, frame, side);
            }
        }
    }
    worst
}

#[test]
fn gain_and_pan_lanes_ramp_the_bus_multipliers_inside_every_control_period() {
    for (label, gain, pan) in [
        ("gain", RAMP, NONE),
        ("pan", NONE, SWING),
        ("both", RAMP, SWING),
    ] {
        let mut synth = with_lanes(gain, pan);
        let out = render(&mut synth, 512, 6_400);
        let (worst, frame, side) = deviation(&out, &on_frames(gain), &on_frames(pan));
        println!("{label}: worst deviation {worst:e} at frame {frame} side {side}");
        assert!(
            worst <= BUS_TOLERANCE,
            "{label}: frame {frame} side {side} is off the line between the period ends by {worst:e}"
        );
    }
}

#[test]
fn a_hold_point_rises_over_the_one_period_that_reads_the_next_point() {
    let mut synth = with_lanes(HOLD, NONE);
    let out = render(&mut synth, 512, 26_000);
    let gain = on_frames(HOLD);
    let (worst, frame, side) = deviation(&out, &gain, &[]);
    println!("hold: worst deviation {worst:e} at frame {frame} side {side}");
    assert!(
        worst <= BUS_TOLERANCE,
        "frame {frame} side {side} is off the line between the period ends by {worst:e}"
    );
    let left = channel(&out, 0);
    let biggest = left
        .windows(2)
        .map(|pair| f64::from((pair[1] - pair[0]).abs()))
        .fold(0.0, f64::max);
    let rise = bus_ends(&gain, &[], 26_000)[0] - bus_ends(&gain, &[], 100)[0];
    assert!(
        biggest <= rise / PERIOD as f64 * 1.01 + 1e-6,
        "the multiplier jumped by {biggest} between two frames; the rise is {rise} over {PERIOD} frames"
    );
}

fn first_difference(a: &[u32], b: &[u32]) -> Option<usize> {
    a.iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .or((a.len() != b.len()).then_some(a.len().min(b.len())))
}

#[test]
fn the_ramps_do_not_depend_on_how_the_host_cuts_its_blocks() {
    let mut synth = with_lanes(RAMP, SWING);
    let reference = bits(&render(&mut synth, 512, 6_400));
    for block in [1, 7, 32, 64, 480] {
        let again = bits(&render(&mut synth, block, 6_400));
        assert_eq!(
            first_difference(&again, &reference),
            None,
            "block of {block} frames"
        );
    }
}

fn next_block(processor: &mut Processor, block: &mut [f32]) -> Vec<f32> {
    processor.process(block);
    channel(block, 0)
}

fn assert_flat(label: &str, frames: &[f32], want: f32) {
    for (offset, &heard) in frames.iter().enumerate() {
        assert_eq!(
            heard.to_bits(),
            want.to_bits(),
            "{label}: frame {offset} of the period is {heard}, not the target {want}"
        );
    }
}

fn steep_plan() -> RenderPlan {
    with_lanes(RAMP, NONE).compile(false).plan
}

#[test]
fn the_first_period_after_a_seek_or_a_loop_wrap_takes_its_target_at_once() {
    let gain = on_frames(RAMP);
    let target = |end: i64| bus_ends(&gain, &[], end)[0] as f32;
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), steep_plan()).unwrap();
    engine.set_loop(Some(0..3_000)).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0_f32; 2 * 256];
    for _ in 0..11 {
        next_block(&mut processor, &mut block);
    }
    let wrapped = next_block(&mut processor, &mut block);
    assert_flat("loop end", &wrapped[183..184], target(3_000));
    assert_flat("after the loop wrap", &wrapped[184..216], target(32));

    engine.seek(2_411).unwrap();
    let sought = next_block(&mut processor, &mut block);
    let first = (PERIOD - 2_411 % PERIOD) as usize;
    assert_flat("after the seek", &sought[..first], target(2_432));
}

const NOISE_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

fn noise(frames: usize) -> Vec<f32> {
    let mut state = NOISE_SEED;
    (0..frames * 2)
        .map(|_| {
            state = state.wrapping_add(NOISE_SEED);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            ((z >> 40) as f64 / 16_777_216.0 - 0.5) as f32
        })
        .collect()
}

fn float_settings() -> ExportSettings {
    ExportSettings {
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Float32,
        dither: Some(Dither::None),
        ..ExportSettings::default()
    }
}

struct Chain {
    studio: Studio,
    track: purloom_core::TrackId,
    gain: Option<purloom_core::DeviceId>,
    peq: Option<purloom_core::DeviceId>,
}

fn chain(gain: bool, peq: bool) -> Chain {
    let mut studio = Studio::new();
    let asset = studio.float("noise.wav", &noise(FRAMES), 2, RATE);
    let track = studio.track();
    studio.mix(track, 1.0, 0.0, false, false);
    studio.clip(track, asset, 0, 0, FRAMES as i64);
    let gain =
        gain.then(|| studio.device(track, "purloom.gain", 1, true, &[("gain_db", GAIN_BASE)]));
    let peq = peq.then(|| {
        studio.device(
            track,
            "purloom.peq",
            1,
            true,
            &[("freq", PEQ_FREQ), ("q", PEQ_Q), ("gain_db", PEQ_BASE)],
        )
    });
    Chain {
        studio,
        track,
        gain,
        peq,
    }
}

fn export_bytes(studio: &mut Studio) -> Vec<u8> {
    let mut bytes = Vec::new();
    export_project(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        RATE,
        &float_settings(),
        &mut bytes,
    )
    .unwrap();
    bytes
}

fn export_chain(bus: Lane, gain: Lane, peq: Lane) -> Vec<f32> {
    let mut chain = chain(gain.is_some(), peq.is_some());
    if let Some(ticks) = bus {
        let target = Target::Gain(chain.track);
        add_lane(&mut chain.studio, target, lane_points(ticks));
    }
    if let (Some(ticks), Some(device)) = (gain, chain.gain) {
        add_lane(
            &mut chain.studio,
            param(device, "gain_db"),
            lane_points(ticks),
        );
    }
    if let (Some(ticks), Some(device)) = (peq, chain.peq) {
        add_lane(
            &mut chain.studio,
            param(device, "gain_db"),
            lane_points(ticks),
        );
    }
    let (spec, samples) = decode(&export_bytes(&mut chain.studio));
    assert_eq!((spec.channels, spec.sample_rate), (2, RATE));
    samples
}

fn actual(kind: &str, stored: Vec<(&str, f64)>, index: usize) -> f64 {
    let registry = ModuleRegistry::builtin();
    f64::from(registry.get(kind, 1).unwrap().actual_values(stored).values[index])
}

fn normalized(lane: &[Point], base: f64, end: i64) -> f64 {
    lane_at(lane, end).map_or(base, f64::from)
}

fn period_ends(value: impl Fn(i64) -> f64) -> Vec<f64> {
    (0..FRAMES / PERIOD as usize + 1)
        .map(|period| value((period as i64 + 1) * PERIOD))
        .collect()
}

fn along(ends: &[f64], frame: usize) -> f64 {
    let period = frame / PERIOD as usize;
    let to = ends[period];
    let from = if period == 0 { to } else { ends[period - 1] };
    ramped(from, to, frame)
}

fn linear_db(db: f64) -> f64 {
    if db <= -120.0 {
        0.0
    } else {
        10f64.powf(db / 20.0)
    }
}

fn peaking(frequency: f64, q: f64, gain_db: f64) -> ([f64; 3], [f64; 2]) {
    let a = 10f64.powf(gain_db / 40.0);
    let (sin, cos) = (TAU * frequency / f64::from(RATE)).sin_cos();
    let alpha = sin / (2.0 * q);
    let a0 = 1.0 + alpha / a;
    (
        [
            (1.0 + alpha * a) / a0,
            -2.0 * cos / a0,
            (1.0 - alpha * a) / a0,
        ],
        [-2.0 * cos / a0, (1.0 - alpha / a) / a0],
    )
}

fn expected_chain(bus: Lane, gain: Lane, peq: Lane) -> [Vec<f64>; 2] {
    let input = noise(FRAMES);
    let lanes = |lane: Lane| lane.map(on_frames).unwrap_or_default();
    let (bus, gain_lane, peq_lane) = (lanes(bus), lanes(gain), lanes(peq));
    let bus_ends = [0, 1].map(|side| {
        period_ends(|end| {
            let g = lane_at(&bus, end).unwrap_or(1.0);
            f64::from(bus_target(f64::from(g), 0.0, true)[side])
        })
    });
    let gain_ends = period_ends(|end| match gain {
        Some(_) => linear_db(actual(
            "purloom.gain",
            vec![("gain_db", normalized(&gain_lane, GAIN_BASE, end))],
            0,
        )),
        None => 1.0,
    });
    let peq_stored = |end: i64| {
        vec![
            ("freq", PEQ_FREQ),
            ("q", PEQ_Q),
            ("gain_db", normalized(&peq_lane, PEQ_BASE, end)),
        ]
    };
    let peq_db = period_ends(|end| actual("purloom.peq", peq_stored(end), 2));
    let frequency = actual("purloom.peq", peq_stored(0), 0);
    let q = actual("purloom.peq", peq_stored(0), 1);
    [0, 1].map(|ch| {
        let (mut x, mut y) = ([0.0_f64; 2], [0.0_f64; 2]);
        (0..FRAMES)
            .map(|frame| {
                let sample = f64::from(input[2 * frame + ch]) * along(&gain_ends, frame);
                let heard = if peq.is_some() {
                    let (b, a) = peaking(frequency, q, along(&peq_db, frame));
                    let out = b[0] * sample + b[1] * x[0] + b[2] * x[1] - a[0] * y[0] - a[1] * y[1];
                    x = [sample, x[0]];
                    y = [out, y[0]];
                    out
                } else {
                    sample
                };
                heard * along(&bus_ends[ch], frame)
            })
            .collect()
    })
}

fn check_chain(label: &str, bus: Lane, gain: Lane, peq: Lane) {
    let heard = export_chain(bus, gain, peq);
    let wanted = expected_chain(bus, gain, peq);
    let mut worst = (0.0_f64, 0, 0);
    for ch in 0..2 {
        for frame in GUARD..FRAMES - GUARD {
            let miss = (f64::from(heard[2 * frame + ch]) - wanted[ch][frame]).abs();
            if miss > worst.0 {
                worst = (miss, frame, ch);
            }
        }
    }
    println!(
        "{label}: worst deviation {:e} at frame {} channel {}",
        worst.0, worst.1, worst.2
    );
    assert!(
        worst.0 <= CHAIN_TOLERANCE,
        "{label}: frame {} channel {} is off the reference by {:e}",
        worst.1,
        worst.2,
        worst.0
    );
}

#[test]
fn an_exported_device_gain_lane_moves_linearly_inside_every_period() {
    check_chain("device gain", None, Some(GAIN_LANE), None);
}

#[test]
fn an_exported_peq_gain_lane_follows_the_filter_of_every_frame() {
    check_chain("peq gain", None, None, Some(PEQ_LANE));
}

#[test]
fn an_exported_chain_with_a_bus_lane_and_both_device_lanes_follows_the_reference() {
    check_chain(
        "bus, device gain and peq",
        Some(BUS_LANE),
        Some(GAIN_LANE),
        Some(PEQ_LANE),
    );
}

#[test]
fn one_undo_restores_the_render_after_a_lane_and_after_a_parameter_edit() {
    let mut chain = chain(true, false);
    let device = chain.gain.unwrap();
    let before = export_bytes(&mut chain.studio);

    chain.studio.run(Command::AddLane {
        target: param(device, "gain_db"),
        points: lane_points(GAIN_LANE),
    });
    let with_lane = export_bytes(&mut chain.studio);
    assert_ne!(with_lane, before, "the lane changed nothing");
    assert!(chain
        .studio
        .history
        .undo(&mut chain.studio.project)
        .unwrap());
    assert_eq!(
        export_bytes(&mut chain.studio),
        before,
        "one undo of the lane"
    );

    chain.studio.run(Command::SetDeviceParam {
        id: device,
        key: ParamKey::new("gain_db").unwrap(),
        value: 0.5,
    });
    let with_value = export_bytes(&mut chain.studio);
    assert_ne!(with_value, before, "the edit changed nothing");
    assert!(chain
        .studio
        .history
        .undo(&mut chain.studio.project)
        .unwrap());
    assert_eq!(
        export_bytes(&mut chain.studio),
        before,
        "one undo of the parameter edit"
    );
}

#[test]
fn a_seek_during_a_peq_ramp_uses_the_destination_gain() {
    use std::sync::Arc;

    use purloom_engine::{host_pair, DeviceFormat, ManualClock, PumpConfig};

    let mut studio = Studio::new();
    let tone: Vec<f32> = (0..FRAMES)
        .map(|frame| (0.025 * (TAU * frame as f64 / 48.0).sin()) as f32)
        .collect();
    let asset = studio.float("tone.wav", &tone, 1, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, FRAMES as i64);
    let frequency = instrument_common::unit("purloom.peq", "freq", 1_000.0);
    let q = instrument_common::unit("purloom.peq", "q", 0.707);
    let peq = studio.device(
        track,
        "purloom.peq",
        1,
        true,
        &[("freq", frequency), ("q", q)],
    );
    add_lane(
        &mut studio,
        param(peq, "gain_db"),
        lane_points(&[(0, 0.0, true), (20, 0.25, true), (39, 1.0, true)]),
    );
    let (mut host, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig::new(DeviceFormat::F32, 2),
        compile_common::build(&studio.project, &mut studio.store(BUDGET), RATE).plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    host.play().unwrap();
    pump.render(&mut [0.0_f32; 490 * 2]);
    host.seek(2_400).unwrap();
    pump.render(&mut [0.0_f32; 480 * 2]);
    assert_eq!(host.telemetry().position(), 2_400);

    let mut resumed = [0.0_f32; 2_880 * 2];
    pump.render(&mut resumed);
    let steady = &resumed[1_920 * 2..];
    let expected = (0.025 * linear_db(24.0)) / 2.0_f64.sqrt();
    for channel in 0..2 {
        let energy: f64 = steady
            .chunks_exact(2)
            .map(|frame| f64::from(frame[channel]).powi(2))
            .sum();
        let rms = (energy / (steady.len() / 2) as f64).sqrt();
        assert!(
            (rms / expected - 1.0).abs() < 0.005,
            "channel {channel}: RMS {rms}, expected {expected}"
        );
    }
}
