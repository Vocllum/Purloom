mod common;
mod host_common;
mod midi_common;

use host_common::plan_one;
use midi_common::*;
use purloom_engine::{
    Engine, EngineConfig, EngineError, Instrument, LiveConfig, LiveEvent, RenderPlan,
};

const FRAMES: usize = 9_000;

fn bits_of(samples: &[f32]) -> Vec<u32> {
    common::bits(samples)
}

fn assert_bits(label: &str, expected: &[f32], actual: &[f32]) {
    common::assert_same_bits(label, expected, actual);
}

#[test]
fn the_default_live_voice_is_a_pluck_at_half_gain_in_the_middle() {
    let config = EngineConfig::new(common::RATE);
    assert_eq!(
        config.live,
        LiveConfig {
            instrument: Instrument::Pluck,
            gain: 0.5,
            pan: 0.0
        }
    );
    assert_eq!(config.live, LiveConfig::default());
    let live = live_render(config, FRAMES, &[(37, on(0, 60, 100)), (3_000, off(0, 60))]);
    let plan = plan_render(
        config,
        vec![track(
            Instrument::Pluck,
            0.5,
            0.0,
            vec![note(37, 2_963, 60, velocity_of(100))],
        )],
        FRAMES,
    );
    assert!(peak(&live) > 0.05);
    assert_bits("default live voice", &plan, &live);
}

#[test]
fn a_live_note_sounds_exactly_like_a_plan_note_with_the_same_settings() {
    let settings = [(0.5_f32, 0.0_f32), (0.8, -0.5), (1.25, 1.0), (0.3, 0.25)];
    for instrument in [Instrument::Pluck, Instrument::Bell, Instrument::Pad] {
        for (gain, pan) in settings {
            for (pitch, velocity) in [(36_u8, 127_u8), (60, 100), (96, 64), (72, 1)] {
                let config = EngineConfig {
                    voices: 4,
                    live: LiveConfig {
                        instrument,
                        gain,
                        pan,
                    },
                    ..EngineConfig::new(common::RATE)
                };
                let live = live_render(
                    config,
                    FRAMES,
                    &[(37, on(5, pitch, velocity)), (3_000, off(5, pitch))],
                );
                let plan = plan_render(
                    config,
                    vec![track(
                        instrument,
                        gain,
                        pan,
                        vec![note(37, 2_963, pitch, velocity_of(velocity))],
                    )],
                    FRAMES,
                );
                assert_bits(
                    &format!(
                        "{instrument:?} gain {gain} pan {pan} pitch {pitch} velocity {velocity}"
                    ),
                    &plan,
                    &live,
                );
            }
        }
    }
}

#[test]
fn velocity_is_the_midi_value_over_127_so_127_is_full_and_one_is_the_quietest() {
    let config = pad_config(4);
    let loudest = live_render(config, 3_000, &[(0, on(0, 60, 127))]);
    let half = live_render(config, 3_000, &[(0, on(0, 60, 64))]);
    let quietest = live_render(config, 3_000, &[(0, on(0, 60, 1))]);
    let full_scale_plan = pad_note(config, 0, 100_000, 60, 127, 3_000);
    assert_bits("velocity 127", &full_scale_plan, &loudest);
    assert!(peak(&loudest) > peak(&half) && peak(&half) > peak(&quietest) && peak(&quietest) > 0.0);
    let ratio = f64::from(peak(&half)) / f64::from(peak(&loudest));
    assert!(
        (ratio - 64.0 / 127.0).abs() < 1e-3,
        "velocity 64 against 127 gave {ratio}"
    );
}

#[test]
fn without_the_pedal_a_note_off_releases_at_once() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[(100, on(0, 60, 100)), (3_000, off(0, 60))],
    );
    assert_bits(
        "released at 3000",
        &pad_note(config, 100, 2_900, 60, 100, FRAMES),
        &live,
    );
}

#[test]
fn with_the_pedal_down_a_note_off_only_marks_the_note_and_the_pedal_coming_up_releases_it() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (3_000, off(0, 60)),
            (5_000, pedal(0, false)),
        ],
    );
    assert_bits(
        "released at 5000",
        &pad_note(config, 100, 4_900, 60, 100, FRAMES),
        &live,
    );
}

#[test]
fn a_second_pedal_down_does_not_release_a_sustained_note() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (3_000, off(0, 60)),
            (4_000, pedal(0, true)),
            (5_000, pedal(0, false)),
        ],
    );
    assert_bits(
        "still sustained at 4000",
        &pad_note(config, 100, 4_900, 60, 100, FRAMES),
        &live,
    );
}

#[test]
fn the_pedal_belongs_to_its_channel() {
    let config = pad_config(4);
    let other_channel_down = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(1, true)),
            (100, on(0, 60, 100)),
            (3_000, off(0, 60)),
        ],
    );
    assert_bits(
        "another channel's pedal does not sustain",
        &pad_note(config, 100, 2_900, 60, 100, FRAMES),
        &other_channel_down,
    );
    let other_channel_up = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (3_000, off(0, 60)),
            (4_000, pedal(1, false)),
            (5_000, pedal(0, false)),
        ],
    );
    assert_bits(
        "another channel's pedal does not release",
        &pad_note(config, 100, 4_900, 60, 100, FRAMES),
        &other_channel_up,
    );
}

#[test]
fn the_pedal_coming_up_leaves_a_held_key_alone() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (2_000, pedal(0, false)),
            (3_000, off(0, 60)),
        ],
    );
    assert_bits(
        "released by its own note off",
        &pad_note(config, 100, 2_900, 60, 100, FRAMES),
        &live,
    );
}

#[test]
fn a_note_pressed_again_while_sustained_releases_the_sustained_voice() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (3_000, off(0, 60)),
            (4_000, on(0, 60, 100)),
            (5_000, pedal(0, false)),
        ],
    );
    let first = pad_note(config, 100, 3_900, 60, 100, FRAMES);
    let second = pad_note(config, 4_000, held_to_the_end(FRAMES), 60, 100, FRAMES);
    assert_bits(
        "retrigger under the pedal",
        &sum_in_order(&[&first, &second]),
        &live,
    );
}

#[test]
fn a_retrigger_of_the_same_key_releases_the_old_voice_first() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (100, on(0, 60, 100)),
            (2_000, on(0, 60, 100)),
            (4_000, off(0, 60)),
        ],
    );
    let first = pad_note(config, 100, 1_900, 60, 100, FRAMES);
    let second = pad_note(config, 2_000, 2_000, 60, 100, FRAMES);
    assert_bits("retrigger", &sum_in_order(&[&first, &second]), &live);
}

#[test]
fn a_note_off_finds_its_voice_by_channel_and_pitch() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (100, on(0, 60, 100)),
            (100, on(1, 60, 60)),
            (3_000, off(1, 60)),
        ],
    );
    let held = pad_note(config, 100, held_to_the_end(FRAMES), 60, 100, FRAMES);
    let released = pad_note(config, 100, 2_900, 60, 60, FRAMES);
    assert_bits(
        "only channel 1 released",
        &sum_in_order(&[&held, &released]),
        &live,
    );

    let untouched = live_render(
        config,
        FRAMES,
        &[
            (100, on(0, 60, 100)),
            (3_000, off(1, 60)),
            (3_500, off(0, 61)),
            (4_000, off(15, 60)),
        ],
    );
    assert_bits("no voice has those keys", &held, &untouched);
}

#[test]
fn all_notes_off_releases_one_channel_even_under_the_pedal_and_lifts_its_pedal() {
    let config = pad_config(8);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (150, on(0, 64, 90)),
            (200, on(1, 62, 80)),
            (1_000, off(0, 64)),
            (3_000, notes_off(0)),
            (3_500, on(0, 67, 70)),
            (4_500, off(0, 67)),
        ],
    );
    let parts = [
        pad_note(config, 100, 2_900, 60, 100, FRAMES),
        pad_note(config, 150, 2_850, 64, 90, FRAMES),
        pad_note(config, 200, held_to_the_end(FRAMES), 62, 80, FRAMES),
        pad_note(config, 3_500, 1_000, 67, 70, FRAMES),
    ];
    let refs: Vec<&[f32]> = parts.iter().map(Vec::as_slice).collect();
    assert_bits("all notes off on channel 0", &sum_in_order(&refs), &live);
}

#[test]
fn all_sound_off_silences_the_live_voices_at_once_and_leaves_the_arrangement_alone() {
    let config = pad_config(8);
    let arrangement = vec![track(
        Instrument::Pad,
        0.5,
        0.0,
        vec![note(0, held_to_the_end(FRAMES), 72, 0.6)],
    )];
    let plan = RenderPlan::new(arrangement.clone()).unwrap();
    let (mut engine, mut processor) = Engine::new(config, plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; FRAMES * 2];
    processor.process_with(
        &mut out,
        &[
            (100, on(0, 60, 100)),
            (200, on(1, 64, 90)),
            (3_000, LiveEvent::AllSoundOff),
        ],
    );
    assert_eq!(processor.active_voices(), 1);
    let background = plan_render(config, arrangement, FRAMES);
    let first = zeroed_from(
        &pad_note(config, 100, held_to_the_end(FRAMES), 60, 100, FRAMES),
        3_000,
    );
    let second = zeroed_from(
        &pad_note(config, 200, held_to_the_end(FRAMES), 64, 90, FRAMES),
        3_000,
    );
    assert_bits(
        "silenced at 3000",
        &sum_in_order(&[&background, &first, &second]),
        &out,
    );
    assert_bits(
        "the arrangement alone from 3000",
        &background[3_000 * 2..],
        &out[3_000 * 2..],
    );
}

#[test]
fn all_sound_off_also_lifts_every_pedal() {
    let config = pad_config(4);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (0, pedal(9, true)),
            (500, LiveEvent::AllSoundOff),
            (1_000, on(0, 60, 100)),
            (3_000, off(0, 60)),
            (3_100, on(9, 62, 100)),
            (3_500, off(9, 62)),
        ],
    );
    let first = pad_note(config, 1_000, 2_000, 60, 100, FRAMES);
    let second = pad_note(config, 3_100, 400, 62, 100, FRAMES);
    assert_bits("pedals lifted", &sum_in_order(&[&first, &second]), &live);
}

#[test]
fn a_full_pool_gives_up_the_oldest_released_voice_and_keeps_held_and_newer_ones() {
    let config = pad_config(3);
    let live = live_render(
        config,
        FRAMES,
        &[
            (100, on(0, 60, 100)),
            (200, on(0, 62, 100)),
            (300, on(0, 64, 100)),
            (1_000, off(0, 62)),
            (2_000, off(0, 64)),
            (3_000, on(0, 65, 100)),
        ],
    );
    let held = pad_note(config, 100, held_to_the_end(FRAMES), 60, 100, FRAMES);
    let stolen = zeroed_from(&pad_note(config, 200, 800, 62, 100, FRAMES), 3_000);
    let successor = pad_note(config, 3_000, held_to_the_end(FRAMES), 65, 100, FRAMES);
    let slot = sum_in_order(&[&stolen, &successor]);
    let newer_released = pad_note(config, 300, 1_700, 64, 100, FRAMES);
    assert_bits(
        "the first released voice is the one given up",
        &sum_in_order(&[&held, &slot, &newer_released]),
        &live,
    );
}

#[test]
fn a_full_pool_of_held_voices_gives_up_the_oldest_one() {
    let config = pad_config(3);
    let live = live_render(
        config,
        FRAMES,
        &[
            (100, on(0, 60, 100)),
            (200, on(0, 62, 100)),
            (300, on(0, 64, 100)),
            (3_000, on(0, 65, 100)),
        ],
    );
    let stolen = zeroed_from(
        &pad_note(config, 100, held_to_the_end(FRAMES), 60, 100, FRAMES),
        3_000,
    );
    let successor = pad_note(config, 3_000, held_to_the_end(FRAMES), 65, 100, FRAMES);
    let slot = sum_in_order(&[&stolen, &successor]);
    let second = pad_note(config, 200, held_to_the_end(FRAMES), 62, 100, FRAMES);
    let third = pad_note(config, 300, held_to_the_end(FRAMES), 64, 100, FRAMES);
    assert_bits(
        "the oldest held voice is given up",
        &sum_in_order(&[&slot, &second, &third]),
        &live,
    );
}

#[test]
fn live_voices_and_plan_voices_share_one_pool_and_one_counter() {
    let config = pad_config(2);
    let arrangement = vec![track(
        Instrument::Pad,
        0.5,
        0.0,
        vec![note(500, held_to_the_end(FRAMES), 72, 0.6)],
    )];
    let (mut engine, mut processor) =
        Engine::new(config, RenderPlan::new(arrangement.clone()).unwrap()).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; FRAMES * 2];
    processor.process_with(&mut out, &[(100, on(0, 60, 100)), (1_000, on(0, 62, 100))]);
    assert_eq!(processor.notes_started(), 3);
    assert_eq!(processor.active_voices(), 2);
    let stolen = zeroed_from(
        &pad_note(config, 100, held_to_the_end(FRAMES), 60, 100, FRAMES),
        1_000,
    );
    let successor = pad_note(config, 1_000, held_to_the_end(FRAMES), 62, 100, FRAMES);
    let slot = sum_in_order(&[&stolen, &successor]);
    let background = plan_render(config, arrangement, FRAMES);
    assert_bits(
        "the oldest voice, live or plan, is given up first",
        &sum_in_order(&[&slot, &background]),
        &out,
    );
}

#[test]
fn a_plan_note_that_takes_over_a_live_voice_is_not_released_by_the_old_key() {
    let config = pad_config(1);
    let arrangement = vec![track(
        Instrument::Pad,
        0.5,
        0.0,
        vec![note(2_000, 3_000, 72, 0.6)],
    )];
    let (mut engine, mut processor) =
        Engine::new(config, RenderPlan::new(arrangement.clone()).unwrap()).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; FRAMES * 2];
    processor.process_with(
        &mut out,
        &[
            (100, on(0, 60, 100)),
            (1_000, off(0, 60)),
            (3_000, off(0, 60)),
        ],
    );
    assert_eq!(processor.notes_started(), 2);
    let live_voice = zeroed_from(&pad_note(config, 100, 900, 60, 100, FRAMES), 2_000);
    let plan_voice = plan_render(config, arrangement, FRAMES);
    assert_bits(
        "the plan note ends at its own length",
        &sum_in_order(&[&live_voice, &plan_voice]),
        &out,
    );
}

#[test]
fn live_notes_play_with_the_transport_stopped_and_stop_and_seek_release_them() {
    let config = pad_config(4);
    let (mut engine, mut processor) = live_processor(config);
    let mut first = vec![0.0; 4_000 * 2];
    processor.process_with(&mut first, &[(100, on(0, 60, 100))]);
    assert!(!processor.is_playing());
    assert!(peak(&first) > 0.01);

    engine.stop().unwrap();
    let mut second = vec![0.0; 5_000 * 2];
    processor.process(&mut second);
    let mut whole = first.clone();
    whole.extend(&second);
    assert_bits(
        "released at the start of the block with the stop",
        &pad_note(config, 100, 3_900, 60, 100, 9_000),
        &whole,
    );

    let (mut engine, mut processor) = live_processor(config);
    let mut first = vec![0.0; 4_000 * 2];
    processor.process_with(&mut first, &[(100, on(0, 60, 100))]);
    engine.seek(10).unwrap();
    let mut second = vec![0.0; 5_000 * 2];
    processor.process(&mut second);
    let mut whole = first;
    whole.extend(&second);
    assert_bits(
        "a seek releases too",
        &pad_note(config, 100, 3_900, 60, 100, 9_000),
        &whole,
    );
}

#[test]
fn a_plan_swap_does_not_touch_live_voices() {
    let config = pad_config(4);
    let (mut engine, mut processor) = live_processor(config);
    let mut with_swap = vec![0.0; 6_000 * 2];
    processor.process_with(&mut with_swap[..4_000], &[(100, on(0, 60, 100))]);
    engine.swap_plan(RenderPlan::empty()).unwrap();
    processor.process(&mut with_swap[4_000..]);
    let without = live_render(config, 6_000, &[(100, on(0, 60, 100))]);
    assert_bits("swap", &without, &with_swap);
    assert_eq!(engine.collect_retired(), 1);
}

#[test]
fn events_outside_the_midi_ranges_do_nothing() {
    let config = pad_config(4);
    let (_engine, mut processor) = live_processor(config);
    let mut out = vec![0.0; 2_000 * 2];
    processor.process_with(
        &mut out,
        &[
            (0, on(16, 60, 100)),
            (0, on(255, 60, 100)),
            (0, on(0, 128, 100)),
            (0, on(0, 255, 100)),
            (0, off(16, 60)),
            (0, pedal(16, true)),
            (0, notes_off(16)),
            (0, notes_off(200)),
        ],
    );
    assert!(is_silent(&out));
    assert_eq!(processor.notes_started(), 0);
    assert_eq!(processor.active_voices(), 0);
    processor.process_with(&mut out, &[(0, on(0, 127, 255)), (0, on(15, 0, 127))]);
    assert_eq!(processor.notes_started(), 2);
    assert!(peak(&out) > 0.0);
    assert_bits(
        "velocity beyond 127 counts as 127",
        &live_render(config, 2_000, &[(0, on(0, 127, 127)), (0, on(15, 0, 127))]),
        &out,
    );
}

#[test]
fn offsets_at_or_past_the_end_apply_after_the_last_frame() {
    let config = pad_config(4);
    for offset in [100, 101, 5_000, usize::MAX] {
        let (_engine, mut processor) = live_processor(config);
        let mut first = vec![0.0; 100 * 2];
        processor.process_with(&mut first, &[(offset, on(0, 60, 100))]);
        assert!(is_silent(&first), "offset {offset}");
        assert_eq!(processor.active_voices(), 1, "offset {offset}");
        let mut second = vec![0.0; 100 * 2];
        processor.process(&mut second);
        assert_bits(
            &format!("offset {offset}"),
            &live_render(config, 100, &[(0, on(0, 60, 100))]),
            &second,
        );
    }
    let (_engine, mut processor) = live_processor(config);
    processor.process_with(&mut [], &[(0, on(0, 60, 100)), (7, off(0, 60))]);
    assert_eq!(processor.notes_started(), 1);
    assert_eq!(processor.active_voices(), 1);
}

#[test]
fn an_offset_smaller_than_its_predecessor_waits_for_the_predecessor() {
    let config = pad_config(4);
    let together = live_render(config, 400, &[(50, on(0, 60, 100)), (50, on(0, 64, 100))]);
    let listed = live_render(config, 400, &[(50, on(0, 60, 100)), (10, on(0, 64, 100))]);
    assert_bits("list order wins", &together, &listed);
}

#[test]
fn an_event_on_every_frame_of_a_block_lands_on_that_frame() {
    let config = pad_config(40);
    let events: Vec<(usize, LiveEvent)> = (0..30)
        .map(|frame| (frame, on(0, 40 + frame as u8, 100)))
        .collect();
    let live = live_render(config, 30, &events);
    let voices: Vec<Vec<f32>> = (0..30)
        .map(|frame| {
            pad_note(
                config,
                frame as i64,
                held_to_the_end(30),
                40 + frame as u8,
                100,
                30,
            )
        })
        .collect();
    let refs: Vec<&[f32]> = voices.iter().map(Vec::as_slice).collect();
    assert_bits("one voice per frame", &sum_in_order(&refs), &live);
}

#[test]
fn process_is_process_with_no_events_for_a_busy_plan() {
    let blocks = [1_usize, 63, 480, 481, 1_024, 4_096, 7, 2_000];
    let busy = |use_with: bool| {
        let (mut engine, mut processor) = Engine::new(common::config(), plan_one()).unwrap();
        engine.set_loop(Some(1_000..9_000)).unwrap();
        engine.play().unwrap();
        let mut out = Vec::new();
        for size in blocks.iter().cycle().take(40) {
            let mut chunk = vec![0.0; size * 2];
            if use_with {
                processor.process_with(&mut chunk, &[]);
            } else {
                processor.process(&mut chunk);
            }
            out.extend(chunk);
        }
        (out, processor.stats())
    };
    let (plain, plain_stats) = busy(false);
    let (with, with_stats) = busy(true);
    assert_eq!(bits_of(&plain), bits_of(&with));
    assert_eq!(plain_stats, with_stats);
    assert!(peak(&plain) > 0.1);
}

fn mixed_events() -> Vec<(usize, LiveEvent)> {
    vec![
        (100, on(0, 60, 100)),
        (1_000, on(0, 64, 90)),
        (1_001, pedal(0, true)),
        (5_000, off(0, 60)),
        (9_000, on(1, 67, 70)),
        (9_000, on(0, 60, 50)),
        (15_359, off(0, 64)),
        (15_360, on(2, 50, 127)),
        (15_360, pedal(0, false)),
        (16_000, on(3, 70, 80)),
        (20_000, notes_off(1)),
        (24_999, on(4, 55, 99)),
        (25_000, LiveEvent::AllSoundOff),
        (25_001, on(2, 50, 127)),
        (30_000, off(2, 50)),
        (30_719, on(0, 33, 40)),
    ]
}

fn run_split(block: usize, events: &[(usize, LiveEvent)]) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(common::config(), plan_one()).unwrap();
    engine.play().unwrap();
    let mut out = Vec::new();
    for half in 0..2 {
        if half == 1 {
            engine.seek(2_000).unwrap();
        }
        let mut start = half * 15_360;
        while start < (half + 1) * 15_360 {
            let mut chunk = vec![0.0; block * 2];
            processor.process_with(&mut chunk, &events_for_block(events, start, block));
            out.extend(chunk);
            start += block;
        }
    }
    out
}

#[test]
fn events_at_absolute_frames_give_the_same_bits_for_every_block_split() {
    let events = mixed_events();
    let baseline = run_split(15_360, &events);
    assert!(peak(&baseline) > 0.1);
    let without_events = run_split(15_360, &[]);
    assert_ne!(bits_of(&baseline), bits_of(&without_events));
    for block in [1, 64, 480, 1_024, 5_120] {
        let out = run_split(block, &events);
        assert_bits(&format!("blocks of {block}"), &baseline, &out);
    }
}

#[test]
fn the_live_gain_and_pan_must_be_finite_not_negative_and_in_range() {
    let accepts = |live: LiveConfig| {
        let config = EngineConfig {
            live,
            ..EngineConfig::new(common::RATE)
        };
        Engine::new(config, RenderPlan::empty()).map(|_| ())
    };
    let base = LiveConfig::default();
    assert_eq!(accepts(base), Ok(()));
    assert_eq!(accepts(LiveConfig { gain: 0.0, ..base }), Ok(()));
    assert_eq!(accepts(LiveConfig { gain: 8.0, ..base }), Ok(()));
    assert_eq!(accepts(LiveConfig { pan: -1.0, ..base }), Ok(()));
    assert_eq!(accepts(LiveConfig { pan: 1.0, ..base }), Ok(()));
    for bad in [
        LiveConfig { gain: -0.1, ..base },
        LiveConfig {
            gain: f32::NAN,
            ..base
        },
        LiveConfig {
            gain: f32::INFINITY,
            ..base
        },
        LiveConfig { pan: 1.01, ..base },
        LiveConfig { pan: -1.01, ..base },
        LiveConfig {
            pan: f32::NAN,
            ..base
        },
    ] {
        assert_eq!(accepts(bad), Err(EngineError::Config), "{bad:?}");
    }
}

#[test]
fn a_sustained_voice_that_is_given_up_does_not_pass_its_sustain_to_the_new_note() {
    let config = pad_config(1);
    let live = live_render(
        config,
        FRAMES,
        &[
            (0, pedal(0, true)),
            (100, on(0, 60, 100)),
            (1_000, off(0, 60)),
            (2_000, on(0, 64, 100)),
            (3_000, pedal(0, false)),
        ],
    );
    let given_up = zeroed_from(
        &pad_note(config, 100, held_to_the_end(FRAMES), 60, 100, FRAMES),
        2_000,
    );
    let successor = pad_note(config, 2_000, held_to_the_end(FRAMES), 64, 100, FRAMES);
    assert_bits(
        "the new note is held, not sustained",
        &sum_in_order(&[&given_up, &successor]),
        &live,
    );
}

#[test]
fn at_one_frame_a_live_event_applies_before_a_plan_note_starts() {
    let config = pad_config(1);
    let arrangement = vec![track(
        Instrument::Pad,
        0.5,
        0.0,
        vec![note(500, held_to_the_end(FRAMES), 72, 0.6)],
    )];
    let (mut engine, mut processor) =
        Engine::new(config, RenderPlan::new(arrangement.clone()).unwrap()).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; FRAMES * 2];
    processor.process_with(&mut out, &[(500, on(0, 60, 100))]);
    assert_eq!(processor.notes_started(), 2);
    assert_bits(
        "the plan note takes the only voice last",
        &plan_render(config, arrangement, FRAMES),
        &out,
    );
}
