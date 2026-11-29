use purloom_dsp::{db_to_gain, TruePeakLimiter};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

const RATE: f32 = 48_000.0;
const INVALID: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let mut k = 1u32;
    loop {
        term *= (x * 0.5) / f64::from(k);
        let sq = term * term;
        sum += sq;
        if sq < 1.0e-18 * sum {
            break;
        }
        k += 1;
    }
    sum
}

fn reference_true_peak(samples: &[f32]) -> f64 {
    let beta = 7.5;
    let denom = bessel_i0(beta);
    let mut phases = [[0.0f64; 12]; 4];
    phases[0][6] = 1.0;
    for (p, taps) in phases.iter_mut().enumerate().skip(1) {
        let mu = p as f64 * 0.25;
        let mut sum = 0.0;
        for (k, slot) in taps.iter_mut().enumerate() {
            let d = (6.0 - k as f64) - mu;
            let sinc = (std::f64::consts::PI * d).sin() / (std::f64::consts::PI * d);
            let r = d / 6.0;
            let w = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / denom;
            *slot = sinc * w;
            sum += *slot;
        }
        for slot in taps.iter_mut() {
            *slot /= sum;
        }
    }

    let mut hist = [0.0f64; 12];
    let mut max_tp = 0.0f64;
    for &s in samples {
        hist.copy_within(0..11, 1);
        hist[0] = f64::from(s);
        for taps in &phases {
            let acc: f64 = hist.iter().zip(taps.iter()).map(|(&x, &h)| x * h).sum();
            max_tp = max_tp.max(acc.abs());
        }
    }
    max_tp
}

#[test]
fn limiter_reports_exact_lookahead_latency_and_aligns_impulse() {
    let mut limiter = TruePeakLimiter::new(512);
    limiter.set(0.0, 0.0, 0.005, 0.05, RATE);
    assert_eq!(limiter.latency_frames(), 240);

    let mut l = vec![0.0f32; 300];
    let mut r = vec![0.0f32; 300];
    l[0] = 0.1;
    r[0] = -0.1;
    limiter.process_block(&mut l, &mut r);

    for (i, (&sl, &sr)) in l.iter().zip(r.iter()).enumerate() {
        let el = if i == 240 { 0.1 } else { 0.0 };
        let er = if i == 240 { -0.1 } else { 0.0 };
        assert!((sl - el).abs() < 1e-6, "frame {i}: {sl} vs {el}");
        assert!((sr - er).abs() < 1e-6, "frame {i}: {sr} vs {er}");
    }
    assert_eq!(limiter.gain_reduction_db(), 0.0);
}

#[test]
fn limiter_enforces_true_peak_ceiling_on_intersample_signals() {
    let ceiling_db = -0.3f32;
    let limit = f64::from(db_to_gain(ceiling_db));

    let fs4_sine: Vec<f32> = (0..1200)
        .map(|n| {
            (0.99 * std::f64::consts::SQRT_2 * (FRAC_PI_2 * n as f64 + FRAC_PI_4).sin()) as f32
        })
        .collect();
    let alternating: Vec<f32> = [0.95f32, 0.95, -0.95, -0.95]
        .iter()
        .copied()
        .cycle()
        .take(1200)
        .collect();
    let mut burst = vec![0.0f32; 600];
    for (i, slot) in burst[60..260].iter_mut().enumerate() {
        *slot = (3.5 * (i as f64 * 0.37).sin() + 1.8 * (i as f64 * 1.13).cos()) as f32;
    }

    for (name, sig) in [
        ("fs4_sine", &fs4_sine),
        ("alternating", &alternating),
        ("burst", &burst),
    ] {
        let mut limiter = TruePeakLimiter::new(512);
        limiter.set(0.0, ceiling_db, 0.005, 0.05, RATE);
        let mut l = sig.clone();
        let mut r = sig.clone();
        limiter.process_block(&mut l, &mut r);
        let tp_l = reference_true_peak(&l);
        let tp_r = reference_true_peak(&r);
        assert!(
            tp_l <= limit + 1e-4 && tp_r <= limit + 1e-4,
            "{name}: tp_l={tp_l}, tp_r={tp_r}, limit={limit}"
        );
    }
}

#[test]
fn limiter_links_stereo_channels_preserving_ratio() {
    let mut limiter = TruePeakLimiter::new(512);
    limiter.set(-3.0, -3.0, 0.005, 0.05, RATE);
    let latency = limiter.latency_frames() as usize;

    let mut l = vec![0.0f32; 400];
    let mut r = vec![0.0f32; 400];
    for i in 0..32 {
        l[20 + i] = 2.0;
        r[20 + i] = 0.5;
    }
    limiter.process_block(&mut l, &mut r);

    for i in (20 + latency)..(52 + latency) {
        let ratio_l = l[i] / 2.0;
        let ratio_r = r[i] / 0.5;
        assert!(
            (ratio_l - ratio_r).abs() < 1e-5,
            "frame {i}: {ratio_l} vs {ratio_r}"
        );
    }
    assert!(limiter.gain_reduction_db() < 0.0);
}

#[test]
fn limiter_handles_small_lookaheads_subblocks_nonfinite_and_reset_clone() {
    for lookahead in 0..=6usize {
        let mut limiter = TruePeakLimiter::new(lookahead);
        limiter.set(-6.0, -1.0, 0.0, 0.01, RATE);
        limiter.set_lookahead_frames(lookahead);
        assert_eq!(limiter.latency_frames() as usize, lookahead);

        let mut l = [2.0f32, -2.0, 0.5, 0.0];
        let mut r = [1.0f32, -1.0, 0.25, 0.0];
        limiter.process_block(&mut l[..0], &mut r[..0]);
        limiter.process_block(&mut l, &mut r);
        for (&sl, &sr) in l.iter().zip(r.iter()) {
            assert!(sl.is_finite() && sr.is_finite());
        }
        if lookahead == 0 {
            let cap = db_to_gain(-6.0);
            for &sl in &l {
                assert!(sl.abs() <= cap + 1e-6);
            }
        }
    }

    let mut full = TruePeakLimiter::new(256);
    full.set(-6.0, -0.5, 0.002, 0.05, RATE);
    let mut split = full.clone();
    let src_l: Vec<f32> = (0..128).map(|i| (i as f32 * 0.21).sin() * 1.5).collect();
    let src_r: Vec<f32> = (0..128).map(|i| (i as f32 * 0.19).cos() * 1.2).collect();

    let mut fl = src_l.clone();
    let mut fr = src_r.clone();
    full.process_block(&mut fl, &mut fr);

    let mut sl = src_l.clone();
    let mut sr = src_r.clone();
    split.process_block(&mut sl[..11], &mut sr[..11]);
    split.process_block(&mut sl[11..32], &mut sr[11..32]);
    split.process_block(&mut sl[32..65], &mut sr[32..65]);
    split.process_block(&mut sl[65..], &mut sr[65..]);
    assert_eq!(fl, sl);
    assert_eq!(fr, sr);

    let mut fresh = TruePeakLimiter::new(128);
    fresh.set(-6.0, -0.5, 0.001, 0.05, RATE);
    let mut witness = fresh.clone();
    for &bad in &INVALID {
        let (ol, or) = witness.process_frame(bad, bad);
        assert!(ol.is_finite() && or.is_finite());
    }
    witness.reset();
    let mut wl = src_l.clone();
    let mut wr = src_r.clone();
    let mut el = src_l;
    let mut er = src_r;
    witness.process_block(&mut wl, &mut wr);
    fresh.process_block(&mut el, &mut er);
    assert_eq!(wl, el);
    assert_eq!(wr, er);
}

#[test]
fn limiter_short_and_standard_lookaheads_bound_fs4_intersample_peaks() {
    let ceiling_db = -0.3f32;
    let limit = f64::from(db_to_gain(ceiling_db));
    let max_allowed_db = 0.05f64;

    let fs4_0db: Vec<f32> = (0..1200)
        .map(|n| {
            (0.99 * std::f64::consts::SQRT_2 * (FRAC_PI_2 * n as f64 + FRAC_PI_4).sin()) as f32
        })
        .collect();
    let fs4_12db: Vec<f32> = fs4_0db.iter().map(|&s| s * 4.0).collect();
    let alternating: Vec<f32> = [0.95f32, 0.95, -0.95, -0.95]
        .iter()
        .copied()
        .cycle()
        .take(1200)
        .collect();
    let mut burst_24db = vec![0.0f32; 600];
    for (i, slot) in burst_24db[60..260].iter_mut().enumerate() {
        *slot = (16.0 * (i as f64 * 0.37).sin()) as f32;
    }

    for &la in &[1usize, 2, 3, 4, 5, 6, 7, 8, 10, 16, 64, 240] {
        for (name, sig) in [
            ("fs4_0db", &fs4_0db),
            ("fs4_12db", &fs4_12db),
            ("alternating", &alternating),
            ("burst_24db", &burst_24db),
        ] {
            let mut limiter = TruePeakLimiter::new(256);
            limiter.set(0.0, ceiling_db, la as f32 / RATE, 0.05, RATE);
            assert_eq!(limiter.latency_frames() as usize, la);
            let mut l = sig.clone();
            let mut r = sig.clone();
            limiter.process_block(&mut l, &mut r);
            let tp = reference_true_peak(&l).max(reference_true_peak(&r));
            let overshoot_db = 20.0 * (tp / limit).log10();
            assert!(
                overshoot_db <= max_allowed_db,
                "la={la}, {name}: tp={tp:.6}, limit={limit:.6}, overshoot={overshoot_db:.4} dB"
            );
        }

        let mut clean_limiter = TruePeakLimiter::new(256);
        clean_limiter.set(0.0, ceiling_db, la as f32 / RATE, 0.05, RATE);
        let low_freq: Vec<f32> = (0..1024)
            .map(|n| {
                (0.891 * (2.0 * std::f64::consts::PI * 100.0 * n as f64 / 48_000.0).sin()) as f32
            })
            .collect();
        let mut l = low_freq.clone();
        let mut r = low_freq;
        clean_limiter.process_block(&mut l, &mut r);
        assert!(
            clean_limiter.gain_reduction_db() > -0.01,
            "la={la}: false GR {} dB on -1 dBFS 100 Hz sine",
            clean_limiter.gain_reduction_db()
        );
    }
}

#[test]
fn limiter_scales_lookahead_and_release_across_sample_rates() {
    for &rate in &[44_100.0f32, 96_000.0, 192_000.0] {
        let mut limiter = TruePeakLimiter::new(4096);
        let lookahead_sec = 0.005f32;
        limiter.set(-6.0, -0.3, lookahead_sec, 0.05, rate);
        let expected_lat = (f64::from(lookahead_sec) * f64::from(rate)).round() as u32;
        assert_eq!(limiter.latency_frames(), expected_lat);

        let mut l = vec![0.0f32; (rate as usize / 10) + expected_lat as usize + 64];
        let mut r = vec![0.0f32; l.len()];
        for i in 0..64 {
            l[i] = 4.0;
            r[i] = 4.0;
        }
        limiter.process_block(&mut l, &mut r);
        for (&sl, &sr) in l.iter().zip(r.iter()) {
            assert!(sl.is_finite() && sr.is_finite());
        }
        assert!(limiter.gain_reduction_db() > -0.5);
    }
}
