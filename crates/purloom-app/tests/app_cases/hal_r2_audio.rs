use crate::sim;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::{
    tick_position, Backend, BackendError, BackendEvent, DeviceSelector, EventSink, RunningStream,
    Session, SessionInputs, SessionState,
};
use purloom_core::TempoMap;
use purloom_engine::{
    BufferCaps, BufferChoice, CapRange, Choice, DeviceCaps, DeviceFormat, ManualClock, MidiPorts,
    Preference, Pump, RenderPlan, Telemetry, MIDI_QUEUE_EVENTS,
};
use sim::{parts, SECOND};

struct MockStream;
impl RunningStream for MockStream {
    fn released(&self) -> bool {
        false
    }
}

type RejectFn = Arc<dyn Fn(&Choice) -> bool + Send + Sync>;

#[derive(Default)]
struct MultiCapsState {
    caps: DeviceCaps,
    probe_error: Option<BackendError>,
    opens: Vec<Choice>,
    reject_when: Option<RejectFn>,
    sink: Option<EventSink>,
    pump: Option<Pump>,
}

struct MultiCapsBackend {
    state: Arc<Mutex<MultiCapsState>>,
}

impl Backend for MultiCapsBackend {
    fn probe(&mut self, _selector: &DeviceSelector) -> Result<DeviceCaps, BackendError> {
        let state = self.state.lock().unwrap();
        if let Some(err) = &state.probe_error {
            return Err(err.clone());
        }
        Ok(state.caps.clone())
    }

    fn open(
        &mut self,
        _selector: &DeviceSelector,
        choice: &Choice,
        pump: Pump,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let mut state = self.state.lock().unwrap();
        state.opens.push(*choice);
        if state.reject_when.as_ref().is_some_and(|pred| pred(choice)) {
            return Err(BackendError::UnsupportedConfig);
        }
        state.pump = Some(pump);
        state.sink = Some(events);
        Ok(Box::new(MockStream))
    }
}

fn wait_running(session: &mut Session) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        session.tick();
        let status = session.status();
        if status.state == SessionState::Running && !status.compiling {
            return;
        }
        thread::yield_now();
    }
    panic!("session did not reach Running: {:?}", session.status());
}

#[test]
fn unsupported_config_falls_back_across_attempts_to_supported_rate_and_format() {
    let clock = Arc::new(ManualClock::new(0));
    let state = Arc::new(Mutex::new(MultiCapsState {
        caps: DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![
                CapRange {
                    channels: 2,
                    rate_min: 44_100,
                    rate_max: 48_000,
                    format: Some(DeviceFormat::F32),
                    buffer: BufferCaps::Range { min: 64, max: 4096 },
                },
                CapRange {
                    channels: 2,
                    rate_min: 44_100,
                    rate_max: 48_000,
                    format: Some(DeviceFormat::I16),
                    buffer: BufferCaps::Range { min: 64, max: 4096 },
                },
            ],
        },
        reject_when: Some(Arc::new(|c| {
            c.rate == 48_000 && c.format == DeviceFormat::F32
        })),
        ..MultiCapsState::default()
    }));

    let mut session = Session::start(SessionInputs {
        backend: Box::new(MultiCapsBackend {
            state: Arc::clone(&state),
        }),
        clock,
        selector: DeviceSelector::Default,
        preference: Preference::default(),
        midi: None,
        compile: Box::new(|_| Ok(RenderPlan::empty().into())),
        position: tick_position(TempoMap::default()),
        muted: false,
    });
    wait_running(&mut session);

    let opens = state.lock().unwrap().opens.clone();
    assert_eq!(opens.len(), 3);
    assert_eq!(opens[0].rate, 48_000);
    assert_eq!(opens[0].buffer, BufferChoice::Fixed(512));
    assert_eq!(opens[1].rate, 48_000);
    assert_eq!(opens[1].buffer, BufferChoice::Default);
    assert_eq!(opens[2].rate, 44_100);
    assert_eq!(opens[2].format, DeviceFormat::F32);
    assert_eq!(session.status().rate, Some(44_100));
    session.shutdown();
}

#[test]
fn reroute_changing_channels_or_format_at_same_rate_triggers_clean_rebuild() {
    let clock = Arc::new(ManualClock::new(0));
    let state = Arc::new(Mutex::new(MultiCapsState {
        caps: DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: 48_000,
                rate_max: 48_000,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        },
        ..MultiCapsState::default()
    }));

    let mut session = Session::start(SessionInputs {
        backend: Box::new(MultiCapsBackend {
            state: Arc::clone(&state),
        }),
        clock,
        selector: DeviceSelector::Default,
        preference: Preference::default(),
        midi: None,
        compile: Box::new(|_| Ok(RenderPlan::empty().into())),
        position: tick_position(TempoMap::default()),
        muted: false,
    });
    wait_running(&mut session);

    // Reroute to 1-channel I16 at the SAME 48_000 Hz rate.
    {
        let mut guard = state.lock().unwrap();
        guard.caps = DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![CapRange {
                channels: 1,
                rate_min: 48_000,
                rate_max: 48_000,
                format: Some(DeviceFormat::I16),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        };
        let sink = guard.sink.clone().unwrap();
        sink(BackendEvent::Rerouted);
    }

    wait_running(&mut session);
    let status = session.status();
    assert_eq!(status.counters.rebuilds, 1);
    assert!(status
        .notices
        .iter()
        .any(|n| n.contains("the device configuration changed")));
    let last = *state.lock().unwrap().opens.last().unwrap();
    assert_eq!(
        (last.rate, last.channels, last.format),
        (48_000, 1, DeviceFormat::I16)
    );
    session.shutdown();
}

#[test]
fn host_unavailable_and_permission_on_probe_fail_fast_without_retries() {
    for error in [BackendError::HostUnavailable, BackendError::Permission] {
        let p = parts(48_000, true);
        p.sim.fail_probe(Some(error.clone()));
        let mut rig = p.start(DeviceSelector::Default);
        let status = rig.until("fatal probe fails", |s| s.state == SessionState::Failed);
        assert_eq!(rig.sim.probes().len(), 1);
        assert!(rig.sim.opens().is_empty());
        assert_eq!(status.notices, vec![error.to_string()]);
        rig.session.shutdown();
    }
}

#[test]
fn exponential_backoff_delays_reopen_attempts_and_clamps_to_max() {
    let p = parts(48_000, true);
    let mut rig = p.start(DeviceSelector::Default);
    rig.session = rig.session.with_reopen_backoff(SECOND, 4 * SECOND, 3);
    rig.running();
    rig.clock.set(10 * SECOND);
    rig.sim.fail_probe(Some(BackendError::DeviceMissing));
    rig.sim.emit(BackendEvent::Lost);
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);
    assert_eq!(rig.session.backoff_delay_ns(), 2 * SECOND);

    // Attempt 1 due at +1s (11s).
    rig.advance(SECOND - 1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0]);
    rig.advance(1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0, 11 * SECOND]);

    // Attempt 2 due at +2s (13s).
    rig.advance(2 * SECOND - 1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0, 11 * SECOND]);
    rig.advance(1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times(), vec![0, 11 * SECOND, 13 * SECOND]);

    // Attempt 3 due at +4s (17s), then goes Silent.
    rig.advance(4 * SECOND - 1);
    rig.session.tick();
    assert_eq!(rig.sim.probe_times().len(), 3);
    rig.advance(1);
    rig.session.tick();
    assert_eq!(
        rig.sim.probe_times(),
        vec![0, 11 * SECOND, 13 * SECOND, 17 * SECOND]
    );
    assert_eq!(rig.session.status().state, SessionState::Silent);
    rig.session.shutdown();
}

#[test]
fn xrun_burst_records_exact_events_and_lifetime_peak_survives_status_reset() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.running();

    for _ in 0..25 {
        rig.sim.emit(BackendEvent::Xrun);
    }
    rig.sim.render(480).unwrap();
    rig.session.tick();

    let status1 = rig.session.status();
    assert_eq!(status1.counters.driver_xruns, 1);
    assert_eq!(rig.session.xrun_events_total(), 25);
    assert!(rig.session.underrun_count() >= 25);
    let peak_after_render = rig.session.max_callback_ns_peak();
    // Second status call resets Snapshot.max_callback_ns, while max_callback_ns_peak persists.
    let status2 = rig.session.status();
    assert_eq!(status2.snapshot.max_callback_ns, 0);
    assert_eq!(rig.session.max_callback_ns_peak(), peak_after_render);
    rig.session.shutdown();
}

#[test]
fn rapid_disconnect_with_full_midi_queue_triggers_all_sound_off_and_clean_shutdown() {
    let mut rig = parts(48_000, true).start(DeviceSelector::Default);
    rig.midi.add_port("k1", "Keys");
    rig.running();

    // Saturate the port's MIDI queue before disconnecting so all_notes_off triggers AllSoundOff.
    for _ in 0..MIDI_QUEUE_EVENTS {
        rig.midi.send("k1", &[0x90, 60, 100]);
    }
    let telemetry = rig.sim.telemetry();
    rig.sim.release_callback();
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);
    assert!(telemetry.midi_dropped() > 0);

    // Direct MidiPorts verification: AllNotesOff overflow signals AllSoundOff fallback.
    let clock = Arc::new(ManualClock::new(0));
    let tel = Arc::new(Telemetry::new());
    let (mut ports, mut consumers) = MidiPorts::new(clock.clone(), tel);
    let mut sender = ports.take_sender(0).unwrap();
    let mut filled = VecDeque::new();
    for _ in 0..MIDI_QUEUE_EVENTS {
        sender.push_raw(&[0x90, 60, 100]);
        filled.push_back(());
    }
    assert!(!sender.all_notes_off());
    assert!(ports.return_sender(0, sender).is_ok());

    let mut plan = RenderPlan::empty();
    let _ = (&mut consumers, &mut plan, filled.len());

    rig.advance(SECOND);
    rig.running();
    rig.session.shutdown();
}

#[test]
fn rerouted_with_identical_caps_preserves_fallback_stream_without_teardown() {
    let clock = Arc::new(ManualClock::new(0));
    let state = Arc::new(Mutex::new(MultiCapsState {
        caps: DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: 44_100,
                rate_max: 48_000,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        },
        reject_when: Some(Arc::new(|c| c.rate == 48_000)),
        ..MultiCapsState::default()
    }));

    let mut session = Session::start(SessionInputs {
        backend: Box::new(MultiCapsBackend {
            state: Arc::clone(&state),
        }),
        clock,
        selector: DeviceSelector::Default,
        preference: Preference::default(),
        midi: None,
        compile: Box::new(|_| Ok(RenderPlan::empty().into())),
        position: tick_position(TempoMap::default()),
        muted: false,
    });
    wait_running(&mut session);

    let opens_before = state.lock().unwrap().opens.len();
    assert_eq!(session.status().rate, Some(44_100));

    // Rerouted fires while capabilities still advertise 48_000 -> must NOT clear rejected_configs
    // or tear down the working 44_100 fallback stream.
    let sink = state.lock().unwrap().sink.clone().unwrap();
    sink(BackendEvent::Rerouted);
    session.tick();

    let status = session.status();
    assert_eq!(status.state, SessionState::Running);
    assert_eq!(status.rate, Some(44_100));
    assert_eq!(status.counters.rebuilds, 0);
    assert_eq!(state.lock().unwrap().opens.len(), opens_before);
    session.shutdown();
}

#[test]
fn rerouted_with_fatal_probe_error_fails_immediately() {
    for error in [BackendError::HostUnavailable, BackendError::Permission] {
        let p = parts(48_000, true);
        let mut rig = p.start(DeviceSelector::Default);
        rig.running();

        rig.sim.fail_probe(Some(error.clone()));
        rig.sim.emit(BackendEvent::Rerouted);
        rig.session.tick();

        let status = rig.session.status();
        assert_eq!(status.state, SessionState::Failed);
        assert_eq!(rig.sim.live_streams(), 0);
        assert_eq!(status.notices, vec![error.to_string()]);
        rig.session.shutdown();
    }
}
