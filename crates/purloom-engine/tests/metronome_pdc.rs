mod alloc_common;
mod compile_common;

use alloc_common::heap_events_during;
use compile_common::{Studio, BUDGET};
use purloom_engine::{
    compile_live_with_plugin_latencies, host_pair, ClickMix, DeviceFormat, EngineConfig,
    HostControl, ManualClock, ModuleRegistry, Pump, PumpConfig, RenderPlan, MAX_PDC_FRAMES,
};
use std::{collections::BTreeMap, sync::Arc};

const RATE: u32 = 48_000;
const Q: usize = 4096;

fn plan(latency: usize) -> RenderPlan {
    let mut studio = Studio::new();
    let track = studio.track();
    let compiled = compile_live_with_plugin_latencies(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        RATE,
        &BTreeMap::from([(track.0, latency as u32)]),
    )
    .unwrap();
    let plan = compiled.plan;
    assert_eq!(plan.delay_plan().total_latency_frames as usize, latency);
    assert!(!plan.delay_plan().has_delays());
    plan
}

fn run(latency: usize) -> (HostControl, Pump) {
    let config = PumpConfig {
        stage_frames: 113,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let (mut control, pump) = host_pair(
        EngineConfig::new(RATE),
        config,
        plan(latency),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    control.set_metronome_enabled(true);
    control.play().unwrap();
    (control, pump)
}

fn render(pump: &mut Pump, frames: usize) -> Vec<f32> {
    let mut stereo = vec![0.0_f32; 2 * frames];
    for span in stereo.chunks_mut(257 * 2) {
        assert_eq!(heap_events_during(|| pump.render(span)), 0);
    }
    stereo
        .chunks_exact(2)
        .map(|pair| {
            assert_eq!(pair[0], pair[1]);
            pair[0]
        })
        .collect()
}

fn silent(pcm: &[f32]) {
    if let Some(at) = pcm.iter().position(|&v| v != 0.0) {
        panic!("unexpected click at {at}: {}", pcm[at]);
    }
}

fn matches_click(pcm: &[f32], expected: &[f32], scale: f32) {
    assert_eq!(pcm.len(), expected.len());
    assert!(expected[0].abs() > 1e-6 && expected.iter().any(|x| x.abs() > 0.01));
    for (i, (&got, &want)) in pcm.iter().zip(expected).enumerate() {
        assert!(
            (got - want * scale).abs() < 1e-6,
            "frame {i}: {got}, expected {}",
            want * scale
        );
    }
}

#[test]
fn pending_click_crosses_several_nonzero_short_loops_exactly_once_per_pass() {
    let looped = |delay| {
        let (mut control, mut pump) = run(delay);
        control.set_loop(Some(24_000..24_857)).unwrap();
        control.seek(24_000).unwrap();
        render(&mut pump, delay + 5 * 857)
    };
    let reference = looped(0);
    for beat in reference.chunks_exact(857) {
        matches_click(beat, &reference[..857], 1.0);
    }
    let actual = looped(Q);
    silent(&actual[..Q]);
    matches_click(&actual[Q..], &reference, 1.0);
}

#[test]
fn unchanged_latency_keeps_the_queued_attack_but_uses_the_new_monitor_gain() {
    let (_control, mut reference) = run(0);
    let attack = render(&mut reference, 2000);
    let (mut control, mut pump) = run(Q);
    silent(&render(&mut pump, 193));
    control.swap_plan(plan(Q)).unwrap();
    silent(&render(&mut pump, Q - 193));
    control.set_click_mix(ClickMix {
        gain: 0.1,
        ..ClickMix::default()
    });
    matches_click(&render(&mut pump, 2000), &attack, 0.5);
}

#[test]
fn seek_stop_disable_and_zero_gain_never_replay_a_pending_attack() {
    for operation in ["seek", "stop", "disable", "mute"] {
        let (mut control, mut pump) = run(Q);
        silent(&render(&mut pump, 213));
        match operation {
            "seek" => control.seek(4000).unwrap(),
            "stop" => control.stop().unwrap(),
            "disable" => control.set_metronome_enabled(false),
            "mute" => control.set_click_mix(ClickMix {
                gain: 0.0,
                ..ClickMix::default()
            }),
            _ => unreachable!(),
        }
        silent(&render(&mut pump, 121));
        match operation {
            "stop" => control.play().unwrap(),
            "disable" => control.set_metronome_enabled(true),
            "mute" => control.set_click_mix(ClickMix::default()),
            _ => {}
        }
        silent(&render(&mut pump, 113));
        control.swap_plan(plan(Q)).unwrap();
        silent(&render(&mut pump, Q + 2000));
        control.seek(0).unwrap();
        silent(&render(&mut pump, Q));
        assert!(
            render(&mut pump, 128).iter().any(|x| x.abs() > 0.01),
            "{operation}"
        );
    }
}

#[test]
fn changed_latency_drops_the_previous_tap_without_a_direct_click_or_heap_activity() {
    for (old, new) in [(0, Q), (Q, 0), (256, Q), (Q, 256)] {
        let (mut control, mut pump) = run(old);
        let _attack = render(&mut pump, 91);
        control.swap_plan(plan(new)).unwrap();
        silent(&render(&mut pump, Q + 2000));
        control.seek(0).unwrap();
        silent(&render(&mut pump, new));
        assert!(render(&mut pump, 128)[0].abs() > 1e-6);
    }
}

#[test]
fn maximum_accepted_latency_is_exact_without_any_secondary_delay_route() {
    let latency = MAX_PDC_FRAMES as usize;
    let (_control, mut pump) = run(latency);
    silent(&render(&mut pump, latency));
    assert!(render(&mut pump, 128)[0].abs() > 1e-6);
}
