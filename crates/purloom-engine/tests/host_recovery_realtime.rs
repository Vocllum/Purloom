mod alloc_common;
mod common;
mod host_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use alloc_common::heap_events;
use host_common::{pump_on, SimDriver};
use purloom_devices::StereoEffect;
use purloom_engine::{DeviceFormat, HostState, ManualClock, PumpConfig, RenderPlan};

const CHANNELS: usize = 2;
const CALLBACK: usize = 480;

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

/// The same audio every time: a stereo clip with a gain; the bomb changes nothing until it goes off.
fn plan(explode_at: usize) -> RenderPlan {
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
        [0.8, 0.8],
    )])
}

fn config() -> PumpConfig {
    PumpConfig::new(DeviceFormat::F32, 2)
}

/// Plays a pump whose plan panics in its fourth callback, drops it, and returns the playhead after its last good callback.
fn play_until_the_panic() -> i64 {
    let (mut engine, mut pump) = pump_on(plan(4), config(), Arc::new(ManualClock::new(0)));
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let mut position = 0;
    for callback in 1..=4 {
        pump.render(&mut vec![0.5_f32; CALLBACK * CHANNELS]);
        if callback == 3 {
            position = telemetry.position();
        }
    }
    assert_eq!(telemetry.state(), HostState::Faulted);
    position
}

#[test]
fn a_pump_built_after_a_panic_never_allocates_on_the_audio_thread() {
    let position = play_until_the_panic();
    assert_eq!(position, (3 * CALLBACK) as i64);

    let (mut engine, pump) = pump_on(plan(usize::MAX), config(), Arc::new(ManualClock::new(0)));
    engine.seek(position).unwrap();
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let driver = SimDriver::start(
        pump,
        CHANNELS,
        common::RATE,
        0.5_f32,
        None,
        Some(heap_events),
    );
    let run = driver.run_frames(&[CALLBACK], CALLBACK * 8);
    assert_eq!(run.heap_events, 0, "heap events on the audio thread");
    assert_eq!(telemetry.state(), HostState::Running);
    assert_eq!(telemetry.position(), position + (CALLBACK * 8) as i64);
    assert!(run.output.iter().any(|sample| sample.to_bits() != 0));
    driver.finish();
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

#[test]
fn after_the_declick_a_rebuilt_pump_renders_the_bits_of_one_that_never_failed() {
    let (mut engine, mut pump) = pump_on(plan(usize::MAX), config(), Arc::new(ManualClock::new(0)));
    engine.play().unwrap();
    let mut reference = Vec::new();
    for _ in 0..12 {
        let mut buffer = vec![0.5_f32; CALLBACK * CHANNELS];
        pump.render(&mut buffer);
        reference.extend(buffer);
    }

    let position = play_until_the_panic();
    let (mut engine, mut pump) = pump_on(plan(usize::MAX), config(), Arc::new(ManualClock::new(0)));
    engine.seek(position).unwrap();
    engine.play().unwrap();
    let mut rebuilt = Vec::new();
    for _ in 0..8 {
        let mut buffer = vec![0.5_f32; CALLBACK * CHANNELS];
        pump.render(&mut buffer);
        rebuilt.extend(buffer);
    }

    // The new pump fades its first 10 ms in; stateless content is the same bit for bit from there on.
    let fade = (common::RATE / 100) as usize;
    let window = &rebuilt[fade * CHANNELS..];
    let start = (position as usize + fade) * CHANNELS;
    let wanted = &reference[start..start + window.len()];
    assert!(window.iter().any(|sample| sample.to_bits() != 0));
    assert_eq!(bits(window), bits(wanted));
}
