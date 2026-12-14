use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use purloom_engine::{
    Engine, EngineConfig, EngineError, Instrument, PlanNote, PlanTrack, RenderPlan,
};

const RATE: u32 = 48_000;

fn plan_with_notes(starts: impl IntoIterator<Item = i64>) -> RenderPlan {
    RenderPlan::new(vec![PlanTrack {
        instrument: Instrument::Pluck,
        gain: 1.0,
        pan: 0.0,
        notes: starts
            .into_iter()
            .map(|start| PlanNote {
                start,
                length: 480,
                pitch: 60,
                velocity: 0.8,
            })
            .collect(),
    }])
    .unwrap()
}

#[test]
fn transport_commands_apply_at_the_next_block() {
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), plan_with_notes([0])).unwrap();
    let mut block = vec![0.0; 2 * 256];
    processor.process(&mut block);
    assert_eq!((processor.position(), processor.is_playing()), (0, false));
    assert!(block.iter().all(|&sample| sample == 0.0));

    engine.play().unwrap();
    assert!(!processor.is_playing());
    processor.process(&mut block);
    assert_eq!((processor.position(), processor.is_playing()), (256, true));
    assert_eq!(processor.notes_started(), 1);

    engine.seek(48_000).unwrap();
    processor.process(&mut block);
    assert_eq!(processor.position(), 48_256);

    engine.stop().unwrap();
    processor.process(&mut block);
    assert_eq!(
        (processor.position(), processor.is_playing()),
        (48_256, false)
    );
}

#[test]
fn a_loop_wraps_the_playhead_and_replays_its_notes() {
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), plan_with_notes([100])).unwrap();
    engine.set_loop(Some(0..1_000)).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0; 2 * 250];
    for _ in 0..10 {
        processor.process(&mut block);
    }
    assert_eq!(processor.position(), 500);
    assert_eq!(processor.notes_started(), 3);

    engine.set_loop(None).unwrap();
    for _ in 0..8 {
        processor.process(&mut block);
    }
    assert_eq!(processor.position(), 2_500);
    assert_eq!(processor.notes_started(), 3);
}

#[test]
fn replaced_plans_return_to_the_control_side() {
    let config = EngineConfig {
        plans_in_flight: 2,
        ..EngineConfig::new(RATE)
    };
    let (mut engine, mut processor) = Engine::new(config, RenderPlan::empty()).unwrap();
    engine.play().unwrap();
    engine.swap_plan(plan_with_notes([300])).unwrap();
    engine.swap_plan(plan_with_notes([300])).unwrap();
    assert_eq!(
        engine.swap_plan(plan_with_notes([300])),
        Err(EngineError::PlanBacklog)
    );
    assert_eq!(engine.plans_in_flight(), 2);

    let mut block = vec![0.0; 2 * 512];
    processor.process(&mut block);
    assert_eq!(processor.notes_started(), 1);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 1);
    processor.process(&mut block);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 0);
    engine.swap_plan(RenderPlan::empty()).unwrap();
}

#[test]
fn a_full_command_queue_is_reported_without_counting_the_plan() {
    let config = EngineConfig {
        commands: 2,
        ..EngineConfig::new(RATE)
    };
    let (mut engine, _processor) = Engine::new(config, RenderPlan::empty()).unwrap();
    engine.play().unwrap();
    engine.stop().unwrap();
    assert_eq!(engine.play(), Err(EngineError::QueueFull));
    assert_eq!(
        engine.swap_plan(RenderPlan::empty()),
        Err(EngineError::QueueFull)
    );
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn invalid_settings_are_rejected() {
    let base = EngineConfig::new(RATE);
    for config in [
        EngineConfig {
            sample_rate: 0,
            ..base
        },
        EngineConfig { voices: 0, ..base },
        EngineConfig {
            commands: 0,
            ..base
        },
        EngineConfig {
            plans_in_flight: 0,
            ..base
        },
    ] {
        assert!(
            matches!(
                Engine::new(config, RenderPlan::empty()),
                Err(EngineError::Config)
            ),
            "{config:?}"
        );
    }
    let (mut engine, _processor) = Engine::new(base, RenderPlan::empty()).unwrap();
    assert_eq!(engine.seek(-1), Err(EngineError::Seek));
    assert_eq!(engine.set_loop(Some(500..500)), Err(EngineError::LoopRange));
    assert_eq!(engine.set_loop(Some(-1..10)), Err(EngineError::LoopRange));
}

#[test]
fn plans_cross_to_an_audio_thread_and_all_come_back() {
    let config = EngineConfig {
        commands: 4,
        plans_in_flight: 2,
        ..EngineConfig::new(RATE)
    };
    let busy = || plan_with_notes((0..2_000).map(|index| index * 64));
    let (mut engine, mut processor) = Engine::new(config, busy()).unwrap();
    engine.play().unwrap();
    let running = Arc::new(AtomicBool::new(true));
    let audio = {
        let running = Arc::clone(&running);
        thread::spawn(move || {
            let mut block = vec![0.0; 2 * 64];
            while running.load(Ordering::Acquire) {
                processor.process(&mut block);
            }
            processor
        })
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut sent = 0;
    while sent < 200 && Instant::now() < deadline {
        match engine.swap_plan(busy()) {
            Ok(()) => sent += 1,
            Err(EngineError::PlanBacklog | EngineError::QueueFull) => thread::yield_now(),
            Err(other) => panic!("{other}"),
        }
    }
    while engine.plans_in_flight() > 0 && Instant::now() < deadline {
        engine.collect_retired();
        thread::yield_now();
    }
    running.store(false, Ordering::Release);
    let processor = audio.join().unwrap();
    assert_eq!(sent, 200);
    assert_eq!(engine.plans_in_flight(), 0);
    assert!(processor.notes_started() > 0);
}

#[test]
fn a_single_block_can_wrap_a_short_loop_many_times() {
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), plan_with_notes([104])).unwrap();
    engine.set_loop(Some(100..125)).unwrap();
    engine.seek(100).unwrap();
    engine.play().unwrap();
    let mut block = [0.0; 2 * 256];
    processor.process(&mut block);
    assert_eq!(processor.position(), 106);
    assert_eq!(processor.notes_started(), 11);
    assert!(block.iter().all(|sample| sample.is_finite()));
    processor.process(&mut block);
    assert_eq!(processor.position(), 112);
    assert_eq!(processor.notes_started(), 21);
}
