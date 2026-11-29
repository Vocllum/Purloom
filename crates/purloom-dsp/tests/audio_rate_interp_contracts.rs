use purloom_dsp::{
    catmull_rom, cubic_hermite, render_slope, AudioRateCubic, AudioRateRamp, AudioRateSmoother,
    LinearSlope,
};

#[test]
fn render_slope_matches_f64_reference_and_subblock_splits() {
    let slope = LinearSlope {
        from: -0.75,
        to: 1.25,
    };
    let mut full = [0.0f32; 32];
    render_slope(slope, 0, 32, &mut full);

    for (i, &val) in full.iter().enumerate() {
        let expected = (-0.75f64 + 2.0f64 * ((i + 1) as f64 / 32.0)) as f32;
        assert_eq!(val, expected);
    }

    let mut part_a = [0.0f32; 11];
    let mut part_b = [0.0f32; 21];
    render_slope(slope, 0, 32, &mut part_a);
    render_slope(slope, 11, 32, &mut part_b);
    assert_eq!(part_a, full[..11]);
    assert_eq!(part_b, full[11..]);

    let mut empty = [];
    render_slope(slope, 0, 0, &mut empty);
    let mut single = [0.0f32; 1];
    render_slope(slope, 0, 0, &mut single);
    assert_eq!(single[0], 1.25);
}

#[test]
fn audio_rate_ramp_sanitizes_and_hits_exact_target() {
    let mut ramp = AudioRateRamp::new(f32::NAN);
    assert_eq!(ramp.value(), 0.0);
    ramp.set_target(1.0, 16);
    assert!(ramp.is_active());

    let mut out = [0.0f32; 20];
    ramp.process_block(&mut out);
    assert!(!ramp.is_active());
    assert_eq!(out[15], 1.0);
    assert_eq!(out[19], 1.0);

    ramp.set_target(f32::INFINITY, 4);
    for _ in 0..4 {
        assert!(ramp.next_sample().is_finite());
    }
    assert_eq!(ramp.value(), 0.0);
}

#[test]
fn audio_rate_smoother_flushes_denormals_and_validates_rate() {
    let mut zero_time = AudioRateSmoother::new(0.0, 0.0, 0.0);
    assert_eq!(zero_time.process_sample(0.75), 0.75);

    let mut smoother = AudioRateSmoother::new(0.002, 48_000.0, 1.0e-25);
    for _ in 0..2_000 {
        let out = smoother.process_sample(0.0);
        assert!(out == 0.0 || out.abs() >= 1.0e-30);
    }
    assert_eq!(smoother.value(), 0.0);

    let mut bad = AudioRateSmoother::new(0.01, -44_100.0, 0.0);
    let mut expected = AudioRateSmoother::new(0.01, 48_000.0, 0.0);
    assert_eq!(bad.process_sample(1.0), expected.process_sample(1.0));
    assert_eq!(bad.process_sample(f32::NAN), expected.process_sample(0.0));
}

#[test]
fn catmull_rom_and_cubic_hermite_reproduce_polynomials_and_c1_continuity() {
    let f = |x: f64| 0.35 * x * x - 0.8 * x + 1.25;
    let y0 = f(0.0) as f32;
    let y1 = f(1.0) as f32;
    let y2 = f(2.0) as f32;
    let y3 = f(3.0) as f32;
    let y4 = f(4.0) as f32;

    assert!((catmull_rom(y0, y1, y2, y3, 0.0) - y1).abs() < 1e-6);
    assert!((catmull_rom(y0, y1, y2, y3, 1.0) - y2).abs() < 1e-6);
    for step in 0..=16 {
        let t = step as f32 / 16.0;
        let expected = f(1.0 + f64::from(t)) as f32;
        let actual = catmull_rom(y0, y1, y2, y3, t);
        assert!(
            (actual - expected).abs() < 1e-5,
            "t={t}: {actual} vs {expected}"
        );
    }

    let eps = 1e-4f32;
    let left_deriv =
        (catmull_rom(y0, y1, y2, y3, 1.0) - catmull_rom(y0, y1, y2, y3, 1.0 - eps)) / eps;
    let right_deriv = (catmull_rom(y1, y2, y3, y4, eps) - catmull_rom(y1, y2, y3, y4, 0.0)) / eps;
    assert!((left_deriv - right_deriv).abs() < 1e-2);

    assert!((cubic_hermite(1.0, 3.0, 2.0, 2.0, 0.5) - 2.0).abs() < 1e-6);
    assert_eq!(catmull_rom(f32::NAN, 1.0, 2.0, f32::INFINITY, 0.0), 1.0);
}

#[test]
fn audio_rate_cubic_subblock_slice_matches_full_block() {
    let mut cubic = AudioRateCubic::new(0.0);
    cubic.push_control(0.25);
    cubic.push_control(0.75);
    cubic.push_control(0.5);

    let mut full = [0.0f32; 32];
    cubic.render_slice(0, 32, &mut full);

    let mut part_a = [0.0f32; 11];
    let mut part_b = [0.0f32; 21];
    cubic.render_slice(0, 32, &mut part_a);
    cubic.render_slice(11, 32, &mut part_b);
    assert_eq!(part_a, full[..11]);
    assert_eq!(part_b, full[11..]);

    let mut streamed = cubic;
    let mut block_out = [0.0f32; 32];
    streamed.render_block(0.1, &mut block_out);
    assert!((block_out[31] - 0.5).abs() < 1e-6);

    let snapshot = streamed;
    streamed.render_block(0.99, &mut []);
    assert_eq!(streamed, snapshot);
}
