mod common;
mod host_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use host_common::pump_on;
use purloom_devices::StereoEffect;
use purloom_engine::{DeviceFormat, FaultCause, HostState, ManualClock, PumpConfig, RenderPlan};

struct Bomb {
    calls: Arc<AtomicUsize>,
    explode_at: usize,
}

impl StereoEffect for Bomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.explode_at {
            panic!("bomb at call {call}");
        }
    }
}

fn bomb_plan(explode_at: usize) -> RenderPlan {
    let scaled = |seed| -> Vec<f32> {
        common::noise(30_000, seed)
            .iter()
            .map(|x| x * 0.4)
            .collect()
    };
    let pcm = common::stereo(&scaled(31), &scaled(32));
    let bomb = Bomb {
        calls: Arc::new(AtomicUsize::new(0)),
        explode_at,
    };
    common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(bomb)],
        [1.0, 1.0],
    )])
}

fn pump_for(
    explode_at: usize,
    format: DeviceFormat,
) -> (purloom_engine::Engine, purloom_engine::Pump) {
    let (mut engine, pump) = pump_on(
        bomb_plan(explode_at),
        PumpConfig::new(format, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    (engine, pump)
}

#[test]
fn a_panic_in_the_callback_is_a_panic_fault() {
    let (_engine, mut pump) = pump_for(2, DeviceFormat::F32);
    let telemetry = pump.telemetry();
    assert_eq!(telemetry.fault_cause(), None);
    pump.render(&mut [0.5_f32; 200]);
    assert_eq!(telemetry.state(), HostState::Running);
    assert_eq!(telemetry.fault_cause(), None);
    pump.render(&mut [0.5_f32; 200]);
    assert_eq!(telemetry.state(), HostState::Faulted);
    assert_eq!(telemetry.fault_cause(), Some(FaultCause::Panic));
}

#[test]
fn a_callback_of_another_sample_type_is_a_format_fault() {
    let (_engine, mut pump) = pump_for(usize::MAX, DeviceFormat::F32);
    let telemetry = pump.telemetry();
    pump.render(&mut [77_i16; 40]);
    assert_eq!(telemetry.state(), HostState::Faulted);
    assert_eq!(telemetry.fault_cause(), Some(FaultCause::Format));
}

#[test]
fn a_healthy_pump_has_no_fault_cause() {
    let (_engine, mut pump) = pump_for(usize::MAX, DeviceFormat::F32);
    let telemetry = pump.telemetry();
    for _ in 0..5 {
        pump.render(&mut [0.5_f32; 200]);
    }
    assert_eq!(telemetry.state(), HostState::Running);
    assert_eq!(telemetry.fault_cause(), None);
}

#[test]
fn a_reader_that_sees_the_fault_always_sees_its_cause() {
    for round in 0..200 {
        let (_engine, mut pump) = pump_for(3, DeviceFormat::F32);
        let telemetry = pump.telemetry();
        let reader = {
            let telemetry = Arc::clone(&telemetry);
            thread::spawn(move || {
                while telemetry.state() != HostState::Faulted {
                    std::hint::spin_loop();
                }
                telemetry.fault_cause()
            })
        };
        for _ in 0..4 {
            pump.render(&mut [0.5_f32; 200]);
        }
        assert_eq!(
            reader.join().unwrap(),
            Some(FaultCause::Panic),
            "round {round}"
        );
    }
}
