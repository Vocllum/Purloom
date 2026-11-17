mod compile_common;
mod instrument_common;

use std::f64::consts::TAU;

use compile_common::{samples, SplitMix, Studio};
use instrument_common::{
    add_notes, bits, compiled, frame_of, hand_synth, note_clip, render_sizes, Gate, ADSR,
};
use purloom_core::TrackId;

const TEMPO: [(i64, u32); 1] = [(0, 120_000)];
const RATES: [u32; 3] = [44_100, 48_000, 96_000];
const SECONDS: usize = 3;
const CLIP_START: i64 = 480;
const GATES: [Gate; 3] = [(0, 960, 60, 100), (960, 960, 64, 90), (1445, 1920, 67, 80)];

fn studio(voices: f32, sum: bool) -> (Studio, TrackId) {
    let mut studio = Studio::new();
    let track = studio.track();
    hand_synth(&mut studio, track, voices, 0.0, sum);
    let clip = note_clip(&mut studio, track, CLIP_START, 5_760);
    add_notes(&mut studio, clip, &GATES);
    (studio, track)
}

fn voices(rate: u32) -> Vec<(i64, i64, u8)> {
    GATES
        .iter()
        .map(|&(start, length, key, _)| {
            let on = frame_of(CLIP_START + start, rate, &TEMPO);
            let off = frame_of(CLIP_START + start + length, rate, &TEMPO);
            (on, off, key)
        })
        .collect()
}

enum Stage {
    Attack,
    Decay,
    Sustain,
    Release,
    Idle,
}

fn model(rate: u32, voices: &[(i64, i64, u8)], frames: usize) -> Vec<f64> {
    let [attack, decay, sustain, release] = ADSR.map(f64::from);
    let hz = f64::from(rate);
    let rise = 1.0 / (attack * hz);
    let decay_coefficient = 0.001_f64.powf(1.0 / (decay * hz));
    let release_coefficient = 0.001_f64.powf(1.0 / (release * hz));
    let mut total = vec![0.0; frames];
    for &(on, off, key) in voices {
        let step = 440.0 * ((f64::from(key) - 69.0) / 12.0).exp2() / hz;
        let (mut stage, mut level, mut position, mut excess) = (Stage::Attack, 0.0, 0.0, 0.0);
        for n in on..frames as i64 {
            if n >= off && !matches!(stage, Stage::Release | Stage::Idle) {
                stage = Stage::Release;
            }
            match stage {
                Stage::Attack => {
                    position += rise;
                    if position >= 1.0 {
                        (level, excess, stage) = (1.0, 1.0 - sustain, Stage::Decay);
                    } else {
                        level = position;
                    }
                }
                Stage::Decay => {
                    excess *= decay_coefficient;
                    level = sustain + excess;
                    if excess.abs() <= 0.001 * (1.0 - sustain) + 1e-5 {
                        (level, excess, stage) = (sustain, 0.0, Stage::Sustain);
                    }
                }
                Stage::Sustain => level = sustain,
                Stage::Release => {
                    level *= release_coefficient;
                    if level <= 1e-5 {
                        (level, stage) = (0.0, Stage::Idle);
                    }
                }
                Stage::Idle => break,
            }
            total[n as usize] += (TAU * step * (n - on) as f64).sin() * level;
        }
    }
    total
}

fn left_right(interleaved: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let pick = |offset: usize| {
        interleaved
            .iter()
            .skip(offset)
            .step_by(2)
            .copied()
            .collect()
    };
    (pick(0), pick(1))
}

fn render(studio: &Studio, rate: u32, block: usize) -> Vec<f32> {
    let frames = (rate as usize * SECONDS) as u64;
    samples(compiled(studio, rate), rate, 0, frames, block)
}

#[test]
fn the_chord_matches_an_f64_model_within_the_oracle_tolerance() {
    let (studio, _) = studio(4.0, true);
    for rate in RATES {
        let (left, right) = left_right(&render(&studio, rate, 512));
        assert_eq!(bits(&left), bits(&right));
        let expected = model(rate, &voices(rate), left.len());
        let (worst, peak) = peak_error(&left, &expected);
        assert!(peak > 0.9, "rate {rate}: peak {peak}");
        assert!(worst <= 1e-4 * peak, "rate {rate}: worst {worst}");
        let first = voices(rate)[0].0 as usize;
        assert!(left[..first].iter().all(|sample| sample.to_bits() == 0));
        assert!(left[first..first + 400].iter().any(|sample| *sample != 0.0));
    }
}

#[test]
fn the_output_does_not_depend_on_how_the_host_cuts_the_blocks() {
    let (studio, _) = studio(4.0, true);
    let mut random = SplitMix(0x6d36_6201);
    for rate in RATES {
        let frames = rate as usize * SECONDS;
        let reference = bits(&render(&studio, rate, 512));
        for block in [7, 32, 64] {
            assert_eq!(
                bits(&render(&studio, rate, block)),
                reference,
                "{rate} {block}"
            );
        }
        let mut sizes = Vec::new();
        while sizes.iter().sum::<usize>() < frames {
            let size = random.between(1, 700) as usize;
            sizes.push(size.min(frames - sizes.iter().sum::<usize>()));
        }
        let cut = render_sizes(compiled(&studio, rate).plan, rate, 0, &sizes);
        assert_eq!(bits(&cut), reference, "{rate} random");
    }
}

#[test]
fn single_frame_blocks_give_the_bits_of_big_blocks_at_every_rate() {
    let mut studio = Studio::new();
    let track = studio.track();
    hand_synth(&mut studio, track, 2.0, 0.0, true);
    let clip = note_clip(&mut studio, track, 0, 960);
    add_notes(&mut studio, clip, &[(0, 20, 60, 100), (10, 20, 64, 90)]);
    for rate in RATES {
        let frames = u64::from(rate) / 4;
        let one = samples(compiled(&studio, rate), rate, 0, frames, 1);
        let many = samples(compiled(&studio, rate), rate, 0, frames, 512);
        assert!(one.iter().any(|sample| *sample != 0.0));
        assert_eq!(bits(&one), bits(&many), "{rate}");
    }
}

#[test]
fn the_voice_sum_module_and_the_root_sum_give_the_same_samples() {
    let rate = 48_000;
    let (summed, _) = studio(4.0, true);
    let (direct, _) = studio(4.0, false);
    assert_eq!(
        bits(&render(&summed, rate, 512)),
        bits(&render(&direct, rate, 512))
    );
}

#[test]
fn seeking_then_playing_equals_a_fresh_plan_started_there() {
    let rate = 48_000;
    let (studio, _) = studio(4.0, true);
    let frames = 30_000;
    for tick in [CLIP_START + 1_200, CLIP_START + 1_445] {
        let from = frame_of(tick, rate, &TEMPO);
        let fresh = render_sizes(compiled(&studio, rate).plan, rate, from, &[frames]);
        let (mut engine, mut processor) = purloom_engine::Engine::new(
            purloom_engine::EngineConfig::new(rate),
            compiled(&studio, rate).plan,
        )
        .unwrap();
        engine.play().unwrap();
        let mut ignored = vec![0.0; rate as usize * 2 * SECONDS];
        processor.process(&mut ignored);
        engine.seek(from).unwrap();
        let mut again = vec![0.0; frames * 2];
        processor.process(&mut again);
        assert_eq!(bits(&again), bits(&fresh), "seek to {from}");
        let gap = (frame_of(CLIP_START + 1_445, rate, &TEMPO) - from) as usize;
        assert!(fresh[..gap * 2].iter().all(|sample| sample.to_bits() == 0));
        assert!(fresh[(gap + 50) * 2..].iter().any(|sample| *sample != 0.0));
    }
}

#[test]
fn notes_on_a_track_without_an_instrument_stay_silent_and_end_nothing() {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 1_920);
    add_notes(&mut studio, clip, &[(0, 960, 60, 100)]);
    let built = compiled(&studio, 48_000);
    assert_eq!(built.content_end, 0);
    assert!(built.plan.buses()[0].events.events.is_empty());
    let heard = samples(built, 48_000, 0, 48_000, 512);
    assert!(heard.iter().all(|sample| sample.to_bits() == 0));
}

#[test]
fn the_export_and_the_host_driven_pump_render_the_same_bits() {
    use std::sync::Arc;

    use compile_common::BUDGET;
    use purloom_audio_io::OutputFormat;
    use purloom_engine::{
        export_project, host_pair, DeviceFormat, EngineConfig, ExportSettings, ManualClock,
        PumpConfig, Tail,
    };

    let rate = 48_000;
    let (mut studio, track) = studio(4.0, true);
    studio.mix(track, 0.45, 0.0, false, false);
    let built = compiled(&studio, rate);
    let end = voices(rate).iter().map(|voice| voice.1).max().unwrap();
    assert_eq!(built.content_end, end);
    let tail = 20_000;
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        tail: Tail::Frames(tail),
        ..ExportSettings::default()
    };
    let mut bytes = Vec::new();
    let registry = instrument_common::registry();
    let mut store = studio.store(BUDGET);
    export_project(
        &studio.project,
        &mut store,
        &registry,
        rate,
        &settings,
        &mut bytes,
    )
    .unwrap();
    let exported = instrument_common::decode_float(&bytes);
    assert_eq!(exported.len() as i64, (end + tail as i64) * 2);

    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(rate),
        config,
        built.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    control.play().unwrap();
    let mut heard = Vec::new();
    while heard.len() < exported.len() {
        let mut callback = vec![0.0_f32; 480 * 2];
        pump.render(&mut callback);
        heard.extend_from_slice(&callback);
    }
    heard.truncate(exported.len());
    assert_eq!(bits(&heard), bits(&exported));
}

#[test]
fn a_lane_on_a_voice_parameter_reaches_every_voice() {
    use instrument_common::{add_lane, lane_point, param};

    let rate = 48_000;
    let (mut studio, _) = studio(4.0, true);
    let hand = studio.project.tracks()[0].devices[0].id;
    let osc = studio
        .project
        .device(hand)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .nodes[1]
        .id;
    let octave = instrument_common::unit("purloom.osc", "tune", 12.0);
    add_lane(
        &mut studio,
        param(osc, "tune"),
        vec![lane_point(0, octave, false)],
    );
    let (left, _) = left_right(&render(&studio, rate, 512));
    let raised: Vec<(i64, i64, u8)> = voices(rate)
        .into_iter()
        .map(|(on, off, key)| (on, off, key + 12))
        .collect();
    let expected = model(rate, &raised, left.len());
    let (worst, _) = peak_error(&left, &expected);
    assert!(worst <= 2e-3, "worst {worst}");
}

fn peak_error(heard: &[f32], expected: &[f64]) -> (f64, f64) {
    let peak = expected
        .iter()
        .fold(0.0_f64, |peak, value| peak.max(value.abs()));
    let worst = heard
        .iter()
        .zip(expected)
        .map(|(&sample, &wanted)| (f64::from(sample) - wanted).abs())
        .fold(0.0_f64, f64::max);
    (worst, peak)
}

fn at_period_starts(voices: Vec<(i64, i64, u8)>) -> Vec<(i64, i64, u8)> {
    let applied = |frame: i64| {
        if frame % 32 == 0 {
            frame + 32
        } else {
            frame / 32 * 32 + 64
        }
    };
    voices
        .into_iter()
        .map(|(on, off, key)| (applied(on), applied(off), key))
        .collect()
}

fn filtered_studio(low: f32, high: f32) -> (Studio, instrument_common::Filtered) {
    let mut studio = Studio::new();
    let track = studio.track();
    let filtered = instrument_common::filtered_synth(&mut studio, track, low, high);
    let clip = note_clip(&mut studio, track, CLIP_START, 5_760);
    add_notes(&mut studio, clip, &GATES);
    (studio, filtered)
}

#[test]
fn a_key_range_in_front_of_the_instrument_keeps_only_the_keys_inside() {
    let rate = 48_000;
    let (studio, _) = filtered_studio(62.0, 66.0);
    let (left, _) = left_right(&render(&studio, rate, 512));
    let kept = voices(rate)
        .into_iter()
        .filter(|voice| voice.2 == 64)
        .collect();
    let kept = at_period_starts(kept);
    let expected = model(rate, &kept, left.len());
    let (worst, peak) = peak_error(&left, &expected);
    assert!(peak > 0.9 && worst <= 1e-4 * peak, "{worst} {peak}");
    assert!(left[..kept[0].0 as usize]
        .iter()
        .all(|sample| sample.to_bits() == 0));
}

#[test]
fn a_note_that_passed_the_filter_still_ends_after_the_range_moved_away() {
    use instrument_common::{add_lane, lane_point, param, unit};

    let rate = 48_000;
    let (mut studio, filtered) = filtered_studio(0.0, 127.0);
    let away = unit("purloom.keyfilter", "low", 100.0);
    let moved = vec![
        lane_point(0, 0.0, true),
        lane_point(CLIP_START + 500, away, false),
    ];
    add_lane(&mut studio, param(filtered.filter, "low"), moved);
    let (left, _) = left_right(&render(&studio, rate, 512));
    let kept = voices(rate)
        .into_iter()
        .filter(|voice| voice.2 == 60)
        .collect();
    let kept = at_period_starts(kept);
    let expected = model(rate, &kept, left.len());
    let (worst, peak) = peak_error(&left, &expected);
    assert!(peak > 0.9 && worst <= 1e-4 * peak, "{worst} {peak}");
    assert!(left[rate as usize * 2..]
        .iter()
        .all(|sample| sample.to_bits() == 0));
}

#[test]
fn a_loop_replays_the_notes_bit_for_bit_once_the_tails_have_ended() {
    let rate = 48_000;
    let (studio, _) = studio(4.0, true);
    let length = rate as usize * SECONDS;
    let (mut engine, mut processor) = purloom_engine::Engine::new(
        purloom_engine::EngineConfig::new(rate),
        compiled(&studio, rate).plan,
    )
    .unwrap();
    engine.set_loop(Some(0..length as i64)).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; length * 2 * 3];
    processor.process(&mut out);
    let (first, rest) = out.split_at(length * 2);
    let (second, third) = rest.split_at(length * 2);
    assert!(first.iter().any(|sample| *sample != 0.0));
    assert_eq!(bits(first), bits(second));
    assert_eq!(bits(first), bits(third));
}

#[test]
fn clip_velocity_is_the_stored_value_over_127() {
    let mut studio = Studio::new();
    let track = studio.track();
    instrument_common::velocity_synth(&mut studio, track);
    let clip = note_clip(&mut studio, track, 0, 5_760);
    let gates: [Gate; 3] = [(0, 240, 69, 100), (480, 240, 57, 127), (960, 240, 81, 1)];
    add_notes(&mut studio, clip, &gates);
    let rate = 48_000;
    let (left, _) = left_right(&render(&studio, rate, 512));
    for &(start, length, key, velocity) in &gates {
        let on = frame_of(start, rate, &TEMPO);
        let off = frame_of(start + length, rate, &TEMPO);
        for n in on + 100..off - 100 {
            let gain = f64::from(velocity) / 127.0;
            let wanted = instrument_common::tone(key, gain, n - on, rate);
            assert!(
                (f64::from(left[n as usize]) - wanted).abs() <= 1e-3,
                "{key} {n}"
            );
        }
    }
}

#[test]
fn a_muted_track_does_not_hold_the_content_end_open() {
    let (mut studio, track) = studio(4.0, true);
    let end = voices(48_000).iter().map(|voice| voice.1).max().unwrap();
    assert_eq!(compiled(&studio, 48_000).content_end, end);
    studio.mix(track, 1.0, 0.0, true, false);
    assert_eq!(compiled(&studio, 48_000).content_end, 0);
}

#[test]
fn a_plan_swap_between_two_notes_plays_the_second_one_from_the_new_table() {
    let build = || {
        let mut studio = Studio::new();
        let track = studio.track();
        hand_synth(&mut studio, track, 4.0, 0.0, true);
        let clip = note_clip(&mut studio, track, 0, 7_680);
        add_notes(
            &mut studio,
            clip,
            &[(0, 480, 60, 100), (3_840, 480, 64, 90)],
        );
        compiled(&studio, 48_000).plan
    };
    let config = purloom_engine::EngineConfig::new(48_000);
    let (mut engine, mut processor) = purloom_engine::Engine::new(config, build()).unwrap();
    engine.play().unwrap();
    let mut swapped = vec![0.0; 2 * 48_000];
    processor.process(&mut swapped);
    engine.swap_plan(build()).unwrap();
    let mut rest = vec![0.0; 2 * 144_000];
    processor.process(&mut rest);
    swapped.extend_from_slice(&rest);
    let (mut engine, mut processor) = purloom_engine::Engine::new(config, build()).unwrap();
    engine.play().unwrap();
    let mut steady = vec![0.0; 2 * 192_000];
    processor.process(&mut steady);
    assert!(steady[2 * 96_000..2 * 100_000]
        .iter()
        .any(|sample| *sample != 0.0));
    assert_eq!(bits(&swapped), bits(&steady));
}
