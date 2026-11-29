use std::alloc::{GlobalAlloc, Layout, System};
use std::f64::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[cfg(not(windows))]
use std::cell::Cell;
#[cfg(windows)]
use std::sync::atomic::{AtomicU32, AtomicUsize};

use purloom_dsp::{
    midi_to_hz, DenormalGuard, DrumMachine, DrumPad, DrumPadParams, FmAlgorithm, FmOperatorParams,
    FmVoice, WavetableBank, WavetableOsc, DRUM_BASE_NOTE, DRUM_PADS,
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
    // SAFETY: GetCurrentThreadId has no preconditions and performs no allocation.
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

// SAFETY: forwards directly to System with lock-free per-thread accounting.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        #[cfg(not(windows))]
        let _ = EVENTS.try_with(|events| {
            if let Some((a, f)) = events.get() {
                events.set(Some((a + 1, f)));
            }
        });
        #[cfg(windows)]
        {
            let tracked = TRACKED_TID.load(Ordering::Relaxed);
            if tracked != 0 && current_tid() == tracked {
                ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
        // SAFETY: caller upholds GlobalAlloc::alloc contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        #[cfg(not(windows))]
        let _ = EVENTS.try_with(|events| {
            if let Some((a, f)) = events.get() {
                events.set(Some((a, f + 1)));
            }
        });
        #[cfg(windows)]
        {
            let tracked = TRACKED_TID.load(Ordering::Relaxed);
            if tracked != 0 && current_tid() == tracked {
                FREE_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
        // SAFETY: ptr/layout originate from System::alloc above.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

fn bin_magnitude_db(signal: &[f32], bin: usize) -> f64 {
    let n = signal.len();
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    for (i, &x) in signal.iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos();
        let angle = TAU * bin as f64 * i as f64 / n as f64;
        let sample = f64::from(x) * w;
        re += sample * angle.cos();
        im -= sample * angle.sin();
    }
    let mag = (re * re + im * im).sqrt() / (n as f64 * 0.25);
    20.0 * mag.max(1e-12).log10()
}

#[test]
fn stock_instrument_kernels_never_allocate_on_audio_thread() {
    let _guard = TEST_GUARD.lock().unwrap();
    let _denormal = DenormalGuard::enter();
    let rate = 48_000.0;

    let mut wt = WavetableOsc::new(rate);
    wt.set_bank(WavetableBank::AnalogMorph);
    wt.set_unison(5, 18.0, 0.8);

    let mut fm = FmVoice::new(rate);
    fm.set_algorithm(FmAlgorithm::DualPairs);
    fm.set_feedback(0.4);

    let mut drums = DrumMachine::new(rate);

    // Prove allocator probe catches heap activity.
    begin_counting();
    drop(std::hint::black_box(vec![42u8; 512]));
    let (a, f) = end_counting();
    assert!(a > 0 && f > 0);

    let ready = std::sync::Arc::new(AtomicBool::new(false));
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let nr = ready.clone();
    let nd = done.clone();
    let noise = std::thread::spawn(move || {
        while !nr.load(Ordering::SeqCst) {
            std::hint::spin_loop();
        }
        drop(std::hint::black_box(vec![7u8; 1024]));
        nd.store(true, Ordering::SeqCst);
    });

    let mut l_buf = [0.0f32; 64];
    let mut r_buf = [0.0f32; 64];
    let mut accum = 0.0f32;

    begin_counting();
    ready.store(true, Ordering::SeqCst);
    while !done.load(Ordering::SeqCst) {
        std::hint::spin_loop();
    }

    for block in 0..400u32 {
        if block % 25 == 0 {
            wt.set_bank(WavetableBank::from_index((block as usize / 25) % 4));
            wt.set_frequency(midi_to_hz(48.0 + (block % 48) as f32));
            wt.set_morph((block % 100) as f32 / 100.0);
            fm.set_algorithm(FmAlgorithm::from_index((block as usize / 25) % 6));
            fm.note_on(midi_to_hz(60.0 + (block % 24) as f32), 0.85);
            drums.trigger_pad((block as usize / 25) % DRUM_PADS, 0.9);
        }
        if block % 25 == 18 {
            fm.note_off();
            drums.trigger_pad(DrumPad::ClosedHat.index(), 0.7);
        }
        wt.process(&mut l_buf, &mut r_buf);
        for (&l, &r) in l_buf.iter().zip(r_buf.iter()) {
            accum += l + r;
        }
        fm.process(&mut l_buf, &mut r_buf);
        for (&l, &r) in l_buf.iter().zip(r_buf.iter()) {
            accum += l + r;
        }
        drums.process(&mut l_buf, &mut r_buf);
        for (&l, &r) in l_buf.iter().zip(r_buf.iter()) {
            accum += l + r;
        }
    }
    wt.reset();
    fm.reset();
    drums.reset();

    let counts = end_counting();
    noise.join().unwrap();
    assert_eq!(counts, (0, 0), "RT instrument path must never touch heap");
    assert!(std::hint::black_box(accum).is_finite());
}

#[test]
fn wavetable_suppresses_nyquist_aliasing_at_high_midi_notes() {
    let _denormal = DenormalGuard::enter();
    let sr = 48_000.0;
    let n = 4096usize;

    // Test Saw frame (morph = 2/3) at MIDI 108 (~4186 Hz) and MIDI 117 (~7040 Hz).
    for midi_note in [108.0f32, 117.0f32] {
        let hz = midi_to_hz(midi_note);
        let mut osc = WavetableOsc::new(sr);
        osc.set_bank(WavetableBank::AnalogMorph);
        osc.set_morph(2.0 / 3.0);
        osc.set_unison(1, 0.0, 0.0);
        osc.set_frequency(hz);

        let mut left = vec![0.0f32; n];
        let mut right = vec![0.0f32; n];
        osc.process(&mut left, &mut right);

        let fund_bin = ((hz as f64) * n as f64 / sr as f64).round() as usize;
        let fund_db = bin_magnitude_db(&left, fund_bin);
        assert!(
            fund_db > -12.0,
            "MIDI {midi_note} fundamental too weak: {fund_db:.1} dB"
        );

        // Collect all valid harmonic bins strictly below Nyquist.
        let mut max_spurious_db = -140.0f64;
        for bin in 4..(n / 2 - 4) {
            let freq = bin as f64 * sr as f64 / n as f64;
            let harmonic_dist = ((freq / hz as f64) - (freq / hz as f64).round()).abs() * hz as f64;
            if harmonic_dist > 140.0 {
                max_spurious_db = max_spurious_db.max(bin_magnitude_db(&left, bin));
            }
        }
        let suppression = fund_db - max_spurious_db;
        assert!(
            suppression > 48.0,
            "MIDI {midi_note} aliasing suppression too low: {suppression:.1} dB (fund {fund_db:.1}, spur {max_spurious_db:.1})"
        );
    }
}

#[test]
fn wavetable_banks_morph_and_unison_stereo_spread() {
    let sr = 48_000.0;
    let mut signatures = Vec::new();
    for b in 0..WavetableBank::COUNT {
        let mut osc = WavetableOsc::new(sr);
        osc.set_bank(WavetableBank::from_index(b));
        osc.set_frequency(220.0);
        osc.set_morph(0.5);
        osc.set_unison(5, 20.0, 0.9);
        let mut l = [0.0f32; 512];
        let mut r = [0.0f32; 512];
        osc.process(&mut l, &mut r);
        assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 2.5));
        assert!(r.iter().all(|x| x.is_finite() && x.abs() <= 2.5));
        assert!(rms(&l) > 0.1);
        let diff: f32 = l
            .iter()
            .zip(r.iter())
            .map(|(a, b)| (a - b).abs())
            .sum::<f32>()
            / l.len() as f32;
        assert!(
            diff > 0.02,
            "unison stereo spread should produce stereo width"
        );
        signatures.push((l[123], l[257], rms(&l)));
    }
    // Banks should produce distinct waveforms.
    for i in 0..signatures.len() {
        for j in (i + 1)..signatures.len() {
            assert_ne!(signatures[i], signatures[j]);
        }
    }
}

#[test]
fn fm_voice_all_algorithms_feedback_stability_and_velocity() {
    let _denormal = DenormalGuard::enter();
    let sr = 48_000.0;
    let mut outputs = Vec::new();

    for alg_idx in 0..FmAlgorithm::COUNT {
        let mut fm = FmVoice::new(sr);
        fm.set_algorithm(FmAlgorithm::from_index(alg_idx));
        fm.set_feedback(0.85);
        fm.set_stereo_spread(0.6);
        fm.note_on(220.0, 0.9);

        let mut l = vec![0.0f32; 4096];
        let mut r = vec![0.0f32; 4096];
        fm.process(&mut l, &mut r);
        assert!(fm.is_active());
        assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
        assert!(r.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
        assert!(rms(&l) > 0.05, "algorithm {alg_idx} silent");
        outputs.push(l);

        fm.note_off();
        let mut tail_l = vec![0.0f32; 48_000];
        let mut tail_r = vec![0.0f32; 48_000];
        fm.process(&mut tail_l, &mut tail_r);
        assert!(
            !fm.is_active(),
            "algorithm {alg_idx} did not finish release"
        );
        assert!(rms(&tail_l[40_000..]) < 1e-4);
    }

    // Verify feedback anti-hunting at maximum feedback=1.0 on SerialStack.
    let mut fm_fb = FmVoice::new(sr);
    fm_fb.set_algorithm(FmAlgorithm::SerialStack);
    fm_fb.set_feedback(1.0);
    fm_fb.set_operator(
        3,
        FmOperatorParams {
            ratio: 1.0,
            level: 1.0,
            sustain: 1.0,
            ..FmOperatorParams::default()
        },
    );
    fm_fb.note_on(440.0, 1.0);
    let mut l = vec![0.0f32; 4096];
    let mut r = vec![0.0f32; 4096];
    fm_fb.process(&mut l, &mut r);
    assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
    let nyquist_db = bin_magnitude_db(&l, l.len() / 2);
    assert!(
        nyquist_db < -18.0,
        "anti-hunting smoothing must suppress Nyquist limit-cycle: {nyquist_db:.1} dB"
    );

    // Velocity sensitivity.
    let mut fm_soft = FmVoice::new(sr);
    let mut fm_loud = FmVoice::new(sr);
    fm_soft.note_on(330.0, 0.25);
    fm_loud.note_on(330.0, 1.0);
    let (mut sl, mut sr_buf, mut ll, mut lr) = (
        [0.0f32; 1024],
        [0.0f32; 1024],
        [0.0f32; 1024],
        [0.0f32; 1024],
    );
    fm_soft.process(&mut sl, &mut sr_buf);
    fm_loud.process(&mut ll, &mut lr);
    assert!(rms(&ll) > rms(&sl) * 2.5);
}

#[test]
fn drum_machine_all_16_pads_velocity_and_choke_group_suppression() {
    let _denormal = DenormalGuard::enter();
    let sr = 48_000.0;

    // All 16 pads (MIDI 36..=51) trigger and emit bounded finite stereo audio.
    for pad in 0..DRUM_PADS {
        let mut dm = DrumMachine::new(sr);
        let note = DRUM_BASE_NOTE + pad as u8;
        assert_eq!(dm.trigger_note(note, 0.85), Some(pad));
        assert!(dm.is_pad_active(pad));
        let mut l = [0.0f32; 1024];
        let mut r = [0.0f32; 1024];
        dm.process(&mut l, &mut r);
        assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
        assert!(r.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
        assert!(rms(&l) + rms(&r) > 0.01, "pad {pad} produced silence");
    }

    // Velocity scaling on Kick.
    let mut soft = DrumMachine::new(sr);
    let mut loud = DrumMachine::new(sr);
    soft.trigger_pad(DrumPad::Kick.index(), 0.25);
    loud.trigger_pad(DrumPad::Kick.index(), 1.0);
    let (mut sl, mut sr_b, mut ll, mut lr) = (
        [0.0f32; 1024],
        [0.0f32; 1024],
        [0.0f32; 1024],
        [0.0f32; 1024],
    );
    soft.process(&mut sl, &mut sr_b);
    loud.process(&mut ll, &mut lr);
    assert!(rms(&ll) > rms(&sl) * 2.0);

    // Choke-group suppression proof: Closed Hat chokes Open Hat with click-free 2 ms fade.
    let mut dm = DrumMachine::new(sr);
    // Mute Closed Hat gain so we can directly observe Open Hat being smoothly choked to zero.
    let mut ch_params: DrumPadParams = dm.pad_params(DrumPad::ClosedHat.index()).unwrap();
    ch_params.gain = 0.0;
    dm.set_pad_params(DrumPad::ClosedHat.index(), ch_params);

    dm.trigger_pad(DrumPad::OpenHat.index(), 1.0);
    let mut before_l = [0.0f32; 512];
    let mut before_r = [0.0f32; 512];
    dm.process(&mut before_l, &mut before_r);
    let energy_before = rms(&before_l);
    assert!(energy_before > 0.02);
    assert!(dm.is_pad_active(DrumPad::OpenHat.index()));

    // Trigger Closed Hat -> initiates 2 ms (~96 samples at 48 kHz) choke fade on Open Hat.
    dm.trigger_pad(DrumPad::ClosedHat.index(), 1.0);
    let mut fade_l = [0.0f32; 128];
    let mut fade_r = [0.0f32; 128];
    dm.process(&mut fade_l, &mut fade_r);

    // Still active partway through 2 ms fade, completely silent after 2 ms (~96 samples).
    assert!(!dm.is_pad_active(DrumPad::OpenHat.index()));
    assert!(
        rms(&fade_l[..32]) > 0.005,
        "choke should fade smoothly, not hard-cut on sample 0"
    );
    assert!(
        rms(&fade_l[100..]) < 1e-6,
        "Open Hat must be silenced after 2 ms choke fade"
    );

    // Non-matching choke groups do not choke each other (Kick + Open Hat).
    let mut dm2 = DrumMachine::new(sr);
    dm2.trigger_pad(DrumPad::OpenHat.index(), 1.0);
    dm2.trigger_pad(DrumPad::Kick.index(), 1.0);
    let mut l2 = [0.0f32; 256];
    let mut r2 = [0.0f32; 256];
    dm2.process(&mut l2, &mut r2);
    assert!(dm2.is_pad_active(DrumPad::OpenHat.index()));
    assert!(dm2.is_pad_active(DrumPad::Kick.index()));
}

#[test]
fn stock_instruments_nan_denormal_reset_and_determinism() {
    let _denormal = DenormalGuard::enter();
    let sr = 48_000.0;

    // Hostile NaN/Inf inputs never produce non-finite audio.
    let mut wt = WavetableOsc::new(f32::NAN);
    wt.set_frequency(f32::INFINITY);
    wt.set_morph(f32::NAN);
    wt.set_unison(99, f32::NEG_INFINITY, f32::NAN);
    for _ in 0..64 {
        let [l, r] = wt.next_frame();
        assert!(l.is_finite() && r.is_finite());
    }

    let mut fm = FmVoice::new(0.0);
    fm.set_feedback(f32::NAN);
    fm.set_stereo_spread(f32::INFINITY);
    fm.note_on(f32::NAN, f32::INFINITY);
    for _ in 0..64 {
        let [l, r] = fm.next_frame();
        assert!(l.is_finite() && r.is_finite());
    }

    let mut dm = DrumMachine::new(-10.0);
    dm.set_master_gain(f32::NAN);
    dm.set_global_tuning(f32::INFINITY);
    dm.set_global_decay(f32::NEG_INFINITY);
    dm.trigger_pad(0, f32::NAN);
    dm.trigger_pad(2, 0.8);
    for _ in 0..64 {
        let [l, r] = dm.next_frame();
        assert!(l.is_finite() && r.is_finite());
    }

    // Bit-exact determinism across reset for all three instruments.
    let mut wt_a = WavetableOsc::new(sr);
    wt_a.set_bank(WavetableBank::Formant);
    wt_a.set_frequency(311.13);
    wt_a.set_morph(0.62);
    wt_a.set_unison(4, 15.0, 0.7);
    let mut first = ([0.0f32; 256], [0.0f32; 256]);
    let mut second = ([0.0f32; 256], [0.0f32; 256]);
    wt_a.process(&mut first.0, &mut first.1);
    wt_a.reset();
    wt_a.process(&mut second.0, &mut second.1);
    assert_eq!(first, second, "WavetableOsc reset determinism");

    let mut fm_a = FmVoice::new(sr);
    fm_a.set_algorithm(FmAlgorithm::ModulatorFan);
    fm_a.set_feedback(0.5);
    fm_a.note_on(261.63, 0.8);
    fm_a.process(&mut first.0, &mut first.1);
    fm_a.reset();
    fm_a.note_on(261.63, 0.8);
    fm_a.process(&mut second.0, &mut second.1);
    assert_eq!(first, second, "FmVoice reset determinism");

    let mut dm_a = DrumMachine::new(sr);
    dm_a.trigger_pad(DrumPad::Snare.index(), 0.9);
    dm_a.trigger_pad(DrumPad::OpenHat.index(), 0.7);
    dm_a.process(&mut first.0, &mut first.1);
    dm_a.reset();
    dm_a.trigger_pad(DrumPad::Snare.index(), 0.9);
    dm_a.trigger_pad(DrumPad::OpenHat.index(), 0.7);
    dm_a.process(&mut second.0, &mut second.1);
    assert_eq!(first, second, "DrumMachine reset determinism");
}
