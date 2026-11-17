mod compile_common;
mod instrument_common;

use compile_common::Studio;
use instrument_common::{add_notes, bits, hand_synth, note_clip, run, silent, start, Gate, RATE};
use purloom_engine::EVENT_CAP_GLOBAL;

const BEAT: i64 = 960;
const WINDOW_FROM: usize = 23_900;
const WINDOW: usize = 1_024;
const CAP: u64 = EVENT_CAP_GLOBAL as u64;

struct Call {
    block: Vec<f32>,
    rest: Vec<f32>,
    steps: u64,
    dropped: u64,
}

fn call(notes: &[Gate]) -> Call {
    let mut studio = Studio::new();
    let track = studio.track();
    hand_synth(&mut studio, track, 8.0, 0.0, true);
    let clip = note_clip(&mut studio, track, 0, 3_840);
    add_notes(&mut studio, clip, notes);
    let (mut engine, mut processor) = start(&studio);
    engine.play().unwrap();
    run(&mut processor, WINDOW_FROM, &Vec::new());
    let before = processor.stats();
    let block = run(&mut processor, WINDOW, &Vec::new());
    let after = processor.stats();
    let (steps, dropped) = (
        after.feed_steps - before.feed_steps,
        after.feed_dropped - before.feed_dropped,
    );
    let rest = run(&mut processor, 3 * RATE as usize, &Vec::new());
    Call {
        block,
        rest,
        steps,
        dropped,
    }
}

#[test]
fn a_call_with_a_hundred_thousand_simultaneous_notes_reads_a_bounded_number_of_events() {
    let notes: Vec<Gate> = (0..100_000)
        .map(|n| (BEAT, 1, (n % 128) as u8, 100))
        .collect();
    let flood = call(&notes);
    assert_eq!(flood.dropped, 200_000 - CAP);
    assert!(silent(&flood.block) && silent(&flood.rest));
    assert!(flood.steps <= 4 * CAP, "{}", flood.steps);
}

#[test]
fn a_call_with_only_note_ons_stops_at_the_cap_and_plays_the_notes_that_fit() {
    let notes = |count: usize| -> Vec<Gate> {
        (0..count)
            .map(|n| (BEAT + 2, 1_000, (n % 128) as u8, 100))
            .collect()
    };
    let flood = call(&notes(3_000));
    let fitting = call(&notes(512));
    assert_eq!((flood.dropped, fitting.dropped), (3_000 - CAP, 0));
    assert!(!silent(&flood.block[2 * 500..]));
    assert_eq!(bits(&flood.block), bits(&fitting.block));
    assert_eq!(bits(&flood.rest), bits(&fitting.rest));
    assert!(silent(&flood.rest[2 * 100_000..]));
    assert!(flood.steps <= 4 * CAP, "{}", flood.steps);
}

#[test]
fn the_note_offs_of_one_call_keep_their_place_when_the_starts_of_one_frame_overflow() {
    let ending: Vec<Gate> = (0..10)
        .flat_map(|group| (0..10).map(move |n| (0, BEAT - 2 + 4 * group, (n % 128) as u8, 100)))
        .collect();
    let burst = |count: usize| -> Vec<Gate> {
        (0..count)
            .map(|n| (BEAT + 2, 1_000, (n % 128) as u8, 100))
            .collect()
    };
    let fitting = CAP as usize - ending.len();
    let flood = call(&[ending.clone(), burst(600)].concat());
    let kept = call(&[ending, burst(fitting)].concat());
    assert_eq!((flood.dropped, kept.dropped), (600 - fitting as u64, 0));
    assert_eq!(bits(&flood.block), bits(&kept.block));
    assert_eq!(bits(&flood.rest), bits(&kept.rest));
    assert!(silent(&flood.rest[2 * 100_000..]));
    assert!(flood.steps <= 4 * CAP, "{}", flood.steps);
}
