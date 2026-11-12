mod common;
mod host_common;

use std::sync::Arc;

use host_common::{
    apply, cycle, peaks_of, plan_one, pump_on, reference, scenario, Callback, ScriptedClock,
    SimDriver,
};
use purloom_engine::{
    DeviceFormat, Engine, HostError, HostState, ManualClock, MonotonicClock, Pump, PumpConfig,
};

const SIZES: [usize; 6] = [1, 63, 480, 481, 1024, 4096];
const IRREGULAR: [usize; 5] = [480, 481, 479, 1, 2048];

struct PumpRun {
    stream: Vec<f32>,
    positions: Vec<i64>,
    callbacks: usize,
    frames: usize,
    clipped: u64,
    state: HostState,
}

fn run_scenario(pattern: &[usize]) -> PumpRun {
    let clock = Arc::new(ManualClock::new(0));
    let config = PumpConfig::new(DeviceFormat::F32, 2);
    let (mut engine, pump) = pump_on(plan_one(), config, clock.clone());
    let telemetry = pump.telemetry();
    let driver = SimDriver::start(pump, 2, common::RATE, 0.3333_f32, Some(clock), None);
    let mut run = PumpRun {
        stream: Vec::new(),
        positions: Vec::new(),
        callbacks: 0,
        frames: 0,
        clipped: 0,
        state: HostState::Running,
    };
    for phase in scenario() {
        apply(&mut engine, &phase.edits);
        let script = cycle(pattern, phase.frames);
        run.callbacks += script.len();
        run.frames += phase.frames;
        let output = driver.run(&script).output;
        run.stream.extend(output);
        run.positions.push(telemetry.position());
    }
    run.clipped = telemetry.clipped();
    run.state = telemetry.state();
    assert_eq!(telemetry.callbacks() as usize, run.callbacks);
    assert_eq!(telemetry.frames() as usize, run.frames);
    let pump = driver.finish();
    assert_eq!(engine.collect_retired(), 1);
    drop(pump);
    run
}

#[test]
fn the_reference_scenario_is_loud_enough_and_never_clips() {
    let expected = reference(&scenario());
    let peaks = peaks_of(&expected.stream);
    assert!(peaks[0] > 0.1 && peaks[0] < 1.0, "{peaks:?}");
    assert!(peaks[1] > 0.1 && peaks[1] < 1.0, "{peaks:?}");
    assert_eq!(expected.positions.len(), 5);
}

#[test]
fn a_stereo_f32_pump_equals_the_offline_render_bit_for_bit_at_every_callback_size() {
    let expected = reference(&scenario());
    for size in SIZES {
        let run = run_scenario(&[size]);
        host_common::assert_same(
            &format!("callbacks of {size}"),
            &common::bits(&expected.stream),
            &common::bits(&run.stream),
        );
        assert_eq!(run.positions, expected.positions, "callbacks of {size}");
        assert_eq!(run.clipped, 0, "callbacks of {size}");
        assert_eq!(run.state, HostState::Running);
    }
}

#[test]
fn an_irregular_callback_cycle_gives_the_same_bits() {
    let expected = reference(&scenario());
    let run = run_scenario(&IRREGULAR);
    host_common::assert_same(
        "irregular cycle",
        &common::bits(&expected.stream),
        &common::bits(&run.stream),
    );
    assert_eq!(run.positions, expected.positions);
    assert!(run.callbacks > 20);
}

#[test]
fn pump_construction_checks_rate_channels_and_stage() {
    let build = |rate: u32, config: PumpConfig| {
        let (_, processor) = Engine::new(common::config(), plan_one()).unwrap();
        Pump::new(processor, rate, config, Arc::new(ManualClock::new(0))).err()
    };
    let good = PumpConfig::new(DeviceFormat::F32, 2);
    assert_eq!(build(48_000, good), None);
    assert_eq!(build(7_999, good), Some(HostError::Rate));
    assert_eq!(build(384_001, good), Some(HostError::Rate));
    assert_eq!(build(8_000, good), None);
    assert_eq!(build(384_000, good), None);
    let silent = PumpConfig {
        channels: 0,
        ..good
    };
    assert_eq!(build(48_000, silent), Some(HostError::Channels));
    let empty = PumpConfig {
        stage_frames: 0,
        ..good
    };
    assert_eq!(build(48_000, empty), Some(HostError::StageFrames));
    let huge = PumpConfig {
        stage_frames: (1 << 20) + 1,
        ..good
    };
    assert_eq!(build(48_000, huge), Some(HostError::StageFrames));
    let biggest = PumpConfig {
        stage_frames: 1 << 20,
        ..good
    };
    assert_eq!(build(48_000, biggest), None);
    assert_eq!(good.stage_frames, 4096);
}

#[test]
fn a_callback_shorter_than_one_frame_renders_silence_reads_no_clock_and_counts_nothing() {
    let clock = Arc::new(ScriptedClock::new(vec![5, 6]));
    let config = PumpConfig::new(DeviceFormat::I16, 6);
    let (mut engine, mut pump) = pump_on(plan_one(), config, clock.clone());
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let mut none: [i16; 0] = [];
    pump.render(&mut none);
    let mut part = [7_i16; 5];
    pump.render(&mut part);
    assert_eq!(part, [0; 5]);
    assert_eq!(clock.reads(), 0);
    assert_eq!(telemetry.callbacks(), 0);
    assert_eq!(telemetry.frames(), 0);
    assert_eq!(telemetry.position(), 0);
    let mut frame = [7_i16; 6];
    pump.render(&mut frame);
    assert_eq!(clock.reads(), 2);
    assert_eq!(telemetry.callbacks(), 1);
    assert_eq!(telemetry.frames(), 1);
}

#[test]
fn the_pump_moves_to_another_thread_and_back() {
    fn assert_send<T: Send>() {}
    assert_send::<Pump>();
    let monotonic = MonotonicClock::new();
    let (_, pump) = pump_on(
        plan_one(),
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(monotonic),
    );
    let driver = SimDriver::start(pump, 2, common::RATE, 0.5_f32, None, None);
    let run = driver.run(&[Callback::frames(64)]);
    assert_ne!(run.thread, std::thread::current().id());
    assert_eq!(run.output.len(), 128);
    let pump = driver.finish();
    drop(pump);
}
