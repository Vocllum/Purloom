mod compile_common;
mod instrument_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use compile_common::Studio;
use instrument_common::{add_lane, compiled, hand_synth, lane_point, param, RATE};

struct CountingAllocator;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const LANES_PER_TRACK: usize = 5;

fn allocations_of_compile(tracks: usize, with_lanes: bool) -> usize {
    let mut studio = Studio::new();
    for _ in 0..tracks {
        let track = studio.track();
        let hand = hand_synth(&mut studio, track, 4.0, 0.0, true);
        if with_lanes {
            let targets = [
                param(hand.adsr, "attack"),
                param(hand.adsr, "decay"),
                param(hand.adsr, "sustain"),
                param(hand.adsr, "release"),
                param(hand.osc, "wave"),
            ];
            for target in targets {
                let points = vec![lane_point(0, 0.25, false), lane_point(960, 0.75, true)];
                add_lane(&mut studio, target, points);
            }
        }
    }
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let built = compiled(&studio, RATE);
    let after = ALLOCATIONS.load(Ordering::Relaxed);
    drop(built);
    after - before
}

fn allocations_per_lane(tracks: usize) -> f64 {
    let extra = allocations_of_compile(tracks, true) - allocations_of_compile(tracks, false);
    extra as f64 / (LANES_PER_TRACK * tracks) as f64
}

#[test]
fn compile_resolves_each_lane_once_however_many_tracks_there_are() {
    let (few, many) = (allocations_per_lane(8), allocations_per_lane(40));
    assert!(few > 1.0, "{few}");
    assert!(many < 1.5 * few, "{few} {many}");
}
