use purloom_dsp::{ms_decode, ms_encode, MidSide, SILENCE_DB};

#[test]
fn mid_side_encode_decode_is_exact_roundtrip_identity() {
    for i in -20..=20 {
        let l = i as f32 * 0.073;
        let r = -(i as f32) * 0.041 + 0.25;
        let (m, s) = ms_encode(l, r);
        let (dl, dr) = ms_decode(m, s);
        assert!((dl - l).abs() < 1e-6);
        assert!((dr - r).abs() < 1e-6);
    }
}

#[test]
fn mid_side_width_zero_mono_one_identity_and_two_wide() {
    let mut ms = MidSide::new();
    assert_eq!(ms.latency_frames(), 0);

    let (l, r) = (0.8f32, -0.2f32);
    assert_eq!(ms.process_frame(l, r), (l, r));

    ms.set(0.0, 0.0, 0.0, 0.0);
    let (ml, mr) = ms.process_frame(l, r);
    assert!((ml - 0.5 * (l + r)).abs() < 1e-6);
    assert_eq!(ml, mr);
    assert_eq!(ms.process_frame(0.7, -0.7), (0.0, 0.0));

    ms.set(2.0, 0.0, 0.0, 0.0);
    let (wl, wr) = ms.process_frame(l, r);
    assert!((wl - (1.5 * l - 0.5 * r)).abs() < 1e-6);
    assert!((wr - (1.5 * r - 0.5 * l)).abs() < 1e-6);
}

#[test]
fn mid_side_gains_balance_and_sanitization() {
    let mut ms = MidSide::new();
    ms.set(1.0, SILENCE_DB, 0.0, 0.0);
    let (sl, sr) = ms.process_frame(0.8, 0.2);
    assert!((sl + sr).abs() < 1e-6);

    ms.set(1.0, 0.0, SILENCE_DB, 0.0);
    let (ml, mr) = ms.process_frame(0.8, 0.2);
    assert!((ml - mr).abs() < 1e-6);

    ms.set_linear(1.0, 1.0, 1.0, -1.0);
    assert_eq!(ms.process_frame(0.7, 0.3), (0.7, 0.0));
    ms.set_linear(1.0, 1.0, 1.0, 1.0);
    assert_eq!(ms.process_frame(0.7, 0.3), (0.0, 0.3));

    ms.set(1.0, 0.0, 0.0, 0.0);
    assert_eq!(ms.process_frame(f32::NAN, f32::INFINITY), (0.0, 0.0));
    assert_eq!(ms.process_frame(1.0e-35, -1.0e-35), (0.0, 0.0));

    let mut l = [0.6, -0.4];
    let mut r = [0.2, 0.8, 0.99];
    ms.process_block(&mut l, &mut r);
    assert_eq!(r[2], 0.99);
}
