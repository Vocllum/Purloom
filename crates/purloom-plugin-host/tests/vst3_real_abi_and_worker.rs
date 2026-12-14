use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use purloom_plugin_host::vst3::abi::{
    tuid_from_hex, tuid_from_u32s_unix, tuid_from_u32s_windows, tuid_to_hex, IID_FUNKNOWN,
    IID_ICOMPONENT,
};
use purloom_plugin_host::{
    default_vst3_search_paths, default_vst3_search_paths_for_target, discover_vst3_candidates,
    fingerprint_vst3_candidate, plugin_format_status, resolve_vst3_binary_path,
    BypassOnFaultPolicy, Event, EventKind, OutOfProcessWorkerProbe, ParamModEvent, PluginFormat,
    PluginFormatStatus, PluginHostBackend, PluginInstance, PluginScanCache, PluginScanner,
    PluginStatus, PluginWorkerSupervisor, ScannerConfig, SupervisorConfig, Vst3HostBackend,
    Vst3Library, Vst3StateEnvelope, WorkerGeneration, WorkerPluginSpec, WorkerSupervisorBackend,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("purloom-vst3-abi-{label}-{pid}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn worker_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_purloom-plugin-worker"))
}

const TEST_SYNTH_PLUGIN_SRC: &str = include_str!("fixtures/vst3_synth.rs.in");

fn build_test_vst3_bundle(root: &Path) -> PathBuf {
    let src_path = root.join("test_synth_vst3.rs");
    fs::write(&src_path, TEST_SYNTH_PLUGIN_SRC).expect("write test synth vst3 source");

    let bundle_dir = root.join("TestSynth.vst3");
    let (arch_dir, binary) = if cfg!(target_os = "macos") {
        ("MacOS".to_owned(), "TestSynth")
    } else {
        (format!("{}-linux", std::env::consts::ARCH), "TestSynth.so")
    };
    let contents = bundle_dir.join("Contents");
    let bin_dir = contents.join(arch_dir);
    fs::create_dir_all(&bin_dir).expect("create vst3 bundle dirs");
    #[cfg(target_os = "macos")]
    fs::write(
        contents.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.purloom.TestSynth</string>
<key>CFBundleExecutable</key><string>TestSynth</string>
<key>CFBundlePackageType</key><string>BNDL</string>
</dict></plist>"#,
    )
    .unwrap();
    let so_path = bin_dir.join(binary);

    let status = Command::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=cdylib",
            "-C",
            "opt-level=1",
            "-o",
        ])
        .arg(&so_path)
        .arg(&src_path)
        .status()
        .expect("invoke rustc for test vst3 cdylib");
    assert!(status.success(), "rustc failed compiling TestSynth.so");
    bundle_dir
}

#[cfg(target_os = "macos")]
#[test]
fn bundle_entry_receives_the_plugins_bundle() {
    let root = TempDirGuard::new("bundle");
    let bundle = build_test_vst3_bundle(root.path());
    let library = Vst3Library::load(&bundle).unwrap();
    assert_eq!(library.descriptors(&bundle).unwrap()[0].name, "TestSynth");
}

#[cfg(target_os = "linux")]
mod faults {
    use super::*;
    use purloom_plugin_host::{PluginError, Vst3PluginInstance};

    struct Fixture {
        root: TempDirGuard,
        bundle: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let root = TempDirGuard::new(label);
            let bundle = build_test_vst3_bundle(root.path());
            Self { root, bundle }
        }

        fn instantiate(&self, fault: &str) -> Result<Vst3PluginInstance, PluginError> {
            fs::write(self.root.path().join("test_synth_vst3.rs.fault"), fault).unwrap();
            fs::write(self.root.path().join("test_synth_vst3.rs.trace"), "").unwrap();
            let library = std::sync::Arc::new(Vst3Library::load(&self.bundle)?);
            let desc = library.descriptors(&self.bundle)?.remove(0);
            Vst3PluginInstance::instantiate_from_library(library, &desc, 48_000, 64)
        }

        fn trace(&self) -> String {
            fs::read_to_string(self.root.path().join("test_synth_vst3.rs.trace")).unwrap()
        }
    }

    #[test]
    fn zero_input_instrument_keeps_note_edges_across_native_worker_and_bridge_blocks() {
        let fixture = Fixture::new("instrument-edges");
        let mut native = fixture.instantiate("instrument").unwrap();
        let latency = native.latency_frames();
        check_instrument_edges(&mut native, 0);
        drop(native);

        let desc = Vst3Library::load(&fixture.bundle)
            .unwrap()
            .descriptors(&fixture.bundle)
            .unwrap()
            .remove(0);
        assert!(desc.supports_note_input);
        let cfg = SupervisorConfig::default()
            .with_worker_binary(worker_bin())
            .with_audio_format(48_000, 64)
            .with_process_timeout(Duration::from_secs(5));
        let mut backend = WorkerSupervisorBackend::new(cfg.clone());
        let mut worker = PluginWorkerSupervisor::spawn(cfg, backend.resolve_spec(&desc).unwrap())
            .unwrap()
            .for_offline_render();
        assert_eq!(worker.latency_frames(), latency);
        check_instrument_edges(&mut worker, 0);
        worker.shutdown();

        let mut bridge = backend.instantiate(&desc, 48_000, 64).unwrap();
        assert_eq!(bridge.latency_frames(), latency + 64);
        check_instrument_edges(bridge.as_mut(), 64);
        check_bridge_overload(bridge.as_mut());
    }

    #[test]
    fn overload_reset_still_uses_the_subprocess_watchdog() {
        let desc =
            purloom_plugin_host::make_mock_descriptor(1, "hung.reset", PluginFormat::Vst3, 0);
        let config = SupervisorConfig::default()
            .with_worker_binary(worker_bin())
            .with_process_timeout(Duration::from_millis(120));
        let mut backend = WorkerSupervisorBackend::new(config)
            .with_spec_override(desc.stable_id.clone(), WorkerPluginSpec::HangMs(5_000));
        let mut bridge = backend.instantiate(&desc, 48_000, 64).unwrap();
        let panic = Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::AllSoundOff,
        };
        let start = std::time::Instant::now();
        assert!(matches!(
            bridge.process(&[], &mut [&mut [0.0; 64]], &[panic; 129], &[]),
            Err(PluginError::ProcessFailed(_))
        ));
        // No regular audio request reaches this worker: only the release can trigger the watchdog.
        while bridge.save_opaque_state().is_ok() {
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "worker remained live"
            );
            thread::yield_now();
        }
        assert!(matches!(
            bridge.process(&[], &mut [&mut [0.0; 64]], &[], &[]),
            Err(PluginError::WorkerTimedOut { .. })
        ));
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "waited out the simulated hang"
        );
    }

    fn check_bridge_overload(bridge: &mut dyn PluginInstance) {
        fn wait_for_voice(bridge: &mut dyn PluginInstance, active: bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let state =
                    Vst3StateEnvelope::decode(&bridge.save_opaque_state().unwrap()).unwrap();
                if state.component_state[8] == u8::from(active) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "worker voice did not become active={active}"
                );
                thread::yield_now();
            }
        }

        let on = Event {
            sample_offset: 7,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 2,
                key: 67,
                note_id: 11,
                velocity: 0.25,
            },
        };
        let panic = Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::AllSoundOff,
        };
        let mut left = [0.0; 64];
        let mut right = [0.0; 64];
        bridge
            .process(&[], &mut [&mut left, &mut right], &[on], &[])
            .unwrap();
        wait_for_voice(bridge, true);

        let mut oversized = [on; 129];
        oversized[128] = Event {
            sample_offset: 63,
            ..panic
        };
        assert!(bridge
            .process(&[], &mut [&mut left, &mut right], &oversized, &[])
            .is_err());
        wait_for_voice(bridge, false);
        assert_eq!(
            [left, right],
            [[0.0; 64]; 2],
            "old voice returned on rejection"
        );

        bridge
            .process(&[], &mut [&mut left, &mut right], &[on], &[])
            .unwrap();
        wait_for_voice(bridge, true);
        assert_eq!([left, right], [[0.0; 64]; 2], "stale worker reply");
        bridge
            .process(&[], &mut [&mut left, &mut right], &[panic], &[])
            .unwrap();
        wait_for_voice(bridge, false);
        for i in 0..64 {
            let voice = if i < 7 { 0.0 } else { 0.125 };
            assert_eq!(
                [left[i], right[i]],
                [voice, -voice],
                "fresh attack frame {i}"
            );
        }
    }

    fn check_instrument_edges(instance: &mut dyn PluginInstance, bridge_delay: usize) {
        use std::time::Instant;

        let on = |note_id, velocity| EventKind::NoteOn {
            channel: 2,
            key: 67,
            note_id,
            velocity,
        };
        let off = |note_id| EventKind::NoteOff {
            channel: 2,
            key: 67,
            note_id,
            velocity: 0.0,
        };
        let notes = [
            (7, on(1, 0.5)),
            (8, off(1)),
            (8, on(2, 0.25)),
            (14, on(3, 0.5)),
            (25, off(2)),
            (63, off(3)),
            (64, on(4, 0.75)),
            (71, EventKind::AllNotesOff),
            (71, on(5, 0.125)),
            (92, off(4)),
            (127, EventKind::AllSoundOff),
            (128, on(6, 0.5)),
            (130, off(6)),
        ];
        let mut expected = vec![[0.0; 2]; bridge_delay];
        let mut start = 0;
        for (block, frames) in [8, 1, 17, 38, 64, 7, 64, 64].into_iter().enumerate() {
            let gain = if block % 2 == 0 { 0.25_f32 } else { 0.5 };
            let mut events = vec![Event {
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
            }];
            for &(frame, kind) in &notes {
                if (start..start + frames).contains(&frame) {
                    events.push(Event {
                        sample_offset: (frame - start) as u32,
                        flags: 0,
                        kind,
                    });
                }
            }
            let mut left = vec![f32::NAN; frames];
            let mut right = vec![f32::NAN; frames];
            instance
                .process(&[], &mut [&mut left, &mut right], &events, &[])
                .unwrap();
            for i in 0..frames {
                let frame = start + i;
                let velocity = match frame {
                    7 | 25..=62 | 128..=129 => 0.5,
                    8..=13 => 0.25,
                    14..=24 | 64..=70 => 0.75,
                    71..=126 => 0.125,
                    _ => 0.0,
                };
                let voice = gain * velocity;
                expected.push([voice, -voice]);
                assert_eq!(
                    [left[i], right[i]],
                    expected[frame],
                    "bridge delay {bridge_delay}, frame {frame}"
                );
            }
            start += frames;
            // A new gain in the component state acknowledges this block, independent of worker load.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let state =
                    Vst3StateEnvelope::decode(&instance.save_opaque_state().unwrap()).unwrap();
                assert_eq!(&state.component_state[..4], b"TSYN");
                if state.component_state[4..8] == gain.to_le_bytes() {
                    let active = expected.last().unwrap()[0] != 0.0;
                    assert_eq!(state.component_state[8], u8::from(active), "block {block}");
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "worker did not acknowledge block {block}"
                );
                thread::yield_now();
            }
        }
    }

    #[test]
    fn emergency_events_release_held_notes_at_their_sample_offset() {
        let fixture = Fixture::new("notes");
        let mut synth = fixture.instantiate("").unwrap();
        let mut worker = PluginWorkerSupervisor::spawn(
            SupervisorConfig::default()
                .with_worker_binary(worker_bin())
                .with_audio_format(48_000, 64)
                .with_process_timeout(Duration::from_secs(3)),
            WorkerPluginSpec::Vst3 {
                path: fixture.bundle.clone(),
                stable_id: synth.endpoint().component_id.clone(),
            },
        )
        .unwrap();
        check_note_releases(&mut worker);
        worker.shutdown();
        check_note_releases(&mut synth);
    }

    fn check_note_releases(synth: &mut dyn PluginInstance) {
        let mut render = |events: &[Event]| {
            let mut left = [0.0; 8];
            synth
                .process(&[], &mut [&mut left, &mut [0.0; 8]], events, &[])
                .unwrap();
            left
        };
        let event = |sample_offset, kind| Event {
            sample_offset,
            flags: 0,
            kind,
        };
        let on = |key, note_id, velocity| EventKind::NoteOn {
            channel: 3,
            key,
            note_id,
            velocity,
        };
        let off = |key, note_id| EventKind::NoteOff {
            channel: 3,
            key,
            note_id,
            velocity: 0.0,
        };
        for emergency in [EventKind::AllNotesOff, EventKind::AllSoundOff] {
            let before = render(&[
                event(0, on(60, 41, 0.5)),
                event(0, on(60, 42, 0.25)),
                event(1, on(72, 43, 0.125)),
                event(2, off(60, 41)),
            ]);
            assert_eq!(before[0], 0.375);
            assert_eq!(before[1], 0.4375);
            assert_eq!(before[2..], [0.1875; 6]);
            assert_eq!(render(&[]), [0.1875; 8]);
            let after = render(&[
                event(6, on(48, 44, 0.5)),
                event(4, emergency),
                event(
                    2,
                    EventKind::Midi {
                        port_index: 0,
                        data: [0x94, 80, 127],
                    },
                ),
            ]);
            assert_eq!(
                after,
                [0.1875, 0.1875, 0.6875, 0.6875, 0.0, 0.0, 0.25, 0.25]
            );
            assert_eq!(
                render(&[event(0, off(48, 44)), event(1, emergency)]),
                [0.0; 8]
            );
        }
        for controller in [120, 123] {
            let scoped = render(&[
                event(0, on(60, 45, 0.25)),
                event(
                    1,
                    EventKind::Midi {
                        port_index: 0,
                        data: [0x94, 80, 127],
                    },
                ),
                event(
                    2,
                    EventKind::Midi {
                        port_index: 0,
                        data: [0xb4, controller, 0],
                    },
                ),
                event(
                    3,
                    EventKind::NoteChoke {
                        channel: 3,
                        key: 60,
                        note_id: 45,
                    },
                ),
                event(4, EventKind::AllNotesOff),
            ]);
            assert_eq!(scoped, [0.125, 0.625, 0.125, 0.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn emergency_release_does_not_repeat_after_restore_or_a_late_note_off() {
        let fixture = Fixture::new("late-note");
        let mut missed = Vec::new();
        for (restore, other_channel) in [(false, false), (true, false), (false, true)] {
            let mut instance = fixture.instantiate("").unwrap();
            let silent = instance.save_opaque_state().unwrap();
            let event = |kind| Event {
                sample_offset: 0,
                flags: 0,
                kind,
            };
            let on = event(EventKind::NoteOn {
                channel: 0,
                key: 60,
                note_id: 42,
                velocity: 1.0,
            });
            let off = event(EventKind::NoteOff {
                channel: 0,
                key: 60,
                note_id: 42,
                velocity: 0.0,
            });
            let release = event(EventKind::AllNotesOff);
            let mut output = [0.0; 4];
            instance
                .process(&[], &mut [&mut output], &[on], &[])
                .unwrap();
            assert_eq!(output, [0.5; 4]);
            if restore {
                instance.load_opaque_state(&silent).unwrap();
            } else {
                instance
                    .process(&[], &mut [&mut output], &[release], &[])
                    .unwrap();
            }
            if other_channel {
                let other = event(EventKind::NoteOn {
                    channel: 1,
                    key: 60,
                    note_id: 43,
                    velocity: 0.5,
                });
                instance
                    .process(&[], &mut [&mut output], &[other], &[])
                    .unwrap();
                assert_eq!(output, [0.25; 4]);
                instance
                    .process(&[], &mut [&mut output], &[release], &[])
                    .unwrap();
            }
            let next = if restore { release } else { off };
            if instance
                .process(&[], &mut [&mut output], &[next], &[])
                .is_err()
            {
                missed.push(if restore {
                    "after restore"
                } else if other_channel {
                    "after another channel released"
                } else {
                    "late note off"
                });
            } else {
                assert_eq!(output, [0.0; 4]);
            }
        }
        assert!(missed.is_empty(), "repeated note off {missed:?}");
    }

    #[test]
    fn split_controller_failures_unwind_only_completed_steps() {
        let fixture = Fixture::new("split");
        let mut accepted = Vec::new();
        for (fault, teardown) in [
            ("create", "component "),
            ("initialize", "component "),
            ("handler", "controller component "),
            ("connect-component", "controller component "),
            (
                "connect-controller",
                "disconnect-component controller component ",
            ),
        ] {
            let result = fixture.instantiate(fault);
            if !matches!(result, Err(PluginError::InitFailed(_))) {
                accepted.push(fault);
                continue;
            }
            assert_eq!(fixture.trace(), teardown, "{fault}");
        }
        assert!(accepted.is_empty(), "missing InitFailed for {accepted:?}");
        let instance = fixture.instantiate("no-points").unwrap();
        assert!(!instance.endpoint().connected);
        drop(instance);
        let instance = fixture.instantiate("").unwrap();
        assert!(instance.endpoint().connected);
        drop(instance);
        let trace = fixture.trace();
        for action in [
            "disconnect-controller",
            "disconnect-component",
            "controller",
            "component",
        ] {
            assert_eq!(
                trace
                    .split_whitespace()
                    .filter(|part| *part == action)
                    .count(),
                1,
                "{trace}"
            );
        }
    }

    #[test]
    fn state_reader_does_not_substitute_cached_bytes_when_the_worker_cannot_save_vst3_state() {
        let fixture = Fixture::new("worker-state-reader");
        let desc = Vst3Library::load(&fixture.bundle)
            .unwrap()
            .descriptors(&fixture.bundle)
            .unwrap()
            .remove(0);
        let mut backend = WorkerSupervisorBackend::new(
            SupervisorConfig::default().with_worker_binary(worker_bin()),
        );
        let mut live = backend.instantiate(&desc, 48_000, 64).unwrap();
        let reader = backend.take_state_reader().unwrap();
        let timeout = Duration::from_secs(3);
        let mut envelope = Vst3StateEnvelope::decode(&reader.snapshot(timeout).unwrap()).unwrap();
        envelope.component_state[4..8].copy_from_slice(&0.75_f32.to_le_bytes());
        envelope.controller_state[4..8].copy_from_slice(&0x42ABCDEF_u32.to_le_bytes());
        let saved = envelope.encode();
        live.load_opaque_state(&saved).unwrap();
        assert_eq!(reader.snapshot(timeout).unwrap(), saved);
        let flag = fixture.root.path().join("test_synth_vst3.rs.fault");
        for fault in ["get-component-state", "get-controller-state"] {
            fs::write(&flag, fault).unwrap();
            assert!(
                reader.snapshot(timeout).is_err(),
                "returned old state on {fault}"
            );
            fs::write(&flag, "").unwrap();
            assert_eq!(reader.snapshot(timeout).unwrap(), saved);
        }
    }

    #[test]
    fn nonempty_state_must_be_restorable_and_resavable() {
        let fixture = Fixture::new("state");
        let mut first = fixture.instantiate("").unwrap();
        let mut envelope = Vst3StateEnvelope::decode(&first.save_opaque_state().unwrap()).unwrap();
        drop(first);
        envelope.component_state[4..8].copy_from_slice(&0.75_f32.to_le_bytes());
        envelope.controller_state[4..8].copy_from_slice(&0x42ABCDEF_u32.to_le_bytes());
        let saved = envelope.encode();
        let mut accepted = Vec::new();
        for fault in [
            "no-controller",
            "set-controller-state",
            "set-component-state",
            "reject-after-write",
        ] {
            let mut instance = fixture.instantiate(fault).unwrap();
            let original = instance.save_opaque_state().unwrap();
            if !matches!(
                instance.load_opaque_state(&saved),
                Err(PluginError::StateLoadFailed(_))
            ) {
                accepted.push(fault);
            }
            assert!(!instance.edit_guard().is_restoring_state());
            if instance.save_opaque_state().unwrap() != original {
                accepted.push(fault);
            }
        }
        for fault in ["get-controller-state", "get-component-state"] {
            let mut reader = fixture.instantiate(fault).unwrap();
            reader.load_opaque_state(&saved).unwrap();
            if !matches!(
                reader.save_opaque_state(),
                Err(PluginError::StateSaveFailed(_))
            ) {
                accepted.push(fault);
            }
        }
        assert!(
            accepted.is_empty(),
            "unexpected state result or mutation for {accepted:?}"
        );
        let mut reopened = fixture.instantiate("").unwrap();
        reopened.load_opaque_state(&saved).unwrap();
        assert_eq!(reopened.save_opaque_state().unwrap(), saved);
    }

    #[test]
    fn reject_incompatible_buses_before_starting_processing() {
        let fixture = Fixture::new("buses");
        let mut accepted = Vec::new();
        for fault in [
            "reject-stereo",
            "mono",
            "bad-channel-count",
            "extra-output",
            "zero-output",
            "reject-audio",
            "reject-events",
        ] {
            let result = fixture.instantiate(fault);
            if !matches!(result, Err(PluginError::ActivationFailed { .. })) {
                accepted.push(fault);
                continue;
            }
            let trace = fixture.trace();
            assert!(
                !trace.contains("processing") && !trace.contains("active"),
                "{fault}: {trace}"
            );
            let released: Vec<_> = trace
                .split_whitespace()
                .filter(|s| s.starts_with("bus-"))
                .collect();
            let expected = match fault {
                "reject-audio" => vec!["bus-in"],
                "reject-events" => vec!["bus-out", "bus-in"],
                _ => vec![],
            };
            assert_eq!(released, expected, "{fault}");
        }
        assert!(
            accepted.is_empty(),
            "missing ActivationFailed for {accepted:?}"
        );
        let mut instrument = fixture.instantiate("instrument").unwrap();
        instrument
            .process(&[], &mut [&mut [0.0; 8], &mut [0.0; 8]], &[], &[])
            .unwrap();
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn vst3_event_matches_the_64_bit_sdk_layout() {
    use purloom_plugin_host::vst3::abi::{Vst3Event, Vst3EventData};
    use std::mem::{align_of, offset_of, size_of};

    assert_eq!(
        (
            offset_of!(Vst3Event, data),
            size_of::<Vst3Event>(),
            align_of::<Vst3EventData>()
        ),
        (24, 48, 8)
    );
}

#[test]
fn vst3_tuid_layouts_paths_discovery_and_format_status() {
    let unix_id = tuid_from_u32s_unix(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    assert_eq!(
        unix_id,
        [
            0xE8, 0x31, 0xFF, 0x31, 0xF2, 0xD5, 0x43, 0x01, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69,
            0x78, 0x02
        ]
    );
    let win_id = tuid_from_u32s_windows(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    assert_eq!(
        win_id,
        [
            0x31, 0xFF, 0x31, 0xE8, 0xD5, 0xF2, 0x01, 0x43, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69,
            0x78, 0x02
        ]
    );
    assert_eq!(
        tuid_from_hex(&tuid_to_hex(&IID_ICOMPONENT)),
        Some(IID_ICOMPONENT)
    );
    assert_ne!(IID_FUNKNOWN, IID_ICOMPONENT);

    let linux_paths = default_vst3_search_paths_for_target("linux", None, None, Some("/home/bob"));
    assert_eq!(
        linux_paths,
        vec![
            PathBuf::from("/usr/lib/vst3"),
            PathBuf::from("/usr/local/lib/vst3"),
            PathBuf::from("/home/bob/.vst3"),
        ]
    );
    let mac_paths = default_vst3_search_paths_for_target("macos", None, None, Some("/Users/bob"));
    assert_eq!(
        mac_paths,
        vec![
            PathBuf::from("/Library/Audio/Plug-Ins/VST3"),
            PathBuf::from("/Users/bob/Library/Audio/Plug-Ins/VST3"),
        ]
    );
    let win_paths = default_vst3_search_paths_for_target(
        "windows",
        Some(r"C:\Program Files\Common Files"),
        Some(r"C:\Users\Bob\AppData\Local"),
        None,
    );
    assert_eq!(
        win_paths,
        vec![
            PathBuf::from(r"C:\Program Files\Common Files").join("VST3"),
            PathBuf::from(r"C:\Users\Bob\AppData\Local")
                .join("Programs")
                .join("Common")
                .join("VST3"),
        ]
    );
    assert!(!default_vst3_search_paths().is_empty());

    assert!(matches!(
        plugin_format_status(PluginFormat::Vst3),
        PluginFormatStatus::Supported {
            out_of_process: true,
            ..
        }
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn real_vst3_cdylib_scanner_in_process_and_out_of_process_worker_with_midi_ipc_and_respawn() {
    let dir = TempDirGuard::new("real-e2e");
    let plugins_dir = dir.path().join("plugins");
    fs::create_dir_all(&plugins_dir).expect("create plugins dir");

    let bundle_path = build_test_vst3_bundle(&plugins_dir);
    let resolved_so = resolve_vst3_binary_path(&bundle_path);
    assert!(
        resolved_so.is_file(),
        "resolved .so must exist: {}",
        resolved_so.display()
    );

    // Discovery stops descending at .vst3 bundle dir and fingerprints the binary cleanly.
    let discovered = discover_vst3_candidates(&[plugins_dir.clone()]);
    assert_eq!(discovered, vec![bundle_path.clone()]);
    let fp = fingerprint_vst3_candidate(&bundle_path).expect("fingerprint vst3 bundle");
    assert!(fp.size_bytes > 0);
    assert_eq!(fp.blake3_hex.len(), 64);

    // (a) Out-of-process PluginScanner discovers, probes via --probe-vst3, and caches FORMAT_VST3.
    let cache_path = dir.path().join("vst3-scan.cache");
    let scan_cfg = ScannerConfig::only_paths(vec![plugins_dir.clone()])
        .with_cache_path(&cache_path)
        .with_probe_timeout(Duration::from_secs(5));
    let probe1 =
        OutOfProcessWorkerProbe::new(Duration::from_secs(5)).with_worker_binary(worker_bin());
    let mut scanner1 = PluginScanner::with_probe(scan_cfg.clone(), probe1).expect("init scanner1");
    let rep1 = scanner1.scan().expect("scan1");
    assert_eq!(rep1.discovered_candidates, 1);
    assert_eq!(rep1.probed_count, 1);
    assert_eq!(rep1.quarantined.len(), 0);
    assert_eq!(rep1.verified.len(), 1);
    let desc = rep1.verified[0].clone();
    assert_eq!(desc.format, PluginFormat::Vst3);
    assert_eq!(desc.name, "TestSynth");
    assert_eq!(desc.vendor, "PurloomCleanroom");
    assert_eq!(desc.version, "1.2.3");
    assert_eq!(desc.path, bundle_path);

    let reloaded_cache = PluginScanCache::load(&cache_path).expect("reload vst3 cache");
    assert_eq!(reloaded_cache.len(), 1);
    let probe2 =
        OutOfProcessWorkerProbe::new(Duration::from_secs(5)).with_worker_binary(worker_bin());
    let mut scanner2 = PluginScanner::with_probe(scan_cfg, probe2).expect("init scanner2");
    let rep2 = scanner2.scan().expect("scan2");
    assert_eq!(rep2.probed_count, 0);
    assert_eq!(rep2.cache_hits_verified, 1);
    assert_eq!(rep2.verified, rep1.verified);

    // (b) In-process Vst3Library + Vst3PluginInstance + Vst3HostBackend:
    // latency=48, split IConnectionPoint, NoteOn + param automation + state + echo suppression.
    let lib = std::sync::Arc::new(Vst3Library::load(&bundle_path).expect("load Vst3Library"));
    assert_eq!(lib.descriptors(&bundle_path).expect("descs").len(), 1);
    let mut direct_inst =
        purloom_plugin_host::Vst3PluginInstance::instantiate_from_library(lib, &desc, 48_000, 128)
            .expect("instantiate direct Vst3PluginInstance");
    assert!(!direct_inst.endpoint().single_component_effect);
    assert!(direct_inst.endpoint().connected);
    assert!(
        direct_inst.edit_guard().suppressed_echo_edits() >= 1,
        "initial setComponentState echo edit must be suppressed by Vst3EditGuard"
    );
    let direct_saved = direct_inst
        .save_opaque_state()
        .expect("save direct vst3 state");
    let echoes_before_load = direct_inst.edit_guard().suppressed_echo_edits();
    direct_inst
        .load_opaque_state(&direct_saved)
        .expect("load direct vst3 state");
    assert!(
        direct_inst.edit_guard().suppressed_echo_edits() > echoes_before_load,
        "load_opaque_state echo edit must be suppressed by Vst3EditGuard"
    );
    drop(direct_inst);

    let mut in_proc_backend = Vst3HostBackend::new();
    let scanned_in_proc = in_proc_backend.scan(&[plugins_dir]);
    assert_eq!(scanned_in_proc.len(), 1);
    let mut in_proc = in_proc_backend
        .instantiate(&desc, 48_000, 128)
        .expect("in-process instantiate TestSynth");
    assert_eq!(in_proc.latency_frames(), 48);

    let silence = [0.0_f32; 16];
    let mut out_l = [0.0_f32; 16];
    let mut out_r = [0.0_f32; 16];
    let note_on_and_param = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 60,
                note_id: 1,
                velocity: 0.8,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.5,
            },
        },
    ];
    let param_mods = [ParamModEvent {
        sample_offset: 0,
        param_id: 0,
        cookie: 0,
        note_id: -1,
        port_index: 0,
        channel: 0,
        key: 0,
        amount: 0.25,
    }];
    in_proc
        .process(
            &[&silence, &silence],
            &mut [&mut out_l, &mut out_r],
            &note_on_and_param,
            &param_mods,
        )
        .expect("in-process vst3 process");
    // gain = 0.5 + 0.25 = 0.75, velocity = 0.8 => voice = +0.6 on L, -0.6 on R
    assert!(
        (out_l[0] - 0.6).abs() < 1e-4,
        "expected 0.6, got {}",
        out_l[0]
    );
    assert!(
        (out_r[0] + 0.6).abs() < 1e-4,
        "expected -0.6, got {}",
        out_r[0]
    );

    let saved_in_proc = in_proc.save_opaque_state().expect("save in-process state");
    let env = Vst3StateEnvelope::decode(&saved_in_proc).expect("decode Vst3StateEnvelope");
    assert_eq!(&env.component_state[0..4], b"TSYN");
    assert_eq!(&env.controller_state[0..4], b"TCTR");

    // Change gain to 0.1 and turn note off, then restore saved state.
    let note_off_and_low_gain = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOff {
                channel: 0,
                key: 60,
                note_id: 1,
                velocity: 0.0,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.1,
            },
        },
    ];
    in_proc
        .process(
            &[&silence, &silence],
            &mut [&mut out_l, &mut out_r],
            &note_off_and_low_gain,
            &[],
        )
        .expect("note off process");
    assert!(out_l[0].abs() < 1e-6);

    in_proc
        .load_opaque_state(&saved_in_proc)
        .expect("restore in-process state");
    let unit_in = [1.0_f32; 16];
    in_proc
        .process(
            &[&unit_in, &unit_in],
            &mut [&mut out_l, &mut out_r],
            &[],
            &[],
        )
        .expect("process after restore");
    // Restored gain = 0.75 (and note_active was saved true, velocity reset to 0 on restore or 0.75 pass-through)
    assert!(
        (out_l[0] - 0.75).abs() < 1e-4,
        "expected restored gain 0.75, got {}",
        out_l[0]
    );
    drop(in_proc);

    // (c1) Out-of-process WorkerSupervisorBackend (WorkerBridgeInstance) with NoteOn + ParamValue IPC.
    let sup_cfg = SupervisorConfig::default()
        .with_worker_binary(worker_bin())
        .with_audio_format(48_000, 128)
        .with_process_timeout(Duration::from_secs(3))
        .with_bypass_policy(BypassOnFaultPolicy::CleanBypass);
    let mut worker_backend = WorkerSupervisorBackend::new(sup_cfg.clone());
    let mut bridged = worker_backend
        .instantiate(&desc, 48_000, 128)
        .expect("WorkerSupervisorBackend instantiate VST3");
    assert_eq!(bridged.latency_frames(), 48 + 128);

    let worker_events = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 64,
                note_id: 2,
                velocity: 0.5,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.8,
            },
        },
    ];
    let mut observed_synth = false;
    for attempt in 0..40 {
        out_l.fill(0.0);
        out_r.fill(0.0);
        let evs: &[Event] = if attempt == 0 { &worker_events } else { &[] };
        bridged
            .process(
                &[&silence, &silence],
                &mut [&mut out_l, &mut out_r],
                evs,
                &[],
            )
            .expect("bridged vst3 process");
        // gain 0.8 * velocity 0.5 = 0.4 on L, -0.4 on R
        if (out_l[0] - 0.4).abs() < 1e-4 && (out_r[0] + 0.4).abs() < 1e-4 {
            observed_synth = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        observed_synth,
        "WorkerBridgeInstance must deliver MIDI NoteOn + ParamValue across IPC and render 0.4/-0.4; got L={} R={}",
        out_l[0],
        out_r[0]
    );
    drop(bridged);

    // (c2) Direct PluginWorkerSupervisor with Vst3StateEnvelope roundtrip across real crash + respawn!
    let mut sup = PluginWorkerSupervisor::spawn(
        sup_cfg,
        WorkerPluginSpec::Vst3 {
            path: bundle_path,
            stable_id: desc.stable_id,
        },
    )
    .expect("spawn VST3 supervisor");
    assert_eq!(sup.generation(), WorkerGeneration(1));
    assert_eq!(sup.latency_samples(), 48);
    assert_eq!(sup.query_latency().expect("query latency"), 48);

    // Send NoteOn + ParamValue (gain=0.9, velocity=0.5 => voice=0.45) via PluginInstance::process.
    let sup_events = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 67,
                note_id: 3,
                velocity: 0.5,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.9,
            },
        },
    ];
    PluginInstance::process(
        &mut sup,
        &[&silence, &silence],
        &mut [&mut out_l, &mut out_r],
        &sup_events,
        &[],
    )
    .expect("supervisor vst3 process");
    assert!(
        (out_l[0] - 0.45).abs() < 1e-4,
        "expected 0.45, got {}",
        out_l[0]
    );
    assert!(
        (out_r[0] + 0.45).abs() < 1e-4,
        "expected -0.45, got {}",
        out_r[0]
    );

    let worker_saved = sup.save_state().expect("save worker vst3 state");
    let worker_env = Vst3StateEnvelope::decode(&worker_saved).expect("decode worker vst3 envelope");
    assert_eq!(&worker_env.component_state[0..4], b"TSYN");
    assert_eq!(&worker_env.controller_state[0..4], b"TCTR");

    // Force-kill the worker OS subprocess to simulate a real crash.
    let pid = sup.child_pid().expect("worker pid");
    let kill_status = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .expect("kill worker pid");
    assert!(kill_status.success());
    thread::sleep(Duration::from_millis(30));

    let mut crashed_out = [0.0_f32; 8];
    let crash_in = [0.25_f32, -0.25, 0.5, -0.5, 0.25, -0.25, 0.5, -0.5];
    let crash_outcome = sup.process_stereo_block(&crash_in, &mut crashed_out, &[]);
    assert_eq!(crash_outcome.status, PluginStatus::Crashed);
    assert!(crash_outcome.bypassed);
    assert_eq!(crashed_out, crash_in);

    // Respawn: automatically increments generation and restores saved Vst3StateEnvelope!
    let gen2 = sup.respawn().expect("respawn VST3 worker");
    assert_eq!(gen2, WorkerGeneration(2));
    assert_eq!(sup.latency_samples(), 48);

    // Verify restored gain (0.9) is active on the freshly respawned VST3 worker!
    let mut recovered_l = [0.0_f32; 16];
    let mut recovered_r = [0.0_f32; 16];
    PluginInstance::process(
        &mut sup,
        &[&unit_in, &unit_in],
        &mut [&mut recovered_l, &mut recovered_r],
        &[],
        &[],
    )
    .expect("process after crash respawn");
    assert!(
        (recovered_l[0] - 0.9).abs() < 1e-4,
        "expected restored gain 0.9 after crash respawn, got {}",
        recovered_l[0]
    );
    sup.shutdown();
}
