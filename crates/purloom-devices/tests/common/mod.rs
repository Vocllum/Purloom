#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static EVENTS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn record_event() {
    let _ = EVENTS.try_with(|events| {
        if let Some(count) = events.get() {
            events.set(Some(count + 1));
        }
    });
}

// SAFETY: all allocator calls are forwarded unchanged to System, with thread-local bookkeeping.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_event();
        // SAFETY: the caller's allocation contract matches System's contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        record_event();
        // SAFETY: this pointer and layout came from the forwarded System allocation.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

pub fn heap_events(work: impl FnOnce()) -> usize {
    EVENTS.set(Some(0));
    work();
    EVENTS.replace(None).unwrap()
}
