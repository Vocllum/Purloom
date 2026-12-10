use purloom_engine::{audible, bus_target, pan_gains};

fn ulp_distance(a: f32, b: f32) -> u32 {
    a.to_bits().abs_diff(b.to_bits())
}

#[test]
fn the_default_mix_is_unity_on_both_sides() {
    assert_eq!(pan_gains(0.0), [1.0, 1.0]);
    assert_eq!(bus_target(1.0, 0.0, true), [1.0, 1.0]);
    assert_eq!(pan_gains(-0.0), [1.0, 1.0]);
}

#[test]
fn the_near_side_keeps_unity_and_the_far_side_follows_the_equal_power_curve() {
    let literals = [
        (0.1, 0.9184582380052831),
        (0.25, 0.7856949583871021),
        (0.5, 0.541196100146197),
        (0.75, 0.275899379282943),
        (0.9, 0.11095791726984727),
    ];
    for (pan, far) in literals {
        let [left, right] = pan_gains(pan);
        assert_eq!(right, 1.0, "pan {pan}");
        assert!(
            (left - far).abs() <= 4e-16,
            "pan {pan}: {left} against {far}"
        );
        let [left, right] = pan_gains(-pan);
        assert_eq!(left, 1.0, "pan {}", -pan);
        assert!(
            (right - far).abs() <= 4e-16,
            "pan {}: {right} against {far}",
            -pan
        );
    }
}

#[test]
fn half_pan_leaves_the_far_side_at_minus_5_33_db() {
    let literal = 0.541_196_100_146_197_f64 as f32;
    let [left, right] = bus_target(1.0, 0.5, true);
    assert_eq!(right, 1.0);
    assert!(ulp_distance(left, literal) <= 1, "{left} against {literal}");
    let [left, right] = bus_target(1.0, -0.5, true);
    assert_eq!(left, 1.0);
    assert!(
        ulp_distance(right, literal) <= 1,
        "{right} against {literal}"
    );
    let db = 20.0 * f64::from(right).log10();
    assert!((db + 5.33).abs() < 0.005, "{db}");
}

#[test]
fn a_hard_pan_silences_the_far_side_exactly() {
    let [left, right] = bus_target(1.0, 1.0, true);
    assert_eq!((left.to_bits(), right), (0, 1.0));
    let [left, right] = bus_target(1.0, -1.0, true);
    assert_eq!((left, right.to_bits()), (1.0, 0));
    assert_eq!(pan_gains(1.0), [0.0, 1.0]);
    assert_eq!(pan_gains(-1.0), [1.0, 0.0]);
}

#[test]
fn the_far_side_falls_monotonically_and_the_sides_mirror_each_other() {
    let mut previous = 1.0_f64;
    for step in 1..=200 {
        let pan = f64::from(step) / 200.0;
        let [far, near] = pan_gains(pan);
        assert_eq!(near, 1.0);
        assert!(far < previous, "pan {pan}: {far} is not below {previous}");
        previous = far;
        assert_eq!(pan_gains(-pan), [near, far], "pan {pan}");
    }
    assert_eq!(previous, 0.0);
}

#[test]
fn the_total_power_of_the_far_side_is_the_equal_power_complement() {
    for step in 0..=100 {
        let pan = f64::from(step) / 100.0;
        let far = pan_gains(pan)[0];
        let angle = (1.0 - pan) * std::f64::consts::FRAC_PI_4;
        let expected = 2.0 * angle.sin().powi(2);
        assert!((far * far - expected).abs() < 1e-15, "pan {pan}");
    }
}

#[test]
fn gain_scales_both_sides_and_is_rounded_to_f32_once() {
    for gain in [0.0, 0.5, 1.0, 2.0, 4.0] {
        for pan in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let [pan_left, pan_right] = pan_gains(pan);
            let expected = [(gain * pan_left) as f32, (gain * pan_right) as f32];
            assert_eq!(
                bus_target(gain, pan, true),
                expected,
                "gain {gain}, pan {pan}"
            );
        }
    }
    let mut double_rounding_differs = 0;
    for gain_step in 1..=60 {
        for pan_step in -30..=30 {
            let (gain, pan) = (f64::from(gain_step) * 0.0613, f64::from(pan_step) / 30.0);
            let [left, right] = pan_gains(pan);
            let expected = [(gain * left) as f32, (gain * right) as f32];
            assert_eq!(
                bus_target(gain, pan, true),
                expected,
                "gain {gain}, pan {pan}"
            );
            let twice = [
                (gain as f32) * (left as f32),
                (gain as f32) * (right as f32),
            ];
            if twice != expected {
                double_rounding_differs += 1;
            }
        }
    }
    assert!(double_rounding_differs > 100, "{double_rounding_differs}");
}

#[test]
fn silenced_tracks_get_exactly_positive_zero() {
    for (gain, pan) in [(1.0, 0.0), (4.0, 1.0), (0.5, -0.3)] {
        let [left, right] = bus_target(gain, pan, false);
        assert_eq!((left.to_bits(), right.to_bits()), (0, 0));
    }
    let [left, right] = bus_target(0.0, 0.0, true);
    assert_eq!((left.to_bits(), right.to_bits()), (0, 0));
}

#[test]
fn out_of_range_pan_is_clamped_and_not_a_number_stays_visible() {
    assert_eq!(pan_gains(5.0), pan_gains(1.0));
    assert_eq!(pan_gains(-5.0), pan_gains(-1.0));
    assert_eq!(pan_gains(f64::INFINITY), pan_gains(1.0));
    let [left, right] = bus_target(1.0, f64::NAN, true);
    assert!(left.is_nan() && right.is_nan());
}

#[test]
fn solo_silences_everything_else_and_overrides_the_same_track_mute() {
    assert!(audible(false, false, false));
    assert!(!audible(false, false, true));
    assert!(audible(false, true, false));
    assert!(!audible(false, true, true));
    assert!(audible(true, true, false));
    assert!(audible(true, true, true));
    assert!(!audible(true, false, false));
    assert!(!audible(true, false, true));
}

#[test]
fn a_soloed_track_is_heard_with_its_own_gain_and_pan() {
    let heard = audible(true, true, true);
    assert_eq!(bus_target(0.5, 1.0, heard), [0.0, 0.5]);
    let unsoloed = audible(true, false, false);
    assert_eq!(bus_target(0.5, 1.0, unsoloed), [0.0, 0.0]);
}
