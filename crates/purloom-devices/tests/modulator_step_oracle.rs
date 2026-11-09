mod common;

use purloom_devices::modulator::{ModulatorError, Polarity, Rate, StepSource, Tick, MAX_STEPS};
use purloom_dsp::{Lfo, LfoShape};

const SR: f32 = 64.0;
const QUARTER: [f32; 4] = [0.0, 1.0, 0.5, 0.25];
const TURN: f64 = 4_294_967_296.0;

fn make(sample_rate: f32, heights: &[f32]) -> StepSource {
    let mut source = StepSource::new(sample_rate, heights.len()).unwrap();
    for (index, height) in heights.iter().enumerate() {
        source.set_step(index, *height);
    }
    source
}

fn walk(source: &mut StepSource, cumulative: &mut u32, to: u32) -> f32 {
    let out = source.advance(Tick::free(to - *cumulative));
    *cumulative = to;
    out
}

fn at_beats(source: &mut StepSource, beats: f64) -> f32 {
    source.advance(Tick::new(0, beats))
}

fn assert_in_range(source: &StepSource, context: &str) {
    let out = source.output();
    assert!(out.is_finite(), "{context}: {out}");
    assert!(
        out >= source.polarity().min() && out <= 1.0,
        "{context}: {out} outside {:?}",
        source.polarity()
    );
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / 16_777_216.0
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

#[derive(Clone)]
struct Model {
    sample_rate: f64,
    heights: [f32; MAX_STEPS],
    length: usize,
    rate: Rate,
    polarity: Polarity,
    glide: f32,
    retrigger: bool,
    turns: u64,
    origin: f64,
    cycle: i64,
    fraction: f64,
}

impl Model {
    fn new(sample_rate: f32, length: usize) -> Self {
        Self {
            sample_rate: f64::from(sample_rate),
            heights: [0.0; MAX_STEPS],
            length,
            rate: Rate::Hz(1.0),
            polarity: Polarity::Unipolar,
            glide: 0.0,
            retrigger: true,
            turns: 0,
            origin: 0.0,
            cycle: 0,
            fraction: 0.0,
        }
    }

    fn set_step(&mut self, index: usize, height: f32) {
        if index < MAX_STEPS && !height.is_nan() {
            self.heights[index] = height.clamp(0.0, 1.0);
        }
    }

    fn set_length(&mut self, length: usize) {
        self.length = length.clamp(1, MAX_STEPS);
    }

    fn set_glide(&mut self, glide: f32) {
        if !glide.is_nan() {
            self.glide = glide.clamp(0.0, 1.0);
        }
    }

    fn increment(&self) -> u64 {
        match self.rate {
            Rate::Hz(hz) if hz.is_finite() && hz > 0.0 => {
                ((f64::from(hz) / self.sample_rate).min(0.5) * TURN).round() as u64
            }
            _ => 0,
        }
    }

    fn advance(&mut self, tick: Tick) -> f32 {
        match self.rate {
            Rate::Hz(_) => {
                self.turns = self
                    .turns
                    .wrapping_add(u64::from(tick.frames) * self.increment());
                self.cycle = (self.turns >> 32) as i64;
                self.fraction = (self.turns & 0xFFFF_FFFF) as f64 / TURN;
            }
            Rate::Beats(period) if period.is_finite() && period > 0.0 => {
                let position = (tick.beats - self.origin) / f64::from(period);
                let mut whole = position.floor();
                let mut fraction = position - whole;
                if fraction >= 1.0 {
                    whole += 1.0;
                    fraction = 0.0;
                }
                self.cycle = whole as i64;
                self.fraction = fraction;
            }
            Rate::Beats(_) => {}
        }
        self.eval()
    }

    fn gate_on(&mut self, beats: f64) {
        if self.retrigger {
            self.turns = 0;
            self.origin = beats;
            self.cycle = 0;
            self.fraction = 0.0;
        }
    }

    fn reset(&mut self) {
        self.turns = 0;
        self.origin = 0.0;
        self.cycle = 0;
        self.fraction = 0.0;
    }

    fn eval(&self) -> f32 {
        let current = self.cycle.rem_euclid(self.length as i64) as usize;
        let previous = (current + self.length - 1) % self.length;
        let height = if self.glide == 0.0 {
            f64::from(self.heights[current])
        } else {
            let ramp = (self.fraction / f64::from(self.glide)).min(1.0);
            let from = f64::from(self.heights[previous]);
            let to = f64::from(self.heights[current]);
            from + (to - from) * ramp
        };
        match self.polarity {
            Polarity::Unipolar => height as f32,
            Polarity::Bipolar => (height * 2.0 - 1.0) as f32,
        }
    }

    fn tolerance(&self) -> f32 {
        if self.glide == 0.0 {
            0.0
        } else {
            2e-6
        }
    }
}

fn assert_matches(got: f32, model: &Model, context: &str) {
    let want = model.eval();
    let tolerance = model.tolerance();
    assert!(
        (got - want).abs() <= tolerance,
        "{context}: got {got}, want {want} (tolerance {tolerance})"
    );
}

#[test]
fn invalid_step_counts_are_rejected_whatever_the_sample_rate() {
    for rate in [48_000.0, 0.0, f32::NAN, f32::NEG_INFINITY] {
        for length in [0, MAX_STEPS + 1, 65, 1000, usize::MAX] {
            assert_eq!(
                StepSource::new(rate, length),
                Err(ModulatorError::InvalidStepCount),
                "{rate} {length}"
            );
        }
    }
    for length in [1, 2, 63, 64] {
        assert!(StepSource::new(48_000.0, length).is_ok(), "{length}");
    }
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    let heights: Vec<f32> = (0..5).map(|i| i as f32 / 4.0).collect();
    for rate in [
        0.0,
        -0.0,
        -1.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut source = make(rate, &heights);
        let mut wanted = make(48_000.0, &heights);
        assert_eq!(source, wanted, "{rate}");
        source.set_rate(Rate::Hz(750.0));
        wanted.set_rate(Rate::Hz(750.0));
        for frames in [1u32, 63, 1, 64, 500, 100_000] {
            assert_eq!(
                source.advance(Tick::free(frames)),
                wanted.advance(Tick::free(frames)),
                "{rate} {frames}"
            );
        }
        assert_eq!(source, wanted, "{rate}");
    }
}

#[test]
fn extreme_usable_sample_rates_are_accepted() {
    for rate in [f32::MAX, f32::MIN_POSITIVE, 1e-45, 1.0] {
        let mut source = StepSource::new(rate, 3).unwrap();
        source.set_rate(Rate::Hz(1e9));
        source.advance(Tick::free(u32::MAX));
        assert_in_range(&source, "extreme sample rate");
    }
}

#[test]
fn defaults_are_silent_unipolar_hard_steps_at_one_hertz() {
    let mut source = StepSource::new(SR, 4).unwrap();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    for index in 0..MAX_STEPS {
        assert_eq!(source.step(index), 0.0, "{index}");
    }
    assert_eq!(source.step(MAX_STEPS), 0.0);
    assert_eq!(source.step(usize::MAX), 0.0);

    source.set_step(1, 1.0);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 63), 0.0);
    assert_eq!(walk(&mut source, &mut cumulative, 64), 1.0);
    assert_eq!(walk(&mut source, &mut cumulative, 127), 1.0);
    assert_eq!(walk(&mut source, &mut cumulative, 128), 0.0);
}

#[test]
fn bipolar_initial_output_is_minus_one_after_the_next_evaluation() {
    let mut source = StepSource::new(SR, 4).unwrap();
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.advance(Tick::free(0)), -1.0);
    assert_eq!(source.output(), -1.0);
}

#[test]
fn hard_steps_follow_the_hand_computed_table() {
    let mut source = make(SR, &QUARTER);
    assert_eq!(source.output(), 0.0);
    let table = [
        (0u32, 0.0f32),
        (1, 0.0),
        (63, 0.0),
        (64, 1.0),
        (65, 1.0),
        (127, 1.0),
        (128, 0.5),
        (191, 0.5),
        (192, 0.25),
        (255, 0.25),
        (256, 0.0),
        (319, 0.0),
        (320, 1.0),
        (384, 0.5),
        (448, 0.25),
        (512, 0.0),
        (576, 1.0),
    ];
    let mut cumulative = 0;
    for (frames, want) in table {
        let got = walk(&mut source, &mut cumulative, frames);
        assert_eq!(got, want, "frame {frames}");
        assert_eq!(source.output(), want, "frame {frames}");
    }
}

#[test]
fn bipolar_hard_steps_map_through_two_h_minus_one() {
    let mut source = make(SR, &QUARTER);
    source.set_polarity(Polarity::Bipolar);
    let table = [
        (0u32, -1.0f32),
        (63, -1.0),
        (64, 1.0),
        (128, 0.0),
        (192, -0.5),
        (256, -1.0),
        (320, 1.0),
    ];
    let mut cumulative = 0;
    for (frames, want) in table {
        assert_eq!(
            walk(&mut source, &mut cumulative, frames),
            want,
            "frame {frames}"
        );
    }
}

#[test]
fn eight_hertz_steps_every_eight_frames() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Hz(8.0));
    let mut cumulative = 0;
    for frames in 0..=40u32 {
        let want = QUARTER[(frames / 8) as usize % 4];
        assert_eq!(
            walk(&mut source, &mut cumulative, frames),
            want,
            "frame {frames}"
        );
    }
}

#[test]
fn half_sample_rate_cap_applies_to_huge_finite_rates() {
    for rate in [32.0, 1e9, f32::MAX] {
        let mut source = make(SR, &QUARTER);
        source.set_rate(Rate::Hz(rate));
        assert_eq!(source.advance(Tick::free(1)), 0.0, "{rate}");
        assert_eq!(source.advance(Tick::free(1)), 1.0, "{rate}");
        assert_eq!(source.advance(Tick::free(1)), 1.0, "{rate}");
        assert_eq!(source.advance(Tick::free(1)), 0.5, "{rate}");
        assert_eq!(source.advance(Tick::free(2)), 0.25, "{rate}");
        assert_eq!(source.advance(Tick::free(2)), 0.0, "{rate}");
    }
}

#[test]
fn unusable_rates_stop_the_sequence() {
    for rate in [
        Rate::Hz(0.0),
        Rate::Hz(-1.0),
        Rate::Hz(f32::INFINITY),
        Rate::Hz(f32::NEG_INFINITY),
        Rate::Beats(0.0),
        Rate::Beats(-2.0),
        Rate::Beats(f32::INFINITY),
        Rate::Beats(f32::NEG_INFINITY),
    ] {
        let mut source = make(SR, &QUARTER);
        source.set_rate(rate);
        for beats in [0.0, 1.0, 2.5, -7.0, 1e9] {
            assert_eq!(
                source.advance(Tick::new(u32::MAX, beats)),
                0.0,
                "{rate:?} at {beats}"
            );
        }
        assert_eq!(source.advance(Tick::free(0)), 0.0, "{rate:?}");
    }
}

#[test]
fn set_rate_mid_cycle_keeps_the_phase_and_changes_the_slope() {
    let mut source = make(SR, &QUARTER);
    assert_eq!(source.advance(Tick::free(32)), 0.0);
    source.set_rate(Rate::Hz(2.0));
    assert_eq!(source.advance(Tick::free(15)), 0.0);
    assert_eq!(source.advance(Tick::free(1)), 1.0);
    assert_eq!(source.advance(Tick::free(31)), 1.0);
    assert_eq!(source.advance(Tick::free(1)), 0.5);
}

#[test]
fn glide_half_follows_the_hand_computed_ramp_table() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    let table = [
        (64u32, 0.0f32),
        (72, 0.25),
        (80, 0.5),
        (88, 0.75),
        (96, 1.0),
        (112, 1.0),
        (128, 1.0),
        (136, 0.875),
        (144, 0.75),
        (160, 0.5),
        (176, 0.5),
        (192, 0.5),
        (208, 0.375),
        (224, 0.25),
        (240, 0.25),
        (256, 0.25),
        (272, 0.125),
        (288, 0.0),
        (304, 0.0),
        (320, 0.0),
        (336, 0.5),
        (352, 1.0),
        (368, 1.0),
        (384, 1.0),
    ];
    let mut cumulative = 0;
    for (frames, want) in table {
        let got = walk(&mut source, &mut cumulative, frames);
        assert_eq!(got, want, "frame {frames}");
    }
}

#[test]
fn glide_starts_each_step_at_the_previous_height_and_wraps_from_the_last() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    assert_eq!(source.advance(Tick::free(0)), 0.25);
    assert_eq!(source.advance(Tick::free(16)), 0.125);
    assert_eq!(source.advance(Tick::free(16)), 0.0);
}

#[test]
fn glide_one_ramps_over_the_entire_step() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(1.0);
    let table = [
        (64u32, 0.0f32),
        (80, 0.25),
        (96, 0.5),
        (112, 0.75),
        (127, 0.984_375),
        (128, 1.0),
        (144, 0.875),
        (192, 0.5),
    ];
    let mut cumulative = 0;
    for (frames, want) in table {
        assert_eq!(
            walk(&mut source, &mut cumulative, frames),
            want,
            "frame {frames}"
        );
    }
}

#[test]
fn glide_quarter_saturates_after_a_quarter_of_the_step() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.25);
    let table = [
        (64u32, 0.0f32),
        (72, 0.5),
        (80, 1.0),
        (100, 1.0),
        (136, 0.75),
        (144, 0.5),
    ];
    let mut cumulative = 0;
    for (frames, want) in table {
        assert_eq!(
            walk(&mut source, &mut cumulative, frames),
            want,
            "frame {frames}"
        );
    }
}

#[test]
fn glide_in_bipolar_maps_the_interpolated_height() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    source.set_polarity(Polarity::Bipolar);
    let table = [
        (64u32, -1.0f32),
        (72, -0.5),
        (80, 0.0),
        (96, 1.0),
        (136, 0.75),
        (160, 0.0),
    ];
    let mut cumulative = 0;
    for (frames, want) in table {
        assert_eq!(
            walk(&mut source, &mut cumulative, frames),
            want,
            "frame {frames}"
        );
    }
}

#[test]
fn glide_policy_clamps_and_ignores_nan() {
    let probe = |glide: f32, nan_after: bool| {
        let mut source = make(SR, &QUARTER);
        source.set_glide(glide);
        if nan_after {
            source.set_glide(f32::NAN);
        }
        source.advance(Tick::free(64 + 16))
    };
    assert_eq!(probe(0.0, false), 1.0);
    assert_eq!(probe(-3.0, false), 1.0);
    assert_eq!(probe(f32::NEG_INFINITY, false), 1.0);
    assert_eq!(probe(1.0, false), 0.25);
    assert_eq!(probe(5.0, false), 0.25);
    assert_eq!(probe(f32::INFINITY, false), 0.25);
    assert_eq!(probe(f32::MAX, false), 0.25);
    assert_eq!(probe(0.5, true), 0.5);
    assert_eq!(probe(0.0, true), 1.0);
    assert_eq!(probe(1.0, true), 0.25);
    assert_eq!(probe(f32::MIN_POSITIVE, false), 1.0);
    assert_eq!(probe(1e-45, false), 1.0);
}

#[test]
fn length_one_holds_the_first_height_even_with_glide() {
    let mut source = make(SR, &[0.75]);
    source.set_glide(1.0);
    for frames in [0, 1, 10, 64, 1000] {
        assert_eq!(source.advance(Tick::free(frames)), 0.75, "{frames}");
    }
    source.set_rate(Rate::Beats(1.0));
    for beats in [-3.4, 0.0, 2.5, 99.9] {
        assert_eq!(at_beats(&mut source, beats), 0.75, "{beats}");
    }
}

#[test]
fn synced_beats_one_step_per_beat_hand_table() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    let table = [
        (0.0f64, 0.0f32),
        (0.5, 0.0),
        (0.999, 0.0),
        (1.0, 1.0),
        (1.5, 1.0),
        (2.0, 0.5),
        (3.75, 0.25),
        (4.0, 0.0),
        (5.0, 1.0),
        (103.0, 0.25),
        (103.999, 0.25),
        (104.0, 0.0),
    ];
    for (beats, want) in table {
        assert_eq!(at_beats(&mut source, beats), want, "beats {beats}");
        assert_eq!(source.output(), want);
    }
}

#[test]
fn synced_period_scales_the_position() {
    let table: [(f32, f64, usize); 7] = [
        (2.0, 1.99, 0),
        (2.0, 3.0, 1),
        (2.0, 7.9, 3),
        (0.5, 1.75, 3),
        (0.5, 2.0, 0),
        (0.25, 1.0, 0),
        (4.0, 4.0, 1),
    ];
    for (period, beats, index) in table {
        let mut source = make(SR, &QUARTER);
        source.set_rate(Rate::Beats(period));
        assert_eq!(
            at_beats(&mut source, beats),
            QUARTER[index],
            "period {period} beats {beats}"
        );
    }
}

#[test]
fn synced_result_ignores_the_frame_count() {
    for frames in [0, 1, 31, 32, 33, 48_000, u32::MAX] {
        let mut source = make(SR, &QUARTER);
        source.set_rate(Rate::Beats(1.0));
        assert_eq!(source.advance(Tick::new(frames, 2.5)), 0.5, "{frames}");
        assert_eq!(source.advance(Tick::new(frames, 1.5)), 1.0, "{frames}");
        assert_eq!(source.advance(Tick::new(frames, 2.5)), 0.5, "{frames}");
    }
}

#[test]
fn synced_negative_positions_wrap_with_euclidean_remainder() {
    let mut source = make(SR, &[0.25, 0.5, 0.75]);
    source.set_rate(Rate::Beats(1.0));
    let table = [
        (-0.25f64, 0.75f32),
        (-1.0, 0.75),
        (-1.000_000_1, 0.5),
        (-2.0, 0.5),
        (-3.0, 0.25),
        (-3.5, 0.75),
        (-4.0, 0.75),
        (-6.0, 0.25),
        (-1e6, 0.75),
    ];
    for (beats, want) in table {
        assert_eq!(at_beats(&mut source, beats), want, "beats {beats}");
    }
}

#[test]
fn synced_negative_positions_in_quarter_sequence() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    let table = [
        (-0.25f64, 0.25f32),
        (-1.0, 0.25),
        (-1.5, 0.5),
        (-2.0, 0.5),
        (-3.0, 1.0),
        (-4.0, 0.0),
        (-4.5, 0.25),
        (-8.0, 0.0),
        (-8.25, 0.25),
    ];
    for (beats, want) in table {
        assert_eq!(at_beats(&mut source, beats), want, "beats {beats}");
    }
}

#[test]
fn synced_glide_uses_the_fractional_position() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    source.set_glide(0.5);
    let table = [
        (1.0f64, 0.0f32),
        (1.125, 0.25),
        (1.25, 0.5),
        (1.5, 1.0),
        (1.75, 1.0),
        (2.25, 0.75),
        (4.25, 0.125),
        (-0.25, 0.25),
        (-0.5, 0.25),
        (-0.75, 0.375),
        (-0.875, 0.4375),
        (-1.0, 0.5),
    ];
    for (beats, want) in table {
        assert_eq!(at_beats(&mut source, beats), want, "beats {beats}");
    }
}

#[test]
fn synced_negative_glide_ramps_from_the_previous_negative_step() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    source.set_glide(1.0);
    assert_eq!(at_beats(&mut source, -0.25), 0.5 + (0.25 - 0.5) * 0.75);
    assert_eq!(at_beats(&mut source, -1.0), 0.5);
    assert_eq!(at_beats(&mut source, -0.5), 0.375);
    assert_eq!(at_beats(&mut source, -4.0), 0.25);
    assert_eq!(at_beats(&mut source, -3.5), 0.125);
}

#[test]
fn free_running_cycle_index_follows_the_integer_turn_wrap() {
    let heights: Vec<f32> = (0..7).map(|i| (i as f32 + 1.0) / 8.0).collect();
    let mut source = make(48_000.0, &heights);
    source.set_rate(Rate::Hz(37.3));
    let increment = (f64::from(37.3_f32) / 48_000.0 * TURN).round() as u64;
    let mut turns = 0u64;
    for frame in 1..=60_000u32 {
        turns = turns.wrapping_add(increment);
        let got = source.advance(Tick::free(1));
        assert_eq!(got, heights[(turns >> 32) as usize % 7], "frame {frame}");
    }
    assert!((turns >> 32) >= 40);
}

#[test]
fn free_running_cap_matches_the_lfo_cap() {
    let mut source = make(48_000.0, &[0.25, 0.5, 0.75]);
    source.set_rate(Rate::Hz(1e9));
    let mut lfo = Lfo::new(1);
    lfo.set_rate(1e9, 48_000.0);
    let mut previous_phase = lfo.phase();
    let mut cycle = 0usize;
    for frame in 1..=100u32 {
        lfo.advance(1, LfoShape::Sine);
        let phase = lfo.phase();
        if phase < previous_phase {
            cycle += 1;
        }
        previous_phase = phase;
        assert_eq!(
            source.advance(Tick::free(1)),
            [0.25, 0.5, 0.75][cycle % 3],
            "frame {frame}"
        );
    }
    assert_eq!(cycle, 50);
}

#[test]
fn default_rate_rounds_the_increment_to_the_nearest_turn() {
    let mut source = make(48_000.0, &[0.25, 0.5]);
    assert_eq!(source.advance(Tick::free(48_000)), 0.25);
    assert_eq!(source.advance(Tick::free(1)), 0.5);
    let mut other = make(48_000.0, &[0.25, 0.5]);
    assert_eq!(other.advance(Tick::free(48_001)), 0.5);
}

#[test]
fn wrap_around_at_odd_lengths_follows_modulo() {
    for length in [1usize, 2, 3, 5, 7, 12, 63, 64] {
        let heights: Vec<f32> = (0..length).map(|i| (i as f32 + 1.0) / 128.0).collect();
        let mut source = make(SR, &heights);
        let mut cumulative = 0;
        for cycle in 0..(3 * length as u32 + 2) {
            let got = walk(&mut source, &mut cumulative, cycle * 64);
            assert_eq!(got, heights[cycle as usize % length], "{length} {cycle}");
        }
    }
}

#[test]
fn full_length_sequence_visits_every_stored_height() {
    let heights: Vec<f32> = (0..64).map(|i| i as f32 / 64.0).collect();
    let mut source = make(SR, &heights);
    let mut cumulative = 0;
    for cycle in 0..130u32 {
        let got = walk(&mut source, &mut cumulative, cycle * 64);
        assert_eq!(got, heights[cycle as usize % 64], "{cycle}");
    }
}

#[test]
fn set_step_clamps_ignores_nan_and_out_of_range_indices() {
    let mut source = StepSource::new(SR, 8).unwrap();
    source.set_step(1, 0.75);
    source.set_step(1, f32::NAN);
    assert_eq!(source.step(1), 0.75);
    for (input, want) in [
        (7.0, 1.0),
        (-7.0, 0.0),
        (f32::INFINITY, 1.0),
        (f32::NEG_INFINITY, 0.0),
        (f32::MAX, 1.0),
        (f32::MIN, 0.0),
        (1.0, 1.0),
        (0.0, 0.0),
        (0.5, 0.5),
        (1e-40, 1e-40),
        (-1e-40, 0.0),
        (0.999_999_9, 0.999_999_9),
        (1.000_000_1, 1.0),
    ] {
        source.set_step(1, input);
        assert_eq!(source.step(1), want, "{input}");
    }
    source.set_step(1, 0.5);
    source.set_step(MAX_STEPS, 1.0);
    source.set_step(MAX_STEPS + 1, 1.0);
    source.set_step(usize::MAX, 1.0);
    source.set_step(usize::MAX - 1, 1.0);
    for index in 0..MAX_STEPS {
        let want = if index == 1 { 0.5 } else { 0.0 };
        assert_eq!(source.step(index), want, "{index}");
    }
    assert_eq!(source.step(MAX_STEPS), 0.0);
    assert_eq!(source.step(usize::MAX), 0.0);
    source.set_step(MAX_STEPS - 1, 0.625);
    assert_eq!(source.step(MAX_STEPS - 1), 0.625);
    source.set_step(0, 0.125);
    assert_eq!(source.step(0), 0.125);
}

#[test]
fn heights_beyond_the_length_stay_stored_and_return_when_it_grows() {
    let mut source = StepSource::new(SR, 4).unwrap();
    source.set_step(2, 0.25);
    source.set_step(10, 0.375);
    source.set_step(63, 0.875);
    assert_eq!(source.step(10), 0.375);
    source.set_length(2);
    assert_eq!(source.step(2), 0.25);
    assert_eq!(source.step(10), 0.375);
    assert_eq!(source.step(63), 0.875);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 2 * 64), 0.0);
    source.set_length(64);
    assert_eq!(walk(&mut source, &mut cumulative, 10 * 64), 0.375);
    assert_eq!(walk(&mut source, &mut cumulative, 63 * 64), 0.875);
    assert_eq!(walk(&mut source, &mut cumulative, 64 * 64), 0.0);
}

#[test]
fn set_length_clamps_to_one_through_sixty_four() {
    let heights: Vec<f32> = (0..64).map(|i| (i as f32 + 1.0) / 128.0).collect();
    let probe = |length: usize, cycles: u32| {
        let mut source = make(SR, &heights);
        source.set_length(length);
        source.advance(Tick::free(cycles * 64))
    };
    assert_eq!(probe(0, 5), heights[0]);
    assert_eq!(probe(1, 5), heights[0]);
    assert_eq!(probe(2, 5), heights[1]);
    assert_eq!(probe(63, 63), heights[0]);
    assert_eq!(probe(63, 62), heights[62]);
    assert_eq!(probe(64, 64), heights[0]);
    assert_eq!(probe(64, 63), heights[63]);
    assert_eq!(probe(65, 64), heights[0]);
    assert_eq!(probe(65, 63), heights[63]);
    assert_eq!(probe(1000, 64), heights[0]);
    assert_eq!(probe(usize::MAX, 64), heights[0]);
    assert_eq!(probe(usize::MAX, 63), heights[63]);
}

#[test]
fn length_changes_while_running_reinterpret_the_running_cycle() {
    let heights: Vec<f32> = (0..8).map(|i| (i as f32 + 1.0) / 16.0).collect();
    let mut source = make(SR, &heights);
    source.set_length(8);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 5 * 64), heights[5]);
    source.set_length(3);
    assert_eq!(source.advance(Tick::free(0)), heights[2]);
    source.set_length(4);
    assert_eq!(source.advance(Tick::free(0)), heights[1]);
    source.set_length(1);
    assert_eq!(source.advance(Tick::free(0)), heights[0]);
    source.set_length(6);
    assert_eq!(source.advance(Tick::free(0)), heights[5]);
    assert_eq!(source.advance(Tick::free(64)), heights[0]);
    source.set_length(0);
    assert_eq!(source.advance(Tick::free(640)), heights[0]);
}

#[test]
fn length_changes_use_the_new_previous_step_for_glide() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 3 * 64 + 8), 0.4375);
    source.set_length(3);
    assert_eq!(source.advance(Tick::free(0)), 0.375);
    source.set_length(2);
    assert_eq!(source.advance(Tick::free(0)), 0.25);
    source.set_length(1);
    assert_eq!(source.advance(Tick::free(0)), 0.0);
    source.set_length(4);
    assert_eq!(source.advance(Tick::free(0)), 0.4375);
}

#[test]
fn polarity_switch_while_running_remaps_the_next_evaluation() {
    let mut source = make(SR, &QUARTER);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 128), 0.5);
    source.set_polarity(Polarity::Bipolar);
    assert_in_range(&source, "after switching to bipolar");
    assert_eq!(source.advance(Tick::free(0)), 0.0);
    assert_eq!(walk(&mut source, &mut cumulative, 192), -0.5);
    source.set_polarity(Polarity::Unipolar);
    assert_in_range(&source, "after switching to unipolar");
    assert_eq!(source.advance(Tick::free(0)), 0.25);
    assert_eq!(source.polarity(), Polarity::Unipolar);
}

#[test]
fn polarity_switch_keeps_the_output_inside_the_new_range() {
    let mut source = StepSource::new(SR, 4).unwrap();
    source.set_polarity(Polarity::Bipolar);
    source.advance(Tick::free(0));
    assert_eq!(source.output(), -1.0);
    source.set_polarity(Polarity::Unipolar);
    assert_in_range(&source, "bipolar to unipolar");
    source.set_polarity(Polarity::Bipolar);
    assert_in_range(&source, "unipolar to bipolar");
}

#[test]
fn gate_on_restarts_a_free_running_sequence() {
    let mut source = make(SR, &QUARTER);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 96 + 128), 0.25);
    source.gate_on(123.456);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.advance(Tick::free(63)), 0.0);
    assert_eq!(source.advance(Tick::free(1)), 1.0);
    source.gate_on(0.0);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.advance(Tick::free(127)), 1.0);
    assert_eq!(source.advance(Tick::free(1)), 0.5);
}

#[test]
fn gate_on_with_glide_starts_from_the_last_step() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 64 + 80), 0.75);
    source.gate_on(0.0);
    assert_eq!(source.output(), 0.25);
    assert_eq!(source.advance(Tick::free(16)), 0.125);
    assert_eq!(source.advance(Tick::free(48)), 0.0);
}

#[test]
fn gate_on_in_bipolar_recomputes_in_the_current_polarity() {
    let mut source = make(SR, &QUARTER);
    source.set_polarity(Polarity::Bipolar);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 64), 1.0);
    source.gate_on(0.0);
    assert_eq!(source.output(), -1.0);
}

#[test]
fn gate_on_restarts_a_synced_sequence_at_the_given_beat() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    assert_eq!(at_beats(&mut source, 5.5), 1.0);
    source.gate_on(5.5);
    assert_eq!(source.output(), 0.0);
    assert_eq!(at_beats(&mut source, 5.5), 0.0);
    assert_eq!(at_beats(&mut source, 6.4), 0.0);
    assert_eq!(at_beats(&mut source, 6.5), 1.0);
    assert_eq!(at_beats(&mut source, 7.5), 0.5);
    assert_eq!(at_beats(&mut source, 9.5), 0.0);
    assert_eq!(at_beats(&mut source, 5.0), 0.25);
    source.gate_on(-3.25);
    assert_eq!(source.output(), 0.0);
    assert_eq!(at_beats(&mut source, -2.25), 1.0);
    assert_eq!(at_beats(&mut source, -3.5), 0.25);
}

#[test]
fn gate_on_restarts_a_synced_sequence_with_other_periods() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(2.0));
    source.gate_on(10.0);
    assert_eq!(source.output(), 0.0);
    assert_eq!(at_beats(&mut source, 11.99), 0.0);
    assert_eq!(at_beats(&mut source, 12.0), 1.0);
    assert_eq!(at_beats(&mut source, 16.0), 0.25);
    assert_eq!(at_beats(&mut source, 18.0), 0.0);
    assert_eq!(at_beats(&mut source, 9.0), 0.25);
}

#[test]
fn gate_on_synced_with_glide_starts_from_the_last_step() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    source.set_glide(0.5);
    at_beats(&mut source, 3.3);
    source.gate_on(7.0);
    assert_eq!(source.output(), 0.25);
    assert_eq!(at_beats(&mut source, 7.125), 0.1875);
    assert_eq!(at_beats(&mut source, 7.5), 0.0);
    assert_eq!(at_beats(&mut source, 8.25), 0.5);
}

#[test]
fn gate_on_does_nothing_when_retrigger_is_off() {
    let mut free = make(SR, &QUARTER);
    free.set_retrigger(false);
    let mut cumulative = 0;
    assert_eq!(walk(&mut free, &mut cumulative, 130), 0.5);
    free.gate_on(0.0);
    assert_eq!(free.output(), 0.5);
    assert_eq!(free.advance(Tick::free(0)), 0.5);
    assert_eq!(free.advance(Tick::free(62)), 0.25);

    let mut synced = make(SR, &QUARTER);
    synced.set_rate(Rate::Beats(1.0));
    synced.set_retrigger(false);
    assert_eq!(at_beats(&mut synced, 2.5), 0.5);
    synced.gate_on(2.5);
    assert_eq!(synced.output(), 0.5);
    assert_eq!(at_beats(&mut synced, 2.5), 0.5);
    assert_eq!(at_beats(&mut synced, 3.5), 0.25);
}

#[test]
fn retrigger_can_be_switched_back_on() {
    let mut source = make(SR, &QUARTER);
    source.set_retrigger(false);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 64), 1.0);
    source.gate_on(0.0);
    assert_eq!(source.output(), 1.0);
    source.set_retrigger(true);
    source.gate_on(0.0);
    assert_eq!(source.output(), 0.0);
    source.set_retrigger(false);
    source.set_retrigger(true);
    assert_eq!(source.advance(Tick::free(64)), 1.0);
    source.gate_on(0.0);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn gate_on_with_non_finite_beats_keeps_the_output_valid() {
    for beats in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
    ] {
        let mut free = make(SR, &QUARTER);
        free.advance(Tick::free(100));
        free.gate_on(beats);
        assert_in_range(&free, "free gate");
        assert_eq!(free.output(), 0.0);
        let mut synced = make(SR, &QUARTER);
        synced.set_rate(Rate::Beats(1.0));
        synced.gate_on(beats);
        assert_in_range(&synced, "synced gate");
        let out = at_beats(&mut synced, 2.5);
        assert!(QUARTER.contains(&out), "{beats} -> {out}");
    }
}

#[test]
fn gate_on_stopped_clock_restarts_to_the_first_step() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Hz(0.0));
    source.advance(Tick::free(1000));
    source.gate_on(3.0);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.advance(Tick::free(u32::MAX)), 0.0);
}

#[test]
fn reset_restores_run_time_state_and_keeps_every_setting() {
    let heights = [0.25, 1.0, 0.5, 0.75];
    let mut source = make(SR, &heights);
    source.set_rate(Rate::Hz(2.0));
    source.set_polarity(Polarity::Bipolar);
    source.set_glide(0.5);
    source.set_retrigger(false);
    let mut cumulative = 0;
    assert_eq!(walk(&mut source, &mut cumulative, 48), 1.0);
    source.reset();
    assert_eq!(source.polarity(), Polarity::Bipolar);
    for (index, height) in heights.iter().enumerate() {
        assert_eq!(source.step(index), *height);
    }
    assert_in_range(&source, "after reset");
    assert_ne!(source.output(), 1.0);
    assert_eq!(source.advance(Tick::free(0)), 0.5);
    assert_eq!(source.advance(Tick::free(16)), -0.5);
    assert_eq!(source.advance(Tick::free(16)), -0.5);
    assert_eq!(source.advance(Tick::free(8)), 0.25);
    source.gate_on(0.0);
    assert_eq!(source.advance(Tick::free(0)), 0.25);
    source.set_retrigger(true);
    source.gate_on(0.0);
    assert_eq!(source.output(), 0.5);
}

#[test]
fn reset_of_default_settings_returns_the_initial_output() {
    for polarity in [Polarity::Unipolar, Polarity::Bipolar] {
        let mut source = StepSource::new(SR, 4).unwrap();
        source.set_polarity(polarity);
        source.advance(Tick::free(10));
        source.reset();
        assert_eq!(source.output(), polarity.from_unit(0.0));
    }
}

#[test]
fn reset_forgets_the_gate_origin_in_synced_mode() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    source.gate_on(5.5);
    assert_eq!(at_beats(&mut source, 6.5), 1.0);
    source.reset();
    assert_eq!(at_beats(&mut source, 6.5), QUARTER[2]);
    assert_eq!(at_beats(&mut source, 1.0), 1.0);
}

#[test]
fn reset_is_idempotent_and_matches_a_fresh_trace() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    for _ in 0..3 {
        source.advance(Tick::free(100));
        source.reset();
        source.reset();
        let mut cumulative = 0;
        assert_eq!(walk(&mut source, &mut cumulative, 0), 0.25);
        assert_eq!(walk(&mut source, &mut cumulative, 72), 0.25);
        assert_eq!(walk(&mut source, &mut cumulative, 80), 0.5);
        assert_eq!(walk(&mut source, &mut cumulative, 96), 1.0);
    }
}

#[test]
fn block_sizes_do_not_change_free_running_results() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    let heights: Vec<f32> = (0..64).map(|_| rng.unit()).collect();
    let total: u32 = 96_000;
    let mut reference = Model::new(48_000.0, 7);
    for (index, height) in heights.iter().enumerate() {
        reference.set_step(index, *height);
    }
    reference.rate = Rate::Hz(3.7);
    reference.glide = 0.3;

    let build = || {
        let mut source = make(48_000.0, &heights);
        source.set_length(7);
        source.set_rate(Rate::Hz(3.7));
        source.set_glide(0.3);
        source
    };
    for size in [1u32, 2, 7, 31, 32, 33, 64, 480, 1024, 4800, 96_000] {
        let mut source = build();
        let mut model = reference.clone();
        let mut done = 0u32;
        while done < total {
            let step = size.min(total - done);
            let got = source.advance(Tick::free(step));
            let want = model.advance(Tick::free(step));
            assert!((got - want).abs() <= 2e-6, "size {size} at {done}");
            done += step;
        }
        let mut one = reference.clone();
        let want = one.advance(Tick::free(total));
        assert!(
            (source.output() - want).abs() <= 2e-6,
            "size {size}: {} vs {want}",
            source.output()
        );
    }

    let mut source = build();
    let mut model = reference.clone();
    let mut done = 0u32;
    while done < total {
        let step = (1 + rng.below(5000) as u32).min(total - done);
        let got = source.advance(Tick::free(step));
        let want = model.advance(Tick::free(step));
        assert!((got - want).abs() <= 2e-6, "random at {done}");
        done += step;
    }
}

#[test]
fn block_sizes_do_not_change_hard_free_running_results_bit_exactly() {
    let heights: Vec<f32> = (0..64).map(|i| i as f32 / 63.0).collect();
    let run = |blocks: &[u32]| {
        let mut source = make(44_100.0, &heights);
        source.set_length(13);
        source.set_rate(Rate::Hz(11.1));
        let mut last = 0.0;
        for frames in blocks {
            last = source.advance(Tick::free(*frames));
        }
        last
    };
    let whole = run(&[1_000_000]);
    assert_eq!(whole, run(&[500_000, 500_000]));
    assert_eq!(whole, run(&[999_999, 1]));
    assert_eq!(whole, run(&[1, 999_999]));
    assert_eq!(whole, run(&[0, 1_000_000, 0]));
    assert_eq!(whole, run(&vec![1000; 1000]));
    assert_eq!(whole, run(&vec![1; 1_000_000]));
    assert_eq!(whole, run(&vec![32; 31_250]));
}

#[test]
fn block_sizes_do_not_change_synced_results() {
    let heights = [0.25, 1.0, 0.5, 0.75, 0.125];
    for final_beats in [0.0f64, 3.3, 17.25, -2.75, 1e5 + 0.5] {
        let mut expected = make(SR, &heights);
        expected.set_rate(Rate::Beats(0.75));
        expected.set_glide(0.4);
        let want = expected.advance(Tick::new(0, final_beats));
        for blocks in [
            vec![1u32],
            vec![0, 0, 100],
            vec![u32::MAX, 3, 7],
            vec![32; 100],
            vec![5, 1, u32::MAX],
        ] {
            let mut source = make(SR, &heights);
            source.set_rate(Rate::Beats(0.75));
            source.set_glide(0.4);
            let count = blocks.len();
            let mut got = 0.0;
            for (index, frames) in blocks.iter().enumerate() {
                let beats = if index + 1 == count {
                    final_beats
                } else {
                    final_beats * 0.37 + index as f64
                };
                got = source.advance(Tick::new(*frames, beats));
            }
            assert_eq!(got, want, "{final_beats} {blocks:?}");
            assert_eq!(source.output(), want);
        }
    }
}

#[test]
fn maximum_frame_counts_match_the_closed_form() {
    for (hz, calls) in [(1.0f32, 10u32), (440.0, 5), (1e9, 12), (0.001, 50)] {
        let mut source = make(48_000.0, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7]);
        source.set_rate(Rate::Hz(hz));
        let increment = ((f64::from(hz) / 48_000.0).min(0.5) * TURN).round() as u64;
        let mut turns = 0u64;
        for call in 0..calls {
            let got = source.advance(Tick::free(u32::MAX));
            turns = turns.wrapping_add(increment * u64::from(u32::MAX));
            let want = [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7][((turns >> 32) % 7) as usize];
            assert_eq!(got, want, "{hz} call {call}");
        }
    }
}

#[test]
fn huge_frame_counts_complete_in_bounded_time() {
    let mut source = make(48_000.0, &QUARTER);
    source.set_rate(Rate::Hz(20_000.0));
    source.set_glide(0.3);
    for _ in 0..200_000 {
        source.advance(Tick::free(u32::MAX));
        assert_in_range(&source, "huge frames");
    }
}

#[test]
fn zero_frames_leave_the_free_running_position_unchanged() {
    let mut source = make(SR, &QUARTER);
    source.set_glide(0.5);
    let before = source.advance(Tick::free(80));
    for _ in 0..5 {
        assert_eq!(source.advance(Tick::free(0)), before);
        assert_eq!(source.advance(Tick::new(0, 1e9)), before);
    }
}

#[test]
fn extreme_beats_keep_the_output_finite_and_on_a_stored_height() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    for beats in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        5e-324,
        -5e-324,
        1e300,
        -1e300,
        9.007_199_254_740_992e15,
        -9.007_199_254_740_992e15,
        4.5e15,
        -4.5e15,
    ] {
        for frames in [0, 1, u32::MAX] {
            let out = source.advance(Tick::new(frames, beats));
            assert!(QUARTER.contains(&out), "{beats} -> {out}");
            assert_in_range(&source, "extreme beats");
        }
    }
    source.set_glide(0.7);
    source.set_polarity(Polarity::Bipolar);
    for beats in [f64::NAN, f64::INFINITY, f64::MAX, f64::MIN, 1e300, -4.5e15] {
        source.advance(Tick::new(7, beats));
        assert_in_range(&source, "extreme beats with glide");
    }
}

#[test]
fn tiny_negative_positions_do_not_overshoot_the_cycle() {
    let mut source = make(SR, &QUARTER);
    source.set_rate(Rate::Beats(1.0));
    for beats in [-1e-300, -1e-20, -1e-17, -2.2e-16, -f64::MIN_POSITIVE] {
        let out = at_beats(&mut source, beats);
        assert!(out == 0.25 || out == 0.0, "{beats} -> {out}");
    }
    source.set_glide(1.0);
    for beats in [-1e-300, -1e-20, -1e-17, -2.2e-16, -f64::MIN_POSITIVE] {
        let out = at_beats(&mut source, beats);
        assert!((0.0..=0.25).contains(&out), "{beats} -> {out}");
    }
}

#[test]
fn deterministic_runs_are_bit_identical_and_copies_are_independent() {
    let drive = |source: &mut StepSource| {
        let mut rng = Rng(77);
        let mut trace = Vec::new();
        for _ in 0..2000 {
            let frames = rng.below(5000) as u32;
            let beats = f64::from(rng.unit()) * 40.0 - 10.0;
            trace.push(source.advance(Tick::new(frames, beats)).to_bits());
        }
        trace
    };
    let build = || {
        let mut source = make(48_000.0, &[0.1, 0.9, 0.3, 0.7, 0.5]);
        source.set_glide(0.45);
        source.set_rate(Rate::Hz(5.5));
        source
    };
    let mut first = build();
    let mut second = build();
    assert_eq!(first, second);
    assert_eq!(drive(&mut first), drive(&mut second));
    assert_eq!(first, second);

    let snapshot = first;
    let mut copy = snapshot;
    let after = copy.advance(Tick::free(1234));
    assert_eq!(snapshot, first);
    assert_ne!(snapshot, copy);
    let mut again = snapshot;
    assert_eq!(again.advance(Tick::free(1234)), after);
    assert_eq!(Clone::clone(&snapshot), snapshot);
}

#[test]
fn equality_tracks_settings_and_run_time_state() {
    let base = make(SR, &QUARTER);
    let mut other = base;
    assert_eq!(base, other);
    other.set_step(0, 0.5);
    assert_ne!(base, other);
    let mut glided = base;
    glided.set_glide(0.5);
    assert_ne!(base, glided);
    let mut moved = base;
    moved.advance(Tick::free(70));
    assert_ne!(base, moved);
    moved.reset();
    assert_eq!(base, moved);
}

fn fuzz(seed: u64, synced: bool, operations: usize) {
    let mut rng = Rng(seed);
    let length = 1 + rng.below(MAX_STEPS);
    let mut sut = StepSource::new(48_000.0, length).unwrap();
    let mut model = Model::new(48_000.0, length);
    if synced {
        sut.set_rate(Rate::Beats(1.0));
        model.rate = Rate::Beats(1.0);
    }
    let height_palette = [
        0.0,
        1.0,
        0.5,
        0.25,
        -1.0,
        2.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
        1e-40,
    ];
    let glide_palette = [
        0.0,
        0.25,
        0.5,
        1.0,
        -1.0,
        3.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e-30,
        0.3,
    ];
    let length_palette = [0, 1, 2, 3, 5, 7, 8, 63, 64, 65, usize::MAX];
    let hz_palette = [
        0.0,
        -1.0,
        f32::INFINITY,
        0.001,
        0.5,
        1.0,
        3.7,
        100.0,
        24_000.0,
        1e9,
        f32::MAX,
    ];
    let beats_palette = [0.0625, 0.25, 0.5, 1.0, 3.0, 16.0, 1e-3];
    let frame_palette = [0, 1, 2, 31, 32, 33, 1000, 48_000, u32::MAX];

    for operation in 0..operations {
        let context = format!("seed {seed} synced {synced} op {operation}");
        match rng.below(14) {
            0 | 1 => {
                let index = rng.below(MAX_STEPS + 4);
                let height = if rng.below(3) == 0 {
                    rng.unit()
                } else {
                    rng.pick(&height_palette)
                };
                sut.set_step(index, height);
                model.set_step(index, height);
                let want = if index < MAX_STEPS {
                    model.heights[index]
                } else {
                    0.0
                };
                assert_eq!(sut.step(index), want, "{context}");
            }
            2 => {
                let value = rng.pick(&length_palette);
                sut.set_length(value);
                model.set_length(value);
            }
            3 => {
                let glide = rng.pick(&glide_palette);
                sut.set_glide(glide);
                model.set_glide(glide);
            }
            4 => {
                let polarity = if rng.below(2) == 0 {
                    Polarity::Unipolar
                } else {
                    Polarity::Bipolar
                };
                sut.set_polarity(polarity);
                model.polarity = polarity;
                assert_eq!(sut.polarity(), polarity);
            }
            5 => {
                let on = rng.below(3) != 0;
                sut.set_retrigger(on);
                model.retrigger = on;
            }
            6 => {
                let rate = if synced {
                    Rate::Beats(rng.pick(&beats_palette))
                } else {
                    Rate::Hz(rng.pick(&hz_palette))
                };
                sut.set_rate(rate);
                model.rate = rate;
            }
            7..=11 => {
                let frames = rng.pick(&frame_palette);
                let beats = if rng.below(4) == 0 {
                    f64::from(rng.below(40) as u32) / 4.0 - 5.0
                } else {
                    f64::from(rng.unit()) * 100.0 - 50.0
                };
                let tick = Tick::new(frames, beats);
                let got = sut.advance(tick);
                let want = model.advance(tick);
                assert!(
                    (got - want).abs() <= model.tolerance(),
                    "{context}: got {got} want {want}"
                );
                assert_eq!(sut.output(), got, "{context}");
            }
            12 => {
                let beats = f64::from(rng.below(80) as u32) / 4.0 - 10.0;
                let before = sut.output();
                sut.gate_on(beats);
                if model.retrigger {
                    model.gate_on(beats);
                    assert_matches(sut.output(), &model, &context);
                } else {
                    assert_eq!(sut.output().to_bits(), before.to_bits(), "{context}");
                }
            }
            _ => {
                if rng.below(4) == 0 {
                    sut.reset();
                    model.reset();
                }
            }
        }
        assert_in_range(&sut, &context);
    }
}

#[test]
fn model_based_fuzz_free_running() {
    for seed in 1..=40u64 {
        fuzz(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, false, 600);
    }
}

#[test]
fn model_based_fuzz_synced() {
    for seed in 1..=40u64 {
        fuzz(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1, true, 600);
    }
}

#[test]
fn setters_never_panic_on_hostile_arguments() {
    let mut source = make(SR, &QUARTER);
    for rate in [
        Rate::Hz(f32::NAN),
        Rate::Beats(f32::NAN),
        Rate::Hz(f32::MIN_POSITIVE),
        Rate::Beats(f32::MIN_POSITIVE),
        Rate::Beats(f32::MAX),
        Rate::Hz(f32::MAX),
        Rate::Beats(1e-45),
    ] {
        source.set_rate(rate);
        for (frames, beats) in [(0, 0.0), (u32::MAX, 1e300), (1, f64::NAN), (5, -1e300)] {
            source.advance(Tick::new(frames, beats));
            assert_in_range(&source, "hostile rate");
        }
        source.gate_on(f64::NAN);
        assert_in_range(&source, "hostile gate");
    }
    source.set_glide(f32::NAN);
    source.set_step(0, f32::NAN);
    source.set_step(usize::MAX, f32::NAN);
    source.set_length(usize::MAX);
    source.set_length(0);
    source.reset();
    assert_in_range(&source, "hostile setters");
}

#[test]
fn setters_gates_and_advance_do_not_touch_the_heap() {
    let mut source = make(48_000.0, &QUARTER);
    let mut sink = 0.0f32;
    let events = common::heap_events(|| {
        let mut rng = Rng(5);
        for round in 0..20_000u32 {
            source.set_step(round as usize % 70, rng.unit() * 3.0 - 1.0);
            source.set_step(round as usize % 64, f32::NAN);
            source.set_length(round as usize % 70);
            source.set_glide(rng.unit() * 1.5 - 0.25);
            source.set_glide(f32::NAN);
            source.set_polarity(if round % 2 == 0 {
                Polarity::Bipolar
            } else {
                Polarity::Unipolar
            });
            source.set_retrigger(round % 3 != 0);
            source.set_rate(if round % 5 == 0 {
                Rate::Beats(0.25 + rng.unit())
            } else {
                Rate::Hz(rng.unit() * 40.0)
            });
            sink += source.advance(Tick::new(round, f64::from(round) * 0.37));
            sink += source.advance(Tick::free(u32::MAX));
            if round % 7 == 0 {
                source.gate_on(f64::from(round));
            }
            if round % 1000 == 0 {
                source.reset();
            }
            sink += source.output() + source.step(round as usize % 80);
            let copy = source;
            sink += copy.output();
        }
    });
    assert_eq!(events, 0);
    assert!(sink.is_finite());
}
