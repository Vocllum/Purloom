use purloom_dsp::{Compressor, PeakingEq, Reverb};

const RATE: f32 = 48_000.0;

#[test]
fn compressor_limits_steady_tone_above_threshold_with_high_ratio() {
    let mut compressor = Compressor::new();
    compressor.set(-12.0, 100.0, 0.001, 0.05, 0.0, RATE);
    for _ in 0..(RATE as usize / 10) {
        let _ = compressor.process(1.0);
    }
    let out = compressor.process(1.0);
    let expected = 10f32.powf(-12.0 / 20.0);
    assert!(
        (out.abs() - expected).abs() < 0.02,
        "got {} expected about {}",
        out.abs(),
        expected
    );
}

#[test]
fn compressor_attack_and_release_move_gain_over_configured_times() {
    let mut compressor = Compressor::new();
    compressor.set(-12.0, 100.0, 0.01, 0.05, 0.0, RATE);

    let attack_samples = (0.01 * RATE) as usize;
    let mut attack = Vec::with_capacity(attack_samples);
    for _ in 0..attack_samples {
        attack.push(compressor.process(1.0).abs());
    }
    assert!(attack[0] > 0.9, "starts open {}", attack[0]);
    assert!(
        *attack.last().unwrap() < 0.35,
        "closes after attack {}",
        attack.last().unwrap()
    );

    let release_samples = (0.05 * RATE) as usize;
    let mut release = Vec::with_capacity(release_samples);
    for _ in 0..release_samples {
        release.push(compressor.process(0.0).abs());
    }
    assert!(
        release[0] < 0.35,
        "still closed at release start {}",
        release[0]
    );
    let reopen = compressor.process(1.0).abs();
    assert!(reopen > 0.85, "opens after release {}", reopen);
}

#[test]
fn peaking_eq_is_unity_at_zero_gain_and_boosts_the_centre() {
    let mut flat = PeakingEq::new();
    flat.set(1_000.0, 1.0, 0.0, RATE);
    let mut boost = PeakingEq::new();
    boost.set(1_000.0, 1.0, 12.0, RATE);
    let mut cut = PeakingEq::new();
    cut.set(1_000.0, 1.0, -12.0, RATE);
    let mut boost_far = PeakingEq::new();
    boost_far.set(1_000.0, 1.0, 12.0, RATE);

    let mut flat_out = Vec::new();
    let mut boost_out = Vec::new();
    let mut cut_out = Vec::new();
    let mut far_out = Vec::new();
    for n in 0..4_800 {
        let t = n as f32 / RATE;
        let centre = (2.0 * std::f32::consts::PI * 1_000.0 * t).sin();
        let far = (2.0 * std::f32::consts::PI * 8_000.0 * t).sin();
        flat_out.push(flat.process(centre));
        boost_out.push(boost.process(centre));
        cut_out.push(cut.process(centre));
        far_out.push(boost_far.process(far));
    }

    let mid = |xs: &[f32]| {
        let slice = &xs[2_400..];
        slice.iter().map(|x| x.abs()).sum::<f32>() / slice.len() as f32
    };
    let flat_level = mid(&flat_out);
    let boost_level = mid(&boost_out);
    let cut_level = mid(&cut_out);
    let far_level = mid(&far_out);
    let expected_mean = 2.0 / std::f32::consts::PI;
    assert!(
        (flat_level - expected_mean).abs() < 0.05,
        "flat {}",
        flat_level
    );
    assert!(
        boost_level > flat_level * 3.0,
        "boost {}",
        boost_level / flat_level
    );
    assert!(
        cut_level < flat_level * 0.4,
        "cut {}",
        cut_level / flat_level
    );
    assert!(
        (far_level - flat_level).abs() < 0.08,
        "far leaked {}",
        far_level
    );
}

#[test]
fn reverb_passthrough_and_decaying_impulse_are_deterministic() {
    let mut dry = Reverb::new(4_000);
    dry.set(0.0, 0.5, 0.5, 1.0);
    let mut wet = Reverb::new(4_000);
    wet.set(1.0, 0.5, 0.5, 0.0);
    let mut wet2 = Reverb::new(4_000);
    wet2.set(1.0, 0.5, 0.5, 0.0);

    let mut a = Vec::new();
    let mut b = Vec::new();
    for n in 0..24_000 {
        let x = if n == 0 { 1.0 } else { 0.0 };
        a.push(wet.process(x));
        b.push(wet2.process(x));
    }
    assert_eq!(a, b);

    let mut dry_out = Vec::new();
    for n in 0..64 {
        let x = if n == 0 { 1.0 } else { 0.0 };
        dry_out.push(dry.process(x));
    }
    assert!((dry_out[0] - 1.0).abs() < 1e-6);
    assert!(dry_out[1..].iter().all(|x| x.abs() < 1e-6));

    let peak = a.iter().map(|x| x.abs()).fold(0.0_f32, f32::max);
    assert!(peak > 0.01, "impulse peak {}", peak);
    let early = a[1_000..3_000].iter().map(|x| x * x).sum::<f32>();
    let late = a[20_000..].iter().map(|x| x * x).sum::<f32>();
    assert!(early > late * 4.0, "early {} late {}", early, late);
}

#[test]
fn effects_reject_nothing_at_construction_and_stay_finite() {
    let mut compressor = Compressor::new();
    let mut eq = PeakingEq::new();
    let mut reverb = Reverb::new(4_000);
    compressor.set(-6.0, 4.0, 0.005, 0.05, 3.0, RATE);
    eq.set(2_000.0, 0.7, 6.0, RATE);
    reverb.set(0.4, 0.7, 0.3, 0.8);
    for n in 0..1_000 {
        let x = ((n as f32) * 0.01).sin();
        let y = reverb.process(eq.process(compressor.process(x)));
        assert!(y.is_finite(), "non-finite at {}", n);
    }
}

#[test]
fn compressor_composition_matches_exposed_kernels_and_below_threshold_makeup() {
    use purloom_dsp::{apply_gain, GainComputer, PeakFollower};
    let mut compressor = Compressor::new();
    compressor.set(-12.0, 4.0, 0.01, 0.05, 6.0, RATE);
    let mut follower = PeakFollower::new();
    follower.set(0.01, 0.05, RATE);
    let mut gain = GainComputer::new();
    gain.set(-12.0, 4.0, 6.0);
    for n in 0..8_000 {
        let input = if n < 1_000 {
            0.05
        } else {
            (n as f32 * 0.01).sin()
        };
        let expected = apply_gain(input, gain.process(follower.process(input)));
        assert_eq!(compressor.process(input), expected);
        if n < 1_000 {
            assert!((expected - 0.05 * 10f32.powf(6.0 / 20.0)).abs() < 1e-6);
        }
    }
}
