mod common;
mod compile_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;

use compile_common::{constant_stereo, Studio, BUDGET};
use purloom_audio_io::Pcm;
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    bus_target, compile, prepare_assets, Engine, EngineConfig, Instrument, PlanNote, PlanTrack,
    ProcessStats, Processor, RenderPlan,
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

fn busy_plan(offset: i64) -> RenderPlan {
    let notes: Vec<PlanNote> = (0..24)
        .map(|index| PlanNote {
            start: offset + index * 200,
            length: 900,
            pitch: 40 + (index as u8 * 5) % 48,
            velocity: 0.8,
        })
        .collect();
    RenderPlan::new(
        [Instrument::Bell, Instrument::Pluck, Instrument::Pad]
            .map(|instrument| PlanTrack {
                instrument,
                gain: 0.5,
                pan: -0.2,
                notes: notes.clone(),
            })
            .into(),
    )
    .unwrap()
}

#[test]
fn processing_never_allocates_or_frees() {
    let config = EngineConfig {
        voices: 8,
        ..EngineConfig::new(48_000)
    };
    let (mut engine, mut processor) = Engine::new(config, busy_plan(0)).unwrap();
    engine.set_loop(Some(0..6_000)).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0_f32; 2 * 128];
    let mut events = 0;
    for step in 0..400 {
        match step {
            100 => engine.swap_plan(busy_plan(50)).unwrap(),
            200 => engine.seek(1_000).unwrap(),
            300 => engine.stop().unwrap(),
            350 => engine.play().unwrap(),
            _ => {}
        }
        events += heap_events_during(|| processor.process(&mut block));
    }
    assert_eq!(events, 0);
    assert!(processor.notes_started() > 72);
    assert_eq!(engine.collect_retired(), 1);
}

fn graph_plan(gain: f64) -> RenderPlan {
    let mut studio = Studio::new();
    let clip = constant_stereo(0.5, 0.25, 4_000);
    let asset = studio.float("clip.wav", &clip, 2, common::RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 4_000);
    studio.device(track, "purloom.gain", 1, true, &[("gain_db", gain)]);
    studio.device(
        track,
        "purloom.peq",
        1,
        true,
        &[("freq", 0.5), ("gain_db", 0.7)],
    );
    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, common::RATE).unwrap();
    let registry = ModuleRegistry::builtin();
    let compiled = compile(&studio.project, &store, &registry, common::RATE).unwrap();
    assert!(compiled.plan.buses()[0].graph.is_some());
    compiled.plan
}

#[test]
fn a_compiled_graph_bus_never_allocates_or_frees() {
    let config = EngineConfig::new(common::RATE);
    let (mut engine, mut processor) = Engine::new(config, graph_plan(0.6)).unwrap();
    engine.set_loop(Some(0..3_000)).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0_f32; 2 * 128];
    let mut events = 0;
    for step in 0..300 {
        match step {
            80 => engine.swap_plan(graph_plan(0.3)).unwrap(),
            140 => engine.seek(500).unwrap(),
            200 => engine.stop().unwrap(),
            240 => engine.play().unwrap(),
            _ => {}
        }
        events += heap_events_during(|| processor.process(&mut block));
    }
    assert_eq!(events, 0);
    assert!(block.iter().any(|sample| *sample != 0.0));
    assert_eq!(engine.collect_retired(), 1);
}

struct Shared {
    a: Arc<Pcm>,
    b: Arc<Pcm>,
    c: Arc<Pcm>,
    seen: Arc<AtomicUsize>,
    lowest: Arc<AtomicUsize>,
}

impl Shared {
    fn new() -> Self {
        let mut poisoned = common::noise(1_200, 3);
        poisoned[10] = f32::NAN;
        poisoned[20] = f32::INFINITY;
        poisoned[30] = f32::NEG_INFINITY;
        Self {
            a: common::stereo(&common::noise(3_000, 1), &common::noise(3_000, 2)),
            b: common::mono(&common::noise(2_500, 4)),
            c: common::mono(&poisoned),
            seen: Arc::new(AtomicUsize::new(0)),
            lowest: Arc::new(AtomicUsize::new(usize::MAX)),
        }
    }

    fn probe(&self) -> Box<dyn purloom_devices::StereoEffect> {
        Box::new(common::Probe::sharing(&self.a, &self.seen, &self.lowest))
    }

    fn first_plan(&self) -> RenderPlan {
        let buses = vec![
            common::bus_with(
                1,
                vec![
                    common::whole(&self.a, 0),
                    common::clip(&self.a, 1_000, 200, 1_500),
                ],
                vec![
                    Box::new(common::HardClip(0.4)),
                    Box::new(common::Feedback::new(0.5)),
                    self.probe(),
                ],
                bus_target(0.8, 0.3, true),
            ),
            common::bus_with(
                2,
                vec![common::whole(&self.b, 700)],
                vec![common::peq(common::RATE)],
                bus_target(1.0, -0.6, true),
            ),
            common::bus(
                3,
                vec![common::whole(&self.c, 0)],
                bus_target(0.5, 0.0, true),
            ),
        ];
        common::notes_plan()
            .with_buses(common::RATE, buses)
            .unwrap()
    }

    fn second_plan(&self) -> RenderPlan {
        let buses = vec![
            common::bus_with(
                1,
                vec![
                    common::whole(&self.a, 0),
                    common::clip(&self.a, 1_000, 200, 1_500),
                ],
                vec![
                    Box::new(common::HardClip(0.4)),
                    Box::new(common::Feedback::new(0.5)),
                    self.probe(),
                ],
                bus_target(0.8, 0.3, false),
            ),
            common::bus_with(
                2,
                vec![common::whole(&self.b, 700)],
                vec![common::peq(common::RATE)],
                bus_target(0.5, 0.9, true),
            ),
            common::bus(
                3,
                vec![common::whole(&self.c, 0)],
                bus_target(0.5, 0.0, true),
            ),
            common::bus_with(
                4,
                vec![common::clip(&self.b, 100, 0, 900)],
                vec![Box::new(common::HardClip(0.3))],
                bus_target(1.0, 0.0, true),
            ),
        ];
        common::notes_plan()
            .with_buses(common::RATE, buses)
            .unwrap()
    }
}

struct Report {
    events: usize,
    finite: bool,
    stats: ProcessStats,
}

struct AudioThread {
    request: mpsc::Sender<usize>,
    report: mpsc::Receiver<Report>,
    handle: thread::JoinHandle<Processor>,
}

impl AudioThread {
    fn start(mut processor: Processor, block_frames: usize) -> Self {
        let (request, requests) = mpsc::channel::<usize>();
        let (reports, report) = mpsc::channel::<Report>();
        let handle = thread::spawn(move || {
            let mut block = vec![0.0_f32; 2 * block_frames];
            while let Ok(blocks) = requests.recv() {
                let mut events = 0;
                let mut finite = true;
                for _ in 0..blocks {
                    events += heap_events_during(|| processor.process(&mut block));
                    finite &= block.iter().all(|sample| sample.is_finite());
                }
                let stats = processor.stats();
                reports
                    .send(Report {
                        events,
                        finite,
                        stats,
                    })
                    .unwrap();
            }
            processor
        });
        Self {
            request,
            report,
            handle,
        }
    }

    fn run(&self, blocks: usize) -> Report {
        self.request.send(blocks).unwrap();
        self.report.recv().unwrap()
    }

    fn finish(self) -> Processor {
        drop(self.request);
        self.handle.join().unwrap()
    }
}

fn measured_window(shared: &Shared, audio: &AudioThread, blocks: usize, label: &str) -> Report {
    shared.seen.store(0, Ordering::Relaxed);
    shared.lowest.store(usize::MAX, Ordering::Relaxed);
    let before = Arc::strong_count(&shared.a);
    let report = audio.run(blocks);
    let after = Arc::strong_count(&shared.a);
    assert_eq!(report.events, 0, "{label}: heap events on the audio thread");
    assert!(
        report.finite,
        "{label}: the output holds a non-finite sample"
    );
    assert_eq!(after, before, "{label}: the reference count moved");
    assert_eq!(
        shared.seen.load(Ordering::Relaxed),
        before,
        "{label}: highest count seen in the chain"
    );
    assert_eq!(
        shared.lowest.load(Ordering::Relaxed),
        before,
        "{label}: lowest count seen in the chain"
    );
    report
}

#[test]
fn a_busy_project_runs_on_the_audio_thread_without_heap_events_or_reference_count_changes() {
    let shared = Shared::new();
    let config = EngineConfig {
        voices: 8,
        ..EngineConfig::new(common::RATE)
    };
    let (mut engine, processor) = Engine::new(config, shared.first_plan()).unwrap();
    let audio = AudioThread::start(processor, 128);
    let mut blocks = 0;

    engine.set_loop(Some(500..2_600)).unwrap();
    engine.play().unwrap();
    measured_window(&shared, &audio, 50, "loop");
    blocks += 50;
    engine.seek(1_234).unwrap();
    measured_window(&shared, &audio, 20, "seek into the middle of two clips");
    blocks += 20;

    let before_second = Arc::strong_count(&shared.a);
    let second = shared.second_plan();
    assert_eq!(Arc::strong_count(&shared.a), before_second + 3);
    engine.swap_plan(second).unwrap();
    measured_window(&shared, &audio, 10, "swap with a mute toggle");
    blocks += 10;
    engine.stop().unwrap();
    measured_window(&shared, &audio, 5, "stopped");
    blocks += 5;
    engine.play().unwrap();
    measured_window(&shared, &audio, 10, "play again");
    blocks += 10;
    engine.set_loop(None).unwrap();
    let last = measured_window(&shared, &audio, 10, "loop off");
    blocks += 10;

    assert!(
        last.stats.sanitized > 0,
        "the injected NaN and infinities were not sanitised"
    );
    assert_eq!(last.stats.max_active, 2);
    assert!(last.stats.lookups > 0);
    assert!(
        last.stats.lookups <= 4 * 2 * blocks as u64,
        "{:?}",
        last.stats
    );

    let before = Arc::strong_count(&shared.a);
    let mut collected = 0;
    let events = heap_events_during(|| collected = engine.collect_retired());
    assert_eq!(collected, 1);
    assert!(
        events > 0,
        "freeing a plan must happen here, and it frees memory"
    );
    assert_eq!(Arc::strong_count(&shared.a), before - 3);

    let processor = audio.finish();
    assert!(processor.is_playing());
}

#[test]
fn a_retired_plan_is_freed_by_collect_retired_and_nowhere_else() {
    let shared = Shared::new();
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(common::RATE), shared.first_plan()).unwrap();
    engine.play().unwrap();
    let before_swap = Arc::strong_count(&shared.a);
    engine.swap_plan(shared.second_plan()).unwrap();
    let both_alive = Arc::strong_count(&shared.a);
    assert_eq!(both_alive, before_swap + 3);

    let mut block = vec![0.0_f32; 2 * 256];
    let events = heap_events_during(|| processor.process(&mut block));
    assert_eq!(events, 0);
    assert_eq!(Arc::strong_count(&shared.a), both_alive);
    assert_eq!(engine.plans_in_flight(), 1);

    let mut collected = 0;
    let freeing = heap_events_during(|| collected = engine.collect_retired());
    assert_eq!(collected, 1);
    assert!(freeing > 0);
    assert_eq!(Arc::strong_count(&shared.a), before_swap);
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn the_probe_in_the_chain_sees_the_exact_reference_count_of_a_clip_buffer() {
    let shared = Shared::new();
    let held = Arc::clone(&shared.a);
    let plan = shared.first_plan();
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(common::RATE), plan).unwrap();
    engine.play().unwrap();
    let expected = Arc::strong_count(&shared.a);
    assert_eq!(expected, 1 + 1 + 3);
    let mut block = vec![0.0_f32; 2 * 64];
    processor.process(&mut block);
    assert_eq!(shared.seen.load(Ordering::Relaxed), expected);
    assert_eq!(shared.lowest.load(Ordering::Relaxed), expected);
    drop(held);
    assert_eq!(Arc::strong_count(&shared.a), expected - 1);
}

#[test]
fn every_clip_buffer_stays_in_one_piece_across_many_swaps_and_collections() {
    let shared = Shared::new();
    let baseline = Arc::strong_count(&shared.a);
    let config = EngineConfig {
        plans_in_flight: 2,
        ..EngineConfig::new(common::RATE)
    };
    let (mut engine, mut processor) = Engine::new(config, shared.first_plan()).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0_f32; 2 * 128];
    for round in 0..20 {
        let plan = if round % 2 == 0 {
            shared.second_plan()
        } else {
            shared.first_plan()
        };
        engine.swap_plan(plan).unwrap();
        let events = heap_events_during(|| processor.process(&mut block));
        assert_eq!(events, 0, "round {round}");
        engine.collect_retired();
        assert_eq!(Arc::strong_count(&shared.a), baseline + 3, "round {round}");
    }
    assert!(processor.is_playing());
}

#[test]
fn a_streaming_render_makes_as_many_heap_calls_for_a_long_render_as_for_a_short_one() {
    let pcm = common::stereo(&common::noise(2_000, 1), &common::noise(2_000, 2));
    let build = || {
        let clips = (0..400)
            .map(|index| common::whole(&pcm, index * 1_000))
            .collect();
        common::plan(vec![common::bus(1, clips, [0.5, 0.5])])
    };
    let config = EngineConfig {
        voices: 1,
        ..EngineConfig::new(common::RATE)
    };
    let events = |frames: u64| {
        let plan = build();
        let mut blocks = 0_u64;
        let calls = heap_events_during(|| {
            purloom_engine::render_blocks(config, plan, 0, frames, 4_096, |_chunk| {
                blocks += 1;
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
        });
        (calls, blocks)
    };
    let (short_calls, short_blocks) = events(10_000);
    let (long_calls, long_blocks) = events(400_000);
    assert_eq!((short_blocks, long_blocks), (3, 98));
    assert_eq!(short_calls, long_calls);
}
