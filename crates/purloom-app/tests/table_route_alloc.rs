mod playback_sim;
mod route_support;
mod table_support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use playback_sim::MS;
use purloom_app::PlaybackPort;
use purloom_core::{Command, Target, TrackMix};
use table_support::{note, point, Bench, Tally};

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

fn heap_events_during(bench: &Bench) -> usize {
    let before = HEAP_EVENTS.with(Cell::get);
    let out = bench.pb.sim.render(512);
    let events = HEAP_EVENTS.with(Cell::get) - before;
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
