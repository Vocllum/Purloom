mod alloc_common;
mod compile_common;
mod instrument_common;

use std::sync::Arc;

use alloc_common::heap_events_during;
use instrument_common::{bits, compiled, studio_with, RATE};
use purloom_engine::{
    host_with_midi, CapturedMidiEvent, DeviceFormat, Engine, EngineConfig, HostState, LiveEvent,
    ManualClock, MidiSender, Pump, PumpConfig, MAX_MIDI_EVENTS_PER_CALLBACK,
};

const FRAMES: usize = 256;
const ORIGIN: u64 = 1_000_000_000;
const AUDIBLE: f32 = 0.0001;
type Stereo = [f32; FRAMES * 2];
type Raw = [u8; 3];

fn pump_config() -> PumpConfig {
    PumpConfig {
        stage_frames: FRAMES,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    }
}

fn callback(pump: &mut Pump, clock: &ManualClock, at: u64) -> Stereo {
    let mut out = [f32::from_bits(0x7fc0_002a); FRAMES * 2];
    clock.set(at);
    assert_eq!(
        heap_events_during(|| pump.render(&mut out)),
        0,
        "callback Rust heap"
    );
    let telemetry = pump.telemetry();
    assert_eq!(telemetry.state(), HostState::Running);
    assert_eq!(telemetry.panic_count(), 0);
    assert!(out.iter().all(|x| x.is_finite()), "callback left poison");
    out
}

fn peaks(out: &Stereo) -> [f32; 2] {
    out.chunks_exact(2)
        .fold([0.0_f32; 2], |[left, right], frame| {
            [left.max(frame[0].abs()), right.max(frame[1].abs())]
        })
}

fn push(sender: &mut MidiSender, bytes: Raw) {
    let n = if bytes[0] & 0xf0 == 0xd0 { 2 } else { 3 };
    sender.push_raw(&bytes[..n]);
}

fn sample_at(time_ns: u64, rate: u32) -> u64 {
    ((u128::from(time_ns) * u128::from(rate)) / 1_000_000_000) as u64
}

fn assert_rows(rows: &[CapturedMidiEvent], same_arrival: u64, rate: u32, expected: &[Raw]) {
    assert_eq!(rows.len(), expected.len(), "captured row count");
    let frame = sample_at(same_arrival, rate);
    for (i, (row, &[status, data0, data1])) in rows.iter().zip(expected).enumerate() {
        assert_eq!(
            row.sample_pos, frame,
            "row {i} lost device arrival position"
        );
        assert_eq!(row.tick_hint, 0, "row {i} invented a transport tick");
        assert_eq!(
            row.msg.raw_bytes(),
            Some((status, [data0, data1])),
            "raw message/order at row {i}"
        );
    }
}

fn on(channel: u8, pitch: u8, velocity: u8) -> LiveEvent {
    LiveEvent::NoteOn {
        channel,
        pitch,
        velocity,
    }
}

#[test]
fn live_graph_and_cross_port_midi_through_the_full_raw_callback_budget() {
    const DEVICE_RATE: u32 = 44_100;
    const ARRIVAL: u64 = ORIGIN + 2_345_678;
    const CAP: usize = 256;
    assert_eq!(MAX_MIDI_EVENTS_PER_CALLBACK, CAP);
    assert_eq!(sample_at(ARRIVAL, DEVICE_RATE), 44_203);

    let (mut studio, tracks) = studio_with(&[0.0]);
    studio.mix(tracks[0], 0.25, 0.0, false, false);
    let bus = tracks[0].0;
    let clock = Arc::new(ManualClock::new(ORIGIN));
    let config = EngineConfig::new(DEVICE_RATE).with_dag_workers(1);
    let (mut control, mut pump, mut ports) = host_with_midi(
        config,
        pump_config(),
        compiled(&studio, DEVICE_RATE).plan,
        clock.clone(),
    )
    .unwrap();
    let mut tape = pump.capture_midi(&mut ports).unwrap();
    let mut lower = ports.take_sender(0).unwrap();
    let mut higher = ports.take_sender(3).unwrap();
    tape.arm(Some(bus));
    control.arm(Some(bus)).unwrap();
    control.play().unwrap();

    let (mut reference_control, mut reference) =
        Engine::new(config, compiled(&studio, DEVICE_RATE).plan).unwrap();
    reference_control.play().unwrap();
    reference_control.arm(Some(bus)).unwrap();
    let mut expected_pcm = [0.0; FRAMES * 2];
    reference.process(&mut expected_pcm);
    assert_eq!(peaks(&callback(&mut pump, &clock, ORIGIN)), [0.0, 0.0]);
    assert!(tape.snapshot(bus).unwrap().is_none());

    let mut low = vec![
        [0x90, 60, 100],
        [0xe0, 0x7f, 0x7f],
        [0xd0, 51, 0],
        [0xa0, 60, 93],
    ];
    low.extend((0..126).map(|v| [0xb0, 1, v]));
    let mut high = vec![[0x91, 67, 80]];
    high.extend((0..125).map(|v| [0xb1, 74, v]));
    high.extend([[0x81, 67, 45], [0x91, 76, 87]]);
    let ordered: Vec<_> = low.iter().chain(&high).copied().collect();
    assert_eq!(low.len(), 130);
    assert_eq!(ordered.len(), CAP + 2);

    clock.set(ARRIVAL);
    for &bytes in &high {
        push(&mut higher, bytes);
    }
    for &bytes in &low {
        push(&mut lower, bytes);
    }
    assert_eq!(control.telemetry().midi_accepted(), (CAP + 2) as u64);

    let first_pcm = callback(&mut pump, &clock, ORIGIN + 6_000_000);
    assert!(
        peaks(&first_pcm)[0] > AUDIBLE,
        "the armed graph never sounded"
    );
    reference.process_with(
        &mut expected_pcm,
        &[(103, on(0, 62, 100)), (103, on(1, 67, 80))],
    );
    assert_eq!(
        bits(&first_pcm),
        bits(&expected_pcm),
        "first bounded callback"
    );
    let first = tape.snapshot(bus).unwrap().unwrap();
    assert_eq!(first.rate, DEVICE_RATE);
    assert_rows(&first.events, ARRIVAL, DEVICE_RATE, &ordered[..CAP]);
    tape.consume(&first);

    let second_pcm = callback(&mut pump, &clock, ORIGIN + 12_000_000);
    reference.process_with(
        &mut expected_pcm,
        &[
            (
                0,
                LiveEvent::NoteOff {
                    channel: 1,
                    pitch: 67,
                },
            ),
            (0, on(1, 76, 87)),
        ],
    );
    assert_eq!(
        bits(&second_pcm),
        bits(&expected_pcm),
        "carried MIDI beyond the raw bound"
    );
    let second = tape.snapshot(bus).unwrap().unwrap();
    assert_eq!(second.rate, DEVICE_RATE);
    assert_rows(&second.events, ARRIVAL, DEVICE_RATE, &ordered[CAP..]);
    tape.consume(&second);
    assert!(
        tape.snapshot(bus).unwrap().is_none(),
        "consumed MIDI was offered again"
    );
    assert_eq!(control.telemetry().midi_dropped(), 0);
}

#[test]
fn a_double_swap_cannot_label_old_armed_audio_with_the_requested_bus() {
    let (mut studio, tracks) = studio_with(&[0.0, 1.0]);
    studio.mix(tracks[0], 0.25, -1.0, false, false);
    studio.mix(tracks[1], 0.25, 1.0, false, false);
    let (bus_a, bus_b) = (tracks[0].0, tracks[1].0);
    let clock = Arc::new(ManualClock::new(ORIGIN));
    let (mut control, mut pump, mut ports) = host_with_midi(
        EngineConfig::new(RATE).with_dag_workers(1),
        pump_config(),
        compiled(&studio, RATE).plan,
        clock.clone(),
    )
    .unwrap();
    let mut tape = pump.capture_midi(&mut ports).unwrap();
    let mut sender = ports.take_sender(0).unwrap();
    control.play().unwrap();
    assert_eq!(peaks(&callback(&mut pump, &clock, ORIGIN)), [0.0, 0.0]);

    tape.arm(Some(bus_a));
    control.arm(Some(bus_a)).unwrap();
    control.swap_plan(compiled(&studio, RATE).plan).unwrap();
    control.swap_plan(compiled(&studio, RATE).plan).unwrap();
    tape.arm(Some(bus_b));
    control.arm(Some(bus_b)).unwrap();

    let old_arrival = ORIGIN + 2_000_000;
    clock.set(old_arrival);
    push(&mut sender, [0x90, 60, 100]);
    let [left, right] = peaks(&callback(&mut pump, &clock, ORIGIN + 6_000_000));
    assert!(
        left > AUDIBLE,
        "first swap/block did not actually play the old A graph"
    );
    assert_eq!(right, 0.0, "B ran before the second swap could be applied");
    assert!(
        tape.snapshot(bus_b).unwrap().is_none(),
        "an event that actually sounded on A was offered by B"
    );

    let new_arrival = ORIGIN + 8_000_000;
    clock.set(new_arrival);
    let b_note = [0x91, 74, 93];
    push(&mut sender, b_note);
    let [_, right] = peaks(&callback(&mut pump, &clock, ORIGIN + 12_000_000));
    assert!(
        right > AUDIBLE,
        "the second block never applied B; do not assert A's release tail is gone"
    );
    assert!(
        tape.snapshot(bus_a).is_err(),
        "stale bus is not a usable capture target"
    );
    let recent = tape.snapshot(bus_b).unwrap().unwrap();
    assert_eq!(recent.rate, RATE);
    assert_rows(&recent.events, new_arrival, RATE, &[b_note]);
    tape.consume(&recent);
    assert!(tape.snapshot(bus_b).unwrap().is_none());
    assert_eq!(control.telemetry().midi_accepted(), 2);
    assert_eq!(control.telemetry().midi_dropped(), 0);
}

#[test]
fn same_timestamp_messages_queued_outside_the_new_arm_epoch_do_not_reappear() {
    let (studio, tracks) = studio_with(&[0.0]);
    let bus = tracks[0].0;
    let clock = Arc::new(ManualClock::new(ORIGIN));
    let (mut control, mut pump, mut ports) = host_with_midi(
        EngineConfig::new(RATE).with_dag_workers(1),
        pump_config(),
        compiled(&studio, RATE).plan,
        clock.clone(),
    )
    .unwrap();
    let mut tape = pump.capture_midi(&mut ports).unwrap();
    let mut sender = ports.take_sender(0).unwrap();
    control.play().unwrap();
    assert_eq!(peaks(&callback(&mut pump, &clock, ORIGIN)), [0.0, 0.0]);

    let first_tie = ORIGIN + 2_345_678;
    let fresh_first = [0x91, 63, 101];
    clock.set(first_tie);
    push(&mut sender, [0x90, 38, 79]);
    tape.arm(Some(bus));
    control.arm(Some(bus)).unwrap();
    push(&mut sender, fresh_first);
    let _ = callback(&mut pump, &clock, ORIGIN + 6_000_000);
    let first = tape.snapshot(bus).unwrap().unwrap();
    assert_rows(&first.events, first_tie, RATE, &[fresh_first]);
    tape.consume(&first);
    assert!(tape.snapshot(bus).unwrap().is_none());

    let rearm_tie = ORIGIN + 8_765_432;
    let fresh_after_rearm = [[0x91, 70, 91], [0xd1, 64, 0]];
    clock.set(rearm_tie);
    push(&mut sender, [0xe1, 0x21, 0x52]);
    tape.arm(None);
    control.arm(None).unwrap();
    push(&mut sender, [0xa1, 63, 101]);
    tape.arm(Some(bus));
    control.arm(Some(bus)).unwrap();
    for bytes in fresh_after_rearm {
        push(&mut sender, bytes);
    }
    let _ = callback(&mut pump, &clock, ORIGIN + 12_000_000);
    assert_eq!(
        control.telemetry().midi_accepted(),
        6,
        "old/stale probes never reached the FIFO"
    );
    assert_eq!(control.telemetry().midi_dropped(), 0);
    let recent = tape.snapshot(bus).unwrap().unwrap();
    assert_eq!(recent.rate, RATE);
    assert_rows(&recent.events, rearm_tie, RATE, &fresh_after_rearm);
    tape.consume(&recent);
    assert!(tape.snapshot(bus).unwrap().is_none());
}

struct Armed {
    clock: Arc<ManualClock>,
    control: purloom_engine::HostControl,
    pump: Pump,
    sender: MidiSender,
    tape: purloom_engine::ArmedMidiCapture,
    bus: u64,
    now: u64,
}

impl Armed {
    fn new() -> Self {
        let (studio, tracks) = studio_with(&[0.0]);
        let bus = tracks[0].0;
        let clock = Arc::new(ManualClock::new(ORIGIN));
        let (mut control, mut pump, mut ports) = host_with_midi(
            EngineConfig::new(RATE).with_dag_workers(1),
            pump_config(),
            compiled(&studio, RATE).plan,
            clock.clone(),
        )
        .unwrap();
        let mut tape = pump.capture_midi(&mut ports).unwrap();
        assert!(pump.capture_midi(&mut ports).is_none());
        let sender = ports.take_sender(0).unwrap();
        tape.arm(Some(bus));
        control.arm(Some(bus)).unwrap();
        callback(&mut pump, &clock, ORIGIN);
        Self {
            clock,
            control,
            pump,
            sender,
            tape,
            bus,
            now: ORIGIN,
        }
    }

    fn block(&mut self, count: usize, pressure: u8) {
        self.clock.set(self.now + 500_000);
        assert_eq!(
            heap_events_during(|| {
                for _ in 0..count {
                    self.sender.push_raw(&[0xd0, pressure]);
                }
            }),
            0,
            "MIDI sender heap"
        );
        self.now += 6_000_000;
        callback(&mut self.pump, &self.clock, self.now);
    }
}

#[test]
fn failure_at_either_queue_is_explicit_and_restarts_only_that_arm() {
    use purloom_engine::{MidiCaptureError, DEFAULT_MIDI_CAPTURE_CAPACITY, MIDI_QUEUE_EVENTS};
    let mut rig = Armed::new();
    rig.block(MIDI_QUEUE_EVENTS + 1, 90);
    assert_eq!(rig.control.telemetry().midi_dropped(), 1);
    assert_eq!(
        rig.tape.snapshot(rig.bus).unwrap_err(),
        MidiCaptureError::Overflow
    );
    for _ in 0..MIDI_QUEUE_EVENTS / MAX_MIDI_EVENTS_PER_CALLBACK {
        rig.block(0, 0);
    }
    assert!(rig.tape.snapshot(rig.bus).unwrap().is_none());
    for i in 0..=DEFAULT_MIDI_CAPTURE_CAPACITY / MAX_MIDI_EVENTS_PER_CALLBACK {
        rig.block(MAX_MIDI_EVENTS_PER_CALLBACK, i as u8);
    }
    assert_eq!(rig.control.telemetry().midi_dropped(), 1);
    assert_eq!(
        rig.tape.snapshot(rig.bus).unwrap_err(),
        MidiCaptureError::Overflow
    );
    assert!(rig.tape.snapshot(rig.bus).unwrap().is_none());
    rig.block(1, 37);
    let only = rig.tape.snapshot(rig.bus).unwrap().unwrap();
    assert!(!only.truncated);
    assert_rows(&only.events, rig.now - 5_500_000, RATE, &[[0xd0, 37, 0]]);
}

#[test]
fn rolling_history_reports_wrap_and_acknowledges_only_the_printed_prefix() {
    use purloom_engine::DEFAULT_MIDI_CAPTURE_CAPACITY;
    let mut rig = Armed::new();
    let full = DEFAULT_MIDI_CAPTURE_CAPACITY / MAX_MIDI_EVENTS_PER_CALLBACK;
    for i in 0..=full {
        rig.block(MAX_MIDI_EVENTS_PER_CALLBACK, i as u8);
        rig.tape.poll();
    }
    let window = rig.tape.snapshot(rig.bus).unwrap().unwrap();
    assert!(window.truncated);
    assert_eq!(window.events.len(), DEFAULT_MIDI_CAPTURE_CAPACITY);
    assert_eq!(
        window.events.first().unwrap().msg.raw_bytes(),
        Some((0xd0, [1, 0]))
    );
    assert_eq!(
        window.events.last().unwrap().msg.raw_bytes(),
        Some((0xd0, [full as u8, 0]))
    );
    rig.block(2, 77);
    rig.tape.poll();
    rig.tape.consume(&window);
    rig.tape.consume(&window);
    let two = rig.tape.snapshot(rig.bus).unwrap().unwrap();
    assert!(!two.truncated);
    assert_rows(&two.events, rig.now - 5_500_000, RATE, &[[0xd0, 77, 0]; 2]);
    rig.tape.consume(&two);
    assert!(rig.tape.snapshot(rig.bus).unwrap().is_none());
    assert_eq!(rig.control.telemetry().midi_dropped(), 0);
}

#[test]
fn disarm_invalidates_acknowledgements_and_disconnect_packets_are_not_performance() {
    let mut rig = Armed::new();
    rig.block(3, 9);
    let first = rig.tape.snapshot(rig.bus).unwrap().unwrap();
    rig.tape.arm(None);
    rig.tape.arm(Some(rig.bus));
    assert!(rig.sender.all_notes_off());
    rig.block(1, 8);
    rig.tape.poll();
    rig.tape.consume(&first);
    let second = rig.tape.snapshot(rig.bus).unwrap().unwrap();
    assert_rows(&second.events, rig.now - 5_500_000, RATE, &[[0xd0, 8, 0]]);
    let mut other = Armed::new();
    other.block(1, 120);
    other.tape.poll();
    other.tape.consume(&second);
    let third = other.tape.snapshot(other.bus).unwrap().unwrap();
    assert_rows(
        &third.events,
        other.now - 5_500_000,
        RATE,
        &[[0xd0, 120, 0]],
    );
}

#[test]
fn stale_input_backlog_cannot_spend_the_new_tracks_capture_capacity() {
    use purloom_engine::{DEFAULT_MIDI_CAPTURE_CAPACITY, MIDI_QUEUE_EVENTS};
    let (mut studio, tracks) = studio_with(&[0.0, 1.0]);
    studio.mix(tracks[0], 0.25, -1.0, false, false);
    studio.mix(tracks[1], 0.25, 1.0, false, false);
    let (a, b) = (tracks[0].0, tracks[1].0);
    let clock = Arc::new(ManualClock::new(ORIGIN));
    let (mut control, mut pump, mut ports) = host_with_midi(
        EngineConfig::new(RATE).with_dag_workers(1),
        pump_config(),
        compiled(&studio, RATE).plan,
        clock.clone(),
    )
    .unwrap();
    let mut tape = pump.capture_midi(&mut ports).unwrap();
    tape.arm(Some(a));
    control.arm(Some(a)).unwrap();
    control.play().unwrap();
    callback(&mut pump, &clock, ORIGIN);
    let mut senders: Vec<_> = (0..DEFAULT_MIDI_CAPTURE_CAPACITY / MIDI_QUEUE_EVENTS)
        .map(|slot| ports.take_sender(slot).unwrap())
        .collect();
    for sender in &mut senders {
        for _ in 0..MIDI_QUEUE_EVENTS {
            sender.push_raw(&[0xb0, 74, 41]);
        }
    }
    tape.arm(Some(b));
    control.arm(Some(b)).unwrap();
    let mut time = ORIGIN;
    for _ in 0..DEFAULT_MIDI_CAPTURE_CAPACITY / MAX_MIDI_EVENTS_PER_CALLBACK {
        time += 6_000_000;
        callback(&mut pump, &clock, time);
    }
    let fresh = [0x91, 69, 107];
    push(&mut senders[0], fresh);
    let heard = peaks(&callback(&mut pump, &clock, time + 6_000_000));
    assert_eq!(heard[0], 0.0);
    assert!(heard[1] > AUDIBLE);
    assert_eq!(control.telemetry().midi_dropped(), 0);
    let recent = tape
        .snapshot(b)
        .expect("old route exhausted the new capture queue")
        .unwrap();
    assert!(!recent.truncated);
    assert_rows(&recent.events, time, RATE, &[fresh]);
}

#[test]
fn a_fault_between_the_last_poll_and_capture_disqualifies_old_performance() {
    let mut rig = Armed::new();
    rig.block(1, 47);
    assert!(rig.tape.snapshot(rig.bus).unwrap().is_some());
    let mut wrong = [1_i16; FRAMES * 2];
    assert_eq!(heap_events_during(|| rig.pump.render(&mut wrong)), 0);
    assert_eq!(rig.control.telemetry().state(), HostState::Faulted);
    assert!(wrong.iter().all(|&sample| sample == 0));
    assert!(
        matches!(
            rig.tape.snapshot(rig.bus),
            Err(purloom_engine::MidiCaptureError::Unavailable)
        ),
        "a faulted host yielded stale MIDI"
    );
}
