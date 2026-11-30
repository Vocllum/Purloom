use std::f64::consts::TAU;

pub(crate) const A2_HZ: f64 = 110.0;
pub(crate) const C3_HZ: f64 = 130.8128;
pub(crate) const E5_HZ: f64 = 659.2551;
pub(crate) const G5_HZ: f64 = 783.9909;
pub(crate) const A5_HZ: f64 = 880.0;

const KICK_START_HZ: f64 = 160.0;
const KICK_END_HZ: f64 = 48.0;
const KICK_SWEEP_SECONDS: f64 = 0.035;
const KICK_DECAY_SECONDS: f64 = 0.08;
const KICK_FADE_SECONDS: f64 = 0.015;
const KICK_PEAK: f64 = 0.19;

const BASS_DECAY_SECONDS: f64 = 0.35;
const BASS_ATTACK_SECONDS: f64 = 0.008;
const BASS_FADE_SECONDS: f64 = 0.04;
const BASS_OVERTONE: f64 = 0.3;
const BASS_OVERTONE_SKEW_CYCLES: f64 = 0.1;
const BASS_PEAK: f64 = 0.26;

const LEAD_BODY_SECONDS: f64 = 0.12;
const LEAD_OVERTONE_SECONDS: f64 = 0.05;
const LEAD_OVERTONE: f64 = 0.25;
const LEAD_ATTACK_SECONDS: f64 = 0.003;
const LEAD_FADE_SECONDS: f64 = 0.02;
const LEAD_PEAK: f64 = 0.17;

const SINE_TERMS: [f64; 8] = [
    1.0,
    -1.0 / 6.0,
    1.0 / 120.0,
    -1.0 / 5_040.0,
    1.0 / 362_880.0,
    -1.0 / 39_916_800.0,
    1.0 / 6_227_020_800.0,
    -1.0 / 1_307_674_368_000.0,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Sound {
    Kick,
    Bass(f64),
    Lead(f64),
}

impl Sound {
    pub(crate) fn channels(self) -> u16 {
        match self {
            Self::Bass(_) => 2,
            Self::Kick | Self::Lead(_) => 1,
        }
    }

    pub(crate) fn render(self, rate: u32, frames: usize) -> Vec<f32> {
        match self {
            Self::Kick => kick(rate, frames),
            Self::Bass(hertz) => bass(rate, frames, hertz),
            Self::Lead(hertz) => lead(rate, frames, hertz),
        }
    }
}

fn kick(rate: u32, frames: usize) -> Vec<f32> {
    let mut sweep = Decay::new(rate, KICK_SWEEP_SECONDS);
    let mut loudness = Decay::new(rate, KICK_DECAY_SECONDS);
    let fade = frames_in(rate, KICK_FADE_SECONDS);
    let mut cycles = 0.0;
    (0..frames)
        .map(|index| {
            let hertz = KICK_END_HZ + (KICK_START_HZ - KICK_END_HZ) * sweep.advance();
            let value = sine(cycles) * loudness.advance() * ramp(frames - 1 - index, fade);
            cycles += hertz / f64::from(rate);
            (KICK_PEAK * value) as f32
        })
        .collect()
}

fn bass(rate: u32, frames: usize, hertz: f64) -> Vec<f32> {
    let mut loudness = Decay::new(rate, BASS_DECAY_SECONDS);
    let attack = frames_in(rate, BASS_ATTACK_SECONDS);
    let fade = frames_in(rate, BASS_FADE_SECONDS);
    let mut samples = Vec::with_capacity(frames * 2);
    for index in 0..frames {
        let cycles = hertz * index as f64 / f64::from(rate);
        let envelope = loudness.advance() * ramp(index, attack) * ramp(frames - 1 - index, fade);
        for skew in [BASS_OVERTONE_SKEW_CYCLES, -BASS_OVERTONE_SKEW_CYCLES] {
            let value = sine(cycles) + BASS_OVERTONE * sine(2.0 * cycles + skew);
            samples.push((BASS_PEAK * envelope * value) as f32);
        }
    }
    samples
}

fn lead(rate: u32, frames: usize, hertz: f64) -> Vec<f32> {
    let mut body = Decay::new(rate, LEAD_BODY_SECONDS);
    let mut overtone = Decay::new(rate, LEAD_OVERTONE_SECONDS);
    let attack = frames_in(rate, LEAD_ATTACK_SECONDS);
    let fade = frames_in(rate, LEAD_FADE_SECONDS);
    (0..frames)
        .map(|index| {
            let cycles = hertz * index as f64 / f64::from(rate);
            let envelope = ramp(index, attack) * ramp(frames - 1 - index, fade);
            let value = body.advance() * sine(cycles)
                + LEAD_OVERTONE * overtone.advance() * sine(2.0 * cycles);
            (LEAD_PEAK * envelope * value) as f32
        })
        .collect()
}

fn frames_in(rate: u32, seconds: f64) -> usize {
    (f64::from(rate) * seconds) as usize
}

fn ramp(position: usize, length: usize) -> f64 {
    if position >= length {
        1.0
    } else {
        position as f64 / length as f64
    }
}

// sin(2*pi*cycles) as the Taylor series of sin(x) through x^15 on [-pi/2, pi/2] (error below 1e-11).
fn sine(cycles: f64) -> f64 {
    let fraction = cycles - cycles.floor();
    let folded = if fraction > 0.75 {
        fraction - 1.0
    } else if fraction > 0.25 {
        0.5 - fraction
    } else {
        fraction
    };
    let x = folded * TAU;
    let square = x * x;
    x * SINE_TERMS
        .iter()
        .rev()
        .fold(0.0, |sum, term| sum * square + term)
}

struct Decay {
    level: f64,
    factor: f64,
}

impl Decay {
    fn new(rate: u32, seconds: f64) -> Self {
        let step = 1.0 / (f64::from(rate) * seconds);
        // exp(-step) as its Taylor series through step^5.
        let factor = 1.0
            - step
                * (1.0 - step / 2.0 * (1.0 - step / 3.0 * (1.0 - step / 4.0 * (1.0 - step / 5.0))));
        Self { level: 1.0, factor }
    }

    fn advance(&mut self) -> f64 {
        let level = self.level;
        self.level *= self.factor;
        level
    }
}

#[cfg(test)]
mod tests {
    use super::{ramp, sine, Decay};

    #[test]
    fn the_polynomial_sine_follows_the_library_sine_over_many_cycles() {
        let mut worst = 0.0_f64;
        for step in -40_000..40_000 {
            let cycles = f64::from(step) / 997.0;
            let expected = (std::f64::consts::TAU * cycles).sin();
            worst = worst.max((sine(cycles) - expected).abs());
        }
        assert!(worst < 1e-9, "{worst}");
    }

    #[test]
    fn the_polynomial_sine_hits_the_quarter_points() {
        for (cycles, expected) in [
            (0.0, 0.0),
            (0.25, 1.0),
            (0.5, 0.0),
            (0.75, -1.0),
            (1.0, 0.0),
        ] {
            assert!((sine(cycles) - expected).abs() < 1e-9, "{cycles}");
        }
    }

    #[test]
    fn the_decay_follows_the_exponential_to_a_billionth() {
        for (rate, seconds) in [(44_100_u32, 0.08), (48_000, 0.35), (96_000, 0.05)] {
            let mut decay = Decay::new(rate, seconds);
            let frames = (f64::from(rate) * seconds * 4.0) as usize;
            let mut worst = 0.0_f64;
            for index in 0..frames {
                let expected = (-(index as f64) / (f64::from(rate) * seconds)).exp();
                worst = worst.max((decay.advance() - expected).abs());
            }
            assert!(worst < 1e-9, "{rate} Hz, {seconds} s: {worst}");
        }
    }

    #[test]
    fn a_ramp_rises_in_whole_steps_and_a_zero_length_is_instant() {
        assert_eq!(ramp(0, 4), 0.0);
        assert_eq!(ramp(1, 4), 0.25);
        assert_eq!(ramp(3, 4), 0.75);
        assert_eq!(ramp(4, 4), 1.0);
        assert_eq!(ramp(0, 0), 1.0);
    }
}
