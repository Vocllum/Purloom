#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};

#[cfg(not(all(windows, target_env = "gnu")))]
mod counter {
    use std::cell::Cell;

    thread_local! {
        static EVENTS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub fn record_event() {
        let _ = EVENTS.try_with(|events| {
            if let Some(count) = events.get() {
                events.set(Some(count + 1));
            }
        });
    }

    pub fn heap_events(work: impl FnOnce()) -> usize {
        EVENTS.set(Some(0));
        work();
        EVENTS.replace(None).unwrap()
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

    pub fn heap_events(work: impl FnOnce()) -> usize {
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
        work();
        let raw = TABLE[guard.0].load(Ordering::Acquire);
        drop(guard);
        (raw & 0xffff_ffff) as usize
    }
}

struct Counting;

// SAFETY: all allocator calls are forwarded unchanged to System, with per-thread bookkeeping.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counter::record_event();
        // SAFETY: the caller's allocation contract matches System's contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        counter::record_event();
        // SAFETY: this pointer and layout came from the forwarded System allocation.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

pub fn heap_events(work: impl FnOnce()) -> usize {
    counter::heap_events(work)
}
