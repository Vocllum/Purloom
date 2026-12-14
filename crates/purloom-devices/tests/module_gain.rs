use purloom_devices::{ModuleEntry, ModuleRegistry, StereoEffect};

fn gain_entry() -> ModuleEntry {
    ModuleRegistry::builtin()
        .get("purloom.gain", 1)
        .unwrap()
        .clone()
}

fn gain_for(db: f32) -> Box<dyn StereoEffect> {
    (gain_entry().build)(&[db], 48_000)
}

fn unit_gain(effect: &mut dyn StereoEffect) -> f32 {
    let (mut left, mut right) = ([1.0f32], [-1.0f32]);
    effect.process(&mut left, &mut right);
    assert_eq!(left[0], -right[0], "both channels get the same gain");
    left[0]
}

fn ulp(expected: f64) -> f64 {
    let nearest = expected.abs() as f32;
    f64::from(f32::from_bits(nearest.to_bits() + 1)) - f64::from(nearest)
}

fn assert_within_one_ulp(actual: f32, expected: f64, label: &str) {
    let error = (f64::from(actual) - expected).abs();
    assert!(
        error <= ulp(expected),
        "{label}: {actual:e} against {expected:e}, error {:.3} ulp",
        error / ulp(expected)
    );
}

#[test]
fn the_gain_matches_the_f64_formula_within_one_ulp_over_the_whole_range() {
    let mut points: Vec<f32> = (-1199..=240).map(|step| step as f32 * 0.1).collect();
    points.extend([
        -119.999, -119.9, -100.0, -84.302_04, -60.0, -40.0, -20.0, -6.0206, -3.0, -1.0, -0.1,
        -0.001, 0.001, 0.1, 1.0, 3.0, 6.0206, 12.0, 20.0, 23.999, 24.0,
    ]);
    for db in points {
        let mut effect = gain_for(db);
        let expected = 10f64.powf(f64::from(db) / 20.0);
        assert_within_one_ulp(unit_gain(effect.as_mut()), expected, &format!("{db} dB"));
    }
}

#[test]
fn zero_db_is_exactly_one_and_minus_120_db_is_exactly_zero() {
    let samples = [
        0.3f32,
        -0.7,
        1.0,
        -1.0,
        1e-30,
        f32::MIN_POSITIVE,
        1e-40,
        123_456.78,
        f32::MAX,
        0.0,
        -0.0,
    ];
    let mut effect = gain_for(0.0);
    let (mut left, mut right) = (samples, samples.map(|sample| -sample));
    effect.process(&mut left, &mut right);
    for (index, sample) in samples.iter().enumerate() {
        assert_eq!(left[index].to_bits(), sample.to_bits(), "left {sample:e}");
        assert_eq!(
            right[index].to_bits(),
            (-sample).to_bits(),
            "right {sample:e}"
        );
    }

    let mut effect = gain_for(-120.0);
    let (mut left, mut right) = (samples, samples.map(|sample| -sample));
    effect.process(&mut left, &mut right);
    assert!(left.iter().chain(&right).all(|sample| *sample == 0.0));
    assert_eq!(unit_gain(effect.as_mut()), 0.0);
}

#[test]
fn the_documented_sign_and_factor_of_the_decibel_conversion_hold() {
    assert_within_one_ulp(unit_gain(gain_for(-6.0206).as_mut()), 0.5, "-6.0206 dB");
    assert_within_one_ulp(unit_gain(gain_for(6.0206).as_mut()), 2.0, "+6.0206 dB");
    assert_eq!(unit_gain(gain_for(20.0).as_mut()), 10.0);
    assert_eq!(unit_gain(gain_for(-20.0).as_mut()), 0.1);
    assert!(unit_gain(gain_for(-1.0).as_mut()) < 1.0);
    assert!(unit_gain(gain_for(1.0).as_mut()) > 1.0);
}

#[test]
fn stored_values_reach_the_gain_through_the_registry_mapping() {
    let entry = gain_entry();
    let default = entry.actual_values(std::iter::empty());
    let mut effect = (entry.build)(&default.values, 44_100);
    let (mut left, mut right) = ([0.37f32, -0.91], [0.5f32, 0.125]);
    effect.process(&mut left, &mut right);
    assert_eq!(
        [left[0], left[1], right[0], right[1]].map(f32::to_bits),
        [0.37f32, -0.91, 0.5, 0.125].map(f32::to_bits)
    );

    let silent = entry.actual_values([("gain_db", 0.0)]);
    assert_eq!(
        unit_gain((entry.build)(&silent.values, 44_100).as_mut()),
        0.0
    );

    for stored in [0.1f64, 0.25, 0.5, 0.75, 0.8333, 0.9, 1.0] {
        let actual = entry.actual_values([("gain_db", stored)]);
        let db = (-120.0 + 144.0 * f64::from(stored as f32)) as f32;
        let expected = 10f64.powf(f64::from(db) / 20.0);
        let mut effect = (entry.build)(&actual.values, 96_000);
        assert_within_one_ulp(
            unit_gain(effect.as_mut()),
            expected,
            &format!("stored {stored}"),
        );
    }
    let loudest = entry.actual_values([("gain_db", 1.0)]);
    assert_within_one_ulp(
        unit_gain((entry.build)(&loudest.values, 48_000).as_mut()),
        10f64.powf(1.2),
        "+24 dB",
    );
}

#[test]
fn the_two_channels_are_scaled_independently_and_never_swapped() {
    let mut effect = gain_for(-6.0206);
    let mut left: Vec<f32> = (0..64).map(|n| 0.01 * n as f32).collect();
    let mut right: Vec<f32> = (0..64).map(|n| -0.5 + 0.003 * n as f32).collect();
    let (original_left, original_right) = (left.clone(), right.clone());
    effect.process(&mut left, &mut right);
    let gain = 10f64.powf(-6.0206f32 as f64 / 20.0);
    for n in 0..64 {
        assert_within_one_ulp(left[n], f64::from(original_left[n]) * gain, "left");
        assert_within_one_ulp(right[n], f64::from(original_right[n]) * gain, "right");
    }
}

#[test]
fn values_outside_the_range_clamp_and_unusable_values_fall_back_to_the_default() {
    let entry = gain_entry();
    let gain_of = |values: &[f32]| unit_gain((entry.build)(values, 48_000).as_mut());
    assert_eq!(gain_of(&[]), 1.0);
    assert_eq!(gain_of(&[f32::NAN]), 1.0);
    assert_eq!(gain_of(&[f32::INFINITY]), 1.0);
    assert_eq!(gain_of(&[f32::NEG_INFINITY]), 1.0);
    assert_eq!(gain_of(&[-500.0]), 0.0);
    assert_eq!(gain_of(&[-121.0]), 0.0);
    assert_eq!(gain_of(&[500.0]), gain_of(&[24.0]));
    assert_eq!(gain_of(&[0.0, 12.0, 7.0]), 1.0);
}

#[test]
fn a_gain_has_no_tail_at_any_setting_or_rate() {
    let entry = gain_entry();
    for db in [-120.0f32, -60.0, 0.0, 12.0, 24.0] {
        for rate in [8_000, 48_000, 192_000] {
            assert_eq!((entry.build)(&[db], rate).tail_frames(), 0);
        }
    }
}

#[test]
fn factory_gain_presets_match_their_labels_in_the_stereo_processor() {
    let entry = gain_entry();
    let cases = [
        ("Init", 0.0),
        ("Trim -6 dB", -6.0),
        ("Boost +3 dB", 3.0),
        ("Soft Pad -12 dB", -12.0),
    ];
    let mut mismatched = Vec::new();
    for (name, displayed_db) in cases {
        let params = purloom_devices::resolve_preset_params("purloom.gain-effect", name)
            .expect("built-in gain preset");
        let actual = entry.actual_values([("gain_db", f64::from(params["gain_db"]))]);
        let signal = unit_gain((entry.build)(&actual.values, 48_000).as_mut());
        let measured_db = 20.0 * signal.log10();
        if !measured_db.is_finite() || (measured_db - displayed_db).abs() > 0.0001 {
            mismatched.push((name, measured_db));
        }
    }
    assert!(
        mismatched.is_empty(),
        "preset / measured dB: {mismatched:?}"
    );
}
