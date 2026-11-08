use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use purloom_devices::{Curve, Normalized, ParameterId, ParameterSpec, Unit};

struct Counting;

thread_local! {
    static EVENTS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

// SAFETY: calls System unchanged; the const thread-local counter uses no heap or destructor.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = EVENTS.try_with(|events| {
            if let Some((allocations, frees)) = events.get() {
                events.set(Some((allocations + 1, frees)));
            }
        });
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which System shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let _ = EVENTS.try_with(|events| {
            if let Some((allocations, frees)) = events.get() {
                events.set(Some((allocations, frees + 1)));
            }
        });
        // SAFETY: `pointer` came from `alloc` above with the same layout, which used System.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn parameter_conversion_never_allocates_or_frees() {
    let parameter = ParameterSpec::new(
        ParameterId::new("cutoff").unwrap(),
        20.0,
        20_000.0,
        440.0,
        Unit::Hertz,
        Curve::Logarithmic,
        true,
    )
    .unwrap();
    let linear = ParameterSpec::new(
        ParameterId::new("gain").unwrap(),
        -60.0,
        12.0,
        0.0,
        Unit::Decibels,
        Curve::Linear,
        false,
    )
    .unwrap();
    EVENTS.with(|events| events.set(Some((0, 0))));
    drop(std::hint::black_box(vec![1u8; 1024]));
    let (allocations, frees) = EVENTS.with(|events| events.take().unwrap());
    assert!(allocations > 0 && frees > 0);

    let ready = std::sync::Arc::new(AtomicBool::new(false));
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let noise_ready = ready.clone();
    let noise_done = done.clone();
    let noise = std::thread::spawn(move || {
        while !noise_ready.load(Ordering::SeqCst) {
            std::hint::spin_loop();
        }
        drop(std::hint::black_box(vec![1u8; 1024]));
        noise_done.store(true, Ordering::SeqCst);
    });
    let mut sum = 0.0;
    EVENTS.with(|events| events.set(Some((0, 0))));
    ready.store(true, Ordering::SeqCst);
    while !done.load(Ordering::SeqCst) {
        std::hint::spin_loop();
    }
    for frame in 0..96_000 {
        let input = Normalized::new((frame % 1001) as f32 / 1000.0).unwrap();
        for parameter in [parameter, linear] {
            let value = std::hint::black_box(parameter).denormalize(input);
            sum += parameter
                .normalize(std::hint::black_box(value))
                .unwrap()
                .value();
        }
    }
    let counts = EVENTS.with(|events| events.take().unwrap());
    noise.join().unwrap();
    assert_eq!(counts, (0, 0));
    assert!(std::hint::black_box(sum).is_finite() && sum > 0.0);
}
