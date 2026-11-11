use purloom_dsp::sample_rate::validated;
use purloom_dsp::{Lfo, LfoShape};

#[test]
fn devices_reuse_the_dsp_sample_rate_rule_and_it_matches_an_explicit_48_khz() {
    for raw in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -0.0,
        -44_100.0,
    ] {
        assert_eq!(validated(raw), 48_000.0);
        let mut through_the_entrypoint = Lfo::new(11);
        through_the_entrypoint.set_rate(3.0, validated(raw));
        let mut direct = Lfo::new(11);
        direct.set_rate(3.0, raw);
        let mut explicit = Lfo::new(11);
        explicit.set_rate(3.0, 48_000.0);
        assert_eq!(through_the_entrypoint, explicit);
        assert_eq!(direct, explicit);
        assert_eq!(
            direct.advance(4_800, LfoShape::SmoothRandom),
            explicit.advance(4_800, LfoShape::SmoothRandom)
        );
    }
    for raw in [8_000.0f32, 44_100.0, 96_000.0] {
        assert_eq!(validated(raw), raw);
    }
}
