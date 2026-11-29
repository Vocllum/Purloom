use purloom_dsp::{DryWetMix, LatencyMatchedBypass, PdcDelayLine, StereoPdcDelayLine};

#[test]
fn pdc_delay_line_exact_impulse_alignment_across_edge_delays() {
    for max_delay in [0usize, 1, 31, 32, 128] {
        let test_delays = [0, 1.min(max_delay), max_delay / 2, max_delay];
        for delay in test_delays {
            let mut line = PdcDelayLine::with_delay(max_delay, delay);
            assert_eq!(line.max_delay_frames(), max_delay);
            assert_eq!(line.delay_frames(), delay);
            for frame in 0..(max_delay + 16) {
                let input = if frame == 0 { 1.0 } else { 0.0 };
                let out = line.process_sample(input);
                let expected = if frame == delay { 1.0 } else { 0.0 };
                assert_eq!(
                    out, expected,
                    "max={max_delay}, delay={delay}, frame={frame}"
                );
            }
        }
    }
}

#[test]
fn pdc_delay_clamping_empty_and_mismatched_slices_never_panic() {
    let mut line = PdcDelayLine::new(64);
    line.set_delay_frames(usize::MAX);
    assert_eq!(line.delay_frames(), 64);

    let mut empty = [];
    line.process_block(&mut empty);
    line.process_into(&[], &mut empty);
    let mut small_out = [99.0f32; 3];
    line.process_into(&[1.0, 2.0, 3.0, 4.0, 5.0], &mut small_out);
    assert_eq!(small_out, [0.0, 0.0, 0.0]);

    let mut stereo = StereoPdcDelayLine::with_delay(16, 4);
    let mut l = [1.0, 2.0];
    let mut r = [3.0, 4.0, 5.0, 6.0];
    stereo.process_block(&mut l, &mut r);
    assert_eq!(r[2..], [5.0, 6.0]);
}

#[test]
fn pdc_delay_subblock_slicing_matches_full_block_bit_identically() {
    let mut full = PdcDelayLine::with_delay(64, 13);
    let mut split = full.clone();

    let src: Vec<f32> = (0..64).map(|i| (i as f32 * 0.17).sin()).collect();
    let mut out_full = src.clone();
    full.process_block(&mut out_full);

    let mut out_split = src.clone();
    split.process_block(&mut out_split[..7]);
    split.process_block(&mut out_split[7..32]);
    split.process_block(&mut out_split[32..33]);
    split.process_block(&mut out_split[33..64]);

    assert_eq!(out_full, out_split);
}

#[test]
fn pdc_delay_crossfade_transitions_smoothly_without_step_discontinuity() {
    let mut line = PdcDelayLine::with_delay(64, 0);
    let mut out = Vec::new();
    for n in 0..80 {
        let x = (n as f32 * 0.05).sin();
        if n == 24 {
            line.set_delay_frames_crossfaded(12, 16);
            assert!(line.is_crossfading());
        }
        out.push(line.process_sample(x));
    }
    assert!(!line.is_crossfading());
    assert_eq!(line.delay_frames(), 12);

    for i in 24..42 {
        assert!((out[i] - out[i - 1]).abs() < 0.25);
    }
    let steady_x = (79.0f32 * 0.05).sin();
    assert!((out[79] - ((79 - 12) as f32 * 0.05).sin()).abs() < 1e-6);
    let _ = steady_x;
}

#[test]
fn pdc_delay_sanitizes_non_finite_and_subnormals() {
    let mut line = PdcDelayLine::with_delay(16, 2);
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1.0e-35,
        -1.0e-35,
    ] {
        assert_eq!(line.process_sample(bad), 0.0);
    }
    assert_eq!(line.process_sample(0.5), 0.0);
    assert_eq!(line.process_sample(0.0), 0.0);
    assert_eq!(line.process_sample(0.0), 0.5);
}

#[test]
fn dry_wet_mix_nulls_phase_inverted_delayed_wet_signal() {
    for latency in [0usize, 1, 32, 127] {
        let mut mix = DryWetMix::with_latency(256, latency);
        mix.set_wet(0.5);
        let dry: Vec<f32> = (0..512).map(|i| (i as f32 * 0.13).sin()).collect();
        let mut wet: Vec<f32> = (0..512)
            .map(|i| if i >= latency { -dry[i - latency] } else { 0.0 })
            .collect();
        mix.process_mono(&dry, &mut wet);
        for (i, &sample) in wet.iter().enumerate() {
            assert!(
                sample.abs() < 1e-6,
                "latency={latency}, frame={i}, residual={sample}"
            );
        }
    }
}

#[test]
fn dry_wet_mix_keeps_dry_history_warm_while_fully_wet() {
    let latency = 16;
    let mut mix = DryWetMix::with_latency(64, latency);
    mix.set_wet(1.0);

    let dry: Vec<f32> = (0..64).map(|i| (i as f32 * 0.11).cos()).collect();
    let mut wet_pass1 = vec![0.0; 32];
    mix.process_mono(&dry[..32], &mut wet_pass1);

    mix.set_wet(0.5);
    let mut wet_pass2: Vec<f32> = (32..64).map(|i| -dry[i - latency]).collect();
    mix.process_mono(&dry[32..], &mut wet_pass2);
    for &sample in &wet_pass2 {
        assert!(sample.abs() < 1e-6);
    }
}

#[test]
fn latency_matched_bypass_preserves_latency_and_fades_smoothly() {
    let latency = 64;
    let mut bypass = LatencyMatchedBypass::with_latency(128, latency);
    bypass.set_bypassed(true, 0);
    assert!(bypass.is_bypassed());
    assert!(!bypass.is_fading());
    assert_eq!(bypass.latency_frames(), latency);

    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    l[0] = 1.0;
    r[0] = -0.5;
    bypass.process_bypassed_stereo(&mut l, &mut r);
    for (i, (&sl, &sr)) in l.iter().zip(r.iter()).enumerate() {
        let el = if i == latency { 1.0 } else { 0.0 };
        let er = if i == latency { -0.5 } else { 0.0 };
        assert_eq!(sl, el);
        assert_eq!(sr, er);
    }

    bypass.clear();
    bypass.set_bypassed(false, 0);
    let dry: Vec<f32> = (0..128).map(|i| (i as f32 * 0.09).sin()).collect();
    let mut wet: Vec<f32> = (0..128)
        .map(|i| if i >= latency { dry[i - latency] } else { 0.0 })
        .collect();
    bypass.set_bypassed(true, 16);
    assert!(bypass.is_fading());
    bypass.process_mono(&dry, &mut wet);
    assert!(!bypass.is_fading());
    for i in latency..128 {
        assert!((wet[i] - dry[i - latency]).abs() < 1e-6);
    }
}

#[test]
fn pdc_delay_mid_crossfade_retarget_and_reversal_stay_continuous() {
    let warm_staircase = |line: &mut PdcDelayLine| {
        for n in 0..250usize {
            let x = if n < 100 {
                -1.0
            } else if n < 200 {
                0.0
            } else {
                1.0
            };
            let _ = line.process_sample(x);
        }
    };

    let mut retarget = PdcDelayLine::with_delay(256, 0);
    warm_staircase(&mut retarget);
    retarget.set_delay_frames_crossfaded(100, 16);
    let mut prev = 1.0f32;
    let mut max_step = 0.0f32;
    for step in 0..40usize {
        if step == 8 {
            retarget.set_delay_frames_crossfaded(200, 16);
            assert!(retarget.is_crossfading());
        }
        let y = retarget.process_sample(1.0);
        max_step = max_step.max((y - prev).abs());
        prev = y;
    }
    assert!(!retarget.is_crossfading());
    assert_eq!(retarget.delay_frames(), 200);
    assert!((prev - (-1.0)).abs() < 1e-6);
    assert!(max_step < 0.1, "retarget max_step={max_step}");

    let mut reversal = PdcDelayLine::with_delay(256, 0);
    warm_staircase(&mut reversal);
    reversal.set_delay_frames_crossfaded(100, 16);
    let mut prev_rev = 1.0f32;
    let mut max_step_rev = 0.0f32;
    for step in 0..40usize {
        if step == 8 {
            reversal.set_delay_frames_crossfaded(0, 16);
            assert!(reversal.is_crossfading());
        }
        let y = reversal.process_sample(1.0);
        max_step_rev = max_step_rev.max((y - prev_rev).abs());
        prev_rev = y;
    }
    assert!(!reversal.is_crossfading());
    assert_eq!(reversal.delay_frames(), 0);
    assert!((prev_rev - 1.0).abs() < 1e-6);
    assert!(max_step_rev < 0.1, "reversal max_step={max_step_rev}");

    let mut coalesce = PdcDelayLine::with_delay(256, 0);
    warm_staircase(&mut coalesce);
    coalesce.set_delay_frames_crossfaded(100, 16);
    for _ in 0..4 {
        let _ = coalesce.process_sample(1.0);
    }
    coalesce.set_delay_frames_crossfaded(200, 16);
    coalesce.set_delay_frames_crossfaded(100, 16);
    for _ in 0..12 {
        let _ = coalesce.process_sample(1.0);
    }
    assert!(!coalesce.is_crossfading());
    assert_eq!(coalesce.delay_frames(), 100);

    let mut cleared = PdcDelayLine::with_delay(256, 0);
    warm_staircase(&mut cleared);
    cleared.set_delay_frames_crossfaded(100, 16);
    cleared.set_delay_frames_crossfaded(200, 16);
    cleared.set_delay_frames(50);
    assert!(!cleared.is_crossfading());
    assert_eq!(cleared.delay_frames(), 50);
}
