mod common;

use std::convert::Infallible;

use common::*;
use purloom_engine::{bus_target, render_blocks, render_offline, Engine, EngineConfig, RenderPlan};

const WINDOW: usize = 12_000;
const LOOP: std::ops::Range<i64> = 500..3_300;

fn project(rate: u32) -> RenderPlan {
    let a = stereo(&noise(3_000, 1), &noise(3_000, 2));
    let b = mono(&noise(2_500, 3));
    let c = stereo(&noise(1_800, 4), &noise(1_800, 5));
    let buses = vec![
        bus_with(
            1,
            vec![whole(&a, 0), clip(&a, 1_200, 500, 1_500)],
            vec![Box::new(HardClip(0.4)), Box::new(Feedback::new(0.5))],
            bus_target(0.8, 0.3, true),
        ),
        bus_with(
            2,
            vec![whole(&b, 700)],
            vec![peq(rate)],
            bus_target(1.0, -0.6, true),
        ),
        bus(
            3,
            vec![
                clip(&c, 100, 0, 900),
                clip(&c, 900, 900, 900),
                clip(&c, 2_000, 0, 1_800),
            ],
            bus_target(0.5, 0.0, true),
        ),
    ];
    notes_plan().with_buses(rate, buses).unwrap()
}

fn variant(rate: u32) -> RenderPlan {
    let a = stereo(&noise(3_000, 1), &noise(3_000, 2));
    let d = mono(&noise(2_000, 6));
    let buses = vec![
        bus_with(
            1,
            vec![whole(&a, 0)],
            vec![Box::new(Scale(1.5))],
            bus_target(0.2, -0.9, true),
        ),
        bus_with(2, Vec::new(), vec![peq(rate)], bus_target(1.0, 0.0, false)),
        bus(9, vec![whole(&d, 1_000)], bus_target(0.7, 0.4, true)),
    ];
    notes_plan().with_buses(rate, buses).unwrap()
}

fn looped(engine: &mut Engine) {
    engine.set_loop(Some(LOOP)).unwrap();
}

fn irregular(
    plan: RenderPlan,
    frames: usize,
    config: EngineConfig,
    setup: impl FnOnce(&mut Engine),
) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(config, plan).unwrap();
    setup(&mut engine);
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    let (mut done, mut turn) = (0, 0);
    while done < frames {
        let size = [480, 481, 479, 1, 2_048][turn % 5].min(frames - done);
        processor.process(&mut out[done * 2..(done + size) * 2]);
        done += size;
        turn += 1;
    }
    out
}

fn reference() -> Vec<f32> {
    render_with(project(RATE), WINDOW, 4_096, looped)
}

#[test]
fn the_reference_render_exercises_the_loop_the_chain_and_both_channels() {
    let out = reference();
    let (l, r) = (left(&out), right(&out));
    assert!(l.iter().any(|&s| s.abs() > 0.1) && r.iter().any(|&s| s.abs() > 0.1));
    assert_ne!(l, r);
    let unlooped = render(project(RATE), WINDOW, 4_096);
    assert_ne!(bits(&out), bits(&unlooped));
    let first_pass = &out[..2 * 3_300];
    let second_pass = &out[2 * 3_300..2 * 3_300 + 2 * 2_800];
    assert_ne!(
        bits(first_pass[2 * 500..2 * 3_300].to_vec().as_slice()),
        bits(second_pass)
    );
}

#[test]
fn the_output_is_identical_for_every_block_length() {
    let baseline = reference();
    for block in [1, 63, 480, 1_024] {
        let out = render_with(project(RATE), WINDOW, block, looped);
        assert_same_bits(&format!("block {block}"), &baseline, &out);
    }
}

#[test]
fn an_irregular_run_of_block_lengths_gives_the_same_bits() {
    let baseline = reference();
    let out = irregular(project(RATE), WINDOW, config(), looped);
    assert_same_bits("480, 481, 479, 1, 2048", &baseline, &out);
}

#[test]
fn the_scratch_length_does_not_change_the_output() {
    let baseline = reference();
    for scratch_frames in [1, 7, 63, 1_024, 65_536] {
        let out = irregular(
            project(RATE),
            WINDOW,
            EngineConfig {
                scratch_frames,
                ..config()
            },
            looped,
        );
        assert_same_bits(&format!("scratch {scratch_frames}"), &baseline, &out);
    }
}

#[test]
fn the_output_does_not_depend_on_the_sample_rate_plumbing_of_a_block() {
    for rate in [44_100, 96_000] {
        let baseline = render_with(project(rate), 6_000, 4_096, looped);
        let small = render_with(project(rate), 6_000, 97, looped);
        assert_same_bits(&format!("{rate} Hz"), &baseline, &small);
    }
}

fn swapped(block: usize) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(config(), project(RATE)).unwrap();
    engine.set_loop(Some(LOOP)).unwrap();
    engine.play().unwrap();
    let frames = 1_920 + 3_000;
    let mut out = vec![0.0; frames * 2];
    let mut done = 0;
    for chunk in out.chunks_mut(block * 2) {
        if done == 1_920 {
            engine.swap_plan(variant(RATE)).unwrap();
        }
        processor.process(chunk);
        done += chunk.len() / 2;
    }
    out
}

#[test]
fn a_plan_swap_on_a_shared_frame_is_independent_of_the_block_length() {
    let baseline = swapped(960);
    let no_swap = render_with(project(RATE), 1_920 + 3_000, 960, looped);
    assert_same_bits(
        "before the swap",
        &no_swap[..2 * 1_920],
        &baseline[..2 * 1_920],
    );
    assert_ne!(bits(&no_swap[2 * 1_920..]), bits(&baseline[2 * 1_920..]));
    for block in [1, 64, 128, 384, 480] {
        assert_same_bits(&format!("block {block}"), &baseline, &swapped(block));
    }
}

fn scripted(block: usize) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(config(), project(RATE)).unwrap();
    engine.play().unwrap();
    let frames = 9_600;
    let mut out = vec![0.0; frames * 2];
    let mut done = 0;
    for chunk in out.chunks_mut(block * 2) {
        match done {
            1_920 => engine.stop().unwrap(),
            3_840 => {
                engine.seek(2_400).unwrap();
                engine.play().unwrap();
            }
            5_760 => engine.set_loop(Some(2_000..4_000)).unwrap(),
            7_680 => engine.set_loop(None).unwrap(),
            _ => {}
        }
        processor.process(chunk);
        done += chunk.len() / 2;
    }
    out
}

#[test]
fn stop_seek_and_loop_commands_on_shared_frames_are_independent_of_the_block_length() {
    let baseline = scripted(960);
    assert!(baseline[2 * 1_920..2 * 3_840]
        .iter()
        .any(|&sample| sample != 0.0));
    for block in [1, 64, 128, 384, 480] {
        assert_same_bits(&format!("block {block}"), &baseline, &scripted(block));
    }
}

fn collect(plan: RenderPlan, start: i64, frames: u64, block: usize) -> Vec<f32> {
    let mut out = Vec::new();
    render_blocks(
        config(),
        plan,
        start,
        frames,
        block,
        |chunk| -> Result<(), Infallible> {
            out.extend_from_slice(chunk);
            Ok(())
        },
    )
    .unwrap();
    out
}

#[test]
fn the_export_path_equals_a_realtime_callback_with_irregular_buffers() {
    let (start, frames) = (777, 9_000);
    let exported = collect(project(RATE), start, frames as u64, 4_096);
    let realtime = irregular(project(RATE), frames, config(), |engine| {
        engine.seek(start).unwrap()
    });
    assert_same_bits("export against callback", &exported, &realtime);
    for block in [1, 63, 1_000, 9_000, 50_000] {
        let other = collect(project(RATE), start, frames as u64, block);
        assert_same_bits(&format!("export block {block}"), &exported, &other);
    }
}

#[test]
fn render_offline_is_the_export_path_from_frame_zero() {
    let offline = render_offline(config(), project(RATE), 7_000).unwrap();
    let exported = collect(project(RATE), 0, 7_000, 4_096);
    assert_same_bits("render_offline", &exported, &offline);
}

#[test]
fn swapping_in_the_same_notes_does_not_retrigger_the_ones_already_played() {
    let run = |swap: bool| {
        let (mut engine, mut processor) = Engine::new(config(), notes_plan()).unwrap();
        engine.play().unwrap();
        let mut out = vec![0.0; 2 * 4_800];
        for (index, chunk) in out.chunks_mut(2 * 480).enumerate() {
            if swap && index == 5 {
                engine.swap_plan(notes_plan()).unwrap();
            }
            processor.process(chunk);
        }
        (out, processor.notes_started())
    };
    let (plain, plain_notes) = run(false);
    let (swapped, swapped_notes) = run(true);
    assert!(plain_notes >= 3);
    assert_eq!(swapped_notes, plain_notes);
    assert_same_bits("swap of identical notes", &plain, &swapped);
}
