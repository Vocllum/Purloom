use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[cfg(not(windows))]
use std::cell::Cell;
#[cfg(windows)]
use std::sync::atomic::{AtomicU32, AtomicUsize};

use purloom_dsp::{
    ChorusFlanger, DetectionMode, FdnReverb, ModDelayMode, NoteDivision, SoftKneeCompressor,
    StereoDelay,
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

// SAFETY: Delegates directly to `System` after recording per-thread/atomic test counters.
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
        // SAFETY: Caller upholds `GlobalAlloc::alloc` preconditions for `layout`.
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
        // SAFETY: Caller upholds `GlobalAlloc::dealloc` preconditions for `pointer` and `layout`.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const RATES: [f32; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];
const INVALID: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

fn noise_stereo(len: usize, seed: u64) -> (Vec<f32>, Vec<f32>) {
    let mut s = seed;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u64 << 24) as f32 * 1.6 - 0.8
    };
    let l = (0..len).map(|_| next()).collect();
    let r = (0..len).map(|_| next()).collect();
    (l, r)
}

fn assert_null_below_120db(a_l: &[f32], a_r: &[f32], b_l: &[f32], b_r: &[f32], label: &str) {
    let peak_diff = a_l
        .iter()
        .zip(b_l)
        .chain(a_r.iter().zip(b_r))
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        peak_diff < 1.0e-6,
        "{label}: peak null difference {peak_diff} >= -120 dB (1e-6)"
    );
}

fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

#[test]
fn fdn_reverb_impulse_decay_decorrelation_and_coprime_lengths() {
    for rate in RATES {
        let mut reverb = FdnReverb::new(rate);
        reverb.set(0.0, 0.7, 1.5, 0.3, 1.0, 1.0);
        let lengths = reverb.delay_lengths();
        for i in 0..lengths.len() {
            for j in (i + 1)..lengths.len() {
                assert_eq!(
                    gcd(lengths[i], lengths[j]),
                    1,
                    "rate {rate}: lengths {:?} not mutually prime",
                    lengths
                );
            }
        }
    }

    let rate = 48_000.0;
    let mut reverb = FdnReverb::new(rate);
    reverb.set(10.0, 0.6, 1.0, 0.25, 1.0, 1.0);
    reverb.snap_smoothers();
    let pre_samples = (0.010 * rate) as usize;
    let shortest_line = *reverb.delay_lengths().iter().min().unwrap();

    let total = (2.5 * rate) as usize;
    let mut l = vec![0.0_f32; total];
    let mut r = vec![0.0_f32; total];
    l[0] = 1.0;
    r[0] = 1.0;
    reverb.process(&mut l, &mut r);

    let first_nonzero = l
        .iter()
        .zip(&r)
        .position(|(&a, &b)| a != 0.0 || b != 0.0)
        .unwrap();
    assert!(
        first_nonzero >= pre_samples + shortest_line - 2,
        "first reflection {first_nonzero} earlier than pre+line {}",
        pre_samples + shortest_line
    );

    let early_e: f64 = l[2_000..12_000]
        .iter()
        .map(|&x| f64::from(x) * f64::from(x))
        .sum();
    let mid_e: f64 = l[48_000..58_000]
        .iter()
        .map(|&x| f64::from(x) * f64::from(x))
        .sum();
    let late_e: f64 = l[96_000..106_000]
        .iter()
        .map(|&x| f64::from(x) * f64::from(x))
        .sum();
    assert!(early_e > 1e-4, "early energy too small: {early_e}");
    assert!(
        early_e > mid_e * 100.0,
        "expected decay early={early_e} mid={mid_e}"
    );
    assert!(
        mid_e > late_e * 100.0,
        "expected continued decay mid={mid_e} late={late_e}"
    );

    let num: f64 = l[2_000..40_000]
        .iter()
        .zip(&r[2_000..40_000])
        .map(|(&a, &b)| f64::from(a) * f64::from(b))
        .sum();
    let den_l: f64 = l[2_000..40_000]
        .iter()
        .map(|&a| f64::from(a) * f64::from(a))
        .sum();
    let den_r: f64 = r[2_000..40_000]
        .iter()
        .map(|&b| f64::from(b) * f64::from(b))
        .sum();
    let corr = num.abs() / (den_l.sqrt() * den_r.sqrt());
    assert!(corr < 0.35, "L/R correlation too high: {corr}");

    let tail = reverb.tail_frames() as usize;
    let mut rem_l = vec![0.0_f32; tail];
    let mut rem_r = vec![0.0_f32; tail];
    reverb.reset();
    rem_l[0] = 1.0;
    rem_r[0] = 1.0;
    reverb.process(&mut rem_l, &mut rem_r);
    let mut check_l = vec![0.0_f32; 2048];
    let mut check_r = vec![0.0_f32; 2048];
    reverb.process(&mut check_l, &mut check_r);
    let tail_peak = check_l
        .iter()
        .chain(&check_r)
        .map(|x| x.abs())
        .fold(0.0_f32, f32::max);
    assert!(
        tail_peak < 1.0e-6,
        "FDN tail after {} frames stayed at {tail_peak}",
        tail
    );
}

#[test]
fn stereo_delay_exact_tempo_synced_tap_offsets_and_ping_pong() {
    let rate = 48_000.0;
    let cases = [
        (NoteDivision::Sixteenth, 120.0, 6_000),
        (NoteDivision::Eighth, 120.0, 12_000),
        (NoteDivision::QuarterTriplet, 120.0, 16_000),
        (NoteDivision::EighthDotted, 120.0, 18_000),
        (NoteDivision::Quarter, 120.0, 24_000),
        (NoteDivision::Eighth, 96.0, 15_000),
    ];

    for (division, bpm, expected_offset) in cases {
        let mut delay = StereoDelay::new(rate);
        delay.set(true, division, 100.0, bpm, 0.0, 20_000.0, false, 1.0, 1.0);
        delay.snap_smoothers();
        let len = expected_offset + 64;
        let mut l = vec![0.0_f32; len];
        let mut r = vec![0.0_f32; len];
        l[0] = 1.0;
        r[0] = -0.5;
        delay.process(&mut l, &mut r);

        let tap_l = l
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
            .unwrap()
            .0;
        assert_eq!(tap_l, expected_offset, "{division:?} @ {bpm} bpm");
        assert!((l[expected_offset] - 1.0).abs() < 1e-6);
        assert!((r[expected_offset] + 0.5).abs() < 1e-6);
    }

    let mut pp = StereoDelay::new(rate);
    pp.set(
        false,
        NoteDivision::Quarter,
        10.0,
        120.0,
        0.5,
        20_000.0,
        true,
        1.0,
        1.0,
    );
    pp.set_hp_hz(0.0);
    pp.snap_smoothers();
    let d = (0.010 * rate) as usize;
    let mut l = vec![0.0_f32; d * 4];
    let mut r = vec![0.0_f32; d * 4];
    l[0] = 1.0;
    r[0] = 1.0;
    pp.process(&mut l, &mut r);
    let lp_coeff = (-std::f64::consts::TAU * 20_000.0 / f64::from(rate)).exp() as f32;
    let tap2 = 0.5 * (1.0 - lp_coeff);
    assert!((l[d] - 1.0).abs() < 1e-6 && r[d].abs() < 1e-6);
    assert!((r[2 * d] - tap2).abs() < 1e-5 && l[2 * d].abs() < 1e-6);
    assert!(l[3 * d] > 0.15 && l[3 * d] < 0.26 && r[3 * d].abs() < 1e-6);

    let mut smooth_delay = StereoDelay::new(rate);
    smooth_delay.set(
        false,
        NoteDivision::Quarter,
        20.0,
        120.0,
        0.4,
        8_000.0,
        false,
        1.0,
        0.5,
    );
    smooth_delay.snap_smoothers();
    let (mut sl, mut sr) = noise_stereo(4096, 11);
    smooth_delay.process(&mut sl[..1024], &mut sr[..1024]);
    smooth_delay.set(
        false,
        NoteDivision::Quarter,
        65.0,
        120.0,
        0.4,
        8_000.0,
        false,
        1.0,
        0.5,
    );
    smooth_delay.process(&mut sl[1024..], &mut sr[1024..]);
    let max_step = sl
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0_f32, f32::max);
    assert!(max_step < 2.0, "step discontinuity {max_step}");
}

#[test]
fn soft_knee_compressor_smooth_knee_curve_and_gain_reduction_telemetry() {
    let mut comp = SoftKneeCompressor::new(48_000.0);
    comp.set(-20.0, 4.0, 12.0, 0.1, 50.0, 0.0, 1.0);
    comp.snap_smoothers();

    assert!((comp.compute_gain_db(-30.0) - (-30.0)).abs() < 1e-9);
    assert!((comp.compute_gain_db(-26.0) - (-26.0)).abs() < 1e-9);
    let at_thresh = comp.compute_gain_db(-20.0);
    let expected_at_thresh = -20.0 + (0.25 - 1.0) * (6.0 * 6.0) / 24.0;
    assert!((at_thresh - expected_at_thresh).abs() < 1e-9);
    assert!((comp.compute_gain_db(-14.0) - (-20.0 + 6.0 / 4.0)).abs() < 1e-9);
    assert!((comp.compute_gain_db(-4.0) - (-20.0 + 16.0 / 4.0)).abs() < 1e-9);

    let mut prev_out = -100.0;
    let mut prev_slope = 1.0;
    for k in -40..=0 {
        let x = k as f64;
        let y = comp.compute_gain_db(x);
        assert!(y >= prev_out, "curve not monotonic at {x} dB");
        if k > -40 {
            let slope = y - prev_out;
            assert!(
                slope <= prev_slope + 1e-9,
                "knee slope not smoothly decreasing: {prev_slope} -> {slope} at {x}"
            );
            prev_slope = slope;
        }
        prev_out = y;
    }

    comp.set_detection_mode(DetectionMode::Peak);
    let tone: Vec<f32> = vec![0.5; 4800];
    let mut l = tone.clone();
    let mut r = vec![0.0; 4800];
    comp.process(&mut l, &mut r);
    let gr = comp.gain_reduction_db();
    let env_db = 20.0 * 0.5_f64.log10();
    let expected_gr = env_db - (-20.0 + (env_db + 20.0) / 4.0);
    assert!(
        (f64::from(gr) - expected_gr).abs() < 0.05,
        "gr={gr}, expected={expected_gr}"
    );
}

#[test]
fn chorus_flanger_modulation_sweep_and_quadrature_stereo() {
    let rate = 48_000.0;
    for mode in [ModDelayMode::Chorus, ModDelayMode::Flanger] {
        let mut fx = ChorusFlanger::new(rate);
        fx.set(mode, 2.0, 0.8, 10.0, 0.4, 1.0, 1.0);
        fx.snap_smoothers();

        let (mut min_l, mut max_l) = (f64::MAX, f64::MIN);
        let (mut min_r, mut max_r) = (f64::MAX, f64::MIN);
        let mut diff_lr_sum = 0.0_f64;

        for n in 0..24_000 {
            let x = (std::f32::consts::TAU * 220.0 * (n as f32 / rate)).sin() * 0.5;
            let (yl, yr) = fx.process_frame(x, x);
            let (dl, dr) = fx.current_delays_ms();
            min_l = min_l.min(dl);
            max_l = max_l.max(dl);
            min_r = min_r.min(dr);
            max_r = max_r.max(dr);
            diff_lr_sum += f64::from((yl - yr).abs());
        }

        assert!(
            max_l - min_l > 2.0,
            "{mode:?} L sweep too small: {min_l}..{max_l}"
        );
        assert!(
            max_r - min_r > 2.0,
            "{mode:?} R sweep too small: {min_r}..{max_r}"
        );
        assert!(
            diff_lr_sum > 100.0,
            "{mode:?} quadrature should create stereo width"
        );
    }
}

#[test]
fn all_four_kernels_null_below_120db_when_dry_or_unity() {
    let (dry_l, dry_r) = noise_stereo(2048, 77);

    let mut reverb = FdnReverb::new(48_000.0);
    reverb.set(20.0, 0.8, 3.0, 0.5, 1.0, 0.0);
    reverb.snap_smoothers();
    let (mut l, mut r) = (dry_l.clone(), dry_r.clone());
    reverb.process(&mut l, &mut r);
    assert_null_below_120db(&l, &r, &dry_l, &dry_r, "FdnReverb mix=0");

    let mut delay = StereoDelay::new(48_000.0);
    delay.set(
        true,
        NoteDivision::Eighth,
        250.0,
        120.0,
        0.7,
        4000.0,
        true,
        1.0,
        0.0,
    );
    delay.snap_smoothers();
    let (mut l, mut r) = (dry_l.clone(), dry_r.clone());
    delay.process(&mut l, &mut r);
    assert_null_below_120db(&l, &r, &dry_l, &dry_r, "StereoDelay mix=0");

    let mut comp = SoftKneeCompressor::new(48_000.0);
    comp.set(-24.0, 8.0, 6.0, 1.0, 50.0, 6.0, 0.0);
    comp.snap_smoothers();
    let (mut l, mut r) = (dry_l.clone(), dry_r.clone());
    comp.process(&mut l, &mut r);
    assert_null_below_120db(&l, &r, &dry_l, &dry_r, "SoftKneeCompressor mix=0");

    comp.set(-24.0, 1.0, 6.0, 1.0, 50.0, 0.0, 1.0);
    comp.snap_smoothers();
    let (mut l, mut r) = (dry_l.clone(), dry_r.clone());
    comp.process(&mut l, &mut r);
    assert_null_below_120db(&l, &r, &dry_l, &dry_r, "SoftKneeCompressor unity");

    let mut chorus = ChorusFlanger::new(48_000.0);
    chorus.set(ModDelayMode::Flanger, 1.5, 1.0, 5.0, 0.8, 1.0, 0.0);
    chorus.snap_smoothers();
    let (mut l, mut r) = (dry_l.clone(), dry_r.clone());
    chorus.process(&mut l, &mut r);
    assert_null_below_120db(&l, &r, &dry_l, &dry_r, "ChorusFlanger mix=0");
}

#[test]
fn stability_across_rates_max_feedback_denormals_and_nonfinite_inputs() {
    for rate in RATES {
        let mut reverb = FdnReverb::new(rate);
        reverb.set(15.0, 1.0, 20.0, 0.0, 1.0, 0.5);
        let mut delay = StereoDelay::new(rate);
        delay.set(
            false,
            NoteDivision::Quarter,
            50.0,
            120.0,
            0.95,
            20_000.0,
            true,
            1.0,
            0.5,
        );
        let mut comp = SoftKneeCompressor::new(rate);
        comp.set(-30.0, 20.0, 12.0, 0.1, 5.0, 12.0, 1.0);
        let mut chorus = ChorusFlanger::new(rate);
        chorus.set(ModDelayMode::Flanger, 4.0, 1.0, 12.0, -0.95, 1.0, 0.5);

        for invalid in INVALID {
            let (mut l, mut r) = (
                vec![invalid, 1e-40, -1e-40, 0.5],
                vec![invalid, -1e-40, 1e-40, -0.5],
            );
            reverb.process(&mut l, &mut r);
            delay.process(&mut l, &mut r);
            comp.process(&mut l, &mut r);
            chorus.process(&mut l, &mut r);
            assert!(l.iter().chain(&r).all(|x| x.is_finite()), "rate={rate}");
        }

        let (mut l, mut r) = noise_stereo(4096, 99);
        reverb.process(&mut l, &mut r);
        delay.process(&mut l, &mut r);
        comp.process(&mut l, &mut r);
        chorus.process(&mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 100.0));
    }
}

#[test]
fn block_partition_bit_exactness_across_1_32_512() {
    let (in_l, in_r) = noise_stereo(1024, 555);

    fn check_partitions<F>(make: F, in_l: &[f32], in_r: &[f32], label: &str)
    where
        F: Fn() -> Box<dyn FnMut(&mut [f32], &mut [f32])>,
    {
        let mut ref_fn = make();
        let (mut ref_l, mut ref_r) = (in_l.to_vec(), in_r.to_vec());
        ref_fn(&mut ref_l, &mut ref_r);

        for block_size in [1usize, 32, 512] {
            let mut part_fn = make();
            let (mut part_l, mut part_r) = (in_l.to_vec(), in_r.to_vec());
            let mut offset = 0;
            while offset < in_l.len() {
                let end = (offset + block_size).min(in_l.len());
                part_fn(&mut part_l[offset..end], &mut part_r[offset..end]);
                offset = end;
            }
            for i in 0..in_l.len() {
                assert_eq!(
                    part_l[i].to_bits(),
                    ref_l[i].to_bits(),
                    "{label} block={block_size} L frame={i}"
                );
                assert_eq!(
                    part_r[i].to_bits(),
                    ref_r[i].to_bits(),
                    "{label} block={block_size} R frame={i}"
                );
            }
        }
    }

    check_partitions(
        || {
            let mut k = FdnReverb::new(48_000.0);
            k.set(12.0, 0.55, 2.1, 0.4, 0.85, 0.45);
            Box::new(move |l, r| k.process(l, r))
        },
        &in_l,
        &in_r,
        "FdnReverb",
    );
    check_partitions(
        || {
            let mut k = StereoDelay::new(48_000.0);
            k.set(
                true,
                NoteDivision::EighthDotted,
                200.0,
                128.0,
                0.55,
                6_000.0,
                true,
                0.9,
                0.4,
            );
            Box::new(move |l, r| k.process(l, r))
        },
        &in_l,
        &in_r,
        "StereoDelay",
    );
    check_partitions(
        || {
            let mut k = SoftKneeCompressor::new(48_000.0);
            k.set(-16.0, 4.5, 8.0, 5.0, 80.0, 2.0, 0.8);
            Box::new(move |l, r| k.process(l, r))
        },
        &in_l,
        &in_r,
        "SoftKneeCompressor",
    );
    check_partitions(
        || {
            let mut k = ChorusFlanger::new(48_000.0);
            k.set(ModDelayMode::Flanger, 1.2, 0.65, 6.5, -0.5, 0.8, 0.5);
            Box::new(move |l, r| k.process(l, r))
        },
        &in_l,
        &in_r,
        "ChorusFlanger",
    );
}

#[test]
fn studio_kernels_never_touch_the_heap_during_rt_operations() {
    let _guard = TEST_GUARD.lock().unwrap();
    let mut reverb = FdnReverb::new(48_000.0);
    let mut delay = StereoDelay::new(48_000.0);
    let mut comp = SoftKneeCompressor::new(48_000.0);
    let mut chorus = ChorusFlanger::new(48_000.0);

    let mut l = [0.0_f32; 64];
    let mut r = [0.0_f32; 64];

    let ready = std::sync::Arc::new(AtomicBool::new(false));
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let nr = ready.clone();
    let nd = done.clone();
    let noise = std::thread::spawn(move || {
        while !nr.load(Ordering::SeqCst) {
            std::hint::spin_loop();
        }
        drop(std::hint::black_box(vec![1u8; 1024]));
        nd.store(true, Ordering::SeqCst);
    });

    begin_counting();
    ready.store(true, Ordering::SeqCst);
    while !done.load(Ordering::SeqCst) {
        std::hint::spin_loop();
    }

    for block in 0..500u32 {
        for i in 0..64 {
            let t = (block * 64 + i as u32) as f32 * 0.015;
            l[i] = t.sin() * 0.4;
            r[i] = (t * 1.1).cos() * 0.4;
        }
        if block % 50 == 0 {
            let frac = (block % 200) as f32 / 200.0;
            reverb.set(
                10.0 + frac * 20.0,
                0.3 + frac * 0.5,
                1.0 + frac,
                0.3,
                0.9,
                0.4,
            );
            delay.set(
                true,
                NoteDivision::from_index((block as usize / 50) % 15),
                100.0,
                120.0 + f64::from(frac) * 20.0,
                0.4,
                7000.0,
                block % 100 == 0,
                1.0,
                0.4,
            );
            comp.set(-20.0 + frac * 10.0, 3.0 + frac, 6.0, 5.0, 60.0, 1.0, 0.9);
            chorus.set(
                if block % 100 == 0 {
                    ModDelayMode::Chorus
                } else {
                    ModDelayMode::Flanger
                },
                0.8 + frac,
                0.6,
                7.0,
                0.3,
                1.0,
                0.5,
            );
        }
        if block == 250 {
            reverb.reset();
            delay.reset();
            comp.reset();
            chorus.reset();
        }
        comp.process(&mut l, &mut r);
        chorus.process(&mut l, &mut r);
        delay.process(&mut l, &mut r);
        reverb.process(&mut l, &mut r);
    }

    let counts = end_counting();
    noise.join().unwrap();
    assert_eq!(counts, (0, 0));
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
}
