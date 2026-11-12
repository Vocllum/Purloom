mod common;

use std::collections::VecDeque;

use common::*;
use purloom_engine::{Engine, RenderPlan};

fn fade(from: f32, to: f32, frames: usize) -> Vec<f32> {
    let step = (to - from) / frames as f32;
    let mut value = from;
    (1..=frames)
        .map(|index| {
            if index == frames {
                to
            } else {
                value += step;
                value
            }
        })
        .collect()
}

fn run(
    first: RenderPlan,
    frames: usize,
    block: usize,
    swaps: Vec<(usize, RenderPlan)>,
) -> Vec<f32> {
    let rate = first.rate().unwrap_or(RATE);
    let (mut engine, mut processor) = Engine::new(config_at(rate), first).unwrap();
    engine.play().unwrap();
    let mut swaps: VecDeque<_> = swaps.into();
    let mut out = vec![0.0; frames * 2];
    let mut done = 0;
    for chunk in out.chunks_mut(block * 2) {
        while swaps.front().is_some_and(|(at, _)| *at == done) {
            engine.swap_plan(swaps.pop_front().unwrap().1).unwrap();
        }
        processor.process(chunk);
        done += chunk.len() / 2;
    }
    out
}

fn ones(frames: usize) -> std::sync::Arc<purloom_audio_io::Pcm> {
    mono(&vec![1.0; frames])
}

fn single(rate: u32, from: [f32; 2], to: [f32; 2], frames: usize) -> (RenderPlan, RenderPlan) {
    let pcm = ones(frames);
    (
        plan_at(rate, vec![bus(7, vec![whole(&pcm, 0)], from)]),
        plan_at(rate, vec![bus(7, vec![whole(&pcm, 0)], to)]),
    )
}

#[test]
fn a_swap_to_a_muted_bus_fades_out_linearly_over_ten_milliseconds() {
    let (before, after) = single(RATE, [1.0, 1.0], [0.0, 0.0], 800);
    let out = run(before, 800, 20, vec![(100, after)]);
    let ramp = fade(1.0, 0.0, 480);
    let mut expected = vec![1.0_f32; 100];
    expected.extend(&ramp);
    expected.extend(vec![0.0; 800 - 580]);
    assert_same_bits("left", &expected, &left(&out));
    assert_same_bits("right", &expected, &right(&out));
    assert_eq!(left(&out)[579].to_bits(), 0);
    for (index, value) in ramp.iter().enumerate() {
        let straight = 1.0 - (index + 1) as f64 / 480.0;
        assert!(
            (f64::from(*value) - straight).abs() < 5e-5,
            "frame {index}: {value} against {straight}"
        );
    }
}

#[test]
fn a_swap_to_an_audible_bus_fades_in() {
    let (before, after) = single(RATE, [0.0, 0.0], [1.0, 1.0], 800);
    let out = run(before, 800, 100, vec![(100, after)]);
    let mut expected = vec![0.0_f32; 100];
    expected.extend(fade(0.0, 1.0, 480));
    expected.extend(vec![1.0; 800 - 580]);
    assert_same_bits("left", &expected, &left(&out));
}

#[test]
fn each_side_fades_by_its_own_step() {
    let (before, after) = single(RATE, [1.0, 0.0], [0.0, 0.5], 800);
    let out = run(before, 800, 50, vec![(100, after)]);
    let mut expected_left = vec![1.0_f32; 100];
    expected_left.extend(fade(1.0, 0.0, 480));
    expected_left.extend(vec![0.0; 220]);
    let mut expected_right = vec![0.0_f32; 100];
    expected_right.extend(fade(0.0, 0.5, 480));
    expected_right.extend(vec![0.5; 220]);
    assert_same_bits("left", &expected_left, &left(&out));
    assert_same_bits("right", &expected_right, &right(&out));
}

#[test]
fn the_fade_lasts_a_hundredth_of_a_second_at_every_rate() {
    let table = [
        (8_000, 80),
        (44_100, 441),
        (44_149, 441),
        (44_150, 442),
        (48_000, 480),
        (88_200, 882),
        (96_000, 960),
        (176_400, 1764),
        (192_000, 1920),
        (384_000, 3840),
    ];
    for (rate, frames) in table {
        let (before, after) = single(rate, [1.0, 1.0], [0.0, 0.0], 5000);
        let out = left(&run(before, 5000, 100, vec![(100, after)]));
        let after_swap = &out[100..];
        assert_same_bits(
            &format!("{rate} Hz"),
            &fade(1.0, 0.0, frames),
            &after_swap[..frames],
        );
        assert!(after_swap[..frames - 1].iter().all(|&sample| sample > 0.0));
        assert_eq!(after_swap[frames - 1].to_bits(), 0, "{rate} Hz");
        assert!(after_swap[frames..]
            .iter()
            .all(|&sample| sample.to_bits() == 0));
    }
}

#[test]
fn the_first_plan_and_a_bus_without_a_predecessor_start_at_their_target() {
    let pcm = ones(400);
    let first = plan(vec![bus(1, vec![whole(&pcm, 0)], [0.5, 0.25])]);
    let out = render(first, 10, 10);
    assert_eq!((out[0], out[1]), (0.5, 0.25));
    let before = plan(vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    let after = plan(vec![bus(2, vec![whole(&pcm, 0)], [0.5, 0.25])]);
    let out = run(before, 400, 100, vec![(100, after)]);
    assert!(out[200..].chunks(2).all(|frame| frame == [0.5, 0.25]));
}

fn id_scenario(observed: u64) -> Vec<f32> {
    let pcm = ones(2000);
    let sound = |id: u64, target: [f32; 2]| {
        let clips = if id == observed {
            vec![whole(&pcm, 0)]
        } else {
            Vec::new()
        };
        bus(id, clips, target)
    };
    let before = plan(vec![
        sound(10, [1.0, 1.0]),
        sound(20, [0.5, 0.5]),
        sound(30, [0.25, 0.25]),
    ]);
    let after = plan(vec![
        sound(30, [0.0, 0.0]),
        sound(10, [0.0, 0.0]),
        sound(40, [0.75, 0.75]),
        sound(20, [0.5, 0.5]),
    ]);
    left(&run(before, 1000, 100, vec![(100, after)]))
}

#[test]
fn buses_are_matched_by_id_and_not_by_position() {
    let from_ten = id_scenario(10);
    assert_same_bits(
        "id 10 fades from 1.0",
        &fade(1.0, 0.0, 480),
        &from_ten[100..580],
    );
    let from_thirty = id_scenario(30);
    assert_same_bits(
        "id 30 fades from 0.25",
        &fade(0.25, 0.0, 480),
        &from_thirty[100..580],
    );
    let kept = id_scenario(20);
    assert!(kept[100..].iter().all(|&sample| sample == 0.5));
    let new = id_scenario(40);
    assert!(new[..100].iter().all(|&sample| sample == 0.0));
    assert!(new[100..].iter().all(|&sample| sample == 0.75));
}

#[test]
fn a_swap_during_a_fade_continues_from_the_value_in_flight() {
    let pcm = ones(1500);
    let at = |target: f32| plan(vec![bus(7, vec![whole(&pcm, 0)], [target, target])]);
    let out = left(&run(
        at(1.0),
        1500,
        100,
        vec![(100, at(0.0)), (200, at(1.0))],
    ));
    let first = fade(1.0, 0.0, 480);
    let resumed = fade(first[99], 1.0, 480);
    assert_same_bits("first fade", &first[..100], &out[100..200]);
    assert_same_bits("second fade", &resumed, &out[200..680]);
    assert!(out[680..].iter().all(|&sample| sample == 1.0));
}

#[test]
fn two_swaps_in_one_block_act_like_a_swap_to_the_last_plan() {
    let pcm = ones(1500);
    let at = |target: f32| plan(vec![bus(7, vec![whole(&pcm, 0)], [target, target])]);
    let queued = run(at(1.0), 1500, 100, vec![(100, at(0.0)), (100, at(0.5))]);
    let direct = run(at(1.0), 1500, 100, vec![(100, at(0.5))]);
    assert_same_bits("queued", &direct, &queued);
    assert_same_bits("fade", &fade(1.0, 0.5, 480), &left(&queued)[100..580]);
}

#[test]
fn swapping_an_unchanged_mix_is_transparent() {
    let pcm = stereo(&noise(1200, 3), &noise(1200, 4));
    let build = || {
        plan(vec![
            bus(4, vec![whole(&pcm, 0)], [0.3, 0.7]),
            bus(5, vec![whole(&pcm, 10)], [1.0, 0.2]),
        ])
    };
    let plain = run(build(), 1200, 100, Vec::new());
    let swapped = run(build(), 1200, 100, vec![(300, build()), (600, build())]);
    assert_same_bits("swapped", &plain, &swapped);
}

#[test]
fn the_fade_advances_with_the_frames_even_when_the_transport_is_stopped() {
    let build = |target: f32| {
        plan(vec![bus_with(
            7,
            Vec::new(),
            vec![Box::new(Emit(1.0))],
            [target, target],
        )])
    };
    let (mut engine, mut processor) = Engine::new(config(), build(1.0)).unwrap();
    let mut out = vec![0.0; 1200 * 2];
    for (index, chunk) in out.chunks_mut(200).enumerate() {
        if index == 1 {
            engine.swap_plan(build(0.0)).unwrap();
        }
        processor.process(chunk);
    }
    let mut expected = vec![1.0_f32; 100];
    expected.extend(fade(1.0, 0.0, 480));
    expected.extend(vec![0.0; 1200 - 580]);
    assert_same_bits("left", &expected, &left(&out));
    assert!(!processor.is_playing());
}

#[test]
fn the_fade_does_not_depend_on_the_block_size() {
    let (before, after) = single(RATE, [1.0, 0.25], [0.0, 1.0], 900);
    let reference = run(before, 900, 100, vec![(100, after)]);
    for block in [1, 4, 5, 20, 25, 50] {
        let (before, after) = single(RATE, [1.0, 0.25], [0.0, 1.0], 900);
        let out = run(before, 900, block, vec![(100, after)]);
        assert_same_bits(&format!("block {block}"), &reference, &out);
    }
}
