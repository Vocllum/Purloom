use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[cfg(not(windows))]
use std::cell::Cell;
#[cfg(windows)]
use std::sync::atomic::{AtomicU32, AtomicUsize};

use purloom_dsp::{
    catmull_rom, cubic_hermite, ms_decode, ms_encode, render_slope, Adsr, AudioRateCubic,
    AudioRateRamp, AudioRateSmoother, Compressor, DelayLine, DryWetMix, LatencyMatchedBypass, Lfo,
    LfoShape, LinearSlope, MidSide, OnePole, Oscillator, Oversampling, PdcDelayLine, PeakingEq,
    Ramp, Reverb, SaturationCurve, Saturator, StereoPdcDelayLine, StereoSaturator, Svf,
    TruePeakLimiter, Waveform,
};

struct Counting;

static TEST_GUARD: Mutex<()> = Mutex::new(());

#[cfg(not(windows))]
thread_local! {
    static EVENTS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

#[cfg(windows)]
static TRACKED_TID: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static FREE_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[cfg(windows)]
fn current_tid() -> u32 {
    // SAFETY: GetCurrentThreadId has no preconditions, performs no allocation, and returns the Win32 thread id.
    unsafe { GetCurrentThreadId() }
}

fn begin_counting() {
    #[cfg(not(windows))]
    EVENTS.with(|events| events.set(Some((0, 0))));
    #[cfg(windows)]
    {
        ALLOC_COUNT.store(0, Ordering::SeqCst);
        FREE_COUNT.store(0, Ordering::SeqCst);
        TRACKED_TID.store(current_tid(), Ordering::SeqCst);
    }
}

fn end_counting() -> (usize, usize) {
    #[cfg(not(windows))]
    {
        EVENTS.with(|events| events.take().unwrap())
    }
    #[cfg(windows)]
    {
        TRACKED_TID.store(0, Ordering::SeqCst);
        (
            ALLOC_COUNT.load(Ordering::SeqCst),
            FREE_COUNT.load(Ordering::SeqCst),
        )
    }
}

// SAFETY: calls System unchanged; thread tracking uses lock-free atomics or const TLS without allocating.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        #[cfg(not(windows))]
        let _ = EVENTS.try_with(|events| {
            if let Some((allocations, frees)) = events.get() {
                events.set(Some((allocations + 1, frees)));
            }
        });
        #[cfg(windows)]
        {
            let tracked = TRACKED_TID.load(Ordering::Relaxed);
            if tracked != 0 && current_tid() == tracked {
                ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which System shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        #[cfg(not(windows))]
        let _ = EVENTS.try_with(|events| {
            if let Some((allocations, frees)) = events.get() {
                events.set(Some((allocations, frees + 1)));
            }
        });
        #[cfg(windows)]
        {
            let tracked = TRACKED_TID.load(Ordering::Relaxed);
            if tracked != 0 && current_tid() == tracked {
                FREE_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
        // SAFETY: `pointer` came from `alloc` above with the same layout, which used System.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn processing_primitives_never_touches_the_heap() {
    let _guard = TEST_GUARD.lock().unwrap();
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

    begin_counting();
    drop(std::hint::black_box(vec![1u8; 1024]));
    let (allocations, frees) = end_counting();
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
    begin_counting();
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
    let counts = end_counting();
    noise.join().unwrap();
    assert_eq!(counts, (0, 0));
    assert!(std::hint::black_box(sum).is_finite());
}

#[test]
fn m4g_primitives_never_touch_the_heap() {
    let _guard = TEST_GUARD.lock().unwrap();
    let rate = 48_000.0;
    let mut pdc = PdcDelayLine::new(4096);
    let mut stereo_pdc = StereoPdcDelayLine::new(4096);
    let mut dry_wet = DryWetMix::with_latency(512, 15);
    let mut bypass = LatencyMatchedBypass::with_latency(512, 240);
    let mut ar_ramp = AudioRateRamp::new(0.0);
    let mut ar_smoother = AudioRateSmoother::new(0.01, rate, 0.0);
    let mut ar_cubic = AudioRateCubic::new(0.0);
    let mut saturator = Saturator::new();
    let mut stereo_sat = StereoSaturator::new();
    let mut limiter = TruePeakLimiter::new(4096);
    let mut mid_side = MidSide::new();

    saturator.set(
        Oversampling::X4,
        SaturationCurve::Tanh,
        6.0,
        0.1,
        0.0,
        0.75,
        rate,
    );
    stereo_sat.set(
        Oversampling::X2,
        SaturationCurve::SoftAlgebraic,
        9.0,
        0.0,
        -1.0,
        0.5,
        rate,
    );
    limiter.set(-1.0, -0.3, 0.005, 0.05, rate);
    mid_side.set(1.2, 0.5, -0.5, 0.0);

    let mut dry_l = [0.0f32; 32];
    let mut dry_r = [0.0f32; 32];
    let mut wet_l = [0.0f32; 32];
    let mut wet_r = [0.0f32; 32];
    let mut mod_targets = [0.0f32; 32];
    let mut mod_out = [0.0f32; 32];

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

    let mut sum = 0.0f32;
    begin_counting();
    ready.store(true, Ordering::SeqCst);
    while !done.load(Ordering::SeqCst) {
        std::hint::spin_loop();
    }

    for block in 0..3_000u32 {
        let len = match block % 4 {
            0 => 32,
            1 => 7,
            2 => 1,
            _ => 0,
        };
        if block % 25 == 0 {
            pdc.set_delay_frames(((block * 13) % 4096) as usize);
            stereo_pdc.set_delay_frames_crossfaded(((block * 7) % 1024) as usize, 64);
            dry_wet.set_wet(0.5);
            bypass.set_bypassed(block % 50 == 0, 32);
            ar_ramp.set_target((block % 10) as f32 * 0.1, 32);
            ar_cubic.push_control((block % 5) as f32 * 0.25);
        }

        let slope = LinearSlope { from: 0.1, to: 0.9 };
        render_slope(slope, 0, 32, &mut mod_targets[..len]);
        ar_ramp.process_block(&mut mod_out[..len]);
        ar_smoother.process_modulated(&mod_targets[..len], &mut mod_out[..len]);
        ar_cubic.render_slice(0, 32, &mut mod_out[..len]);

        for i in 0..len {
            let x = ((block as usize * 32 + i) as f32 * 0.031).sin() * 0.8;
            let pdc_s = pdc.process_sample(x);
            let (sl, sr) = stereo_pdc.process_frame(pdc_s, -pdc_s);
            let (ml, mr) = mid_side.process_frame(sl, sr);
            let sat_s = saturator.process(ml);
            dry_l[i] = x;
            dry_r[i] = -x;
            wet_l[i] = sat_s;
            wet_r[i] = mr;
        }

        stereo_sat.process_block(&mut wet_l[..len], &mut wet_r[..len]);
        dry_wet.process_stereo(
            &dry_l[..len],
            &dry_r[..len],
            &mut wet_l[..len],
            &mut wet_r[..len],
        );
        bypass.process_stereo(
            &dry_l[..len],
            &dry_r[..len],
            &mut wet_l[..len],
            &mut wet_r[..len],
        );
        limiter.process_block(&mut wet_l[..len], &mut wet_r[..len]);
        mid_side.process_block(&mut wet_l[..len], &mut wet_r[..len]);

        let (el, er) = ms_encode(0.25, -0.125);
        let (dl, dr) = ms_decode(el, er);
        sum += dl
            + dr
            + catmull_rom(0.0, 0.2, 0.5, 0.9, 0.4)
            + cubic_hermite(0.1, 0.6, 0.2, -0.1, 0.3);
        for &s in &wet_l[..len] {
            sum += s;
        }
        for &s in &wet_r[..len] {
            sum += s;
        }
    }

    let counts = end_counting();
    noise.join().unwrap();
    assert_eq!(counts, (0, 0));
    assert!(std::hint::black_box(sum).is_finite());
}
