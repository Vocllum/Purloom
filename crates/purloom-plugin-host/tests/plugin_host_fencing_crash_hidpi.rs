use std::path::PathBuf;

use purloom_plugin_host::clap::{
    resolve_clap_binary_path, ClapEventList, CLAP_EVENT_NOTE_ON, CLAP_EVENT_PARAM_MOD,
    CLAP_EVENT_PARAM_VALUE,
};
use purloom_plugin_host::vst3::{
    merge_vst3_param_points, restore_vst3_state, Vst3EditDisposition, Vst3EditEvent, Vst3EditGuard,
    Vst3Endpoint, Vst3HostBackend, Vst3StateEnvelope, Vst3StateTarget,
};
use purloom_plugin_host::{
    make_mock_descriptor, sort_combined_events, sort_descriptors, BypassOnFaultPolicy,
    ControlResponse, CoordinateSpace, EditorCall, EditorLifecycle, EditorSize, EditorSurface,
    EmbeddingMode, Event, EventKind, FaultReason, FlushOutcome, HiDpiScale, HostedPluginSlot,
    LatencyNotifyOutcome, LifecycleMachine, MockPluginBackend, ParamModEvent, PluginError,
    PluginFormat, PluginHostBackend, PluginHostControl, PluginLifecycleState, PluginOpaqueState,
    PluginProcessorNode, PluginStatus, RawWindowHandle, RestoreDisposition, SortedPluginEvent,
    StateRestoreCoalescer, WorkerFence, WorkerGeneration,
};

#[test]
fn plugin_host_fencing_crash_hidpi() {
    let mut backend = MockPluginBackend::new();
    let clap_desc = make_mock_descriptor(1, "com.purloom.mock.clap", PluginFormat::Clap, 32);
    let vst3_desc = make_mock_descriptor(2, "com.purloom.mock.vst3", PluginFormat::Vst3, 64);

    let clap_ctrl = backend.register_plugin(clap_desc.clone(), 0.5);
    let vst3_ctrl = backend.register_plugin(vst3_desc.clone(), 0.75);

    let scanned = backend.scan(&[]);
    assert_eq!(scanned.len(), 2);
    assert_eq!(scanned[0].format, PluginFormat::Clap);
    assert_eq!(scanned[1].format, PluginFormat::Vst3);

    let clap_inst = backend.instantiate(&clap_desc, 48_000, 128).unwrap();
    let vst3_inst = backend.instantiate(&vst3_desc, 48_000, 128).unwrap();

    let mut clap_slot = HostedPluginSlot::new(10, 100, clap_desc, 48_000, 128, clap_inst)
        .with_bypass_policy(BypassOnFaultPolicy::Silence);
    let mut vst3_slot = HostedPluginSlot::new(10, 200, vst3_desc, 48_000, 128, vst3_inst)
        .with_bypass_policy(BypassOnFaultPolicy::CleanBypass);

    assert_eq!(PluginHostControl::latency_frames(&clap_slot), 32);
    assert_eq!(PluginHostControl::latency_frames(&vst3_slot), 64);
    assert_eq!(clap_slot.fence().worker_generation, WorkerGeneration(1));

    let in_buf = [1.0_f32; 4];
    let mut out_buf = [0.0_f32; 4];
    let status = clap_slot.process_rt(&[&in_buf], &mut [&mut out_buf], &[], &[]);
    assert_eq!(status, PluginStatus::Ready);
    assert_eq!(out_buf, [0.5, 0.5, 0.5, 0.5]);

    let stale_fence = WorkerFence {
        session_id: 10,
        worker_generation: WorkerGeneration(0),
        instance_id: 100,
        state_revision: 1,
    };
    assert!(!clap_slot.accept_reply(stale_fence));
    assert_eq!(clap_slot.stale_replies_dropped(), 1);
    assert!(clap_slot
        .handle_control_reply(ControlResponse::Ack { fence: stale_fence })
        .is_none());

    clap_ctrl.set_base_gain(0.25);
    let state_r1 = clap_slot.save_opaque_state(1).unwrap();
    clap_ctrl.set_base_gain(0.5);
    let state_r2 = clap_slot.save_opaque_state(2).unwrap();
    clap_ctrl.set_base_gain(0.8);
    let state_r3 = clap_slot.save_opaque_state(3).unwrap();
    clap_ctrl.set_base_gain(0.1);

    assert!(state_r3.verify_integrity());
    let t1 = clap_slot.enqueue_state_restore(state_r1);
    let t2 = clap_slot.enqueue_state_restore(state_r2);
    let t3 = clap_slot.enqueue_state_restore(state_r3.clone());
    let outcomes = clap_slot.flush_state_restores();
    assert_eq!(
        outcomes,
        vec![
            (t1, RestoreDisposition::Superseded),
            (t2, RestoreDisposition::Superseded),
            (t3, RestoreDisposition::Applied),
        ]
    );
    assert_eq!(clap_slot.fence().state_revision, 3);

    let mut out_after_restore = [0.0_f32; 4];
    assert_eq!(
        clap_slot.process_rt(&[&in_buf], &mut [&mut out_after_restore], &[], &[]),
        PluginStatus::Ready
    );
    assert!((out_after_restore[0] - 0.8).abs() < 1e-6);

    clap_ctrl.inject_fault(FaultReason::ProcessDied(Some(9)));
    let mut crashed_out = [9.0_f32; 4];
    let crash_status = clap_slot.process_rt(&[&in_buf], &mut [&mut crashed_out], &[], &[]);
    assert_eq!(crash_status, PluginStatus::Crashed);
    assert_eq!(
        clap_slot.fault_reason(),
        Some(FaultReason::ProcessDied(Some(9)))
    );
    assert_eq!(clap_slot.faulted_generation(), Some(WorkerGeneration(1)));
    assert_eq!(crashed_out, [0.0, 0.0, 0.0, 0.0]);

    let respawn_outcomes = clap_slot.respawn_if_needed(&mut backend).unwrap();
    assert_eq!(respawn_outcomes.len(), 1);
    assert_eq!(respawn_outcomes[0].1, RestoreDisposition::Applied);
    assert_eq!(PluginHostControl::status(&clap_slot), PluginStatus::Ready);
    assert_eq!(clap_slot.fence().worker_generation, WorkerGeneration(2));
    assert_eq!(clap_ctrl.instantiate_count(), 2);

    let mut recovered_out = [0.0_f32; 4];
    assert_eq!(
        clap_slot.process_rt(&[&in_buf], &mut [&mut recovered_out], &[], &[]),
        PluginStatus::Ready
    );
    assert!((recovered_out[0] - 0.8).abs() < 1e-6);

    vst3_ctrl.set_base_gain(0.6);
    let vst3_saved = vst3_slot.save_opaque_state(1).unwrap();
    assert!(vst3_saved.verify_integrity());

    vst3_ctrl.inject_fault(FaultReason::AudioHang);
    let mut vst3_bypass_out = [0.0_f32; 4];
    assert_eq!(
        vst3_slot.process_rt(&[&in_buf], &mut [&mut vst3_bypass_out], &[], &[]),
        PluginStatus::Crashed
    );
    assert_eq!(vst3_slot.fault_reason(), Some(FaultReason::AudioHang));
    assert_eq!(vst3_bypass_out, [1.0, 1.0, 1.0, 1.0]);

    let vst3_respawn = vst3_slot.respawn_if_needed(&mut backend).unwrap();
    assert_eq!(vst3_respawn[0].1, RestoreDisposition::Applied);
    assert!(vst3_ctrl.suppressed_echo_edits() >= 1);
    assert_eq!(vst3_slot.fence().worker_generation, WorkerGeneration(2));

    clap_slot
        .open_editor(RawWindowHandle::WindowsHwnd(0x1234), 1.0)
        .unwrap();
    assert!(clap_ctrl.trigger_dpi_change(2.0).unwrap());
    let (wm_ok, echo_ok) = clap_ctrl.simulate_wm_size_with_plugin_echo(
        EditorSize {
            width: 1000,
            height: 700,
        },
        EditorSize {
            width: 999,
            height: 699,
        },
    );
    assert!(wm_ok);
    assert!(!echo_ok);
    assert_eq!(clap_ctrl.blocked_reentrant_resizes(), 1);
    assert_eq!(
        clap_ctrl.editor_calls(),
        vec![
            EditorCall::SetScale(1.0),
            EditorCall::GetSize,
            EditorCall::SetParent(RawWindowHandle::WindowsHwnd(0x1234)),
            EditorCall::Show,
            EditorCall::SetScale(2.0),
            EditorCall::HostWmSizeApplied(EditorSize {
                width: 1000,
                height: 700
            }),
            EditorCall::PluginResizeBlocked(EditorSize {
                width: 999,
                height: 699
            }),
        ]
    );
    clap_slot.close_editor();

    vst3_slot
        .open_editor(RawWindowHandle::MacOsNsView(0x5678), 2.0)
        .unwrap();
    assert!(!vst3_ctrl.trigger_dpi_change(1.0).unwrap());
    assert_eq!(vst3_ctrl.set_scale_call_count(), 0);
    assert_eq!(
        vst3_ctrl.editor_calls(),
        vec![
            EditorCall::GetSize,
            EditorCall::OpenFloating(EditorSize {
                width: 800,
                height: 600
            }),
            EditorCall::Show,
        ]
    );
    vst3_slot.close_editor();

    let count_before = vst3_ctrl.process_count();
    let mut after_editor_close = [0.0_f32; 4];
    assert_eq!(
        vst3_slot.process_rt(&[&in_buf], &mut [&mut after_editor_close], &[], &[]),
        PluginStatus::Ready
    );
    assert_eq!(vst3_ctrl.process_count(), count_before + 1);
    assert!((after_editor_close[0] - 0.6).abs() < 1e-6);

    let mut tampered = state_r3;
    let mut tampered_bytes = tampered.blob.to_vec();
    tampered_bytes[0] ^= 0xFF;
    tampered.blob = tampered_bytes.into();
    assert!(!tampered.verify_integrity());
    assert!(tampered.verified_bytes().is_err());

    let mut coalescer = StateRestoreCoalescer::new();
    let bad_ticket = coalescer.enqueue(tampered);
    let bad_outcomes = coalescer.dispatch_latest(|_| RestoreDisposition::Applied);
    assert!(matches!(
        bad_outcomes.as_slice(),
        [(t, RestoreDisposition::Failed(_))] if *t == bad_ticket
    ));
}

#[test]
fn lifecycle_state_machine_enforces_clap_rules() {
    let mut lc = LifecycleMachine::new();
    assert!(lc.on_entry_init(false).is_err());
    assert!(!lc.should_call_entry_deinit());

    lc.on_entry_init(true).unwrap();
    assert!(lc.should_call_entry_deinit());
    lc.mark_discovered().unwrap();
    lc.mark_loaded().unwrap();

    assert!(lc.on_plugin_init(false).is_err());
    assert_eq!(lc.state(), PluginLifecycleState::Destroyed);
    assert!(lc.must_call_plugin_destroy());

    let mut lc2 = LifecycleMachine::new();
    lc2.on_entry_init(true).unwrap();
    lc2.mark_loaded().unwrap();
    lc2.on_plugin_init(true).unwrap();
    assert_eq!(
        lc2.request_flush(false).unwrap(),
        FlushOutcome::ExecuteImmediate
    );
    assert!(lc2.request_flush(true).is_err());

    lc2.activate(48_000, 1, 512).unwrap();
    assert_eq!(lc2.on_latency_changed(true), LatencyNotifyOutcome::Applied);
    assert!(lc2.on_start_processing(false).is_err());
    assert_eq!(
        lc2.state(),
        PluginLifecycleState::Activated {
            rate: 48_000,
            min_frames: 1,
            max_frames: 512,
        }
    );

    lc2.on_start_processing(true).unwrap();
    assert_eq!(lc2.state(), PluginLifecycleState::Processing);
    assert_eq!(
        lc2.on_latency_changed(false),
        LatencyNotifyOutcome::RequestRestart
    );
    assert!(lc2.pending_restart());
    assert_eq!(
        lc2.request_flush(false).unwrap(),
        FlushOutcome::ScheduledNextAudioBlock
    );
    assert!(lc2.pending_flush());
    assert!(lc2.request_flush(true).is_err());

    assert!(lc2.destroy().is_err());
    lc2.stop_processing().unwrap();
    lc2.deactivate().unwrap();
    lc2.destroy().unwrap();
    assert_eq!(lc2.state(), PluginLifecycleState::Destroyed);
}

#[test]
fn event_sorting_and_clap_event_list_ordering() {
    let events = [
        Event {
            sample_offset: 10,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 1,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.4,
            },
        },
        Event {
            sample_offset: 10,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 64,
                note_id: 7,
                velocity: 0.9,
            },
        },
        Event {
            sample_offset: 2,
            flags: 0,
            kind: EventKind::Midi {
                port_index: 0,
                data: [0x90, 60, 100],
            },
        },
    ];
    let mods = [ParamModEvent {
        sample_offset: 10,
        param_id: 1,
        cookie: 0,
        note_id: -1,
        port_index: 0,
        channel: 0,
        key: 0,
        amount: 0.25,
    }];

    let sorted = sort_combined_events(&events, &mods);
    assert_eq!(sorted.len(), 4);
    assert!(matches!(
        sorted[0],
        SortedPluginEvent::HostEvent(Event {
            sample_offset: 2,
            kind: EventKind::Midi { .. },
            ..
        })
    ));
    assert!(matches!(
        sorted[1],
        SortedPluginEvent::HostEvent(Event {
            sample_offset: 10,
            kind: EventKind::NoteOn { .. },
            ..
        })
    ));
    assert!(matches!(
        sorted[2],
        SortedPluginEvent::HostEvent(Event {
            sample_offset: 10,
            kind: EventKind::ParamValue { .. },
            ..
        })
    ));
    assert!(matches!(
        sorted[3],
        SortedPluginEvent::ParamMod(ParamModEvent {
            sample_offset: 10,
            ..
        })
    ));

    let clap_list = ClapEventList::from_host_events(&events, &mods);
    let headers = clap_list.headers();
    assert_eq!(headers[1].r#type, CLAP_EVENT_NOTE_ON);
    assert_eq!(headers[2].r#type, CLAP_EVENT_PARAM_VALUE);
    assert_eq!(headers[3].r#type, CLAP_EVENT_PARAM_MOD);
}

#[test]
fn vst3_envelope_echo_guard_and_base_plus_mod_merge() {
    let mut endpoint = Vst3Endpoint::new("comp", Some("ctrl".to_owned()), false);
    assert!(endpoint.ensure_connected().is_err());
    endpoint.connect().unwrap();
    assert!(endpoint.ensure_connected().is_ok());

    let envelope = Vst3StateEnvelope {
        component_state: vec![10, 20, 30],
        controller_state: vec![40, 50],
    };
    let encoded = envelope.encode();
    let decoded = Vst3StateEnvelope::decode(&encoded).unwrap();
    assert_eq!(decoded, envelope);
    assert!(matches!(
        Vst3StateEnvelope::decode(&encoded[..10]),
        Err(PluginError::StateLoadFailed(_))
    ));
    let mut bad_magic = encoded.clone();
    bad_magic[0] = b'X';
    assert!(matches!(
        Vst3StateEnvelope::decode(&bad_magic),
        Err(PluginError::StateLoadFailed(_))
    ));

    struct OrderCheckTarget {
        steps: Vec<&'static str>,
    }
    impl Vst3StateTarget for OrderCheckTarget {
        fn set_component_state(
            &mut self,
            _bytes: &[u8],
            _guard: &mut Vst3EditGuard,
        ) -> Result<(), PluginError> {
            self.steps.push("component_set_state");
            Ok(())
        }
        fn set_controller_component_state(
            &mut self,
            _bytes: &[u8],
            guard: &mut Vst3EditGuard,
        ) -> Result<(), PluginError> {
            self.steps.push("controller_set_component_state");
            let d = guard.record_edit(
                Vst3EditEvent::PerformEdit {
                    param_id: 3,
                    value: 0.5,
                },
                true,
            );
            assert_eq!(d, Vst3EditDisposition::SuppressedEcho);
            Ok(())
        }
        fn set_controller_state(
            &mut self,
            _bytes: &[u8],
            _guard: &mut Vst3EditGuard,
        ) -> Result<(), PluginError> {
            self.steps.push("controller_set_state");
            Ok(())
        }
    }

    let mut target = OrderCheckTarget { steps: Vec::new() };
    let mut guard = Vst3EditGuard::new();
    restore_vst3_state(&mut target, &mut guard, &envelope).unwrap();
    assert!(!guard.is_restoring_state());
    assert_eq!(
        target.steps,
        vec![
            "component_set_state",
            "controller_set_component_state",
            "controller_set_state"
        ]
    );
    assert_eq!(guard.suppressed_echo_edits(), 1);
    assert!(guard.forwarded_edits().is_empty());

    assert_eq!(
        guard.record_edit(
            Vst3EditEvent::PerformEdit {
                param_id: 3,
                value: 0.9
            },
            false
        ),
        Vst3EditDisposition::QueuedOffThread
    );
    guard.queue_restart_component(1);
    assert_eq!(guard.drain_callbacks().len(), 2);

    let events = [Event {
        sample_offset: 4,
        flags: 0,
        kind: EventKind::ParamValue {
            param_id: 7,
            cookie: 0,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            value: 0.4,
        },
    }];
    let mods = [
        ParamModEvent {
            sample_offset: 4,
            param_id: 7,
            cookie: 0,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            amount: 0.25,
        },
        ParamModEvent {
            sample_offset: 4,
            param_id: 7,
            cookie: 0,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            amount: 0.15,
        },
        ParamModEvent {
            sample_offset: 8,
            param_id: 7,
            cookie: 0,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            amount: 0.9,
        },
    ];
    let merged = merge_vst3_param_points(&events, &mods);
    assert_eq!(merged.len(), 2);
    assert!((merged[0].value - 0.8).abs() < 1e-12);
    assert!((merged[1].value - 1.0).abs() < 1e-12);

    let mut vst3_backend = Vst3HostBackend::new();
    assert!(vst3_backend.scan(&[]).is_empty());
    let dummy_desc = make_mock_descriptor(9, "vst3.missing", PluginFormat::Vst3, 0);
    assert!(matches!(
        vst3_backend.instantiate(&dummy_desc, 48_000, 128),
        Err(PluginError::LoadFailed(_))
    ));
}

#[test]
fn cross_platform_editor_surface_and_descriptor_sorting() {
    let mut surface = EditorSurface::new();
    let win_plan = surface
        .open(
            RawWindowHandle::WindowsHwnd(1),
            1.5,
            EditorSize {
                width: 640,
                height: 480,
            },
            true,
        )
        .unwrap();
    assert!(win_plan.should_call_set_scale);
    assert_eq!(win_plan.coordinate_space, CoordinateSpace::PhysicalPixels);
    assert_eq!(win_plan.embedding_mode, EmbeddingMode::Embedded);

    let mac_plan = surface
        .open(
            RawWindowHandle::MacOsNsView(2),
            2.0,
            EditorSize {
                width: 640,
                height: 480,
            },
            true,
        )
        .unwrap();
    assert!(!mac_plan.should_call_set_scale);
    assert_eq!(mac_plan.coordinate_space, CoordinateSpace::LogicalPoints);
    assert_eq!(mac_plan.embedding_mode, EmbeddingMode::FloatingWorkerWindow);
    assert!(matches!(
        surface.lifecycle(),
        EditorLifecycle::OpenFloating { .. }
    ));

    let x11_plan = surface
        .open(
            RawWindowHandle::LinuxX11Window(3),
            1.25,
            EditorSize {
                width: 640,
                height: 480,
            },
            true,
        )
        .unwrap();
    assert!(x11_plan.should_call_set_scale);
    assert_eq!(x11_plan.embedding_mode, EmbeddingMode::Embedded);

    let wayland_plan = surface
        .open(
            RawWindowHandle::LinuxWaylandSurface(4),
            1.25,
            EditorSize {
                width: 640,
                height: 480,
            },
            true,
        )
        .unwrap();
    assert!(wayland_plan.should_call_set_scale);
    assert_eq!(
        wayland_plan.embedding_mode,
        EmbeddingMode::FloatingWorkerWindow
    );
    assert!(HiDpiScale::new(0.0).is_err());
    assert!(HiDpiScale::new(f32::NAN).is_err());

    let bundle_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("MockAudio.clap");
    std::fs::create_dir_all(&bundle_dir).unwrap();
    assert_eq!(
        resolve_clap_binary_path(&bundle_dir),
        bundle_dir.join("Contents").join("MacOS").join("MockAudio")
    );
    let _ = std::fs::remove_dir_all(&bundle_dir);

    let mut descs = vec![
        make_mock_descriptor(2, "z.plugin", PluginFormat::Vst3, 0),
        make_mock_descriptor(1, "b.plugin", PluginFormat::Clap, 0),
        make_mock_descriptor(3, "a.plugin", PluginFormat::Clap, 0),
    ];
    sort_descriptors(&mut descs);
    assert_eq!(descs[0].stable_id, "a.plugin");
    assert_eq!(descs[1].stable_id, "b.plugin");
    assert_eq!(descs[2].stable_id, "z.plugin");
}

#[test]
fn worker_restore_timeout_and_out_of_order_coalescing() {
    let mut backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(11, "com.purloom.timeout", PluginFormat::Clap, 16);
    let ctrl = backend.register_plugin(desc.clone(), 0.5);
    let inst = backend.instantiate(&desc, 48_000, 64).unwrap();
    let mut slot = HostedPluginSlot::new(1, 1, desc, 48_000, 64, inst);

    let s_high = PluginOpaqueState::new(
        PluginFormat::Clap,
        "com.purloom.timeout",
        "1.0.0",
        slot.save_opaque_state(5).unwrap().blob.to_vec(),
        5,
    );
    let s_low = PluginOpaqueState::new(
        PluginFormat::Clap,
        "com.purloom.timeout",
        "1.0.0",
        s_high.blob.to_vec(),
        2,
    );
    let t_high = slot.enqueue_state_restore(s_high);
    let t_low = slot.enqueue_state_restore(s_low);
    ctrl.set_restore_timeout(true);
    let outcomes = slot.flush_state_restores();
    assert_eq!(
        outcomes,
        vec![
            (t_high, RestoreDisposition::TimedOut),
            (t_low, RestoreDisposition::Superseded),
        ]
    );
}

#[test]
fn respawn_after_out_of_order_coalesce_transitions_to_ready() {
    let mut backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(12, "com.purloom.ooo.respawn", PluginFormat::Clap, 8);
    let ctrl = backend.register_plugin(desc.clone(), 0.25);
    let inst = backend.instantiate(&desc, 48_000, 64).unwrap();
    let mut slot = HostedPluginSlot::new(2, 1, desc, 48_000, 64, inst)
        .with_bypass_policy(BypassOnFaultPolicy::Silence);

    ctrl.set_base_gain(0.9);
    let s9 = slot.save_opaque_state(9).unwrap();
    ctrl.set_base_gain(0.4);
    let s4 = slot.save_opaque_state(4).unwrap();
    ctrl.set_base_gain(0.1);

    let t1 = slot.enqueue_state_restore(s9);
    let t2 = slot.enqueue_state_restore(s4);

    ctrl.inject_fault(FaultReason::ProcessDied(Some(11)));
    let in_buf = [1.0_f32; 4];
    let mut out_buf = [9.0_f32; 4];
    assert_eq!(
        slot.process_rt(&[&in_buf], &mut [&mut out_buf], &[], &[]),
        PluginStatus::Crashed
    );
    assert_eq!(out_buf, [0.0; 4]);

    let outcomes = slot.respawn_if_needed(&mut backend).unwrap();
    assert_eq!(
        outcomes,
        vec![
            (t1, RestoreDisposition::Applied),
            (t2, RestoreDisposition::Superseded),
        ]
    );
    assert_eq!(PluginHostControl::status(&slot), PluginStatus::Ready);
    assert!(slot.fault_reason().is_none());
    assert_eq!(slot.fence().worker_generation, WorkerGeneration(2));
    assert_eq!(slot.fence().state_revision, 9);

    let mut recovered = [0.0_f32; 4];
    assert_eq!(
        slot.process_rt(&[&in_buf], &mut [&mut recovered], &[], &[]),
        PluginStatus::Ready
    );
    assert!((recovered[0] - 0.9).abs() < 1e-6);
}

#[test]
fn respawn_timeout_preserves_pending_higher_revision_across_retry() {
    let mut backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(13, "com.purloom.retry.rev", PluginFormat::Clap, 8);
    let ctrl = backend.register_plugin(desc.clone(), 0.3);
    let inst = backend.instantiate(&desc, 48_000, 64).unwrap();
    let mut slot = HostedPluginSlot::new(3, 1, desc, 48_000, 64, inst);

    let _s3 = slot.save_opaque_state(3).unwrap();
    ctrl.set_base_gain(0.9);
    let s9 = PluginOpaqueState::new(
        PluginFormat::Clap,
        "com.purloom.retry.rev",
        "1.0.0",
        slot.save_opaque_state(9).unwrap().blob.to_vec(),
        9,
    );
    ctrl.set_base_gain(0.3);
    let _committed_r3 = slot.save_opaque_state(3).unwrap();
    let t9 = slot.enqueue_state_restore(s9);

    ctrl.inject_fault(FaultReason::ProcessDied(Some(1)));
    let in_buf = [1.0_f32; 4];
    let mut out_buf = [0.0_f32; 4];
    assert_eq!(
        slot.process_rt(&[&in_buf], &mut [&mut out_buf], &[], &[]),
        PluginStatus::Crashed
    );

    ctrl.set_restore_timeout(true);
    let first_outcomes = slot.respawn_if_needed(&mut backend).unwrap();
    assert_eq!(first_outcomes, vec![(t9, RestoreDisposition::TimedOut)]);
    assert_eq!(PluginHostControl::status(&slot), PluginStatus::Crashed);

    ctrl.set_restore_timeout(false);
    let retry_outcomes = slot.respawn_if_needed(&mut backend).unwrap();
    assert_eq!(retry_outcomes.len(), 1);
    assert_eq!(retry_outcomes[0].1, RestoreDisposition::Applied);
    assert_eq!(PluginHostControl::status(&slot), PluginStatus::Ready);
    assert_eq!(slot.fence().state_revision, 9);

    let mut out_after_retry = [0.0_f32; 4];
    assert_eq!(
        slot.process_rt(&[&in_buf], &mut [&mut out_after_retry], &[], &[]),
        PluginStatus::Ready
    );
    assert!((out_after_retry[0] - 0.9).abs() < 1e-6);
}

#[test]
fn user_bypass_passes_audio_cleanly_under_silence_fault_policy() {
    let mut backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(14, "com.purloom.bypass.decouple", PluginFormat::Clap, 0);
    let ctrl = backend.register_plugin(desc.clone(), 0.25);
    let inst = backend.instantiate(&desc, 48_000, 64).unwrap();
    let mut slot = HostedPluginSlot::new(4, 1, desc, 48_000, 64, inst)
        .with_bypass_policy(BypassOnFaultPolicy::Silence);

    slot.set_bypass(true);
    assert_eq!(PluginHostControl::status(&slot), PluginStatus::Bypassed);

    let in_l = [0.75_f32; 4];
    let mut out_l = [0.0_f32; 4];
    let mut out_r = [9.0_f32; 4];
    assert_eq!(
        slot.process_rt(&[&in_l], &mut [&mut out_l, &mut out_r], &[], &[]),
        PluginStatus::Bypassed
    );
    assert_eq!(out_l, [0.75; 4]);
    assert_eq!(out_r, [0.0; 4]);

    slot.set_bypass(false);
    ctrl.inject_fault(FaultReason::AudioHang);
    assert_eq!(
        slot.process_rt(&[&in_l], &mut [&mut out_l, &mut out_r], &[], &[]),
        PluginStatus::Crashed
    );
    assert_eq!(out_l, [0.0; 4]);
    assert_eq!(out_r, [0.0; 4]);
}
