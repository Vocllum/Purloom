mod common;
mod compile_common;
mod compile_graph_common;
mod live_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;

use common::{bus, config_at, noise, plan_at, stereo, whole, Rng, RATE};
use live_common::Scene;
use purloom_audio_io::Pcm;
use purloom_engine::{
    host_pair, DeviceFormat, Engine, EngineConfig, EngineError, ManualClock, PlanBus, Processor,
    Pump, PumpConfig, RenderPlan,
};

struct CountingAllocator;

#[cfg(windows)]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[inline]
fn current_tid() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: Win32 GetCurrentThreadId reads the TEB directly with zero allocations or TLS init.
        unsafe { GetCurrentThreadId() }
    }
    #[cfg(not(windows))]
    {
        1
    }
}

const MAX_TRACKED_THREADS: usize = 512;
static THREAD_TIDS: [std::sync::atomic::AtomicU32; MAX_TRACKED_THREADS] =
    [const { std::sync::atomic::AtomicU32::new(0) }; MAX_TRACKED_THREADS];
static THREAD_COUNTS: [std::sync::atomic::AtomicUsize; MAX_TRACKED_THREADS] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; MAX_TRACKED_THREADS];

#[inline]
fn thread_slot() -> Option<&'static std::sync::atomic::AtomicUsize> {
    let tid = current_tid();
    let start = (tid as usize).wrapping_mul(2_654_435_761) & (MAX_TRACKED_THREADS - 1);
    for step in 0..MAX_TRACKED_THREADS {
        let idx = (start + step) & (MAX_TRACKED_THREADS - 1);
        let owner = THREAD_TIDS[idx].load(std::sync::atomic::Ordering::Relaxed);
        if owner == tid {
            return Some(&THREAD_COUNTS[idx]);
        }
        if owner == 0
            && THREAD_TIDS[idx]
                .compare_exchange(
                    0,
                    tid,
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
        {
            return Some(&THREAD_COUNTS[idx]);
        }
    }
    None
}

#[inline]
fn record_heap_event() {
    if let Some(slot) = thread_slot() {
        slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[inline]
fn heap_events() -> usize {
    thread_slot().map_or(0, |slot| slot.load(std::sync::atomic::Ordering::Relaxed))
}

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_heap_event();
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record_heap_event();
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn heap_events_during(work: impl FnOnce()) -> usize {
    let before = heap_events();
    work();
    heap_events() - before
}

fn spare(id: u64) -> PlanBus {
    bus(id, Vec::new(), [1.0, 1.0])
}

fn tight(commands: usize, plans_in_flight: usize) -> (Engine, Processor) {
    let config = EngineConfig {
        commands,
        plans_in_flight,
        ..config_at(RATE)
    };
    Engine::new(config, plan_at(RATE, vec![spare(1)])).unwrap()
}

#[test]
fn the_audio_thread_allocates_and_frees_nothing_and_collect_retired_does_the_freeing() {
    let shapes: Vec<Scene> = (0..4).map(|shape| Scene::shaped(RATE, shape)).collect();
    let [first, second, _] = shapes[1].tracks;
    let (mut engine, mut processor) =
        Engine::new(config_at(RATE), shapes[1].compiled().plan).unwrap();
    engine.play().unwrap();
    let (mut random, mut out) = (Rng::new(21), vec![0.0; 400]);
    processor.process(&mut out[..128]);
    for round in 0..48 {
        let shape = &shapes[(round / 4) % 4];
        match round % 4 {
            0 => engine.swap_bus(RATE, shape.bus(first)).unwrap(),
            1 => engine.set_bus_target(second.0, [0.3, 0.6]).unwrap(),
            2 => engine.swap_plan(shape.compiled().plan).unwrap(),
            _ => engine.swap_bus(RATE, spare(999)).unwrap(),
        }
        let size = 1 + random.below(200);
        let applied = heap_events_during(|| processor.process(&mut out[..size * 2]));
        assert_eq!(applied, 0, "round {round}");
        let freed = heap_events_during(|| {
            engine.collect_retired();
        });
        assert_eq!(freed > 0, round % 4 != 1, "round {round}");
        assert_eq!(engine.plans_in_flight(), 0);
    }
    assert_eq!(processor.stats().stale_bus_swaps, 12);
    assert_eq!(processor.stats().sanitized, 0);
}

#[test]
fn replaced_buses_and_plans_share_one_backlog() {
    let (mut engine, mut processor) = tight(16, 2);
    engine.swap_bus(RATE, spare(1)).unwrap();
    engine.swap_plan(plan_at(RATE, vec![spare(1)])).unwrap();
    let next = || plan_at(RATE, vec![spare(1)]);
    assert_eq!(
        engine.swap_bus(RATE, spare(1)),
        Err(EngineError::PlanBacklog)
    );
    assert_eq!(engine.swap_plan(next()), Err(EngineError::PlanBacklog));
    assert_eq!(engine.set_bus_target(1, [0.5, 0.5]), Ok(()));
    assert_eq!(engine.plans_in_flight(), 2);
    processor.process(&mut [0.0; 8]);
    assert_eq!(engine.plans_in_flight(), 2);
    engine.swap_bus(RATE, spare(1)).unwrap();
    assert_eq!(engine.plans_in_flight(), 1);
}

#[test]
fn a_full_command_queue_refuses_all_three_calls_and_keeps_the_count() {
    let (mut engine, mut processor) = tight(2, 4);
    engine.set_bus_target(1, [0.5, 0.5]).unwrap();
    engine.set_bus_target(1, [0.6, 0.6]).unwrap();
    let full = Err(EngineError::QueueFull);
    assert_eq!(engine.set_bus_target(1, [0.7, 0.7]), full);
    assert_eq!(engine.swap_bus(RATE, spare(1)), full);
    assert_eq!(engine.swap_plan(plan_at(RATE, vec![spare(1)])), full);
    assert_eq!(engine.plans_in_flight(), 0);
    processor.process(&mut [0.0; 8]);
    engine.swap_bus(RATE, spare(1)).unwrap();
    assert_eq!(engine.plans_in_flight(), 1);
}

#[test]
fn a_refused_call_sends_nothing() {
    let (mut engine, mut processor) = tight(1, 4);
    let invalid = [
        [f32::NAN, 1.0],
        [1.0, f32::INFINITY],
        [-0.5, 1.0],
        [0.0, f32::NEG_INFINITY],
    ];
    for target in invalid {
        assert_eq!(
            engine.set_bus_target(1, target),
            Err(EngineError::BusTarget)
        );
    }
    let mut hostile = spare(1);
    hostile.target = [f32::NAN, 0.0];
    assert_eq!(engine.swap_bus(RATE, hostile), Err(EngineError::BusInvalid));
    let pcm = stereo(&noise(300, 1), &noise(300, 2));
    let mut skewed = bus(1, vec![whole(&pcm, 0)], [1.0, 1.0]);
    skewed.clips = Vec::new().into_boxed_slice();
    assert_eq!(engine.swap_bus(RATE, skewed), Err(EngineError::BusInvalid));
    assert_eq!(
        engine.swap_bus(44_100, spare(1)),
        Err(EngineError::PlanRate)
    );
    assert_eq!(engine.plans_in_flight(), 0);
    engine.set_bus_target(1, [0.0, 0.0]).unwrap();
    let again = engine.set_bus_target(1, [0.0, 0.0]);
    assert_eq!(again, Err(EngineError::QueueFull));
    processor.process(&mut [0.0; 8]);
    assert_eq!(processor.stats().stale_bus_swaps, 0);
}

fn plan_of(pcm: &Arc<Pcm>, ids: &[u64]) -> RenderPlan {
    let buses = ids
        .iter()
        .map(|&id| bus(id, vec![whole(pcm, 0)], [1.0, 1.0]));
    plan_at(RATE, buses.collect())
}

#[test]
fn a_flood_of_ten_thousand_commands_never_panics_and_the_counters_add_up() {
    let pcm = stereo(&noise(300, 1), &noise(300, 2));
    let config = EngineConfig {
        commands: 8,
        ..config_at(RATE)
    };
    let mut random = Rng::new(99);
    let (mut engine, mut processor) = Engine::new(config, plan_of(&pcm, &[1, 2, 3])).unwrap();
    engine.play().unwrap();
    let (mut ids, mut stale, mut refusals) = (vec![1_u64, 2, 3], 0, [0_usize; 3]);
    let (mut out, mut heap) = (vec![0.0; 600], 0);
    for _ in 0..10_000 {
        let id = 1 + random.below(6) as u64;
        let target = match random.below(8) {
            0 => [f32::NAN, 0.5],
            1 => [-1.0, 0.5],
            2 => [f32::MAX, 0.0],
            _ => [random.unit() as f32, random.unit() as f32],
        };
        let valid = target.iter().all(|gain| gain.is_finite() && *gain >= 0.0);
        let result = match random.below(7) {
            0 | 1 => engine
                .swap_bus(RATE, bus(id, vec![whole(&pcm, 0)], [0.5, 0.5]))
                .map(|()| stale += usize::from(!ids.contains(&id))),
            2 | 3 => engine.set_bus_target(id, target).map(|()| {
                assert!(valid);
                stale += usize::from(!ids.contains(&id));
            }),
            4 => {
                let keep: Vec<u64> = (1..=4).filter(|_| random.below(2) == 0).collect();
                let result = engine.swap_plan(plan_of(&pcm, &keep));
                if result.is_ok() {
                    ids = keep;
                }
                result
            }
            5 => {
                let size = random.below(300);
                heap += heap_events_during(|| processor.process(&mut out[..size * 2]));
                assert!(out[..size * 2].iter().all(|sample| sample.is_finite()));
                Ok(())
            }
            _ => match random.below(3) {
                0 => engine.seek(random.below(5_000) as i64),
                1 => engine.stop(),
                _ => engine.play(),
            },
        };
        match result {
            Ok(()) => {}
            Err(EngineError::QueueFull) => refusals[0] += 1,
            Err(EngineError::PlanBacklog) => refusals[1] += 1,
            Err(EngineError::BusTarget) => {
                assert!(!valid);
                refusals[2] += 1;
            }
            Err(other) => panic!("unexpected {other}"),
        }
        assert!(engine.plans_in_flight() <= 4);
    }
    processor.process(&mut out[..2]);
    engine.collect_retired();
    assert_eq!(heap, 0);
    assert!(refusals.iter().all(|&count| count > 0), "{refusals:?}");
    assert_eq!(processor.stats().stale_bus_swaps, stale as u64);
    assert_eq!(engine.plans_in_flight(), 0);
    assert_eq!(Arc::strong_count(&pcm), 1 + ids.len());
}

#[test]
fn a_flood_of_graph_swaps_over_changing_topologies_never_touches_the_heap() {
    let shapes: Vec<Scene> = (0..4).map(|shape| Scene::shaped(RATE, shape)).collect();
    let first = shapes[1].tracks[0];
    let config = EngineConfig {
        commands: 8,
        ..config_at(RATE)
    };
    let (mut engine, mut processor) = Engine::new(config, shapes[1].compiled().plan).unwrap();
    engine.play().unwrap();
    let (mut random, mut out, mut heap, mut sent) = (Rng::new(5), vec![0.0; 600], 0, 0);
    for _ in 0..2_000 {
        let shape = &shapes[random.below(4)];
        let result = match random.below(6) {
            0 | 1 => engine.swap_bus(RATE, shape.bus(first)),
            2 => engine.swap_plan(shape.compiled().plan),
            3 => engine.set_bus_target(first.0, [random.unit() as f32, 0.5]),
            4 => {
                let size = random.below(300);
                heap += heap_events_during(|| processor.process(&mut out[..size * 2]));
                assert!(out[..size * 2].iter().all(|sample| sample.is_finite()));
                Ok(())
            }
            _ => match random.below(3) {
                0 => engine.seek(random.below(5_000) as i64),
                1 => engine.stop(),
                _ => engine.play(),
            },
        };
        sent += usize::from(result.is_ok());
        assert!(matches!(
            result,
            Ok(()) | Err(EngineError::QueueFull | EngineError::PlanBacklog)
        ));
    }
    processor.process(&mut out[..2]);
    engine.collect_retired();
    let stats = processor.stats();
    assert_eq!((heap, stats.sanitized, stats.stale_bus_swaps), (0, 0, 0));
    assert!(sent > 500, "{sent}");
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn the_host_control_mirrors_both_bus_calls_and_polls_the_retired_bus() {
    let clock = Arc::new(ManualClock::new(0));
    let (config, plan) = (config_at(RATE), plan_at(RATE, vec![spare(1)]));
    let (mut control, mut pump) =
        host_pair(config, PumpConfig::new(DeviceFormat::F32, 2), plan, clock).unwrap();
    control.swap_bus(RATE, spare(1)).unwrap();
    control.set_bus_target(1, [0.5, 0.5]).unwrap();
    assert_eq!(
        control.swap_bus(44_100, spare(1)),
        Err(EngineError::PlanRate)
    );
    assert_eq!(
        control.set_bus_target(1, [-1.0, 0.0]),
        Err(EngineError::BusTarget)
    );
    assert_eq!(control.plans_in_flight(), 1);
    pump.render(&mut [0.0_f32; 64]);
    assert_eq!(control.poll().collected, 1);
    assert_eq!(control.plans_in_flight(), 0);
}

fn last_frame(pump: &mut Pump) -> [f32; 2] {
    let mut out = [0.0_f32; 2_000];
    pump.render(&mut out);
    [out[1_998], out[1_999]]
}

#[test]
fn the_host_control_edits_and_swaps_reach_the_bus_they_name() {
    let loud = stereo(&[0.5; 4_000], &[0.5; 4_000]);
    let soft = stereo(&[0.25; 4_000], &[0.25; 4_000]);
    let buses = vec![
        bus(7, vec![whole(&loud, 0)], [1.0, 0.5]),
        bus(8, vec![whole(&soft, 0)], [0.5, 1.0]),
    ];
    let clock = Arc::new(ManualClock::new(0));
    let pump_config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let (mut control, mut pump) =
        host_pair(config_at(RATE), pump_config, plan_at(RATE, buses), clock).unwrap();
    control.play().unwrap();
    assert_eq!(last_frame(&mut pump), [0.625, 0.5]);
    control.set_bus_target(7, [0.25, 0.75]).unwrap();
    assert_eq!(last_frame(&mut pump), [0.25, 0.625]);
    let swapped = bus(8, vec![whole(&soft, 0)], [0.0, 0.5]);
    control.swap_bus(RATE, swapped).unwrap();
    assert_eq!(last_frame(&mut pump), [0.125, 0.5]);
}
