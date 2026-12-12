use std::time::{Duration, Instant};

use purloom_plugin_host::{
    make_mock_descriptor, BypassOnFaultPolicy, Event, EventKind, PluginFormat, PluginHostBackend,
    PluginInstance, SupervisorConfig, WorkerPluginSpec, WorkerSupervisorBackend,
};

fn config() -> SupervisorConfig {
    SupervisorConfig::default()
        .with_worker_binary(env!("CARGO_BIN_EXE_purloom-plugin-worker"))
        .with_process_timeout(Duration::from_secs(2))
}

fn bridge(
    spec: WorkerPluginSpec,
    max_frames: u32,
    policy: BypassOnFaultPolicy,
) -> Box<dyn PluginInstance> {
    let desc = make_mock_descriptor(1, "bridge.test", PluginFormat::Clap, 0);
    WorkerSupervisorBackend::new(config().with_bypass_policy(policy))
        .with_spec_override(&desc.stable_id, spec)
        .instantiate(&desc, 48_000, max_frames)
        .unwrap()
}

#[test]
fn worker_delay_and_bridge_latency_align_wet_and_compensated_dry_impulses() {
    let mut instance = bridge(
        WorkerPluginSpec::DelayLatency(64),
        512,
        BypassOnFaultPolicy::Silence,
    );
    let latency = instance.latency_frames() as usize;
    let mut input = [0.0_f32; 512 * 4];
    input[0] = 1.0;
    input[511] = -0.5;
    input[1027] = 0.25;
    let mut wet = [0.0; 512 * 4];
    for (src, dst) in input.chunks_exact(512).zip(wet.chunks_exact_mut(512)) {
        instance.process(&[src], &mut [dst], &[], &[]).unwrap();
        std::thread::sleep(Duration::from_millis(12));
        assert_eq!(instance.save_opaque_state().unwrap(), 64_u32.to_le_bytes());
    }
    assert_eq!(wet.iter().position(|v| *v != 0.0), Some(latency));
    assert_eq!(latency, 512 + 64);
    assert_eq!(&wet[latency..], &input[..input.len() - latency]);
    instance.load_opaque_state(&19_u32.to_le_bytes()).unwrap();
    assert_eq!(instance.latency_frames(), 512 + 19);
    instance
        .process(&[&[0.0; 16]], &mut [&mut [0.0; 16]], &[], &[])
        .unwrap();
    assert_eq!(instance.latency_frames(), 512 + 19);
}

#[test]
fn variable_blocks_preserve_every_stereo_frame_at_fixed_delay() {
    let mut instance = bridge(
        WorkerPluginSpec::Gain(1.0),
        64,
        BypassOnFaultPolicy::Silence,
    );
    let mut expected = vec![[0.0, 0.0]; 64];
    let mut position = 0;
    for (block, frames) in [64, 11, 3, 1, 1, 2, 5, 7, 47, 64, 64, 29, 64]
        .into_iter()
        .enumerate()
    {
        let gain = if block % 2 == 0 { 0.5_f32 } else { 0.25 };
        let marker = Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: gain.into(),
            },
        };
        let left: Vec<_> = (1..=frames)
            .map(|i| (position + i) as f32 / 512.0)
            .collect();
        let right: Vec<_> = left.iter().map(|v| -v * 0.5).collect();
        let mut out_l = vec![f32::NAN; frames];
        let mut out_r = vec![f32::NAN; frames];
        instance
            .process(
                &[&left, &right],
                &mut [&mut out_l, &mut out_r],
                &[marker],
                &[],
            )
            .unwrap();
        for i in 0..frames {
            assert_eq!(
                [out_l[i], out_r[i]],
                expected[position + i],
                "frame {}",
                position + i
            );
            expected.push([left[i] * gain, right[i] * gain]);
        }
        position += frames;
        let deadline = Instant::now() + Duration::from_secs(2);
        while instance.save_opaque_state().unwrap() != gain.to_le_bytes() {
            assert!(
                Instant::now() < deadline,
                "worker did not process block {block}"
            );
            std::thread::yield_now();
        }
    }
    assert_eq!(instance.latency_frames(), 64);
}

#[test]
fn clean_bypass_tracks_the_wet_delay_from_the_first_frame() {
    let mut instance = bridge(
        WorkerPluginSpec::DelayLatency(8),
        32,
        BypassOnFaultPolicy::CleanBypass,
    );
    let mut output = [1.0; 32];
    instance
        .process(&[&[0.25; 32]], &mut [&mut output], &[], &[])
        .unwrap();
    assert_eq!(output, [0.0; 32]);
    instance
        .process(&[&[0.5; 32]], &mut [&mut output], &[], &[])
        .unwrap();
    assert_eq!(&output[..8], &[0.0; 8]);
    assert_eq!(&output[8..], &[0.25; 24]);
}

#[cfg(unix)]
#[test]
fn supervisor_scan_returns_verified_descriptors_from_the_configured_worker() {
    use purloom_plugin_host::scanner::{encode_probe_wire_output, ProbeOutcome};
    use std::{fs, os::unix::fs::PermissionsExt, process};

    let dir = std::env::temp_dir().join(format!("purloom-verified-scan-{}", process::id()));
    fs::create_dir(&dir).unwrap();
    let worker = dir.join("probe");
    fs::write(
        &worker,
        "#!/bin/sh\n[ \"$1\" = --probe-clap ] || exit 1\ncat < \"$2\"\n",
    )
    .unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let mut desc = make_mock_descriptor(1, "bridge.verified", PluginFormat::Clap, 0);
    desc.path = dir.join("verified.clap");
    fs::write(
        &desc.path,
        encode_probe_wire_output(&ProbeOutcome::Verified(vec![desc.clone()])),
    )
    .unwrap();
    let mut backend = WorkerSupervisorBackend::new(config().with_worker_binary(worker));
    assert_eq!(backend.scan(std::slice::from_ref(&dir)), [desc.clone()]);
    assert!(backend.scan(&[]).is_empty());
    fs::write(&desc.path, b"invalidated descriptor").unwrap();
    assert!(backend.scan(std::slice::from_ref(&dir)).is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn supervisor_scan_loads_both_formats_only_in_workers_and_quarantines_crashes() {
    use std::{fs, process};
    let pid = process::id();
    let dir = std::env::temp_dir().join(format!("purloom-bridge-scan-{pid}"));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("probe.rs");
    let log = dir.join("loads");
    let clap = dir.join("failed.clap");
    let vst3 = dir.join("failed.vst3");
    fs::write(&source, r#"
        use std::{fs::OpenOptions, io::Write, process};
        #[used]
        #[link_section = ".init_array"]
        static ON_LOAD: extern "C" fn() = on_load;
        extern "C" fn on_load() {
            let mut log = OpenOptions::new().create(true).append(true).open(env!("TEST_LOG")).unwrap();
            writeln!(log, "{}", process::id()).unwrap();
            if process::id() != env!("TEST_HOST").parse::<u32>().unwrap() {
                process::exit(91);
            }
        }
    "#).unwrap();
    let status = process::Command::new("rustc")
        .args(["--edition=2021", "--crate-type=cdylib", "-o"])
        .arg(&clap)
        .arg(&source)
        .env("TEST_HOST", pid.to_string())
        .env("TEST_LOG", &log)
        .status()
        .unwrap();
    assert!(status.success());
    fs::copy(&clap, &vst3).unwrap();
    let mut backend = WorkerSupervisorBackend::new(config());
    assert!(backend.scan(std::slice::from_ref(&dir)).is_empty());
    let loads = fs::read_to_string(&log).unwrap();
    let workers: Vec<_> = loads
        .lines()
        .map(|line| line.parse::<u32>().unwrap())
        .collect();
    assert!(
        !workers.contains(&pid),
        "loaded in supervisor PID {pid}: {workers:?}"
    );
    assert_eq!(workers.len(), 2);
    assert_ne!(workers[0], workers[1]);
    assert!(backend.scan(&[clap, vst3]).is_empty());
    assert_eq!(fs::read_to_string(&log).unwrap(), loads);
    let mut missing =
        WorkerSupervisorBackend::new(config().with_worker_binary(dir.join("missing")));
    assert!(missing.scan(std::slice::from_ref(&dir)).is_empty());
    assert_eq!(fs::read_to_string(&log).unwrap(), loads);
    fs::remove_dir_all(dir).unwrap();
}
