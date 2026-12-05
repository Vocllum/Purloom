mod compile_common;
mod instrument_common;

use std::sync::{Mutex, MutexGuard};

use compile_common::samples;
use instrument_common::{add_lane, frame_of, lane_oracle, lane_point, ramp_step};
use purloom_core::{Command, Target};
use purloom_engine::{Diagnostic, DiagnosticKind, Subject};

static TAPS: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    TAPS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn quantised(points: &[(i64, f64, bool)]) -> Vec<(i64, f64, bool)> {
    points
        .iter()
        .map(|&(frame, value, hold)| (frame, f64::from(value as f32), hold))
        .collect()
}

fn constant_source(rate: u32, gain: f32, pan: f32, muted: bool) -> compile_common::Synthetic {
    let mut synth = compile_common::Synthetic::new(rate);
    let asset = synth.constant(1, rate, i64::from(rate) * 3, 1.0);
    synth.clip(asset, 0, 0, i64::from(rate) * 3);
    synth.studio.mix(synth.track, gain, pan, muted, false);
    synth
}

fn lane_output(synth: &mut compile_common::Synthetic, block: usize) -> Vec<f32> {
    let built = synth.compile(false);
    let frames = u64::from(synth.rate) * 2;
    compile_common::channel(&samples(built, synth.rate, 0, frames, block), 0)
}

#[test]
fn gain_and_pan_lanes_ramp_the_bus_multipliers_over_each_period() {
    let _serial = serial();
    let gain_ticks = [
        (0, 0.2, false),
        (1_920, 1.0, false),
        (3_840, 0.5, true),
        (5_760, 0.0, false),
    ];
    let pan_ticks = [(0, -1.0, false), (3_840, 1.0, false), (5_760, 0.25, false)];
    let to_points = |ticks: &[(i64, f64, bool)]| -> Vec<purloom_core::LanePoint> {
        ticks
            .iter()
            .map(|&(tick, value, hold)| lane_point(tick, value, hold))
            .collect()
    };
    let frames_of = |ticks: &[(i64, f64, bool)], rate| -> Vec<(i64, f64, bool)> {
        quantised(
            &ticks
                .iter()
                .map(|&(tick, value, hold)| (frame_of(tick, rate, &[(0, 120_000)]), value, hold))
                .collect::<Vec<_>>(),
        )
    };
    for rate in [44_100_u32, 48_000] {
        for (gain, pan) in [(true, false), (false, true), (true, true)] {
            let mut synth = constant_source(rate, 0.8, -0.25, false);
            let track = synth.track;
            if gain {
                add_lane(
                    &mut synth.studio,
                    Target::Gain(track),
                    to_points(&gain_ticks),
                );
            }
            if pan {
                add_lane(&mut synth.studio, Target::Pan(track), to_points(&pan_ticks));
            }
            let (gain_points, pan_points) =
                (frames_of(&gain_ticks, rate), frames_of(&pan_ticks, rate));
            let reference = lane_output(&mut synth, 512);
            let target = |end: i64| {
                let at = |points: &[(i64, f64, bool)], base: f32| {
                    if points.is_empty() {
                        base
                    } else {
                        lane_oracle(points, end) as f32
                    }
                };
                let g = if gain { at(&gain_points, 0.8) } else { 0.8 };
                let p = if pan { at(&pan_points, -0.25) } else { -0.25 };
                purloom_engine::bus_target(f64::from(g), f64::from(p), true)[0]
            };
            for (frame, heard) in reference.iter().enumerate() {
                let period = frame as i64 / 32;
                let wanted = if period == 0 {
                    target(32)
                } else {
                    let (before, now) = (target(period * 32), target((period + 1) * 32));
                    ramp_step(before, now, frame % 32, 32)
                };
                assert_eq!(
                    heard.to_bits(),
                    wanted.to_bits(),
                    "{rate} {gain} {pan} frame {frame}"
                );
            }
            for block in [1, 7, 32] {
                let again = lane_output(&mut synth, block);
                assert_eq!(
                    compile_common::bits(&again),
                    compile_common::bits(&reference)
                );
            }
        }
    }
}

#[test]
fn a_muted_track_stays_silent_under_its_lanes_and_no_lane_changes_nothing() {
    let _serial = serial();
    let rate = 48_000;
    let mut muted = constant_source(rate, 1.0, 0.0, true);
    let track = muted.track;
    add_lane(
        &mut muted.studio,
        Target::Gain(track),
        vec![lane_point(0, 1.0, false)],
    );
    assert!(lane_output(&mut muted, 512)
        .iter()
        .all(|sample| sample.to_bits() == 0));
    let mut plain = constant_source(rate, 0.6, 0.3, false);
    let base = lane_output(&mut plain, 512);
    let mut dead = constant_source(rate, 0.6, 0.3, false);
    let ghost = dead.studio.track();
    add_lane(
        &mut dead.studio,
        Target::Gain(ghost),
        vec![lane_point(0, 0.1, false)],
    );
    dead.studio.run(Command::RemoveTrack { id: ghost });
    assert_eq!(
        compile_common::bits(&lane_output(&mut dead, 512)),
        compile_common::bits(&base)
    );
    let built = dead.compile(false);
    assert!(built.plan.buses().iter().all(|bus| bus.lanes.is_none()));
    let dangling = Diagnostic::new(Subject::Track(ghost), DiagnosticKind::DanglingTarget);
    assert_eq!(built.diagnostics, [dangling]);
}

#[test]
fn the_last_piece_before_the_loop_end_reads_the_lane_at_the_loop_end() {
    let _serial = serial();
    let rate = 48_000;
    let mut synth = constant_source(rate, 1.0, 0.0, false);
    let track = synth.track;
    let step = vec![lane_point(0, 0.25, true), lane_point(129, 1.0, false)];
    add_lane(&mut synth.studio, Target::Gain(track), step);
    let built = synth.compile(false);
    let (mut engine, mut processor) =
        purloom_engine::Engine::new(purloom_engine::EngineConfig::new(rate), built.plan).unwrap();
    engine.set_loop(Some(0..3_220)).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; 2 * 6_000];
    processor.process(&mut out);
    let wanted = purloom_engine::bus_target(0.25, 0.0, true)[0];
    let left = compile_common::channel(&out, 0);
    assert!(left.iter().all(|s| s.to_bits() == wanted.to_bits()));
}

const SWAP_AT: usize = 3_360;
const SWAP_FADE: u32 = 480;

fn swap_plan(with_lane: bool) -> purloom_engine::RenderPlan {
    let mut synth = constant_source(48_000, 0.5, 0.0, false);
    if with_lane {
        let track = synth.track;
        let ramp = vec![lane_point(0, 0.2, false), lane_point(3_840, 1.0, false)];
        add_lane(&mut synth.studio, Target::Gain(track), ramp);
    }
    synth.compile(false).plan
}

fn swapped(block: usize) -> Vec<f32> {
    let config = purloom_engine::EngineConfig::new(48_000);
    let (mut engine, mut processor) =
        purloom_engine::Engine::new(config, swap_plan(false)).unwrap();
    engine.play().unwrap();
    let mut out = Vec::new();
    while out.len() < 2 * 10_080 {
        if out.len() == 2 * SWAP_AT {
            engine.swap_plan(swap_plan(true)).unwrap();
        }
        let mut chunk = vec![0.0; block * 2];
        processor.process(&mut chunk);
        out.extend_from_slice(&chunk);
    }
    out
}

#[test]
fn the_ramp_after_a_swap_does_not_depend_on_how_the_host_cuts_the_blocks() {
    let reference = compile_common::bits(&swapped(480));
    for block in [1, 7, 32, 96, 160] {
        assert_eq!(compile_common::bits(&swapped(block)), reference, "{block}");
    }
}

#[test]
fn a_swap_ramp_continues_toward_the_moving_lane_target() {
    let ticks = [(0, 0.2, false), (3_840, 1.0, false)];
    let frames =
        ticks.map(|(tick, value, hold)| (frame_of(tick, 48_000, &[(0, 120_000)]), value, hold));
    let points = quantised(&frames);
    let heard = compile_common::channel(&swapped(480), 0);
    assert!(heard[..SWAP_AT].iter().all(|sample| *sample == 0.5));
    let (mut multiplier, mut target, mut step) = (0.5_f64, 0.5_f64, 0.0_f64);
    let mut left = SWAP_FADE;
    for (frame, &sample) in heard.iter().enumerate().take(SWAP_AT + 1_500).skip(SWAP_AT) {
        if frame % 32 == 0 {
            target = f64::from(lane_oracle(&points, frame as i64 + 32) as f32);
            if left > 0 {
                step = (target - multiplier) / f64::from(left);
            } else {
                step = (target - multiplier) / 32.0;
                left = 32;
            }
        }
        if left > 0 {
            left -= 1;
            multiplier = if left == 0 { target } else { multiplier + step };
        }
        let seen = f64::from(sample);
        assert!(
            (seen - multiplier).abs() <= 5e-6,
            "frame {frame}: {seen} against {multiplier}"
        );
    }
}
