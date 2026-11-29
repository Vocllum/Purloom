use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use purloom_devices::{Curve, Modulation, Normalized, Param, ParameterSpec};

#[cfg(not(all(windows, target_env = "gnu")))]
mod counter {
    use std::cell::Cell;

    thread_local! {
        static EVENTS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    }

    pub fn record_alloc() {
        let _ = EVENTS.try_with(|events| {
            if let Some((allocations, frees)) = events.get() {
                events.set(Some((allocations + 1, frees)));
            }
        });
    }

    pub fn record_free() {
        let _ = EVENTS.try_with(|events| {
            if let Some((allocations, frees)) = events.get() {
                events.set(Some((allocations, frees + 1)));
            }
        });
    }

    pub fn measure<R>(work: impl FnOnce() -> R) -> ((usize, usize), R) {
        EVENTS.with(|events| events.set(Some((0, 0))));
        let result = work();
        let counts = EVENTS.with(|events| events.take().unwrap());
        (counts, result)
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
    #[allow(clippy::declare_interior_mutable_const)]
    const ZERO_COUNT: AtomicUsize = AtomicUsize::new(0);
    static ALLOCS: [AtomicUsize; SLOTS] = [ZERO_COUNT; SLOTS];
    static FREES: [AtomicUsize; SLOTS] = [ZERO_COUNT; SLOTS];

    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    fn current_tid() -> u64 {
        // SAFETY: kernel32 GetCurrentThreadId reads the current thread ID from the TEB without allocating.
        u64::from(unsafe { GetCurrentThreadId() })
    }

    pub fn record_alloc() {
        if ACTIVE.load(Ordering::Acquire) == 0 {
            return;
        }
        let tid = current_tid();
        for (idx, slot) in TABLE.iter().enumerate() {
            if slot.load(Ordering::Acquire) == tid {
                ALLOCS[idx].fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
    }

    pub fn record_free() {
        if ACTIVE.load(Ordering::Acquire) == 0 {
            return;
        }
        let tid = current_tid();
        for (idx, slot) in TABLE.iter().enumerate() {
            if slot.load(Ordering::Acquire) == tid {
                FREES[idx].fetch_add(1, Ordering::Relaxed);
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

    pub fn measure<R>(work: impl FnOnce() -> R) -> ((usize, usize), R) {
        let tid = current_tid();
        let start = (tid as usize) % SLOTS;
        let mut claimed = None;
        for offset in 0..SLOTS {
            let idx = (start + offset) % SLOTS;
            if TABLE[idx]
                .compare_exchange(0, u64::MAX, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                claimed = Some(idx);
                break;
            }
        }
        let idx = claimed.expect("measure concurrent thread slot table exhausted");
        ALLOCS[idx].store(0, Ordering::Relaxed);
        FREES[idx].store(0, Ordering::Relaxed);
        TABLE[idx].store(tid, Ordering::Release);
        ACTIVE.fetch_add(1, Ordering::AcqRel);
        let guard = SlotGuard(idx);
        let result = work();
        let allocs = ALLOCS[guard.0].load(Ordering::Acquire);
        let frees = FREES[guard.0].load(Ordering::Acquire);
        drop(guard);
        ((allocs, frees), result)
    }
}

struct Counting;

// SAFETY: calls System unchanged; per-thread bookkeeping uses no heap or destructor.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counter::record_alloc();
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which System shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        counter::record_free();
        // SAFETY: `pointer` came from `alloc` above with the same layout, which used System.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn measure<R>(work: impl FnOnce() -> R) -> ((usize, usize), R) {
    counter::measure(work)
}

fn param(curve: Curve, min: f32, max: f32, default: f32) -> Param {
    Param::new(ParameterSpec::new(min, max, default, curve, true).unwrap())
}

fn exercise(params: &mut [Param; 3], routes: &[Modulation], frame: u32) -> f32 {
    let normalized = Normalized::new((frame % 1001) as f32 / 1000.0).unwrap();
    let mut sum = 0.0;
    for param in params.iter_mut() {
        let spec = std::hint::black_box(param.spec());
        param.set_normalized(normalized);
        sum += param.value();
        param
            .try_set_normalized(std::hint::black_box(normalized.value() * 0.5))
            .unwrap();
        sum += param.effective_normalized(routes).value();
        let actual = spec.denormalize(normalized);
        param.set_value(std::hint::black_box(actual)).unwrap();
        sum += param.effective_value(routes) + spec.normalize(actual).unwrap().value();
        assert!(param.set_value(std::hint::black_box(f32::NAN)).is_err());
        assert!(param
            .try_set_normalized(std::hint::black_box(f32::INFINITY))
            .is_err());
        param.reset();
    }
    sum
}

#[test]
fn the_probe_counts_allocations_and_frees_on_the_measuring_thread() {
    let ((allocations, frees), ()) = measure(|| drop(std::hint::black_box(vec![1u8; 1024])));
    assert!(allocations >= 1 && frees >= 1);
    let held = std::hint::black_box(vec![1u8; 1024]);
    let ((allocations, frees), ()) = measure(move || drop(held));
    assert_eq!((allocations, frees), (0, 1));
}

#[test]
fn parameter_and_modulation_paths_never_allocate_or_free_while_another_thread_allocates() {
    let mut params = [
        param(Curve::Linear, -60.0, 12.0, 0.0),
        param(Curve::Stepped { levels: 65_535 }, 0.0, 65_534.0, 32_767.0),
        param(Curve::Exponential, 20.0, 20_480.0, 640.0),
    ];
    let routes = [
        Modulation {
            source: 0.5,
            amount: 0.25,
        },
        Modulation {
            source: -1.0,
            amount: 0.5,
        },
        Modulation {
            source: f32::NAN,
            amount: 1.0,
        },
        Modulation {
            source: 2.0,
            amount: -3.0,
        },
    ];
    let stop = Arc::new(AtomicBool::new(false));
    let noise_count = Arc::new(AtomicUsize::new(0));
    let noise = {
        let (stop, count) = (stop.clone(), noise_count.clone());
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                drop(std::hint::black_box(vec![1u8; 64]));
                count.fetch_add(1, Ordering::Relaxed);
            }
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while noise_count.load(Ordering::Relaxed) == 0 {
        assert!(Instant::now() < deadline, "the noise thread never started");
        std::hint::spin_loop();
    }
    let before = noise_count.load(Ordering::Relaxed);
    let ((allocations, frees), sum) = measure(|| {
        let mut sum = 0.0;
        let mut frame = 0u32;
        loop {
            sum += exercise(&mut params, &routes, frame);
            frame += 1;
            if frame >= 96_000
                && (noise_count.load(Ordering::Relaxed) > before + 1000
                    || Instant::now() > deadline)
            {
                break sum;
            }
        }
    });
    let after = noise_count.load(Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    noise.join().unwrap();
    assert!(after > before, "the noise thread made no progress");
    assert_eq!((allocations, frees), (0, 0));
    assert!(std::hint::black_box(sum).is_finite() && sum > 0.0);
}
