use purloom_dsp::{Biquad, BiquadCoefficients, PeakingEq};

const RATE: f32 = 48_000.0;

fn sections() -> Vec<BiquadCoefficients> {
    let mut all = Vec::new();
    for frequency in [20.0, 100.0, 1_000.0, 10_000.0, 20_000.0] {
        for q in [0.1, 0.707, 4.0, 40.0] {
            for gain in [-24.0, -6.0, 0.0, 6.0, 24.0] {
                all.push(BiquadCoefficients::peaking(frequency, q, gain, RATE));
            }
        }
    }
    all
}

fn partners(index: usize, all: &[BiquadCoefficients]) -> [BiquadCoefficients; 2] {
    [
        all[(index * 7 + 3) % all.len()],
        all[(index * 13 + 5) % all.len()],
    ]
}

fn noise(len: usize) -> Vec<f32> {
    let mut state = 0x9E37_79B9_u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / 8_388_608.0 - 1.0
        })
        .collect()
}

#[test]
fn a_blend_has_the_two_sections_as_its_exact_ends() {
    let all = sections();
    for (index, &from) in all.iter().enumerate() {
        for to in partners(index, &all) {
            assert_eq!(from.lerp(to, 0.0), from);
            assert_eq!(from.lerp(to, 1.0), to);
        }
    }
}

#[test]
fn a_blend_of_two_peaking_sections_stays_finite_and_bounded() {
    let all = sections();
    let input = noise(4_000);
    let mut worst = 0.0_f32;
    for (index, &from) in all.iter().enumerate() {
        for to in partners(index, &all) {
            for t in [0.25, 0.5, 0.75] {
                let mut biquad = Biquad::new();
                biquad.set_coefficients(from.lerp(to, t));
                for &sample in &input {
                    let heard = biquad.process(sample);
                    assert!(heard.is_finite(), "blend {index} at {t} produced {heard}");
                    worst = worst.max(heard.abs());
                }
            }
        }
    }
    assert!(worst < 1_000.0, "the largest output was {worst}");
}

#[test]
fn a_peaking_eq_given_its_coefficients_renders_what_it_renders_when_told_the_parameters() {
    let input = noise(2_000);
    let mut told = PeakingEq::new();
    told.set(1_500.0, 2.5, 9.0, RATE);
    let mut given = PeakingEq::new();
    given.set_coefficients(BiquadCoefficients::peaking(1_500.0, 2.5, 9.0, RATE));
    for &sample in &input {
        assert_eq!(
            told.process(sample).to_bits(),
            given.process(sample).to_bits()
        );
    }
}
