mod common;
mod host_common;

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use host_common::{cycle, plan_one, pump_on, Callback, ScriptedClock, SimDriver};
use purloom_engine::{
    Clock, DeviceFormat, Engine, EngineConfig, HostState, ManualClock, MonotonicClock, Pump,
    PumpConfig, RenderPlan, Telemetry,
};

fn timing_pump(rate: u32, clock: Arc<ScriptedClock>) -> Pump {
    let (_, processor) = Engine::new(EngineConfig::new(rate), RenderPlan::empty()).unwrap();
    Pump::new(
        processor,
        rate,
        PumpConfig::new(DeviceFormat::F32, 2),
        clock,
    )
    .unwrap()
}

fn timed(rate: u32, callbacks: &[(usize, u64, u64)]) -> (Arc<Telemetry>, Arc<ScriptedClock>) {
    let values = callbacks
        .iter()
        .flat_map(|&(_, start, end)| [start, end])
        .collect();
    let clock = Arc::new(ScriptedClock::new(values));
    let mut pump = timing_pump(rate, clock.clone());
    let telemetry = pump.telemetry();
    for &(frames, _, _) in callbacks {
        pump.render(&mut vec![0.0_f32; frames * 2]);
    }
    (telemetry, clock)
}

#[test]
fn a_manual_clock_moves_only_when_told_to_and_never_wraps() {
    let clock = ManualClock::new(5);
    assert_eq!(clock.now_ns(), 5);
    assert_eq!(clock.now_ns(), 5);
    clock.advance(7);
    assert_eq!(clock.now_ns(), 12);
    clock.set(3);
    assert_eq!(clock.now_ns(), 3);
    clock.set(u64::MAX - 1);
    clock.advance(10);
    assert_eq!(clock.now_ns(), u64::MAX);
    assert_eq!(ManualClock::default().now_ns(), 0);
    let shared: Arc<dyn Clock> = Arc::new(ManualClock::new(9));
    assert_eq!(shared.now_ns(), 9);
}

#[test]
fn the_monotonic_clock_shares_one_origin_and_never_runs_backwards() {
    let first = MonotonicClock::new();
    let second = MonotonicClock::default();
    let mut last = 0;
    for index in 0..1_000 {
        let reading = if index % 2 == 0 { &first } else { &second }.now_ns();
        assert!(reading >= last);
        last = reading;
    }
    let started = thread::spawn(|| MonotonicClock::new().now_ns())
        .join()
        .unwrap();
    assert!(MonotonicClock::new().now_ns() >= started);
}

#[test]
fn a_monotonic_clock_carries_its_origin_so_a_reading_touches_nothing_shared() {
    assert_eq!(size_of::<MonotonicClock>(), size_of::<Instant>());
}

#[test]
fn a_callback_reads_the_clock_exactly_twice() {
    let clock = Arc::new(ScriptedClock::new(vec![10, 20, 30, 40, 50, 60]));
    let mut pump = timing_pump(48_000, clock.clone());
    for _ in 0..3 {
        pump.render(&mut [0.0_f32; 64]);
    }
    assert_eq!(clock.reads(), 6);
    let telemetry = pump.telemetry();
    assert_eq!(telemetry.callbacks(), 3);
    assert_eq!(telemetry.max_callback_ns(), 10);
}

#[test]
fn a_callback_that_takes_exactly_its_budget_is_not_a_deadline_miss_and_one_nanosecond_more_is() {
    let budget = 10_000_000;
    let (telemetry, _) = timed(48_000, &[(480, 1_000, 1_000 + budget)]);
    assert_eq!(telemetry.deadline_misses(), 0);
    assert_eq!(telemetry.max_callback_ns(), budget);
    let (telemetry, _) = timed(48_000, &[(480, 1_000, 1_000 + budget + 1)]);
    assert_eq!(telemetry.deadline_misses(), 1);
    assert_eq!(telemetry.max_callback_ns(), budget + 1);
    let (telemetry, _) = timed(44_100, &[(441, 0, budget)]);
    assert_eq!(telemetry.deadline_misses(), 0);
    let (telemetry, _) = timed(44_100, &[(441, 0, budget + 1)]);
    assert_eq!(telemetry.deadline_misses(), 1);
    let (telemetry, _) = timed(192_000, &[(1_920, 7, 7 + budget)]);
    assert_eq!(telemetry.deadline_misses(), 0);
}

#[test]
fn a_budget_that_is_not_a_whole_number_of_nanoseconds_counts_the_next_whole_nanosecond() {
    let (telemetry, _) = timed(48_000, &[(1, 0, 20_833), (1, 100_000, 120_834)]);
    assert_eq!(telemetry.deadline_misses(), 1);
    let (telemetry, _) = timed(44_100, &[(1, 0, 22_675), (1, 100_000, 122_676)]);
    assert_eq!(telemetry.deadline_misses(), 1);
    let (telemetry, _) = timed(44_100, &[(1, 0, 22_675)]);
    assert_eq!(telemetry.deadline_misses(), 0);
    let (telemetry, _) = timed(44_100, &[(1, 0, 22_676)]);
    assert_eq!(telemetry.deadline_misses(), 1);
}

#[test]
fn deadline_misses_accumulate_and_the_longest_callback_is_kept() {
    let callbacks = [
        (480, 0, 4_000_000),
        (480, 10_000_000, 25_000_000),
        (480, 20_000_000, 20_000_100),
        (480, 30_000_000, 50_000_000),
        (480, 40_000_000, 40_000_000),
    ];
    let (telemetry, _) = timed(48_000, &callbacks);
    assert_eq!(telemetry.deadline_misses(), 2);
    assert_eq!(telemetry.max_callback_ns(), 20_000_000);
    assert_eq!(telemetry.callbacks(), 5);
    assert_eq!(telemetry.frames(), 2_400);
}

#[test]
fn callback_load_keeps_its_own_budget_and_can_be_read_independently() {
    let (telemetry, clock) = timed(48_000, &[(128, 0, 4_000_000), (512, 4_000_000, 12_000_000)]);
    assert_eq!(clock.reads(), 4);
    assert_eq!(telemetry.buffer_frames(), 512);
    assert_eq!(telemetry.deadline_misses(), 1);
    assert_eq!(telemetry.take_max_callback_ns(), 8_000_000);
    assert_eq!(telemetry.take_peak_callback_pct(), 150.);
    assert_eq!(telemetry.take_peak_callback_pct(), 0.);
    let (telemetry, _) = timed(48_000, &[(512, 0, 8_000_000), (128, 8_000_000, 9_000_000)]);
    assert_eq!(telemetry.take_peak_callback_pct(), 75.);
    assert_eq!(telemetry.take_max_callback_ns(), 8_000_000);
    assert_eq!(telemetry.deadline_misses(), 0);
}

#[test]
fn taking_the_longest_callback_resets_it_so_a_shorter_later_one_shows() {
    let clock = Arc::new(ScriptedClock::new(vec![0, 50, 100, 120, 200, 230]));
    let mut pump = timing_pump(48_000, clock);
    let telemetry = pump.telemetry();
    pump.render(&mut [0.0_f32; 64]);
    assert_eq!(telemetry.take_max_callback_ns(), 50);
    assert_eq!(telemetry.max_callback_ns(), 0);
    pump.render(&mut [0.0_f32; 64]);
    pump.render(&mut [0.0_f32; 64]);
    assert_eq!(telemetry.take_max_callback_ns(), 30);
    assert_eq!(telemetry.take_max_callback_ns(), 0);
}

#[test]
fn a_clock_that_runs_backwards_counts_as_a_zero_length_callback_and_never_as_late() {
    let (telemetry, _) = timed(48_000, &[(480, 5_000_000, 1_000), (480, 1_000, 500)]);
    assert_eq!(telemetry.deadline_misses(), 0);
    assert_eq!(telemetry.late_callbacks(), 0);
    assert_eq!(telemetry.max_callback_ns(), 0);
}

#[test]
fn a_callback_that_starts_more_than_twice_the_previous_budget_after_the_previous_start_is_late() {
    let budget = 10_000_000;
    let (telemetry, _) = timed(48_000, &[(480, 0, 0), (480, 2 * budget, 2 * budget)]);
    assert_eq!(telemetry.late_callbacks(), 0);
    let (telemetry, _) = timed(
        48_000,
        &[(480, 0, 0), (480, 2 * budget + 1, 2 * budget + 1)],
    );
    assert_eq!(telemetry.late_callbacks(), 1);
    let (telemetry, _) = timed(
        48_000,
        &[
            (480, 0, 0),
            (480, 2 * budget + 1, 2 * budget + 1),
            (480, 3 * budget, 3 * budget),
            (480, 5 * budget + 1, 5 * budget + 1),
        ],
    );
    assert_eq!(telemetry.late_callbacks(), 2);
    assert_eq!(telemetry.deadline_misses(), 0);
}

#[test]
fn lateness_is_measured_from_start_to_start_and_not_from_the_end_of_the_previous_callback() {
    let budget = 10_000_000;
    let (telemetry, _) = timed(
        48_000,
        &[(480, 0, 9_000_000), (480, 2 * budget + 1, 2 * budget + 1)],
    );
    assert_eq!(telemetry.late_callbacks(), 1);
    let (telemetry, _) = timed(
        48_000,
        &[(480, 0, 9_000_000), (480, 2 * budget, 2 * budget + 5)],
    );
    assert_eq!(telemetry.late_callbacks(), 0);
}

#[test]
fn a_single_callback_is_never_late_and_a_one_budget_gap_is_on_time() {
    let (telemetry, _) = timed(48_000, &[(480, 123_456_789, 123_456_789)]);
    assert_eq!(telemetry.late_callbacks(), 0);
    let budget = 10_000_000;
    let (telemetry, _) = timed(48_000, &[(480, 0, 0), (480, budget + 1, budget + 1)]);
    assert_eq!(telemetry.late_callbacks(), 0);
}

#[test]
fn lateness_is_judged_against_the_previous_callbacks_budget_so_a_size_change_is_not_late() {
    let big = 4_096_u64 * 1_000_000_000 / 48_000;
    let (telemetry, _) = timed(48_000, &[(4_096, 0, 0), (64, big, big)]);
    assert_eq!(telemetry.late_callbacks(), 0);
    let twice_small = 2 * 64 * 1_000_000_000 / 48_000;
    let start = 1_000_000_000;
    let (telemetry, _) = timed(
        48_000,
        &[
            (64, start, start),
            (64, start + twice_small, start + twice_small),
        ],
    );
    assert_eq!(telemetry.late_callbacks(), 0);
    let (telemetry, _) = timed(
        48_000,
        &[
            (64, start, start),
            (64, start + twice_small + 1, start + twice_small + 1),
        ],
    );
    assert_eq!(telemetry.late_callbacks(), 1);
}

struct Playhead {
    position: i64,
    looping: Option<(i64, i64)>,
}

impl Playhead {
    fn advance(&mut self, frames: usize) {
        for _ in 0..frames {
            self.position += 1;
            if let Some((start, end)) = self.looping {
                if self.position == end {
                    self.position = start;
                }
            }
        }
    }
}

#[test]
fn the_published_position_follows_a_frame_by_frame_model_through_seek_loop_wrap_stop_and_play() {
    let (mut engine, processor) = Engine::new(common::config(), RenderPlan::empty()).unwrap();
    let mut pump = Pump::new(
        processor,
        common::RATE,
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let telemetry = pump.telemetry();
    let mut model = Playhead {
        position: 0,
        looping: Some((2_000, 5_000)),
    };
    engine.set_loop(Some(2_000..5_000)).unwrap();
    engine.play().unwrap();
    let run = |pump: &mut Pump, model: &mut Playhead, frames: usize, label: &str| {
        for callback in cycle(&[480, 481, 1, 2_048, 7], frames) {
            pump.render(&mut vec![0.0_f32; callback.frames * 2]);
            model.advance(callback.frames);
            assert_eq!(telemetry.position(), model.position, "{label}");
        }
    };
    run(&mut pump, &mut model, 12_000, "looping");
    assert!(telemetry.is_playing());

    engine.seek(4_900).unwrap();
    model.position = 4_900;
    run(&mut pump, &mut model, 700, "seek near the loop end");

    engine.stop().unwrap();
    pump.render(&mut [0.0_f32; 2]);
    let frozen = telemetry.position();
    assert!(!telemetry.is_playing());
    for callback in cycle(&[333], 1_000) {
        pump.render(&mut vec![0.0_f32; callback.frames * 2]);
        assert_eq!(telemetry.position(), frozen);
    }

    engine.play().unwrap();
    model.position = frozen;
    run(&mut pump, &mut model, 100, "play again");
    assert!(telemetry.is_playing());

    engine.seek(7_000).unwrap();
    model.position = 7_000;
    run(
        &mut pump,
        &mut model,
        3_000,
        "seek beyond the loop end plays on",
    );
    assert_eq!(telemetry.position(), 10_000);

    engine.set_loop(None).unwrap();
    model.looping = None;
    engine.seek(4_990).unwrap();
    model.position = 4_990;
    run(&mut pump, &mut model, 100, "loop removed");
    assert_eq!(telemetry.position(), 5_090);
}

#[test]
fn the_position_counts_rendered_frames_from_the_seek_target_and_ignores_the_callback_split() {
    for size in [1_usize, 63, 480, 481, 4_096] {
        let (mut engine, processor) = Engine::new(common::config(), RenderPlan::empty()).unwrap();
        let mut pump = Pump::new(
            processor,
            common::RATE,
            PumpConfig::new(DeviceFormat::I16, 2),
            Arc::new(ManualClock::new(0)),
        )
        .unwrap();
        let telemetry = pump.telemetry();
        engine.seek(1_234).unwrap();
        engine.play().unwrap();
        let mut done = 0;
        for callback in cycle(&[size], 9_000) {
            pump.render(&mut vec![0_i16; callback.frames * 2]);
            done += callback.frames;
            assert_eq!(telemetry.position(), 1_234 + done as i64, "size {size}");
        }
        assert_eq!(telemetry.frames(), 9_000);
    }
}

#[test]
fn another_thread_never_reads_a_position_that_is_ahead_of_the_counters_of_its_callback() {
    const BLOCK: usize = 64;
    let clock = Arc::new(ManualClock::new(0));
    let (mut engine, pump) = pump_on(
        plan_one(),
        PumpConfig::new(DeviceFormat::F32, 2),
        clock.clone(),
    );
    let telemetry = pump.telemetry();
    engine.play().unwrap();
    let driver = SimDriver::start(pump, 2, common::RATE, 0.5_f32, Some(clock), None);
    let done = Arc::new(AtomicBool::new(false));
    let reader = {
        let telemetry = Arc::clone(&telemetry);
        let done = Arc::clone(&done);
        thread::spawn(move || {
            let mut reads = 0_u64;
            let mut last = 0;
            loop {
                let finished = done.load(Ordering::Acquire);
                let position = telemetry.position();
                let callbacks = telemetry.callbacks();
                let frames = telemetry.frames();
                assert!(position >= last, "the position went backwards");
                assert!(
                    frames as i64 >= position,
                    "{frames} frames, position {position}"
                );
                assert!(
                    callbacks as i64 >= position / BLOCK as i64,
                    "{callbacks} callbacks, position {position}"
                );
                last = position;
                reads += 1;
                if finished {
                    return (reads, last);
                }
                thread::yield_now();
            }
        })
    };
    let run = driver.run_frames(&[BLOCK], 20_000 * BLOCK);
    assert_eq!(run.output.len(), 20_000 * BLOCK * 2);
    done.store(true, Ordering::Release);
    let (reads, last) = reader.join().unwrap();
    assert!(reads > 0);
    assert_eq!(last, 20_000 * BLOCK as i64);
    assert_eq!(telemetry.callbacks(), 20_000);
    assert_eq!(telemetry.state(), HostState::Running);
    drop(driver.finish());
    let _ = Callback::frames;
}
