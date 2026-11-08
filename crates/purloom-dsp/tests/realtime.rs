use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use purloom_dsp::{
    Adsr, Compressor, DelayLine, Lfo, LfoShape, OnePole, Oscillator, PeakingEq, Ramp, Reverb, Svf,
    Waveform,
};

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
    let mut sum = 0.0;

    COUNTING.store(true, Ordering::SeqCst);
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
    COUNTING.store(false, Ordering::SeqCst);

    assert_eq!(EVENTS.load(Ordering::SeqCst), 0);
    assert!(sum.is_finite());
}
