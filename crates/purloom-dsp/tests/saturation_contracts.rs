use purloom_dsp::{Oversampling, SaturationCurve, Saturator, StereoSaturator};
use std::f64::consts::TAU;

const RATE: f32 = 48_000.0;
const INVALID: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

#[test]
fn saturator_reports_exact_latency_and_aligns_impulses() {
    for (os, expected_lat) in [
        (Oversampling::X1, 0u32),
        (Oversampling::X2, 11),
        (Oversampling::X4, 15),
    ] {
        for &mix in &[0.0f32, 1.0] {
            let mut sat = Saturator::new();
            sat.set(os, SaturationCurve::HardClip, 0.0, 0.0, 0.0, mix, RATE);
            sat.set_dc_block(false);
            assert_eq!(sat.latency_frames(), expected_lat);

            let mut buf = vec![0.0f32; 48];
            buf[0] = 0.5;
            sat.process_block(&mut buf);

            let peak_idx = buf
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
                .unwrap()
                .0;
            assert_eq!(peak_idx as u32, expected_lat);
            if mix == 0.0 {
                assert_eq!(buf[expected_lat as usize], 0.5);
            }
        }
    }
}

#[test]
fn saturator_dry_wet_nulling_is_phase_aligned_across_audio_band() {
    for os in [Oversampling::X1, Oversampling::X2, Oversampling::X4] {
        for &freq in &[100.0f64, 1_000.0, 6_000.0, 12_000.0] {
            let mut dry_sat = Saturator::new();
            dry_sat.set(os, SaturationCurve::HardClip, 0.0, 0.0, 0.0, 0.0, RATE);
            dry_sat.set_dc_block(false);

            let mut wet_sat = Saturator::new();
            wet_sat.set(os, SaturationCurve::HardClip, 0.0, 0.0, 0.0, 1.0, RATE);
            wet_sat.set_dc_block(false);

            let mut max_err = 0.0f32;
            for n in 0..512 {
                let x = (0.1 * (TAU * freq * n as f64 / f64::from(RATE)).sin()) as f32;
                let d = dry_sat.process(x);
                let w = wet_sat.process(x);
                if n >= 64 {
                    max_err = max_err.max((w - d).abs());
                }
            }
            let null_db = 20.0 * (max_err.max(1e-12) / 0.1).log10();
            let bound = match os {
                Oversampling::X4 => -70.0,
                _ => -75.0,
            };
            assert!(
                null_db < bound,
                "os={os:?}, freq={freq}: null_db={null_db:.2}"
            );
        }
    }
}

fn dft_alias_dbc(samples: &[f32], fund_bin: usize, max_bin: usize) -> f64 {
    let n = samples.len();
    let mut fund = 0.0f64;
    let mut max_alias = 0.0f64;
    for k in 1..max_bin {
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        for (i, &s) in samples.iter().enumerate() {
            let phase = TAU * k as f64 * i as f64 / n as f64;
            re += f64::from(s) * phase.cos();
            im += f64::from(s) * phase.sin();
        }
        let mag = re.hypot(im);
        if k == fund_bin {
            fund = mag;
        } else if k % fund_bin != 0 {
            max_alias = max_alias.max(mag);
        }
    }
    20.0 * (max_alias.max(1e-15) / fund.max(1e-15)).log10()
}

#[test]
fn saturator_oversampling_suppresses_aliasing_by_at_least_40_db() {
    let n_fft = 1024usize;
    let warmup = 256usize;
    let f0 = 9_000.0f64;
    let fund_bin = 192usize;
    let max_bin_18k = 384usize;
    let input: Vec<f32> = (0..(warmup + n_fft))
        .map(|n| (TAU * f0 * n as f64 / f64::from(RATE)).sin() as f32)
        .collect();

    for (curve, drive_db) in [
        (SaturationCurve::Tanh, 9.0),
        (SaturationCurve::Tanh, 12.0),
        (SaturationCurve::SoftAlgebraic, 12.0),
        (SaturationCurve::Cubic, 12.0),
    ] {
        let mut sat1 = Saturator::new();
        sat1.set(Oversampling::X1, curve, drive_db, 0.0, 0.0, 1.0, RATE);
        sat1.set_dc_block(false);
        let mut out1 = input.clone();
        sat1.process_block(&mut out1);
        let alias1 = dft_alias_dbc(&out1[warmup..], fund_bin, max_bin_18k);

        let mut sat4 = Saturator::new();
        sat4.set(Oversampling::X4, curve, drive_db, 0.0, 0.0, 1.0, RATE);
        sat4.set_dc_block(false);
        let mut out4 = input.clone();
        sat4.process_block(&mut out4);
        let alias4 = dft_alias_dbc(&out4[warmup..], fund_bin, max_bin_18k);

        let improvement = alias1 - alias4;
        assert!(
            improvement >= 40.0,
            "curve={curve:?}, drive={drive_db}: X1={alias1:.2}, X4={alias4:.2}, imp={improvement:.2}"
        );
        if matches!(curve, SaturationCurve::Tanh) && drive_db <= 9.0 {
            assert!(alias4 < -65.0, "X4 tanh alias={alias4:.2} dBc");
        }
    }
}

#[test]
fn saturator_bias_generates_even_harmonics_without_idle_dc_and_dc_blocker_removes_offset() {
    let n_fft = 1024usize;
    let warmup = 256usize;
    let f0 = 1_500.0f64;
    let bin_h2 = 64usize;

    let mut sat = Saturator::new();
    sat.set(
        Oversampling::X2,
        SaturationCurve::Tanh,
        6.0,
        0.3,
        0.0,
        1.0,
        RATE,
    );
    sat.set_dc_block(false);
    for _ in 0..64 {
        assert_eq!(sat.process(0.0), 0.0);
    }

    let input: Vec<f32> = (0..(warmup + n_fft))
        .map(|n| (0.5 * (TAU * f0 * n as f64 / f64::from(RATE)).sin()) as f32)
        .collect();
    let mut out = input.clone();
    sat.process_block(&mut out);

    let mut re = 0.0f64;
    let mut im = 0.0f64;
    for (i, &s) in out[warmup..].iter().enumerate() {
        let phase = TAU * bin_h2 as f64 * i as f64 / n_fft as f64;
        re += f64::from(s) * phase.cos();
        im += f64::from(s) * phase.sin();
    }
    let h2_mag = re.hypot(im) / n_fft as f64;
    assert!(h2_mag > 0.01);

    let mut blocked = Saturator::new();
    blocked.set(
        Oversampling::X2,
        SaturationCurve::Tanh,
        12.0,
        0.5,
        0.0,
        1.0,
        RATE,
    );
    blocked.set_dc_block(true);
    for _ in 0..24_000 {
        blocked.process(0.5);
    }
    let steady_dc = blocked.process(0.5);
    assert!(steady_dc.abs() < 1e-3, "steady_dc={steady_dc}");
}

#[test]
fn saturator_handles_nonfinite_reset_clone_and_stereo_subblocks() {
    let mut sat = Saturator::new();
    sat.set(
        Oversampling::X4,
        SaturationCurve::Tanh,
        12.0,
        0.2,
        0.0,
        1.0,
        RATE,
    );
    sat.set_dc_block(false);

    let probe: Vec<f32> = (0..64).map(|i| (i as f32 * 0.23).sin() * 0.6).collect();
    let mut fresh = sat;
    let mut expected = probe.clone();
    fresh.process_block(&mut expected);

    for &bad in &INVALID {
        let _ = sat.process(bad);
    }
    let _ = sat.process(f32::MAX);
    let _ = sat.process(-f32::MAX);
    for _ in 0..40 {
        let s = sat.process(0.0);
        assert!(s.is_finite());
    }

    let mut carried = sat;
    let mut p1 = probe.clone();
    let mut p2 = probe.clone();
    sat.process_block(&mut p1);
    carried.process_block(&mut p2);
    assert_eq!(p1, p2);

    sat.reset();
    let mut after_reset = probe.clone();
    sat.process_block(&mut after_reset);
    assert_eq!(after_reset, expected);

    let mut stereo_a = StereoSaturator::new();
    stereo_a.set(
        Oversampling::X4,
        SaturationCurve::Cubic,
        6.0,
        0.0,
        0.0,
        0.8,
        RATE,
    );
    let mut stereo_b = stereo_a;
    let mut l1 = probe.clone();
    let mut r1: Vec<f32> = probe.iter().map(|x| -x).collect();
    let mut l2 = l1.clone();
    let mut r2 = r1.clone();
    stereo_a.process_block(&mut l1, &mut r1);
    stereo_b.process_block(&mut l2[..13], &mut r2[..13]);
    stereo_b.process_block(&mut l2[13..], &mut r2[13..]);
    assert_eq!(l1, l2);
    assert_eq!(r1, r2);
}

#[test]
fn saturator_scales_across_sample_rates_and_survives_long_dc_blocker_soak() {
    for &rate in &[44_100.0f32, 96_000.0, 192_000.0] {
        let mut dry = Saturator::new();
        dry.set(
            Oversampling::X4,
            SaturationCurve::HardClip,
            0.0,
            0.0,
            0.0,
            0.0,
            rate,
        );
        dry.set_dc_block(false);

        let mut wet = Saturator::new();
        wet.set(
            Oversampling::X4,
            SaturationCurve::HardClip,
            0.0,
            0.0,
            0.0,
            1.0,
            rate,
        );
        wet.set_dc_block(false);

        let mut max_err = 0.0f32;
        for n in 0..512 {
            let x = (0.1 * (TAU * 1_000.0 * n as f64 / f64::from(rate)).sin()) as f32;
            let d = dry.process(x);
            let w = wet.process(x);
            if n >= 64 {
                max_err = max_err.max((w - d).abs());
            }
        }
        assert!(max_err < 1e-4, "rate={rate}: max_err={max_err}");

        let mut dc_sat = Saturator::new();
        dc_sat.set(
            Oversampling::X2,
            SaturationCurve::Tanh,
            12.0,
            0.4,
            0.0,
            1.0,
            rate,
        );
        dc_sat.set_dc_block(true);
        let settle_frames = (f64::from(rate) * 0.5) as usize;
        for _ in 0..settle_frames {
            let _ = dc_sat.process(0.5);
        }
        assert!(dc_sat.process(0.5).abs() < 1e-3, "rate={rate}");
    }

    let mut soak = Saturator::new();
    soak.set(
        Oversampling::X4,
        SaturationCurve::Tanh,
        12.0,
        0.5,
        0.0,
        1.0,
        RATE,
    );
    soak.set_dc_block(true);
    let mut sum = 0.0f64;
    for i in 0..1_000_000usize {
        let x = 0.5 + 0.3 * (TAU * 440.0 * i as f64 / f64::from(RATE)).sin();
        let y = soak.process(x as f32);
        assert!(y.is_finite());
        assert!(y == 0.0 || y.abs() >= 1.0e-30);
        if i >= 950_000 {
            sum += f64::from(y);
        }
    }
    let mean = sum / 50_000.0;
    assert!(mean.abs() < 1e-4, "long-soak DC mean={mean}");

    for i in 0..120_000usize {
        let y = soak.process(0.0);
        assert!(y.is_finite());
        assert!(y == 0.0 || y.abs() >= 1.0e-30);
        if i == 47_999 {
            assert!(y.abs() < 1e-12, "1s DC tail={y}");
        }
    }
    assert_eq!(soak.process(0.0), 0.0);
}
