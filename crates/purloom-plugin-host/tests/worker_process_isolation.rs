use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use purloom_plugin_host::{
    ipc::{
        read_response, write_command, ParamChange, WorkerCommand, WorkerFaultCode, WorkerHandshake,
        WorkerPluginSpec, WorkerResponse,
    },
    BypassOnFaultPolicy, PluginStatus, PluginWorkerSupervisor, SupervisorConfig, SupervisorFault,
    WorkerGeneration,
};

fn worker_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_purloom-plugin-worker"))
}

fn base_config() -> SupervisorConfig {
    SupervisorConfig::default()
        .with_worker_binary(worker_bin())
        .with_audio_format(48_000, 256)
        .with_process_timeout(Duration::from_millis(250))
        .with_bypass_policy(BypassOnFaultPolicy::CleanBypass)
}

#[test]
fn worker_subprocess_gain_param_state_and_delay_latency_roundtrip() {
    let mut gain_sup =
        PluginWorkerSupervisor::spawn(base_config(), WorkerPluginSpec::Gain(0.5)).expect("spawn");
    assert_eq!(gain_sup.generation(), WorkerGeneration(1));
    assert_eq!(gain_sup.status(), PluginStatus::Ready);
    assert_eq!(gain_sup.query_latency().expect("query latency"), 0);

    let input = [1.0_f32, -1.0, 0.5, -0.5, 0.8, -0.4, 0.2, -0.2];
    let mut output = [0.0_f32; 8];
    let outcome = gain_sup.process_stereo_block(&input, &mut output, &[]);
    assert_eq!(outcome.status, PluginStatus::Ready);
    assert!(!outcome.bypassed);
    assert!(outcome.fault.is_none());
    assert_eq!(outcome.generation, WorkerGeneration(1));
    assert_eq!(outcome.latency_samples, 0);
    assert_eq!(output, [0.5, -0.5, 0.25, -0.25, 0.4, -0.2, 0.1, -0.1]);

    // Apply sample-accurate gain automation at frame 2.
    let changes = [ParamChange {
        sample_offset: 2,
        param_id: 0,
        value: 0.25,
    }];
    let outcome = gain_sup.process_stereo_block(&input, &mut output, &changes);
    assert_eq!(outcome.status, PluginStatus::Ready);
    assert_eq!(output, [0.5, -0.5, 0.25, -0.25, 0.2, -0.1, 0.05, -0.05]);

    let saved = gain_sup.save_state().expect("save gain state");
    assert_eq!(saved, 0.25_f32.to_le_bytes());

    // Load 2.0 gain state and verify audio reflects restored state.
    gain_sup
        .load_state(&2.0_f32.to_le_bytes())
        .expect("load gain state");
    let small_in = [0.25_f32, -0.25];
    let mut small_out = [0.0_f32; 2];
    let outcome = gain_sup.process_stereo_block(&small_in, &mut small_out, &[]);
    assert_eq!(outcome.status, PluginStatus::Ready);
    assert_eq!(small_out, [0.5, -0.5]);
    gain_sup.shutdown();

    // DelayLatency(2) reports latency = 2 frames and delays stereo signal by 2 frames.
    let mut delay_sup =
        PluginWorkerSupervisor::spawn(base_config(), WorkerPluginSpec::DelayLatency(2))
            .expect("spawn delay");
    assert_eq!(delay_sup.latency_samples(), 2);
    assert_eq!(delay_sup.query_latency().expect("delay latency"), 2);

    let block0_in = [0.1_f32, -0.1, 0.2, -0.2, 0.3, -0.3, 0.4, -0.4];
    let mut block0_out = [0.0_f32; 8];
    let out0 = delay_sup.process_stereo_block(&block0_in, &mut block0_out, &[]);
    assert_eq!(out0.status, PluginStatus::Ready);
    assert_eq!(out0.latency_samples, 2);
    assert_eq!(block0_out, [0.0, 0.0, 0.0, 0.0, 0.1, -0.1, 0.2, -0.2]);

    let block1_in = [0.5_f32, -0.5, 0.6, -0.6, 0.0, 0.0, 0.0, 0.0];
    let mut block1_out = [0.0_f32; 8];
    let out1 = delay_sup.process_stereo_block(&block1_in, &mut block1_out, &[]);
    assert_eq!(out1.status, PluginStatus::Ready);
    assert_eq!(block1_out, [0.3, -0.3, 0.4, -0.4, 0.5, -0.5, 0.6, -0.6]);
    delay_sup.shutdown();
}

#[test]
fn worker_crash_abort_survives_bypasses_and_respawns_next_generation() {
    let crash_cfg = base_config().with_process_timeout(Duration::from_secs(3));
    let mut sup = PluginWorkerSupervisor::spawn(crash_cfg, WorkerPluginSpec::CrashOnBlock(2))
        .expect("spawn crash worker");
    let pid_gen1 = sup.child_pid().expect("gen 1 pid");
    assert_eq!(sup.generation(), WorkerGeneration(1));

    let input = [0.25_f32, -0.25, 0.75, -0.75];
    let mut output = [0.0_f32; 4];

    // Blocks 0 and 1 succeed normally.
    for _ in 0..2 {
        let outcome = sup.process_stereo_block(&input, &mut output, &[]);
        assert_eq!(outcome.status, PluginStatus::Ready);
        assert!(!outcome.bypassed);
        assert!(outcome.fault.is_none());
        assert_eq!(output, input);
    }

    // Block 2 triggers std::process::abort() inside the OS worker subprocess.
    let crash_in = [0.4_f32, -0.6, 0.8, -0.2];
    let mut crash_out = [99.0_f32; 4];
    let crash_outcome = sup.process_stereo_block(&crash_in, &mut crash_out, &[]);
    assert_eq!(crash_outcome.status, PluginStatus::Crashed);
    assert!(crash_outcome.bypassed);
    assert_eq!(crash_out, crash_in);
    assert!(sup.child_pid().is_none());
    assert!(matches!(
        crash_outcome.fault,
        Some(SupervisorFault::WorkerCrashed {
            generation: WorkerGeneration(1),
            ..
        })
    ));

    // Subsequent block while crashed stays safely bypassed without hanging.
    let mut post_crash_out = [0.0_f32; 4];
    let bypass_outcome = sup.process_stereo_block(&crash_in, &mut post_crash_out, &[]);
    assert_eq!(bypass_outcome.status, PluginStatus::Crashed);
    assert!(bypass_outcome.bypassed);
    assert_eq!(post_crash_out, crash_in);

    // Respawn on incremented generation (gen 2) and resume processing.
    let gen2 = sup.respawn().expect("respawn worker");
    assert_eq!(gen2, WorkerGeneration(2));
    assert_eq!(sup.generation(), WorkerGeneration(2));
    assert_eq!(sup.status(), PluginStatus::Ready);
    assert!(sup.last_fault().is_none());
    let pid_gen2 = sup.child_pid().expect("gen 2 pid");
    assert_ne!(pid_gen2, pid_gen1);

    let mut resumed_out = [0.0_f32; 4];
    let resumed = sup.process_stereo_block(&input, &mut resumed_out, &[]);
    assert_eq!(resumed.status, PluginStatus::Ready);
    assert!(!resumed.bypassed);
    assert!(resumed.fault.is_none());
    assert_eq!(resumed.generation, WorkerGeneration(2));
    assert_eq!(resumed_out, input);

    // Respawn with a Gain plugin on gen 3 and verify live DSP execution.
    let gen3 = sup
        .respawn_with_spec(WorkerPluginSpec::Gain(0.5))
        .expect("respawn gain");
    assert_eq!(gen3, WorkerGeneration(3));
    let mut gain_out = [0.0_f32; 4];
    let gain_res = sup.process_stereo_block(&input, &mut gain_out, &[]);
    assert_eq!(gain_res.status, PluginStatus::Ready);
    assert_eq!(gain_res.generation, WorkerGeneration(3));
    assert_eq!(gain_out, [0.125, -0.125, 0.375, -0.375]);
    sup.shutdown();
}

#[test]
fn worker_hang_triggers_watchdog_kill_within_budget_and_bypasses() {
    let config = base_config().with_process_timeout(Duration::from_millis(120));
    let mut sup =
        PluginWorkerSupervisor::spawn(config, WorkerPluginSpec::HangMs(5_000)).expect("spawn hang");

    let input = [0.3_f32, -0.3, 0.6, -0.6];
    let mut output = [0.0_f32; 4];

    let started = Instant::now();
    let outcome = sup.process_stereo_block(&input, &mut output, &[]);
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(1_500),
        "watchdog took too long to kill hung worker: {elapsed:?}"
    );
    assert_eq!(outcome.status, PluginStatus::Crashed);
    assert!(outcome.bypassed);
    assert_eq!(output, input);
    assert!(sup.child_pid().is_none());
    assert!(matches!(
        outcome.fault,
        Some(SupervisorFault::WatchdogTimeout {
            generation: WorkerGeneration(1),
            ..
        })
    ));

    // Respawn into a healthy worker after watchdog kill.
    let gen2 = sup
        .respawn_with_spec(WorkerPluginSpec::Gain(1.0))
        .expect("respawn after hang");
    assert_eq!(gen2, WorkerGeneration(2));
    let mut healthy_out = [0.0_f32; 4];
    let ok_outcome = sup.process_stereo_block(&input, &mut healthy_out, &[]);
    assert_eq!(ok_outcome.status, PluginStatus::Ready);
    assert!(!ok_outcome.bypassed);
    assert_eq!(healthy_out, input);
    sup.shutdown();
}

#[test]
fn worker_emit_nan_is_sanitized_and_switched_to_safe_bypass() {
    let mut sup = PluginWorkerSupervisor::spawn(base_config(), WorkerPluginSpec::EmitNanOnBlock(1))
        .expect("spawn nan worker");

    let input = [0.2_f32, -0.2, 0.4, -0.4, 0.6, -0.6, 0.8, -0.8];
    let mut output = [0.0_f32; 8];

    // Block 0 is clean.
    let ok0 = sup.process_stereo_block(&input, &mut output, &[]);
    assert_eq!(ok0.status, PluginStatus::Ready);
    assert!(!ok0.bypassed);
    assert_eq!(output, input);

    // Block 1 emits NaN/+Inf/-Inf; host must bypass with zero non-finite samples.
    let mut nan_out = [f32::NAN; 8];
    let fault1 = sup.process_stereo_block(&input, &mut nan_out, &[]);
    assert_eq!(fault1.status, PluginStatus::Bypassed);
    assert!(fault1.bypassed);
    assert!(nan_out.iter().all(|s| s.is_finite()));
    assert_eq!(nan_out, input);
    assert_eq!(
        fault1.fault,
        Some(SupervisorFault::NonFiniteOutput {
            generation: WorkerGeneration(1),
            block_index: 1,
            non_finite_count: 8,
        })
    );
    sup.shutdown();

    // Verify Silence bypass policy zeros output cleanly on non-finite response.
    let silence_cfg = base_config().with_bypass_policy(BypassOnFaultPolicy::Silence);
    let mut silence_sup =
        PluginWorkerSupervisor::spawn(silence_cfg, WorkerPluginSpec::EmitNanOnBlock(0))
            .expect("spawn nan silence");
    let mut silence_out = [1.0_f32; 8];
    let fault0 = silence_sup.process_stereo_block(&input, &mut silence_out, &[]);
    assert_eq!(fault0.status, PluginStatus::Bypassed);
    assert!(fault0.bypassed);
    assert!(silence_out.iter().all(|s| *s == 0.0));
    silence_sup.shutdown();
}

#[test]
fn worker_generation_fencing_rejects_stale_replies_and_stale_requests() {
    // 1. Supervisor-side generation fence rejects stale gen 1 replies after respawn to gen 2.
    let mut sup =
        PluginWorkerSupervisor::spawn(base_config(), WorkerPluginSpec::Gain(1.0)).expect("spawn");
    assert_eq!(sup.generation(), WorkerGeneration(1));
    let gen2 = sup.respawn().expect("respawn to gen 2");
    assert_eq!(gen2, WorkerGeneration(2));

    let stale_reply = WorkerResponse::Processed {
        generation: WorkerGeneration(1),
        latency_samples: 0,
        stereo_f32_samples: vec![0.5, -0.5],
    };
    let rejected = sup.validate_response(stale_reply);
    assert_eq!(
        rejected,
        Err(SupervisorFault::StaleGeneration {
            expected: WorkerGeneration(2),
            got: WorkerGeneration(1),
        })
    );
    assert_eq!(sup.stale_replies_dropped(), 1);

    let active_reply = WorkerResponse::Ready {
        generation: WorkerGeneration(2),
        latency_samples: 0,
    };
    assert!(sup.validate_response(active_reply).is_ok());
    assert_eq!(sup.stale_replies_dropped(), 1);
    sup.shutdown();

    // 2. Worker-side generation fence rejects ProcessBlock tagged with a stale generation.
    let mut child = Command::new(worker_bin())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn raw worker");
    let mut stdin = BufWriter::new(child.stdin.take().expect("stdin"));
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut tx_buf = Vec::new();
    let mut rx_buf = Vec::new();

    write_command(
        &mut stdin,
        &WorkerCommand::Handshake(WorkerHandshake::new(WorkerGeneration(5), 48_000, 128)),
        &mut tx_buf,
    )
    .expect("handshake");
    assert_eq!(
        read_response(&mut stdout, &mut rx_buf).expect("handshake resp"),
        WorkerResponse::Ready {
            generation: WorkerGeneration(5),
            latency_samples: 0,
        }
    );

    write_command(
        &mut stdin,
        &WorkerCommand::LoadDescriptor(WorkerPluginSpec::Gain(1.0)),
        &mut tx_buf,
    )
    .expect("load");
    assert_eq!(
        read_response(&mut stdout, &mut rx_buf).expect("load resp"),
        WorkerResponse::Ready {
            generation: WorkerGeneration(5),
            latency_samples: 0,
        }
    );

    write_command(
        &mut stdin,
        &WorkerCommand::ProcessBlock {
            generation: WorkerGeneration(4),
            block_index: 0,
            num_frames: 2,
            stereo_f32_samples: vec![0.1, -0.1, 0.2, -0.2],
            param_changes: Vec::new(),
            midi_events: Vec::new(),
        },
        &mut tx_buf,
    )
    .expect("stale process");
    match read_response(&mut stdout, &mut rx_buf).expect("fault resp") {
        WorkerResponse::Fault {
            generation, code, ..
        } => {
            assert_eq!(generation, WorkerGeneration(5));
            assert_eq!(code, WorkerFaultCode::StaleGeneration);
        }
        other => panic!("expected StaleGeneration fault, got {other:?}"),
    }

    write_command(&mut stdin, &WorkerCommand::Shutdown, &mut tx_buf).expect("shutdown");
    let _ = read_response(&mut stdout, &mut rx_buf);
    drop(stdin);
    let exit = child.wait().expect("reap raw worker");
    assert!(exit.success());
}
