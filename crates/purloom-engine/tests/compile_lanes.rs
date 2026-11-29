mod compile_common;
mod instrument_common;

use std::sync::{Mutex, MutexGuard};

use compile_common::{samples, Studio};
use instrument_common::{
    add_lane, compiled, frame_of, hand_synth, lane_oracle, lane_point, math_probe, param, set_tempo,
};
use purloom_core::{Command, Exposed, ParamKey, Target, Tick, MAX_TIME};
use purloom_devices::testing::tap_reader;
use purloom_engine::{
    compile_lanes, Diagnostic, DiagnosticKind, LaneTable, PlanPoint, Severity, Subject,
};

static TAPS: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    TAPS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

const POINTS: [(i64, f64, bool); 5] = [
    (0, 0.10, false),
    (960, 0.90, true),
    (1_920, 0.30, false),
    (3_840, 1.00, false),
    (4_800, 0.25, false),
];

fn expected_points(rate: u32, tempos: &[(i64, u32)]) -> Vec<(i64, f64, bool)> {
    POINTS
        .iter()
        .map(|&(tick, value, hold)| (frame_of(tick, rate, tempos), f64::from(value as f32), hold))
        .collect()
}

fn lane_points() -> Vec<purloom_core::LanePoint> {
    POINTS
        .iter()
        .map(|&(tick, value, hold)| lane_point(tick, value, hold))
        .collect()
}

fn warning(subject: Subject, kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(subject, kind)
}

fn level(tapped: f32) -> f64 {
    (f64::from(tapped) + 16.0) / 32.0
}

#[test]
fn tables_hold_the_frames_values_and_holds_of_the_lane() {
    let _serial = serial();
    let changed = [(0, 120_000), (1_500, 90_000)];
    for tempos in [&changed[..1], &changed[..]] {
        for rate in [44_100, 48_000, 96_000] {
            let mut studio = Studio::new();
            let track = studio.track();
            set_tempo(&mut studio, tempos[0].1, &tempos[1..]);
            let probe = math_probe(&mut studio, track);
            add_lane(&mut studio, param(probe.math, "a"), lane_points());
            let built = compiled(&studio, rate);
            let handle = &built.live[&track.0];
            let rates = studio.project.tempo_map().at_rate(rate).unwrap();
            let plan = compile_lanes(&studio.project, &rates, track, handle);
            assert!(plan.diagnostics.is_empty() && plan.bus == [None, None]);
            let slot = handle.map.slot(probe.math.0, "a").unwrap();
            let want: Vec<PlanPoint> = expected_points(rate, tempos)
                .iter()
                .map(|&(frame, value, hold)| PlanPoint {
                    frame,
                    value: value as f32,
                    hold,
                    curve: if hold {
                        purloom_engine::PlanCurve::Hold
                    } else {
                        purloom_engine::PlanCurve::Linear
                    },
                })
                .collect();
            assert_eq!(
                plan.params,
                [(
                    slot,
                    LaneTable {
                        points: want.into()
                    }
                )]
            );
        }
    }
}

#[test]
fn the_tap_reads_the_lane_at_the_end_of_every_period() {
    let _serial = serial();
    let tempos = [(0, 120_000), (1_500, 90_000)];
    for rate in [44_100, 48_000, 96_000] {
        let mut studio = Studio::new();
        let track = studio.track();
        set_tempo(&mut studio, tempos[0].1, &tempos[1..]);
        let probe = math_probe(&mut studio, track);
        let lane = add_lane(&mut studio, param(probe.math, "a"), lane_points());
        let built = compiled(&studio, rate);
        let reader = tap_reader(probe.tap.0, 0).unwrap();
        samples(built, rate, 0, u64::from(rate) * 3, 480);
        let points = expected_points(rate, &tempos);
        let rates = studio.project.tempo_map().at_rate(rate).unwrap();
        let reference = studio.project.lane(lane).unwrap();
        let heard = reader.samples();
        assert!(heard.len() > 4_000);
        for sample in &heard {
            let frame = sample.grid + 32;
            let wanted = lane_oracle(&points, frame);
            let seen = level(sample.to);
            assert!((seen - wanted).abs() <= 1e-6, "{rate} {sample:?} {wanted}");
            let tick = rates.tick_at(frame);
            let (before, after) = (
                reference.value_at(tick).unwrap(),
                reference.value_at(Tick(tick.0 + 1)).unwrap(),
            );
            let (low, high) = (before.min(after), before.max(after));
            assert!(
                seen >= low - 1e-4 && seen <= high + 1e-4,
                "{rate} {sample:?} between {low} and {high}"
            );
        }
    }
}

#[test]
fn a_stopped_engine_follows_the_frozen_playhead() {
    let _serial = serial();
    let rate = 48_000;
    let mut studio = Studio::new();
    let track = studio.track();
    let probe = math_probe(&mut studio, track);
    add_lane(&mut studio, param(probe.math, "a"), lane_points());
    let built = compiled(&studio, rate);
    let reader = tap_reader(probe.tap.0, 0).unwrap();
    let from = frame_of(2_000, rate, &[(0, 120_000)]);
    let (mut engine, mut processor) =
        purloom_engine::Engine::new(purloom_engine::EngineConfig::new(rate), built.plan).unwrap();
    engine.seek(from).unwrap();
    processor.process(&mut vec![0.0; 6_000]);
    let points = expected_points(rate, &[(0, 120_000)]);
    let wanted = lane_oracle(&points, from);
    assert!(wanted > 0.32 && wanted < 0.34);
    let heard = reader.samples();
    assert!(heard.len() > 40);
    for sample in &heard {
        assert!((level(sample.to) - wanted).abs() <= 1e-6, "{sample:?}");
    }
}

#[test]
fn lane_ticks_that_share_a_frame_or_saturate_stay_in_the_table_and_play() {
    let _serial = serial();
    let ticks = [0, 1, 2, 3, 4, 960, MAX_TIME - 1, MAX_TIME];
    let values = [0.1, 0.9, 0.2, 0.8, 0.3, 0.7, 0.4, 0.6];
    for (rate, milli) in [(8_000, 999_000), (384_000, 10_000)] {
        let tempos = [(0, milli)];
        let mut studio = Studio::new();
        let track = studio.track();
        set_tempo(&mut studio, milli, &[]);
        let probe = math_probe(&mut studio, track);
        let points = ticks
            .iter()
            .zip(values)
            .map(|(&tick, value)| lane_point(tick, value, false))
            .collect();
        add_lane(&mut studio, param(probe.math, "a"), points);
        let built = compiled(&studio, rate);
        let rates = studio.project.tempo_map().at_rate(rate).unwrap();
        let plan = compile_lanes(&studio.project, &rates, track, &built.live[&track.0]);
        let frames: Vec<i64> = plan.params[0].1.points.iter().map(|p| p.frame).collect();
        let wanted: Vec<i64> = ticks.iter().map(|&t| frame_of(t, rate, &tempos)).collect();
        assert_eq!(frames, wanted);
        assert!(frames.windows(2).any(|pair| pair[0] == pair[1]));
        let reader = tap_reader(probe.tap.0, 0).unwrap();
        samples(built, rate, 0, 4_000, 480);
        let table: Vec<(i64, f64, bool)> = wanted
            .iter()
            .zip(values)
            .map(|(&frame, value)| (frame, f64::from(value as f32), false))
            .collect();
        let heard = reader.samples();
        assert!(heard.len() > 100);
        for sample in &heard {
            let expected = lane_oracle(&table, sample.grid + 32);
            let seen = level(sample.to);
            assert!((seen - expected).abs() <= 1e-6, "{rate} {sample:?}");
        }
    }
}

#[test]
fn dangling_not_live_and_conflicting_lanes_are_diagnosed() {
    let _serial = serial();
    let mut studio = Studio::new();
    let track = studio.track();
    let other = studio.track();
    let probe = math_probe(&mut studio, track);
    let hand = hand_synth(&mut studio, track, 4.0, 0.0, true);
    let spare = instrument_common::node(&mut studio, probe.suite, "purloom.math", &[]);
    let gain = studio.device(other, "purloom.gain", 1, true, &[]);
    studio.run(Command::SetDeviceEnabled {
        id: gain,
        enabled: false,
    });
    let exposed = Exposed {
        name: "level".into(),
        key: ParamKey::new("level").unwrap(),
        node: probe.math,
        target: ParamKey::new("a").unwrap(),
    };
    studio.run(Command::SetExposed {
        owner: probe.suite,
        exposed: vec![exposed],
    });
    let first = add_lane(&mut studio, param(probe.suite, "level"), lane_points());
    let second = add_lane(
        &mut studio,
        param(probe.math, "a"),
        vec![lane_point(0, 0.5, false)],
    );
    add_lane(
        &mut studio,
        param(hand.note, "voices"),
        vec![lane_point(0, 0.5, false)],
    );
    add_lane(
        &mut studio,
        param(gain, "gain_db"),
        vec![lane_point(0, 0.5, false)],
    );
    add_lane(
        &mut studio,
        param(spare, "a"),
        vec![lane_point(0, 0.5, false)],
    );
    studio.run(Command::RemoveNode { id: spare });
    add_lane(
        &mut studio,
        Target::Gain(track),
        vec![lane_point(0, 0.5, false)],
    );
    add_lane(
        &mut studio,
        Target::Gain(track),
        vec![lane_point(0, 0.7, false)],
    );
    let built = compiled(&studio, 48_000);
    let device = |id| Subject::Device(id);
    let mut lane_diagnostics: Vec<Diagnostic> = built
        .diagnostics
        .iter()
        .filter(|found| {
            matches!(
                found.kind,
                DiagnosticKind::DanglingTarget
                    | DiagnosticKind::LaneConflict
                    | DiagnosticKind::LaneNotLive
            )
        })
        .cloned()
        .collect();
    lane_diagnostics.sort_by_key(|found| (found.subject, found.kind.clone()));
    let mut expected = vec![
        warning(device(spare), DiagnosticKind::DanglingTarget),
        warning(device(probe.math), DiagnosticKind::LaneConflict),
        warning(device(hand.note), DiagnosticKind::LaneNotLive),
        warning(device(gain), DiagnosticKind::LaneNotLive),
        warning(Subject::Track(track), DiagnosticKind::LaneConflict),
    ];
    expected.sort_by_key(|found| (found.subject, found.kind.clone()));
    assert_eq!(lane_diagnostics, expected);
    assert!(lane_diagnostics
        .iter()
        .all(|found| found.severity == Severity::Warning));
    let handle = &built.live[&track.0];
    let rates = studio.project.tempo_map().at_rate(48_000).unwrap();
    let plan = compile_lanes(&studio.project, &rates, track, handle);
    let slot = handle.map.slot(probe.math.0, "a").unwrap();
    assert_eq!(plan.params.len(), 1);
    let (found, table) = &plan.params[0];
    assert_eq!(*found, slot);
    assert_eq!(table.points.len(), POINTS.len());
    assert!(first < second);
    assert!(plan.bus[0]
        .as_ref()
        .is_some_and(|table| table.points[0].value == 0.5));
    assert!(plan.bus[1].is_none());
}

#[test]
fn lanes_stay_on_the_bus_and_graph_of_their_own_track() {
    let _serial = serial();
    let rate = 48_000;
    let mut studio = Studio::new();
    let (first, second) = (studio.track(), studio.track());
    let (one, two) = (
        math_probe(&mut studio, first),
        math_probe(&mut studio, second),
    );
    add_lane(&mut studio, param(one.math, "a"), lane_points());
    let flat = vec![lane_point(0, 0.75, false)];
    add_lane(&mut studio, param(two.math, "a"), flat);
    add_lane(
        &mut studio,
        Target::Gain(second),
        vec![lane_point(0, 0.5, false)],
    );
    let built = compiled(&studio, rate);
    let rates = studio.project.tempo_map().at_rate(rate).unwrap();
    for (track, probe, count) in [(first, &one, 1), (second, &two, 1)] {
        let handle = &built.live[&track.0];
        let plan = compile_lanes(&studio.project, &rates, track, handle);
        assert_eq!(plan.params.len(), count);
        assert_eq!(
            plan.params[0].0,
            handle.map.slot(probe.math.0, "a").unwrap()
        );
        assert_eq!(plan.bus[0].is_some(), track == second);
    }
    let owners: Vec<(u64, bool)> = built
        .plan
        .buses()
        .iter()
        .map(|bus| (bus.id, bus.lanes.is_some()))
        .collect();
    assert_eq!(owners, [(first.0, false), (second.0, true)]);
    let (reader_one, reader_two) = (
        tap_reader(one.tap.0, 0).unwrap(),
        tap_reader(two.tap.0, 0).unwrap(),
    );
    samples(built, rate, 0, u64::from(rate), 480);
    let points = expected_points(rate, &[(0, 120_000)]);
    for sample in reader_one.samples() {
        let wanted = lane_oracle(&points, sample.grid + 32);
        assert!((level(sample.to) - wanted).abs() <= 1e-6);
    }
    for sample in reader_two.samples() {
        assert!((level(sample.to) - 0.75).abs() <= 1e-6);
    }
}

#[test]
fn a_device_with_a_dangling_binding_and_a_dangling_lane_is_reported_once() {
    let _serial = serial();
    let mut studio = Studio::new();
    let track = studio.track();
    let probe = math_probe(&mut studio, track);
    let exposed = Exposed {
        name: "level".into(),
        key: ParamKey::new("level").unwrap(),
        node: probe.math,
        target: ParamKey::new("a").unwrap(),
    };
    studio.run(Command::SetExposed {
        owner: probe.suite,
        exposed: vec![exposed],
    });
    add_lane(&mut studio, param(probe.suite, "level"), lane_points());
    let dangling = |built: &purloom_engine::Compiled| {
        let found = |found: &&Diagnostic| found.kind == DiagnosticKind::DanglingTarget;
        built.diagnostics.iter().filter(found).count()
    };
    assert_eq!(dangling(&compiled(&studio, 48_000)), 0);
    studio.run(Command::RemoveNode { id: probe.math });
    let built = compiled(&studio, 48_000);
    assert_eq!(dangling(&built), 1);
    let owner = Diagnostic::new(Subject::Device(probe.suite), DiagnosticKind::DanglingTarget);
    assert!(built.diagnostics.contains(&owner));
}

#[test]
fn segment_curve_compiles_and_evaluates_power_and_scurve_segments() {
    let _serial = serial();
    let mut studio = Studio::new();
    let track = studio.track();
    set_tempo(&mut studio, 120_000, &[]);
    let probe = math_probe(&mut studio, track);
    let target = param(probe.math, "a");
    add_lane(
        &mut studio,
        target.clone(),
        vec![
            lane_point(0, 0.0, false),
            lane_point(1_920, 1.0, false),
            lane_point(3_840, 0.0, false),
        ],
    );
    studio.run(Command::SetSegmentCurve {
        target: target.clone(),
        tick: Tick(0),
        curve: Some(purloom_core::SegmentCurve::Curve { tension: 0.65 }),
    });
    studio.run(Command::SetSegmentCurve {
        target,
        tick: Tick(1_920),
        curve: Some(purloom_core::SegmentCurve::SCurve { tension: 0.8 }),
    });

    let built = compiled(&studio, 48_000);
    let handle = &built.live[&track.0];
    let rates = studio.project.tempo_map().at_rate(48_000).unwrap();
    let plan = compile_lanes(&studio.project, &rates, track, handle);
    let slot = handle.map.slot(probe.math.0, "a").unwrap();
    let (_, table) = plan.params.iter().find(|(s, _)| *s == slot).unwrap();
    assert_eq!(
        table.points[0].curve,
        purloom_engine::PlanCurve::Curve { tension: 0.65 }
    );
    assert_eq!(
        table.points[1].curve,
        purloom_engine::PlanCurve::SCurve { tension: 0.8 }
    );

    let reader = tap_reader(probe.tap.0, 0).unwrap();
    samples(built, 48_000, 0, 96_000, 480);
    let tap_samples = reader.samples();
    let mid_first_seg = tap_samples
        .iter()
        .find(|s| s.grid >= 24_000)
        .expect("sample at 0.5s");
    let expected_mid = purloom_core::eval_curve_segment(
        0.5,
        0.0,
        1.0,
        purloom_core::SegmentCurve::Curve { tension: 0.65 },
    );
    assert!(
        (level(mid_first_seg.to) - expected_mid).abs() < 0.05 && level(mid_first_seg.to) > 0.65,
        "expected curved midpoint > 0.65, got {}",
        level(mid_first_seg.to)
    );
}
