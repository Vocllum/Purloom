mod common;

use std::collections::HashSet;
use std::convert::Infallible;
use std::ops::Range;

use common::*;
use purloom_engine::{
    render_blocks, Engine, EngineConfig, EngineError, Instrument, PlanBus, PlanClip, PlanError,
    PlanNote, PlanTrack, RenderError, RenderPlan, MAX_ENGINE_RATE, MAX_OVERLAP, MAX_PLAN_FRAMES,
    MAX_RENDER_BLOCK, MAX_SCRATCH_FRAMES, MIN_ENGINE_RATE,
};

fn light(rate: u32) -> EngineConfig {
    EngineConfig {
        voices: 1,
        commands: 128,
        ..EngineConfig::new(rate)
    }
}

fn notes_plan() -> RenderPlan {
    RenderPlan::new(vec![PlanTrack {
        instrument: Instrument::Pluck,
        gain: 1.0,
        pan: 0.0,
        notes: vec![PlanNote {
            start: 0,
            length: 100,
            pitch: 60,
            velocity: 0.5,
        }],
    }])
    .unwrap()
}

#[test]
fn the_engine_rate_must_lie_between_8_and_384_khz() {
    assert_eq!((MIN_ENGINE_RATE, MAX_ENGINE_RATE), (8_000, 384_000));
    for rate in [0, 1, 7_999, 384_001, 1_000_000] {
        assert!(
            matches!(
                Engine::new(light(rate), RenderPlan::empty()),
                Err(EngineError::Config)
            ),
            "{rate}"
        );
    }
    for rate in [8_000, 8_001, 44_100, 192_000, 384_000] {
        assert!(
            Engine::new(light(rate), RenderPlan::empty()).is_ok(),
            "{rate}"
        );
    }
}

#[test]
fn the_scratch_length_must_be_positive_and_bounded() {
    assert_eq!(MAX_SCRATCH_FRAMES, 65_536);
    assert_eq!(EngineConfig::new(RATE).scratch_frames, 1_024);
    for scratch_frames in [0, MAX_SCRATCH_FRAMES + 1, usize::MAX] {
        let config = EngineConfig {
            scratch_frames,
            ..light(RATE)
        };
        assert!(
            matches!(
                Engine::new(config, RenderPlan::empty()),
                Err(EngineError::Config)
            ),
            "{scratch_frames}"
        );
    }
    for scratch_frames in [1, 2, MAX_SCRATCH_FRAMES] {
        let config = EngineConfig {
            scratch_frames,
            ..light(RATE)
        };
        assert!(
            Engine::new(config, RenderPlan::empty()).is_ok(),
            "{scratch_frames}"
        );
    }
}

#[test]
fn a_plan_runs_only_at_the_rate_it_was_compiled_for() {
    let pcm = mono(&[1.0; 10]);
    let at = |rate: u32| plan_at(rate, vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    assert!(matches!(
        Engine::new(light(48_000), at(44_100)),
        Err(EngineError::PlanRate)
    ));
    assert!(Engine::new(light(48_000), at(48_000)).is_ok());
    assert!(Engine::new(light(44_100), notes_plan()).is_ok());
    assert!(Engine::new(light(96_000), RenderPlan::empty()).is_ok());

    let (mut engine, mut processor) = Engine::new(light(48_000), at(48_000)).unwrap();
    assert_eq!(engine.swap_plan(at(44_100)), Err(EngineError::PlanRate));
    assert_eq!(engine.swap_plan(at(96_000)), Err(EngineError::PlanRate));
    assert_eq!(engine.plans_in_flight(), 0);
    assert_eq!(engine.swap_plan(at(48_000)), Ok(()));
    assert_eq!(engine.swap_plan(notes_plan()), Ok(()));
    assert_eq!(engine.plans_in_flight(), 2);
    engine.play().unwrap();
    let mut block = vec![0.0; 8];
    processor.process(&mut block);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 1);
    processor.process(&mut block);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn seeking_and_looping_stop_at_two_to_the_forty_frames() {
    assert_eq!(MAX_PLAN_FRAMES, 1 << 40);
    let (mut engine, _processor) = Engine::new(light(RATE), RenderPlan::empty()).unwrap();
    assert_eq!(engine.seek(0), Ok(()));
    assert_eq!(engine.seek(MAX_PLAN_FRAMES), Ok(()));
    for frame in [MAX_PLAN_FRAMES + 1, i64::MAX, -1, i64::MIN] {
        assert_eq!(engine.seek(frame), Err(EngineError::Seek), "{frame}");
    }
    assert_eq!(engine.set_loop(Some(0..MAX_PLAN_FRAMES)), Ok(()));
    assert_eq!(
        engine.set_loop(Some(MAX_PLAN_FRAMES - 1..MAX_PLAN_FRAMES)),
        Ok(())
    );
    assert_eq!(engine.set_loop(None), Ok(()));
    for range in [
        0..MAX_PLAN_FRAMES + 1,
        MAX_PLAN_FRAMES..MAX_PLAN_FRAMES + 1,
        i64::MAX - 1..i64::MAX,
        0..i64::MAX,
        5..5,
        Range { start: 6, end: 5 },
        -1..10,
    ] {
        assert_eq!(
            engine.set_loop(Some(range.clone())),
            Err(EngineError::LoopRange),
            "{range:?}"
        );
    }
}

#[test]
fn a_playhead_at_the_far_end_of_the_timeline_does_not_overflow() {
    let pcm = mono(&[1.0; 4]);
    let plan = plan(vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    let (mut engine, mut processor) = Engine::new(light(RATE), plan).unwrap();
    engine.seek(MAX_PLAN_FRAMES).unwrap();
    engine.play().unwrap();
    let mut block = vec![1.0; 2 * 4_096];
    processor.process(&mut block);
    assert!(block.iter().all(|&sample| sample.to_bits() == 0));
    assert_eq!(processor.position(), MAX_PLAN_FRAMES + 4_096);
}

#[test]
fn bus_rates_must_lie_between_8_and_384_khz() {
    for rate in [0, 7_999, 384_001, u32::MAX] {
        assert_eq!(
            RenderPlan::empty().with_buses(rate, Vec::new()).err(),
            Some(PlanError::BusRate),
            "{rate}"
        );
    }
    for rate in [8_000, 384_000] {
        let built = RenderPlan::empty().with_buses(rate, Vec::new()).unwrap();
        assert_eq!(built.rate(), Some(rate));
    }
}

#[test]
fn bus_multipliers_must_be_finite_and_not_negative() {
    let pcm = mono(&[1.0]);
    let make = |target: [f32; 2]| PlanBus::new(1, vec![whole(&pcm, 0)], Vec::new(), target);
    for target in [
        [f32::NAN, 1.0],
        [1.0, f32::NAN],
        [f32::INFINITY, 1.0],
        [1.0, f32::NEG_INFINITY],
        [-1.0, 1.0],
        [1.0, -f32::MIN_POSITIVE],
    ] {
        assert_eq!(make(target).err(), Some(PlanError::BusGain), "{target:?}");
    }
    for target in [[0.0, 0.0], [-0.0, -0.0], [f32::MAX, f32::MAX], [4.0, 0.5]] {
        assert!(make(target).is_ok(), "{target:?}");
    }
    let mut literal = PlanBus::new(1, Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
    literal.target = [f32::NAN, 1.0];
    assert_eq!(
        RenderPlan::empty().with_buses(RATE, vec![literal]).err(),
        Some(PlanError::BusGain)
    );
}

#[test]
fn bus_ids_must_be_unique() {
    let make = |ids: &[u64]| {
        let buses: Vec<PlanBus> = ids
            .iter()
            .map(|&id| bus(id, Vec::new(), [1.0, 1.0]))
            .collect();
        RenderPlan::empty()
            .with_buses(RATE, buses)
            .map(|plan| plan.buses().len())
    };
    assert_eq!(make(&[5, 5]).err(), Some(PlanError::BusIds));
    assert_eq!(make(&[5, 6, 5]).err(), Some(PlanError::BusIds));
    assert_eq!(make(&[9, 3, 7, 1, 9]).err(), Some(PlanError::BusIds));
    assert_eq!(make(&[u64::MAX, 0, 1]), Ok(3));
    assert_eq!(make(&[]), Ok(0));
    let many: Vec<u64> = (0..500).map(|id| id * 7_919 % 10_007).collect();
    let unique = many.iter().collect::<HashSet<_>>().len();
    assert_eq!(unique, 500);
    assert_eq!(make(&many), Ok(500));
}

#[test]
fn clips_and_overlap_are_checked_when_a_bus_is_made() {
    let pcm = mono(&[0.0; 40]);
    let stack = |count: usize| -> Vec<PlanClip> { (0..count).map(|_| whole(&pcm, 0)).collect() };
    assert!(PlanBus::new(1, stack(MAX_OVERLAP), Vec::new(), [1.0, 1.0]).is_ok());
    assert_eq!(
        PlanBus::new(1, stack(MAX_OVERLAP + 1), Vec::new(), [1.0, 1.0]).err(),
        Some(PlanError::BusOverlap)
    );
    assert_eq!(
        PlanBus::new(1, vec![clip(&pcm, 0, 30, 11)], Vec::new(), [1.0, 1.0]).err(),
        Some(PlanError::ClipRange)
    );
    assert_eq!(
        PlanBus::new(1, vec![clip(&pcm, -1, 0, 1)], Vec::new(), [1.0, 1.0]).err(),
        Some(PlanError::ClipRange)
    );
}

#[test]
fn with_buses_replaces_the_buses_and_keeps_the_notes() {
    let first = notes_plan()
        .with_buses(RATE, vec![bus(1, Vec::new(), [1.0, 1.0])])
        .unwrap();
    let second = first
        .with_buses(
            44_100,
            vec![
                bus(2, Vec::new(), [1.0, 1.0]),
                bus(3, Vec::new(), [1.0, 1.0]),
            ],
        )
        .unwrap();
    assert_eq!(
        second.buses().iter().map(|bus| bus.id).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(second.rate(), Some(44_100));
    assert_eq!(second.tracks().len(), 1);
}

#[test]
fn every_error_has_its_own_message() {
    let plan_errors = [
        PlanError::Gain,
        PlanError::Pan,
        PlanError::NoteStart,
        PlanError::NoteLength,
        PlanError::Velocity,
        PlanError::Pitch,
        PlanError::BusRate,
        PlanError::BusGain,
        PlanError::ClipRange,
        PlanError::BusOverlap,
        PlanError::BusIds,
    ];
    let messages: HashSet<String> = plan_errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), plan_errors.len());
    let engine_errors = [
        EngineError::Config,
        EngineError::QueueFull,
        EngineError::PlanBacklog,
        EngineError::PlanRate,
        EngineError::Seek,
        EngineError::LoopRange,
    ];
    let messages: HashSet<String> = engine_errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), engine_errors.len());
    assert!(messages.iter().all(|message| !message.is_empty()));
}

fn sink_all(
    plan: RenderPlan,
    start: i64,
    frames: u64,
    block: usize,
) -> Result<(usize, usize), RenderError<Infallible>> {
    let mut calls = 0;
    let mut samples = 0;
    render_blocks(light(RATE), plan, start, frames, block, |chunk| {
        calls += 1;
        samples += chunk.len();
        Ok::<(), Infallible>(())
    })?;
    Ok((calls, samples))
}

#[test]
fn render_blocks_refuses_arguments_it_cannot_honour() {
    let config_error = Err(RenderError::Engine(EngineError::Config));
    let seek_error = Err(RenderError::Engine(EngineError::Seek));
    assert_eq!(sink_all(RenderPlan::empty(), 0, 100, 0), config_error);
    assert_eq!(
        sink_all(RenderPlan::empty(), 0, 100, MAX_RENDER_BLOCK + 1),
        config_error
    );
    assert_eq!(sink_all(RenderPlan::empty(), -1, 100, 10), seek_error);
    assert_eq!(
        sink_all(RenderPlan::empty(), MAX_PLAN_FRAMES + 1, 100, 10),
        seek_error
    );
    assert_eq!(
        sink_all(RenderPlan::empty(), 0, MAX_PLAN_FRAMES as u64 + 1, 10),
        seek_error
    );
    assert_eq!(sink_all(RenderPlan::empty(), 0, 0, 10), Ok((0, 0)));
    assert_eq!(
        sink_all(RenderPlan::empty(), 0, 10, MAX_RENDER_BLOCK),
        Ok((1, 20))
    );
    let wrong_rate = plan_at(44_100, Vec::new());
    assert_eq!(
        sink_all(wrong_rate, 0, 10, 10),
        Err(RenderError::Engine(EngineError::PlanRate))
    );
}

#[test]
fn a_failing_sink_stops_the_render_at_once() {
    let mut calls = 0;
    let result = render_blocks(light(RATE), RenderPlan::empty(), 0, 1_000, 100, |_chunk| {
        calls += 1;
        if calls == 3 {
            Err("disk full")
        } else {
            Ok(())
        }
    });
    assert_eq!(result.err(), Some(RenderError::Sink("disk full")));
    assert_eq!(calls, 3);
}

#[test]
fn render_blocks_reports_what_the_audio_thread_counted() {
    let pcm = mono(&[f32::NAN, 1.0, f32::INFINITY, 1.0]);
    let plan = plan(vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    let stats = render_blocks(light(RATE), plan, 0, 4, 2, |_| Ok::<(), Infallible>(())).unwrap();
    assert_eq!(stats.sanitized, 4);
    assert_eq!(stats.lookups, 2);
    assert_eq!(stats.max_active, 1);
}
