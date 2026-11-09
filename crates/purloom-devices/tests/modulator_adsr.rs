mod common;

use purloom_devices::modulator::{AdsrSource, Polarity, Tick, CONTROL_FRAMES};
use purloom_dsp::{Adsr, AdsrStage};

const SAMPLE_RATE: f32 = 48_000.0;

type Setter = fn(&mut AdsrSource, f32);

fn source(attack: f32, decay: f32, sustain: f32, release: f32) -> AdsrSource {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    source.set_attack(attack);
    source.set_decay(decay);
    source.set_sustain(sustain);
    source.set_release(release);
    source
}

fn reference(attack: f32, decay: f32, sustain: f32, release: f32) -> Adsr {
    let mut envelope = Adsr::default();
    envelope.set(attack, decay, sustain, release, SAMPLE_RATE);
    envelope
}

fn run(envelope: &mut Adsr, frames: u32) -> f32 {
    for _ in 0..frames {
        envelope.next_level();
    }
    envelope.level()
}

fn step(source: &mut AdsrSource, frames: u32) -> f32 {
    source.advance(Tick::free(frames))
}

fn assert_close(actual: f32, expected: f64, tolerance: f64, context: &str) {
    assert!(
        (f64::from(actual) - expected).abs() <= tolerance,
        "{context}: {actual} vs {expected}"
    );
}

fn decay_level(sustain: f64, seconds: f64, elapsed: f64) -> f64 {
    sustain + (1.0 - sustain) * 0.001f64.powf(elapsed / seconds)
}

fn matches_reference(source: &mut AdsrSource, mut envelope: Adsr) {
    source.gate_on();
    envelope.gate_on();
    assert_eq!(step(source, 5_000), run(&mut envelope, 5_000));
    source.gate_off();
    envelope.gate_off();
    assert_eq!(step(source, 5_000), run(&mut envelope, 5_000));
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    for rate in [
        0.0,
        -0.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut source = AdsrSource::new(rate);
        let mut expected = AdsrSource::new(SAMPLE_RATE);
        assert_eq!(source, expected, "{rate}");
        source.gate_on();
        expected.gate_on();
        assert_eq!(
            step(&mut source, 5_000),
            step(&mut expected, 5_000),
            "{rate}"
        );
        source.gate_off();
        expected.gate_off();
        assert_eq!(
            step(&mut source, 5_000),
            step(&mut expected, 5_000),
            "{rate}"
        );
        assert_eq!(source, expected, "{rate}");
    }
}

#[test]
fn usable_sample_rates_set_the_envelope_times() {
    for rate in [8_000.0, 44_100.0, 96_000.0, 192_000.0] {
        let mut envelope = Adsr::default();
        envelope.set(0.005, 0.1, 0.7, 0.2, rate);
        matches_reference(&mut AdsrSource::new(rate), envelope);
    }
}

fn attack_only(rate: f32, seconds: f32) -> AdsrSource {
    let mut source = AdsrSource::new(rate);
    source.set_attack(seconds);
    source.set_decay(0.0);
    source.set_sustain(1.0);
    source.set_release(0.0);
    source.gate_on();
    source
}

#[test]
fn a_30_second_attack_takes_30_seconds_at_every_audio_rate() {
    for rate in [48_000.0, 96_000.0, 192_000.0, 384_000.0] {
        let frames = (30.0 * f64::from(rate)) as u32;
        let mut source = attack_only(rate, 30.0);
        step(&mut source, frames - 2);
        assert_eq!(source.stage(), AdsrStage::Attack, "{rate}");
        assert!(
            source.output() > 0.999_99 && source.output() < 1.0,
            "{rate}: {}",
            source.output()
        );
        step(&mut source, 4);
        assert_ne!(source.stage(), AdsrStage::Attack, "{rate}");
        assert!((source.output() - 1.0).abs() < 1e-5, "{rate}");
    }
}

#[test]
fn the_attack_takes_the_same_time_in_32_frame_control_periods() {
    for rate in [48_000.0, 96_000.0, 192_000.0, 384_000.0] {
        let frames = (30.0 * f64::from(rate)) as u32;
        assert_eq!(frames % CONTROL_FRAMES, 0);
        let mut whole = attack_only(rate, 30.0);
        let mut periods = attack_only(rate, 30.0);
        step(&mut whole, frames - CONTROL_FRAMES);
        for _ in 0..frames / CONTROL_FRAMES - 1 {
            step(&mut periods, CONTROL_FRAMES);
        }
        assert_eq!(periods, whole, "{rate}");
        assert_eq!(periods.stage(), AdsrStage::Attack, "{rate}");
        step(&mut periods, CONTROL_FRAMES);
        step(&mut periods, CONTROL_FRAMES);
        assert_ne!(periods.stage(), AdsrStage::Attack, "{rate}");
        assert!((periods.output() - 1.0).abs() < 1e-5, "{rate}");
    }
}

#[test]
fn short_attacks_still_take_their_set_time() {
    for rate in [48_000.0, 96_000.0, 192_000.0, 384_000.0] {
        for seconds in [0.005, 0.01] {
            let expected = f64::from(seconds) * f64::from(rate);
            let half = (expected / 2.0).round() as u32;
            let mut midpoint = attack_only(rate, seconds);
            assert_close(
                step(&mut midpoint, half),
                f64::from(half) / expected,
                1e-6,
                &format!("{seconds} s at {rate} Hz"),
            );
            let mut source = attack_only(rate, seconds);
            step(&mut source, expected.floor() as u32 - 1);
            assert_eq!(source.stage(), AdsrStage::Attack, "{seconds} s at {rate}");
            step(&mut source, 3);
            assert_ne!(source.stage(), AdsrStage::Attack, "{seconds} s at {rate}");
        }
    }
}

#[test]
fn starts_idle_at_zero_and_is_unipolar() {
    let source = AdsrSource::new(SAMPLE_RATE);
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
    assert!(!source.is_active());
    assert_eq!(source.polarity(), Polarity::Unipolar);
}

#[test]
fn idle_source_stays_at_zero_without_a_gate() {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    assert_eq!(step(&mut source, 10_000), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
    source.gate_off();
    assert_eq!(step(&mut source, 10), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
}

#[test]
fn defaults_are_5_ms_attack_100_ms_decay_070_sustain_and_200_ms_release() {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    source.gate_on();
    assert_close(
        step(&mut source, 1),
        1.0 / 240.0,
        1e-7,
        "first attack sample",
    );
    assert_close(step(&mut source, 119), 0.5, 5e-5, "half of the attack");
    let level = step(&mut source, 122);
    assert!(level > 0.99 && level <= 1.0, "{level}");
    assert_eq!(source.stage(), AdsrStage::Decay);
    assert_eq!(step(&mut source, 20_000), 0.7);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    source.gate_off();
    assert_close(
        step(&mut source, 9_600),
        0.7 * 0.001,
        5e-6,
        "release at 200 ms",
    );
}

#[test]
fn time_constants_scale_with_the_sample_rate() {
    let mut source = AdsrSource::new(44_100.0);
    source.set_attack(0.01);
    source.set_sustain(1.0);
    source.set_release(0.05);
    source.gate_on();
    assert_close(
        step(&mut source, 1),
        1.0 / 441.0,
        1e-7,
        "first attack sample",
    );
    assert_close(
        step(&mut source, 219),
        220.0 / 441.0,
        5e-5,
        "attack midpoint",
    );
    assert_eq!(step(&mut source, 5_000), 1.0);
    source.gate_off();
    assert_close(step(&mut source, 2_205), 0.001, 1e-6, "60 dB after 50 ms");
}

#[test]
fn attack_rises_in_linear_steps_of_one_over_attack_samples() {
    let mut source = source(0.01, 0.1, 0.5, 0.1);
    source.gate_on();
    let mut previous = 0.0;
    for frame in 1..=479u32 {
        let level = step(&mut source, 1);
        assert_close(level, f64::from(frame) / 480.0, 5e-5, "ramp");
        assert_close(level - previous, 1.0 / 480.0, 1e-6, "slope");
        assert_eq!(source.stage(), AdsrStage::Attack);
        previous = level;
    }
    let peak = (480..=482)
        .map(|_| step(&mut source, 1))
        .fold(0.0, f32::max);
    assert_eq!(peak, 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
}

#[test]
fn zero_attack_reaches_full_level_in_one_sample() {
    let mut source = source(0.0, 0.1, 0.5, 0.1);
    source.gate_on();
    assert_eq!(step(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
}

#[test]
fn decay_follows_the_exponential_and_reaches_sustain_at_60_db() {
    let mut source = source(0.0, 0.05, 0.5, 0.2);
    source.gate_on();
    step(&mut source, 1);
    let mut elapsed = 0;
    for checkpoint in [600, 1_200, 2_000, 2_280] {
        let level = step(&mut source, checkpoint - elapsed);
        elapsed = checkpoint;
        let seconds = f64::from(checkpoint) / 48_000.0;
        assert_close(level, decay_level(0.5, 0.05, seconds), 1e-5, "decay");
        assert_eq!(source.stage(), AdsrStage::Decay, "{checkpoint}");
    }
    assert_eq!(step(&mut source, 120), 0.5);
    assert_eq!(source.stage(), AdsrStage::Sustain);
}

#[test]
fn release_covers_60_db_in_the_release_time_and_then_goes_idle() {
    let mut source = source(0.0, 0.0, 1.0, 0.05);
    source.gate_on();
    step(&mut source, 2);
    assert_eq!(source.output(), 1.0);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    source.gate_off();
    assert_eq!(source.stage(), AdsrStage::Release);
    assert_close(step(&mut source, 1_200), 0.001f64.sqrt(), 1e-5, "half time");
    assert_close(step(&mut source, 1_200), 0.001, 1e-6, "release time");
    assert!(source.is_active());
    assert_close(
        step(&mut source, 1_400),
        0.001f64.powf(3_800.0 / 2_400.0),
        1e-6,
        "tail",
    );
    assert_eq!(source.stage(), AdsrStage::Release);
    assert_eq!(step(&mut source, 300), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
    assert!(!source.is_active());
}

#[test]
fn sustain_holds_the_set_level_and_follows_changes_on_the_next_sample() {
    let mut source = source(0.0, 0.0, 0.3, 0.2);
    source.gate_on();
    assert_eq!(step(&mut source, 48_000), 0.3);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    assert!(source.is_active());
    source.set_sustain(0.6);
    assert_eq!(source.output(), 0.3);
    assert_eq!(step(&mut source, 0), 0.3);
    assert_eq!(step(&mut source, 1), 0.6);
    assert_eq!(source.stage(), AdsrStage::Sustain);
}

#[test]
fn gate_off_during_attack_releases_from_the_current_level() {
    let mut source = source(0.01, 0.1, 0.5, 0.1);
    source.gate_on();
    assert_close(step(&mut source, 240), 0.5, 5e-5, "mid attack");
    source.gate_off();
    assert_eq!(source.stage(), AdsrStage::Release);
    let released = step(&mut source, 1);
    assert_close(
        released,
        0.5 * 0.001f64.powf(1.0 / 4_800.0),
        5e-5,
        "first release sample",
    );
}

#[test]
fn retrigger_attacks_from_the_current_level_without_a_jump() {
    let mut source = source(0.01, 0.1, 0.5, 0.1);
    source.gate_on();
    step(&mut source, 10_000);
    source.gate_off();
    let held = step(&mut source, 1_500);
    assert_close(
        held,
        0.5 * 0.001f64.powf(1_500.0 / 4_800.0),
        1e-5,
        "released level",
    );
    source.gate_on();
    assert_eq!(source.stage(), AdsrStage::Attack);
    assert_eq!(source.output(), held);
    let first = step(&mut source, 1);
    assert_close(
        first,
        f64::from(held) + 1.0 / 480.0,
        1e-6,
        "first retrigger sample",
    );
    let later = step(&mut source, 9);
    assert_close(
        later,
        f64::from(held) + 10.0 / 480.0,
        1e-5,
        "retrigger ramp",
    );
}

#[test]
fn retrigger_during_decay_restarts_the_attack_from_the_decaying_level() {
    let mut source = source(0.01, 0.2, 0.2, 0.1);
    source.gate_on();
    step(&mut source, 481);
    let decaying = step(&mut source, 2_000);
    assert!(decaying > 0.2 && decaying < 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
    source.gate_on();
    assert_eq!(source.stage(), AdsrStage::Attack);
    assert_close(
        step(&mut source, 1),
        f64::from(decaying) + 1.0 / 480.0,
        1e-6,
        "no jump",
    );
}

#[test]
fn zero_frames_leave_the_state_untouched() {
    let mut source = source(0.01, 0.1, 0.5, 0.1);
    source.gate_on();
    step(&mut source, 100);
    let before = source;
    assert_eq!(step(&mut source, 0), before.output());
    assert_eq!(source, before);
}

#[test]
fn beats_are_ignored() {
    let expected = {
        let mut envelope = reference(0.005, 0.1, 0.7, 0.2);
        envelope.gate_on();
        run(&mut envelope, 777)
    };
    for beats in [0.0, 1.0e9, -5.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut source = AdsrSource::new(SAMPLE_RATE);
        source.gate_on();
        assert_eq!(source.advance(Tick::new(777, beats)), expected, "{beats}");
    }
}

#[test]
fn any_partition_of_frames_is_bit_identical_to_the_per_sample_reference() {
    let (attack_frames, release_frames) = (1_200usize, 1_300usize);
    let mut envelope = reference(0.002, 0.01, 0.4, 0.01);
    envelope.gate_on();
    let mut expected: Vec<f32> = (0..attack_frames).map(|_| envelope.next_level()).collect();
    envelope.gate_off();
    expected.extend((0..release_frames).map(|_| envelope.next_level()));
    assert_eq!(expected[attack_frames - 1], 0.4);
    assert_eq!(*expected.last().unwrap(), 0.0);

    let partitions: [&[u32]; 7] = [
        &[1],
        &[7],
        &[32],
        &[64],
        &[3, 5, 11, 64, 1],
        &[0, 500, 0, 123],
        &[2_500],
    ];
    for partition in partitions {
        let mut source = source(0.002, 0.01, 0.4, 0.01);
        let mut position = 0usize;
        let mut index = 0usize;
        for (gate, end) in [
            (true, attack_frames),
            (false, attack_frames + release_frames),
        ] {
            if gate {
                source.gate_on();
            } else {
                source.gate_off();
            }
            while position < end {
                let chunk = partition[index % partition.len()].min((end - position) as u32);
                index += 1;
                let output = step(&mut source, chunk);
                position += chunk as usize;
                if position > 0 {
                    assert_eq!(
                        output,
                        expected[position - 1],
                        "{partition:?} at {position}"
                    );
                }
                assert_eq!(source.output(), output);
            }
        }
    }
}

#[test]
fn setters_clamp_to_the_documented_ranges() {
    let cases: [(Setter, f32, [f32; 4]); 12] = [
        (AdsrSource::set_attack, 100.0, [30.0, 0.1, 0.7, 0.2]),
        (AdsrSource::set_attack, f32::INFINITY, [30.0, 0.1, 0.7, 0.2]),
        (AdsrSource::set_attack, 29.0, [29.0, 0.1, 0.7, 0.2]),
        (AdsrSource::set_decay, 31.0, [0.005, 30.0, 0.7, 0.2]),
        (
            AdsrSource::set_decay,
            f32::INFINITY,
            [0.005, 30.0, 0.7, 0.2],
        ),
        (AdsrSource::set_decay, 12.0, [0.005, 12.0, 0.7, 0.2]),
        (AdsrSource::set_release, 31.0, [0.005, 0.1, 0.7, 30.0]),
        (
            AdsrSource::set_release,
            f32::INFINITY,
            [0.005, 0.1, 0.7, 30.0],
        ),
        (AdsrSource::set_release, 12.0, [0.005, 0.1, 0.7, 12.0]),
        (AdsrSource::set_sustain, 2.0, [0.005, 0.1, 1.0, 0.2]),
        (
            AdsrSource::set_sustain,
            f32::INFINITY,
            [0.005, 0.1, 1.0, 0.2],
        ),
        (AdsrSource::set_sustain, 0.25, [0.005, 0.1, 0.25, 0.2]),
    ];
    for (setter, value, [attack, decay, sustain, release]) in cases {
        let mut source = AdsrSource::new(SAMPLE_RATE);
        setter(&mut source, value);
        matches_reference(&mut source, reference(attack, decay, sustain, release));
    }
}

#[test]
fn negative_values_clamp_to_zero() {
    let setters: [Setter; 4] = [
        AdsrSource::set_attack,
        AdsrSource::set_decay,
        AdsrSource::set_sustain,
        AdsrSource::set_release,
    ];
    for setter in setters {
        for value in [-1.0, -1.0e30, f32::NEG_INFINITY, -0.0] {
            let mut clamped = AdsrSource::new(SAMPLE_RATE);
            setter(&mut clamped, value);
            let mut zero = AdsrSource::new(SAMPLE_RATE);
            setter(&mut zero, 0.0);
            assert_eq!(clamped, zero, "{value}");
        }
    }
}

#[test]
fn zero_sustain_decays_to_silence_and_full_sustain_holds_the_peak() {
    let mut low = source(0.0, 0.01, f32::NEG_INFINITY, 0.1);
    low.gate_on();
    assert_eq!(step(&mut low, 5_000), 0.0);
    assert_eq!(low.stage(), AdsrStage::Sustain);
    assert!(low.is_active());
    let mut high = source(0.0, 0.01, f32::INFINITY, 0.1);
    high.gate_on();
    assert_eq!(step(&mut high, 5_000), 1.0);
    assert_eq!(high.stage(), AdsrStage::Sustain);
}

#[test]
fn nan_is_ignored_by_every_setter() {
    let mut source = source(0.01, 2.0, 0.4, 3.0);
    source.gate_on();
    step(&mut source, 100);
    let before = source;
    source.set_attack(f32::NAN);
    source.set_decay(f32::NAN);
    source.set_sustain(f32::NAN);
    source.set_release(f32::NAN);
    assert_eq!(source, before);
}

#[test]
fn setting_one_value_keeps_the_other_three() {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    source.set_release(1.5);
    source.set_attack(0.02);
    source.set_sustain(0.35);
    source.set_decay(0.4);
    matches_reference(&mut source, reference(0.02, 0.4, 0.35, 1.5));
}

#[test]
fn level_stays_finite_and_unipolar_for_extreme_settings() {
    let times = [0.0, 1.0e-6, 0.01, 30.0, f32::INFINITY, f32::NAN, -3.0];
    let levels = [0.0, 0.5, 1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    for attack in times {
        for decay in times {
            for sustain in levels {
                let mut source = AdsrSource::new(SAMPLE_RATE);
                source.set_attack(attack);
                source.set_decay(decay);
                source.set_sustain(sustain);
                source.set_release(decay);
                for _ in 0..3 {
                    source.gate_on();
                    for frames in [1, 2, 31, 480, 3_000] {
                        let level = step(&mut source, frames);
                        assert!((0.0..=1.0).contains(&level), "{level}");
                        assert_eq!(source.output(), level);
                    }
                    source.gate_off();
                    for frames in [1, 2, 31, 480, 3_000] {
                        let level = step(&mut source, frames);
                        assert!((0.0..=1.0).contains(&level), "{level}");
                    }
                }
            }
        }
    }
}

#[test]
fn reset_returns_to_idle_at_zero_and_keeps_every_setting() {
    let mut source = source(0.003, 0.02, 0.45, 0.04);
    let fresh = source;
    source.gate_on();
    step(&mut source, 700);
    source.gate_off();
    step(&mut source, 300);
    assert!(source.output() > 0.0);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
    assert!(!source.is_active());
    assert_eq!(source, fresh);
    matches_reference(&mut source, reference(0.003, 0.02, 0.45, 0.04));
}

#[test]
fn the_same_inputs_always_give_the_same_outputs() {
    let record = |source: &mut AdsrSource| {
        let mut outputs = Vec::new();
        for round in 0..3 {
            source.gate_on();
            for frames in [1, 9, 100 + round, 4_000] {
                outputs.push(step(source, frames));
            }
            source.gate_off();
            for frames in [1, 9, 100 + round, 12_000] {
                outputs.push(step(source, frames));
            }
        }
        outputs
    };
    let mut first = AdsrSource::new(SAMPLE_RATE);
    let mut second = first;
    let outputs = record(&mut first);
    assert_eq!(outputs, record(&mut second));
    first.reset();
    assert_eq!(outputs, record(&mut first));
}

#[test]
fn advance_of_u32_max_in_idle_returns_zero() {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    assert_eq!(step(&mut source, u32::MAX), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
}

#[test]
fn advance_of_u32_max_in_a_30_second_attack_ends_at_sustain() {
    let mut source = source(100.0, 0.0, 0.7, 0.2);
    source.gate_on();
    assert!(step(&mut source, 1) < 1.0e-5);
    assert_eq!(source.stage(), AdsrStage::Attack);
    assert_eq!(step(&mut source, u32::MAX), 0.7);
    assert_eq!(source.stage(), AdsrStage::Sustain);
}

#[test]
fn advance_of_u32_max_in_decay_ends_at_sustain() {
    let mut source = source(0.0, 1.0, 0.4, 0.2);
    source.gate_on();
    assert_eq!(step(&mut source, 1), 1.0);
    assert_eq!(source.stage(), AdsrStage::Decay);
    assert_eq!(step(&mut source, u32::MAX), 0.4);
    assert_eq!(source.stage(), AdsrStage::Sustain);
}

#[test]
fn advance_of_u32_max_in_sustain_keeps_the_sustain_level() {
    let mut source = source(0.0, 0.0, 0.7, 0.2);
    source.gate_on();
    step(&mut source, 2);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    assert_eq!(step(&mut source, u32::MAX), 0.7);
    source.set_sustain(0.2);
    assert_eq!(step(&mut source, u32::MAX), 0.2);
    assert_eq!(source.stage(), AdsrStage::Sustain);
}

#[test]
fn advance_of_u32_max_in_a_30_second_release_ends_idle_at_zero() {
    let mut source = source(0.0, 0.0, 0.7, 100.0);
    source.gate_on();
    step(&mut source, 2);
    source.gate_off();
    assert_eq!(source.stage(), AdsrStage::Release);
    assert_eq!(step(&mut source, u32::MAX), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
    assert!(!source.is_active());
}

#[test]
fn advance_of_u32_max_in_a_30_second_decay_settles_at_the_sustain_level() {
    let mut envelope = reference(0.0, 30.0, 0.7, 0.2);
    envelope.gate_on();
    let settled = run(&mut envelope, 3_000_000);
    assert_eq!(settled, 0.7);
    assert_eq!(envelope.stage(), AdsrStage::Sustain);
    let mut source = source(0.0, 30.0, 0.7, 0.2);
    source.gate_on();
    assert_eq!(step(&mut source, u32::MAX), settled);
    assert_eq!(source.stage(), AdsrStage::Sustain);
    source.gate_off();
    assert_eq!(step(&mut source, u32::MAX), 0.0);
    assert_eq!(source.stage(), AdsrStage::Idle);
}

#[test]
fn an_attack_longer_than_the_frames_given_keeps_progressing_at_absurd_sample_rates() {
    for rate in [1.0e12, 1.0e38, f32::MAX] {
        let mut source = AdsrSource::new(rate);
        source.set_attack(30.0);
        source.gate_on();
        let frames = 1_000_000u32;
        let output = step(&mut source, frames);
        let expected = f64::from(frames) / (30.0 * f64::from(rate));
        assert_eq!(source.stage(), AdsrStage::Attack, "{rate}");
        assert!(
            ((f64::from(output) - expected) / expected).abs() < 1e-6,
            "{rate}: {output} vs {expected}"
        );
        source.gate_off();
        assert_eq!(step(&mut source, u32::MAX), 0.0, "{rate}");
        assert_eq!(source.stage(), AdsrStage::Idle, "{rate}");
    }
}

#[test]
fn setters_gates_and_advance_do_not_touch_the_heap() {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    let events = common::heap_events(|| {
        for value in [
            0.0,
            0.01,
            1.0,
            100.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            source.set_attack(value);
            source.set_decay(value);
            source.set_sustain(value);
            source.set_release(value);
        }
        source.set_attack(0.01);
        source.set_decay(0.05);
        source.set_sustain(0.5);
        source.set_release(0.05);
        for _ in 0..4 {
            source.gate_on();
            for _ in 0..2_000 {
                source.advance(Tick::free(32));
            }
            source.gate_off();
            source.advance(Tick::new(u32::MAX, 3.5));
            source.advance(Tick::free(0));
            assert!(source.is_active() || source.output() == 0.0);
            source.stage();
            source.polarity();
        }
        source.gate_on();
        source.advance(Tick::free(u32::MAX));
        source.reset();
    });
    assert_eq!(events, 0);
}

#[test]
fn getters_report_the_clamped_settings_and_ignore_nan() {
    let mut source = AdsrSource::new(SAMPLE_RATE);
    let settings = |source: &AdsrSource| {
        (
            source.attack(),
            source.decay(),
            source.sustain(),
            source.release(),
        )
    };
    assert_eq!(settings(&source), (0.005, 0.1, 0.7, 0.2));
    source.set_attack(99.0);
    source.set_decay(-1.0);
    source.set_sustain(3.0);
    source.set_release(f32::INFINITY);
    assert_eq!(settings(&source), (30.0, 0.0, 1.0, 30.0));
    source.set_attack(f32::NAN);
    source.set_decay(f32::NAN);
    source.set_sustain(f32::NAN);
    source.set_release(f32::NAN);
    assert_eq!(settings(&source), (30.0, 0.0, 1.0, 30.0));
    source.set_attack(0.25);
    source.set_decay(0.5);
    source.set_sustain(0.125);
    source.set_release(2.0);
    assert_eq!(settings(&source), (0.25, 0.5, 0.125, 2.0));
}
