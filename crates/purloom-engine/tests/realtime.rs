use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use purloom_engine::{Engine, EngineConfig, Instrument, PlanNote, PlanTrack, RenderPlan};

struct CountingAllocator;

thread_local! {
    static HEAP_EVENTS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HEAP_EVENTS.with(|events| events.set(events.get() + 1));
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HEAP_EVENTS.with(|events| events.set(events.get() + 1));
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn heap_events_during(work: impl FnOnce()) -> usize {
    let before = HEAP_EVENTS.with(Cell::get);
    work();
    HEAP_EVENTS.with(Cell::get) - before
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
