mod common;
mod host_common;

use std::fmt::Debug;
use std::panic::resume_unwind;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use host_common::{pump_on, ScriptedClock};
use purloom_devices::StereoEffect;
use purloom_engine::{
    DeviceFormat, DeviceSample, HostState, ManualClock, PumpConfig, RenderPlan, Telemetry,
};

struct Bomb {
    calls: Arc<AtomicUsize>,
    explode_at: usize,
}

impl StereoEffect for Bomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.explode_at {
            resume_unwind(Box::new("bomb"));
        }
    }
}

fn bomb_plan(explode_at: usize) -> (RenderPlan, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let scaled = |seed| -> Vec<f32> {
        common::noise(30_000, seed)
            .iter()
            .map(|x| x * 0.4)
            .collect()
    };
    let pcm = common::stereo(&scaled(31), &scaled(32));
    let bomb = Bomb {
        calls: Arc::clone(&calls),
        explode_at,
    };
    let plan = common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(bomb)],
        [1.0, 1.0],
    )]);
    (plan, calls)
}

struct Survey<T> {
    outputs: Vec<Vec<T>>,
    states: Vec<HostState>,
    positions: Vec<i64>,
    calls: Vec<usize>,
    playing: Vec<bool>,
    telemetry: Arc<Telemetry>,
}

fn survey<T: DeviceSample>(
    config: PumpConfig,
    explode_at: usize,
    sizes: &[usize],
    poison: T,
) -> Survey<T> {
    let (plan, calls) = bomb_plan(explode_at);
    let (mut engine, mut pump) = pump_on(plan, config, Arc::new(ManualClock::new(0)));
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let mut survey = Survey {
        outputs: Vec::new(),
        states: Vec::new(),
        positions: Vec::new(),
        calls: Vec::new(),
        playing: Vec::new(),
        telemetry: Arc::clone(&telemetry),
    };
    for &len in sizes {
        let mut buffer = vec![poison; len];
        pump.render(&mut buffer);
        survey.outputs.push(buffer);
        survey.states.push(telemetry.state());
        survey.positions.push(telemetry.position());
        survey.calls.push(calls.load(Ordering::SeqCst));
        survey.playing.push(telemetry.is_playing());
    }
    survey
}

fn check_fault<T: DeviceSample + PartialEq + Debug>(
    label: &str,
    config: PumpConfig,
    explode_at: usize,
    sizes: &[usize],
    first_bad: usize,
    poison: T,
    is_zero: impl Fn(&T) -> bool,
) {
    let healthy = survey(config, usize::MAX, sizes, poison);
    let faulty = survey(config, explode_at, sizes, poison);
    for index in 0..sizes.len() {
        if index < first_bad {
            assert_eq!(
                faulty.outputs[index], healthy.outputs[index],
                "{label}: callback {index}"
            );
            assert!(
                faulty.outputs[index].iter().any(|sample| !is_zero(sample)),
                "{label}: callback {index} is silent"
            );
            assert_eq!(
                faulty.states[index],
                HostState::Running,
                "{label}: callback {index}"
            );
            assert!(faulty.playing[index], "{label}: callback {index}");
        } else {
            assert!(
                faulty.outputs[index].iter().all(&is_zero),
                "{label}: callback {index} is not silent: {:?}",
                faulty.outputs[index]
            );
            assert_eq!(
                faulty.states[index],
                HostState::Faulted,
                "{label}: callback {index}"
            );
            assert!(!faulty.playing[index], "{label}: callback {index}");
            assert_eq!(faulty.calls[index], explode_at, "{label}: callback {index}");
            let last_good = if first_bad == 0 {
                0
            } else {
                faulty.positions[first_bad - 1]
            };
            assert_eq!(
                faulty.positions[index], last_good,
                "{label}: callback {index}"
            );
        }
    }
    assert_eq!(
        healthy
            .states
            .iter()
            .filter(|s| **s == HostState::Faulted)
            .count(),
        0
    );
    assert_eq!(
        faulty.telemetry.callbacks() as usize,
        sizes.len(),
        "{label}"
    );
    assert_eq!(faulty.telemetry.state(), HostState::Faulted, "{label}");
}

#[test]
fn a_panic_in_the_processor_silences_the_block_and_every_later_block_in_f32_stereo() {
    let config = PumpConfig::new(DeviceFormat::F32, 2);
    let sizes = [200, 200, 200, 200, 200, 200];
    check_fault("f32 stereo", config, 3, &sizes, 2, 0.5_f32, |x| {
        x.to_bits() == 0
    });
}

#[test]
fn a_panic_halfway_through_a_staged_callback_silences_the_pieces_already_converted() {
    let config = PumpConfig {
        stage_frames: 64,
        ..PumpConfig::new(DeviceFormat::I16, 6)
    };
    let sizes = [500 * 6, 500 * 6, 500 * 6];
    check_fault(
        "i16 six channels, first callback",
        config,
        3,
        &sizes,
        0,
        777_i16,
        |x| *x == 0,
    );
    check_fault(
        "i16 six channels, second callback",
        config,
        10,
        &sizes,
        1,
        777_i16,
        |x| *x == 0,
    );
}

#[test]
fn a_panic_is_contained_for_mono_and_i32_and_for_ragged_buffers() {
    let config = PumpConfig {
        stage_frames: 100,
        ..PumpConfig::new(DeviceFormat::I32, 1)
    };
    check_fault("i32 mono", config, 5, &[300, 300, 300], 1, 123_i32, |x| {
        *x == 0
    });
    let config = PumpConfig {
        stage_frames: 16,
        ..PumpConfig::new(DeviceFormat::F32, 3)
    };
    check_fault(
        "f32 three channels",
        config,
        4,
        &[3 * 40 + 2, 3 * 40 + 2, 3 * 40 + 2],
        1,
        0.5_f32,
        |x| x.to_bits() == 0,
    );
    let config = PumpConfig::new(DeviceFormat::F32, 2);
    check_fault(
        "f32 stereo odd buffer",
        config,
        2,
        &[2 * 50 + 1, 2 * 50 + 1, 2 * 50 + 1],
        1,
        0.5_f32,
        |x| x.to_bits() == 0,
    );
}

#[test]
fn the_processor_is_never_called_again_after_a_fault_but_the_stream_keeps_being_counted() {
    let config = PumpConfig::new(DeviceFormat::F32, 2);
    let sizes = [100; 20];
    let faulty = survey(config, 5, &sizes, 0.5_f32);
    assert_eq!(faulty.calls[3], 4);
    assert_eq!(faulty.calls[4], 5);
    assert!(faulty.calls[4..].iter().all(|calls| *calls == 5));
    assert_eq!(faulty.telemetry.callbacks(), 20);
    assert_eq!(faulty.telemetry.frames(), 20 * 50);
    assert_eq!(faulty.positions[3], 4 * 50);
    assert!(faulty.positions[4..]
        .iter()
        .all(|position| *position == 4 * 50));
}

#[test]
fn the_levels_of_the_good_callbacks_survive_the_fault_and_the_fault_adds_none() {
    let config = PumpConfig::new(DeviceFormat::F32, 2);
    let faulty = survey(config, 3, &[200, 200, 200, 200], 0.5_f32);
    let good = &faulty.outputs[..2];
    let peak = good
        .iter()
        .flatten()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    let peaks = faulty.telemetry.take_peaks();
    assert!(peaks[0] > 0.2 && peaks[1] > 0.2 && peaks[0] <= peak && peaks[1] <= peak);
    assert_eq!(faulty.telemetry.take_peaks(), [0.0, 0.0]);
    assert_eq!(faulty.telemetry.clipped(), 0);
}

#[test]
fn faulted_callbacks_are_still_timed_and_read_the_clock_twice() {
    let (plan, _calls) = bomb_plan(1);
    let clock = Arc::new(ScriptedClock::new(vec![0, 5, 100, 105, 200, 300]));
    let (mut engine, mut pump) =
        pump_on(plan, PumpConfig::new(DeviceFormat::F32, 2), clock.clone());
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    for _ in 0..3 {
        pump.render(&mut [0.5_f32; 20]);
    }
    assert_eq!(clock.reads(), 6);
    assert_eq!(telemetry.fault_time_ns(), Some(5));
    assert_eq!(telemetry.callbacks(), 3);
    assert_eq!(telemetry.max_callback_ns(), 100);
    assert_eq!(telemetry.state(), HostState::Faulted);
}

#[test]
fn a_callback_of_another_sample_type_than_configured_faults_without_calling_the_processor() {
    let (plan, calls) = bomb_plan(usize::MAX);
    let (mut engine, mut pump) = pump_on(
        plan,
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let mut wrong = [77_i16; 40];
    pump.render(&mut wrong);
    assert_eq!(wrong, [0; 40]);
    assert_eq!(telemetry.state(), HostState::Faulted);
    let mut right = [0.5_f32; 40];
    pump.render(&mut right);
    assert!(right.iter().all(|x| x.to_bits() == 0));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(telemetry.callbacks(), 2);

    let (plan, calls) = bomb_plan(usize::MAX);
    let (mut engine, mut pump) = pump_on(
        plan,
        PumpConfig::new(DeviceFormat::I16, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    let mut wrong = [0.5_f32; 40];
    pump.render(&mut wrong);
    assert!(wrong.iter().all(|x| x.to_bits() == 0));
    assert_eq!(pump.telemetry().state(), HostState::Faulted);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

struct PayloadWithDestructor(Arc<AtomicUsize>);

impl Drop for PayloadWithDestructor {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct Detonator {
    destructors: Arc<AtomicUsize>,
}

impl StereoEffect for Detonator {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        resume_unwind(Box::new(PayloadWithDestructor(Arc::clone(
            &self.destructors,
        ))));
    }
}

#[test]
fn the_panic_payload_is_leaked_so_no_destructor_runs_on_the_audio_thread() {
    let destructors = Arc::new(AtomicUsize::new(0));
    let pcm = common::mono(&common::noise(1_000, 3));
    let plan = common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(Detonator {
            destructors: Arc::clone(&destructors),
        })],
        [1.0, 1.0],
    )]);
    let (mut engine, mut pump) = pump_on(
        plan,
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    pump.render(&mut [0.5_f32; 64]);
    pump.render(&mut [0.5_f32; 64]);
    assert_eq!(pump.telemetry().state(), HostState::Faulted);
    assert_eq!(destructors.load(Ordering::SeqCst), 0);
    drop(pump);
    drop(engine);
    assert_eq!(destructors.load(Ordering::SeqCst), 0);
}

#[test]
fn a_healthy_pump_stays_running() {
    let (plan, calls) = bomb_plan(usize::MAX);
    let (mut engine, mut pump) = pump_on(
        plan,
        PumpConfig::new(DeviceFormat::I32, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    for _ in 0..50 {
        pump.render(&mut [1_i32; 64]);
    }
    assert_eq!(pump.telemetry().state(), HostState::Running);
    assert_eq!(calls.load(Ordering::SeqCst), 50);
}

#[test]
fn a_reader_that_sees_the_pump_faulted_never_sees_it_playing() {
    for _ in 0..2_000 {
        let (mut engine, mut pump) = pump_on(
            RenderPlan::empty(),
            PumpConfig::new(DeviceFormat::F32, 2),
            Arc::new(ManualClock::new(0)),
        );
        engine.play().unwrap();
        pump.render(&mut [0.0_f32; 64]);
        let telemetry = pump.telemetry();
        assert!(telemetry.is_playing());
        let polling = AtomicBool::new(false);
        thread::scope(|scope| {
            let reader = scope.spawn(|| {
                polling.store(true, Ordering::Release);
                while telemetry.state() != HostState::Faulted {}
                telemetry.is_playing()
            });
            while !polling.load(Ordering::Acquire) {
                thread::yield_now();
            }
            pump.render(&mut [0_i16; 64]);
            assert!(!reader.join().unwrap());
        });
    }
}
