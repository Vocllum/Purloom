mod common;

use std::sync::Arc;
use std::time::Instant;

use common::*;
use purloom_audio_io::Pcm;
use purloom_engine::{Engine, PlanClip, RenderPlan, MAX_OVERLAP};

const BUSES: u64 = 100;
const PER_BUS: i64 = 1_000;
const CLIP_FRAMES: usize = 64;

fn starts(bus: u64) -> Vec<i64> {
    let shift = (bus % 7) as i64;
    let mut starts = Vec::new();
    for index in 0..PER_BUS {
        starts.push(index * 100 + shift);
        if index % 10 == 0 {
            starts.push(index * 100 + 32 + shift);
        }
    }
    starts
}

fn target(bus: u64) -> [f32; 2] {
    [0.01 * (bus + 1) as f32, 0.5 - 0.004 * bus as f32]
}

fn source() -> Arc<Pcm> {
    stereo(&noise(CLIP_FRAMES, 5), &noise(CLIP_FRAMES, 6))
}

fn big_plan(pcm: &Arc<Pcm>) -> RenderPlan {
    let buses = (0..BUSES)
        .map(|id| {
            let clips: Vec<PlanClip> = starts(id)
                .into_iter()
                .map(|start| whole(pcm, start))
                .collect();
            bus(id, clips, target(id))
        })
        .collect();
    plan(buses)
}

#[test]
fn a_hundred_thousand_clips_cost_a_bounded_map_and_one_lookup_per_bus_and_block() {
    let pcm = source();
    let built = big_plan(&pcm);
    let clips: usize = built.buses().iter().map(|bus| bus.clips.len()).sum();
    assert_eq!(clips, 110_000);
    for bus in built.buses() {
        assert_eq!(bus.map.bounds().len(), 2_200);
        assert_eq!(bus.map.intervals(), 2_201);
        assert_eq!(bus.map.entries(), 1_300);
        assert_eq!(bus.map.max_active(), 2);
        assert!(bus.map.entries() <= MAX_OVERLAP * bus.map.intervals());
    }

    let window = 4_096;
    let (out, stats) = render_stats(built, window, 1_024);
    assert_eq!(stats.lookups, BUSES * 4);
    assert_eq!(stats.max_active, 2);
    assert_eq!(stats.sanitized, 0);

    let (pcm_left, pcm_right): (Vec<f32>, Vec<f32>) = (
        pcm.samples.chunks(2).map(|frame| frame[0]).collect(),
        pcm.samples.chunks(2).map(|frame| frame[1]).collect(),
    );
    let mut expected = vec![0.0_f32; window * 2];
    for id in 0..BUSES {
        let mut scratch = vec![0.0_f32; window * 2];
        for start in starts(id) {
            for frame in 0..CLIP_FRAMES {
                let at = start as usize + frame;
                if at < window {
                    scratch[at * 2] += pcm_left[frame];
                    scratch[at * 2 + 1] += pcm_right[frame];
                }
            }
        }
        let [gain_left, gain_right] = target(id);
        for at in 0..window {
            expected[at * 2] += scratch[at * 2] * gain_left;
            expected[at * 2 + 1] += scratch[at * 2 + 1] * gain_right;
        }
    }
    assert_same_bits("hundred buses", &expected, &out);
    assert!(out.iter().any(|&sample| sample != 0.0));
}

#[test]
fn the_lookups_per_block_do_not_depend_on_the_number_of_clips() {
    let pcm = source();
    let lookups = |per_bus: i64| {
        let buses = (0..10)
            .map(|id| {
                let clips = (0..per_bus).map(|index| whole(&pcm, index * 100)).collect();
                bus(id, clips, [1.0, 1.0])
            })
            .collect();
        let (_, stats) = render_stats(plan(buses), 2_048, 512);
        stats.lookups
    };
    assert_eq!(lookups(1), 10 * 4);
    assert_eq!(lookups(10), 10 * 4);
    assert_eq!(lookups(2_000), 10 * 4);
}

#[test]
fn a_full_stack_of_clips_stays_within_the_active_bound() {
    let pcm = source();
    let clips = (0..MAX_OVERLAP).map(|_| whole(&pcm, 0)).collect();
    let (out, stats) = render_stats(plan(vec![bus(1, clips, [1.0, 1.0])]), 128, 128);
    assert_eq!(stats.max_active as usize, MAX_OVERLAP);
    let mut expected = 0.0_f32;
    for _ in 0..MAX_OVERLAP {
        expected += pcm.samples[0];
    }
    assert_eq!(out[0], expected);
}

#[test]
#[ignore = "release-mode timing; run with cargo test --release -p purloom-engine --test scale -- --ignored --nocapture"]
fn timing_of_a_hundred_buses_with_a_hundred_thousand_clips() {
    let pcm = source();
    let started = Instant::now();
    let built = big_plan(&pcm);
    let build = started.elapsed();
    let frames = 10 * 48_000;
    let started = Instant::now();
    let (mut engine, mut processor) = Engine::new(config(), built).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0; 2 * 512];
    for _ in 0..frames / 512 {
        processor.process(&mut block);
    }
    let render = started.elapsed();
    let per_block = render / (frames as u32 / 512);
    eprintln!(
        "plan build {build:?}; ten seconds of audio in {render:?} ({per_block:?} per 512-frame block, {:.1}x real time); lookups {}",
        10.0 / render.as_secs_f64(),
        processor.stats().lookups
    );
    assert!(render.as_secs_f64() < 10.0);
}
