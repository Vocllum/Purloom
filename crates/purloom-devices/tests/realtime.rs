use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use purloom_devices::{Curve, Normalized, ParameterId, ParameterSpec, Unit};

struct Counting;

static COUNTING: AtomicBool = AtomicBool::new(false);
static EVENTS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards every call to the system allocator unchanged and only adds an atomic counter.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which System shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if COUNTING.load(Ordering::Relaxed) {
            EVENTS.fetch_add(1, Ordering::Relaxed);
        }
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
    let mut sum = 0.0;
    COUNTING.store(true, Ordering::SeqCst);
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
    COUNTING.store(false, Ordering::SeqCst);
    assert_eq!(EVENTS.load(Ordering::SeqCst), 0);
    assert!(std::hint::black_box(sum).is_finite() && sum > 0.0);
}
