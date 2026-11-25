mod common;
mod host_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::thread;

use purloom_audio_io::Pcm;
use purloom_engine::{
    host_pair, DeviceFormat, HostControl, ManualClock, PreviewPhase, Pump, PumpConfig, RenderPlan,
    PREVIEW_IN_FLIGHT,
};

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

fn rig() -> (HostControl, Pump) {
    let clock = Arc::new(ManualClock::new(0));
    host_pair(
        common::config(),
        PumpConfig::new(DeviceFormat::F32, 2),
        RenderPlan::empty(),
        clock,
    )
    .unwrap()
}

fn level(value: f32, frames: usize) -> Arc<Pcm> {
    common::mono(&vec![value; frames])
}

struct Callbacks {
    buffer: Vec<f32>,
}

impl Callbacks {
    fn new() -> Self {
        Self {
            buffer: vec![0.0; 2 * 1_000],
        }
    }

    fn render(&mut self, pump: &mut Pump) -> usize {
        heap_events_during(|| pump.render(&mut self.buffer))
    }
}

#[test]
fn start_replace_stop_and_end_of_file_allocate_and_free_nothing_on_the_audio_thread() {
    let (mut control, mut pump) = rig();
    let mut callbacks = Callbacks::new();
    assert_eq!(callbacks.render(&mut pump), 0, "idle");

    control.preview_start(1, level(0.5, 20_000)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0, "start");
    assert_eq!(callbacks.render(&mut pump), 0, "steady");

    control.preview_start(2, level(0.25, 20_000)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0, "replacement ramp");
    assert_eq!(callbacks.render(&mut pump), 0, "replacement start");

    control.preview_stop(3);
    assert_eq!(callbacks.render(&mut pump), 0, "stop ramp");
    assert_eq!(callbacks.render(&mut pump), 0, "stopped");

    control.preview_start(4, level(0.5, 1_500)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0, "short start");
    assert_eq!(callbacks.render(&mut pump), 0, "end of file");
    assert_eq!(control.preview_phase(4), PreviewPhase::Ended);
    assert_eq!(callbacks.render(&mut pump), 0, "after the end");
}

#[test]
fn a_full_queue_overtaken_by_stop_is_handed_back_without_a_free_on_the_audio_thread() {
    let (mut control, mut pump) = rig();
    let mut callbacks = Callbacks::new();
    for request in 1..=PREVIEW_IN_FLIGHT as u64 {
        control.preview_start(request, level(0.5, 4_000)).unwrap();
    }
    control.preview_stop(PREVIEW_IN_FLIGHT as u64 + 1);
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(control.previews_in_flight(), PREVIEW_IN_FLIGHT);
}

#[test]
fn the_control_thread_frees_the_audio_once_the_audio_thread_has_handed_it_back() {
    let (mut control, mut pump) = rig();
    let mut callbacks = Callbacks::new();
    control.preview_start(1, level(0.5, 1_200)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    let freed = heap_events_during(|| {
        control.poll();
    });
    assert!(freed >= 1, "{freed}");
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn closing_the_audio_side_with_a_voice_playing_does_not_free_the_audio() {
    let (mut control, mut pump) = rig();
    let pcm = level(0.5, 48_000);
    let weak = Arc::downgrade(&pcm);
    control.preview_start(1, pcm).unwrap();
    let mut callbacks = Callbacks::new();
    callbacks.render(&mut pump);
    thread::spawn(move || drop(pump)).join().unwrap();
    assert!(weak.upgrade().is_some(), "the control side still holds it");
    drop(control);
    assert!(weak.upgrade().is_none());
}
