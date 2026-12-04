mod alloc_common;

use std::time::Duration;

use alloc_common::heap_events_during;
use purloom_engine::{
    HostedPluginSlot, PluginDescriptor, PluginFormat, PluginId, SupervisorConfig, WorkerPluginSpec,
    WorkerSupervisorBackend,
};

#[test]
fn worker_bridge_hosted_plugin_slot_performs_zero_rt_heap_allocations() {
    let mut cfg = SupervisorConfig::default().with_process_timeout(Duration::from_millis(80));
    cfg.worker_binary = Some(purloom_engine::resolve_worker_binary(None).unwrap());
    let mut backend = WorkerSupervisorBackend::new(cfg)
        .with_spec_override("rt.worker.gain", WorkerPluginSpec::Gain(0.5));
    let desc = PluginDescriptor {
        id: PluginId(901),
        stable_id: "rt.worker.gain".to_owned(),
        name: "RtGain".to_owned(),
        vendor: "PurloomTest".to_owned(),
        version: "1.0.0".to_owned(),
        format: PluginFormat::Clap,
        path: std::path::PathBuf::from("rt-gain.clap"),
        audio_inputs: 2,
        audio_outputs: 2,
        supports_note_input: false,
        supports_param_mod: false,
        has_gui: false,
        default_latency_frames: 0,
    };

    let mut slot = HostedPluginSlot::instantiate(9, 1, 1, &mut backend, desc, 48_000, 64).unwrap();
    let mut left = [0.5_f32; 64];
    let mut right = [0.25_f32; 64];

    // Warm up one call outside counting window.
    let _ = slot.process_stereo(&mut left, &mut right);

    let events = heap_events_during(|| {
        for _ in 0..200 {
            left.fill(0.5);
            right.fill(0.25);
            let _ = slot.process_stereo(&mut left, &mut right);
        }
    });
    assert_eq!(events, 0);
}
