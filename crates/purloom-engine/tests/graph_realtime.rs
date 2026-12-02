mod graph_common;

use std::alloc::{GlobalAlloc, Layout, System};

use graph_common::{
    bits, build, build_live, fixed, flat, node, noise, note_off, note_on, registry, wire, Host,
    SplitMix64, RATE, ROOT,
};
use purloom_devices::{Event, EventKind};
use purloom_engine::{
    BeatMap, FlatGraph, GraphPlan, LaneTable, PlanPoint, RunAt, ROOT_AUDIO_IN, ROOT_AUDIO_OUT,
    ROOT_NOTES,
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

fn busy_graph() -> FlatGraph {
    let ev = |id, from| wire(id, (ROOT, ROOT_NOTES), (Some(from), "ev"), 1.0);
    let out = |id, from| wire(id, (Some(from), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0);
    let steady = bits(0.1);
    flat(
        vec![
            node(1, "test.onepole"),
            graph_common::with(node(2, "test.gain"), "g", 0.25),
            node(3, "test.beat"),
            node(4, "test.gate"),
            node(5, "test.evcount"),
            node(6, "test.cprobe"),
            node(7, "test.relay"),
            node(8, "test.gate"),
            node(steady, "test.const"),
            node(9, "test.cprobe"),
            node(10, "test.pprobe"),
            node(11, "test.poison"),
        ],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(3), "out"), (Some(2), "g"), 0.5),
            out(4, 2),
            ev(5, 4),
            out(6, 4),
            ev(7, 5),
            wire(8, (Some(5), "count"), (Some(6), "c"), 1.0),
            out(9, 6),
            ev(10, 7),
            wire(11, (Some(7), "out"), (Some(8), "ev"), 1.0),
            out(12, 8),
            wire(13, (Some(steady), "out"), (Some(9), "c"), 1.0),
            out(14, 9),
            wire(15, (Some(3), "out"), (Some(10), "p"), 1.0),
            out(16, 10),
            wire(17, (ROOT, ROOT_AUDIO_IN), (Some(11), "in"), 1.0),
            out(18, 11),
        ],
    )
}

fn lane(seed: u64) -> Box<LaneTable> {
    let mut rng = SplitMix64(seed);
    let points = (0..8).map(|i| PlanPoint {
        frame: i * 40_000,
        value: rng.signal().abs(),
        hold: i % 2 == 0,
        curve: if i % 2 == 0 {
            purloom_engine::PlanCurve::Hold
        } else {
            purloom_engine::PlanCurve::Linear
        },
    });
    Box::new(LaneTable {
        points: points.collect(),
    })
}

#[test]
fn run_adopt_and_the_commands_allocate_and_free_nothing_over_ten_thousand_blocks() {
    let graph = busy_graph();
    let (mut host, live) = build_live(&graph, RATE);
    let mut next = GraphPlan::build(&graph, &registry(), RATE).plan;
    let slot = live.map.slot(2, "g").unwrap();
    let mut lanes: Vec<Box<LaneTable>> = (0..8).map(lane).collect();
    let mut retired = Vec::with_capacity(16);
    let mut rng = SplitMix64(11);
    let mut events: Vec<Event> = Vec::new();
    let mut frame = 0;
    for index in 0..5000 {
        frame += 1 + rng.below(400) as i64;
        let key = 40 + rng.below(40) as u8;
        events.push(if index % 2 == 0 {
            note_on(frame, key, 0.5)
        } else {
            note_off(frame, key)
        });
    }
    let mut input = noise(12, 512);
    input[3] = [7.0, 7.0];
    let (mut left, mut right) = (vec![0.0f32; 512], vec![0.0f32; 512]);
    let sizes = [1usize, 7, 32, 64, 512, 100, 31, 33];
    let heap = heap_events_during(|| {
        for block in 0..10_000usize {
            if block % 997 == 996 {
                host.seek((block as i64 * 61) % 50_000);
            }
            if block % 1213 == 0 {
                host.plan.release_all();
            }
            if block % 811 == 0 {
                live.bank.set(slot, (block % 7) as f32 / 7.0);
            }
            if block % 1531 == 0 {
                retired.push(host.plan.set_lane(slot, lanes.pop()));
            }
            if block % 3001 == 3000 {
                next.adopt(&mut host.plan);
                std::mem::swap(&mut host.plan, &mut next);
            }
            let size = sizes[block % sizes.len()];
            for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).take(size).enumerate() {
                (*l, *r) = (input[i][0], input[i][1]);
            }
            let first = events.partition_point(|e| e.frame < host.frame);
            let last = events.partition_point(|e| e.frame < host.frame + size as i64);
            host.block(&mut left[..size], &mut right[..size], &events[first..last]);
        }
        let _ = (host.plan.stats(), host.plan.tail_frames());
    });
    assert_eq!(heap, 0);
    let stats = host.plan.stats();
    assert!(
        stats.module_calls > 10_000 && retired.len() >= 6,
        "{stats:?}"
    );
    assert!(stats.sanitized > 1000 && stats.resets > 1000, "{stats:?}");
    assert!(left.iter().chain(&right).all(|x| x.is_finite()));
}

#[test]
fn non_finite_output_is_zeroed_counted_and_resets_the_module() {
    let graph = flat(
        vec![node(1, "test.poison")],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let mut input = vec![[1.0; 2]; 96];
    input[5] = [7.0, 7.0];
    input[6] = [8.0, 8.0];
    input[40] = [7.0, 7.0];
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&input, &[], &[512]);
    for (n, sample) in out.iter().enumerate() {
        let poisoned = [5, 6, 40].contains(&n);
        assert_eq!(*sample, if poisoned { [0.0; 2] } else { [1.0; 2] }, "{n}");
    }
    let stats = host.plan.stats();
    assert_eq!((stats.sanitized, stats.resets), (3, 2));
}

#[test]
fn a_reset_heals_a_recursive_module_that_took_a_nan_into_its_state() {
    let graph = flat(
        vec![node(1, "test.decay")],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let mut input = vec![[0.5; 2]; 96];
    input[10] = [f32::NAN, f32::NAN];
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&input, &[], &[96]);
    let mut state = 0.0f32;
    for (n, sample) in out.iter().enumerate().skip(32) {
        state = state * 0.5 + 0.5;
        assert_eq!(sample[0], state, "{n}");
    }
    assert!(out[10..32].iter().all(|s| *s == [0.0; 2]));
    assert_eq!(host.plan.stats().sanitized, 22);
}

#[test]
fn the_sink_zeroes_a_non_finite_input_and_flushes_denormals_without_counting_them() {
    let graph = flat(
        vec![],
        vec![wire(1, (ROOT, ROOT_AUDIO_IN), (ROOT, ROOT_AUDIO_OUT), 1.0)],
    );
    let mut input = vec![[0.25; 2]; 8];
    input[1] = [f32::NAN, f32::INFINITY];
    input[2] = [1.0e-40, -1.0e-38];
    input[3] = [f32::NEG_INFINITY, 1.0e-30];
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&input, &[], &[8]);
    assert_eq!(out[1], [0.0; 2]);
    assert_eq!(out[2], [0.0; 2]);
    assert_eq!(out[3], [0.0, 1.0e-30]);
    assert_eq!(out[4], [0.25; 2]);
    assert_eq!(host.plan.stats().sanitized, 3);
}

#[test]
fn ten_seconds_of_silence_after_an_impulse_stay_free_of_denormals() {
    let graph = flat(
        vec![node(1, "test.decay")],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let frames = 10 * RATE as usize;
    let mut input = vec![[0.0f32; 2]; frames];
    input[0] = [1.0, 1.0];
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&input, &[], &fixed(4800, frames));
    assert!(out
        .iter()
        .flatten()
        .all(|x| *x == 0.0 || x.abs() >= 1.0e-30));
    assert_eq!(out[10], [0.5f32.powi(10); 2]);
    assert!(out[200..].iter().all(|s| *s == [0.0; 2]));
    assert_eq!(host.plan.stats().sanitized, 0);
}

#[test]
fn the_number_of_module_calls_is_bounded_by_periods_plus_event_frames() {
    let graph = flat(
        vec![node(1, "test.gate"), node(2, "test.counter")],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let events: Vec<Event> = (0..20).map(|i| note_on(100 + i * 977, 60, 0.5)).collect();
    let frames = RATE as usize;
    let mut host = build(&graph, &registry(), RATE);
    host.render(&vec![[0.0; 2]; frames], &events, &fixed(333, frames));
    let (periods, blocks) = (frames.div_ceil(32) as u64, frames.div_ceil(333) as u64);
    let calls = host.plan.stats().module_calls;
    assert!(calls >= 2 * periods);
    assert!(calls <= 2 * periods + 20 + blocks, "{calls}");
}

#[test]
fn a_flood_of_events_beyond_the_queue_is_dropped_and_counted() {
    let graph = flat(
        vec![node(1, "test.gate")],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let flood: Vec<Event> = (0..2000).map(|_| note_on(0, 60, 0.5)).collect();
    let mut host = build(&graph, &registry(), RATE);
    let out = host.render(&vec![[0.0; 2]; 64], &flood, &[64]);
    assert_eq!(host.plan.stats().dropped_events, 2000 - 512);
    assert!(out.iter().all(|s| *s == [0.5; 2]));
}

#[test]
fn hostile_run_arguments_never_panic() {
    let graph = busy_graph();
    let mut plan = GraphPlan::build(&graph, &registry(), RATE).plan;
    let maps = [
        BeatMap::new(vec![]),
        BeatMap::new(vec![purloom_engine::BeatSegment {
            frame: i64::MIN,
            beats: f64::NAN,
            per_frame: f64::INFINITY,
        }]),
    ];
    let mut rng = SplitMix64(31);
    let extremes = [
        i64::MIN,
        i64::MIN + 1,
        -1,
        0,
        1,
        31,
        32,
        1 << 40,
        i64::MAX - 1,
        i64::MAX,
    ];
    let kinds = [
        EventKind::NoteOn,
        EventKind::NoteOff,
        EventKind::Sustain,
        EventKind::AllNotesOff,
        EventKind::AllSoundOff,
        EventKind::Trigger,
    ];
    for round in 0..300 {
        let pick = |rng: &mut SplitMix64| extremes[rng.below(10) as usize];
        let events: Vec<Event> = (0..rng.below(40))
            .map(|_| Event {
                frame: pick(&mut rng),
                kind: kinds[rng.below(6) as usize],
                note: rng.next(),
                key: rng.below(256) as u8,
                value: rng.signal() * 1e30,
            })
            .collect();
        let (left_len, right_len) = (rng.below(130) as usize, rng.below(130) as usize);
        let (mut left, mut right) = (noise(round, left_len), noise(round + 1, right_len));
        let (mut l, mut r): (Vec<f32>, Vec<f32>) = (
            left.drain(..).map(|s| s[0]).collect(),
            right.drain(..).map(|s| s[1]).collect(),
        );
        let at = RunAt {
            frame: pick(&mut rng),
            timeline: pick(&mut rng),
            playing: rng.below(2) == 0,
            restart: rng.below(3) == 0,
            anchor_end: pick(&mut rng),
            beats: &maps[rng.below(2) as usize],
        };
        plan.run(at, &events, &mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()), "round {round}");
        plan.release_all();
        let _ = (plan.stats(), plan.tail_frames());
    }
}

#[test]
fn a_non_finite_control_output_is_zeroed_counted_and_resets_the_module() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let source = bits(bad);
        let graph = flat(
            vec![node(source, "test.cconst"), node(2, "test.cprobe")],
            vec![
                wire(1, (Some(source), "out"), (Some(2), "c"), 1.0),
                wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            ],
        );
        let mut host = build(&graph, &registry(), RATE);
        let out = host.render(&vec![[0.0; 2]; 64], &[], &[64]);
        assert!(out.iter().all(|s| *s == [0.0; 2]), "{bad}");
        let stats = host.plan.stats();
        assert_eq!((stats.sanitized, stats.resets), (2, 2), "{bad}");
    }
}

#[test]
fn events_an_output_buffer_refuses_are_counted_as_dropped_whatever_swaps_or_clears_it() {
    let graph = flat(
        vec![node(1, "test.burst"), node(2, "test.gate")],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "ev"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let silent = vec![[0.0; 2]; 96];
    let dropped = |at: usize, act: &dyn Fn(&mut Host)| {
        let mut host = build(&graph, &registry(), RATE);
        host.render(&silent[..at], &[], &[at]);
        act(&mut host);
        host.render(&silent[at..], &[], &[silent.len() - at]);
        host.plan.stats().dropped_events
    };
    let swap = |host: &mut Host| {
        let mut next = GraphPlan::build(&graph, &registry(), RATE).plan;
        next.adopt(&mut host.plan);
        host.plan = next;
    };
    let wanted = 2 * (600 - 512);
    assert_eq!(dropped(silent.len(), &|_| {}), wanted);
    for at in [1, 32, 48, 64] {
        assert_eq!(dropped(at, &swap), wanted, "swap at {at}");
        let release = |host: &mut Host| host.plan.release_all();
        assert_eq!(dropped(at, &release), wanted, "release_all at {at}");
    }
    for at in [32, 64] {
        assert_eq!(
            dropped(at, &|host| host.seek(host.frame)),
            wanted,
            "restart at {at}"
        );
    }
}
