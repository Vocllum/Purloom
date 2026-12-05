mod compile_common;
mod export_common;
mod instrument_common;

use std::collections::BTreeSet;
use std::ops::Range;

use compile_common::{constant_stereo, Studio, BUDGET};
use export_common::{decode, float_settings};
use instrument_common::{add_lane, frame_of, lane_oracle, lane_point, ramp_step};
use purloom_core::{Target, Tick, TrackId};
use purloom_engine::{
    bus_target, export_project, ExportRange, ExportRate, ExportSettings, ModuleRegistry,
};

const RATES: [u32; 2] = [44_100, 48_000];
const AXES: [Axis; 2] = [Axis::Gain, Axis::Pan];
const TEMPOS: [(i64, u32); 1] = [(0, 120_000)];
const GUARD: usize = 256;
const PERIOD: i64 = 32;
const MANUAL_GAIN: f32 = 0.8;
const MANUAL_PAN: f32 = -0.25;

type Point = (i64, f64, bool);

#[derive(Clone, Copy, Debug)]
enum Axis {
    Gain,
    Pan,
}

fn clip_frames(rate: u32) -> usize {
    3 * rate as usize
}

fn audible(rate: u32) -> Range<usize> {
    GUARD..clip_frames(rate) - GUARD
}

fn staircase(axis: Axis) -> Vec<Point> {
    let values = match axis {
        Axis::Gain => [0.2, 1.0, 0.5, 0.9],
        Axis::Pan => [-0.6, 0.8, -0.2, 0.5],
    };
    vec![
        (400, values[0], true),
        (2_048, values[1], false),
        (3_001, values[2], true),
        (4_489, values[3], false),
    ]
}

fn ending(axis: Axis, last_holds: bool) -> Vec<Point> {
    let values = match axis {
        Axis::Gain => [0.3, 0.9, 0.45],
        Axis::Pan => [-0.5, 0.7, 0.3],
    };
    vec![
        (480, values[0], false),
        (2_500, values[1], false),
        (4_000, values[2], last_holds),
    ]
}

fn on_frames(points: &[Point], rate: u32) -> Vec<Point> {
    points
        .iter()
        .map(|&(tick, value, hold)| (frame_of(tick, rate, &TEMPOS), f64::from(value as f32), hold))
        .collect()
}

fn target(axis: Axis, track: TrackId) -> Target {
    match axis {
        Axis::Gain => Target::Gain(track),
        Axis::Pan => Target::Pan(track),
    }
}

fn multipliers(axis: Axis, value: f32) -> [f32; 2] {
    let (gain, pan) = match axis {
        Axis::Gain => (value, MANUAL_PAN),
        Axis::Pan => (MANUAL_GAIN, value),
    };
    bus_target(f64::from(gain), f64::from(pan), true)
}

fn multiplier(axis: Axis, value: f32) -> [u32; 2] {
    multipliers(axis, value).map(f32::to_bits)
}

fn oracle(axis: Axis, frame_points: &[Point], frame: usize) -> [u32; 2] {
    let target = |end: i64| multipliers(axis, lane_oracle(frame_points, end) as f32);
    let period = frame as i64 / PERIOD;
    let now = target((period + 1) * PERIOD);
    if period == 0 {
        return now.map(f32::to_bits);
    }
    let before = target(period * PERIOD);
    let position = frame % PERIOD as usize;
    [0, 1].map(|side| ramp_step(before[side], now[side], position, PERIOD as usize).to_bits())
}

fn first_reader(point_frame: i64) -> usize {
    (PERIOD * ((point_frame - 1) / PERIOD)) as usize
}

fn heard(samples: &[f32], frame: usize) -> [u32; 2] {
    [
        samples[2 * frame].to_bits(),
        samples[2 * frame + 1].to_bits(),
    ]
}

fn export_lane(rate: u32, axis: Axis, points: &[Point], range: ExportRange) -> Vec<f32> {
    let frames = clip_frames(rate);
    let mut studio = Studio::new();
    let asset = studio.float("ones.wav", &constant_stereo(1.0, 1.0, frames), 2, rate);
    let track = studio.track();
    studio.mix(track, MANUAL_GAIN, MANUAL_PAN, false, false);
    studio.clip(track, asset, 0, 0, frames as i64);
    let lane = points
        .iter()
        .map(|&(tick, value, hold)| lane_point(tick, value, hold))
        .collect();
    add_lane(&mut studio, target(axis, track), lane);
    let settings = ExportSettings {
        rate: ExportRate::Hz(rate),
        range,
        ..float_settings()
    };
    let mut bytes = Vec::new();
    export_project(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        rate,
        &settings,
        &mut bytes,
    )
    .unwrap();
    let (spec, samples) = decode(&bytes);
    assert_eq!((spec.channels, spec.sample_rate), (2, rate));
    samples
}

fn whole(rate: u32, axis: Axis, points: &[Point]) -> Vec<f32> {
    export_lane(rate, axis, points, ExportRange::Arrangement)
}

#[test]
fn an_exported_gain_or_pan_lane_is_heard_frame_for_frame_with_hold_steps_and_linear_ramps() {
    for rate in RATES {
        for axis in AXES {
            let points = staircase(axis);
            let frame_points = on_frames(&points, rate);
            let samples = whole(rate, axis, &points);
            for frame in audible(rate) {
                assert_eq!(
                    heard(&samples, frame),
                    oracle(axis, &frame_points, frame),
                    "{rate} {axis:?} frame {frame}"
                );
            }
        }
    }
}

#[test]
fn a_hold_point_rises_over_the_first_period_that_reads_the_next_point_and_is_flat_until_then() {
    for rate in RATES {
        for axis in AXES {
            let points = staircase(axis);
            let frame_points = on_frames(&points, rate);
            let samples = whole(rate, axis, &points);
            for (index, pair) in frame_points.windows(2).enumerate() {
                let (&(from, value, hold), &(next, _, _)) = (&pair[0], &pair[1]);
                if !hold {
                    continue;
                }
                let held = multiplier(axis, value as f32);
                let step = first_reader(next);
                assert!(
                    (next - PERIOD..next).contains(&(step as i64)),
                    "{rate} {axis:?} point at {next} steps at {step}"
                );
                assert_eq!(
                    heard(&samples, step - 1),
                    held,
                    "{rate} {axis:?} frame {}",
                    step - 1
                );
                assert_ne!(heard(&samples, step), held, "{rate} {axis:?} frame {step}");
                let flat_from = if index == 0 {
                    GUARD
                } else {
                    first_reader(from) + PERIOD as usize
                };
                for frame in flat_from..step {
                    assert_eq!(
                        heard(&samples, frame),
                        held,
                        "{rate} {axis:?} frame {frame}"
                    );
                }
                for frame in step..step + PERIOD as usize {
                    assert_eq!(
                        heard(&samples, frame),
                        oracle(axis, &frame_points, frame),
                        "{rate} {axis:?} rising frame {frame}"
                    );
                }
            }
        }
    }
}

#[test]
fn turning_the_first_hold_into_linear_changes_only_the_frames_between_its_period_and_the_next_step()
{
    for rate in RATES {
        for axis in AXES {
            let hold_points = staircase(axis);
            let mut linear_points = hold_points.clone();
            linear_points[0].2 = false;
            let frame_points = on_frames(&linear_points, rate);
            let held = whole(rate, axis, &hold_points);
            let ramped = whole(rate, axis, &linear_points);
            let first = on_frames(&hold_points, rate);
            let flat = (PERIOD * (first[0].0 / PERIOD)) as usize..first_reader(first[1].0);
            let differing = flat.start..flat.end + PERIOD as usize;
            for frame in audible(rate) {
                assert_eq!(
                    heard(&ramped, frame),
                    oracle(axis, &frame_points, frame),
                    "{rate} {axis:?} linear frame {frame}"
                );
                if !differing.contains(&frame) {
                    assert_eq!(
                        heard(&held, frame),
                        heard(&ramped, frame),
                        "{rate} {axis:?} frame {frame}"
                    );
                }
            }
            let values = |samples: &[f32], frames: &Range<usize>| -> BTreeSet<[u32; 2]> {
                frames.clone().map(|frame| heard(samples, frame)).collect()
            };
            assert_eq!(values(&held, &flat).len(), 1, "{rate} {axis:?} hold");
            assert!(
                values(&ramped, &differing).len() >= 2,
                "{rate} {axis:?} linear"
            );
        }
    }
}

#[test]
fn the_last_point_value_is_held_after_it_whatever_its_shape() {
    for rate in RATES {
        for axis in AXES {
            let hold_last = ending(axis, true);
            let linear_last = ending(axis, false);
            let frame_points = on_frames(&hold_last, rate);
            let held = whole(rate, axis, &hold_last);
            let ramped = whole(rate, axis, &linear_last);
            let &(last, value, _) = frame_points.last().unwrap();
            let end = multiplier(axis, value as f32);
            let step = first_reader(last);
            assert_ne!(
                heard(&held, step - 1),
                end,
                "{rate} {axis:?} frame {}",
                step - 1
            );
            for frame in audible(rate) {
                assert_eq!(
                    heard(&held, frame),
                    heard(&ramped, frame),
                    "{rate} {axis:?} frame {frame}"
                );
                assert_eq!(
                    heard(&held, frame),
                    oracle(axis, &frame_points, frame),
                    "{rate} {axis:?} frame {frame}"
                );
                if frame >= step + PERIOD as usize {
                    assert_eq!(heard(&held, frame), end, "{rate} {axis:?} frame {frame}");
                }
            }
        }
    }
}

#[test]
fn a_range_starting_inside_a_hold_segment_matches_the_same_frames_of_the_whole_export() {
    let (from, to) = (3_500, 5_000);
    for rate in RATES {
        for axis in AXES {
            let points = staircase(axis);
            let start = frame_of(from, rate, &TEMPOS) as usize;
            assert_ne!(start % PERIOD as usize, 0);
            let frame_points = on_frames(&points, rate);
            let (hold_from, hold_to) = (frame_points[2].0 as usize, frame_points[3].0 as usize);
            assert!((hold_from..hold_to).contains(&start));
            let full = whole(rate, axis, &points);
            let ranged = export_lane(
                rate,
                axis,
                &points,
                ExportRange::Ticks(Tick(from)..Tick(to)),
            );
            let end = frame_of(to, rate, &TEMPOS) as usize;
            assert!(end <= audible(rate).end);
            assert_eq!(ranged.len() / 2, end - start);
            for frame in 0..end - start {
                assert_eq!(
                    heard(&ranged, frame),
                    heard(&full, start + frame),
                    "{rate} {axis:?} frame {frame} of the range"
                );
            }
            assert_eq!(
                heard(&ranged, 0),
                multiplier(axis, frame_points[2].1 as f32)
            );
        }
    }
}
