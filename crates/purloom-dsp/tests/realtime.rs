use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use purloom_dsp::{
    Adsr, Compressor, DelayLine, Lfo, LfoShape, OnePole, Oscillator, PeakingEq, Ramp, Reverb, Svf,
    Waveform,
};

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
fn processing_primitives_never_touches_the_heap() {
    let rate = 48_000.0;
    let mut oscillator = Oscillator::default();
    let mut filter = Svf::default();
    let mut envelope = Adsr::default();
    let mut lfo = Lfo::new(9);
    let mut delay = DelayLine::new(48_000);
    let mut ramp = Ramp::new(0.0);
    let mut smoother = OnePole::new(0.02, rate, 0.0);
    let mut compressor = Compressor::new();
    let mut eq = PeakingEq::new();
    let mut reverb = Reverb::new(48_000);
    compressor.set(-18.0, 4.0, 0.005, 0.05, 0.0, rate);
    eq.set(2_000.0, 0.7, 3.0, rate);
    reverb.set(0.2, 0.7, 0.3, 0.8);
    lfo.set_rate(3.0, rate);
    envelope.set(0.001, 0.05, 0.4, 0.1, rate);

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
    for frame in 0..96_000u32 {
        if frame % 32 == 0 {
            let modulation = lfo.advance(32, LfoShape::SmoothRandom);
            ramp.set_target(2_000.0 + 1_500.0 * modulation, 32);
        }
        if frame % 12_000 == 0 {
            envelope.gate_on();
        }
        if frame % 12_000 == 6_000 {
            envelope.gate_off();
        }
        oscillator.set_frequency(110.0 + smoother.process(0.5) * 10.0, rate);
        filter.set(ramp.next_value(), 2.0, rate);
        let voice =
            filter.process(oscillator.next_sample(Waveform::Saw)).low * envelope.next_level();
        delay.push(voice);
        let shaped = eq.process(compressor.process(voice));
        sum += shaped + 0.4 * delay.read(14_400.5) + reverb.process(shaped);
    }
    lfo.set_rate(24_000.0, rate);
    sum += lfo.advance(std::hint::black_box(u32::MAX), LfoShape::SmoothRandom);
    let counts = EVENTS.with(|events| events.take().unwrap());
    noise.join().unwrap();
    assert_eq!(counts, (0, 0));
    assert!(std::hint::black_box(sum).is_finite());
}
