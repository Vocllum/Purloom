mod graph_common;
mod graph_voices_common;

use std::alloc::{GlobalAlloc, Layout, System};

use graph_common::SplitMix64;
use graph_voices_common::{
    all_notes_off, all_sound_off, event, flat, host, instrument, link, node, notes, off, on, out,
    pedal, poly, trigger, wire, with, Host,
};
use purloom_devices::{Event, EventKind as K};
use purloom_engine::FlatGraph;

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

fn busy_graph() -> FlatGraph {
    let vca = with(with(node(3, "vt.vca"), "rel", 0.998), "tail", 3_000.0 / 1e6);
    flat(
        vec![
            poly(1, 8),
            node(2, "vt.sine"),
            vca,
            with(node(4, "vt.csrc"), "v", 0.125),
            node(5, "vt.sum"),
            node(6, "vt.glob"),
            node(7, "vt.trig"),
            node(8, "vt.relay"),
            node(9, "vt.vrelay"),
            node(10, "vt.vrelay"),
        ],
        vec![
            notes(1, 8, "ev"),
            link(2, (8, "out"), (1, "ev")),
            link(3, (1, "pitch"), (2, "pitch")),
            link(4, (2, "out"), (3, "in")),
            link(5, (1, "gate"), (3, "gate")),
            wire(6, (Some(4), "out"), (Some(3), "amp"), -0.25),
            link(7, (3, "out"), (5, "in")),
            link(8, (5, "out"), (6, "in")),
            out(9, 6),
            link(10, (7, "out"), (1, "ev")),
            notes(11, 9, "ev"),
            link(12, (1, "pitch"), (9, "c")),
            link(13, (9, "out"), (10, "ev")),
            link(14, (1, "vel"), (10, "c")),
        ],
    )
}

fn storm(seed: u64) -> Vec<Event> {
    let mut rng = SplitMix64(seed);
    let mut events: Vec<Event> = (0..1_000)
        .map(|i| on(100 + i / 40, 1 + i as u64, 30 + (i % 60) as u8))
        .collect();
    for id in 1..=300u64 {
        events.push(off(2_000 + rng.below(30_000) as i64, id));
        events.push(on(
            2_000 + rng.below(60_000) as i64,
            2_000 + id,
            40 + rng.below(40) as u8,
        ));
    }
    for (frame, down) in [(500, true), (9_000, false), (20_000, true), (40_000, false)] {
        events.push(pedal(frame, down));
    }
    events.extend([trigger(700), all_notes_off(50_000), all_sound_off(70_000)]);
    events.sort_by_key(|e| e.frame);
    events
}

fn blocks(
    host: &mut Host,
    events: &[Event],
    sizes: &mut SplitMix64,
    until: i64,
    buffers: &mut [Vec<f32>; 2],
) {
    while host.frame < until {
        let size = (1 + sizes.below(700) as usize).min((until - host.frame) as usize);
        let from = events.partition_point(|e| e.frame < host.frame);
        let to = events.partition_point(|e| e.frame < host.frame + size as i64);
        let [left, right] = buffers;
        host.block(&mut left[..size], &mut right[..size], &events[from..to]);
    }
}

#[test]
fn polyphonic_run_adopt_release_and_restart_never_touch_the_heap() {
    let rate = 48_000;
    let (mut first, mut second) = (host(&busy_graph(), rate), host(&busy_graph(), rate));
    let events = storm(3);
    let mut buffers = [vec![0.0f32; 700], vec![0.0f32; 700]];
    let mut sizes = SplitMix64(99);
    let heap = heap_events_during(|| {
        blocks(&mut first, &events, &mut sizes, 40_000, &mut buffers);
        second.plan.adopt(&mut first.plan);
        (second.frame, second.timeline, second.restart) = (first.frame, first.timeline, false);
        blocks(&mut second, &events, &mut sizes, 60_000, &mut buffers);
        second.plan.release_all();
        blocks(&mut second, &events, &mut sizes, 62_000, &mut buffers);
        second.seek(1_000);
        blocks(&mut second, &events, &mut sizes, 30_000, &mut buffers);
        second.seek(0);
        blocks(&mut second, &events, &mut sizes, 80_000, &mut buffers);
    });
    assert_eq!(heap, 0);
    let stats = second.plan.stats();
    assert!(
        stats.steals > 100 && stats.dropped_events > 500 && stats.max_active_voices == 8,
        "{stats:?}"
    );
    assert!(buffers[0].iter().all(|x| x.is_finite()));
}

#[test]
fn hostile_events_and_positions_never_panic_and_the_output_stays_finite() {
    let kinds = [
        K::NoteOn,
        K::NoteOff,
        K::Sustain,
        K::AllNotesOff,
        K::AllSoundOff,
        K::Trigger,
    ];
    let frames = [i64::MIN, -1, 0, 7, 40, 5_000, i64::MAX];
    let values = [f32::NAN, f32::INFINITY, -1.0, 0.0, 0.5, 1.0];
    let mut rng = SplitMix64(0x0BAD_5EED);
    let mut host = host(&busy_graph(), 48_000);
    let (mut left, mut right) = ([0.0f32; 96], [0.0f32; 96]);
    for round in 0..300usize {
        let events: Vec<Event> = (0..rng.below(40))
            .map(|_| {
                let kind = kinds[rng.below(6) as usize];
                let frame = frames[rng.below(7) as usize];
                event(
                    kind,
                    frame,
                    rng.below(6),
                    rng.next() as u8,
                    values[rng.below(6) as usize],
                )
            })
            .collect();
        if round % 50 == 0 {
            host.seek([-(1 << 62), 0, 1 << 62, 12_345, 0, -7][round / 50]);
        }
        host.block(&mut left, &mut right, &events);
        assert!(left.iter().chain(&right).all(|x| x.is_finite()));
    }
}

#[test]
fn a_non_finite_voice_output_is_zeroed_and_resets_only_its_own_instance() {
    let graph = flat(
        vec![poly(1, 3), node(2, "vt.poison")],
        vec![notes(1, 1, "ev"), link(2, (1, "vel"), (2, "p")), out(3, 2)],
    );
    let mut host = host(&graph, 48_000);
    let loud = event(K::NoteOn, 10, 2, 61, 0.95);
    let (mut left, mut right) = ([0.0f32; 64], [0.0f32; 64]);
    host.block(&mut left, &mut right, &[on(0, 1, 60), loud]);
    assert!(left.iter().all(|x| *x == 0.25));
    let stats = host.plan.stats();
    assert_eq!((stats.sanitized, stats.resets), (54, 2));
}

#[test]
fn a_note_off_taking_the_spare_slot_of_a_full_voice_queue_never_touches_the_heap() {
    let mut host = host(&instrument(poly(1, 1), 0.9, 100_000.0), 48_000);
    let mut events = vec![on(0, 1, 60)];
    events.extend((0..10).map(|_| trigger(100)));
    events.push(off(100, 1));
    let (mut left, mut right) = ([0.0f32; 256], [0.0f32; 256]);
    let heap = heap_events_during(|| host.block(&mut left, &mut right, &events));
    assert_eq!(heap, 0);
    assert_eq!(host.plan.stats().dropped_events, 2);
    assert!(left[99] != 0.0 && left[200] == 0.0);
}

fn relayed_graph(wired: bool) -> FlatGraph {
    let mut graph = instrument(poly(1, 2), 0.9, 0.0);
    graph.nodes.push(node(501, "vt.relay"));
    graph.wires.retain(|w| w.id != 10);
    if wired {
        graph.wires.push(notes(16, 501, "ev"));
    }
    graph.wires.push(link(17, (501, "out"), (1, "ev")));
    graph
}

#[test]
fn adopting_events_queued_at_a_port_the_new_plan_leaves_unwired_never_touches_the_heap() {
    let mut kept = host(&relayed_graph(true), 48_000);
    let (mut left, mut right) = ([0.0f32; 50], [0.0f32; 50]);
    kept.block(&mut left, &mut right, &[on(40, 1, 60)]);
    let mut next = host(&relayed_graph(false), 48_000);
    let heap = heap_events_during(|| next.plan.adopt(&mut kept.plan));
    assert_eq!(heap, 0);
}
