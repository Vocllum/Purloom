mod compile_common;
mod export_common;
mod instrument_common;

use std::collections::BTreeSet;
use std::ops::Range;

use compile_common::{constant_stereo, Studio, BUDGET};
use export_common::decode;
use instrument_common::{add_lane, frame_of, lane_oracle, lane_point, param, ramp_step, set_tempo};
use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat, WavSpec};
use purloom_core::Target;
use purloom_engine::{
    audible_errors, bus_target, export_project, ExportRate, ExportReport, ExportSettings,
    ModuleRegistry,
};

const RATES: [u32; 2] = [44_100, 48_000];
const GUARD: usize = 256;
const PERIOD: i64 = 32;
const MANUAL_GAIN: f32 = 0.8;
const MANUAL_PAN: f32 = -0.25;
const DEVICE_BASE: f64 = 0.75;
const INITIAL_MILLI_BPM: u32 = 120_000;
const BUS_VALUES: [(Slot, [f64; 4]); 2] = [
    (Slot::Gain, [0.2, 0.95, 0.5, 0.9]),
    (Slot::Pan, [-0.6, 0.8, -0.2, 0.5]),
];

type Point = (i64, f64, bool);
type Lanes = Vec<(Slot, Vec<Point>)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Gain,
    Pan,
    Device,
}

struct Scene {
    rate: u32,
    frames: usize,
    format: OutputFormat,
    tempos: Vec<(i64, u32)>,
    device: bool,
    lanes: Lanes,
}

impl Scene {
    fn new(rate: u32, seconds: usize) -> Self {
        Self {
            rate,
            frames: seconds * rate as usize,
            format: OutputFormat::Float32,
            tempos: vec![(0, INITIAL_MILLI_BPM)],
            device: false,
            lanes: Vec::new(),
        }
    }

    fn with(mut self, slot: Slot, points: Vec<Point>) -> Self {
        self.lanes.push((slot, points));
        self
    }

    fn audible(&self) -> Range<usize> {
        GUARD..self.frames - GUARD
    }

    fn frame_of(&self, tick: i64) -> i64 {
        frame_of(tick, self.rate, &self.tempos)
    }

    fn on_frames(&self) -> Lanes {
        self.lanes
            .iter()
            .map(|(slot, points)| (*slot, self.points_on_frames(points)))
            .collect()
    }

    fn points_on_frames(&self, points: &[Point]) -> Vec<Point> {
        points
            .iter()
            .map(|&(tick, value, hold)| (self.frame_of(tick), f64::from(value as f32), hold))
            .collect()
    }
}

struct Heard {
    spec: WavSpec,
    samples: Vec<f32>,
    report: ExportReport,
    heard_errors: usize,
}

impl Heard {
    fn at(&self, frame: usize) -> [u32; 2] {
        [
            self.samples[2 * frame].to_bits(),
            self.samples[2 * frame + 1].to_bits(),
        ]
    }
}

fn export(scene: &Scene) -> Heard {
    let rate = scene.rate;
    let mut studio = Studio::new();
    let asset = studio.float(
        "ones.wav",
        &constant_stereo(1.0, 1.0, scene.frames),
        2,
        rate,
    );
    let track = studio.track();
    studio.mix(track, MANUAL_GAIN, MANUAL_PAN, false, false);
    studio.clip(track, asset, 0, 0, scene.frames as i64);
    let device = scene
        .device
        .then(|| studio.device(track, "purloom.gain", 1, true, &[("gain_db", DEVICE_BASE)]));
    if scene.tempos.len() > 1 {
        set_tempo(&mut studio, scene.tempos[0].1, &scene.tempos[1..]);
    }
    for (slot, points) in &scene.lanes {
        let target = match slot {
            Slot::Gain => Target::Gain(track),
            Slot::Pan => Target::Pan(track),
            Slot::Device => param(device.expect("a device lane needs the device"), "gain_db"),
        };
        let lane = points
            .iter()
            .map(|&(tick, value, hold)| lane_point(tick, value, hold))
            .collect();
        add_lane(&mut studio, target, lane);
    }
    let settings = ExportSettings {
        rate: ExportRate::Hz(rate),
        format: scene.format,
        dither: Some(Dither::None),
        ..ExportSettings::default()
    };
    let mut bytes = Vec::new();
    let report = export_project(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        rate,
        &settings,
        &mut bytes,
    )
    .unwrap();
    let heard_errors = audible_errors(&studio.project, &report.diagnostics).len();
    let (spec, samples) = decode(&bytes);
    assert_eq!((spec.channels, spec.sample_rate), (2, rate));
    Heard {
        spec,
        samples,
        report,
        heard_errors,
    }
}

fn assert_clean(label: &str, heard: &Heard) {
    assert!(
        heard.report.diagnostics.is_empty(),
        "{label} {:?}",
        heard.report.diagnostics
    );
    assert_eq!(heard.heard_errors, 0, "{label}");
    assert_eq!(heard.report.clipped, 0, "{label}");
}

fn sample_format(format: OutputFormat) -> SampleFormat {
    match format {
        OutputFormat::Pcm16 => SampleFormat::Int16,
        OutputFormat::Pcm24 => SampleFormat::Int24,
        OutputFormat::Float32 => SampleFormat::Float32,
    }
}

fn read_back(format: OutputFormat, value: f32) -> f32 {
    let scale = match format {
        OutputFormat::Pcm16 => 32_768.0,
        OutputFormat::Pcm24 => 8_388_608.0,
        OutputFormat::Float32 => return value,
    };
    let code = (f64::from(value) * scale)
        .round_ties_even()
        .clamp(-scale, scale - 1.0);
    code as f32 / scale as f32
}

fn read_back_bits(format: OutputFormat, bits: [u32; 2]) -> [u32; 2] {
    bits.map(|bits| read_back(format, f32::from_bits(bits)).to_bits())
}

fn multipliers(gain: f32, pan: f32) -> [f32; 2] {
    bus_target(f64::from(gain), f64::from(pan), true)
}

fn multiplier(gain: f32, pan: f32) -> [u32; 2] {
    multipliers(gain, pan).map(f32::to_bits)
}

fn lane_value(lanes: &Lanes, slot: Slot, end: i64) -> Option<f32> {
    let (_, points) = lanes.iter().find(|(candidate, _)| *candidate == slot)?;
    Some(lane_oracle(points, end) as f32)
}

fn bus_bits(lanes: &Lanes, frame: usize, replaced: Option<(Slot, f32)>) -> [u32; 2] {
    let target = |end: i64| {
        let value = |slot: Slot, manual: f32| match replaced {
            Some((target, held)) if target == slot => held,
            _ => lane_value(lanes, slot, end).unwrap_or(manual),
        };
        multipliers(value(Slot::Gain, MANUAL_GAIN), value(Slot::Pan, MANUAL_PAN))
    };
    let period = frame as i64 / PERIOD;
    let now = target((period + 1) * PERIOD);
    if period == 0 {
        return now.map(f32::to_bits);
    }
    let before = target(period * PERIOD);
    let position = frame % PERIOD as usize;
    [0, 1].map(|side| ramp_step(before[side], now[side], position, PERIOD as usize).to_bits())
}

fn oracle(lanes: &Lanes, frame: usize) -> [u32; 2] {
    bus_bits(lanes, frame, None)
}

fn first_reader(point_frame: i64) -> usize {
    (PERIOD * ((point_frame - 1) / PERIOD)) as usize
}

fn period_start(point_frame: i64) -> usize {
    (PERIOD * (point_frame / PERIOD)) as usize
}

fn staircase(values: [f64; 4]) -> Vec<Point> {
    vec![
        (400, values[0], true),
        (2_048, values[1], false),
        (3_001, values[2], true),
        (4_489, values[3], false),
    ]
}

#[test]
fn the_quantise_oracle_reads_back_exactly_what_the_wav_encoder_writes() {
    let ties = [0.5_f32, 1.5, 2.5, 3.5, 4.5, -2.5, -3.5];
    for format in [OutputFormat::Pcm16, OutputFormat::Pcm24] {
        let scale = if format == OutputFormat::Pcm16 {
            32_768.0
        } else {
            8_388_608.0
        };
        let mut values = vec![
            0.0_f32,
            0.2,
            0.3,
            0.45,
            0.5,
            0.55,
            0.7,
            0.8,
            0.95,
            0.999_9,
            1.0,
            -1.0,
            1.5,
            -1.5,
            0.123_456_79,
        ];
        values.extend(ties.iter().map(|tie| tie / scale));
        for (slot, lane_values) in BUS_VALUES {
            for value in lane_values {
                let (gain, pan) = match slot {
                    Slot::Gain => (value as f32, MANUAL_PAN),
                    _ => (MANUAL_GAIN, value as f32),
                };
                values.extend(bus_target(f64::from(gain), f64::from(pan), true));
            }
        }
        let bytes = encode_wav(&values, 1, 48_000, format, Dither::None).unwrap();
        let (spec, decoded) = decode(&bytes);
        assert_eq!(spec.format, sample_format(format), "{format:?}");
        assert_eq!(decoded.len(), values.len(), "{format:?}");
        for (value, heard) in values.iter().zip(&decoded) {
            assert_eq!(
                heard.to_bits(),
                read_back(format, *value).to_bits(),
                "{format:?} value {value}"
            );
        }
    }
}

#[test]
fn an_exported_pcm_gain_or_pan_lane_is_heard_as_the_quantised_multiplier_frame_for_frame() {
    for format in [OutputFormat::Pcm16, OutputFormat::Pcm24] {
        for rate in RATES {
            for (slot, values) in BUS_VALUES {
                let mut scene = Scene::new(rate, 3).with(slot, staircase(values));
                scene.format = format;
                let label = format!("{format:?} {rate} {slot:?}");
                let heard = export(&scene);
                assert_eq!(
                    (
                        heard.spec.channels,
                        heard.spec.sample_rate,
                        heard.spec.format
                    ),
                    (2, rate, sample_format(format)),
                    "{label}"
                );
                assert_eq!(heard.report.rate, rate, "{label}");
                assert_eq!(heard.report.frames, scene.frames as u64, "{label}");
                assert_clean(&label, &heard);
                let lanes = scene.on_frames();
                for frame in scene.audible() {
                    assert_eq!(
                        heard.at(frame),
                        read_back_bits(format, oracle(&lanes, frame)),
                        "{label} frame {frame}"
                    );
                }
            }
        }
    }
}

const TEMPO_MAP: [(i64, u32); 4] = [
    (0, 120_000),
    (1_000, 90_000),
    (3_500, 150_000),
    (5_200, 100_000),
];
const TEMPO_VALUES: [(Slot, [f64; 6]); 2] = [
    (Slot::Gain, [0.2, 0.9, 0.35, 0.8, 0.5, 0.95]),
    (Slot::Pan, [-0.6, 0.8, -0.2, 0.5, -0.4, 0.7]),
];

fn tempo_points(values: [f64; 6]) -> Vec<Point> {
    vec![
        (1_300, values[0], true),
        (2_700, values[1], false),
        (3_100, values[2], true),
        (4_300, values[3], false),
        (5_200, values[4], true),
        (6_100, values[5], false),
    ]
}

fn tempo_scene(rate: u32, slot: Slot, values: [f64; 6]) -> Scene {
    let mut scene = Scene::new(rate, 4).with(slot, tempo_points(values));
    scene.tempos = TEMPO_MAP.to_vec();
    scene
}

fn held_bits(slot: Slot, value: f64) -> [u32; 2] {
    bus_bits(&Vec::new(), 0, Some((slot, value as f32)))
}

#[test]
fn the_tempo_map_scene_changes_tempo_before_inside_and_on_lane_points_with_fractional_frames_per_tick(
) {
    let ticks: Vec<i64> = tempo_points(TEMPO_VALUES[0].1)
        .iter()
        .map(|point| point.0)
        .collect();
    let changes: Vec<i64> = TEMPO_MAP[1..].iter().map(|change| change.0).collect();
    assert!(changes[0] < ticks[0]);
    assert!(ticks[2] < changes[1] && changes[1] < ticks[3]);
    assert!(changes.contains(&ticks[4]));
    for rate in RATES {
        let scene = tempo_scene(rate, Slot::Gain, TEMPO_VALUES[0].1);
        let widths: BTreeSet<i64> = (ticks[0]..ticks[0] + 30)
            .map(|tick| scene.frame_of(tick + 1) - scene.frame_of(tick))
            .collect();
        assert_eq!(widths.len(), 2, "{rate} frames per tick between {widths:?}");
        for frame in scene.points_on_frames(&tempo_points(TEMPO_VALUES[0].1)) {
            let guard = GUARD as i64 + PERIOD;
            assert!(
                (guard..scene.frames as i64 - guard).contains(&frame.0),
                "{rate} point at frame {}",
                frame.0
            );
        }
    }
}

#[test]
fn a_gain_or_pan_lane_under_a_tempo_map_is_heard_frame_for_frame() {
    for rate in RATES {
        for (slot, values) in TEMPO_VALUES {
            let scene = tempo_scene(rate, slot, values);
            let label = format!("{rate} {slot:?}");
            let heard = export(&scene);
            assert_clean(&label, &heard);
            let lanes = scene.on_frames();
            for frame in scene.audible() {
                assert_eq!(
                    heard.at(frame),
                    oracle(&lanes, frame),
                    "{label} frame {frame}"
                );
            }
        }
    }
}

#[test]
fn under_a_tempo_map_each_hold_rises_in_the_period_before_its_next_point_and_is_flat_until_then() {
    for rate in RATES {
        for (slot, values) in TEMPO_VALUES {
            let scene = tempo_scene(rate, slot, values);
            let heard = export(&scene);
            let frame_points = scene.points_on_frames(&tempo_points(values));
            for (index, pair) in frame_points.windows(2).enumerate() {
                let (&(from, value, hold), &(next, _, _)) = (&pair[0], &pair[1]);
                if !hold {
                    continue;
                }
                let label = format!("{rate} {slot:?} hold at frame {from}");
                let held = held_bits(slot, value);
                let step = first_reader(next);
                assert!(
                    (next - PERIOD..next).contains(&(step as i64)),
                    "{label} next {next} steps at {step}"
                );
                assert_eq!(heard.at(step - 1), held, "{label} frame {}", step - 1);
                assert_ne!(heard.at(step), held, "{label} frame {step}");
                let flat_from = if index == 0 {
                    GUARD
                } else {
                    first_reader(from) + PERIOD as usize
                };
                for frame in flat_from..step {
                    assert_eq!(heard.at(frame), held, "{label} frame {frame}");
                }
            }
        }
    }
}

const DUAL_HOLDS: [(bool, bool); 3] = [(true, false), (false, true), (true, true)];

fn dual_scene(rate: u32, gain_holds: bool, pan_holds: bool) -> Scene {
    Scene::new(rate, 3)
        .with(
            Slot::Gain,
            vec![(900, 0.30, gain_holds), (2_300, 0.85, false)],
        )
        .with(
            Slot::Pan,
            vec![(1_100, -0.70, pan_holds), (2_900, 0.60, false)],
        )
}

#[test]
fn a_gain_lane_and_a_pan_lane_on_one_track_are_heard_frame_for_frame_in_every_hold_combination() {
    for rate in RATES {
        for (gain_holds, pan_holds) in DUAL_HOLDS {
            let scene = dual_scene(rate, gain_holds, pan_holds);
            let label = format!("{rate} gain holds {gain_holds} pan holds {pan_holds}");
            let heard = export(&scene);
            assert_clean(&label, &heard);
            let lanes = scene.on_frames();
            for frame in scene.audible() {
                assert_eq!(
                    heard.at(frame),
                    oracle(&lanes, frame),
                    "{label} frame {frame}"
                );
            }
        }
    }
}

#[test]
fn each_hold_lane_of_one_track_rises_in_its_own_period_whatever_the_other_lane_does() {
    for rate in RATES {
        for (gain_holds, pan_holds) in DUAL_HOLDS {
            let scene = dual_scene(rate, gain_holds, pan_holds);
            let heard = export(&scene);
            let lanes = scene.on_frames();
            for (slot, points) in &lanes {
                let (&(_, value, hold), &(next, _, _)) = (&points[0], &points[1]);
                if !hold {
                    continue;
                }
                let label =
                    format!("{rate} {slot:?} holds, gain holds {gain_holds} pan holds {pan_holds}");
                let step = first_reader(next);
                assert!(
                    (next - PERIOD..next).contains(&(step as i64)),
                    "{label} next {next} steps at {step}"
                );
                let held = |frame: usize| bus_bits(&lanes, frame, Some((*slot, value as f32)));
                assert_eq!(
                    heard.at(step - 1),
                    held(step - 1),
                    "{label} frame {}",
                    step - 1
                );
                assert_ne!(heard.at(step), held(step), "{label} frame {step}");
                for frame in GUARD..step {
                    assert_eq!(heard.at(frame), held(frame), "{label} frame {frame}");
                }
            }
        }
    }
}

#[test]
fn two_hold_lanes_on_one_track_change_the_multiplier_once_each_in_their_own_periods() {
    for rate in RATES {
        let scene = dual_scene(rate, true, true);
        let heard = export(&scene);
        assert_clean(&format!("{rate}"), &heard);
        let lanes = scene.on_frames();
        let value = |lane: usize, point: usize| lanes[lane].1[point].1 as f32;
        let step_of = |lane: usize| first_reader(lanes[lane].1[1].0);
        let (step_gain, step_pan) = (step_of(0), step_of(1));
        for (lane, step) in [(0, step_gain), (1, step_pan)] {
            let next = lanes[lane].1[1].0;
            assert!(
                (next - PERIOD..next).contains(&(step as i64)),
                "{rate} lane {lane} next {next} steps at {step}"
            );
        }
        assert!(step_gain.abs_diff(step_pan) >= 2 * PERIOD as usize);
        let before = multiplier(value(0, 0), value(1, 0));
        let after = multiplier(value(0, 1), value(1, 1));
        let middle = if step_gain < step_pan {
            multiplier(value(0, 1), value(1, 0))
        } else {
            multiplier(value(0, 0), value(1, 1))
        };
        assert_eq!(BTreeSet::from([before, middle, after]).len(), 3);
        let (first, second) = (step_gain.min(step_pan), step_gain.max(step_pan));
        let period = PERIOD as usize;
        let rise = |from: [u32; 2], to: [u32; 2], frame: usize| -> [u32; 2] {
            [0, 1].map(|side| {
                let (from, to) = (f32::from_bits(from[side]), f32::from_bits(to[side]));
                ramp_step(from, to, frame % period, period).to_bits()
            })
        };
        for frame in scene.audible() {
            let expected = if frame < first {
                before
            } else if frame < first + period {
                rise(before, middle, frame)
            } else if frame < second {
                middle
            } else if frame < second + period {
                rise(middle, after, frame)
            } else {
                after
            };
            assert_eq!(
                heard.at(frame),
                expected,
                "{rate} frame {frame}, gain steps at {step_gain}, pan steps at {step_pan}"
            );
        }
    }
}

const DEVICE_VALUES: [f64; 4] = [0.72, 0.80, 0.74, 0.78];

fn device_staircase(first_holds: bool) -> Vec<Point> {
    let mut points = staircase(DEVICE_VALUES);
    points[0].2 = first_holds;
    points
}

fn device_ending(last_holds: bool) -> Vec<Point> {
    vec![
        (480, 0.72, false),
        (2_500, 0.80, false),
        (4_000, 0.75, last_holds),
    ]
}

fn device_export(rate: u32, points: Vec<Point>) -> Heard {
    let mut scene = Scene::new(rate, 3).with(Slot::Device, points);
    scene.device = true;
    export(&scene)
}

fn device_reference(rate: u32, value: f64) -> Heard {
    device_export(rate, vec![(400, value, false)])
}

fn device_frames(rate: u32, points: &[Point]) -> Vec<Point> {
    Scene::new(rate, 3).points_on_frames(points)
}

#[test]
fn a_device_parameter_lane_holds_each_hold_point_bit_for_bit_until_the_period_before_the_next_point(
) {
    for rate in RATES {
        let points = device_staircase(true);
        let frame_points = device_frames(rate, &points);
        let heard = device_export(rate, points);
        assert_clean(&format!("{rate}"), &heard);
        let end = heard.samples.len() / 2 - GUARD;
        for (index, pair) in frame_points.windows(2).enumerate() {
            let (&(from, value, hold), &(next, _, _)) = (&pair[0], &pair[1]);
            if !hold {
                continue;
            }
            let label = format!("{rate} hold at frame {from}");
            let reference = device_reference(rate, value);
            assert_clean(&label, &reference);
            assert_eq!(heard.samples.len(), reference.samples.len(), "{label}");
            let start = if index == 0 {
                GUARD
            } else {
                first_reader(from) + PERIOD as usize
            };
            let step = first_reader(next);
            assert!(
                (next - PERIOD..next).contains(&(step as i64)),
                "{label} next {next} steps at {step}"
            );
            assert!(f32::from_bits(reference.at(step)[0]) > 0.05, "{label}");
            for frame in start..step {
                assert_eq!(
                    heard.at(frame),
                    reference.at(frame),
                    "{label} frame {frame}"
                );
            }
            let first_different =
                (start..end).find(|&frame| heard.at(frame) != reference.at(frame));
            assert_eq!(first_different, Some(step), "{label} next {next}");
        }
    }
}

#[test]
fn turning_the_first_hold_of_a_device_lane_into_linear_changes_only_the_frames_between_its_period_and_the_next_step(
) {
    for rate in RATES {
        let held = device_export(rate, device_staircase(true));
        let ramped = device_export(rate, device_staircase(false));
        assert_clean(&format!("{rate} hold"), &held);
        assert_clean(&format!("{rate} linear"), &ramped);
        let frame_points = device_frames(rate, &device_staircase(true));
        let flat = period_start(frame_points[0].0)..first_reader(frame_points[1].0);
        let differing = flat.start..flat.end + PERIOD as usize;
        assert_eq!(held.samples.len(), ramped.samples.len(), "{rate}");
        for frame in 0..held.samples.len() / 2 {
            if !differing.contains(&frame) {
                assert_eq!(held.at(frame), ramped.at(frame), "{rate} frame {frame}");
            }
        }
        let values = |heard: &Heard, frames: &Range<usize>| -> BTreeSet<[u32; 2]> {
            frames.clone().map(|frame| heard.at(frame)).collect()
        };
        assert_eq!(values(&held, &flat).len(), 1, "{rate} hold in {flat:?}");
        assert!(
            values(&ramped, &differing).len() >= 2,
            "{rate} linear in {differing:?}"
        );
    }
}

#[test]
fn the_last_point_of_a_device_lane_is_held_after_it_whatever_its_shape() {
    for rate in RATES {
        let held = device_export(rate, device_ending(true));
        let ramped = device_export(rate, device_ending(false));
        assert_clean(&format!("{rate} hold"), &held);
        assert_clean(&format!("{rate} linear"), &ramped);
        let frame_points = device_frames(rate, &device_ending(true));
        let &(last, value, _) = frame_points.last().unwrap();
        let reference = device_reference(rate, value);
        let step = first_reader(last);
        assert_eq!(held.samples.len(), ramped.samples.len(), "{rate}");
        assert_eq!(held.samples.len(), reference.samples.len(), "{rate}");
        assert_ne!(
            held.at(step - 1),
            reference.at(step - 1),
            "{rate} frame {}",
            step - 1
        );
        for frame in 0..held.samples.len() / 2 {
            assert_eq!(held.at(frame), ramped.at(frame), "{rate} frame {frame}");
            if frame >= step + PERIOD as usize && frame < held.samples.len() / 2 - GUARD {
                assert_eq!(held.at(frame), reference.at(frame), "{rate} frame {frame}");
            }
        }
    }
}

const SHORT_RATE: u32 = 48_000;
const SHORT_FRAMES_PER_TICK: i64 = 25;
const SHORT_ANCHOR_TICK: i64 = 40;
const SHORT_FIRST_TICK: i64 = 100;

fn short_scene(slot: Slot, tick: i64) -> Scene {
    let [anchor, held, next] = match slot {
        Slot::Gain => [0.30, 0.90, 0.50],
        _ => [-0.60, 0.80, -0.20],
    };
    Scene::new(SHORT_RATE, 1).with(
        slot,
        vec![
            (SHORT_ANCHOR_TICK, anchor, false),
            (tick, held, true),
            (tick + 1, next, false),
        ],
    )
}

fn short_hold_sweep(slot: Slot) {
    let mut heard_residues = BTreeSet::new();
    let mut missed_residues = BTreeSet::new();
    for tick in SHORT_FIRST_TICK..SHORT_FIRST_TICK + PERIOD {
        let scene = short_scene(slot, tick);
        let label = format!("{SHORT_RATE} {slot:?} tick {tick}");
        let heard = export(&scene);
        assert_clean(&label, &heard);
        let lanes = scene.on_frames();
        for frame in scene.audible() {
            assert_eq!(
                heard.at(frame),
                oracle(&lanes, frame),
                "{label} frame {frame}"
            );
        }
        let (from, value) = (lanes[0].1[1].0, lanes[0].1[1].1);
        let next = lanes[0].1[2].0;
        assert_eq!(next - from, SHORT_FRAMES_PER_TICK, "{label}");
        let held = held_bits(slot, value);
        let frames_heard: Vec<usize> = scene
            .audible()
            .filter(|&frame| heard.at(frame) == held)
            .collect();
        let multiple = (from..next).find(|frame| frame % PERIOD == 0);
        match multiple {
            Some(m) => assert_eq!(
                frames_heard,
                vec![(m - 1) as usize],
                "{label} frames {from}..{next} the ramp reaches the hold at {m}"
            ),
            None => assert!(
                frames_heard.is_empty(),
                "{label} frames {from}..{next} heard at {frames_heard:?}"
            ),
        }
        let residues = if multiple.is_some() {
            &mut heard_residues
        } else {
            &mut missed_residues
        };
        residues.insert(from % PERIOD);
    }
    let expected_heard: BTreeSet<i64> = std::iter::once(0).chain(8..PERIOD).collect();
    assert_eq!(heard_residues, expected_heard, "{slot:?} heard residues");
    assert_eq!(heard_residues.len(), 25, "{slot:?}");
    assert_eq!(
        missed_residues,
        (1..8).collect::<BTreeSet<i64>>(),
        "{slot:?} missed residues"
    );
    assert_eq!(missed_residues.len(), 7, "{slot:?}");
}

#[test]
fn a_gain_hold_shorter_than_a_control_period_is_heard_only_when_a_period_end_falls_inside_it() {
    short_hold_sweep(Slot::Gain);
}

#[test]
fn a_pan_hold_shorter_than_a_control_period_is_heard_only_when_a_period_end_falls_inside_it() {
    short_hold_sweep(Slot::Pan);
}
