use crate::playback_sim;
use crate::route_support;
use crate::table_support;

use std::alloc::{GlobalAlloc, Layout, System};

use playback_sim::MS;
use purloom_app::PlaybackPort;
use purloom_core::{Command, Target, TrackMix};
use table_support::{note, point, Bench, Tally};

#[cfg(not(all(windows, target_env = "gnu")))]
mod counter {
    use std::cell::Cell;

    thread_local! {
        static HEAP_EVENTS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub fn record_event() {
        let _ = HEAP_EVENTS.try_with(|events| {
            if let Some(count) = events.get() {
                events.set(Some(count + 1));
            }
        });
    }

    pub fn heap_events<R>(work: impl FnOnce() -> R) -> (usize, R) {
        HEAP_EVENTS.set(Some(0));
        let result = work();
        let events = HEAP_EVENTS.replace(None).unwrap_or(0);
        (events, result)
    }
}

#[cfg(all(windows, target_env = "gnu"))]
mod counter {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    const SLOTS: usize = 256;
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    #[allow(clippy::declare_interior_mutable_const)]
    const ZERO_SLOT: AtomicU64 = AtomicU64::new(0);
    static TABLE: [AtomicU64; SLOTS] = [ZERO_SLOT; SLOTS];

    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    fn current_tid() -> u64 {
        // SAFETY: kernel32 GetCurrentThreadId reads the current thread ID from the TEB without allocating.
        u64::from(unsafe { GetCurrentThreadId() })
    }

    pub fn record_event() {
        if ACTIVE.load(Ordering::Acquire) == 0 {
            return;
        }
        let tid = current_tid();
        for slot in &TABLE {
            let val = slot.load(Ordering::Relaxed);
            if (val >> 32) == tid {
                slot.fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
    }

    struct SlotGuard(usize);

    impl Drop for SlotGuard {
        fn drop(&mut self) {
            TABLE[self.0].store(0, Ordering::Release);
            ACTIVE.fetch_sub(1, Ordering::AcqRel);
        }
    }

    pub fn heap_events<R>(work: impl FnOnce() -> R) -> (usize, R) {
        let tid = current_tid();
        let start = (tid as usize) % SLOTS;
        let mut claimed = None;
        for offset in 0..SLOTS {
            let idx = (start + offset) % SLOTS;
            if TABLE[idx]
                .compare_exchange(0, tid << 32, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                claimed = Some(idx);
                break;
            }
        }
        let idx = claimed.expect("heap_events concurrent thread slot table exhausted");
        ACTIVE.fetch_add(1, Ordering::AcqRel);
        let guard = SlotGuard(idx);
        let result = work();
        let raw = TABLE[guard.0].load(Ordering::Acquire);
        drop(guard);
        ((raw & 0xffff_ffff) as usize, result)
    }
}

struct CountingAllocator;

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counter::record_event();
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        counter::record_event();
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn heap_events_during(bench: &Bench) -> usize {
    let (events, out) = counter::heap_events(|| bench.pb.sim.render(512));
    drop(out);
    events
}

fn queued(bench: &mut Bench, before: Tally) {
    bench.pb.advance(60 * MS);
    for _ in 0..2_000_000 {
        bench.pb.live.poll();
        let got = bench.tally().since(before);
        if got.events + got.lanes > 0 {
            return;
        }
        std::thread::yield_now();
    }
    panic!("no table swap was sent");
}

#[test]
fn the_audio_thread_allocates_and_frees_nothing_when_it_applies_a_table_swap() {
    let mut bench = Bench::new("alloc", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let harness = heap_events_during(&bench);
    assert_eq!(harness, 1);
    let target = bench.param("cutoff");
    let lane = bench.add_lane(target, &[point(0, 0.3), point(960, 0.8)]);
    let edits = [
        Command::EditLane {
            id: lane,
            remove: 1..2,
            insert: vec![point(960, 0.5)],
        },
        Command::RemoveLane { id: lane },
        Command::AddNotes {
            clip: bench.clip,
            notes: vec![note(960, 240, 64)],
        },
    ];
    for edit in std::iter::once(None).chain(edits.into_iter().map(Some)) {
        if let Some(edit) = edit {
            bench.edit(edit);
        }
        let before = bench.tally();
        queued(&mut bench, before);
        let got = bench.tally().since(before);
        assert_eq!((got.events + got.lanes, got.swaps), (1, 0));
        assert_eq!(heap_events_during(&bench), harness);
        bench.pb.live.poll();
    }
    assert_eq!(bench.tally().swaps, 0);
}

#[test]
fn applying_manual_gain_with_pan_automation_adds_no_audio_thread_heap_calls() {
    let mut bench = Bench::new("alloc-bus-mix", 48_000, &[note(0, 480, 60)]);
    let track = bench.track;
    bench.add_lane(Target::Pan(track), &[point(0, 0.3), point(960, 0.8)]);
    bench.settle();
    bench.play();
    bench.render(2_048);
    let before = bench.pb.live.stats();
    let harness = heap_events_during(&bench);
    let mix = TrackMix {
        gain: 0.5,
        ..bench.scene.project.tracks()[0].mix
    };
    bench.edit(Command::SetTrackMix { id: track, mix });
    let after = bench.pb.live.stats();
    assert_eq!(after.bus_targets, before.bus_targets + 1);
    assert_eq!(after.requests, before.requests);
    assert_eq!(harness, 1);
    assert_eq!(heap_events_during(&bench), harness);
}
