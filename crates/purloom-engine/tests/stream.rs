mod common;

use std::convert::Infallible;

use common::*;
use purloom_engine::{render_blocks, render_offline, EngineConfig, RenderPlan};

fn light() -> EngineConfig {
    EngineConfig {
        voices: 1,
        ..config()
    }
}

#[test]
fn every_block_is_handed_over_from_one_reused_buffer() {
    let pcm = stereo(&noise(2_000, 1), &noise(2_000, 2));
    let clips = (0..300).map(|index| whole(&pcm, index * 1_000)).collect();
    let built = plan(vec![bus(1, clips, [0.5, 0.5])]);
    let mut addresses = Vec::new();
    let mut longest = 0;
    let stats = render_blocks(light(), built, 0, 250_000, 4_096, |chunk| {
        addresses.push(chunk.as_ptr() as usize);
        longest = longest.max(chunk.len());
        Ok::<(), Infallible>(())
    })
    .unwrap();
    assert_eq!(addresses.len(), 250_000_usize.div_ceil(4_096));
    assert!(addresses.iter().all(|&address| address == addresses[0]));
    assert_eq!(longest, 2 * 4_096);
    assert!(stats.lookups > 0);
}

#[test]
fn blocks_have_the_requested_length_and_the_last_one_is_short() {
    let mut lengths = Vec::new();
    render_blocks(light(), RenderPlan::empty(), 0, 1_000, 300, |chunk| {
        lengths.push(chunk.len() / 2);
        Ok::<(), Infallible>(())
    })
    .unwrap();
    assert_eq!(lengths, vec![300, 300, 300, 100]);
    lengths.clear();
    render_blocks(light(), RenderPlan::empty(), 0, 3, 1, |chunk| {
        lengths.push(chunk.len() / 2);
        Ok::<(), Infallible>(())
    })
    .unwrap();
    assert_eq!(lengths, vec![1, 1, 1]);
}

#[test]
fn the_blocks_start_at_the_requested_frame() {
    let pcm = mono(&counting(100));
    let build = || plan(vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    let mut out = Vec::new();
    render_blocks(light(), build(), 40, 10, 4, |chunk| {
        out.extend_from_slice(chunk);
        Ok::<(), Infallible>(())
    })
    .unwrap();
    let expected: Vec<f32> = (41..=50)
        .flat_map(|value| [value as f32, value as f32])
        .collect();
    assert_same_bits("from frame 40", &expected, &out);
}

#[test]
fn render_offline_keeps_its_signature_and_returns_zero_frames_for_zero() {
    let rendered: Result<Vec<f32>, purloom_engine::EngineError> =
        render_offline(light(), RenderPlan::empty(), 0);
    assert_eq!(rendered, Ok(Vec::new()));
    let silence = render_offline(light(), RenderPlan::empty(), 1_000).unwrap();
    assert_eq!(silence.len(), 2_000);
    assert!(silence.iter().all(|&sample| sample.to_bits() == 0));
}

#[test]
fn a_one_slot_command_queue_renders_from_any_start_and_for_zero_frames() {
    let pcm = mono(&counting(100));
    let build = || plan(vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    let config = EngineConfig {
        commands: 1,
        ..light()
    };
    let mut out = Vec::new();
    render_blocks(config, build(), 40, 10, 4, |chunk| {
        out.extend_from_slice(chunk);
        Ok::<(), Infallible>(())
    })
    .unwrap();
    let expected: Vec<f32> = (41..=50)
        .flat_map(|value| [value as f32, value as f32])
        .collect();
    assert_same_bits("one command slot", &expected, &out);

    let mut calls = 0;
    render_blocks(config, build(), 40, 0, 4, |_| {
        calls += 1;
        Ok::<(), Infallible>(())
    })
    .unwrap();
    assert_eq!(calls, 0);
}
