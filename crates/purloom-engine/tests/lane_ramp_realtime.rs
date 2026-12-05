mod alloc_common;
mod compile_common;
mod instrument_common;

use alloc_common::heap_events_during;
use compile_common::Synthetic;
use instrument_common::{add_lane, lane_point, param};
use purloom_core::Target;
use purloom_engine::{Engine, EngineConfig, RenderPlan};

const RATE: u32 = 48_000;

fn lane_plan(shift: i64) -> RenderPlan {
    let mut synth = Synthetic::new(RATE);
    let asset = synth.constant(1, RATE, i64::from(RATE) * 3, 0.5);
    synth.clip(asset, 0, 0, i64::from(RATE) * 3);
    let track = synth.track;
    synth.studio.mix(track, 0.8, -0.25, false, false);
    let gain = synth
        .studio
        .device(track, "purloom.gain", 1, true, &[("gain_db", 0.8)]);
    let peq = synth.studio.device(
        track,
        "purloom.peq",
        1,
        true,
        &[("freq", 0.5), ("q", 0.5), ("gain_db", 0.5)],
    );
    let lanes = [
        (
            Target::Gain(track),
            vec![
                lane_point(0, 0.1, false),
                lane_point(400 + shift, 1.0, false),
                lane_point(900 + shift, 0.3, true),
            ],
        ),
        (
            Target::Pan(track),
            vec![lane_point(0, -1.0, false), lane_point(600, 1.0, false)],
        ),
        (
            param(gain, "gain_db"),
            vec![lane_point(0, 0.5, false), lane_point(500, 0.9, false)],
        ),
        (
            param(peq, "freq"),
            vec![lane_point(0, 0.2, false), lane_point(700, 0.9, false)],
        ),
        (
            param(peq, "gain_db"),
            vec![lane_point(0, 0.2, false), lane_point(300, 1.0, false)],
        ),
    ];
    for (target, points) in lanes {
        add_lane(&mut synth.studio, target, points);
    }
    let plan = synth.compile(false).plan;
    assert!(plan.buses()[0].graph.is_some());
    plan
}

#[test]
fn lanes_that_move_a_bus_and_two_devices_never_allocate_or_free() {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), lane_plan(0)).unwrap();
    engine.set_loop(Some(0..9_000)).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0_f32; 2 * 128];
    let mut events = 0;
    for step in 0..400 {
        match step {
            80 => engine.swap_plan(lane_plan(100)).unwrap(),
            140 => engine.seek(500).unwrap(),
            200 => engine.stop().unwrap(),
            250 => engine.play().unwrap(),
            _ => {}
        }
        events += heap_events_during(|| processor.process(&mut block));
    }
    assert_eq!(events, 0);
    assert!(block.iter().any(|sample| *sample != 0.0));
    assert_eq!(engine.collect_retired(), 1);
}
