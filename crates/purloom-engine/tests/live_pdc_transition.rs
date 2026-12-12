mod alloc_common;
mod compile_common;

use std::collections::BTreeMap;

use alloc_common::heap_events_during;
use compile_common::Synthetic;
use purloom_audio_io::Pcm;
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile_live_with_plugin_latencies, make_mock_descriptor, Engine, EngineConfig,
    MockPluginBackend, PluginEngineBridge, PluginFault, PluginFormat,
};

const RATE: u32 = 48_000;

fn check_flat_mix(latencies: &[Option<u32>]) {
    const BLOCK: usize = 2048;
    let mut session = Synthetic::new(RATE);
    let samples: Vec<_> = (0..BLOCK * (latencies.len() + 1))
        .map(|i| 0.5 + 0.2 * (std::f32::consts::TAU * (i % 261) as f32 / 261.0).cos())
        .collect();
    let frames = samples.len() as i64;
    let pcm = Pcm::new(1, samples.clone().into_boxed_slice()).unwrap();
    let asset = session.asset(1, RATE, frames, pcm);
    session.clip(asset, 0, 0, frames);
    let registry = ModuleRegistry::builtin();
    let plugin = session.studio.track();
    let mut plan = |latency: Option<u32>| {
        let studio = &mut session.studio;
        if latency.is_none() {
            assert!(studio.history.undo(&mut studio.project).unwrap());
        } else if studio.project.tracks().len() == 1 {
            assert!(studio.history.redo(&mut studio.project).unwrap());
        }
        let latency = latency.unwrap_or_default();
        let mut map = BTreeMap::new();
        if latency > 0 {
            map.insert(plugin.0, latency);
        }
        let compiled = compile_live_with_plugin_latencies(
            &studio.project,
            &mut session.store,
            &registry,
            RATE,
            &map,
        )
        .unwrap();
        assert_eq!(compiled.plan.delay_plan().total_latency_frames, latency);
        compiled.plan
    };
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), plan(latencies[0])).unwrap();
    engine.play().unwrap();
    let mut output = [0.0; BLOCK * 2];
    processor.process(&mut output);
    let mut previous = output[output.len() - 2];
    assert!(previous > 0.1);
    let gain = previous / samples[BLOCK - 1 - latencies[0].unwrap_or_default() as usize];
    for (block, &latency) in latencies.iter().enumerate().skip(1) {
        engine.swap_plan(plan(latency)).unwrap();
        let latency = latency.unwrap_or_default();
        let events = heap_events_during(|| processor.process(&mut output));
        assert_eq!(events, 0, "swap to {latency} touched the heap");
        for (i, frame) in output.chunks_exact(2).enumerate() {
            let current = frame[0];
            assert!(
                current > 0.29 * gain && (current - previous).abs() < 0.01 * gain,
                "swap to {latency}, frame {i}: {previous} -> {current}"
            );
            previous = current;
        }
        let expected = gain * samples[(block + 1) * BLOCK - 1 - latency as usize];
        assert!(
            (previous - expected).abs() < 1e-5,
            "latency {latency}: {previous} vs {expected}"
        );
    }
}

#[test]
fn flat_mix_keeps_playing_as_compensation_appears_and_disappears() {
    check_flat_mix(&[Some(0), Some(64), Some(0)]);
}

#[test]
fn flat_mix_crossfades_when_last_compensation_disappears() {
    check_flat_mix(&[Some(64), Some(0)]);
}

#[test]
fn flat_mix_keeps_playing_while_long_delay_fills() {
    check_flat_mix(&[Some(0), Some(1088), Some(0)]);
}

#[test]
fn deleting_and_restoring_the_delayed_track_keeps_the_other_track_continuous() {
    check_flat_mix(&[Some(64), None, Some(64)]);
}

#[test]
fn fault_bypass_matches_reported_latency_after_large_increase() {
    let mut backend = MockPluginBackend::new();
    let descriptor = make_mock_descriptor(1, "test.dynamic", PluginFormat::Clap, 64);
    backend.register_plugin(descriptor.clone(), 1.0);
    let mut bridge = PluginEngineBridge::new(1, RATE, 64);
    let slot = bridge
        .insert_plugin(1, 1, &mut backend, descriptor)
        .unwrap();
    assert_eq!(slot.latency_samples(), 64);
    let monitor = slot.monitor();
    let mut left = vec![0.0; 16385];
    let mut right = left.clone();
    left[0] = 1.0;
    right[0] = -1.0;
    let events = heap_events_during(|| {
        slot.set_latency_samples(16384);
        slot.inject_fault(PluginFault::Timeout);
        slot.process_stereo(&mut [0.0; 256], &mut [0.0; 256]);
        slot.process_stereo(&mut left, &mut right);
    });
    assert_eq!(events, 0);
    assert!(slot.is_auto_bypassed());
    assert_eq!(monitor.latency_frames(), 16384);
    assert_eq!(left.iter().position(|&v| v != 0.0), Some(16384));
    assert_eq!(right[16384], -1.0);
}
