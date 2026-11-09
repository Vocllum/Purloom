mod common;

use std::fmt::Debug;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use purloom_devices::modulator::{AdsrSource, Polarity, Tick};
use purloom_dsp::{Adsr, AdsrStage};

const FRAMES: [u32; 14] = [0, 0, 1, 1, 2, 3, 31, 32, 33, 100, 257, 1000, 4000, 12345];
const TIMES: [f32; 18] = [
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    -2.0,
    -0.0,
    0.0,
    1e-9,
    0.0004,
    0.002,
    0.01,
    0.05,
    0.3,
    1.5,
    30.0,
    31.0,
    1e30,
    f32::MAX,
    f32::MIN,
];
const SUSTAINS: [f32; 12] = [
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    -3.0,
    -0.0,
    0.0,
    0.25,
    0.5,
    0.7,
    0.999,
    1.0,
    4.0,
];

struct Rng(u64);

impl Rng {
    fn step(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, count: usize) -> usize {
        (self.step() % count as u64) as usize
    }
}

// Wraps the production Adsr: checks the source wrapper, not the DSP durations (see primitives.rs).
struct Model {
    env: Adsr,
    sample_rate: f32,
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
}

impl Model {
    fn new(sample_rate: f32) -> Self {
        let mut model = Self {
            env: Adsr::default(),
            sample_rate,
            attack: 0.005,
            decay: 0.1,
            sustain: 0.7,
            release: 0.2,
        };
        model.apply();
        model
    }

    fn apply(&mut self) {
        self.env.set(
            self.attack,
            self.decay,
            self.sustain,
            self.release,
            self.sample_rate,
        );
    }

    fn set_attack(&mut self, seconds: f32) {
        if !seconds.is_nan() {
            self.attack = seconds.clamp(0.0, 30.0);
            self.apply();
        }
    }

    fn set_decay(&mut self, seconds: f32) {
        if !seconds.is_nan() {
            self.decay = seconds.clamp(0.0, 30.0);
            self.apply();
        }
    }

    fn set_sustain(&mut self, level: f32) {
        if !level.is_nan() {
            self.sustain = level.clamp(0.0, 1.0);
            self.apply();
        }
    }

    fn set_release(&mut self, seconds: f32) {
        if !seconds.is_nan() {
            self.release = seconds.clamp(0.0, 30.0);
            self.apply();
        }
    }

    fn run(&mut self, frames: u32) -> f32 {
        for _ in 0..frames {
            self.env.next_level();
        }
        self.env.level()
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    On,
    Off,
    Reset,
    Attack(f32),
    Decay(f32),
    Sustain(f32),
    Release(f32),
    Advance(u32, f64),
}

fn script(seed: u64, length: usize) -> Vec<Op> {
    let mut rng = Rng(seed);
    let betas = [
        0.0,
        1.0,
        -5.5,
        1e300,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    (0..length)
        .map(|_| match rng.below(12) {
            0 | 1 => Op::On,
            2 => Op::Off,
            3 => {
                if rng.below(4) == 0 {
                    Op::Reset
                } else {
                    Op::Off
                }
            }
            4 => Op::Attack(TIMES[rng.below(TIMES.len())]),
            5 => Op::Decay(TIMES[rng.below(TIMES.len())]),
            6 => Op::Sustain(SUSTAINS[rng.below(SUSTAINS.len())]),
            7 => Op::Release(TIMES[rng.below(TIMES.len())]),
            _ => Op::Advance(
                FRAMES[rng.below(FRAMES.len())],
                betas[rng.below(betas.len())],
            ),
        })
        .collect()
}

fn pieces(frames: u32, rng: &mut Rng) -> Vec<u32> {
    let sizes = [1, 2, 5, 32, 100, 777];
    let mut remaining = frames;
    let mut out = Vec::new();
    while remaining > 0 {
        if rng.below(3) == 0 {
            out.push(0);
        }
        let take = sizes[rng.below(sizes.len())].min(remaining);
        out.push(take);
        remaining -= take;
    }
    out
}

fn assert_valid(source: &AdsrSource) {
    let output = source.output();
    assert!(output.is_finite());
    assert!((0.0..=1.0).contains(&output), "{output}");
    assert_eq!(source.polarity(), Polarity::Unipolar);
}

fn within<T: Send + 'static>(seconds: u64, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
        .recv_timeout(Duration::from_secs(seconds))
        .expect("the call did not return promptly")
}

fn configured(sample_rate: f32, attack: f32, decay: f32, sustain: f32, release: f32) -> AdsrSource {
    let mut source = AdsrSource::new(sample_rate);
    source.set_attack(attack);
    source.set_decay(decay);
    source.set_sustain(sustain);
    source.set_release(release);
    source
}

fn advance(source: &mut AdsrSource, frames: u32) -> f32 {
    source.advance(Tick::free(frames))
}

fn close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} vs {expected} (tolerance {tolerance})"
    );
}

fn needs_traits<T: Clone + Copy + Debug + PartialEq>() {}

#[test]
fn the_type_has_the_required_derives() {
    needs_traits::<AdsrSource>();
}

#[test]
fn unusable_sample_rates_count_as_48_khz_for_every_script() {
    for rate in [0.0, -0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(AdsrSource::new(rate), AdsrSource::new(48_000.0), "{rate}");
        let mut source = AdsrSource::new(rate);
        let mut model = Model::new(48_000.0);
        source.gate_on();
        model.env.gate_on();
        for _ in 0..40 {
            assert_valid(&source);
            assert_eq!(advance(&mut source, 3).to_bits(), model.run(3).to_bits());
        }
        source.gate_off();
        model.env.gate_off();
        for _ in 0..40 {
            assert_eq!(advance(&mut source, 3).to_bits(), model.run(3).to_bits());
        }
        assert_valid(&source);
    }
}

#[test]
fn construction_accepts_extreme_usable_sample_rates() {
    for rate in [f32::MIN_POSITIVE, 1e-3, 0.5, 1.0, 44_100.0, 1e9, f32::MAX] {
        let mut source = AdsrSource::new(rate);
        let mut model = Model::new(rate);
        source.gate_on();
        model.env.gate_on();
        for _ in 0..40 {
            assert_valid(&source);
            assert_eq!(advance(&mut source, 3).to_bits(), model.run(3).to_bits());
        }
        source.gate_off();
        model.env.gate_off();
        for _ in 0..40 {
            assert_eq!(advance(&mut source, 3).to_bits(), model.run(3).to_bits());
        }
        assert_valid(&source);
    }
}

#[test]
fn a_tiny_sample_rate_makes_every_stage_instant() {
    let mut source = AdsrSource::new(f32::MIN_POSITIVE);
    source.gate_on();
    assert_eq!(advance(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
    assert_eq!(advance(&mut source, 1), 0.7);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    source.gate_off();
    assert_eq!(advance(&mut source, 1), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
}

#[test]
fn the_initial_state_is_idle_at_zero_and_unipolar() {
    for rate in [8_000.0, 44_100.0, 48_000.0, 192_000.0] {
        let mut source = AdsrSource::new(rate);
        assert_eq!(source.output().to_bits(), 0.0f32.to_bits());
        assert_eq!(source.polarity(), Polarity::Unipolar);
        assert_eq!(source.stage(), AdsrStage::Idle);
        assert!(!source.is_active());
        assert_eq!(advance(&mut source, 10_000), 0.0);
        assert_eq!(source.stage(), AdsrStage::Idle);
    }
}

#[test]
fn the_defaults_are_five_ms_attack_100_ms_decay_70_percent_sustain_200_ms_release() {
    let mut source = AdsrSource::new(48_000.0);
    source.gate_on();
    close(advance(&mut source, 120), 0.5, 1e-4);
    assert_eq!(source.stage(), AdsrStage::Attack);
    advance(&mut source, 130);
    assert_eq!(source.stage(), AdsrStage::Decay);
    close(source.output(), 1.0, 0.05);
    advance(&mut source, 4_800);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    assert_eq!(source.output(), 0.7);
    source.gate_off();
    advance(&mut source, 9_600);
    let level = source.output();
    close(level, 0.7 * 0.001, 2e-5);
    assert_eq!(source.stage(), AdsrStage::Release);
    advance(&mut source, 30_000);
    assert_eq!(source.stage(), AdsrStage::Idle);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn the_attack_is_a_linear_ramp_of_exact_binary_steps() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    assert!(source.is_active());
    assert_eq!(source.output(), 0.0);
    for frame in 1..256u32 {
        let level = advance(&mut source, 1);
        assert_eq!(level, frame as f32 / 256.0, "frame {frame}");
        assert_eq!(source.stage(), AdsrStage::Attack);
    }
    assert_eq!(advance(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
}

#[test]
fn the_attack_takes_its_set_time_in_one_call() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    assert_eq!(advance(&mut source, 64), 0.25);
    assert_eq!(advance(&mut source, 64), 0.5);
    assert_eq!(advance(&mut source, 127), 255.0 / 256.0);
    assert_eq!(source.stage(), AdsrStage::Attack);
    assert_eq!(advance(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
}

#[test]
fn the_decay_covers_60_db_of_its_span_in_its_set_time() {
    for (frames, expected_ratio) in [
        (128, 0.001f64.powf(0.25)),
        (256, 0.001f64.powf(0.5)),
        (384, 0.001f64.powf(0.75)),
        (480, 0.001f64.powf(480.0 / 512.0)),
    ] {
        let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
        source.gate_on();
        advance(&mut source, 256);
        let level = advance(&mut source, frames);
        assert_eq!(source.stage(), AdsrStage::Decay, "{frames}");
        close(level, 0.5 + 0.5 * expected_ratio as f32, 1e-5);
    }
}

#[test]
fn the_decay_ends_in_sustain_exactly_at_the_sustain_level() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.25, 0.5);
    source.gate_on();
    advance(&mut source, 256);
    advance(&mut source, 505);
    assert_eq!(source.stage(), AdsrStage::Decay);
    advance(&mut source, 10);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    assert_eq!(source.output(), 0.25);
    assert_eq!(advance(&mut source, 12_345), 0.25);
    assert!(source.is_active());
}

#[test]
fn the_release_covers_60_db_in_its_set_time_and_ends_in_idle() {
    for frames in [128u32, 256, 384, 512] {
        let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
        source.gate_on();
        advance(&mut source, 2_000);
        assert_eq!(source.output(), 0.5);
        source.gate_off();
        let level = advance(&mut source, frames);
        let expected = 0.5 * 0.001f64.powf(f64::from(frames) / 512.0);
        assert_eq!(source.stage(), AdsrStage::Release);
        assert!(
            (f64::from(level) - expected).abs() <= expected * 1e-3 + 1e-9,
            "{frames}: {level} vs {expected}"
        );
    }
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    advance(&mut source, 2_000);
    source.gate_off();
    advance(&mut source, 790);
    assert_eq!(source.stage(), AdsrStage::Release);
    assert!(source.output() > 0.0);
    advance(&mut source, 25);
    assert_eq!(source.stage(), AdsrStage::Idle);
    assert_eq!(source.output().to_bits(), 0.0f32.to_bits());
    assert!(!source.is_active());
}

#[test]
fn sixty_db_points_hold_at_several_sample_rates_and_times() {
    for (rate, release, decay) in [
        (48_000.0f32, 0.2f32, 0.1f32),
        (44_100.0, 0.5, 0.25),
        (8_000.0, 1.0, 0.5),
        (96_000.0, 0.05, 0.02),
    ] {
        let mut source = configured(rate, 0.0, decay, 0.2, release);
        source.gate_on();
        advance(&mut source, 1);
        assert_eq!(source.output(), 1.0);
        let decay_frames = (decay * rate) as u32 - 100;
        let level = advance(&mut source, decay_frames);
        let remaining = f64::from(decay_frames) / f64::from(decay * rate);
        let span = 0.8 * 0.001f64.powf(remaining);
        assert!((f64::from(level) - 0.2 - span).abs() <= span * 0.02 + 1e-6);
        advance(&mut source, 1_000_000);
        assert_eq!(source.output(), 0.2);
        source.gate_off();
        let release_frames = (release * rate) as u32;
        let level = advance(&mut source, release_frames);
        close(level, 0.2 * 0.001, 0.2 * 0.001 * 0.03);
    }
}

#[test]
fn retriggering_continues_from_the_current_level_without_a_jump() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    advance(&mut source, 2_000);
    assert_eq!(source.output(), 0.5);
    source.gate_on();
    assert_eq!(source.output(), 0.5);
    assert_eq!(source.stage(), AdsrStage::Attack);
    assert_eq!(advance(&mut source, 1), 0.5 + 1.0 / 256.0);
    assert_eq!(advance(&mut source, 127), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);

    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    advance(&mut source, 2_000);
    source.gate_off();
    advance(&mut source, 400);
    let released = source.output();
    assert!(released > 0.0 && released < 0.01);
    source.gate_on();
    assert_eq!(source.output(), released);
    assert_eq!(advance(&mut source, 1), released + 1.0 / 256.0);
    assert_eq!(source.stage(), AdsrStage::Attack);
}

#[test]
fn retriggering_at_the_full_sustain_level_still_walks_through_decay_into_sustain() {
    let mut source = configured(1024.0, 0.25, 0.5, 1.0, 0.5);
    source.gate_on();
    assert_eq!(advance(&mut source, 256), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
    assert_eq!(advance(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    source.gate_on();
    assert_eq!(advance(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
    source.gate_on();
    assert_eq!(advance(&mut source, 2), 1.0);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    source.gate_on();
    assert_eq!(advance(&mut source, u32::MAX), 1.0);
    assert_eq!(source.stage(), AdsrStage::Sustain);
}

#[test]
fn gate_off_releases_from_whatever_the_current_level_is() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    advance(&mut source, 128);
    assert_eq!(source.output(), 0.5);
    source.gate_off();
    assert_eq!(source.stage(), AdsrStage::Release);
    assert_eq!(source.output(), 0.5);
    let coefficient = 0.001f64.powf(1.0 / 512.0);
    close(advance(&mut source, 1), (0.5 * coefficient) as f32, 1e-7);

    let mut idle = AdsrSource::new(1024.0);
    idle.gate_off();
    assert_eq!(idle.stage(), AdsrStage::Idle);
    assert!(!idle.is_active());
    assert_eq!(advance(&mut idle, 100), 0.0);
}

#[test]
fn a_zero_attack_jumps_to_full_scale_on_the_first_sample() {
    for value in [0.0, -1.0, f32::NEG_INFINITY, 1e-9, -0.0] {
        let mut source = configured(1024.0, value, 0.5, 0.5, 0.5);
        source.gate_on();
        assert_eq!(advance(&mut source, 1), 1.0, "{value}");
        assert_eq!(source.stage(), AdsrStage::Decay);
    }
}

#[test]
fn attack_times_clamp_to_thirty_seconds() {
    for value in [30.0, 31.0, 1e30, f32::MAX, f32::INFINITY] {
        let mut source = configured(1024.0, value, 0.5, 0.5, 0.5);
        source.gate_on();
        let level = advance(&mut source, 1024);
        close(level, 1024.0 / 30_720.0, 1e-6);
        assert_eq!(source.stage(), AdsrStage::Attack, "{value}");
    }
    let mut source = configured(1024.0, 29.0, 0.5, 0.5, 0.5);
    source.gate_on();
    assert!((advance(&mut source, 1024) - 1024.0 / 30_720.0).abs() > 5e-4);
}

#[test]
fn decay_times_clamp_to_thirty_seconds() {
    for value in [30.0, 31.0, 1e30, f32::INFINITY] {
        let mut source = configured(1024.0, 0.0, value, 0.5, 0.5);
        source.gate_on();
        advance(&mut source, 1);
        let level = advance(&mut source, 15_360);
        close(level, 0.5 + 0.5 * 0.001f32.sqrt(), 1e-3);
        assert_eq!(source.stage(), AdsrStage::Decay, "{value}");
    }
    for value in [0.0, -1.0, f32::NEG_INFINITY] {
        let mut source = configured(1024.0, 0.0, value, 0.5, 0.5);
        source.gate_on();
        advance(&mut source, 1);
        assert_eq!(source.output(), 1.0);
        assert_eq!(advance(&mut source, 1), 0.5, "{value}");
        assert_eq!(source.stage(), AdsrStage::Sustain);
    }
}

#[test]
fn release_times_clamp_to_thirty_seconds() {
    for value in [30.0, 31.0, 1e30, f32::INFINITY] {
        let mut source = configured(1024.0, 0.0, 0.0, 1.0, value);
        source.gate_on();
        advance(&mut source, 2);
        assert_eq!(source.output(), 1.0);
        source.gate_off();
        let level = advance(&mut source, 15_360);
        close(level, 0.001f32.sqrt(), 0.001);
        assert_eq!(source.stage(), AdsrStage::Release, "{value}");
    }
    for value in [0.0, -1.0, f32::NEG_INFINITY] {
        let mut source = configured(1024.0, 0.0, 0.0, 1.0, value);
        source.gate_on();
        advance(&mut source, 2);
        source.gate_off();
        assert_eq!(advance(&mut source, 1), 0.0, "{value}");
        assert_eq!(source.stage(), AdsrStage::Idle);
    }
}

#[test]
fn sustain_clamps_to_the_unit_range() {
    for (value, expected) in [
        (-1.0, 0.0),
        (f32::NEG_INFINITY, 0.0),
        (0.0, 0.0),
        (0.25, 0.25),
        (1.0, 1.0),
        (2.0, 1.0),
        (f32::INFINITY, 1.0),
        (f32::MAX, 1.0),
    ] {
        let mut source = configured(1024.0, 0.0, 0.0, value, 0.5);
        source.gate_on();
        advance(&mut source, 3);
        assert_eq!(source.output(), expected, "{value}");
        assert_eq!(source.stage(), AdsrStage::Sustain, "{value}");
        assert!(source.is_active());
    }
}

#[test]
fn out_of_range_settings_are_stored_as_the_clamped_value() {
    type Setter = fn(&mut AdsrSource, f32);
    let base = configured(1024.0, 0.1, 0.2, 0.3, 0.4);
    let time_setters: [Setter; 3] = [
        AdsrSource::set_attack,
        AdsrSource::set_decay,
        AdsrSource::set_release,
    ];
    for setter in time_setters {
        for (raw, clamped) in [
            (-1.0, 0.0),
            (f32::NEG_INFINITY, 0.0),
            (f32::MIN, 0.0),
            (31.0, 30.0),
            (1e30, 30.0),
            (f32::MAX, 30.0),
            (f32::INFINITY, 30.0),
            (12.5, 12.5),
        ] {
            let mut left = base;
            let mut right = base;
            setter(&mut left, raw);
            setter(&mut right, clamped);
            assert_eq!(left, right, "{raw}");
        }
    }
    for (raw, clamped) in [
        (-1.0, 0.0),
        (f32::NEG_INFINITY, 0.0),
        (f32::MIN, 0.0),
        (2.0, 1.0),
        (f32::MAX, 1.0),
        (f32::INFINITY, 1.0),
        (0.25, 0.25),
    ] {
        let mut left = base;
        let mut right = base;
        left.set_sustain(raw);
        right.set_sustain(clamped);
        assert_eq!(left, right, "{raw}");
    }
}

#[test]
fn nan_setters_change_nothing_and_never_poison_the_level() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.3, 0.5);
    let reference = source;
    source.set_attack(f32::NAN);
    source.set_decay(f32::NAN);
    source.set_sustain(f32::NAN);
    source.set_release(f32::NAN);
    assert_eq!(source, reference);
    source.gate_on();
    let mut model = Model::new(1024.0);
    model.set_attack(0.25);
    model.set_decay(0.5);
    model.set_sustain(0.3);
    model.set_release(0.5);
    model.env.gate_on();
    for step in 0..20u32 {
        source.set_sustain(f32::NAN);
        source.set_attack(f32::NAN);
        let before = source.output();
        source.set_release(f32::NAN);
        source.set_decay(f32::NAN);
        assert_eq!(source.output().to_bits(), before.to_bits());
        assert_eq!(
            advance(&mut source, 97 + step).to_bits(),
            model.run(97 + step).to_bits()
        );
        assert_valid(&source);
    }
    source.gate_off();
    source.set_sustain(f32::NAN);
    advance(&mut source, 5_000);
    assert_eq!(source.output(), 0.0);
    assert_valid(&source);
}

#[test]
fn nan_ignored_keeps_the_previous_value_for_each_setter() {
    let mut source = configured(1024.0, 0.0, 0.0, 0.3, 0.0);
    source.set_sustain(f32::NAN);
    source.gate_on();
    advance(&mut source, 3);
    assert_eq!(source.output(), 0.3);
    source.set_attack(f32::NAN);
    source.gate_on();
    assert_eq!(advance(&mut source, 1), 1.0);
    source.set_decay(f32::NAN);
    assert_eq!(advance(&mut source, 1), 0.3);
    source.set_release(f32::NAN);
    source.gate_off();
    assert_eq!(advance(&mut source, 1), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
}

#[test]
fn setters_take_effect_from_the_next_sample_not_retroactively() {
    let mut source = configured(1024.0, 0.0, 0.0, 0.3, 0.5);
    source.gate_on();
    advance(&mut source, 5);
    assert_eq!(source.output(), 0.3);
    source.set_sustain(0.9);
    assert_eq!(source.output(), 0.3);
    assert_eq!(advance(&mut source, 0), 0.3);
    assert_eq!(advance(&mut source, 1), 0.9);
    assert_eq!(advance(&mut source, u32::MAX), 0.9);
}

#[test]
fn reset_returns_to_idle_at_zero_keeping_every_setting() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.25, 0.4);
    let fresh = source;
    for frames in [0u32, 30, 300, 3_000] {
        source.gate_on();
        advance(&mut source, frames);
        if frames == 3_000 {
            source.gate_off();
            advance(&mut source, 100);
        }
        source.reset();
        assert_eq!(source.output().to_bits(), 0.0f32.to_bits());
        assert_eq!(source.stage(), AdsrStage::Idle);
        assert!(!source.is_active());
        assert_eq!(source, fresh);
        assert_eq!(advance(&mut source, 500), 0.0);
    }
    source.gate_on();
    assert_eq!(advance(&mut source, 64), 0.25);
    advance(&mut source, 192);
    advance(&mut source, 2_000);
    assert_eq!(source.output(), 0.25);
    source.gate_off();
    let level = advance(&mut source, 512);
    let expected = 0.25 * 0.001f64.powf(512.0 / 409.6);
    assert!((f64::from(level) - expected).abs() <= expected * 1e-3);
}

#[test]
fn reset_in_the_middle_of_an_attack_forgets_the_level() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    advance(&mut source, 100);
    assert_eq!(source.output(), 100.0 / 256.0);
    source.reset();
    source.gate_on();
    assert_eq!(advance(&mut source, 1), 1.0 / 256.0);
}

#[test]
fn advance_matches_an_independent_per_sample_reference_for_random_scripts() {
    for sample_rate in [1_000.0f32, 2_000.0, 8_000.0] {
        for seed in 1..=30u64 {
            let ops = script(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 250);
            let mut whole = AdsrSource::new(sample_rate);
            let mut split = AdsrSource::new(sample_rate);
            let mut model = Model::new(sample_rate);
            let mut rng = Rng(seed + 77);
            for op in ops {
                match op {
                    Op::On => {
                        whole.gate_on();
                        split.gate_on();
                        model.env.gate_on();
                    }
                    Op::Off => {
                        whole.gate_off();
                        split.gate_off();
                        model.env.gate_off();
                    }
                    Op::Reset => {
                        whole.reset();
                        split.reset();
                        model.env.reset();
                    }
                    Op::Attack(value) => {
                        whole.set_attack(value);
                        split.set_attack(value);
                        model.set_attack(value);
                    }
                    Op::Decay(value) => {
                        whole.set_decay(value);
                        split.set_decay(value);
                        model.set_decay(value);
                    }
                    Op::Sustain(value) => {
                        whole.set_sustain(value);
                        split.set_sustain(value);
                        model.set_sustain(value);
                    }
                    Op::Release(value) => {
                        whole.set_release(value);
                        split.set_release(value);
                        model.set_release(value);
                    }
                    Op::Advance(frames, beats) => {
                        let returned = whole.advance(Tick::new(frames, beats));
                        let mut last = split.output();
                        for piece in pieces(frames, &mut rng) {
                            last = split.advance(Tick::new(piece, beats));
                        }
                        let expected = model.run(frames);
                        assert_eq!(returned.to_bits(), expected.to_bits(), "{seed} {frames}");
                        assert_eq!(last.to_bits(), expected.to_bits(), "{seed} {frames}");
                    }
                }
                assert_eq!(whole.output().to_bits(), model.env.level().to_bits());
                assert_eq!(split.output().to_bits(), model.env.level().to_bits());
                assert_eq!(whole.stage(), model.env.stage());
                assert_eq!(split.stage(), model.env.stage());
                assert_eq!(whole.is_active(), model.env.is_active());
                assert_valid(&whole);
                assert_valid(&split);
            }
            assert_eq!(whole, split);
        }
    }
}

#[test]
fn block_partitions_agree_with_the_reference_over_a_full_gate_cycle() {
    let partitions: [&[u32]; 9] = [
        &[1],
        &[2],
        &[3],
        &[7],
        &[32],
        &[33, 0, 0, 5],
        &[100],
        &[1000],
        &[4097],
    ];
    for chunks in partitions {
        let mut source = configured(1024.0, 0.25, 0.5, 0.4, 0.5);
        let mut model = Model::new(1024.0);
        model.set_attack(0.25);
        model.set_decay(0.5);
        model.set_sustain(0.4);
        model.set_release(0.5);
        source.gate_on();
        model.env.gate_on();
        for phase in 0..2 {
            let mut done = 0u32;
            let total = 3_000u32;
            let mut index = 0;
            while done < total {
                let take = chunks[index % chunks.len()].min(total - done);
                index += 1;
                let level = advance(&mut source, take);
                let expected = model.run(take);
                done += take;
                assert_eq!(level.to_bits(), expected.to_bits(), "{chunks:?} {done}");
                assert_eq!(source.stage(), model.env.stage());
            }
            if phase == 0 {
                source.gate_off();
                model.env.gate_off();
            }
        }
        assert_eq!(source.stage(), AdsrStage::Idle);
        assert_eq!(source.output(), 0.0);
    }
}

#[test]
fn zero_frames_leave_the_state_untouched_and_the_beats_field_is_ignored() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    advance(&mut source, 50);
    let before = source;
    for beats in [
        0.0,
        1.0,
        -1.0,
        1e300,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert_eq!(source.advance(Tick::new(0, beats)), 50.0 / 256.0, "{beats}");
        assert_eq!(source, before);
    }
    let mut a = before;
    let mut b = before;
    for (index, beats) in [f64::NAN, 1e300, f64::NEG_INFINITY, 3.5]
        .into_iter()
        .enumerate()
    {
        let x = a.advance(Tick::new(17 + index as u32, beats));
        let y = b.advance(Tick::free(17 + index as u32));
        assert_eq!(x.to_bits(), y.to_bits());
        assert_eq!(a, b);
    }
}

#[test]
fn advance_returns_the_new_output() {
    let mut source = configured(1024.0, 0.25, 0.5, 0.5, 0.5);
    source.gate_on();
    for frames in [0u32, 1, 10, 300, 1_000, 5_000] {
        let returned = advance(&mut source, frames);
        assert_eq!(returned.to_bits(), source.output().to_bits());
    }
}

#[test]
fn max_frames_in_idle_returns_immediately_at_zero() {
    let mut source = AdsrSource::new(48_000.0);
    let level = within(20, move || advance(&mut source, u32::MAX));
    assert_eq!(level, 0.0);
}

#[test]
fn max_frames_in_a_thirty_second_attack_ends_in_sustain() {
    let mut source = configured(48_000.0, 30.0, 0.1, 0.7, 0.2);
    source.gate_on();
    let (level, stage, active) = within(60, move || {
        let level = advance(&mut source, u32::MAX);
        (level, source.stage(), source.is_active())
    });
    assert_eq!(level, 0.7);
    assert_eq!(stage, AdsrStage::Sustain);
    assert!(active);
}

#[test]
fn max_frames_in_a_short_decay_ends_in_sustain() {
    let mut source = configured(48_000.0, 0.0, 0.1, 0.7, 0.2);
    source.gate_on();
    advance(&mut source, 1);
    assert_eq!(source.stage(), AdsrStage::Decay);
    let (level, stage) = within(60, move || (advance(&mut source, u32::MAX), source.stage()));
    assert_eq!(level, 0.7);
    assert_eq!(stage, AdsrStage::Sustain);
}

#[test]
fn max_frames_in_sustain_holds_the_sustain_level() {
    let mut source = configured(48_000.0, 0.0, 0.0, 0.35, 0.2);
    source.gate_on();
    advance(&mut source, 10);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    let level = within(20, move || advance(&mut source, u32::MAX));
    assert_eq!(level, 0.35);
}

#[test]
fn max_frames_in_a_thirty_second_release_ends_in_idle() {
    let mut source = configured(48_000.0, 0.0, 0.0, 0.7, 30.0);
    source.gate_on();
    advance(&mut source, 10);
    source.gate_off();
    advance(&mut source, 10);
    assert_eq!(source.stage(), AdsrStage::Release);
    let (level, stage, active) = within(60, move || {
        let level = advance(&mut source, u32::MAX);
        (level, source.stage(), source.is_active())
    });
    assert_eq!(level, 0.0);
    assert_eq!(stage, AdsrStage::Idle);
    assert!(!active);
}

#[test]
fn max_frames_through_every_stage_in_sequence_stays_bounded() {
    let mut source = configured(48_000.0, 30.0, 30.0, 0.0, 30.0);
    let (a, b, c, d) = within(120, move || {
        source.gate_on();
        let a = advance(&mut source, u32::MAX);
        source.gate_off();
        let b = advance(&mut source, u32::MAX);
        source.gate_on();
        let c = advance(&mut source, u32::MAX);
        source.reset();
        source.gate_on();
        let d = advance(&mut source, u32::MAX);
        (a, b, c, d)
    });
    assert_eq!((a, b, c, d), (0.0, 0.0, 0.0, 0.0));
}

#[test]
fn max_frames_with_long_envelopes_returns_promptly_at_the_reference_terminal_level() {
    for (rate, attack, decay, sustain) in [
        (48_000.0f32, 0.0f32, 5.0f32, 0.7f32),
        (48_000.0, 0.0, 30.0, 0.7),
        (48_000.0, 0.0, 30.0, 0.5),
        (48_000.0, 0.0, 10.0, 0.99),
        (48_000.0, 0.0, 2.0, 0.3),
        (192_000.0, 30.0, 30.0, 0.7),
    ] {
        let mut source = configured(rate, attack, decay, sustain, 0.2);
        source.gate_on();
        let (level, stage) = within(30, move || (advance(&mut source, u32::MAX), source.stage()));
        let mut model = Model::new(rate);
        model.set_attack(attack);
        model.set_decay(decay);
        model.set_sustain(sustain);
        model.env.gate_on();
        model.run(((attack + decay) * rate * 1.5) as u32 + 10);
        let case = format!("{rate} {attack} {decay} {sustain}");
        assert_eq!(level.to_bits(), model.env.level().to_bits(), "{case}");
        assert_eq!(stage, model.env.stage(), "{case}");
        assert!(
            (sustain..=sustain + 0.03).contains(&level),
            "{case} {level}"
        );
    }
}

#[test]
fn max_frames_at_extreme_sample_rates_return_promptly_with_a_stable_output() {
    for rate in [3.0e5, 3.84e6, 1e8] {
        let mut source = AdsrSource::new(rate);
        source.gate_on();
        let (first, second) = within(60, move || {
            let first = advance(&mut source, u32::MAX);
            (first, advance(&mut source, u32::MAX))
        });
        assert_eq!(first.to_bits(), second.to_bits(), "{rate}");
        assert!((0.0..=1.0).contains(&first), "{rate} {first}");
    }
}

#[test]
fn extreme_frame_counts_split_into_pieces_agree() {
    let mut a = configured(8_000.0, 0.1, 0.1, 0.4, 0.2);
    let mut b = a;
    a.gate_on();
    b.gate_on();
    let whole = advance(&mut a, u32::MAX);
    let mut last = 0.0;
    for piece in [1u32, 5, 100, 0, u32::MAX / 2, u32::MAX / 2, 1] {
        last = advance(&mut b, piece);
    }
    assert_eq!(whole, 0.4);
    assert_eq!(last, 0.4);
    assert_eq!(a, b);
    a.gate_off();
    b.gate_off();
    assert_eq!(advance(&mut a, u32::MAX), 0.0);
    assert_eq!(advance(&mut b, 10_000_000), 0.0);
    assert_eq!(a, b);
}

#[test]
fn identical_scripts_give_identical_results_and_copies_diverge_only_by_input() {
    let ops = script(0xABCD, 300);
    let run = |ops: &[Op]| {
        let mut source = AdsrSource::new(2_000.0);
        let mut trace = Vec::new();
        for op in ops {
            match *op {
                Op::On => source.gate_on(),
                Op::Off => source.gate_off(),
                Op::Reset => source.reset(),
                Op::Attack(value) => source.set_attack(value),
                Op::Decay(value) => source.set_decay(value),
                Op::Sustain(value) => source.set_sustain(value),
                Op::Release(value) => source.set_release(value),
                Op::Advance(frames, beats) => {
                    trace.push(source.advance(Tick::new(frames, beats)).to_bits());
                }
            }
        }
        (source, trace)
    };
    let first = run(&ops);
    let second = run(&ops);
    assert_eq!(first.0, second.0);
    assert_eq!(first.1, second.1);
    let mut copy = first.0;
    let mut original = first.0;
    copy.gate_on();
    original.gate_on();
    assert_eq!(advance(&mut copy, 777), advance(&mut original, 777));
    assert_eq!(copy, original);
}

#[test]
fn the_output_stays_finite_and_in_range_under_hostile_inputs() {
    for rate in [1.0f32, 48_000.0, f32::MAX] {
        let mut source = AdsrSource::new(rate);
        for value in TIMES {
            source.set_attack(value);
            source.set_decay(value);
            source.set_release(value);
            for sustain in SUSTAINS {
                source.set_sustain(sustain);
                source.gate_on();
                for _ in 0..3 {
                    advance(&mut source, 1000);
                    assert_valid(&source);
                }
                source.gate_off();
                advance(&mut source, 1000);
                assert_valid(&source);
            }
        }
    }
}

#[test]
fn setters_gates_and_long_runs_never_touch_the_heap() {
    let mut source = AdsrSource::new(48_000.0);
    let mut sink = 0.0f32;
    let events = common::heap_events(|| {
        for value in TIMES {
            source.set_attack(value);
            source.set_decay(value.abs().min(0.2));
            source.set_release(value.abs().min(0.2));
            source.set_sustain(value);
            source.gate_on();
            sink += source.advance(Tick::new(4_000, value as f64));
            source.gate_off();
            sink += source.advance(Tick::free(4_000));
            source.reset();
        }
        source.set_attack(0.01);
        source.set_decay(0.05);
        source.set_sustain(0.6);
        source.set_release(0.05);
        for _ in 0..3_000 {
            source.gate_on();
            sink += source.advance(Tick::free(64));
            source.gate_off();
            sink += source.advance(Tick::free(32));
            sink += source.output();
            sink += if source.is_active() { 1.0 } else { 0.0 };
            let _ = source.stage();
            let _ = source.polarity();
        }
        source.gate_on();
        sink += source.advance(Tick::free(u32::MAX));
        source.gate_off();
        sink += source.advance(Tick::free(u32::MAX));
    });
    assert_eq!(events, 0);
    assert!(sink.is_finite());
}
