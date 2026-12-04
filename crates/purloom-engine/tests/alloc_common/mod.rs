//! The counting allocator behind the real-time tests of the engine.
//!
//! A test file that declares `mod alloc_common;` installs the allocator for its whole binary.
//! Every thread has its own count, so `heap_events()` read on the thread under test sees only what
//! that thread allocated or freed. The test thread, a simulated driver thread and the threads of
//! other tests that run in parallel never add to each other's count.
//!
//! The two tests at the end stay in the module on purpose. Every binary that installs the
//! allocator runs them, so a binary whose guard stopped counting, or counted other threads, fails.
#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};

/// Heap events (calls of `alloc` and `dealloc`) the calling thread has made so far.
pub fn heap_events() -> usize {
    counter::events()
}

/// Heap events the calling thread makes while it runs `work`.
pub fn heap_events_during(work: impl FnOnce()) -> usize {
    let before = heap_events();
    work();
    heap_events() - before
}

/// Counting must not allocate: every path below touches only atomics or const thread-local cells.
#[cfg(not(windows))]
mod counter {
    use std::cell::Cell;

    thread_local! {
        // A const-initialised cell without a destructor needs no lazy setup, so reaching it
        // from inside the allocator never allocates. The dsp, devices, core and app tests count
        // the same way outside Windows.
        static EVENTS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record() {
        let _ = EVENTS.try_with(|events| events.set(events.get().wrapping_add(1)));
    }

    pub(super) fn events() -> usize {
        EVENTS.try_with(Cell::get).unwrap_or(0)
    }
}

/// On Windows the slot of a thread is found by its Win32 thread id, as it was before the guard
/// became shared: `std::thread_local!` allocates on first use on x86_64-pc-windows-gnu, which
/// would recurse into the allocator.
#[cfg(windows)]
mod counter {
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    #[inline]
    fn current_tid() -> u32 {
        // SAFETY: Win32 GetCurrentThreadId reads the TEB directly with zero allocations or TLS init.
        unsafe { GetCurrentThreadId() }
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
    pub(super) fn record() {
        if let Some(slot) = thread_slot() {
            slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[inline]
    pub(super) fn events() -> usize {
        thread_slot().map_or(0, |slot| slot.load(std::sync::atomic::Ordering::Relaxed))
    }
}

struct CountingAllocator;

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counter::record();
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        counter::record();
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn the_allocation_guard_counts_what_the_measured_thread_allocates() {
    let measured = std::thread::spawn(|| {
        heap_events_during(|| drop(std::hint::black_box(Box::new([0_u8; 64]))))
    });
    let events = measured.join().unwrap();
    assert!(
        events >= 1,
        "the guard did not see an allocation made on the measured thread"
    );
}

#[test]
fn the_allocation_guard_does_not_count_what_another_thread_allocates() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let flags = Arc::new((AtomicBool::new(false), AtomicBool::new(false)));
    let measured = std::thread::spawn({
        let flags = Arc::clone(&flags);
        move || {
            let before = heap_events();
            flags.0.store(true, Ordering::Release);
            while !flags.1.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            heap_events() - before
        }
    });
    while !flags.0.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    let control = heap_events_during(|| {
        for _ in 0..1_000 {
            drop(std::hint::black_box(vec![0_u8; 256]));
        }
    });
    flags.1.store(true, Ordering::Release);
    assert!(
        control >= 1_000,
        "the control thread's own allocations were not counted: {control}"
    );
    assert_eq!(
        measured.join().unwrap(),
        0,
        "the measured thread was charged for what the control thread allocated"
    );
}
