use crate::sim;

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use purloom_app::{
    driver_bits, tick_position, BackendError, BackendEvent, DeviceSelector, SessionState,
    MAX_RENEGOTIATIONS, MAX_REOPENS, REOPEN_INTERVAL_NS,
};
use purloom_core::{Tempo, TempoMap, Tick};
use purloom_engine::{
    BufferChoice, Choice, Clock, DeviceFormat, DriverEvent, Engine, EngineConfig, EngineError,
    LiveEvent, RenderPlan, MAX_PLAN_FRAMES, MIDI_QUEUE_EVENTS,
};
use sim::{parts, Rig, SECOND};

fn id(text: &str) -> DeviceSelector {
    DeviceSelector::Id(text.to_owned())
}

fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

#[test]
fn the_session_probes_negotiates_compiles_at_the_negotiated_rate_and_opens() {
    let mut rig = parts(44_100, true).start(DeviceSelector::Default);
    let status = rig.running();
    assert_eq!(rig.probe.calls(), vec![44_100]);
    let opens = rig.sim.opens();
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].1, DeviceSelector::Default);
    assert_eq!(
        opens[0].2,
        Choice {
            rate: 44_100,
            channels: 2,
            format: DeviceFormat::F32,
            buffer: BufferChoice::Fixed(512),
        }
    );
    assert_eq!(status.rate, Some(44_100));
    assert_eq!(status.device, "default");
    assert_eq!(status.plan_version, 1);
    assert_eq!(status.counters.rebuilds, 0);
    assert_eq!(rig.sim.probes().len(), 1);
}

#[test]
fn n3y_rebuild_reports_the_actual_state_without_spending_auto_reopen_budget() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.session = rig.session.with_reopen_backoff(SECOND, SECOND, 0);
    assert_eq!(rig.session.status().state, SessionState::Starting);
    rig.session.set_dag_workers(2);
    assert_eq!(rig.session.dag_workers(), 2);
    rig.running();
    let gate = rig.probe.gate();
    rig.session.set_dag_workers(4);
    rig.probe.wait_started(2);

    let pending = rig.session.status();
    assert_eq!(
        (pending.state, pending.rate, pending.compiling),
        (SessionState::Rebuilding, None, true)
    );
    assert_eq!(rig.sim.live_streams(), 0);
    rig.session.set_dag_workers(8);
    assert_eq!(rig.session.dag_workers(), 4);
    gate.send(()).unwrap();
    let running = rig.running();
    assert_eq!(running.counters.reopen_attempts, 0);
    assert_eq!(running.counters.rebuilds, 1);

    rig.probe.fail_next("planned rebuild failed");
    rig.session.set_dag_workers(8);
    rig.until("planned rebuild compile fails", |s| {
        s.state == SessionState::Failed
    });
    rig.session.set_dag_workers(1);
    assert_eq!(rig.session.dag_workers(), 1);
}

#[test]
fn no_stream_is_opened_before_the_first_plan_exists() {
    let parts = parts(48_000, true);
    let gate = parts.probe.gate();
    let mut rig = parts.start(DeviceSelector::Default);
    rig.probe.wait_started(1);
    for _ in 0..200 {
        rig.session.tick();
    }
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Starting);
    assert!(status.compiling);
    assert!(rig.sim.opens().is_empty());
    assert_eq!(rig.sim.live_streams(), 0);
    gate.send(()).unwrap();
    rig.running();
    assert_eq!(rig.sim.opens().len(), 1);
}

#[test]
fn a_compile_error_before_the_first_stream_fails_the_session_and_opens_nothing() {
    let parts = parts(48_000, true);
    parts.probe.fail_next("clip #3: the file is missing");
    let mut rig = parts.start(DeviceSelector::Default);
    let status = rig.until("the session fails", |s| s.state == SessionState::Failed);
    assert!(rig.sim.opens().is_empty());
    assert_eq!(status.counters.compile_errors, 1);
    assert_eq!(status.notices, vec!["clip #3: the file is missing"]);
    assert_eq!(rig.probe.calls(), vec![48_000]);
}

#[test]
fn a_same_rate_edit_compiles_and_swaps_without_touching_the_stream() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    let before = rig.sim.telemetry();
    rig.session.edited();
    let status = rig.until("the edit is applied", |s| s.counters.swaps == 1);
    assert_eq!(status.plan_version, 2);
    assert_eq!(rig.probe.calls(), vec![48_000, 48_000]);
    assert_eq!(rig.sim.opens().len(), 1);
    assert_eq!(rig.sim.probes().len(), 1);
    assert_eq!(rig.sim.live_streams(), 1);
    assert_eq!(rig.sim.dropped_streams(), 0);
    assert!(Arc::ptr_eq(&before, &rig.sim.telemetry()));
    assert_eq!(status.counters.rebuilds, 0);
    rig.sim.render(480).unwrap();
    assert_eq!(rig.session.status().snapshot.callbacks, 1);
}

#[test]
fn of_two_edits_in_flight_only_the_newest_result_is_applied() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    let first = rig.probe.gate();
    rig.session.edited();
    rig.probe.wait_started(2);
    rig.session.edited();
    rig.session.edited();
    first.send(()).unwrap();
    let status = rig.until("the newest edit is applied", |s| s.counters.swaps == 1);
    assert!(!status.compiling);
    assert_eq!(status.plan_version, 4);
    assert_eq!(status.counters.stale_dropped, 1);
    assert_eq!(rig.probe.calls(), vec![48_000, 48_000, 48_000]);
    for _ in 0..50 {
        rig.session.tick();
    }
    assert_eq!(rig.session.status().counters.swaps, 1);
}

#[test]
fn a_swap_the_engine_refuses_for_backlog_is_asked_again_once_the_audio_thread_has_caught_up() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    for swaps in 1..=4_u64 {
        rig.session.edited();
        rig.until("the edit is applied", |s| s.counters.swaps == swaps);
    }
    rig.session.edited();
    let status = rig.until("the swap is refused", |s| s.counters.refused_swaps == 1);
    assert_eq!(status.counters.swaps, 4);
    assert_eq!(status.plan_version, 5);
    for _ in 0..20 {
        rig.session.tick();
    }
    let waiting = rig.session.status();
    assert_eq!(waiting.counters.swaps, 4);
    assert!(waiting.compiling);
    assert_eq!(rig.probe.calls().len(), 6);

    for _ in 0..EngineConfig::new(48_000).plans_in_flight {
        rig.sim.render(480).unwrap();
        rig.session.tick();
    }
    let status = rig.until("the refused edit is applied", |s| s.counters.swaps == 5);
    assert_eq!(status.plan_version, 7);
    assert!(!status.compiling);
    for _ in 0..20 {
        rig.session.tick();
    }
    assert_eq!(rig.session.status().counters.swaps, 5);
    assert_eq!(rig.probe.calls().len(), 7);
    assert_eq!(rig.sim.opens().len(), 1);
}

#[test]
fn a_refused_swap_does_not_outlive_a_rebuild() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    for swaps in 1..=4_u64 {
        rig.session.edited();
        rig.until("the edit is applied", |s| s.counters.swaps == swaps);
    }
    rig.session.edited();
    rig.until("the swap is refused", |s| s.counters.refused_swaps == 1);
    rig.sim.emit(BackendEvent::Rebuild);
    rig.session.tick();
    rig.advance(SECOND);
    rig.running();
    let compiles = rig.probe.calls().len();
    rig.sim.render(480).unwrap();
    for _ in 0..50 {
        rig.session.tick();
    }
    rig.idle();
    assert_eq!(rig.probe.calls().len(), compiles);
    assert_eq!(rig.session.status().counters.swaps, 4);
}

#[test]
fn a_compile_that_panics_is_an_error_and_the_worker_goes_on() {
    let setup = parts(48_000, true);
    setup.probe.panic_next();
    let mut rig = setup.start(DeviceSelector::Default);
    let status = rig.until("the session fails", |s| s.state == SessionState::Failed);
    assert_eq!(status.notices, vec!["the compile step panicked"]);
    assert_eq!(status.counters.compile_errors, 1);

    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.probe.panic_next();
    rig.session.edited();
    let status = rig.idle();
    assert_eq!(status.state, SessionState::Running);
    assert_eq!(
        status.notices,
        vec!["compile failed: the compile step panicked"]
    );
    assert_eq!(status.counters.compile_errors, 1);
    rig.session.edited();
    let status = rig.until("the next edit is applied", |s| s.counters.swaps == 1);
    assert_eq!(status.plan_version, 3);
}

#[test]
fn a_failed_edit_keeps_the_old_plan_and_the_stream() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.probe.fail_next("boom");
    rig.session.edited();
    let status = rig.idle();
    assert_eq!(status.state, SessionState::Running);
    assert_eq!(status.counters.compile_errors, 1);
    assert_eq!(status.counters.swaps, 0);
    assert_eq!(status.plan_version, 1);
    assert_eq!(status.notices, vec!["compile failed: boom"]);
    assert_eq!(rig.sim.live_streams(), 1);
}

#[test]
fn an_edit_while_the_first_plan_is_compiling_supersedes_it() {
    let parts = parts(48_000, true);
    let gate = parts.probe.gate();
    let mut rig = parts.start(DeviceSelector::Default);
    rig.probe.wait_started(1);
    rig.session.edited();
    gate.send(()).unwrap();
    let status = rig.running();
    assert_eq!(status.plan_version, 2);
    assert_eq!(status.counters.stale_dropped, 1);
    assert_eq!(rig.sim.opens().len(), 1);
}

#[test]
fn a_device_rate_change_builds_a_new_engine_and_brings_the_playhead_back_through_ticks() {
    let mut rig = parts(44_100, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.seek(44_123).unwrap();
    rig.session.set_loop(Some(44_100..88_200)).unwrap();
    rig.sim.render(480).unwrap();
    let old = rig.sim.telemetry();
    assert_eq!(old.position(), 44_123);

    rig.sim.set_rate(48_000);
    let gate = rig.probe.gate();
    rig.sim.emit(BackendEvent::Rerouted);
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Rebuilding);
    assert!(status.compiling);
    assert_eq!(rig.sim.live_streams(), 0);
    assert!(rig.sim.render(480).is_none());
    rig.probe.wait_started(2);

    gate.send(()).unwrap();
    let status = rig.running();
    assert_eq!(rig.probe.calls(), vec![44_100, 48_000]);
    assert_eq!(rig.sim.opens().len(), 2);
    assert_eq!(rig.sim.opens()[1].2.rate, 48_000);
    assert_eq!(status.rate, Some(48_000));
    assert_eq!(status.counters.rebuilds, 1);
    assert!(!Arc::ptr_eq(&old, &rig.sim.telemetry()));

    rig.sim.render(480).unwrap();
    assert_eq!(rig.sim.telemetry().position(), 48_025);

    rig.session.play().unwrap();
    for _ in 0..100 {
        rig.sim.render(480).unwrap();
    }
    assert_eq!(rig.sim.telemetry().position(), 48_025);
}

#[test]
fn a_rate_change_while_playing_keeps_playing_from_the_converted_position() {
    let mut rig = parts(44_100, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.play().unwrap();
    rig.sim.render(44_100).unwrap();
    assert_eq!(rig.sim.telemetry().position(), 44_100);
    rig.sim.set_rate(48_000);
    rig.sim.emit(BackendEvent::Rerouted);
    rig.running();
    rig.sim.render(480).unwrap();
    let new = rig.sim.telemetry();
    assert!(new.is_playing());
    assert_eq!(new.position(), 48_000 + 480);
}

#[test]
fn a_reroute_to_the_same_rate_changes_nothing() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.sim.emit(BackendEvent::Rerouted);
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Running);
    assert_eq!(rig.sim.probes().len(), 2);
    assert_eq!(rig.sim.opens().len(), 1);
    assert_eq!(rig.sim.dropped_streams(), 0);
    assert_eq!(rig.probe.calls(), vec![48_000]);
}

#[test]
fn a_reroute_to_a_vanished_default_device_is_a_loss() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.sim.fail_probe(Some(BackendError::DeviceMissing));
    rig.sim.emit(BackendEvent::Rerouted);
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);
    assert_eq!(rig.sim.live_streams(), 0);
}

#[test]
fn a_lost_default_device_is_reopened_one_second_apart_three_times_and_then_stays_silent() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.clock.set(5 * SECOND);
    rig.sim.fail_probe(Some(BackendError::DeviceMissing));
    rig.sim.emit(BackendEvent::Lost);
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);
    assert_eq!(rig.sim.live_streams(), 0);
    assert_eq!(rig.sim.probe_times(), vec![0]);

    rig.advance(SECOND / 2);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0]);

    rig.advance(SECOND / 2);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0, 6 * SECOND]);
    assert_eq!(rig.session.status().counters.reopen_attempts, 1);

    rig.advance(SECOND - 1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0, 6 * SECOND]);

    rig.advance(1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0, 6 * SECOND, 7 * SECOND]);
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);

    rig.advance(SECOND);
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(
        rig.sim.probe_times(),
        vec![0, 6 * SECOND, 7 * SECOND, 8 * SECOND]
    );
    assert_eq!(status.state, SessionState::Silent);
    assert_eq!(status.counters.reopen_attempts, 3);
    assert_eq!(MAX_REOPENS, 3);
    assert_eq!(REOPEN_INTERVAL_NS, SECOND);
    assert!(status
        .notices
        .iter()
        .any(|notice| notice.starts_with("giving up after 3 attempts")));

    for _ in 0..20 {
        rig.advance(10 * SECOND);
        rig.session.tick();
    }
    assert_eq!(rig.sim.probe_times().len(), 4);
    assert_eq!(rig.sim.opens().len(), 1);
    assert_eq!(rig.session.status().counters.reopen_attempts, 3);
}

#[test]
fn a_reopen_that_works_resets_the_attempt_count_and_restores_the_transport() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.play().unwrap();
    rig.sim.render(1_000).unwrap();
    for round in 1..=2_usize {
        rig.sim.fail_probe(Some(BackendError::DeviceMissing));
        rig.sim.emit(BackendEvent::Lost);
        rig.session.tick();
        rig.advance(SECOND);
        rig.session.tick();
        assert_eq!(rig.session.status().state, SessionState::Rebuilding);
        rig.sim.fail_probe(None);
        rig.advance(SECOND);
        rig.running();
        let status = rig.session.status();
        assert_eq!(status.counters.rebuilds as usize, round);
        assert_eq!(rig.sim.opens().len(), round + 1);
        rig.sim.render(480).unwrap();
        assert!(rig.sim.telemetry().is_playing());
    }
    assert_eq!(rig.session.status().counters.reopen_attempts, 4);
}

#[test]
fn a_seek_that_no_callback_has_applied_yet_survives_a_loss() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.seek(5_000).unwrap();
    rig.sim.emit(BackendEvent::Lost);
    rig.session.tick();
    assert_eq!(rig.session.status().snapshot.position, 5_000);
    rig.advance(SECOND);
    rig.running();
    rig.sim.render(480).unwrap();
    assert_eq!(rig.sim.telemetry().position(), 5_000);
}

#[test]
fn a_seek_that_waits_for_the_de_click_ramp_survives_a_loss() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.play().unwrap();
    rig.sim.render(1_000).unwrap();
    rig.session.seek(100_000).unwrap();
    rig.sim.render(100).unwrap();
    assert_ne!(rig.sim.telemetry().position(), 100_000);
    rig.sim.emit(BackendEvent::Lost);
    rig.session.tick();
    assert_eq!(rig.session.status().snapshot.position, 100_000);
    rig.advance(SECOND);
    rig.running();
    rig.sim.render(480).unwrap();
    assert!(rig.sim.telemetry().position() >= 100_000);
}

#[test]
fn a_seek_that_a_callback_has_carried_out_is_replaced_by_where_the_playhead_is_when_the_stream_is_lost(
) {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.play().unwrap();
    rig.sim.render(1_000).unwrap();
    rig.session.seek(100_000).unwrap();
    rig.sim.render(2_000).unwrap();
    let played = rig.sim.telemetry().position();
    assert!(played > 100_000);
    rig.sim.emit(BackendEvent::Lost);
    rig.session.tick();
    assert_eq!(rig.session.status().snapshot.position, played);
}

#[test]
fn a_user_chosen_device_that_is_lost_is_reported_and_never_replaced_or_reopened() {
    let device = id("alsa:hw:CARD=X,DEV=0");
    let mut rig = parts(48_000, true).start(device.clone());
    rig.running();
    rig.sim.emit(BackendEvent::Lost);
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Silent);
    assert_eq!(rig.sim.live_streams(), 0);
    assert_eq!(
        status.notices,
        vec!["the output device alsa:hw:CARD=X,DEV=0 was lost; staying silent"]
    );
    for _ in 0..30 {
        rig.advance(SECOND);
        rig.session.tick();
    }
    assert_eq!(rig.sim.probes().len(), 1);
    assert_eq!(rig.sim.opens().len(), 1);
    assert_eq!(rig.session.status().counters.reopen_attempts, 0);
    assert_eq!(rig.session.status().state, SessionState::Silent);
}

#[test]
fn an_invalidated_stream_of_a_user_chosen_device_is_reopened_on_the_same_device() {
    let device = id("alsa:hw:CARD=X,DEV=0");
    let mut rig = parts(48_000, true).start(device.clone());
    rig.running();
    rig.sim.emit(BackendEvent::Rebuild);
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);
    rig.advance(SECOND);
    rig.running();
    let probes = rig.sim.probes();
    assert_eq!(probes.len(), 2);
    assert_eq!(probes[1].1, device);
    assert_eq!(rig.sim.opens()[1].1, device);
}

#[test]
fn an_open_that_fails_twice_and_then_works_takes_three_attempts() {
    let parts = parts(48_000, true);
    parts
        .sim
        .fail_opens(vec![BackendError::Busy, BackendError::UnsupportedConfig]);
    let mut rig = parts.start(DeviceSelector::Default);
    let status = rig.running();
    assert_eq!(rig.sim.opens().len(), 3);
    assert_eq!(rig.sim.probes().len(), 3);
    assert_eq!(rig.probe.calls(), vec![48_000; 3]);
    assert_eq!(status.counters.open_failures, 2);
    assert_eq!(status.plan_version, 3);
    assert_eq!(rig.sim.live_streams(), 1);
}

#[test]
fn an_open_that_fails_three_times_and_then_works_takes_four_attempts() {
    let parts = parts(48_000, true);
    parts
        .sim
        .fail_opens(vec![BackendError::Busy; MAX_RENEGOTIATIONS as usize]);
    let mut rig = parts.start(DeviceSelector::Default);
    let status = rig.running();
    assert_eq!(rig.sim.opens().len(), 4);
    assert_eq!(rig.sim.probes().len(), 4);
    assert_eq!(rig.probe.calls(), vec![48_000; 4]);
    assert_eq!(status.counters.open_failures, 3);
    assert_eq!(status.plan_version, 4);
    assert_eq!(rig.sim.live_streams(), 1);
}

#[test]
fn an_open_that_keeps_failing_goes_back_to_negotiation_three_times_and_the_fourth_failure_is_final()
{
    let parts = parts(48_000, true);
    parts.sim.fail_opens(vec![BackendError::Busy; 6]);
    let mut rig = parts.start(DeviceSelector::Default);
    let status = rig.until("the session fails", |s| s.state == SessionState::Failed);
    for _ in 0..50 {
        rig.advance(SECOND);
        rig.session.tick();
    }
    assert_eq!(MAX_RENEGOTIATIONS, 3);
    assert_eq!(rig.sim.opens().len(), 4);
    assert_eq!(rig.sim.probes().len(), 4);
    assert_eq!(rig.sim.live_streams(), 0);
    assert_eq!(status.counters.open_failures, 4);
    assert_eq!(
        status.notices.last().map(String::as_str),
        Some("giving up after 4 attempts: the output device is busy")
    );
    assert_eq!(rig.session.status().state, SessionState::Failed);
}

#[test]
fn an_unavailable_audio_system_or_a_denied_permission_ends_the_first_attempt() {
    for error in [BackendError::HostUnavailable, BackendError::Permission] {
        let parts = parts(48_000, true);
        parts.sim.fail_opens(vec![error.clone(); 3]);
        let mut rig = parts.start(DeviceSelector::Default);
        let status = rig.until("the session fails", |s| s.state == SessionState::Failed);
        assert_eq!(rig.sim.opens().len(), 1, "{error:?}");
        assert_eq!(status.notices, vec![error.to_string()]);
    }
}

#[test]
fn a_missing_device_at_the_start_is_probed_four_times_and_compiles_nothing() {
    let parts = parts(48_000, true);
    parts.sim.fail_probe(Some(BackendError::DeviceMissing));
    let mut rig = parts.start(DeviceSelector::Default);
    let status = rig.until("the session fails", |s| s.state == SessionState::Failed);
    for _ in 0..20 {
        rig.session.tick();
    }
    assert_eq!(rig.sim.probes().len(), 4);
    assert!(rig.probe.calls().is_empty());
    assert!(rig.sim.opens().is_empty());
    assert_eq!(
        status.notices.last().map(String::as_str),
        Some("giving up after 4 attempts: no such output device")
    );
}

#[test]
fn a_stream_the_driver_released_is_treated_as_lost() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.sim.release_callback();
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Rebuilding);
    assert_eq!(rig.sim.live_streams(), 0);
    rig.advance(SECOND);
    rig.running();
    assert_eq!(rig.sim.opens().len(), 2);
}

#[test]
fn a_faulted_pump_is_reported_and_never_restarted() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.sim.render_wrong_sample_type();
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Faulted);
    rig.sim.emit(BackendEvent::Lost);
    for _ in 0..10 {
        rig.advance(SECOND);
        rig.session.tick();
    }
    assert_eq!(rig.session.status().state, SessionState::Faulted);
    assert_eq!(rig.sim.opens().len(), 1);
    assert_eq!(rig.sim.probes().len(), 1);
    assert!(rig
        .session
        .status()
        .notices
        .iter()
        .any(|notice| notice.contains("stays silent")));
}

#[test]
fn xruns_and_other_driver_errors_are_counted_and_do_not_stop_the_stream() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.sim.emit(BackendEvent::Xrun);
    rig.sim.emit(BackendEvent::Xrun);
    rig.session.tick();
    rig.sim.emit(BackendEvent::Other);
    rig.sim.emit(BackendEvent::RealtimeDenied);
    rig.session.tick();
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Running);
    assert_eq!(status.counters.driver_xruns, 1);
    assert_eq!(status.counters.driver_other, 1);
    assert_eq!(rig.sim.live_streams(), 1);
}

#[test]
fn backend_events_map_to_engine_event_bits_row_by_row() {
    let table = [
        (BackendEvent::Lost, Some(DriverEvent::LOST)),
        (BackendEvent::Rebuild, Some(DriverEvent::REBUILD)),
        (BackendEvent::Rerouted, Some(DriverEvent::REROUTED)),
        (BackendEvent::Xrun, Some(DriverEvent::XRUN)),
        (BackendEvent::RealtimeDenied, None),
        (BackendEvent::Other, Some(DriverEvent::OTHER)),
    ];
    for (event, bits) in table {
        assert_eq!(driver_bits(event), bits, "{event:?}");
    }
    assert_eq!(
        [
            DriverEvent::LOST,
            DriverEvent::REBUILD,
            DriverEvent::XRUN,
            DriverEvent::REROUTED,
            DriverEvent::OTHER
        ],
        [1, 2, 4, 8, 16]
    );
}

#[test]
fn a_refused_realtime_priority_is_a_notice_and_nothing_else() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.sim.emit(BackendEvent::RealtimeDenied);
    rig.sim.emit(BackendEvent::RealtimeDenied);
    rig.session.tick();
    rig.session.tick();
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Running);
    assert_eq!(
        status.notices,
        vec!["the driver refused real-time priority to the audio thread"]
    );
    assert_eq!(status.counters.driver_other, 0);
    assert_eq!(status.counters.driver_xruns, 0);
    assert_eq!(rig.sim.live_streams(), 1);
    assert_eq!(rig.sim.opens().len(), 1);
}

#[test]
fn a_muted_session_writes_exact_zero_and_stays_muted_through_a_rebuild() {
    let mut rig =
        parts(44_100, true).start_with(DeviceSelector::Default, TempoMap::default(), true);
    rig.running();
    rig.session.play().unwrap();
    for _ in 0..4 {
        assert!(is_silent(&rig.sim.render(480).unwrap()));
    }
    assert!(rig.session.status().muted);
    assert!(rig.sim.telemetry().take_peaks()[0] > 0.0);

    rig.sim.set_rate(48_000);
    rig.sim.emit(BackendEvent::Rerouted);
    rig.running();
    assert_eq!(rig.sim.opens().len(), 2);
    for _ in 0..4 {
        assert!(is_silent(&rig.sim.render(480).unwrap()));
    }
    rig.session.set_muted(false);
    let audible = rig.sim.render(480).unwrap();
    assert!(audible.iter().any(|sample| sample.abs() > 0.001));
    rig.session.set_muted(true);
    assert!(is_silent(&rig.sim.render(480).unwrap()));
}

#[test]
fn transport_requests_made_before_the_stream_exists_apply_when_it_opens() {
    let parts = parts(48_000, true);
    let gate = parts.probe.gate();
    let mut rig = parts.start(DeviceSelector::Default);
    rig.session.seek(1_000).unwrap();
    rig.session.set_loop(Some(500..9_000)).unwrap();
    rig.session.play().unwrap();
    assert_eq!(rig.session.status().snapshot.position, 1_000);
    assert!(rig.session.status().snapshot.playing);
    gate.send(()).unwrap();
    rig.running();
    for _ in 0..18 {
        rig.sim.render(500).unwrap();
    }
    let telemetry = rig.sim.telemetry();
    assert!(telemetry.is_playing());
    assert_eq!(telemetry.position(), 1_500);
}

#[test]
fn transport_requests_are_checked_with_and_without_a_stream() {
    let parts = parts(48_000, true);
    let gate = parts.probe.gate();
    let mut rig = parts.start(DeviceSelector::Default);
    for stage in ["before", "after"] {
        assert_eq!(rig.session.seek(-1), Err(EngineError::Seek), "{stage}");
        assert_eq!(
            rig.session.seek(MAX_PLAN_FRAMES + 1),
            Err(EngineError::Seek),
            "{stage}"
        );
        assert_eq!(rig.session.seek(MAX_PLAN_FRAMES), Ok(()), "{stage}");
        for bad in [
            10..10,
            Range { start: 10, end: 9 },
            -1..5,
            0..MAX_PLAN_FRAMES + 1,
        ] {
            assert_eq!(
                rig.session.set_loop(Some(bad.clone())),
                Err(EngineError::LoopRange),
                "{stage} {bad:?}"
            );
        }
        assert_eq!(rig.session.set_loop(Some(0..MAX_PLAN_FRAMES)), Ok(()));
        assert_eq!(rig.session.set_loop(None), Ok(()));
        assert_eq!(rig.session.seek(0), Ok(()));
        if stage == "before" {
            gate.send(()).unwrap();
            rig.running();
        }
    }
}

#[test]
fn stopping_after_playing_keeps_the_position_and_survives_a_rebuild() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();
    rig.session.play().unwrap();
    rig.sim.render(2_000).unwrap();
    rig.session.stop().unwrap();
    rig.sim.render(2_000).unwrap();
    let stopped_at = rig.sim.telemetry().position();
    assert!(stopped_at > 2_000, "{stopped_at}");
    rig.sim.emit(BackendEvent::Rebuild);
    rig.session.tick();
    rig.advance(SECOND);
    rig.running();
    rig.sim.render(480).unwrap();
    let telemetry = rig.sim.telemetry();
    assert!(!telemetry.is_playing());
    assert_eq!(telemetry.position(), stopped_at);
}

#[test]
fn a_midi_note_pushed_through_a_connection_sounds_at_the_frame_the_arrival_time_gives() {
    let parts = parts(48_000, false);
    parts.midi.add_port("midi:a", "Keys");
    let mut rig = parts.start(DeviceSelector::Default);
    let status = rig.running();
    assert_eq!(status.midi_ports, vec!["Keys"]);
    assert_eq!(rig.midi.connects(), vec!["midi:a"]);

    rig.clock.set(0);
    let first = rig.sim.render(480).unwrap();
    rig.clock.set(5_000_000);
    rig.midi.send("midi:a", &[0x90, 60, 100]);
    rig.clock.set(10_000_000);
    let second = rig.sim.render(480).unwrap();

    let mut got = first;
    got.extend(second);
    let note = LiveEvent::NoteOn {
        channel: 0,
        pitch: 60,
        velocity: 100,
    };
    let expected: Vec<f32> = {
        let (_engine, mut processor) =
            Engine::new(EngineConfig::new(48_000), RenderPlan::empty()).unwrap();
        let mut out = vec![0.0_f32; 1920];
        processor.process(&mut out[..960]);
        processor.process_with(&mut out[960..], &[(240, note)]);
        out
    };
    assert_eq!(
        got.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
        expected.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
    );
    assert!(got[960..].iter().any(|x| *x != 0.0));
    assert!(got[..960 + 480].iter().all(|x| x.to_bits() == 0));
}

#[test]
fn the_midi_ports_follow_a_rebuild_onto_the_new_engine_and_the_old_queues_get_all_notes_off() {
    let parts = parts(44_100, false);
    parts.midi.add_port("midi:a", "Keys");
    let mut rig = parts.start(DeviceSelector::Default);
    rig.running();
    let old = rig.sim.telemetry();
    rig.midi.send("midi:a", &[0x90, 64, 90]);
    assert_eq!(old.midi_accepted(), 1);
    rig.sim.set_rate(48_000);
    rig.sim.emit(BackendEvent::Rerouted);
    rig.running();
    assert_eq!(old.midi_accepted(), 1 + 16);
    assert_eq!(rig.midi.closes(), vec!["midi:a"]);
    assert_eq!(rig.midi.connects(), vec!["midi:a", "midi:a"]);
    let new = rig.sim.telemetry();
    rig.midi.send("midi:a", &[0x90, 64, 90]);
    assert_eq!(new.midi_accepted(), 1);
    rig.clock.set(20_000_000);
    let out = rig.sim.render(480).unwrap();
    assert!(out.iter().any(|x| *x != 0.0));
}

#[test]
fn a_midi_port_plugged_in_while_running_is_connected_on_the_next_scan() {
    let mut rig = parts(48_000, false).start(DeviceSelector::Default);
    rig.running();
    assert!(rig.session.status().midi_ports.is_empty());
    rig.midi.add_port("midi:late", "Late pad");
    rig.session.tick();
    assert!(rig.midi.connects().is_empty());
    rig.advance(SECOND);
    rig.session.tick();
    assert_eq!(rig.midi.connects(), vec!["midi:late"]);
    assert_eq!(rig.session.status().midi_ports, vec!["Late pad"]);
    rig.midi.remove_port("midi:late");
    rig.advance(SECOND);
    rig.session.tick();
    assert_eq!(rig.midi.closes(), vec!["midi:late"]);
    assert!(rig.session.status().midi_ports.is_empty());
}

#[test]
fn a_disconnect_that_finds_the_queue_full_still_silences_the_held_note() {
    let parts = parts(48_000, false);
    parts.midi.add_port("midi:a", "Keys");
    let mut rig = parts.start(DeviceSelector::Default);
    rig.running();
    let telemetry = rig.sim.telemetry();
    for _ in 0..MIDI_QUEUE_EVENTS {
        rig.midi.send("midi:a", &[0x90, 64, 90]);
    }
    assert_eq!(telemetry.midi_accepted(), MIDI_QUEUE_EVENTS as u64);
    rig.midi.remove_port("midi:a");
    rig.advance(SECOND);
    rig.session.tick();
    assert_eq!(rig.midi.closes(), vec!["midi:a"]);
    assert_eq!(telemetry.midi_accepted(), MIDI_QUEUE_EVENTS as u64);
    assert_eq!(telemetry.midi_dropped(), 16);
    assert!(!is_silent(&rig.sim.render(480).unwrap()));
    for _ in 0..3 {
        rig.sim.render(480).unwrap();
    }
    assert!(is_silent(&rig.sim.render(480).unwrap()));
    rig.advance(SECOND);
    rig.session.tick();
    assert_eq!(telemetry.midi_dropped(), 16);
}

#[test]
fn shutdown_closes_midi_first_then_the_stream_then_frees_the_retired_plans() {
    let parts = parts(48_000, true);
    parts.midi.add_port("midi:a", "A");
    parts.midi.add_port("midi:b", "B");
    let weak = Arc::downgrade(&parts.pcm);
    let mut rig = parts.start(DeviceSelector::Default);
    rig.running();
    rig.session.edited();
    rig.until("the edit is applied", |s| s.counters.swaps == 1);
    rig.sim.render(480).unwrap();
    let telemetry = rig.sim.telemetry();
    rig.sim.on_drop(move || {
        format!(
            "plans alive {}, midi accepted {}",
            weak.strong_count() - 2,
            telemetry.midi_accepted()
        )
    });
    let Rig {
        session, log, pcm, ..
    } = rig;
    session.shutdown();
    assert_eq!(
        *sim::lock(&log),
        vec![
            "midi closed midi:a",
            "midi closed midi:b",
            "stream dropped; plans alive 2, midi accepted 32",
        ]
    );
    assert_eq!(Arc::strong_count(&pcm), 1);
}

#[test]
fn dropping_a_session_without_shutdown_stops_everything_in_the_same_order() {
    let parts = parts(48_000, true);
    parts.midi.add_port("midi:a", "A");
    let mut rig = parts.start(DeviceSelector::Default);
    rig.running();
    let Rig {
        session,
        log,
        sim,
        pcm,
        ..
    } = rig;
    drop(session);
    assert_eq!(
        *sim::lock(&log),
        vec!["midi closed midi:a", "stream dropped"]
    );
    assert_eq!(sim.live_streams(), 0);
    assert_eq!(Arc::strong_count(&pcm), 1);
}

#[test]
fn the_playhead_conversion_stays_within_one_tick_plus_the_rate_map_bound() {
    let initial = Tempo::from_bpm(120).unwrap();
    let slower = Tempo::from_milli_bpm(97_500).unwrap();
    let change = Tick::from_beats(4);
    let maps = [
        (TempoMap::constant(initial), 0_u32),
        (TempoMap::new(initial, &[(change, slower)]).unwrap(), 1),
    ];
    for (tempo, changes) in maps {
        let convert = tick_position(tempo);
        for (from, to) in [
            (44_100_u32, 48_000_u32),
            (48_000, 44_100),
            (48_000, 96_000),
            (96_000, 44_100),
        ] {
            let tick_in_new_frames = 60.0 * f64::from(to) / (97.5 * 960.0);
            let ratio = f64::from(to) / f64::from(from);
            for frame in (0..400_000_i64).step_by(7_919) {
                let got = convert(from, to, frame) as f64;
                let ideal = frame as f64 * ratio;
                let k = if changes == 1 && frame > 2 * i64::from(from) {
                    1.0
                } else {
                    0.0
                };
                let slack =
                    tick_in_new_frames.max(60.0 * f64::from(to) / (120.0 * 960.0)) + k + 1.0;
                assert!(
                    got - ideal > -slack && got - ideal < (k + 1.0) * ratio.max(1.0),
                    "{from}->{to} frame {frame}: got {got}, ideal {ideal}"
                );
            }
        }
    }
}

#[test]
fn positions_that_are_exactly_a_whole_number_of_ticks_come_back_exactly() {
    let initial = Tempo::from_bpm(120).unwrap();
    let slower = Tempo::from_milli_bpm(97_500).unwrap();
    let tempo = TempoMap::new(initial, &[(Tick::from_beats(4), slower)]).unwrap();
    let convert = tick_position(tempo);
    for m in 0..=120_i64 {
        assert_eq!(convert(44_100, 48_000, 735 * m), 800 * m, "m {m}");
        assert_eq!(convert(48_000, 44_100, 800 * m), 735 * m, "m {m}");
    }
    for m in 0..=400_i64 {
        assert_eq!(
            convert(44_100, 48_000, 88_200 + 735 * m),
            96_000 + 800 * m,
            "m {m}"
        );
        assert_eq!(
            convert(48_000, 44_100, 96_000 + 800 * m),
            88_200 + 735 * m,
            "m {m}"
        );
    }
}

#[test]
fn the_frame_of_a_tick_maps_to_that_tick_and_the_frame_before_it_to_the_tick_before() {
    let convert = tick_position(TempoMap::default());
    for (frame, tick) in [(2_225, 96), (2_226, 96), (2_227, 97), (2_228, 97)] {
        assert_eq!(convert(44_100, 48_000, frame), tick * 25, "frame {frame}");
    }
}

struct StepClock(AtomicU64);

impl Clock for StepClock {
    fn now_ns(&self) -> u64 {
        self.0.fetch_add(1_000, Ordering::SeqCst)
    }
}

#[test]
fn the_snapshot_carries_the_longest_callback_since_the_previous_status() {
    let clock = Arc::new(StepClock(AtomicU64::new(0)));
    let mut rig =
        parts(48_000, true).start_on(clock, DeviceSelector::Default, TempoMap::default(), false);
    rig.running();
    rig.sim.render(480).unwrap();
    rig.sim.render(480).unwrap();
    assert_eq!(rig.session.status().snapshot.max_callback_ns, 1_000);
    assert_eq!(rig.session.status().snapshot.max_callback_ns, 0);
    rig.sim.render(480).unwrap();
    assert_eq!(rig.session.status().snapshot.max_callback_ns, 1_000);
}
